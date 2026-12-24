//! 指数平滑法の予測（`FORECAST.ETS`・`FORECAST.ETS.CONFINT`・`FORECAST.ETS.SEASONALITY`・`FORECAST.ETS.STAT`）。
//!
//! 加法型の誤差・傾き・季節（AAA）。始めの状態・更新の式・誤差の区間・信頼区間は Excel の答えから確かめた
//! ものと同じ。平滑化の係数は Excel が選ぶ候補の中から誤差が最小のものを選ぶ（[`State::score`]）。

use super::date::{month_clip, month_last, ymd};
use super::dist::norm_s_inv;
use super::stat::paired;
use super::{done, lift, need};
use crate::eval::{Context, eval, num};
use crate::func::{missing, opt_num};
use crate::parse::Expr;
use crate::{Error, Val};

type N = Result<f64, Error>;

/// 季節の長さの上限（1 年の時間数）。
const MAX_SEASON: usize = 8784;
/// 抜けた点を補った後の点の数の上限。
const MAX_POINTS: usize = 1 << 21;
/// 季節のないときの、季節の係数の値。
const NONE: f64 = f64::EPSILON;

/// 係数（水準・傾き・季節）の候補。
const PLAIN: [[f64; 3]; 7] = [
    [0.9, 0.001, NONE],
    [0.5, 0.001, NONE],
    [0.25, 0.001, NONE],
    [0.126, 0.001, NONE],
    [0.1, 0.001, NONE],
    [0.1, 0.099, NONE],
    [0.002, 0.001, NONE],
];
const SEASONAL: [[f64; 3]; 23] = [
    [0.751, 0.001, 0.001],
    [0.501, 0.001, 0.001],
    [0.251, 0.001, 0.001],
    [0.126, 0.001, 0.001],
    [0.9, 0.001, 0.099],
    [0.75, 0.001, 0.249],
    [0.5, 0.001, 0.499],
    [0.251, 0.001, 0.25],
    [0.25, 0.001, 0.749],
    [0.1, 0.001, 0.899],
    [0.002, 0.001, 0.125],
    [0.002, 0.001, 0.25],
    [0.002, 0.001, 0.5],
    [0.002, 0.001, 0.75],
    [0.998, 0.099, 0.001],
    [0.998, 0.249, 0.001],
    [0.833333, 0.75, 0.0833333],
    [0.75, 0.749, 0.249],
    [0.5, 0.25, 0.001],
    [0.333333, 0.166667, 0.5],
    [0.251, 0.25, 0.001],
    [0.251, 0.25, 0.25],
    [0.1, 0.099, 0.899],
];

/// 0 から始まる番号に対する回帰直線の傾き。
fn slope(y: impl ExactSizeIterator<Item = f64>) -> f64 {
    let n = y.len() as f64;
    if n < 2.0 {
        return 0.0;
    }
    let c = (n - 1.0) / 2.0;
    let s: f64 = y.enumerate().map(|(i, v)| (i as f64 - c) * v).sum();
    s / (n * (n * n - 1.0) / 12.0)
}

/// 短いデータを、季節 `m` を繰り返し 1 点に `step` ずつ増やして、季節の 3.5 倍の長さにする。
fn extend(y: &[f64], m: usize, step: f64) -> Vec<f64> {
    let mut z = y.to_vec();
    for i in y.len()..(7 * m).div_ceil(2) {
        z.push(y[i % m] + (i - i % m) as f64 * step);
    }
    z
}

/// 状態: 水準・傾き・季節。
#[derive(Clone)]
struct State {
    level: f64,
    trend: f64,
    season: Vec<f64>,
}

impl State {
    /// 始めの状態と、係数を選ぶためのデータ。
    fn start(y: &[f64], m: usize) -> (State, Vec<f64>) {
        let (z, season) = if m < 2 {
            (extend(y, 2, slope(y.iter().copied())), vec![0.0])
        } else {
            let (sum, count) = (0..m.min(y.len()))
                .map(|p| y[p..].iter().step_by(m).copied())
                .filter(|p| p.len() > 1)
                .fold((0.0, 0.0), |(s, c), p| (s + slope(p), c + 1.0));
            let z = extend(y, m, sum / f64::max(count, 1.0) / m as f64);
            let season = season(&z, m);
            (z, season)
        };
        let k = season.len();
        let trend = slope(z.iter().enumerate().map(|(i, v)| v - season[i % k]));
        let level = y[0] - season[0] - trend;
        (
            State {
                level,
                trend,
                season,
            },
            z,
        )
    }

    /// 値を 1 つずつ読んで進め、予測との差を渡す。
    fn run(&mut self, y: &[f64], [a, b, g]: [f64; 3], f: &mut dyn FnMut(f64)) {
        let k = self.season.len();
        for (i, v) in y.iter().enumerate() {
            let e = v - (self.level + self.trend + self.season[i % k]);
            self.level += self.trend + a * e;
            self.trend += b * e;
            self.season[i % k] += g * e;
            f(e);
        }
    }
}

impl State {
    /// 係数の良さ（小さいほど良い）: 誤差の平方和。10 個を超えるデータは、始めの 6 割で学び、残りの 4 割は
    /// その時点からまとめて予測した誤差を使う（データが季節 2 回分に満たない `short` では分けない）。
    fn score(mut self, z: &[f64], coef: [f64; 3], short: bool) -> f64 {
        let n = z.len();
        let learn = if n > 10 && !short {
            (6 * n).div_ceil(10)
        } else {
            n
        };
        let mut sum = 0.0;
        self.run(&z[..learn], coef, &mut |e| sum += e * e);
        let k = self.season.len();
        for (i, v) in z.iter().enumerate().skip(learn) {
            let ahead = (i + 1 - learn) as f64;
            let e = v - (self.level + ahead * self.trend + self.season[i % k]);
            sum += e * e;
        }
        sum
    }
}

/// 季節の始めの値（季節 2 つ分の移動平均との差を、始めの 3 つの季節まで平均する）。
fn season(z: &[f64], m: usize) -> Vec<f64> {
    let shift = (m / 2).saturating_sub(1);
    let mut sums = vec![(0.0, 0.0); m];
    let mut window: f64 = z[..2 * m].iter().sum();
    for j in 0..(z.len() - 2 * m).min(4 * m) {
        let i = j + shift;
        let s = &mut sums[i % m];
        if s.1 < 3.0 {
            s.0 += z[i] - window / (2 * m) as f64;
            s.1 += 1.0;
        }
        window += z[j + 2 * m] - z[j];
    }
    let means: Vec<f64> = sums.iter().map(|(s, c)| s / f64::max(*c, 1.0)).collect();
    let all = means.iter().sum::<f64>() / m as f64;
    means.into_iter().map(|v| v - all).collect()
}

/// 点の間隔。
enum Step {
    Days(f64),
    /// 月ごと（月の数）
    Months(i32),
}

/// 時刻を 0 から始まる番号にする。
struct Timeline {
    first: f64,
    /// 月の末日をたどるか
    ends: bool,
    step: Step,
    /// 表に出す間隔
    size: f64,
}

/// 最も多い値（半分を超えなければ最も小さい値）。
fn common(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let best = v
        .chunk_by(|a, b| a == b)
        .max_by_key(|c| c.len())
        .filter(|c| 2 * c.len() > v.len());
    best.map_or(v[0], |c| c[0])
}

impl Timeline {
    fn new(t: &[f64], cx: &Context<'_>) -> Timeline {
        let size = common(t.windows(2).map(|w| w[1] - w[0]).collect());
        let mut line = Timeline {
            first: t[0],
            ends: false,
            step: Step::Days(size),
            size,
        };
        // 月ごとの日付
        if size >= 28.0 && t.iter().all(|x| *x == x.trunc()) {
            let month =
                |x: f64| ymd(x, cx.sys).map_or(f64::NAN, |(y, m, _)| f64::from(y * 12 + m as i32));
            let k = common(t.windows(2).map(|w| month(w[1]) - month(w[0])).collect());
            if matches!(k, 1.0 | 3.0 | 6.0) || k > 0.0 && k % 12.0 == 0.0 {
                for ends in [false, true] {
                    let months = Timeline {
                        ends,
                        step: Step::Months(k as i32),
                        ..line
                    };
                    let fits = t
                        .iter()
                        .all(|x| months.index(*x, cx).is_ok_and(|i| i == i.trunc()));
                    if fits {
                        line = months;
                        break;
                    }
                }
            }
        }
        line
    }

    fn at(&self, k: i32, cx: &Context<'_>) -> N {
        if self.ends {
            month_last(self.first, k, cx.sys)
        } else {
            month_clip(self.first, k, cx.sys)
        }
    }

    fn index(&self, x: f64, cx: &Context<'_>) -> N {
        match self.step {
            Step::Days(d) => Ok((x - self.first) / d),
            Step::Months(k) => {
                let (y0, m0, _) = ymd(self.first, cx.sys)?;
                let (y, m, _) = ymd(x, cx.sys)?;
                let mut i = ((y - y0) * 12 + m as i32 - m0 as i32).div_euclid(k);
                if self.at(i * k, cx)? > x {
                    i -= 1;
                }
                let (a, b) = (self.at(i * k, cx)?, self.at((i + 1) * k, cx)?);
                Ok(f64::from(i) + (x - a) / (b - a))
            }
        }
    }
}

/// 数値の組が 1 つもない・1 つだけ・予測できるもの。
struct Data {
    line: Timeline,
    y: Vec<f64>,
}

/// 同じ時刻の値のまとめ方（1〜7: 平均・個数・個数・最大・中央・最小・合計）。
fn gather(v: &mut [f64], how: f64) -> f64 {
    let n = v.len() as f64;
    v.sort_by(f64::total_cmp);
    let k = v.len() / 2;
    match how {
        2.0 | 3.0 => n,
        4.0 => v[v.len() - 1],
        5.0 if v.len() % 2 == 0 => (v[k - 1] + v[k]) / 2.0,
        5.0 => v[k],
        6.0 => v[0],
        7.0 => v.iter().sum(),
        _ => v.iter().sum::<f64>() / n,
    }
}

impl Data {
    /// 値と時刻を読み、時刻の順に並べて、抜けた点を補う。`at` は「抜けた点」の引数の位置。
    fn read(
        values: &Expr,
        times: &Expr,
        args: &[Expr],
        at: usize,
        cx: &Context<'_>,
    ) -> Result<Data, Error> {
        let mut p = paired(times, values, cx)?;
        let fill = opt_num(args, at, 1.0, cx)?.trunc();
        let how = opt_num(args, at + 1, 1.0, cx)?.trunc();
        need((0.0..=1.0).contains(&fill) && (1.0..=7.0).contains(&how))?;
        if p.len() < 2 {
            return Err(Error::Div0);
        }
        p.sort_by(|a, b| a.0.total_cmp(&b.0));
        let points: Vec<(f64, f64)> = p
            .chunk_by(|a, b| a.0 == b.0)
            .map(|c| {
                let mut v: Vec<f64> = c.iter().map(|x| x.1).collect();
                (c[0].0, gather(&mut v, how))
            })
            .collect();
        need(points.len() > 1)?;
        let t: Vec<f64> = points.iter().map(|p| p.0).collect();
        let line = Timeline::new(&t, cx);
        let last = line.index(t[t.len() - 1], cx)?.round();
        need(last < MAX_POINTS as f64)?;
        let mut y = vec![f64::NAN; last as usize + 1];
        for (x, v) in &points {
            y[line.index(*x, cx)?.round() as usize] = *v;
        }
        // 抜けは 3 割まで
        let gaps = y.iter().filter(|v| v.is_nan()).count();
        need(gaps as f64 <= 0.3 * points.len() as f64)?;
        let mut before = 0;
        for i in 0..y.len() {
            if y[i].is_nan() {
                continue;
            }
            let (a, b, len) = (y[before], y[i], (i - before) as f64);
            for (k, v) in y[before..i].iter_mut().enumerate().skip(1) {
                *v = if fill == 0.0 {
                    0.0
                } else {
                    a + (b - a) * k as f64 / len
                };
            }
            before = i;
        }
        Ok(Data { line, y })
    }
}

/// 複素数の列の高速フーリエ変換（長さは 2 の累乗）。
fn fft(v: &mut [(f64, f64)]) {
    let n = v.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            v.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let half = len / 2;
        let turn: Vec<(f64, f64)> = (0..half)
            .map(|k| {
                let (s, c) = (-std::f64::consts::PI * k as f64 / half as f64).sin_cos();
                (c, s)
            })
            .collect();
        for part in v.chunks_exact_mut(len) {
            let (a, b) = part.split_at_mut(half);
            for ((a, b), w) in a.iter_mut().zip(b).zip(&turn) {
                let t = times(*b, *w);
                *b = (a.0 - t.0, a.1 - t.1);
                *a = (a.0 + t.0, a.1 + t.1);
            }
        }
        len *= 2;
    }
}

fn times(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

/// 周期図: `n / j` 点の周期の強さ（`j` = 0〜n/2）。どの長さでも速い Bluestein の方法を使う。
fn periodogram(z: &[f64]) -> Vec<f64> {
    let n = z.len();
    let size = (2 * n).next_power_of_two();
    let turn = |i: usize| {
        let k = (i as u128 * i as u128 % (2 * n as u128)) as f64;
        let (s, c) = (std::f64::consts::PI * k / n as f64).sin_cos();
        (c, s)
    };
    let mut a = vec![(0.0, 0.0); size];
    let mut b = vec![(0.0, 0.0); size];
    for (i, v) in z.iter().enumerate() {
        let w = turn(i);
        a[i] = (v * w.0, -v * w.1);
        b[i] = w;
        b[(size - i) % size] = w;
    }
    fft(&mut a);
    fft(&mut b);
    // 逆変換は、共役にしてもう一度変換する
    for (a, b) in a.iter_mut().zip(&b) {
        let t = times(*a, *b);
        *a = (t.0, -t.1);
    }
    fft(&mut a);
    let scale = (size as f64) * (size as f64);
    a[..=n / 2]
        .iter()
        .map(|(x, y)| (x * x + y * y) / scale)
        .collect()
}

/// 自己相関（ずれ 0 の値を 1 とする）。
fn correlation(z: &[f64]) -> Vec<f64> {
    let mut a: Vec<(f64, f64)> = z.iter().map(|v| (*v, 0.0)).collect();
    a.resize((2 * z.len()).next_power_of_two(), (0.0, 0.0));
    fft(&mut a);
    for v in &mut a {
        *v = (v.0 * v.0 + v.1 * v.1, 0.0);
    }
    fft(&mut a);
    a[..z.len()].iter().map(|v| v.0 / a[0].0).collect()
}

/// 季節の長さを見つける（見つからなければ 0）。
///
/// Excel の決め方は公開されていない。傾きを除いたデータの周期図の最も強い周期が十分に強いとき、その周期と
/// 2 倍・3 倍の近くから、自己相関がはっきり山になる長さを選ぶ（Excel の答え 857 件と比べて決めた近似）。
fn detect(y: &[f64]) -> usize {
    let n = y.len();
    let t = slope(y.iter().copied());
    let mean = y.iter().sum::<f64>() / n as f64;
    let c = (n as f64 - 1.0) / 2.0;
    let z: Vec<f64> = y
        .iter()
        .enumerate()
        .map(|(i, v)| v - mean - t * (i as f64 - c))
        .collect();
    let all: f64 = z.iter().map(|v| v * v).sum();
    let size: f64 = y.iter().map(|v| v * v).sum();
    if all <= 1e-20 * size {
        return 0;
    }
    let n = n as f64;
    let power = periodogram(&z);
    let total: f64 = power[1..].iter().sum();
    let Some((j, top)) = (1..).zip(&power[1..]).max_by(|a, b| a.1.total_cmp(b.1)) else {
        return 0;
    };
    if top / total * (n / 14.0).sqrt().sqrt() <= 0.44 {
        return 0;
    }
    let j = f64::from(j);
    let near = (n / j).round_ties_even() as usize;
    let last = ((0.4 * n + 1e-9) as usize).min(MAX_SEASON);
    let r = correlation(&z);
    let hill = |k: usize| r[k] - r[(k / 2).max(1)];
    let mut best = (0.2, 0);
    for i in 1..=3 {
        let i = f64::from(i);
        let mut from = ((i * n / (j + 0.5) - 1e-9).ceil() as usize).max(2);
        let mut to = ((i * n / (j - 0.5) + 1e-9) as usize).min(last);
        if i == 1.0 && (2..=last).contains(&near) {
            (from, to) = (from.min(near), to.max(near));
        }
        for k in from..=to {
            // 周期図の周期そのものを優先し、倍の長さは控えめにする
            let v = hill(k) - 0.2 * (i - 1.0) + if k == near { 0.1 } else { 0.0 };
            if v > best.0 {
                best = (v, k);
            }
        }
    }
    best.1
}

/// 当てはめたモデル。
struct Model {
    line: Timeline,
    y: Vec<f64>,
    errors: Vec<f64>,
    coef: [f64; 3],
    end: State,
}

impl Model {
    /// `at` は「季節」の引数の位置。
    fn new(
        values: &Expr,
        times: &Expr,
        args: &[Expr],
        at: usize,
        cx: &Context<'_>,
    ) -> Result<Model, Error> {
        let given = opt_num(args, at, 1.0, cx)?;
        need((0.0..=MAX_SEASON as f64).contains(&given) && given == given.trunc())?;
        let Data { line, y } = Data::read(values, times, args, at + 1, cx)?;
        let m = match given as usize {
            1 => detect(&y),
            m => m,
        };
        // 季節の 1.5 倍を超えるデータがなければ、季節なし
        let m = if 2 * (y.len() - 1) > 3 * m { m } else { 0 };
        let (start, z) = State::start(&y, m);
        let list: &[[f64; 3]] = if m < 2 { &PLAIN } else { &SEASONAL };
        let mut best = (f64::INFINITY, list[0]);
        for c in list {
            let sum = start.clone().score(&z, *c, y.len() < 2 * m);
            if sum < best.0 {
                best = (sum, *c);
            }
        }
        let mut end = start;
        let mut errors = Vec::with_capacity(y.len());
        end.run(&y, best.1, &mut |e| errors.push(e));
        Ok(Model {
            line,
            y,
            errors,
            coef: best.1,
            end,
        })
    }

    /// 最後の点から `h` 点後の値。
    fn point(&self, h: i64) -> f64 {
        let k = self.end.season.len() as i64;
        let i = (self.y.len() as i64 - 1 + h).rem_euclid(k);
        self.end.level + h as f64 * self.end.trend + self.end.season[i as usize]
    }

    /// 時刻から、最後の点の何点後かを求める。
    fn ahead(&self, v: &Val, cx: &Context<'_>) -> N {
        let i = self.line.index(num(v, cx.sys)?, cx)?;
        need(i > -1.0 && i < 1e9)?;
        Ok(i - (self.y.len() - 1) as f64)
    }

    fn forecast(&self, v: &Val, cx: &Context<'_>) -> N {
        let h = self.ahead(v, cx)?;
        let (k, part) = (h.floor(), h - h.floor());
        let a = self.point(k as i64);
        Ok(if part == 0.0 {
            a
        } else {
            a + (self.point(k as i64 + 1) - a) * part
        })
    }

    /// `h` 点後の予測の分散の、1 点後との比。
    fn spread(&self, h: u64) -> f64 {
        let [a, b, g] = self.coef;
        let k = self.end.season.len() as u64;
        let n = (h - 1) as f64;
        let mut s =
            1.0 + n * a * a + a * b * n * (n + 1.0) + b * b * n * (n + 1.0) * (2.0 * n + 1.0) / 6.0;
        if k > 1 {
            // 季節の来る点（k、2k、…）の分
            let q = ((h - 1) / k) as f64;
            s += q * (2.0 * a * g + g * g) + b * g * k as f64 * q * (q + 1.0);
        }
        s
    }

    fn interval(&self, v: &Val, z: f64, cx: &Context<'_>) -> N {
        let h = self.ahead(v, cx)?;
        need(h > 0.0)?;
        let square = self.errors.iter().map(|e| e * e).sum::<f64>() / self.errors.len() as f64;
        let (k, part) = (h.floor() as u64, h - h.floor());
        let low = if k == 0 { 0.0 } else { self.spread(k) };
        let s = if part == 0.0 {
            low
        } else {
            low + (self.spread(k + 1) - low) * part
        };
        Ok(z * (square * s).sqrt())
    }

    /// `FORECAST.ETS.STAT` の値。
    fn stat(&self, kind: f64) -> N {
        let n = self.y.len();
        // 点が多いときは、始めの 6 割の後の誤差で測る
        let from = if n > 10 { (6 * n).div_ceil(10) } else { 0 };
        let (e, y) = (&self.errors[from..], &self.y[from..]);
        let count = e.len() as f64;
        let mean = e.iter().map(|e| e.abs()).sum::<f64>() / count;
        let ratio = |a: f64, b: f64| if a == 0.0 { 0.0 } else { a / b };
        let v = match kind {
            1.0..=3.0 => self.coef[kind as usize - 1],
            4.0 => {
                let k = if from == 0 { n } else { from };
                let moves = self.y[..k].windows(2).map(|w| (w[1] - w[0]).abs());
                ratio(mean, moves.sum::<f64>() / (k - 1) as f64)
            }
            5.0 => {
                let each = e
                    .iter()
                    .zip(y)
                    .map(|(e, y)| ratio(2.0 * e.abs(), y.abs() + (y - e).abs()));
                each.sum::<f64>() / count
            }
            6.0 => mean,
            7.0 => (e.iter().map(|e| e * e).sum::<f64>() / count).sqrt(),
            8.0 => self.line.size,
            _ => return Err(Error::Num),
        };
        if v.is_finite() {
            Ok(v)
        } else {
            Err(Error::Div0)
        }
    }
}

/// `FORECAST.ETS(目標の時刻, 値, 時刻, [季節], [抜けた点], [まとめ方])`。
pub(super) fn forecast(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let target = eval(&args[0], cx);
        let m = Model::new(&args[1], &args[2], args, 3, cx)?;
        Ok(lift(&[target], &|v| {
            done(m.forecast(&v[0], cx).map(Val::Num))
        }))
    };
    done(go())
}

/// `FORECAST.ETS.CONFINT(目標の時刻, 値, 時刻, [信頼度], [季節], [抜けた点], [まとめ方])`。
pub(super) fn confint(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let target = eval(&args[0], cx);
        let p = if missing(args, 3) {
            0.95
        } else {
            opt_num(args, 3, 0.95, cx)?
        };
        need((0.0..1.0).contains(&p))?;
        let z = num(&norm_s_inv(&[Val::Num((1.0 + p) / 2.0)], cx)?, cx.sys)?;
        let m = Model::new(&args[1], &args[2], args, 4, cx)?;
        Ok(lift(&[target], &|v| {
            done(m.interval(&v[0], z, cx).map(Val::Num))
        }))
    };
    done(go())
}

/// `FORECAST.ETS.SEASONALITY(値, 時刻, [抜けた点], [まとめ方])`。
pub(super) fn seasonality(args: &[Expr], cx: &Context<'_>) -> Val {
    done(Data::read(&args[0], &args[1], args, 2, cx).map(|d| Val::Num(detect(&d.y) as f64)))
}

/// `FORECAST.ETS.STAT(値, 時刻, 種類, [季節], [抜けた点], [まとめ方])`。
pub(super) fn stat(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let kind = eval(&args[2], cx);
        let m = Model::new(&args[0], &args[1], args, 3, cx)?;
        Ok(lift(&[kind], &|v| {
            done(
                num(&v[0], cx.sys)
                    .and_then(|k| m.stat(k.trunc()))
                    .map(Val::Num),
            )
        }))
    };
    done(go())
}

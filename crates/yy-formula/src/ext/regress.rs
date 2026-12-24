//! 回帰と順位の関数（`LINEST`・`LOGEST`・`TREND`・`GROWTH`・`PERCENTRANK`・`TRIMMEAN`・`MODE.MULT` など）。

use super::stat::{mean, variance};
use super::{Array, array, done, lift, matrix};
use crate::eval::{Arg, Context, arg, eval, num};
use crate::func::{each_cell, missing, numbers, opt_bool, opt_num, snap15, sort_numbers};
use crate::parse::Expr;
use crate::{Cell, Error, Val};

type R = Result<Val, Error>;

/// 数値だけの行列。
fn reals(m: &Array) -> Result<Vec<f64>, Error> {
    m.data
        .iter()
        .map(|v| match v {
            Val::Num(x) => Ok(*x),
            Val::Err(e) => Err(*e),
            _ => Err(Error::Value),
        })
        .collect()
}

/// 説明変数の並び方。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// 変数は 1 つ（形は問わない）
    One,
    /// 変数ごとに 1 列
    Cols,
    /// 変数ごとに 1 行
    Rows,
}

/// 変数ごとの値に分ける。
fn variables(m: &Array, v: &[f64], layout: Layout) -> Vec<Vec<f64>> {
    match layout {
        Layout::One => vec![v.to_vec()],
        Layout::Cols => (0..m.cols)
            .map(|c| (0..m.rows).map(|r| v[r * m.cols + c]).collect())
            .collect(),
        Layout::Rows => v.chunks(m.cols).map(<[f64]>::to_vec).collect(),
    }
}

/// 最小二乗法の答え。
struct Fit {
    /// 変数ごとの係数と、その標準誤差（ほかの変数で表せる変数は 0）
    coef: Vec<(f64, f64)>,
    /// 切片と、その標準誤差（切片なしなら 0）
    base: (f64, f64),
    /// 残差の平方和
    sse: f64,
    /// 回帰の平方和
    reg: f64,
    /// 使った変数の数
    rank: usize,
    /// 残差の自由度
    df: f64,
}

/// ハウスホルダー変換の軸（`at` 行目から下）。
struct Mirror {
    at: usize,
    v: Vec<f64>,
    half: f64,
}

impl Mirror {
    /// `x` の `at` 行目から下を 1 つの成分にまとめる変換と、その成分（すべて 0 なら `None`）。
    fn new(x: &[f64], at: usize) -> Option<(Mirror, f64)> {
        let mut v = x[at..].to_vec();
        let size = v.iter().map(|a| a * a).sum::<f64>().sqrt();
        if size == 0.0 {
            return None;
        }
        let to = -size.copysign(v[0]);
        v[0] -= to;
        let half = v.iter().map(|a| a * a).sum::<f64>() / 2.0;
        Some((Mirror { at, v, half }, to))
    }

    fn apply(&self, z: &mut [f64]) {
        let z = &mut z[self.at..];
        let t = self.v.iter().zip(&*z).map(|(a, b)| a * b).sum::<f64>() / self.half;
        z.iter_mut().zip(&self.v).for_each(|(z, a)| *z -= t * a);
    }
}

/// 最小二乗法。Excel と同じく、切片の列、残りの大きい変数の順にハウスホルダー変換をかけて三角にする。
fn fit(mut xs: Vec<Vec<f64>>, mut y: Vec<f64>, with_base: bool) -> Fit {
    let (n, k) = (y.len(), xs.len());
    let square = |v: &[f64]| v.iter().map(|a| a * a).sum::<f64>();
    let whole: Vec<f64> = xs.iter().map(|x| square(x)).collect();
    // 切片の列の対角の成分
    let mut top = 0.0;
    let first = usize::from(with_base);
    if with_base && let Some((m, to)) = Mirror::new(&vec![1.0; n], 0) {
        xs.iter_mut().for_each(|x| m.apply(x));
        m.apply(&mut y);
        top = to;
    }
    let mut row = first;
    let mut left: Vec<usize> = (0..k).collect();
    // 使った変数と、対角の成分（`None` は、残りがちょうど 0 の変数。Excel は係数を 0 とし、自由度だけを使う）
    let mut used: Vec<(usize, Option<f64>)> = Vec::new();
    while row < n
        && let Some(at) = (0..left.len()).reduce(|a, b| {
            let size = |i: usize| square(&xs[left[i]][row..]);
            if size(b) > size(a) { b } else { a }
        })
    {
        let p = left.remove(at);
        let d = square(&xs[p][row..]);
        // 丸めの誤差だけが残った変数は使わない
        if d > 0.0 && d <= whole[p] * 1e-28 {
            continue;
        }
        let found = Mirror::new(&xs[p], row);
        if let Some((m, _)) = &found {
            left.iter().for_each(|&b| m.apply(&mut xs[b]));
            m.apply(&mut y);
        }
        used.push((p, found.map(|f| f.1)));
        row += 1;
    }
    let rank = used.len();
    let df = (n - row) as f64;
    let reg = square(&y[first.min(n)..row]);
    let sse = square(&y[row..]);
    let var = if df > 0.0 { sse / df } else { 0.0 };
    // 後ろから解く。`inv[i][j]` は三角の行列の逆行列（最後の行は切片）
    let mut coef = vec![(0.0, 0.0); k];
    let mut inv = vec![vec![0.0; rank]; k];
    let mut solve = |p: Option<usize>, i: usize, own: usize, d: f64| -> (f64, f64) {
        let mut b = y[i];
        let mut line = vec![0.0; rank];
        for &(q, r) in &used[own..] {
            if r.is_some() {
                let f = xs[q][i];
                b -= f * coef[q].0;
                line.iter_mut()
                    .zip(&inv[q])
                    .for_each(|(a, b)| *a -= f * b / d);
            }
        }
        // 自分の行の成分
        let mut size = square(&line);
        if let Some(p) = p {
            line[own - 1] = 1.0 / d;
            size = square(&line);
            inv[p] = line;
        } else {
            size += 1.0 / (d * d);
        }
        let out = (b / d, (var * size).sqrt());
        if let Some(p) = p {
            coef[p] = out;
        }
        out
    };
    for i in (0..rank).rev() {
        if let (p, Some(d)) = used[i] {
            solve(Some(p), first + i, i + 1, d);
        }
    }
    let base = if with_base {
        solve(None, 0, 0, top)
    } else {
        (0.0, 0.0)
    };
    Fit {
        coef,
        base,
        sse,
        reg,
        rank,
        df,
    }
}

/// 引数を読んで当てはめる。
struct Model {
    fit: Fit,
    layout: Layout,
    vars: usize,
    /// 既知の x（省けば 1・2・3…）
    x: (std::sync::Arc<Array>, Vec<f64>),
}

fn model(args: &[Expr], cx: &Context<'_>, base_at: usize, log: bool) -> Result<Model, Error> {
    let ym = matrix(&args[0], cx)?;
    let mut y = reals(&ym)?;
    let xm = if missing(args, 1) {
        let data = (1..=y.len()).map(|i| Val::Num(i as f64)).collect();
        std::sync::Arc::new(Array::new(ym.rows, ym.cols, data))
    } else {
        matrix(&args[1], cx)?
    };
    let x = reals(&xm)?;
    let layout = if (xm.rows, xm.cols) == (ym.rows, ym.cols) {
        Layout::One
    } else if ym.cols == 1 && xm.rows == ym.rows {
        Layout::Cols
    } else if ym.rows == 1 && xm.cols == ym.cols {
        Layout::Rows
    } else {
        return Err(Error::Ref);
    };
    let with_base = opt_bool(args, base_at, true, cx)?;
    if log {
        if y.iter().any(|y| *y <= 0.0) {
            return Err(Error::Num);
        }
        y.iter_mut().for_each(|y| *y = y.ln());
    }
    let xs = variables(&xm, &x, layout);
    // 計算の量（変数の数の 2 乗 × 行の数）
    if xs.len() > 1000 || (xs.len() * xs.len()).saturating_mul(y.len()) > 2_000_000_000 {
        return Err(Error::Num);
    }
    Ok(Model {
        vars: xs.len(),
        fit: fit(xs, y, with_base),
        layout,
        x: (xm, x),
    })
}

/// `LINEST(既知の y, [既知の x], [切片], [補正])`・`LOGEST`。
fn coefficients(args: &[Expr], cx: &Context<'_>, log: bool) -> Val {
    let go = || -> R {
        let with_base = opt_bool(args, 2, true, cx)?;
        let stats = opt_bool(args, 3, false, cx)?;
        let m = model(args, cx, 2, log)?;
        let f = &m.fit;
        let value = |x: f64| Val::Num(if log { x.exp() } else { x });
        let cols = m.vars + 1;
        let mut out: Vec<Val> = f.coef.iter().rev().map(|c| value(c.0)).collect();
        out.push(value(f.base.0));
        if !stats {
            return Ok(array(1, cols, out));
        }
        let na = Val::Err(Error::NA);
        out.extend(f.coef.iter().rev().map(|c| Val::Num(c.1)));
        out.push(if with_base {
            Val::Num(f.base.1)
        } else {
            na.clone()
        });
        let reg = f.reg;
        let all = reg + f.sse;
        let r2 = if all == 0.0 { 1.0 } else { reg / all };
        let ratio = (reg / f.rank as f64) / (f.sse / f.df);
        let ratio = if ratio.is_finite() {
            Val::Num(ratio)
        } else {
            Val::Err(Error::Num)
        };
        let se = if f.df > 0.0 {
            (f.sse / f.df).sqrt()
        } else {
            0.0
        };
        for pair in [
            [Val::Num(r2), Val::Num(se)],
            [ratio, Val::Num(f.df)],
            [Val::Num(reg), Val::Num(f.sse)],
        ] {
            out.extend(pair);
            out.extend(std::iter::repeat_n(na.clone(), cols - 2));
        }
        Ok(array(5, cols, out))
    };
    done(go())
}

pub(super) fn linest(args: &[Expr], cx: &Context<'_>) -> Val {
    coefficients(args, cx, false)
}

pub(super) fn logest(args: &[Expr], cx: &Context<'_>) -> Val {
    coefficients(args, cx, true)
}

/// `TREND(既知の y, [既知の x], [新しい x], [切片])`・`GROWTH`。
fn predict(args: &[Expr], cx: &Context<'_>, log: bool) -> Val {
    let go = || -> R {
        let m = model(args, cx, 3, log)?;
        let (xm, x) = if missing(args, 2) {
            m.x
        } else {
            let xm = matrix(&args[2], cx)?;
            let x = reals(&xm)?;
            (xm, x)
        };
        let (rows, cols) = match m.layout {
            Layout::One => (xm.rows, xm.cols),
            Layout::Cols if xm.cols == m.vars => (xm.rows, 1),
            Layout::Rows if xm.rows == m.vars => (1, xm.cols),
            _ => return Err(Error::Ref),
        };
        let xs = variables(&xm, &x, m.layout);
        let data = (0..rows * cols).map(|i| {
            let t = m
                .fit
                .coef
                .iter()
                .zip(&xs)
                .fold(m.fit.base.0, |t, (c, x)| t + c.0 * x[i]);
            crate::eval::finite(if log { t.exp() } else { t })
        });
        Ok(array(rows, cols, data.collect()))
    };
    done(go())
}

pub(super) fn trend(args: &[Expr], cx: &Context<'_>) -> Val {
    predict(args, cx, false)
}

pub(super) fn growth(args: &[Expr], cx: &Context<'_>) -> Val {
    predict(args, cx, true)
}

/// `PERCENTRANK(配列, x, [有効桁数])`。
fn percent_rank(args: &[Expr], cx: &Context<'_>, inc: bool) -> Val {
    let go = || -> R {
        let mut v = numbers(&args[..1], cx)?;
        sort_numbers(&mut v);
        let digits = opt_num(args, 2, 3.0, cx)?.trunc();
        if digits < 1.0 {
            return Err(Error::Num);
        }
        Ok(lift(&[eval(&args[1], cx)], &|x| {
            done(num(&x[0], cx.sys).and_then(|x| rank_of(&v, x, digits, inc)))
        }))
    };
    done(go())
}

/// 並べた値の中での `x` の位置（割合。`digits` けたに切り捨てる）。
fn rank_of(v: &[f64], x: f64, digits: f64, inc: bool) -> R {
    let (Some(lo), Some(hi)) = (v.first(), v.last()) else {
        return Err(Error::NA);
    };
    if x < *lo || x > *hi {
        return Err(Error::NA);
    }
    if v.len() == 1 {
        return Ok(Val::Num(1.0));
    }
    let below = v.partition_point(|y| *y < x);
    // `x` そのものがなければ、前後の値から比例で
    let at = if v[below] == x {
        below as f64
    } else {
        let (a, b) = (v[below - 1], v[below]);
        (below - 1) as f64 + (x - a) / (b - a)
    };
    let r = if inc {
        at / (v.len() - 1) as f64
    } else {
        (at + 1.0) / (v.len() + 1) as f64
    };
    if digits >= 15.0 {
        return Ok(Val::Num(r));
    }
    let k = 10f64.powi(digits as i32);
    Ok(Val::Num(snap15(r * k).floor() / k))
}

pub(super) fn percentrank_inc(args: &[Expr], cx: &Context<'_>) -> Val {
    percent_rank(args, cx, true)
}

pub(super) fn percentrank_exc(args: &[Expr], cx: &Context<'_>) -> Val {
    percent_rank(args, cx, false)
}

/// `TRIMMEAN(配列, 割合)`: 上下から割合だけ除いた平均。
pub(super) fn trimmean(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let mut v = numbers(&args[..1], cx)?;
        sort_numbers(&mut v);
        Ok(lift(&[eval(&args[1], cx)], &|p| {
            done(num(&p[0], cx.sys).and_then(|p| {
                if !(0.0..1.0).contains(&p) || v.is_empty() {
                    return Err(Error::Num);
                }
                let cut = (v.len() as f64 * p / 2.0).floor() as usize;
                mean(&v[cut..v.len() - cut]).map(Val::Num)
            }))
        }))
    };
    done(go())
}

/// `MODE.MULT`: 最も多く現れる値を、先に出た順に縦に並べる。
pub(super) fn mode_mult(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let mut v = Vec::new();
        for a in args {
            // 直接書いた、数値でない文字列は数えない
            match numbers(std::slice::from_ref(a), cx) {
                Err(Error::Value) if matches!(a, Expr::Text(_)) => {}
                x => v.extend(x?),
            }
        }
        let mut seen: std::collections::HashMap<u64, usize> = Default::default();
        let mut count: Vec<(f64, u64)> = Vec::new();
        for x in v {
            let x = if x == 0.0 { 0.0 } else { x };
            let at = *seen.entry(x.to_bits()).or_insert_with(|| {
                count.push((x, 0));
                count.len() - 1
            });
            count[at].1 += 1;
        }
        let most = count.iter().map(|c| c.1).max().unwrap_or(0);
        if most < 2 {
            return Err(Error::NA);
        }
        let out: Vec<Val> = count
            .into_iter()
            .filter(|c| c.1 == most)
            .map(|c| Val::Num(c.0))
            .collect();
        Ok(array(out.len(), 1, out))
    };
    done(go())
}

/// `STDEVA`・`VARA` などの数値（範囲の中の文字列は 0、真偽値は 1・0。配列の中は数値だけ）。
fn values_a(args: &[Expr], cx: &Context<'_>) -> Result<Vec<f64>, Error> {
    let mut out = Vec::new();
    for e in args {
        let a = arg(e, cx);
        let in_cells = match &a {
            Arg::V(Val::Array(_)) => false,
            Arg::V(Val::Empty) => continue,
            Arg::V(v) => {
                out.push(num(v, cx.sys)?);
                continue;
            }
            _ => true,
        };
        let mut err = None;
        each_cell(&a, cx, &mut |c| match c {
            Cell::Num(x) => out.push(x),
            Cell::Bool(b) if in_cells => out.push(f64::from(u8::from(b))),
            Cell::Text(_) if in_cells => out.push(0.0),
            Cell::Err(e) => {
                err.get_or_insert(e);
            }
            _ => {}
        });
        if let Some(e) = err {
            return Err(e);
        }
    }
    Ok(out)
}

fn spread_a(args: &[Expr], cx: &Context<'_>, sample: bool, root: bool) -> Val {
    done(values_a(args, cx).and_then(|v| {
        let x = variance(&v, sample)?;
        Ok(Val::Num(if root { x.sqrt() } else { x }))
    }))
}

pub(super) fn stdeva(args: &[Expr], cx: &Context<'_>) -> Val {
    spread_a(args, cx, true, true)
}

pub(super) fn stdevpa(args: &[Expr], cx: &Context<'_>) -> Val {
    spread_a(args, cx, false, true)
}

pub(super) fn vara(args: &[Expr], cx: &Context<'_>) -> Val {
    spread_a(args, cx, true, false)
}

pub(super) fn varpa(args: &[Expr], cx: &Context<'_>) -> Val {
    spread_a(args, cx, false, false)
}

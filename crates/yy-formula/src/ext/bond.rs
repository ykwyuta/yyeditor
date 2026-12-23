//! 債券・利払い・減価償却など、日付や表で計算する財務の関数。

use super::date::{
    day, days_eu, days_us, month_after, month_clip, month_over, year_fraction, year_length,
};
use super::finance::{fv_of, ordered, pmt_of, solve};
use super::{done, matrix, n, n_or};
use crate::eval::{Context, eval, num};
use crate::func::{opt_num, round_to};
use crate::parse::{Expr, Rounding};
use crate::{Error, Val};
use yy_numfmt::DateSystem;

type R = Result<Val, Error>;
type N = Result<f64, Error>;

fn need(ok: bool) -> Result<(), Error> {
    if ok { Ok(()) } else { Err(Error::Num) }
}

fn out(x: f64) -> R {
    Ok(Val::Num(x))
}

/// 日数の数え方（基準）。
fn basis(v: &[Val], i: usize, cx: &Context<'_>) -> Result<u8, Error> {
    let b = n_or(v, i, 0.0, cx)?.trunc();
    need((0.0..=4.0).contains(&b))?;
    Ok(b as u8)
}

/// 2 つの日付の間の日数。
fn between(a: f64, b: f64, basis: u8, cx: &Context<'_>) -> N {
    match basis {
        0 => days_us(a, b, cx.sys),
        4 => days_eu(a, b, cx.sys),
        _ => Ok(b - a),
    }
}

// ---- 利払日 ----------------------------------------------------------------------------

/// 受渡日の前後の利払日。
struct Coupon {
    settle: f64,
    freq: f64,
    basis: u8,
    prev: f64,
    next: f64,
    /// 次の利払日から戻って数えた期間の日数（2 月 30 日などは次の月に繰り越す。`COUPDAYS` 用）
    actual: f64,
    /// 受渡日の後の利払いの回数（満期を含む）
    count: f64,
}

impl Coupon {
    fn new(
        settle: f64,
        maturity: f64,
        freq: f64,
        basis: u8,
        cx: &Context<'_>,
    ) -> Result<Coupon, Error> {
        need(matches!(freq as i64, 1 | 2 | 4) && settle < maturity)?;
        let step = 12 / freq as i32;
        // 満期から戻る
        let mut k = ((maturity - settle) / 30.5 / f64::from(step)) as i32;
        k = (k - 1).max(0);
        while month_after(maturity, -k * step, cx.sys)? > settle {
            k += 1;
        }
        let next = month_after(maturity, -(k - 1) * step, cx.sys)?;
        let prev = month_after(maturity, -k * step, cx.sys)?;
        Ok(Coupon {
            settle,
            freq,
            basis,
            prev,
            next,
            actual: next - month_over(next, -step, cx.sys)?,
            count: f64::from(k),
        })
    }

    fn of(v: &[Val], cx: &Context<'_>, freq: usize) -> Result<Coupon, Error> {
        Coupon::new(
            day(v, 0, cx)?,
            day(v, 1, cx)?,
            n(v, freq, cx)?.trunc(),
            basis(v, freq + 1, cx)?,
            cx,
        )
    }

    /// 利払いの期間の日数。
    fn period(&self) -> f64 {
        match self.basis {
            1 => self.next - self.prev,
            3 => 365.0 / self.freq,
            _ => 360.0 / self.freq,
        }
    }

    /// 前の利払日から受渡日までの日数。
    fn accrued(&self, cx: &Context<'_>) -> N {
        between(self.prev, self.settle, self.basis, cx)
    }

    /// 受渡日から次の利払日までの日数。
    fn left(&self, cx: &Context<'_>) -> N {
        Ok(match self.basis {
            0 => self.period() - self.accrued(cx)?,
            4 => days_eu(self.settle, self.next, cx.sys)?,
            _ => self.next - self.settle,
        })
    }
}

macro_rules! coupon {
    ($($name:ident: $f:expr;)*) => {$(
        pub(super) fn $name(v: &[Val], cx: &Context<'_>) -> R {
            let f: fn(&Coupon, &Context<'_>) -> N = $f;
            out(f(&Coupon::of(v, cx, 2)?, cx)?)
        }
    )*};
}

coupon! {
    coupdaybs: |c, cx| c.accrued(cx);
    coupdays: |c, _| Ok(if c.basis == 1 { c.actual } else { c.period() });
    coupdaysnc: |c, cx| c.left(cx);
    coupncd: |c, _| Ok(c.next);
    couppcd: |c, _| Ok(c.prev);
    coupnum: |c, _| Ok(c.count);
}

// ---- 利付債 ----------------------------------------------------------------------------

fn price_of(c: &Coupon, rate: f64, yld: f64, redemption: f64, cx: &Context<'_>) -> N {
    let e = c.period();
    let a = c.accrued(cx)?;
    // Excel はどの基準でも、残りの日数を「期間 - 経過」とする
    let dsc = e - a;
    let pay = 100.0 * rate / c.freq;
    if c.count == 1.0 {
        return Ok((redemption + pay) / (1.0 + dsc / e * yld / c.freq) - pay * a / e);
    }
    let g = 1.0 + yld / c.freq;
    let first = dsc / e;
    let mut t = redemption / g.powf(c.count - 1.0 + first);
    for k in 0..c.count as i32 {
        t += pay / g.powf(first + f64::from(k));
    }
    Ok(t - pay * a / e)
}

pub(super) fn price(v: &[Val], cx: &Context<'_>) -> R {
    let c = Coupon::of(v, cx, 5)?;
    let (rate, yld, red) = (n(v, 2, cx)?, n(v, 3, cx)?, n(v, 4, cx)?);
    need(rate >= 0.0 && yld >= 0.0 && red > 0.0)?;
    out(price_of(&c, rate, yld, red, cx)?)
}

pub(super) fn yield_(v: &[Val], cx: &Context<'_>) -> R {
    let mut c = Coupon::of(v, cx, 5)?;
    let (rate, pr, red) = (n(v, 2, cx)?, n(v, 3, cx)?, n(v, 4, cx)?);
    need(rate >= 0.0 && pr > 0.0 && red > 0.0)?;
    if c.count == 1.0 {
        // 最後の期間は、360 日・365 日の基準でも実際の日数で数える
        if matches!(c.basis, 2 | 3) {
            c.basis = 1;
        }
        let e = c.period();
        let a = c.accrued(cx)?;
        let dsr = e - a;
        let pay = rate / c.freq;
        let now = pr / 100.0 + a / e * pay;
        return out((red / 100.0 + pay - now) / now * c.freq * e / dsr);
    }
    let f = |y: f64| price_of(&c, rate, y, red, cx).map_or(f64::NAN, |p| p - pr);
    out(solve(&f, 0.05)?)
}

fn duration_of(v: &[Val], cx: &Context<'_>) -> Result<(f64, f64), Error> {
    let c = Coupon::of(v, cx, 4)?;
    let (rate, yld) = (n(v, 2, cx)?, n(v, 3, cx)?);
    need(rate >= 0.0 && yld >= 0.0)?;
    let first = 1.0 - c.accrued(cx)? / c.period();
    let g = 1.0 + yld / c.freq;
    let pay = 100.0 * rate / c.freq;
    let (mut p, mut w) = (0.0, 0.0);
    for k in 0..c.count as i32 {
        let t = first + f64::from(k);
        let x = if f64::from(k) + 1.0 == c.count {
            pay + 100.0
        } else {
            pay
        } / g.powf(t);
        p += x;
        w += x * t;
    }
    Ok((w / p / c.freq, g))
}

pub(super) fn duration(v: &[Val], cx: &Context<'_>) -> R {
    out(duration_of(v, cx)?.0)
}

pub(super) fn mduration(v: &[Val], cx: &Context<'_>) -> R {
    let (d, g) = duration_of(v, cx)?;
    out(d / g)
}

/// `d` から `step` か月ずつ進めた日付（短い月で縮んだ日は、次もそのまま）。
fn month_steps(d: f64, step: i32, sys: DateSystem) -> impl Fn(i32) -> N {
    let seen = std::cell::RefCell::new(vec![d]);
    move |k| {
        let mut v = seen.borrow_mut();
        while v.len() <= k as usize {
            let x = month_clip(v[v.len() - 1], step, sys)?;
            v.push(x);
        }
        Ok(v[k as usize])
    }
}

// ---- 期間が半端な利付債 -------------------------------------------------------------------

/// `at(0)`、`at(1)` … で区切った期間で数えた、`a`〜`b` の期間の数（半端は日数の割合）。`len` は
/// 期間の日数。
fn quasi(
    at: &dyn Fn(i32) -> N,
    a: f64,
    b: f64,
    len: &dyn Fn(f64, f64) -> N,
    days: &dyn Fn(f64, f64) -> N,
) -> N {
    let mut t = 0.0;
    for k in 0..50_000 {
        let (x, y) = (at(k)?, at(k + 1)?);
        let (p, q) = (x.min(y), x.max(y));
        let (lo, hi) = (a.max(p), b.min(q));
        if lo < hi {
            t += days(lo, hi)? / len(p, q)?;
        }
        if (y > x && q >= b) || (y < x && p <= a) {
            break;
        }
    }
    Ok(t)
}

struct OddFirst {
    freq: f64,
    /// 初回の利払いまでの期間の数・経過した期間の数・残りの期間の数
    first: f64,
    accrued: f64,
    left: f64,
    /// 初回の後の利払いの回数
    count: f64,
}

impl OddFirst {
    fn new(v: &[Val], cx: &Context<'_>) -> Result<OddFirst, Error> {
        let (s, m, i, c) = (
            day(v, 0, cx)?,
            day(v, 1, cx)?,
            day(v, 2, cx)?,
            day(v, 3, cx)?,
        );
        let freq = n(v, 7, cx)?.trunc();
        let basis = basis(v, 8, cx)?;
        need(matches!(freq as i64, 1 | 2 | 4) && m > c && c > s && s > i)?;
        let step = 12 / freq as i32;
        // 満期から戻った利払日に初回が合わなければ #NUM!
        let mut count = 0;
        loop {
            let d = month_after(m, -count * step, cx.sys)?;
            if d == c {
                break;
            }
            need(d > c)?;
            count += 1;
        }
        let back = month_steps(c, -step, cx.sys);
        let at = |k: i32| back(k);
        let days = |a, b| between(a, b, basis, cx);
        let fixed = match basis {
            2 => Some(360.0 / freq),
            3 => Some(365.0 / freq),
            _ => None,
        };
        let len = |p: f64, q: f64| fixed.map_or_else(|| days(p, q), Ok);
        // 利息は、丸ごとの期間を 1 と数える
        let whole = |p: f64, q: f64| {
            if fixed.is_some() && i <= p {
                Ok(q - p)
            } else {
                len(p, q)
            }
        };
        let first = quasi(&at, i, c, &whole, &days)?;
        let accrued = quasi(&at, i, s, &len, &days)?;
        let left = quasi(&at, s, c, &len, &days)?;
        Ok(OddFirst {
            freq,
            first,
            accrued,
            left,
            count: f64::from(count),
        })
    }

    fn price(&self, rate: f64, yld: f64, red: f64) -> f64 {
        let g = 1.0 + yld / self.freq;
        let pay = 100.0 * rate / self.freq;
        let mut t = red / g.powf(self.count + self.left) + pay * self.first / g.powf(self.left);
        for k in 1..=self.count as i32 {
            t += pay / g.powf(f64::from(k) + self.left);
        }
        t - pay * self.accrued
    }
}

pub(super) fn oddfprice(v: &[Val], cx: &Context<'_>) -> R {
    let o = OddFirst::new(v, cx)?;
    let (rate, yld, red) = (n(v, 4, cx)?, n(v, 5, cx)?, n(v, 6, cx)?);
    need(rate >= 0.0 && yld >= 0.0 && red > 0.0)?;
    out(o.price(rate, yld, red))
}

pub(super) fn oddfyield(v: &[Val], cx: &Context<'_>) -> R {
    let o = OddFirst::new(v, cx)?;
    let (rate, pr, red) = (n(v, 4, cx)?, n(v, 5, cx)?, n(v, 6, cx)?);
    need(rate >= 0.0 && pr > 0.0 && red > 0.0)?;
    out(solve(&|y| o.price(rate, y, red) - pr, 0.05)?)
}

/// 最後の利払いから満期・受渡日までと、受渡日から満期までの期間の数。
fn odd_last(v: &[Val], cx: &Context<'_>) -> Result<([f64; 3], f64), Error> {
    let (s, m, l) = (day(v, 0, cx)?, day(v, 1, cx)?, day(v, 2, cx)?);
    let freq = n(v, 6, cx)?.trunc();
    let basis = basis(v, 7, cx)?;
    need(matches!(freq as i64, 1 | 2 | 4) && m > s && s > l)?;
    let forward = month_steps(l, 12 / freq as i32, cx.sys);
    let days = |a, b| between(a, b, basis, cx);
    let q = |a, b| quasi(&|k| forward(k), a, b, &days, &days);
    let (all, past) = (q(l, m)?, q(l, s)?);
    Ok(([all, past, all - past], freq))
}

pub(super) fn oddlprice(v: &[Val], cx: &Context<'_>) -> R {
    let ([all, past, left], f) = odd_last(v, cx)?;
    let (rate, yld, red) = (n(v, 3, cx)?, n(v, 4, cx)?, n(v, 5, cx)?);
    need(rate >= 0.0 && yld >= 0.0 && red > 0.0)?;
    let pay = 100.0 * rate / f;
    out((red + all * pay) / (left * yld / f + 1.0) - past * pay)
}

pub(super) fn oddlyield(v: &[Val], cx: &Context<'_>) -> R {
    let ([all, past, left], f) = odd_last(v, cx)?;
    let (rate, pr, red) = (n(v, 3, cx)?, n(v, 4, cx)?, n(v, 5, cx)?);
    need(rate >= 0.0 && pr > 0.0 && red > 0.0)?;
    let pay = 100.0 * rate / f;
    let now = pr + past * pay;
    out((red + all * pay - now) / now * f / left)
}

// ---- 割引債・満期に利息を払う証券 -----------------------------------------------------------

/// 受渡日・満期日・基準と、その間の年数。
fn term(v: &[Val], at: usize, cx: &Context<'_>) -> Result<(f64, f64, f64), Error> {
    let (s, m) = (day(v, 0, cx)?, day(v, 1, cx)?);
    let b = basis(v, at, cx)?;
    need(s < m)?;
    Ok((s, m, year_fraction(s, m, b, cx.sys)?))
}

pub(super) fn disc(v: &[Val], cx: &Context<'_>) -> R {
    let (_, _, t) = term(v, 4, cx)?;
    let (pr, red) = (n(v, 2, cx)?, n(v, 3, cx)?);
    need(pr > 0.0 && red > 0.0)?;
    out((red - pr) / red / t)
}

pub(super) fn intrate(v: &[Val], cx: &Context<'_>) -> R {
    let (_, _, t) = term(v, 4, cx)?;
    let (inv, red) = (n(v, 2, cx)?, n(v, 3, cx)?);
    need(inv > 0.0 && red > 0.0)?;
    out((red - inv) / inv / t)
}

pub(super) fn received(v: &[Val], cx: &Context<'_>) -> R {
    let (_, _, t) = term(v, 4, cx)?;
    let (inv, d) = (n(v, 2, cx)?, n(v, 3, cx)?);
    need(inv > 0.0 && d > 0.0)?;
    let k = 1.0 - d * t;
    need(k > 0.0)?;
    out(inv / k)
}

pub(super) fn pricedisc(v: &[Val], cx: &Context<'_>) -> R {
    let (_, _, t) = term(v, 4, cx)?;
    let (d, red) = (n(v, 2, cx)?, n(v, 3, cx)?);
    need(d > 0.0 && red > 0.0)?;
    out(red - d * red * t)
}

pub(super) fn yielddisc(v: &[Val], cx: &Context<'_>) -> R {
    let (_, _, t) = term(v, 4, cx)?;
    let (pr, red) = (n(v, 2, cx)?, n(v, 3, cx)?);
    need(pr > 0.0 && red > 0.0)?;
    out((red - pr) / pr / t)
}

/// 発行日から満期・受渡日までと、受渡日から満期までの年数。
fn at_maturity(v: &[Val], cx: &Context<'_>) -> Result<[f64; 3], Error> {
    let (s, m, i) = (day(v, 0, cx)?, day(v, 1, cx)?, day(v, 2, cx)?);
    let b = basis(v, 5, cx)?;
    need(s < m && i <= s)?;
    // 1 年の日数は、発行日から受渡日までで決める
    let year = match b {
        1 => year_length(i, s, cx.sys)?,
        3 => 365.0,
        _ => 360.0,
    };
    let (all, past) = (between(i, m, b, cx)? / year, between(i, s, b, cx)? / year);
    Ok([all, past, all - past])
}

pub(super) fn pricemat(v: &[Val], cx: &Context<'_>) -> R {
    let [all, past, left] = at_maturity(v, cx)?;
    let (rate, yld) = (n(v, 3, cx)?, n(v, 4, cx)?);
    need(rate >= 0.0 && yld >= 0.0)?;
    out((100.0 + all * rate * 100.0) / (1.0 + left * yld) - past * rate * 100.0)
}

pub(super) fn yieldmat(v: &[Val], cx: &Context<'_>) -> R {
    let [all, past, left] = at_maturity(v, cx)?;
    let (rate, pr) = (n(v, 3, cx)?, n(v, 4, cx)?);
    need(rate >= 0.0 && pr > 0.0)?;
    let now = pr / 100.0 + past * rate;
    out((1.0 + all * rate - now) / now / left)
}

pub(super) fn accrintm(v: &[Val], cx: &Context<'_>) -> R {
    let (_, _, t) = term(v, 4, cx)?;
    let rate = n(v, 2, cx)?;
    let par = if matches!(v.get(3), None | Some(Val::Empty)) {
        1000.0
    } else {
        n(v, 3, cx)?
    };
    need(rate > 0.0 && par > 0.0)?;
    out(par * rate * t)
}

pub(super) fn accrint(v: &[Val], cx: &Context<'_>) -> R {
    let (i, first, s) = (day(v, 0, cx)?, day(v, 1, cx)?, day(v, 2, cx)?);
    let rate = n(v, 3, cx)?;
    let par = if matches!(v.get(4), None | Some(Val::Empty)) {
        1000.0
    } else {
        n(v, 4, cx)?
    };
    let freq = n(v, 5, cx)?.trunc();
    let b = basis(v, 6, cx)?;
    let from_issue = v.len() < 8 || n(v, 7, cx)? != 0.0;
    need(rate > 0.0 && par > 0.0 && matches!(freq as i64, 1 | 2 | 4) && i < s)?;
    let step = 12 / freq as i32;
    let back = month_steps(first, -step, cx.sys);
    let forward = month_steps(first, step, cx.sys);
    // 初回の利払日で終わる期間の日数（その後の半端な期間にも使う）
    let len = match b {
        1 => first - back(1)?,
        3 => 365.0 / freq,
        _ => 360.0 / freq,
    };
    let days = |a, z| between(a, z, b, cx);
    let part = |p: f64, q: f64| -> N { Ok(days(p, q)? / if b == 1 { q - p } else { len }) };
    let until = s.min(first);
    // 初回までの丸ごとの期間の数と、始めの半端な期間
    let (mut whole, mut t, mut k) = (0.0, 0.0, 0);
    let mut kept = 0.0;
    loop {
        let (q, p) = (back(k)?, back(k + 1)?);
        k += 1;
        let (lo, hi) = (i.max(p), until.min(q));
        if lo < hi {
            if lo == p && hi == q {
                whole += 1.0;
                if whole == 1.0 {
                    kept = part(p, q)?;
                }
            } else {
                t += days(lo, hi)? / if b == 1 { q - p } else { len };
            }
        }
        if p <= i {
            break;
        }
    }
    if !from_issue {
        // 初回の前の丸ごとの期間は 1 つだけ数える（Excel と同じ）
        t += kept;
        if s > first {
            t += days(first, s)? / len;
        }
    } else {
        t += whole;
        if s > first {
            let mut k = 0;
            while forward(k + 1)? <= s {
                k += 1;
            }
            t += f64::from(k) + days(forward(k)?, s)? / len;
        }
    }
    out(par * rate / freq * t)
}

/// 満期までの日数（1 年以内）。
fn bill(v: &[Val], cx: &Context<'_>) -> N {
    let (s, m) = (day(v, 0, cx)?, day(v, 1, cx)?);
    need(s < m && m <= month_after(s, 12, cx.sys)?)?;
    Ok(m - s)
}

pub(super) fn tbillprice(v: &[Val], cx: &Context<'_>) -> R {
    let (d, r) = (bill(v, cx)?, n(v, 2, cx)?);
    need(r > 0.0)?;
    let p = 100.0 * (1.0 - r * d / 360.0);
    need(p > 0.0)?;
    out(p)
}

pub(super) fn tbillyield(v: &[Val], cx: &Context<'_>) -> R {
    let (d, p) = (bill(v, cx)?, n(v, 2, cx)?);
    need(p > 0.0)?;
    out((100.0 - p) / p * 360.0 / d)
}

pub(super) fn tbilleq(v: &[Val], cx: &Context<'_>) -> R {
    let (d, r) = (bill(v, cx)?, n(v, 2, cx)?);
    need(r > 0.0)?;
    if d <= 182.0 {
        return out(365.0 * r / (360.0 - r * d));
    }
    // 半年を超えれば、半年の複利の利回り
    let p = 1.0 - r * d / 360.0;
    need(p > 0.0)?;
    let y = if d == 366.0 { 366.0 } else { 365.0 };
    let t = d / y;
    out(((t * t - (2.0 * t - 1.0) * (1.0 - 1.0 / p)).sqrt() - t) / (t - 0.5))
}

// ---- 減価償却 --------------------------------------------------------------------------

pub(super) fn syd(v: &[Val], cx: &Context<'_>) -> R {
    let (cost, salvage, life, per) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?, n(v, 3, cx)?);
    need(life > 0.0 && per >= 1.0 && per <= life && salvage >= 0.0)?;
    out((cost - salvage) * (life - per + 1.0) * 2.0 / (life * (life + 1.0)))
}

pub(super) fn db(v: &[Val], cx: &Context<'_>) -> R {
    let (cost, salvage) = (n(v, 0, cx)?, n(v, 1, cx)?);
    let (life, per) = (n(v, 2, cx)?.trunc(), n(v, 3, cx)?.trunc());
    let month = n_or(v, 4, 12.0, cx)?.trunc();
    need(
        cost >= 0.0 && salvage >= 0.0 && life > 0.0 && per > 0.0 && (1.0..=12.0).contains(&month),
    )?;
    need(per <= life + f64::from(u8::from(month < 12.0)))?;
    if cost == 0.0 {
        return out(0.0);
    }
    let rate = round_to(1.0 - (salvage / cost).powf(1.0 / life), 3, Rounding::HalfUp);
    let first = cost * rate * month / 12.0;
    if per == 1.0 {
        return out(first);
    }
    let rest = (cost - first) * (1.0 - rate).powf(per - 2.0);
    out(if per == life + 1.0 {
        rest * rate * (12.0 - month) / 12.0
    } else {
        rest * rate
    })
}

/// 定率法（残存価額で止める）の `per` 期の償却費。
fn declining(cost: f64, salvage: f64, life: f64, per: f64, factor: f64) -> f64 {
    let rate = (factor / life).min(1.0);
    let at = |p: f64| {
        if rate == 1.0 {
            if p <= 0.0 { cost } else { 0.0 }
        } else {
            cost * (1.0 - rate).powf(p)
        }
    };
    (at(per - 1.0) - at(per).max(salvage)).max(0.0)
}

pub(super) fn ddb(v: &[Val], cx: &Context<'_>) -> R {
    let (cost, salvage, life, per) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?, n(v, 3, cx)?);
    let factor = n_or(v, 4, 2.0, cx)?;
    need(cost >= 0.0 && salvage >= 0.0 && life > 0.0 && per > 0.0 && per <= life && factor > 0.0)?;
    out(declining(cost, salvage, life, per.max(1.0), factor))
}

pub(super) fn vdb(v: &[Val], cx: &Context<'_>) -> R {
    let (cost, salvage, life) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    let (start, end) = (n(v, 3, cx)?, n(v, 4, cx)?);
    let factor = if v.len() > 5 { n(v, 5, cx)? } else { 2.0 };
    let no_switch = n_or(v, 6, 0.0, cx)? != 0.0;
    need(cost >= 0.0 && salvage >= 0.0 && life > 0.0 && factor >= 0.0)?;
    need(0.0 <= start && start <= end && end <= life && life <= 1e6)?;
    if no_switch {
        let total = |p: f64| {
            let (mut t, mut k) = (0.0, 0.0);
            while k < p {
                t += declining(cost, salvage, life, k + 1.0, factor) * (p - k).min(1.0);
                k += 1.0;
            }
            t
        };
        return out(total(end) - total(start));
    }
    // `p` 期までの償却費の合計。定額法のほうが多くなれば切り替える
    let total = |cost: f64, years: f64, p: f64| {
        let (mut t, mut k) = (0.0, 0.0);
        while k < p {
            let left = (cost - salvage - t).max(0.0);
            let x = ((cost - t) * (factor / life).min(1.0))
                .min(left)
                .max(left / (years - k));
            t += (x * (p - k).min(1.0)).min(left);
            k += 1.0;
        }
        t
    };
    // 始まりの半端な分を先に償却し、残りの年数で数え直す
    let part = start.fract();
    let cost = cost - total(cost, life, part);
    let years = life - part;
    out(total(cost, years, end - part) - total(cost, years, start - part))
}

/// `AMORLINC`・`AMORDEGRC` の引数（取得価額・残存価額・期・率・1 期目の年数）。
fn amor(v: &[Val], cx: &Context<'_>) -> Result<[f64; 5], Error> {
    let (cost, bought, first) = (n(v, 0, cx)?, day(v, 1, cx)?, day(v, 2, cx)?);
    let (salvage, per, rate) = (n(v, 3, cx)?, n(v, 4, cx)?.trunc(), n(v, 5, cx)?);
    let b = basis(v, 6, cx)?;
    need(
        b != 2
            && cost > 0.0
            && salvage >= 0.0
            && salvage <= cost
            && per >= 0.0
            && rate > 0.0
            && bought <= first,
    )?;
    Ok([
        cost,
        salvage,
        per,
        rate,
        year_fraction(bought, first, b, cx.sys)?,
    ])
}

pub(super) fn amorlinc(v: &[Val], cx: &Context<'_>) -> R {
    let [cost, salvage, per, rate, t] = amor(v, cx)?;
    let one = cost * rate;
    let first = if t == 0.0 { one } else { one * t };
    let all = cost - salvage;
    if per == 0.0 {
        return out(first.min(all));
    }
    out((all - first - one * (per - 1.0)).clamp(0.0, one))
}

pub(super) fn amordegrc(v: &[Val], cx: &Context<'_>) -> R {
    let [cost, salvage, per, rate, t] = amor(v, cx)?;
    let life = 1.0 / rate;
    need(life > 2.0)?;
    let coef = if life < 5.0 {
        1.5
    } else if life <= 6.0 {
        2.0
    } else {
        2.5
    };
    let rate = rate * coef;
    let last = if t == 0.0 {
        life.ceil() - 1.0
    } else {
        life.ceil()
    };
    let mut book = cost;
    let mut k = 0.0;
    loop {
        // 終わりの 2 期は、残りの半分ずつ
        let now = if k == 0.0 {
            rate * cost * if t == 0.0 { 1.0 } else { t }
        } else if book < salvage || k >= last {
            0.0
        } else if k == last - 1.0 {
            book
        } else if k == last - 2.0 {
            book * 0.5
        } else {
            rate * book
        };
        if k >= per || now == 0.0 {
            return out(round_to(now, 0, Rounding::HalfUp));
        }
        book -= now;
        k += 1.0;
    }
}

// ---- 利率・累計 ------------------------------------------------------------------------

pub(super) fn effect(v: &[Val], cx: &Context<'_>) -> R {
    let (r, k) = (n(v, 0, cx)?, n(v, 1, cx)?.trunc());
    need(r > 0.0 && k >= 1.0)?;
    out((1.0 + r / k).powf(k) - 1.0)
}

pub(super) fn nominal(v: &[Val], cx: &Context<'_>) -> R {
    let (r, k) = (n(v, 0, cx)?, n(v, 1, cx)?.trunc());
    need(r > 0.0 && k >= 1.0)?;
    out(((1.0 + r).powf(1.0 / k) - 1.0) * k)
}

pub(super) fn pduration(v: &[Val], cx: &Context<'_>) -> R {
    let (r, pv, fv) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    need(r > 0.0 && pv > 0.0 && fv > 0.0)?;
    out((fv.ln() - pv.ln()) / (1.0 + r).ln())
}

pub(super) fn rri(v: &[Val], cx: &Context<'_>) -> R {
    let (k, pv, fv) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    need(k > 0.0 && pv != 0.0 && fv / pv >= 0.0)?;
    out((fv / pv).powf(1.0 / k) - 1.0)
}

pub(super) fn ispmt(v: &[Val], cx: &Context<'_>) -> R {
    let (r, per, nper, pv) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?, n(v, 3, cx)?);
    if nper == 0.0 {
        return Err(Error::Div0);
    }
    out(-pv * r * (1.0 - per / nper))
}

/// 分数の分母の桁に合わせる倍率。
fn dollar(v: &[Val], cx: &Context<'_>) -> Result<(f64, f64, f64), Error> {
    let (x, f) = (n(v, 0, cx)?, n(v, 1, cx)?.trunc());
    need(f >= 0.0)?;
    if f == 0.0 {
        return Err(Error::Div0);
    }
    Ok((x, f, 10f64.powf(f.log10().ceil())))
}

pub(super) fn dollarde(v: &[Val], cx: &Context<'_>) -> R {
    let (x, f, p) = dollar(v, cx)?;
    out(x.trunc() + x.fract() * p / f)
}

pub(super) fn dollarfr(v: &[Val], cx: &Context<'_>) -> R {
    let (x, f, p) = dollar(v, cx)?;
    out(x.trunc() + x.fract() * f / p)
}

fn cumulative(v: &[Val], cx: &Context<'_>) -> Result<(f64, f64), Error> {
    let (rate, nper, pv) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    let (a, b, due) = (n(v, 3, cx)?, n(v, 4, cx)?, n(v, 5, cx)?);
    need(rate > 0.0 && nper > 0.0 && pv > 0.0)?;
    need(a >= 1.0 && a <= b && b <= nper && (due == 0.0 || due == 1.0) && b < 1e7)?;
    let pmt = pmt_of(rate, nper, pv, 0.0, due)?;
    let (mut k, mut interest, mut count) = (a.ceil(), 0.0, 0.0);
    while k <= b {
        interest += if due == 1.0 {
            if k == 1.0 {
                0.0
            } else {
                (fv_of(rate, k - 2.0, pmt, pv, 1.0) - pmt) * rate
            }
        } else {
            fv_of(rate, k - 1.0, pmt, pv, 0.0) * rate
        };
        count += 1.0;
        k += 1.0;
    }
    Ok((interest, pmt * count - interest))
}

pub(super) fn cumipmt(v: &[Val], cx: &Context<'_>) -> R {
    out(cumulative(v, cx)?.0)
}

pub(super) fn cumprinc(v: &[Val], cx: &Context<'_>) -> R {
    out(cumulative(v, cx)?.1)
}

pub(super) fn fvschedule(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let mut x = num(&eval(&args[0], cx), cx.sys)?;
        for r in &matrix(&args[1], cx)?.data {
            x *= 1.0
                + match r {
                    Val::Num(r) => *r,
                    Val::Empty => 0.0,
                    Val::Err(e) => return Err(*e),
                    _ => return Err(Error::Value),
                };
        }
        out(x)
    };
    done(go())
}

pub(super) fn mirr(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let v = ordered(&args[..1], cx)?;
        let (fin, re) = (
            num(&eval(&args[1], cx), cx.sys)?,
            num(&eval(&args[2], cx), cx.sys)?,
        );
        let k = v.len() as f64;
        let npv = |r: f64, pos: bool| {
            v.iter().rev().fold(0.0, |a, x| {
                (a + if (*x > 0.0) == pos { *x } else { 0.0 }) / (1.0 + r)
            })
        };
        let (gain, loss) = (npv(re, true), npv(fin, false));
        if gain == 0.0 || loss == 0.0 || k < 2.0 {
            return Err(Error::Div0);
        }
        out((-gain * (1.0 + re).powf(k) / (loss * (1.0 + fin))).powf(1.0 / (k - 1.0)) - 1.0)
    };
    done(go())
}

/// 金額と、最初の日からの日数。
fn flows(v: &Expr, d: &Expr, cx: &Context<'_>) -> Result<Vec<(f64, f64)>, Error> {
    let read = |e: &Expr| -> Result<Vec<f64>, Error> {
        matrix(e, cx)?
            .data
            .iter()
            .map(|x| match x {
                Val::Num(x) => Ok(*x),
                Val::Err(e) => Err(*e),
                _ => Err(Error::Value),
            })
            .collect()
    };
    let (v, d) = (read(v)?, read(d)?);
    let first = d[0].trunc();
    need(v.len() == d.len() && d.iter().all(|x| x.trunc() >= first && *x >= 0.0))?;
    Ok(v.into_iter()
        .zip(d.iter().map(|x| x.trunc() - first))
        .collect())
}

fn xnpv_of(f: &[(f64, f64)], rate: f64) -> f64 {
    f.iter()
        .map(|(v, d)| v / (1.0 + rate).powf(d / 365.0))
        .sum()
}

pub(super) fn xnpv(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let rate = num(&eval(&args[0], cx), cx.sys)?;
        let f = flows(&args[1], &args[2], cx)?;
        need(rate > 0.0)?;
        out(xnpv_of(&f, rate))
    };
    done(go())
}

pub(super) fn xirr(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let f = flows(&args[0], &args[1], cx)?;
        let guess = opt_num(args, 2, 0.1, cx)?;
        need(f.iter().any(|x| x.0 > 0.0) && f.iter().any(|x| x.0 < 0.0) && guess > -1.0)?;
        out(solve(&|r| xnpv_of(&f, r), guess)?)
    };
    done(go())
}

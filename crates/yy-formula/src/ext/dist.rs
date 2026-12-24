//! 確率分布と検定の関数。
//!
//! 不完全ガンマ関数・不完全ベータ関数を、級数と連分数で求める。上側の確率は引き算をせずに求めるので、
//! 端の小さい確率も桁落ちしない。逆関数は分布の関数を二分法で解く。

use std::f64::consts::PI;

use super::{done, matrix, n, n_or, need};
use crate::eval::{Context, eval, num};
use crate::func::{numbers, opt_num};
use crate::parse::Expr;
use crate::{Error, Val};

type R = Result<Val, Error>;
type N = Result<f64, Error>;

const LN_SQRT_2PI: f64 = 0.918_938_533_204_672_8;

/// ガンマ関数の対数（`x > 0`）。
fn ln_gamma(x: f64) -> f64 {
    if x == 1.0 || x == 2.0 {
        return 0.0;
    }
    let (mut x, mut p) = (x, 1.0);
    while x < 15.0 {
        p *= x;
        x += 1.0;
    }
    let y = 1.0 / (x * x);
    let s = (1.0 / 12.0
        - y * (1.0 / 360.0
            - y * (1.0 / 1260.0
                - y * (1.0 / 1680.0 - y * (1.0 / 1188.0 - y * 691.0 / 360_360.0)))))
        / x;
    (x - 0.5) * x.ln() - x + LN_SQRT_2PI + s - p.ln()
}

fn gamma_fn(x: f64) -> N {
    if x == x.floor() && x <= 0.0 {
        return Err(Error::Num);
    }
    if x < 0.5 {
        return Ok(PI / ((PI * x).sin() * gamma_fn(1.0 - x)?));
    }
    if x == x.floor() && x < 172.0 {
        return Ok((2..x as u64).fold(1.0, |a, k| a * k as f64));
    }
    Ok(ln_gamma(x).exp())
}

/// `x^a e^-x / Γ(a+1)`（`a` が大きいときも桁落ちしにくい形）。
fn poisson_term(a: f64, x: f64) -> f64 {
    if x == 0.0 {
        return if a == 0.0 { 1.0 } else { 0.0 };
    }
    if a < 30.0 {
        return (a * x.ln() - x - ln_gamma(a + 1.0)).exp();
    }
    // a ln(x/a) + a - x を、x が a に近いときも正確に
    let d = (x - a) / a;
    let dev = if d.abs() < 0.1 {
        let mut s = 0.0;
        let mut p = -d;
        for k in 2..60 {
            p *= -d;
            s -= p / f64::from(k);
            if p.abs() < 1e-18 {
                break;
            }
        }
        s * a
    } else {
        a * (x / a).ln() + a - x
    };
    let y = 1.0 / (a * a);
    let st = (1.0 / 12.0 - y * (1.0 / 360.0 - y * (1.0 / 1260.0 - y / 1680.0))) / a;
    (dev - st).exp() / (2.0 * PI * a).sqrt()
}

/// 正則化した不完全ガンマ関数（下側・上側）。
pub(super) fn gamma_pq(a: f64, x: f64) -> (f64, f64) {
    if x <= 0.0 {
        return (0.0, 1.0);
    }
    if x.is_infinite() {
        return (1.0, 0.0);
    }
    let front = poisson_term(a, x);
    if x < a + 1.0 {
        let (mut t, mut s, mut k) = (1.0, 1.0, a);
        for _ in 0..100_000 {
            k += 1.0;
            t *= x / k;
            s += t;
            if t < s * 1e-17 {
                break;
            }
        }
        let p = (front * s).min(1.0);
        (p, 1.0 - p)
    } else {
        let tiny = 1e-300;
        let mut b = x + 1.0 - a;
        let mut c = 1.0 / tiny;
        let mut d = 1.0 / b;
        let mut h = d;
        for i in 1..100_000 {
            let an = -f64::from(i) * (f64::from(i) - a);
            b += 2.0;
            d = an * d + b;
            if d.abs() < tiny {
                d = tiny;
            }
            c = b + an / c;
            if c.abs() < tiny {
                c = tiny;
            }
            d = 1.0 / d;
            let del = d * c;
            h *= del;
            if (del - 1.0).abs() < 1e-16 {
                break;
            }
        }
        let q = (front * a * h).min(1.0);
        (1.0 - q, q)
    }
}

/// `n!/(k!(n-k)!) p^k q^(n-k)` を実数の `n`・`k` に広げたもの。
fn binom_term(k: f64, n: f64, p: f64, q: f64) -> f64 {
    if p == 0.0 {
        return if k == 0.0 { 1.0 } else { 0.0 };
    }
    if q == 0.0 {
        return if k == n { 1.0 } else { 0.0 };
    }
    if k == 0.0 {
        return (n * log_of(q, p)).exp();
    }
    if k == n {
        return (n * log_of(p, q)).exp();
    }
    (ln_gamma(n + 1.0) - ln_gamma(k + 1.0) - ln_gamma(n - k + 1.0)
        + k * log_of(p, q)
        + (n - k) * log_of(q, p))
    .exp()
}

/// `ln(p)`（`p = 1 - q` で `q` が小さいときも正確に）。
fn log_of(p: f64, q: f64) -> f64 {
    if q < 0.5 { (-q).ln_1p() } else { p.ln() }
}

/// 正則化した不完全ベータ関数（下側・上側）。`y = 1 - x`。
fn beta_pq(a: f64, b: f64, x: f64, y: f64) -> (f64, f64) {
    if x <= 0.0 {
        return (0.0, 1.0);
    }
    if y <= 0.0 {
        return (1.0, 0.0);
    }
    if x > (a + 1.0) / (a + b + 2.0) {
        let (p, q) = beta_low(b, a, y, x);
        return (q, p);
    }
    beta_low(a, b, x, y)
}

fn beta_low(a: f64, b: f64, x: f64, y: f64) -> (f64, f64) {
    let front = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * log_of(x, y) + b * log_of(y, x))
        .exp()
        / a;
    let tiny = 1e-300;
    let mut c = 1.0;
    let mut d = 1.0 - (a + b) * x / (a + 1.0);
    if d.abs() < tiny {
        d = tiny;
    }
    d = 1.0 / d;
    let mut h = d;
    for m in 1..100_000 {
        let m = f64::from(m);
        for an in [
            m * (b - m) * x / ((a + 2.0 * m - 1.0) * (a + 2.0 * m)),
            -(a + m) * (a + b + m) * x / ((a + 2.0 * m) * (a + 2.0 * m + 1.0)),
        ] {
            d = 1.0 + an * d;
            if d.abs() < tiny {
                d = tiny;
            }
            c = 1.0 + an / c;
            if c.abs() < tiny {
                c = tiny;
            }
            d = 1.0 / d;
            h *= d * c;
        }
        if (d * c - 1.0).abs() < 1e-16 {
            break;
        }
    }
    let p = (front * h).min(1.0);
    (p, 1.0 - p)
}

/// 標準正規分布の密度・下側の確率。
fn phi_of(z: f64) -> f64 {
    (-z * z / 2.0 - LN_SQRT_2PI).exp()
}

fn normal(z: f64) -> f64 {
    let (p, q) = gamma_pq(0.5, z * z / 2.0);
    if z < 0.0 { q / 2.0 } else { 0.5 + p / 2.0 }
}

fn normal_inv(p: f64) -> N {
    if p <= 0.0 || p >= 1.0 {
        return Err(Error::Num);
    }
    if p == 0.5 {
        return Ok(0.0);
    }
    let low = p.min(1.0 - p);
    let z = invert(&|z| -normal(-z), -low, 0.0, 40.0);
    // 端の小さい確率は、差で詰める
    let mut z = z;
    for _ in 0..50 {
        let d = (normal(-z) - low) / phi_of(z);
        z += d / (1.0 - d * z / 2.0);
        if d.abs() < 1e-16 * z.abs().max(1.0) {
            break;
        }
    }
    Ok(if p < 0.5 { -z } else { z })
}

/// 増える関数 `f(x) = y` を `lo..hi` で解く。
fn invert(f: &dyn Fn(f64) -> f64, y: f64, lo: f64, hi: f64) -> f64 {
    let (mut a, mut b) = (lo, hi);
    for _ in 0..2000 {
        // 大きさの違う範囲は、比の真ん中で分ける
        let m = if a > 0.0 && b / a > 4.0 {
            (a * b).sqrt()
        } else if a == 0.0 && b > 1e-300 && f(b / 1024.0) >= y {
            b / 1024.0
        } else {
            a + (b - a) / 2.0
        };
        if m <= a || m >= b {
            break;
        }
        if f(m) < y {
            a = m;
        } else {
            b = m;
        }
    }
    b
}

/// 0 以上の分布の逆関数（上の端を倍々に広げる）。`upper` なら上側の確率から。
fn invert_tail(pq: &dyn Fn(f64) -> (f64, f64), p: f64, upper: bool) -> N {
    let f = |x: f64| {
        let (l, u) = pq(x);
        if upper { -u } else { l }
    };
    let y = if upper { -p } else { p };
    let mut hi = 1.0;
    while f(hi) < y {
        hi *= 2.0;
        if hi > 1e300 {
            return Err(Error::Num);
        }
    }
    Ok(invert(&f, y, 0.0, hi))
}

fn flag(v: &[Val], i: usize) -> Result<bool, Error> {
    crate::func::truth(v.get(i).unwrap_or(&Val::Empty))
}

fn out(x: f64) -> R {
    Ok(Val::Num(x))
}

// ---- 正規分布 --------------------------------------------------------------------------

pub(super) fn norm_dist(v: &[Val], cx: &Context<'_>) -> R {
    let (x, m, s) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    need(s > 0.0)?;
    let z = (x - m) / s;
    out(if flag(v, 3)? {
        normal(z)
    } else {
        phi_of(z) / s
    })
}

pub(super) fn norm_inv(v: &[Val], cx: &Context<'_>) -> R {
    let (p, m, s) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    need(s > 0.0)?;
    out(normal_inv(p)? * s + m)
}

pub(super) fn norm_s_dist(v: &[Val], cx: &Context<'_>) -> R {
    let z = n(v, 0, cx)?;
    out(if v.len() < 2 || flag(v, 1)? {
        normal(z)
    } else {
        phi_of(z)
    })
}

pub(super) fn norm_s_inv(v: &[Val], cx: &Context<'_>) -> R {
    out(normal_inv(n(v, 0, cx)?)?)
}

pub(super) fn phi(v: &[Val], cx: &Context<'_>) -> R {
    out(phi_of(n(v, 0, cx)?))
}

pub(super) fn gauss(v: &[Val], cx: &Context<'_>) -> R {
    let z = n(v, 0, cx)?;
    let p = gamma_pq(0.5, z * z / 2.0).0 / 2.0;
    out(if z < 0.0 { -p } else { p })
}

pub(super) fn standardize(v: &[Val], cx: &Context<'_>) -> R {
    let s = n(v, 2, cx)?;
    need(s > 0.0)?;
    out((n(v, 0, cx)? - n(v, 1, cx)?) / s)
}

pub(super) fn lognorm_dist(v: &[Val], cx: &Context<'_>) -> R {
    let (x, m, s) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    need(x > 0.0 && s > 0.0)?;
    let z = (x.ln() - m) / s;
    out(if v.len() < 4 || flag(v, 3)? {
        normal(z)
    } else {
        phi_of(z) / (s * x)
    })
}

pub(super) fn lognorm_inv(v: &[Val], cx: &Context<'_>) -> R {
    let (p, m, s) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    need(s > 0.0)?;
    out((normal_inv(p)? * s + m).exp())
}

pub(super) fn confidence(v: &[Val], cx: &Context<'_>) -> R {
    let (a, s, k) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?.trunc());
    need(a > 0.0 && a < 1.0 && s > 0.0 && k >= 1.0)?;
    // Excel は 1 に近い側から求める（ごく小さい α で差が出る）
    out(normal_inv(1.0 - a / 2.0)? * s / k.sqrt())
}

pub(super) fn confidence_t(v: &[Val], cx: &Context<'_>) -> R {
    let (a, s, k) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?.trunc());
    need(a > 0.0 && a < 1.0 && s > 0.0 && k >= 1.0)?;
    if k == 1.0 {
        return Err(Error::Div0);
    }
    out(t_inv_2(a, k - 1.0)? * s / k.sqrt())
}

// ---- ガンマ分布・カイ 2 乗分布 -----------------------------------------------------------

pub(super) fn gamma(v: &[Val], cx: &Context<'_>) -> R {
    out(gamma_fn(n(v, 0, cx)?)?)
}

pub(super) fn gammaln(v: &[Val], cx: &Context<'_>) -> R {
    let x = n(v, 0, cx)?;
    need(x > 0.0)?;
    out(ln_gamma(x))
}

/// ガンマ分布の密度。
fn gamma_density(x: f64, a: f64, b: f64) -> N {
    let y = x / b;
    if x == 0.0 {
        return match a.partial_cmp(&1.0) {
            Some(std::cmp::Ordering::Greater) => Ok(0.0),
            _ => Err(Error::Num),
        };
    }
    Ok(poisson_term(a, y) * a / (y * b))
}

pub(super) fn gamma_dist(v: &[Val], cx: &Context<'_>) -> R {
    let (x, a, b) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    need(x >= 0.0 && a > 0.0 && b > 0.0)?;
    out(if flag(v, 3)? {
        gamma_pq(a, x / b).0
    } else {
        gamma_density(x, a, b)?
    })
}

pub(super) fn gamma_inv(v: &[Val], cx: &Context<'_>) -> R {
    let (p, a, b) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    need((0.0..1.0).contains(&p) && a > 0.0 && b > 0.0)?;
    if p == 0.0 {
        return out(0.0);
    }
    let (p, upper) = if p > 0.5 { (1.0 - p, true) } else { (p, false) };
    out(invert_tail(&|x| gamma_pq(a, x), p, upper)? * b)
}

/// 自由度（1 〜 10^10 の整数）。
fn df(v: &[Val], i: usize, cx: &Context<'_>) -> N {
    let k = n(v, i, cx)?.trunc();
    need((1.0..=1e10).contains(&k))?;
    Ok(k)
}

pub(super) fn chisq_dist(v: &[Val], cx: &Context<'_>) -> R {
    let (x, k) = (n(v, 0, cx)?, df(v, 1, cx)?);
    need(x >= 0.0)?;
    out(if flag(v, 2)? {
        gamma_pq(k / 2.0, x / 2.0).0
    } else if x == 0.0 && k == 2.0 {
        0.5
    } else {
        gamma_density(x, k / 2.0, 2.0)?
    })
}

pub(super) fn chisq_dist_rt(v: &[Val], cx: &Context<'_>) -> R {
    let (x, k) = (n(v, 0, cx)?, df(v, 1, cx)?);
    need(x >= 0.0)?;
    out(gamma_pq(k / 2.0, x / 2.0).1)
}

/// 下側の確率が `p` になるカイ 2 乗の値（1 に近い `p` は、桁落ちのない上側から求める）。
fn chisq_inverse(p: f64, k: f64) -> N {
    let (p, upper) = if p > 0.5 { (1.0 - p, true) } else { (p, false) };
    Ok(invert_tail(&|x| gamma_pq(k / 2.0, x), p, upper)? * 2.0)
}

pub(super) fn chisq_inv(v: &[Val], cx: &Context<'_>) -> R {
    let (p, k) = (n(v, 0, cx)?, df(v, 1, cx)?);
    need((0.0..1.0).contains(&p))?;
    if p == 0.0 {
        return out(0.0);
    }
    out(chisq_inverse(p, k)?)
}

pub(super) fn chisq_inv_rt(v: &[Val], cx: &Context<'_>) -> R {
    let (p, k) = (n(v, 0, cx)?, df(v, 1, cx)?);
    need(p > 0.0 && p <= 1.0)?;
    if p == 1.0 {
        return out(0.0);
    }
    if k == 1.0 {
        // Excel は自由度 1 だけ下側の確率に直して求める（ごく小さい確率で差が出る）
        need(1.0 - p < 1.0)?;
        return out(chisq_inverse(1.0 - p, k)?);
    }
    out(invert_tail(&|x| gamma_pq(k / 2.0, x), p, true)? * 2.0)
}

pub(super) fn expon_dist(v: &[Val], cx: &Context<'_>) -> R {
    let (x, l) = (n(v, 0, cx)?, n(v, 1, cx)?);
    need(x >= 0.0 && l > 0.0)?;
    out(if flag(v, 2)? {
        -(-l * x).exp_m1()
    } else {
        l * (-l * x).exp()
    })
}

pub(super) fn weibull(v: &[Val], cx: &Context<'_>) -> R {
    let (x, a, b) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    need(x >= 0.0 && a > 0.0 && b > 0.0)?;
    let t = (x / b).powf(a);
    out(if flag(v, 3)? {
        -(-t).exp_m1()
    } else if x == 0.0 {
        0.0
    } else {
        a / b * (x / b).powf(a - 1.0) * (-t).exp()
    })
}

// ---- ベータ分布・t 分布・F 分布 -----------------------------------------------------------

/// `BETA.DIST`（`cum` の引数がある）・`BETADIST`。
fn beta(v: &[Val], cx: &Context<'_>, at: usize, density: bool) -> R {
    let (x, a, b) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    let (lo, hi) = (n_or(v, at, 0.0, cx)?, n_or(v, at + 1, 1.0, cx)?);
    need(a > 0.0 && b > 0.0 && lo != hi && (lo..=hi).contains(&x))?;
    let w = hi - lo;
    let (t, u) = ((x - lo) / w, (hi - x) / w);
    if !density {
        return out(beta_pq(a, b, t, u).0);
    }
    // Excel は下限・上限を指定しても、もとの x が 0・1 のところで確かめる
    if (x == 0.0 && a <= 1.0) || (x == 1.0 && b <= 1.0) {
        return Err(Error::Num);
    }
    if t == 0.0 || u == 0.0 {
        return out(0.0);
    }
    let c = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b)).exp();
    out(c * t.powf(a - 1.0) * u.powf(b - 1.0) / w)
}

pub(super) fn beta_dist(v: &[Val], cx: &Context<'_>) -> R {
    beta(v, cx, 4, !flag(v, 3)?)
}

pub(super) fn betadist(v: &[Val], cx: &Context<'_>) -> R {
    beta(v, cx, 3, false)
}

/// 不完全ベータ関数の逆（`x` と `1 - x`。1 に近い側でも桁落ちしない）。
fn beta_inverse(p: f64, upper: bool, a: f64, b: f64) -> (f64, f64) {
    let half = beta_pq(a, b, 0.5, 0.5);
    let small = if upper { half.1 <= p } else { half.0 >= p };
    let x = invert(
        &|x| {
            let (l, u) = if small {
                beta_pq(a, b, x, 1.0 - x)
            } else {
                beta_pq(a, b, 1.0 - x, x)
            };
            match (small, upper) {
                (true, false) => l,
                (true, true) => -u,
                (false, false) => -l,
                (false, true) => u,
            }
        },
        if small == upper { -p } else { p },
        0.0,
        0.5,
    );
    if small { (x, 1.0 - x) } else { (1.0 - x, x) }
}

pub(super) fn beta_inv(v: &[Val], cx: &Context<'_>) -> R {
    let (p, a, b) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    let (lo, hi) = (n_or(v, 3, 0.0, cx)?, n_or(v, 4, 1.0, cx)?);
    need(a > 0.0 && b > 0.0 && p > 0.0 && p < 1.0 && lo < hi)?;
    out(lo + beta_inverse(p, false, a, b).0 * (hi - lo))
}

/// t 分布の片側（`x >= 0` の上側）の確率。
fn t_tail(x: f64, k: f64) -> f64 {
    let d = k + x * x;
    beta_pq(k / 2.0, 0.5, k / d, x * x / d).0 / 2.0
}

fn t_cdf(x: f64, k: f64) -> f64 {
    if x < 0.0 {
        t_tail(-x, k)
    } else {
        let d = k + x * x;
        0.5 + beta_pq(0.5, k / 2.0, x * x / d, k / d).0 / 2.0
    }
}

/// 両側の確率が `p` になる t（1 を超える `p` は、Excel と同じく負の側に続く）。
fn t_inv_2(p: f64, k: f64) -> N {
    if k == 1.0 {
        need((0.0..2.0).contains(&p))?;
        if p == 0.0 {
            return Err(Error::Div0);
        }
        let (s, c) = super::trig::sin_cos_pi(p / 2.0);
        return Ok(if p == 1.0 { 0.0 } else { c / s });
    }
    if p > 1.0 && p < 2.0 {
        return Ok(-t_inv_2(2.0 - p, k)?);
    }
    need(p > 0.0 && p <= 1.0)?;
    let (x, y) = beta_inverse(p, false, k / 2.0, 0.5);
    Ok((k * y / x).sqrt())
}

pub(super) fn t_dist(v: &[Val], cx: &Context<'_>) -> R {
    let (x, k) = (n(v, 0, cx)?, n(v, 1, cx)?.trunc());
    let cum = flag(v, 2)?;
    if !cum && (k == 0.0 || x * x == -k) {
        return Err(Error::Div0);
    }
    let k = df(v, 1, cx)?;
    out(if cum {
        t_cdf(x, k)
    } else {
        (ln_gamma((k + 1.0) / 2.0)
            - ln_gamma(k / 2.0)
            - (k * PI).ln() / 2.0
            - (k + 1.0) / 2.0 * (x * x / k).ln_1p())
        .exp()
    })
}

pub(super) fn t_dist_rt(v: &[Val], cx: &Context<'_>) -> R {
    let (x, k) = (n(v, 0, cx)?, df(v, 1, cx)?);
    out(t_cdf(-x, k))
}

pub(super) fn t_dist_2t(v: &[Val], cx: &Context<'_>) -> R {
    let (x, k) = (n(v, 0, cx)?, df(v, 1, cx)?);
    need(x >= 0.0)?;
    out(t_tail(x, k) * 2.0)
}

pub(super) fn tdist(v: &[Val], cx: &Context<'_>) -> R {
    let (x, k, t) = (n(v, 0, cx)?, df(v, 1, cx)?, n(v, 2, cx)?.trunc());
    need(x >= 0.0 && (t == 1.0 || t == 2.0))?;
    out(t_tail(x, k) * t)
}

pub(super) fn t_inv(v: &[Val], cx: &Context<'_>) -> R {
    let (p, k) = (n(v, 0, cx)?, df(v, 1, cx)?);
    if p == 0.0 && k == 1.0 {
        return Err(Error::Div0);
    }
    need(p > 0.0 && p < 1.0)?;
    if p == 0.5 {
        return out(0.0);
    }
    let t = t_inv_2(2.0 * p.min(1.0 - p), k)?;
    out(if p < 0.5 { -t } else { t })
}

pub(super) fn t_inv_2t(v: &[Val], cx: &Context<'_>) -> R {
    let (p, k) = (n(v, 0, cx)?, df(v, 1, cx)?);
    out(t_inv_2(p, k)?)
}

/// F 分布の下側・上側の確率。
fn f_pq(x: f64, a: f64, b: f64) -> (f64, f64) {
    let d = a * x + b;
    beta_pq(a / 2.0, b / 2.0, a * x / d, b / d)
}

pub(super) fn f_dist(v: &[Val], cx: &Context<'_>) -> R {
    let (x, a, b) = (n(v, 0, cx)?, df(v, 1, cx)?, df(v, 2, cx)?);
    need(x >= 0.0)?;
    if flag(v, 3)? {
        return out(f_pq(x, a, b).0);
    }
    if x == 0.0 {
        return match a {
            1.0 => Err(Error::Num),
            2.0 => out(1.0),
            _ => out(0.0),
        };
    }
    out(
        (ln_gamma((a + b) / 2.0) - ln_gamma(a / 2.0) - ln_gamma(b / 2.0)
            + a / 2.0 * (a / b).ln()
            + (a / 2.0 - 1.0) * x.ln()
            - (a + b) / 2.0 * (a * x / b).ln_1p())
        .exp(),
    )
}

pub(super) fn f_dist_rt(v: &[Val], cx: &Context<'_>) -> R {
    let (x, a, b) = (n(v, 0, cx)?, df(v, 1, cx)?, df(v, 2, cx)?);
    need(x >= 0.0)?;
    out(f_pq(x, a, b).1)
}

fn f_inverse(p: f64, a: f64, b: f64, upper: bool) -> R {
    need((0.0..=1.0).contains(&p))?;
    if p == if upper { 1.0 } else { 0.0 } {
        return out(0.0);
    }
    if p == if upper { 0.0 } else { 1.0 } {
        return Err(Error::Num);
    }
    let (x, y) = beta_inverse(p, upper, a / 2.0, b / 2.0);
    out(b * x / (a * y))
}

pub(super) fn f_inv(v: &[Val], cx: &Context<'_>) -> R {
    f_inverse(n(v, 0, cx)?, df(v, 1, cx)?, df(v, 2, cx)?, false)
}

pub(super) fn f_inv_rt(v: &[Val], cx: &Context<'_>) -> R {
    f_inverse(n(v, 0, cx)?, df(v, 1, cx)?, df(v, 2, cx)?, true)
}

pub(super) fn fisher(v: &[Val], cx: &Context<'_>) -> R {
    let x = n(v, 0, cx)?;
    need(x > -1.0 && x < 1.0)?;
    out(x.atanh())
}

pub(super) fn fisherinv(v: &[Val], cx: &Context<'_>) -> R {
    out(n(v, 0, cx)?.tanh())
}

// ---- 離散の分布 ------------------------------------------------------------------------

/// 二項分布の `k` 以下の確率。
fn binom_cdf(k: f64, m: f64, p: f64) -> f64 {
    if k >= m {
        1.0
    } else {
        beta_pq(k + 1.0, m - k, p, 1.0 - p).1
    }
}

pub(super) fn binom_dist(v: &[Val], cx: &Context<'_>) -> R {
    let (k, m, p) = (n(v, 0, cx)?.trunc(), n(v, 1, cx)?.trunc(), n(v, 2, cx)?);
    need(k >= 0.0 && k <= m && (0.0..=1.0).contains(&p))?;
    let cum = flag(v, 3)?;
    // 必ず成功するときの 0 回は、Excel では 0 でなく #NUM!
    need(cum || k > 0.0 || m == 0.0 || p < 1.0)?;
    out(if cum {
        binom_cdf(k, m, p)
    } else {
        binom_term(k, m, p, 1.0 - p)
    })
}

pub(super) fn binom_dist_range(v: &[Val], cx: &Context<'_>) -> R {
    let (m, p, a) = (n(v, 0, cx)?.trunc(), n(v, 1, cx)?, n(v, 2, cx)?.trunc());
    let b = n_or(v, 3, a, cx)?.trunc();
    need((0.0..=1.0).contains(&p) && a >= 0.0 && a <= b && b <= m)?;
    if a == b {
        return out(binom_term(a, m, p, 1.0 - p));
    }
    let low = if a == 0.0 {
        0.0
    } else {
        binom_cdf(a - 1.0, m, p)
    };
    out(binom_cdf(b, m, p) - low)
}

pub(super) fn binom_inv(v: &[Val], cx: &Context<'_>) -> R {
    let (m, p, a) = (n(v, 0, cx)?.trunc(), n(v, 1, cx)?, n(v, 2, cx)?);
    need((0.0..9e15).contains(&m) && p > 0.0 && p < 1.0 && a > 0.0 && a < 1.0)?;
    let (mut lo, mut hi) = (-1.0, m);
    while hi - lo > 1.0 {
        let mid = ((lo + hi) / 2.0).floor();
        if binom_cdf(mid, m, p) >= a {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    out(hi)
}

pub(super) fn negbinom_dist(v: &[Val], cx: &Context<'_>) -> R {
    let (f, s, p) = (n(v, 0, cx)?.trunc(), n(v, 1, cx)?.trunc(), n(v, 2, cx)?);
    need(f >= 0.0 && s >= 1.0 && p > 0.0 && p < 1.0)?;
    out(if v.len() > 3 && flag(v, 3)? {
        beta_pq(s, f + 1.0, p, 1.0 - p).0
    } else {
        binom_term(s, f + s, p, 1.0 - p) * s / (f + s)
    })
}

pub(super) fn poisson(v: &[Val], cx: &Context<'_>) -> R {
    let (k, m) = (n(v, 0, cx)?, n(v, 1, cx)?);
    need(k >= 0.0)?;
    let k = k.trunc();
    if k == 0.0 {
        // 平均が負でも計算する（Excel と同じ）
        return out((-m).exp());
    }
    need(m >= 0.0)?;
    out(if flag(v, 2)? {
        gamma_pq(k + 1.0, m).1
    } else {
        poisson_term(k, m)
    })
}

pub(super) fn hypgeom_dist(v: &[Val], cx: &Context<'_>) -> R {
    let mut a = [0.0; 4];
    for (i, x) in a.iter_mut().enumerate() {
        *x = n(v, i, cx)?.trunc();
    }
    // 標本の成功数・標本数・母集団の成功数・母集団の大きさ
    let [k, m, s, all] = a;
    need(k >= 0.0 && m >= 0.0 && s >= 0.0 && all >= 1.0 && m <= all && s <= all && all < 9e15)?;
    let cum = v.len() > 4 && flag(v, 4)?;
    let (lo, hi) = ((m + s - all).max(0.0), m.min(s));
    if !cum && (k < lo || k > hi) {
        return out(0.0);
    }
    let term = |k: f64| {
        let p = m / all;
        let q = (all - m) / all;
        if m == all {
            return if k == s { 1.0 } else { 0.0 };
        }
        binom_term(k, s, p, q) * binom_term(m - k, all - s, p, q) / binom_term(m, all, p, q)
    };
    if !cum {
        return out(term(k));
    }
    if k < lo {
        return out(0.0);
    }
    if k >= hi {
        return out(1.0);
    }
    // 比で順に足す
    let mut t = term(k);
    let (mut sum, mut j) = (t, k);
    while j > lo && t > sum * 1e-18 {
        t *= j * (all - s - m + j) / ((s - j + 1.0) * (m - j + 1.0));
        sum += t;
        j -= 1.0;
    }
    out(sum.min(1.0))
}

// ---- 検定 ------------------------------------------------------------------------------

/// 対応する数値の組（どちらかが数値でない組は除く）。
fn both(a: &Expr, b: &Expr, cx: &Context<'_>) -> Result<Vec<(f64, f64)>, Error> {
    let (x, y) = (matrix(a, cx)?, matrix(b, cx)?);
    if x.data.len() != y.data.len() {
        return Err(Error::NA);
    }
    let mut out = Vec::new();
    for (p, q) in x.data.iter().zip(&y.data) {
        match (p, q) {
            (Val::Err(e), _) | (_, Val::Err(e)) => return Err(*e),
            (Val::Num(p), Val::Num(q)) => out.push((*p, *q)),
            _ => {}
        }
    }
    Ok(out)
}

pub(super) fn chisq_test(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let (x, y) = (matrix(&args[0], cx)?, matrix(&args[1], cx)?);
        let (r, c) = (x.rows, x.cols);
        if (r, c) != (y.rows, y.cols) || r * c < 2 {
            return Err(Error::NA);
        }
        let mut t = 0.0;
        for (o, e) in both(&args[0], &args[1], cx)? {
            if e == 0.0 {
                return Err(Error::Div0);
            }
            t += (o - e) * (o - e) / e;
        }
        need(t >= 0.0)?;
        let k = if r == 1 || c == 1 {
            r * c - 1
        } else {
            (r - 1) * (c - 1)
        };
        out(gamma_pq(k as f64 / 2.0, t / 2.0).1)
    };
    done(go())
}

fn mean_var(v: &[f64]) -> Result<(f64, f64), Error> {
    if v.len() < 2 {
        return Err(Error::Div0);
    }
    let m = v.iter().sum::<f64>() / v.len() as f64;
    Ok((m, super::stat::variance(v, true)?))
}

pub(super) fn f_test(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let (a, b) = (numbers(&args[..1], cx)?, numbers(&args[1..2], cx)?);
        let ((_, x), (_, y)) = (mean_var(&a)?, mean_var(&b)?);
        if x == 0.0 || y == 0.0 {
            return Err(Error::Div0);
        }
        let (p, q) = f_pq(x / y, a.len() as f64 - 1.0, b.len() as f64 - 1.0);
        out(2.0 * p.min(q))
    };
    done(go())
}

pub(super) fn t_test(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let tails = num(&eval(&args[2], cx), cx.sys)?.trunc();
        let kind = num(&eval(&args[3], cx), cx.sys)?.trunc();
        need((tails == 1.0 || tails == 2.0) && (1.0..=3.0).contains(&kind))?;
        let (t, k) = if kind == 1.0 {
            let d: Vec<f64> = both(&args[0], &args[1], cx)?
                .iter()
                .map(|(a, b)| a - b)
                .collect();
            let (m, v) = mean_var(&d)?;
            if v == 0.0 {
                return Err(Error::Div0);
            }
            (m / (v / d.len() as f64).sqrt(), d.len() as f64 - 1.0)
        } else {
            let (a, b) = (numbers(&args[..1], cx)?, numbers(&args[1..2], cx)?);
            let ((ma, va), (mb, vb)) = (mean_var(&a)?, mean_var(&b)?);
            let (na, nb) = (a.len() as f64, b.len() as f64);
            if va + vb == 0.0 {
                return Err(Error::Div0);
            }
            if kind == 2.0 {
                let k = na + nb - 2.0;
                let v = ((na - 1.0) * va + (nb - 1.0) * vb) / k;
                ((ma - mb) / (v * (1.0 / na + 1.0 / nb)).sqrt(), k)
            } else {
                let (p, q) = (va / na, vb / nb);
                let k = (p + q) * (p + q) / (p * p / (na - 1.0) + q * q / (nb - 1.0));
                ((ma - mb) / (p + q).sqrt(), k)
            }
        };
        out(t_tail(t.abs(), k) * tails)
    };
    done(go())
}

pub(super) fn z_test(args: &[Expr], cx: &Context<'_>) -> Val {
    let v = match numbers(&args[..1], cx) {
        Ok(v) => v,
        Err(e) => return Val::Err(e),
    };
    let rest: Vec<Val> = args[1..].iter().map(|e| eval(e, cx)).collect();
    let given = args.len() > 2;
    super::lift(&rest, &|p| {
        let go = || {
            let x = num(&p[0], cx.sys)?;
            if v.is_empty() {
                return Err(Error::NA);
            }
            let k = v.len() as f64;
            let sigma = if given { num(&p[1], cx.sys)? } else { 0.0 };
            // 標準偏差を渡しても、値が 1 つなら #DIV/0!
            let own = mean_var(&v)?.1.sqrt();
            let m = v.iter().sum::<f64>() / k;
            let s = if given {
                need(sigma > 0.0)?;
                sigma
            } else {
                own
            };
            if s == 0.0 {
                return Err(Error::Div0);
            }
            out(normal(-(m - x) / (s / k.sqrt())))
        };
        done(go())
    })
}

pub(super) fn prob(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let v = both(&args[0], &args[1], cx)?;
        let lo = num(&eval(&args[2], cx), cx.sys)?;
        let hi = opt_num(args, 3, lo, cx)?;
        let sum: f64 = v.iter().map(|x| x.1).sum();
        need(v.iter().all(|x| x.1 >= 0.0 && x.1 <= 1.0) && (sum - 1.0).abs() < 1e-7)?;
        out(v
            .iter()
            .filter(|x| x.0 >= lo && x.0 <= hi)
            .map(|x| x.1)
            .sum())
    };
    done(go())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 互いに独立な関係（逆関数・上側と下側・整数の値）で、広い範囲の精度を確かめる。
    #[test]
    fn special_functions_agree_with_identities() {
        let close = |a: f64, b: f64, tol: f64, what: &str| {
            assert!(
                (a - b).abs() <= tol * b.abs().max(1e-300),
                "{what}: {a} {b}"
            );
        };
        for k in 1..150u32 {
            let f = (1..k).fold(0.0, |s, i| s + f64::from(i).ln());
            assert!(
                (ln_gamma(f64::from(k)) - f).abs() < 1e-12 * f.max(1.0),
                "{k}"
            );
        }
        close(ln_gamma(0.5), PI.sqrt().ln(), 1e-14, "Γ(1/2)");
        for p in [1e-140, 1e-100, 1e-20, 1e-5, 0.01, 0.3, 0.7, 0.99] {
            close(normal(normal_inv(p).unwrap()), p, 1e-10, "normal");
            for (a, b) in [(0.5, 0.5), (2.0, 3.0), (50.0, 0.5), (500.0, 700.0)] {
                let (x, y) = beta_inverse(p, false, a, b);
                close(beta_pq(a, b, x, y).0, p, 1e-9, "beta");
                let (x, y) = beta_inverse(p, true, a, b);
                close(beta_pq(a, b, x, y).1, p, 1e-9, "beta upper");
            }
            for a in [0.5, 3.0, 40.0, 5000.0] {
                let x = invert_tail(&|x| gamma_pq(a, x), p, true).unwrap();
                close(gamma_pq(a, x).1, p, 1e-9, "gamma");
            }
        }
    }
}

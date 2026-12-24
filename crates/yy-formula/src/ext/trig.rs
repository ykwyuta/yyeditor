//! 三角関数。
//!
//! Excel の `SIN(PI())` は 0 でも本来の誤差（1.22464…E-16）でもなく 1.22514845490862E-16 になる。角度から
//! π の倍数を引くときの π の下の桁が違うためで、同じ桁を使って最後のけたまで合わせる。

use std::f64::consts::{FRAC_PI_2, PI};

use crate::Error;

/// Excel の使う π の、`f64` の π より下の桁。
const PI_LOW: f64 = 1.225_148_454_908_62e-16;

/// 扱える角度の上限（これ以上は `#NUM!`）。
const LIMIT: f64 = 134_217_728.0;

/// `|r| <= π/4` の正弦・余弦（級数）。
fn kernel(r: f64) -> (f64, f64) {
    let z = r * r;
    // r - r^3/3! + …、1 - r^2/2! + …（大きい項を最後に足す）
    let (mut s, mut c) = (0.0, 0.0);
    let mut k = 21.0;
    while k >= 3.0 {
        s = -z / (k * (k - 1.0)) * (1.0 + s);
        c = -z / ((k + 1.0) * k) * (1.0 + c);
        k -= 2.0;
    }
    let half = z / 2.0;
    let one = 1.0 - half;
    (r + r * s, one + ((1.0 - one) - half - half * c))
}

/// 正弦と余弦。
pub(super) fn sin_cos(x: f64) -> Result<(f64, f64), Error> {
    if x.is_nan() || x.abs() >= LIMIT {
        return Err(Error::Num);
    }
    let q = (x / FRAC_PI_2).round();
    let r = q.mul_add(-FRAC_PI_2, x) - q * (PI_LOW / 2.0);
    let (s, c) = kernel(r);
    Ok(match (q as i64).rem_euclid(4) {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    })
}

pub(super) fn sin(x: f64) -> Result<f64, Error> {
    Ok(sin_cos(x)?.0)
}

pub(super) fn cos(x: f64) -> Result<f64, Error> {
    Ok(sin_cos(x)?.1)
}

pub(super) fn tan(x: f64) -> Result<f64, Error> {
    let (s, c) = sin_cos(x)?;
    Ok(s / c)
}

/// `sin(πp)` と `cos(πp)`（自由度 1 の t 分布の逆関数用）。
pub(super) fn sin_cos_pi(p: f64) -> (f64, f64) {
    (PI * p).sin_cos()
}

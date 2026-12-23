//! 数学の関数。

use std::cell::Cell as StdCell;
use std::hash::{BuildHasher, Hasher};

use super::{done, matrix, n, n_or, s};
use crate::eval::{Context, eval};
use crate::func::{each_number, ranges, round_to, snap15};
use crate::parse::{Expr, Rounding};
use crate::{Array, Cell, Error, Val};

type R = Result<Val, Error>;

/// 1 つの数値の関数。
macro_rules! unary {
    ($($name:ident => $f:expr;)*) => {$(
        pub(super) fn $name(v: &[Val], cx: &Context<'_>) -> R {
            let f: fn(f64) -> Result<f64, Error> = $f;
            f(n(v, 0, cx)?).map(Val::Num)
        }
    )*};
}

fn positive(x: f64) -> Result<f64, Error> {
    if x > 0.0 { Ok(x) } else { Err(Error::Num) }
}

unary! {
    int => |x| Ok(snap15(x).floor());
    sqrt => |x| if x < 0.0 { Err(Error::Num) } else { Ok(x.sqrt()) };
    exp => |x| Ok(x.exp());
    ln => |x| positive(x).map(f64::ln);
    log10 => |x| positive(x).map(f64::log10);
    sign => |x| Ok(if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 });
    sin => |x| Ok(x.sin());
    cos => |x| Ok(x.cos());
    tan => |x| Ok(x.tan());
    asin => |x| Ok(x.asin());
    acos => |x| Ok(x.acos());
    atan => |x| Ok(x.atan());
    sinh => |x| Ok(x.sinh());
    cosh => |x| Ok(x.cosh());
    tanh => |x| Ok(x.tanh());
    degrees => |x| Ok(x.to_degrees());
    radians => |x| Ok(x.to_radians());
    even => |x| Ok(away(x, |a| (a / 2.0).ceil() * 2.0));
    odd => |x| Ok(if x == 0.0 { 1.0 } else { away(x, |a| ((a - 1.0) / 2.0).ceil().max(0.0) * 2.0 + 1.0) });
    fact => |x| {
        let k = x.trunc();
        if !(0.0..=170.0).contains(&k) {
            return Err(Error::Num);
        }
        Ok((1..=k as u32).fold(1.0, |a, i| a * f64::from(i)))
    };
}

/// 0 から遠い方へ（符号を残して絶対値に当てる）。
fn away(x: f64, f: impl Fn(f64) -> f64) -> f64 {
    let r = f(snap15(x.abs())).copysign(x);
    if r == 0.0 { 0.0 } else { r }
}

pub(super) fn trunc(v: &[Val], cx: &Context<'_>) -> R {
    let d = n_or(v, 1, 0.0, cx)?.trunc().clamp(-308.0, 308.0) as i32;
    Ok(Val::Num(round_to(n(v, 0, cx)?, d, Rounding::Down)))
}

pub(super) fn log(v: &[Val], cx: &Context<'_>) -> R {
    let x = positive(n(v, 0, cx)?)?;
    let b = positive(n_or(v, 1, 10.0, cx)?)?;
    if b == 1.0 {
        return Err(Error::Div0);
    }
    Ok(Val::Num(if b == 10.0 {
        x.log10()
    } else if b == 2.0 {
        x.log2()
    } else {
        x.ln() / b.ln()
    }))
}

pub(super) fn atan2(v: &[Val], cx: &Context<'_>) -> R {
    let (x, y) = (n(v, 0, cx)?, n(v, 1, cx)?);
    if x == 0.0 && y == 0.0 {
        return Err(Error::Div0);
    }
    Ok(Val::Num(y.atan2(x)))
}

/// 倍数に切り上げ・切り捨て（`CEILING`・`FLOOR`）。
fn multiple(x: f64, step: f64, up: bool) -> f64 {
    let q = snap15(x / step);
    let r = snap15((if up { q.ceil() } else { q.floor() }) * step);
    if r == 0.0 { 0.0 } else { r }
}

pub(super) fn ceiling(v: &[Val], cx: &Context<'_>) -> R {
    let (x, m) = (n(v, 0, cx)?, n(v, 1, cx)?);
    if x > 0.0 && m < 0.0 {
        return Err(Error::Num);
    }
    Ok(Val::Num(if m == 0.0 { 0.0 } else { multiple(x, m, true) }))
}

pub(super) fn floor(v: &[Val], cx: &Context<'_>) -> R {
    let (x, m) = (n(v, 0, cx)?, n(v, 1, cx)?);
    if x > 0.0 && m < 0.0 {
        return Err(Error::Num);
    }
    if m == 0.0 {
        return if x == 0.0 {
            Ok(Val::Num(0.0))
        } else {
            Err(Error::Div0)
        };
    }
    Ok(Val::Num(multiple(x, m, false)))
}

/// `CEILING.MATH`（`up`）・`FLOOR.MATH`。
fn math_multiple(v: &[Val], cx: &Context<'_>, up: bool) -> R {
    let x = n(v, 0, cx)?;
    let m = n_or(v, 1, 1.0, cx)?.abs();
    let mode = n_or(v, 2, 0.0, cx)?;
    if m == 0.0 {
        return Ok(Val::Num(0.0));
    }
    Ok(Val::Num(if x < 0.0 && mode != 0.0 {
        -multiple(-x, m, up)
    } else {
        multiple(x, m, up)
    }))
}

pub(super) fn ceiling_math(v: &[Val], cx: &Context<'_>) -> R {
    math_multiple(v, cx, true)
}

pub(super) fn floor_math(v: &[Val], cx: &Context<'_>) -> R {
    math_multiple(v, cx, false)
}

pub(super) fn mround(v: &[Val], cx: &Context<'_>) -> R {
    let (x, m) = (n(v, 0, cx)?, n(v, 1, cx)?);
    if x == 0.0 || m == 0.0 {
        return Ok(Val::Num(0.0));
    }
    if (x < 0.0) != (m < 0.0) {
        return Err(Error::Num);
    }
    Ok(Val::Num(snap15(snap15(x / m).round() * m)))
}

pub(super) fn quotient(v: &[Val], cx: &Context<'_>) -> R {
    let (x, d) = (n(v, 0, cx)?, n(v, 1, cx)?);
    if d == 0.0 {
        return Err(Error::Div0);
    }
    Ok(Val::Num(snap15(x / d).trunc()))
}

/// 組み合わせの数。
fn choose(v: &[Val], cx: &Context<'_>, ordered: bool) -> R {
    let (a, k) = (n(v, 0, cx)?.trunc(), n(v, 1, cx)?.trunc());
    if a < 0.0 || k < 0.0 || k > a {
        return Err(Error::Num);
    }
    let steps = if ordered { k } else { k.min(a - k) };
    let mut r = 1.0;
    let mut i = 0.0;
    while i < steps {
        r *= a - i;
        if !ordered {
            r /= i + 1.0;
        }
        if !f64::is_finite(r) {
            return Err(Error::Num);
        }
        // 1 のまま増えない（a = k など）ことはないので、有限のうちに終わる
        i += 1.0;
        if i > 1e6 {
            return Err(Error::Num);
        }
    }
    Ok(Val::Num(r.round()))
}

pub(super) fn combin(v: &[Val], cx: &Context<'_>) -> R {
    choose(v, cx, false)
}

pub(super) fn permut(v: &[Val], cx: &Context<'_>) -> R {
    choose(v, cx, true)
}

fn gcd2(mut a: f64, mut b: f64) -> f64 {
    while b != 0.0 {
        (a, b) = (b, a % b);
    }
    a
}

fn integers(args: &[Expr], cx: &Context<'_>) -> Result<Vec<f64>, Error> {
    let mut v = Vec::new();
    each_number(args, cx, &mut |x| v.push(x.trunc()))?;
    if v.iter()
        .any(|x| !(0.0..9_007_199_254_740_992.0).contains(x))
    {
        return Err(Error::Num);
    }
    Ok(v)
}

pub(super) fn gcd(args: &[Expr], cx: &Context<'_>) -> Val {
    done(integers(args, cx).map(|v| Val::Num(v.into_iter().fold(0.0, gcd2))))
}

pub(super) fn lcm(args: &[Expr], cx: &Context<'_>) -> Val {
    done(integers(args, cx).and_then(|v| {
        if v.contains(&0.0) {
            return Ok(Val::Num(0.0));
        }
        let r = v.into_iter().fold(1.0, |a, b| a / gcd2(a, b) * b);
        if r < 9_007_199_254_740_992.0 {
            Ok(Val::Num(r))
        } else {
            Err(Error::Num)
        }
    }))
}

pub(super) fn sumsq(args: &[Expr], cx: &Context<'_>) -> Val {
    let mut t = 0.0;
    done(each_number(args, cx, &mut |x| t += x * x).map(|()| Val::Num(t)))
}

/// `SUMPRODUCT`: 同じ大きさの配列の、同じ位置の積の合計（数値でない要素は 0）。
pub(super) fn sumproduct(args: &[Expr], cx: &Context<'_>) -> Val {
    let refs: Vec<&Expr> = args.iter().collect();
    let rs = match ranges(&refs, cx) {
        Ok(r) => r,
        Err(e) => return Val::Err(e),
    };
    let shape = rs[0].shape();
    if rs.iter().any(|r| r.shape() != shape) {
        return Val::Err(Error::Value);
    }
    let count = shape.0.saturating_mul(shape.1);
    if count > 200_000_000 {
        return Val::Err(Error::Num);
    }
    let mut prod = vec![1.0f64; count as usize];
    let mut err = None;
    for r in &rs {
        // 渡されない（空の）位置も 0 にする
        let mut seen = 0usize;
        r.each(cx, &mut |i, c| {
            seen += 1;
            match c {
                Cell::Num(x) => prod[i] *= x,
                Cell::Err(e) => {
                    err.get_or_insert(e);
                }
                _ => prod[i] = 0.0,
            }
        });
        debug_assert_eq!(seen, prod.len());
    }
    match err {
        Some(e) => Val::Err(e),
        None => Val::Num(prod.iter().sum()),
    }
}

/// 0 以上 1 未満の乱数。
fn random() -> f64 {
    thread_local! {
        static STATE: StdCell<u64> = StdCell::new(
            std::collections::hash_map::RandomState::new().build_hasher().finish() | 1,
        );
    }
    STATE.with(|s| {
        let mut x = s.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.set(x);
        (x >> 11) as f64 / (1u64 << 53) as f64
    })
}

pub(super) fn rand(_: &[Val], _: &Context<'_>) -> R {
    Ok(Val::Num(random()))
}

pub(super) fn randbetween(v: &[Val], cx: &Context<'_>) -> R {
    let (a, b) = (n(v, 0, cx)?.ceil(), n(v, 1, cx)?.floor());
    if a > b {
        return Err(Error::Num);
    }
    Ok(Val::Num((a + (random() * (b - a + 1.0)).floor()).min(b)))
}

pub(super) fn base(v: &[Val], cx: &Context<'_>) -> R {
    let (x, radix) = (n(v, 0, cx)?.trunc(), n(v, 1, cx)?.trunc());
    let min = n_or(v, 2, 0.0, cx)?.trunc();
    if !(0.0..9_007_199_254_740_992.0).contains(&x)
        || !(2.0..=36.0).contains(&radix)
        || !(0.0..=255.0).contains(&min)
    {
        return Err(Error::Num);
    }
    let (mut x, radix) = (x as u64, radix as u32);
    let mut out = Vec::new();
    while x > 0 {
        out.push(char::from_digit((x % u64::from(radix)) as u32, radix).unwrap_or('0'));
        x /= u64::from(radix);
    }
    while out.len() < (min as usize).max(1) {
        out.push('0');
    }
    let t: String = out.iter().rev().collect();
    Ok(Val::text(&t.to_ascii_uppercase()))
}

pub(super) fn decimal(v: &[Val], cx: &Context<'_>) -> R {
    let t = s(v, 0)?;
    let radix = n(v, 1, cx)?.trunc();
    if !(2.0..=36.0).contains(&radix) || t.len() > 255 {
        return Err(Error::Num);
    }
    let mut r = 0.0;
    for c in t.trim().chars() {
        let d = c.to_digit(radix as u32).ok_or(Error::Num)?;
        r = r * radix + f64::from(d);
    }
    Ok(Val::Num(r))
}

pub(super) fn mmult(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let (a, b) = (matrix(&args[0], cx)?, matrix(&args[1], cx)?);
        if a.cols != b.rows || a.rows.saturating_mul(b.cols) > 1_000_000 {
            return Err(Error::Value);
        }
        let nums = |m: &Array| -> Result<Vec<f64>, Error> {
            m.data
                .iter()
                .map(|v| match v {
                    Val::Num(x) => Ok(*x),
                    Val::Err(e) => Err(*e),
                    _ => Err(Error::Value),
                })
                .collect()
        };
        let (x, y) = (nums(&a)?, nums(&b)?);
        let mut data = Vec::with_capacity(a.rows * b.cols);
        for r in 0..a.rows {
            for c in 0..b.cols {
                data.push(Val::Num(
                    (0..a.cols)
                        .map(|k| x[r * a.cols + k] * y[k * b.cols + c])
                        .sum(),
                ));
            }
        }
        Ok(super::array(a.rows, b.cols, data))
    };
    done(go())
}

/// `SUBTOTAL(集計方法, 範囲1, …)`: 1〜11 と 101〜111。範囲の中の `SUBTOTAL` の式は数えない。
pub(super) fn subtotal(args: &[Expr], cx: &Context<'_>) -> Val {
    let code = match crate::eval::num(&eval(&args[0], cx), cx.sys) {
        Ok(c) => c.trunc(),
        Err(e) => return Val::Err(e),
    };
    let code = if code > 100.0 { code - 100.0 } else { code } as i64;
    if !(1..=11).contains(&code) {
        return Val::Err(Error::Value);
    }
    let mut nums = Vec::new();
    let mut filled = 0u64;
    let mut err = None;
    for e in &args[1..] {
        let (sheet, area) = match crate::eval::arg(e, cx) {
            crate::eval::Arg::R(s, Some(a)) => (s, a),
            crate::eval::Arg::R(_, None) => continue,
            crate::eval::Arg::V(Val::Err(e)) => return Val::Err(e),
            _ => return Val::Err(Error::Value),
        };
        for c in area.c0..=area.c1 {
            cx.grid.scan(sheet, c, area.r0..area.r1 + 1, &mut |r, v| {
                if matches!(v, Cell::Empty) || cx.grid.is_subtotal(sheet, r, c) {
                    return;
                }
                filled += 1;
                match v {
                    Cell::Num(x) => nums.push(x),
                    Cell::Err(e) => {
                        err.get_or_insert(e);
                    }
                    _ => {}
                }
            });
        }
    }
    match (code, err) {
        (2, _) => return Val::Num(nums.len() as f64),
        (3, _) => return Val::Num(filled as f64),
        (_, Some(e)) => return Val::Err(e),
        _ => {}
    }
    done(
        match code {
            1 if nums.is_empty() => Err(Error::Div0),
            1 => Ok(nums.iter().sum::<f64>() / nums.len() as f64),
            4 => Ok(nums.iter().copied().reduce(f64::max).unwrap_or(0.0)),
            5 => Ok(nums.iter().copied().reduce(f64::min).unwrap_or(0.0)),
            6 if nums.is_empty() => Ok(0.0),
            6 => Ok(nums.iter().product()),
            7 => super::stat::variance(&nums, true).map(f64::sqrt),
            8 => super::stat::variance(&nums, false).map(f64::sqrt),
            9 => Ok(nums.iter().sum()),
            10 => super::stat::variance(&nums, true),
            _ => super::stat::variance(&nums, false),
        }
        .map(Val::Num),
    )
}

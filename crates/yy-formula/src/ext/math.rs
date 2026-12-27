//! 数学の関数。

use std::cell::Cell as StdCell;
use std::hash::{BuildHasher, Hasher};

use super::{done, matrix, n, n_or, s};
use crate::eval::{Context, Raw, eval};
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

fn over(a: f64, b: f64) -> Result<f64, Error> {
    if b == 0.0 {
        Err(Error::Div0)
    } else {
        Ok(a / b)
    }
}

// 双曲線関数は、Excel と最後のけたまで合う式で求める（0 の近くは桁落ちのない標準の関数）

fn sinh_of(x: f64) -> f64 {
    if x.abs() < 1.0 {
        x.sinh()
    } else {
        (x.exp() - (-x).exp()) / 2.0
    }
}

fn cosh_of(x: f64) -> f64 {
    (x.exp() + (-x).exp()) / 2.0
}

fn tanh_of(x: f64) -> f64 {
    // 大きい値では指数関数があふれる
    if !(1.0..=300.0).contains(&x.abs()) {
        return x.tanh();
    }
    let (p, q) = (x.exp(), (-x).exp());
    (p - q) / (p + q)
}

fn atanh_of(x: f64) -> f64 {
    if x.abs() < 0.01 {
        x.atanh()
    } else {
        ((1.0 + x) / (1.0 - x)).ln() / 2.0
    }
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
    sin => super::trig::sin;
    cos => super::trig::cos;
    tan => super::trig::tan;
    asin => |x| Ok(x.asin());
    acos => |x| Ok(x.acos());
    atan => |x| Ok(x.atan());
    sinh => |x| Ok(sinh_of(x));
    cosh => |x| Ok(cosh_of(x));
    tanh => |x| Ok(tanh_of(x));
    degrees => |x| Ok(x.to_degrees());
    radians => |x| Ok(x.to_radians());
    asinh => |x| {
        // Excel は公式のまま計算する（小さい値の桁落ち・大きい値の桁あふれも同じ）
        let a = x.abs();
        let r = (a + (a * a + 1.0).sqrt()).ln();
        if r.is_finite() { Ok(r.copysign(x)) } else { Err(Error::Num) }
    };
    acosh => |x| if x < 1.0 { Err(Error::Num) } else { Ok((x + (x * x - 1.0).sqrt()).ln()) };
    atanh => |x| if x.abs() >= 1.0 { Err(Error::Num) } else { Ok(atanh_of(x)) };
    acoth => |x| if x.abs() <= 1.0 { Err(Error::Num) } else { Ok(atanh_of(1.0 / x)) };
    acot => |x| Ok(std::f64::consts::FRAC_PI_2 - x.atan());
    cot => |x| super::trig::sin_cos(x).and_then(|(s, c)| over(c, s));
    csc => |x| super::trig::sin_cos(x).and_then(|(s, _)| over(1.0, s));
    sec => |x| super::trig::sin_cos(x).and_then(|(_, c)| over(1.0, c));
    coth => |x| over(1.0, tanh_of(x));
    csch => |x| over(1.0, sinh_of(x));
    sech => |x| over(1.0, cosh_of(x));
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
pub(super) fn multiple(x: f64, step: f64, up: bool) -> f64 {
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

/// `COMBINA`・`PERMUTATIONA` の引数の上限（2^48 - 1）。
const LIMIT: f64 = 281_474_976_710_655.0;

/// 重複を許す組み合わせ。
pub(super) fn combina(v: &[Val], cx: &Context<'_>) -> R {
    let (a, k) = (n(v, 0, cx)?.trunc(), n(v, 1, cx)?.trunc());
    if a < 0.0 || k < 0.0 || a == 0.0 && k > 0.0 || a >= LIMIT || k >= LIMIT {
        return Err(Error::Num);
    }
    if k == 0.0 {
        return Ok(Val::Num(1.0));
    }
    choose(&[Val::Num(a + k - 1.0), Val::Num(k)], cx, false)
}

/// 重複を許す順列。
pub(super) fn permutationa(v: &[Val], cx: &Context<'_>) -> R {
    let (a, k) = (n(v, 0, cx)?, n(v, 1, cx)?);
    if a < 0.0 || k < 0.0 || a >= LIMIT || k >= LIMIT {
        return Err(Error::Num);
    }
    Ok(Val::Num(a.trunc().powf(k.trunc())))
}

pub(super) fn sqrtpi(v: &[Val], cx: &Context<'_>) -> R {
    let x = super::eng::strict(v, 0, cx)?;
    super::need(x >= 0.0)?;
    Ok(Val::Num((x * std::f64::consts::PI).sqrt()))
}

/// 1 つおきの積。
pub(super) fn factdouble(v: &[Val], cx: &Context<'_>) -> R {
    let k = super::eng::strict(v, 0, cx)?;
    super::need((-1.0..=1000.0).contains(&k))?;
    let k = k.trunc();
    let mut r = 1.0;
    let mut i = k;
    while i > 1.0 {
        r *= i;
        i -= 2.0;
    }
    Ok(Val::Num(r))
}

/// 和の階乗を、それぞれの階乗の積で割った値。
pub(super) fn multinomial(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let (mut sum, mut r) = (0.0, 1.0);
        for a in args {
            let v = eval(a, cx);
            if matches!(v, Val::Bool(_)) {
                return Err(Error::Value);
            }
            for x in &super::to_matrix(v)?.data {
                let k = match x {
                    Val::Bool(_) => return Err(Error::Value),
                    x => crate::eval::num(x, cx.sys)?.trunc(),
                };
                super::need((0.0..=170.0).contains(&k))?;
                for i in 1..=k as u32 {
                    sum += 1.0;
                    r *= sum / f64::from(i);
                }
            }
        }
        super::need(sum <= 170.0)?;
        Ok(Val::Num(if r < 9e15 { r.round() } else { r }))
    };
    done(go())
}

/// `SERIESSUM(x, 初めの次数, 次数の増分, 係数)`。
pub(super) fn seriessum(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let one = |i: usize| match crate::eval::resolve(&args[i], cx) {
            Raw::R(_, a) if a.rows() > 1 || a.cols() > 1 => Err(Error::Value),
            r => match r.val(cx) {
                Val::Bool(_) => Err(Error::Value),
                v => crate::eval::num(&v, cx.sys),
            },
        };
        let (x, first, step) = (one(0)?, one(1)?, one(2)?);
        let k = eval(&args[3], cx);
        let single = !matches!(k, Val::Array(_));
        let mut t = 0.0;
        for (i, c) in super::to_matrix(k)?.data.iter().enumerate() {
            let c = match c {
                Val::Num(c) => *c,
                Val::Empty => 0.0,
                Val::Err(e) => return Err(*e),
                Val::Text(_) if single => crate::eval::num(c, cx.sys)?,
                _ => return Err(Error::Value),
            };
            let p = first + i as f64 * step;
            super::need(x != 0.0 || p > 0.0)?;
            let w = x.powf(p);
            // 負の数の、整数でない乗は 0 として足す
            t += if w.is_nan() { 0.0 } else { c * w };
        }
        super::need(t.is_finite())?;
        Ok(Val::Num(t))
    };
    done(go())
}

/// 2 つの範囲の同じ位置の値から求めた値の合計。
fn sum_pairs(args: &[Expr], cx: &Context<'_>, f: fn(f64, f64) -> f64) -> Val {
    done(
        super::stat::paired(&args[0], &args[1], cx)
            .map(|v| Val::Num(v.into_iter().map(|(x, y)| f(x, y)).sum())),
    )
}

pub(super) fn sumx2my2(args: &[Expr], cx: &Context<'_>) -> Val {
    sum_pairs(args, cx, |x, y| x * x - y * y)
}

pub(super) fn sumx2py2(args: &[Expr], cx: &Context<'_>) -> Val {
    sum_pairs(args, cx, |x, y| x * x + y * y)
}

pub(super) fn sumxmy2(args: &[Expr], cx: &Context<'_>) -> Val {
    sum_pairs(args, cx, |x, y| (x - y) * (x - y))
}

/// `PERCENTOF(一部, 全体)`: 合計の割合。
pub(super) fn percentof(args: &[Expr], cx: &Context<'_>) -> Val {
    let sum = |i: usize| {
        let mut t = 0.0;
        each_number(&args[i..=i], cx, &mut |x| t += x).map(|()| t)
    };
    done(sum(0).and_then(|a| over(a, sum(1)?)).map(Val::Num))
}

/// 正方行列（数値だけ）。
fn square(e: &Expr, cx: &Context<'_>) -> Result<(usize, Vec<f64>), Error> {
    let m = matrix(e, cx)?;
    if m.rows != m.cols || m.rows > 1000 {
        return Err(Error::Value);
    }
    let v = m
        .data
        .iter()
        .map(|v| match v {
            Val::Num(x) => Ok(*x),
            Val::Err(e) => Err(*e),
            _ => Err(Error::Value),
        })
        .collect::<Result<_, _>>()?;
    Ok((m.rows, v))
}

/// LU 分解（行の入れ替えも返す。0 で割るしかなければ `None`）。
fn factor(k: usize, a: &mut [f64]) -> Option<(Vec<usize>, f64)> {
    let mut order: Vec<usize> = (0..k).collect();
    let mut sign = 1.0;
    for c in 0..k {
        let p = (c..k).fold(c, |b, r| {
            if a[r * k + c].abs() > a[b * k + c].abs() {
                r
            } else {
                b
            }
        });
        if a[p * k + c] == 0.0 {
            return None;
        }
        if p != c {
            (0..k).for_each(|i| a.swap(p * k + i, c * k + i));
            order.swap(p, c);
            sign = -sign;
        }
        for r in c + 1..k {
            let f = a[r * k + c] / a[c * k + c];
            a[r * k + c] = f;
            for i in c + 1..k {
                a[r * k + i] -= f * a[c * k + i];
            }
        }
    }
    Some((order, sign))
}

pub(super) fn mdeterm(args: &[Expr], cx: &Context<'_>) -> Val {
    done(square(&args[0], cx).map(|(k, mut a)| {
        Val::Num(match factor(k, &mut a) {
            Some((_, sign)) => (0..k).fold(sign, |t, i| t * a[i * k + i]),
            None => 0.0,
        })
    }))
}

pub(super) fn minverse(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let (k, mut a) = square(&args[0], cx)?;
        let (order, _) = factor(k, &mut a).ok_or(Error::Num)?;
        let mut out = vec![0.0; k * k];
        for c in 0..k {
            let mut x: Vec<f64> = order.iter().map(|&o| f64::from(u8::from(o == c))).collect();
            for r in 0..k {
                for i in 0..r {
                    x[r] -= a[r * k + i] * x[i];
                }
            }
            for r in (0..k).rev() {
                for i in r + 1..k {
                    x[r] -= a[r * k + i] * x[i];
                }
                x[r] /= a[r * k + r];
            }
            for (r, v) in x.into_iter().enumerate() {
                super::need(v.is_finite())?;
                out[r * k + c] = v;
            }
        }
        let out = out
            .into_iter()
            .map(|x| Val::Num(if x == 0.0 { 0.0 } else { x }));
        Ok(super::array(k, k, out.collect()))
    };
    done(go())
}

/// 単位行列。
pub(super) fn munit(args: &[Expr], cx: &Context<'_>) -> Val {
    let one = |v: &Val| -> R {
        let k = crate::eval::num(v, cx.sys)?.trunc();
        if !(1.0..=1000.0).contains(&k) {
            return Err(Error::Value);
        }
        let k = k as usize;
        let data = (0..k * k).map(|i| Val::Num(f64::from(u8::from(i / k == i % k))));
        Ok(super::array(k, k, data.collect()))
    };
    match eval(&args[0], cx) {
        Val::Err(e) => Val::Err(e),
        v @ Val::Array(_) => super::lift(&[v], &|x| done(one(&x[0]))),
        v => done(one(&v)),
    }
}

/// `RANDARRAY([行], [列], [最小], [最大], [整数])`。
pub(super) fn randarray(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let size = |i: usize| -> Result<f64, Error> {
            let k = crate::func::opt_num(args, i, 1.0, cx)?.trunc();
            if k < 0.0 { Err(Error::Value) } else { Ok(k) }
        };
        let (rows, cols) = (size(0)?, size(1)?);
        let lo = crate::func::opt_num(args, 2, 0.0, cx)?;
        let hi = crate::func::opt_num(args, 3, 1.0, cx)?;
        let whole = crate::func::opt_bool(args, 4, false, cx)?;
        if lo > hi || whole && (lo != lo.trunc() || hi != hi.trunc()) {
            return Err(Error::Value);
        }
        if rows * cols > crate::eval::MAX_ARRAY as f64 {
            return Err(Error::Spill);
        }
        let (rows, cols) = (rows as usize, cols as usize);
        let data = (0..rows * cols).map(|_| {
            Val::Num(if whole {
                (lo + (random() * (hi - lo + 1.0)).floor()).min(hi)
            } else {
                lo + random() * (hi - lo)
            })
        });
        Ok(super::array(rows, cols, data.collect()))
    };
    done(go())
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

/// 集計で除くもの。
struct Skip {
    /// 絞り込みで隠れた行
    hidden: bool,
    /// 利用者が非表示にした行
    put_away: bool,
    /// エラー
    errors: bool,
    /// `SUBTOTAL`・`AGGREGATE` の式
    nested: bool,
}

#[derive(Default)]
struct Gathered {
    nums: Vec<f64>,
    filled: u64,
    err: Option<Error>,
}

impl Gathered {
    fn add(&mut self, v: Cell<'_>, skip: &Skip) {
        match v {
            Cell::Empty => return,
            Cell::Err(_) if skip.errors => return,
            Cell::Num(x) => self.nums.push(x),
            Cell::Err(e) => {
                self.err.get_or_insert(e);
            }
            _ => {}
        }
        self.filled += 1;
    }

    fn area(&mut self, sheet: usize, a: &crate::Area, skip: &Skip, cx: &Context<'_>) {
        let Some(area) = crate::eval::clamp(cx, sheet, a) else {
            return;
        };
        for c in area.c0..=area.c1 {
            cx.grid.scan(sheet, c, area.r0..area.r1 + 1, &mut |r, v| {
                if matches!(v, Cell::Empty)
                    || (skip.hidden && cx.grid.is_hidden(sheet, r))
                    || (skip.put_away && cx.grid.is_put_away(sheet, r))
                    || (skip.nested && cx.grid.is_subtotal(sheet, r, c))
                {
                    return;
                }
                self.add(v, skip);
            });
        }
    }

    /// 1〜13 の集計。
    fn total(self, code: i64) -> R {
        let nums = self.nums;
        match (code, self.err) {
            (2, _) => return Ok(Val::Num(nums.len() as f64)),
            (3, _) => return Ok(Val::Num(self.filled as f64)),
            (_, Some(e)) => return Err(e),
            _ => {}
        }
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
            11 => super::stat::variance(&nums, false),
            12 => return Ok(crate::func::percentile_of(nums, 0.5, true)),
            _ => return super::stat::mode_of(&nums),
        }
        .map(Val::Num)
    }
}

/// `SUBTOTAL(集計方法, 範囲1, …)`: 1〜11 と 101〜111。絞り込みで隠れた行と、範囲の中の `SUBTOTAL`・
/// `AGGREGATE` の式は数えない。101〜111 は、利用者が非表示にした行も数えない。
pub(super) fn subtotal(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let code = crate::eval::num(&eval(&args[0], cx), cx.sys)?.trunc();
        let skip = Skip {
            hidden: true,
            put_away: code > 100.0,
            errors: false,
            nested: true,
        };
        let code = if code > 100.0 { code - 100.0 } else { code } as i64;
        if !(1..=11).contains(&code) {
            return Err(Error::Value);
        }
        let mut all = Gathered::default();
        for e in &args[1..] {
            match crate::eval::resolve(e, cx) {
                Raw::R(s, a) => all.area(s, &a, &skip, cx),
                // `SUBTOTAL(3,OFFSET(A1,ROW(A1:A9)-1,0))`: 1 つずつ集計して配列にする
                Raw::Many(r, c, list) if args.len() == 2 => {
                    let data = list
                        .into_iter()
                        .map(|x| {
                            done(x.and_then(|(s, a)| {
                                let mut g = Gathered::default();
                                g.area(s, &a, &skip, cx);
                                g.total(code)
                            }))
                        })
                        .collect();
                    return Ok(super::array(r, c, data));
                }
                Raw::V(Val::Err(e)) => return Err(e),
                Raw::V(Val::Array(_)) => return Err(Error::Calc),
                _ => return Err(Error::Value),
            }
        }
        all.total(code)
    };
    done(go())
}

/// `AGGREGATE(集計方法, オプション, 範囲1, …)`・`AGGREGATE(集計方法, オプション, 配列, 順位・率)`（14〜19）。
pub(super) fn aggregate(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let code = crate::eval::num(&eval(&args[0], cx), cx.sys)?.trunc();
        let opt = crate::eval::num(&eval(&args[1], cx), cx.sys)?.trunc();
        if !(1.0..=19.0).contains(&code) || !(0.0..=7.0).contains(&opt) {
            return Err(Error::Value);
        }
        let (code, opt) = (code as i64, opt as i64);
        let skip = Skip {
            hidden: opt % 2 == 1,
            put_away: opt % 2 == 1,
            errors: matches!(opt, 2 | 3 | 6 | 7),
            nested: opt < 4,
        };
        let mut all = Gathered::default();
        if code <= 13 {
            for e in &args[2..] {
                match crate::eval::resolve(e, cx) {
                    Raw::R(s, a) => all.area(s, &a, &skip, cx),
                    Raw::V(Val::Err(e)) => return Err(e),
                    _ => return Err(Error::Value),
                }
            }
            return all.total(code);
        }
        if args.len() != 4 {
            return Err(Error::Value);
        }
        match crate::eval::resolve(&args[2], cx) {
            Raw::R(s, a) => all.area(s, &a, &skip, cx),
            r => match r.val(cx) {
                Val::Array(a) => a.data.iter().for_each(|v| all.add(v.cell(), &skip)),
                v => all.add(v.cell(), &skip),
            },
        }
        if let Some(e) = all.err {
            return Err(e);
        }
        let mut nums = all.nums;
        crate::func::sort_numbers(&mut nums);
        Ok(crate::eval::map(&eval(&args[3], cx), &|k| {
            done(crate::eval::num(k, cx.sys).and_then(|k| {
                let n = nums.len();
                // 順位は切り上げ
                let rank = k.ceil();
                let ok = rank >= 1.0 && rank <= n as f64;
                match code {
                    14 | 15 if !ok => Err(Error::Num),
                    14 => Ok(Val::Num(nums[n - rank as usize])),
                    15 => Ok(Val::Num(nums[rank as usize - 1])),
                    16 => Ok(crate::func::percentile_of(nums.clone(), k, true)),
                    17 => super::stat::quartile_of(nums.clone(), k, true),
                    18 => Ok(crate::func::percentile_of(nums.clone(), k, false)),
                    _ => super::stat::quartile_of(nums.clone(), k, false),
                }
            }))
        }))
    };
    done(go())
}

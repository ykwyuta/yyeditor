//! 複素数の関数（`"3+4i"` の文字列で受け渡す）。

use super::trig::sin_cos;
use super::{done, n, need, s};
use crate::eval::{Context, arg, number_text};
use crate::parse::Expr;
use crate::{Cell, Error, Val};

type R = Result<Val, Error>;

/// 複素数と、虚数単位の文字（書いてなければ `None`）。
#[derive(Clone, Copy, Debug, PartialEq)]
struct C {
    re: f64,
    im: f64,
    unit: Option<char>,
}

/// 数値の文字列（`VALUE` と同じく `3,000`・`50%`・`$3`・`(3)`・全角・日付も読む）。
fn value(t: &str, cx: &Context<'_>) -> Result<f64, Error> {
    let t = t.trim_matches(' ');
    if t.is_empty() {
        return Err(Error::Num);
    }
    crate::eval::num(&Val::text(t), cx.sys).map_err(|_| Error::Num)
}

/// 実部と虚部の境の符号の位置（先頭と指数の符号は除き、続く符号は始めのもの）。
fn split_at(t: &str) -> Option<usize> {
    let c: Vec<(usize, char)> = t.char_indices().collect();
    let first = c.iter().position(|x| x.1 != ' ')?;
    (first + 1..c.len())
        .find(|&k| {
            let exponent = k >= 2
                && matches!(c[k - 1].1, 'e' | 'E')
                && (c[k - 2].1.is_numeric() || c[k - 2].1 == '.')
                && c.get(k + 1).is_some_and(|x| x.1.is_numeric());
            matches!(c[k].1, '+' | '-') && !exponent
        })
        .map(|k| c[k].0)
}

fn parse(t: &str, cx: &Context<'_>) -> Result<C, Error> {
    let t = t.trim_matches(' ');
    let Some(unit) = t.chars().last().filter(|c| matches!(c, 'i' | 'j')) else {
        // 単位のない 2 つ目の数（`2020-1-2` の日付も）は読まない
        need(split_at(t).is_none())?;
        return Ok(C {
            re: value(t, cx)?,
            im: 0.0,
            unit: None,
        });
    };
    let body = &t[..t.len() - 1];
    // 係数（なければ 1）
    let coef = |x: &str| if x.is_empty() { Ok(1.0) } else { value(x, cx) };
    let (re, im) = match split_at(body) {
        Some(k) => {
            let im = coef(&body[k + 1..])?;
            let im = if body[k..].starts_with('-') { -im } else { im };
            (value(&body[..k], cx)?, im)
        }
        None => match body {
            "+" => (0.0, 1.0),
            "-" => (0.0, -1.0),
            _ => (0.0, coef(body)?),
        },
    };
    Ok(C {
        re,
        im,
        unit: Some(unit),
    })
}

fn of(v: &Val, cx: &Context<'_>) -> Result<C, Error> {
    let real = |re| {
        Ok(C {
            re,
            im: 0.0,
            unit: None,
        })
    };
    match v {
        Val::Empty => real(0.0),
        Val::Num(x) => real(*x),
        Val::Bool(_) => Err(Error::Value),
        Val::Err(e) => Err(*e),
        v => parse(&crate::eval::text(v.cell())?, cx),
    }
}

fn show(z: C) -> R {
    if !z.re.is_finite() || !z.im.is_finite() {
        return Err(Error::Num);
    }
    let u = z.unit.unwrap_or('i');
    let (re, im) = (number_text(z.re, 21), number_text(z.im, 21));
    if im == "0" {
        return Ok(Val::text(&re));
    }
    // ちょうど 1 のときだけ省く（丸めて 1 と書くものは `1i`）
    let im = match z.im {
        1.0 => String::new(),
        -1.0 => "-".to_owned(),
        _ => im,
    };
    Ok(Val::text(&if re == "0" {
        format!("{im}{u}")
    } else if im.starts_with('-') {
        format!("{re}{im}{u}")
    } else {
        format!("{re}+{im}{u}")
    }))
}

/// Excel は、正規化数で表せないほど小さい値を 0 とする。
fn tiny(x: f64) -> f64 {
    if x < f64::MIN_POSITIVE { 0.0 } else { x }
}

/// 指数関数から求めた `(sinh x, cosh x)`。
fn exp_pair(x: f64) -> (f64, f64) {
    let p = x.exp();
    ((p - 1.0 / p) / 2.0, (p + 1.0 / p) / 2.0)
}

/// Excel の `sinh`（0 の近くだけ級数、ほかは指数関数の差）。
fn sinh(x: f64) -> f64 {
    if x.abs() > 709.0 {
        // 指数関数があふれても、半分にした値は表せることがある
        return x.sinh();
    }
    if x.abs() > 0.01 {
        return (x.exp() - (-x).exp()) / 2.0;
    }
    let (mut sum, mut term, mut k) = (0.0, x, 1.0);
    while sum + term != sum {
        sum += term;
        term *= x * x / ((k + 1.0) * (k + 2.0));
        k += 2.0;
    }
    sum
}

fn cosh(x: f64) -> f64 {
    (x.exp() + (-x).exp()) / 2.0
}

impl C {
    fn with(self, re: f64, im: f64) -> C {
        C { re, im, ..self }
    }

    fn mul(self, o: C) -> C {
        self.with(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }

    fn div(self, o: C) -> Result<C, Error> {
        let d = o.re * o.re + o.im * o.im;
        if d == 0.0 {
            return Err(Error::Num);
        }
        Ok(self.with(
            (self.re * o.re + self.im * o.im) / d,
            (self.im * o.re - self.re * o.im) / d,
        ))
    }

    fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    // 三角関数・双曲線関数は、Excel と同じ式で求める（桁落ちや最後のけたも同じになる）

    fn sin(self) -> Result<C, Error> {
        let ((s, c), (sh, ch)) = (sin_cos(self.re)?, exp_pair(self.im));
        Ok(self.with(s * ch, c * sh))
    }

    fn cos(self) -> Result<C, Error> {
        let ((s, c), (sh, ch)) = (sin_cos(self.re)?, exp_pair(self.im));
        Ok(self.with(c * ch, -(s * sh)))
    }

    fn sinh(self) -> Result<C, Error> {
        let (s, c) = sin_cos(self.im)?;
        Ok(self.with(c * sinh(self.re), s * self.re.cosh()))
    }

    fn cosh(self) -> Result<C, Error> {
        let (s, c) = sin_cos(self.im)?;
        Ok(self.with(c * self.re.cosh(), s * sinh(self.re)))
    }

    /// `(a + bi) / d`。
    fn over(self, a: f64, b: f64, d: f64) -> Result<C, Error> {
        need(d != 0.0)?;
        Ok(self.with(a / d, b / d))
    }

    /// `(a + bi) / d`。分母があふれるときは、その平方根に近い `h` で 2 回割る（表せないほど小さければ 0）。
    fn over_square(self, a: f64, b: f64, d: f64, h: f64) -> Result<C, Error> {
        if d.is_finite() {
            return self.over(a, b, d);
        }
        let part = |v: f64| {
            let v = v / h / h;
            if v.is_normal() { v } else { 0.0 }
        };
        Ok(self.with(part(a), part(b)))
    }

    /// `tan`・`cot` に共通の `(sin 2a, sinh 2b)` と分母（`square` は引く 2 乗）。
    fn halves(self, square: impl Fn(f64, f64) -> f64) -> Result<[f64; 3], Error> {
        let (s, c) = sin_cos(self.re)?;
        let (sh, ch) = ((2.0 * self.im).sinh(), exp_pair(2.0 * self.im).1);
        let (double, _) = sin_cos(2.0 * self.re)?;
        Ok([double, sh, 2.0 * ((ch + 1.0) / 2.0 - square(s, c))])
    }

    fn tan(self) -> Result<C, Error> {
        if self.im == 0.0 {
            sin_cos(self.re)?;
            return Ok(self.with(self.re.tan(), 0.0));
        }
        let [s, sh, d] = self.halves(|s, _| s * s)?;
        if d.is_infinite() {
            return Ok(self.with(0.0, 1f64.copysign(self.im)));
        }
        self.over(s, sh, d)
    }

    fn cot(self) -> Result<C, Error> {
        if self.im == 0.0 {
            let (s, c) = sin_cos(self.re)?;
            return self.over(c, 0.0, s);
        }
        let [s, sh, d] = self.halves(|_, c| c * c)?;
        if d.is_infinite() {
            return Ok(self.with(0.0, -1f64.copysign(self.im)));
        }
        self.over(s, -sh, d)
    }

    fn sec(self) -> Result<C, Error> {
        let ((s, c), (_, ch)) = (sin_cos(self.re)?, exp_pair(self.im));
        let sh = self.im.sinh();
        let square = (exp_pair(2.0 * self.im).1 - 1.0) / 2.0;
        self.over_square(c * ch, s * sh, c * c + square, ch)
    }

    fn csc(self) -> Result<C, Error> {
        let ((s, c), (_, ch)) = (sin_cos(self.re)?, exp_pair(self.im));
        let sh = self.im.sinh();
        let square = (exp_pair(2.0 * self.im).1 - 1.0) / 2.0;
        self.over_square(s * ch, -(c * sh), s * s + square, ch)
    }

    fn sech(self) -> Result<C, Error> {
        let ((s, c), sh) = (sin_cos(self.im)?, sinh(self.re));
        self.over_square(c * self.re.cosh(), -(s * sh), c * c + sh * sh, sh)
    }

    fn csch(self) -> Result<C, Error> {
        let ((s, c), sh) = (sin_cos(self.im)?, sinh(self.re));
        self.over_square(c * sh, -(s * cosh(self.re)), s * s + sh * sh, sh)
    }

    /// 平方根で求めた絶対値（あふれるときは [`C::abs`]）。
    fn root(self) -> f64 {
        let d = self.re * self.re + self.im * self.im;
        if d.is_finite() && d > f64::MIN_POSITIVE {
            d.sqrt()
        } else {
            self.abs()
        }
    }

    /// 割り算の逆正接で求めた偏角（`IMLOG10`・`IMLOG2`・`IMSQRT`・`IMPOWER` 用）。
    fn angle(self) -> f64 {
        use std::f64::consts::{FRAC_PI_2, PI};
        if self.re == 0.0 {
            return if self.im == 0.0 {
                0.0
            } else {
                FRAC_PI_2.copysign(self.im)
            };
        }
        let t = (self.im / self.re).atan();
        match (self.re < 0.0, self.im < 0.0) {
            (false, _) => t,
            (true, false) => t + PI,
            (true, true) => t - PI,
        }
    }

    /// 底を変えた対数（`k` は `1 / ln 底`）。
    fn log(self, k: f64) -> Result<C, Error> {
        need(self.abs() != 0.0)?;
        Ok(self.with(self.root().ln() * k, self.angle() * k))
    }

    /// 極形式 `r (cos t + i sin t)`。
    fn polar(self, r: f64, t: f64) -> Result<C, Error> {
        let (s, c) = sin_cos(t)?;
        Ok(self.with(r * c, r * s))
    }

    fn ln(self) -> Result<C, Error> {
        if self.abs() == 0.0 {
            return Err(Error::Num);
        }
        Ok(self.with(self.abs().ln(), self.im.atan2(self.re)))
    }
}

/// 虚数単位を揃える（`i` と `j` が混ざれば `#NUM!`）。
fn unit(a: Option<char>, b: Option<char>) -> Result<Option<char>, Error> {
    match (a, b) {
        (Some(x), Some(y)) if x != y => Err(Error::Num),
        (a, b) => Ok(a.or(b)),
    }
}

pub(super) fn complex(v: &[Val], cx: &Context<'_>) -> R {
    let u = match v.get(2) {
        None | Some(Val::Empty) => 'i',
        Some(_) => match s(v, 2)?.as_str() {
            "i" | "" => 'i',
            "j" => 'j',
            _ => return Err(Error::Value),
        },
    };
    show(C {
        re: n(v, 0, cx)?,
        im: n(v, 1, cx)?,
        unit: Some(u),
    })
}

macro_rules! real {
    ($($name:ident: $f:expr;)*) => {$(
        pub(super) fn $name(v: &[Val], cx: &Context<'_>) -> R {
            let f: fn(C) -> Result<f64, Error> = $f;
            f(of(&v[0], cx)?).map(Val::Num)
        }
    )*};
}

real! {
    imabs: |z| Ok(z.abs());
    imreal: |z| Ok(z.re);
    imaginary: |z| Ok(z.im);
    imargument: |z| if z.abs() == 0.0 { Err(Error::Div0) } else { Ok(z.im.atan2(z.re)) };
}

macro_rules! unary {
    ($($name:ident: $f:expr;)*) => {$(
        pub(super) fn $name(v: &[Val], cx: &Context<'_>) -> R {
            let f: fn(C) -> Result<C, Error> = $f;
            show(f(of(&v[0], cx)?)?)
        }
    )*};
}

unary! {
    imconjugate: |z| Ok(z.with(z.re, -z.im));
    imsin: |z| z.sin();
    imcos: |z| z.cos();
    imtan: |z| z.tan();
    imcot: |z| z.cot();
    imsec: |z| z.sec();
    imcsc: |z| z.csc();
    imsinh: |z| z.sinh();
    imcosh: |z| z.cosh();
    imsech: |z| z.sech();
    imcsch: |z| z.csch();
    imexp: |z| z.polar(tiny(z.re.exp()).min(f64::MAX), z.im);
    imln: |z| z.ln();
    imlog10: |z| z.log(std::f64::consts::LOG10_E);
    // Excel は 1 / ln 2 の、15 けた目から違う値を使う
    imlog2: |z| z.log(1.442_695_040_888_963_7);
    imsqrt: |z| z.polar(z.root().sqrt(), z.angle() / 2.0);
}

pub(super) fn impower(v: &[Val], cx: &Context<'_>) -> R {
    let z = of(&v[0], cx)?;
    let p = n(v, 1, cx)?;
    if z.abs() == 0.0 {
        return if p > 0.0 { show(z) } else { Err(Error::Num) };
    }
    // 整数・半整数でない累乗は、Excel では対数から求めた値と最後のけたまで合う
    let r = if (p * 2.0).fract() == 0.0 {
        z.abs().powf(p)
    } else {
        (z.abs().ln() * p).exp()
    };
    show(z.polar(r, z.angle() * p)?)
}

fn pair(v: &[Val], cx: &Context<'_>) -> Result<(C, C), Error> {
    let (a, b) = (of(&v[0], cx)?, of(&v[1], cx)?);
    let unit = unit(a.unit, b.unit)?;
    Ok((C { unit, ..a }, C { unit, ..b }))
}

pub(super) fn imdiv(v: &[Val], cx: &Context<'_>) -> R {
    let (a, b) = pair(v, cx)?;
    show(a.div(b)?)
}

pub(super) fn imsub(v: &[Val], cx: &Context<'_>) -> R {
    let (a, b) = pair(v, cx)?;
    show(a.with(a.re - b.re, a.im - b.im))
}

/// 引数・範囲の複素数を順にまとめる（空のセルは 0。省いた引数は除く）。
fn fold(args: &[Expr], cx: &Context<'_>, start: C, f: fn(C, C) -> C) -> Val {
    let go = || {
        let mut z = start;
        let mut any = false;
        for e in args.iter().filter(|e| !matches!(e, Expr::Missing)) {
            let mut err = None;
            crate::func::each_cell(&arg(e, cx), cx, &mut |c: Cell<'_>| {
                if err.is_some() {
                    return;
                }
                let r = of(&Val::of(c), cx).and_then(|x| {
                    let unit = unit(z.unit, x.unit).map_err(|_| Error::Value)?;
                    any = true;
                    Ok(C { unit, ..f(z, x) })
                });
                match r {
                    Ok(x) => z = x,
                    Err(e) => err = Some(e),
                }
            });
            if let Some(e) = err {
                return Err(e);
            }
        }
        show(if any { z } else { z.with(0.0, 0.0) })
    };
    done(go())
}

pub(super) fn imsum(args: &[Expr], cx: &Context<'_>) -> Val {
    let zero = C {
        re: 0.0,
        im: 0.0,
        unit: None,
    };
    fold(args, cx, zero, |a, b| a.with(a.re + b.re, a.im + b.im))
}

pub(super) fn improduct(args: &[Expr], cx: &Context<'_>) -> Val {
    let one = C {
        re: 1.0,
        im: 0.0,
        unit: None,
    };
    fold(args, cx, one, |a, b| a.mul(b))
}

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

    /// 平方根で求めた絶対値（`IMLOG10`・`IMLOG2` 用。あふれるときは [`C::abs`]）。
    fn root(self) -> f64 {
        let d = self.re * self.re + self.im * self.im;
        if d.is_finite() && d > f64::MIN_POSITIVE {
            d.sqrt()
        } else {
            self.abs()
        }
    }

    fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    /// `(sin x cosh y, cos x sinh y, cos x cosh y, sin x sinh y)`。
    fn parts(x: f64, y: f64, naive: bool) -> Result<[f64; 4], Error> {
        let (s, c) = sin_cos(x)?;
        let (sh, ch) = if naive {
            // `IMSIN`・`IMCOS` の双曲線関数は、Excel と同じく指数関数の和と差で求める（桁落ちも同じになる）
            let p = y.exp();
            ((p - 1.0 / p) / 2.0, (p + 1.0 / p) / 2.0)
        } else {
            (y.sinh(), y.cosh())
        };
        Ok([s * ch, c * sh, c * ch, s * sh])
    }

    fn sin(self) -> Result<C, Error> {
        let [a, b, ..] = C::parts(self.re, self.im, true)?;
        Ok(self.with(a, b))
    }

    fn cos(self) -> Result<C, Error> {
        let [_, _, a, b] = C::parts(self.re, self.im, true)?;
        Ok(self.with(a, -b))
    }

    fn sinh(self) -> Result<C, Error> {
        let [a, b, ..] = C::parts(self.im, self.re, false)?;
        Ok(self.with(b, a))
    }

    fn cosh(self) -> Result<C, Error> {
        let [_, _, a, b] = C::parts(self.im, self.re, false)?;
        Ok(self.with(a, b))
    }

    /// `(a + bi) / d`（分母が無限大なら 0）。
    fn over(self, a: f64, b: f64, d: f64) -> Result<C, Error> {
        need(d != 0.0)?;
        if d.is_infinite() {
            return Ok(self.with(0.0, 0.0));
        }
        Ok(self.with(a / d, b / d))
    }

    /// 倍角の `(sin 2a, cos 2a, sinh 2b, cosh 2b)`。
    fn double(a: f64, b: f64) -> Result<[f64; 4], Error> {
        let (s, c) = sin_cos(2.0 * a)?;
        Ok([s, c, (2.0 * b).sinh(), (2.0 * b).cosh()])
    }

    // 三角関数の比は、Excel と同じ倍角の式で求める（0 の近くの桁落ちも同じになる）

    fn tan(self) -> Result<C, Error> {
        let [s, c, sh, ch] = C::double(self.re, self.im)?;
        self.over(s, sh, c + ch)
    }

    fn cot(self) -> Result<C, Error> {
        let [s, c, sh, ch] = C::double(self.re, self.im)?;
        self.over(s, -sh, ch - c)
    }

    fn sec(self) -> Result<C, Error> {
        let [_, _, a, b] = C::parts(self.re, self.im, false)?;
        let (_, c) = sin_cos(self.re)?;
        self.over(a, b, c * c + self.im.sinh().powi(2))
    }

    fn csc(self) -> Result<C, Error> {
        let [a, b, ..] = C::parts(self.re, self.im, false)?;
        let (s, _) = sin_cos(self.re)?;
        self.over(a, -b, s * s + (self.im.cosh().powi(2) - 1.0))
    }

    fn sech(self) -> Result<C, Error> {
        let [_, _, a, b] = C::parts(self.im, self.re, false)?;
        let (_, c) = sin_cos(self.im)?;
        self.over(a, -b, c * c + self.re.sinh().powi(2))
    }

    fn csch(self) -> Result<C, Error> {
        let [a, b, ..] = C::parts(self.im, self.re, false)?;
        let (s, _) = sin_cos(self.im)?;
        self.over(b, -a, self.re.sinh().powi(2) + s * s)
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
    imexp: |z| z.polar(z.re.exp().min(f64::MAX), z.im);
    imln: |z| z.ln();
    imlog10: |z| z.ln().map(|l| l.with(z.root().log10(), l.im / std::f64::consts::LN_10));
    imlog2: |z| z.ln().map(|l| l.with(z.root().ln() / std::f64::consts::LN_2, l.im / std::f64::consts::LN_2));
    imsqrt: |z| z.polar(z.abs().sqrt(), z.im.atan2(z.re) / 2.0);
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
    show(z.polar(r, z.im.atan2(z.re) * p)?)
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

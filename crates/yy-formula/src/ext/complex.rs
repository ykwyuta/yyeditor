//! 複素数の関数（`"3+4i"` の文字列で受け渡す）。

use super::{done, n, s};
use crate::eval::{Context, arg};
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

/// 数値の始まりから読めるところまで（符号・指数を含む）。
fn number(t: &str) -> usize {
    let b = t.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let digits = |mut i: usize| {
        while matches!(b.get(i), Some(c) if c.is_ascii_digit() || *c == b'.') {
            i += 1;
        }
        i
    };
    i = digits(i);
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let j = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        if matches!(b.get(j), Some(c) if c.is_ascii_digit()) {
            i = digits(j);
        }
    }
    i
}

fn parse(t: &str) -> Result<C, Error> {
    let value = |x: &str| {
        x.parse::<f64>()
            .ok()
            .filter(|x| x.is_finite())
            .ok_or(Error::Num)
    };
    // 係数（符号だけなら 1）
    let coef = |x: &str| match x {
        "" | "+" => Ok(1.0),
        "-" => Ok(-1.0),
        x => value(x),
    };
    let Some(unit) = t.chars().last().filter(|c| matches!(c, 'i' | 'j')) else {
        return Ok(C {
            re: value(t)?,
            im: 0.0,
            unit: None,
        });
    };
    let body = &t[..t.len() - 1];
    let k = number(body);
    let (re, im) = if k == body.len() {
        (0.0, coef(body)?)
    } else {
        let rest = &body[k..];
        if !rest.starts_with(['+', '-']) || number(rest) != rest.len() {
            return Err(Error::Num);
        }
        (value(&body[..k])?, coef(rest)?)
    };
    Ok(C {
        re,
        im,
        unit: Some(unit),
    })
}

fn of(v: &Val) -> Result<C, Error> {
    match v {
        Val::Empty => Ok(C {
            re: 0.0,
            im: 0.0,
            unit: None,
        }),
        Val::Num(x) => Ok(C {
            re: *x,
            im: 0.0,
            unit: None,
        }),
        Val::Bool(_) => Err(Error::Value),
        Val::Err(e) => Err(*e),
        v => parse(&crate::eval::text(v.cell())?),
    }
}

fn show(z: C) -> R {
    if !z.re.is_finite() || !z.im.is_finite() {
        return Err(Error::Num);
    }
    let u = z.unit.unwrap_or('i');
    let num = |x: f64| crate::eval::text(Cell::Num(x));
    let (re, im) = (num(z.re)?, num(z.im)?);
    if im == "0" || im == "-0" {
        return Ok(Val::text(&re));
    }
    let im = match im.as_str() {
        "1" => String::new(),
        "-1" => "-".to_owned(),
        x => x.to_owned(),
    };
    Ok(Val::text(&if re == "0" || re == "-0" {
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

    fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    fn sin(self) -> C {
        self.with(
            self.re.sin() * self.im.cosh(),
            self.re.cos() * self.im.sinh(),
        )
    }

    fn cos(self) -> C {
        self.with(
            self.re.cos() * self.im.cosh(),
            -self.re.sin() * self.im.sinh(),
        )
    }

    fn sinh(self) -> C {
        self.with(
            self.re.sinh() * self.im.cos(),
            self.re.cosh() * self.im.sin(),
        )
    }

    fn cosh(self) -> C {
        self.with(
            self.re.cosh() * self.im.cos(),
            self.re.sinh() * self.im.sin(),
        )
    }

    fn ln(self) -> Result<C, Error> {
        if self.abs() == 0.0 {
            return Err(Error::Num);
        }
        Ok(self.with(self.abs().ln(), self.im.atan2(self.re)))
    }

    fn one(self) -> C {
        self.with(1.0, 0.0)
    }
}

/// 虚数単位を揃える（`i` と `j` が混ざれば `#VALUE!`）。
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
        pub(super) fn $name(v: &[Val], _: &Context<'_>) -> R {
            let f: fn(C) -> Result<f64, Error> = $f;
            f(of(&v[0])?).map(Val::Num)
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
        pub(super) fn $name(v: &[Val], _: &Context<'_>) -> R {
            let f: fn(C) -> Result<C, Error> = $f;
            show(f(of(&v[0])?)?)
        }
    )*};
}

unary! {
    imconjugate: |z| Ok(z.with(z.re, -z.im));
    imsin: |z| Ok(z.sin());
    imcos: |z| Ok(z.cos());
    imtan: |z| z.sin().div(z.cos());
    imcot: |z| z.cos().div(z.sin());
    imsec: |z| z.one().div(z.cos());
    imcsc: |z| z.one().div(z.sin());
    imsinh: |z| Ok(z.sinh());
    imcosh: |z| Ok(z.cosh());
    imsech: |z| z.one().div(z.cosh());
    imcsch: |z| z.one().div(z.sinh());
    imexp: |z| Ok(z.with(z.re.exp() * z.im.cos(), z.re.exp() * z.im.sin()));
    imln: |z| z.ln();
    imlog10: |z| z.ln().map(|l| l.with(l.re / std::f64::consts::LN_10, l.im / std::f64::consts::LN_10));
    imlog2: |z| z.ln().map(|l| l.with(l.re / std::f64::consts::LN_2, l.im / std::f64::consts::LN_2));
    imsqrt: |z| {
        let (r, t) = (z.abs().sqrt(), z.im.atan2(z.re) / 2.0);
        Ok(z.with(r * t.cos(), r * t.sin()))
    };
}

pub(super) fn impower(v: &[Val], cx: &Context<'_>) -> R {
    let z = of(&v[0])?;
    let p = n(v, 1, cx)?;
    if z.abs() == 0.0 {
        return if p > 0.0 { show(z) } else { Err(Error::Num) };
    }
    let (r, t) = (z.abs().powf(p), z.im.atan2(z.re) * p);
    show(z.with(r * t.cos(), r * t.sin()))
}

fn pair(v: &[Val]) -> Result<(C, C), Error> {
    let (a, b) = (of(&v[0])?, of(&v[1])?);
    let unit = unit(a.unit, b.unit)?;
    Ok((C { unit, ..a }, C { unit, ..b }))
}

pub(super) fn imdiv(v: &[Val], _: &Context<'_>) -> R {
    let (a, b) = pair(v)?;
    show(a.div(b)?)
}

pub(super) fn imsub(v: &[Val], _: &Context<'_>) -> R {
    let (a, b) = pair(v)?;
    show(a.with(a.re - b.re, a.im - b.im))
}

/// 引数・範囲の複素数を順にまとめる（空のセルは除く）。
fn fold(args: &[Expr], cx: &Context<'_>, start: C, f: fn(C, C) -> C) -> Val {
    let go = || {
        let mut z = start;
        let mut any = false;
        for e in args {
            let mut err = None;
            crate::func::each_cell(&arg(e, cx), cx, &mut |c: Cell<'_>| {
                if err.is_some() || matches!(c, Cell::Empty) {
                    return;
                }
                let r = of(&Val::of(c)).and_then(|x| {
                    let unit = unit(z.unit, x.unit)?;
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

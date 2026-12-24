//! 財務の関数。

use super::{done, n, n_or, s};
use crate::eval::{Context, eval, num};
use crate::func::{numbers, opt_num, round_to};
use crate::parse::{Expr, Rounding};
use crate::{Error, Val};

type R = Result<Val, Error>;

/// 支払いの時期（0 = 期末、1 = 期首）。
fn due(v: &[Val], i: usize, cx: &Context<'_>) -> Result<f64, Error> {
    Ok(if n_or(v, i, 0.0, cx)? != 0.0 {
        1.0
    } else {
        0.0
    })
}

/// 定期支払額。
pub(super) fn pmt_of(rate: f64, nper: f64, pv: f64, fv: f64, due: f64) -> Result<f64, Error> {
    if nper == 0.0 {
        return Err(Error::Num);
    }
    if rate == 0.0 {
        return Ok(-(pv + fv) / nper);
    }
    let g = (1.0 + rate).powf(nper);
    Ok(-(pv * g + fv) * rate / ((1.0 + rate * due) * (g - 1.0)))
}

/// 将来価値。
pub(super) fn fv_of(rate: f64, nper: f64, pmt: f64, pv: f64, due: f64) -> f64 {
    if rate == 0.0 {
        return -(pv + pmt * nper);
    }
    let g = (1.0 + rate).powf(nper);
    -(pv * g + pmt * (1.0 + rate * due) * (g - 1.0) / rate)
}

pub(super) fn pmt(v: &[Val], cx: &Context<'_>) -> R {
    pmt_of(
        n(v, 0, cx)?,
        n(v, 1, cx)?,
        n(v, 2, cx)?,
        n_or(v, 3, 0.0, cx)?,
        due(v, 4, cx)?,
    )
    .map(Val::Num)
}

pub(super) fn fv(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Num(fv_of(
        n(v, 0, cx)?,
        n(v, 1, cx)?,
        n(v, 2, cx)?,
        n_or(v, 3, 0.0, cx)?,
        due(v, 4, cx)?,
    )))
}

pub(super) fn pv(v: &[Val], cx: &Context<'_>) -> R {
    let (rate, nper, pmt) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    let (fv, due) = (n_or(v, 3, 0.0, cx)?, due(v, 4, cx)?);
    if rate == 0.0 {
        return Ok(Val::Num(-(fv + pmt * nper)));
    }
    let g = (1.0 + rate).powf(nper);
    Ok(Val::Num(
        -(fv + pmt * (1.0 + rate * due) * (g - 1.0) / rate) / g,
    ))
}

pub(super) fn nper(v: &[Val], cx: &Context<'_>) -> R {
    let (rate, pmt, pv) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    let (fv, due) = (n_or(v, 3, 0.0, cx)?, due(v, 4, cx)?);
    if rate == 0.0 {
        if pmt == 0.0 {
            return Err(Error::Num);
        }
        return Ok(Val::Num(-(pv + fv) / pmt));
    }
    let k = pmt * (1.0 + rate * due) / rate;
    let x = (k - fv) / (k + pv);
    if x <= 0.0 || rate <= -1.0 {
        return Err(Error::Num);
    }
    Ok(Val::Num(x.ln() / (1.0 + rate).ln()))
}

/// `per` 期の利息。
fn ipmt_of(v: &[Val], cx: &Context<'_>) -> Result<(f64, f64), Error> {
    let (rate, per, nper, pv) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?, n(v, 3, cx)?);
    let (fv, due) = (n_or(v, 4, 0.0, cx)?, due(v, 5, cx)?);
    if per < 1.0 || per >= nper + 1.0 {
        return Err(Error::Num);
    }
    let pmt = pmt_of(rate, nper, pv, fv, due)?;
    let i = if due == 1.0 {
        if per == 1.0 {
            0.0
        } else {
            (fv_of(rate, per - 2.0, pmt, pv, 1.0) - pmt) * rate
        }
    } else {
        fv_of(rate, per - 1.0, pmt, pv, 0.0) * rate
    };
    Ok((i, pmt))
}

pub(super) fn ipmt(v: &[Val], cx: &Context<'_>) -> R {
    ipmt_of(v, cx).map(|(i, _)| Val::Num(i))
}

pub(super) fn ppmt(v: &[Val], cx: &Context<'_>) -> R {
    ipmt_of(v, cx).map(|(i, p)| Val::Num(p - i))
}

pub(super) fn sln(v: &[Val], cx: &Context<'_>) -> R {
    let life = n(v, 2, cx)?;
    if life == 0.0 {
        return Err(Error::Div0);
    }
    Ok(Val::Num((n(v, 0, cx)? - n(v, 1, cx)?) / life))
}

/// `f` が 0 になる利率を、ニュートン法（だめなら区間を分けて二分法）で求める。
pub(super) fn solve(f: &dyn Fn(f64) -> f64, guess: f64) -> Result<f64, Error> {
    let mut x = guess;
    for _ in 0..60 {
        let y = f(x);
        let h = (x.abs() * 1e-6).max(1e-8);
        let d = (f(x + h) - f(x - h)) / (2.0 * h);
        if !y.is_finite() || !d.is_finite() || d == 0.0 {
            break;
        }
        let next = x - y / d;
        if next <= -1.0 {
            break;
        }
        if (next - x).abs() < 1e-13 * next.abs().max(1.0) {
            return Ok(next);
        }
        x = next;
    }
    let grid = [
        -0.9999, -0.99, -0.9, -0.7, -0.5, -0.3, -0.2, -0.1, -0.05, -0.01, 0.0, 0.01, 0.05, 0.1,
        0.2, 0.3, 0.5, 1.0, 2.0, 5.0, 10.0, 100.0, 1000.0,
    ];
    let mut best: Option<f64> = None;
    for w in grid.windows(2) {
        let (mut a, mut b) = (w[0], w[1]);
        let (fa, fb) = (f(a), f(b));
        if !fa.is_finite() || !fb.is_finite() || fa.signum() == fb.signum() {
            continue;
        }
        for _ in 0..200 {
            let m = (a + b) / 2.0;
            if f(m).signum() == fa.signum() {
                a = m;
            } else {
                b = m;
            }
        }
        let r = (a + b) / 2.0;
        if best.is_none_or(|x| (r - guess).abs() < (x - guess).abs()) {
            best = Some(r);
        }
    }
    best.ok_or(Error::Num)
}

pub(super) fn rate(v: &[Val], cx: &Context<'_>) -> R {
    let (nper, pmt, pv) = (n(v, 0, cx)?, n(v, 1, cx)?, n(v, 2, cx)?);
    let (fv, due) = (n_or(v, 3, 0.0, cx)?, due(v, 4, cx)?);
    let guess = n_or(v, 5, 0.1, cx)?;
    if nper <= 0.0 || guess <= -1.0 {
        return Err(Error::Num);
    }
    // 0 の近くは級数の極限（利率 0）でつなぐ
    let f = |r: f64| {
        let r = if r.abs() < 1e-10 { 0.0 } else { r };
        fv_of(r, nper, pmt, pv, due) - fv
    };
    solve(&f, guess).map(Val::Num)
}

pub(super) fn npv(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let rate = num(&eval(&args[0], cx), cx.sys)?;
        if rate == -1.0 {
            return Err(Error::Div0);
        }
        let mut t = 0.0;
        for (i, x) in ordered(&args[1..], cx)?.into_iter().enumerate() {
            t += x / (1.0 + rate).powi(i as i32 + 1);
        }
        Ok(Val::Num(t))
    };
    done(go())
}

/// 引数の数値を行の順に。
pub(super) fn ordered(args: &[Expr], cx: &Context<'_>) -> Result<Vec<f64>, Error> {
    let mut out = Vec::new();
    for e in args {
        match crate::eval::arg(e, cx) {
            crate::eval::Arg::V(v) if !matches!(v, Val::Array(_)) => {
                out.extend(numbers(std::slice::from_ref(e), cx)?);
            }
            a => {
                let mut err = None;
                crate::func::each_cell(&a, cx, &mut |c| match c {
                    crate::Cell::Num(x) => out.push(x),
                    crate::Cell::Err(e) => {
                        err.get_or_insert(e);
                    }
                    _ => {}
                });
                if let Some(e) = err {
                    return Err(e);
                }
            }
        }
    }
    Ok(out)
}

pub(super) fn irr(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let v = ordered(&args[..1], cx)?;
        let guess = opt_num(args, 1, 0.1, cx)?;
        if !v.iter().any(|x| *x > 0.0) || !v.iter().any(|x| *x < 0.0) || guess <= -1.0 {
            return Err(Error::Num);
        }
        let f = |r: f64| v.iter().rev().fold(0.0, |a, x| a / (1.0 + r) + x);
        solve(&f, guess).map(Val::Num)
    };
    done(go())
}

/// ユーロに移った国の通貨: 1 ユーロの値（EU が固定した換算率）と、計算する小数の桁数。
const EURO: [(&str, f64, i32); 22] = [
    ("EUR", 1.0, 2),
    ("ATS", 13.7603, 2),
    ("BEF", 40.3399, 0),
    ("BGN", 1.95583, 2),
    ("CYP", 0.585274, 2),
    ("DEM", 1.95583, 2),
    ("EEK", 15.6466, 2),
    ("ESP", 166.386, 0),
    ("FIM", 5.94573, 2),
    ("FRF", 6.55957, 2),
    ("GRD", 340.75, 0),
    ("HRK", 7.5345, 2),
    ("IEP", 0.787564, 2),
    ("ITL", 1936.27, 0),
    ("LTL", 3.4528, 2),
    ("LUF", 40.3399, 0),
    ("LVL", 0.702804, 2),
    ("MTL", 0.4293, 2),
    ("NLG", 2.20371, 2),
    ("PTE", 200.482, 0),
    ("SIT", 239.64, 2),
    ("SKK", 30.126, 2),
];

/// `EUROCONVERT(数値, 変換元通貨, 変換先通貨, [最大精度], [計算精度])`。
pub(super) fn euroconvert(v: &[Val], cx: &Context<'_>) -> R {
    // Excel のアドインは VBA で書かれていて、TRUE を -1 とする
    let x = match v[0] {
        Val::Bool(b) => -f64::from(u8::from(b)),
        _ => n(v, 0, cx)?,
    };
    let find = |i: usize| {
        let name = s(v, i)?.to_ascii_uppercase();
        EURO.iter()
            .find(|e| e.0 == name)
            .copied()
            .ok_or(Error::Value)
    };
    let ((source, from, _), (target, to, digits)) = (find(1)?, find(2)?);
    let full = n_or(v, 3, 0.0, cx)? != 0.0;
    let mut euro = x / from;
    if v.len() > 4 && !matches!(v[4], Val::Empty) {
        let places = n(v, 4, cx)?.round_ties_even();
        if places < 3.0 {
            return Err(Error::Value);
        }
        euro = round_to(euro, places.min(300.0) as i32, Rounding::HalfUp);
    }
    if source == target {
        return Ok(Val::Num(x));
    }
    let y = euro * to;
    Ok(Val::Num(if full {
        y
    } else {
        round_to(y, digits, Rounding::HalfUp)
    }))
}

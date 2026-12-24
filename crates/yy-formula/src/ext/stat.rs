//! 統計の関数。

use super::{Array, array, done, lift, matrix};
use crate::eval::{Arg, Bound, Context, Raw, Scope, arg, eval, num, num_cmp, resolve};
use crate::func::{Agg, each_cell_any_order, ifs, numbers, percentile_of, ranges, sort_numbers};
use crate::parse::{Area, Expr};
use crate::{Cell, Error, Val};

type N = Result<f64, Error>;

pub(super) fn counta(args: &[Expr], cx: &Context<'_>) -> Val {
    let mut n = 0u64;
    for e in args {
        match arg(e, cx) {
            Arg::V(v) if !matches!(v, Val::Array(_)) => {
                n += u64::from(!matches!(v, Val::Empty) || matches!(e, Expr::Missing));
            }
            // 配列の要素は、空のセルから来たものも数える
            Arg::V(Val::Array(a)) => n += a.data.len() as u64,
            a => each_cell_any_order(&a, cx, &mut |c| n += u64::from(!matches!(c, Cell::Empty))),
        }
    }
    Val::Num(n as f64)
}

pub(super) fn countblank(args: &[Expr], cx: &Context<'_>) -> Val {
    match crate::eval::reference(&args[0], cx) {
        Some(Ok((sheet, a))) => {
            // 使っている範囲の外も空として数える（Excel の行・列の数まで）
            let rows = a.r1.min(1_048_575).saturating_sub(a.r0) + 1;
            let cols = u64::from(a.c1.min(crate::MAX_COL).saturating_sub(a.c0)) + 1;
            let mut filled = 0u64;
            if let Some(used) = crate::eval::clamp(cx, sheet, &a) {
                each_cell_any_order(&Arg::R(sheet, Some(used)), cx, &mut |c| {
                    filled += u64::from(!matches!(c, Cell::Empty | Cell::Text("")));
                });
            }
            Val::Num(rows.saturating_mul(cols).saturating_sub(filled) as f64)
        }
        Some(Err(e)) => Val::Err(e),
        None => Val::Err(Error::Value),
    }
}

pub(super) fn countif(args: &[Expr], cx: &Context<'_>) -> Val {
    ifs(args, cx, Agg::Count)
}

pub(super) fn averageifs(args: &[Expr], cx: &Context<'_>) -> Val {
    ifs(args, cx, Agg::Average)
}

pub(super) fn maxifs(args: &[Expr], cx: &Context<'_>) -> Val {
    ifs(args, cx, Agg::Max)
}

pub(super) fn minifs(args: &[Expr], cx: &Context<'_>) -> Val {
    ifs(args, cx, Agg::Min)
}

pub(super) fn sumif(args: &[Expr], cx: &Context<'_>) -> Val {
    one_if(args, cx, Agg::Sum)
}

pub(super) fn averageif(args: &[Expr], cx: &Context<'_>) -> Val {
    one_if(args, cx, Agg::Average)
}

/// `SUMIF`・`AVERAGEIF`: 合計範囲は左上だけを使い、大きさは条件範囲に合わせる。
fn one_if(args: &[Expr], cx: &Context<'_>, agg: Agg) -> Val {
    // 範囲は 1 回だけ求めて、名前で渡す
    let range = resolve(&args[0], cx);
    let target = match args.get(2) {
        None | Some(Expr::Missing) => range.clone(),
        Some(t) => match (&range, resolve(t, cx)) {
            (Raw::V(Val::Err(e)), _) => return Val::Err(*e),
            (Raw::R(_, c), Raw::R(s, a)) => Raw::R(s, resized(&a, c)),
            (_, t) => t,
        },
    };
    let (r, t): (std::sync::Arc<str>, std::sync::Arc<str>) = ("\u{1}r".into(), "\u{1}t".into());
    let scope = Scope::push(cx.scope, r.clone(), Bound::Raw(range))
        .and_then(|s| Scope::push(Some(&s), t.clone(), Bound::Raw(target)));
    if scope.is_none() {
        return Val::Err(Error::Num);
    }
    let cx = Context {
        scope: scope.as_ref(),
        ..*cx
    };
    ifs(&[Expr::Name(t), Expr::Name(r), args[1].clone()], &cx, agg)
}

/// `a` の左上から `like` の大きさの範囲。
fn resized(a: &Area, like: &Area) -> Area {
    let mut a = *a;
    a.kind = like.kind;
    a.r1 = if like.r1 == u64::MAX {
        a.r0 = 0;
        u64::MAX
    } else {
        a.r0.saturating_add(like.r1 - like.r0)
    };
    a.c1 = if like.c1 == u32::MAX {
        a.c0 = 0;
        u32::MAX
    } else {
        a.c0.saturating_add(like.c1 - like.c0)
    };
    a.abs[2] = a.abs[0];
    a.abs[3] = a.abs[1];
    a
}

/// `AVERAGEA`・`MAXA`・`MINA` の数値（範囲の中の文字列は 0、真偽値は 1・0）。
fn numbers_a(args: &[Expr], cx: &Context<'_>) -> Result<Vec<f64>, Error> {
    let mut out = Vec::new();
    for e in args {
        match arg(e, cx) {
            Arg::V(v) if !matches!(v, Val::Array(_)) => {
                if !matches!(v, Val::Empty) {
                    out.push(num(&v, cx.sys)?);
                }
            }
            a => {
                let mut err = None;
                each_cell_any_order(&a, cx, &mut |c| match c {
                    Cell::Num(x) => out.push(x),
                    Cell::Bool(b) => out.push(f64::from(u8::from(b))),
                    Cell::Text(_) => out.push(0.0),
                    Cell::Err(e) => {
                        err.get_or_insert(e);
                    }
                    Cell::Empty => {}
                });
                if let Some(e) = err {
                    return Err(e);
                }
            }
        }
    }
    Ok(out)
}

pub(super) fn mean(v: &[f64]) -> N {
    if v.is_empty() {
        Err(Error::Div0)
    } else {
        Ok(v.iter().sum::<f64>() / v.len() as f64)
    }
}

pub(super) fn averagea(args: &[Expr], cx: &Context<'_>) -> Val {
    done(numbers_a(args, cx).and_then(|v| mean(&v)).map(Val::Num))
}

pub(super) fn maxa(args: &[Expr], cx: &Context<'_>) -> Val {
    done(numbers_a(args, cx).map(|v| Val::Num(v.into_iter().reduce(f64::max).unwrap_or(0.0))))
}

pub(super) fn mina(args: &[Expr], cx: &Context<'_>) -> Val {
    done(numbers_a(args, cx).map(|v| Val::Num(v.into_iter().reduce(f64::min).unwrap_or(0.0))))
}

fn kth(args: &[Expr], cx: &Context<'_>, large: bool) -> Val {
    let mut v = match numbers(&args[..1], cx) {
        Ok(v) => v,
        Err(e) => return Val::Err(e),
    };
    sort_numbers(&mut v);
    lift(&[eval(&args[1], cx)], &|k| {
        done(num(&k[0], cx.sys).and_then(|k| {
            let k = k.ceil();
            if k < 1.0 || k > v.len() as f64 {
                return Err(Error::Num);
            }
            let k = k as usize;
            Ok(Val::Num(if large { v[v.len() - k] } else { v[k - 1] }))
        }))
    })
}

pub(super) fn large(args: &[Expr], cx: &Context<'_>) -> Val {
    kth(args, cx, true)
}

pub(super) fn small(args: &[Expr], cx: &Context<'_>) -> Val {
    kth(args, cx, false)
}

fn rank(args: &[Expr], cx: &Context<'_>, avg: bool) -> Val {
    let v = match numbers(&args[1..2], cx) {
        Ok(v) => v,
        Err(e) => return Val::Err(e),
    };
    let asc = match crate::func::opt_bool(args, 2, false, cx) {
        Ok(a) => a,
        Err(e) => return Val::Err(e),
    };
    lift(&[eval(&args[0], cx)], &|x| {
        done(num(&x[0], cx.sys).and_then(|x| {
            let (mut before, mut same) = (0u64, 0u64);
            for &y in &v {
                let o = num_cmp(y, x);
                if o.is_eq() {
                    same += 1;
                } else if o.is_lt() == asc {
                    before += 1;
                }
            }
            if same == 0 {
                return Err(Error::NA);
            }
            let tie = if avg { (same - 1) as f64 / 2.0 } else { 0.0 };
            Ok(Val::Num(before as f64 + 1.0 + tie))
        }))
    })
}

pub(super) fn rank_eq(args: &[Expr], cx: &Context<'_>) -> Val {
    rank(args, cx, false)
}

pub(super) fn rank_avg(args: &[Expr], cx: &Context<'_>) -> Val {
    rank(args, cx, true)
}

/// 平均との差の 2 乗の合計。
fn dev2(v: &[f64]) -> N {
    let m = mean(v)?;
    Ok(v.iter().map(|x| (x - m) * (x - m)).sum())
}

/// 分散（`sample` は標本から）。
pub(super) fn variance(v: &[f64], sample: bool) -> N {
    let n = v.len() as f64 - f64::from(u8::from(sample));
    if n <= 0.0 {
        return Err(Error::Div0);
    }
    Ok(dev2(v)? / n)
}

macro_rules! over_numbers {
    ($($name:ident => $f:expr;)*) => {$(
        pub(super) fn $name(args: &[Expr], cx: &Context<'_>) -> Val {
            let f: fn(&[f64]) -> N = $f;
            done(numbers(args, cx).and_then(|v| f(&v)).map(Val::Num))
        }
    )*};
}

over_numbers! {
    stdev_s => |v| variance(v, true).map(f64::sqrt);
    stdev_p => |v| variance(v, false).map(f64::sqrt);
    var_s => |v| variance(v, true);
    var_p => |v| variance(v, false);
    devsq => |v| if v.is_empty() { Err(Error::Num) } else { dev2(v) };
    avedev => |v| {
        if v.is_empty() {
            return Err(Error::Num);
        }
        let m = mean(v)?;
        Ok(v.iter().map(|x| (x - m).abs()).sum::<f64>() / v.len() as f64)
    };
    geomean => |v| {
        if v.is_empty() || v.iter().any(|x| *x <= 0.0) {
            return Err(Error::Num);
        }
        Ok((v.iter().map(|x| x.ln()).sum::<f64>() / v.len() as f64).exp())
    };
    harmean => |v| {
        if v.is_empty() || v.iter().any(|x| *x <= 0.0) {
            return Err(Error::Num);
        }
        Ok(v.len() as f64 / v.iter().map(|x| 1.0 / x).sum::<f64>())
    };
}

/// `MODE`: 最も多く現れる値（同じ数なら先に出たもの。重複がなければ `#N/A`）。
pub(super) fn mode(args: &[Expr], cx: &Context<'_>) -> Val {
    done(numbers(args, cx).and_then(|v| mode_of(&v)))
}

pub(super) fn mode_of(v: &[f64]) -> Result<Val, Error> {
    let mut seen: std::collections::HashMap<u64, (u64, usize)> = Default::default();
    for (i, &x) in v.iter().enumerate() {
        let x = if x == 0.0 { 0.0 } else { x };
        seen.entry(x.to_bits()).or_insert((0, i)).0 += 1;
    }
    let best = seen
        .into_iter()
        .filter(|(_, (n, _))| *n > 1)
        .max_by_key(|(_, (n, first))| (*n, std::cmp::Reverse(*first)));
    match best {
        Some((bits, _)) => Ok(Val::Num(f64::from_bits(bits))),
        None => Err(Error::NA),
    }
}

fn quartile(args: &[Expr], cx: &Context<'_>, inc: bool) -> Val {
    let go = || {
        let q = num(&eval(&args[1], cx), cx.sys)?;
        quartile_of(numbers(&args[..1], cx)?, q, inc)
    };
    done(go())
}

pub(super) fn quartile_of(v: Vec<f64>, q: f64, inc: bool) -> Result<Val, Error> {
    let q = q.trunc();
    let ok = if inc { 0.0..=4.0 } else { 1.0..=3.0 };
    if !ok.contains(&q) {
        return Err(Error::Num);
    }
    Ok(percentile_of(v, q / 4.0, inc))
}

pub(super) fn quartile_inc(args: &[Expr], cx: &Context<'_>) -> Val {
    quartile(args, cx, true)
}

pub(super) fn quartile_exc(args: &[Expr], cx: &Context<'_>) -> Val {
    quartile(args, cx, false)
}

/// 2 つの範囲の、どちらも数値の組の集計。
struct Pairs {
    n: f64,
    mx: f64,
    my: f64,
    sxx: f64,
    syy: f64,
    sxy: f64,
}

/// 2 つの範囲の同じ位置にある、どちらも数値の組（1 つもなければ `#DIV/0!`）。
pub(super) fn paired(x: &Expr, y: &Expr, cx: &Context<'_>) -> Result<Vec<(f64, f64)>, Error> {
    let rs = ranges(&[x, y], cx)?;
    let count = |i: usize| {
        let (r, c) = rs[i].shape();
        r.saturating_mul(c)
    };
    if count(0) != count(1) {
        return Err(Error::NA);
    }
    if count(0) > 100_000_000 {
        return Err(Error::Num);
    }
    let mut err = None;
    let mut read = |i: usize| {
        let mut v = vec![f64::NAN; count(i) as usize];
        rs[i].each(cx, &mut |k, c| match c {
            Cell::Num(x) => v[k] = x,
            Cell::Err(e) => {
                err.get_or_insert(e);
            }
            _ => {}
        });
        v
    };
    let (xs, ys) = (read(0), read(1));
    if let Some(e) = err {
        return Err(e);
    }
    let v: Vec<(f64, f64)> = xs
        .into_iter()
        .zip(ys)
        .filter(|(a, b)| !a.is_nan() && !b.is_nan())
        .collect();
    if v.is_empty() {
        return Err(Error::Div0);
    }
    Ok(v)
}

/// `x`・`y` の引数から組を作る。
fn pairs(x: &Expr, y: &Expr, cx: &Context<'_>) -> Result<Pairs, Error> {
    let v = paired(x, y, cx)?;
    let n = v.len() as f64;
    let mx = v.iter().map(|p| p.0).sum::<f64>() / n;
    let my = v.iter().map(|p| p.1).sum::<f64>() / n;
    let mut p = Pairs {
        n,
        mx,
        my,
        sxx: 0.0,
        syy: 0.0,
        sxy: 0.0,
    };
    for (x, y) in v {
        p.sxx += (x - mx) * (x - mx);
        p.syy += (y - my) * (y - my);
        p.sxy += (x - mx) * (y - my);
    }
    Ok(p)
}

pub(super) fn div(a: f64, b: f64) -> N {
    if b == 0.0 {
        Err(Error::Div0)
    } else {
        Ok(a / b)
    }
}

pub(super) fn correl(args: &[Expr], cx: &Context<'_>) -> Val {
    done(
        pairs(&args[0], &args[1], cx)
            .and_then(|p| div(p.sxy, (p.sxx * p.syy).sqrt()))
            .map(Val::Num),
    )
}

pub(super) fn rsq(args: &[Expr], cx: &Context<'_>) -> Val {
    done(
        pairs(&args[1], &args[0], cx)
            .and_then(|p| div(p.sxy * p.sxy, p.sxx * p.syy))
            .map(Val::Num),
    )
}

pub(super) fn slope(args: &[Expr], cx: &Context<'_>) -> Val {
    done(
        pairs(&args[1], &args[0], cx)
            .and_then(|p| div(p.sxy, p.sxx))
            .map(Val::Num),
    )
}

pub(super) fn intercept(args: &[Expr], cx: &Context<'_>) -> Val {
    done(
        pairs(&args[1], &args[0], cx)
            .and_then(|p| Ok(p.my - div(p.sxy, p.sxx)? * p.mx))
            .map(Val::Num),
    )
}

pub(super) fn forecast(args: &[Expr], cx: &Context<'_>) -> Val {
    let line =
        pairs(&args[2], &args[1], cx).and_then(|p| div(p.sxy, p.sxx).map(|b| (p.my - b * p.mx, b)));
    let (a, b) = match line {
        Ok(l) => l,
        Err(e) => return Val::Err(e),
    };
    lift(&[eval(&args[0], cx)], &|x| {
        done(num(&x[0], cx.sys).map(|x| Val::Num(a + b * x)))
    })
}

/// 回帰直線の標準誤差。
pub(super) fn steyx(args: &[Expr], cx: &Context<'_>) -> Val {
    done(
        pairs(&args[1], &args[0], cx)
            .and_then(|p| {
                if p.n < 3.0 {
                    return Err(Error::Div0);
                }
                Ok(((p.syy - div(p.sxy * p.sxy, p.sxx)?).max(0.0) / (p.n - 2.0)).sqrt())
            })
            .map(Val::Num),
    )
}

/// 平均からの差を標準偏差で割った値の `k` 乗の合計。
fn moment(v: &[f64], sample: bool, k: i32) -> N {
    let s = variance(v, sample)?.sqrt();
    if s == 0.0 {
        return Err(Error::Div0);
    }
    let m = mean(v)?;
    Ok(v.iter().map(|x| ((x - m) / s).powi(k)).sum())
}

pub(super) fn skew(args: &[Expr], cx: &Context<'_>) -> Val {
    done(numbers(args, cx).and_then(|v| {
        let n = v.len() as f64;
        if n < 3.0 {
            return Err(Error::Div0);
        }
        Ok(Val::Num(moment(&v, true, 3)? * n / ((n - 1.0) * (n - 2.0))))
    }))
}

pub(super) fn skew_p(args: &[Expr], cx: &Context<'_>) -> Val {
    done(numbers(args, cx).and_then(|v| {
        let n = v.len() as f64;
        if n < 3.0 {
            return Err(Error::Div0);
        }
        Ok(Val::Num(moment(&v, false, 3)? / n))
    }))
}

pub(super) fn kurt(args: &[Expr], cx: &Context<'_>) -> Val {
    done(numbers(args, cx).and_then(|v| {
        let n = v.len() as f64;
        if n < 4.0 {
            return Err(Error::Div0);
        }
        let a = n * (n + 1.0) / ((n - 1.0) * (n - 2.0) * (n - 3.0));
        let b = 3.0 * (n - 1.0) * (n - 1.0) / ((n - 2.0) * (n - 3.0));
        Ok(Val::Num(a * moment(&v, true, 4)? - b))
    }))
}

pub(super) fn covariance_p(args: &[Expr], cx: &Context<'_>) -> Val {
    done(pairs(&args[0], &args[1], cx).map(|p| Val::Num(p.sxy / p.n)))
}

pub(super) fn covariance_s(args: &[Expr], cx: &Context<'_>) -> Val {
    done(
        pairs(&args[0], &args[1], cx)
            .and_then(|p| div(p.sxy, p.n - 1.0))
            .map(Val::Num),
    )
}

/// `FREQUENCY(データ, 区間)`: 区間ごとの数（区間の数 + 1 行の配列）。
pub(super) fn frequency(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let mut data = numbers(&args[..1], cx)?;
        sort_numbers(&mut data);
        let bins: std::sync::Arc<Array> = matrix(&args[1], cx)?;
        let bins: Vec<f64> = bins
            .data
            .iter()
            .filter_map(|v| match v {
                Val::Num(x) => Some(*x),
                _ => None,
            })
            .collect();
        let mut order: Vec<usize> = (0..bins.len()).collect();
        order.sort_by(|a, b| bins[*a].total_cmp(&bins[*b]));
        let mut out = vec![Val::Num(0.0); bins.len() + 1];
        let mut done = 0;
        for i in order {
            let upto = data.partition_point(|x| *x <= bins[i]);
            out[i] = Val::Num((upto - done) as f64);
            done = upto;
        }
        out[bins.len()] = Val::Num((data.len() - done) as f64);
        Ok(array(out.len(), 1, out))
    };
    done(go())
}

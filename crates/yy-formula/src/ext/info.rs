//! 値の種類を調べる関数・論理の関数。

use super::n;
use crate::eval::{Context, Raw, compare, eval, zip};
use crate::func::{and_or_values, truth};
use crate::parse::Expr;
use crate::{Error, Val};

type R = Result<Val, Error>;

macro_rules! is {
    ($($name:ident => $p:pat,)*) => {$(
        pub(super) fn $name(v: &[Val], _: &Context<'_>) -> R {
            Ok(Val::Bool(matches!(&v[0], $p)))
        }
    )*};
}

is! {
    isblank => Val::Empty,
    isnumber => Val::Num(_),
    istext => Val::Text(_),
    islogical => Val::Bool(_),
    iserror => Val::Err(_),
    isna => Val::Err(Error::NA),
}

pub(super) fn isnontext(v: &[Val], _: &Context<'_>) -> R {
    Ok(Val::Bool(!matches!(&v[0], Val::Text(_))))
}

pub(super) fn iserr(v: &[Val], _: &Context<'_>) -> R {
    Ok(Val::Bool(matches!(&v[0], Val::Err(e) if *e != Error::NA)))
}

pub(super) fn iseven(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Bool(n(v, 0, cx)?.trunc() % 2.0 == 0.0))
}

pub(super) fn isodd(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Bool(n(v, 0, cx)?.trunc() % 2.0 != 0.0))
}

pub(super) fn to_n(v: &[Val], _: &Context<'_>) -> R {
    Ok(match &v[0] {
        Val::Num(x) => Val::Num(*x),
        Val::Bool(b) => Val::Num(f64::from(u8::from(*b))),
        _ => Val::Num(0.0),
    })
}

pub(super) fn to_t(v: &[Val], _: &Context<'_>) -> R {
    Ok(match &v[0] {
        Val::Text(s) => Val::Text(s.clone()),
        _ => Val::text(""),
    })
}

pub(super) fn na(_: &[Val], _: &Context<'_>) -> R {
    Err(Error::NA)
}

pub(super) fn error_type(v: &[Val], _: &Context<'_>) -> R {
    let Val::Err(e) = &v[0] else {
        return Err(Error::NA);
    };
    Ok(Val::Num(match e {
        Error::Null => 1.0,
        Error::Div0 => 2.0,
        Error::Value => 3.0,
        Error::Ref => 4.0,
        Error::Name => 5.0,
        Error::Num => 6.0,
        Error::NA => 7.0,
        Error::Spill => 9.0,
        Error::Calc => 14.0,
    }))
}

pub(super) fn type_(args: &[Expr], cx: &Context<'_>) -> Val {
    Val::Num(match eval(&args[0], cx) {
        Val::Empty | Val::Num(_) => 1.0,
        Val::Text(_) => 2.0,
        Val::Bool(_) => 4.0,
        Val::Err(_) => 16.0,
        Val::Array(_) => 64.0,
        Val::Lambda(_) => 128.0,
    })
}

pub(super) fn not(v: &[Val], _: &Context<'_>) -> R {
    truth(&v[0]).map(|b| Val::Bool(!b))
}

pub(super) fn xor(args: &[Expr], cx: &Context<'_>) -> Val {
    let mut trues = 0u64;
    let mut seen = false;
    match and_or_values(args, cx, &mut |b| {
        seen = true;
        trues += u64::from(b);
    }) {
        Err(e) => Val::Err(e),
        Ok(()) if seen => Val::Bool(trues % 2 == 1),
        Ok(()) => Val::Err(Error::Value),
    }
}

pub(super) fn ifna(args: &[Expr], cx: &Context<'_>) -> Val {
    let get = |e: &Expr| match e {
        Expr::Missing => Val::Num(0.0),
        e => eval(e, cx),
    };
    match get(&args[0]) {
        Val::Err(Error::NA) => get(&args[1]),
        Val::Array(a) if a.data.contains(&Val::Err(Error::NA)) => {
            zip(&Val::Array(a), &get(&args[1]), &|v, alt| match v {
                Val::Err(Error::NA) => alt.clone(),
                v => v.clone(),
            })
        }
        v => v,
    }
}

/// `SWITCH(式, 値1, 結果1, …, [既定])`。
pub(super) fn switch(args: &[Expr], cx: &Context<'_>) -> Raw {
    let key = eval(&args[0], cx);
    if let Val::Array(_) = key {
        // 配列なら要素ごと（値・結果はすべて計算する）
        let vals: Vec<Val> = std::iter::once(key)
            .chain(args[1..].iter().map(|a| eval(a, cx)))
            .collect();
        return Raw::V(super::lift(&vals, &|v| {
            pick(&v[0], v.len() - 1, &|i| v[i + 1].clone())
        }));
    }
    // 選んだものは参照のまま返す
    let count = args.len() - 1;
    let at = chosen(&key, count, &|i| eval_or_zero(&args[i + 1], cx));
    match at {
        Ok(i) => match &args[i + 1] {
            Expr::Missing => Raw::V(Val::Num(0.0)),
            e => crate::eval::resolve(e, cx),
        },
        Err(e) => Raw::err(e),
    }
}

fn eval_or_zero(e: &Expr, cx: &Context<'_>) -> Val {
    match e {
        Expr::Missing => Val::Num(0.0),
        e => eval(e, cx),
    }
}

fn pick(key: &Val, count: usize, get: &dyn Fn(usize) -> Val) -> Val {
    chosen(key, count, get).map_or_else(Val::Err, get)
}

/// 選ぶ結果の位置（`count` 個の「値・結果」の並びの中）。
fn chosen(key: &Val, count: usize, get: &dyn Fn(usize) -> Val) -> Result<usize, Error> {
    if let Val::Err(e) = key {
        return Err(*e);
    }
    let mut i = 0;
    while i + 1 < count {
        if compare(key.cell(), get(i).cell())?.is_eq() {
            return Ok(i + 1);
        }
        i += 2;
    }
    if i < count { Ok(i) } else { Err(Error::NA) }
}

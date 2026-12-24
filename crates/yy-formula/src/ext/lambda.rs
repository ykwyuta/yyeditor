//! `LET`・`LAMBDA` と、`LAMBDA` を受け取る関数（`MAP`・`REDUCE`・`SCAN`・`BYROW`・`BYCOL`・`MAKEARRAY`）。
//!
//! 名前は [`Scope`]（内側から外側へのつながり）で持つ。範囲は範囲のまま渡す（`SUMIF`・`ROW` なども使える）。

use std::sync::Arc;

use super::refs::{part, used};
use crate::eval::{Bound, Context, MAX_ARRAY, Param, Raw, Scope, bound, eval, resolve};
use crate::func::opt_num;
use crate::parse::{Area, Expr};
use crate::{Array, Error, Lambda, Val};

/// `LET(名前1, 値1, [名前2, 値2, …], 計算)`。
pub(super) fn let_(args: &[Expr], cx: &Context<'_>) -> Raw {
    let Some((calc, pairs)) = args.split_last() else {
        return Raw::err(Error::Value);
    };
    if pairs.is_empty() || pairs.len() % 2 != 0 {
        return Raw::err(Error::Value);
    }
    let mut scope = cx.scope.cloned();
    for p in pairs.chunks_exact(2) {
        let Expr::Name(name) = &p[0] else {
            return Raw::err(Error::Value);
        };
        let v = match &p[1] {
            Expr::Missing => Bound::Raw(Raw::V(Val::Empty)),
            e => bound(
                e,
                &Context {
                    scope: scope.as_ref(),
                    ..*cx
                },
            ),
        };
        scope = Scope::push(scope.as_ref(), name.clone(), v);
        if scope.is_none() {
            return Raw::err(Error::Num);
        }
    }
    resolve(
        calc,
        &Context {
            scope: scope.as_ref(),
            ..*cx
        },
    )
}

/// `LAMBDA([引数, …], 計算)`。
pub(super) fn lambda(args: &[Expr], cx: &Context<'_>) -> Raw {
    let Some((body, names)) = args.split_last() else {
        return Raw::err(Error::Value);
    };
    let mut params = Vec::with_capacity(names.len());
    for n in names {
        let Expr::Name(n) = n else {
            return Raw::err(Error::Value);
        };
        let inner = n.strip_prefix('[').and_then(|x| x.strip_suffix(']'));
        params.push(Param {
            name: inner.map_or_else(|| n.clone(), Arc::from),
            optional: inner.is_some(),
        });
    }
    Raw::V(Val::Lambda(Arc::new(Lambda::new(params, body.clone(), cx))))
}

/// `ISOMITTED(引数)`。
pub(super) fn isomitted(args: &[Expr], cx: &Context<'_>) -> Val {
    Val::Bool(
        matches!(&args[0], Expr::Name(n) if matches!(Scope::find(cx.scope, n), Some(Bound::Omitted))),
    )
}

fn function(e: &Expr, cx: &Context<'_>) -> Result<Arc<Lambda>, Error> {
    match eval(e, cx) {
        Val::Lambda(l) => Ok(l),
        Val::Err(e) => Err(e),
        _ => Err(Error::Value),
    }
}

/// 配列の引数（範囲は範囲のまま）。
enum Source {
    Area(usize, Area),
    Array(Arc<Array>),
}

impl Source {
    fn new(e: &Expr, cx: &Context<'_>) -> Result<Source, Error> {
        match resolve(e, cx) {
            Raw::R(s, a) => {
                let a = used(cx, s, &a);
                if a.rows().saturating_mul(u64::from(a.cols())) > MAX_ARRAY {
                    return Err(Error::Calc);
                }
                Ok(Source::Area(s, a))
            }
            Raw::V(Val::Lambda(_)) => Err(Error::Value),
            r => super::to_matrix(r.val(cx)).map(Source::Array),
        }
    }

    fn size(&self) -> (usize, usize) {
        match self {
            Source::Area(_, a) => (a.rows() as usize, a.cols() as usize),
            Source::Array(a) => (a.rows, a.cols),
        }
    }

    /// 1 つの要素（はみ出せば `#N/A`）。
    fn cell(&self, r: usize, c: usize) -> Bound {
        let (rows, cols) = self.size();
        Bound::Raw(if r >= rows || c >= cols {
            Raw::err(Error::NA)
        } else {
            match self {
                Source::Area(s, a) => {
                    Raw::R(*s, part(a, (r as u64, r as u64), (c as u32, c as u32)))
                }
                Source::Array(a) => Raw::V(a.get(r, c).clone()),
            }
        })
    }

    /// `i` 番目の行（`by_row`）・列。
    fn line(&self, i: usize, by_row: bool) -> Bound {
        let (rows, cols) = self.size();
        Bound::Raw(match self {
            Source::Area(s, a) => Raw::R(
                *s,
                if by_row {
                    part(a, (i as u64, i as u64), (0, cols as u32 - 1))
                } else {
                    part(a, (0, rows as u64 - 1), (i as u32, i as u32))
                },
            ),
            Source::Array(a) => Raw::V(Val::Array(Arc::new(if by_row {
                Array::new(1, cols, (0..cols).map(|c| a.get(i, c).clone()).collect())
            } else {
                Array::new(rows, 1, (0..rows).map(|r| a.get(r, i).clone()).collect())
            }))),
        })
    }
}

/// 呼んだ結果を 1 つの値にする（配列は全体を `#CALC!` にする）。
fn single(r: Raw, cx: &Context<'_>) -> Result<Val, Error> {
    if matches!(r, Raw::Many(..)) {
        return Err(Error::Calc);
    }
    match r.val(cx) {
        Val::Array(a) if a.data.len() == 1 => Ok(a.data[0].clone()),
        Val::Array(_) => Err(Error::Calc),
        Val::Empty => Ok(Val::Num(0.0)),
        v => Ok(v),
    }
}

/// `SINGLE(値)`（`@` と同じ）。
pub(super) fn single_value(args: &[Expr], cx: &Context<'_>) -> Raw {
    resolve(&Expr::At(Box::new(args[0].clone())), cx)
}

/// 引数の数が合わなければ `#VALUE!`（要素ごとではなく全体）。
fn check(l: &Lambda, n: usize) -> Result<(), Error> {
    if l.accepts(n) {
        Ok(())
    } else {
        Err(Error::Value)
    }
}

fn done(r: Result<Val, Error>) -> Val {
    r.unwrap_or_else(Val::Err)
}

/// `MAP(配列1, [配列2, …], LAMBDA)`。
pub(super) fn map(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let (f, arrays) = args.split_last().ok_or(Error::Value)?;
        let src = arrays
            .iter()
            .map(|e| Source::new(e, cx))
            .collect::<Result<Vec<_>, _>>()?;
        let f = function(f, cx)?;
        check(&f, src.len())?;
        let rows = src.iter().map(|s| s.size().0).max().unwrap_or(0);
        let cols = src.iter().map(|s| s.size().1).max().unwrap_or(0);
        if rows as u64 * cols as u64 > MAX_ARRAY {
            return Err(Error::Calc);
        }
        let mut data = Vec::with_capacity(rows * cols);
        for r in 0..rows {
            for c in 0..cols {
                let v = src.iter().map(|s| s.cell(r, c)).collect();
                data.push(single(f.invoke(v, cx), cx)?);
            }
        }
        Ok(super::array(rows, cols, data))
    };
    done(go())
}

/// `REDUCE`・`SCAN` の本体（`step` は 1 回ごとの結果）。
fn fold(
    args: &[Expr],
    cx: &Context<'_>,
    step: &mut dyn FnMut(&Raw) -> Result<(), Error>,
) -> Result<(Raw, (usize, usize)), Error> {
    let mut acc = match &args[0] {
        Expr::Missing => None,
        e => Some(resolve(e, cx)),
    };
    let src = Source::new(&args[1], cx)?;
    let f = function(&args[2], cx)?;
    check(&f, 2)?;
    let (rows, cols) = src.size();
    for r in 0..rows {
        for c in 0..cols {
            let v = src.cell(r, c);
            // 初期値がなければ、始めの要素から
            let next = match (acc.take(), v) {
                (None, Bound::Raw(x)) => x,
                (None, Bound::Omitted) => Raw::V(Val::Empty),
                (Some(a), v) => f.invoke(vec![Bound::Raw(a), v], cx),
            };
            step(&next)?;
            acc = Some(next);
        }
    }
    Ok((acc.unwrap_or(Raw::V(Val::Empty)), (rows, cols)))
}

/// `REDUCE([初期値], 配列, LAMBDA(累計, 値, …))`。
pub(super) fn reduce(args: &[Expr], cx: &Context<'_>) -> Raw {
    match fold(args, cx, &mut |_| Ok(())) {
        Ok((r, _)) => r,
        Err(e) => Raw::err(e),
    }
}

/// `SCAN([初期値], 配列, LAMBDA(累計, 値, …))`。
pub(super) fn scan(args: &[Expr], cx: &Context<'_>) -> Val {
    let mut data = Vec::new();
    let r = fold(args, cx, &mut |r| {
        data.push(single(r.clone(), cx)?);
        Ok(())
    });
    match r {
        Ok((_, (rows, cols))) => super::array(rows, cols, data),
        Err(e) => Val::Err(e),
    }
}

fn by(args: &[Expr], cx: &Context<'_>, by_row: bool) -> Val {
    let go = || {
        let src = Source::new(&args[0], cx)?;
        let f = function(&args[1], cx)?;
        check(&f, 1)?;
        let (rows, cols) = src.size();
        let n = if by_row { rows } else { cols };
        let data = (0..n)
            .map(|i| single(f.invoke(vec![src.line(i, by_row)], cx), cx))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(if by_row {
            super::array(n, 1, data)
        } else {
            super::array(1, n, data)
        })
    };
    done(go())
}

/// `BYROW(配列, LAMBDA(行, …))`。
pub(super) fn byrow(args: &[Expr], cx: &Context<'_>) -> Val {
    by(args, cx, true)
}

/// `BYCOL(配列, LAMBDA(列, …))`。
pub(super) fn bycol(args: &[Expr], cx: &Context<'_>) -> Val {
    by(args, cx, false)
}

/// `MAKEARRAY(行数, 列数, LAMBDA(行, 列, …))`。
pub(super) fn makearray(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || {
        let size = |i: usize| -> Result<f64, Error> {
            let n = opt_num(args, i, 0.0, cx)?.trunc();
            if n < 1.0 { Err(Error::Value) } else { Ok(n) }
        };
        let (rows, cols) = (size(0)?, size(1)?);
        if rows * cols > MAX_ARRAY as f64 {
            return Err(Error::Spill);
        }
        let f = function(&args[2], cx)?;
        check(&f, 2)?;
        let (rows, cols) = (rows as usize, cols as usize);
        let mut data = Vec::with_capacity(rows * cols);
        for r in 1..=rows {
            for c in 1..=cols {
                let v = [r, c]
                    .map(|x| Bound::Raw(Raw::V(Val::Num(x as f64))))
                    .to_vec();
                data.push(single(f.invoke(v, cx), cx)?);
            }
        }
        Ok(super::array(rows, cols, data))
    };
    done(go())
}

//! データベース関数（`DSUM` など）: 見出しの付いた範囲から、条件の範囲に合う行を集計する。

use std::sync::Arc;

use super::{done, matrix};
use crate::criteria::Criterion;
use crate::eval::{Context, Raw, resolve, text};
use crate::parse::Expr;
use crate::{Cell, Error, Val};

/// 1 つの条件。
enum Test {
    /// 列の値が条件に合う
    Field(usize, Criterion),
    /// 見出しにない名前の列の式（1 件目の行の参照を、行ごとにずらして計算する）
    Formula {
        expr: Arc<Expr>,
        sheet: usize,
        row: u64,
        col: u32,
    },
    /// 式でない値（真なら合う）
    Const(bool),
}

/// 文字だけの条件は「その文字で始まる」（`=東京` なら等しい）。
fn criterion(v: &Val, cx: &Context<'_>) -> Criterion {
    if let Val::Text(t) = v
        && !t.starts_with(['=', '<', '>'])
        && !matches!(
            yy_numfmt::parse_input(t, cx.sys),
            yy_numfmt::Parsed::Number(..)
        )
        && !t.eq_ignore_ascii_case("TRUE")
        && !t.eq_ignore_ascii_case("FALSE")
        && Error::parse(t).is_none()
    {
        return Criterion::new(Cell::Text(&format!("{t}*")), cx.sys);
    }
    Criterion::new(v.cell(), cx.sys)
}

fn label(v: &Val) -> String {
    text(v.cell()).unwrap_or_default()
}

/// 条件に合う行の、フィールドの値（フィールドを省略したら行ごとに空でない値）。
fn picked(args: &[Expr], cx: &Context<'_>, optional: bool) -> Result<Vec<Val>, Error> {
    let data = matrix(&args[0], cx)?;
    let heads: Vec<String> = (0..data.cols).map(|c| label(data.get(0, c))).collect();
    let find = |name: &str| heads.iter().position(|h| crate::eq_text(h, name));
    let field = match crate::eval::eval(&args[1], cx) {
        Val::Err(e) => return Err(e),
        Val::Empty if optional => None,
        Val::Text(t) => Some(find(&t).ok_or(Error::Value)?),
        v => {
            let i = crate::eval::num(&v, cx.sys)?.trunc();
            if i < 1.0 || i > data.cols as f64 {
                return Err(Error::Value);
            }
            Some(i as usize - 1)
        }
    };
    let source = resolve(&args[2], cx);
    let at = match &source {
        Raw::R(s, a) => Some((*s, a.r0, a.c0)),
        _ => None,
    };
    let cond = super::to_matrix(source.val(cx))?;
    if cond.rows < 2 {
        return Err(Error::Value);
    }
    let mut rules: Vec<Vec<Test>> = Vec::new();
    for r in 1..cond.rows {
        let mut all = Vec::new();
        for c in 0..cond.cols {
            let v = cond.get(r, c);
            if matches!(v, Val::Empty) {
                continue;
            }
            all.push(match find(&label(cond.get(0, c))) {
                Some(i) if !heads[i].is_empty() => Test::Field(i, criterion(v, cx)),
                _ => {
                    let place = at.map(|(s, r0, c0)| (s, r0 + r as u64, c0 + c as u32));
                    match place.and_then(|(s, r, c)| Some((cx.grid.formula(s, r, c)?, s, r, c))) {
                        Some((expr, sheet, row, col)) => Test::Formula {
                            expr,
                            sheet,
                            row,
                            col,
                        },
                        None => Test::Const(crate::func::truth(v).unwrap_or(false)),
                    }
                }
            });
        }
        rules.push(all);
    }
    let hit = |row: usize| {
        rules.iter().any(|all| {
            all.iter().all(|t| match t {
                Test::Field(c, k) => k.test(data.get(row, *c).cell()),
                Test::Const(b) => *b,
                Test::Formula {
                    expr,
                    sheet,
                    row: r,
                    col,
                } => {
                    let v = crate::eval::eval(
                        expr,
                        &Context {
                            sheet: *sheet,
                            offset: row as i64 - 1,
                            row: *r,
                            col: *col,
                            scope: None,
                            depth: cx.depth + 8,
                            ..*cx
                        },
                    );
                    crate::func::truth(&v).unwrap_or(false)
                }
            })
        })
    };
    if cx.depth > crate::eval::MAX_DEPTH {
        return Err(Error::Num);
    }
    let mut out = Vec::new();
    for row in 1..data.rows {
        if hit(row) {
            out.push(match field {
                Some(c) => data.get(row, c).clone(),
                None => Val::Num(1.0),
            });
        }
    }
    Ok(out)
}

/// 条件に合う数値（エラー値があればそのエラー）。
fn nums(args: &[Expr], cx: &Context<'_>) -> Result<Vec<f64>, Error> {
    let mut out = Vec::new();
    for v in picked(args, cx, false)? {
        match v {
            Val::Num(x) => out.push(x),
            Val::Err(e) => return Err(e),
            _ => {}
        }
    }
    Ok(out)
}

fn with(args: &[Expr], cx: &Context<'_>, f: fn(&[f64]) -> Result<f64, Error>) -> Val {
    done(nums(args, cx).and_then(|v| f(&v)).map(Val::Num))
}

pub(super) fn dsum(args: &[Expr], cx: &Context<'_>) -> Val {
    with(args, cx, |v| Ok(v.iter().sum()))
}

pub(super) fn dproduct(args: &[Expr], cx: &Context<'_>) -> Val {
    with(args, cx, |v| {
        Ok(if v.is_empty() {
            0.0
        } else {
            v.iter().product()
        })
    })
}

pub(super) fn daverage(args: &[Expr], cx: &Context<'_>) -> Val {
    with(args, cx, |v| {
        if v.is_empty() {
            return Err(Error::Div0);
        }
        Ok(v.iter().sum::<f64>() / v.len() as f64)
    })
}

pub(super) fn dmax(args: &[Expr], cx: &Context<'_>) -> Val {
    with(args, cx, |v| {
        Ok(v.iter().copied().reduce(f64::max).unwrap_or(0.0))
    })
}

pub(super) fn dmin(args: &[Expr], cx: &Context<'_>) -> Val {
    with(args, cx, |v| {
        Ok(v.iter().copied().reduce(f64::min).unwrap_or(0.0))
    })
}

pub(super) fn dvar(args: &[Expr], cx: &Context<'_>) -> Val {
    with(args, cx, |v| super::stat::variance(v, true))
}

pub(super) fn dvarp(args: &[Expr], cx: &Context<'_>) -> Val {
    with(args, cx, |v| super::stat::variance(v, false))
}

pub(super) fn dstdev(args: &[Expr], cx: &Context<'_>) -> Val {
    with(args, cx, |v| super::stat::variance(v, true).map(f64::sqrt))
}

pub(super) fn dstdevp(args: &[Expr], cx: &Context<'_>) -> Val {
    with(args, cx, |v| super::stat::variance(v, false).map(f64::sqrt))
}

pub(super) fn dcount(args: &[Expr], cx: &Context<'_>) -> Val {
    let n = picked(args, cx, true).map(|v| v.iter().filter(|x| matches!(x, Val::Num(_))).count());
    done(n.map(|n| Val::Num(n as f64)))
}

pub(super) fn dcounta(args: &[Expr], cx: &Context<'_>) -> Val {
    let n = picked(args, cx, true).map(|v| v.iter().filter(|x| !matches!(x, Val::Empty)).count());
    done(n.map(|n| Val::Num(n as f64)))
}

pub(super) fn dget(args: &[Expr], cx: &Context<'_>) -> Val {
    done(picked(args, cx, false).and_then(|mut v| match v.len() {
        0 => Err(Error::Value),
        1 => Ok(v.remove(0)),
        _ => Err(Error::Num),
    }))
}

//! 関数（15 章 7.3）。

use std::cmp::Ordering;
use std::sync::Arc;

use crate::criteria::Criterion;
use crate::eval::{
    Arg, Context, MAX_ARRAY, Raw, arg, compare, eval, map, num, num_cmp, resolve, text, zip,
};
use crate::parse::{Area, Expr, Func, Rounding};
use crate::{Array, Cell, Error, Val, collate::same_text, eq_text, wildcard_match};

pub(crate) fn call(f: &Func, args: &[Expr], cx: &Context<'_>) -> Val {
    match f {
        Func::Abs => abs(args, cx),
        Func::Product => product(args, cx),
        Func::Sum => sum(args, cx),
        Func::Count => count(args, cx),
        Func::Sumifs => ifs(args, cx, Agg::Sum),
        Func::Countifs => ifs(args, cx, Agg::Count),
        Func::Xlookup => xlookup(args, cx).val(cx),
        Func::Concat => concat(args, cx),
        Func::Textjoin => textjoin(args, cx),
        Func::Textsplit => textsplit(args, cx),
        Func::Max => extreme(args, cx, true),
        Func::Min => extreme(args, cx, false),
        Func::Average => average(args, cx),
        Func::Median => median(args, cx),
        Func::Percentile { inc, .. } => percentile(args, cx, *inc),
        Func::Round(mode) => round(args, cx, *mode),
        Func::If => if_(args, cx).val(cx),
        Func::Ifs => ifs_(args, cx).val(cx),
        Func::AndOr(all) => and_or(args, cx, *all),
        Func::Row => row(args, cx),
        Func::Iferror => iferror(args, cx),
        Func::CblMove => cbl_move(args, cx),
        Func::Mod => modulo(args, cx),
        Func::Power => power(args, cx),
        Func::Pi | Func::Logical(_) if !args.is_empty() => Val::Err(Error::Value),
        Func::Pi => Val::Num(std::f64::consts::PI),
        Func::Logical(b) => Val::Bool(*b),
        Func::LowValue | Func::HighValue if !args.is_empty() => Val::Err(Error::Value),
        Func::LowValue => Val::text(crate::LOW_VALUE),
        Func::HighValue => Val::text(crate::HIGH_VALUE),
        Func::Lib(f) => f.call(args, cx),
        // 参照を返せる形は `eval::resolve` が計算する
        Func::Range
        | Func::Spilled
        | Func::Trim(..)
        | Func::Union
        | Func::Cross
        | Func::Invoke
        | Func::Unknown(_) => Val::Err(Error::Name),
    }
}

/// 引数の受け取り方。
#[derive(Clone, Copy, PartialEq)]
enum Take {
    /// 値でも範囲でもよい
    Any,
    /// 範囲だけ（`COUNTIF` の範囲など）
    Area,
    /// 参照の配列（`OFFSET(A1,{0;1;2},0)`）なら、それぞれの左上のセル（`MAX` など）
    Firsts,
}

fn take(name: &str, i: usize) -> Take {
    let area = match name {
        "COUNTIF" | "COUNTBLANK" | "ROW" | "COLUMN" | "AREAS" | "FORMULATEXT" | "ISFORMULA"
        | "OFFSET" | "PHONETIC" => i == 0,
        "RANK" | "RANK.EQ" | "RANK.AVG" | "CELL" => i == 1,
        "SUBTOTAL" => i > 0,
        "COUNTIFS" => i % 2 == 0,
        "SUMIFS" | "AVERAGEIFS" | "MAXIFS" | "MINIFS" => i == 0 || i % 2 == 1,
        "SUMIF" | "AVERAGEIF" | "DAVERAGE" | "DCOUNT" | "DCOUNTA" | "DGET" | "DMAX" | "DMIN"
        | "DPRODUCT" | "DSTDEV" | "DSTDEVP" | "DSUM" | "DVAR" | "DVARP" => i == 0 || i == 2,
        "MAX" | "MIN" | "AVERAGE" | "PRODUCT" | "STDEV" | "STDEV.S" | "STDEV.P" | "STDEVP"
        | "VAR" | "VAR.S" | "VAR.P" | "VARP" | "SUMSQ" | "GEOMEAN" | "HARMEAN" | "DEVSQ"
        | "AVEDEV" | "MAXA" | "MINA" | "AVERAGEA" | "STDEVA" | "STDEVPA" | "VARA" | "VARPA"
        | "NPV" | "FREQUENCY" => return Take::Firsts,
        _ => false,
    };
    if area { Take::Area } else { Take::Any }
}

/// 引数を計算してみないと受け取れるか分からない呼び出しを計算する（ほかの呼び出しは `None`）。
///
/// 範囲だけを受け取る引数が、計算した配列・値なら `#VALUE!`（配列なら同じ形の）、参照の配列なら 1 つずつ計算する。
/// 計算した引数は名前に付けて渡すので、2 度は計算しない。
pub(crate) fn with_references(f: &Func, args: &[Expr], cx: &Context<'_>) -> Option<Raw> {
    use crate::eval::{Bound, Scope};
    let plain = |e: &Expr| match e {
        Expr::Ref(_) | Expr::Table(_) | Expr::Missing | Expr::Num(_) | Expr::Text(_) => true,
        // すでに計算したもの
        Expr::Name(n) => n.starts_with('\u{2}'),
        _ => false,
    };
    // ほとんどの呼び出しは、引数の形だけで分かる
    if args.iter().all(plain) {
        return None;
    }
    let name = f.name();
    let mut scope = cx.scope.cloned();
    let mut out: Vec<Expr> = Vec::new();
    let mut many: Vec<(usize, Block)> = Vec::new();
    for (i, e) in args.iter().enumerate() {
        let how = take(name, i);
        // 参照の配列は、参照を作る関数か名前からだけできる
        let maker = match e {
            Expr::Name(_) => true,
            Expr::Call(f, _) => matches!(f.name(), "OFFSET" | "INDIRECT" | "TAKE" | "DROP"),
            _ => false,
        };
        if plain(e) || how == Take::Any || how == Take::Firsts && !maker {
            continue;
        }
        let v = match resolve(e, cx) {
            Raw::V(Val::Array(a)) if how == Take::Area => {
                let data = vec![Val::Err(Error::Value); a.data.len()];
                return Some(Raw::V(Val::Array(Arc::new(Array::new(
                    a.rows, a.cols, data,
                )))));
            }
            Raw::V(v) if how == Take::Area && !matches!(v, Val::Err(_)) => {
                return Some(Raw::err(Error::Value));
            }
            // 3 次元の参照・参照の和は `over_sheets` が扱う
            Raw::Span(..) | Raw::Areas(_) => continue,
            v if how == Take::Firsts => v.firsts(cx),
            Raw::Many(rows, cols, list) if !matches!(name, "SUBTOTAL" | "OFFSET" | "CELL") => {
                many.push((i, (rows, cols, list)));
                continue;
            }
            v => v,
        };
        if out.is_empty() {
            out = args.to_vec();
        }
        let n: Arc<str> = Arc::from(format!("\u{2}{i}"));
        scope = Scope::push(scope.as_ref(), n.clone(), Bound::Raw(v));
        if scope.is_none() {
            return Some(Raw::err(Error::Num));
        }
        out[i] = Expr::Name(n);
    }
    if out.is_empty() && many.is_empty() {
        return None;
    }
    let cx = Context {
        scope: scope.as_ref(),
        ..*cx
    };
    let args = if out.is_empty() { args } else { &out };
    Some(if many.is_empty() {
        resolve(&Expr::Call(f.clone(), args.to_vec()), &cx)
    } else {
        Raw::V(each_area(f, args, many, &cx))
    })
}

/// 参照の配列（行・列の数と、それぞれの範囲）。
type Block = (usize, usize, crate::eval::Areas);

/// 参照の配列 `many`（引数の位置と中身）の範囲を 1 つずつ渡して計算する。
fn each_area(f: &Func, args: &[Expr], many: Vec<(usize, Block)>, cx: &Context<'_>) -> Val {
    use crate::eval::{Bound, Scope};
    let mut args = args.to_vec();
    let mut names: Vec<Arc<str>> = Vec::new();
    for (i, _) in &many {
        let name: Arc<str> = Arc::from(format!("\u{2}m{i}"));
        args[*i] = Expr::Name(name.clone());
        names.push(name);
    }
    let call = Expr::Call(f.clone(), args);
    let pick = |r: usize, c: usize, rows: usize, cols: usize| {
        let (r, c) = (if rows == 1 { 0 } else { r }, if cols == 1 { 0 } else { c });
        (r < rows && c < cols).then_some(r * cols + c)
    };
    // `ROW` などは範囲の始めのセルだけ
    let first = matches!(f.name(), "ROW" | "COLUMN" | "FORMULATEXT" | "ISFORMULA");
    let one = |r: usize, c: usize| {
        let mut scope = cx.scope.cloned();
        for ((_, (rows, cols, list)), name) in many.iter().zip(&names) {
            let v = match pick(r, c, *rows, *cols).map(|i| list[i]) {
                Some(Ok((s, a))) => Raw::R(s, a),
                Some(Err(e)) => return Val::Err(e),
                None => return Val::Err(Error::NA),
            };
            scope = Scope::push(scope.as_ref(), name.clone(), Bound::Raw(v));
        }
        let v = eval(
            &call,
            &Context {
                scope: scope.as_ref(),
                ..*cx
            },
        );
        match v {
            Val::Array(a) if first => a.data.first().cloned().unwrap_or_default(),
            v => v,
        }
    };
    let rows = many.iter().map(|m| m.1.0).max().unwrap_or(1);
    let cols = many.iter().map(|m| m.1.1).max().unwrap_or(1);
    if rows as u64 * cols as u64 > MAX_ARRAY {
        return Val::Err(Error::Num);
    }
    let list: Vec<Val> = (0..rows * cols).map(|i| one(i / cols, i % cols)).collect();
    // ほかの引数も配列なら、合わせた大きさの、同じ位置の値
    let arrays = || {
        list.iter().filter_map(|v| match v {
            Val::Array(a) => Some(a),
            _ => None,
        })
    };
    let height = arrays().map(|a| a.rows).max().unwrap_or(1).max(rows);
    let width = arrays().map(|a| a.cols).max().unwrap_or(1).max(cols);
    if height as u64 * width as u64 > MAX_ARRAY {
        return Val::Err(Error::Num);
    }
    let mut data = Vec::with_capacity(height * width);
    for r in 0..height {
        for c in 0..width {
            data.push(match pick(r, c, rows, cols).map(|i| &list[i]) {
                Some(Val::Array(a)) => {
                    pick(r, c, a.rows, a.cols).map_or(Val::Err(Error::NA), |i| a.data[i].clone())
                }
                Some(v) => v.clone(),
                None => Val::Err(Error::NA),
            });
        }
    }
    Val::Array(Arc::new(Array::new(height, width, data)))
}

/// 3 次元の参照（`Sheet1:Sheet3!A1`）・参照の和（`(A1,B2)`）を含む呼び出し。集計の関数では範囲ごとに分けて
/// 渡す。
pub(crate) fn over_sheets(f: &Func, args: &[Expr], cx: &Context<'_>) -> Raw {
    use crate::eval::{Bound, Scope};
    let name = f.name();
    let name = name.strip_suffix(".INC").unwrap_or(name);
    // 範囲をいくつでも受け取る関数
    let many = matches!(
        name,
        "SUM"
            | "AVERAGE"
            | "AVERAGEA"
            | "COUNT"
            | "COUNTA"
            | "MAX"
            | "MAXA"
            | "MIN"
            | "MINA"
            | "PRODUCT"
            | "STDEV"
            | "STDEVA"
            | "STDEVP"
            | "STDEVPA"
            | "STDEV.S"
            | "STDEV.P"
            | "VAR"
            | "VARA"
            | "VARP"
            | "VARPA"
            | "VAR.S"
            | "VAR.P"
            | "SUMSQ"
            | "DEVSQ"
            | "AVEDEV"
            | "GEOMEAN"
            | "HARMEAN"
            | "MEDIAN"
            | "KURT"
            | "SKEW"
            | "SKEW.P"
            | "AND"
            | "OR"
            | "XOR"
            | "CONCAT"
            | "TEXTJOIN"
            | "VSTACK"
            | "HSTACK"
            | "NPV"
    );
    // 範囲を 1 つ受け取る関数（すべてのシートの値を縦に並べて渡す）
    let one = matches!(
        name,
        "LARGE"
            | "SMALL"
            | "RANK"
            | "RANK.EQ"
            | "RANK.AVG"
            | "PERCENTILE"
            | "PERCENTILE.EXC"
            | "QUARTILE"
            | "QUARTILE.EXC"
            | "FREQUENCY"
            | "Z.TEST"
            | "ZTEST"
            | "TOCOL"
            | "TOROW"
    );
    // `LET(x,Sheet1:Sheet3!A1,…)` は参照のまま名前に付ける。参照の形を調べる関数も参照のまま
    if matches!(
        name,
        "LET" | "AREAS" | "CELL" | "INDEX" | "ISREF" | "PHONETIC" | "SHEET" | "SHEETS"
    ) {
        return match f {
            Func::Lib(l) => l.resolve(args, cx),
            _ => Raw::err(Error::Value),
        };
    }
    if !many && !one {
        let scalar = match f {
            Func::Lib(l) => args.iter().enumerate().all(|(i, a)| {
                l.arg_place(i) == crate::ext::ArgPlace::Scalar || !matches!(a, Expr::Ref(_))
            }),
            Func::Sumifs | Func::Countifs | Func::Xlookup | Func::Row => false,
            _ => true,
        };
        if !scalar {
            return Raw::err(Error::Value);
        }
        // 1 つの値を取る関数には `#REF!` を渡す（`IFERROR` などはそれを扱える）
        let args = args
            .iter()
            .map(|a| match crate::eval::is_span(a, cx) {
                true => Expr::Err(Error::Ref),
                false => a.clone(),
            })
            .collect();
        return resolve(&Expr::Call(f.clone(), args), cx);
    }
    let mut scope = cx.scope.cloned();
    let mut out: Vec<Expr> = Vec::with_capacity(args.len());
    for a in args {
        if !crate::eval::is_span(a, cx) {
            out.push(a.clone());
            continue;
        }
        let mut push = |v: Raw| {
            let n: Arc<str> = Arc::from(format!("\u{2}{}", out.len()));
            scope = Scope::push(scope.as_ref(), n.clone(), Bound::Raw(v));
            out.push(Expr::Name(n));
            scope.is_some()
        };
        let list: Vec<(usize, crate::Area)> = match resolve(a, cx) {
            Raw::Span(s0, s1, area) => (s0..=s1).map(|s| (s, area)).collect(),
            Raw::Areas(list) => list,
            // ないシート・1 枚だけのシート
            v => {
                if !push(v) {
                    return Raw::err(Error::Num);
                }
                continue;
            }
        };
        let ok = if many {
            list.into_iter().all(|(s, a)| push(Raw::R(s, a)))
        } else {
            let mut data = Vec::new();
            for (s, area) in list {
                let a = Raw::R(s, area).arg(cx);
                if let Arg::R(_, Some(x)) = &a
                    && data.len() as u64 + x.rows().saturating_mul(x.cols().into()) > MAX_ARRAY
                {
                    return Raw::err(Error::Calc);
                }
                each_cell(&a, cx, &mut |c| data.push(Val::of(c)));
            }
            push(Raw::V(Val::Array(Arc::new(Array::new(
                data.len(),
                1,
                data,
            )))))
        };
        if !ok {
            return Raw::err(Error::Num);
        }
    }
    resolve(
        &Expr::Call(f.clone(), out),
        &Context {
            scope: scope.as_ref(),
            ..*cx
        },
    )
}

pub(crate) fn missing(args: &[Expr], i: usize) -> bool {
    matches!(args.get(i), None | Some(Expr::Missing))
}

/// 省略できる数値の引数。
pub(crate) fn opt_num(
    args: &[Expr],
    i: usize,
    default: f64,
    cx: &Context<'_>,
) -> Result<f64, Error> {
    if missing(args, i) {
        return Ok(default);
    }
    num(&eval(&args[i], cx), cx.sys)
}

/// 省略できる真偽値の引数。
pub(crate) fn opt_bool(
    args: &[Expr],
    i: usize,
    default: bool,
    cx: &Context<'_>,
) -> Result<bool, Error> {
    Ok(opt_num(args, i, default as u8 as f64, cx)? != 0.0)
}

/// 引数の値を行の順（左から右、上から下）に渡す。
pub(crate) fn each_cell(a: &Arg, cx: &Context<'_>, f: &mut dyn FnMut(Cell<'_>)) {
    match a {
        Arg::V(Val::Array(x)) => x.data.iter().for_each(|v| f(v.cell())),
        Arg::V(v) => f(v.cell()),
        Arg::R(_, None) => {}
        Arg::R(sheet, Some(area)) => {
            if area.cols() == 1 {
                cx.grid
                    .scan(*sheet, area.c0, area.r0..area.r1 + 1, &mut |_, v| f(v));
            } else {
                for r in area.r0..=area.r1 {
                    for c in area.c0..=area.c1 {
                        f(cx.grid.get(*sheet, r, c).cell());
                    }
                }
            }
        }
    }
}

/// 引数の値を順を問わずに渡す（複数列の範囲も列ごとにまとめて読む。`SUM`・`COUNT` 用）。
pub(crate) fn each_cell_any_order(a: &Arg, cx: &Context<'_>, f: &mut dyn FnMut(Cell<'_>)) {
    match a {
        Arg::R(sheet, Some(area)) if area.cols() > 1 => {
            for c in area.c0..=area.c1 {
                cx.grid
                    .scan(*sheet, c, area.r0..area.r1 + 1, &mut |_, v| f(v));
            }
        }
        a => each_cell(a, cx, f),
    }
}

// ---- SUM・COUNT ------------------------------------------------------------------------

/// `SUM`: 直接書いた値は数値に変え（文字列の数値・真偽値も足す）、範囲・配列の中は数値だけを足す
/// （文字列・真偽値・空は無視、エラーは伝える）。
fn sum(args: &[Expr], cx: &Context<'_>) -> Val {
    if args.is_empty() {
        return Val::Err(Error::Value);
    }
    let mut total = 0.0;
    for (i, e) in args.iter().enumerate() {
        let first = i == 0;
        let a = resolve(e, cx).firsts(cx).arg(cx);
        match &a {
            Arg::V(v) if !matches!(v, Val::Array(_)) => {
                if matches!(v, Val::Empty) {
                    continue;
                }
                match num(v, cx.sys) {
                    Ok(n) => total += n,
                    Err(e) => return Val::Err(e),
                }
            }
            _ => {
                let mut err = None;
                let mut add = |c: Cell<'_>| match c {
                    Cell::Num(n) => total += n,
                    Cell::Err(e) if err.is_none() => err = Some(e),
                    _ => {}
                };
                match &a {
                    // 累計（`SUM(A$1:A9)`・`SUM(A$1:A10)`…）は、前の合計の続きから足す
                    Arg::R(sheet, Some(area)) if first && area.cols() == 1 => {
                        match cx.cache.and_then(|m| m.running_sum(cx.grid, *sheet, area)) {
                            Some((sum, e)) => (total, err) = (sum, e),
                            None => each_cell_any_order(&a, cx, &mut add),
                        }
                    }
                    _ => each_cell_any_order(&a, cx, &mut add),
                }
                if let Some(e) = err {
                    return Val::Err(e);
                }
            }
        }
    }
    if total.is_finite() {
        Val::Num(total)
    } else {
        Val::Err(Error::Num)
    }
}

/// `COUNT`: 数値の数。直接書いた値は数値・真偽値・数値に読める文字列を数え、範囲・配列の中は数値だけを
/// 数える（文字列・真偽値・空・エラーは数えない）。
fn count(args: &[Expr], cx: &Context<'_>) -> Val {
    if args.is_empty() {
        return Val::Err(Error::Value);
    }
    let mut n = 0u64;
    for e in args {
        let a = arg(e, cx);
        match &a {
            Arg::V(v) if !matches!(v, Val::Array(_)) => match v {
                Val::Num(_) | Val::Bool(_) => n += 1,
                Val::Text(_) if num(v, cx.sys).is_ok() => n += 1,
                _ => {}
            },
            _ => each_cell_any_order(&a, cx, &mut |c| {
                if matches!(c, Cell::Num(_)) {
                    n += 1;
                }
            }),
        }
    }
    Val::Num(n as f64)
}

// ---- MAX・MIN・AVERAGE・MEDIAN・PERCENTILE ---------------------------------------------

/// 引数の数値を順を問わずに渡す（`SUM` と同じ決まり: 直接書いた値は数値に変え〔文字列の数値・
/// 真偽値も〕、範囲・配列の中は数値だけ。文字列・真偽値・空は無視し、エラーは伝える）。
pub(crate) fn each_number(
    args: &[Expr],
    cx: &Context<'_>,
    f: &mut dyn FnMut(f64),
) -> Result<(), Error> {
    for e in args {
        let a = arg(e, cx);
        match &a {
            Arg::V(v) if !matches!(v, Val::Array(_)) => {
                if !matches!(v, Val::Empty) {
                    f(num(v, cx.sys)?);
                }
            }
            _ => {
                let mut err = None;
                each_cell_any_order(&a, cx, &mut |c| match c {
                    Cell::Num(n) => f(n),
                    Cell::Err(e) if err.is_none() => err = Some(e),
                    _ => {}
                });
                if let Some(e) = err {
                    return Err(e);
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn numbers(args: &[Expr], cx: &Context<'_>) -> Result<Vec<f64>, Error> {
    let mut v = Vec::new();
    each_number(args, cx, &mut |n| v.push(n))?;
    Ok(v)
}

/// `MAX`（`max`）・`MIN`: 数値がなければ 0（Excel と同じ）。
fn extreme(args: &[Expr], cx: &Context<'_>, max: bool) -> Val {
    if args.is_empty() {
        return Val::Err(Error::Value);
    }
    let mut best: Option<f64> = None;
    let r = each_number(args, cx, &mut |n| {
        best = Some(match best {
            Some(b) if (max && b >= n) || (!max && b <= n) => b,
            _ => n,
        })
    });
    match r {
        Ok(()) => Val::Num(best.unwrap_or(0.0)),
        Err(e) => Val::Err(e),
    }
}

/// `AVERAGE`: 数値がなければ `#DIV/0!`。
fn average(args: &[Expr], cx: &Context<'_>) -> Val {
    if args.is_empty() {
        return Val::Err(Error::Value);
    }
    let (mut sum, mut n) = (0.0, 0u64);
    if let Err(e) = each_number(args, cx, &mut |x| {
        sum += x;
        n += 1;
    }) {
        return Val::Err(e);
    }
    if n == 0 {
        return Val::Err(Error::Div0);
    }
    let avg = sum / n as f64;
    if avg.is_finite() {
        Val::Num(avg)
    } else {
        Val::Err(Error::Num)
    }
}

/// 並べた数値の、位置 `pos`（0 始まり。小数は前後の値の間を比例で）の値。
pub(crate) fn interpolate(sorted: &[f64], pos: f64) -> f64 {
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(sorted.len() - 1);
    sorted[lo] + (pos - lo as f64) * (sorted[hi] - sorted[lo])
}

pub(crate) fn sort_numbers(v: &mut [f64]) {
    v.sort_unstable_by(|a, b| a.total_cmp(b));
}

/// `MEDIAN`: 数値がなければ `#NUM!`。
fn median(args: &[Expr], cx: &Context<'_>) -> Val {
    if args.is_empty() {
        return Val::Err(Error::Value);
    }
    let mut v = match numbers(args, cx) {
        Ok(v) => v,
        Err(e) => return Val::Err(e),
    };
    if v.is_empty() {
        return Val::Err(Error::Num);
    }
    sort_numbers(&mut v);
    Val::Num(interpolate(&v, (v.len() - 1) as f64 / 2.0))
}

/// `PERCENTILE`・`PERCENTILE.INC`（`inc`。率は 0〜1、位置は 率×(n−1)）と `PERCENTILE.EXC`（率は 0 と
/// 1 を含まず、順位は 率×(n+1)。1〜n の外なら `#NUM!`）。
fn percentile(args: &[Expr], cx: &Context<'_>, inc: bool) -> Val {
    if args.len() != 2 {
        return Val::Err(Error::Value);
    }
    let k = match num(&eval(&args[1], cx), cx.sys) {
        Ok(k) => k,
        Err(e) => return Val::Err(e),
    };
    match numbers(&args[..1], cx) {
        Ok(v) => percentile_of(v, k, inc),
        Err(e) => Val::Err(e),
    }
}

/// 数値の並びの、率 `k` の百分位数。
pub(crate) fn percentile_of(mut v: Vec<f64>, k: f64, inc: bool) -> Val {
    if v.is_empty() {
        return Val::Err(Error::Num);
    }
    sort_numbers(&mut v);
    let n = v.len() as f64;
    let pos = if inc {
        if !(0.0..=1.0).contains(&k) {
            return Val::Err(Error::Num);
        }
        k * (n - 1.0)
    } else {
        let rank = k * (n + 1.0);
        if k <= 0.0 || k >= 1.0 || rank < 1.0 || rank > n {
            return Val::Err(Error::Num);
        }
        rank - 1.0
    };
    Val::Num(interpolate(&v, pos))
}

// ---- ROUNDUP・ROUNDDOWN ----------------------------------------------------------------

/// 有効数字 15 桁に丸める（`0.1*3` = `0.30000000000000004` を 0.3 と見る。Excel と同じ精度）。
pub(crate) fn snap15(x: f64) -> f64 {
    format!("{x:.14e}").parse().unwrap_or(x)
}

/// `ROUND`（四捨五入。5 は 0 から遠い方へ）・`ROUNDUP`（0 から遠い方へ）・`ROUNDDOWN`（0 に近い方へ）。
/// 桁数は小数点以下の桁（負なら整数部の桁。`ROUND(1234.5,-2)` = 1200）で、小数は切り捨てて使う。
fn round(args: &[Expr], cx: &Context<'_>, mode: Rounding) -> Val {
    if args.len() != 2 {
        return Val::Err(Error::Value);
    }
    let digits = match num(&eval(&args[1], cx), cx.sys) {
        Ok(d) => d.trunc().clamp(-308.0, 308.0) as i32,
        Err(e) => return Val::Err(e),
    };
    map(&eval(&args[0], cx), &|v| match num(v, cx.sys) {
        Ok(x) => crate::eval::finite(round_to(x, digits, mode)),
        Err(e) => Val::Err(e),
    })
}

/// 桁数 `digits` に丸める。
pub(crate) fn round_to(x: f64, digits: i32, mode: Rounding) -> f64 {
    let scale = 10f64.powi(digits.abs());
    let y = if digits >= 0 { x * scale } else { x / scale };
    let y = snap15(y.abs());
    let r = match mode {
        Rounding::HalfUp => y.round(),
        Rounding::Up => y.ceil(),
        Rounding::Down => y.floor(),
    };
    let r = if digits >= 0 { r / scale } else { r * scale };
    let r = r.copysign(x);
    if r == 0.0 { 0.0 } else { r }
}

/// `MOD(数値, 除数)`: 余り（符号は除数と同じ。`MOD(-3,2)` = 1）。除数が 0 なら `#DIV/0!`。商は有効数字
/// 15 桁にしてから切り捨てるので、`MOD(0.3,0.1)` が 0.1 近くにならない。
fn modulo(args: &[Expr], cx: &Context<'_>) -> Val {
    if args.len() != 2 {
        return Val::Err(Error::Value);
    }
    let (a, b) = (eval(&args[0], cx), eval(&args[1], cx));
    zip(&a, &b, &|x, y| {
        let (n, d) = match (num(x, cx.sys), num(y, cx.sys)) {
            (Ok(n), Ok(d)) => (n, d),
            (Err(e), _) | (_, Err(e)) => return Val::Err(e),
        };
        if d == 0.0 {
            return Val::Err(Error::Div0);
        }
        let q = snap15(n / d).floor();
        let r = n - d * q;
        // 計算の誤差の残り（0.3 - 0.1*3）は 0
        let r = if r.abs() <= n.abs().max(d.abs()) * 1e-14 {
            0.0
        } else {
            snap15(r)
        };
        if r.is_finite() {
            Val::Num(r)
        } else {
            Val::Err(Error::Num)
        }
    })
}

/// `POWER(数値, 指数)`: べき乗（`数値^指数` と同じ。`POWER(0,0)` と負の数の小数乗は `#NUM!`、
/// `POWER(0,負)` は `#DIV/0!`）。配列なら要素ごと。
fn power(args: &[Expr], cx: &Context<'_>) -> Val {
    if args.len() != 2 || args.iter().any(|a| matches!(a, Expr::Missing)) {
        return Val::Err(Error::Value);
    }
    let (a, b) = (eval(&args[0], cx), eval(&args[1], cx));
    zip(&a, &b, &|x, y| {
        crate::eval::binary(crate::parse::BinOp::Pow, x, y, cx.sys)
    })
}

/// `IFERROR(値, エラーの場合の値)`: 値がエラーならエラーの場合の値（値がエラーでなければ計算しない）。
/// 空の引数は 0。値が配列なら要素ごとに（エラーの場合の値も配列なら同じ位置の値）。
fn iferror(args: &[Expr], cx: &Context<'_>) -> Val {
    if args.len() != 2 {
        return Val::Err(Error::Value);
    }
    let arg_or_zero = |e: &Expr| match e {
        Expr::Missing => Val::Num(0.0),
        e => eval(e, cx),
    };
    match arg_or_zero(&args[0]) {
        Val::Err(_) => arg_or_zero(&args[1]),
        Val::Array(a) if a.data.iter().any(|v| matches!(v, Val::Err(_))) => {
            let alt = arg_or_zero(&args[1]);
            zip(&Val::Array(a), &alt, &|v, alt| match v {
                Val::Err(_) => alt.clone(),
                v => v.clone(),
            })
        }
        v => v,
    }
}

/// `CBL.MOVE(送り出し範囲, 受け取り範囲)`: どちらも参照で、行数が違えば `#VALUE!`。送り方（COBOL の
/// MOVE）は [`crate::Grid::cobol_move`] に任せる。
fn cbl_move(args: &[Expr], cx: &Context<'_>) -> Val {
    if args.len() != 2 {
        return Val::Err(Error::Value);
    }
    let range = |e: &Expr| match arg(e, cx) {
        Arg::R(sheet, Some(area)) => Ok((sheet, area)),
        Arg::V(Val::Err(e)) => Err(e),
        _ => Err(Error::Value),
    };
    let (src, dst) = match (range(&args[0]), range(&args[1])) {
        (Ok(s), Ok(d)) => (s, d),
        (Err(e), _) | (_, Err(e)) => return Val::Err(e),
    };
    if src.1.rows() != dst.1.rows() {
        return Val::Err(Error::Value);
    }
    if dst.1.rows().saturating_mul(dst.1.cols() as u64) > MAX_ARRAY {
        return Val::Err(Error::Num);
    }
    cx.grid.cobol_move(src, dst)
}

// ---- IF --------------------------------------------------------------------------------

/// 条件の真偽（数値は 0 以外が真、文字列は `TRUE`・`FALSE` だけ、空は偽）。
pub(crate) fn truth(v: &Val) -> Result<bool, Error> {
    match v.cell() {
        Cell::Empty => Ok(false),
        Cell::Num(n) => Ok(n != 0.0),
        Cell::Bool(b) => Ok(b),
        Cell::Err(e) => Err(e),
        Cell::Text(s) if s.eq_ignore_ascii_case("TRUE") => Ok(true),
        Cell::Text(s) if s.eq_ignore_ascii_case("FALSE") => Ok(false),
        Cell::Text(_) => Err(Error::Value),
    }
}

/// `AND(論理式1, …)`（`all`）・`OR(論理式1, …)`: 直接書いた値は真偽値にし（数値は 0 以外が真、
/// `"TRUE"`・`"FALSE"` の文字列も読む。ほかの文字列は `#VALUE!`）、範囲・配列の中は数値と真偽値だけを
/// 見る（文字列・空は無視）。エラーはそのまま返し、見る値が 1 つもなければ `#VALUE!`（Excel と同じ）。
fn and_or(args: &[Expr], cx: &Context<'_>, all: bool) -> Val {
    if args.is_empty() {
        return Val::Err(Error::Value);
    }
    let mut seen = false;
    let mut result = all;
    let r = and_or_values(args, cx, &mut |b| {
        seen = true;
        if all { result &= b } else { result |= b }
    });
    match r {
        Err(e) => Val::Err(e),
        Ok(()) if seen => Val::Bool(result),
        Ok(()) => Val::Err(Error::Value),
    }
}

/// `AND`・`OR`・`XOR` の引数の真偽値を順に渡す。
pub(crate) fn and_or_values(
    args: &[Expr],
    cx: &Context<'_>,
    f: &mut dyn FnMut(bool),
) -> Result<(), Error> {
    for e in args {
        let a = arg(e, cx);
        match &a {
            Arg::V(v) if !matches!(v, Val::Array(_)) => {
                if !matches!(v, Val::Empty) {
                    f(truth(v)?);
                }
            }
            _ => {
                let mut err = None;
                each_cell_any_order(&a, cx, &mut |c| match c {
                    Cell::Num(n) => f(n != 0.0),
                    Cell::Bool(b) => f(b),
                    Cell::Err(e) => {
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
    Ok(())
}

/// `IFS(条件1, 値1, [条件2, 値2], …)`: 最初に真になった条件の値を返す（後ろの条件・値は計算しない）。
/// どれも真でなければ `#N/A`、引数が組になっていなければ `#VALUE!`。条件が配列なら要素ごとに選ぶ
/// （1 行・1 列は広げる）。
/// `IFS`: 条件が 1 つずつの値なら、選んだものを参照のまま返す。
pub(crate) fn ifs_(args: &[Expr], cx: &Context<'_>) -> Raw {
    if args.is_empty() || args.len() % 2 != 0 {
        return Raw::err(Error::Value);
    }
    let value = |e: &Expr| match e {
        Expr::Missing => Val::Num(0.0),
        e => eval(e, cx),
    };
    let pairs = args.len() / 2;
    let mut conds: Vec<Val> = Vec::with_capacity(pairs);
    for k in 0..pairs {
        let c = value(&args[2 * k]);
        if !matches!(c, Val::Array(_)) {
            match truth(&c) {
                Err(e) if conds.is_empty() => return Raw::err(e),
                Ok(true) if conds.is_empty() => {
                    return match &args[2 * k + 1] {
                        Expr::Missing => Raw::V(Val::Num(0.0)),
                        e => resolve(e, cx),
                    };
                }
                Ok(false) if conds.is_empty() => continue,
                _ => {}
            }
        }
        conds.push(c);
        // 配列の条件が出たら、残りの条件もすべて計算して要素ごとに選ぶ
        for j in k + 1..pairs {
            conds.push(value(&args[2 * j]));
        }
        let first = k;
        let vals: Vec<Val> = (first..pairs).map(|j| value(&args[2 * j + 1])).collect();
        let dims = |v: &Val| match v {
            Val::Array(x) => (x.rows, x.cols),
            _ => (1, 1),
        };
        let (rows, cols) = conds
            .iter()
            .chain(&vals)
            .map(dims)
            .fold((1, 1), |(r, c), (vr, vc)| (r.max(vr), c.max(vc)));
        if (rows * cols) as u64 > MAX_ARRAY {
            return Raw::err(Error::Num);
        }
        let at = |v: &Val, r: usize, col: usize| -> Val {
            match v {
                Val::Array(x) => {
                    let r = if x.rows == 1 { 0 } else { r };
                    let col = if x.cols == 1 { 0 } else { col };
                    if r >= x.rows || col >= x.cols {
                        Val::Err(Error::NA)
                    } else {
                        x.get(r, col).clone()
                    }
                }
                v => v.clone(),
            }
        };
        let mut data = Vec::with_capacity(rows * cols);
        for r in 0..rows {
            for col in 0..cols {
                let mut out = Val::Err(Error::NA);
                for (c, v) in conds.iter().zip(&vals) {
                    match truth(&at(c, r, col)) {
                        Ok(true) => {
                            out = at(v, r, col);
                            break;
                        }
                        Ok(false) => {}
                        Err(e) => {
                            out = Val::Err(e);
                            break;
                        }
                    }
                }
                data.push(out);
            }
        }
        return Raw::V(Val::Array(Arc::new(Array::new(rows, cols, data))));
    }
    Raw::err(Error::NA)
}

/// `ROW([参照])`: 参照の行番号（1 始まり）。省略すれば式のあるセルの行。複数の行の範囲なら行番号の
/// 縦の配列（スピル）。参照でない引数は `#VALUE!`。
fn row(args: &[Expr], cx: &Context<'_>) -> Val {
    let here = || cx.row as i64 + cx.offset + 1;
    match args {
        [] | [Expr::Missing] => Val::Num(here() as f64),
        [e] => {
            let (sheet, mut area) = match crate::eval::reference(e, cx) {
                Some(Ok(r)) => r,
                Some(Err(x)) => return Val::Err(x),
                None => return Val::Err(Error::Value),
            };
            if area.r1 == u64::MAX {
                // 列全体（`A:A`）は使っている行まで
                let (used, _) = cx.grid.used(sheet);
                area.r1 = used.max(area.r0 + 1) - 1;
            }
            let n = area.r1 - area.r0 + 1;
            if n == 1 {
                return Val::Num((area.r0 + 1) as f64);
            }
            if n > MAX_ARRAY {
                return Val::Err(Error::Num);
            }
            let data = (area.r0..=area.r1)
                .map(|r| Val::Num((r + 1) as f64))
                .collect();
            Val::Array(Arc::new(Array::new(n as usize, 1, data)))
        }
        _ => Val::Err(Error::Value),
    }
}

/// `IF(条件, 真の場合, [偽の場合])`: 選んだ方の式だけを計算する。偽の場合を書かなければ `FALSE`、
/// 空の引数（`IF(A1,,1)`）は 0。条件が配列なら要素ごとに選ぶ（Excel と同じ。1 行・1 列は広げる）。
pub(crate) fn if_(args: &[Expr], cx: &Context<'_>) -> Raw {
    if !(2..=3).contains(&args.len()) {
        return Raw::err(Error::Value);
    }
    let branch = |i: usize| -> Raw {
        match args.get(i) {
            None => Raw::V(Val::Bool(false)),
            Some(Expr::Missing) => Raw::V(Val::Num(0.0)),
            Some(e) => resolve(e, cx),
        }
    };
    let cond = eval(&args[0], cx);
    let Val::Array(c) = &cond else {
        return match truth(&cond) {
            Ok(true) => branch(1),
            Ok(false) => branch(2),
            Err(e) => Raw::err(e),
        };
    };
    let (t, f) = (branch(1).val(cx), branch(2).val(cx));
    let dims = |v: &Val| match v {
        Val::Array(x) => (x.rows, x.cols),
        _ => (1, 1),
    };
    let (tr, tc) = dims(&t);
    let (fr, fc) = dims(&f);
    let rows = c.rows.max(tr).max(fr);
    let cols = c.cols.max(tc).max(fc);
    if (rows * cols) as u64 > MAX_ARRAY {
        return Raw::err(Error::Num);
    }
    // 1 行・1 列は広げ、はみ出た部分は #N/A
    let at = |v: &Val, r: usize, col: usize| -> Val {
        match v {
            Val::Array(x) => {
                let r = if x.rows == 1 { 0 } else { r };
                let col = if x.cols == 1 { 0 } else { col };
                if r >= x.rows || col >= x.cols {
                    Val::Err(Error::NA)
                } else {
                    x.get(r, col).clone()
                }
            }
            v => v.clone(),
        }
    };
    let mut data = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for col in 0..cols {
            data.push(match at(&cond, r, col) {
                Val::Err(e) => Val::Err(e),
                cv => match truth(&cv) {
                    Ok(true) => at(&t, r, col),
                    Ok(false) => at(&f, r, col),
                    Err(e) => Val::Err(e),
                },
            });
        }
    }
    Raw::V(Val::Array(Arc::new(Array::new(rows, cols, data))))
}

// ---- ABS・PRODUCT ----------------------------------------------------------------------

fn abs(args: &[Expr], cx: &Context<'_>) -> Val {
    if args.len() != 1 {
        return Val::Err(Error::Value);
    }
    map(&eval(&args[0], cx), &|v| match num(v, cx.sys) {
        Ok(n) => Val::Num(n.abs()),
        Err(e) => Val::Err(e),
    })
}

fn product(args: &[Expr], cx: &Context<'_>) -> Val {
    if args.is_empty() {
        return Val::Err(Error::Value);
    }
    let mut prod = 1.0;
    let mut any = false;
    for e in args {
        let a = arg(e, cx);
        match &a {
            // 直接書いた値は数値に変える（文字列の数値・真偽値も数える）
            Arg::V(v) if !matches!(v, Val::Array(_)) => {
                if matches!(v, Val::Empty) {
                    continue;
                }
                match num(v, cx.sys) {
                    Ok(n) => {
                        prod *= n;
                        any = true;
                    }
                    Err(e) => return Val::Err(e),
                }
            }
            // 範囲・配列の中は数値だけ（文字列・真偽値・空は無視、エラーは伝える）
            _ => {
                let mut err = None;
                each_cell(&a, cx, &mut |c| match c {
                    Cell::Num(n) => {
                        prod *= n;
                        any = true;
                    }
                    Cell::Err(e) if err.is_none() => err = Some(e),
                    _ => {}
                });
                if let Some(e) = err {
                    return Val::Err(e);
                }
            }
        }
    }
    if !any {
        return Val::Num(0.0);
    }
    if prod.is_finite() {
        Val::Num(prod)
    } else {
        Val::Err(Error::Num)
    }
}

// ---- SUMIFS・COUNTIFS ------------------------------------------------------------------

/// 範囲の引数（列全体の参照は、関わるシートの使っている行のうち最も多い行数に揃える）。
pub(crate) enum Range {
    Area(usize, Area),
    Values(Arc<Array>),
    Scalar(Val),
}

impl Range {
    pub(crate) fn shape(&self) -> (u64, u64) {
        match self {
            Range::Area(_, a) => (a.rows(), a.cols() as u64),
            Range::Values(a) => (a.rows as u64, a.cols as u64),
            Range::Scalar(_) => (1, 1),
        }
    }

    /// セルを（位置〔行優先〕, 値）で渡す。
    pub(crate) fn each(&self, cx: &Context<'_>, f: &mut dyn FnMut(usize, Cell<'_>)) {
        match self {
            Range::Area(sheet, a) => {
                let cols = a.cols() as usize;
                for (ci, c) in (a.c0..=a.c1).enumerate() {
                    cx.grid.scan(*sheet, c, a.r0..a.r1 + 1, &mut |r, v| {
                        f((r - a.r0) as usize * cols + ci, v)
                    });
                }
            }
            Range::Values(a) => a.data.iter().enumerate().for_each(|(i, v)| f(i, v.cell())),
            Range::Scalar(v) => f(0, v.cell()),
        }
    }

    /// 位置の値。
    pub(crate) fn at(&self, cx: &Context<'_>, i: usize) -> Val {
        match self {
            Range::Area(sheet, a) => {
                let cols = a.cols() as usize;
                cx.grid
                    .get(*sheet, a.r0 + (i / cols) as u64, a.c0 + (i % cols) as u32)
            }
            Range::Values(a) => a.data.get(i).cloned().unwrap_or_default(),
            Range::Scalar(v) => v.clone(),
        }
    }
}

/// 範囲の引数をまとめて解決する（列全体の参照の行数を揃える）。
pub(crate) fn ranges(exprs: &[&Expr], cx: &Context<'_>) -> Result<Vec<Range>, Error> {
    let mut resolved = Vec::new();
    let mut whole_rows = 0u64;
    let mut whole_cols = 0u32;
    for e in exprs {
        match resolve(e, cx) {
            Raw::V(Val::Err(e)) => return Err(e),
            Raw::R(sheet, area) => {
                let (rows, cols) = cx.grid.used(sheet);
                if area.r1 == u64::MAX {
                    whole_rows = whole_rows.max(rows);
                }
                if area.c1 == u32::MAX {
                    whole_cols = whole_cols.max(cols);
                }
                resolved.push(Ok((sheet, area)));
            }
            r => resolved.push(Err(r.val(cx))),
        }
    }
    Ok(resolved
        .into_iter()
        .map(|x| match x {
            Ok((sheet, mut a)) => {
                if a.r1 == u64::MAX {
                    a.r1 = whole_rows.max(a.r0 + 1) - 1;
                }
                if a.c1 == u32::MAX {
                    a.c1 = whole_cols.max(a.c0 + 1) - 1;
                }
                Range::Area(sheet, a)
            }
            Err(Val::Array(a)) => Range::Values(a),
            Err(v) => Range::Scalar(v),
        })
        .collect())
}

/// 条件に合うセルのまとめ方（`SUMIFS`・`COUNTIFS`・`AVERAGEIFS`・`MAXIFS`・`MINIFS`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Agg {
    Sum,
    Count,
    Average,
    Max,
    Min,
}

pub(crate) fn ifs(args: &[Expr], cx: &Context<'_>, agg: Agg) -> Val {
    let sum = agg != Agg::Count;
    let first = sum as usize;
    if args.len() < first + 2 || (args.len() - first) % 2 != 0 {
        return Val::Err(Error::Value);
    }
    let mut range_exprs: Vec<&Expr> = Vec::new();
    if sum {
        range_exprs.push(&args[0]);
    }
    let mut crit_vals = Vec::new();
    for pair in args[first..].chunks(2) {
        range_exprs.push(&pair[0]);
        crit_vals.push(eval(&pair[1], cx));
    }
    let rs = match ranges(&range_exprs, cx) {
        Ok(r) => r,
        Err(e) => return Val::Err(e),
    };
    let shape = rs[0].shape();
    if rs.iter().any(|r| r.shape() != shape) {
        return Val::Err(Error::Value);
    }
    // 位置ごとの印（1 ビット）を置ける大きさまで（`A1:XFD1048576` のような範囲は扱わない）
    if shape.0.saturating_mul(shape.1) > 2_000_000_000 {
        return Val::Err(Error::Num);
    }
    let (sum_range, crit_ranges) = if sum {
        (Some(&rs[0]), &rs[1..])
    } else {
        (None, &rs[..])
    };
    // 条件が配列なら要素ごとの結果（スピル）
    let one = |crits: &[Cell<'_>]| -> Val {
        if matches!(agg, Agg::Sum | Agg::Count)
            && let Some(v) = batched(cx, sum_range, crit_ranges, crits)
        {
            return v;
        }
        let n = (shape.0 * shape.1) as usize;
        let mut mask = vec![u64::MAX; n.div_ceil(64)];
        for (r, c) in crit_ranges.iter().zip(crits) {
            let crit = Criterion::new(*c, cx.sys);
            r.each(cx, &mut |i, v| {
                if !crit.test(v) {
                    mask[i / 64] &= !(1 << (i % 64));
                }
            });
        }
        let on = |i: usize| mask[i / 64] >> (i % 64) & 1 == 1;
        match sum_range {
            None => Val::Num((0..n).filter(|&i| on(i)).count() as f64),
            Some(s) => {
                let mut total = 0.0;
                let mut count = 0u64;
                let mut best: Option<f64> = None;
                let mut err = None;
                s.each(cx, &mut |i, v| {
                    if on(i) {
                        match v {
                            Cell::Num(x) => {
                                total += x;
                                count += 1;
                                best = Some(match best {
                                    None => x,
                                    Some(b) if agg == Agg::Min => b.min(x),
                                    Some(b) => b.max(x),
                                });
                            }
                            Cell::Err(e) if err.is_none() => err = Some(e),
                            _ => {}
                        }
                    }
                });
                match err {
                    Some(e) => Val::Err(e),
                    None => match agg {
                        Agg::Average if count == 0 => Val::Err(Error::Div0),
                        Agg::Average => Val::Num(total / count as f64),
                        Agg::Max | Agg::Min => Val::Num(best.unwrap_or(0.0)),
                        _ => Val::Num(total),
                    },
                }
            }
        }
    };
    let dims = crit_vals
        .iter()
        .filter_map(|v| match v {
            Val::Array(a) => Some((a.rows, a.cols)),
            _ => None,
        })
        .fold(None, |acc: Option<(usize, usize)>, d| {
            Some(acc.map_or(d, |(r, c)| (r.max(d.0), c.max(d.1))))
        });
    match dims {
        None => {
            let crits: Vec<Cell<'_>> = crit_vals.iter().map(Val::cell).collect();
            one(&crits)
        }
        Some((rows, cols)) => {
            let mut data = Vec::with_capacity(rows * cols);
            for r in 0..rows {
                for c in 0..cols {
                    let crits: Vec<Cell<'_>> = crit_vals
                        .iter()
                        .map(|v| match v {
                            Val::Array(a) => {
                                let rr = if a.rows == 1 { 0 } else { r };
                                let cc = if a.cols == 1 { 0 } else { c };
                                if rr < a.rows && cc < a.cols {
                                    a.get(rr, cc).cell()
                                } else {
                                    Cell::Err(Error::NA)
                                }
                            }
                            v => v.cell(),
                        })
                        .collect();
                    data.push(one(&crits));
                }
            }
            Val::Array(Arc::new(Array::new(rows, cols, data)))
        }
    }
}

/// 同じ範囲の `SUMIFS`・`COUNTIFS` をまとめて計算する（すべて 1 列の範囲・式を含まない・条件が
/// すべて「等しい」のとき。2 回目からは集計の表を引くだけ）。まとめられなければ `None`。
fn batched(
    cx: &Context<'_>,
    sum_range: Option<&Range>,
    crit_ranges: &[Range],
    crits: &[Cell<'_>],
) -> Option<Val> {
    let cache = cx.cache?;
    let single = |r: &Range| match r {
        Range::Area(s, a) if a.cols() == 1 && cx.grid.stable(*s, a) => Some((*s, *a)),
        _ => None,
    };
    let crit_areas: Vec<(usize, Area)> = crit_ranges.iter().map(single).collect::<Option<_>>()?;
    let sum_area = match sum_range {
        Some(r) => Some(single(r)?),
        None => None,
    };
    let keys: Vec<crate::index::Key> = crits
        .iter()
        .map(|c| Criterion::new(*c, cx.sys).eq_key())
        .collect::<Option<_>>()?;
    let gk = crate::index::GroupKey {
        sum: sum_area.map(|(s, a)| crate::index::area_key(s, &a)),
        crit: crit_areas
            .iter()
            .map(|(s, a)| crate::index::area_key(*s, a))
            .collect(),
    };
    let table = cache.group(gk, || {
        crate::index::GroupTable::build(cx.grid, cx.sys, &crit_areas, sum_area)
    })?;
    let (total, count, err) = table.get(&keys);
    Some(match (sum_area, err) {
        (None, _) => Val::Num(count as f64),
        (Some(_), Some(e)) => Val::Err(e),
        (Some(_), None) => Val::Num(total),
    })
}

// ---- XLOOKUP ----------------------------------------------------------------------

/// `XLOOKUP`・`XMATCH` の一致モード。Excel と同じく、2 より大きい値は完全一致とみなす。
pub(crate) fn match_mode(mode: f64) -> Result<i32, Error> {
    match mode.trunc() {
        m if m < -1.0 => Err(Error::Value),
        m if m > 2.0 => Ok(0),
        m => Ok(m as i32),
    }
}

/// `XLOOKUP`: 範囲から見つけたものは参照のまま返す（`XLOOKUP(…):XLOOKUP(…)` の範囲にできる）。
pub(crate) fn xlookup(args: &[Expr], cx: &Context<'_>) -> Raw {
    if args.len() < 3 || args.len() > 6 {
        return Raw::err(Error::Value);
    }
    let rs = match ranges(&[&args[1], &args[2]], cx) {
        Ok(r) => r,
        Err(e) => return Raw::err(e),
    };
    let (look, ret) = (&rs[0], &rs[1]);
    let (lr, lc) = look.shape();
    let vertical = lc == 1;
    if !vertical && lr != 1 {
        return Raw::err(Error::Value);
    }
    let n = if vertical { lr } else { lc } as usize;
    let (rr, rc) = ret.shape();
    if (vertical && rr as usize != n) || (!vertical && rc as usize != n) {
        return Raw::err(Error::Value);
    }
    let match_mode = match opt_num(args, 4, 0.0, cx).and_then(match_mode) {
        Ok(m) => m,
        Err(e) => return Raw::err(e),
    };
    let search_mode = match opt_num(args, 5, 1.0, cx) {
        Ok(m) if [1.0, -1.0, 2.0, -2.0].contains(&m) => m as i32,
        Ok(_) => return Raw::err(Error::Value),
        Err(e) => return Raw::err(e),
    };
    let result = |i: usize| -> Raw {
        // 見つけた位置の、戻り範囲の行（縦）・列（横）
        if let Range::Area(sheet, a) = ret {
            let mut a = *a;
            if vertical {
                a.r0 += i as u64;
                a.r1 = a.r0;
            } else {
                a.c0 += i as u32;
                a.c1 = a.c0;
            }
            return Raw::R(*sheet, a);
        }
        let count = if vertical { rc } else { rr } as usize;
        let cells: Vec<Val> = (0..count)
            .map(|k| {
                let idx = if vertical {
                    i * rc as usize + k
                } else {
                    k * rc as usize + i
                };
                ret.at(cx, idx)
            })
            .collect();
        Raw::V(if cells.len() == 1 {
            cells.into_iter().next().unwrap_or_default()
        } else if vertical {
            Val::Array(Arc::new(Array::new(1, count, cells)))
        } else {
            Val::Array(Arc::new(Array::new(count, 1, cells)))
        })
    };
    let not_found = || {
        if missing(args, 3) {
            Raw::err(Error::NA)
        } else {
            resolve(&args[3], cx)
        }
    };
    let find = |key: &Val| -> Raw {
        if let Val::Err(e) = key {
            return Raw::err(*e);
        }
        let key = key.cell();
        let found = if search_mode.abs() == 2 {
            binary_search(look, cx, n, key, match_mode, search_mode < 0)
        } else {
            linear_search(look, cx, key, match_mode, search_mode < 0)
        };
        match found {
            Some(i) => result(i),
            None => not_found(),
        }
    };
    match eval(&args[0], cx) {
        Val::Array(keys) => {
            // 検索値が配列なら要素ごと（各結果の左上）
            let data = keys
                .data
                .iter()
                .map(|k| match find(k).val(cx) {
                    Val::Array(a) => a.data.first().cloned().unwrap_or_default(),
                    v => v,
                })
                .collect();
            Raw::V(Val::Array(Arc::new(Array::new(keys.rows, keys.cols, data))))
        }
        k => find(&k),
    }
}

/// 完全一致か（ワイルドカードのときは文字列をパターンで比べる）。
/// `loose` なら全角・半角も区別しない。
pub(crate) fn exact(key: Cell<'_>, v: Cell<'_>, wildcard: bool, loose: bool) -> bool {
    match (key, v) {
        (Cell::Text(k), Cell::Text(s)) if wildcard => wildcard_match(k, s),
        (Cell::Text(k), Cell::Text(s)) if loose => same_text(k, s),
        (Cell::Text(k), Cell::Text(s)) => eq_text(k, s),
        (Cell::Num(k), Cell::Num(x)) => num_cmp(k, x) == Ordering::Equal,
        (Cell::Bool(k), Cell::Bool(x)) => k == x,
        (Cell::Empty, Cell::Empty) => true,
        _ => false,
    }
}

/// 全角・半角を区別しない [`compare`]（並べ替えの順）。
pub(crate) fn compare_loose(a: Cell<'_>, b: Cell<'_>) -> Result<Ordering, Error> {
    match (a, b) {
        (Cell::Text(x), Cell::Text(y)) => Ok(crate::sort_text(x, y)),
        _ => compare(a, b),
    }
}

/// 同じ種類の値どうしで比べる（種類が違えば `None`）。
fn same_kind_cmp(v: Cell<'_>, key: Cell<'_>) -> Option<Ordering> {
    match (v, key) {
        (Cell::Num(_), Cell::Num(_))
        | (Cell::Text(_), Cell::Text(_))
        | (Cell::Bool(_), Cell::Bool(_)) => compare_loose(v, key).ok(),
        _ => None,
    }
}

pub(crate) fn linear_search(
    look: &Range,
    cx: &Context<'_>,
    key: Cell<'_>,
    mode: i32,
    last: bool,
) -> Option<usize> {
    let wildcard = mode == 2 && matches!(key, Cell::Text(k) if k.contains(['*', '?', '~']));
    // 完全一致は索引で引く（あれば）
    if !wildcard
        && (mode == 0 || mode == 2)
        && let Range::Area(sheet, a) = look
        && a.cols() == 1
        && let Some(ix) = cx.grid.exact_index(*sheet, a.c0, a.r0..a.r1 + 1)
    {
        return ix.find(key, last, mode == 0);
    }
    let mut hit: Option<usize> = None;
    // 近似一致の候補（位置・値）
    let mut best: Option<(usize, Val)> = None;
    look.each(cx, &mut |i, v| {
        if hit.is_some() && !last {
            return;
        }
        if exact(key, v, wildcard, mode != 2) {
            hit = Some(i);
            return;
        }
        if mode == -1 || mode == 1 {
            let Some(o) = same_kind_cmp(v, key) else {
                return;
            };
            let want = if mode == -1 {
                Ordering::Less
            } else {
                Ordering::Greater
            };
            if o != want {
                return;
            }
            let better = match &best {
                None => true,
                Some((_, b)) => match compare_loose(v, b.cell()) {
                    Ok(Ordering::Equal) => last,
                    Ok(x) => (x == Ordering::Greater) == (mode == -1),
                    Err(_) => false,
                },
            };
            if better {
                best = Some((i, Val::of(v)));
            }
        }
    });
    hit.or(best.map(|b| b.0))
}

pub(crate) fn binary_search(
    look: &Range,
    cx: &Context<'_>,
    n: usize,
    key: Cell<'_>,
    mode: i32,
    descending: bool,
) -> Option<usize> {
    // 「key 以下の最後の位置」を探す（降順なら逆向き）
    let (mut lo, mut hi) = (0usize, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let v = look.at(cx, mid);
        let o = compare_loose(v.cell(), key).unwrap_or(Ordering::Greater);
        let before = if descending {
            o != Ordering::Less
        } else {
            o != Ordering::Greater
        };
        if before {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    // lo は key を超える最初の位置。lo - 1 が key 以下の最後
    let at = |i: usize| look.at(cx, i);
    if lo > 0 && exact(key, at(lo - 1).cell(), false, mode != 2) {
        return Some(lo - 1);
    }
    match (mode, descending) {
        (-1, false) | (1, true) => lo.checked_sub(1),
        (1, false) | (-1, true) => (lo < n).then_some(lo),
        _ => None,
    }
}

// ---- 文字列 ------------------------------------------------------------------------

pub(crate) const MAX_TEXT: usize = 32_767;

fn concat(args: &[Expr], cx: &Context<'_>) -> Val {
    let mut out = String::new();
    for e in args {
        let a = arg(e, cx);
        let mut err = None;
        each_cell(&a, cx, &mut |c| match text(c) {
            Ok(s) => out.push_str(&s),
            Err(e) if err.is_none() => err = Some(e),
            Err(_) => {}
        });
        if let Some(e) = err {
            return Val::Err(e);
        }
        if out.len() > MAX_TEXT * 4 {
            return Val::Err(Error::Value);
        }
    }
    if out.chars().count() > MAX_TEXT {
        return Val::Err(Error::Value);
    }
    Val::text(&out)
}

fn textjoin(args: &[Expr], cx: &Context<'_>) -> Val {
    if args.len() < 3 {
        return Val::Err(Error::Value);
    }
    // 区切りは配列でもよい（順に使う）
    let mut delims = Vec::new();
    let mut err = None;
    each_cell(&arg(&args[0], cx), cx, &mut |c| match text(c) {
        Ok(s) => delims.push(s),
        Err(e) => err = Some(e),
    });
    if let Some(e) = err {
        return Val::Err(e);
    }
    if delims.is_empty() {
        delims.push(String::new());
    }
    let ignore = match opt_bool(args, 1, true, cx) {
        Ok(b) => b,
        Err(e) => return Val::Err(e),
    };
    let mut parts = Vec::new();
    for e in &args[2..] {
        let a = arg(e, cx);
        let mut err = None;
        each_cell(&a, cx, &mut |c| match text(c) {
            Ok(s) => {
                if !(ignore && s.is_empty()) {
                    parts.push(s);
                }
            }
            Err(e) if err.is_none() => err = Some(e),
            Err(_) => {}
        });
        if let Some(e) = err {
            return Val::Err(e);
        }
    }
    let mut out = String::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            out.push_str(&delims[(i - 1) % delims.len()]);
        }
        out.push_str(p);
        if out.len() > MAX_TEXT * 4 {
            return Val::Err(Error::Value);
        }
    }
    if out.chars().count() > MAX_TEXT {
        return Val::Err(Error::Value);
    }
    Val::text(&out)
}

/// 区切りの引数（文字列か、文字列の配列）。
pub(crate) fn delimiters(a: &Arg, cx: &Context<'_>) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    let mut err = None;
    each_cell(a, cx, &mut |c| match text(c) {
        Ok(s) => {
            if !s.is_empty() {
                out.push(s)
            }
        }
        Err(e) => err = Some(e),
    });
    match err {
        Some(e) => Err(e),
        None => Ok(out),
    }
}

/// 区切りで分ける（区切りが複数なら、どれでも分ける。`fold` なら大文字・小文字を区別しない）。
fn split_by(s: &str, delims: &[String], fold: bool) -> Vec<String> {
    if delims.is_empty() {
        return vec![s.to_owned()];
    }
    let hay = if fold { s.to_lowercase() } else { s.to_owned() };
    let ds: Vec<String> = delims
        .iter()
        .map(|d| if fold { d.to_lowercase() } else { d.clone() })
        .collect();
    // 小文字にして長さが変わる文字があれば区別したまま分ける
    let (hay, ds) = if hay.len() == s.len() {
        (hay, ds)
    } else {
        (s.to_owned(), delims.to_vec())
    };
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < hay.len() {
        if let Some(d) = ds.iter().find(|d| hay[i..].starts_with(d.as_str())) {
            out.push(s[start..i].to_owned());
            i += d.len();
            start = i;
        } else {
            i += hay[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push(s[start..].to_owned());
    out
}

fn textsplit(args: &[Expr], cx: &Context<'_>) -> Val {
    if args.len() < 2 || args.len() > 6 {
        return Val::Err(Error::Value);
    }
    let src = match eval(&args[0], cx) {
        Val::Array(_) => return Val::Err(Error::Value),
        v => match text(v.cell()) {
            Ok(s) => s,
            Err(e) => return Val::Err(e),
        },
    };
    let col_d = if missing(args, 1) {
        Vec::new()
    } else {
        match delimiters(&arg(&args[1], cx), cx) {
            Ok(d) => d,
            Err(e) => return Val::Err(e),
        }
    };
    let row_d = if missing(args, 2) {
        Vec::new()
    } else {
        match delimiters(&arg(&args[2], cx), cx) {
            Ok(d) => d,
            Err(e) => return Val::Err(e),
        }
    };
    if col_d.is_empty() && row_d.is_empty() {
        return Val::Err(Error::Value);
    }
    let ignore = match opt_bool(args, 3, false, cx) {
        Ok(b) => b,
        Err(e) => return Val::Err(e),
    };
    let fold = match opt_num(args, 4, 0.0, cx) {
        Ok(m) => m == 1.0,
        Err(e) => return Val::Err(e),
    };
    let pad = if missing(args, 5) {
        Val::Err(Error::NA)
    } else {
        eval(&args[5], cx)
    };
    let rows: Vec<Vec<String>> = split_by(&src, &row_d, fold)
        .into_iter()
        .filter(|r| !(ignore && r.is_empty()))
        .map(|r| {
            split_by(&r, &col_d, fold)
                .into_iter()
                .filter(|c| !(ignore && c.is_empty()))
                .collect::<Vec<_>>()
        })
        .filter(|r| !(ignore && r.is_empty()))
        .collect();
    if rows.is_empty() {
        return Val::Err(Error::Calc);
    }
    let cols = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    if (rows.len() * cols) as u64 > MAX_ARRAY {
        return Val::Err(Error::Calc);
    }
    let mut data = Vec::with_capacity(rows.len() * cols);
    for r in &rows {
        for c in 0..cols {
            data.push(match r.get(c) {
                Some(s) => Val::text(s),
                None => pad.clone(),
            });
        }
    }
    Val::Array(Arc::new(Array::new(rows.len(), cols, data)))
}

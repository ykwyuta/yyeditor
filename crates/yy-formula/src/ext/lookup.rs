//! 検索・参照と、配列を作る・組み替える関数。

use std::cmp::Ordering;
use std::sync::Arc;

use super::{array, done, lift, matrix, n, n_or, s, to_matrix};
use crate::eval::{Context, MAX_ARRAY, Raw, compare, eval, num, reference, resolve};
use crate::func::{Range, binary_search, linear_search, missing, opt_bool, opt_num, ranges};
use crate::parse::{Area, Expr};
use crate::{Array, Cell, Error, Val};

type R = Result<Val, Error>;

/// 同じ種類の値か。
fn same_kind(a: Cell<'_>, b: Cell<'_>) -> bool {
    matches!(
        (a, b),
        (Cell::Num(_), Cell::Num(_))
            | (Cell::Text(_), Cell::Text(_))
            | (Cell::Bool(_), Cell::Bool(_))
    )
}

/// 昇順に並んだ範囲の、`key` 以下の最後の位置（種類の違う値・空・エラーは飛ばす）。
fn approx(look: &Range, cx: &Context<'_>, len: usize, key: Cell<'_>) -> Option<usize> {
    let (mut lo, mut hi) = (0usize, len);
    let mut best = None;
    while lo < hi {
        let mid = (lo + hi) / 2;
        // 真ん中から後ろの、比べられる値
        let mut at = mid;
        let mut found = None;
        while at < hi {
            let v = look.at(cx, at);
            if same_kind(v.cell(), key) {
                found = compare(v.cell(), key).ok();
                break;
            }
            at += 1;
        }
        match found {
            Some(o) if o != Ordering::Greater => {
                best = Some(at);
                lo = at + 1;
            }
            _ => hi = mid,
        }
    }
    best
}

/// 検索値（空は 0）。
fn key_of(v: &Val) -> Result<Val, Error> {
    match v {
        Val::Empty => Ok(Val::Num(0.0)),
        Val::Err(e) => Err(*e),
        v => Ok(v.clone()),
    }
}

/// 表の 1 列（`row` なら 1 行）。
fn line(t: &Range, i: usize, row: bool) -> Range {
    match t {
        Range::Area(sheet, a) => {
            let mut a = *a;
            if row {
                a.r0 += i as u64;
                a.r1 = a.r0;
            } else {
                a.c0 += i as u32;
                a.c1 = a.c0;
            }
            Range::Area(*sheet, a)
        }
        Range::Values(a) => {
            let data: Vec<Val> = if row {
                (0..a.cols).map(|c| a.get(i, c).clone()).collect()
            } else {
                (0..a.rows).map(|r| a.get(r, i).clone()).collect()
            };
            let len = data.len();
            Range::Values(Arc::new(if row {
                Array::new(1, len, data)
            } else {
                Array::new(len, 1, data)
            }))
        }
        Range::Scalar(v) => Range::Scalar(v.clone()),
    }
}

fn table_lookup(args: &[Expr], cx: &Context<'_>, horizontal: bool) -> Val {
    let go = || -> R {
        let t = ranges(&[&args[1]], cx)?.remove(0);
        if let Range::Scalar(Val::Err(e)) = &t {
            return Err(*e);
        }
        let (rows, cols) = t.shape();
        let (len, width) = if horizontal {
            (cols, rows)
        } else {
            (rows, cols)
        };
        let first = line(&t, 0, horizontal);
        let mode = match args.get(3) {
            None => Val::Bool(true),
            Some(e) => eval(e, cx),
        };
        let vals = [eval(&args[0], cx), eval(&args[2], cx), mode];
        Ok(lift(&vals, &|v| {
            done((|| {
                let key = key_of(&v[0])?;
                let k = n(v, 1, cx)?.trunc();
                let near = n(v, 2, cx)? != 0.0;
                if k < 1.0 {
                    return Err(Error::Value);
                }
                if k > width as f64 {
                    return Err(Error::Ref);
                }
                let hit = if near {
                    approx(&first, cx, len as usize, key.cell())
                } else {
                    linear_search(&first, cx, key.cell(), 2, false)
                };
                let i = hit.ok_or(Error::NA)?;
                let k = k as usize - 1;
                Ok(t.at(
                    cx,
                    if horizontal {
                        k * cols as usize + i
                    } else {
                        i * cols as usize + k
                    },
                ))
            })())
        }))
    };
    done(go())
}

pub(super) fn vlookup(args: &[Expr], cx: &Context<'_>) -> Val {
    table_lookup(args, cx, false)
}

pub(super) fn hlookup(args: &[Expr], cx: &Context<'_>) -> Val {
    table_lookup(args, cx, true)
}

/// 1 行・1 列の範囲。
fn vector(e: &Expr, cx: &Context<'_>) -> Result<(Range, usize), Error> {
    let r = ranges(&[e], cx)?.remove(0);
    if let Range::Scalar(Val::Err(e)) = &r {
        return Err(*e);
    }
    let (rows, cols) = r.shape();
    if rows != 1 && cols != 1 {
        return Err(Error::NA);
    }
    let len = (rows * cols) as usize;
    Ok((r, len))
}

pub(super) fn match_(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let (look, len) = vector(&args[1], cx)?;
        let mode = opt_num(args, 2, if args.len() > 2 { 0.0 } else { 1.0 }, cx)?;
        Ok(lift(&[eval(&args[0], cx)], &|v| {
            done((|| {
                let key = key_of(&v[0])?;
                let hit = if mode > 0.0 {
                    approx(&look, cx, len, key.cell())
                } else if mode == 0.0 {
                    linear_search(&look, cx, key.cell(), 2, false)
                } else {
                    // 降順: key 以上の最後（小さい値が出たところまで）
                    let mut best = None;
                    let mut over = false;
                    look.each(cx, &mut |i, c| {
                        if over || !same_kind(c, key.cell()) {
                            return;
                        }
                        match compare(c, key.cell()) {
                            Ok(Ordering::Less) => over = true,
                            Ok(Ordering::Equal) => {
                                best = Some(i);
                                over = true;
                            }
                            _ => best = Some(i),
                        }
                    });
                    best
                };
                hit.map(|i| Val::Num((i + 1) as f64)).ok_or(Error::NA)
            })())
        }))
    };
    done(go())
}

pub(super) fn xmatch(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let (look, len) = vector(&args[1], cx)?;
        let mode = opt_num(args, 2, 0.0, cx)?;
        let dir = opt_num(args, 3, 1.0, cx)?;
        let mode = f64::from(crate::func::match_mode(mode)?);
        if ![1.0, -1.0, 2.0, -2.0].contains(&dir) {
            return Err(Error::Value);
        }
        Ok(lift(&[eval(&args[0], cx)], &|v| {
            if let Val::Err(e) = &v[0] {
                return Val::Err(*e);
            }
            let key = v[0].cell();
            let hit = if dir.abs() == 2.0 {
                binary_search(&look, cx, len, key, mode as i32, dir < 0.0)
            } else {
                linear_search(&look, cx, key, mode as i32, dir < 0.0)
            };
            hit.map_or(Val::Err(Error::NA), |i| Val::Num((i + 1) as f64))
        }))
    };
    done(go())
}

pub(super) fn lookup(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let t = ranges(&[&args[1]], cx)?.remove(0);
        if let Range::Scalar(Val::Err(e)) = &t {
            return Err(*e);
        }
        let (rows, cols) = t.shape();
        // 配列の形: 横に長ければ最初の行で探して最後の行、そうでなければ最初の列で探して最後の列
        let across = cols > rows;
        let look = line(&t, 0, across);
        let len = if across { cols } else { rows } as usize;
        let ret = if missing(args, 2) {
            line(&t, (if across { rows } else { cols }) as usize - 1, across)
        } else {
            vector(&args[2], cx)?.0
        };
        let ret_len = {
            let (r, c) = ret.shape();
            (r * c) as usize
        };
        Ok(lift(&[eval(&args[0], cx)], &|v| {
            done((|| {
                let key = key_of(&v[0])?;
                let i = approx(&look, cx, len, key.cell()).ok_or(Error::NA)?;
                if i >= ret_len {
                    return Err(Error::Ref);
                }
                Ok(ret.at(cx, i))
            })())
        }))
    };
    done(go())
}

/// `INDEX(配列, 行, [列], [領域])`: 行・列が 0 なら、その列・行のすべて。範囲から選んだものは参照のまま返す。
pub(super) fn index(args: &[Expr], cx: &Context<'_>) -> Raw {
    enum Src {
        A(usize, Area),
        V(Arc<Array>),
    }
    let go = || -> Result<Raw, Error> {
        let area = opt_num(args, 3, 1.0, cx)?.trunc();
        let src = match resolve(&args[0], cx) {
            Raw::Areas(l) if area >= 1.0 && area <= l.len() as f64 => {
                let (sheet, a) = l[area as usize - 1];
                Src::A(sheet, a)
            }
            Raw::Areas(_) => return Err(Error::Ref),
            Raw::Span(..) => return Err(Error::Value),
            _ if area != 1.0 => return Err(Error::Ref),
            Raw::R(sheet, a) => Src::A(sheet, a),
            r => Src::V(to_matrix(r.val(cx))?),
        };
        let (rows, cols) = match &src {
            Src::A(_, a) => (
                (a.r1 - a.r0).saturating_add(1),
                u64::from(a.c1 - a.c0).saturating_add(1),
            ),
            Src::V(a) => (a.rows as u64, a.cols as u64),
        };
        let r = args.get(1).map_or(Val::Num(0.0), |e| eval(e, cx));
        let c = args.get(2).map(|e| eval(e, cx));
        let one_line = c.is_none() && rows == 1;
        let vals = [
            r,
            c.unwrap_or(Val::Num(if rows == 1 && cols == 1 { 1.0 } else { 0.0 })),
        ];
        let pick = |v: &[Val]| -> Result<Raw, Error> {
            let (mut r, mut c) = (n(v, 0, cx)?.trunc(), n(v, 1, cx)?.trunc());
            if one_line {
                (r, c) = (1.0, r);
            }
            if r < 0.0 || c < 0.0 {
                return Err(Error::Value);
            }
            if r > rows as f64 || c > cols as f64 {
                return Err(Error::Ref);
            }
            let (r, c) = (r as u64, c as u64);
            Ok(match &src {
                Src::V(a) if r > 0 && c > 0 => {
                    Raw::V(a.get(r as usize - 1, c as usize - 1).clone())
                }
                Src::A(sheet, a) => {
                    let mut p = *a;
                    if r > 0 {
                        p.r0 = a.r0 + r - 1;
                        p.r1 = p.r0;
                    }
                    if c > 0 {
                        p.c0 = a.c0 + c as u32 - 1;
                        p.c1 = p.c0;
                    }
                    Raw::R(*sheet, p)
                }
                Src::V(a) => {
                    let rs = if r > 0 {
                        r as usize - 1..r as usize
                    } else {
                        0..a.rows
                    };
                    let cs = if c > 0 {
                        c as usize - 1..c as usize
                    } else {
                        0..a.cols
                    };
                    let mut data = Vec::with_capacity(rs.len() * cs.len());
                    for i in rs.clone() {
                        for j in cs.clone() {
                            data.push(a.get(i, j).clone());
                        }
                    }
                    Raw::V(array(rs.len(), cs.len(), data))
                }
            })
        };
        if vals.iter().any(|v| matches!(v, Val::Array(_))) {
            return Ok(Raw::V(lift(&vals, &|v| {
                pick(v).map_or_else(Val::Err, |r| r.val(cx))
            })));
        }
        pick(&vals)
    };
    go().unwrap_or_else(Raw::err)
}

/// `CHOOSE(番号, 値1, …)`: 番号が 1 つなら選んだ値だけを計算する（参照は参照のまま）。
pub(super) fn choose(args: &[Expr], cx: &Context<'_>) -> Raw {
    let i = eval(&args[0], cx);
    if !matches!(i, Val::Array(_)) {
        return match num(&i, cx.sys).map(f64::trunc) {
            Ok(i) if i < 1.0 || i >= args.len() as f64 => Raw::err(Error::Value),
            Ok(i) => match &args[i as usize] {
                Expr::Missing => Raw::V(Val::Num(0.0)),
                e => resolve(e, cx),
            },
            Err(e) => Raw::err(e),
        };
    }
    let vals: Vec<Val> = std::iter::once(i)
        .chain(args[1..].iter().map(|e| eval(e, cx)))
        .collect();
    Raw::V(lift(&vals, &|v| {
        done(num(&v[0], cx.sys).and_then(|i| {
            let i = i.trunc();
            if i < 1.0 || i >= v.len() as f64 {
                return Err(Error::Value);
            }
            Ok(v[i as usize].clone())
        }))
    }))
}

pub(super) fn column(args: &[Expr], cx: &Context<'_>) -> Val {
    if missing(args, 0) {
        return Val::Num(f64::from(cx.col + 1));
    }
    match reference(&args[0], cx) {
        Some(Ok((_, a))) if a.c0 == a.c1 => Val::Num(f64::from(a.c0 + 1)),
        Some(Ok((_, a))) => {
            let c1 = a.c1.min(crate::MAX_COL).max(a.c0);
            let data: Vec<Val> = (a.c0..=c1).map(|c| Val::Num(f64::from(c + 1))).collect();
            array(1, data.len(), data)
        }
        Some(Err(e)) => Val::Err(e),
        None => Val::Err(Error::Value),
    }
}

/// 配列の行・列の数（列全体・行全体の参照は Excel の大きさ）。
fn size(e: &Expr, cx: &Context<'_>) -> Result<(u64, u64), Error> {
    match resolve(e, cx) {
        Raw::R(_, a) => Ok((
            if a.r1 == u64::MAX { 1_048_575 } else { a.r1 }.saturating_sub(a.r0) + 1,
            u64::from(
                if a.c1 == u32::MAX {
                    crate::MAX_COL
                } else {
                    a.c1
                }
                .saturating_sub(a.c0),
            ) + 1,
        )),
        r => {
            let a = to_matrix(r.val(cx))?;
            Ok((a.rows as u64, a.cols as u64))
        }
    }
}

pub(super) fn rows(args: &[Expr], cx: &Context<'_>) -> Val {
    done(size(&args[0], cx).map(|s| Val::Num(s.0 as f64)))
}

pub(super) fn columns(args: &[Expr], cx: &Context<'_>) -> Val {
    done(size(&args[0], cx).map(|s| Val::Num(s.1 as f64)))
}

pub(super) fn address(v: &[Val], cx: &Context<'_>) -> R {
    let (r, c) = (n(v, 0, cx)?.trunc(), n(v, 1, cx)?.trunc());
    let kind = n_or(v, 2, 1.0, cx)?.trunc();
    let a1 = n_or(v, 3, 1.0, cx)? != 0.0;
    if !(1.0..=1_048_576.0).contains(&r)
        || !(1.0..=16_384.0).contains(&c)
        || !(1.0..=4.0).contains(&kind)
    {
        return Err(Error::Value);
    }
    let (abs_r, abs_c) = (kind <= 2.0, kind == 1.0 || kind == 3.0);
    let (r, c) = (r as u64, c as u32);
    let mut out = String::new();
    if v.len() > 4 {
        out = crate::sheet_prefix(&s(v, 4)?);
    }
    if a1 {
        let d = |b: bool| if b { "$" } else { "" };
        out += &format!("{}{}{}{r}", d(abs_c), crate::col_name(c - 1), d(abs_r));
    } else {
        let p = |l: &str, x: String, abs: bool| {
            if abs {
                format!("{l}{x}")
            } else {
                format!("{l}[{x}]")
            }
        };
        out += &p("R", r.to_string(), abs_r);
        out += &p("C", c.to_string(), abs_c);
    }
    Ok(Val::text(&out))
}

/// `HYPERLINK(リンク先, [別名])`: 表示する値だけを返す（リンクは開かない）。
pub(super) fn hyperlink(v: &[Val], _: &Context<'_>) -> R {
    Ok(v.get(1).unwrap_or(&v[0]).clone())
}

// ---- 配列 ------------------------------------------------------------------------------

fn from_rows(rows: Vec<usize>, a: &Array) -> Val {
    let mut data = Vec::with_capacity(rows.len() * a.cols);
    for r in &rows {
        data.extend_from_slice(&a.data[r * a.cols..(r + 1) * a.cols]);
    }
    array(rows.len(), a.cols, data)
}

fn from_cols(cols: Vec<usize>, a: &Array) -> Val {
    let mut data = Vec::with_capacity(cols.len() * a.rows);
    for r in 0..a.rows {
        data.extend(cols.iter().map(|c| a.get(r, *c).clone()));
    }
    array(a.rows, cols.len(), data)
}

fn transposed(a: &Array) -> Array {
    let mut data = Vec::with_capacity(a.data.len());
    for c in 0..a.cols {
        data.extend((0..a.rows).map(|r| a.get(r, c).clone()));
    }
    Array::new(a.cols, a.rows, data)
}

pub(super) fn transpose(args: &[Expr], cx: &Context<'_>) -> Val {
    match eval(&args[0], cx) {
        Val::Array(a) => {
            let t = transposed(&a);
            array(t.rows, t.cols, t.data)
        }
        v => v,
    }
}

pub(super) fn filter(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let (a, inc) = (matrix(&args[0], cx)?, matrix(&args[1], cx)?);
        let by_row = inc.cols == 1 && inc.rows == a.rows;
        let by_col = inc.rows == 1 && inc.cols == a.cols;
        if !by_row && !by_col {
            return Err(Error::Value);
        }
        let mut keep = Vec::new();
        for (i, v) in inc.data.iter().enumerate() {
            let on = match v {
                Val::Err(e) => return Err(*e),
                Val::Text(_) => return Err(Error::Value),
                v => num(v, cx.sys)? != 0.0,
            };
            if on {
                keep.push(i);
            }
        }
        if keep.is_empty() {
            return if missing(args, 2) {
                Err(Error::Calc)
            } else {
                Ok(eval(&args[2], cx))
            };
        }
        Ok(if by_row {
            from_rows(keep, &a)
        } else {
            from_cols(keep, &a)
        })
    };
    done(go())
}

/// 並べ替えの順（数値 < 文字列 < 真偽値 < エラー。空はいつも最後）。
pub(super) fn sort_cmp(a: &Val, b: &Val, desc: bool) -> Ordering {
    let class = |v: &Val| match v {
        Val::Empty => 2,
        Val::Err(_) => 1,
        _ => 0,
    };
    let (x, y) = (class(a), class(b));
    if x == 2 || y == 2 {
        return x.cmp(&y).then(Ordering::Equal);
    }
    let o = if x == 0 && y == 0 {
        crate::func::compare_loose(a.cell(), b.cell()).unwrap_or(Ordering::Equal)
    } else {
        x.cmp(&y)
    };
    if desc { o.reverse() } else { o }
}

fn order_of(v: &Val, cx: &Context<'_>) -> Result<bool, Error> {
    match num(v, cx.sys)?.trunc() {
        1.0 => Ok(false),
        -1.0 => Ok(true),
        _ => Err(Error::Value),
    }
}

pub(super) fn sort(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let a = matrix(&args[0], cx)?;
        let by_col = opt_bool(args, 3, false, cx)?;
        let list = |i: usize| -> Result<Vec<Val>, Error> {
            if missing(args, i) {
                return Ok(vec![Val::Num(1.0)]);
            }
            Ok(matrix(&args[i], cx)?.data.clone())
        };
        let (idx, ord) = (list(1)?, list(2)?);
        let width = if by_col { a.rows } else { a.cols };
        let mut keys = Vec::new();
        for (k, i) in idx.iter().enumerate() {
            let i = num(i, cx.sys)?.trunc();
            if i < 1.0 || i > width as f64 {
                return Err(Error::Value);
            }
            let o = if ord.len() == 1 {
                &ord[0]
            } else {
                ord.get(k).ok_or(Error::Value)?
            };
            keys.push((i as usize - 1, order_of(o, cx)?));
        }
        let len = if by_col { a.cols } else { a.rows };
        let mut order: Vec<usize> = (0..len).collect();
        order.sort_by(|x, y| {
            keys.iter().fold(Ordering::Equal, |o, (k, desc)| {
                o.then_with(|| {
                    if by_col {
                        sort_cmp(a.get(*k, *x), a.get(*k, *y), *desc)
                    } else {
                        sort_cmp(a.get(*x, *k), a.get(*y, *k), *desc)
                    }
                })
            })
        });
        Ok(if by_col {
            from_cols(order, &a)
        } else {
            from_rows(order, &a)
        })
    };
    done(go())
}

pub(super) fn sortby(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let a = matrix(&args[0], cx)?;
        let mut keys: Vec<(Arc<Array>, bool)> = Vec::new();
        for p in args[1..].chunks(2) {
            let k = matrix(&p[0], cx)?;
            let desc = match p.get(1) {
                None | Some(Expr::Missing) => false,
                Some(o) => order_of(&eval(o, cx), cx)?,
            };
            keys.push((k, desc));
        }
        let by_row = keys.iter().all(|(k, _)| k.cols == 1 && k.rows == a.rows);
        if !by_row && !keys.iter().all(|(k, _)| k.rows == 1 && k.cols == a.cols) {
            return Err(Error::Value);
        }
        let mut order: Vec<usize> = (0..if by_row { a.rows } else { a.cols }).collect();
        order.sort_by(|x, y| {
            keys.iter().fold(Ordering::Equal, |o, (k, desc)| {
                o.then_with(|| sort_cmp(&k.data[*x], &k.data[*y], *desc))
            })
        });
        Ok(if by_row {
            from_rows(order, &a)
        } else {
            from_cols(order, &a)
        })
    };
    done(go())
}

/// 重複を調べる鍵。
pub(super) fn unique_key(v: &Val, out: &mut String) {
    match v {
        Val::Empty => out.push('e'),
        Val::Num(x) => {
            let x = if *x == 0.0 { 0.0 } else { *x };
            out.push_str(&format!("n{:x}", x.to_bits()));
        }
        Val::Text(t) => {
            // 全角・半角だけの違いも同じ値
            let t = crate::collate::fold(t).unwrap_or_else(|| t.to_lowercase());
            out.push_str(&format!("t{}:{t}", t.len()));
        }
        Val::Bool(b) => out.push_str(if *b { "b1" } else { "b0" }),
        Val::Err(e) => out.push_str(e.text()),
        Val::Array(_) | Val::Lambda(_) => {}
    }
    out.push('\u{0}');
}

pub(super) fn unique(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let a = matrix(&args[0], cx)?;
        let by_col = opt_bool(args, 1, false, cx)?;
        let once = opt_bool(args, 2, false, cx)?;
        let len = if by_col { a.cols } else { a.rows };
        let mut seen: std::collections::HashMap<String, usize> = Default::default();
        let mut first: Vec<(usize, u64)> = Vec::new();
        for i in 0..len {
            let mut k = String::new();
            if by_col {
                (0..a.rows).for_each(|r| unique_key(a.get(r, i), &mut k));
            } else {
                (0..a.cols).for_each(|c| unique_key(a.get(i, c), &mut k));
            }
            let at = *seen.entry(k).or_insert_with(|| {
                first.push((i, 0));
                first.len() - 1
            });
            first[at].1 += 1;
        }
        let keep: Vec<usize> = first
            .into_iter()
            .filter(|(_, n)| !once || *n == 1)
            .map(|(i, _)| i)
            .collect();
        Ok(if by_col {
            from_cols(keep, &a)
        } else {
            from_rows(keep, &a)
        })
    };
    done(go())
}

pub(super) fn sequence(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let (r, c) = (
            opt_num(args, 0, 1.0, cx)?.trunc(),
            opt_num(args, 1, 1.0, cx)?.trunc(),
        );
        let (start, step) = (opt_num(args, 2, 1.0, cx)?, opt_num(args, 3, 1.0, cx)?);
        if r < 0.0 || c < 0.0 {
            return Err(Error::Value);
        }
        // シートに入らない大きさ（Excel と同じ `#SPILL!`）
        if r * c > MAX_ARRAY as f64 {
            return Err(Error::Spill);
        }
        let data = (0..(r * c) as usize)
            .map(|i| Val::Num(start + step * i as f64))
            .collect();
        Ok(array(r as usize, c as usize, data))
    };
    done(go())
}

/// `TAKE`・`DROP` の範囲（負なら後ろから）。
fn part(v: &Val, len: u64, take: bool, cx: &Context<'_>) -> Result<std::ops::Range<u64>, Error> {
    let k = num(v, cx.sys)?.trunc();
    let m = (k.abs().min(len as f64)) as u64;
    let r = match (take, k >= 0.0) {
        (true, true) => 0..m,
        (true, false) => len - m..len,
        (false, true) => m..len,
        (false, false) => 0..len - m,
    };
    if r.is_empty() {
        return Err(Error::Calc);
    }
    Ok(r)
}

fn sub(a: &Array, rows: &[usize], cols: &[usize]) -> Val {
    let mut data = Vec::with_capacity(rows.len() * cols.len());
    for r in rows {
        data.extend(cols.iter().map(|c| a.get(*r, *c).clone()));
    }
    array(rows.len(), cols.len(), data)
}

/// 範囲から取り出したものは参照のまま返す（`SUMIF(TAKE(…),…)` などに渡せる）。
fn take_drop(args: &[Expr], cx: &Context<'_>, take: bool) -> Raw {
    // 省いた行数・列数は「すべて」
    let all = Val::Num(if take { f64::MAX } else { 0.0 });
    let count = |i: usize| {
        if missing(args, i) {
            all.clone()
        } else {
            eval(&args[i], cx)
        }
    };
    let from = resolve(&args[0], cx);
    let counts = [count(1), count(2)];
    if let Raw::R(sheet, a) = from {
        // 列全体・行全体の参照は、Excel の行・列の数まであるものとして後ろから数える
        let rows = a.r1.min(a.r0.max(1_048_575)) - a.r0 + 1;
        let cols = u64::from(a.c1.min(crate::MAX_COL.max(a.c0)) - a.c0) + 1;
        return super::refs::each(&counts, cx, &|v| {
            let (r, c) = (part(&v[0], rows, take, cx)?, part(&v[1], cols, take, cx)?);
            let mut p =
                super::refs::part(&a, (r.start, r.end - 1), (c.start as u32, c.end as u32 - 1));
            if r.end == rows {
                p.r1 = a.r1;
            }
            if c.end == cols {
                p.c1 = a.c1;
            }
            Ok((sheet, p))
        });
    }
    let go = || -> R {
        let a = to_matrix(from.val(cx))?;
        let list = |r: std::ops::Range<u64>| r.map(|i| i as usize).collect::<Vec<_>>();
        // 行数・列数が配列なら、それぞれの始めの値
        Ok(lift(&counts, &|v| {
            let go = || -> R {
                let r = part(&v[0], a.rows as u64, take, cx)?;
                let c = part(&v[1], a.cols as u64, take, cx)?;
                Ok(sub(&a, &list(r), &list(c)))
            };
            done(go())
        }))
    };
    Raw::V(done(go()))
}

pub(super) fn take(args: &[Expr], cx: &Context<'_>) -> Raw {
    take_drop(args, cx, true)
}

pub(super) fn drop(args: &[Expr], cx: &Context<'_>) -> Raw {
    take_drop(args, cx, false)
}

/// `CHOOSEROWS`・`CHOOSECOLS` の番号（負なら後ろから）。
fn picks(args: &[Expr], len: usize, cx: &Context<'_>) -> Result<Vec<usize>, Error> {
    let mut out = Vec::new();
    for e in args {
        for v in &matrix(e, cx)?.data {
            let i = num(v, cx.sys)?.trunc();
            if i == 0.0 || i.abs() > len as f64 {
                return Err(Error::Value);
            }
            out.push(if i > 0.0 {
                i as usize - 1
            } else {
                len - (-i) as usize
            });
        }
    }
    Ok(out)
}

pub(super) fn chooserows(args: &[Expr], cx: &Context<'_>) -> Val {
    done(matrix(&args[0], cx).and_then(|a| Ok(from_rows(picks(&args[1..], a.rows, cx)?, &a))))
}

pub(super) fn choosecols(args: &[Expr], cx: &Context<'_>) -> Val {
    done(matrix(&args[0], cx).and_then(|a| Ok(from_cols(picks(&args[1..], a.cols, cx)?, &a))))
}

/// 縦につなぐ（`HSTACK` は転置して使う）。
fn stack(parts: Vec<Array>) -> Result<Array, Error> {
    let cols = parts.iter().map(|a| a.cols).max().unwrap_or(0);
    let rows: usize = parts.iter().map(|a| a.rows).sum();
    if rows as u64 * cols as u64 > MAX_ARRAY {
        return Err(Error::Num);
    }
    let mut data = Vec::with_capacity(rows * cols);
    for a in parts {
        for r in 0..a.rows {
            for c in 0..cols {
                data.push(if c < a.cols {
                    a.get(r, c).clone()
                } else {
                    Val::Err(Error::NA)
                });
            }
        }
    }
    Ok(Array::new(rows, cols, data))
}

/// つなぐ配列（エラーの値も 1 つの要素として残す）。
fn stack_parts(args: &[Expr], cx: &Context<'_>, flip: bool) -> Vec<Array> {
    args.iter()
        .map(|e| match eval(e, cx) {
            Val::Array(a) if flip => transposed(&a),
            Val::Array(a) => (*a).clone(),
            v => Array::new(1, 1, vec![v]),
        })
        .collect()
}

pub(super) fn vstack(args: &[Expr], cx: &Context<'_>) -> Val {
    done(stack(stack_parts(args, cx, false)).map(|a| array(a.rows, a.cols, a.data)))
}

pub(super) fn hstack(args: &[Expr], cx: &Context<'_>) -> Val {
    done(stack(stack_parts(args, cx, true)).map(|a| {
        let t = transposed(&a);
        array(t.rows, t.cols, t.data)
    }))
}

fn flat(args: &[Expr], cx: &Context<'_>) -> Result<Vec<Val>, Error> {
    let a = matrix(&args[0], cx)?;
    let ignore = opt_num(args, 1, 0.0, cx)?.trunc();
    if !(0.0..=3.0).contains(&ignore) {
        return Err(Error::Value);
    }
    let ignore = ignore as u8;
    let data = if opt_bool(args, 2, false, cx)? {
        transposed(&a).data
    } else {
        a.data.clone()
    };
    Ok(data
        .into_iter()
        .filter(|v| match v {
            Val::Empty => ignore & 1 == 0,
            Val::Err(_) => ignore & 2 == 0,
            _ => true,
        })
        .collect())
}

pub(super) fn tocol(args: &[Expr], cx: &Context<'_>) -> Val {
    done(flat(args, cx).map(|d| array(d.len(), 1, d)))
}

pub(super) fn torow(args: &[Expr], cx: &Context<'_>) -> Val {
    done(flat(args, cx).map(|d| array(1, d.len(), d)))
}

/// 1 行・1 列の配列を `k` 個ずつ折り返す。
fn wrapped(args: &[Expr], cx: &Context<'_>) -> Result<Array, Error> {
    let a = matrix(&args[0], cx)?;
    if a.rows != 1 && a.cols != 1 {
        return Err(Error::Value);
    }
    let k = num(&eval(&args[1], cx), cx.sys)?.trunc();
    if k < 1.0 {
        return Err(Error::Num);
    }
    let k = k.min(a.data.len() as f64) as usize;
    let pad = if missing(args, 2) {
        Val::Err(Error::NA)
    } else {
        eval(&args[2], cx)
    };
    let mut data = a.data.clone();
    let rows = data.len().div_ceil(k);
    data.resize(rows * k, pad);
    Ok(Array::new(rows, k, data))
}

pub(super) fn wraprows(args: &[Expr], cx: &Context<'_>) -> Val {
    done(wrapped(args, cx).map(|a| array(a.rows, a.cols, a.data)))
}

pub(super) fn wrapcols(args: &[Expr], cx: &Context<'_>) -> Val {
    done(wrapped(args, cx).map(|a| {
        let t = transposed(&a);
        array(t.rows, t.cols, t.data)
    }))
}

pub(super) fn expand(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let a = matrix(&args[0], cx)?;
        let r = opt_num(args, 1, a.rows as f64, cx)?.trunc();
        let c = opt_num(args, 2, a.cols as f64, cx)?.trunc();
        if r < a.rows as f64 || c < a.cols as f64 {
            return Err(Error::Value);
        }
        if r * c > MAX_ARRAY as f64 {
            return Err(Error::Num);
        }
        let pad = if missing(args, 3) {
            Val::Err(Error::NA)
        } else {
            eval(&args[3], cx)
        };
        let (r, c) = (r as usize, c as usize);
        let mut data = Vec::with_capacity(r * c);
        for i in 0..r {
            for j in 0..c {
                data.push(if i < a.rows && j < a.cols {
                    a.get(i, j).clone()
                } else {
                    pad.clone()
                });
            }
        }
        Ok(array(r, c, data))
    };
    done(go())
}

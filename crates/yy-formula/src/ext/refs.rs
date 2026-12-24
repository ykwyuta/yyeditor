//! 参照を作る関数（`OFFSET`・`INDIRECT`）。
//!
//! どのセルを読むかは計算して初めて分かるので、[`crate::Grid::reads`] で知らせる（まだ計算していない式が
//! あれば、計算の順を決める側が後で計算し直す）。

use super::num;
use crate::eval::{Context, Raw, clamp, eval, resolve};
use crate::parse::{Area, AreaKind, Expr};
use crate::{Error, MAX_COL, Val};

type At = Result<(usize, Area), Error>;

fn found(r: At, cx: &Context<'_>) -> At {
    if let Ok((s, a)) = &r {
        cx.grid.reads(*s, a);
    }
    r
}

/// 引数に配列があれば要素ごとに `f` を呼んで、参照の配列にする。
pub(super) fn each(vals: &[Val], cx: &Context<'_>, f: &dyn Fn(&[Val]) -> At) -> Raw {
    let arrays = || {
        vals.iter().filter_map(|v| match v {
            Val::Array(a) => Some(a),
            _ => None,
        })
    };
    let rows = arrays().map(|a| a.rows).max();
    let Some((rows, cols)) = rows.zip(arrays().map(|a| a.cols).max()) else {
        return match found(f(vals), cx) {
            Ok((s, a)) => Raw::R(s, a),
            Err(e) => Raw::err(e),
        };
    };
    if rows * cols > 1_000_000 {
        return Raw::err(Error::Num);
    }
    let mut out = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            let one: Option<Vec<Val>> = vals
                .iter()
                .map(|v| match v {
                    Val::Array(a) => {
                        let r = if a.rows == 1 { 0 } else { r };
                        let c = if a.cols == 1 { 0 } else { c };
                        (r < a.rows && c < a.cols).then(|| a.get(r, c).clone())
                    }
                    v => Some(v.clone()),
                })
                .collect();
            out.push(match one {
                Some(v) => found(f(&v), cx),
                None => Err(Error::NA),
            });
        }
    }
    Raw::Many(rows, cols, out)
}

/// `OFFSET(参照, 行数, 列数, [高さ], [幅])`。
pub(super) fn offset(args: &[Expr], cx: &Context<'_>) -> Raw {
    let (sheet, base) = match resolve(&args[0], cx) {
        Raw::R(s, a) => (s, a),
        Raw::V(Val::Err(e)) => return Raw::err(e),
        _ => return Raw::err(Error::Value),
    };
    let vals: Vec<Val> = args[1..].iter().map(|e| eval(e, cx)).collect();
    // 高さ・幅は、空なら元の範囲と同じ
    let given = |i: usize| !matches!(args.get(i), None | Some(Expr::Missing));
    each(&vals, cx, &|v| {
        let at = |i: usize| num(&v[i], cx.sys).map(f64::trunc);
        let (dr, dc) = (at(0)?, at(1)?);
        let height = given(3).then(|| at(2)).transpose()?;
        let width = given(4).then(|| at(3)).transpose()?;
        // 1 方向: 始め・終わり（端までの範囲は端までのまま）
        let span = |lo: u64, hi: u64, whole: bool, by: f64, size: Option<f64>, max: f64| {
            let start = lo as f64 + by;
            let (a, b) = match size {
                Some(0.0) => return Err(Error::Ref),
                Some(n) if n < 0.0 => (start + n + 1.0, start),
                Some(n) => (start, start + n - 1.0),
                None if whole => (start, max),
                None => (start, hi as f64 + by),
            };
            if a < 0.0 || b > max {
                return Err(Error::Ref);
            }
            Ok((a as u64, b as u64))
        };
        let (all_rows, all_cols) = (base.r1 == u64::MAX, base.c1 == u32::MAX);
        let (r0, r1) = span(base.r0, base.r1, all_rows, dr, height, 1e15)?;
        let (c0, c1) = span(
            base.c0.into(),
            base.c1.into(),
            all_cols,
            dc,
            width,
            f64::from(MAX_COL),
        )?;
        Ok((
            sheet,
            Area {
                r0,
                r1: if all_rows && height.is_none() {
                    u64::MAX
                } else {
                    r1
                },
                c0: c0 as u32,
                c1: if all_cols && width.is_none() {
                    u32::MAX
                } else {
                    c1 as u32
                },
                abs: [true; 4],
                kind: AreaKind::Range,
            },
        ))
    })
}

/// `INDIRECT(参照文字列, [A1形式])`。
pub(super) fn indirect(args: &[Expr], cx: &Context<'_>) -> Raw {
    let mut vals = vec![eval(&args[0], cx)];
    vals.push(match args.get(1) {
        None | Some(Expr::Missing) => Val::Bool(args.len() < 2),
        Some(e) => eval(e, cx),
    });
    each(&vals, cx, &|v| {
        let text = crate::eval::text(v[0].cell())?;
        let a1 = num(&v[1], cx.sys)? != 0.0;
        let r = if a1 {
            crate::parse::parse_ref(&text)
        } else {
            r1c1(&text, cx)
        };
        if let Some(r) = r {
            let sheet = match &r.sheet {
                None => cx.sheet,
                Some(n) => cx.grid.sheet(n).ok_or(Error::Ref)?,
            };
            return Ok((sheet, r.area));
        }
        if a1
            && text.contains('[')
            && let Ok(crate::Expr::Table(t)) = crate::parse(&format!("={text}"))
        {
            return crate::table::locate(&t, cx);
        }
        if let Some((s, t)) = cx.grid.table(&text) {
            let r = crate::TableRef {
                table: None,
                items: 0,
                cols: None,
                file: false,
            };
            return Ok((s, t.area_of(&r, None)?));
        }
        // 定義された名前（範囲を指すものだけ）
        match cx.named(&text) {
            Some((x, c)) if c.depth <= crate::eval::MAX_DEPTH => match resolve(&x, &c) {
                Raw::R(s, a) => Ok((s, a)),
                _ => Err(Error::Ref),
            },
            _ => Err(Error::Ref),
        }
    })
}

/// `R1C1` 形式の参照（`R2C3`・`R[-1]C`・`R1C1:R5C2`・`C3`・`R2`）。
fn r1c1(text: &str, cx: &Context<'_>) -> Option<crate::Ref> {
    let (sheet, body) = match text.rfind('!') {
        // シートの名前の部分は A1 形式と同じ読み方をする
        Some(i) => (
            crate::parse::parse_ref(&format!("{}A1", &text[..=i]))?.sheet,
            &text[i + 1..],
        ),
        None => (None, text),
    };
    /// 行・列（書いてあれば）。
    type Ends = (Option<i64>, Option<i64>);
    let here = (cx.row as i64 + cx.offset, i64::from(cx.col));
    let end = |s: &str| -> Option<Ends> {
        let mut rest = s;
        let mut one = |letter: char, here: i64| -> Option<Option<i64>> {
            let Some(t) = rest.strip_prefix([letter, letter.to_ascii_lowercase()]) else {
                return Some(None);
            };
            if let Some(t) = t.strip_prefix('[') {
                let (n, t) = t.split_once(']')?;
                rest = t;
                return Some(Some(here.checked_add(n.parse::<i32>().ok()?.into())?));
            }
            let k = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
            rest = &t[k..];
            if k == 0 {
                return Some(Some(here));
            }
            Some(Some(t[..k].parse::<u32>().ok()? as i64 - 1))
        };
        let r = one('R', here.0)?;
        let c = one('C', here.1)?;
        (rest.is_empty() && (r.is_some() || c.is_some())).then_some((r, c))
    };
    let (a, b) = match body.split_once(':') {
        Some((a, b)) => (end(a)?, end(b)?),
        None => (end(body)?, end(body)?),
    };
    let rows = match (a.0, b.0) {
        (Some(x), Some(y)) => Some((x.min(y), x.max(y))),
        (None, None) => None,
        _ => return None,
    };
    let cols = match (a.1, b.1) {
        (Some(x), Some(y)) => Some((x.min(y), x.max(y))),
        (None, None) => None,
        _ => return None,
    };
    if rows.is_some_and(|r| r.0 < 0) || cols.is_some_and(|c| c.0 < 0 || c.1 > i64::from(MAX_COL)) {
        return None;
    }
    let (r0, r1) = rows.map_or((0, u64::MAX), |r| (r.0 as u64, r.1 as u64));
    let (c0, c1) = cols.map_or((0, u32::MAX), |c| (c.0 as u32, c.1 as u32));
    Some(crate::Ref {
        sheet,
        area: Area {
            r0,
            c0,
            r1,
            c1,
            abs: [true; 4],
            kind: AreaKind::Range,
        },
    })
}

/// 範囲の `r` 行目・`c` 列目からの部分（`BYROW`・`MAP` など）。
pub(super) fn part(a: &Area, r: (u64, u64), c: (u32, u32)) -> Area {
    Area {
        r0: a.r0 + r.0,
        r1: a.r0 + r.1,
        c0: a.c0 + c.0,
        c1: a.c0 + c.1,
        abs: [true; 4],
        kind: AreaKind::Range,
    }
}

/// 使っている範囲に縮めた範囲（空なら左上のセル）。
pub(super) fn used(cx: &Context<'_>, sheet: usize, a: &Area) -> Area {
    clamp(cx, sheet, a).unwrap_or(Area {
        r1: a.r0,
        c1: a.c0,
        ..*a
    })
}

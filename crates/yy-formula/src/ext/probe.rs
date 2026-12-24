//! 参照・セル・シートの様子を調べる関数（`CELL`・`INFO`・`SHEET`・`FORMULATEXT`・`TRIMRANGE` など）。

use super::{done, lift};
use crate::eval::{Context, Raw, clamp, eval, num, resolve};
use crate::func::{MAX_TEXT, missing};
use crate::parse::{Area, AreaKind, Expr};
use crate::{Align, Cell, Error, Val};

type R = Result<Val, Error>;

/// 参照の範囲（参照でなければエラー）。
fn areas(e: &Expr, cx: &Context<'_>) -> Result<Vec<(usize, Area)>, Error> {
    areas_of(resolve(e, cx))
}

fn areas_of(r: Raw) -> Result<Vec<(usize, Area)>, Error> {
    match r {
        Raw::R(s, a) => Ok(vec![(s, a)]),
        Raw::Areas(l) => Ok(l),
        Raw::Span(a, b, x) => Ok((a..=b).map(|s| (s, x)).collect()),
        Raw::V(Val::Err(e)) => Err(e),
        _ => Err(Error::Value),
    }
}

/// 参照の範囲の数。
pub(super) fn areas_count(args: &[Expr], cx: &Context<'_>) -> Val {
    done(areas(&args[0], cx).map(|l| Val::Num(l.len() as f64)))
}

pub(super) fn isref(args: &[Expr], cx: &Context<'_>) -> Val {
    // 参照の配列（`OFFSET(A1,{0;1},0)`）は参照とみなされない
    Val::Bool(!matches!(resolve(&args[0], cx), Raw::V(_) | Raw::Many(..)))
}

/// 参照のセルごとに `f` を呼ぶ（1 つのセルなら 1 つの値）。
fn cells(e: &Expr, cx: &Context<'_>, f: &dyn Fn(usize, u64, u32) -> Val) -> Val {
    let go = || -> R {
        let list = areas(e, cx)?;
        let [(s, a)] = &list[..] else {
            return Err(Error::Value);
        };
        if a.r0 == a.r1 && a.c0 == a.c1 {
            return Ok(f(*s, a.r0, a.c0));
        }
        let Some(a) = clamp(cx, *s, a) else {
            return Ok(f(*s, a.r0, a.c0));
        };
        let (rows, cols) = (a.rows(), u64::from(a.cols()));
        if rows.saturating_mul(cols) > crate::eval::MAX_ARRAY {
            return Err(Error::Calc);
        }
        let data = (a.r0..=a.r1)
            .flat_map(|r| (a.c0..=a.c1).map(move |c| (r, c)))
            .map(|(r, c)| f(*s, r, c))
            .collect();
        Ok(super::array(rows as usize, cols as usize, data))
    };
    done(go())
}

pub(super) fn isformula(args: &[Expr], cx: &Context<'_>) -> Val {
    cells(&args[0], cx, &|s, r, c| {
        Val::Bool(cx.grid.formula(s, r, c).is_some())
    })
}

pub(super) fn formulatext(args: &[Expr], cx: &Context<'_>) -> Val {
    cells(&args[0], cx, &|s, r, c| match cx.grid.formula(s, r, c) {
        Some(x) => {
            let t = crate::formula_text(&x);
            if t.encode_utf16().count() > 8192 {
                Val::Err(Error::NA)
            } else {
                Val::text(&t)
            }
        }
        None => Val::Err(Error::NA),
    })
}

/// `SHEET([参照・シートの名前])`: 何枚目のシートか。
pub(super) fn sheet(args: &[Expr], cx: &Context<'_>) -> Val {
    let number = |s: usize| {
        if s < cx.grid.sheet_count() {
            Ok(Val::Num((s + 1) as f64))
        } else {
            Err(Error::NA)
        }
    };
    if missing(args, 0) {
        return Val::Num((cx.sheet + 1) as f64);
    }
    done(match resolve(&args[0], cx) {
        Raw::R(s, _) | Raw::Span(s, ..) => number(s),
        Raw::Areas(l) => number(l.first().map_or(0, |a| a.0)),
        r => match r.val(cx) {
            Val::Err(e) => Err(e),
            Val::Text(t) => cx.grid.sheet(&t).ok_or(Error::NA).and_then(number),
            _ => Err(Error::NA),
        },
    })
}

/// `SHEETS([参照])`: シートの数。
pub(super) fn sheets(args: &[Expr], cx: &Context<'_>) -> Val {
    if missing(args, 0) {
        return Val::Num(cx.grid.sheet_count() as f64);
    }
    match resolve(&args[0], cx) {
        Raw::R(..) | Raw::Areas(_) => Val::Num(1.0),
        Raw::Span(a, b, _) => Val::Num((b - a + 1) as f64),
        Raw::V(Val::Err(e)) => Val::Err(e),
        _ => Val::Err(Error::NA),
    }
}

/// `CELL(情報の種類, [参照])`: 参照の左上のセルの情報（参照を省けば式のあるセル）。
pub(super) fn cell(args: &[Expr], cx: &Context<'_>) -> Val {
    let own = || {
        let r = (cx.row as i64 + cx.offset).max(0) as u64;
        vec![(cx.sheet, Area::cell(r, cx.col))]
    };
    let mut many = None;
    let list = if args.len() < 2 {
        own()
    } else {
        match resolve(&args[1], cx) {
            r @ Raw::Many(..) => {
                many = Some(r);
                Vec::new()
            }
            r => match areas_of(r) {
                Ok(l) => l,
                Err(e) => return Val::Err(e),
            },
        }
    };
    let one = |kind: &Val, list: &[(usize, Area)]| {
        done(match kind {
            Val::Err(e) => Err(*e),
            Val::Text(t) => about(&t.to_ascii_lowercase(), list, args.len() < 2, cx),
            _ => Err(Error::Value),
        })
    };
    let kind = eval(&args[0], cx);
    if let Some(Raw::Many(rows, cols, each)) = many {
        // 参照の配列は 1 つずつ調べる
        let at = (0..each.len()).map(|i| Val::Num(i as f64)).collect();
        let at = Val::Array(std::sync::Arc::new(crate::Array::new(rows, cols, at)));
        return lift(&[kind, at], &|v| match &v[1] {
            Val::Num(i) => match &each[*i as usize] {
                Ok(r) => one(&v[0], &[*r]),
                Err(e) => Val::Err(*e),
            },
            _ => Val::Err(Error::NA),
        });
    }
    lift(&[kind], &|v| one(&v[0], &list))
}

/// ブックのフォルダーとファイルの名前。
fn path(cx: &Context<'_>) -> Option<(String, String)> {
    let p = cx.grid.book_path()?;
    let k = p.rfind(['\\', '/']).map_or(0, |k| k + 1);
    Some((p[..k].to_owned(), p[k..].to_owned()))
}

fn about(kind: &str, list: &[(usize, Area)], own: bool, cx: &Context<'_>) -> R {
    let (s, a) = *list.first().ok_or(Error::Value)?;
    // 式のあるセルの値は、まだない
    let value = || {
        if own {
            Val::Empty
        } else {
            cx.grid.get(s, a.r0, a.c0)
        }
    };
    let look = || cx.grid.look(s, a.r0, a.c0);
    let code = || format_code(look().format.as_deref().unwrap_or("General"));
    Ok(match kind {
        "address" => {
            let mut out = String::new();
            for (i, (s, a)) in list.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if *s != cx.sheet
                    && let Some(n) = cx.grid.sheet_name(*s)
                {
                    let book = path(cx).map_or_else(|| "Book1".to_owned(), |p| p.1);
                    out.push_str(&crate::sheet_prefix(&if n.starts_with('[') {
                        n.to_string()
                    } else {
                        format!("[{book}]{n}")
                    }));
                }
                let one = Area {
                    abs: [true; 4],
                    ..Area::cell(a.r0, a.c0)
                };
                out.push_str(&one.to_string());
            }
            Val::text(&out)
        }
        "row" => Val::Num((a.r0 + 1) as f64),
        "col" => Val::Num(f64::from(a.c0 + 1)),
        "contents" => match value() {
            Val::Empty => Val::Num(0.0),
            v => v,
        },
        "type" => Val::text(match value() {
            Val::Empty => "b",
            Val::Text(_) => "l",
            _ => "v",
        }),
        "format" => Val::text(&code().text),
        "color" => Val::Num(f64::from(u8::from(code().color))),
        "parentheses" => Val::Num(f64::from(u8::from(code().parens))),
        "prefix" => Val::text(match value() {
            Val::Text(_) if cx.grid.formula(s, a.r0, a.c0).is_none() => match look().align {
                Align::Left => "'",
                Align::Center => "^",
                Align::Right => "\"",
            },
            _ => "",
        }),
        "protect" => Val::Num(1.0),
        "width" => {
            let w = look().width;
            super::array(
                1,
                2,
                vec![Val::Num(w.unwrap_or(8.0).round()), Val::Bool(w.is_none())],
            )
        }
        "filename" => match (path(cx), cx.grid.sheet_name(s)) {
            (Some((dir, file)), Some(n)) => Val::text(&format!("{dir}[{file}]{n}")),
            _ => Val::text(""),
        },
        _ => return Err(Error::Value),
    })
}

/// `CELL("format")`・`"color"`・`"parentheses"` の答え。
struct Code {
    text: String,
    color: bool,
    parens: bool,
}

/// 表示形式を区分（`;`）に分ける。区分ごとに、字のまま出す部分を除いた記号と、色。
fn sections(code: &str) -> Vec<(String, Option<String>)> {
    let mut out = vec![(String::new(), None)];
    let mut it = code.chars();
    while let Some(c) = it.next() {
        let Some(last) = out.last_mut() else { break };
        match c {
            ';' => out.push((String::new(), None)),
            '"' => {
                it.by_ref().find(|c| *c == '"');
            }
            '_' | '*' => {
                it.next();
            }
            // 日本語版では `\` は円記号でもある
            '\\' => last.0.push('¥'),
            '[' => {
                let t: String = it.by_ref().take_while(|c| *c != ']').collect();
                let t = t.to_ascii_lowercase();
                let color = matches!(
                    &*t,
                    "black" | "blue" | "cyan" | "green" | "magenta" | "red" | "white" | "yellow"
                ) || t
                    .strip_prefix("color")
                    .is_some_and(|n| n.trim().parse::<u32>().is_ok());
                if color {
                    last.1 = Some(t);
                } else if t.starts_with(['h', 'm', 's']) {
                    // 経過時間（ほかの時刻と区別する）
                    last.0.push('[');
                }
            }
            c => last.0.push(c),
        }
    }
    out
}

/// 日付・時刻の書式の番号（日付・時刻でなければ `None`、当てはまる番号がなければ `Some(None)`）。
fn date_code(t: &str) -> Option<Option<u8>> {
    let low = t.to_ascii_lowercase();
    let ampm = low.contains("am/pm") || low.contains("a/p");
    let low = low.replace("am/pm", "").replace("a/p", "");
    // 同じ字の続きを 1 つにした並び（曜日の `ddd`・`aaa` は除く）
    let mut runs: Vec<(char, usize)> = Vec::new();
    let mut before = ' ';
    for c in low.chars() {
        if matches!(c, 'y' | 'm' | 'd' | 'h' | 's' | 'g' | 'e' | '[') {
            match runs.last_mut() {
                Some(r) if r.0 == c && before == c => r.1 += 1,
                _ => runs.push((c, 1)),
            }
        }
        before = c;
    }
    let era = runs.iter().any(|r| matches!(r.0, 'g' | 'e'));
    let kinds: Vec<char> = runs
        .into_iter()
        .filter(|(c, k)| !(*c == 'd' && *k > 2) && *c != 'g')
        .map(|r| r.0)
        .collect();
    let first = kinds.first()?;
    if matches!(first, '[' | 's') {
        return Some(None);
    }
    if *first == 'h' {
        return Some(match (kinds.get(1), kinds.get(2)) {
            (Some('m'), Some('s')) => Some(if ampm { 6 } else { 8 }),
            (Some('m'), _) => Some(if ampm { 7 } else { 9 }),
            _ => None,
        });
    }
    let date: Vec<char> = kinds
        .iter()
        .copied()
        .take_while(|c| matches!(c, 'y' | 'e' | 'm' | 'd'))
        .collect();
    let has = |c: char| date.contains(&c);
    Some(match (has('y') || has('e'), has('m'), has('d')) {
        (true, true, true) => Some(if era { 4 } else { 1 }),
        (true, true, false) if !era => Some(2),
        (false, true, true) => Some(3),
        _ => None,
    })
}

fn format_code(code: &str) -> Code {
    let list = sections(code);
    let first = &list[0].0;
    let color = list.len() > 1 && list[0].1 != list[1].1;
    let parens = first.contains('(');
    let general = first.to_ascii_lowercase().contains("general");
    // 小数点・数字・指数
    let exp = first
        .find("E+")
        .or_else(|| first.find("E-"))
        .unwrap_or(first.len());
    let number = &first[..exp];
    let place = |c: char| matches!(c, '0' | '#' | '?');
    let digits = number.chars().any(place);
    let is_date = |c: char| "yYmMdDhHsSgGeE".contains(c);
    let mut text = if general {
        "G".to_owned()
    } else if first.is_empty() {
        if list.len() > 1 { "H" } else { "G" }.to_owned()
    } else if let Some(d) = date_code(first).filter(|_| {
        // 秒の小数（`ss.0`）も日付・時刻
        !digits || first.find(place) > first.find(is_date)
    }) {
        d.map_or_else(|| "G".to_owned(), |d| format!("D{d}"))
    } else if !digits || first.contains('/') {
        "G".to_owned()
    } else {
        let decimals = number
            .split_once('.')
            .map_or(0, |(_, d)| d.chars().filter(|c| place(*c)).count());
        let chars: Vec<char> = number.chars().collect();
        let comma = chars.iter().enumerate().any(|(i, c)| {
            *c == ','
                && chars[..i].iter().any(|c| place(*c))
                && chars[i..].iter().any(|c| place(*c))
        });
        let kind = if exp < first.len() {
            "S"
        } else if first.contains('%') {
            "P"
        } else if first.contains('¥') {
            "C"
        } else if comma {
            ","
        } else {
            "F"
        };
        format!("{kind}{decimals}")
    };
    if color {
        text.push('-');
    }
    if parens {
        text.push_str("()");
    }
    Code {
        text,
        color,
        parens,
    }
}

/// `INFO(種類)`: 動いている環境の情報。
pub(super) fn info(v: &[Val], cx: &Context<'_>) -> R {
    let Val::Text(t) = &v[0] else {
        return Err(Error::Value);
    };
    Ok(match &*t.to_ascii_lowercase() {
        "numfile" => Val::Num(cx.grid.sheet_count() as f64),
        "origin" => Val::text("$A:$A$1"),
        "osversion" => Val::text("Windows (64-bit) NT 10.00"),
        "recalc" => Val::text("自動"),
        "release" => Val::text("16.0"),
        "system" => Val::text("pcdos"),
        "directory" => match path(cx) {
            Some((dir, _)) => Val::text(&dir),
            None => return Err(Error::NA),
        },
        // 今の Excel にもない
        "memavail" | "memused" | "totmem" => return Err(Error::NA),
        _ => return Err(Error::Value),
    })
}

/// 範囲の端の空のセルを除く（`rows`・`cols`: 1 は始め、2 は終わり、3 は両方）。すべて空なら `#REF!`。
pub(crate) fn trimmed(r: Raw, rows: u8, cols: u8, cx: &Context<'_>) -> Raw {
    let (s, a) = match r {
        Raw::R(s, a) => (s, a),
        Raw::V(v) => return Raw::V(v),
        _ => return Raw::err(Error::Value),
    };
    if rows == 0 && cols == 0 {
        return Raw::R(s, a);
    }
    let Some(used) = clamp(cx, s, &a) else {
        return Raw::err(Error::Ref);
    };
    let (mut r0, mut r1, mut c0, mut c1) = (u64::MAX, 0, u32::MAX, 0);
    for c in used.c0..=used.c1 {
        let mut any = false;
        cx.grid.scan(s, c, used.r0..used.r1 + 1, &mut |r, v| {
            if !matches!(v, Cell::Empty) {
                any = true;
                r0 = r0.min(r);
                r1 = r1.max(r);
            }
        });
        if any {
            c0 = c0.min(c);
            c1 = c1.max(c);
        }
    }
    if c0 == u32::MAX {
        return Raw::err(Error::Ref);
    }
    Raw::R(
        s,
        Area {
            r0: if rows & 1 != 0 { r0 } else { a.r0 },
            r1: if rows & 2 != 0 { r1 } else { a.r1 },
            c0: if cols & 1 != 0 { c0 } else { a.c0 },
            c1: if cols & 2 != 0 { c1 } else { a.c1 },
            abs: [true; 4],
            kind: AreaKind::Range,
        },
    )
}

/// `TRIMRANGE(範囲, [行], [列])`。
pub(super) fn trimrange(args: &[Expr], cx: &Context<'_>) -> Raw {
    let how = |i: usize| -> Result<u8, Error> {
        if missing(args, i) {
            return Ok(3);
        }
        let x = num(&eval(&args[i], cx), cx.sys)?.trunc();
        if (0.0..=3.0).contains(&x) {
            Ok(x as u8)
        } else {
            Err(Error::Value)
        }
    };
    if missing(args, 0) {
        return Raw::err(Error::Value);
    }
    match (how(1), how(2)) {
        (Ok(r), Ok(c)) => trimmed(resolve(&args[0], cx), r, c, cx),
        (Err(e), _) | (_, Err(e)) => Raw::err(e),
    }
}

/// `PHONETIC(参照)`: ふりがな（`.xlsx` から読んだもの）。ふりがなのない字は、ひらがなをカタカナにして返す。
pub(super) fn phonetic(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let mut out = String::new();
        for (s, a) in areas(&args[0], cx)? {
            let Some(a) = clamp(cx, s, &a) else { continue };
            for r in a.r0..=a.r1 {
                for c in a.c0..=a.c1 {
                    if let Val::Text(t) = cx.grid.get(s, r, c)
                        && cx.grid.formula(s, r, c).is_none()
                    {
                        out.push_str(&cx.grid.phonetic(s, r, c, &t).unwrap_or_else(|| {
                            // ふりがなのない字はそのまま（ひらがなはカタカナ）
                            crate::kana(&t, crate::Kana::Katakana)
                        }));
                    }
                }
                if out.len() > 4 * MAX_TEXT {
                    return Err(Error::Value);
                }
            }
        }
        super::text::checked(out)
    };
    done(go())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 実際の Excel の `CELL("format")`・`"color"`・`"parentheses"` の答え。
    #[test]
    fn format_codes_match_excel() {
        for line in include_str!("../tests/formats.tsv").lines() {
            let (f, want) = line.split_once('\t').unwrap();
            let c = format_code(f);
            let got = format!("{}/{}/{}", c.text, u8::from(c.color), u8::from(c.parens));
            assert_eq!(got, want, "{f}");
        }
    }
}

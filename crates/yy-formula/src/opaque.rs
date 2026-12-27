//! 解釈できない式の文字列（`Expr::Opaque`）の中の、ふつうの参照だけを付け替える。
//!
//! 構造化参照（`表[列]`）・外部参照（`[1]Sheet1!A1`）などを含む式は計算できないが、行・列の挿入や共有式の
//! 展開で参照がずれると、書き戻したときに別のセルを指してしまう。文字列の中の参照だけを直す。

use crate::assist::{RefSpan, area_text, refs_in, sheet_prefix};
use crate::parse::Area;

/// 参照を `f`（シート名・範囲 → 新しい範囲。`None` なら `#REF!`）で置き換える。`external` なら外部参照も。
pub(crate) fn map_refs(
    text: &str,
    external: bool,
    f: &dyn Fn(Option<&str>, &Area) -> Option<Area>,
) -> String {
    // 位置を数式（`=` から）に合わせる
    let src = format!("={text}");
    let chars: Vec<char> = src.chars().collect();
    let mut depth = 0usize;
    // `[` `]` の中か（文字列・引用符の中は `refs_in` が除く）
    let inside: Vec<bool> = chars
        .iter()
        .map(|c| {
            match c {
                '[' => depth += 1,
                ']' => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth > 0
        })
        .collect();
    let mut out = String::with_capacity(src.len());
    let mut at = 1;
    for RefSpan {
        start,
        end,
        sheet,
        area,
    } in refs_in(&src)
    {
        // `[1]Sheet1!A1` は `[` から始まる
        let link = sheet.as_deref().is_some_and(|s| s.starts_with('['));
        if start < at || (inside[start] && !(link && chars[start] == '[')) {
            continue;
        }
        // `[1]Sheet1!A1`・`'[1]Sheet 1'!A1`（シートの名前を読めなければ、参照の直前が `!` になる）
        let ext = matches!(chars[start - 1], ']' | '!')
            || sheet.as_deref().is_some_and(|s| s.contains('['));
        if ext && !external {
            continue;
        }
        out.extend(&chars[at..start]);
        match f(sheet.as_deref(), &area) {
            Some(a) if a == area => out.extend(&chars[start..end]),
            Some(a) => {
                if let Some(s) = &sheet {
                    out.push_str(&sheet_prefix(s));
                }
                out.push_str(&area_text(&a));
            }
            None => out.push_str("#REF!"),
        }
        at = end;
    }
    out.extend(&chars[at..]);
    out
}

/// 参照のシートの名前を付け替える（`None` なら `#REF!`）。ほかのブックの参照はそのまま。
pub(crate) fn map_sheets(text: &str, f: &dyn Fn(&str) -> Option<std::sync::Arc<str>>) -> String {
    let src = format!("={text}");
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut at = 1;
    for r in refs_in(&src) {
        let Some(s) = r.sheet.as_deref().filter(|s| !s.contains('[')) else {
            continue;
        };
        if r.start < at || chars[r.start - 1] == ']' {
            continue;
        }
        out.extend(&chars[at..r.start]);
        match f(s) {
            Some(n) if *n == *s => out.extend(&chars[r.start..r.end]),
            Some(n) => {
                out.push_str(&sheet_prefix(&n));
                out.push_str(&area_text(&r.area));
            }
            None => out.push_str("#REF!"),
        }
        at = r.end;
    }
    out.extend(&chars[at..]);
    out
}

/// 相対参照を `dr` 行・`dc` 列ずらす。
pub(crate) fn shift(text: &str, dr: i64, dc: i64) -> String {
    map_refs(text, true, &|_, a| crate::offset_area2(a, dr, dc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_plain_references_only() {
        assert_eq!(
            shift("SUM(表1[A1])+A1+$B$2+[1]Sheet1!C3&\"A1\"", 2, 1),
            "SUM(表1[A1])+B3+$B$2+[1]Sheet1!D5&\"A1\""
        );
        assert_eq!(shift("A1#", 1, 0), "A2#");
        assert_eq!(
            map_sheets("x(売上!A1,表1[売上],[1]売上!B2,Sheet2!C3)", &|s| (s
                == "売上")
                .then(|| "売 上".into())),
            "x('売 上'!A1,表1[売上],[1]売上!B2,#REF!)"
        );
        // ほかのブックの参照は、行の挿入では動かさない
        let up = |s: &str| map_refs(s, false, &|_, a| crate::offset_area2(a, 1, 0));
        for t in ["[1]他!$C$2:$C$4", "[1]Sheet1!A1", "'[1]Sheet 1'!A1"] {
            assert_eq!(up(t), t);
        }
        assert_eq!(shift("A1", -1, 0), "#REF!");
        assert_eq!(shift("'a b'!A1 B2:C3", 1, 0), "'a b'!A2 B3:C4");
    }
}

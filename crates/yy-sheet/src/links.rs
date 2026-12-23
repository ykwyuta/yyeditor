//! ほかのブックへのリンク（`[Book2.xlsx]Sheet1!A1`）。
//!
//! ほかのファイルは開かない。`.xlsx` に保存されていた、前に参照したときの値だけを使う。

use std::collections::BTreeMap;
use std::sync::Arc;

use yy_formula::{Expr, eq_text};

use crate::Value;
use crate::formula::{Formula, Name};

/// ほかのブック。
#[derive(Clone, Debug, Default)]
pub struct Link {
    /// 式の `[…]` の中の名前（ファイルの名前。ほかのリンクと重ならない）
    pub name: Arc<str>,
    /// ファイルの場所（`.xlsx` にあったまま）
    pub target: Arc<str>,
    pub sheets: Vec<LinkSheet>,
    /// 定義された名前（`[Book2.xlsx]!名前` の形）
    pub names: Vec<Name>,
}

/// ほかのブックのシート（保存されていた値）。
#[derive(Clone, Debug, Default)]
pub struct LinkSheet {
    pub name: Arc<str>,
    /// （列, 行）→ 値
    pub cells: BTreeMap<(u32, u64), Value>,
    /// 使っている範囲（行数・列数）
    pub used: (u64, u32),
}

impl LinkSheet {
    pub fn put(&mut self, row: u64, col: u32, v: Value) {
        self.used = (self.used.0.max(row + 1), self.used.1.max(col + 1));
        self.cells.insert((col, row), v);
    }
}

/// `[Book2.xlsx]Sheet1` のシート（リンクのシートを順に数えた番号）。
pub(crate) fn find_sheet(links: &[Link], name: &str) -> Option<usize> {
    let (book, sheet) = name.strip_prefix('[')?.split_once(']')?;
    let mut n = 0;
    for l in links {
        if eq_text(&l.name, book) {
            return l
                .sheets
                .iter()
                .position(|s| eq_text(&s.name, sheet))
                .map(|i| n + i);
        }
        n += l.sheets.len();
    }
    None
}

/// リンクのシートを順に数えた番号のシート。
pub(crate) fn sheet(links: &[Link], i: usize) -> Option<&LinkSheet> {
    links.iter().flat_map(|l| &l.sheets).nth(i)
}

/// `[Book2.xlsx]!名前`。
pub(crate) fn find_name<'a>(links: &'a [Link], name: &str) -> Option<&'a Name> {
    links
        .iter()
        .flat_map(|l| &l.names)
        .find(|n| eq_text(&n.name, name))
}

/// 場所からリンクの名前を決める（`[`・`]`・`'` は使えない。ほかのリンクと重ならないようにする）。
pub(crate) fn name_of(target: &str, links: &[Link]) -> Arc<str> {
    let t = target.split('?').next().unwrap_or(target);
    let file = t.rsplit(['/', '\\']).next().unwrap_or(t);
    let base: String = percent(file)
        .chars()
        .map(|c| {
            if matches!(c, '[' | ']' | '\'' | '!') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let base = if base.is_empty() || base.chars().all(|c| c.is_ascii_digit()) {
        format!("Book{base}.xlsx")
    } else {
        base
    };
    let used = |n: &str| links.iter().any(|l| eq_text(&l.name, n));
    let mut name = base.clone();
    let mut k = 2;
    while used(&name) {
        name = match base.rsplit_once('.') {
            Some((a, b)) => format!("{a} ({k}).{b}"),
            None => format!("{base} ({k})"),
        };
        k += 1;
    }
    name.into()
}

/// `%20` などを戻す。
fn percent(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |c: Option<&u8>| c.and_then(|c| char::from(*c).to_digit(16));
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], hex(b.get(i + 1)), hex(b.get(i + 2))) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

/// 式の `[…]` の中を付け替える（`map` が `None` ならそのまま。`Some(None)` ならブックの中の名前）。
/// `own` はこのブックのシートの名前か（`[a]b` のようなシートの名前を取り違えない）。
pub(crate) fn rename_books(
    e: &Expr,
    own: &dyn Fn(&str) -> bool,
    map: &dyn Fn(&str) -> Option<Option<Arc<str>>>,
) -> Expr {
    let split = |n: &str| -> Option<(Option<Arc<str>>, usize)> {
        let k = n.strip_prefix('[')?.find(']')?;
        Some((map(&n[1..k + 1])?, k + 2))
    };
    let e = yy_formula::rename_sheets(e, &|n| {
        Some(match split(n).filter(|_| !own(n)) {
            Some((Some(b), k)) => format!("[{b}]{}", &n[k..]).into(),
            Some((None, k)) => n[k..].into(),
            None => n.into(),
        })
    });
    yy_formula::map_tables(&e, &|e| {
        let Expr::Name(n) = e else { return None };
        // `LAMBDA(x,[y],…)` の `[y]` はブックではない
        if !n.contains("]!") {
            return None;
        }
        Some(Expr::Name(match split(n)? {
            (Some(b), k) => format!("[{b}]{}", &n[k..]).into(),
            (None, k) => n[k..].trim_start_matches('!').into(),
        }))
    })
}

/// 定義された名前（`refers` は `=Sheet1!$A$1`）を、リンクの名前を付けた形にする。
pub(crate) fn link_name(book: &str, name: &str, refers: &str) -> Name {
    let e = yy_formula::parse_file(refers.trim_start_matches('='));
    let e = yy_formula::rename_sheets(&e, &|n| {
        Some(if n.starts_with('[') {
            n.into()
        } else {
            format!("[{book}]{n}").into()
        })
    });
    Name {
        name: format!("[{book}]!{name}").into(),
        formula: Formula::from_expr(e),
        hidden: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_links_after_their_files() {
        let one = Link {
            name: "a b.xlsx".into(),
            ..Link::default()
        };
        let l = [one];
        for (t, want) in [
            ("file:///C:\\x\\集計%20[1].xlsx", "集計 _1_.xlsx"),
            ("../a%20b.xlsx", "a b (2).xlsx"),
            ("https://example.com/d/B.xlsx?web=1", "B.xlsx"),
            ("%zz%", "%zz%"),
            ("", "Book.xlsx"),
        ] {
            assert_eq!(&*name_of(t, &l), want, "{t}");
        }
    }
}

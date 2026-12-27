//! ほかのブックへのリンク（`[Book2.xlsx]Sheet1!A1`）。
//!
//! ほかのファイルは自分からは開かない。`.xlsx` に保存されていた、前に参照したときの値だけを使う。利用者が
//! 更新を選んだときだけ、開いたブックから値を取り直す（[`Workbook::link_refresh`]）。

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use yy_formula::{Expr, eq_text};

use crate::formula::{Formula, Name, Spot, each_formula};
use crate::xlsx::MAX_LINK_CELLS;
use crate::xlsx::xml::Elem;
use crate::{Context, Value, Workbook};

/// ほかのブック。
#[derive(Clone, Debug, Default)]
pub struct Link {
    /// 式の `[…]` の中の名前（ファイルの名前。ほかのリンクと重ならない）
    pub name: Arc<str>,
    /// ファイルの場所（`.xlsx` にあったまま）
    pub target: Arc<str>,
    /// ほかのアプリの値（DDE・OLE）へのリンクの、もとの XML。つながず、前の値だけを使う
    pub raw: Option<Arc<str>>,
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

/// リンクの項目（新しい書き方と古い書き方が並ぶときは、値のある古いほう）。
fn app_items<'a>(e: &'a Elem, out: &mut Vec<&'a Elem>) {
    for k in &e.kids {
        match &*k.name {
            "ddeItem" | "oleItem" => out.push(k),
            "Choice" => {}
            _ => app_items(k, out),
        }
    }
}

/// ほかのアプリへのリンク（DDE・OLE）を読む。項目を、前の値を持つ名前にする。
pub(crate) fn of_app(e: &Elem, raw: &str, target: &str, links: &[Link], left: &mut usize) -> Link {
    let topic = match &*e.name {
        "ddeLink" => format!("{}|{}", e.str("ddeService"), e.str("ddeTopic")),
        _ => format!("{}|{}", e.str("progId"), percent(target)),
    };
    // 区切りも `_` になるので、場所の全体が名前になる
    let name = name_of(&topic.replace(['/', '\\', '?'], "_"), links);
    let mut out = Link {
        target: target.into(),
        raw: Some(raw.into()),
        ..Link::default()
    };
    let mut items = Vec::new();
    app_items(e, &mut items);
    for i in items.into_iter().take(65_536) {
        let values = i.kid("values");
        let num = |n: &str| {
            values
                .and_then(|v| v.tag().num::<usize>(n))
                .unwrap_or(1)
                .max(1)
        };
        let mut list: Vec<Expr> = Vec::new();
        for v in values.into_iter().flat_map(|v| v.all("value")) {
            if *left == 0 {
                break;
            }
            *left -= 1;
            let text = v.kid("val").map_or("", |t| &*t.text);
            list.push(match &*v.str("t") {
                "str" => Expr::Text(text.into()),
                "b" => Expr::Bool(matches!(text.trim(), "1" | "true")),
                "e" => Expr::Err(
                    yy_formula::Error::parse(text.trim()).unwrap_or(yy_formula::Error::Ref),
                ),
                "nil" => Expr::Text("".into()),
                _ => Expr::Num(
                    text.trim()
                        .parse()
                        .ok()
                        .filter(|n: &f64| n.is_finite())
                        .unwrap_or(0.0),
                ),
            });
        }
        let (rows, cols) = (num("rows"), num("cols"));
        let e = if rows.checked_mul(cols) != Some(list.len()) || list.is_empty() {
            Expr::Err(yy_formula::Error::Ref)
        } else if list.len() == 1 {
            list.remove(0)
        } else {
            Expr::Array(list.chunks(cols).map(<[Expr]>::to_vec).collect())
        };
        out.names.push(Name {
            name: format!("[{name}]!{}", i.str("name")).into(),
            formula: Formula::from_expr(e),
            hidden: false,
        });
    }
    out.name = name;
    out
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

/// リンクの場所をファイルのパスにする（Web の場所・装置の名前なら `None`）。
pub fn path_of(target: &str, base: Option<&Path>) -> Option<PathBuf> {
    let t = percent(target);
    let has = |p: &str| t.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p));
    let t = if has("file:///") {
        &t[8..]
    } else if has("file:") {
        &t[5..]
    } else if t.split(['/', '\\']).next()?.len() > 2 && t.contains("://") {
        return None;
    } else {
        &t[..]
    };
    let t = t.replace('/', "\\");
    if t.is_empty() || t.starts_with("\\\\.\\") || t.starts_with("\\\\?\\") {
        return None;
    }
    let drive = t.as_bytes().get(1) == Some(&b':');
    if drive || t.starts_with("\\\\") {
        return Some(t.into());
    }
    Some(base?.parent()?.join(t))
}

/// パスをリンクの場所の書き方にする。
fn target_of(p: &Path) -> String {
    let mut o = String::from("file:///");
    for c in p.to_string_lossy().chars() {
        match c {
            ' ' | '%' | '#' | '?' => o.push_str(&format!("%{:02X}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

/// 値を取り直した結果。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Refreshed {
    /// 読んだセルの数
    pub cells: usize,
    /// もとのブックになかったシート（値は前のまま）
    pub missing: Vec<String>,
}

/// リンクの中の、参照されている範囲（シートの番号・範囲）。
type Areas = BTreeSet<(usize, u64, u32, u64, u32)>;

impl Workbook {
    /// リンク `k` を使う式のある所の数（セルの式・それ以外）。
    pub fn link_uses(&self, k: usize) -> (usize, usize) {
        let tag = format!("[{}]", self.links[k].name).to_lowercase();
        let uses = |f: &Formula| f.text.to_lowercase().contains(&tag);
        let mut cells = 0;
        for s in &self.sheets {
            cells += s.formulas.cells.values().filter(|f| uses(f)).count();
            let shared = s.formulas.shared.iter().filter(|f| uses(&f.formula));
            cells += shared.map(|f| f.rows() as usize).sum::<usize>();
        }
        let n = Mutex::new(0);
        each_formula(&mut self.clone(), &|_, _, f| {
            if uses(f) {
                *n.lock().unwrap_or_else(|e| e.into_inner()) += 1;
            }
        });
        let mut all = n.into_inner().unwrap_or_else(|e| e.into_inner());
        for s in &self.sheets {
            all -= s.formulas.cells.values().filter(|f| uses(f)).count();
            all -= s
                .formulas
                .shared
                .iter()
                .filter(|f| uses(&f.formula))
                .count();
        }
        (cells, all)
    }

    /// リンク `k` の参照されている範囲を集める。
    fn link_areas(&self, k: usize) -> Areas {
        let link = &self.links[k];
        let out = Mutex::new(Areas::new());
        let look = |spot: Spot, e: &Expr| {
            yy_formula::map_refs(e, &|r| {
                let (book, name) = r.sheet.as_deref()?.strip_prefix('[')?.split_once(']')?;
                if !eq_text(book, &link.name) {
                    return None;
                }
                let at = |n: &str| link.sheets.iter().position(|s| eq_text(&s.name, n));
                let (a, b) = match (at(name), name.split_once(':')) {
                    (Some(i), _) => (i, i),
                    (None, Some((a, b))) => (at(a)?, at(b)?),
                    _ => return None,
                };
                let mut x = r.area;
                // 行ごと・セルごとの式は、使う範囲が広がる
                if spot != Spot::One && !(x.abs[0] && x.abs[2]) {
                    x.r1 = u64::MAX;
                }
                if spot == Spot::Area && !(x.abs[1] && x.abs[3]) {
                    x.c1 = u32::MAX;
                }
                let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
                for i in a.min(b)..=a.max(b) {
                    out.insert((i, x.r0, x.c0, x.r1, x.c1));
                }
                None
            });
        };
        each_formula(&mut self.clone(), &|_, spot, f| look(spot, &f.expr));
        for n in &link.names {
            look(Spot::One, &n.formula.expr);
        }
        out.into_inner().unwrap_or_else(|e| e.into_inner())
    }

    /// リンク `k` の値を、開いたブック `from` から取り直す。
    pub fn link_refresh(
        &mut self,
        ctx: &Context,
        k: usize,
        from: &Workbook,
    ) -> io::Result<Refreshed> {
        let mut link = self.links[k].clone();
        let mut done = Refreshed::default();
        // 名前は、もとのブックの今の定義にする
        for n in &mut link.names {
            let own = n.name.rsplit("]!").next().unwrap_or_default().to_owned();
            if let Some(x) = from.names.iter().find(|x| eq_text(&x.name, &own)) {
                *n = link_name(&link.name, &own, &yy_formula::formula_text(&x.formula.expr));
            }
        }
        for s in &from.sheets {
            if !link.sheets.iter().any(|x| eq_text(&x.name, &s.name)) {
                link.sheets.push(LinkSheet {
                    name: s.name.clone(),
                    ..LinkSheet::default()
                });
            }
        }
        Arc::make_mut(&mut self.links)[k] = link.clone();
        let areas = self.link_areas(k);
        let others = self.links.iter().enumerate().filter(|(i, _)| *i != k);
        let used: usize = others
            .flat_map(|(_, l)| &l.sheets)
            .map(|s| s.cells.len())
            .sum();
        let mut left = MAX_LINK_CELLS.saturating_sub(used);
        for (i, s) in link.sheets.iter_mut().enumerate() {
            let Some(src) = from.sheets.iter().find(|x| eq_text(&x.name, &s.name)) else {
                if areas.iter().any(|a| a.0 == i) || !s.cells.is_empty() {
                    done.missing.push(s.name.to_string());
                }
                continue;
            };
            let old = std::mem::take(&mut s.cells);
            s.used = (0, 0);
            let (rows, cols) = src.source_extent();
            let mut read = |s: &mut LinkSheet, r: u64, c: u32| -> io::Result<()> {
                if s.cells.contains_key(&(c, r)) {
                    return Ok(());
                }
                let v = src.get_source(ctx, r, c)?;
                if v == Value::Empty {
                    return Ok(());
                }
                if left == 0 {
                    return Err(io::Error::other(
                        "ほかのブックの、使っているセルが多すぎます（200 万個まで）",
                    ));
                }
                left -= 1;
                done.cells += 1;
                s.put(r, c, v);
                Ok(())
            };
            for &(_, r0, c0, r1, c1) in areas.iter().filter(|a| a.0 == i) {
                for c in c0..cols.min(c1.saturating_add(1)) {
                    for r in r0..rows.min(r1.saturating_add(1)) {
                        read(s, r, c)?;
                    }
                }
            }
            // `OFFSET` などで使うセルは式から分からないので、前に読んだ所も読む
            for (c, r) in old.into_keys() {
                if r < rows && c < cols {
                    read(s, r, c)?;
                }
            }
        }
        Arc::make_mut(&mut self.links)[k] = link;
        // リンクの値の変わり目は記録していないので、すべて計算し直す
        self.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
        Ok(done)
    }

    /// リンク `k` のもとのファイルを変える（式の `[…]` の中も）。
    pub fn link_move(&mut self, k: usize, path: &Path) {
        let old = self.links[k].name.clone();
        let target = target_of(path);
        let mut rest = self.links.to_vec();
        let mut link = rest.remove(k);
        link.name = name_of(&target, &rest);
        link.target = target.into();
        let new = link.name.clone();
        let own: Vec<Arc<str>> = self.sheets.iter().map(|s| s.name.clone()).collect();
        let own = |n: &str| own.iter().any(|s| eq_text(s, n));
        let to = |b: &str| eq_text(b, &old).then(|| Some(new.clone()));
        for n in &mut link.names {
            let name = n.name.rsplit("]!").next().unwrap_or_default();
            n.name = format!("[{new}]!{name}").into();
            n.formula.map(|e| rename_books(e, &|_| false, &to));
        }
        Arc::make_mut(&mut self.links)[k] = link;
        each_formula(self, &|_, _, f| f.map(|e| rename_books(e, &own, &to)));
        self.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
    }

    /// リンク `k` を外す（使っているセルは、今の値にする）。セルのほかでも使っていれば、リンクは残して
    /// `false` を返す。
    pub fn link_break(&mut self, ctx: &Context, k: usize) -> io::Result<bool> {
        let tag = format!("[{}]", self.links[k].name).to_lowercase();
        let uses = |f: &Formula| f.text.to_lowercase().contains(&tag);
        let old = self.clone();
        for (s, was) in self.sheets.iter_mut().zip(&old.sheets) {
            let mut at: Vec<(u64, u32)> = Vec::new();
            for (&(r, c), f) in was.formulas.cells.iter() {
                if uses(f) {
                    let (h, w) = was.formulas.spills.get(&(r, c)).copied().unwrap_or((1, 1));
                    at.extend((0..h).flat_map(|y| (0..w).map(move |x| (r + y, c + x))));
                }
            }
            for f in was.formulas.shared.iter().filter(|f| uses(&f.formula)) {
                at.extend((f.r0..=f.r1).map(|r| (r, f.col)));
            }
            // 共有式は、後ろの行から外すと 1 つのままになる
            for (r, c) in at.into_iter().rev() {
                let v = was.get_source(ctx, r, c)?;
                s.set_source(ctx, r, c, v)?;
            }
        }
        if self.link_uses(k).1 > 0 {
            return Ok(false);
        }
        Arc::make_mut(&mut self.links).remove(k);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn finds_the_file_of_a_link() {
        let base = Path::new(r"C:\本\a.xlsx");
        for (t, want) in [
            ("file:///D:\\x\\a%20b.xlsx", Some(r"D:\x\a b.xlsx")),
            ("file:///D:/x/b.xlsx", Some(r"D:\x\b.xlsx")),
            ("c.xlsx", Some(r"C:\本\c.xlsx")),
            ("sub/c.xlsx", Some(r"C:\本\sub\c.xlsx")),
            ("file:///\\\\srv\\s\\d.xlsx", Some(r"\\srv\s\d.xlsx")),
            ("https://example.com/d.xlsx", None),
            (r"\\.\COM1", None),
            ("", None),
        ] {
            let got = path_of(t, Some(base));
            assert_eq!(got.as_deref(), want.map(Path::new), "{t}");
        }
        assert_eq!(path_of("c.xlsx", None), None);
        let p = Path::new(r"D:\x y\100%.xlsx");
        assert_eq!(path_of(&target_of(p), None).as_deref(), Some(p));
    }

    fn other(ctx: &Context, n: f64) -> Workbook {
        let mut b = Workbook::default();
        b.sheets.clear();
        let mut s = crate::Sheet::new("Sheet1");
        for r in 0..5u64 {
            s.set_source(ctx, r, 0, Value::Number(n * (r + 1) as f64))
                .unwrap();
        }
        s.set_source(ctx, 9, 3, Value::text("遠い")).unwrap();
        b.sheets.push(s);
        b.names = Arc::new(vec![Name {
            name: "合計欄".into(),
            formula: Formula::parse("=Sheet1!$A$5").unwrap(),
            hidden: false,
        }]);
        b
    }

    #[test]
    fn updates_moves_and_breaks_links() {
        let ctx = Context::new(1 << 26, std::env::temp_dir());
        let mut b = Workbook::default();
        b.sheets.clear();
        b.sheets.push(crate::Sheet::new("表"));
        let mut one = LinkSheet {
            name: "Sheet1".into(),
            ..LinkSheet::default()
        };
        one.put(0, 0, Value::Number(1.0));
        let gone = LinkSheet {
            name: "ない".into(),
            ..one.clone()
        };
        b.links = Arc::new(vec![Link {
            raw: None,
            name: "B.xlsx".into(),
            target: "B.xlsx".into(),
            sheets: vec![one, gone],
            names: vec![link_name("B.xlsx", "合計欄", "=Sheet1!$A$1")],
        }]);
        let list = [
            "=SUM([B.xlsx]Sheet1!$A$1:$A$3)",
            "=[B.xlsx]!合計欄",
            "=[B.xlsx]ない!A1",
            "=1+1",
        ];
        for (r, f) in list.iter().enumerate() {
            b.sheets[0].set_formula(&ctx, r as u64, 0, f).unwrap();
        }
        let get = |b: &Workbook, r: u64| b.sheets[0].get_source(&ctx, r, 0).unwrap();
        let n = Value::Number;
        crate::formula::recalc(&mut b, &ctx);
        assert_eq!((get(&b, 0), get(&b, 1)), (n(1.0), n(1.0)));

        let r = b.link_refresh(&ctx, 0, &other(&ctx, 10.0)).unwrap();
        assert_eq!(r.missing, ["ない"]);
        assert_eq!(r.cells, 4);
        crate::formula::recalc(&mut b, &ctx);
        assert_eq!((get(&b, 0), get(&b, 1)), (n(60.0), n(50.0)));
        assert_eq!(get(&b, 2), n(1.0));
        assert_eq!(b.link_uses(0), (3, 0));

        b.link_move(0, Path::new(r"D:\新 し い\C.xlsx"));
        crate::formula::recalc(&mut b, &ctx);
        assert_eq!((get(&b, 0), get(&b, 1)), (n(60.0), n(50.0)));
        assert_eq!(&*b.links[0].name, "C.xlsx");
        assert!(
            b.sheets[0].formulas.cells[&(0, 0)]
                .text
                .contains("[C.xlsx]Sheet1")
        );

        assert!(b.link_break(&ctx, 0).unwrap());
        crate::formula::recalc(&mut b, &ctx);
        assert!(b.links.is_empty());
        assert_eq!(
            (get(&b, 0), get(&b, 1), get(&b, 3)),
            (n(60.0), n(50.0), n(2.0))
        );
        assert_eq!(b.sheets[0].formulas.cells.len(), 1);
    }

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

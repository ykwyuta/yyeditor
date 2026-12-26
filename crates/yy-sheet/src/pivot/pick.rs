//! セルの位置から、ピボットテーブルのどこか（列・項目・集計）を調べる。絞り込みの条件と、もとのデータの行。

use std::io;
use std::sync::Arc;

use super::calc::kept;
use super::table::{Axis, Kind, SKIP, Table, VALUES, paths};
use super::{Key, Pivot};
use crate::value::Value;
use crate::xlsx::xml::Elem;
use crate::{Context, Sheet, Workbook};

/// ピボットテーブルの中のセル。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spot {
    /// 出している列と、その項目
    pub field: Option<usize>,
    pub item: Option<u32>,
    /// 集計の番号
    pub value: Option<usize>,
    /// 値のセルか（ラベル・見出しでなく）
    pub body: bool,
    /// 行・列の項目
    pub path: Vec<(usize, u32)>,
    /// 中を開く・閉じることができる
    pub opens: bool,
    /// 項目を初めに出したセルか（開閉のしるしを付ける）
    pub first: bool,
}

/// 見出しのボタン（位置と、選べる列）。
pub type Button = ((u64, u32), Vec<usize>);

/// 絞り込みの条件。
#[derive(Clone, Debug, PartialEq)]
pub enum Test {
    /// 項目の文字（種類は [`CAPTIONS`] の番号）
    Caption(usize, String, String),
    /// 集計の値（種類は [`MEASURES`] の番号、集計の番号）
    Value(usize, usize, f64, f64),
    /// 上位・下位（下位か、`count`・`percent`・`sum` の番号、数、集計の番号）
    Top(bool, usize, f64, usize),
    /// 日付（種類は [`DATES`] の番号）
    Date(usize, f64, f64),
    /// 画面からは変えられない条件
    Other,
}

pub const CAPTIONS: [(&str, &str); 14] = [
    ("captionEqual", "次の値に等しい"),
    ("captionNotEqual", "次の値に等しくない"),
    ("captionBeginsWith", "次の文字で始まる"),
    ("captionNotBeginsWith", "次の文字で始まらない"),
    ("captionEndsWith", "次の文字で終わる"),
    ("captionNotEndsWith", "次の文字で終わらない"),
    ("captionContains", "次の文字を含む"),
    ("captionNotContains", "次の文字を含まない"),
    ("captionGreaterThan", "次の値より大きい"),
    ("captionGreaterThanOrEqual", "次の値以上"),
    ("captionLessThan", "次の値より小さい"),
    ("captionLessThanOrEqual", "次の値以下"),
    ("captionBetween", "次の値の間"),
    ("captionNotBetween", "次の値の間以外"),
];

pub const MEASURES: [(&str, &str); 8] = [
    ("valueEqual", "次の値に等しい"),
    ("valueNotEqual", "次の値に等しくない"),
    ("valueGreaterThan", "次の値より大きい"),
    ("valueGreaterThanOrEqual", "次の値以上"),
    ("valueLessThan", "次の値より小さい"),
    ("valueLessThanOrEqual", "次の値以下"),
    ("valueBetween", "次の値の間"),
    ("valueNotBetween", "次の値の間以外"),
];

pub const DATES: [(&str, &str); 4] = [
    ("dateEqual", "次の日"),
    ("dateOlderThan", "次の日より前"),
    ("dateNewerThan", "次の日より後"),
    ("dateBetween", "次の日の間"),
];

pub const TOPS: [(&str, &str); 3] = [
    ("count", "項目"),
    ("percent", "パーセント"),
    ("sum", "値の合計"),
];

fn custom(and: bool, tests: &[(&str, String)]) -> Elem {
    let mut c = Elem::named("customFilters");
    if and {
        c.set("and", "1");
    }
    for (op, v) in tests {
        let mut t = Elem::named("customFilter");
        if !op.is_empty() {
            t.set("operator", op);
        }
        t.set("val", v);
        c.kids.push(t);
    }
    c
}

/// 数の条件（`Equal` などの種類の終わりから）。
fn numbers(kind: &str, a: f64, b: f64) -> Elem {
    let (x, y) = (a.to_string(), b.to_string());
    let one = |op| custom(false, &[(op, x.clone())]);
    if kind.ends_with("NotBetween") {
        custom(false, &[("lessThan", x), ("greaterThan", y)])
    } else if kind.ends_with("Between") {
        custom(true, &[("greaterThanOrEqual", x), ("lessThanOrEqual", y)])
    } else if kind.ends_with("NotEqual") {
        one("notEqual")
    } else if kind.ends_with("GreaterThanOrEqual") {
        one("greaterThanOrEqual")
    } else if kind.ends_with("LessThanOrEqual") {
        one("lessThanOrEqual")
    } else if kind.ends_with("GreaterThan") || kind.ends_with("NewerThan") {
        one("greaterThan")
    } else if kind.ends_with("LessThan") || kind.ends_with("OlderThan") {
        one("lessThan")
    } else {
        one("")
    }
}

fn find<'a>(e: &'a Elem, name: &str) -> Option<&'a Elem> {
    if e.name == name {
        return Some(e);
    }
    e.kids.iter().find_map(|k| find(k, name))
}

impl Table {
    /// 列の、項目の条件。
    pub fn test(&self, f: usize) -> Option<Test> {
        let e = self
            .filters
            .iter()
            .find(|e| e.str("fld") == f.to_string())?;
        let kind = e.str("type");
        let at = |list: &[(&str, &str)]| list.iter().position(|x| x.0 == kind);
        let v = e.str("iMeasureFld").parse().unwrap_or(0);
        let ends = || {
            let n = |k: &Elem| k.str("val").parse::<f64>().unwrap_or(0.0);
            let kids = find(e, "customFilters").map_or(&[][..], |c| &c.kids);
            let a = kids.first().map_or(0.0, n);
            (a, kids.get(1).map_or(a, n))
        };
        Some(if let Some(i) = at(&CAPTIONS) {
            Test::Caption(i, e.str("stringValue1"), e.str("stringValue2"))
        } else if let Some(i) = at(&MEASURES) {
            let (a, b) = ends();
            Test::Value(i, v, a, b)
        } else if let Some(i) = at(&DATES) {
            let (a, b) = ends();
            Test::Date(i, a, b)
        } else if let (Some(i), Some(t)) = (at(&TOPS), find(e, "top10")) {
            let low = matches!(&*t.str("top"), "0" | "false");
            Test::Top(low, i, t.str("val").parse().unwrap_or(10.0), v)
        } else {
            Test::Other
        })
    }

    /// 列の項目の条件を入れる（`None` なら外す）。
    pub fn set_test(&mut self, f: usize, test: Option<&Test>) {
        if test == Some(&Test::Other) {
            return;
        }
        self.filters.retain(|e| e.str("fld") != f.to_string());
        let Some(test) = test else { return };
        let mut e = Elem::with("filter", "fld", &f);
        let measure = |e: &mut Elem, v: usize| e.set("iMeasureFld", &v.to_string());
        let ids = self.filters.iter().filter_map(|e| e.str("id").parse().ok());
        let id = ids.max().unwrap_or(0u32) + 1;
        let head = |e: &mut Elem, kind: &str| {
            e.set("type", kind);
            e.set("evalOrder", "-1");
            e.set("id", &id.to_string());
        };
        let rule = match test {
            Test::Caption(i, a, b) => {
                let kind = CAPTIONS[*i].0;
                head(&mut e, kind);
                e.set("stringValue1", a);
                if kind.ends_with("Between") {
                    e.set("stringValue2", b);
                }
                let not = kind.contains("Not") && !kind.ends_with("Between");
                let like = |p: String| custom(false, &[(if not { "notEqual" } else { "" }, p)]);
                let text = |op| custom(false, &[(op, a.clone())]);
                match kind.trim_start_matches("caption").trim_start_matches("Not") {
                    "Equal" => like(a.clone()),
                    "BeginsWith" => like(format!("{a}*")),
                    "EndsWith" => like(format!("*{a}")),
                    "Contains" => like(format!("*{a}*")),
                    "GreaterThan" => text("greaterThan"),
                    "GreaterThanOrEqual" => text("greaterThanOrEqual"),
                    "LessThan" => text("lessThan"),
                    "LessThanOrEqual" => text("lessThanOrEqual"),
                    _ if kind.contains("Not") => custom(
                        false,
                        &[("lessThan", a.clone()), ("greaterThan", b.clone())],
                    ),
                    _ => custom(
                        true,
                        &[
                            ("greaterThanOrEqual", a.clone()),
                            ("lessThanOrEqual", b.clone()),
                        ],
                    ),
                }
            }
            Test::Value(i, v, a, b) => {
                head(&mut e, MEASURES[*i].0);
                measure(&mut e, *v);
                numbers(MEASURES[*i].0, *a, *b)
            }
            Test::Date(i, a, b) => {
                head(&mut e, DATES[*i].0);
                numbers(DATES[*i].0, *a, *b)
            }
            Test::Top(low, i, n, v) => {
                head(&mut e, TOPS[*i].0);
                measure(&mut e, *v);
                let mut t = Elem::named("top10");
                if *low {
                    t.set("top", "0");
                }
                if *i == 1 {
                    t.set("percent", "1");
                }
                t.set("val", &n.to_string());
                t.set("filterVal", &n.to_string());
                t
            }
            Test::Other => return,
        };
        let mut c = Elem::with("filterColumn", "colId", "0");
        c.kids.push(rule);
        let mut a = Elem::with("autoFilter", "ref", "A1");
        a.kids.push(c);
        e.kids.push(a);
        self.filters.push(e);
    }

    /// 列の項目の一覧を持たせる（どこにも置いていなくても、選べるように）。
    pub(crate) fn list_items(&mut self, d: &mut super::Data, f: usize) {
        if self.fields[f].items.is_empty() {
            let axis = std::mem::replace(&mut self.fields[f].axis, Axis::Page);
            self.settle(d);
            self.fields[f].axis = axis;
        }
    }

    /// 日付の期間の条件を、タイムラインのもの（日の終わりまで含む）にする。
    pub(crate) fn whole_days(&mut self, name: &str) {
        const EXT: &str = "<extLst><ext uri=\"{0605FD5F-26C8-4aeb-8148-2DB25E43C511}\" xmlns:x15=\"http://schemas.microsoft.com/office/spreadsheetml/2010/11/main\"><x15:pivotFilter useWholeDay=\"1\"/></ext></extLst>";
        if let (Some(e), Ok(x)) = (self.filters.last_mut(), Elem::parse(EXT.as_bytes())) {
            e.set("name", name);
            e.kids.push(x);
        }
    }

    /// 絞り込んでいる列か。
    pub fn narrowed(&self, f: usize) -> bool {
        let picked = self.pages.iter().any(|p| p.field == f && p.item.is_some());
        picked
            || self.fields[f].items.iter().any(|i| i.hidden)
            || self.filters.iter().any(|e| e.str("fld") == f.to_string())
    }

    /// 見出しに付けるボタン。
    pub fn buttons(&self) -> Vec<Button> {
        let mut out: Vec<Button> = Vec::new();
        let a = &self.area;
        for (i, p) in self.pages.iter().enumerate() {
            let row = a.top - self.pages.len() as u64 - 1 + i as u64;
            out.push(((row, a.left + 1), vec![p.field]));
        }
        if !self.heads() {
            return out;
        }
        let (places, width) = self.columns();
        let head = a.top + self.head.max(1) - 1;
        for (&f, (c, indent)) in self.rows.iter().zip(places) {
            let Ok(f) = usize::try_from(f) else { continue };
            // 1 つの列にまとめた見出しでは、ボタンも 1 つ
            match out.last_mut().filter(|_| indent > 0) {
                Some(b) if b.0 == (head, a.left + c) => b.1.push(f),
                _ => out.push(((head, a.left + c), vec![f])),
            }
        }
        let cols: Vec<usize> = real(&self.cols);
        if !cols.is_empty() {
            let left = a.left + width.max(self.labels);
            if self.compact {
                out.push(((a.top, left), cols));
            } else {
                for (i, f) in self.cols.iter().enumerate() {
                    if let Ok(f) = usize::try_from(*f) {
                        out.push(((a.top, left + i as u32), vec![f]));
                    }
                }
            }
        }
        out
    }

    /// 見出しとボタンを出すか。
    pub fn heads(&self) -> bool {
        !matches!(&*self.root_text("showHeaders", "1"), "0" | "false")
    }

    /// セルの示すもの。
    pub fn spot(&self, row: u64, col: u32) -> Option<Spot> {
        let a = &self.area;
        let mut s = Spot::default();
        let n = self.pages.len() as u64;
        if n > 0 && row < a.top {
            let i = (row + n + 1).checked_sub(a.top)? as usize;
            let ok = i < self.pages.len() && (a.left..=a.left + 1).contains(&col);
            s.field = ok.then(|| self.pages[i].field);
            return ok.then_some(s);
        }
        if !a.contains(row, col) {
            return None;
        }
        let (r, c) = (row - a.top, col - a.left);
        let line = |lines: &[super::Line], axis: &[i32], i: usize, s: &mut Spot| {
            let l = lines.get(i)?.clone();
            let path = paths(&lines[..=i]).pop().unwrap_or_default();
            if l.kind == Kind::Blank {
                return None;
            }
            for (f, x) in axis.iter().zip(&path) {
                match usize::try_from(*f) {
                    Ok(f) if *x != SKIP => s.path.push((f, *x)),
                    _ => {}
                }
            }
            if axis.contains(&VALUES) {
                s.value = Some(l.value as usize);
            }
            Some((l, path))
        };
        if self.values.len() == 1 {
            s.value = Some(0);
        }
        let (places, _) = self.columns();
        if r >= self.head {
            let hit = line(
                &self.row_lines,
                &self.rows,
                (r - self.head) as usize,
                &mut s,
            );
            if c >= self.labels {
                line(
                    &self.col_lines,
                    &self.cols,
                    (c - self.labels) as usize,
                    &mut s,
                );
                s.body = hit.is_some();
                return Some(s);
            }
            let Some((l, path)) = hit else {
                return Some(Spot::default());
            };
            let level = match l.kind {
                Kind::Grand => return Some(s),
                // 1 つの列に重ねたラベルでは、この行で新しく出した段
                _ => (0..path.len())
                    .rev()
                    .filter(|i| places.get(*i).is_some_and(|p| p.0 == c))
                    .find(|i| *i <= l.same as usize || places[l.same as usize].0 != c),
            };
            let Some(level) = level else { return Some(s) };
            self.label(&self.rows, level, &path, &mut s);
            s.first = l.kind == Kind::Data && level >= l.same as usize;
            return Some(s);
        }
        if c >= self.labels && r > 0 && !self.cols.is_empty() {
            let Some((l, path)) = line(
                &self.col_lines,
                &self.cols,
                (c - self.labels) as usize,
                &mut s,
            ) else {
                return Some(Spot::default());
            };
            let level = r as usize - 1;
            if level < path.len() {
                self.label(&self.cols, level, &path, &mut s);
                s.first = l.kind == Kind::Data && level >= l.same as usize;
            }
            return Some(s);
        }
        s.field = self
            .buttons()
            .into_iter()
            .find(|b| b.0 == (row, col))
            .and_then(|b| b.1.first().copied());
        Some(s)
    }

    fn label(&self, axis: &[i32], level: usize, path: &[u32], s: &mut Spot) {
        let Ok(f) = usize::try_from(axis[level]) else {
            return;
        };
        if path[level] == SKIP {
            return;
        }
        s.field = Some(f);
        s.item = Some(path[level]);
        s.opens = axis[level + 1..].iter().any(|f| *f != VALUES);
        let keep = axis[..=level].iter().filter(|f| **f >= 0).count();
        s.path.truncate(keep);
    }

    /// 項目を選ぶ（`on` は [`super::table::Field::items`] と同じ並び）。
    pub fn choose(&mut self, f: usize, on: &[bool]) {
        let all = on.iter().all(|o| *o);
        let only = on.iter().filter(|o| **o).count() == 1;
        let fd = &mut self.fields[f];
        if let Some(p) = self.pages.iter_mut().find(|p| p.field == f) {
            p.item = only
                .then(|| on.iter().position(|o| *o).map(|i| i as u32))
                .flatten()
                .filter(|_| !all);
            fd.multi = !all && !only;
        }
        let page_one = self.pages.iter().any(|p| p.field == f && p.item.is_some());
        for (i, o) in fd.items.iter_mut().zip(on) {
            i.hidden = !o && !page_one;
        }
        if fd.axis != Axis::Page {
            fd.multi = !all;
        }
    }

    /// 項目ごとの、選んでいるか。
    pub fn chosen(&self, f: usize) -> Vec<bool> {
        let one = self
            .pages
            .iter()
            .find(|p| p.field == f)
            .and_then(|p| p.item);
        let items = self.fields[f].items.iter().enumerate();
        items
            .map(|(i, x)| match one {
                Some(p) => p as usize == i,
                None => !x.hidden,
            })
            .collect()
    }
}

fn real(axis: &[i32]) -> Vec<usize> {
    axis.iter()
        .filter_map(|f| usize::try_from(*f).ok())
        .collect()
}

impl Sheet {
    /// セルのあるピボットテーブルの番号。
    pub fn pivot_at(&self, row: u64, col: u32) -> Option<usize> {
        self.extra
            .pivots
            .iter()
            .position(|p| p.area.contains(row, col) || p.whole().contains(row, col))
    }
}

impl Pivot {
    /// ページの項目も含めた範囲。
    pub fn whole(&self) -> crate::style::Rect {
        self.table().map_or(self.area, |t| t.whole())
    }
}

/// 集計のもとの行を、新しいシートに並べる。シートの番号を返す。
pub fn details(
    book: &mut Workbook,
    ctx: &Context,
    (sheet, k): (usize, usize),
    s: &Spot,
) -> io::Result<usize> {
    let t = super::read_table(book, sheet, k)?;
    let mut d = super::data(book, t.cache, true)?;
    if d.empty {
        d.reload(book, ctx, &|f| {
            t.fields.get(f).is_some_and(|f| f.axis != Axis::None)
        })?;
    }
    let (mut keep, _, _) = kept(&t, &d)?;
    for &(f, i) in &s.path {
        let x = t.fields[f].items.get(i as usize).map(|i| i.x);
        for (k, v) in keep.iter_mut().zip(d.column(f)) {
            *k &= Some(v) == x;
        }
    }
    let rows: Vec<usize> = (0..d.rows).filter(|r| keep[*r]).collect();
    if rows.is_empty() {
        return super::err("もとのデータの行がありません");
    }
    let mut out = crate::Sheet {
        name: (1..)
            .map(|k| format!("詳細{k}"))
            .find(|n| book.sheet_name_error(n, None).is_none())
            .unwrap_or_default()
            .into(),
        base: book.sheets[sheet].base.clone(),
        ..crate::Sheet::default()
    };
    let cols: Vec<&super::data::Col> = d.cols.iter().filter(|c| c.real).collect();
    for (c, col) in cols.iter().enumerate() {
        let c = c as u32;
        out.set(ctx, 0, c, Value::Text(col.name.clone()))?;
        let mut date = false;
        for (r, &i) in rows.iter().enumerate() {
            let k = col.key(i);
            date |= matches!(k, Key::Date(_));
            let v = k.value();
            if !v.is_empty() {
                out.set(ctx, r as u64 + 1, c, v)?;
            }
        }
        let fmt = col
            .fmt
            .clone()
            .or_else(|| date.then(|| Arc::from("yyyy/m/d")));
        if fmt.is_some() {
            let s = crate::style::Style {
                num_fmt: fmt,
                ..Default::default()
            };
            out.styles
                .set(crate::style::Rect::new(1, c, rows.len() as u64, c), s);
        }
    }
    book.sheets.push(out);
    book.move_sheet(book.sheets.len() - 1, sheet);
    let area = crate::style::Rect::new(0, 0, rows.len() as u64, cols.len() as u32 - 1);
    crate::tableedit::create_table(book, ctx, sheet, area, true, Some("TableStyleMedium2"))?;
    Ok(sheet)
}

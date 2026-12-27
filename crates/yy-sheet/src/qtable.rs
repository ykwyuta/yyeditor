//! データベースから読んだ表（`.xlsx` の `queryTable`）。
//!
//! テーブルになっているもの（[`TableDef::query`]）と、名前の付いた範囲だけのもの（[`Extra::queries`]）が
//! ある。つなぐのは画面の側で、ここでは読んだ行を受け取ってセルに置く。
//!
//! [`TableDef::query`]: crate::tables::TableDef::query
//! [`Extra::queries`]: crate::extra::Extra::queries

use std::io;
use std::sync::Arc;

use yy_formula::{Area, AreaKind, Edit, Expr, Ref, eq_text};

use crate::formula::{Formula, Name};
use crate::paste::What;
use crate::pivot::data::{Given, of_given};
use crate::pivot::outside::{Origin, by_connection};
use crate::style::{Rect, Style};
use crate::tableedit;
use crate::tables::TableDef;
use crate::value::Value;
use crate::xlsx::xml::Elem;
use crate::{Context, Workbook};

/// シートの行の数の上限（Excel のシートの大きさ）。
const MAX_ROWS: u64 = 1_048_576;

fn err<T>(text: &str) -> io::Result<T> {
    Err(io::Error::other(text))
}

/// 読んだ表の場所。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    /// シート・テーブルの番号
    Table(usize, usize),
    /// シート・範囲の設定の番号
    Range(usize, usize),
}

/// `queryTable` の部品を読む（`None` なら使えない）。
pub(crate) fn read(b: &[u8]) -> Option<Arc<str>> {
    let e = Elem::parse(b).ok()?;
    (e.name == "queryTable" && !e.str("connectionId").is_empty()).then(|| e.text().into())
}

fn elem(xml: &str) -> Elem {
    Elem::parse(xml.as_bytes()).unwrap_or_default()
}

/// 名前（名前の定義では、空白を `_` にする）。
fn name_of(e: &Elem) -> String {
    e.str("name").replace(' ', "_")
}

fn fields(e: &Elem) -> impl Iterator<Item = &Elem> {
    e.kid("queryTableRefresh")
        .and_then(|r| r.kid("queryTableFields"))
        .into_iter()
        .flat_map(|f| f.all("queryTableField"))
}

/// 計算の列など、読んだデータでない列か。
fn unbound(f: &Elem) -> bool {
    f.tag().flag("dataBound") == Some(false)
}

/// 書いてよいか（接続と、範囲の名前が残っている）。
pub(crate) fn alive(book: &Workbook, sheet: usize, xml: &str, table: bool) -> bool {
    let e = elem(xml);
    let known = crate::pivot::outside::connection(book, &e.str("connectionId")).is_some();
    // 列を消した範囲は、項目の数と合わないと Excel が開けない
    let fits = |r: Rect| u64::from(r.right - r.left + 1) == fields(&e).count() as u64;
    known && (table || range_of(book, sheet, &e).is_some_and(|x| fits(x.1)))
}

/// テーブルの範囲を写した名前（`ExternalData_1`）を、今の範囲に合わせる。違うと Excel が開けない。
/// 直すものがなければ `None`。
pub(crate) fn synced(book: &Workbook) -> Option<Workbook> {
    let mut out: Option<Workbook> = None;
    for (i, s) in book.sheets.iter().enumerate() {
        for d in s.tables.iter() {
            let Some(q) = &d.query else { continue };
            let e = elem(q);
            let name = name_of(&e);
            if name.is_empty() {
                continue;
            }
            let bound = |id: u32| {
                fields(&e).any(|f| f.tag().num("tableColumnId") == Some(id) && !unbound(f))
            };
            let cols = (d.table.c0..).zip(&d.info).filter(|c| bound(c.1.id));
            let cols: Vec<u32> = cols.map(|c| c.0).collect();
            let (Some(&left), Some(&right)) = (cols.first(), cols.last()) else {
                continue;
            };
            let area = Area {
                r0: d.table.r0,
                c0: left,
                r1: d.table.data().1.max(d.table.r0),
                c1: right,
                abs: [true; 4],
                kind: AreaKind::Range,
            };
            let old = s.names.iter().position(|n| eq_text(&n.name, &name));
            let same =
                |k: usize| matches!(&*s.names[k].formula.expr, Expr::Ref(r) if r.area == area);
            if old.is_some_and(same) {
                continue;
            }
            let formula = Formula::from_expr(Expr::Ref(Ref {
                sheet: Some(s.name.clone()),
                area,
            }));
            let b = out.get_or_insert_with(|| book.clone());
            let names = Arc::make_mut(&mut b.sheets[i].names);
            match old {
                Some(k) => names[k].formula = formula,
                None => names.push(Name {
                    name: name.into(),
                    formula,
                    hidden: true,
                }),
            }
        }
    }
    out
}

/// 範囲だけの表の、今の範囲と、名前の番号。
fn range_of(book: &Workbook, sheet: usize, e: &Elem) -> Option<(usize, Rect)> {
    let name = name_of(e);
    let names = &book.sheets.get(sheet)?.names;
    let k = names.iter().position(|n| eq_text(&n.name, &name))?;
    let Expr::Ref(r) = &*names[k].formula.expr else {
        return None;
    };
    let own = r.sheet.as_ref();
    let own = own.is_none_or(|s| eq_text(s, &book.sheets[sheet].name));
    let a = &r.area;
    let sound = a.r0 <= a.r1 && a.c0 <= a.c1 && a.r1 < MAX_ROWS && a.c1 < 16_384;
    (own && sound).then(|| (k, Rect::new(a.r0, a.c0, a.r1, a.c1)))
}

/// テーブルの列に合わせて書き直す（`ids` は列の番号）。列ごとに、項目の番号も返す。
pub(crate) fn for_table(xml: &str, d: &TableDef, ids: &[u32]) -> (String, Vec<u32>) {
    let mut e = elem(xml);
    let mut next = 1;
    let mut gone = Vec::new();
    let mut list = Vec::new();
    for f in fields(&e) {
        next = next.max(f.tag().num::<u32>("id").unwrap_or(0).saturating_add(1));
        if !ids.contains(&f.tag().num("tableColumnId").unwrap_or(0)) {
            gone.extend(Some(f.str("name")).filter(|n| !n.is_empty()));
        }
    }
    let mut out = Vec::new();
    for (id, name) in ids.iter().zip(&d.table.columns) {
        let own = |f: &&Elem| f.tag().num("tableColumnId") == Some(*id);
        let f = fields(&e).find(own).cloned().unwrap_or_else(|| {
            let mut f = Elem::with("queryTableField", "id", &next);
            next = next.saturating_add(1);
            f.set("name", name);
            f.set("dataBound", "0");
            f.set("tableColumnId", &id.to_string());
            f
        });
        out.push(f.tag().num("id").unwrap_or(0));
        list.push(f);
    }
    if e.kid("queryTableRefresh").is_none() {
        e.kids.insert(0, Elem::named("queryTableRefresh"));
    }
    if let Some(r) = e.kids.iter_mut().find(|k| k.name == "queryTableRefresh") {
        r.set("nextId", &next.to_string());
        let old = r.kids.iter().position(|k| k.name == "queryTableFields");
        let mut f = Elem::with("queryTableFields", "count", &list.len());
        f.kids = list;
        match old {
            Some(k) => r.kids[k] = f,
            None => r.kids.insert(0, f),
        }
        if !gone.is_empty() {
            let k = r
                .kids
                .iter()
                .position(|k| k.name == "queryTableDeletedFields");
            let k = k.unwrap_or_else(|| {
                r.kids.insert(1, Elem::named("queryTableDeletedFields"));
                1
            });
            let g = &mut r.kids[k];
            let new = gone.iter().map(|n| Elem::with("deletedField", "name", n));
            g.kids.extend(new);
            let n = g.kids.len().to_string();
            g.set("count", &n);
        }
    }
    (e.text(), out)
}

/// ブックの中の、データベースから読んだ表。
pub fn all(book: &Workbook) -> Vec<At> {
    let mut out = Vec::new();
    for (i, s) in book.sheets.iter().enumerate() {
        let t = s.tables.iter().enumerate();
        out.extend(
            t.filter(|(_, d)| d.query.is_some())
                .map(|(k, _)| At::Table(i, k)),
        );
        let q = s.extra.queries.iter().enumerate();
        out.extend(
            q.filter(|(_, x)| range_of(book, i, &elem(x)).is_some())
                .map(|(k, _)| At::Range(i, k)),
        );
    }
    out
}

fn xml_of(book: &Workbook, at: At) -> Option<&Arc<str>> {
    match at {
        At::Table(s, k) => book.sheets.get(s)?.tables.get(k)?.query.as_ref(),
        At::Range(s, k) => book.sheets.get(s)?.extra.queries.get(k),
    }
}

/// 表の名前と範囲。
pub fn place(book: &Workbook, at: At) -> Option<(String, usize, Rect)> {
    match at {
        At::Table(s, k) => {
            let t = &book.sheets.get(s)?.tables.get(k)?.table;
            Some((t.name.to_string(), s, Rect::new(t.r0, t.c0, t.r1, t.c1())))
        }
        At::Range(s, _) => {
            let e = elem(xml_of(book, at)?);
            Some((name_of(&e), s, range_of(book, s, &e)?.1))
        }
    }
}

/// セルのある表。
pub fn at(book: &Workbook, sheet: usize, row: u64, col: u32) -> Option<At> {
    all(book).into_iter().find(|a| {
        place(book, *a).is_some_and(|(_, s, r)| {
            s == sheet && (r.top..=r.bottom).contains(&row) && (r.left..=r.right).contains(&col)
        })
    })
}

/// もとのデータの場所。
pub fn origin(book: &Workbook, at: At) -> Origin {
    match xml_of(book, at) {
        Some(x) => by_connection(book, &elem(x).str("connectionId")),
        None => Origin::Other(String::new()),
    }
}

/// 列と、読んだデータの列の名前（`None` は、読んだデータでない列）。
fn wanted(book: &Workbook, at: At, e: &Elem) -> Vec<(u32, String)> {
    match at {
        At::Table(s, k) => {
            let d = &book.sheets[s].tables[k];
            let linked = fields(e).any(|f| {
                let id = f.tag().num("tableColumnId");
                d.info.iter().any(|c| c.id != 0 && Some(c.id) == id)
            });
            let cols = (d.table.c0..).zip(d.info.iter().zip(&d.table.columns));
            cols.filter_map(|(c, (info, name))| {
                if !linked {
                    return info.formula.is_none().then(|| (c, name.to_string()));
                }
                let f = fields(e).find(|f| f.tag().num("tableColumnId") == Some(info.id))?;
                let n = f.str("name");
                (!unbound(f)).then(|| (c, if n.is_empty() { name.to_string() } else { n }))
            })
            .collect()
        }
        At::Range(s, _) => {
            let Some((_, r)) = range_of(book, s, e) else {
                return Vec::new();
            };
            (r.left..=r.right)
                .zip(fields(e))
                .filter(|(_, f)| !unbound(f))
                .map(|(c, f)| (c, f.str("name")))
                .collect()
        }
    }
}

/// 集計行の中身。
struct Totals {
    kind: Option<Arc<str>>,
    formula: Option<Formula>,
    value: Value,
}

/// 読んだ行で、表の中身を置き換える。行の数が変われば、表を伸ばす・縮める（列の式と書式は続ける）。
pub fn fill(book: &mut Workbook, ctx: &Context, at: At, rows: &[Given]) -> io::Result<()> {
    let Some((_, sheet, area)) = place(book, at) else {
        return err("データベースから読んだ表がありません");
    };
    let e = xml_of(book, at).map_or_else(Elem::default, |x| elem(x));
    if book.sheets[sheet].view.rows.is_some() {
        return err("並べ替え・絞り込みを解除してから更新してください");
    }
    let cols = of_given(rows.to_vec(), book.date_system)?;
    let need = wanted(book, at, &e);
    let mut lost = Vec::new();
    let mut put = Vec::new();
    for (c, name) in &need {
        match cols.iter().find(|x| eq_text(&x.name, name.trim())) {
            Some(x) => put.push((*c, x)),
            None => lost.push(name.as_str()),
        }
    }
    if !lost.is_empty() || put.is_empty() {
        return err(&format!(
            "表の列「{}」が、読んだデータにありません",
            lost.join("」「")
        ));
    }
    let n = cols[0].raw.len() as u64;
    let header = match at {
        At::Table(s, k) => book.sheets[s].tables[k].table.header,
        At::Range(..) => e.tag().flag("headers") != Some(false),
    };
    let first = area.top + u64::from(header);
    if first + n + 1 > MAX_ROWS {
        return err("読んだデータの行が、シートに入りきりません");
    }
    // 集計行は、いったん外す
    let mut totals = Vec::new();
    if let At::Table(s, k) = at
        && book.sheets[s].tables[k].table.totals
    {
        let x = &book.sheets[s];
        for (i, c) in (area.left..=area.right).enumerate() {
            totals.push(Totals {
                kind: x.tables[k].info[i].total.clone(),
                formula: x.formula_source(area.bottom, c),
                value: x.get_source(ctx, area.bottom, c)?,
            });
        }
        tableedit::set_totals(book, ctx, s, k, false)?;
    }
    let old = area.bottom - u64::from(!totals.is_empty());
    let new = first + n - 1;
    if new > old {
        let more = Rect::new(old + 1, area.left, new, area.right);
        if !room(book, ctx, sheet, &more, at)? {
            book.edit_rows_cols(ctx, sheet, Edit::InsertRows(old + 1, new - old))?;
        }
    } else if new < old {
        let s = &mut book.sheets[sheet];
        s.clear_cells(ctx, (new + 1, area.left, old, area.right))?;
    }
    match at {
        At::Table(s, k) => {
            tableedit::resize_table(book, s, k, new, area.right)?;
            if new > old {
                let more = Rect::new(old + 1, area.left, new, area.left);
                tableedit::fill_rows(book, ctx, s, k, old, &more)?;
            }
        }
        At::Range(s, _) => {
            if new > old && old >= first {
                let from = book.sheets[s].clone();
                let src = (old, area.left, old, area.right);
                let dst = (old + 1, area.left, new, area.right);
                book.paste(ctx, &from, src, s, dst, What::Formats)?;
            }
            if let Some((k, _)) = range_of(book, s, &e)
                && let Expr::Ref(r) = &*book.sheets[s].names[k].formula.expr
            {
                let mut r = r.clone();
                r.area.r1 = new;
                let names = &mut book.sheets[s].names;
                Arc::make_mut(names)[k].formula = Formula::from_expr(Expr::Ref(r));
            }
        }
    }
    let s = &mut book.sheets[sheet];
    for (c, col) in put {
        for (r, k) in (first..).zip(&col.raw) {
            s.set_source(ctx, r, c, k.value())?;
        }
        // 表示形式のない日付の列には、日付の形を付ける
        let plain = s.styles.at(first, c).num_fmt;
        if let Some(f) = &col.fmt
            && plain.is_none_or(|p| &*p == "General")
        {
            let look = Style {
                num_fmt: Some(f.clone()),
                ..Style::default()
            };
            s.styles.set(Rect::new(first, c, new, c), look);
        }
    }
    if let At::Table(s, k) = at
        && !totals.is_empty()
    {
        tableedit::set_totals(book, ctx, s, k, true)?;
        let x = &mut book.sheets[s];
        for (i, (c, t)) in (area.left..).zip(totals).enumerate() {
            match t.formula {
                Some(f) => x
                    .set_formula_source(ctx, new + 1, c, &f.text)
                    .map_err(io::Error::other)?,
                None => x.set_source(ctx, new + 1, c, t.value)?,
            }
            Arc::make_mut(&mut x.tables)[k].info[i].total = t.kind;
        }
    }
    book.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
    Ok(())
}

/// 伸ばす先が空いているか。
fn room(book: &Workbook, ctx: &Context, i: usize, more: &Rect, at: At) -> io::Result<bool> {
    let s = &book.sheets[i];
    let own = match at {
        At::Table(_, k) => Some(k),
        At::Range(..) => None,
    };
    let pivots = s.extra.pivots.iter().any(|p| p.area.intersects(more));
    Ok(!pivots && s.empty_cells(ctx, more)? && s.table_fits(more, own).is_ok())
}

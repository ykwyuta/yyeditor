//! テーブル（`xl/tables/tableN.xml`）と、ほかのブックへのリンク（`xl/externalLinks/externalLinkN.xml`）。

use std::fmt::Write as _;
use std::io;
use std::sync::Arc;

use super::read::{MAX_PART, rels};
use super::sheet::area_ref;
use super::styles::Xfs;
use super::write::{HEAD, MAIN, REL, cell_name};
use super::xml::{Elem, Event, Xml, decode_x, esc, unescape};
use super::zip::Zip;
use super::{Lost, MAX_COLS, MAX_ROWS};
use crate::extra::FilterTest;
use crate::formula::Formula;
use crate::links::{Link, LinkSheet, link_name, name_of, of_app};
use crate::style::Rect;
use crate::tables::{ColumnInfo, TableDef, TableStyle};
use crate::{CellError, Value};

/// ほかのブックの値の数の上限（リンクすべての合計）。
pub(crate) const MAX_LINK_CELLS: usize = 2_000_000;
/// リンクの数・リンクのシートと名前の数の上限。
pub(super) const MAX_LINKS: usize = 4096;
const MAX_LINK_ITEMS: usize = 65_536;

/// 1 つの行に収めた文字列（属性に書くとき、改行などを `_x000a_` にする）。
fn attr_text(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if (c as u32) < 32 {
            let _ = write!(o, "_x{:04x}_", c as u32);
        } else {
            o.push(c);
        }
    }
    esc(&o)
}

/// テーブルを読む（形が正しくなければ `None`）。
/// テーブル。絞り込みの条件があれば、2 つ目が `true`。
pub(super) fn table(b: &[u8], xfs: &Xfs) -> io::Result<Option<(TableDef, bool)>> {
    let mut x = Xml::new(b);
    let mut def: Option<TableDef> = None;
    let mut width = 0;
    loop {
        match x.next()? {
            Event::Start(t) => match (t.name, &mut def) {
                ("table", None) => {
                    let name = t
                        .attr("displayName")
                        .or_else(|| t.attr("name"))
                        .unwrap_or_default();
                    let area = t.raw("ref").and_then(area_ref);
                    let Some(a) =
                        area.filter(|a| !name.is_empty() && a.r1 < MAX_ROWS && a.c1 < MAX_COLS)
                    else {
                        return Ok(None);
                    };
                    width = a.cols() as usize;
                    def = Some(TableDef {
                        table: yy_formula::Table {
                            name: Arc::from(&*name),
                            r0: a.r0,
                            c0: a.c0,
                            r1: a.r1,
                            header: t.num::<u32>("headerRowCount") != Some(0),
                            totals: t.num::<u32>("totalsRowCount").unwrap_or(0) > 0,
                            columns: Vec::new(),
                        },
                        info: Vec::new(),
                        style: TableStyle::default(),
                        filter: false,
                        tests: Vec::new(),
                        sort: Vec::new(),
                        id: t.num("id").unwrap_or(0),
                        query: None,
                    });
                }
                ("autoFilter", Some(d)) => {
                    d.filter = true;
                    let head = Elem::of(&t);
                    let e = x.tree(head)?;
                    let a = Rect::new(
                        d.table.r0,
                        d.table.c0,
                        d.table.r1,
                        d.table.c0 + width as u32 - 1,
                    );
                    (d.tests, d.sort) = super::extra::filter(&e, &a, &xfs.colors, &xfs.dxfs);
                }
                ("tableColumn", Some(d)) => {
                    let name = decode_x(&t.attr("name").unwrap_or_default()).into_owned();
                    let total = t
                        .raw("totalsRowFunction")
                        .filter(|f| *f != "none" && f.bytes().all(|b| b.is_ascii_alphanumeric()));
                    if name.is_empty() || d.info.len() >= width {
                        return Ok(None);
                    }
                    d.info.push(ColumnInfo {
                        id: t.num("id").unwrap_or(0),
                        total: total.map(Arc::from),
                        formula: None,
                    });
                    d.table.columns.push(name.into());
                }
                ("calculatedColumnFormula", Some(d)) => {
                    let array = t.flag("array").unwrap_or(false);
                    let text = x.text()?;
                    if let Some(c) = d.info.last_mut().filter(|_| !array) {
                        c.formula = Some(Formula::from_expr(yy_formula::parse_file(&text)));
                    }
                }
                ("tableStyleInfo", Some(d)) => {
                    let on = |n| t.flag(n).unwrap_or(false);
                    d.style = TableStyle {
                        name: t.attr("name").map(|n| n.into_owned()),
                        first_col: on("showFirstColumn"),
                        last_col: on("showLastColumn"),
                        row_stripes: on("showRowStripes"),
                        col_stripes: on("showColumnStripes"),
                    };
                }
                ("extLst", _) => x.skip()?,
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(def.filter(|d| d.table.columns.len() == width).map(|d| {
        let on = d.tests.iter().any(|t| t.test != FilterTest::None);
        (d, on)
    }))
}

/// 列の番号（ないもの・重なるものには、空いている番号を付ける）。
pub(super) fn column_ids(d: &TableDef) -> Vec<u32> {
    let old: Vec<u32> = d.info.iter().map(|c| c.id).collect();
    let mut used = std::collections::HashSet::new();
    let mut next = 1;
    let mut one = |mut id: u32| {
        if id == 0 || !used.insert(id) {
            while old.contains(&next) || !used.insert(next) {
                next += 1;
            }
            id = next;
        }
        id
    };
    old.iter().map(|id| one(*id)).collect()
}

/// 書くときに分かっている、列ごとの集計行の中身（文字列か、式）。
pub(super) enum Total {
    None,
    Label(Arc<str>),
    /// 式（ファイルの書き方）
    Formula(String),
}

/// テーブルを書く。`formulas` は列の式（ファイルの書き方）。
pub(super) fn table_xml(
    d: &TableDef,
    id: u32,
    ids: &[u32],
    fields: Option<&[u32]>,
    totals: &[Total],
    formulas: &[Option<String>],
    dxf: &mut dyn FnMut(&crate::style::Style) -> Option<usize>,
) -> String {
    let t = &d.table;
    let last = t.r1.max(t.data().0 + u64::from(t.totals));
    let area = |r1: u64| format!("{}:{}", cell_name(t.r0, t.c0), cell_name(r1, t.c1()));
    let name = esc(&t.name);
    let mut o = format!(
        "{HEAD}<table xmlns=\"{MAIN}\" id=\"{id}\" name=\"{name}\" displayName=\"{name}\" ref=\"{}\"",
        area(last)
    );
    if fields.is_some() {
        o.push_str(" tableType=\"queryTable\"");
    }
    if !t.header {
        o.push_str(" headerRowCount=\"0\"");
    }
    o.push_str(if t.totals {
        " totalsRowCount=\"1\">"
    } else {
        " totalsRowShown=\"0\">"
    });
    if d.filter && t.header {
        let end = last - u64::from(t.totals);
        let a = Rect::new(t.r0, t.c0, end, t.c1());
        o.push_str(&super::extra::filter_xml(
            &a,
            &area(end),
            &d.tests,
            &d.sort,
            "",
            dxf,
        ));
    }
    let _ = write!(o, "<tableColumns count=\"{}\">", t.columns.len());
    for (i, c) in t.columns.iter().enumerate() {
        let id = ids[i];
        let _ = write!(o, "<tableColumn id=\"{id}\"");
        if fields.is_some() {
            let _ = write!(o, " uniqueName=\"{id}\"");
        }
        let _ = write!(o, " name=\"{}\"", attr_text(c));
        if let Some(f) = fields.and_then(|f| f.get(i)) {
            let _ = write!(o, " queryTableFieldId=\"{f}\"");
        }
        let mut inner = String::new();
        if let Some(Some(f)) = formulas.get(i) {
            let _ = write!(
                inner,
                "<calculatedColumnFormula>{}</calculatedColumnFormula>",
                esc(f)
            );
        }
        // 集計行の設定は、セルの中身と合うときだけ書く
        match (totals.get(i), &d.info[i].total) {
            (Some(Total::Label(s)), None) => {
                let _ = write!(o, " totalsRowLabel=\"{}\"", attr_text(s));
            }
            (Some(Total::Formula(f)), Some(kind)) if &**kind == "custom" => {
                o.push_str(" totalsRowFunction=\"custom\"");
                let _ = write!(inner, "<totalsRowFormula>{}</totalsRowFormula>", esc(f));
            }
            (Some(Total::Formula(f)), Some(kind)) if f.starts_with("SUBTOTAL(") => {
                let _ = write!(o, " totalsRowFunction=\"{kind}\"");
            }
            _ => {}
        }
        if inner.is_empty() {
            o.push_str("/>");
        } else {
            let _ = write!(o, ">{inner}</tableColumn>");
        }
    }
    o.push_str("</tableColumns><tableStyleInfo");
    if let Some(n) = &d.style.name {
        let _ = write!(o, " name=\"{}\"", esc(n));
    }
    let s = &d.style;
    let _ = write!(
        o,
        " showFirstColumn=\"{}\" showLastColumn=\"{}\" showRowStripes=\"{}\" showColumnStripes=\"{}\"/></table>",
        u8::from(s.first_col),
        u8::from(s.last_col),
        u8::from(s.row_stripes),
        u8::from(s.col_stripes)
    );
    o
}

/// ほかのブック・アプリへのリンクを読む。`left` は読める値の残りの数。
pub(super) fn link(
    zip: &Zip,
    part: &str,
    links: &[Link],
    left: &mut usize,
    lost: &mut Lost,
) -> io::Result<Link> {
    let Some(b) = zip.read(part, MAX_PART)? else {
        return Ok(Link::default());
    };
    let rels = rels(zip, part)?;
    let mut out = Link::default();
    let mut x = Xml::new(&b[..]);
    let mut ns: Vec<(String, String)> = Vec::new();
    let mut sheet: Option<usize> = None;
    let mut cell: Option<(u64, u32)> = None;
    let mut kind = String::new();
    loop {
        match x.next()? {
            Event::Start(t) => match t.name {
                "externalLink" => {
                    let all = t.attrs().filter_map(|(n, v)| {
                        let p = n.strip_prefix("xmlns:")?;
                        Some((p.to_owned(), unescape(v).into_owned()))
                    });
                    ns.extend(all.take(100));
                }
                "externalBook" => {
                    let id = t.rel("id").unwrap_or_default();
                    if let Some(r) = rels.iter().find(|r| r.id == id) {
                        out.name = name_of(&r.target, links);
                        out.target = r.target.as_str().into();
                    }
                }
                "ddeLink" | "oleLink" => {
                    let head = Elem::of(&t);
                    let id = t.rel("id").unwrap_or_default().into_owned();
                    let e = x.tree(head)?;
                    let mut raw = String::new();
                    e.write(&mut raw, &ns, &|_| None);
                    let to = rels.iter().find(|r| r.id == id);
                    let to = to.map_or("", |r| &*r.target);
                    return Ok(of_app(&e, &raw, to, links, left));
                }
                "sheetName" if out.sheets.len() < MAX_LINK_ITEMS => out.sheets.push(LinkSheet {
                    name: Arc::from(&*t.attr("val").unwrap_or_default()),
                    ..LinkSheet::default()
                }),
                "definedName" if out.names.len() < MAX_LINK_ITEMS => {
                    let name = t.attr("name").unwrap_or_default();
                    let refers = t.attr("refersTo").unwrap_or_default();
                    if !name.is_empty() && !refers.is_empty() {
                        out.names.push(link_name(&out.name, &name, &refers));
                    }
                }
                "sheetData" => sheet = t.num("sheetId"),
                "cell" => {
                    cell = t
                        .raw("r")
                        .and_then(area_ref)
                        .map(|a| (a.r0, a.c0))
                        .filter(|&(r, c)| r < MAX_ROWS && c < MAX_COLS);
                    kind = t.raw("t").unwrap_or("n").to_owned();
                }
                "v" => {
                    let v = x.text()?;
                    let (Some((r, c)), Some(s)) = (cell, sheet.and_then(|i| out.sheets.get_mut(i)))
                    else {
                        continue;
                    };
                    if *left == 0 {
                        lost.add("ほかのブックの値の一部（多すぎます）");
                        continue;
                    }
                    *left -= 1;
                    let v = match kind.as_str() {
                        "str" => Value::text(&decode_x(&v)),
                        "b" => Value::Bool(v.trim() == "1" || v.trim() == "true"),
                        "e" => Value::Error(CellError::parse(v.trim()).unwrap_or(CellError::Value)),
                        _ => match v.trim().parse::<f64>() {
                            Ok(n) if n.is_finite() => Value::Number(n),
                            _ => continue,
                        },
                    };
                    s.put(r, c, v);
                }
                "extLst" => x.skip()?,
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

/// リンクの値の数の上限（[`link`] の `left` の初めの値）。
pub(super) const LINK_CELLS: usize = MAX_LINK_CELLS;

/// ほかのブックへのリンクを書く。
pub(super) fn link_xml(l: &Link) -> String {
    if let Some(x) = &l.raw {
        let mut e = Elem::parse(x.as_bytes()).unwrap_or_default();
        if e.name == "oleLink" {
            e.unset("xmlns:r");
            e.add_attrs(&format!(" xmlns:r=\"{REL}\" r:id=\"rId1\""));
        }
        return format!(
            "{HEAD}<externalLink xmlns=\"{MAIN}\">{}</externalLink>",
            e.text()
        );
    }
    let mut o = format!(
        "{HEAD}<externalLink xmlns=\"{MAIN}\"><externalBook xmlns:r=\"{REL}\" r:id=\"rId1\">"
    );
    if !l.sheets.is_empty() {
        o.push_str("<sheetNames>");
        for s in &l.sheets {
            let _ = write!(o, "<sheetName val=\"{}\"/>", esc(&s.name));
        }
        o.push_str("</sheetNames>");
    }
    if !l.names.is_empty() {
        o.push_str("<definedNames>");
        for n in &l.names {
            // ブックの中での書き方に戻す
            let e = crate::links::rename_books(&n.formula.expr, &|_| false, &|b| {
                (*b == *l.name).then_some(None)
            });
            let _ = write!(
                o,
                "<definedName name=\"{}\" refersTo=\"{}\"/>",
                esc(n.name.rsplit("]!").next().unwrap_or(&n.name)),
                esc(&yy_formula::formula_text(&e))
            );
        }
        o.push_str("</definedNames>");
    }
    if l.sheets.iter().any(|s| !s.cells.is_empty()) {
        o.push_str("<sheetDataSet>");
        for (i, s) in l.sheets.iter().enumerate() {
            if s.cells.is_empty() {
                continue;
            }
            let _ = write!(o, "<sheetData sheetId=\"{i}\">");
            let mut cells: Vec<_> = s.cells.iter().map(|(&(c, r), v)| (r, c, v)).collect();
            cells.sort_unstable_by_key(|x| (x.0, x.1));
            for row in cells.chunk_by(|a, b| a.0 == b.0) {
                let _ = write!(o, "<row r=\"{}\">", row[0].0 + 1);
                for &(r, c, v) in row {
                    let (kind, text) = match v {
                        Value::Empty => continue,
                        Value::Number(n) => ("", super::xml::Num(*n).to_string()),
                        Value::Text(s) => (" t=\"str\"", attr_text(s)),
                        Value::Bool(b) => (" t=\"b\"", u8::from(*b).to_string()),
                        Value::Error(e) => (" t=\"e\"", e.text().to_owned()),
                    };
                    let _ = write!(
                        o,
                        "<cell r=\"{}\"{kind}><v>{text}</v></cell>",
                        cell_name(r, c)
                    );
                }
                o.push_str("</row>");
            }
            o.push_str("</sheetData>");
        }
        o.push_str("</sheetDataSet>");
    }
    o.push_str("</externalBook></externalLink>");
    o
}

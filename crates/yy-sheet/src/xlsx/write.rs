//! `.xlsx` に保存する。
//!
//! シートは行の塊ごとに書き、全体をメモリに置かない。同じフォルダーの一時ファイルに書き終えてから
//! 置き換えるので、途中で失敗・中止しても元のファイルは残る。

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::Arc;

use yy_formula::Expr;
use yy_numfmt::DateSystem;

use super::kept::{Out, Rels};
use super::xml::{esc, escape};
use super::zip::{EntryWriter, ZipWriter};
use super::{
    Lost, MAX_COLS, MAX_ROWS, Progress, cancelled, cond, draw, extra, notes, objects, parts, styles,
};
use crate::extra::State;
use crate::formula::{Formula, find_name};
use crate::geom::{Base, BaseFont};
use crate::rich::{Rich, Riches};
use crate::ruby::{Align, Kind, Rubies, Ruby};
use crate::style::{Layer, Style};
use crate::tables::{TableDef, find_table};
use crate::{CellError, Context, Sheet, Value, Workbook};

pub(super) const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
pub(super) const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub(super) const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub(super) const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006";

/// セルの文字数の上限（UTF-16 で数える）。
const MAX_TEXT: usize = 32_767;
/// 共有文字列の表に入れる量の上限（超えた文字列はセルに直接書く）。
const MAX_SHARED: usize = 256 << 20;
const MAX_SHARED_COUNT: usize = 4_000_000;
/// 値のないセルに書く書式の数の上限。
const MAX_BLANK: u64 = 5_000_000;

/// 書いた結果。
#[derive(Debug, Default)]
pub struct Report {
    /// Excel のファイルに入れられなかったもの
    pub lost: Vec<String>,
}

/// 保存する。`active` は開いたときに表示するシート。
pub fn save(
    ctx: &Context,
    book: &Workbook,
    active: usize,
    path: &Path,
    progress: Progress<'_>,
) -> io::Result<Report> {
    let tmp = path.with_extension("yysheet-xlsx.tmp");
    let tidy = {
        let mut b = book.clone();
        b.tidy_slicers();
        b
    };
    let book = &tidy;
    let r = save_to(ctx, book, active, &tmp, progress)
        .and_then(|r| std::fs::rename(&tmp, path).map(|()| r));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// Excel で使えるシートの名前にする（31 文字まで・使えない文字を除く・重ならない）。
fn sheet_names(book: &Workbook) -> Vec<Arc<str>> {
    let mut out: Vec<Arc<str>> = Vec::new();
    for (i, s) in book.sheets.iter().enumerate() {
        let mut n: String = s
            .name
            .chars()
            .map(|c| match c {
                ':' | '\\' | '/' | '?' | '*' | '[' | ']' => '_',
                c if (c as u32) < 32 => '_',
                c => c,
            })
            .collect();
        n = n.trim_matches('\'').to_owned();
        if n.is_empty() {
            n = format!("Sheet{}", i + 1);
        }
        let cut = |s: &str, max: usize| -> String {
            let mut len = 0;
            s.chars()
                .take_while(|c| {
                    len += c.len_utf16();
                    len <= max
                })
                .collect()
        };
        let mut name = cut(&n, 31);
        let mut k = 2;
        while out.iter().any(|o| yy_formula::eq_text(o, &name))
            || name.eq_ignore_ascii_case("history")
        {
            let tail = format!("_{k}");
            name = cut(&n, 31 - tail.len()) + &tail;
            k += 1;
        }
        out.push(name.into());
    }
    out
}

/// 書いている間の状態。
struct Saver<'a> {
    ctx: &'a Context,
    book: &'a Workbook,
    names: Vec<Arc<str>>,
    renamed: bool,
    styles: styles::Writer,
    strings: Strings,
    /// 書いているシートのふりがな
    rubies: Arc<Rubies>,
    /// 書いているシートの番号と、文字ごとの書式
    sheet: usize,
    rich: Arc<Riches>,
    font: Arc<BaseFont>,
    lost: Lost,
    /// 書いているシートの関連
    rels: Rels,
    slots: Slots,
    dynamic: bool,
    done: u64,
    total: u64,
    progress: Progress<'a>,
}

#[derive(Default)]
struct Strings {
    index: HashMap<Arc<str>, u32>,
    /// ふりがなのある文字列
    rubies: HashMap<Arc<Ruby>, u32>,
    /// 文字ごとの書式のある文字列（書いた形 → 番号）
    rich: HashMap<String, u32>,
    xml: String,
    used: u64,
}

impl Strings {
    fn len(&self) -> usize {
        self.index.len() + self.rubies.len() + self.rich.len()
    }

    /// 文字ごとの書式のある文字列（`<si>` の中身）の番号。
    fn styled(&mut self, body: String) -> Option<u32> {
        if let Some(i) = self.rich.get(&body) {
            self.used += 1;
            return Some(*i);
        }
        if self.len() >= MAX_SHARED_COUNT || self.xml.len() >= MAX_SHARED {
            return None;
        }
        let i = self.len() as u32;
        let _ = write!(self.xml, "<si>{body}</si>");
        self.rich.insert(body, i);
        self.used += 1;
        Some(i)
    }

    fn id(&mut self, s: &Arc<str>, ruby: Option<(&Arc<Ruby>, usize)>) -> Option<u32> {
        let found = match ruby {
            Some((r, _)) => self.rubies.get(r),
            None => self.index.get(s),
        };
        if let Some(i) = found {
            self.used += 1;
            return Some(*i);
        }
        if self.len() >= MAX_SHARED_COUNT || self.xml.len() >= MAX_SHARED {
            return None;
        }
        let i = self.len() as u32;
        match ruby {
            Some((r, _)) => self.rubies.insert(r.clone(), i),
            None => self.index.insert(s.clone(), i),
        };
        self.xml.push_str("<si>");
        text_element(s, &mut self.xml);
        if let Some((r, f)) = ruby {
            ruby_element(r, f, &mut self.xml);
        }
        self.xml.push_str("</si>");
        self.used += 1;
        Some(i)
    }
}

/// 文字ごとの書式のある文字列の中身。`cell` はセルの書式。
pub(super) fn rich_element(r: &Rich, cell: &Style, base: &BaseFont) -> String {
    let mut o = String::new();
    // 始まる位置（UTF-16 の数）をバイトの位置にする
    let mut at = Vec::with_capacity(r.runs.len() + 1);
    let (mut unit, mut chars) = (0u32, r.text.char_indices().peekable());
    for run in &r.runs {
        while unit < run.0
            && let Some((_, c)) = chars.next()
        {
            unit += c.len_utf16() as u32;
        }
        at.push(chars.peek().map_or(r.text.len(), |c| c.0));
    }
    at.push(r.text.len());
    let first = at[0];
    if first > 0 {
        o.push_str("<r>");
        text_element(&r.text[..first], &mut o);
        o.push_str("</r>");
    }
    for (w, (_, style)) in at.windows(2).zip(&r.runs) {
        if w[0] >= w[1] {
            continue;
        }
        o.push_str("<r>");
        // 途中の区切りは、セルの書式のままでも書く（書かないと標準の書式になる）
        if style.is_some() || w[0] > 0 {
            let mut full = cell.clone();
            if let Some(s) = style {
                full.apply(s);
            }
            let _ = write!(
                o,
                "<rPr>{}</rPr>",
                styles::font_xml(&full, base, true, "rFont")
            );
        }
        text_element(&r.text[w[0]..w[1]], &mut o);
        o.push_str("</r>");
    }
    o
}

/// `<rPh>`・`<phoneticPr>`（`font` はフォントの番号）。
fn ruby_element(r: &Ruby, font: usize, o: &mut String) {
    for (a, b, read) in &r.runs {
        let _ = write!(o, "<rPh sb=\"{a}\" eb=\"{b}\">");
        text_element(read, o);
        o.push_str("</rPh>");
    }
    let kind = match r.kind {
        Kind::Katakana => "",
        Kind::Half => " type=\"halfwidthKatakana\"",
        Kind::Hiragana => " type=\"Hiragana\"",
        Kind::Plain => " type=\"noConversion\"",
    };
    let align = match r.look.align {
        Align::Left => "",
        Align::Free => " alignment=\"noControl\"",
        Align::Center => " alignment=\"center\"",
        Align::Spread => " alignment=\"distributed\"",
    };
    let _ = write!(o, "<phoneticPr fontId=\"{font}\"{kind}{align}/>");
}

/// `<t>`。端の空白・改行が消えないようにする。
fn text_element(s: &str, o: &mut String) {
    let keep =
        s.starts_with(char::is_whitespace) || s.ends_with(char::is_whitespace) || s.contains('\n');
    o.push_str(if keep {
        "<t xml:space=\"preserve\">"
    } else {
        "<t>"
    });
    escape(s, true, o);
    o.push_str("</t>");
}

fn save_to(
    ctx: &Context,
    book: &Workbook,
    active: usize,
    path: &Path,
    progress: Progress<'_>,
) -> io::Result<Report> {
    for s in &book.sheets {
        let (rows, cols) = s.source_extent();
        if rows > MAX_ROWS || cols > MAX_COLS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "シート「{}」は Excel に保存できる大きさ（1,048,576 行・16,384 列）を超えています（{rows} 行・{cols} 列）。.yys か CSV で保存してください",
                    s.name
                ),
            ));
        }
    }
    let synced = crate::qtable::synced(book);
    let book = synced.as_ref().unwrap_or(book);
    let names = sheet_names(book);
    let renamed = names.iter().zip(&book.sheets).any(|(n, s)| **n != *s.name);
    let extents: Vec<u64> = book.sheets.iter().map(last_row).collect();
    // 標準のフォントとテーマはブックに 1 つ
    let font = book
        .sheets
        .iter()
        .find_map(|s| s.base.as_ref())
        .map_or_else(Arc::default, |b| b.font.clone());
    let mut w = Saver {
        ctx,
        book,
        names,
        renamed,
        styles: styles::Writer::new(font.clone()),
        strings: Strings::default(),
        rubies: Arc::default(),
        sheet: 0,
        rich: Arc::default(),
        font: font.clone(),
        lost: Lost::default(),
        rels: Rels::default(),
        slots: Slots::default(),
        dynamic: false,
        done: 0,
        total: extents.iter().sum::<u64>().max(1),
        progress,
    };
    for l in book.table_looks.iter() {
        w.styles.table_look(l);
    }
    if renamed {
        w.lost
            .add("シートの名前（Excel で使えない文字・長さを直しました）");
    }
    let mut out = Out::new(ZipWriter::new(File::create(path)?));
    let mut people = notes::People::default();
    let mut drawings = 0;
    let mut charts = 0;
    let mut queries = 0;
    let mut tables = TableIds::new(book);
    let mut blocks = notes::Blocks::new(book);
    let mut pivots = 0;
    for (i, s) in book.sheets.iter().enumerate() {
        let n = i + 1;
        let x = &s.extra;
        // シートの関連。番号をシートの XML に書くので、先に決める
        w.rels = Rels::default();
        w.slots = Slots::default();
        if has_drawing(s) {
            drawings += 1;
            let to = format!("../drawings/drawing{drawings}.xml");
            w.slots.drawing = Some(w.rels.add("drawing", &to, false));
        }
        for d in s.tables.iter() {
            let id = tables.next(d.id);
            let k = tables.count;
            let query = d.query.as_ref();
            let query = query.filter(|q| crate::qtable::alive(book, i, q, true));
            if query.is_none() && d.query.is_some() {
                w.lost
                    .add("データベースから読んだ表の設定（接続がありません）");
            }
            let ids = parts::column_ids(d);
            let query = query.map(|q| crate::qtable::for_table(q, d, &ids));
            let xml = w.table(i, d, id, &ids, query.as_ref().map(|q| &*q.1))?;
            if let Some((q, _)) = query {
                queries += 1;
                out.query(queries, &q)?;
                let mut own = Rels::default();
                own.add(
                    "queryTable",
                    &format!("../queryTables/queryTable{queries}.xml"),
                    false,
                );
                out.zip.add(
                    &format!("xl/tables/_rels/table{k}.xml.rels"),
                    relations_to(&own.0).as_bytes(),
                )?;
            }
            out.part(
                &format!("xl/tables/table{k}.xml"),
                "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml",
                xml.as_bytes(),
            )?;
            let id = w
                .rels
                .add("table", &format!("../tables/table{k}.xml"), false);
            w.slots.tables.push(id);
        }
        for q in &x.queries {
            if !crate::qtable::alive(book, i, q, false) {
                w.lost
                    .add("データベースから読んだ表の設定（接続がありません）");
                continue;
            }
            queries += 1;
            out.query(queries, q)?;
            let to = format!("../queryTables/queryTable{queries}.xml");
            w.rels.add("queryTable", &to, false);
        }
        let live = live_controls(s);
        if !x.notes.is_empty() {
            let (xml, thread) = notes::write(&x.notes, i, &mut people, &font);
            out.part(
                &format!("xl/comments{n}.xml"),
                "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml",
                xml.as_bytes(),
            )?;
            w.rels
                .add("comments", &format!("../comments{n}.xml"), false);
            if let Some(t) = thread {
                out.part(
                    &format!("xl/threadedComments/threadedComment{n}.xml"),
                    "application/vnd.ms-excel.threadedcomments+xml",
                    t.as_bytes(),
                )?;
                w.rels.add(
                    "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment",
                    &format!("../threadedComments/threadedComment{n}.xml"),
                    false,
                );
            }
        }
        // 枠だけの図形は、コントロールが残っているものだけを書く
        let shapes = x.vml.iter().filter(|v| live.contains(&v.0));
        let mut own = Rels::default();
        let shapes = shapes
            .map(|v| {
                let o = s.shapes.iter().find(|o| control_id(&o.xml) == Some(v.0));
                // 文字は、枠の図形で変える
                match o.and_then(|o| crate::ctlmake::sync_text(&v.1.xml, o)) {
                    Some(xml) => {
                        let links = v.1.links.clone();
                        own.frag(
                            &crate::extra::Frag {
                                xml: xml.into(),
                                links,
                            },
                            &mut out,
                        )
                    }
                    None => own.frag(&v.1, &mut out),
                }
            })
            .collect::<io::Result<Vec<_>>>()?;
        if !x.notes.is_empty() || !shapes.is_empty() {
            let kept: Vec<&str> = shapes.iter().map(String::as_str).collect();
            let part = format!("xl/drawings/vmlDrawing{n}.vml");
            out.zip
                .add(&part, notes::vml(&x.notes, &mut blocks, &kept).as_bytes())?;
            out.default_type(
                "vml",
                "application/vnd.openxmlformats-officedocument.vmlDrawing",
            );
            if !own.0.is_empty() {
                out.zip.add(
                    &format!("xl/drawings/_rels/vmlDrawing{n}.vml.rels"),
                    relations_to(&own.0).as_bytes(),
                )?;
            }
            let to = format!("../drawings/vmlDrawing{n}.vml");
            w.slots.legacy = Some(w.rels.add("vmlDrawing", &to, false));
        }
        for p in &x.pivots {
            let Some(k) = book.caches.iter().position(|c| c.id == p.cache) else {
                w.lost.add("ピボットテーブル");
                continue;
            };
            pivots += 1;
            let part = format!("xl/pivotTables/pivotTable{pivots}.xml");
            out.part(
                &part,
                "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotTable+xml",
                crate::pivot::bind_styles(&p.file_xml(), &mut w.styles).as_bytes(),
            )?;
            let mut own = Rels::default();
            let to = format!("../pivotCache/pivotCacheDefinition{}.xml", k + 1);
            own.add("pivotCacheDefinition", &to, false);
            out.zip.add(
                &format!("xl/pivotTables/_rels/pivotTable{pivots}.xml.rels"),
                relations_to(&own.0).as_bytes(),
            )?;
            let to = format!("../pivotTables/pivotTable{pivots}.xml");
            w.rels.add("pivotTable", &to, false);
        }
        for (l, slot) in [(&x.background, 0), (&x.head_images, 1)] {
            if let Some(l) = l {
                let (kind, to, external) = out.link(l)?;
                let id = w.rels.add(&kind, &to, external);
                match slot {
                    0 => w.slots.background = Some(id),
                    _ => w.slots.head_images = Some(id),
                }
            }
        }
        for e in &x.exts {
            let xml = w.rels.frag(e, &mut out)?;
            w.slots.exts.push(xml);
        }
        for c in x.controls.iter().filter(|c| live.contains(&c.id)) {
            out.apart();
            let xml = w.rels.frag(&c.frag, &mut out)?;
            let at = s.shapes.iter().find(|o| control_id(&o.xml) == Some(c.id));
            let xml = match at {
                Some(o) => place_control(&xml, s, o),
                None => xml,
            };
            let list = if c.ole {
                &mut w.slots.ole
            } else {
                &mut w.slots.controls
            };
            list.push(xml);
        }
        let kind = sheet_kind(s);
        out.zip.entry(&format!("xl/{kind}s/sheet{n}.xml"), |o| {
            if kind == "worksheet" {
                w.sheet(i, extents[i], i == active, o)
            } else {
                o.write_all(w.chart_sheet(i, i == active).as_bytes())
            }
        })?;
        let _ = write!(
            out.types,
            "<Override PartName=\"/xl/{kind}s/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.{kind}+xml\"/>"
        );
        if !w.rels.0.is_empty() {
            out.zip.add(
                &format!("xl/{kind}s/_rels/sheet{n}.xml.rels"),
                relations_to(&w.rels.0).as_bytes(),
            )?;
        }
        if !has_drawing(s) {
            continue;
        }
        let drawing = objects::drawing(s, &|f| w.reference(f));
        out.part(
            &format!("xl/drawings/drawing{drawings}.xml"),
            "application/vnd.openxmlformats-officedocument.drawing+xml",
            drawing.xml.as_bytes(),
        )?;
        let mut links = Rels::default();
        for c in &drawing.charts {
            charts += 1;
            let ex = c.kind.is_ex() || c.ex_other;
            let xml = draw::chart_xml(c, book, ctx, i, &|f| w.reference(f));
            let mut own = Rels::default();
            out.apart();
            for l in &c.links {
                let (kind, to, external) = out.link(l)?;
                own.add(&kind, &to, external);
            }
            // 系列の番号は、ブックの中で重ならないようにする
            let xml = xml.replace(
                "{00000000-0000-4000-8000-",
                &format!("{{{charts:08X}-0000-4000-8000-"),
            );
            if ex && c.links.iter().all(|l| !l.kind.ends_with("/chartStyle")) {
                for (name, kind, xml) in super::chartex::style_parts() {
                    let part = format!("xl/charts/{name}Ex{charts}.xml");
                    let ctype = format!("application/vnd.ms-office.{}+xml", kind.to_lowercase());
                    out.part(&part, &ctype, xml.as_bytes())?;
                    let kind =
                        format!("http://schemas.microsoft.com/office/2011/relationships/{kind}");
                    own.add(&kind, &format!("{name}Ex{charts}.xml"), false);
                }
            }
            let xml = objects::fill(&xml, crate::shape::REL, &|k| format!("rId{}", k + 1));
            let file = format!("chart{}{charts}.xml", if ex { "Ex" } else { "" });
            out.part(
                &format!("xl/charts/{file}"),
                if ex {
                    "application/vnd.ms-office.chartex+xml"
                } else {
                    "application/vnd.openxmlformats-officedocument.drawingml.chart+xml"
                },
                xml.as_bytes(),
            )?;
            if !own.0.is_empty() {
                out.zip.add(
                    &format!("xl/charts/_rels/{file}.rels"),
                    relations_to(&own.0).as_bytes(),
                )?;
            }
            let kind = if ex {
                "http://schemas.microsoft.com/office/2014/relationships/chartEx"
            } else {
                "chart"
            };
            links.add(kind, &format!("../charts/{file}"), false);
        }
        for (id, l) in &drawing.links {
            out.apart();
            let (kind, to, external) = out.link(l)?;
            links.0.push((id.clone(), kind, to, external));
        }
        out.zip.add(
            &format!("xl/drawings/_rels/drawing{drawings}.xml.rels"),
            relations_to(&links.0).as_bytes(),
        )?;
    }
    out.zip.entry("xl/sharedStrings.xml", |out| {
        write!(
            out,
            "{HEAD}<sst xmlns=\"{MAIN}\" count=\"{}\" uniqueCount=\"{}\">",
            w.strings.used,
            w.strings.len()
        )?;
        let xml = std::mem::take(&mut w.strings.xml);
        let xml = styles::link_theme(xml, &book.theme_colors);
        out.write_all(xml.as_bytes())?;
        out.write_all(b"</sst>")
    })?;
    // ブックの関連。番号を `workbook.xml` に書くので、先に決める
    let mut links = Rels::default();
    for (i, s) in book.sheets.iter().enumerate() {
        let kind = sheet_kind(s);
        links.add(kind, &format!("{kind}s/sheet{}.xml", i + 1), false);
    }
    let mut externals = Vec::new();
    for (k, l) in book.links.iter().filter(|l| !l.name.is_empty()).enumerate() {
        let k = k + 1;
        let to = format!("externalLinks/externalLink{k}.xml");
        externals.push(links.add("externalLink", &to, false));
        out.part(
            &format!("xl/externalLinks/externalLink{k}.xml"),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.externalLink+xml",
            parts::link_xml(l).as_bytes(),
        )?;
        let mut own = Rels::default();
        let kind = match &l.raw {
            Some(_) if l.target.is_empty() => continue,
            Some(_) => "oleObject",
            None => "externalLinkPath",
        };
        own.add(kind, &l.target, true);
        out.zip.add(
            &format!("xl/externalLinks/_rels/externalLink{k}.xml.rels"),
            relations_to(&own.0).as_bytes(),
        )?;
    }
    links.add("styles", "styles.xml", false);
    links.add("sharedStrings", "sharedStrings.xml", false);
    links.add("theme", "theme/theme1.xml", false);
    if w.dynamic {
        links.add("sheetMetadata", "metadata.xml", false);
        out.part(
            "xl/metadata.xml",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml",
            METADATA.as_bytes(),
        )?;
    }
    if let Some(p) = people.xml() {
        out.part(
            "xl/persons/person.xml",
            "application/vnd.ms-excel.person+xml",
            p.as_bytes(),
        )?;
        links.add(
            "http://schemas.microsoft.com/office/2017/10/relationships/person",
            "persons/person.xml",
            false,
        );
    }
    let mut caches = Vec::new();
    for (k, c) in book.caches.iter().enumerate() {
        let file = format!("pivotCache/pivotCacheDefinition{}.xml", k + 1);
        let mut own = Rels::default();
        let xml = own.frag(&c.def, &mut out)?;
        let xml = crate::pivot::bind_styles(&xml, &mut w.styles);
        out.part(
            &format!("xl/{file}"),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheDefinition+xml",
            format!("{HEAD}{xml}").as_bytes(),
        )?;
        if !own.0.is_empty() {
            out.zip.add(
                &format!("xl/pivotCache/_rels/pivotCacheDefinition{}.xml.rels", k + 1),
                relations_to(&own.0).as_bytes(),
            )?;
        }
        caches.push((c.id, links.add("pivotCacheDefinition", &file, false)));
    }
    let exts = book
        .exts
        .iter()
        .map(|e| links.frag(e, &mut out))
        .collect::<io::Result<String>>()?;
    let exts = match &book.outside {
        Some(f) => exts + &links.frag(f, &mut out)?,
        None => exts,
    };
    let xml = w.workbook(active, &externals, &caches, &exts);
    out.zip.add("xl/workbook.xml", xml.as_bytes())?;
    out.zip.add(
        "xl/_rels/workbook.xml.rels",
        relations_to(&links.0).as_bytes(),
    )?;
    let looks = styles::link_theme(w.styles.finish(), &book.theme_colors);
    out.zip.add("xl/styles.xml", looks.as_bytes())?;
    if font.theme.is_empty() {
        out.zip.add("xl/theme/theme1.xml", theme().as_bytes())?;
    } else {
        out.zip.add("xl/theme/theme1.xml", font.theme.as_bytes())?;
    }
    let mut root = Rels::default();
    root.add("officeDocument", "xl/workbook.xml", false);
    out.zip
        .add("_rels/.rels", relations_to(&root.0).as_bytes())?;
    let content = format!(
        "{HEAD}<Types xmlns=\"{PKG}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>{}<Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/><Override PartName=\"/xl/theme/theme1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/><Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml\"/></Types>",
        out.types
    );
    out.zip.add("[Content_Types].xml", content.as_bytes())?;
    out.zip.finish()?;
    Ok(Report {
        lost: w.lost.texts(),
    })
}

/// シートの部品の種類。
fn sheet_kind(s: &Sheet) -> &'static str {
    if s.extra.is_chart_sheet(s) {
        "chartsheet"
    } else {
        "worksheet"
    }
}

/// 関連の一覧（番号・種類・場所・ブックの外か）。
pub(super) fn relations_to(list: &[(String, String, String, bool)]) -> String {
    let mut o = format!("{HEAD}<Relationships xmlns=\"{PKG}/relationships\">");
    for (id, kind, target, external) in list {
        let kind = if kind.contains("://") {
            kind.clone()
        } else {
            format!("{REL}/{kind}")
        };
        let _ = write!(
            o,
            "<Relationship Id=\"{}\" Type=\"{}\" Target=\"{}\"{}/>",
            esc(id),
            esc(&kind),
            esc(target),
            if *external {
                " TargetMode=\"External\""
            } else {
                ""
            }
        );
    }
    o.push_str("</Relationships>");
    o
}

/// テーブルの番号（スライサーが指すので、元の番号を残す）。
struct TableIds {
    used: std::collections::HashSet<u32>,
    kept: std::collections::HashSet<u32>,
    count: usize,
}

impl TableIds {
    fn new(book: &Workbook) -> TableIds {
        let ids = book
            .sheets
            .iter()
            .flat_map(|s| s.tables.iter())
            .map(|t| t.id);
        TableIds {
            used: Default::default(),
            kept: ids.collect(),
            count: 0,
        }
    }

    fn next(&mut self, id: u32) -> u32 {
        self.count += 1;
        if id > 0 && self.used.insert(id) {
            return id;
        }
        let mut k = 1;
        while self.kept.contains(&k) || !self.used.insert(k) {
            k += 1;
        }
        k
    }
}

/// シートの XML に書く関連の番号など。
#[derive(Default)]
struct Slots {
    drawing: Option<String>,
    legacy: Option<String>,
    head_images: Option<String>,
    background: Option<String>,
    tables: Vec<String>,
    controls: Vec<String>,
    ole: Vec<String>,
    exts: Vec<String>,
}

/// コントロールの枠の図形の、コントロールの番号。
pub(crate) fn control_id(xml: &str) -> Option<u32> {
    let i = xml.find("compatExt ")?;
    super::kept::spid(&xml[i..i + xml[i..].find('>')?])
}

/// 枠の図形が残っているコントロール（図形を持たないものも）。
fn live_controls(s: &Sheet) -> std::collections::HashSet<u32> {
    let shapes = s.shapes.iter().filter_map(|o| control_id(&o.xml));
    let shapes: std::collections::HashSet<u32> = shapes.collect();
    let all = s.extra.controls.iter().map(|c| c.id);
    let all = all.chain(s.extra.vml.iter().map(|v| v.0));
    all.filter(|id| shapes.contains(id) || s.extra.loose.contains(id))
        .collect()
}

/// コントロールの位置（`<anchor>`）を、枠の図形に合わせる。
fn place_control(xml: &str, s: &Sheet, o: &crate::shape::Object) -> String {
    let mut out = xml.to_owned();
    for (n, p) in [("from", &o.from), ("to", &o.to)] {
        let (open, close) = (format!("<{n}>"), format!("</{n}>"));
        if let (Some(i), Some(j)) = (out.find(&open), out.find(&close)) {
            let body = format!("{open}{}", objects::corner_xml(s, p));
            out.replace_range(i..j, &body);
        }
    }
    out
}

/// スピルする式（動的配列）の印。
const METADATA: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<metadata xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:xda=\"http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray\"><metadataTypes count=\"1\"><metadataType name=\"XLDAPR\" minSupportedVersion=\"120000\" copy=\"1\" pasteAll=\"1\" pasteValues=\"1\" merge=\"1\" splitFirst=\"1\" rowColShift=\"1\" clearFormats=\"1\" clearComments=\"1\" assign=\"1\" coerce=\"1\" cellMeta=\"1\"/></metadataTypes><futureMetadata name=\"XLDAPR\" count=\"1\"><bk><extLst><ext uri=\"{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}\"><xda:dynamicArrayProperties fDynamic=\"1\" fCollapsed=\"0\"/></ext></extLst></bk></futureMetadata><cellMetadata count=\"1\"><bk><rc t=\"1\" v=\"0\"/></bk></cellMetadata></metadata>";

/// テーマ（色と書体だけの最小のもの）。
fn theme() -> String {
    let c = styles::Theme::default().0;
    let mut colors = String::new();
    for (n, c) in [
        "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5",
        "accent6", "hlink", "folHlink",
    ]
    .iter()
    .zip(c)
    {
        let _ = write!(colors, "<a:{n}><a:srgbClr val=\"{c:06X}\"/></a:{n}>");
    }
    let font = |n: &str| {
        format!(
            "<a:{n}><a:latin typeface=\"游ゴシック\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:{n}>"
        )
    };
    let fill = "<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>";
    let lines = [6350, 12_700, 19_050].map(|w| format!("<a:ln w=\"{w}\">{fill}</a:ln>"));
    let lines = lines.concat();
    let effect = "<a:effectStyle><a:effectLst/></a:effectStyle>";
    format!(
        "{HEAD}<a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"Office\"><a:themeElements><a:clrScheme name=\"Office\">{colors}</a:clrScheme><a:fontScheme name=\"Office\">{}{}</a:fontScheme><a:fmtScheme name=\"Office\"><a:fillStyleLst>{fill}{fill}{fill}</a:fillStyleLst><a:lnStyleLst>{lines}</a:lnStyleLst><a:effectStyleLst>{effect}{effect}{effect}</a:effectStyleLst><a:bgFillStyleLst>{fill}{fill}{fill}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>",
        font("majorFont"),
        font("minorFont")
    )
}

/// 書く最後の行の次。
fn last_row(s: &Sheet) -> u64 {
    let mut n = s.source_extent().0;
    if let Some((r, _)) = s.row_heights.last_key_value() {
        n = n.max(r + 1);
    }
    for (a, b) in s.hidden_rows.iter().chain(s.filtered_rows.iter()) {
        // 下の端まで続く非表示は、行の既定として書く
        n = n.max(if b < MAX_ROWS - 1 { b + 1 } else { a });
    }
    for l in s.styles.layers().iter() {
        // 下の端まで続く層は列の既定になるので、その上の行だけを書く
        n = n.max(if l.rect.bottom < MAX_ROWS - 1 {
            l.rect.bottom + 1
        } else {
            l.rect.top
        });
    }
    if let Some(l) = s.extra.row_levels.0.last() {
        // 閉じたグループの印は、次の行に付く
        n = n.max(l.1 + 2);
    }
    n.min(MAX_ROWS)
}

/// 下の端まで続く非表示の行の始め。
fn hidden_tail(s: &Sheet) -> Option<u64> {
    s.hidden_rows.find(MAX_ROWS - 1).map(|r| r.0)
}

/// 計算の機能の印。これがないブックは、Excel が古い版のものと見て開いたときに計算し直す。
const CALC_FEATURES: &str = concat!(
    "<ext uri=\"{B58B0392-4F1F-4190-BB64-5DF3571DCE5F}\" ",
    "xmlns:xcalcf=\"http://schemas.microsoft.com/office/spreadsheetml/2018/calcfeatures\">",
    "<xcalcf:calcFeatures>",
    "<xcalcf:feature name=\"microsoft.com:RD\"/>",
    "<xcalcf:feature name=\"microsoft.com:Single\"/>",
    "<xcalcf:feature name=\"microsoft.com:FV\"/>",
    "<xcalcf:feature name=\"microsoft.com:CNMTM\"/>",
    "<xcalcf:feature name=\"microsoft.com:LET_WF\"/>",
    "<xcalcf:feature name=\"microsoft.com:LAMBDA_WF\"/>",
    "<xcalcf:feature name=\"microsoft.com:ARRAYTEXT_WF\"/>",
    "</xcalcf:calcFeatures></ext>"
);

/// 書く式。
struct FormulaOut {
    /// `<f>` の全体
    xml: String,
    array: bool,
}

struct CellOut {
    col: u32,
    /// 同じセルの優先順（小さいものが勝つ）
    rank: u8,
    value: Value,
    formula: Option<FormulaOut>,
}

/// 同じ書式が続く行（列の区切りと書式の番号）。
struct Band {
    end: u64,
    row: Option<u32>,
    /// （始め, 終わり, 番号）。列（行）の既定と違うところだけ
    segs: Vec<(u32, u32, u32)>,
}

/// シートの書式を、行の帯ごとに求める。
struct Bands<'a> {
    layers: crate::style::Layers<'a>,
    /// 層の始まる行の順の番号
    order: Vec<usize>,
    next: usize,
    /// 今の行にかかる層（付けた順）
    live: Vec<usize>,
    stops: Vec<u64>,
    /// 列の既定の書式
    cols: Vec<(u32, u32, u32)>,
}

const LAST_COL: u32 = MAX_COLS - 1;

/// 層の並びから、列の区切りごとの書式。
fn segments(layers: &[&Layer]) -> Vec<(u32, u32, Style)> {
    let mut cuts = vec![0u32, MAX_COLS];
    for l in layers {
        cuts.push(l.rect.left.min(MAX_COLS));
        cuts.push(l.rect.right.min(LAST_COL) + 1);
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut out: Vec<(u32, u32, Style)> = Vec::new();
    for w in cuts.windows(2) {
        let mut s = Style::default();
        for l in layers {
            if (l.rect.left..=l.rect.right).contains(&w[0]) {
                if l.clear {
                    s = Style::default();
                }
                s.apply(&l.style);
            }
        }
        match out.last_mut() {
            Some(o) if o.2 == s => o.1 = w[1] - 1,
            _ => out.push((w[0], w[1] - 1, s)),
        }
    }
    out
}

fn style_in(segs: &[(u32, u32, u32)], c: u32) -> u32 {
    let i = segs.partition_point(|s| s.1 < c);
    segs.get(i).filter(|s| s.0 <= c).map_or(0, |s| s.2)
}

impl<'a> Bands<'a> {
    fn new(s: &'a Sheet, w: &mut styles::Writer) -> Bands<'a> {
        let layers = s.styles.layers();
        let mut order: Vec<usize> = (0..layers.len()).collect();
        order.sort_by_key(|&i| layers[i].rect.top);
        let mut stops: Vec<u64> = layers
            .iter()
            .flat_map(|l| [l.rect.top, l.rect.bottom.saturating_add(1)])
            .filter(|&r| r < MAX_ROWS)
            .collect();
        stops.push(MAX_ROWS);
        stops.sort_unstable();
        stops.dedup();
        // 下の端まで続く層が、列の既定になる
        let open: Vec<&Layer> = layers
            .iter()
            .filter(|l| l.rect.bottom >= MAX_ROWS - 1)
            .collect();
        let cols = segments(&open)
            .into_iter()
            .map(|(a, b, s)| (a, b, w.id(&s)))
            .collect();
        Bands {
            layers,
            order,
            next: 0,
            live: Vec::new(),
            stops,
            cols,
        }
    }

    /// `row` から始まる帯。`row` は前より大きいこと。
    fn at(&mut self, row: u64, w: &mut styles::Writer) -> Band {
        let i = self.stops.partition_point(|&s| s <= row);
        let end = self.stops.get(i).copied().unwrap_or(MAX_ROWS);
        while let Some(&k) = self.order.get(self.next) {
            if self.layers[k].rect.top > row {
                break;
            }
            self.live.push(k);
            self.next += 1;
        }
        let layers = self.layers;
        self.live.retain(|&k| layers[k].rect.bottom >= row);
        self.live.sort_unstable();
        let live: Vec<&Layer> = self.live.iter().map(|&k| &layers[k]).collect();
        let segs: Vec<(u32, u32, u32)> = segments(&live)
            .into_iter()
            .map(|(a, b, s)| (a, b, w.id(&s)))
            .collect();
        // 右の端まで同じ書式が列の既定と違うなら、行全体の書式とみなす
        let far = segs.last().map_or(0, |s| s.2);
        let row = (far != style_in(&self.cols, LAST_COL)).then_some(far);
        let mut out = Vec::new();
        for &(a, b, id) in &segs {
            match row {
                Some(r) if r == id => {}
                Some(_) => out.push((a, b, id)),
                None => {
                    // 列の既定の区切りで分ける
                    for &(c0, c1, base) in &self.cols {
                        let (lo, hi) = (a.max(c0), b.min(c1));
                        if lo <= hi && base != id {
                            out.push((lo, hi, id));
                        }
                    }
                }
            }
        }
        Band {
            end,
            row,
            segs: out,
        }
    }
}

/// 1 度に読む行の数。
fn block_rows(cols: u32) -> u64 {
    (1_000_000 / u64::from(cols.max(1))).clamp(16, 4096)
}

impl Saver<'_> {
    /// ほかのブックの名前を番号（`[1]Sheet1!A1`）に、なくなったテーブル・列の参照を `#REF!` にする。
    /// 計算できない式（`kept`）では、`#REF!` にせず値だけを残す。
    fn linked(&self, e: &Expr, kept: bool) -> Result<Expr, yy_formula::FileError> {
        let missing = std::cell::Cell::new(false);
        if let Expr::Opaque(t) = e {
            // 解釈できない式の中の番号は直せない。リンクがそろっているときだけ、そのまま書く
            let links = &self.book.links;
            let all = !links.is_empty() && links.iter().all(|l| !l.name.is_empty());
            return if t.contains('[') && !all {
                Err(yy_formula::FileError::Missing)
            } else {
                Ok(e.clone())
            };
        }
        let own = |n: &str| {
            self.book
                .sheets
                .iter()
                .any(|s| yy_formula::eq_text(&s.name, n))
        };
        let e = crate::links::rename_books(e, &own, &|n| {
            let k = self
                .book
                .links
                .iter()
                .filter(|l| !l.name.is_empty())
                .position(|l| yy_formula::eq_text(&l.name, n));
            match k {
                Some(k) => Some(Some((k + 1).to_string().into())),
                None => {
                    missing.set(true);
                    None
                }
            }
        });
        if missing.get() {
            return Err(yy_formula::FileError::Missing);
        }
        let e = yy_formula::map_tables(&e, &|e| match e {
            Expr::Table(r) => {
                let t = &find_table(self.book, r.table.as_deref()?)
                    .filter(|(_, d)| d.table.area_of(r, None).is_ok());
                if t.is_none() {
                    missing.set(true);
                    return Some(Expr::Err(yy_formula::Error::Ref));
                }
                None
            }
            Expr::Name(n) => find_table(self.book, n)
                .map(|(_, d)| Expr::Table(Arc::new(yy_formula::TableRef::data(&d.table.name)))),
            _ => None,
        });
        if kept && missing.get() {
            return Err(yy_formula::FileError::Missing);
        }
        Ok(e)
    }

    /// テーブルの部品。
    fn table(
        &mut self,
        si: usize,
        d: &TableDef,
        id: u32,
        ids: &[u32],
        fields: Option<&[u32]>,
    ) -> io::Result<String> {
        let s = &self.book.sheets[si];
        let t = &d.table;
        let mut totals = Vec::new();
        for c in t.c0..=t.c1() {
            totals.push(if !t.totals {
                parts::Total::None
            } else if let Some(f) = s.formulas.cells.get(&(t.r1, c)) {
                self.text(f, false)
                    .map_or(parts::Total::None, parts::Total::Formula)
            } else {
                match s.get_source(self.ctx, t.r1, c)? {
                    Value::Text(x) if !x.is_empty() => parts::Total::Label(x),
                    _ => parts::Total::None,
                }
            });
        }
        let formulas: Vec<Option<String>> = d
            .info
            .iter()
            .map(|c| self.text(c.formula.as_ref()?, false).ok())
            .collect();
        let looks = &mut self.styles;
        let mut dxf = |s: &Style| Some(looks.dxf(s, &[None; 2]));
        Ok(parts::table_xml(
            d, id, ids, fields, &totals, &formulas, &mut dxf,
        ))
    }

    /// 式を、シートの名前を直してファイルの書き方にする。
    fn text(&self, f: &Formula, array: bool) -> Result<String, yy_formula::FileError> {
        let known = |n: &str| {
            let hit = |x: &crate::formula::Name| yy_formula::eq_text(&x.name, n);
            find_table(self.book, n).is_some()
                || self.book.names.iter().any(hit)
                || self.book.sheets.iter().any(|s| s.names.iter().any(hit))
        };
        let expr = self.linked(&f.expr, f.kept.is_some())?;
        if !self.renamed {
            return yy_formula::for_file(&expr, array, &known);
        }
        let map = |n: &str| {
            self.book
                .sheets
                .iter()
                .position(|s| yy_formula::eq_text(&s.name, n))
                .map(|i| self.names[i].clone())
                .or_else(|| n.starts_with('[').then(|| n.into()))
        };
        yy_formula::for_file(&yy_formula::rename_sheets(&expr, &map), array, &known)
    }

    fn reference(&self, f: &Formula) -> String {
        self.text(f, false)
            .unwrap_or_else(|_| f.text.trim_start_matches('=').to_owned())
    }

    fn workbook(
        &mut self,
        active: usize,
        externals: &[String],
        caches: &[(u32, String)],
        exts: &str,
    ) -> String {
        let mut o = format!("{HEAD}<workbook xmlns=\"{MAIN}\" xmlns:r=\"{REL}\">");
        // 版と `calcPr`・`calcFeatures` がそろっていると、Excel は書いた値をそのまま使う
        o.push_str(
            "<fileVersion appName=\"xl\" lastEdited=\"7\" lowestEdited=\"7\" rupBuild=\"30625\"/>",
        );
        // defaultThemeVersion は書かない（古い版を書くと、Excel がファイルのテーマを捨てて置き換える）
        o.push_str("<workbookPr");
        if self.book.date_system == DateSystem::D1904 {
            o.push_str(" date1904=\"1\"");
        }
        let _ = write!(
            o,
            "/>{}<bookViews><workbookView activeTab=\"{}\"/></bookViews><sheets>",
            self.book
                .protect
                .as_ref()
                .map_or(String::new(), |p| extra::book_protect_xml(p)),
            active.min(self.book.sheets.len().saturating_sub(1))
        );
        // シートの番号はスライサーが指すので、元の番号を残す
        let mut used = std::collections::HashSet::new();
        let old: Vec<u32> = self.book.sheets.iter().map(|s| s.extra.id).collect();
        for (i, n) in self.names.iter().enumerate() {
            let mut id = old[i];
            if id == 0 || !used.insert(id) {
                id = 1;
                while old.contains(&id) || !used.insert(id) {
                    id += 1;
                }
            }
            let _ = write!(o, "<sheet name=\"{}\" sheetId=\"{id}\"", esc(n));
            match self.book.sheets[i].extra.state {
                State::Shown => {}
                State::Hidden => o.push_str(" state=\"hidden\""),
                State::VeryHidden => o.push_str(" state=\"veryHidden\""),
            }
            let _ = write!(o, " r:id=\"rId{}\"/>", i + 1);
        }
        o.push_str("</sheets>");
        if !externals.is_empty() {
            o.push_str("<externalReferences>");
            for id in externals {
                let _ = write!(o, "<externalReference r:id=\"{id}\"/>");
            }
            o.push_str("</externalReferences>");
        }
        let mut names = String::new();
        let lists = std::iter::once((None, &self.book.names)).chain(
            self.book
                .sheets
                .iter()
                .enumerate()
                .map(|(i, s)| (Some(i), &s.names)),
        );
        let mut lost = 0;
        for (sheet, list) in lists {
            for n in list.iter() {
                let Ok(t) = self.text(&n.formula, false) else {
                    lost += 1;
                    continue;
                };
                let _ = write!(names, "<definedName name=\"{}\"", esc(&n.name));
                if let Some(i) = sheet {
                    let _ = write!(names, " localSheetId=\"{i}\"");
                }
                if n.hidden {
                    names.push_str(" hidden=\"1\"");
                }
                let _ = write!(names, ">{}</definedName>", esc(&t));
            }
        }
        for (i, s) in self.book.sheets.iter().enumerate() {
            let x = &s.extra;
            let [area, titles] = extra::print_names(&x.print, &self.names[i]);
            let own = crate::extra::Print {
                area: x.filter.iter().map(|f| f.area).collect(),
                ..Default::default()
            };
            let [filter, _] = extra::print_names(&own, &self.names[i]);
            for (n, hidden, v) in [
                ("_FilterDatabase", " hidden=\"1\"", filter),
                ("Print_Area", "", area),
                ("Print_Titles", "", titles),
            ] {
                if let Some(v) = v {
                    let _ = write!(
                        names,
                        "<definedName name=\"_xlnm.{n}\" localSheetId=\"{i}\"{hidden}>{}</definedName>",
                        esc(&v)
                    );
                }
            }
        }
        // スライサーのもとの一覧には、同じ名前の定義が要る（ないと Excel が開けない）
        for n in self.book.slicer_caches() {
            let _ = write!(
                names,
                "<definedName name=\"{}\">#N/A</definedName>",
                esc(&n)
            );
        }
        self.lost.add_n("定義された名前の一部", lost);
        if !names.is_empty() {
            let _ = write!(o, "<definedNames>{names}</definedNames>");
        }
        // ほかのブックを使うブックは、書いた値のまま開いてもらう。計算し直すと、閉じているブックの範囲を使う
        // `SUMIFS` などが、リンクを更新するまでエラーになる
        o.push_str("<calcPr calcId=\"191029\"");
        if externals.is_empty() {
            o.push_str(" fullCalcOnLoad=\"1\"");
        }
        if let Some(i) = self.book.iterate {
            if i.on {
                o.push_str(" iterate=\"1\"");
            }
            let _ = write!(
                o,
                " iterateCount=\"{}\" iterateDelta=\"{}\"",
                i.count, i.change
            );
        }
        o.push_str("/>");
        if !caches.is_empty() {
            o.push_str("<pivotCaches>");
            for (id, rel) in caches {
                let _ = write!(o, "<pivotCache cacheId=\"{id}\" r:id=\"{rel}\"/>");
            }
            o.push_str("</pivotCaches>");
        }
        let _ = write!(o, "<extLst>{exts}{CALC_FEATURES}</extLst>");
        o.push_str("</workbook>");
        o
    }

    /// グラフだけのシート。
    fn chart_sheet(&mut self, i: usize, active: bool) -> String {
        let s = &self.book.sheets[i];
        let mut o = format!("{HEAD}<chartsheet xmlns=\"{MAIN}\" xmlns:r=\"{REL}\"><sheetPr>");
        if let Some(c) = s.tab {
            let _ = write!(o, "<tabColor rgb=\"FF{c:06X}\"/>");
        }
        o.push_str("</sheetPr><sheetViews><sheetView");
        if active {
            o.push_str(" tabSelected=\"1\"");
        }
        o.push_str(" zoomToFit=\"1\" workbookViewId=\"0\"/></sheetViews>");
        let p = &s.extra.print;
        let [l, r, t, b, h, f] = p.margins.unwrap_or([0.7, 0.7, 0.75, 0.75, 0.3, 0.3]);
        let _ = write!(
            o,
            "<pageMargins left=\"{l}\" right=\"{r}\" top=\"{t}\" bottom=\"{b}\" header=\"{h}\" footer=\"{f}\"/><pageSetup"
        );
        if p.paper > 0 {
            let _ = write!(o, " paperSize=\"{}\"", p.paper);
        }
        let way = if p.landscape { "landscape" } else { "portrait" };
        let _ = write!(o, " orientation=\"{way}\"/>");
        o.push_str(&extra::heads_xml(p));
        if let Some(d) = &self.slots.drawing {
            let _ = write!(o, "<drawing r:id=\"{d}\"/>");
        }
        o.push_str("</chartsheet>");
        styles::link_theme(o, &self.book.theme_colors)
    }

    fn sheet(
        &mut self,
        i: usize,
        rows: u64,
        active: bool,
        out: &mut EntryWriter<'_>,
    ) -> io::Result<()> {
        let s = &self.book.sheets[i];
        let mut bands = Bands::new(s, &mut self.styles);
        let mut o = format!(
            "{HEAD}<worksheet xmlns=\"{MAIN}\" xmlns:r=\"{REL}\" xmlns:mc=\"{MC}\" mc:Ignorable=\"x14\" xmlns:x14=\"{}\" xmlns:xdr=\"{XDR}\">",
            cond::X14
        );
        let mut looks = std::mem::replace(&mut self.styles, styles::Writer::new(self.font.clone()));
        let mut rels = std::mem::take(&mut self.rels);
        let text = |f: &Formula| self.text(f, false).ok();
        let more = extra::write(
            &s.extra,
            &text,
            &mut |to| Some(rels.add("hyperlink", to, true)),
            &mut |s| Some(looks.dxf(s, &[None; 2])),
        );
        (self.rels, self.styles) = (rels, looks);
        for l in &more.lost {
            self.lost.add(l);
        }
        if s.tab.is_some() || !more.props.is_empty() {
            o.push_str("<sheetPr>");
            if let Some(c) = s.tab {
                let _ = write!(o, "<tabColor rgb=\"FF{c:06X}\"/>");
            }
            let _ = write!(o, "{}</sheetPr>", more.props);
        }
        o.push_str("<sheetViews><sheetView");
        if s.no_grid {
            o.push_str(" showGridLines=\"0\"");
        }
        if active {
            o.push_str(" tabSelected=\"1\"");
        }
        o.push_str(" workbookViewId=\"0\"");
        let (fr, fc) = (
            u64::from(s.frozen.0).min(MAX_ROWS - 1),
            s.frozen.1.min(LAST_COL),
        );
        if fr + u64::from(fc) == 0 {
            o.push_str("/>");
        } else {
            o.push_str("><pane");
            if fc > 0 {
                let _ = write!(o, " xSplit=\"{fc}\"");
            }
            if fr > 0 {
                let _ = write!(o, " ySplit=\"{fr}\"");
            }
            let pane = match (fr > 0, fc > 0) {
                (true, true) => "bottomRight",
                (true, false) => "bottomLeft",
                _ => "topRight",
            };
            let _ = write!(
                o,
                " topLeftCell=\"{}\" activePane=\"{pane}\" state=\"frozen\"/><selection pane=\"{pane}\"/></sheetView>",
                cell_name(fr, fc)
            );
        }
        let base = s.base();
        let _ = write!(
            o,
            "</sheetViews><sheetFormatPr defaultRowHeight=\"{}\"",
            base.row_pt
        );
        if base.col_set {
            let _ = write!(o, " defaultColWidth=\"{}\"", file_width(base.col, &base));
        }
        if base.row_set {
            o.push_str(" customHeight=\"1\"");
        }
        if hidden_tail(s).is_some() {
            o.push_str(" zeroHeight=\"1\"");
        }
        for (k, l) in [("Row", &s.extra.row_levels), ("Col", &s.extra.col_levels)] {
            if l.max() > 0 {
                let _ = write!(o, " outlineLevel{k}=\"{}\"", l.max());
            }
        }
        o.push_str("/>");
        columns(s, &bands.cols, &mut o);
        o.push_str("<sheetData>");
        let o = styles::link_theme(o, &self.book.theme_colors);
        out.write_all(o.as_bytes())?;
        self.rows(i, rows, &mut bands, out)?;
        let mut o = String::from("</sheetData>");
        o.push_str(&more.guard);
        let merges: Vec<String> = s.merges.iter().filter_map(cond::range_name).collect();
        if !merges.is_empty() {
            let _ = write!(o, "<mergeCells count=\"{}\">", merges.len());
            for m in &merges {
                let _ = write!(o, "<mergeCell ref=\"{m}\"/>");
            }
            o.push_str("</mergeCells>");
        }
        let mut looks = std::mem::replace(&mut self.styles, styles::Writer::new(self.font.clone()));
        let text = |f: &Formula| self.text(f, false).ok();
        let conds = cond::write(&s.conds, i, &text, &mut |s| looks.dxf(s, &[None; 2]));
        self.styles = looks;
        if conds.lost {
            self.lost.add("条件付き書式の一部");
        }
        o.push_str(&conds.main);
        o.push_str(&more.after);
        let slots = std::mem::take(&mut self.slots);
        for (n, id) in [
            ("drawing", &slots.drawing),
            ("legacyDrawing", &slots.legacy),
            ("legacyDrawingHF", &slots.head_images),
            ("picture", &slots.background),
        ] {
            if let Some(id) = id {
                let _ = write!(o, "<{n} r:id=\"{id}\"/>");
            }
        }
        // 新しい版向けの形で書き、前の版には中身のないものを見せる
        if !slots.ole.is_empty() {
            o.push_str("<oleObjects>");
            for x in &slots.ole {
                let head = &x[..x.find('>').map_or(x.len(), |i| i + 1)];
                let head = head.trim_end_matches('>').trim_end_matches('/');
                let _ = write!(
                    o,
                    "<mc:AlternateContent xmlns:mc=\"{MC}\"><mc:Choice Requires=\"x14\">{x}</mc:Choice><mc:Fallback>{head}/></mc:Fallback></mc:AlternateContent>"
                );
            }
            o.push_str("</oleObjects>");
        }
        if !slots.controls.is_empty() {
            let _ = write!(
                o,
                "<mc:AlternateContent xmlns:mc=\"{MC}\"><mc:Choice Requires=\"x14\"><controls>"
            );
            for x in &slots.controls {
                let _ = write!(
                    o,
                    "<mc:AlternateContent xmlns:mc=\"{MC}\"><mc:Choice Requires=\"x14\">{x}</mc:Choice></mc:AlternateContent>"
                );
            }
            o.push_str("</controls></mc:Choice></mc:AlternateContent>");
        }
        if !slots.tables.is_empty() {
            let _ = write!(o, "<tableParts count=\"{}\">", slots.tables.len());
            for id in &slots.tables {
                let _ = write!(o, "<tablePart r:id=\"{id}\"/>");
            }
            o.push_str("</tableParts>");
        }
        let mut exts = String::new();
        if !conds.modern.is_empty() {
            let _ = write!(
                exts,
                "<ext xmlns:x14=\"{}\" uri=\"{{78C0D931-6437-407d-A8EE-F0AAD7539E65}}\"><x14:conditionalFormattings>{}</x14:conditionalFormattings></ext>",
                cond::X14,
                conds.modern
            );
        }
        exts.push_str(&more.ext);
        slots.exts.iter().for_each(|e| exts.push_str(e));
        if !exts.is_empty() {
            let _ = write!(o, "<extLst>{exts}</extLst>");
        }
        o.push_str("</worksheet>");
        let o = styles::link_theme(o, &self.book.theme_colors);
        if s.view.rows.is_some() || !s.view.is_empty() {
            self.lost
                .add("絞り込み・並べ替えの表示（すべての行を元の順で保存します）");
        }
        if s.fixed.is_some() {
            self.lost.add("固定長ファイルのレイアウトの設定");
        }
        out.write_all(o.as_bytes())
    }

    fn rows(
        &mut self,
        si: usize,
        rows: u64,
        bands: &mut Bands<'_>,
        out: &mut EntryWriter<'_>,
    ) -> io::Result<()> {
        let s = &self.book.sheets[si];
        self.rubies = s.rubies.clone();
        self.rich = s.rich.clone();
        self.sheet = si;
        let row_pt = s.base().row_pt;
        // 書かない行がすべて非表示になるときは、表示する行をすべて書く
        let tail = hidden_tail(s).is_some();
        let step = block_rows(s.table.cols());
        let folded = s.folded(true);
        // 結果のある列
        let mut result_cols: Vec<u32> = Vec::new();
        let mut from = 0;
        while let Some((&(c, _), _)) = s.formulas.results.range((from, 0)..).next() {
            result_cols.push(c);
            from = c + 1;
        }
        // 共有式を、ファイルの共有式として書けるか
        let shared: Vec<bool> = s
            .formulas
            .shared
            .iter()
            .map(|sh| !self.array(si, &sh.formula) && !has_sheet(&sh.formula.expr))
            .collect();
        let mut band = Band {
            end: 0,
            row: None,
            segs: Vec::new(),
        };
        let mut blank = 0u64;
        let mut o = String::new();
        let mut r0 = 0;
        while r0 < rows {
            let r1 = (r0 + step).min(rows);
            let mut block: Vec<Vec<CellOut>> = Vec::new();
            block.resize_with((r1 - r0) as usize, Vec::new);
            self.fill(si, r0..r1, &result_cols, &shared, &mut block)?;
            for (r, mut cells) in (r0..r1).zip(block) {
                if r >= band.end {
                    band = bands.at(r, &mut self.styles);
                }
                let height = s.row_heights.get(&r).copied();
                let over = blank > MAX_BLANK;
                let away = s.row_hidden(r);
                let level = s.extra.row_levels.at(r);
                if cells.is_empty()
                    && level == 0
                    && !folded.contains(&r)
                    && height.is_none()
                    && !away
                    && !tail
                    && band.row.is_none()
                    && (band.segs.is_empty() || over)
                {
                    continue;
                }
                cells.sort_by_key(|c| (c.col, c.rank));
                cells.dedup_by(|b, a| {
                    if a.col != b.col {
                        return false;
                    }
                    // 式と結果を 1 つにする
                    if a.formula.is_none() {
                        a.formula = b.formula.take();
                    }
                    true
                });
                let _ = write!(o, "<row r=\"{}\"", r + 1);
                if let Some(id) = band.row {
                    let _ = write!(o, " s=\"{id}\" customFormat=\"1\"");
                }
                if let Some(h) = height {
                    let _ = write!(
                        o,
                        " ht=\"{}\" customHeight=\"1\"",
                        (h * row_pt * 100.0).round() / 100.0
                    );
                }
                if away {
                    o.push_str(" hidden=\"1\"");
                }
                if level > 0 {
                    let _ = write!(o, " outlineLevel=\"{level}\"");
                }
                if folded.contains(&r) {
                    o.push_str(" collapsed=\"1\"");
                }
                o.push('>');
                let mut k = 0;
                for &(a, b, id) in &band.segs {
                    while k < cells.len() && cells[k].col < a {
                        let base = band
                            .row
                            .unwrap_or_else(|| style_in(&bands.cols, cells[k].col));
                        self.cell(r, &cells[k], base, &mut o);
                        k += 1;
                    }
                    // 値のないセルは、書式だけを書く
                    let mut c = a;
                    while c <= b {
                        if k < cells.len() && cells[k].col == c {
                            self.cell(r, &cells[k], id, &mut o);
                            k += 1;
                        } else if blank <= MAX_BLANK {
                            blank += 1;
                            let _ = write!(o, "<c r=\"{}\" s=\"{id}\"/>", cell_name(r, c));
                        } else if k < cells.len() && cells[k].col <= b {
                            c = cells[k].col;
                            continue;
                        } else {
                            break;
                        }
                        c += 1;
                    }
                }
                for c in &cells[k..] {
                    let base = band.row.unwrap_or_else(|| style_in(&bands.cols, c.col));
                    self.cell(r, c, base, &mut o);
                }
                o.push_str("</row>");
                if o.len() > 1 << 16 {
                    out.write_all(o.as_bytes())?;
                    o.clear();
                }
            }
            self.done += r1 - r0;
            r0 = r1;
            if !(self.progress)(self.done.min(self.total), self.total) {
                return Err(cancelled());
            }
        }
        if blank > MAX_BLANK {
            self.lost.add("値のないセルの書式の一部（多すぎます）");
        }
        out.write_all(o.as_bytes())
    }

    /// 配列の式として書くか。
    fn array(&self, sheet: usize, f: &Formula) -> bool {
        match &f.kept {
            Some(k) => k.array,
            None => yy_formula::needs_array(&f.expr, &|n| {
                find_name(self.book, sheet, n).map(|n| n.formula.expr.clone())
            }),
        }
    }

    /// 開いたときに計算する印を付ける式か。`TODAY` などのように計算のたびに変わる式（印がないと、Excel は
    /// 全体を計算し直す）と、書いた値では足りない式（計算できない関数、値として書けない `#SPILL!`・`#CALC!`）。
    fn recalculated(&self, si: usize, f: &Formula, value: Option<&Value>) -> bool {
        yy_formula::is_volatile(&f.expr)
            || f.kept.is_none()
                && !yy_formula::evaluable(&f.expr, &|n| crate::formula::known(self.book, si, n))
            || matches!(
                value,
                Some(Value::Error(CellError::Spill | CellError::Calc))
            )
    }

    fn formula(&mut self, si: usize, row: u64, col: u32, f: &Formula) -> Option<FormulaOut> {
        let fs = &self.book.sheets[si].formulas;
        let (h, w) = fs.spills.get(&(row, col)).copied().unwrap_or((1, 1));
        let array =
            self.array(si, f) || h * u64::from(w) > 1 || fs.blocked.contains_key(&(row, col));
        let ca = if self.recalculated(si, f, fs.result(row, col)) {
            " ca=\"1\""
        } else {
            ""
        };
        match self.text(f, array) {
            Ok(t) if array => {
                self.dynamic = true;
                let area = format!(
                    "{}:{}",
                    cell_name(row, col),
                    cell_name(row + h - 1, col + w - 1)
                );
                let area = if h * u64::from(w) > 1 {
                    area
                } else {
                    cell_name(row, col)
                };
                let aca = if ca.is_empty() { "" } else { " aca=\"1\"" };
                Some(FormulaOut {
                    xml: format!("<f t=\"array\"{aca} ref=\"{area}\"{ca}>{}</f>", esc(&t)),
                    array: true,
                })
            }
            Ok(t) => Some(FormulaOut {
                xml: format!("<f{ca}>{}</f>", esc(&t)),
                array: false,
            }),
            Err(e) => {
                self.lost.add(match e {
                    yy_formula::FileError::Cobol => "CBL. の関数の式（値だけを保存します）",
                    yy_formula::FileError::OutOfGrid => {
                        "Excel の範囲の外を参照する式（値だけを保存します）"
                    }
                    yy_formula::FileError::Missing => {
                        "参照先のないほかのブック・テーブルを使う式（値だけを保存します）"
                    }
                    yy_formula::FileError::Limit => {
                        "Excel で使えない長さ・引数の式（値だけを保存します）"
                    }
                });
                None
            }
        }
    }

    /// 行の塊のセルを集める。
    fn fill(
        &mut self,
        si: usize,
        rows: std::ops::Range<u64>,
        result_cols: &[u32],
        shared: &[bool],
        block: &mut [Vec<CellOut>],
    ) -> io::Result<()> {
        let s = &self.book.sheets[si];
        let (r0, r1) = (rows.start, rows.end);
        let mut put = |r: u64, col: u32, rank: u8, value: Value, formula: Option<FormulaOut>| {
            block[(r - r0) as usize].push(CellOut {
                col,
                rank,
                value,
                formula,
            });
        };
        let fs = &s.formulas;
        for &c in result_cols {
            for (&(_, r), v) in fs.results.range((c, r0)..(c, r1)) {
                put(r, c, 0, v.clone(), None);
            }
        }
        for (&(r, c), f) in fs.cells.range((r0, 0)..(r1, 0)) {
            let x = self.formula(si, r, c, f);
            put(r, c, 1, Value::Empty, x);
        }
        for (k, sh) in fs.shared.iter().enumerate() {
            let (a, b) = (sh.r0.max(r0), (sh.r1 + 1).min(r1));
            if a >= b {
                continue;
            }
            let mut values = vec![Value::Empty; (b - a) as usize];
            if let Some(col) = &sh.results {
                col.for_each(self.ctx, a - sh.r0..b - sh.r0, |r, v| {
                    values[(r + sh.r0 - a) as usize] = v.to_value();
                })?;
            }
            let ca = if self.recalculated(si, &sh.formula, None) {
                " ca=\"1\""
            } else {
                ""
            };
            for (r, v) in (a..b).zip(values) {
                let f = if shared[k] && r > sh.r0 {
                    Some(FormulaOut {
                        xml: format!("<f t=\"shared\"{ca} si=\"{k}\"/>"),
                        array: false,
                    })
                } else if shared[k] {
                    self.formula(si, r, sh.col, &sh.formula)
                        .map(|f| FormulaOut {
                            xml: f.xml.replacen(
                                "<f",
                                &format!(
                                    "<f t=\"shared\" ref=\"{}:{}\" si=\"{k}\"",
                                    cell_name(sh.r0, sh.col),
                                    cell_name(sh.r1, sh.col)
                                ),
                                1,
                            ),
                            array: false,
                        })
                } else {
                    self.formula(si, r, sh.col, &sh.formula_at(r))
                };
                put(r, sh.col, 0, v, f);
            }
        }
        for (&(r, c), v) in s.cells.range((r0, 0)..(r1, 0)) {
            put(r, c, 2, v.clone(), None);
        }
        for t in &s.extra.tables {
            let a = &t.area;
            if (r0..r1).contains(&a.top)
                && let Some(at) = super::cond::range_name(a)
            {
                let cell = |x: Option<(u64, u32)>| x.map(|x| cell_name(x.0, x.1));
                let (row, col) = (cell(t.row), cell(t.col));
                let mut xml = format!(
                    "<f t=\"dataTable\" ref=\"{at}\" dt2D=\"{}\" dtr=\"{}\"",
                    u8::from(row.is_some() && col.is_some()),
                    u8::from(row.is_some())
                );
                for (i, x) in row.iter().chain(&col).enumerate() {
                    let _ = write!(xml, " r{}=\"{x}\"", i + 1);
                }
                xml.push_str("/>");
                put(
                    a.top,
                    a.left,
                    3,
                    Value::Empty,
                    Some(FormulaOut { xml, array: false }),
                );
            }
        }
        let head = u64::from(s.table.header);
        for (c, col) in s.table.columns.iter().enumerate() {
            let c = c as u32;
            if head == 1 && r0 == 0 && !col.name.is_empty() {
                put(0, c, 2, Value::Text(col.name.clone()), None);
            }
            let a = r0.max(head) - head;
            let b = (r1.max(head) - head).min(s.table.rows);
            if a >= b {
                continue;
            }
            col.for_each(self.ctx, a..b, |r, v| {
                if !matches!(v, crate::chunk::CellRef::Empty) {
                    put(r + head, c, 2, v.to_value(), None);
                }
            })?;
        }
        Ok(())
    }

    fn cell(&mut self, r: u64, c: &CellOut, style: u32, o: &mut String) {
        if c.value.is_empty() && c.formula.is_none() {
            if style != 0 {
                let _ = write!(o, "<c r=\"{}\" s=\"{style}\"/>", cell_name(r, c.col));
            }
            return;
        }
        let _ = write!(o, "<c r=\"{}\"", cell_name(r, c.col));
        if style != 0 {
            let _ = write!(o, " s=\"{style}\"");
        }
        let f = c.formula.as_ref();
        let xml = f.map_or("", |f| &f.xml);
        let cm = if f.is_some_and(|f| f.array) {
            " cm=\"1\""
        } else {
            ""
        };
        match &c.value {
            Value::Empty => {
                let _ = write!(o, "{cm}>{xml}</c>");
            }
            Value::Number(n) if n.is_finite() => {
                let _ = write!(o, "{cm}>{xml}<v>{}</v></c>", super::xml::Num(*n));
            }
            Value::Number(_) => {
                let _ = write!(o, " t=\"e\"{cm}>{xml}<v>#NUM!</v></c>");
            }
            Value::Bool(b) => {
                let _ = write!(o, " t=\"b\"{cm}>{xml}<v>{}</v></c>", u8::from(*b));
            }
            Value::Error(e) => {
                // `#SPILL!`・`#CALC!` は、値だけのセルには書けない（式なら Excel が計算し直す）
                let t = match e {
                    CellError::Spill | CellError::Calc => CellError::Value,
                    e => *e,
                };
                let _ = write!(o, " t=\"e\"{cm}>{xml}<v>{}</v></c>", t.text());
            }
            Value::Text(t) => {
                let t: Arc<str> = match crate::value::figurative_label(t) {
                    Some(l) => l.into(),
                    None => t.clone(),
                };
                let t = self.fit(t);
                // 式の結果（スピルした先も）は、共有文字列にしない
                if f.is_some() || c.rank == 0 {
                    let _ = write!(o, " t=\"str\"{cm}>{xml}<v>");
                    escape(&t, true, o);
                    o.push_str("</v></c>");
                    return;
                }
                let ruby = self.rubies.get(&(r, c.col)).filter(|x| x.text == t);
                let ruby = ruby.map(|x| {
                    let font = x.look.face.as_ref().map_or(0, |f| self.styles.face(f));
                    (x, font)
                });
                if ruby.is_some_and(|x| x.0.look.show) {
                    o.push_str(" ph=\"1\"");
                }
                if let Some(x) = self.rich.get(&(r, c.col)).filter(|x| x.text == t) {
                    let cell = self.book.sheets[self.sheet].styles.at(r, c.col);
                    let mut body = rich_element(x, &cell, &self.font);
                    if let Some((r, f)) = ruby {
                        ruby_element(r, f, &mut body);
                    }
                    if let Some(i) = self.strings.styled(body) {
                        let _ = write!(o, " t=\"s\"><v>{i}</v></c>");
                        return;
                    }
                }
                if let Some(i) = self.strings.id(&t, ruby) {
                    let _ = write!(o, " t=\"s\"><v>{i}</v></c>");
                } else {
                    o.push_str(" t=\"inlineStr\"><is>");
                    text_element(&t, o);
                    if let Some((r, f)) = ruby {
                        ruby_element(r, f, o);
                    }
                    o.push_str("</is></c>");
                }
            }
        }
    }

    /// Excel のセルに入る長さにする。
    fn fit(&mut self, t: Arc<str>) -> Arc<str> {
        if t.len() <= MAX_TEXT || t.encode_utf16().count() <= MAX_TEXT {
            return t;
        }
        self.lost
            .add("32,767 文字を超える文字列（超えた分を切り捨てます）");
        let mut n = 0;
        t.chars()
            .take_while(|c| {
                n += c.len_utf16();
                n <= MAX_TEXT
            })
            .collect::<String>()
            .into()
    }
}

/// 式がほかのシートを参照するか（Excel は共有式にしない）。
pub(super) fn has_sheet(e: &Expr) -> bool {
    match e {
        Expr::Ref(r) => r.sheet.is_some(),
        Expr::Neg(x) | Expr::Plus(x) | Expr::Percent(x) | Expr::Paren(x) | Expr::At(x) => {
            has_sheet(x)
        }
        Expr::Bin(_, l, r) => has_sheet(l) || has_sheet(r),
        Expr::Call(_, args) => args.iter().any(has_sheet),
        Expr::Opaque(_) | Expr::Name(_) | Expr::Table(_) => true,
        _ => false,
    }
}

/// ファイルの列の幅（余白を含み、256 分の 1 文字の単位）。
fn file_width(w: f32, base: &Base) -> f32 {
    ((w + base.pad()).clamp(0.0, 255.0) * 256.0).round() / 256.0
}

/// 図の部品があるか。
fn has_drawing(s: &Sheet) -> bool {
    !s.charts.is_empty() || !s.shapes.is_empty()
}

/// `<cols>`。
fn columns(s: &Sheet, styles: &[(u32, u32, u32)], o: &mut String) {
    let base = s.base();
    let widths: &BTreeMap<u32, f32> = &s.col_widths;
    let mut cuts: Vec<u32> = vec![0, MAX_COLS];
    for &(a, b, _) in styles {
        cuts.extend([a, b + 1]);
    }
    for &c in widths.keys().filter(|&&c| c < MAX_COLS) {
        cuts.extend([c, c + 1]);
    }
    for (a, b) in s.hidden_cols.iter() {
        let max = u64::from(MAX_COLS);
        cuts.extend([a.min(max) as u32, b.saturating_add(1).min(max) as u32]);
    }
    let levels = &s.extra.col_levels;
    let folded = s.folded(false);
    for a in levels.0.iter().flat_map(|l| [l.0, l.1 + 1]) {
        cuts.push(a.min(u64::from(MAX_COLS)) as u32);
    }
    for &c in folded.iter().filter(|c| **c < u64::from(MAX_COLS)) {
        cuts.extend([c as u32, c as u32 + 1]);
    }
    cuts.sort_unstable();
    cuts.dedup();
    type Run = (u32, u32, Option<f32>, u32, bool, (u8, bool));
    let mut list: Vec<Run> = Vec::new();
    for w in cuts.windows(2) {
        let (width, style) = (widths.get(&w[0]).copied(), style_in(styles, w[0]));
        let away = s.col_hidden(w[0]);
        let c = u64::from(w[0]);
        let group = (levels.at(c), folded.contains(&c));
        match list.last_mut() {
            Some(l) if l.2 == width && l.3 == style && l.4 == away && l.5 == group => {
                l.1 = w[1] - 1;
            }
            _ => list.push((w[0], w[1] - 1, width, style, away, group)),
        }
    }
    list.retain(|l| l.2.is_some() || l.3 != 0 || l.4 || l.5 != (0, false));
    if list.is_empty() {
        return;
    }
    o.push_str("<cols>");
    for (a, b, w, st, away, (level, folded)) in list {
        let _ = write!(
            o,
            "<col min=\"{}\" max=\"{}\" width=\"{}\"",
            a + 1,
            b + 1,
            file_width(w.unwrap_or(base.col), &base)
        );
        if st != 0 {
            let _ = write!(o, " style=\"{st}\"");
        }
        if away {
            o.push_str(" hidden=\"1\"");
        }
        if w.is_some() {
            o.push_str(" customWidth=\"1\"");
        }
        if level > 0 {
            let _ = write!(o, " outlineLevel=\"{level}\"");
        }
        if folded {
            o.push_str(" collapsed=\"1\"");
        }
        o.push_str("/>");
    }
    o.push_str("</cols>");
}

/// `B12`。
pub(super) fn cell_name(r: u64, c: u32) -> String {
    let mut col = [0u8; 3];
    let mut n = c + 1;
    let mut i = 3;
    while n > 0 && i > 0 {
        i -= 1;
        col[i] = b'A' + ((n - 1) % 26) as u8;
        n = (n - 1) / 26;
    }
    let mut s = String::with_capacity(10);
    for &b in &col[i..] {
        s.push(char::from(b));
    }
    let _ = write!(s, "{}", r + 1);
    s
}

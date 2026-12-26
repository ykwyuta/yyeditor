//! `.xlsx` に保存する。
//!
//! シートは行の塊ごとに書き、全体をメモリに置かない。同じフォルダーの一時ファイルに書き終えてから
//! 置き換えるので、途中で失敗・中止しても元のファイルは残る。

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::Arc;

use yy_formula::Expr;
use yy_numfmt::DateSystem;

use super::xml::{esc, escape};
use super::zip::{EntryWriter, ZipWriter};
use super::{Lost, MAX_COLS, MAX_ROWS, Progress, cancelled, cond, draw, objects, parts, styles};
use crate::formula::{Formula, find_name};
use crate::geom::{Base, BaseFont};
use crate::rich::{Rich, Riches};
use crate::ruby::{Kind, Rubies, Ruby};
use crate::shape::{Media, Target};
use crate::style::{Layer, Style};
use crate::tables::{TableDef, find_table};
use crate::{CellError, Context, Sheet, Value, Workbook};

pub(super) const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
pub(super) const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub(super) const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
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

    fn id(&mut self, s: &Arc<str>, ruby: Option<&Arc<Ruby>>) -> Option<u32> {
        let found = match ruby {
            Some(r) => self.rubies.get(r),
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
            Some(r) => self.rubies.insert(r.clone(), i),
            None => self.index.insert(s.clone(), i),
        };
        self.xml.push_str("<si>");
        text_element(s, &mut self.xml);
        if let Some(r) = ruby {
            ruby_element(r, &mut self.xml);
        }
        self.xml.push_str("</si>");
        self.used += 1;
        Some(i)
    }
}

/// 文字ごとの書式のある文字列の中身。`cell` はセルの書式。
fn rich_element(r: &Rich, cell: &Style, base: &BaseFont) -> String {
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

/// `<rPh>`・`<phoneticPr>`。
fn ruby_element(r: &Ruby, o: &mut String) {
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
    let _ = write!(o, "<phoneticPr fontId=\"0\"{kind}/>");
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
    let mut zip = ZipWriter::new(File::create(path)?);
    let mut types = String::new();
    let mut drawings = 0;
    let mut tables = 0;
    let mut charts = 0;
    let mut media: HashMap<*const Media, usize> = HashMap::new();
    let mut exts: Vec<String> = Vec::new();
    for (i, s) in book.sheets.iter().enumerate() {
        let n = i + 1;
        zip.entry(&format!("xl/worksheets/sheet{n}.xml"), |out| {
            w.sheet(i, extents[i], i == active, out)
        })?;
        let _ = write!(
            types,
            "<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        );
        // シートの関連: 図形、テーブルの順（`Saver::sheet` の番号と合わせる）
        let mut links = Vec::new();
        if has_drawing(s) {
            links.push((
                "drawing".to_owned(),
                format!("../drawings/drawing{}.xml", drawings + 1),
            ));
        }
        for d in s.tables.iter() {
            tables += 1;
            zip.add(
                &format!("xl/tables/table{tables}.xml"),
                w.table(i, d, tables)?.as_bytes(),
            )?;
            links.push(("table".to_owned(), format!("../tables/table{tables}.xml")));
            let _ = write!(
                types,
                "<Override PartName=\"/xl/tables/table{tables}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml\"/>"
            );
        }
        if !links.is_empty() {
            zip.add(
                &format!("xl/worksheets/_rels/sheet{n}.xml.rels"),
                relations(&links).as_bytes(),
            )?;
        }
        if !has_drawing(s) {
            continue;
        }
        let drawing = objects::drawing(s, &|f| w.reference(f));
        drawings += 1;
        zip.add(
            &format!("xl/drawings/drawing{drawings}.xml"),
            drawing.xml.as_bytes(),
        )?;
        let _ = write!(
            types,
            "<Override PartName=\"/xl/drawings/drawing{drawings}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawing+xml\"/>"
        );
        let mut links = Vec::new();
        for c in s.charts.iter() {
            charts += 1;
            let xml = draw::chart_xml(c, book, ctx, i, &|f| w.reference(f));
            zip.add(&format!("xl/charts/chart{charts}.xml"), xml.as_bytes())?;
            links.push(("chart".to_owned(), format!("../charts/chart{charts}.xml")));
            let _ = write!(
                types,
                "<Override PartName=\"/xl/charts/chart{charts}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawingml.chart+xml\"/>"
            );
        }
        let mut links: Vec<(String, String, bool)> =
            links.into_iter().map(|(k, t)| (k, t, false)).collect();
        for l in drawing.links {
            let kind = if l.kind == "hdphoto" {
                "http://schemas.microsoft.com/office/2007/relationships/hdphoto".to_owned()
            } else {
                l.kind
            };
            let (target, external) = match l.to {
                Target::Url { target, external } => (target, external),
                Target::Media(m) => {
                    let next = media.len() + 1;
                    let k = match media.entry(Arc::as_ptr(&m)) {
                        Entry::Occupied(e) => *e.get(),
                        Entry::Vacant(e) => {
                            zip.add(&format!("xl/media/image{next}.{}", m.ext), &m.bytes)?;
                            if let Some(t) = objects::media_type(&m.ext)
                                && !exts.contains(&m.ext)
                            {
                                let _ = write!(
                                    types,
                                    "<Default Extension=\"{}\" ContentType=\"{t}\"/>",
                                    m.ext
                                );
                                exts.push(m.ext.clone());
                            }
                            *e.insert(next)
                        }
                    };
                    (format!("../media/image{k}.{}", m.ext), false)
                }
            };
            links.push((kind, target, external));
        }
        zip.add(
            &format!("xl/drawings/_rels/drawing{drawings}.xml.rels"),
            relations_to(&links).as_bytes(),
        )?;
    }
    zip.entry("xl/sharedStrings.xml", |out| {
        write!(
            out,
            "{HEAD}<sst xmlns=\"{MAIN}\" count=\"{}\" uniqueCount=\"{}\">",
            w.strings.used,
            w.strings.len()
        )?;
        out.write_all(w.strings.xml.as_bytes())?;
        out.write_all(b"</sst>")
    })?;
    zip.add("xl/workbook.xml", w.workbook(active).as_bytes())?;
    let mut links: Vec<(String, String)> = (1..=book.sheets.len())
        .map(|n| ("worksheet".to_owned(), format!("worksheets/sheet{n}.xml")))
        .collect();
    for (k, l) in book.links.iter().filter(|l| !l.name.is_empty()).enumerate() {
        let k = k + 1;
        links.push((
            "externalLink".into(),
            format!("externalLinks/externalLink{k}.xml"),
        ));
        zip.add(
            &format!("xl/externalLinks/externalLink{k}.xml"),
            parts::link_xml(l).as_bytes(),
        )?;
        zip.add(
            &format!("xl/externalLinks/_rels/externalLink{k}.xml.rels"),
            relations(&[(EXTERNAL.to_owned(), l.target.to_string())]).as_bytes(),
        )?;
        let _ = write!(
            types,
            "<Override PartName=\"/xl/externalLinks/externalLink{k}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.externalLink+xml\"/>"
        );
    }
    links.push(("styles".into(), "styles.xml".into()));
    links.push(("sharedStrings".into(), "sharedStrings.xml".into()));
    links.push(("theme".into(), "theme/theme1.xml".into()));
    if w.dynamic {
        links.push(("sheetMetadata".into(), "metadata.xml".into()));
        zip.add("xl/metadata.xml", METADATA.as_bytes())?;
        types.push_str("<Override PartName=\"/xl/metadata.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml\"/>");
    }
    zip.add("xl/_rels/workbook.xml.rels", relations(&links).as_bytes())?;
    zip.add("xl/styles.xml", w.styles.finish().as_bytes())?;
    if font.theme.is_empty() {
        zip.add("xl/theme/theme1.xml", theme().as_bytes())?;
    } else {
        zip.add("xl/theme/theme1.xml", font.theme.as_bytes())?;
    }
    zip.add(
        "_rels/.rels",
        relations(&[("officeDocument".into(), "xl/workbook.xml".into())]).as_bytes(),
    )?;
    let content = format!(
        "{HEAD}<Types xmlns=\"{PKG}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>{types}<Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/><Override PartName=\"/xl/theme/theme1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/><Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml\"/></Types>"
    );
    zip.add("[Content_Types].xml", content.as_bytes())?;
    zip.finish()?;
    Ok(Report {
        lost: w.lost.texts(),
    })
}

/// ほかのブックの場所の関連の種類。
const EXTERNAL: &str = "externalLinkPath";

fn relations(list: &[(String, String)]) -> String {
    let list: Vec<(String, String, bool)> = list
        .iter()
        .map(|(k, t)| (k.clone(), t.clone(), k == EXTERNAL))
        .collect();
    relations_to(&list)
}

/// 関連の一覧（種類・場所・ブックの外か）。
fn relations_to(list: &[(String, String, bool)]) -> String {
    let mut o = format!("{HEAD}<Relationships xmlns=\"{PKG}/relationships\">");
    for (i, (kind, target, external)) in list.iter().enumerate() {
        let kind = if kind.contains("://") {
            kind.clone()
        } else {
            format!("{REL}/{kind}")
        };
        let _ = write!(
            o,
            "<Relationship Id=\"rId{}\" Type=\"{kind}\" Target=\"{}\"{}/>",
            i + 1,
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
    n.min(MAX_ROWS)
}

/// 下の端まで続く非表示の行の始め。
fn hidden_tail(s: &Sheet) -> Option<u64> {
    s.hidden_rows.find(MAX_ROWS - 1).map(|r| r.0)
}

/// 計算の機能の印。これがないブックは、Excel が古い版のものと見て開いたときに計算し直す。
const CALC_FEATURES: &str = concat!(
    "<extLst><ext uri=\"{B58B0392-4F1F-4190-BB64-5DF3571DCE5F}\" ",
    "xmlns:xcalcf=\"http://schemas.microsoft.com/office/spreadsheetml/2018/calcfeatures\">",
    "<xcalcf:calcFeatures>",
    "<xcalcf:feature name=\"microsoft.com:RD\"/>",
    "<xcalcf:feature name=\"microsoft.com:Single\"/>",
    "<xcalcf:feature name=\"microsoft.com:FV\"/>",
    "<xcalcf:feature name=\"microsoft.com:CNMTM\"/>",
    "<xcalcf:feature name=\"microsoft.com:LET_WF\"/>",
    "<xcalcf:feature name=\"microsoft.com:LAMBDA_WF\"/>",
    "<xcalcf:feature name=\"microsoft.com:ARRAYTEXT_WF\"/>",
    "</xcalcf:calcFeatures></ext></extLst>"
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
    fn table(&self, si: usize, d: &TableDef, id: usize) -> io::Result<String> {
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
        Ok(parts::table_xml(d, id, &totals, &formulas))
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

    fn workbook(&mut self, active: usize) -> String {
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
            "/><bookViews><workbookView activeTab=\"{}\"/></bookViews><sheets>",
            active.min(self.book.sheets.len().saturating_sub(1))
        );
        for (i, n) in self.names.iter().enumerate() {
            let _ = write!(
                o,
                "<sheet name=\"{}\" sheetId=\"{}\" r:id=\"rId{}\"/>",
                esc(n),
                i + 1,
                i + 1
            );
        }
        o.push_str("</sheets>");
        let links = self
            .book
            .links
            .iter()
            .filter(|l| !l.name.is_empty())
            .count();
        if links > 0 {
            o.push_str("<externalReferences>");
            for k in 1..=links {
                let id = self.names.len() + k;
                let _ = write!(o, "<externalReference r:id=\"rId{id}\"/>");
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
        self.lost.add_n("定義された名前の一部", lost);
        if !names.is_empty() {
            let _ = write!(o, "<definedNames>{names}</definedNames>");
        }
        // ほかのブックを使うブックは、書いた値のまま開いてもらう。計算し直すと、閉じているブックの範囲を使う
        // `SUMIFS` などが、リンクを更新するまでエラーになる
        o.push_str("<calcPr calcId=\"191029\"");
        if links == 0 {
            o.push_str(" fullCalcOnLoad=\"1\"");
        }
        o.push_str("/>");
        o.push_str(CALC_FEATURES);
        o.push_str("</workbook>");
        o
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
        let mut o = format!("{HEAD}<worksheet xmlns=\"{MAIN}\" xmlns:r=\"{REL}\">");
        if let Some(c) = s.tab {
            let _ = write!(o, "<sheetPr><tabColor rgb=\"FF{c:06X}\"/></sheetPr>");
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
        o.push_str("/>");
        columns(s, &bands.cols, &mut o);
        o.push_str("<sheetData>");
        out.write_all(o.as_bytes())?;
        self.rows(i, rows, &mut bands, out)?;
        let mut o = String::from("</sheetData>");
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
        o.push_str("<pageMargins left=\"0.7\" right=\"0.7\" top=\"0.75\" bottom=\"0.75\" header=\"0.3\" footer=\"0.3\"/>");
        if has_drawing(s) {
            o.push_str("<drawing r:id=\"rId1\"/>");
        }
        if !s.tables.is_empty() {
            let _ = write!(o, "<tableParts count=\"{}\">", s.tables.len());
            for k in 0..s.tables.len() {
                let id = k + 1 + usize::from(has_drawing(s));
                let _ = write!(o, "<tablePart r:id=\"rId{id}\"/>");
            }
            o.push_str("</tableParts>");
        }
        if !conds.modern.is_empty() {
            let _ = write!(
                o,
                "<extLst><ext xmlns:x14=\"{}\" uri=\"{{78C0D931-6437-407d-A8EE-F0AAD7539E65}}\"><x14:conditionalFormattings>{}</x14:conditionalFormattings></ext></extLst>",
                cond::X14,
                conds.modern
            );
        }
        o.push_str("</worksheet>");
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
                if cells.is_empty()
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
                let _ = write!(o, "{cm}>{xml}<v>{n}</v></c>");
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
                if let Some(x) = self.rich.get(&(r, c.col)).filter(|x| x.text == t) {
                    let cell = self.book.sheets[self.sheet].styles.at(r, c.col);
                    let mut body = rich_element(x, &cell, &self.font);
                    if let Some(r) = ruby {
                        ruby_element(r, &mut body);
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
                    if let Some(r) = ruby {
                        ruby_element(r, o);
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
    cuts.sort_unstable();
    cuts.dedup();
    let mut list: Vec<(u32, u32, Option<f32>, u32, bool)> = Vec::new();
    for w in cuts.windows(2) {
        let (width, style) = (widths.get(&w[0]).copied(), style_in(styles, w[0]));
        let away = s.col_hidden(w[0]);
        match list.last_mut() {
            Some(l) if l.2 == width && l.3 == style && l.4 == away => l.1 = w[1] - 1,
            _ => list.push((w[0], w[1] - 1, width, style, away)),
        }
    }
    list.retain(|l| l.2.is_some() || l.3 != 0 || l.4);
    if list.is_empty() {
        return;
    }
    o.push_str("<cols>");
    for (a, b, w, st, away) in list {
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

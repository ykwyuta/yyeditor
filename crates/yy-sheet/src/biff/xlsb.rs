//! バイナリ形式のブック（`.xlsb`。MS-XLSB）。
//!
//! ZIP の中の `.bin` の部品を XML に直す。シートは、読みながら少しずつ直す（全体をメモリーに置かない）。

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::io::{self, Read};
use std::sync::{Arc, Mutex};

use super::ptg::{Codes, TableNames, points_to};
use super::{
    Align, Check, Font, LINES, MAIN, PATTERNS, RELS, Rd, area, cell, error, phonetic, pick, rich,
    rk, sound, text,
};
use crate::xlsx::read::rels;
use crate::xlsx::xml::{Num, esc};
use crate::xlsx::zip::{EntryReader, Made, Swap, Zip, invalid};

/// シートのほかの部品の、展開した大きさの上限。
const MAX_PART: u64 = 512 << 20;
/// 1 つの記録の大きさの上限。
const MAX_RECORD: usize = 16 << 20;
/// 一覧の数の上限。
const MAX_ITEMS: usize = 65_536;
/// 共有文字列の数の上限。
const MAX_STRINGS: usize = 50_000_000;
/// 一度に作る XML の大きさ。
const STEP: usize = 64 << 10;

fn broken() -> io::Error {
    invalid("ファイルが壊れています（.xlsb の中身が正しくありません）")
}

/// 記録を 1 つ読む。終わりなら `None`。
fn record(r: &mut impl Read, buf: &mut Vec<u8>) -> io::Result<Option<u16>> {
    let mut one = [0u8];
    if r.read(&mut one)? == 0 {
        return Ok(None);
    }
    let mut id = u16::from(one[0]);
    if id & 0x80 != 0 {
        r.read_exact(&mut one).map_err(|_| broken())?;
        id = id & 0x7F | u16::from(one[0] & 0x7F) << 7;
    }
    let mut n = 0usize;
    for k in 0..4 {
        r.read_exact(&mut one).map_err(|_| broken())?;
        n |= usize::from(one[0] & 0x7F) << (7 * k);
        if one[0] & 0x80 == 0 {
            break;
        }
    }
    if n > MAX_RECORD {
        return Err(broken());
    }
    buf.clear();
    // 書いてある大きさだけを先に確保しない
    if r.take(n as u64).read_to_end(buf)? != n {
        return Err(broken());
    }
    Ok(Some(id))
}

/// 部品のすべての記録。
fn records(b: &[u8], mut each: impl FnMut(u16, Rd<'_>)) -> io::Result<()> {
    let mut b = b;
    let mut buf = Vec::new();
    while let Some(id) = record(&mut b, &mut buf)? {
        each(id, Rd(&buf));
    }
    Ok(())
}

/// ブックのうち、式を戻すのに要るもの。
#[derive(Default)]
struct Book {
    names: Vec<String>,
    /// シートの組の番号 → 式の中の書き方
    sheets: Vec<Option<String>>,
    /// シートの組の番号 → ほかのブックの番号（1 から）
    books: Vec<Option<usize>>,
    /// ほかのブック
    outer: Vec<Outer>,
    tables: HashMap<u32, TableNames>,
    fonts: Vec<Font>,
    lost: Mutex<BTreeSet<&'static str>>,
}

impl Book {
    fn lose(&self, what: &'static str) {
        self.lost.lock().unwrap().insert(what);
    }

    fn formula(&self, code: &[u8], extra: &[u8], base: (u32, u32)) -> Option<String> {
        Codes {
            wide: true,
            names: &self.names,
            sheet: &|i| self.sheets.get(usize::from(i))?.clone(),
            outer: &|i, n| {
                let n = (n as usize).checked_sub(1)?;
                match self.books.get(usize::from(i))? {
                    Some(k) => {
                        let name = self.outer.get(*k - 1)?.names.get(n)?;
                        Some(format!("[{k}]!{}", super::item(name)))
                    }
                    None => self.names.get(n).cloned(),
                }
            },
            table: &|i| self.tables.get(&i),
        }
        .text(code, extra, base)
    }
}

/// 式（本体と、続きのデータ）。
fn codes<'a>(r: &mut Rd<'a>) -> Option<(&'a [u8], &'a [u8])> {
    let n = r.u32()? as usize;
    let a = r.take(n)?;
    // 続きのデータのない記録もある
    let n = r.u32().unwrap_or(0) as usize;
    Some((a, r.take(n)?))
}

fn area_of(r: &mut Rd<'_>) -> Option<[u32; 4]> {
    let a = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
    sound(a).then_some(a)
}

/// 範囲の一覧。
fn areas_of(r: &mut Rd<'_>) -> Option<String> {
    let n = r.u32()? as usize;
    let mut o = Vec::new();
    for _ in 0..n.min(MAX_ITEMS) {
        o.push(area(area_of(r)?));
    }
    Some(o.join(" "))
}

/// 色（`<名前 …/>`）。指定がなければ空。
fn color(r: &mut Rd<'_>, name: &str) -> Option<String> {
    let (kind, i, tint) = (r.u8()?, r.u8()?, r.u16()? as i16);
    let c = r.take(4)?;
    let mut o = match kind >> 1 {
        0 => format!("<{name} auto=\"1\""),
        1 => format!("<{name} indexed=\"{i}\""),
        2 => format!("<{name} rgb=\"FF{:02X}{:02X}{:02X}\"", c[0], c[1], c[2]),
        3 => format!("<{name} theme=\"{i}\""),
        _ => return Some(String::new()),
    };
    if tint != 0 {
        let _ = write!(o, " tint=\"{}\"", f64::from(tint) / 32767.0);
    }
    o.push_str("/>");
    Some(o)
}

fn font(r: &mut Rd<'_>) -> Option<Font> {
    let (size, bits, bold, script) = (r.u16()?, r.u16()?, r.u16()?, r.u16()?);
    let (underline, family, charset) = (r.u8()?, r.u8()?, r.u8()?);
    r.take(1)?;
    let color = color(r, "color")?;
    Some(Font {
        size: f64::from(size) / 20.0,
        bold: bold >= 600,
        italic: bits & 2 != 0,
        strike: bits & 8 != 0,
        script,
        underline,
        family,
        charset,
        color,
        scheme: r.u8()?,
        name: r.string()?,
    })
}

/// 塗りつぶし。
fn fill(r: &mut Rd<'_>) -> Option<String> {
    let kind = r.u32()?;
    let (fg, bg) = (color(r, "fgColor")?, color(r, "bgColor")?);
    if kind != 0x28 {
        return Some(format!(
            "<fill><patternFill patternType=\"{}\">{fg}{bg}</patternFill></fill>",
            pick(&PATTERNS, kind)
        ));
    }
    let path = r.u32()? == 1;
    let v = [r.f64()?, r.f64()?, r.f64()?, r.f64()?, r.f64()?];
    let mut o = String::from("<fill><gradientFill");
    if path {
        let _ = write!(
            o,
            " type=\"path\" left=\"{}\" right=\"{}\" top=\"{}\" bottom=\"{}\">",
            v[1], v[2], v[3], v[4]
        );
    } else {
        let _ = write!(o, " degree=\"{}\">", v[0]);
    }
    for _ in 0..r.u32()?.min(256) {
        let c = color(r, "color")?;
        let _ = write!(o, "<stop position=\"{}\">{c}</stop>", r.f64()?);
    }
    o.push_str("</gradientFill></fill>");
    Some(o)
}

fn border(r: &mut Rd<'_>) -> Option<String> {
    let diagonal = r.u8()?;
    let mut sides = Vec::new();
    for n in ["top", "bottom", "left", "right", "diagonal"] {
        let line = r.u8()?;
        r.take(1)?;
        let c = color(r, "color")?;
        sides.push(format!(
            "<{n} style=\"{}\">{c}</{n}>",
            pick(&LINES, line.into())
        ));
    }
    Some(format!(
        "<border diagonalDown=\"{}\" diagonalUp=\"{}\">{}{}{}{}{}</border>",
        diagonal & 1,
        diagonal >> 1 & 1,
        sides[2],
        sides[3],
        sides[0],
        sides[1],
        sides[4]
    ))
}

fn xf(r: &mut Rd<'_>) -> Option<String> {
    let v = [r.u16()?, r.u16()?, r.u16()?, r.u16()?, r.u16()?];
    let (turn, indent, a, b) = (r.u8()?, r.u8()?, r.u8()?, r.u8()?);
    let mut o = format!(
        "<xf numFmtId=\"{}\" fontId=\"{}\" fillId=\"{}\" borderId=\"{}\"",
        v[1], v[2], v[3], v[4]
    );
    if v[0] != 0xFFFF {
        let _ = write!(o, " xfId=\"{}\"", v[0]);
    }
    for n in [
        "NumberFormat",
        "Font",
        "Fill",
        "Border",
        "Alignment",
        "Protection",
    ] {
        let _ = write!(o, " apply{n}=\"1\"");
    }
    o.push('>');
    Align {
        h: u32::from(a & 7),
        v: u32::from(a >> 3 & 7),
        wrap: a & 0x40 != 0,
        shrink: b & 1 != 0,
        turn,
        indent: indent.into(),
        locked: b & 0x10 != 0,
        hidden: b & 0x20 != 0,
    }
    .xml(&mut o);
    o.push_str("</xf>");
    Some(o)
}

/// 差分の書式。
pub(super) fn dxf(r: &mut Rd<'_>) -> Option<String> {
    r.take(4)?;
    let n = r.u16()?;
    let mut font = String::new();
    let (mut kind, mut fg, mut bg) = (None, String::new(), String::new());
    let mut lines: [String; 5] = Default::default();
    let (mut format, mut code) = (0, None);
    for _ in 0..n {
        let (id, size) = (r.u16()?, r.u16()?);
        let mut d = Rd(r.take(usize::from(size).checked_sub(4)?)?);
        match id {
            0 => kind = Some(d.u8()?),
            1 => fg = color(&mut d, "fgColor")?,
            2 => bg = color(&mut d, "bgColor")?,
            5 => font.push_str(&color(&mut d, "color")?),
            6..=9 | 11 | 12 => {
                let c = color(&mut d, "color")?;
                let k = match id {
                    6 => 2,
                    7 => 3,
                    8 => 0,
                    9 => 1,
                    _ => continue,
                };
                let n = ["left", "right", "top", "bottom"][k];
                let style = pick(&LINES, d.u16()?.into());
                lines[k] = format!("<{n} style=\"{style}\">{c}</{n}>");
            }
            25 => {
                let on = u8::from(d.u16()? >= 600);
                let _ = write!(font, "<b val=\"{on}\"/>");
            }
            26 => font.push_str(match d.u16()? {
                0 => "<u val=\"none\"/>",
                2 => "<u val=\"double\"/>",
                _ => "<u/>",
            }),
            28 => {
                let _ = write!(font, "<i val=\"{}\"/>", d.u8()?);
            }
            29 => {
                let _ = write!(font, "<strike val=\"{}\"/>", d.u8()?);
            }
            38 => {
                let n = d.u16()?;
                code = Some(d.wide(n.into())?);
            }
            41 => format = d.u16()?,
            _ => {}
        }
    }
    let mut o = format!("<dxf><font>{font}</font>");
    if let Some(c) = code {
        let _ = write!(
            o,
            "<numFmt numFmtId=\"{format}\" formatCode=\"{}\"/>",
            text(&c)
        );
    }
    if kind.is_some() || !fg.is_empty() || !bg.is_empty() {
        let _ = write!(
            o,
            "<fill><patternFill patternType=\"{}\">{fg}{bg}</patternFill></fill>",
            pick(&PATTERNS, kind.unwrap_or(1).into())
        );
    }
    if lines.iter().any(|l| !l.is_empty()) {
        let _ = write!(o, "<border>{}</border>", lines.concat());
    }
    o.push_str("</dxf>");
    Some(o)
}

fn styles(b: &[u8], book: &mut Book) -> io::Result<String> {
    let [
        mut fonts,
        mut fills,
        mut borders,
        mut formats,
        mut base,
        mut cells,
        mut dxfs,
        mut palette,
    ] = <[String; 8]>::default();
    let mut in_base = false;
    records(b, |id, mut r| match id {
        43 => {
            if let Some(f) = font(&mut r) {
                let _ = write!(fonts, "<font>{}</font>", f.xml("name"));
                book.fonts.push(f);
            }
        }
        44 => {
            if let (Some(i), Some(s)) = (r.u16(), r.string()) {
                let _ = write!(
                    formats,
                    "<numFmt numFmtId=\"{i}\" formatCode=\"{}\"/>",
                    text(&s)
                );
            }
        }
        45 => fills.push_str(&fill(&mut r).unwrap_or_else(|| "<fill/>".into())),
        46 => borders.push_str(&border(&mut r).unwrap_or_else(|| "<border/>".into())),
        626 => in_base = true,
        627 => in_base = false,
        47 => {
            let x = xf(&mut r).unwrap_or_else(|| "<xf/>".into());
            (if in_base { &mut base } else { &mut cells }).push_str(&x);
        }
        507 => dxfs.push_str(&dxf(&mut r).unwrap_or_else(|| "<dxf/>".into())),
        // 色の番号の表
        475 => {
            if let Some(c) = r.take(4) {
                let _ = write!(
                    palette,
                    "<rgbColor rgb=\"FF{:02X}{:02X}{:02X}\"/>",
                    c[0], c[1], c[2]
                );
            }
        }
        _ => {}
    })?;
    if !palette.is_empty() {
        palette = format!("<colors><indexedColors>{palette}</indexedColors></colors>");
    }
    Ok(format!(
        "<styleSheet xmlns=\"{MAIN}\"><numFmts>{formats}</numFmts><fonts>{fonts}</fonts><fills>{fills}</fills><borders>{borders}</borders><cellStyleXfs>{base}</cellStyleXfs><cellXfs>{cells}</cellXfs><dxfs>{dxfs}</dxfs>{palette}</styleSheet>"
    ))
}

/// 文字ごとの書式とふりがなのある文字列（`<si>` の中身）。
fn string_item(r: &mut Rd<'_>, fonts: &[Font]) -> Option<String> {
    let flags = r.u8()?;
    let s = r.string()?;
    let mut o = String::new();
    let mut runs = Vec::new();
    if flags & 1 != 0 {
        for _ in 0..r.u32()?.min(65_536) {
            runs.push((r.u16()?, r.u16()?));
        }
    }
    rich(&s, &runs, fonts, &mut o);
    if flags & 2 != 0 {
        let read: Vec<u16> = r.string()?.encode_utf16().collect();
        let n = r.u32()?.min(65_536);
        let mut list = Vec::new();
        for _ in 0..n {
            // 読みの始め・もとの字の始めと数
            list.push([r.u16()?, r.u16()?, r.u16()?]);
        }
        if list.is_empty() && !read.is_empty() {
            // 範囲がなければ、文字列の全体に振る
            list.push([0, 0, s.encode_utf16().count() as u16]);
        }
        for (i, p) in list.iter().enumerate() {
            let end = list.get(i + 1).map_or(read.len(), |q| q[0].into());
            let part = read.get(usize::from(p[0])..end)?;
            let _ = write!(
                o,
                "<rPh sb=\"{}\" eb=\"{}\"><t>{}</t></rPh>",
                p[1],
                u32::from(p[1]) + u32::from(p[2]),
                text(&String::from_utf16_lossy(part))
            );
        }
        o.push_str(&phonetic(r.u16()?.into(), r.u16()?));
    }
    Some(o)
}

/// 共有文字列を 1 つずつ直す。
struct Strings {
    n: usize,
}

impl Step for Strings {
    fn head(&mut self) -> String {
        format!("<sst xmlns=\"{MAIN}\">")
    }

    fn step(&mut self, id: u16, mut r: Rd<'_>, book: &Book, o: &mut String) {
        if id == 19 && self.n < MAX_STRINGS {
            self.n += 1;
            let s = string_item(&mut r, &book.fonts).unwrap_or_default();
            let _ = write!(o, "<si>{s}</si>");
        }
    }

    fn tail(&mut self, _: &Book, o: &mut String) {
        o.push_str("</sst>");
    }
}

/// ほかのブックのシートと名前の一覧。
#[derive(Default)]
struct Outer {
    sheets: Vec<String>,
    names: Vec<String>,
}

/// ほかのブック（値と名前）。
fn external(b: &[u8]) -> io::Result<(String, Outer)> {
    let mut head = String::new();
    let mut sheets: Vec<String> = Vec::new();
    let mut names: Vec<(String, String)> = Vec::new();
    let mut data = String::new();
    // 式の中の別のアプリへのつながり（DDE・OLE）なら、その項目
    let mut app = "";
    let mut items = String::new();
    let mut row = 0;
    let mut open = false;
    records(b, |id, mut r| {
        let mut one = || -> Option<()> {
            match id {
                360 => {
                    let kind = r.u16()?;
                    let (a, b) = (r.string()?, r.string()?);
                    let (a, b) = (esc(&a), esc(&b));
                    match kind {
                        0 => head = format!("<externalBook r:id=\"{a}\">"),
                        1 => {
                            app = "dde";
                            head = format!("<ddeLink ddeService=\"{a}\" ddeTopic=\"{b}\">");
                        }
                        _ => {
                            app = "ole";
                            head = format!("<oleLink r:id=\"{a}\" progId=\"{b}\">");
                        }
                    }
                }
                359 => {
                    for _ in 0..r.u32()?.min(65_536) {
                        sheets.push(r.string()?);
                    }
                }
                577 => names.push((r.string()?, String::new())),
                586 if !app.is_empty() => {
                    let f = r.u16()?;
                    let _ = write!(
                        items,
                        "<{app}Item name=\"{}\" advise=\"{}\" preferPic=\"{}\"",
                        esc(&names.last()?.0),
                        f >> 1 & 1,
                        f >> 2 & 1
                    );
                    if app == "dde" {
                        let _ = write!(items, " ole=\"{}\"", f >> 3 & 1);
                    }
                    items.push_str("/>");
                }
                585 => {
                    let (code, extra) = codes(&mut r)?;
                    let sheet = |i: u16| {
                        Some(super::sheet_prefix(
                            "",
                            sheets.get(usize::from(i))?,
                            sheets.get(usize::from(i))?,
                        ))
                    };
                    let f = Codes {
                        wide: true,
                        names: &[],
                        sheet: &sheet,
                        outer: &|_, _| None,
                        table: &|_| None,
                    };
                    let t = f.text(code, extra, (0, 0))?;
                    names.last_mut()?.1 = format!("={t}");
                }
                363 => {
                    let _ = write!(data, "<sheetData sheetId=\"{}\">", r.u32()?);
                    open = true;
                }
                364 if open => {
                    data.push_str("</sheetData>");
                    open = false;
                }
                366 => row = r.u32()?,
                367..=371 if open => {
                    let at = cell(row, r.u32()?);
                    let (t, v) = match id {
                        368 => ("n", Num(r.f64()?).to_string()),
                        369 => ("b", r.u8()?.to_string()),
                        370 => ("e", error(r.u8()?).to_owned()),
                        371 => ("str", text(&r.string()?)),
                        _ => return None,
                    };
                    let _ = write!(data, "<cell r=\"{at}\" t=\"{t}\"><v>{v}</v></cell>");
                }
                _ => {}
            }
            Some(())
        };
        let _ = one();
    })?;
    let list = Outer {
        names: names.iter().map(|n| n.0.clone()).collect(),
        sheets: sheets.clone(),
    };
    if head.is_empty() {
        return Ok((format!("<externalLink xmlns=\"{MAIN}\"/>"), list));
    }
    let mut o = format!("<externalLink xmlns=\"{MAIN}\" xmlns:r=\"{RELS}\">{head}");
    if !app.is_empty() {
        let _ = write!(
            o,
            "<{app}Items>{items}</{app}Items></{app}Link></externalLink>"
        );
        return Ok((o, list));
    }
    o.push_str("<sheetNames>");
    for s in &sheets {
        let _ = write!(o, "<sheetName val=\"{}\"/>", esc(s));
    }
    o.push_str("</sheetNames><definedNames>");
    for (n, f) in &names {
        let _ = write!(
            o,
            "<definedName name=\"{}\" refersTo=\"{}\"/>",
            esc(n),
            esc(f)
        );
    }
    let _ = write!(
        o,
        "</definedNames><sheetDataSet>{data}</sheetDataSet></externalBook></externalLink>"
    );
    Ok((o, list))
}

/// テーブル。番号と名前も返す。
fn table(b: &[u8], book: &Book) -> io::Result<(String, u32, TableNames)> {
    let mut head = String::new();
    let (mut id, mut name) = (0, String::new());
    let mut columns: Vec<(String, String, String)> = Vec::new();
    let mut style = String::new();
    let mut filter = String::new();
    records(b, |k, mut r| {
        let mut one = || -> Option<()> {
            match k {
                343 => {
                    let a = area_of(&mut r)?;
                    r.take(4)?;
                    id = r.u32()?;
                    let (top, bottom) = (r.u32()?, r.u32()?);
                    r.take(4 + 24 + 4)?;
                    r.string()?;
                    name = r.string()?;
                    head = format!(
                        " id=\"{id}\" name=\"{0}\" displayName=\"{0}\" ref=\"{1}\" headerRowCount=\"{top}\" totalsRowCount=\"{bottom}\"",
                        esc(&name),
                        area(a)
                    );
                }
                161 => filter = format!("<autoFilter ref=\"{}\"/>", area(area_of(&mut r)?)),
                347 => {
                    const KINDS: [&str; 10] = [
                        "none",
                        "average",
                        "count",
                        "countNums",
                        "max",
                        "min",
                        "sum",
                        "stdDev",
                        "var",
                        "custom",
                    ];
                    let (n, kind) = (r.u32()?, r.u32()?);
                    r.take(16)?;
                    let first = r.string()?;
                    let caption = r.string()?;
                    let total = r.string()?;
                    let name = if caption.is_empty() { first } else { caption };
                    let mut a = format!(
                        " id=\"{n}\" name=\"{}\"",
                        text(&name).replace('\n', "_x000a_")
                    );
                    if kind != 0 {
                        let _ = write!(a, " totalsRowFunction=\"{}\"", pick(&KINDS, kind));
                    } else if !total.is_empty() {
                        let _ = write!(a, " totalsRowLabel=\"{}\"", text(&total));
                    }
                    columns.push((name, a, String::new()));
                }
                351 => {
                    // 列の式（まだ自分の名前を知らないので、あとで直す）
                    r.take(1)?;
                    let (code, extra) = codes(&mut r)?;
                    let own = (name.clone(), columns.iter().map(|c| c.0.clone()).collect());
                    let mut t = HashMap::from([(id, own)]);
                    let all: &TableNames = t.entry(id).or_default();
                    let f = Codes {
                        wide: true,
                        names: &book.names,
                        sheet: &|i| book.sheets.get(usize::from(i))?.clone(),
                        outer: &|_, _| None,
                        table: &|i| (i == id).then_some(all),
                    };
                    columns.last_mut()?.2 = f.text(code, extra, (0, 0))?;
                }
                513 => {
                    let f = r.u16()?;
                    let on = |b: u32| f >> b & 1;
                    style = format!(
                        "<tableStyleInfo name=\"{}\" showFirstColumn=\"{}\" showLastColumn=\"{}\" showRowStripes=\"{}\" showColumnStripes=\"{}\"/>",
                        esc(&r.string()?),
                        on(0),
                        on(1),
                        on(2),
                        on(3)
                    );
                }
                _ => {}
            }
            Some(())
        };
        let _ = one();
    })?;
    let mut o = format!("<table xmlns=\"{MAIN}\"{head}>{filter}<tableColumns>");
    for (_, a, f) in &columns {
        let _ = write!(o, "<tableColumn{a}>");
        if !f.is_empty() {
            let _ = write!(
                o,
                "<calculatedColumnFormula>{}</calculatedColumnFormula>",
                esc(f)
            );
        }
        o.push_str("</tableColumn>");
    }
    let _ = write!(o, "</tableColumns>{style}</table>");
    Ok((o, id, (name, columns.into_iter().map(|c| c.0).collect())))
}

fn comments(b: &[u8], book: &Book) -> io::Result<String> {
    let mut authors = String::new();
    let mut list = String::new();
    let mut at = None;
    records(b, |id, mut r| {
        let mut one = || -> Option<()> {
            match id {
                632 => {
                    let _ = write!(authors, "<author>{}</author>", text(&r.string()?));
                }
                635 => at = Some((r.u32()?, area_of(&mut r)?)),
                637 => {
                    let (who, a) = at.take()?;
                    let t = string_item(&mut r, &book.fonts)?;
                    let _ = write!(
                        list,
                        "<comment ref=\"{}\" authorId=\"{who}\"><text>{t}</text></comment>",
                        cell(a[0], a[2])
                    );
                }
                _ => {}
            }
            Some(())
        };
        let _ = one();
    })?;
    Ok(format!(
        "<comments xmlns=\"{MAIN}\"><authors>{authors}</authors><commentList>{list}</commentList></comments>"
    ))
}

/// まだ式を戻していない名前。
struct Raw {
    flags: u32,
    sheet: u32,
    name: String,
    code: Vec<u8>,
    extra: Vec<u8>,
}

/// ブックの設定の、途中まで直したもの。
#[derive(Default)]
struct Main {
    sheets: Vec<String>,
    names: Vec<Raw>,
    /// シートの組（ブック・始め・終わり）
    pairs: Vec<(u32, i32, i32)>,
    /// ほかのブックなら、その番号（1 から）
    books: Vec<Option<usize>>,
    /// ほかのブックの部品の関連
    outer: Vec<String>,
    before: String,
    after: String,
}

fn main_part(b: &[u8]) -> io::Result<Main> {
    let mut m = Main::default();
    let mut head = String::new();
    let mut protect = String::new();
    let mut hash = String::new();
    let mut list = String::new();
    records(b, |id, mut r| {
        let mut one = || -> Option<()> {
            match id {
                153 => head = format!("<workbookPr date1904=\"{}\"/>", r.u32()? & 1),
                534 => {
                    let pwd = r.u16()?;
                    r.take(2)?;
                    let f = r.u16()?;
                    protect = format!(
                        " lockStructure=\"{}\" lockWindows=\"{}\"",
                        f & 1,
                        f >> 1 & 1
                    );
                    if pwd != 0 {
                        let _ = write!(protect, " workbookPassword=\"{pwd:04X}\"");
                    }
                }
                677 => {
                    let spin = r.u32()?;
                    r.take(4)?;
                    let f = r.u16()?;
                    protect = format!(
                        " lockStructure=\"{}\" lockWindows=\"{}\"",
                        f & 1,
                        f >> 1 & 1
                    );
                    hash = digest(
                        &mut r,
                        spin,
                        [
                            "workbookAlgorithmName",
                            "workbookHashValue",
                            "workbookSaltValue",
                            "workbookSpinCount",
                        ],
                    )?;
                }
                156 if m.sheets.len() < MAX_ITEMS => {
                    let (state, k) = (r.u32()?, r.u32()?);
                    let (rel, name) = (r.string()?, r.string()?);
                    let _ = write!(
                        list,
                        "<sheet name=\"{}\" sheetId=\"{k}\" state=\"{}\" r:id=\"{}\"/>",
                        esc(&name),
                        pick(&["visible", "hidden", "veryHidden"], state),
                        esc(&rel)
                    );
                    m.sheets.push(name);
                }
                357 | 358 | 667 => m.books.push(None),
                355 => {
                    m.outer.push(r.string()?);
                    m.books.push(Some(m.outer.len()));
                }
                362 => {
                    for _ in 0..r.u32()?.min(65_536) {
                        m.pairs.push((r.u32()?, r.u32()? as i32, r.u32()? as i32));
                    }
                }
                39 if m.names.len() < MAX_ITEMS => {
                    let flags = r.u32()?;
                    r.take(1)?;
                    let (sheet, mut name) = (r.u32()?, r.string()?);
                    // Excel が決めた名前
                    if flags & 0x20 != 0 {
                        name.insert_str(0, "_xlnm.");
                    }
                    // 式が読めなくても、番号がずれないようにする
                    let (code, extra) = codes(&mut r).unwrap_or_default();
                    m.names.push(Raw {
                        flags,
                        sheet,
                        name,
                        code: code.to_vec(),
                        extra: extra.to_vec(),
                    });
                }
                157 => {
                    r.take(8)?;
                    let (n, delta) = (r.u32()?, r.f64()?);
                    r.take(4)?;
                    let f = r.u16()?;
                    m.after = format!(
                        "<calcPr iterate=\"{}\" iterateCount=\"{n}\" iterateDelta=\"{delta}\"/>",
                        f >> 2 & 1
                    );
                }
                _ => {}
            }
            Some(())
        };
        let _ = one();
    })?;
    if !protect.is_empty() {
        protect = format!("<workbookProtection{protect}{hash}/>");
    }
    m.before = format!(
        "<workbook xmlns=\"{MAIN}\" xmlns:r=\"{RELS}\">{head}{protect}<sheets>{list}</sheets>"
    );
    Ok(m)
}

/// 保護のパスワードの控え（属性）。
fn digest(r: &mut Rd<'_>, spin: u32, names: [&str; 4]) -> Option<String> {
    let n = r.u32()? as usize;
    let h = r.take(n)?;
    let n = r.u32()? as usize;
    let s = r.take(n)?;
    Some(format!(
        " {}=\"{}\" {}=\"{}\" {}=\"{}\" {}=\"{spin}\"",
        names[0],
        esc(&r.string()?),
        names[1],
        base64(h),
        names[2],
        base64(s),
        names[3]
    ))
}

fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::new();
    for c in b.chunks(3) {
        let n = u32::from(c[0]) << 16
            | u32::from(*c.get(1).unwrap_or(&0)) << 8
            | u32::from(*c.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= c.len() {
                o.push(char::from(T[(n >> (18 - 6 * k) & 63) as usize]));
            } else {
                o.push('=');
            }
        }
    }
    o
}

/// 部品の記録を 1 つずつ XML にするもの。
trait Step: Send {
    fn head(&mut self) -> String;
    fn step(&mut self, id: u16, r: Rd<'_>, book: &Book, o: &mut String);
    fn tail(&mut self, book: &Book, o: &mut String);
}

/// 直しながら読む部品。
struct Stream<S> {
    from: io::BufReader<EntryReader>,
    book: Arc<Book>,
    step: S,
    buf: Vec<u8>,
    out: String,
    pos: usize,
    end: bool,
}

impl<S: Step> Read for Stream<S> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        if self.pos == self.out.len() {
            self.out.clear();
            self.pos = 0;
            while !self.end && self.out.len() < STEP {
                match record(&mut self.from, &mut self.buf)? {
                    Some(id) => {
                        self.step.step(id, Rd(&self.buf), &self.book, &mut self.out);
                    }
                    None => {
                        self.end = true;
                        self.step.tail(&self.book, &mut self.out);
                    }
                }
            }
        }
        let rest = &self.out.as_bytes()[self.pos..];
        let n = rest.len().min(to.len());
        to[..n].copy_from_slice(&rest[..n]);
        self.pos += n;
        Ok(n)
    }
}

impl<S: Step> Made for Stream<S> {
    fn consumed(&self) -> u64 {
        self.from.get_ref().consumed()
    }
}

/// 直しながら読む部品を足す。
fn stream<S: Step + 'static>(
    zip: &mut Zip,
    plain: &Arc<Zip>,
    book: &Arc<Book>,
    part: &str,
    make: fn() -> S,
) {
    let (from, book, name) = (plain.clone(), book.clone(), part.to_owned());
    let open = move || -> io::Result<Box<dyn Made>> {
        let r = from.stream(&name)?.ok_or_else(broken)?;
        let mut step = make();
        Ok(Box::new(Stream {
            from: io::BufReader::with_capacity(64 << 10, r),
            book: book.clone(),
            out: step.head(),
            step,
            buf: Vec::new(),
            pos: 0,
            end: false,
        }))
    };
    let size = plain.packed(part);
    zip.swap(part, Swap::Stream(Arc::new(open), size));
}

fn bytes(zip: &mut Zip, part: &str, xml: String) {
    zip.swap(part, Swap::Bytes(xml.into_bytes().into()));
}

/// 読みながら分かった、直せなかったもの。
pub(crate) struct Losses(Arc<Book>);

impl Losses {
    pub(crate) fn list(&self) -> Vec<&'static str> {
        self.0.lost.lock().unwrap().iter().copied().collect()
    }
}

/// ブックの部品を XML に直して、入れ物に足す。
pub(crate) fn convert(zip: &mut Zip, main: &str) -> io::Result<Losses> {
    let plain = Arc::new(zip.plain());
    let get = |part: &str| plain.read(part, MAX_PART);
    let links = rels(&plain, main)?;
    let mut book = Book::default();
    let m = main_part(&get(main)?.ok_or_else(broken)?)?;
    let part = |kind: &str| links.iter().find(|r| r.kind == kind && !r.external);
    if let Some(r) = part("styles")
        && let Some(b) = get(&r.target)?
    {
        let xml = styles(&b, &mut book)?;
        bytes(zip, &r.target, xml);
    }
    for id in &m.outer {
        let hit = links.iter().find(|r| r.id == *id && !r.external);
        let list = match hit.map(|r| get(&r.target)).transpose()?.flatten() {
            Some(b) => {
                let (xml, outer) = external(&b)?;
                bytes(zip, &hit.unwrap().target, xml);
                outer
            }
            None => Outer::default(),
        };
        book.outer.push(list);
    }
    book.names = m.names.iter().map(|n| n.name.clone()).collect();
    for (k, first, last) in &m.pairs {
        let own = m.books.get(*k as usize).copied().flatten();
        book.books.push(own);
        let list = own.map_or(&m.sheets, |n| {
            book.outer.get(n - 1).map_or(&m.sheets, |o| &o.sheets)
        });
        let at = |i: i32| usize::try_from(i).ok().and_then(|i| list.get(i));
        let mark = own.map_or(String::new(), |n| format!("[{n}]"));
        let pair = at(*first).zip(at(*last));
        (book.sheets).push(pair.map(|(a, b)| super::sheet_prefix(&mark, a, b)));
    }
    for r in links.iter().filter(|r| r.kind == "worksheet") {
        for r in rels(&plain, &r.target)? {
            match &*r.kind {
                "table" => {
                    if let Some(b) = get(&r.target)? {
                        let (xml, id, names) = table(&b, &book)?;
                        bytes(zip, &r.target, xml);
                        book.tables.insert(id, names);
                    }
                }
                "comments" => {
                    if let Some(b) = get(&r.target)? {
                        let xml = comments(&b, &book)?;
                        bytes(zip, &r.target, xml);
                    }
                }
                "pivotTable" if !r.external => {
                    bytes(zip, &r.target, "<none/>".to_owned());
                }
                "queryTable" if !r.external => {
                    bytes(zip, &r.target, "<none/>".to_owned());
                    book.lose("外部データの接続");
                }
                _ => {}
            }
        }
    }
    let mut o = m.before;
    if !m.outer.is_empty() {
        o.push_str("<externalReferences>");
        for id in &m.outer {
            let _ = write!(o, "<externalReference r:id=\"{}\"/>", esc(id));
        }
        o.push_str("</externalReferences>");
    }
    o.push_str("<definedNames>");
    for n in &m.names {
        // 関数・マクロの名前は、式の中の番号のためだけにある
        if n.flags & 0b1010 != 0 {
            continue;
        }
        let Some(t) = book.formula(&n.code, &n.extra, (0, 0)) else {
            book.lose("定義された名前の一部");
            continue;
        };
        // スライサーの名前は、スライサーと一緒に外す
        if t == "#N/A" && part("slicerCache").is_some() {
            continue;
        }
        let _ = write!(o, "<definedName name=\"{}\"", esc(&n.name));
        if n.sheet != u32::MAX {
            let _ = write!(o, " localSheetId=\"{}\"", n.sheet);
        }
        let _ = write!(o, " hidden=\"{}\">{}</definedName>", n.flags & 1, esc(&t));
    }
    let _ = write!(o, "</definedNames>{}</workbook>", m.after);
    bytes(zip, main, o);
    // 直さない部品とのつながりは外す
    let mut o = String::from(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for r in &links {
        match &*r.kind {
            "calcChain" => continue,
            "connections" | "powerPivotData" => {
                book.lose("外部データの接続");
                continue;
            }
            "slicerCache" | "timelineCache" => {
                book.lose("スライサー");
                continue;
            }
            _ => {}
        }
        let _ = write!(
            o,
            "<Relationship Id=\"{}\" Type=\"{}\" Target=\"{}{}\"{}/>",
            esc(&r.id),
            esc(&r.full),
            if r.external { "" } else { "/" },
            esc(&r.target),
            if r.external {
                " TargetMode=\"External\""
            } else {
                ""
            }
        );
    }
    o.push_str("</Relationships>");
    let (dir, file) = main.rsplit_once('/').unwrap_or(("", main));
    let dir = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    bytes(zip, &format!("{dir}_rels/{file}.rels"), o);
    let book = Arc::new(book);
    for r in links.iter().filter(|r| !r.external) {
        match &*r.kind {
            "worksheet" => stream(zip, &plain, &book, &r.target, || Sheet::new(false)),
            "chartsheet" => stream(zip, &plain, &book, &r.target, || Sheet::new(true)),
            "sharedStrings" => stream(zip, &plain, &book, &r.target, || Strings { n: 0 }),
            _ => {}
        }
    }
    Ok(Losses(book))
}

/// 次の記録を見てから書くセル。
struct Held {
    row: u32,
    col: u32,
    /// `<c …>` まで
    head: String,
    /// `<v>…</v>`
    value: String,
    code: Vec<u8>,
    extra: Vec<u8>,
}

/// シートを直す。
struct Sheet {
    chart: bool,
    /// 既定の行の高さ
    height: u16,
    row: Option<u32>,
    col: u32,
    held: Option<Held>,
    /// 次のセルから始まるデータテーブル
    table: Option<String>,
    /// 共有式の本体のあるセル → 番号
    shared: HashMap<(u32, u32), u32>,
    /// 条件付き書式の範囲（拡張のほうは、中身の後に書く）と、その左上
    area: String,
    corner: (u32, u32),
    /// 拡張の色の名前の順
    colors: std::vec::IntoIter<&'static str>,
    /// 拡張のルールを書いているか
    rule: bool,
    /// 保護を書いた
    guarded: bool,
}

const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";

pub(super) const ICONS: [&str; 20] = [
    "3Arrows",
    "3ArrowsGray",
    "3Flags",
    "3TrafficLights1",
    "3TrafficLights2",
    "3Signs",
    "3Symbols",
    "3Symbols2",
    "4Arrows",
    "4ArrowsGray",
    "4RedToBlack",
    "4Rating",
    "4TrafficLights",
    "5Arrows",
    "5ArrowsGray",
    "5Rating",
    "5Quarters",
    "3Stars",
    "3Triangles",
    "5Boxes",
];

pub(super) const DYNAMIC: [&str; 40] = [
    "null",
    "aboveAverage",
    "belowAverage",
    "null",
    "null",
    "null",
    "null",
    "null",
    "tomorrow",
    "today",
    "yesterday",
    "nextWeek",
    "thisWeek",
    "lastWeek",
    "nextMonth",
    "thisMonth",
    "lastMonth",
    "nextQuarter",
    "thisQuarter",
    "lastQuarter",
    "nextYear",
    "thisYear",
    "lastYear",
    "yearToDate",
    "Q1",
    "Q2",
    "Q3",
    "Q4",
    "M1",
    "M2",
    "M3",
    "M4",
    "M5",
    "M6",
    "M7",
    "M8",
    "M9",
    "M10",
    "M11",
    "M12",
];

pub(super) const PERIODS: [&str; 10] = [
    "today",
    "tomorrow",
    "yesterday",
    "last7Days",
    "lastMonth",
    "nextMonth",
    "thisWeek",
    "nextWeek",
    "lastWeek",
    "thisMonth",
];

pub(super) const COMPARE: [&str; 8] = [
    "between",
    "notBetween",
    "equal",
    "notEqual",
    "greaterThan",
    "lessThan",
    "greaterThanOrEqual",
    "lessThanOrEqual",
];

impl Sheet {
    fn new(chart: bool) -> Sheet {
        Sheet {
            chart,
            height: 0,
            row: None,
            col: 0,
            held: None,
            table: None,
            shared: HashMap::new(),
            area: String::new(),
            corner: (0, 0),
            colors: Vec::new().into_iter(),
            rule: false,
            guarded: false,
        }
    }

    /// 置いておいたセルを書く。`f` は、式の要素（なければ、持っている式から作る）。
    fn flush(&mut self, f: Option<String>, book: &Book, o: &mut String) {
        let Some(h) = self.held.take() else { return };
        let f = f.or_else(|| {
            if h.code.is_empty() {
                return None;
            }
            if let Some(at) = points_to(true, &h.code, &h.extra) {
                let si = self.shared.get(&at)?;
                return Some(format!("<f t=\"shared\" si=\"{si}\"/>"));
            }
            match book.formula(&h.code, &h.extra, (h.row, h.col)) {
                Some(t) => Some(format!("<f>{}</f>", esc(&t))),
                None => {
                    book.lose("式の一部（値だけ残します）");
                    None
                }
            }
        });
        o.push_str(&h.head);
        o.push_str(&f.unwrap_or_default());
        o.push_str(&h.value);
        o.push_str("</c>");
    }

    /// セル。
    fn cell(&mut self, id: u16, r: &mut Rd<'_>, book: &Book, o: &mut String) -> Option<()> {
        let row = self.row?;
        let short = (12..=18).contains(&id);
        let col = if short { self.col } else { r.u32()? };
        self.col = col.saturating_add(1);
        let style = r.u32()?;
        let show = if style >> 24 & 1 != 0 {
            " ph=\"1\""
        } else {
            ""
        };
        let style = style & 0xFF_FFFF;
        let id = if short { id - 11 } else { id };
        let (t, v) = match id {
            1 => ("n", String::new()),
            2 => ("n", Num(rk(r.u32()?)).to_string()),
            3 | 11 => ("e", error(r.u8()?).to_owned()),
            4 | 10 => ("b", r.u8()?.to_string()),
            5 | 9 => ("n", Num(r.f64()?).to_string()),
            6 | 8 => ("str", text(&r.string()?)),
            7 => ("s", r.u32()?.to_string()),
            62 => {
                let s = string_item(r, &book.fonts)?;
                let _ = write!(
                    o,
                    "<c r=\"{}\" s=\"{style}\"{show} t=\"inlineStr\"><is>{s}</is></c>",
                    cell(row, col)
                );
                return Some(());
            }
            _ => return None,
        };
        let head = format!("<c r=\"{}\" s=\"{style}\"{show} t=\"{t}\">", cell(row, col));
        let value = if id == 1 {
            String::new()
        } else {
            format!("<v>{v}</v>")
        };
        if !(8..=11).contains(&id) {
            let f = self.table.take().unwrap_or_default();
            let _ = write!(o, "{head}{f}{value}</c>");
            return Some(());
        }
        r.take(2)?;
        let (code, extra) = codes(r).unwrap_or_default();
        self.held = Some(Held {
            row,
            col,
            head,
            value,
            code: code.to_vec(),
            extra: extra.to_vec(),
        });
        Some(())
    }

    /// 直前のセルにかかる、配列数式・共有式・データテーブル。
    fn group(&mut self, id: u16, r: &mut Rd<'_>, book: &Book) -> Option<String> {
        let a = area_of(r)?;
        if id == 428 {
            let v = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
            let f = r.u8()?;
            let at = |r: u32, c: u32| sound([r, r, c, c]).then(|| cell(r, c));
            let mut o = format!(
                "<f t=\"dataTable\" ref=\"{}\" dt2D=\"{}\" dtr=\"{}\" del1=\"{}\" del2=\"{}\" r1=\"{}\"",
                area(a),
                f >> 1 & 1,
                f & 1,
                f >> 2 & 1,
                f >> 3 & 1,
                at(v[0], v[1])?
            );
            if f & 2 != 0 {
                let _ = write!(o, " r2=\"{}\"", at(v[2], v[3])?);
            }
            o.push_str("/>");
            return Some(o);
        }
        let h = self.held.as_ref()?;
        let base = (h.row, h.col);
        if id == 426 {
            r.take(1)?;
        }
        let (code, extra) = codes(r)?;
        let Some(t) = book.formula(code, extra, base) else {
            book.lose("式の一部（値だけ残します）");
            return None;
        };
        if id == 426 {
            return Some(format!(
                "<f t=\"array\" ref=\"{}\">{}</f>",
                area(a),
                esc(&t)
            ));
        }
        let si = self.shared.len() as u32;
        self.shared.insert(base, si);
        Some(format!(
            "<f t=\"shared\" ref=\"{}\" si=\"{si}\">{}</f>",
            area(a),
            esc(&t)
        ))
    }

    fn row(&mut self, r: &mut Rd<'_>, o: &mut String) -> Option<()> {
        let (row, style, ht) = (r.u32()?, r.u32()?, r.u16()?);
        r.take(1)?;
        let f = r.u8()?;
        if self.row.is_some() {
            o.push_str("</row>");
        }
        self.row = Some(row);
        self.col = 0;
        let _ = write!(o, "<row r=\"{}\"", u64::from(row) + 1);
        if f & 0x40 != 0 {
            let _ = write!(o, " s=\"{style}\" customFormat=\"1\"");
        }
        if ht != self.height || f & 0x20 != 0 {
            let _ = write!(o, " ht=\"{}\"", f64::from(ht) / 20.0);
        }
        if f & 0x20 != 0 {
            o.push_str(" customHeight=\"1\"");
        }
        if f & 0x10 != 0 {
            o.push_str(" hidden=\"1\"");
        }
        if f & 7 != 0 {
            let _ = write!(o, " outlineLevel=\"{}\"", f & 7);
        }
        o.push('>');
        Some(())
    }

    /// 条件付き書式のルールの始まり。
    fn rule(&mut self, r: &mut Rd<'_>, more: bool, book: &Book, o: &mut String) -> Option<()> {
        let (kind, form, dxf, order, n) = (r.u32()?, r.u32()?, r.u32()?, r.u32()? as i32, r.u32()?);
        r.take(8)?;
        let f = r.u16()?;
        let sizes = [r.u32()?, r.u32()?, r.u32()?];
        let words = r.string()?;
        let p = if more { "x14:" } else { "" };
        let mut a = String::new();
        let name = match (kind, form) {
            (1, _) => {
                let _ = write!(a, " operator=\"{}\"", pick(&COMPARE, n.wrapping_sub(1)));
                "cellIs"
            }
            (3, _) => "colorScale",
            (4, _) => "dataBar",
            (5, _) => {
                let _ = write!(
                    a,
                    " rank=\"{n}\" bottom=\"{}\" percent=\"{}\"",
                    f >> 3 & 1,
                    f >> 4 & 1
                );
                "top10"
            }
            (6, _) => "iconSet",
            (_, 0x07) => "uniqueValues",
            (_, 0x1B) => "duplicateValues",
            (_, 0x08) => {
                let i = n.min(3) as usize;
                let _ = write!(
                    a,
                    " operator=\"{}\" text=\"{}\"",
                    ["containsText", "notContains", "beginsWith", "endsWith"][i],
                    text(&words)
                );
                ["containsText", "notContainsText", "beginsWith", "endsWith"][i]
            }
            (_, 0x09) => "containsBlanks",
            (_, 0x0A) => "notContainsBlanks",
            (_, 0x0B) => "containsErrors",
            (_, 0x0C) => "notContainsErrors",
            (_, 0x0F..=0x18) => {
                let _ = write!(a, " timePeriod=\"{}\"", pick(&PERIODS, form - 0x0F));
                "timePeriod"
            }
            (_, 0x19 | 0x1A | 0x1D | 0x1E) => {
                let _ = write!(
                    a,
                    " aboveAverage=\"{}\" equalAverage=\"{}\"",
                    u8::from(matches!(form, 0x19 | 0x1D)),
                    u8::from(form >= 0x1D)
                );
                if n > 0 {
                    let _ = write!(a, " stdDev=\"{n}\"");
                }
                "aboveAverage"
            }
            _ => "expression",
        };
        let _ = write!(o, "<{p}cfRule type=\"{name}\"{a}");
        if order >= 0 {
            let _ = write!(o, " priority=\"{order}\"");
        }
        if dxf != u32::MAX && !more {
            let _ = write!(o, " dxfId=\"{dxf}\"");
        }
        if f & 2 != 0 {
            o.push_str(" stopIfTrue=\"1\"");
        }
        if !more {
            o.push('>');
            for n in sizes {
                if n == 0 {
                    continue;
                }
                let t = codes(r).and_then(|(c, x)| book.formula(c, x, self.corner));
                match t {
                    Some(t) => {
                        let _ = write!(o, "<formula>{}</formula>", esc(&t));
                    }
                    None => book.lose("条件付き書式の一部"),
                }
            }
            return Some(());
        }
        let _ = write!(o, " id=\"{}\">", guid(r)?);
        Some(())
    }

    /// 条件付き書式のしきい値。
    fn limit(&self, r: &mut Rd<'_>, more: bool, book: &Book, o: &mut String) -> Option<()> {
        let mut own = None;
        if more && r.u32()? & 4 != 0 {
            own = extended(r).and_then(|(c, x)| book.formula(c, x, self.corner));
        }
        let (kind, n) = (r.u32()?, r.f64()?);
        // 前の数は、後の数に意味があるか
        let (set, up) = (r.u32()?, r.u32()?);
        let gte = set == 0 || up != 0;
        if r.u32()? > 0 && !more {
            own = codes(r).and_then(|(c, x)| book.formula(c, x, self.corner));
        }
        let name = match kind {
            1 => "num",
            2 => "min",
            3 => "max",
            4 => "percent",
            5 => "percentile",
            7 => "formula",
            8 => "autoMin",
            9 => "autoMax",
            _ => return None,
        };
        let v = match (kind, own) {
            (2 | 3 | 8 | 9, _) => String::new(),
            (_, Some(t)) => esc(&t),
            _ => Num(n).to_string(),
        };
        let p = if more { "x14:" } else { "" };
        let _ = write!(o, "<{p}cfvo type=\"{name}\"");
        if !gte && matches!(kind, 1 | 4 | 5 | 7) {
            o.push_str(" gte=\"0\"");
        }
        if v.is_empty() {
            o.push_str("/>");
        } else if more {
            let _ = write!(o, "><xm:f>{v}</xm:f></x14:cfvo>");
        } else {
            let _ = write!(o, " val=\"{v}\"/>");
        }
        Some(())
    }

    /// 図・フィルター・印刷などの設定。
    fn part(&mut self, id: u16, mut r: Rd<'_>, book: &Book, o: &mut String) -> Option<()> {
        match id {
            147 => {
                let b = r.take(3)?;
                let f = u32::from(b[0]) | u32::from(b[1]) << 8;
                o.push_str("<sheetPr>");
                let c = color(&mut r, "tabColor")?;
                if !c.contains(" auto=") {
                    o.push_str(&c);
                }
                let _ = write!(
                    o,
                    "<outlinePr summaryBelow=\"{}\" summaryRight=\"{}\"/><pageSetUpPr fitToPage=\"{}\"/></sheetPr>",
                    f >> 6 & 1,
                    f >> 7 & 1,
                    f >> 8 & 1
                );
            }
            651 => {
                r.take(2)?;
                let c = color(&mut r, "tabColor")?;
                if !c.contains(" auto=") {
                    let _ = write!(o, "<sheetPr>{c}</sheetPr>");
                }
            }
            133 => o.push_str("<sheetViews>"),
            134 => o.push_str("</sheetViews>"),
            137 => {
                let f = r.u16()?;
                let _ = write!(o, "<sheetView showGridLines=\"{}\">", f >> 2 & 1);
            }
            138 => o.push_str("</sheetView>"),
            151 => {
                let (x, y) = (r.f64()?, r.f64()?);
                r.take(12)?;
                if r.u8()? & 1 != 0 {
                    let _ = write!(o, "<pane xSplit=\"{x}\" ySplit=\"{y}\" state=\"frozen\"/>");
                }
            }
            485 => {
                let (width, base, height, f) = (r.u32()?, r.u16()?, r.u16()?, r.u16()?);
                self.height = height;
                let _ = write!(
                    o,
                    "<sheetFormatPr baseColWidth=\"{base}\" defaultRowHeight=\"{}\" customHeight=\"{}\" zeroHeight=\"{}\"",
                    f64::from(height) / 20.0,
                    f & 1,
                    f >> 1 & 1
                );
                if width != u32::MAX {
                    let _ = write!(o, " defaultColWidth=\"{}\"", f64::from(width) / 256.0);
                }
                o.push_str("/>");
            }
            390 => o.push_str("<cols>"),
            391 => o.push_str("</cols>"),
            60 => {
                let (a, b, w, s, f) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u16()?);
                let _ = write!(
                    o,
                    "<col min=\"{}\" max=\"{}\" width=\"{}\" style=\"{s}\"",
                    u64::from(a) + 1,
                    u64::from(b) + 1,
                    f64::from(w) / 256.0
                );
                if f & 1 != 0 {
                    o.push_str(" hidden=\"1\"");
                }
                if f & 2 != 0 {
                    o.push_str(" customWidth=\"1\"");
                }
                if f >> 8 & 7 != 0 {
                    let _ = write!(o, " outlineLevel=\"{}\"", f >> 8 & 7);
                }
                o.push_str("/>");
            }
            176 => {
                let _ = write!(o, "<mergeCell ref=\"{}\"/>", area(area_of(&mut r)?));
            }
            494 => {
                let a = area_of(&mut r)?;
                let (rel, to, tip, show) = (r.string()?, r.string()?, r.string()?, r.string()?);
                let _ = write!(o, "<hyperlinks><hyperlink ref=\"{}\"", area(a));
                let all = [
                    ("r:id", rel),
                    ("location", to),
                    ("tooltip", tip),
                    ("display", show),
                ];
                for (n, v) in all {
                    if !v.is_empty() {
                        let _ = write!(o, " {n}=\"{}\"", text(&v));
                    }
                }
                o.push_str("/></hyperlinks>");
            }
            500 => o.push_str("<scenarios>"),
            501 => o.push_str("</scenarios>"),
            502 => {
                r.take(2)?;
                let (lock, hide) = (r.u32()?, r.u32()?);
                let (name, note, user) = (r.string()?, r.string()?, r.string()?);
                let _ = write!(
                    o,
                    "<scenario name=\"{}\" locked=\"{}\" hidden=\"{}\" comment=\"{}\" user=\"{}\">",
                    text(&name),
                    lock & 1,
                    hide & 1,
                    text(&note),
                    text(&user)
                );
            }
            503 => o.push_str("</scenario>"),
            504 => {
                let (row, col, gone) = (r.u32()?, r.u32()?, r.u32()?);
                r.take(6)?;
                let _ = write!(
                    o,
                    "<inputCells r=\"{}\" deleted=\"{}\" val=\"{}\"/>",
                    cell(row, col),
                    gone & 1,
                    text(&r.string()?)
                );
            }
            _ => return self.print(id, r, o).or_else(|| self.tests(id, r, book, o)),
        }
        Some(())
    }

    /// 印刷・図・保護の設定。
    fn print(&mut self, id: u16, mut r: Rd<'_>, o: &mut String) -> Option<()> {
        match id {
            476 => {
                o.push_str("<pageMargins");
                for n in ["left", "right", "top", "bottom", "header", "footer"] {
                    let _ = write!(o, " {n}=\"{}\"", r.f64()?);
                }
                o.push_str("/>");
            }
            477 => {
                let f = r.u16()?;
                let _ = write!(
                    o,
                    "<printOptions horizontalCentered=\"{}\" verticalCentered=\"{}\" headings=\"{}\" gridLines=\"{}\"/>",
                    f & 1,
                    f >> 1 & 1,
                    f >> 2 & 1,
                    f >> 3 & 1
                );
            }
            478 => {
                let (paper, scale) = (r.u32()?, r.u32()?);
                r.take(8)?;
                let (copies, first, wide, tall) = (r.u32()?, r.u32()? as i32, r.u32()?, r.u32()?);
                let f = u32::from(r.u16()?);
                let _ = write!(
                    o,
                    "<pageSetup paperSize=\"{paper}\" firstPageNumber=\"{first}\" fitToWidth=\"{wide}\" fitToHeight=\"{tall}\" pageOrder=\"{}\" orientation=\"{}\" blackAndWhite=\"{}\" draft=\"{}\" useFirstPageNumber=\"{}\"",
                    pick(&["downThenOver", "overThenDown"], f & 1),
                    pick(&["portrait", "landscape"], f >> 1 & 1),
                    f >> 3 & 1,
                    f >> 4 & 1,
                    f >> 7 & 1
                );
                if scale != 100 {
                    let _ = write!(o, " scale=\"{scale}\"");
                }
                if copies > 1 {
                    let _ = write!(o, " copies=\"{copies}\"");
                }
                if f >> 5 & 1 == 1 {
                    let _ = write!(
                        o,
                        " cellComments=\"{}\"",
                        pick(&["asDisplayed", "atEnd"], f >> 8 & 1)
                    );
                }
                if f >> 9 & 3 != 0 {
                    let _ = write!(
                        o,
                        " errors=\"{}\"",
                        pick(&["displayed", "blank", "dash", "NA"], f >> 9 & 3)
                    );
                }
                o.push_str("/>");
            }
            // グラフだけのシート
            652 => {
                let paper = r.u32()?;
                r.take(8)?;
                let (copies, first) = (r.u32()?, r.u32()? as i32);
                let f = u32::from(r.u16()?);
                let _ = write!(
                    o,
                    "<pageSetup paperSize=\"{paper}\" copies=\"{copies}\" firstPageNumber=\"{first}\" orientation=\"{}\" blackAndWhite=\"{}\" draft=\"{}\" useFirstPageNumber=\"{}\"/>",
                    pick(&["portrait", "landscape"], f & 1),
                    f >> 2 & 1,
                    f >> 3 & 1,
                    f >> 5 & 1
                );
            }
            479 => {
                let f = r.u16()?;
                let on = |b: u16| f >> b & 1;
                let _ = write!(
                    o,
                    "<headerFooter differentOddEven=\"{}\" differentFirst=\"{}\" scaleWithDoc=\"{}\" alignWithMargins=\"{}\">",
                    on(0),
                    on(1),
                    on(2),
                    on(3)
                );
                for n in [
                    "oddHeader",
                    "oddFooter",
                    "evenHeader",
                    "evenFooter",
                    "firstHeader",
                    "firstFooter",
                ] {
                    let t = r.string()?;
                    if !t.is_empty() {
                        let _ = write!(o, "<{n}>{}</{n}>", text(&t));
                    }
                }
                o.push_str("</headerFooter>");
            }
            392 => o.push_str("<rowBreaks>"),
            393 => o.push_str("</rowBreaks>"),
            394 => o.push_str("<colBreaks>"),
            395 => o.push_str("</colBreaks>"),
            396 => {
                let (i, a, b, man) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
                let _ = write!(
                    o,
                    "<brk id=\"{i}\" min=\"{a}\" max=\"{b}\" man=\"{}\"/>",
                    u8::from(man != 0)
                );
            }
            550..=552 | 562 => {
                let n = match id {
                    550 => "drawing",
                    551 => "legacyDrawing",
                    552 => "legacyDrawingHF",
                    _ => "picture",
                };
                let _ = write!(o, "<{n} r:id=\"{}\"/>", esc(&r.string()?));
            }
            // 新しい控えのある保護の後には、同じ保護がもう一度書かれている
            535 if self.guarded => {}
            535 | 678 => {
                self.guarded = id == 678;
                let spin = if id == 678 { r.u32()? } else { 0 };
                let pwd = if id == 535 { r.u16()? } else { 0 };
                if r.u32()? == 0 {
                    return Some(());
                }
                o.push_str("<sheetProtection sheet=\"1\"");
                for n in [
                    "objects",
                    "scenarios",
                    "formatCells",
                    "formatColumns",
                    "formatRows",
                    "insertColumns",
                    "insertRows",
                    "insertHyperlinks",
                    "deleteColumns",
                    "deleteRows",
                    "selectLockedCells",
                    "sort",
                    "autoFilter",
                    "pivotTables",
                    "selectUnlockedCells",
                ] {
                    let _ = write!(o, " {n}=\"{}\"", u8::from(r.u32()? == 0));
                }
                if pwd != 0 {
                    let _ = write!(o, " password=\"{pwd:04X}\"");
                }
                if id == 678 {
                    let names = ["algorithmName", "hashValue", "saltValue", "spinCount"];
                    o.push_str(&digest(&mut r, spin, names)?);
                }
                o.push_str("/>");
            }
            _ => return None,
        }
        Some(())
    }

    /// フィルター・入力規則・条件付き書式・スパークライン。
    fn tests(&mut self, id: u16, mut r: Rd<'_>, book: &Book, o: &mut String) -> Option<()> {
        match id {
            161 => {
                let _ = write!(o, "<autoFilter ref=\"{}\">", area(area_of(&mut r)?));
            }
            162 => o.push_str("</autoFilter>"),
            163 => {
                let (c, f) = (r.u32()?, r.u16()?);
                let _ = write!(o, "<filterColumn colId=\"{c}\" hiddenButton=\"{}\">", f & 1);
            }
            164 => o.push_str("</filterColumn>"),
            165 => {
                let _ = write!(o, "<filters blank=\"{}\">", u8::from(r.u32()? != 0));
            }
            5081 => {
                r.take(4)?;
                let _ = write!(o, "<filters blank=\"{}\">", u8::from(r.u32()? != 0));
            }
            166 | 5082 => o.push_str("</filters>"),
            167 => {
                let _ = write!(o, "<filter val=\"{}\"/>", text(&r.string()?));
            }
            175 | 5094 => {
                if id == 5094 {
                    r.take(4)?;
                }
                let v = [
                    r.u16()?.into(),
                    r.u16()?.into(),
                    r.u32()?,
                    r.u16()?.into(),
                    r.u16()?.into(),
                    r.u16()?.into(),
                ];
                r.take(6)?;
                // まとまりの細かさ（0 が年）の数だけ書く
                let n = r.u32()?.min(5) + 1;
                o.push_str("<dateGroupItem");
                let names = ["year", "month", "day", "hour", "minute", "second"];
                for (n, v) in names.iter().zip(v).take(n as usize) {
                    let _ = write!(o, " {n}=\"{v}\"");
                }
                o.push_str("/>");
            }
            168 => {
                let (d, c) = (r.u32()?, r.u32()?);
                let _ = write!(
                    o,
                    "<colorFilter dxfId=\"{d}\" cellColor=\"{}\"/>",
                    u8::from(c != 0)
                );
            }
            169 => {
                let (s, i) = (r.u32()?, r.u32()?);
                let _ = write!(o, "<iconFilter iconSet=\"{}\"", pick(&ICONS, s));
                if i != u32::MAX {
                    let _ = write!(o, " iconId=\"{i}\"");
                }
                o.push_str("/>");
            }
            170 => {
                let (f, v, limit) = (r.u8()?, r.f64()?, r.f64()?);
                let _ = write!(
                    o,
                    "<top10 top=\"{}\" percent=\"{}\" val=\"{v}\" filterVal=\"{limit}\"/>",
                    f & 1,
                    f >> 1 & 1
                );
            }
            171 => {
                let (k, f, a, b) = (r.u32()?, r.u8()?, r.f64()?, r.f64()?);
                let _ = write!(o, "<dynamicFilter type=\"{}\"", pick(&DYNAMIC, k));
                if f & 1 != 0 {
                    let _ = write!(o, " val=\"{a}\"");
                    if k > 2 {
                        let _ = write!(o, " maxVal=\"{b}\"");
                    }
                }
                o.push_str("/>");
            }
            172 => {
                let _ = write!(o, "<customFilters and=\"{}\">", u8::from(r.u32()? != 0));
            }
            173 => o.push_str("</customFilters>"),
            174 => {
                const OPS: [&str; 7] = [
                    "equal",
                    "lessThan",
                    "equal",
                    "lessThanOrEqual",
                    "greaterThan",
                    "notEqual",
                    "greaterThanOrEqual",
                ];
                let (t, op) = (r.u8()?, r.u8()?);
                let n = r.take(8)?;
                let v = match t {
                    4 => Rd(n).f64()?.to_string(),
                    6 => text(&r.string()?),
                    8 => u8::from(n[0] != 0).to_string(),
                    _ => String::new(),
                };
                let _ = write!(
                    o,
                    "<customFilter operator=\"{}\" val=\"{v}\"/>",
                    pick(&OPS, op.into())
                );
            }
            530 => {
                r.take(2)?;
                let _ = write!(o, "<sortState ref=\"{}\">", area(area_of(&mut r)?));
            }
            531 => o.push_str("</sortState>"),
            532 => {
                let f = r.u16()?;
                let a = area_of(&mut r)?;
                // 値で並べたものだけ（色・アイコンの並べ替えはない）
                if f >> 1 & 15 == 0 {
                    let _ = write!(
                        o,
                        "<sortCondition ref=\"{}\" descending=\"{}\"/>",
                        area(a),
                        f & 1
                    );
                }
            }
            573 => o.push_str("<dataValidations>"),
            574 => o.push_str("</dataValidations>"),
            64 => {
                let flags = r.u32()?;
                let mut c = r;
                let first = {
                    let n = c.u32()?;
                    if n == 0 {
                        return None;
                    }
                    area_of(&mut c)?
                };
                let areas = areas_of(&mut r)?;
                let words = [r.string()?, r.string()?, r.string()?, r.string()?];
                let base = (first[0], first[2]);
                let mut formula = || {
                    let (c, x) = codes(&mut r)?;
                    if c.is_empty() {
                        return None;
                    }
                    book.formula(c, x, base)
                };
                let formulas = [formula(), formula()];
                Check {
                    flags,
                    words,
                    formulas,
                    areas,
                }
                .xml(o);
            }
            461 => {
                r.take(8)?;
                let mut c = r;
                c.take(4)?;
                let a = area_of(&mut c)?;
                self.corner = (a[0], a[2]);
                let _ = write!(o, "<conditionalFormatting sqref=\"{}\">", areas_of(&mut r)?);
            }
            462 => o.push_str("</conditionalFormatting>"),
            463 => self.rule(&mut r, false, book, o)?,
            464 => o.push_str("</cfRule>"),
            465 => {
                let (s, f) = (r.u32()?, r.u16()?);
                let _ = write!(
                    o,
                    "<iconSet iconSet=\"{}\" showValue=\"{}\" reverse=\"{}\">",
                    pick(&ICONS, s),
                    1 - (f >> 1 & 1),
                    f >> 2 & 1
                );
            }
            466 => o.push_str("</iconSet>"),
            467 => {
                let (a, b, v) = (r.u8()?, r.u8()?, r.u8()?);
                let _ = write!(
                    o,
                    "<dataBar minLength=\"{a}\" maxLength=\"{b}\" showValue=\"{}\">",
                    v & 1
                );
            }
            468 => o.push_str("</dataBar>"),
            469 => o.push_str("<colorScale>"),
            470 => o.push_str("</colorScale>"),
            471 => self.limit(&mut r, false, book, o)?,
            564 => o.push_str(&color(&mut r, "color")?),
            1146 => {
                r.take(4)?;
                let _ = write!(
                    o,
                    "<extLst><ext uri=\"{{B025F937-C7B1-47D3-B67F-A62EFF666E3E}}\"><x14:id>{}</x14:id></ext></extLst>",
                    guid(&mut r)?
                );
            }
            _ => return self.more(id, r, book, o),
        }
        Some(())
    }

    /// 2010 からの拡張。
    fn more(&mut self, id: u16, mut r: Rd<'_>, book: &Book, o: &mut String) -> Option<()> {
        match id {
            1135 => o.push_str(
                "<extLst><ext uri=\"{78C0D931-6437-407d-A8EE-F0AAD7539E65}\"><x14:conditionalFormattings>",
            ),
            1136 => o.push_str("</x14:conditionalFormattings></ext></extLst>"),
            1046 => {
                let a = ranges(&mut r)?;
                self.corner = (a[0][0], a[0][2]);
                self.area = a.iter().map(|a| area(*a)).collect::<Vec<_>>().join(" ");
                o.push_str("<x14:conditionalFormatting>");
            }
            1047 => {
                let _ = write!(
                    o,
                    "<xm:sqref>{}</xm:sqref></x14:conditionalFormatting>",
                    self.area
                );
            }
            1048 => {
                let formulas = r.u32()? & 4 != 0;
                // データバー・アイコンのほかの種類は読めない
                let kind = Rd(r.0).u32()?;
                if formulas || !matches!(kind, 4 | 6) {
                    book.lose("条件付き書式の一部");
                    return Some(());
                }
                self.rule = true;
                self.rule(&mut r, true, book, o)?;
            }
            1049 if self.rule => {
                self.rule = false;
                o.push_str("</x14:cfRule>");
            }
            1050 if self.rule => self.limit(&mut r, true, book, o)?,
            1051 if self.rule => {
                r.take(4)?;
                let (a, b, show, dir, axis, f) =
                    (r.u8()?, r.u8()?, r.u8()?, r.u8()?, r.u8()?, r.u8()?);
                let on = |b: u8| f >> b & 1;
                let _ = write!(
                    o,
                    "<x14:dataBar minLength=\"{a}\" maxLength=\"{b}\" showValue=\"{}\" border=\"{}\" gradient=\"{}\" negativeBarColorSameAsPositive=\"{}\" negativeBarBorderColorSameAsPositive=\"{}\" direction=\"{}\" axisPosition=\"{}\">",
                    show & 1,
                    on(0),
                    on(1),
                    1 - on(2),
                    1 - on(3),
                    pick(&["context", "leftToRight", "rightToLeft"], dir.into()),
                    pick(&["automatic", "middle", "none"], axis.into())
                );
                let list = [
                    (on(0) != 0, "borderColor"),
                    (on(2) != 0, "negativeFillColor"),
                    (on(0) != 0 && on(3) != 0, "negativeBorderColor"),
                    (axis != 2, "axisColor"),
                ];
                let list: Vec<_> = list.iter().filter(|c| c.0).map(|c| c.1).collect();
                self.colors = list.into_iter();
            }
            1055 if self.rule => {
                r.take(4)?;
                let n = self.colors.next()?;
                o.push_str(&color(&mut r, &format!("x14:{n}"))?);
            }
            1156 if self.rule => o.push_str("</x14:dataBar>"),
            1052 if self.rule => {
                r.take(4)?;
                let (s, f) = (r.u32()?, r.u16()?);
                let _ = write!(
                    o,
                    "<x14:iconSet iconSet=\"{}\" custom=\"{}\" showValue=\"{}\" reverse=\"{}\">",
                    pick(&ICONS, s),
                    f & 1,
                    1 - (f >> 1 & 1),
                    f >> 2 & 1
                );
            }
            1112 if self.rule => {
                r.take(4)?;
                let (s, i) = (r.u32()?, r.u32()?);
                let name = if s == u32::MAX {
                    "NoIcons"
                } else {
                    pick(&ICONS, s)
                };
                let _ = write!(o, "<x14:cfIcon iconSet=\"{name}\" iconId=\"{i}\"/>");
            }
            1155 if self.rule => o.push_str("</x14:iconSet>"),
            1058 => o.push_str(
                "<extLst><ext uri=\"{05C60535-1F16-4fd2-B633-F4F36F0B64E0}\"><x14:sparklineGroups>",
            ),
            1059 => o.push_str("</x14:sparklineGroups></ext></extLst>"),
            1041 => {
                r.take(4)?;
                let f = u32::from(r.u16()?);
                let mut colors = String::new();
                for n in [
                    "Series", "Negative", "Axis", "Markers", "First", "Last", "High", "Low",
                ] {
                    colors.push_str(&color(&mut r, &format!("x14:color{n}"))?);
                }
                let (max, min, weight, kind) = (r.f64()?, r.f64()?, r.f64()?, r.u32()?);
                let _ = write!(
                    o,
                    "<x14:sparklineGroup type=\"{}\" lineWeight=\"{weight}\" displayEmptyCellsAs=\"{}\"",
                    pick(&["line", "column", "stacked"], kind),
                    pick(&["zero", "gap", "span"], f >> 1 & 3)
                );
                for (b, n) in [
                    (0, "dateAxis"),
                    (3, "markers"),
                    (4, "high"),
                    (5, "low"),
                    (6, "first"),
                    (7, "last"),
                    (8, "negative"),
                    (9, "displayXAxis"),
                    (10, "displayHidden"),
                    (15, "rightToLeft"),
                ] {
                    let _ = write!(o, " {n}=\"{}\"", f >> b & 1);
                }
                for (own, group, n, v) in [(11, 13, "max", max), (12, 14, "min", min)] {
                    let up = if n == "max" { "Max" } else { "Min" };
                    if f >> own & 1 == 1 {
                        continue;
                    } else if f >> group & 1 == 1 {
                        let _ = write!(o, " {n}AxisType=\"group\"");
                    } else {
                        let _ = write!(o, " {n}AxisType=\"custom\" manual{up}=\"{v}\"");
                    }
                }
                let _ = write!(o, ">{colors}");
            }
            1042 => o.push_str("</x14:sparklineGroup>"),
            1056 => o.push_str("<x14:sparklines>"),
            1057 => o.push_str("</x14:sparklines>"),
            1043 => {
                let f = r.u32()?;
                if f & 2 == 0 {
                    return Some(());
                }
                let a = areas14(&mut r)?;
                o.push_str("<x14:sparkline>");
                if f & 4 != 0
                    && let Some(t) = extended(&mut r).and_then(|(c, x)| book.formula(c, x, (0, 0)))
                {
                    let _ = write!(o, "<xm:f>{}</xm:f>", esc(&t));
                }
                let a: Vec<String> = a.iter().map(|a| area(*a)).collect();
                let _ = write!(o, "<xm:sqref>{}</xm:sqref></x14:sparkline>", a.join(" "));
            }
            _ => return None,
        }
        Some(())
    }
}

/// 拡張の記録の頭に付く範囲。
fn ranges(r: &mut Rd<'_>) -> Option<Vec<[u32; 4]>> {
    if r.u32()? & 2 == 0 {
        return None;
    }
    areas14(r)
}

fn areas14(r: &mut Rd<'_>) -> Option<Vec<[u32; 4]>> {
    r.take(8)?;
    let n = r.u32()?;
    let mut o = Vec::new();
    for _ in 0..n.min(MAX_ITEMS as u32) {
        o.push(area_of(r)?);
    }
    (!o.is_empty()).then_some(o)
}

/// 拡張の記録の頭に付く式。
fn extended<'a>(r: &mut Rd<'a>) -> Option<(&'a [u8], &'a [u8])> {
    r.take(8)?;
    let (n, m) = (r.u32()? as usize, r.u32()? as usize);
    Some((r.take(n)?, r.take(m)?))
}

fn guid(r: &mut Rd<'_>) -> Option<String> {
    let (a, b, c) = (r.u32()?, r.u16()?, r.u16()?);
    let mut o = format!("{{{a:08X}-{b:04X}-{c:04X}-");
    for (i, x) in r.take(8)?.iter().enumerate() {
        if i == 2 {
            o.push('-');
        }
        let _ = write!(o, "{x:02X}");
    }
    o.push('}');
    Some(o)
}

impl Step for Sheet {
    fn head(&mut self) -> String {
        let n = if self.chart {
            "chartsheet"
        } else {
            "worksheet"
        };
        format!("<{n} xmlns=\"{MAIN}\" xmlns:r=\"{RELS}\" xmlns:x14=\"{X14}\" xmlns:xm=\"{XM}\">")
    }

    fn step(&mut self, id: u16, mut r: Rd<'_>, book: &Book, o: &mut String) {
        if matches!(id, 426..=428) {
            let f = self.group(id, &mut r, book);
            if id == 428 {
                // データテーブルは、始まりのセルの前に書かれている
                self.flush(None, book, o);
                self.table = f;
            } else {
                self.flush(f, book, o);
            }
            return;
        }
        self.flush(None, book, o);
        match id {
            0 => {
                if self.row(&mut r, o).is_none() {
                    self.row = None;
                }
            }
            1..=18 | 62 => {
                let _ = self.cell(id, &mut r, book, o);
            }
            145 => o.push_str("<sheetData>"),
            146 => {
                if self.row.take().is_some() {
                    o.push_str("</row>");
                }
                o.push_str("</sheetData>");
            }
            _ => {
                let at = o.len();
                if self.part(id, r, book, o).is_none() {
                    // 途中まで書いたものは捨てる
                    o.truncate(at);
                }
            }
        }
    }

    fn tail(&mut self, _: &Book, o: &mut String) {
        o.push_str(if self.chart {
            "</chartsheet>"
        } else {
            "</worksheet>"
        });
    }
}

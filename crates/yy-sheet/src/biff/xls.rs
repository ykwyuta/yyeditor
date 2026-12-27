//! 古い形式のブック（`.xls`。Excel 97〜2003 の BIFF8。MS-XLS）。
//!
//! 1 本の記録の並びを読み、`.xlsx` と同じ部品に分けて渡す。セルは、位置だけを先に調べておき、読まれた
//! ときに XML にする。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::io::{self, Read};
use std::sync::{Arc, Mutex};

use super::ptg::{Codes, points_to};
use super::{Font, MAIN, RELS, Rd, area, cell, error, phonetic, pick, rich, rk, sound, text};
use super::{xlsdraw, xlslook, xlsset};
use crate::cfb;
use crate::xlsx::xml::{Num, esc};
use crate::xlsx::zip::{Made, Swap, Zip, invalid};

/// 一覧の数の上限。
pub(super) const MAX_ITEMS: usize = 65_536;
const STEP: usize = 64 << 10;

pub(super) fn broken() -> io::Error {
    invalid("ファイルが壊れています（.xls の中身が正しくありません）")
}

/// `at` にある記録（番号・中身・次の位置）。
pub(super) fn record(b: &[u8], at: usize) -> Option<(u16, &[u8], usize)> {
    let mut r = Rd(b.get(at..)?);
    let (id, n) = (r.u16()?, usize::from(r.u16()?));
    Some((id, r.take(n)?, at + 4 + n))
}

/// 続きの記録（`CONTINUE`）。
pub(super) fn follow(b: &[u8], mut at: usize, id: u16) -> (Vec<&[u8]>, usize) {
    let mut o = Vec::new();
    while let Some((k, d, next)) = record(b, at) {
        if k != id {
            break;
        }
        o.push(d);
        at = next;
    }
    (o, at)
}

/// 続きの記録にまたがる文字列を読む。
struct Split<'a> {
    parts: Vec<&'a [u8]>,
    i: usize,
}

impl<'a> Split<'a> {
    fn part(&mut self) -> Option<&mut &'a [u8]> {
        while self.parts.get(self.i)?.is_empty() {
            self.i += 1;
        }
        self.parts.get_mut(self.i)
    }

    fn take(&mut self, n: usize) -> Option<Vec<u8>> {
        let mut o = Vec::new();
        while o.len() < n {
            let p = self.part()?;
            let k = p.len().min(n - o.len());
            o.extend_from_slice(&p[..k]);
            *p = &p[k..];
        }
        Some(o)
    }

    fn u16(&mut self) -> Option<u16> {
        Rd(&self.take(2)?).u16()
    }

    fn u32(&mut self) -> Option<u32> {
        Rd(&self.take(4)?).u32()
    }

    /// 文字。記録の変わり目では、1 字の大きさがもう一度書かれている。
    fn chars(&mut self, n: usize, mut wide: bool) -> Option<String> {
        let mut o: Vec<u16> = Vec::new();
        while o.len() < n {
            if self.parts.get(self.i)?.is_empty() {
                self.i += 1;
                let p = self.part()?;
                wide = p[0] & 1 != 0;
                *p = &p[1..];
                continue;
            }
            let p = self.part()?;
            if wide {
                let (a, b) = p.split_at_checked(2)?;
                o.push(u16::from_le_bytes([a[0], a[1]]));
                *p = b;
            } else {
                o.push(p[0].into());
                *p = &p[1..];
            }
        }
        Some(String::from_utf16_lossy(&o))
    }

    /// 共有文字列の 1 つ（`<si>` の中身）。
    fn item(&mut self, fonts: &[Font]) -> Option<String> {
        let n = self.u16()?;
        let f = self.take(1)?[0];
        let runs = if f & 8 != 0 { self.u16()? } else { 0 };
        let ext = if f & 4 != 0 { self.u32()? } else { 0 };
        let s = self.chars(n.into(), f & 1 != 0)?;
        let mut list = Vec::new();
        for _ in 0..runs {
            list.push((self.u16()?, font_at(self.u16()?)));
        }
        let mut o = String::new();
        rich(&s, &list, fonts, &mut o);
        if ext > 0 {
            let b = self.take(ext as usize)?;
            let _ = reading(&b, s.encode_utf16().count(), &mut o);
        }
        Some(o)
    }
}

/// 長さ `whole` の文字列のふりがな。
fn reading(b: &[u8], whole: usize, o: &mut String) -> Option<()> {
    let mut r = Rd(b);
    r.take(4)?;
    let mut p = String::new();
    let look = phonetic(font_at(r.u16()?).into(), r.u16()?);
    let n = r.u16()?;
    r.take(2)?;
    let len = r.u16()?;
    let t: Vec<u16> = r.wide(len.into())?.encode_utf16().collect();
    let mut runs = Vec::new();
    for _ in 0..n {
        runs.push([r.u16()?, r.u16()?, r.u16()?]);
    }
    if runs.is_empty() && !t.is_empty() {
        // 範囲がなければ、文字列の全体に振る
        runs.push([0, 0, whole as u16]);
    }
    for (i, x) in runs.iter().enumerate() {
        let end = runs.get(i + 1).map_or(t.len(), |q| q[0].into());
        let part = t.get(usize::from(x[0])..end)?;
        let _ = write!(
            p,
            "<rPh sb=\"{}\" eb=\"{}\"><t>{}</t></rPh>",
            x[1],
            u32::from(x[1]) + u32::from(x[2]),
            text(&String::from_utf16_lossy(part))
        );
    }
    p.push_str(&look);
    o.push_str(&p);
    Some(())
}

/// フォントの番号（4 は欠番）。
pub(super) fn font_at(i: u16) -> u16 {
    if i > 4 { i - 1 } else { i }
}

/// 字の数（2 バイト）の付いた文字列。
pub(super) fn string(r: &mut Rd<'_>) -> Option<String> {
    let n = r.u16()?;
    if n == 0 {
        // 中身がなくても、1 字の大きさは書かれている
        let _ = r.u8();
        return Some(String::new());
    }
    r.narrow(n.into())
}

/// 範囲（行は 2 バイト、列は 2 バイト）。
pub(super) fn ref8(r: &mut Rd<'_>) -> Option<[u32; 4]> {
    let a = [r.u16()?, r.u16()?, r.u16()?, r.u16()?].map(u32::from);
    let a = [a[0], a[1], a[2], a[3].min(255)];
    sound(a).then_some(a)
}

/// 範囲の一覧。
pub(super) fn refs(r: &mut Rd<'_>) -> Option<Vec<[u32; 4]>> {
    let n = r.u16()?;
    let mut o = Vec::new();
    for _ in 0..n {
        o.push(ref8(r)?);
    }
    (!o.is_empty()).then_some(o)
}

pub(super) fn areas(a: &[[u32; 4]]) -> String {
    a.iter().map(|a| area(*a)).collect::<Vec<_>>().join(" ")
}

/// ほかのブックなど。
#[derive(Default)]
struct Outer {
    /// ほかのブックなら、式の中の番号（1 から）
    number: Option<usize>,
    own: bool,
    sheets: Vec<String>,
    names: Vec<String>,
    /// 部品の中身と、ファイル
    head: String,
    path: String,
    items: String,
    defs: String,
    data: String,
    app: bool,
}

/// ブックのうち、シートを直すのに要るもの。
#[derive(Default)]
pub(super) struct Book {
    pub data: Vec<u8>,
    names: Vec<String>,
    sheets: Vec<String>,
    pairs: Vec<(u16, i16, i16)>,
    outer: Vec<Outer>,
    lost: Mutex<BTreeSet<&'static str>>,
}

impl Book {
    pub(super) fn lose(&self, what: &'static str) {
        self.lost.lock().unwrap().insert(what);
    }

    pub(super) fn formula(&self, code: &[u8], extra: &[u8], base: (u32, u32)) -> Option<String> {
        Codes {
            wide: false,
            names: &self.names,
            sheet: &|i| self.prefix(i),
            outer: &|i, n| {
                let o = self
                    .outer
                    .get(usize::from(self.pairs.get(usize::from(i))?.0))?;
                let n = (n as usize).checked_sub(1)?;
                if o.own {
                    return self.names.get(n).cloned();
                }
                let name = o.names.get(n)?;
                Some(match o.number {
                    Some(k) => format!("[{k}]!{}", super::item(name)),
                    // アドインの関数
                    None => name.clone(),
                })
            },
            table: &|_| None,
        }
        .text(code, extra, base)
    }

    /// シートの組の番号の、式の中の書き方。
    fn prefix(&self, i: u16) -> Option<String> {
        let (k, a, b) = *self.pairs.get(usize::from(i))?;
        let o = self.outer.get(usize::from(k))?;
        let list = if o.own { &self.sheets } else { &o.sheets };
        let at = |i: i16| list.get(usize::try_from(i).ok()?);
        let mark = o.number.map_or(String::new(), |n| format!("[{n}]"));
        Some(super::sheet_prefix(&mark, at(a)?, at(b)?))
    }
}

/// ブックの中の、まだ直していない名前。
struct Name<'a> {
    flags: u16,
    sheet: u16,
    name: String,
    code: &'a [u8],
    extra: &'a [u8],
}

fn name(d: &[u8]) -> Option<Name<'_>> {
    const OWN: [&str; 14] = [
        "Consolidate_Area",
        "Auto_Open",
        "Auto_Close",
        "Extract",
        "Database",
        "Criteria",
        "Print_Area",
        "Print_Titles",
        "Recorder",
        "Data_Form",
        "Auto_Activate",
        "Auto_Deactivate",
        "Sheet_Title",
        "_FilterDatabase",
    ];
    let mut r = Rd(d);
    let flags = r.u16()?;
    r.take(1)?;
    let (cch, cce) = (r.u8()?, r.u16()?);
    r.take(2)?;
    let sheet = r.u16()?;
    r.take(4)?;
    let mut name = r.narrow(cch.into())?;
    if flags & 0x20 != 0 {
        let k = name.chars().next()? as usize;
        name = format!("_xlnm.{}", OWN.get(k)?);
    }
    let code = r.take(cce.into())?;
    Some(Name {
        flags,
        sheet,
        name,
        code,
        extra: r.0,
    })
}

/// ほかのブックのファイルの書き方（`\u{1}` で始まる）を、ふつうの書き方にする。
fn path_of(s: &str) -> String {
    let Some(s) = s.strip_prefix('\u{1}') else {
        return s.to_owned();
    };
    let mut o = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '\u{1}' => match it.next() {
                Some('@') => o.push_str("\\\\"),
                Some(d) => {
                    o.push(d);
                    o.push_str(":\\");
                }
                None => {}
            },
            '\u{2}' => o.push('\\'),
            '\u{3}' => o.push('\\'),
            '\u{4}' => o.push_str("..\\"),
            // 次の字は長さ
            '\u{5}' => {
                it.next();
            }
            '\u{6}'..='\u{8}' => {}
            c => o.push(c),
        }
    }
    o
}

fn supbook(d: &[u8], next: &mut usize) -> Option<Outer> {
    let mut r = Rd(d);
    let (n, cch) = (r.u16()?, r.u16()?);
    let mut o = Outer::default();
    match cch {
        0x0401 => o.own = true,
        0x3A01 => {}
        _ => {
            *next += 1;
            o.number = Some(*next);
            let path = r.narrow(cch.into())?;
            if n == 0 && path.contains('\u{3}') && !path.starts_with('\u{1}') {
                let (a, b) = path.split_once('\u{3}')?;
                o.app = true;
                o.head = format!(
                    "<ddeLink ddeService=\"{}\" ddeTopic=\"{}\">",
                    text(a),
                    text(b)
                );
            } else {
                o.path = path_of(&path);
                o.head = "<externalBook r:id=\"rId1\">".into();
            }
            for _ in 0..n {
                o.sheets.push(string(&mut r)?);
            }
        }
    }
    Some(o)
}

/// ほかのブックの名前。
fn outer_name(d: &[u8], o: &mut Outer) -> Option<()> {
    let mut r = Rd(d);
    let flags = r.u16()?;
    r.take(4)?;
    let n = r.u8()?;
    let name = r.narrow(n.into())?;
    if o.app {
        let _ = write!(
            o.items,
            "<ddeItem name=\"{}\" advise=\"{}\" preferPic=\"{}\" ole=\"{}\"/>",
            text(&name),
            flags >> 1 & 1,
            flags >> 2 & 1,
            flags >> 3 & 1
        );
    } else if o.number.is_some() {
        let mut to = String::new();
        // 参照には、シートの番号がじかに書かれている
        let n = usize::from(r.u16().unwrap_or(0));
        if let Some(c) = r.take(n)
            && let Some(t) = outer_ref(c, &o.sheets)
        {
            to = format!("={t}");
        }
        let _ = write!(
            o.defs,
            "<definedName name=\"{}\" refersTo=\"{}\"/>",
            text(&name),
            esc(&to)
        );
    }
    o.names.push(name);
    Some(())
}

fn outer_ref(c: &[u8], sheets: &[String]) -> Option<String> {
    let mut r = Rd(c);
    let t = r.u8()?;
    let (a, b) = (r.u16()?, r.u16()?);
    let mut code = vec![t, 0, 0];
    code.extend_from_slice(r.0);
    let want = match t & 0x1F {
        0x1A => 7,
        0x1B => 11,
        _ => return None,
    };
    if code.len() != want {
        return None;
    }
    let at = |i: u16| sheets.get(usize::from(i));
    let name = super::sheet_prefix("", at(a)?, at(b)?);
    Codes {
        wide: false,
        names: &[],
        sheet: &|_| Some(name.clone()),
        outer: &|_, _| None,
        table: &|_| None,
    }
    .text(&code, &[], (0, 0))
}

/// ほかのブックの値。
fn outer_cells(d: &[u8], o: &mut String) -> Option<()> {
    let mut r = Rd(d);
    let (last, first, row) = (r.u8()?, r.u8()?, r.u16()?);
    for c in first..=last {
        let k = r.u8()?;
        let (t, v) = match k {
            1 => ("n", Num(r.f64()?).to_string()),
            2 => ("str", text(&string(&mut r)?)),
            0 | 4 | 0x10 => {
                let b = r.take(8)?[0];
                match k {
                    0 => continue,
                    4 => ("b", b.to_string()),
                    _ => ("e", error(b).to_owned()),
                }
            }
            _ => return None,
        };
        let _ = write!(
            o,
            "<cell r=\"{}\" t=\"{t}\"><v>{v}</v></cell>",
            cell(row.into(), c.into())
        );
    }
    Some(())
}

fn bytes(zip: &mut Zip, part: &str, xml: String) {
    zip.swap(part, Swap::Bytes(xml.into_bytes().into()));
}

/// 関連の一覧。
#[derive(Default)]
pub(super) struct Links(String);

impl Links {
    pub(super) fn add(&mut self, id: &str, kind: &str, target: &str, external: bool) {
        let _ = write!(
            self.0,
            "<Relationship Id=\"{id}\" Type=\"{RELS}/{kind}\" Target=\"{}\"{}/>",
            text(target),
            if external {
                " TargetMode=\"External\""
            } else {
                ""
            }
        );
    }

    /// 種類の URL の全体を渡す。
    pub(super) fn full(&mut self, id: &str, kind: &str, target: &str) {
        let _ = write!(
            self.0,
            "<Relationship Id=\"{id}\" Type=\"{}\" Target=\"{}\"/>",
            text(kind),
            text(target)
        );
    }

    fn put(self, zip: &mut Zip, part: &str) {
        if self.0.is_empty() {
            return;
        }
        let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
        bytes(zip, &format!("{dir}/_rels/{file}.rels"), self.xml());
    }

    fn xml(&self) -> String {
        format!(
            "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{}</Relationships>",
            self.0
        )
    }
}

/// 読みながら分かった、直せなかったもの。
pub(crate) struct Losses(Arc<Book>);

impl Losses {
    pub(crate) fn list(&self) -> Vec<&'static str> {
        self.0.lost.lock().unwrap().iter().copied().collect()
    }
}

/// `.xls` の中身を、`.xlsx` の部品の入れ物にする。
pub(crate) fn convert(f: &cfb::File) -> io::Result<(Zip, Losses)> {
    let Some(data) = f.stream("Workbook") else {
        return Err(invalid(if f.stream("Book").is_some() {
            "Excel 95 より前の形式のファイルは開けません。Excel で .xlsx に保存し直してから開いてください"
        } else {
            "Excel のファイルではありません"
        }));
    };
    let mut zip = Zip::made();
    let mut book = Book {
        data: data.to_vec(),
        ..Book::default()
    };
    let data = data.to_vec();
    let mut names = Vec::new();
    // シート（始まり・隠し方・種類・名前）
    let mut tabs: Vec<(usize, u8, u8, String)> = Vec::new();
    let mut look = xlslook::Look::default();
    let mut sst: Option<Split<'_>> = None;
    let mut pictures = Vec::new();
    let mut count = 0;
    let (mut date, mut structure, mut windows, mut password) = (0, 0, 0, 0);
    let mut at = 0;
    match record(&data, 0) {
        Some((0x809, d, _)) if Rd(d).u16() == Some(0x0600) => {}
        _ => return Err(broken()),
    }
    while let Some((id, d, next)) = record(&data, at) {
        let mut to = next;
        let mut r = Rd(d);
        let mut one = || -> Option<()> {
            match id {
                0x2F => password = 0x1_0000,
                0x22 => date = r.u16()?,
                0x12 => structure = r.u16()?,
                0x19 => windows = r.u16()?,
                0x13 => password |= u32::from(r.u16()?),
                0x85 if tabs.len() < MAX_ITEMS => {
                    let (p, hide, kind) = (r.u32()?, r.u8()?, r.u8()?);
                    let n = r.u8()?;
                    tabs.push((p as usize, hide & 3, kind, r.narrow(n.into())?));
                }
                0x1AE => {
                    let o = supbook(d, &mut count).unwrap_or_default();
                    book.outer.push(o);
                }
                0x23 => {
                    let o = book.outer.last_mut()?;
                    if outer_name(d, o).is_none() {
                        o.names.push(String::new());
                    }
                }
                0x59 => {
                    r.take(2)?;
                    let i = r.u16()?;
                    let o = book.outer.last_mut()?;
                    let (list, to2) = follow(&data, next, 0x5A);
                    to = to2;
                    let _ = write!(o.data, "<sheetData sheetId=\"{i}\">");
                    for d in list {
                        let _ = outer_cells(d, &mut o.data);
                    }
                    o.data.push_str("</sheetData>");
                }
                0x17 => {
                    for _ in 0..r.u16()? {
                        book.pairs
                            .push((r.u16()?, r.u16()? as i16, r.u16()? as i16));
                    }
                }
                0x18 if names.len() < MAX_ITEMS => {
                    // 読めなくても、番号がずれないようにする
                    names.push(name(d).unwrap_or(Name {
                        flags: 2,
                        sheet: 0,
                        name: String::new(),
                        code: &[],
                        extra: &[],
                    }));
                }
                0xFC => {
                    let (more, to2) = follow(&data, next, 0x3C);
                    to = to2;
                    let mut parts = vec![d.get(8..)?];
                    parts.extend(more);
                    sst = Some(Split { parts, i: 0 });
                }
                0xEB => {
                    let mut all = d.to_vec();
                    // 続きは、同じ番号のことも `CONTINUE` のこともある
                    while let Some((0xEB | 0x3C, d, n)) = record(&data, to) {
                        all.extend_from_slice(d);
                        to = n;
                    }
                    pictures = xlsdraw::pictures(&all);
                }
                0x896 => {
                    let mut all = d.get(16..)?.to_vec();
                    let kind = Rd(d.get(12..)?).u32()?;
                    while let Some((k @ (0x87F | 0x3C), d, n)) = record(&data, to) {
                        all.extend_from_slice(d.get(if k == 0x3C { 0 } else { 12 }..)?);
                        to = n;
                    }
                    look.theme(kind, all);
                }
                _ => look.record(id, d),
            }
            Some(())
        };
        let _ = one();
        if id == 0x0A {
            break;
        }
        at = to;
    }
    if password > 0xFFFF {
        return Err(invalid(
            "パスワードの付いた .xls は開けません。Excel で .xlsx に保存し直してから開いてください",
        ));
    }
    if tabs.is_empty() {
        return Err(broken());
    }
    book.names = names.iter().map(|n| n.name.clone()).collect();
    book.sheets = tabs.iter().map(|t| t.3.clone()).collect();
    let mut links = Links::default();
    let mut o = format!(
        "<workbook xmlns=\"{MAIN}\" xmlns:r=\"{RELS}\"><workbookPr date1904=\"{}\"/>",
        date & 1
    );
    if structure != 0 || windows != 0 {
        let _ = write!(
            o,
            "<workbookProtection lockStructure=\"{}\" lockWindows=\"{}\"",
            structure & 1,
            windows & 1
        );
        if password != 0 {
            let _ = write!(o, " workbookPassword=\"{password:04X}\"");
        }
        o.push_str("/>");
    }
    o.push_str("<sheets>");
    for (i, (_, hide, kind, name)) in tabs.iter().enumerate() {
        let n = i + 1;
        let _ = write!(
            o,
            "<sheet name=\"{}\" sheetId=\"{n}\" state=\"{}\" r:id=\"s{n}\"/>",
            text(name),
            pick(&["visible", "hidden", "veryHidden"], (*hide).into())
        );
        let kind = match kind {
            0 => "worksheet",
            2 => "chartsheet",
            _ => "dialogsheet",
        };
        links.add(
            &format!("s{n}"),
            kind,
            &format!("worksheets/sheet{n}.xml"),
            false,
        );
    }
    o.push_str("</sheets>");
    let mut outer = String::new();
    for b in book.outer.iter().filter(|o| o.number.is_some()) {
        let n = b.number.unwrap_or(0);
        let _ = write!(outer, "<externalReference r:id=\"e{n}\"/>");
        let part = format!("externalLinks/externalLink{n}.xml");
        links.add(&format!("e{n}"), "externalLink", &part, false);
        let part = format!("xl/{part}");
        let mut x = format!(
            "<externalLink xmlns=\"{MAIN}\" xmlns:r=\"{RELS}\">{}",
            b.head
        );
        if b.app {
            let _ = write!(x, "<ddeItems>{}</ddeItems></ddeLink>", b.items);
        } else {
            x.push_str("<sheetNames>");
            for s in &b.sheets {
                let _ = write!(x, "<sheetName val=\"{}\"/>", text(s));
            }
            let _ = write!(
                x,
                "</sheetNames><definedNames>{}</definedNames><sheetDataSet>{}</sheetDataSet></externalBook>",
                b.defs, b.data
            );
            let mut l = Links::default();
            // URL の形で書く（絶対の場所には、頭が付く）
            let mut to = b.path.replace('%', "%25").replace(' ', "%20");
            if to.contains(":\\") || to.starts_with("\\\\") {
                to.insert_str(0, "file:///");
            }
            l.add("rId1", "externalLinkPath", &to, true);
            l.put(&mut zip, &part);
        }
        x.push_str("</externalLink>");
        bytes(&mut zip, &part, x);
    }
    if !outer.is_empty() {
        let _ = write!(o, "<externalReferences>{outer}</externalReferences>");
    }
    let mut defs = String::new();
    for n in &names {
        if n.flags & 0b1010 != 0 {
            continue;
        }
        let Some(t) = book.formula(n.code, n.extra, (0, 0)) else {
            book.lose("定義された名前の一部");
            continue;
        };
        let _ = write!(
            defs,
            "<definedName name=\"{}\" hidden=\"{}\"",
            text(&n.name),
            n.flags & 1
        );
        if n.sheet > 0 {
            let _ = write!(defs, " localSheetId=\"{}\"", n.sheet - 1);
        }
        let _ = write!(defs, ">{}</definedName>", esc(&t));
    }
    // フィルターの範囲は、決まった名前にある
    let filter = |i: usize| -> Option<[u32; 4]> {
        let n = names
            .iter()
            .find(|n| n.name == "_xlnm._FilterDatabase" && usize::from(n.sheet) == i + 1)?;
        let mut r = Rd(n.code);
        if r.u8()? & 0x1F != 0x1B {
            return None;
        }
        r.u16()?;
        ref8(&mut r)
    };
    let strings = sst.map(|mut s| {
        let mut o = format!("<sst xmlns=\"{MAIN}\">");
        while s.part().is_some() {
            let Some(t) = s.item(&look.fonts) else { break };
            let _ = write!(o, "<si>{t}</si>");
        }
        o.push_str("</sst>");
        o
    });
    if let Some(s) = strings {
        bytes(&mut zip, "xl/sharedStrings.xml", s);
        links.add("str", "sharedStrings", "sharedStrings.xml", false);
    }
    let mut calc = String::new();
    let mut plans = Vec::new();
    let mut types = String::new();
    for (i, t) in tabs.iter().enumerate() {
        if t.2 == 2 {
            let mut s = xlsset::Settings::new(&book, &mut look, None, i + 1);
            s.read(t.0)?;
            let set = s.chart_page();
            let Some(parts) = chart_sheet(&book, &look, t.0, i + 1, &set) else {
                book.lose("グラフだけのシートの一部");
                continue;
            };
            for (n, x) in parts {
                bytes(&mut zip, &n, x);
            }
            continue;
        }
        if t.2 != 0 {
            book.lose("マクロ・ダイアログのシート");
            continue;
        }
        let mut s = xlsset::Settings::new(&book, &mut look, filter(i), i + 1);
        let plan = s.read(t.0)?;
        if calc.is_empty() {
            calc.clone_from(&s.calc);
        }
        let done = s.finish(&pictures);
        let part = format!("xl/worksheets/sheet{}.xml", i + 1);
        for (n, x) in done.parts {
            if let Some(t) = kind_of(&n) {
                let _ = write!(types, "<Override PartName=\"/{n}\" ContentType=\"{t}\"/>");
            }
            zip.swap(&n, Swap::Bytes(x.into()));
        }
        for (n, l) in done.links {
            l.put(&mut zip, &n);
        }
        plans.push((part, done.head, plan, done.tail));
    }
    for (i, p) in pictures.iter().enumerate() {
        if let Some((ext, b)) = p {
            zip.swap(
                &format!("xl/media/image{}.{ext}", i + 1),
                Swap::Bytes(b.clone().into()),
            );
        }
    }
    let (styles, theme) = look.finish();
    bytes(&mut zip, "xl/styles.xml", styles);
    links.add("sty", "styles", "styles.xml", false);
    if let Some(t) = theme {
        zip.swap("xl/theme/theme1.xml", Swap::Bytes(t.into()));
        links.add("the", "theme", "theme/theme1.xml", false);
    }
    links.put(&mut zip, "xl/workbook.xml");
    let _ = write!(o, "<definedNames>{defs}</definedNames>{calc}</workbook>");
    bytes(&mut zip, "xl/workbook.xml", o);
    for t in ["png", "jpeg", "gif", "bmp", "tiff"] {
        let _ = write!(
            types,
            "<Default Extension=\"{t}\" ContentType=\"image/{t}\"/>"
        );
    }
    bytes(
        &mut zip,
        "[Content_Types].xml",
        format!(
            "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"jpg\" ContentType=\"image/jpeg\"/><Default Extension=\"emf\" ContentType=\"image/x-emf\"/><Default Extension=\"wmf\" ContentType=\"image/x-wmf\"/>{types}</Types>"
        ),
    );
    if f.has("_VBA_PROJECT_CUR") {
        book.lose("マクロ");
    }
    let book = Arc::new(book);
    for (part, head, plan, tail) in plans {
        let (book, plan) = (book.clone(), Arc::new(plan));
        let (head, tail): (Arc<str>, Arc<str>) = (head.into(), tail.into());
        let size = plan.cells.len() as u64;
        let open = move || -> io::Result<Box<dyn Made>> {
            Ok(Box::new(Stream {
                book: book.clone(),
                plan: plan.clone(),
                out: head.to_string(),
                tail: tail.clone(),
                pos: 0,
                next: 0,
                row: None,
                col: None,
                shared: HashMap::new(),
                shown: Default::default(),
                stage: 0,
            }))
        };
        zip.swap(&part, Swap::Stream(Arc::new(open), size));
    }
    Ok((zip, Losses(book)))
}

/// そのまま引き継ぐ部品の、内容の種類。
fn kind_of(part: &str) -> Option<&'static str> {
    let file = part.rsplit('/').next()?;
    if part.starts_with("xl/ctrlProps/") {
        return Some("application/vnd.ms-excel.controlproperties+xml");
    }
    if !part.contains("/diagrams/") || !part.ends_with(".xml") {
        return None;
    }
    let name = file.trim_end_matches(|c: char| c == '.' || c.is_ascii_digit() || "xml".contains(c));
    Some(match name {
        "data" => "application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml",
        "layout" => "application/vnd.openxmlformats-officedocument.drawingml.diagramLayout+xml",
        "quickstyle" => "application/vnd.openxmlformats-officedocument.drawingml.diagramStyle+xml",
        "colors" => "application/vnd.openxmlformats-officedocument.drawingml.diagramColors+xml",
        "drawing" => "application/vnd.ms-office.drawingml.diagramDrawing+xml",
        _ => return None,
    })
}

/// グラフだけのシートの部品。
fn chart_sheet(
    book: &Book,
    look: &xlslook::Look,
    at: usize,
    n: usize,
    set: &str,
) -> Option<[(String, String); 5]> {
    let (0x809, _, next) = record(&book.data, at)? else {
        return None;
    };
    let chart = super::xlschart::convert(book, look, next)?;
    let rel = |kind: &str, to: String| {
        let mut l = Links::default();
        l.add("rId1", kind, &to, false);
        l.xml()
    };
    let a = xlsdraw::A;
    let xdr = xlsdraw::XDR;
    Some([
        (
            format!("xl/worksheets/sheet{n}.xml"),
            format!(
                "<chartsheet xmlns=\"{MAIN}\" xmlns:r=\"{RELS}\">{set}<drawing r:id=\"rId1\"/></chartsheet>"
            ),
        ),
        (
            format!("xl/worksheets/_rels/sheet{n}.xml.rels"),
            rel("drawing", format!("../drawings/drawing{n}.xml")),
        ),
        (
            format!("xl/drawings/drawing{n}.xml"),
            format!(
                "<xdr:wsDr xmlns:xdr=\"{xdr}\" xmlns:a=\"{a}\" xmlns:r=\"{RELS}\"><xdr:absoluteAnchor><xdr:pos x=\"0\" y=\"0\"/><xdr:ext cx=\"9296400\" cy=\"6070600\"/>{}<xdr:clientData/></xdr:absoluteAnchor></xdr:wsDr>",
                xlsset::chart_frame(2, "rId1")
            ),
        ),
        (
            format!("xl/drawings/_rels/drawing{n}.xml.rels"),
            rel("chart", format!("../charts/chart{n}.xml")),
        ),
        (format!("xl/charts/chart{n}.xml"), chart),
    ])
}

/// 行の設定。
#[derive(Clone, Copy)]
pub(super) struct Row {
    pub height: u16,
    pub flags: u16,
    pub style: u16,
}

/// シートのセルの位置。
#[derive(Default)]
pub(super) struct Plan {
    pub rows: BTreeMap<u16, Row>,
    /// 行と初めの列・記録の位置
    pub cells: Vec<(u32, u32)>,
    /// 既定の行の高さ
    pub height: u16,
    /// ふりがなを出す範囲
    pub shown: Vec<[u32; 4]>,
}

struct Stream {
    book: Arc<Book>,
    plan: Arc<Plan>,
    out: String,
    tail: Arc<str>,
    pos: usize,
    next: usize,
    row: Option<u16>,
    /// 書いた最後の列
    col: Option<u32>,
    shared: HashMap<(u32, u32), u32>,
    /// ふりがなを出す列（行ごとに調べ直す）
    shown: (Option<u32>, Vec<(u32, u32)>),
    /// 0 セル・1 終わりの前・2 終わり
    stage: u8,
}

impl Read for Stream {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        if self.pos == self.out.len() {
            self.out.clear();
            self.pos = 0;
            while self.stage < 2 && self.out.len() < STEP {
                self.step();
            }
        }
        let rest = &self.out.as_bytes()[self.pos..];
        let n = rest.len().min(to.len());
        to[..n].copy_from_slice(&rest[..n]);
        self.pos += n;
        Ok(n)
    }
}

impl Made for Stream {
    fn consumed(&self) -> u64 {
        self.next as u64
    }
}

impl Stream {
    fn step(&mut self) {
        let cell = self.plan.cells.get(self.next).copied();
        let want = cell.map(|c| (c.0 >> 16) as u16);
        // 次の行（セルのある行か、設定だけの行）
        let after = match self.row {
            None => 0,
            Some(u16::MAX) => {
                return match want {
                    Some(u16::MAX) => self.cell(),
                    _ => self.end(),
                };
            }
            Some(r) => r + 1,
        };
        if want.is_some() && want == self.row {
            return self.cell();
        }
        let set = self.plan.rows.range(after..).next().map(|r| *r.0);
        let Some(row) = [want, set].into_iter().flatten().min() else {
            return self.end();
        };
        if self.row.is_some() {
            self.out.push_str("</row>");
        }
        self.row = Some(row);
        self.col = None;
        let o = &mut self.out;
        let _ = write!(o, "<row r=\"{}\"", u32::from(row) + 1);
        if let Some(r) = self.plan.rows.get(&row) {
            let f = r.flags;
            if f & 0x80 != 0 {
                let _ = write!(o, " s=\"{}\" customFormat=\"1\"", r.style);
            }
            let own = f & 0x40 != 0;
            if own || r.height & 0x8000 == 0 && r.height != self.plan.height {
                let _ = write!(o, " ht=\"{}\"", f64::from(r.height & 0x7FFF) / 20.0);
            }
            if own {
                o.push_str(" customHeight=\"1\"");
            }
            if f & 0x20 != 0 {
                o.push_str(" hidden=\"1\"");
            }
            if f & 7 != 0 {
                let _ = write!(o, " outlineLevel=\"{}\"", f & 7);
            }
        }
        o.push('>');
    }

    fn end(&mut self) {
        if self.row.is_some() {
            self.out.push_str("</row>");
        }
        self.out.push_str(&self.tail);
        self.stage = 2;
    }

    fn cell(&mut self) {
        let at = self.plan.cells[self.next].1 as usize;
        self.next += 1;
        let book = self.book.clone();
        let _ = self.put(&book, at);
    }

    /// セル（の並び）。
    fn put(&mut self, book: &Book, at: usize) -> Option<()> {
        let (id, d, next) = record(&book.data, at)?;
        let mut r = Rd(d);
        let row = u32::from(r.u16()?);
        let col = u32::from(r.u16()?);
        // 値の並び
        if matches!(id, 0xBD | 0xBE) {
            let size = if id == 0xBD { 6 } else { 2 };
            let n = (r.0.len().saturating_sub(2)) / size;
            for c in (col..).take(n) {
                let s = r.u16()?;
                let v = if id == 0xBD {
                    format!("<v>{}</v>", Num(rk(r.u32()?)))
                } else {
                    String::new()
                };
                self.write(row, c, s, "n", &v);
            }
            return Some(());
        }
        let s = r.u16()?;
        let v = |t: &str| format!("<v>{t}</v>");
        match id {
            0x201 => self.write(row, col, s, "n", ""),
            0x203 => self.write(row, col, s, "n", &v(&Num(r.f64()?).to_string())),
            0x27E => self.write(row, col, s, "n", &v(&Num(rk(r.u32()?)).to_string())),
            0xFD => self.write(row, col, s, "s", &v(&r.u32()?.to_string())),
            0x204 | 0xD6 => self.write(row, col, s, "str", &v(&text(&string(&mut r)?))),
            0x205 => {
                let (b, e) = (r.u8()?, r.u8()?);
                if e == 0 {
                    self.write(row, col, s, "b", &v(&b.to_string()));
                } else {
                    self.write(row, col, s, "e", &v(error(b)));
                }
            }
            0x06 => {
                let val = r.take(8)?;
                r.take(6)?;
                let n = r.u16()?;
                let code = r.take(n.into())?;
                let extra = r.0;
                // 続く記録に、配列数式・共有式・文字列の値がある
                let (mut f, mut words, mut at) = (None, None, next);
                while let Some((id, d, next)) = record(&book.data, at) {
                    match id {
                        0x221 | 0x4BC | 0x236 => f = self.group(id, d, (row, col), book),
                        0x207 => {
                            let (more, _) = follow(&book.data, next, 0x3C);
                            let mut parts = vec![d.get(3..)?];
                            parts.extend(more);
                            let n = Rd(d).u16()?;
                            words = Split { parts, i: 0 }.chars(n.into(), d[2] & 1 != 0);
                            break;
                        }
                        _ => break,
                    }
                    at = next;
                }
                let f = match f {
                    Some(f) => f,
                    None => match points_to(false, code, extra) {
                        Some(at) => (self.shared.get(&at))
                            .map_or(String::new(), |i| format!("<f t=\"shared\" si=\"{i}\"/>")),
                        // データテーブルの続き
                        None if code.first() == Some(&2) => String::new(),
                        None => match book.formula(code, extra, (row, col)) {
                            Some(t) => format!("<f>{}</f>", esc(&t)),
                            None => {
                                book.lose("式の一部（値だけ残します）");
                                String::new()
                            }
                        },
                    },
                };
                let (t, x) = if val[6..] != [0xFF, 0xFF] {
                    ("n", Num(Rd(val).f64()?).to_string())
                } else {
                    match val[0] {
                        1 => ("b", val[2].to_string()),
                        2 => ("e", error(val[2]).to_owned()),
                        _ => ("str", text(&words.unwrap_or_default())),
                    }
                };
                self.write(row, col, s, t, &format!("{f}<v>{x}</v>"));
            }
            _ => {}
        }
        Some(())
    }

    fn write(&mut self, row: u32, col: u32, s: u16, t: &str, inner: &str) {
        // 重なったセルは、先のものだけ
        if col > 255 || self.col.is_some_and(|c| c >= col) {
            return;
        }
        self.col = Some(col);
        if self.shown.0 != Some(row) {
            let on = |a: &&[u32; 4]| (a[0]..=a[1]).contains(&row);
            let cols = self.plan.shown.iter().filter(on).map(|a| (a[2], a[3]));
            self.shown = (Some(row), cols.collect());
        }
        let _ = write!(
            self.out,
            "<c r=\"{}\" s=\"{s}\"{} t=\"{t}\">{inner}</c>",
            cell(row, col),
            if self.shown.1.iter().any(|a| (a.0..=a.1).contains(&col)) {
                " ph=\"1\""
            } else {
                ""
            }
        );
    }

    /// 配列数式・共有式・データテーブル。
    fn group(&mut self, id: u16, d: &[u8], base: (u32, u32), book: &Book) -> Option<String> {
        let mut r = Rd(d);
        let a = [
            r.u16()?.into(),
            r.u16()?.into(),
            r.u8()?.into(),
            r.u8()?.into(),
        ];
        if !sound(a) {
            return None;
        }
        if id == 0x236 {
            let f = r.u16()?;
            let mut at = || Some(cell(r.u16()?.into(), u32::from(r.u16()?).min(255)));
            let (p, q) = (at()?, at()?);
            let mut o = format!(
                "<f t=\"dataTable\" ref=\"{}\" dt2D=\"{}\" dtr=\"{}\" del1=\"{}\" del2=\"{}\" r1=\"{p}\"",
                area(a),
                f >> 3 & 1,
                f >> 2 & 1,
                f >> 4 & 1,
                f >> 5 & 1
            );
            if f & 8 != 0 {
                let _ = write!(o, " r2=\"{q}\"");
            }
            o.push_str("/>");
            return Some(o);
        }
        r.take(if id == 0x221 { 6 } else { 2 })?;
        let n = r.u16()?;
        let code = r.take(n.into())?;
        let Some(t) = book.formula(code, r.0, base) else {
            book.lose("式の一部（値だけ残します）");
            return Some(String::new());
        };
        if id == 0x221 {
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
}

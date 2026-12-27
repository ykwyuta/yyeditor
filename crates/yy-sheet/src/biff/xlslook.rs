//! `.xls` の書式（フォント・表示形式・色・罫線・条件付き書式の書式・テーマ）。

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io;

use super::xls::{font_at, string};
use super::{Align, Font, LINES, MAIN, PATTERNS, Rd, pick, text};
use crate::xlsx::zip::Zip;

/// 拡張の書式の番号と中身（`XFEXT`）。
type Ext<'a> = (u16, Rd<'a>);

/// 同じものを 1 つにまとめた一覧。
#[derive(Default)]
struct List {
    all: String,
    at: HashMap<String, usize>,
    count: usize,
}

impl List {
    fn add(&mut self, x: String) -> usize {
        match self.at.get(&x) {
            Some(i) => *i,
            None => self.push(x),
        }
    }

    /// 同じものがあっても足す（もとの番号のままにするため）。
    fn push(&mut self, x: String) -> usize {
        let n = self.count;
        self.count += 1;
        self.all.push_str(&x);
        self.at.entry(x).or_insert(n);
        n
    }
}

#[derive(Default)]
pub(super) struct Look {
    pub fonts: Vec<Font>,
    /// 色の番号（フォントごと）
    ink: Vec<u16>,
    formats: String,
    codes: HashMap<u16, String>,
    palette: String,
    xfs: Vec<Vec<u8>>,
    exts: BTreeMap<u16, Vec<u8>>,
    /// 拡張の書式を作ったときの、書式の数
    known: Option<u16>,
    dxfs: List,
    theme: Option<Vec<u8>>,
}

fn indexed(name: &str, i: u32) -> String {
    if i == 0x7FFF {
        format!("<{name} auto=\"1\"/>")
    } else {
        format!("<{name} indexed=\"{i}\"/>")
    }
}

/// 種類と値の付いた色。
fn tagged(name: &str, kind: u32, value: u32, tint: f64) -> Option<String> {
    let [r, g, b, _] = value.to_le_bytes();
    let mut o = match kind {
        0 => format!("<{name} auto=\"1\""),
        1 => format!("<{name} indexed=\"{value}\""),
        2 => format!("<{name} rgb=\"FF{r:02X}{g:02X}{b:02X}\""),
        3 => format!("<{name} theme=\"{value}\""),
        _ => return None,
    };
    if tint != 0.0 && tint.is_finite() {
        let _ = write!(o, " tint=\"{tint}\"");
    }
    o.push_str("/>");
    Some(o)
}

/// 条件付き書式などの色（種類は 4 バイト、濃さは小数）。
pub(super) fn color16(r: &mut Rd<'_>, name: &str) -> Option<String> {
    let (k, v, t) = (r.u32()?, r.u32()?, r.f64()?);
    tagged(name, k, v, t)
}

/// 拡張の書式の色。
fn color_ext(mut r: Rd<'_>, name: &str) -> Option<String> {
    let (k, t, v) = (r.u16()?, r.u16()? as i16, r.u32()?);
    tagged(name, k.into(), v, f64::from(t) / 32767.0)
}

/// 拡張の書式を並べる（数と、番号・大きさ・中身）。
fn exts<'a>(r: &mut Rd<'a>) -> Vec<Ext<'a>> {
    let mut o = Vec::new();
    let Some(n) = r.u16() else { return o };
    for _ in 0..n {
        let one = (|| {
            let (id, size) = (r.u16()?, r.u16()?);
            Some((id, Rd(r.take(usize::from(size).checked_sub(4)?)?)))
        })();
        let Some(e) = one else { break };
        o.push(e);
    }
    o
}

fn gradient(mut r: Rd<'_>) -> Option<String> {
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
        let (k, c, at, tint) = (r.u16()?, r.u32()?, r.f64()?, r.f64()?);
        let c = tagged("color", k.into(), c, tint)?;
        let _ = write!(o, "<stop position=\"{at}\">{c}</stop>");
    }
    o.push_str("</gradientFill></fill>");
    Some(o)
}

/// 罫線（左・右・上・下・斜めの線の種類と色）。
fn border(lines: [u32; 5], colors: &[String; 5], diagonal: u32) -> String {
    let mut o = format!(
        "<border diagonalDown=\"{}\" diagonalUp=\"{}\">",
        diagonal & 1,
        diagonal >> 1 & 1
    );
    for ((n, l), c) in (["left", "right", "top", "bottom", "diagonal"].iter())
        .zip(lines)
        .zip(colors)
    {
        if l == 0 {
            let _ = write!(o, "<{n}/>");
        } else {
            let _ = write!(o, "<{n} style=\"{}\">{c}</{n}>", pick(&LINES, l));
        }
    }
    o.push_str("</border>");
    o
}

impl Look {
    pub(super) fn record(&mut self, id: u16, d: &[u8]) {
        let _ = self.one(id, d);
    }

    fn one(&mut self, id: u16, d: &[u8]) -> Option<()> {
        let mut r = Rd(d);
        match id {
            0x31 => {
                let mut f = Font {
                    size: 11.0,
                    bold: false,
                    italic: false,
                    strike: false,
                    script: 0,
                    underline: 0,
                    family: 0,
                    charset: 0,
                    scheme: 0,
                    name: String::new(),
                    color: String::new(),
                };
                let ink = font(&mut r, &mut f).unwrap_or(0x7FFF);
                f.color = indexed("color", ink.into());
                self.fonts.push(f);
                self.ink.push(ink);
            }
            0x41E => {
                let (i, s) = (r.u16()?, string(&mut r)?);
                let _ = write!(
                    self.formats,
                    "<numFmt numFmtId=\"{i}\" formatCode=\"{}\"/>",
                    text(&s)
                );
                self.codes.insert(i, s);
            }
            0x92 => {
                r.take(2)?;
                // 初めの 8 つは決まった色
                self.palette = "<rgbColor rgb=\"FF000000\"/>".repeat(8);
                for _ in 0..56 {
                    let c = r.take(4)?;
                    let _ = write!(
                        self.palette,
                        "<rgbColor rgb=\"FF{:02X}{:02X}{:02X}\"/>",
                        c[0], c[1], c[2]
                    );
                }
            }
            0xE0 => self.xfs.push(d.to_vec()),
            0x87C => {
                r.take(14)?;
                self.known = r.u16();
            }
            0x87D => {
                r.take(14)?;
                let i = r.u16()?;
                r.take(2)?;
                self.exts.insert(i, r.0.to_vec());
            }
            0x88D => {
                let x = super::xlsb::dxf(&mut Rd(d.get(12..)?))?;
                // 番号で使われるので、まとめない
                self.dxfs.all.push_str(&x);
                let n = self.dxfs.at.len();
                self.dxfs.at.insert(format!("{n}"), n);
            }
            _ => {}
        }
        Some(())
    }

    pub(super) fn theme(&mut self, kind: u32, b: Vec<u8>) {
        let read = || -> io::Result<Option<Vec<u8>>> {
            let len = b.len() as u64;
            let z = Zip::of(Box::new(io::Cursor::new(b)), len)?;
            z.read("theme/theme/theme1.xml", 16 << 20)
        };
        if kind != 0 {
            self.theme = read().ok().flatten();
        }
    }

    /// 表示形式。
    pub(super) fn code(&self, i: u16) -> Option<String> {
        let own = self.codes.get(&i).cloned();
        own.or_else(|| Some(crate::xlsx::styles::builtin(i.into())?.to_owned()))
    }

    /// 基準のフォントの名前と大きさ。
    pub(super) fn base(&self) -> (&str, f64) {
        self.fonts
            .first()
            .map_or(("Arial", 10.0), |f| (f.name.as_str(), f.size))
    }

    /// 条件付き書式の書式（`DXFN`）を足して、番号を返す。`more` なら、後ろに拡張の書式がある。
    pub(super) fn dxf(&mut self, d: &[u8], more: bool) -> Option<(usize, usize)> {
        let mut r = Rd(d);
        let f = r.u32()?;
        let g = r.u16()?;
        let on = |b: u32| f >> b & 1 == 0;
        let has = |b: u32| f >> b & 1 == 1;
        let (mut font, mut ink) = (String::new(), None);
        let mut format = String::new();
        let (mut kind, mut fg, mut bg) = (None, String::new(), String::new());
        let (mut lines, mut inks) = ([0; 5], <[String; 5]>::default());
        if has(25) {
            if g & 1 != 0 {
                let n = usize::from(r.u16()?);
                let mut c = Rd(r.take(n.checked_sub(2)?)?);
                let _ = write!(
                    format,
                    "<numFmt numFmtId=\"0\" formatCode=\"{}\"/>",
                    text(&string(&mut c)?)
                );
            } else {
                let i = r.take(2)?[1];
                let code = self.code(i.into()).unwrap_or_default();
                let _ = write!(
                    format,
                    "<numFmt numFmtId=\"{i}\" formatCode=\"{}\"/>",
                    text(&code)
                );
            }
        }
        if has(26) {
            let mut b = Rd(r.take(118)?);
            b.take(64)?;
            b.u32()?;
            let (ts, weight) = (b.u32()?, b.u16()?);
            b.take(2)?;
            let line = b.u8()?;
            b.take(3)?;
            let c = b.u32()?;
            b.take(4)?;
            let skip = b.u32()?;
            b.take(4)?;
            let (no_line, no_weight) = (b.u32()?, b.u32()?);
            if no_weight == 0 {
                let _ = write!(font, "<b val=\"{}\"/>", u8::from(weight >= 600));
            }
            if skip & 2 == 0 {
                let _ = write!(font, "<i val=\"{}\"/>", ts >> 1 & 1);
            }
            if skip & 0x80 == 0 {
                let _ = write!(font, "<strike val=\"{}\"/>", ts >> 7 & 1);
            }
            if no_line == 0 {
                font.push_str(match line {
                    0 => "<u val=\"none\"/>",
                    2 | 0x22 => "<u val=\"double\"/>",
                    _ => "<u/>",
                });
            }
            if c != u32::MAX {
                ink = Some(indexed("color", c));
            }
        }
        if has(27) {
            r.take(8)?;
        }
        let mut bordered = false;
        if has(28) {
            let (a, b) = (r.u32()?, r.u32()?);
            let all = [a & 15, a >> 4 & 15, a >> 8 & 15, a >> 12 & 15];
            let ink = [a >> 16 & 127, a >> 23 & 127, b & 127, b >> 7 & 127];
            for i in 0..4 {
                if on(10 + i as u32) {
                    bordered = true;
                    lines[i] = all[i];
                    inks[i] = indexed("color", ink[i]);
                }
            }
        }
        if has(29) {
            let (p, c) = (r.u16()?, u32::from(r.u16()?));
            if on(16) {
                kind = Some(u32::from(p >> 10));
            }
            if on(17) {
                fg = indexed("fgColor", c & 127);
            }
            if on(18) {
                bg = indexed("bgColor", c >> 7 & 127);
            }
        }
        if has(30) {
            r.take(2)?;
        }
        let used = d.len() - r.0.len();
        if more && r.0.len() >= 8 {
            r.take(6)?;
            for (id, b) in exts(&mut r) {
                let c = |n| color_ext(b, n);
                match id {
                    4 => fg = c("fgColor").unwrap_or(fg),
                    5 => bg = c("bgColor").unwrap_or(bg),
                    7..=10 => {
                        let i = [2, 3, 0, 1][usize::from(id) - 7];
                        inks[i] = c("color").unwrap_or_default();
                    }
                    13 => ink = c("color").or(ink),
                    _ => {}
                }
            }
        }
        let mut o = format!(
            "<dxf><font>{font}{}</font>{format}",
            ink.unwrap_or_default()
        );
        if kind.is_some() || !fg.is_empty() || !bg.is_empty() {
            let _ = write!(
                o,
                "<fill><patternFill patternType=\"{}\">{fg}{bg}</patternFill></fill>",
                pick(&PATTERNS, kind.unwrap_or(1).max(1))
            );
        }
        if bordered {
            let mut s = String::new();
            for (i, n) in ["left", "right", "top", "bottom"].iter().enumerate() {
                if on(10 + i as u32) {
                    let _ = write!(
                        s,
                        "<{n} style=\"{}\">{}</{n}>",
                        pick(&LINES, lines[i]),
                        inks[i]
                    );
                }
            }
            let _ = write!(o, "<border>{s}</border>");
        }
        o.push_str("</dxf>");
        Some((self.dxfs.add(o), used))
    }

    /// 書式の部品と、テーマ。
    pub(super) fn finish(self) -> (String, Option<Vec<u8>>) {
        let mut fonts = List::default();
        let mut fills = List::default();
        let mut borders = List::default();
        // 決まった番号のもの
        fills.add("<fill><patternFill patternType=\"none\"/></fill>".into());
        fills.add("<fill><patternFill patternType=\"gray125\"/></fill>".into());
        // ふりがなは、ファイルの番号で指す
        for f in &self.fonts {
            fonts.push(format!("<font>{}</font>", f.xml("name")));
        }
        let mut cells = String::new();
        let mut base = String::new();
        // 書式を足した古いアプリで保存されたときは、拡張の書式が合わない
        let fresh = self.known.is_none_or(|n| usize::from(n) == self.xfs.len());
        for (i, x) in self.xfs.iter().enumerate() {
            let ext = self.exts.get(&(i as u16)).filter(|_| fresh);
            let ext = ext.map_or(Vec::new(), |b| exts(&mut Rd(b)));
            let one = self.xf(x, &ext, &mut fonts, &mut fills, &mut borders);
            let one = one.unwrap_or_else(|| "<xf/>".into());
            if i == 0 {
                base.clone_from(&one);
            }
            cells.push_str(&one);
        }
        let mut palette = self.palette;
        if !palette.is_empty() {
            palette = format!("<colors><indexedColors>{palette}</indexedColors></colors>");
        }
        (
            format!(
                "<styleSheet xmlns=\"{MAIN}\"><numFmts>{}</numFmts><fonts>{}</fonts><fills>{}</fills><borders>{}</borders><cellStyleXfs>{base}</cellStyleXfs><cellXfs>{cells}</cellXfs><dxfs>{}</dxfs>{palette}</styleSheet>",
                self.formats, fonts.all, fills.all, borders.all, self.dxfs.all
            ),
            self.theme,
        )
    }

    fn xf(
        &self,
        x: &[u8],
        ext: &[Ext<'_>],
        fonts: &mut List,
        fills: &mut List,
        borders: &mut List,
    ) -> Option<String> {
        let mut r = Rd(x);
        let (font, format, flags) = (font_at(r.u16()?), r.u16()?, r.u16()?);
        let (align, turn, more) = (r.u8()?, r.u8()?, r.u8()?);
        r.take(1)?;
        let (a, b, c) = (r.u32()?, r.u32()?, u32::from(r.u16()?));
        let mut inks = [
            a >> 16 & 127,
            a >> 23 & 127,
            b & 127,
            b >> 7 & 127,
            b >> 14 & 127,
        ]
        .map(|i| indexed("color", i));
        let mut fg = indexed("fgColor", c & 127);
        let mut bg = indexed("bgColor", c >> 7 & 127);
        let (mut ink, mut scheme, mut grade) = (None, None, None);
        let mut indent = u32::from(more & 15);
        for (id, b) in ext {
            let mut b = *b;
            match id {
                4 => fg = color_ext(b, "fgColor").unwrap_or(fg),
                5 => bg = color_ext(b, "bgColor").unwrap_or(bg),
                6 => grade = gradient(b),
                7..=11 => {
                    let i = [2, 3, 0, 1, 4][usize::from(*id) - 7];
                    if let Some(c) = color_ext(b, "color") {
                        inks[i] = c;
                    }
                }
                13 => ink = color_ext(b, "color"),
                14 => scheme = b.u8(),
                15 => indent = b.u16().map_or(indent, u32::from),
                _ => {}
            }
        }
        let f = self.fonts.get(usize::from(font)).or(self.fonts.first());
        let font = f.map_or(0, |f| {
            let mut x = f.xml("name");
            if let Some(c) = ink {
                x = x.replacen(&f.color, &c, 1);
            }
            match scheme {
                Some(1) => x.push_str("<scheme val=\"major\"/>"),
                Some(2) => x.push_str("<scheme val=\"minor\"/>"),
                _ => {}
            }
            fonts.add(format!("<font>{x}</font>"))
        });
        let fill = match (grade, b >> 26 & 63) {
            (Some(g), _) => fills.add(g),
            (_, 0) => 0,
            (_, k) => fills.add(format!(
                "<fill><patternFill patternType=\"{}\">{fg}{bg}</patternFill></fill>",
                pick(&PATTERNS, k)
            )),
        };
        let lines = [a & 15, a >> 4 & 15, a >> 8 & 15, a >> 12 & 15, b >> 21 & 15];
        let edge = borders.add(border(lines, &inks, a >> 30));
        let mut o = format!(
            "<xf numFmtId=\"{format}\" fontId=\"{font}\" fillId=\"{fill}\" borderId=\"{edge}\" applyNumberFormat=\"1\" applyFont=\"1\" applyFill=\"1\" applyBorder=\"1\" applyAlignment=\"1\" applyProtection=\"1\">"
        );
        Align {
            h: u32::from(align & 7),
            v: u32::from(align >> 4 & 7),
            wrap: align & 8 != 0,
            shrink: more & 0x10 != 0,
            turn,
            indent,
            locked: flags & 1 != 0,
            hidden: flags & 2 != 0,
        }
        .xml(&mut o);
        o.push_str("</xf>");
        Some(o)
    }
}

/// フォントを読んで、色の番号を返す。
fn font(r: &mut Rd<'_>, f: &mut Font) -> Option<u16> {
    let (size, bits, ink, bold) = (r.u16()?, r.u16()?, r.u16()?, r.u16()?);
    f.size = f64::from(size) / 20.0;
    f.bold = bold >= 600;
    f.italic = bits & 2 != 0;
    f.strike = bits & 8 != 0;
    f.script = r.u16()?;
    f.underline = r.u8()?;
    f.family = r.u8()?;
    f.charset = r.u8()?;
    r.take(1)?;
    let n = r.u8()?;
    f.name = r.narrow(n.into())?;
    Some(ink)
}

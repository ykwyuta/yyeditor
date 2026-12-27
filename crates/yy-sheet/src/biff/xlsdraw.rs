//! `.xls` の図（画像・図形・メモの枠・フォームの部品）。
//!
//! Excel 2007 からの図形は、もとの XML が図形の中に入っているので、それを使う。ないときは、図形の種類と
//! 色から作る。

use std::fmt::Write as _;
use std::io::{self, Read};

use super::xls::Links;
use super::{Rd, pick, text};
use crate::controls::Kind;
use crate::xlsx::zip::Zip;

/// 図の数の上限。
const MAX_SHAPES: usize = 20_000;
/// 画像 1 つの大きさの上限。
const MAX_IMAGE: u64 = 256 << 20;
/// 入れ子の深さの上限。
const DEPTH: usize = 16;

pub(super) const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
pub(super) const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

/// 記録 1 つ（中身の番号・種類・中身）。
fn escher<'a>(r: &mut Rd<'a>) -> Option<(u16, u16, &'a [u8])> {
    let (v, t, n) = (r.u16()?, r.u16()?, r.u32()?);
    let n = (n as usize).min(r.0.len());
    Some((v, t, r.take(n)?))
}

pub(super) type Picture = Option<(&'static str, Vec<u8>)>;

/// ブックの画像の一覧。
pub(super) fn pictures(b: &[u8]) -> Vec<Picture> {
    let mut o = Vec::new();
    let mut r = Rd(b);
    let Some((_, 0xF000, all)) = escher(&mut r) else {
        return o;
    };
    let mut r = Rd(all);
    while let Some((_, t, list)) = escher(&mut r) {
        if t != 0xF001 {
            continue;
        }
        let mut r = Rd(list);
        while let Some((v, t, d)) = escher(&mut r) {
            if o.len() >= MAX_SHAPES {
                break;
            }
            o.push(if t == 0xF007 {
                // 名前の長さは 33 バイト目
                let skip = 36 + d.get(33).copied().map_or(0, usize::from);
                d.get(skip..).and_then(|b| {
                    let (v, t, d) = escher(&mut Rd(b))?;
                    picture(v, t, d)
                })
            } else {
                picture(v, t, d)
            });
        }
    }
    o
}

fn picture(v: u16, t: u16, d: &[u8]) -> Picture {
    let inst = v >> 4;
    let mut r = Rd(d);
    // 番号の 1 つ多いものは、控えが 2 つある
    let two = match t {
        0xF01A => inst == 0x3D5,
        0xF01B => inst == 0x217,
        0xF01D | 0xF02A => matches!(inst, 0x46B | 0x6E3),
        0xF01E => inst == 0x6E1,
        0xF01F => inst == 0x7A9,
        0xF029 => inst == 0x6E5,
        _ => return None,
    };
    r.take(if two { 32 } else { 16 })?;
    if !matches!(t, 0xF01A | 0xF01B) {
        r.take(1)?;
        let b = r.0;
        return Some(match t {
            0xF01E => ("png", b.to_vec()),
            0xF01F => ("bmp", bitmap(b)?),
            0xF029 => ("tiff", b.to_vec()),
            _ => ("jpeg", b.to_vec()),
        });
    }
    let size = r.u32()?;
    let bounds = r.take(16)?;
    let ext = [r.u32()?, r.u32()?];
    r.take(4)?;
    let packed = r.u8()? == 0;
    r.take(1)?;
    let mut b = Vec::new();
    if packed {
        let most = u64::from(size).min(MAX_IMAGE);
        let mut z = flate2::read::ZlibDecoder::new(r.0).take(most);
        // 途中で壊れていれば、使わない
        z.read_to_end(&mut b).ok()?;
    } else {
        b = r.0.to_vec();
    }
    if t == 0xF01A {
        return Some(("emf", b));
    }
    // 大きさを書いた頭を付ける
    let mut r = Rd(bounds);
    let c = [r.u32()?, r.u32()?, r.u32()?, r.u32()?].map(|v| v as i32 as i16 as u16);
    let wide = f64::from((c[2] as i16).wrapping_sub(c[0] as i16)).abs();
    let inch = f64::from(ext[0].max(1)) / 914_400.0;
    let per = (wide / inch).clamp(1.0, 65_535.0) as u16;
    let words = [0xCDD7, 0x9AC6, 0, c[0], c[1], c[2], c[3], per, 0, 0];
    let sum = words.iter().fold(0, |a, w| a ^ w);
    let mut o = Vec::with_capacity(b.len() + 22);
    for w in words.into_iter().chain([sum]) {
        o.extend(w.to_le_bytes());
    }
    o.extend(b);
    Some(("wmf", o))
}

/// 頭のないビットマップに、ファイルの頭を付ける。
fn bitmap(b: &[u8]) -> Option<Vec<u8>> {
    let mut r = Rd(b);
    let head = r.u32()?;
    let (bits, packing, used) = if head == 12 {
        r.take(6)?;
        (r.u16()?, 0, 0)
    } else {
        r.take(10)?;
        let v = (r.u16()?, r.u32()?);
        r.take(12)?;
        (v.0, v.1, r.u32()?)
    };
    let colors = match (used, bits) {
        (0, 1..=8) => 1 << bits,
        (n, _) => n.min(256),
    };
    let mut at = 14 + head.min(1 << 16) + colors * if head == 12 { 3 } else { 4 };
    if head == 40 && packing == 3 {
        at += 12;
    }
    let mut o = b"BM".to_vec();
    o.extend((b.len() as u32 + 14).to_le_bytes());
    o.extend([0; 4]);
    o.extend(at.to_le_bytes());
    o.extend(b);
    Some(o)
}

/// 図形 1 つ。
#[derive(Default)]
pub(super) struct Shape {
    /// 種類（四角・楕円など）
    kind: u16,
    /// 番号（ブックの中で重ならない）
    pub id: u32,
    flags: u32,
    props: Vec<(u16, u32, Option<Vec<u8>>)>,
    /// 位置（列・ずれ・行・ずれが 2 組）と、セルとの動き方
    pub anchor: Option<(u16, [u16; 8])>,
    /// オブジェクトの記録が対応するか
    pub client: bool,
    /// 組（中の図形の数）
    inner: usize,
}

impl Shape {
    fn prop(&self, id: u16) -> Option<u32> {
        self.props.iter().rev().find(|p| p.0 == id).map(|p| p.1)
    }

    fn data(&self, id: u16) -> Option<&[u8]> {
        let p = self.props.iter().rev().find(|p| p.0 == id)?;
        p.2.as_deref()
    }

    fn name(&self) -> Option<String> {
        let b = self.data(0x380)?;
        let s = Rd(b).wide(b.len() / 2)?;
        let s = s.trim_end_matches('\0');
        (!s.is_empty()).then(|| s.to_owned())
    }
}

/// シートの図形（書いた順。組の中のものも、組のすぐ後に並ぶ）。
pub(super) fn shapes(b: &[u8]) -> Vec<Shape> {
    let mut o = Vec::new();
    let mut r = Rd(b);
    while let Some((_, t, d)) = escher(&mut r) {
        match t {
            0xF002 => {
                let mut r = Rd(d);
                while let Some((_, t, d)) = escher(&mut r) {
                    if t == 0xF003 {
                        // 初めの図形は、全体の入れ物
                        group(d, &mut o, 0);
                    }
                }
            }
            0xF004 => o.extend(shape(d)),
            0xF003 => group(d, &mut o, 1),
            _ => {}
        }
    }
    // 全体の入れ物は、オブジェクトを持たない
    o.retain(|s| s.anchor.is_some() || s.client);
    o
}

fn group(b: &[u8], o: &mut Vec<Shape>, depth: usize) {
    if depth > DEPTH {
        return;
    }
    let head = o.len();
    let mut r = Rd(b);
    while let Some((_, t, d)) = escher(&mut r) {
        if o.len() >= MAX_SHAPES {
            break;
        }
        match t {
            0xF004 => o.extend(shape(d)),
            0xF003 => group(d, o, depth + 1),
            _ => {}
        }
    }
    let n = o.len().saturating_sub(head + 1);
    if depth > 0
        && let Some(s) = o.get_mut(head)
    {
        s.inner = n;
    }
}

fn shape(b: &[u8]) -> Option<Shape> {
    let mut o = Shape::default();
    let mut r = Rd(b);
    while let Some((v, t, d)) = escher(&mut r) {
        let mut c = Rd(d);
        match t {
            0xF00A => {
                o.kind = v >> 4;
                o.id = c.u32()?;
                o.flags = c.u32()?;
            }
            0xF00B | 0xF121 | 0xF122 => {
                let n = usize::from(v >> 4);
                let mut list = Vec::new();
                for _ in 0..n {
                    let (Some(p), Some(v)) = (c.u16(), c.u32()) else {
                        break;
                    };
                    list.push((p, v));
                }
                for (p, v) in list {
                    let data = if p & 0x8000 != 0 {
                        let n = (v as usize).min(c.0.len());
                        c.take(n).map(<[u8]>::to_vec)
                    } else {
                        None
                    };
                    o.props.push((p & 0x3FFF, v, data));
                }
            }
            0xF010 => {
                let f = c.u16()?;
                let mut a = [0; 8];
                for v in &mut a {
                    *v = c.u16()?;
                }
                o.anchor = Some((f, a));
            }
            0xF011 => o.client = true,
            _ => {}
        }
    }
    Some(o)
}

/// オブジェクトの記録の中の、項目の一覧。
pub(super) struct Obj {
    pub kind: u16,
    pub id: u16,
    /// Excel が自分で出すもの（フィルターの矢印など）
    pub own: bool,
    fields: Vec<(u16, Vec<u8>)>,
    /// 文字と、文字ごとの書式
    pub words: Option<(String, Vec<(u16, u16)>)>,
    /// グラフの始まり
    pub chart: Option<usize>,
}

pub(super) fn object(d: &[u8]) -> Option<Obj> {
    let mut r = Rd(d);
    let mut o = Obj {
        kind: 0,
        id: 0,
        own: false,
        fields: Vec::new(),
        words: None,
        chart: None,
    };
    while let (Some(t), Some(n)) = (r.u16(), r.u16()) {
        match t {
            0 => break,
            // 一覧の項目の長さは当てにならない（いつも最後にある）
            0x13 => {
                o.fields.push((t, r.0.to_vec()));
                break;
            }
            _ => {}
        }
        let Some(b) = r.take(n.into()) else { break };
        if t == 0x15 {
            let mut c = Rd(b);
            (o.kind, o.id) = (c.u16()?, c.u16()?);
            o.own = c.u16()? & 0x100 != 0;
        }
        o.fields.push((t, b.to_vec()));
    }
    Some(o)
}

impl Obj {
    fn field(&self, t: u16) -> Option<Rd<'_>> {
        self.fields.iter().find(|f| f.0 == t).map(|f| Rd(&f.1))
    }

    /// 埋め込みのオブジェクトの絵か。
    pub(super) fn embedded(&self) -> bool {
        self.kind == 8 && self.field(9).is_some()
    }

    /// フォームの部品の種類（フィルターの矢印などは `None`）。
    pub(super) fn control(&self) -> Option<Kind> {
        Some(match self.kind {
            7 => Kind::Button,
            0x0B => Kind::Check,
            0x0C => Kind::Radio,
            0x0E => Kind::Label,
            0x10 => Kind::Spin,
            0x11 => Kind::Scroll,
            0x12 => Kind::List(false),
            0x13 => Kind::Group,
            0x14 if self.field(0x0C).is_some() => Kind::List(true),
            _ => return None,
        })
    }

    /// 部品の設定。`formula` は式を戻す。
    pub(super) fn settings(
        &self,
        formula: &dyn Fn(&[u8]) -> Option<String>,
    ) -> (Vec<(&'static str, String)>, bool) {
        let mut o = Vec::new();
        let read = |mut r: Rd<'_>| -> Option<String> {
            let n = r.u16()? & 0x7FFF;
            r.take(4)?;
            formula(r.take(n.into())?)
        };
        if let Some(on) = self.field(0x0A).and_then(|mut r| r.u16())
            && on != 0
        {
            let v = if on == 1 { "Checked" } else { "Mixed" };
            o.push(("checked", v.to_owned()));
        }
        for t in [0x0E, 0x14] {
            if let Some(f) = self.field(t).and_then(read) {
                o.push(("fmlaLink", f));
            }
        }
        if let Some(mut r) = self.field(0x0C)
            && r.take(4).is_some()
        {
            for n in ["val", "min", "max", "inc", "page", "horiz"] {
                let Some(v) = r.u16() else { break };
                match n {
                    "horiz" if v == 0 => {}
                    "val" if matches!(self.kind, 0x12 | 0x14) => {}
                    "min" | "max" if matches!(self.kind, 0x12 | 0x14) => {}
                    _ => o.push((n, (v as i16).to_string())),
                }
            }
        }
        let mut list = || -> Option<()> {
            let mut r = self.field(0x13)?;
            let n = r.u16()?;
            let f = r.take(n.into())?;
            if let Some(f) = read(Rd(f)) {
                o.push(("fmlaRange", f));
            }
            r.take(2)?;
            o.push(("sel", r.u16()?.to_string()));
            Some(())
        };
        let _ = list();
        let first = (self.field(0x11))
            .and_then(|mut r| r.take(4))
            .is_some_and(|b| b[2] != 0);
        (o, first)
    }
}

/// 直した図形。
pub(super) struct Made {
    /// 図形の要素
    pub xml: String,
    /// 足す部品（名前と中身）と、図の部品の関連（番号・種類・相手）
    pub parts: Vec<(String, Vec<u8>)>,
    pub links: Vec<(String, String, String)>,
}

/// 図形の中に入っている、もとの XML を取り出す。`key` は、ほかと重ならない名前。
fn original(s: &Shape, key: &str) -> Option<Made> {
    let b = s.data(0x3A9)?;
    let read = || -> io::Result<Option<Made>> {
        let len = b.len() as u64;
        let z = Zip::of(Box::new(io::Cursor::new(b.to_vec())), len)?;
        let names = z.names();
        let Some(main) = (names.iter())
            .find(|n| matches!(n.as_str(), "drs/shapexml.xml" | "drs/e2odoc.xml"))
            .cloned()
        else {
            return Ok(None);
        };
        let Some(x) = z.read(&main, 16 << 20)? else {
            return Ok(None);
        };
        let x = String::from_utf8_lossy(&x);
        let cut = || {
            let i = x.find("</xdr:to>")? + 9;
            let n = x[i..].rfind("<xdr:clientData")?;
            Some(x[i..i + n].to_owned())
        };
        let Some(mut xml) = cut() else {
            return Ok(None);
        };
        let mut o = Made {
            xml: String::new(),
            parts: Vec::new(),
            links: Vec::new(),
        };
        for r in crate::xlsx::read::rels(&z, &main)? {
            let id = format!("{key}{}", r.id);
            xml = xml.replace(&format!("=\"{}\"", r.id), &format!("=\"{id}\""));
            if r.external {
                continue;
            }
            o.links
                .push((id, r.full.to_string(), format!("/xl/{key}/{}", r.target)));
        }
        if !o.links.is_empty() {
            for n in names.iter().take(1000) {
                if n.starts_with("drs/")
                    && let Some(mut b) = z.read(n, 64 << 20)?
                {
                    // SmartArt のデータは、絵の部品を番号で指す
                    if n.starts_with("drs/diagrams/data") {
                        let s = String::from_utf8_lossy(&b);
                        b = s
                            .replace("relId=\"", &format!("relId=\"{key}"))
                            .into_bytes();
                    }
                    o.parts.push((format!("xl/{key}/{n}"), b));
                }
            }
        }
        o.xml = xml;
        Ok(Some(o))
    };
    read().ok().flatten()
}

fn rgb(v: u32) -> String {
    let [r, g, b, k] = v.to_le_bytes();
    if k & 8 != 0 {
        // 色の番号の表の色
        let [r, g, b] = super::xlschart::palette(u32::from(r));
        return format!("{r:02X}{g:02X}{b:02X}");
    }
    if k & 0x10 != 0 {
        return if r == 0xF4 { "FFFFFF" } else { "000000" }.into();
    }
    format!("{r:02X}{g:02X}{b:02X}")
}

/// 種類と色から図形を作る。
fn plain(s: &Shape, n: usize, o: &Obj, fonts: &[super::Font]) -> Option<String> {
    let line = matches!(s.kind, 20 | 32..=40);
    let shape = match s.kind {
        1 | 202 => "rect",
        2 => "roundRect",
        3 => "ellipse",
        4 => "diamond",
        5 => "triangle",
        6 => "rtTriangle",
        7 => "parallelogram",
        8 => "trapezoid",
        9 => "hexagon",
        10 => "octagon",
        11 => "plus",
        12 => "star5",
        13 => "rightArrow",
        15 => "homePlate",
        16 => "cube",
        20 | 32 => "line",
        33 => "bentConnector2",
        34 => "bentConnector3",
        38 => "curvedConnector3",
        21 => "plaque",
        22 => "can",
        23 => "donut",
        55 => "chevron",
        56 => "pentagon",
        57 => "noSmoking",
        58 => "star8",
        59 => "star16",
        60 => "star32",
        61 => "wedgeRectCallout",
        62 => "wedgeRoundRectCallout",
        63 => "wedgeEllipseCallout",
        64 => "wave",
        65 => "foldedCorner",
        66 => "leftArrow",
        67 => "downArrow",
        68 => "upArrow",
        69 => "leftRightArrow",
        70 => "upDownArrow",
        71 => "irregularSeal1",
        72 => "irregularSeal2",
        73 => "lightningBolt",
        74 => "heart",
        84 => "bevel",
        85 => "leftBracket",
        86 => "rightBracket",
        87 => "leftBrace",
        88 => "rightBrace",
        92 => "star24",
        96 => "smileyFace",
        97 => "verticalScroll",
        98 => "horizontalScroll",
        106 => "cloudCallout",
        109 => "flowChartProcess",
        110 => "flowChartDecision",
        111 => "flowChartInputOutput",
        112 => "flowChartPredefinedProcess",
        113 => "flowChartInternalStorage",
        114 => "flowChartDocument",
        115 => "flowChartMultidocument",
        116 => "flowChartTerminator",
        117 => "flowChartPreparation",
        118 => "flowChartManualInput",
        119 => "flowChartManualOperation",
        120 => "flowChartConnector",
        121 => "flowChartPunchedCard",
        122 => "flowChartPunchedTape",
        130 => "flowChartOnlineStorage",
        132 => "flowChartMagneticDisk",
        133 => "flowChartMagneticDrum",
        134 => "flowChartDisplay",
        135 => "flowChartDelay",
        176 => "flowChartAlternateProcess",
        177 => "flowChartOffpageConnector",
        183 => "sun",
        184 => "moon",
        185 => "bracketPair",
        186 => "bracePair",
        187 => "star4",
        _ => return None,
    };
    // 上の 2 バイトが、値を使うかを表す
    let on = |id: u16, bit: u32, plain: bool| match s.prop(id) {
        Some(v) if v >> (bit + 16) & 1 == 1 => v >> bit & 1 == 1,
        _ => plain,
    };
    let name = text(&s.name().unwrap_or_else(|| format!("図形 {n}")));
    let turn = s.prop(4).unwrap_or(0) as i32;
    let mut x = format!(
        "<a:xfrm rot=\"{}\" flipH=\"{}\" flipV=\"{}\"/><a:prstGeom prst=\"{shape}\"><a:avLst/></a:prstGeom>",
        i64::from(turn) * 60_000 / 65_536,
        s.flags >> 6 & 1,
        s.flags >> 7 & 1
    );
    if !line && on(0x1BF, 4, true) {
        let c = s.prop(0x181).map_or("FFFFFF".into(), rgb);
        let _ = write!(x, "<a:solidFill><a:srgbClr val=\"{c}\"/></a:solidFill>");
    } else {
        x.push_str("<a:noFill/>");
    }
    if on(0x1FF, 3, true) {
        const DASH: [&str; 11] = [
            "solid",
            "sysDash",
            "sysDot",
            "sysDashDot",
            "sysDashDotDot",
            "dot",
            "dash",
            "lgDash",
            "dashDot",
            "lgDashDot",
            "lgDashDotDot",
        ];
        const ENDS: [&str; 6] = ["none", "triangle", "stealth", "diamond", "oval", "arrow"];
        let _ = write!(
            x,
            "<a:ln w=\"{}\"><a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill><a:prstDash val=\"{}\"/><a:headEnd type=\"{}\"/><a:tailEnd type=\"{}\"/></a:ln>",
            s.prop(0x1CB).unwrap_or(9525).min(20_116_800),
            s.prop(0x1C0).map_or("000000".into(), rgb),
            pick(&DASH, s.prop(0x1CE).unwrap_or(0)),
            pick(&ENDS, s.prop(0x1D0).unwrap_or(0)),
            pick(&ENDS, s.prop(0x1D1).unwrap_or(0))
        );
    } else {
        x.push_str("<a:ln><a:noFill/></a:ln>");
    }
    if line {
        return Some(format!(
            "<xdr:cxnSp macro=\"\"><xdr:nvCxnSpPr><xdr:cNvPr id=\"{}\" name=\"{name}\"/><xdr:cNvCxnSpPr/></xdr:nvCxnSpPr><xdr:spPr>{x}</xdr:spPr></xdr:cxnSp>",
            n + 1
        ));
    }
    let mut body = String::new();
    if let Some((t, runs)) = &o.words
        && !t.is_empty()
    {
        let font = runs.first().and_then(|r| fonts.get(usize::from(r.1)));
        let look = font.map_or(String::new(), |f| {
            format!(
                " sz=\"{:.0}\" b=\"{}\" i=\"{}\"",
                f.size * 100.0,
                u8::from(f.bold),
                u8::from(f.italic)
            )
        });
        body.push_str("<xdr:txBody><a:bodyPr vertOverflow=\"clip\" wrap=\"square\"/><a:lstStyle/>");
        for l in t.split(['\n', '\r']) {
            let _ = write!(
                body,
                "<a:p><a:r><a:rPr{look}><a:solidFill><a:srgbClr val=\"000000\"/></a:solidFill></a:rPr><a:t>{}</a:t></a:r></a:p>",
                text(l)
            );
        }
        body.push_str("</xdr:txBody>");
    }
    Some(format!(
        "<xdr:sp macro=\"\" textlink=\"\"><xdr:nvSpPr><xdr:cNvPr id=\"{}\" name=\"{name}\"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr>{x}</xdr:spPr>{body}</xdr:sp>",
        n + 1
    ))
}

/// 図形 1 つを直す。`n` は何番目か（1 から）、`pics` は画像の一覧。
pub(super) fn convert(
    s: &Shape,
    o: &Obj,
    n: usize,
    key: &str,
    pics: &[Picture],
    fonts: &[super::Font],
) -> Option<Made> {
    if let Some(m) = original(s, key) {
        return Some(m);
    }
    let done = |xml| Made {
        xml,
        parts: Vec::new(),
        links: Vec::new(),
    };
    let Some(i) = s.prop(0x104).filter(|i| *i > 0) else {
        return Some(done(plain(s, n, o, fonts)?));
    };
    let (ext, _) = pics.get(i as usize - 1)?.as_ref()?;
    let name = text(&s.name().unwrap_or_else(|| format!("図 {n}")));
    // 切り取り（上・下・左・右）
    let mut cut = String::new();
    for (id, k) in [(0x100, "t"), (0x101, "b"), (0x102, "l"), (0x103, "r")] {
        if let Some(v) = s.prop(id) {
            let _ = write!(cut, " {k}=\"{}\"", i64::from(v as i32) * 100_000 / 65_536);
        }
    }
    let mut m = done(format!(
        "<xdr:pic><xdr:nvPicPr><xdr:cNvPr id=\"{}\" name=\"{name}\"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed=\"{key}p\"/><a:srcRect{cut}/><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr><a:xfrm rot=\"{}\" flipH=\"{}\" flipV=\"{}\"/><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic>",
        n + 1,
        i64::from(s.prop(4).unwrap_or(0) as i32) * 60_000 / 65_536,
        s.flags >> 6 & 1,
        s.flags >> 7 & 1
    ));
    m.links.push((
        format!("{key}p"),
        format!("{}/image", super::RELS),
        format!("../media/image{i}.{ext}"),
    ));
    Some(m)
}

/// シートの上の位置を、`<from>`・`<to>` にする。
pub(super) fn ends(a: &[u16; 8], cols: &dyn Fn(u32) -> f64, rows: &dyn Fn(u32) -> f64) -> String {
    let mut o = String::new();
    for (n, v) in [("from", &a[..4]), ("to", &a[4..])] {
        let (c, r) = (u32::from(v[0]).min(255), u32::from(v[2]));
        let _ = write!(
            o,
            "<xdr:{n}><xdr:col>{c}</xdr:col><xdr:colOff>{:.0}</xdr:colOff><xdr:row>{r}</xdr:row><xdr:rowOff>{:.0}</xdr:rowOff></xdr:{n}>",
            f64::from(v[1].min(1024)) / 1024.0 * cols(c) * 9525.0,
            f64::from(v[3].min(256)) / 256.0 * rows(r) * 9525.0
        );
    }
    o
}

/// 図の部品と、その関連。
#[derive(Default)]
pub(super) struct Page {
    pub body: String,
    pub links: Links,
}

impl Page {
    pub(super) fn add(&mut self, flags: u16, ends: &str, xml: &str) {
        let moves = pick(
            &["twoCell", "twoCell", "oneCell", "absolute"],
            u32::from(flags & 3),
        );
        let _ = write!(
            self.body,
            "<xdr:twoCellAnchor editAs=\"{moves}\">{ends}{xml}<xdr:clientData/></xdr:twoCellAnchor>"
        );
    }

    pub(super) fn xml(&self) -> String {
        format!(
            "<xdr:wsDr xmlns:xdr=\"{XDR}\" xmlns:a=\"{A}\" xmlns:r=\"{}\">{}</xdr:wsDr>",
            super::RELS,
            self.body
        )
    }
}

impl Shape {
    /// 組の中の図形の数。
    pub(super) fn inside(&self) -> usize {
        self.inner
    }
}

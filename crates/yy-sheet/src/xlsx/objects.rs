//! 図（`drawingN.xml`）の読み書き。
//!
//! グラフは [`draw`](super::draw) に渡し、図形・線・画像は元の XML を残す。書き戻すときは、置き場所・
//! 部品への参照・セルへの参照だけを今のものに置き換える。

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io;
use std::sync::Arc;

use super::draw::{MAX_RAW, Span, SpanKind, chart, raw, spans};
use super::kept::PartCache;
use super::read::{MAX_PART, Rel, rels};
use super::xml::{Event, Xml, attrs_of, esc, unescape};
use super::zip::Zip;
use super::{Lost, MAX_COLS, MAX_ROWS};
use crate::chart::{Chart, ChartKind, Corner, MAX_CHARTS};
use crate::formula::Formula;
use crate::geom::{PX, Placement};
use crate::shape::{Blob, CHART, Link, Look, MAX_OBJECTS, Object, REL, TEXT_LINK, Target, view};
use crate::{Sheet, Workbook};

/// 図の XML の大きさの上限。
const MAX_DRAWING: usize = 32 << 20;

/// 画像の種類（拡張子と、内容の種類）。
pub(super) fn media_type(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "png" => "image/png",
        "jpg" | "jpeg" | "jpe" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" | "dib" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "emf" => "image/x-emf",
        "wmf" => "image/x-wmf",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "wdp" => "image/vnd.ms-photo",
        _ => return None,
    })
}

pub(super) struct Input<'a> {
    pub(super) zip: &'a Zip,
    pub(super) book: &'a Workbook,
    pub(super) look: &'a Look,
    pub(super) media: &'a mut PartCache,
    pub(super) lost: &'a mut Lost,
}

/// 読んだ図の XML（タグの並びと、要素の終わりのタグの番号）。
struct Doc<'a> {
    s: &'a str,
    tags: Vec<Span<'a>>,
    ends: Vec<usize>,
}

impl<'a> Doc<'a> {
    fn new(s: &'a str) -> Doc<'a> {
        let tags = spans(s);
        let mut ends: Vec<usize> = (0..tags.len()).collect();
        let mut open = Vec::new();
        for (i, t) in tags.iter().enumerate() {
            match t.kind {
                SpanKind::Open => open.push(i),
                SpanKind::Close => {
                    if let Some(k) = open.pop() {
                        ends[k] = i;
                    }
                }
                SpanKind::Empty => {}
            }
        }
        Doc { s, tags, ends }
    }

    /// 直接の子。
    fn kids(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        let end = self.ends[i];
        let mut k = i + 1;
        std::iter::from_fn(move || {
            if k >= end {
                return None;
            }
            let now = k;
            k = self.ends[k] + 1;
            Some(now)
        })
    }

    fn name(&self, i: usize) -> &'a str {
        self.tags[i].name
    }

    fn kid(&self, i: usize, name: &str) -> Option<usize> {
        self.kids(i).find(|k| self.name(*k) == name)
    }

    fn attrs(&self, i: usize) -> impl Iterator<Item = (&'a str, &'a str)> + use<'a> {
        let t = &self.tags[i];
        attrs_of(&self.s[t.start..t.end])
    }

    fn attr(&self, i: usize, name: &str) -> Option<&'a str> {
        self.attrs(i).find(|a| a.0 == name).map(|a| a.1)
    }

    /// 子の要素の中の数。
    fn number(&self, i: usize, name: &str) -> Option<f64> {
        let k = self.kid(i, name)?;
        let e = self.ends[k];
        if e == k {
            return None;
        }
        let v: f64 = self.s[self.tags[k].end..self.tags[e].start]
            .trim()
            .parse()
            .ok()?;
        v.is_finite().then_some(v)
    }

    fn corner(&self, i: usize, s: &Sheet) -> Corner {
        let n = |k| self.number(i, k).unwrap_or(0.0);
        s.corner(
            n("row").max(0.0) as u64,
            n("col").max(0.0) as u32,
            n("colOff"),
            n("rowOff"),
        )
    }

    fn pair(&self, i: usize, a: &str, b: &str) -> Option<(f64, f64)> {
        let n = |k| -> Option<f64> {
            let v: f64 = self.attr(i, k)?.trim().parse().ok()?;
            v.is_finite().then_some(v)
        };
        Some((n(a)?, n(b)?))
    }

    /// 要素とその中の、名前の要素。
    fn inside(&self, i: usize, name: &str) -> Option<usize> {
        (i..=self.ends[i]).find(|k| self.tags[*k].kind != SpanKind::Close && self.name(*k) == name)
    }
}

/// 図からグラフと図形を読む。
pub(super) fn read(
    input: &mut Input<'_>,
    part: &str,
    index: usize,
) -> io::Result<(Vec<Chart>, Vec<Object>)> {
    let mut charts = Vec::new();
    let mut shapes = Vec::new();
    let Some(b) = input.zip.read(part, MAX_PART)? else {
        return Ok((charts, shapes));
    };
    if b.len() > MAX_DRAWING {
        input.lost.add("大きすぎる図");
        return Ok((charts, shapes));
    }
    // 正しい XML であることを確かめてから、位置で切り出す
    let mut x = Xml::new(&b[..]);
    while !matches!(x.next()?, Event::Eof) {}
    let Ok(s) = std::str::from_utf8(&b) else {
        return Ok((charts, shapes));
    };
    let links = rels(input.zip, part)?;
    let doc = Doc::new(s);
    if doc.tags.is_empty() {
        return Ok((charts, shapes));
    }
    let sheet = &input.book.sheets[index];
    let is_anchor = |n: &str| matches!(n, "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor");
    // 図の置き場所（と、囲む要素。名前空間の宣言を探すのに使う）
    let mut anchors: Vec<(usize, Vec<usize>)> = Vec::new();
    for k in doc.kids(0) {
        if is_anchor(doc.name(k)) {
            anchors.push((k, vec![0, k]));
        } else if doc.name(k) == "AlternateContent" {
            for c in doc.kids(k) {
                let n = anchors.len();
                anchors.extend(
                    doc.kids(c)
                        .filter(|a| is_anchor(doc.name(*a)))
                        .map(|a| (a, vec![0, k, c, a])),
                );
                if anchors.len() > n {
                    break;
                }
            }
        }
    }
    for (z, (a, around)) in anchors.into_iter().enumerate() {
        let Some(found) = content(&doc, a) else {
            continue;
        };
        // 置き場所
        let kind = doc.name(a);
        let pos = doc.kid(a, "pos").and_then(|k| doc.pair(k, "x", "y"));
        let ext = doc.kid(a, "ext").and_then(|k| doc.pair(k, "cx", "cy"));
        let from = match (pos, doc.kid(a, "from")) {
            (Some((px, py)), _) => sheet.walk(Corner::default(), px, py),
            (None, Some(f)) => doc.corner(f, sheet),
            _ => Corner::default(),
        };
        let size = |w: f64, h: f64| sheet.walk(from, w, h);
        let mut to = match (doc.kid(a, "to"), ext) {
            (Some(t), _) => doc.corner(t, sheet),
            (None, Some((w, h))) => size(w, h),
            _ => size(480.0 * PX, 288.0 * PX),
        };
        if to.row < from.row || to.col < from.col {
            to = size(480.0 * PX, 288.0 * PX);
        }
        let place = match (kind, doc.attr(a, "editAs")) {
            ("absoluteAnchor", _) | (_, Some("absolute")) => Placement::Absolute,
            ("oneCellAnchor", _) | (_, Some("oneCell")) => Placement::OneCell,
            _ => Placement::TwoCell,
        };
        let name = doc
            .inside(found, "cNvPr")
            .and_then(|k| doc.attr(k, "name"))
            .map(|n| unescape(n).into_owned())
            .unwrap_or_default();
        let z = z as u32;
        if let Some(k) = sole_chart(&doc, found) {
            let Some(mut c) = chart_of(input, &doc, k, &links)? else {
                continue;
            };
            if charts.len() >= MAX_CHARTS {
                input.lost.add("多すぎるグラフ");
                continue;
            }
            c.name = name.into();
            (c.from, c.to, c.place, c.z) = (from, to, place, z);
            charts.push(c);
            continue;
        }
        if shapes.len() >= MAX_OBJECTS {
            input.lost.add("多すぎる図形");
            continue;
        }
        let Some(cut) = cut(input, &doc, found, &around, &links)? else {
            input.lost.add("ほかの部品を使う図形");
            continue;
        };
        let (mut xml, mut used) = (cut.xml, cut.links);
        // 図の部品の番号は、データの部品の中にも書かれている
        smart_art(
            &mut xml,
            &mut used,
            &links,
            input,
            sheet.object_box(&from, &to),
        )?;
        let client = doc.kid(a, "clientData").map_or(String::new(), |k| {
            let mut o = String::new();
            for (n, v) in doc.attrs(k) {
                if matches!(n, "fLocksWithSheet" | "fPrintsWithSheet") {
                    let on = matches!(v.trim(), "1" | "true");
                    let _ = write!(o, " {n}=\"{}\"", u8::from(on));
                }
            }
            o
        });
        shapes.push(Object {
            name: name.into(),
            from,
            to,
            place,
            z,
            view: Arc::new(view(&xml, &used, input.look)),
            xml: xml.into(),
            links: used,
            client,
            text_links: cut.texts,
            charts: cut.charts,
        });
    }
    Ok((charts, shapes))
}

/// 置き場所の中身。知らないものも、そのまま残す。
fn content(doc: &Doc<'_>, anchor: usize) -> Option<usize> {
    let skip = ["from", "to", "pos", "ext", "clientData"];
    doc.kids(anchor).find(|k| !skip.contains(&doc.name(*k)))
}

/// グラフの部品を読む。
fn chart_of(
    input: &mut Input<'_>,
    doc: &Doc<'_>,
    tag: usize,
    links: &[Rel],
) -> io::Result<Option<Chart>> {
    let id = doc
        .attrs(tag)
        .find(|(n, _)| n.split_once(':').is_some_and(|x| x.1 == "id"));
    let Some(link) = id.and_then(|(_, v)| links.iter().find(|r| *r.id == *unescape(v))) else {
        return Ok(None);
    };
    let ex = link.kind == "chartEx";
    if !(ex || link.kind == "chart") || link.external {
        input.lost.add("読めないグラフ");
        return Ok(None);
    }
    let Some(xml) = input.zip.read(&link.target, MAX_PART)? else {
        return Ok(None);
    };
    // 使う部品（書式の一覧・画像など。埋め込まれた元のデータは持たない）
    let mut parts = Vec::new();
    let mut ids = HashMap::new();
    for r in rels(input.zip, &link.target)? {
        if matches!(
            r.kind.as_str(),
            "package" | "oleObject" | "externalLinkPath"
        ) {
            continue;
        }
        if let Some(to) = input.media.target(input.zip, &r, 0)? {
            ids.insert(r.id, parts.len());
            parts.push(Link { kind: r.full, to });
        }
    }
    let rel = |id: &str| ids.get(id).copied();
    let text = std::str::from_utf8(&xml).ok();
    let read = if ex {
        super::chartex::chart(&xml, input.book, &input.look.theme)
            .map(|mut c| {
                c.raw = text.and_then(|s| super::chartex::keep(s, input.book, &rel));
                c
            })
            .ok_or_else(|| super::zip::invalid("グラフの形が違います"))
    } else {
        chart(&xml, input.book, &input.look.theme).map(|mut c| {
            c.raw = text.and_then(|s| raw(s, input.book, &rel));
            c
        })
    };
    let c = match read {
        Ok(c) => Chart { links: parts, ..c },
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            input.lost.add("読めないグラフ");
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    if c.kind == ChartKind::Other && c.raw.is_none() {
        input.lost.add("画像などを含む、表示できない種類のグラフ");
        return Ok(None);
    }
    Ok(Some(c))
}

/// 置き場所の中身が 1 つのグラフなら、その参照の要素。
fn sole_chart(doc: &Doc<'_>, at: usize) -> Option<usize> {
    let frame = match doc.name(at) {
        "graphicFrame" => at,
        "AlternateContent" => {
            let side = doc.kid(at, "Choice")?;
            doc.kids(side).find(|k| doc.name(*k) == "graphicFrame")?
        }
        _ => return None,
    };
    doc.inside(frame, "chart")
}

/// SmartArt の、描いた形の部品をつなぐ。
fn smart_art(
    xml: &mut String,
    used: &mut Vec<Link>,
    rels: &[Rel],
    input: &mut Input<'_>,
    size: crate::geom::EmuBox,
) -> io::Result<()> {
    let Some(k) = used.iter().position(|l| l.kind.ends_with("/diagramData")) else {
        return Ok(());
    };
    // 形の位置のもとになる、枠の大きさを残す
    let zero = "<a:ext cx=\"0\" cy=\"0\"/>";
    if let Some(i) = xml.find(zero) {
        let ext = format!("<a:ext cx=\"{:.0}\" cy=\"{:.0}\"/>", size.2, size.3);
        xml.replace_range(i..i + zero.len(), &ext);
    }
    let Target::Part(data) = &used[k].to else {
        return Ok(());
    };
    let text = String::from_utf8_lossy(&data.bytes).into_owned();
    let Some((a, b)) = drawing_id(&text) else {
        return Ok(());
    };
    let Some(r) = rels.iter().find(|r| *r.id == *unescape(&text[a..b])) else {
        return Ok(());
    };
    let Some(Target::Part(shown)) = input.media.target(input.zip, r, 0)? else {
        return Ok(());
    };
    // ほかの図と一緒にしても重ならない番号にする
    let id = part_id(&shown);
    let new = format!("{}{id}{}", &text[..a], &text[b..]);
    used[k].to = Target::Part(Arc::new(Blob {
        name: data.name.clone(),
        ext: data.ext.clone(),
        ctype: data.ctype.clone(),
        bytes: new.into_bytes(),
        links: data.links.clone(),
    }));
    used.push(Link {
        kind: r.full.clone(),
        to: Target::Part(shown),
    });
    Ok(())
}

/// データの部品の中の、描いた形の部品の番号の位置。
fn drawing_id(data: &str) -> Option<(usize, usize)> {
    let i = data.find("dataModelExt")?;
    let a = i + data[i..].find("relId=\"")? + 7;
    Some((a, a + data[a..].find('"')?))
}

/// 中身から決まる、部品の番号。
fn part_id(b: &Blob) -> String {
    let hash = b.bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, c| {
        (h ^ u64::from(*c)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("rIdD{hash:016x}")
}

#[derive(Default)]
struct Cut {
    xml: String,
    links: Vec<Link>,
    texts: Vec<Formula>,
    charts: Vec<Chart>,
}

/// 図形の XML を切り出す。残せない部品を使っていれば `None`。
fn cut(
    input: &mut Input<'_>,
    doc: &Doc<'_>,
    at: usize,
    around: &[usize],
    rels: &[Rel],
) -> io::Result<Option<Cut>> {
    let (start, end) = (doc.tags[at].start, doc.tags[doc.ends[at]].end);
    let body = &doc.s[start..end];
    if body.len() > MAX_RAW {
        return Ok(None);
    }
    // 囲む要素の名前空間の宣言（内側のものが優先）
    let mut ns: Vec<(&str, &str)> = Vec::new();
    for &k in around.iter().rev() {
        for (n, v) in doc.attrs(k) {
            if (n == "xmlns" || n.starts_with("xmlns:")) && ns.iter().all(|x| x.0 != n) {
                ns.push((n, v));
            }
        }
    }
    let own: Vec<&str> = doc.attrs(at).map(|a| a.0).collect();
    let mut rel: HashSet<&str> = HashSet::new();
    let inner = (at..=doc.ends[at])
        .filter(|k| doc.tags[*k].kind != SpanKind::Close)
        .flat_map(|k| doc.attrs(k));
    for (n, v) in ns.iter().copied().chain(inner) {
        if let Some(p) = n.strip_prefix("xmlns:")
            && v.ends_with("/relationships")
        {
            rel.insert(p);
        }
    }
    let mut out = String::with_capacity(body.len() + 200);
    let mut from = start;
    let mut links = Vec::new();
    let mut ids: HashMap<&str, usize> = HashMap::new();
    let mut texts = Vec::new();
    let mut charts = Vec::new();
    for k in at..=doc.ends[at] {
        let t = &doc.tags[k];
        if t.kind == SpanKind::Close {
            continue;
        }
        if k == at {
            // 要素の名前のすぐ後ろに、宣言を足す
            let name = doc.s[t.start + 1..t.end]
                .find(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>'))
                .unwrap_or(0);
            let p = t.start + 1 + name;
            out.push_str(&doc.s[from..p]);
            from = p;
            for (n, v) in &ns {
                let used = match n.strip_prefix("xmlns:") {
                    Some(p) => memchr::memmem::find_iter(body.as_bytes(), p)
                        .any(|i| body.as_bytes().get(i + p.len()) == Some(&b':')),
                    None => true,
                };
                if used && !own.contains(n) {
                    let _ = write!(out, " {n}=\"{}\"", v.replace('"', "&quot;"));
                }
            }
        }
        for (n, v) in doc.attrs(k) {
            // 値の位置（同じ文字列の中の一部なので、アドレスの差で分かる）
            let p = v.as_ptr() as usize - doc.s.as_ptr() as usize;
            let new = if n == "macro" && !v.is_empty() {
                String::new()
            } else if n == "textlink" && !v.trim().is_empty() {
                texts.push(Formula::parse_kept(&format!("={}", unescape(v).trim())));
                format!("{TEXT_LINK}{}", texts.len() - 1)
            } else if n.split_once(':').is_some_and(|x| rel.contains(x.0)) && !v.is_empty() {
                if t.name == "chart" {
                    let Some(c) = chart_of(input, doc, k, rels)? else {
                        return Ok(None);
                    };
                    charts.push(c);
                    out.push_str(&doc.s[from..p]);
                    let _ = write!(out, "{CHART}{}", charts.len() - 1);
                    from = p + v.len();
                    continue;
                }
                let i = match ids.get(v) {
                    Some(i) => *i,
                    None => {
                        let id = unescape(v);
                        let Some(r) = rels.iter().find(|r| *r.id == *id) else {
                            return Ok(None);
                        };
                        let Some(to) = input.media.target(input.zip, r, 0)? else {
                            return Ok(None);
                        };
                        let short = matches!(r.kind.as_str(), "image" | "hdphoto" | "hyperlink");
                        links.push(Link {
                            kind: if short { &r.kind } else { &r.full }.clone(),
                            to,
                        });
                        ids.insert(v, links.len() - 1);
                        links.len() - 1
                    }
                };
                format!("{REL}{i}")
            } else {
                continue;
            };
            out.push_str(&doc.s[from..p]);
            out.push_str(&new);
            from = p + v.len();
        }
    }
    out.push_str(&doc.s[from..end]);
    Ok(Some(Cut {
        xml: out,
        links,
        texts,
        charts,
    }))
}

// ---- 書く ------------------------------------------------------------------------------

/// 図の部品（XML と、使う部品）。
pub(super) struct Drawing<'a> {
    pub(super) xml: String,
    /// グラフ（関連は `rId1` から順）
    pub(super) charts: Vec<&'a Chart>,
    /// グラフの後に続く関連（番号・部品）
    pub(super) links: Vec<(String, &'a Link)>,
}

/// グラフの枠。
pub(crate) fn chart_frame(c: &Chart, id: u64, name: &str, rel: usize) -> String {
    let ex = c.kind.is_ex() || c.ex_other;
    let (uri, p) = if ex {
        (super::chartex::CX, "cx")
    } else {
        (super::draw::C, "c")
    };
    let frame = format!(
        "<xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"{id}\" name=\"{}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></xdr:xfrm><a:graphic><a:graphicData uri=\"{uri}\"><{p}:chart xmlns:{p}=\"{uri}\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" r:id=\"rId{rel}\"/></a:graphicData></a:graphic></xdr:graphicFrame>",
        esc(name)
    );
    if !ex {
        return frame;
    }
    let (q, ns) = match c.kind {
        ChartKind::Funnel => ("cx2", "2015/10/21"),
        ChartKind::Map | ChartKind::Other => ("cx4", "2016/5/10"),
        _ => ("cx1", "2015/9/8"),
    };
    format!(
        "<mc:AlternateContent xmlns:mc=\"{}\"><mc:Choice xmlns:{q}=\"http://schemas.microsoft.com/office/drawing/{ns}/chartex\" Requires=\"{q}\">{frame}</mc:Choice><mc:Fallback><xdr:sp macro=\"\" textlink=\"\"><xdr:nvSpPr><xdr:cNvPr id=\"0\" name=\"\"/><xdr:cNvSpPr><a:spLocks noTextEdit=\"1\"/></xdr:cNvSpPr></xdr:nvSpPr><xdr:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:solidFill><a:prstClr val=\"white\"/></a:solidFill></xdr:spPr><xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"ja-JP\" sz=\"1100\"/><a:t>この版の Excel では表示できないグラフです。</a:t></a:r></a:p></xdr:txBody></xdr:sp></mc:Fallback></mc:AlternateContent>",
        super::write::MC
    )
}

/// 角の位置（列・ずれ・行・ずれ）。
pub(super) fn corner_xml(s: &Sheet, p: &Corner) -> String {
    let (row, col) = (p.row.min(MAX_ROWS - 1), p.col.min(MAX_COLS - 1));
    let off = |part: f32, all: f64| (f64::from(part.max(0.0)) * all).round() as i64;
    format!(
        "<xdr:col>{col}</xdr:col><xdr:colOff>{}</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>{}</xdr:rowOff>",
        off(p.x, s.col_emu(col)),
        off(p.y, s.row_emu(row)),
    )
}

fn anchor(s: &Sheet, from: &Corner, to: &Corner, place: Placement, o: &mut String) {
    o.push_str(match place {
        Placement::TwoCell => "<xdr:twoCellAnchor>",
        Placement::OneCell => "<xdr:twoCellAnchor editAs=\"oneCell\">",
        Placement::Absolute => "<xdr:twoCellAnchor editAs=\"absolute\">",
    });
    for (n, p) in [("from", from), ("to", to)] {
        let _ = write!(o, "<xdr:{n}>{}</xdr:{n}>", corner_xml(s, p));
    }
}

/// 印（続けて番号）を置き換える。
pub(crate) fn fill(s: &str, mark: &str, get: &dyn Fn(usize) -> String) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let mark = format!("\"{mark}");
    while let Some(i) = rest.find(&mark) {
        let after = &rest[i + mark.len()..];
        let n = after
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after.len());
        out.push_str(&rest[..=i]);
        if let Ok(k) = after[..n].parse() {
            out.push_str(&esc(&get(k)));
        }
        rest = &after[n..];
    }
    out.push_str(rest);
    out
}

/// 図の XML。`text` は式をファイルの書き方にする。
pub(super) fn drawing<'a>(s: &'a Sheet, text: &dyn Fn(&Formula) -> String) -> Drawing<'a> {
    let mut o = String::from(super::write::HEAD);
    o.push_str("<xdr:wsDr xmlns:xdr=\"http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\">");
    // コネクタは図形を番号で指すので、図形の番号は変えない
    let mut ids: HashSet<u64> = HashSet::new();
    for x in s.shapes.iter() {
        let mut rest = &*x.xml;
        while let Some(i) = rest.find("cNvPr ") {
            rest = &rest[i + 6..];
            let end = rest.find('>').unwrap_or(rest.len());
            let id: Option<u64> = rest[..end]
                .find("id=")
                .and_then(|k| rest[k + 3..end].get(1..))
                .and_then(|v| v.split(['"', '\'']).next()?.parse().ok());
            ids.extend(id);
        }
    }
    let mut next = 2;
    let mut order: Vec<(u32, bool, usize)> = s
        .charts
        .iter()
        .enumerate()
        .map(|(i, c)| (c.z, true, i))
        .chain(s.shapes.iter().enumerate().map(|(i, c)| (c.z, false, i)))
        .collect();
    order.sort_by_key(|x| x.0);
    let mut links: Vec<(String, &Link)> = Vec::new();
    let mut charts: Vec<&Chart> = s.charts.iter().collect();
    let all = charts.len() + s.shapes.iter().map(|o| o.charts.len()).sum::<usize>();
    for (_, is_chart, i) in order {
        if s.extra.is_chart_sheet(s) {
            if is_chart && i == 0 {
                let c = &s.charts[0];
                o.push_str("<xdr:absoluteAnchor><xdr:pos x=\"0\" y=\"0\"/><xdr:ext cx=\"9302750\" cy=\"6073775\"/>");
                o.push_str(&chart_frame(c, 2, &c.name, 1));
                o.push_str("<xdr:clientData/></xdr:absoluteAnchor>");
            }
            continue;
        }
        if is_chart {
            let c = &s.charts[i];
            anchor(s, &c.from, &c.to, c.place, &mut o);
            while !ids.insert(next) {
                next += 1;
            }
            let name = if c.name.is_empty() {
                format!("グラフ {}", i + 1)
            } else {
                c.name.to_string()
            };
            o.push_str(&chart_frame(c, next, &name, i + 1));
            o.push_str("<xdr:clientData/></xdr:twoCellAnchor>");
            continue;
        }
        let c = &s.shapes[i];
        // コントロールの枠は、新しい版だけに見せる
        let control = super::write::control_id(&c.xml).is_some();
        if control {
            let _ = write!(
                o,
                "<mc:AlternateContent xmlns:mc=\"{}\"><mc:Choice xmlns:a14=\"http://schemas.microsoft.com/office/drawing/2010/main\" Requires=\"a14\">",
                super::write::MC
            );
        }
        anchor(s, &c.from, &c.to, c.place, &mut o);
        let mut own = Vec::new();
        for l in &c.links {
            let id = match &l.to {
                Target::Part(b) if l.kind.ends_with("/diagramDrawing") => part_id(b),
                _ => format!("rId{}", all + links.len() + 1),
            };
            own.push(id.clone());
            // 図を複製すると、同じ部品を 2 つの図が使う
            if links.iter().all(|x| x.0 != id) {
                links.push((id, l));
            }
        }
        let xml = fill(&c.xml, REL, &|k| own.get(k).cloned().unwrap_or_default());
        let first = charts.len();
        charts.extend(&c.charts);
        let xml = fill(&xml, CHART, &|k| format!("rId{}", first + k + 1));
        o.push_str(&fill(&xml, TEXT_LINK, &|k| {
            c.text_links.get(k).map_or(String::new(), text)
        }));
        let _ = write!(o, "<xdr:clientData{}/></xdr:twoCellAnchor>", c.client);
        if control {
            o.push_str("</mc:Choice><mc:Fallback/></mc:AlternateContent>");
        }
    }
    o.push_str("</xdr:wsDr>");
    Drawing {
        xml: o,
        charts,
        links,
    }
}

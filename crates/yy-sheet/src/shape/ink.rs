//! 手書きの線（InkML の部品）の読み書き。
//!
//! 線は `ink` の部品にあり、Excel はそれを描く。画面とほかのアプリには、`mc:Fallback` に入れた自由な形
//! （Excel が書いたものは画像）で見せる。

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use super::edit::El;
use super::{Blob, Link, Look, Object, Sort, Target, view};
use crate::geom::{PT, Placement};
use crate::xlsx::xml::{attrs_of, esc};

/// 1 つの図の中の線・点の数の上限。
const MAX_STROKES: usize = 5000;
const MAX_POINTS: usize = 200_000;
/// InkML の 1 目盛り（1/1000 cm）の EMU。
const UNIT: f64 = 360.0;

/// 1 本の線。
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub color: u32,
    /// 太さ（ポイント）
    pub width: f64,
    /// 蛍光ペン（下が透ける）
    pub marker: bool,
    /// 図の左上からの位置（EMU）
    pub points: Vec<(f64, f64)>,
}

/// 左・上・幅・高さ（線の太さも含む）。
pub type Bounds = (f64, f64, f64, f64);

/// 線の範囲。
pub fn bounds(list: &[Stroke]) -> Option<Bounds> {
    let mut b: Option<(f64, f64, f64, f64)> = None;
    for s in list {
        let r = s.width * PT / 2.0;
        for (x, y) in &s.points {
            let (l, t, rr, bb) = b.unwrap_or((f64::MAX, f64::MAX, f64::MIN, f64::MIN));
            b = Some((l.min(x - r), t.min(y - r), rr.max(x + r), bb.max(y + r)));
        }
    }
    b.map(|(l, t, r, b)| (l, t, (r - l).max(1.0), (b - t).max(1.0)))
}

fn moved(list: &mut [Stroke], f: impl Fn((f64, f64)) -> (f64, f64)) {
    for p in list.iter_mut().flat_map(|s| &mut s.points) {
        *p = f(*p);
    }
}

/// 値の読み方（`!` はそのまま、`'` は前との差、`"` は差の差）。
#[derive(Clone, Copy, Default)]
enum Mode {
    #[default]
    Plain,
    First,
    Second,
}

/// `trace` の点を読む。`at` は X・Y の値の順番、`n` は 1 つの点の値の数。
fn trace(text: &str, n: usize, at: (usize, usize), left: &mut usize) -> Vec<(f64, f64)> {
    let mut state = vec![(Mode::Plain, 0.0f64, 0.0f64); n];
    let mut out = Vec::new();
    for point in text.split(',') {
        if *left == 0 {
            break;
        }
        let b = point.as_bytes();
        let (mut i, mut k) = (0, 0);
        while i < b.len() && k < n {
            let s = &mut state[k];
            match b[i] {
                b'!' => s.0 = Mode::Plain,
                b'\'' => s.0 = Mode::First,
                b'"' => s.0 = Mode::Second,
                b'*' => {
                    // 前の値と同じ
                    k += 1;
                }
                b'T' | b'F' | b'?' => k += 1,
                b'-' | b'+' | b'.' | b'0'..=b'9' => {
                    let from = i;
                    i += 1;
                    while i < b.len() && matches!(b[i], b'.' | b'0'..=b'9' | b'e' | b'E') {
                        i += 1;
                    }
                    let Ok(v) = point[from..i].parse::<f64>() else {
                        continue;
                    };
                    let v = v.clamp(-1e10, 1e10);
                    match s.0 {
                        Mode::Plain => (s.1, s.2) = (v, 0.0),
                        Mode::First => (s.1, s.2) = (s.1 + v, v),
                        Mode::Second => {
                            s.2 += v;
                            s.1 += s.2;
                        }
                    }
                    k += 1;
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
        if k > at.0.max(at.1) {
            out.push((state[at.0].1, state[at.1].1));
            *left -= 1;
        }
    }
    out
}

#[derive(Clone, Copy)]
struct Brush {
    color: u32,
    /// EMU
    width: f64,
    marker: bool,
}

/// 長さの単位の EMU。
fn unit(u: &str) -> f64 {
    match u {
        "mm" => 36_000.0,
        "in" => 914_400.0,
        "pt" => PT,
        "himetric" => 360.0,
        _ => 360_000.0,
    }
}

fn part(o: &Object) -> Option<El> {
    let b = o.links.iter().find_map(|l| match &l.to {
        Target::Part(b) if b.ctype.contains("inkml") => Some(b),
        _ => None,
    })?;
    El::parse(std::str::from_utf8(&b.bytes).ok()?)
}

fn attr(e: &El, name: &str) -> String {
    e.attr(name).unwrap_or_default().into_owned()
}

/// 図の中の最初の、`name` の要素。
fn find<'a>(e: &'a El, name: &str) -> Option<&'a El> {
    if e.name() == name {
        return Some(e);
    }
    e.els().find_map(|k| find(k, name))
}

/// 線と、図の大きさ（EMU）。手書きの図でなければ `None`。
pub fn strokes(o: &Object) -> Option<(Vec<Stroke>, (f64, f64))> {
    if o.sort() != Sort::Ink {
        return None;
    }
    let mut ink = part(o)?;
    let mut names: Vec<String> = Vec::new();
    let mut per_cm = [1000.0; 2];
    let mut brushes: HashMap<String, Brush> = HashMap::new();
    let mut lines: Vec<(String, String)> = Vec::new();
    ink.each(&mut |e| match e.name() {
        "traceFormat" if names.is_empty() => {
            let list = e.els().filter(|c| c.name() == "channel");
            names = list.map(|c| attr(c, "name")).collect();
        }
        "channelProperty" if attr(e, "name") == "resolution" => {
            let v = attr(e, "value").parse::<f64>().ok().filter(|v| *v > 0.0);
            let k = match &*attr(e, "channel") {
                "X" => 0,
                "Y" => 1,
                _ => return,
            };
            if let Some(v) = v {
                let unit = unit(attr(e, "units").trim_start_matches("1/"));
                per_cm[k] = v * 360_000.0 / unit;
            }
        }
        "brush" => {
            let mut b = Brush {
                color: 0,
                width: 0.05 * 360_000.0,
                marker: false,
            };
            for p in e.els().filter(|p| p.name() == "brushProperty") {
                let v = attr(p, "value");
                match &*attr(p, "name") {
                    "color" => {
                        b.color = u32::from_str_radix(v.trim_start_matches('#'), 16).unwrap_or(0)
                            & 0xFF_FFFF;
                    }
                    "width" => {
                        let w = v.parse::<f64>().unwrap_or(0.05) * unit(&attr(p, "units"));
                        b.width = w.clamp(100.0, 5e6);
                    }
                    "rasterOp" => b.marker |= v == "maskPen",
                    _ => {}
                }
            }
            brushes.insert(attr(e, "xml:id"), b);
        }
        "trace" if lines.len() < MAX_STROKES => {
            let b = attr(e, "brushRef").trim_start_matches('#').to_owned();
            lines.push((b, e.text()));
        }
        _ => {}
    });
    if names.is_empty() {
        names = vec!["X".into(), "Y".into()];
    }
    let at = |n: &str| names.iter().position(|x| x == n);
    let at = (at("X")?, at("Y")?);
    let mut left = MAX_POINTS;
    let mut out: Vec<Stroke> = Vec::new();
    for (b, text) in lines {
        let b = brushes.get(&b).copied().unwrap_or(Brush {
            color: 0,
            width: 18_000.0,
            marker: false,
        });
        let mut points = trace(&text, names.len().min(64), at, &mut left);
        for p in &mut points {
            *p = (p.0 * 360_000.0 / per_cm[0], p.1 * 360_000.0 / per_cm[1]);
        }
        if !points.is_empty() {
            out.push(Stroke {
                color: b.color,
                width: b.width / PT,
                marker: b.marker,
                points,
            });
        }
    }
    let own = bounds(&out)?;
    let ext = El::parse(&o.xml)
        .and_then(|r| find(find(&r, "contentPart")?, "ext").cloned())
        .and_then(|e| Some((attr(&e, "cx").parse().ok()?, attr(&e, "cy").parse().ok()?)))
        .filter(|s: &(f64, f64)| s.0 > 0.0 && s.1 > 0.0);
    let size = ext.unwrap_or((own.2, own.3));
    fit(&mut out, size);
    Some((out, size))
}

/// 太さも含めて、枠いっぱいに伸ばす。
fn fit(list: &mut [Stroke], size: (f64, f64)) {
    // 太さは変えないので、点の範囲だけを伸ばす
    let r = list.iter().map(|s| s.width).fold(0.0, f64::max) * PT / 2.0;
    let points = list.iter().flat_map(|s| &s.points);
    let far = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    let (x0, y0, x1, y1) = points.fold(far, |b, p| {
        (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1))
    });
    let scale = |a: f64, b: f64, all: f64| {
        let room = (all - 2.0 * r).max(0.0);
        if b - a > 0.0 { room / (b - a) } else { 1.0 }
    };
    let (kx, ky) = (scale(x0, x1, size.0), scale(y0, y1, size.1));
    let edge = |a: f64, b: f64, k: f64, all: f64| (all - (b - a) * k) / 2.0;
    let (ox, oy) = (edge(x0, x1, kx, size.0), edge(y0, y1, ky, size.1));
    moved(list, |p| ((p.0 - x0) * kx + ox, (p.1 - y0) * ky + oy));
}

fn inkml(list: &[Stroke]) -> String {
    let mut o = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<inkml:ink xmlns:inkml=\"http://www.w3.org/2003/InkML\"><inkml:definitions><inkml:context xml:id=\"ctx0\"><inkml:inkSource xml:id=\"inkSrc0\"><inkml:traceFormat><inkml:channel name=\"X\" type=\"integer\" min=\"-2.14748E9\" max=\"2.14748E9\" units=\"cm\"/><inkml:channel name=\"Y\" type=\"integer\" min=\"-2.14748E9\" max=\"2.14748E9\" units=\"cm\"/><inkml:channel name=\"F\" type=\"integer\" max=\"32767\" units=\"dev\"/></inkml:traceFormat><inkml:channelProperties><inkml:channelProperty channel=\"X\" name=\"resolution\" value=\"1000\" units=\"1/cm\"/><inkml:channelProperty channel=\"Y\" name=\"resolution\" value=\"1000\" units=\"1/cm\"/><inkml:channelProperty channel=\"F\" name=\"resolution\" value=\"0\" units=\"1/dev\"/></inkml:channelProperties></inkml:inkSource></inkml:context>",
    );
    let mut brushes: Vec<(u32, u64, bool)> = Vec::new();
    let key = |s: &Stroke| (s.color, (s.width * 1000.0) as u64, s.marker);
    for s in list {
        if brushes.contains(&key(s)) {
            continue;
        }
        let n = brushes.len();
        brushes.push(key(s));
        let cm = s.width * PT / 360_000.0;
        let _ = write!(
            o,
            "<inkml:brush xml:id=\"br{n}\"><inkml:brushProperty name=\"width\" value=\"{cm:.5}\" units=\"cm\"/><inkml:brushProperty name=\"height\" value=\"{cm:.5}\" units=\"cm\"/><inkml:brushProperty name=\"color\" value=\"#{:06X}\"/>{}<inkml:brushProperty name=\"ignorePressure\" value=\"1\"/></inkml:brush>",
            s.color,
            if s.marker {
                "<inkml:brushProperty name=\"tip\" value=\"rectangle\"/><inkml:brushProperty name=\"rasterOp\" value=\"maskPen\"/>"
            } else {
                ""
            }
        );
    }
    o.push_str("</inkml:definitions>");
    for s in list {
        let n = brushes.iter().position(|b| *b == key(s)).unwrap_or(0);
        let _ = write!(o, "<inkml:trace contextRef=\"#ctx0\" brushRef=\"#br{n}\">");
        for (i, p) in s.points.iter().enumerate() {
            let sep = if i > 0 { "," } else { "" };
            let _ = write!(o, "{sep}{:.0} {:.0} 24575", p.0 / UNIT, p.1 / UNIT);
        }
        o.push_str("</inkml:trace>");
    }
    o.push_str("</inkml:ink>");
    o
}

/// 図の XML（`size` は枠）と、つながる部品。
fn write(list: &[Stroke], (w, h): (f64, f64), id: &str, name: &str) -> (String, Vec<Link>) {
    let xfrm = format!("<a:off x=\"0\" y=\"0\"/><a:ext cx=\"{w:.0}\" cy=\"{h:.0}\"/>");
    let mut o = format!(
        "<mc:AlternateContent xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" xmlns:xdr=\"http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><mc:Choice xmlns:xdr14=\"http://schemas.microsoft.com/office/excel/2010/spreadsheetDrawing\" Requires=\"xdr14\"><xdr:contentPart xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" r:id=\"{}0\"><xdr14:nvContentPartPr><xdr14:cNvPr id=\"{id}\" name=\"{}\"/><xdr14:cNvContentPartPr/></xdr14:nvContentPartPr><xdr14:nvPr macro=\"\"/><xdr14:xfrm>{xfrm}</xdr14:xfrm></xdr:contentPart></mc:Choice><mc:Fallback><xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id=\"{id}\" name=\"{}\"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr><xdr:grpSpPr><a:xfrm>{xfrm}<a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"{w:.0}\" cy=\"{h:.0}\"/></a:xfrm></xdr:grpSpPr>",
        super::REL,
        esc(name),
        esc(name)
    );
    for s in list {
        let _ = write!(
            o,
            "<xdr:sp macro=\"\" textlink=\"\"><xdr:nvSpPr><xdr:cNvPr id=\"0\" name=\"\"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:xfrm>{xfrm}</a:xfrm><a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l=\"0\" t=\"0\" r=\"r\" b=\"b\"/><a:pathLst><a:path w=\"{w:.0}\" h=\"{h:.0}\" fill=\"none\">"
        );
        let mut points = s.points.clone();
        if let [p] = points[..] {
            // 点は、太さと同じ長さの線で見せる
            let r = s.width * PT / 2.0;
            points = vec![(p.0 - r, p.1), (p.0 + r, p.1)];
        }
        for (i, p) in points.iter().enumerate() {
            let tag = if i == 0 { "moveTo" } else { "lnTo" };
            let _ = write!(
                o,
                "<a:{tag}><a:pt x=\"{:.0}\" y=\"{:.0}\"/></a:{tag}>",
                p.0, p.1
            );
        }
        let _ = write!(
            o,
            "</a:path></a:pathLst></a:custGeom><a:noFill/><a:ln w=\"{:.0}\" cap=\"rnd\"><a:solidFill><a:srgbClr val=\"{:06X}\">{}</a:srgbClr></a:solidFill><a:round/></a:ln></xdr:spPr></xdr:sp>",
            s.width * PT,
            s.color,
            if s.marker {
                "<a:alpha val=\"50000\"/>"
            } else {
                ""
            }
        );
    }
    o.push_str("</xdr:grpSp></mc:Fallback></mc:AlternateContent>");
    let blob = Blob {
        name: "ink/ink".into(),
        ext: "xml".into(),
        ctype: "application/inkml+xml".into(),
        bytes: inkml(list).into_bytes(),
        links: Vec::new(),
    };
    let link = Link {
        kind: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml"
            .into(),
        to: Target::Part(Arc::new(blob)),
    };
    (o, vec![link])
}

/// 新しい手書きの図。線の位置の範囲（EMU）も返す。番号と名前は [`super::renumber`] で付ける。
pub fn create(mut list: Vec<Stroke>, look: &Look) -> Option<(Object, Bounds)> {
    list.truncate(MAX_STROKES);
    let b = bounds(&list)?;
    moved(&mut list, |p| (p.0 - b.0, p.1 - b.1));
    let name = "インク";
    let (xml, links) = write(&list, (b.2, b.3), "2", name);
    let o = Object {
        name: name.into(),
        from: Default::default(),
        to: Default::default(),
        place: Placement::TwoCell,
        z: 0,
        view: Arc::new(view(&xml, &links, look)),
        xml: xml.into(),
        links,
        client: String::new(),
        text_links: Vec::new(),
        charts: Vec::new(),
    };
    Some((o, b))
}

/// 線を替える。新しい枠（今の枠の左上から）を返す。線がなければ `None`（図を消す）。
pub fn set(o: &mut Object, mut list: Vec<Stroke>, look: &Look) -> Option<Bounds> {
    let b = bounds(&list)?;
    moved(&mut list, |p| (p.0 - b.0, p.1 - b.1));
    store(o, &list, (b.2, b.3), look);
    Some(b)
}

fn store(o: &mut Object, list: &[Stroke], size: (f64, f64), look: &Look) {
    let root = El::parse(&o.xml);
    let props = root.as_ref().and_then(|r| find(r, "cNvPr"));
    let get = |n: &str| {
        props
            .and_then(|p| attrs_of(&p.head).find(|a| a.0 == n))
            .map(|a| crate::xlsx::xml::unescape(a.1).into_owned())
    };
    let id = get("id").unwrap_or_else(|| "2".into());
    let name = get("name").unwrap_or_else(|| "インク".into());
    let (xml, links) = write(list, size, &esc(&id), &name);
    o.view = Arc::new(view(&xml, &links, look));
    (o.xml, o.links) = (xml.into(), links);
}

/// すべての線の色・太さ（ポイント）を変える。枠の大きさは変えない。
pub(super) fn restyle(o: &mut Object, color: Option<u32>, width: Option<f32>, look: &Look) -> bool {
    let Some((mut list, size)) = strokes(o) else {
        return false;
    };
    for s in &mut list {
        s.color = color.unwrap_or(s.color);
        s.width = width.map_or(s.width, f64::from);
    }
    fit(&mut list, size);
    store(o, &list, size, look);
    true
}

/// 点から線分までの距離。
fn distance(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l = dx * dx + dy * dy;
    let t = if l > 0.0 {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

/// 2 つの線分が交わるか。
fn cross(a: (f64, f64), b: (f64, f64), c: (f64, f64), d: (f64, f64)) -> bool {
    let side = |p: (f64, f64), q: (f64, f64), r: (f64, f64)| {
        (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0)
    };
    side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0
}

impl Stroke {
    /// 消しゴムの通った跡（`near` は消しゴムの半径）に触れるか。どちらも EMU。
    pub fn touched(&self, track: &[(f64, f64)], near: f64) -> bool {
        let near = near + self.width * PT / 2.0;
        let pairs = |l: &[(f64, f64)]| -> Vec<((f64, f64), (f64, f64))> {
            match l {
                [p] => vec![(*p, *p)],
                _ => l.windows(2).map(|w| (w[0], w[1])).collect(),
            }
        };
        let own = pairs(&self.points);
        pairs(track).iter().any(|(a, b)| {
            own.iter().any(|(c, d)| {
                cross(*a, *b, *c, *d)
                    || distance(*a, *c, *d) <= near
                    || distance(*b, *c, *d) <= near
                    || distance(*c, *a, *b) <= near
                    || distance(*d, *a, *b) <= near
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(color: u32, width: f64, points: &[(f64, f64)]) -> Stroke {
        Stroke {
            color,
            width,
            marker: false,
            points: points.to_vec(),
        }
    }

    #[test]
    fn reads_every_way_to_write_points() {
        let read = |t: &str, n, at| trace(t, n, at, &mut 100);
        assert_eq!(
            read("10 20 5,'1'2'0,3-1 0,\"1\"1 0,!7!8 1", 3, (0, 1)),
            [
                (10.0, 20.0),
                (11.0, 22.0),
                (14.0, 21.0),
                (18.0, 21.0),
                (7.0, 8.0)
            ]
        );
        assert_eq!(read("1 2, * 3,4", 2, (1, 0)), [(2.0, 1.0), (3.0, 1.0)]);
        assert_eq!(read("あ,,'\"!,--", 2, (0, 1)), []);
        assert_eq!(trace("1 1,2 2,3 3", 2, (0, 1), &mut 2).len(), 2);
    }

    #[test]
    fn draws_erases_and_recolors() {
        let look = Look::default();
        let list = vec![
            line(
                0xFF_0000,
                2.0,
                &[(100_000.0, 200_000.0), (900_000.0, 700_000.0)],
            ),
            Stroke {
                marker: true,
                ..line(0xFF_FF00, 10.0, &[(1_500_000.0, 300_000.0)])
            },
        ];
        let (mut o, b) = create(list.clone(), &look).unwrap();
        assert_eq!(o.sort(), Sort::Ink);
        assert_eq!((b.0, b.1), (100_000.0 - PT, 200_000.0 - PT));
        let (now, size) = strokes(&o).unwrap();
        assert!((size.0 - b.2).abs() < 1.0 && (size.1 - b.3).abs() < 1.0);
        for (a, c) in now.iter().zip(&list) {
            assert_eq!((a.color, a.marker), (c.color, c.marker));
            assert!((a.width - c.width).abs() < 0.01);
            for (p, q) in a.points.iter().zip(&c.points) {
                assert!((p.0 + b.0 - q.0).abs() < 60_000.0, "{p:?} {q:?}");
                assert!((p.1 + b.1 - q.1).abs() < 60_000.0, "{p:?} {q:?}");
            }
        }
        // 画面では線になる
        assert_eq!(o.view.parts.len(), 2);
        assert_eq!(o.view.parts[0].line.unwrap().color, 0xFF_0000);
        assert!(super::super::edit(
            &mut o,
            &look,
            &super::super::Edit::Line(Some(0x00_00FF))
        ));
        assert!(super::super::edit(
            &mut o,
            &look,
            &super::super::Edit::Width(4.0)
        ));
        let (now, _) = strokes(&o).unwrap();
        assert!(
            now.iter()
                .all(|s| s.color == 0xFF && (s.width - 4.0).abs() < 0.01)
        );
        // 2 本目だけに触れる
        let at = now[1].points[0];
        let track = [(at.0, at.1 - 300_000.0), (at.0, at.1 + 300_000.0)];
        assert!(!now[0].touched(&track, 10_000.0) && now[1].touched(&track, 10_000.0));
        let left = vec![now[0].clone()];
        let b = set(&mut o, left, &look).unwrap();
        assert!(b.2 < size.0);
        assert_eq!(strokes(&o).unwrap().0.len(), 1);
        assert!(set(&mut o, Vec::new(), &look).is_none());
    }

    #[test]
    fn survives_broken_ink() {
        let look = Look::default();
        let (o, _) = create(vec![line(0, 1.0, &[(0.0, 0.0)])], &look).unwrap();
        for t in [
            "",
            "<ink/>",
            "<ink><trace>1 2",
            "<ink><traceFormat><channel name=\"Y\"/></traceFormat><trace>1</trace></ink>",
            "<ink><brush xml:id=\"a\"><brushProperty name=\"width\" value=\"NaN\"/></brush><trace brushRef=\"#a\">1e999 -1e999, 5</trace></ink>",
        ] {
            let mut o = o.clone();
            let Target::Part(b) = &mut o.links[0].to else {
                panic!()
            };
            *b = Arc::new(Blob {
                name: b.name.clone(),
                ext: b.ext.clone(),
                ctype: b.ctype.clone(),
                links: Vec::new(),
                bytes: t.into(),
            });
            if strokes(&o).is_some() {
                restyle(&mut o, Some(1), Some(2.0), &look);
            }
        }
    }
}

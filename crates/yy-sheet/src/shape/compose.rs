//! 画像の図形・グループ化と解除・コネクタをつなぐ場所。

use std::collections::HashMap;
use std::sync::Arc;

use super::edit::{El, Kid, top_id};
use super::sites::sites;
use super::{
    CHART, Geometry, Link, Look, Media, Object, REL, Sort, TEXT_LINK, Target, sideways, view,
};
use crate::chart::{Chart, Corner};
use crate::geom::Placement;
use crate::xlsx::xml::{attrs_of, esc};

const NS: &str = "xmlns:xdr=\"http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// 1 枚の画像の大きさの上限。
pub const MAX_IMAGE: u64 = 64 << 20;

/// 図の位置（中心・回す前の大きさ・時計回りの度・左右と上下の反転）。長さの単位は EMU。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub c: (f64, f64),
    pub w: f64,
    pub h: f64,
    pub angle: f64,
    pub flip: (bool, bool),
}

impl Spot {
    /// 回した角がすべて入る範囲（左・上・右・下）。
    fn bounds(&self) -> [f64; 4] {
        let (s, c) = self.angle.to_radians().sin_cos();
        let (w, h) = (
            (self.w * c).abs() + (self.h * s).abs(),
            (self.w * s).abs() + (self.h * c).abs(),
        );
        let (x, y) = self.c;
        [x - w / 2.0, y - h / 2.0, x + w / 2.0, y + h / 2.0]
    }
}

/// グループに入れるもの・グループから出したもの。
#[derive(Clone, Debug)]
pub enum Member {
    Shape(Box<Object>),
    Chart(Box<Chart>),
}

/// ファイルの中身から、画像の拡張子（読めない形式なら `None`）。
pub fn image_type(b: &[u8]) -> Option<&'static str> {
    Some(match b {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xFF, 0xD8, 0xFF, ..] => "jpeg",
        [b'G', b'I', b'F', b'8', ..] => "gif",
        [b'B', b'M', ..] if b.len() > 26 => "bmp",
        [b'I', b'I', 0x2A, 0, ..] | [b'M', b'M', 0, 0x2A, ..] => "tiff",
        [0xD7, 0xCD, 0xC6, 0x9A, ..] => "wmf",
        [1, 0, 0, 0, ..] if b.get(40..44) == Some(b" EMF") => "emf",
        _ => return None,
    })
}

/// 画像の図形（`size` は EMU の幅・高さ）。
pub fn picture(ext: &str, bytes: Vec<u8>, size: (f64, f64), look: &Look) -> Object {
    let xml = format!(
        "<xdr:pic {NS}><xdr:nvPicPr><xdr:cNvPr id=\"2\" name=\"図\"/><xdr:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></xdr:cNvPicPr></xdr:nvPicPr><xdr:blipFill><a:blip xmlns:r=\"{R}\" r:embed=\"{REL}0\"/><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{:.0}\" cy=\"{:.0}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic>",
        size.0.max(1.0),
        size.1.max(1.0),
    );
    let links = vec![Link {
        kind: "image".into(),
        to: Target::Media(Arc::new(Media {
            ext: ext.into(),
            bytes,
        })),
    }];
    Object {
        place: Placement::OneCell,
        ..object("図", xml, links, look)
    }
}

pub(crate) fn object(name: &str, xml: String, links: Vec<Link>, look: &Look) -> Object {
    Object {
        name: name.into(),
        from: Corner::default(),
        to: Corner::default(),
        place: Placement::TwoCell,
        z: 0,
        view: Arc::new(view(&xml, &links, look)),
        xml: xml.into(),
        links,
        client: String::new(),
        text_links: Vec::new(),
        charts: Vec::new(),
    }
}

/// 位置の要素（回転・反転・左上・大きさ）を持つ所。
fn xfrm(e: &mut El) -> Option<&mut El> {
    match e.name() {
        "grpSp" => e.kid_mut("grpSpPr")?.kid_mut("xfrm"),
        "graphicFrame" => e.kid_mut("xfrm"),
        _ => e.kid_mut("spPr")?.kid_mut("xfrm"),
    }
}

fn number(e: &El, name: &str) -> Option<f64> {
    e.attr(name)?
        .trim()
        .parse()
        .ok()
        .filter(|v: &f64| v.is_finite())
}

/// 左・上・幅・高さ。
fn rect(x: &El, off: &str, ext: &str) -> Option<[f64; 4]> {
    let (o, e) = (x.kid(off)?, x.kid(ext)?);
    Some([
        number(o, "x")?,
        number(o, "y")?,
        number(e, "cx")?,
        number(e, "cy")?,
    ])
}

fn put_rect(x: &mut El, a: &str, (off, ext): (&str, &str), r: [f64; 4], before: &[&str]) {
    x.drop_kids(&[off, ext]);
    x.insert(
        El::new(format!("{a}{off} x=\"{:.0}\" y=\"{:.0}\"", r[0], r[1])),
        before,
    );
    x.insert(
        El::new(format!(
            "{a}{ext} cx=\"{:.0}\" cy=\"{:.0}\"",
            r[2].max(0.0),
            r[3].max(0.0)
        )),
        &[off],
    );
}

/// 図形の部品（DrawingML）の接頭辞。
fn prefix(root: &El) -> String {
    attrs_of(&root.head)
        .find(|(_, v)| v.ends_with("drawingml/2006/main") || v.ends_with("drawingml/main"))
        .and_then(|(k, _)| k.strip_prefix("xmlns:").map(|p| format!("{p}:")))
        .unwrap_or_else(|| "a:".into())
}

/// 位置を書く（反転と回転も）。
fn place(e: &mut El, a: &str, at: &Spot, off: (f64, f64)) {
    if e.name() == "AlternateContent" {
        for side in e.els_mut() {
            side.els_mut().for_each(|k| place(k, a, at, off));
        }
        return;
    }
    if xfrm(e).is_none() {
        let p = if e.name() == "grpSp" {
            "grpSpPr"
        } else {
            "spPr"
        };
        if let Some(p) = e.kid_mut(p) {
            p.insert(El::new(format!("{a}xfrm")), &[]);
        }
    }
    let group = e.name() == "grpSp";
    let Some(x) = xfrm(e) else { return };
    // 中の座標が書かれていなければ、今までの枠と同じ
    if group
        && rect(x, "chOff", "chExt").is_none()
        && let Some(r) = rect(x, "off", "ext")
    {
        put_rect(x, a, ("chOff", "chExt"), r, &["off", "ext"]);
    }
    let r = [
        at.c.0 - at.w / 2.0 - off.0,
        at.c.1 - at.h / 2.0 - off.1,
        at.w,
        at.h,
    ];
    put_rect(x, a, ("off", "ext"), r, &[]);
    let rot = (at.angle.rem_euclid(360.0) * 60_000.0).round() as i64 % 21_600_000;
    let rot = (rot != 0).then(|| rot.to_string());
    x.set("rot", rot.as_deref());
    x.set("flipH", at.flip.0.then_some("1"));
    x.set("flipV", at.flip.1.then_some("1"));
}

/// 印（続けて番号）の付いた属性の番号を変える。
fn remark(e: &mut El, mark: &str, get: &mut dyn FnMut(usize) -> usize) {
    e.each(&mut |k| {
        let list: Vec<(String, usize)> = attrs_of(&k.head)
            .filter_map(|(n, v)| Some((n.to_owned(), v.strip_prefix(mark)?.parse().ok()?)))
            .collect();
        for (n, i) in list {
            k.set(&n, Some(&format!("{mark}{}", get(i))));
        }
    });
}

/// グループに入れられるか（SmartArt・スライサー・部品・手書きは入れられない）。
pub fn can_group(o: &Object) -> bool {
    o.sort() == Sort::Shape
}

/// 図を 1 つのグループにする（奥から手前の順に渡す）。できあがったグループと、その位置を返す。
pub fn group(list: &[(Member, Spot)], there: &[Object], look: &Look) -> Option<(Object, Spot)> {
    if list.len() < 2 {
        return None;
    }
    let far = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    let b = list.iter().map(|x| x.1.bounds()).fold(far, |m, b| {
        [
            m[0].min(b[0]),
            m[1].min(b[1]),
            m[2].max(b[2]),
            m[3].max(b[3]),
        ]
    });
    let mut next = top_id(there) + 1;
    let id = next;
    let name = format!("グループ化 {}", id - 1);
    let box4 = [0.0, 0.0, (b[2] - b[0]).max(1.0), (b[3] - b[1]).max(1.0)];
    let mut x = El::new("a:xfrm");
    put_rect(&mut x, "a:", ("off", "ext"), box4, &[]);
    put_rect(&mut x, "a:", ("chOff", "chExt"), box4, &["off", "ext"]);
    let mut root = El::of(
        format!("xdr:grpSp {NS}"),
        vec![
            El::of(
                "xdr:nvGrpSpPr",
                vec![
                    El::new(format!("xdr:cNvPr id=\"{id}\" name=\"{}\"", esc(&name))),
                    El::new("xdr:cNvGrpSpPr"),
                ],
            ),
            El::of("xdr:grpSpPr", vec![x]),
        ],
    );
    let mut links: Vec<Link> = Vec::new();
    let (mut texts, mut charts) = (Vec::new(), Vec::new());
    for (m, at) in list {
        let mut e = match m {
            Member::Shape(o) => {
                if !can_group(o) {
                    return None;
                }
                let mut e = El::parse(&o.xml)?;
                let (l, t, c) = (links.len(), texts.len(), charts.len());
                remark(&mut e, REL, &mut |i| i + l);
                remark(&mut e, TEXT_LINK, &mut |i| i + t);
                remark(&mut e, CHART, &mut |i| i + c);
                links.extend(o.links.iter().cloned());
                texts.extend(o.text_links.iter().cloned());
                charts.extend(o.charts.iter().cloned());
                e
            }
            Member::Chart(c) => {
                next += 1;
                let xml = crate::xlsx::chart_frame(c, next, &c.name, 1)
                    .replace("\"rId1\"", &format!("\"{CHART}{}\"", charts.len()));
                charts.push((**c).clone());
                El::parse(&xml)?
            }
        };
        let a = prefix(&e);
        place(&mut e, &a, at, (b[0], b[1]));
        root.kids.push(Kid::El(e));
    }
    let mut xml = String::new();
    root.write(&mut xml);
    let mut o = object(&name, xml, links, look);
    (o.text_links, o.charts) = (texts, charts);
    let at = Spot {
        c: ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0),
        w: box4[2],
        h: box4[3],
        ..Spot::default()
    };
    Some((o, at))
}

/// グループか。
pub fn is_group(o: &Object) -> bool {
    let tag = o.xml.trim_start_matches('<');
    let end = tag.find(|c: char| c.is_ascii_whitespace() || c == '>');
    tag[..end.unwrap_or(0)].ends_with("grpSp")
}

/// グループの中のもの（奥から手前の順）と、その位置（`at` はグループの今の位置）。
pub fn ungroup(o: &Object, at: &Spot, look: &Look) -> Option<Vec<(Member, Spot)>> {
    let mut root = El::parse(&o.xml)?;
    if root.name() != "grpSp" {
        return None;
    }
    let ns: Vec<(String, String)> = attrs_of(&root.head)
        .filter(|a| a.0 == "xmlns" || a.0.starts_with("xmlns:"))
        .map(|(n, v)| (n.to_owned(), v.to_owned()))
        .collect();
    let props = root.kid("grpSpPr");
    let fill = props.and_then(|p| {
        p.els()
            .find(|e| matches!(e.name(), "noFill" | "solidFill" | "gradFill" | "pattFill"))
            .cloned()
    });
    let x = props.and_then(|p| p.kid("xfrm"))?;
    let [cx, cy, cw, ch] = rect(x, "chOff", "chExt").or_else(|| rect(x, "off", "ext"))?;
    let scale = |all: f64, part: f64| if part > 0.0 { all / part } else { 1.0 };
    let (kx, ky) = (scale(at.w, cw), scale(at.h, ch));
    let mut out = Vec::new();
    for mut e in std::mem::take(&mut root.kids)
        .into_iter()
        .filter_map(|k| match k {
            Kid::El(e) => Some(e),
            Kid::Raw(_) => None,
        })
    {
        let chart = chart_in(&mut e);
        let mut first = None;
        find(&mut e, &mut |k| {
            if first.is_none() {
                first = xfrm(k).map(|x| {
                    let rot = number(x, "rot").unwrap_or(0.0) / 60_000.0;
                    let on = |n: &str| matches!(x.attr(n).as_deref(), Some("1" | "true"));
                    (rect(x, "off", "ext"), rot, (on("flipH"), on("flipV")))
                });
            }
        });
        let Some((Some([l, t, w, h]), angle, flip)) = first else {
            continue;
        };
        // グループの真ん中から見た位置に、反転・回転の順に当てる
        let mut d = (
            (l + w / 2.0 - cx) * kx - at.w / 2.0,
            (t + h / 2.0 - cy) * ky - at.h / 2.0,
        );
        d.0 *= if at.flip.0 { -1.0 } else { 1.0 };
        d.1 *= if at.flip.1 { -1.0 } else { 1.0 };
        let (s, c) = at.angle.to_radians().sin_cos();
        let turned = if at.flip.0 != at.flip.1 {
            -angle
        } else {
            angle
        };
        let to = Spot {
            c: (at.c.0 + d.0 * c - d.1 * s, at.c.1 + d.0 * s + d.1 * c),
            w: w * kx,
            h: h * ky,
            angle: (turned + at.angle).rem_euclid(360.0),
            flip: (flip.0 != at.flip.0, flip.1 != at.flip.1),
        };
        if let Some(c) = chart.and_then(|i| o.charts.get(i)) {
            let mut c = c.clone();
            c.place = Placement::TwoCell;
            out.push((Member::Chart(Box::new(c)), to));
            continue;
        }
        for (n, v) in &ns {
            if e.attr(n).is_none() {
                e.set(n, Some(&crate::xlsx::xml::unescape(v)));
            }
        }
        if let Some(f) = &fill {
            e.each(&mut |k| {
                if matches!(k.name(), "spPr" | "grpSpPr") && k.kid("grpFill").is_some() {
                    k.drop_kids(&["grpFill"]);
                    k.insert(f.clone(), &["xfrm", "prstGeom", "custGeom"]);
                }
            });
        }
        let a = prefix(&e);
        place(&mut e, &a, &to, (0.0, 0.0));
        let (links, texts, charts) = (
            pruned(&mut e, REL, &o.links),
            pruned(&mut e, TEXT_LINK, &o.text_links),
            pruned(&mut e, CHART, &o.charts),
        );
        let mut name = String::new();
        e.each(&mut |k| {
            if name.is_empty() && k.name() == "cNvPr" {
                name = k.attr("name").map(|n| n.into_owned()).unwrap_or_default();
            }
        });
        let mut xml = String::new();
        e.write(&mut xml);
        let mut new = object(&name, xml, links, look);
        (new.text_links, new.charts) = (texts, charts);
        out.push((Member::Shape(Box::new(new)), to));
    }
    (!out.is_empty()).then_some(out)
}

/// 版ごとの書き方の中も含めて、図の要素を順に見る。
fn find(e: &mut El, f: &mut dyn FnMut(&mut El)) {
    if e.name() == "AlternateContent" {
        for side in e.els_mut() {
            side.els_mut().for_each(|k| find(k, f));
        }
    } else if matches!(e.name(), "sp" | "cxnSp" | "pic" | "grpSp" | "graphicFrame") {
        f(e);
    }
}

/// グラフの枠なら、グラフの番号。
fn chart_in(e: &mut El) -> Option<usize> {
    let mut frame = false;
    let mut out = None;
    find(e, &mut |k| {
        if k.name() == "graphicFrame" {
            frame = true;
            k.each(&mut |c| {
                if c.name() == "chart" && out.is_none() {
                    out = attrs_of(&c.head).find_map(|(_, v)| v.strip_prefix(CHART)?.parse().ok());
                }
            });
        }
    });
    out.filter(|_| frame)
}

/// 使っているものだけを残し、番号を付け直す。
fn pruned<T: Clone>(e: &mut El, mark: &str, all: &[T]) -> Vec<T> {
    let mut out: Vec<T> = Vec::new();
    let mut map: HashMap<usize, usize> = HashMap::new();
    remark(e, mark, &mut |i| {
        *map.entry(i).or_insert_with(|| {
            if let Some(x) = all.get(i) {
                out.push(x.clone());
            }
            out.len().saturating_sub(1)
        })
    });
    out
}

/// コネクタをつなげる場所（回す前の枠の中心から。並びの番号が場所の番号）。
pub fn join_sites(o: &Object, (w, h): (f32, f32)) -> Vec<(f32, f32)> {
    let [p] = &o.view.parts[..] else {
        return Vec::new();
    };
    let Geometry::Preset(name, _) = &p.geometry else {
        return Vec::new();
    };
    if o.sort() != Sort::Shape || super::is_line(o) || is_group(o) {
        return Vec::new();
    }
    let sign = |on: bool| if on { -1.0 } else { 1.0 };
    let (fx, fy) = (sign(p.turn.flip_h), sign(p.turn.flip_v));
    sites(name, f64::from(w), f64::from(h))
        .map(|(x, y)| ((x as f32 - w / 2.0) * fx, (y as f32 - h / 2.0) * fy))
        .collect()
}

/// 線の出る向き（`true` なら上下）。`at` は回す前の枠の中心からの位置。
pub fn leaves_upright(at: (f32, f32), (w, h): (f32, f32), angle: f32) -> bool {
    let own = (at.1 / h.max(1.0)).abs() > (at.0 / w.max(1.0)).abs();
    own != sideways(angle)
}

/// 折れ線・曲線のコネクタの、両端の向きに合う形と傾き（ほかの線は `None`）。
pub fn route(preset: &str, ends: [bool; 2]) -> Option<(&'static str, f32)> {
    let base = preset.trim_end_matches(|c: char| c.is_ascii_digit());
    let same = ends[0] == ends[1];
    let name = match (base, same) {
        ("bentConnector", true) => "bentConnector3",
        ("bentConnector", false) => "bentConnector2",
        ("curvedConnector", true) => "curvedConnector3",
        ("curvedConnector", false) => "curvedConnector2",
        _ => return None,
    };
    Some((name, if ends[0] { 90.0 } else { 0.0 }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formula::Formula;
    use crate::shape::{Edit, KINDS, create, edit, joins, renumber};

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 13, 10, 26, 10];

    fn at(x: f64, y: f64, w: f64, h: f64, angle: f64) -> Spot {
        Spot {
            c: (x, y),
            w,
            h,
            angle,
            flip: (false, false),
        }
    }

    #[test]
    fn groups_keep_their_members() {
        let look = Look::default();
        let of = |name: &str| {
            let k = KINDS.iter().find(|k| k.preset() == name).unwrap();
            create(k, &look, Default::default(), (100.0, 50.0))
        };
        let mut list = [
            of("rect"),
            picture("png", PNG.to_vec(), (80.0, 80.0), &look),
            of("straightConnector1"),
        ];
        renumber(&mut list, &[], &look);
        let [mut a, b, mut c] = list;
        a.text_links = vec![Formula::parse_kept("=A1")];
        let root = a.xml.replacen("textlink=\"\"", "textlink=\"yy:text:0\"", 1);
        a.xml = root.into();
        let id = joins(&a).ids[0];
        assert!(edit(&mut c, &look, &Edit::Join(0, id, 3)));
        let spots = [
            at(100_000.0, 100_000.0, 100_000.0, 50_000.0, 0.0),
            at(300_000.0, 200_000.0, 80_000.0, 80_000.0, 30.0),
            at(200_000.0, 150_000.0, 100_000.0, 60_000.0, 0.0),
        ];
        let m: Vec<(Member, Spot)> = [&a, &b, &c]
            .into_iter()
            .zip(spots)
            .map(|(o, s)| (Member::Shape(Box::new(o.clone())), s))
            .collect();
        let there = [a.clone(), b.clone(), c.clone()];
        let (g, whole) = group(&m, &there, &look).unwrap();
        assert!(is_group(&g) && can_group(&g));
        assert_eq!((g.view.parts.len(), g.links.len()), (3, 1));
        assert_eq!(g.view.parts[1].image.as_ref().unwrap().media.bytes, PNG);
        // 入れ子にして、2 倍の大きさ・90 度回したものを戻す
        let other = (Member::Shape(Box::new(b.clone())), spots[1]);
        let (outer, all) =
            group(&[(Member::Shape(Box::new(g)), whole), other], &there, &look).unwrap();
        assert_eq!(outer.view.parts.len(), 4);
        let v = ungroup(&outer, &all, &look).unwrap();
        let Member::Shape(g) = &v[0].0 else { panic!() };
        assert_eq!(g.links.len(), 1);
        let same = ungroup(g, &v[0].1, &look).unwrap();
        for ((m, s), (o, old)) in same.iter().zip([&a, &b, &c].iter().zip(spots)) {
            let Member::Shape(m) = m else { panic!() };
            assert_eq!((&m.name, joins(m)), (&o.name, joins(o)));
            assert!(
                (s.c.0 - old.c.0).abs() < 2.0 && (s.c.1 - old.c.1).abs() < 2.0,
                "{s:?} {old:?}"
            );
            assert!((s.w - old.w).abs() < 2.0 && (s.angle - old.angle).abs() < 0.01);
        }
        let Member::Shape(m) = &same[0].0 else {
            panic!()
        };
        assert_eq!(m.text_links.len(), 1);
        let turned = Spot {
            w: whole.w * 2.0,
            h: whole.h * 2.0,
            angle: 90.0,
            ..whole
        };
        let v = ungroup(g, &turned, &look).unwrap();
        let (x, y) = (spots[0].c.0 - whole.c.0, spots[0].c.1 - whole.c.1);
        assert!((v[0].1.c.0 - (whole.c.0 - 2.0 * y)).abs() < 5.0);
        assert!((v[0].1.c.1 - (whole.c.1 + 2.0 * x)).abs() < 5.0);
        assert_eq!((v[0].1.angle, v[1].1.angle), (90.0, 120.0));
    }

    #[test]
    fn connectors_leave_from_the_sites_excel_uses() {
        let look = Look::default();
        let k = KINDS.iter().find(|k| k.preset() == "ellipse").unwrap();
        let o = create(k, &look, Default::default(), (100.0, 50.0));
        let s = join_sites(&o, (200.0, 100.0));
        assert_eq!((s.len(), s[0], s[6]), (8, (0.0, -50.0), (100.0, 0.0)));
        assert!(leaves_upright(s[0], (200.0, 100.0), 0.0));
        assert!(!leaves_upright(s[0], (200.0, 100.0), 90.0));
        assert_eq!(
            route("bentConnector3", [true, false]),
            Some(("bentConnector2", 90.0))
        );
        assert_eq!(
            route("curvedConnector2", [false, false]),
            Some(("curvedConnector3", 0.0))
        );
        assert_eq!(route("line", [false, false]), None);
        let line = KINDS.iter().find(|k| k.line).unwrap();
        assert!(
            join_sites(
                &create(line, &look, Default::default(), (9.0, 9.0)),
                (9.0, 9.0)
            )
            .is_empty()
        );
    }
}

//! ヘッダー・フッターの画像（`legacyDrawingHF` の VML）を読む・置く・消す。

use std::fmt::Write as _;
use std::sync::Arc;

use super::notes::vml_shapes;
use super::write::REL;
use crate::shape::{Blob, Link, Media, Target};

/// 画像の場所。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spot {
    /// 0: ふつうのページ、1: 偶数のページ、2: 先頭のページ（[`crate::extra::Print::heads`] の順）
    pub page: usize,
    pub footer: bool,
    /// 0: 左、1: 中央、2: 右
    pub side: usize,
}

const PAGES: [&str; 3] = ["", "EVEN", "FIRST"];

impl Spot {
    fn id(self) -> String {
        let side = ["L", "C", "R"][self.side.min(2)];
        let part = if self.footer { "F" } else { "H" };
        format!("{side}{part}{}", PAGES[self.page.min(2)])
    }

    fn of(id: &str) -> Option<Spot> {
        let side = "LCR".find(id.get(..1)?)?;
        let footer = match id.get(1..2)? {
            "H" => false,
            "F" => true,
            _ => return None,
        };
        let page = PAGES.iter().position(|p| *p == &id[2..])?;
        Some(Spot { page, footer, side })
    }
}

/// ヘッダー・フッターの 1 つの画像。
#[derive(Clone, Debug)]
pub struct HeadPic {
    pub at: Spot,
    pub media: Arc<Media>,
    /// 幅・高さ（ポイント）
    pub size: (f32, f32),
    /// 切り落とす割合（左・上・右・下）
    pub crop: (f32, f32, f32, f32),
}

fn attr<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let i = s
        .find(&format!(" {name}="))
        .or_else(|| s.find(&format!("\n{name}=")))?;
    let rest = &s[i + name.len() + 2..];
    let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let rest = &rest[1..];
    Some(&rest[..rest.find(quote)?])
}

/// `style` の長さ（ポイント）。
fn length(style: &str, name: &str) -> Option<f32> {
    let v = style.split(';').find_map(|p| {
        let (k, v) = p.split_once(':')?;
        (k.trim() == name).then(|| v.trim())
    })?;
    let at = v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len());
    let n: f32 = v[..at].parse().ok()?;
    let k = match &v[at..] {
        "pt" => 1.0,
        "in" => 72.0,
        "cm" => 72.0 / 2.54,
        "mm" => 7.2 / 2.54,
        "pc" => 12.0,
        _ => 0.75,
    };
    Some(n * k).filter(|n| n.is_finite() && (0.0..=20_000.0).contains(n))
}

fn crop(s: &str, name: &str) -> f32 {
    let v = attr(s, name).unwrap_or("0");
    let n = match v.strip_suffix('f') {
        Some(n) => n.parse::<f32>().map(|n| n / 65_536.0),
        None => v.parse(),
    };
    n.ok()
        .filter(|n| n.is_finite())
        .unwrap_or(0.0)
        .clamp(-10.0, 0.99)
}

fn part(l: &Link) -> Option<(&Blob, &str)> {
    match &l.to {
        Target::Part(b) => Some((b, std::str::from_utf8(&b.bytes).ok()?)),
        _ => None,
    }
}

/// 置いてある画像。
pub fn list(images: Option<&Link>) -> Vec<HeadPic> {
    let Some((b, xml)) = images.and_then(part) else {
        return Vec::new();
    };
    let one = |s: &str| {
        let at = Spot::of(attr(s, "id")?)?;
        let id = attr(s, "o:relid").or_else(|| attr(s, "r:id"))?;
        let media = b.links.iter().find_map(|(k, l)| match &l.to {
            Target::Media(m) if k == id => Some(m.clone()),
            _ => None,
        })?;
        let style = attr(s, "style")?;
        let c = |n| crop(s, n);
        Some(HeadPic {
            at,
            media,
            size: (length(style, "width")?, length(style, "height")?),
            crop: (c("cropleft"), c("croptop"), c("cropright"), c("cropbottom")),
        })
    };
    vml_shapes(xml).into_iter().filter_map(one).collect()
}

const HEAD: &str = "<xml xmlns:v=\"urn:schemas-microsoft-com:vml\" xmlns:o=\"urn:schemas-microsoft-com:office:office\" xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><o:shapelayout v:ext=\"edit\"><o:idmap v:ext=\"edit\" data=\"1\"/></o:shapelayout><v:shapetype id=\"_x0000_t75\" coordsize=\"21600,21600\" o:spt=\"75\" o:preferrelative=\"t\" path=\"m@4@5l@4@11@9@11@9@5xe\" filled=\"f\" stroked=\"f\"><v:stroke joinstyle=\"miter\"/><v:formulas><v:f eqn=\"if lineDrawn pixelLineWidth 0\"/><v:f eqn=\"sum @0 1 0\"/><v:f eqn=\"sum 0 0 @1\"/><v:f eqn=\"prod @2 1 2\"/><v:f eqn=\"prod @3 21600 pixelWidth\"/><v:f eqn=\"prod @3 21600 pixelHeight\"/><v:f eqn=\"sum @0 0 1\"/><v:f eqn=\"prod @6 1 2\"/><v:f eqn=\"prod @7 21600 pixelWidth\"/><v:f eqn=\"sum @8 21600 0\"/><v:f eqn=\"prod @7 21600 pixelHeight\"/><v:f eqn=\"sum @10 21600 0\"/></v:formulas><v:path o:extrusionok=\"f\" gradientshapeok=\"t\" o:connecttype=\"rect\"/><o:lock v:ext=\"edit\" aspectratio=\"t\"/></v:shapetype>";

/// `at` の画像を置く（`None` なら消す）。ほかの画像は、設定を変えずに残す。
pub fn put(images: Option<&Link>, at: Spot, new: Option<(Arc<Media>, (f32, f32))>) -> Option<Link> {
    let old = images.and_then(part);
    let mut links = old.map_or(Vec::new(), |(b, _)| b.links.clone());
    let kept: Vec<&str> = old.map_or(Vec::new(), |(_, xml)| {
        let own = |s: &&str| attr(s, "id").and_then(Spot::of) != Some(at);
        vml_shapes(xml).into_iter().filter(own).collect()
    });
    links.retain(|(id, _)| kept.iter().any(|s| s.contains(&format!("\"{id}\""))));
    let mut xml = HEAD.to_owned();
    kept.iter().for_each(|s| xml.push_str(s));
    if let Some((media, (w, h))) = new {
        let id = (1..)
            .map(|n| format!("rId{n}"))
            .find(|id| links.iter().all(|l| l.0 != *id))?;
        let n = (1025..).find(|n| !xml.contains(&format!("_x0000_s{n}\"")))?;
        let _ = write!(
            xml,
            "<v:shape id=\"{}\" o:spid=\"_x0000_s{n}\" type=\"#_x0000_t75\" style='position:absolute;margin-left:0;margin-top:0;width:{w}pt;height:{h}pt;z-index:{}'><v:imagedata o:relid=\"{id}\" o:title=\"\"/><o:lock v:ext=\"edit\" rotation=\"t\"/></v:shape>",
            at.id(),
            kept.len() + 1
        );
        links.push((
            id,
            Link {
                kind: format!("{REL}/image"),
                to: Target::Media(media),
            },
        ));
    } else if kept.is_empty() {
        return None;
    }
    xml.push_str("</xml>");
    Some(Link {
        kind: format!("{REL}/vmlDrawing"),
        to: Target::Part(Arc::new(Blob {
            name: "drawings/vmlDrawing".into(),
            ext: "vml".into(),
            ctype: "application/vnd.openxmlformats-officedocument.vmlDrawing".into(),
            bytes: xml.into_bytes(),
            links,
        })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_and_removes_pictures() {
        let m = |b: u8| {
            Arc::new(Media {
                ext: "png".into(),
                bytes: vec![b],
            })
        };
        let spot = |page, footer, side| Spot { page, footer, side };
        let a = put(None, spot(0, false, 0), Some((m(1), (30.0, 20.0)))).unwrap();
        let b = put(Some(&a), spot(2, true, 2), Some((m(2), (10.5, 5.25)))).unwrap();
        let l = list(Some(&b));
        assert_eq!(l.len(), 2);
        assert_eq!((l[1].at, l[1].size), (spot(2, true, 2), (10.5, 5.25)));
        assert_eq!(l[1].media.bytes, [2]);
        // 同じ場所は入れ替える
        let c = put(Some(&b), spot(0, false, 0), Some((m(3), (1.0, 1.0)))).unwrap();
        assert_eq!(list(Some(&c)).len(), 2);
        let c = put(Some(&c), spot(2, true, 2), None).unwrap();
        assert_eq!(list(Some(&c))[0].media.bytes, [3]);
        assert!(put(Some(&c), spot(0, false, 0), None).is_none());
        assert_eq!(crop(" cropleft=\"32768f\"", "cropleft"), 0.5);
        assert!(Spot::of("").is_none() && Spot::of("あ").is_none());
    }
}

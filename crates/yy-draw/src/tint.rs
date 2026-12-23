//! アイコン画像の色の変更。
//!
//! 素材の SVG（usvg で正規化済み）にある `#rrggbb` の色のうち、色味のある色を選んだ色の色相へ
//! 置き換える。最も多く使われている色がちょうど選んだ色になり、ほかの色は明るさ・鮮やかさの差を
//! 保つ（グラデーションや濃淡が残る）。白・灰色などの無彩色（文字や記号の白抜き）は変えない。
//! 色味のある色がなければ白以外の色（黒い線画など）を置き換え、`#rrggbb` の色が一つもない
//! 画像（PNG を埋め込んだ素材など）は明るさに応じて選んだ色と白の間で塗り直す。
use crate::{Asset, Node, Rect, style};
use std::{borrow::Cow, collections::HashMap, fmt::Write};

/// 輪郭の素材（`NodeStyle::outline`）で、図形の塗り・線の色を表す仮の色。
pub const PAINTS: [u32; 2] = [0x01f1e1, 0x01e2f2];

/// 輪郭の素材で、図形の線の太さに従う線の太さ。ほかの値の線は、その太さのまま描く。
pub const WIDTH: f64 = 0.7654;

/// 輪郭の塗り・線の色。
#[derive(Clone, Copy, PartialEq)]
pub enum Paint {
    None,
    /// 図形の設定の色。
    Own,
    /// 塗りでは図形の線の色、線では塗りの色。
    Other,
    Color(u32),
}
/// 輪郭の素材の線・面 1 つ。
pub struct Part {
    /// SVG の命令（`M L Q C Z`）と座標。
    pub path: Vec<(char, Vec<f64>)>,
    pub fill: Paint,
    pub stroke: Paint,
    /// 線の太さ。`None` は図形の設定に従う。
    pub width: Option<f64>,
}
/// 輪郭の素材の大きさと中身。思った形の SVG でなければ `None`。
pub fn parts(a: &Asset) -> Option<(f64, f64, Vec<Part>)> {
    let xml = roxmltree::Document::parse(&a.svg).ok()?;
    let root = xml.root_element();
    let size = |k: &str| root.attribute(k)?.parse::<f64>().ok().filter(|v| *v > 0.);
    let mut out = vec![];
    for p in root.descendants().filter(|n| n.is_element()) {
        if p.attribute("transform").is_some() {
            return None;
        }
        if !p.has_tag_name(("http://www.w3.org/2000/svg", "path")) {
            continue;
        }
        let paint = |key: &str, default: &str, own: u32| match p.attribute(key).unwrap_or(default) {
            "none" => Some(Paint::None),
            c => {
                let c = u32::from_str_radix(c.strip_prefix('#')?, 16).ok()?;
                Some(if c == own {
                    Paint::Own
                } else if PAINTS.contains(&c) {
                    Paint::Other
                } else {
                    Paint::Color(c)
                })
            }
        };
        let width: f64 = p
            .attribute("stroke-width")
            .map_or(Some(1.), |v| v.parse().ok())?;
        let mut path = vec![];
        let mut tokens = p.attribute("d")?.split_whitespace();
        while let Some(command) = tokens.next() {
            let count = match command {
                "M" | "L" => 2,
                "Q" => 4,
                "C" => 6,
                "Z" => 0,
                _ => return None,
            };
            let values = (0..count)
                .map(|_| tokens.next()?.parse().ok().filter(|v: &f64| v.is_finite()))
                .collect::<Option<_>>()?;
            path.push((command.chars().next()?, values));
        }
        out.push(Part {
            path,
            fill: paint("fill", "#000000", PAINTS[0])?,
            stroke: paint("stroke", "none", PAINTS[1])?,
            width: ((width - WIDTH).abs() > 1e-4).then_some(width),
        });
    }
    Some((size("width")?, size("height")?, out))
}
/// 輪郭の図形の SVG と、それを置く範囲。素材を図形の大きさに合わせて伸ばし、塗り・線の色、
/// 線の太さ・破線・グラデーションは図形の設定にする。線がはみ出す分だけ図形より大きい。
pub fn outline(n: &Node, a: &Asset) -> (String, Rect) {
    let r = n.rect;
    let Some((w, h, parts)) = parts(a) else {
        return (a.svg.clone(), r);
    };
    let (kx, ky) = (r.w / w, r.h / h);
    let widest = parts.iter().filter_map(|p| p.width).fold(0., f64::max) * kx.min(ky);
    let pad = widest.max(n.line_width) * 2. + 1.;
    let (gw, gh) = (r.w + pad * 2., r.h + pad * 2.);
    let mut out = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{gw}' height='{gh}' viewBox='{} {} {gw} {gh}'>",
        -pad, -pad
    );
    let own = match n.style.gradient {
        _ if n.style.no_fill => "none".to_owned(),
        Some((end, direction)) => {
            let (kind, line) = match direction {
                1 => ("linear", " x1='0' y1='0' x2='1' y2='0'"),
                2 => ("linear", " x1='0' y1='1' x2='0' y2='0'"),
                3 => ("linear", " x1='1' y1='0' x2='0' y2='0'"),
                4 => ("radial", ""),
                _ => ("linear", " x1='0' y1='0' x2='0' y2='1'"),
            };
            let _ = write!(
                out,
                "<defs><{kind}Gradient id='fill'{line}><stop offset='0' stop-color='#{:06x}'/><stop offset='1' stop-color='#{end:06x}'/></{kind}Gradient></defs>",
                n.fill
            );
            "url(#fill)".to_owned()
        }
        None => format!("#{:06x}", n.fill),
    };
    let stroke = if n.style.no_stroke {
        "none".to_owned()
    } else {
        format!("#{:06x}", n.stroke)
    };
    let color = |p: Paint, own: &str, other: &str| match p {
        Paint::Other => other.to_owned(),
        Paint::None => "none".to_owned(),
        Paint::Own => own.to_owned(),
        Paint::Color(c) => format!("#{c:06x}"),
    };
    for p in &parts {
        out.push_str("<path d='");
        for (command, values) in &p.path {
            out.push(*command);
            for v in values.chunks_exact(2) {
                let _ = write!(out, " {} {}", v[0] * kx, v[1] * ky);
            }
            out.push(' ');
        }
        let _ = write!(
            out,
            "' fill='{}'{} stroke='{}'{} stroke-width='{}' stroke-miterlimit='10'{}/>",
            color(p.fill, &own, &format!("#{:06x}", n.stroke)),
            style::opacity_attr("fill", n.style.fill_opacity),
            color(p.stroke, &stroke, &format!("#{:06x}", n.fill)),
            style::opacity_attr("stroke", n.style.stroke_opacity),
            p.width.map_or(n.line_width, |v| v * kx.min(ky)),
            style::dash_attr(&n.style.dash),
        );
    }
    out.push_str("</svg>");
    let area = Rect {
        x: r.x - pad,
        y: r.y - pad,
        w: gw,
        h: gh,
    };
    (out, area)
}

/// アイコンの図形に描く素材の SVG（色を変えていればその色に塗り直したもの）。
pub fn icon_svg<'a>(n: &Node, a: &'a Asset) -> Cow<'a, str> {
    match n.icon_color {
        Some(color) => Cow::Owned(recolor(&a.svg, color)),
        None => Cow::Borrowed(&a.svg),
    }
}

/// `svg` の色を `color`（0xRRGGBB）へ変えた SVG を返す。
pub fn recolor(svg: &str, color: u32) -> String {
    let found = colors(svg);
    if found.is_empty() {
        return filtered(svg, color);
    }
    let mut counts: HashMap<u32, usize> = HashMap::new();
    for (_, c) in &found {
        *counts.entry(*c).or_default() += 1;
    }
    let chromatic = |c: u32| {
        let (_, s, l) = hsl(c);
        s > 0.15 && (0.08..=0.95).contains(&l)
    };
    let mut targets: Vec<(u32, usize)> = counts
        .iter()
        .filter(|(c, _)| chromatic(**c))
        .map(|(c, n)| (*c, *n))
        .collect();
    if targets.is_empty() {
        targets = counts
            .iter()
            .filter(|(c, _)| hsl(**c).2 < 0.9)
            .map(|(c, n)| (*c, *n))
            .collect();
    }
    // 同数のときも結果が変わらないよう、色の値でも並べる
    let Some(&(main, _)) = targets.iter().max_by_key(|(c, n)| (*n, *c)) else {
        return svg.to_owned();
    };
    let (th, ts, tl) = hsl(color);
    let (_, ms, ml) = hsl(main);
    let map: HashMap<u32, u32> = targets
        .iter()
        .map(|(c, _)| {
            let (_, s, l) = hsl(*c);
            let s = if ms > 0.01 { ts * s / ms } else { ts };
            let mapped = if *c == main {
                color
            } else {
                from_hsl(th, s.clamp(0., 1.), (tl + l - ml).clamp(0., 1.))
            };
            (*c, mapped)
        })
        .collect();
    let mut out = String::with_capacity(svg.len());
    let mut last = 0;
    for (at, c) in found {
        if let Some(m) = map.get(&c) {
            out.push_str(&svg[last..at]);
            out.push_str(&format!("#{m:06x}"));
            last = at + 7;
        }
    }
    out.push_str(&svg[last..]);
    out
}
/// `#rrggbb` の位置と色。属性値の中だけを見る（`="#` または `:#` の直後）。
fn colors(svg: &str) -> Vec<(usize, u32)> {
    let bytes = svg.as_bytes();
    let mut found = vec![];
    for (i, _) in svg.match_indices('#') {
        let quoted = i > 0 && matches!(bytes[i - 1], b'"' | b'\'' | b':' | b' ');
        let Some(hex) = svg.get(i + 1..i + 7) else {
            continue;
        };
        let end = bytes.get(i + 7).copied();
        if quoted
            && hex.bytes().all(|b| b.is_ascii_hexdigit())
            && !end.is_some_and(|b| b.is_ascii_alphanumeric())
            && let Ok(c) = u32::from_str_radix(hex, 16)
        {
            found.push((i, c));
        }
    }
    found
}
/// 色の値を持たない画像は、全体を明るさに応じて塗り直す（暗い所が選んだ色、白は白のまま）。
fn filtered(svg: &str, color: u32) -> String {
    let (Some(open), Some(close)) = (svg.find("<svg"), svg.rfind("</svg>")) else {
        return svg.to_owned();
    };
    let Some(start) = svg[open..].find('>').map(|i| open + i + 1) else {
        return svg.to_owned();
    };
    if svg[..start].ends_with("/>") || start > close {
        return svg.to_owned();
    }
    format!(
        "{}{}{}",
        &svg[..start],
        color_filter("yy-icon-tint", color, &svg[start..close]),
        &svg[close..]
    )
}
pub(crate) fn color_filter(id: &str, color: u32, content: &str) -> String {
    let channel = |shift: u32| f64::from((color >> shift) & 255) / 255.;
    let row = |t: f64| {
        let k = 1. - t;
        format!("{} {} {} 0 {t}", k * 0.2126, k * 0.7152, k * 0.0722)
    };
    format!(
        "<defs><filter id='{id}' color-interpolation-filters='sRGB'><feColorMatrix type='matrix' values='{} {} {} 0 0 0 1 0'/></filter></defs><g filter='url(#{id})'>{content}</g>",
        row(channel(16)),
        row(channel(8)),
        row(channel(0))
    )
}
fn hsl(c: u32) -> (f64, f64, f64) {
    let r = f64::from((c >> 16) & 255) / 255.;
    let g = f64::from((c >> 8) & 255) / 255.;
    let b = f64::from(c & 255) / 255.;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.;
    let d = max - min;
    if d < 1e-9 {
        return (0., 0., l);
    }
    let s = d / (1. - (2. * l - 1.).abs());
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.)
    } else if max == g {
        (b - r) / d + 2.
    } else {
        (r - g) / d + 4.
    } * 60.;
    (h, s, l)
}
fn from_hsl(h: f64, s: f64, l: f64) -> u32 {
    let c = (1. - (2. * l - 1.).abs()) * s;
    let x = c * (1. - ((h / 60.).rem_euclid(2.) - 1.).abs());
    let m = l - c / 2.;
    let (r, g, b) = match (h / 60.) as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let v = |v: f64| ((v + m) * 255.).round().clamp(0., 255.) as u32;
    v(r) << 16 | v(g) << 8 | v(b)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hsl_roundtrips() {
        for c in [
            0xff9900, 0x0078d4, 0x232f3e, 0x7aa116, 0xffffff, 0, 0x808080,
        ] {
            let (h, s, l) = hsl(c);
            assert_eq!(from_hsl(h, s, l), c, "{c:06x}");
        }
    }
}

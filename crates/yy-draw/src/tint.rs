//! アイコン画像の色の変更。
//!
//! 素材の SVG（usvg で正規化済み）にある `#rrggbb` の色のうち、色味のある色を選んだ色の色相へ
//! 置き換える。最も多く使われている色がちょうど選んだ色になり、ほかの色は明るさ・鮮やかさの差を
//! 保つ（グラデーションや濃淡が残る）。白・灰色などの無彩色（文字や記号の白抜き）は変えない。
//! 色味のある色がなければ白以外の色（黒い線画など）を置き換え、`#rrggbb` の色が一つもない
//! 画像（PNG を埋め込んだ素材など）は明るさに応じて選んだ色と白の間で塗り直す。
use crate::{Asset, Node};
use std::{borrow::Cow, collections::HashMap};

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
    let channel = |shift: u32| f64::from((color >> shift) & 255) / 255.;
    let row = |t: f64| {
        let k = 1. - t;
        format!("{} {} {} 0 {t}", k * 0.2126, k * 0.7152, k * 0.0722)
    };
    format!(
        "{}<defs><filter id='yy-icon-tint' color-interpolation-filters='sRGB'><feColorMatrix type='matrix' values='{} {} {} 0 0 0 1 0'/></filter></defs><g filter='url(#yy-icon-tint)'>{}</g>{}",
        &svg[..start],
        row(channel(16)),
        row(channel(8)),
        row(channel(0)),
        &svg[start..close],
        &svg[close..]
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

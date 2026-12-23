//! 図形・接続線の文字。Markdown の整形、文字の大きさの見積もり、図形に対する配置。
//!
//! 文字の幅は同梱フォント（UDEV Gothic: 半角 0.5 em・全角 1 em の等幅）で見積もる。
//! 配置はこの見積もりで決めるため、描画・当たり判定・書き出しで同じ位置になる。
use crate::*;
use std::fmt::Write;

/// 図形と外側の文字の間隔（DIP）。
pub const GAP: f64 = 6.;
/// アイコンの名前欄の最小の高さ（従来の固定の高さ）。
pub const ICON_BAND: f64 = 24.;
/// 1 行の高さ（文字の大きさに対する比）。
const LINE_HEIGHT: f64 = 1.3;
/// 行の上端からベースラインまで（文字の大きさに対する比）。
const BASELINE: f64 = 1.0;
const CODE_BACKGROUND: u32 = 0xeef1f5;
const LINK_COLOR: u32 = 0x1d5fbf;
const MUTED_COLOR: u32 = 0x7a8597;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: bool,
    /// 行頭の記号（箇条書きの点・番号・引用の線）。
    pub marker: bool,
    pub underline: bool,
    /// この部分だけの色・大きさ（DIP）。
    pub color: Option<u32>,
    pub size: Option<f64>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Heading(u8),
    Quote,
    Rule,
    Code,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: Kind,
    /// 字下げ（文字の大きさ単位）。左揃えのときだけ使う。
    pub indent: f64,
    pub spans: Vec<Span>,
}

/// 文字を行に分ける。`markdown` が偽なら書式を解釈しない。
pub fn parse(text: &str, markdown: bool) -> Vec<Line> {
    if !markdown {
        return text
            .lines()
            .map(|l| Line {
                kind: Kind::Text,
                indent: 0.,
                spans: if l.is_empty() {
                    vec![]
                } else {
                    vec![Span {
                        text: l.to_owned(),
                        ..Default::default()
                    }]
                },
            })
            .collect();
    }
    let mut out = vec![];
    let mut fence = false;
    for raw in text.lines() {
        let trimmed = raw.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence {
            out.push(Line {
                kind: Kind::Code,
                indent: 0.,
                spans: vec![Span {
                    text: raw.to_owned(),
                    code: true,
                    ..Default::default()
                }],
            });
            continue;
        }
        let spaces = raw.len() - trimmed.len();
        if trimmed.is_empty() {
            out.push(Line {
                kind: Kind::Text,
                indent: 0.,
                spans: vec![],
            });
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with([' ', '\t']) {
            let rest = trimmed[hashes..].trim().trim_end_matches('#').trim_end();
            let mut spans = inline(rest);
            for s in &mut spans {
                s.bold = true;
            }
            out.push(Line {
                kind: Kind::Heading(hashes as u8),
                indent: 0.,
                spans,
            });
            continue;
        }
        let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
        if compact.len() >= 3
            && let Some(first) = compact.chars().next()
            && matches!(first, '-' | '*' | '_')
            && compact.chars().all(|c| c == first)
        {
            out.push(Line {
                kind: Kind::Rule,
                indent: 0.,
                spans: vec![],
            });
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('>') {
            let mut spans = vec![Span {
                text: "│ ".into(),
                marker: true,
                ..Default::default()
            }];
            spans.extend(inline(rest.strip_prefix(' ').unwrap_or(rest)));
            out.push(Line {
                kind: Kind::Quote,
                indent: 0.,
                spans,
            });
            continue;
        }
        let indent = (spaces / 2) as f64 * 1.5;
        let bullet = ["- ", "* ", "+ "]
            .iter()
            .find_map(|m| trimmed.strip_prefix(m));
        if let Some(rest) = bullet {
            let (marker, rest) = if let Some(r) = rest.strip_prefix("[ ] ") {
                ("☐ ", r)
            } else if let Some(r) = rest
                .strip_prefix("[x] ")
                .or_else(|| rest.strip_prefix("[X] "))
            {
                ("☑ ", r)
            } else {
                ("• ", rest)
            };
            let mut spans = vec![Span {
                text: marker.into(),
                marker: true,
                ..Default::default()
            }];
            spans.extend(inline(rest));
            out.push(Line {
                kind: Kind::Text,
                indent,
                spans,
            });
            continue;
        }
        let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
        if (1..=9).contains(&digits)
            && let Some(rest) = trimmed[digits..]
                .strip_prefix(". ")
                .or_else(|| trimmed[digits..].strip_prefix(") "))
        {
            let mut spans = vec![Span {
                text: format!("{}. ", &trimmed[..digits]),
                marker: true,
                ..Default::default()
            }];
            spans.extend(inline(rest));
            out.push(Line {
                kind: Kind::Text,
                indent,
                spans,
            });
            continue;
        }
        out.push(Line {
            kind: Kind::Text,
            indent: 0.,
            spans: inline(raw.trim_end()),
        });
    }
    out
}

/// 行の中の強調・コード・取り消し線・リンクと、下線 `<u>…</u>`・色と大きさ
/// `<font color="#ff0000" size="18">…</font>`。
pub fn inline(text: &str) -> Vec<Span> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<Span> = vec![];
    let mut style = Span::default();
    let mut buffer = String::new();
    let flush = |out: &mut Vec<Span>, buffer: &mut String, style: &Span| {
        if !buffer.is_empty() {
            out.push(Span {
                text: std::mem::take(buffer),
                ..style.clone()
            });
        }
    };
    let find = |from: usize, pattern: &[char]| -> Option<usize> {
        (from..chars.len().saturating_sub(pattern.len() - 1))
            .find(|&i| chars[i..i + pattern.len()] == *pattern)
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '\\' && next.is_some_and(|n| n.is_ascii_punctuation()) {
            buffer.push(next.unwrap());
            i += 2;
            continue;
        }
        if c == '`'
            && let Some(end) = find(i + 1, &['`'])
        {
            flush(&mut out, &mut buffer, &style);
            out.push(Span {
                text: chars[i + 1..end].iter().collect(),
                code: true,
                ..style.clone()
            });
            i = end + 1;
            continue;
        }
        if c == '['
            && let Some(close) = find(i + 1, &[']', '('])
            && let Some(end) = find(close + 2, &[')'])
        {
            flush(&mut out, &mut buffer, &style);
            let label: String = chars[i + 1..close].iter().collect();
            for mut s in inline(&label) {
                s.link = true;
                s.bold |= style.bold;
                s.italic |= style.italic;
                s.strike |= style.strike;
                out.push(s);
            }
            i = end + 1;
            continue;
        }
        if c == '<'
            && let Some((inner, end, tag)) = tag(&chars, i)
        {
            flush(&mut out, &mut buffer, &style);
            let inner: String = chars[inner..end - tag.close].iter().collect();
            for mut s in inline(&inner) {
                s.bold |= style.bold;
                s.italic |= style.italic;
                s.strike |= style.strike;
                s.underline |= tag.underline;
                s.color = s.color.or(tag.color);
                s.size = s.size.or(tag.size);
                out.push(s);
            }
            i = end;
            continue;
        }
        if (c == '*' || c == '_' || c == '~') && next == Some(c) {
            let pattern = [c, c];
            let active = if c == '~' { style.strike } else { style.bold };
            if active || find(i + 2, &pattern).is_some() {
                flush(&mut out, &mut buffer, &style);
                if c == '~' {
                    style.strike = !style.strike;
                } else {
                    style.bold = !style.bold;
                }
                i += 2;
                continue;
            }
        }
        if c == '*' || c == '_' {
            // 単語の途中の _ は文字のまま（snake_case など）
            let inside_word = c == '_'
                && i > 0
                && chars[i - 1].is_alphanumeric()
                && next.is_some_and(char::is_alphanumeric);
            let opens = !style.italic
                && next.is_some_and(|n| !n.is_whitespace())
                && find(i + 1, &[c]).is_some();
            if !inside_word && (style.italic || opens) {
                flush(&mut out, &mut buffer, &style);
                style.italic = !style.italic;
                i += 1;
                continue;
            }
        }
        buffer.push(c);
        i += 1;
    }
    flush(&mut out, &mut buffer, &style);
    out
}

struct Tag {
    underline: bool,
    color: Option<u32>,
    size: Option<f64>,
    /// 終了タグの文字数。
    close: usize,
}
/// `at` から始まる `<u>`・`<font …>` の、中身の始まり・終了タグの後の位置・書式。
/// 終了タグのないもの・知らない属性のものはタグとみなさない。
fn tag(chars: &[char], at: usize) -> Option<(usize, usize, Tag)> {
    let starts = |i: usize, s: &str| {
        s.chars()
            .enumerate()
            .all(|(k, c)| chars.get(i + k) == Some(&c))
    };
    let (open, close) = if starts(at, "<u>") {
        ("<u>", "</u>")
    } else if starts(at, "<font ") {
        ("<font ", "</font>")
    } else {
        return None;
    };
    let mut tag = Tag {
        underline: open == "<u>",
        color: None,
        size: None,
        close: close.len(),
    };
    let mut inner = at + open.len();
    if !tag.underline {
        let end = (inner..chars.len().min(inner + 100)).find(|i| chars[*i] == '>')?;
        let attributes: String = chars[inner..end].iter().collect();
        for a in attributes.split_whitespace() {
            let (key, value) = a.split_once('=')?;
            let value = value.trim_matches(['"', '\'']);
            match key {
                "color" => {
                    let hex = value.strip_prefix('#').filter(|h| h.len() == 6)?;
                    tag.color = Some(u32::from_str_radix(hex, 16).ok()?);
                }
                "size" => {
                    tag.size = Some(value.parse().ok().filter(|v| (4.0..=512.).contains(v))?);
                }
                _ => return None,
            }
        }
        inner = end + 1;
    }
    let mut depth = 1;
    let mut i = inner;
    while i < chars.len() {
        if chars[i] == '\\' {
            i += 2;
            continue;
        }
        if chars[i] == '<' {
            if starts(i, close) {
                depth -= 1;
                if depth == 0 {
                    return Some((inner, i + close.len(), tag));
                }
            } else if starts(i, open) {
                depth += 1;
            }
        }
        i += 1;
    }
    None
}

/// 文字 1 字の幅（em）。
pub fn char_width(c: char) -> f64 {
    let u = c as u32;
    if c.is_control() {
        0.
    } else if u < 0x1100 || (0xff61..=0xffdc).contains(&u) || (0xffe8..=0xffee).contains(&u) {
        0.5
    } else {
        1.
    }
}
pub fn text_width(text: &str, size: f64) -> f64 {
    text.chars().map(char_width).sum::<f64>() * size
}

#[derive(Clone, Debug)]
pub struct Laid {
    pub line: Line,
    pub size: f64,
    /// 行の中でいちばん大きな文字の大きさ。
    pub tall: f64,
    pub width: f64,
    pub height: f64,
}
/// 行に分けて大きさを見積もった文字の塊。
#[derive(Clone, Debug)]
pub struct Block {
    pub lines: Vec<Laid>,
    pub width: f64,
    pub height: f64,
}
fn scale(kind: Kind) -> f64 {
    match kind {
        Kind::Heading(1) => 1.6,
        Kind::Heading(2) => 1.35,
        Kind::Heading(3) => 1.15,
        _ => 1.,
    }
}
/// 幅に収まらない行を、空白か全角文字の境目で折り返す。
fn wrap(line: Line, width: f64, size: f64) -> Vec<Line> {
    let size = size * scale(line.kind);
    let limit = width - line.indent * size;
    if line.kind == Kind::Rule || limit < size * 2. {
        return vec![line];
    }
    let chars: Vec<(char, usize, f64)> = line
        .spans
        .iter()
        .enumerate()
        .flat_map(|(i, s)| {
            let size = s.size.unwrap_or(size);
            s.text.chars().map(move |c| (c, i, char_width(c) * size))
        })
        .collect();
    if chars.iter().map(|c| c.2).sum::<f64>() <= limit + 1e-6 {
        return vec![line];
    }
    let mut out = vec![];
    let mut start = 0;
    while start < chars.len() {
        let mut used = 0.;
        let mut end = chars.len();
        let mut breakable = None;
        for i in start..chars.len() {
            let c = chars[i].0;
            if i > start
                && (char_width(c) >= 1.
                    || chars[i - 1].0 == ' '
                    || char_width(chars[i - 1].0) >= 1.)
                // 句読点・閉じかっこは行頭に置かない
                && !"、。，．・：；！？）」』】〉》ー".contains(c)
            {
                breakable = Some(i);
            }
            used += chars[i].2;
            if used > limit + 1e-6
                && c != ' '
                && let Some(at) = breakable
            {
                end = at;
                break;
            }
        }
        let stop = if end < chars.len() {
            let last = chars[start..end].iter().rposition(|c| c.0 != ' ');
            last.map_or(end, |i| start + i + 1)
        } else {
            end
        };
        let mut spans: Vec<(usize, Span)> = vec![];
        for &(c, span, _) in &chars[start..stop] {
            match spans.last_mut() {
                Some((i, s)) if *i == span => s.text.push(c),
                _ => spans.push((
                    span,
                    Span {
                        text: c.into(),
                        ..line.spans[span].clone()
                    },
                )),
            }
        }
        out.push(Line {
            spans: spans.into_iter().map(|s| s.1).collect(),
            ..line
        });
        start = end;
    }
    out
}
pub fn layout(text: &str, markdown: bool, size: f64) -> Block {
    layout_within(text, markdown, size, None)
}
/// `width` があれば、その幅で折り返す。
pub fn layout_within(text: &str, markdown: bool, size: f64, width: Option<f64>) -> Block {
    let lines: Vec<_> = parse(text, markdown)
        .into_iter()
        .flat_map(|line| match width {
            Some(width) => wrap(line, width, size),
            None => vec![line],
        })
        .map(|line| {
            let size = size * scale(line.kind);
            let width = line.indent * size
                + line
                    .spans
                    .iter()
                    .map(|s| text_width(&s.text, s.size.unwrap_or(size)))
                    .sum::<f64>();
            let tall = line
                .spans
                .iter()
                .map(|s| s.size.unwrap_or(size))
                .reduce(f64::max)
                .unwrap_or(size);
            let height = if line.kind == Kind::Rule {
                size * 0.8
            } else {
                tall * LINE_HEIGHT
            };
            Laid {
                line,
                size,
                tall,
                width,
                height,
            }
        })
        .collect();
    Block {
        width: lines.iter().map(|l| l.width).fold(0., f64::max),
        height: lines.iter().map(|l| l.height).sum(),
        lines,
    }
}
impl Block {
    /// 行頭の記号を除いて、すべての文字に下線を引く。
    fn underlined(mut self, on: bool) -> Self {
        for s in self.lines.iter_mut().flat_map(|l| &mut l.line.spans) {
            s.underline |= on && !s.marker;
        }
        self
    }
    /// `area` の中で `anchor` に揃えたときの塊の範囲。
    pub fn rect(&self, area: Rect, anchor: Anchor, pad: f64) -> Rect {
        let x = match anchor.horizontal() {
            -1 => area.x + pad,
            0 => area.x + area.w / 2. - self.width / 2.,
            _ => area.x + area.w - pad - self.width,
        };
        let y = match anchor.vertical() {
            -1 => area.y + pad,
            0 => area.y + area.h / 2. - self.height / 2.,
            _ => area.y + area.h - pad - self.height,
        };
        Rect {
            x,
            y,
            w: self.width,
            h: self.height,
        }
    }
}

/// 図形の文字の置き方。
#[derive(Clone, Debug)]
pub struct Placement {
    pub block: Block,
    /// 文字を揃える範囲。
    pub area: Rect,
    pub anchor: Anchor,
    pub pad: f64,
    /// アイコンの画像を描く範囲（アイコン以外は `None`）。
    pub image: Option<Rect>,
    /// 文字を `area` の中心を軸に反時計回りに 90° 回す（`area` は回す前の範囲）。
    pub vertical: bool,
}
impl Placement {
    pub fn rect(&self) -> Rect {
        let r = self.block.rect(self.area, self.anchor, self.pad);
        if !self.vertical {
            return r;
        }
        let c = self.area.center();
        Rect {
            x: c.x + (r.y - c.y),
            y: c.y - (r.x + r.w - c.x),
            w: r.h,
            h: r.w,
        }
    }
}
/// 実際に使う位置（既定を図形ごとの位置にする）。
pub fn position(n: &Node) -> LabelPosition {
    match (n.text.position, n.shape) {
        (_, Shape::Text) => LabelPosition::Center,
        (LabelPosition::Auto, Shape::Icon) if !n.style.outline => LabelPosition::Bottom,
        (LabelPosition::Auto, _) => LabelPosition::Center,
        (p, _) => p,
    }
}
/// 文字を図形の外に置くか（当たり判定に文字の範囲を足す）。
pub fn outside(n: &Node) -> bool {
    match position(n) {
        LabelPosition::Center => false,
        LabelPosition::Left | LabelPosition::Right => true,
        _ => n.shape != Shape::Icon || n.style.outline,
    }
}
fn anchor_of(h: i8, v: i8) -> Anchor {
    ANCHORS[((v + 1) * 3 + h + 1) as usize].0
}
/// 図形の文字の配置。外側の文字は大きさに合わせて図形から一定の間隔を空け、
/// アイコンの名前は名前の大きさに合わせて画像を縮め、重ならないようにする。
pub fn placement(n: &Node) -> Placement {
    let r = n.rect;
    let [left, top, right, bottom] = n.style.padding;
    let width = n.style.wrap.then(|| {
        let inner = position(n) == LabelPosition::Center;
        let area = shapes::node_geometry(n)
            .filter(|_| inner)
            .map_or(r, |g| g.text_rect(r));
        let width = if inner && n.style.vertical {
            area.h
        } else {
            area.w
        };
        width - 4. - if inner { left + right } else { 0. }
    });
    let block =
        layout_within(&n.label, n.text.markdown, n.font_size, width).underlined(n.style.underline);
    let anchor = n.text.anchor;
    let pad_for = |a: Anchor| {
        if a.horizontal() != 0 || a.vertical() != 0 {
            4.
        } else {
            0.
        }
    };
    if n.shape == Shape::Icon && !n.style.outline {
        let band_h = (block.height + 4.).max(ICON_BAND);
        let band_w = (block.width + 8.).max(ICON_BAND);
        // 名前の欄が大きいときは画像を縮め、それでも足りなければ欄を図形の外へ伸ばす
        let fit_h = (r.h - band_h).max(8.);
        let (area, image, anchor) = match position(n) {
            LabelPosition::Top => {
                let image = Rect {
                    y: r.y + r.h - fit_h,
                    h: fit_h,
                    ..r
                };
                (
                    Rect {
                        y: image.y - band_h,
                        h: band_h,
                        ..r
                    },
                    image,
                    anchor_of(anchor.horizontal(), 0),
                )
            }
            // 左右の文字は画像を縮めず図形の外に置く（画像は名前の欄なしの全体）
            LabelPosition::Left => (
                Rect {
                    x: r.x - GAP - band_w,
                    w: band_w,
                    ..r
                },
                r,
                anchor_of(1, anchor.vertical()),
            ),
            LabelPosition::Right => (
                Rect {
                    x: r.x + r.w + GAP,
                    w: band_w,
                    ..r
                },
                r,
                anchor_of(-1, anchor.vertical()),
            ),
            LabelPosition::Center => (r, r, anchor),
            _ => {
                let image = Rect { h: fit_h, ..r };
                (
                    Rect {
                        y: image.y + image.h,
                        h: band_h,
                        ..r
                    },
                    image,
                    anchor_of(anchor.horizontal(), 0),
                )
            }
        };
        return Placement {
            pad: pad_for(anchor),
            block,
            area,
            anchor,
            image: Some(image),
            vertical: false,
        };
    }
    let outer = shapes::visual_rect(n);
    let (area, anchor, pad) = match position(n) {
        LabelPosition::Bottom => (
            Rect {
                x: r.x,
                y: outer.y + outer.h + GAP,
                w: r.w,
                h: block.height,
            },
            anchor_of(anchor.horizontal(), -1),
            0.,
        ),
        LabelPosition::Top => (
            Rect {
                x: r.x,
                y: outer.y - GAP - block.height,
                w: r.w,
                h: block.height,
            },
            anchor_of(anchor.horizontal(), 1),
            0.,
        ),
        LabelPosition::Left => (
            Rect {
                x: outer.x - GAP - block.width,
                y: r.y,
                w: block.width,
                h: r.h,
            },
            anchor_of(1, anchor.vertical()),
            0.,
        ),
        LabelPosition::Right => (
            Rect {
                x: outer.x + outer.w + GAP,
                y: r.y,
                w: block.width,
                h: r.h,
            },
            anchor_of(-1, anchor.vertical()),
            0.,
        ),
        _ => {
            let area = shapes::node_geometry(n).map_or(r, |g| g.text_rect(r));
            (area, anchor, pad_for(anchor))
        }
    };
    // 縦向きの文字は、縦横を入れ替えた範囲に並べてから回す
    let vertical = n.style.vertical && position(n) == LabelPosition::Center;
    let area = if vertical {
        let c = area.center();
        Rect {
            x: c.x - area.h / 2.,
            y: c.y - area.w / 2.,
            w: area.h,
            h: area.w,
        }
    } else {
        area
    };
    let area = if position(n) == LabelPosition::Center {
        Rect {
            x: area.x + left,
            y: area.y + top,
            w: area.w - left - right,
            h: area.h - top - bottom,
        }
    } else {
        area
    };
    Placement {
        block,
        area,
        anchor,
        pad,
        image: None,
        vertical,
    }
}
/// 図形の文字の範囲（回転する前の座標）。文字がなければ大きさ 0。
pub fn node_label_rect(n: &Node) -> Rect {
    if n.label.is_empty() {
        let c = n.rect.center();
        return Rect {
            x: c.x,
            y: c.y,
            w: 0.,
            h: 0.,
        };
    }
    placement(n).rect()
}
/// アイコンの画像の範囲。
pub fn icon_image_rect(n: &Node) -> Rect {
    placement(n).image.unwrap_or(n.rect)
}

fn color(c: u32) -> String {
    format!("#{:06x}", c & 0xffffff)
}
fn num(v: f64) -> String {
    let r = (v * 1000.).round() / 1000.;
    if r == 0. { "0".into() } else { format!("{r}") }
}

/// 文字を SVG にする。書式のない 1 色の文字は従来と同じ `<text>` を出す。
pub fn svg(
    s: &mut String,
    family: &str,
    block: &Block,
    area: Rect,
    anchor: Anchor,
    pad: f64,
    fill: u32,
) {
    if block.lines.iter().all(|l| l.line.spans.is_empty()) {
        return;
    }
    let bounds = block.rect(area, anchor, pad);
    let family = render::escape(family);
    let mut top = bounds.y;
    for laid in &block.lines {
        let size = laid.size;
        let line = &laid.line;
        let (x, text_anchor) = match anchor.horizontal() {
            -1 => (bounds.x + line.indent * size, "start"),
            0 => (bounds.x + bounds.w / 2., "middle"),
            _ => (bounds.x + bounds.w, "end"),
        };
        // 行の左端（背景・斜体の配置用）
        let left = match anchor.horizontal() {
            -1 => x,
            0 => x - (laid.width - line.indent * size) / 2.,
            _ => x - (laid.width - line.indent * size),
        };
        let baseline = top + laid.tall * BASELINE;
        match line.kind {
            Kind::Rule => {
                let y = top + laid.height / 2.;
                let w = bounds.w.max(size * 4.);
                let x0 = match anchor.horizontal() {
                    -1 => bounds.x,
                    0 => bounds.x + bounds.w / 2. - w / 2.,
                    _ => bounds.x + bounds.w - w,
                };
                let _ = write!(
                    s,
                    "<path d='M {} {} H {}' stroke='{}' stroke-width='1' fill='none'/>",
                    num(x0),
                    num(y),
                    num(x0 + w),
                    color(MUTED_COLOR)
                );
            }
            _ if line.spans.is_empty() => {}
            _ => {
                if line.kind == Kind::Code {
                    let _ = write!(
                        s,
                        "<rect x='{}' y='{}' width='{}' height='{}' fill='{}'/>",
                        num(left - 2.),
                        num(top),
                        num(laid.width - line.indent * size + 4.),
                        num(laid.height),
                        color(CODE_BACKGROUND)
                    );
                } else {
                    // インラインのコードの背景
                    let mut cursor = left;
                    for span in &line.spans {
                        let size = span.size.unwrap_or(size);
                        let w = text_width(&span.text, size);
                        if span.code {
                            let _ = write!(
                                s,
                                "<rect x='{}' y='{}' width='{}' height='{}' rx='2' fill='{}'/>",
                                num(cursor - 1.),
                                num(baseline - size * 0.9),
                                num(w + 2.),
                                num(size * 1.15),
                                color(CODE_BACKGROUND)
                            );
                        }
                        cursor += w;
                    }
                }
                let plain = line.spans.len() == 1
                    && line.spans[0]
                        == Span {
                            text: line.spans[0].text.clone(),
                            ..Default::default()
                        };
                if plain {
                    // 従来と同じ形
                    let _ = write!(
                        s,
                        "<text x='{}' y='{}' font-family='{family}' font-size='{size}' text-anchor='{text_anchor}' fill='{}'>{}</text>",
                        x,
                        baseline,
                        color(fill),
                        render::escape(&line.spans[0].text)
                    );
                } else if line.spans.iter().any(|sp| sp.italic) {
                    // 斜体は字形を傾けるため、断片ごとに位置を決めて描く
                    let mut cursor = left;
                    for span in &line.spans {
                        let size = span.size.unwrap_or(size);
                        let w = text_width(&span.text, size);
                        let skew = if span.italic {
                            format!(
                                " transform='translate({} {}) skewX(-12) translate({} {})'",
                                num(cursor),
                                num(baseline),
                                num(-cursor),
                                num(-baseline)
                            )
                        } else {
                            String::new()
                        };
                        let _ = write!(
                            s,
                            "<text x='{}' y='{}' font-family='{family}' font-size='{size}' text-anchor='start'{}{skew}>{}</text>",
                            num(cursor),
                            num(baseline),
                            span_attrs(span, line.kind, fill, size),
                            render::escape(&span.text)
                        );
                        cursor += w;
                    }
                } else {
                    let _ = write!(
                        s,
                        "<text x='{}' y='{}' font-family='{family}' font-size='{size}' text-anchor='{text_anchor}' fill='{}'>",
                        num(x),
                        num(baseline),
                        color(fill)
                    );
                    for span in &line.spans {
                        let _ = write!(
                            s,
                            "<tspan{}>{}</tspan>",
                            span_attrs(span, line.kind, fill, size),
                            render::escape(&span.text)
                        );
                    }
                    s.push_str("</text>");
                }
            }
        }
        top += laid.height;
    }
}
/// 断片の色・太字（輪郭で太らせる）・線。
fn span_attrs(span: &Span, kind: Kind, fill: u32, size: f64) -> String {
    let c = if span.marker && kind == Kind::Quote {
        MUTED_COLOR
    } else if span.link {
        LINK_COLOR
    } else {
        span.color.unwrap_or(fill)
    };
    let mut a = format!(" fill='{}'", color(c));
    let size = span.size.unwrap_or(size);
    if span.size.is_some() {
        let _ = write!(a, " font-size='{size}'");
    }
    if span.bold {
        let _ = write!(
            a,
            " stroke='{}' stroke-width='{}' stroke-linejoin='round'",
            color(c),
            num(size * 0.045)
        );
    }
    let decoration = match (span.link || span.underline, span.strike) {
        (true, true) => Some("underline line-through"),
        (true, false) => Some("underline"),
        (false, true) => Some("line-through"),
        _ => None,
    };
    if let Some(d) = decoration {
        let _ = write!(a, " text-decoration='{d}'");
    }
    a
}

/// 図形の文字の SVG。
pub fn node_svg(s: &mut String, family: &str, n: &Node) {
    if n.label.is_empty() {
        return;
    }
    let p = placement(n);
    if p.vertical {
        let c = p.area.center();
        let _ = write!(s, "<g transform='rotate(-90 {} {})'>", c.x, c.y);
    }
    if let Some(b) = n.style.label_background.filter(|_| !n.label.is_empty()) {
        background(s, p.block.rect(p.area, p.anchor, p.pad), b);
    }
    svg(
        s,
        font(&n.style.font, family),
        &p.block,
        p.area,
        p.anchor,
        p.pad,
        n.text.color,
    );
    if p.vertical {
        s.push_str("</g>");
    }
}
/// 文字の背景。
fn background(s: &mut String, r: Rect, fill: u32) {
    let _ = write!(
        s,
        "<rect x='{}' y='{}' width='{}' height='{}' fill='{}'/>",
        num(r.x - 1.),
        num(r.y),
        num(r.w + 2.),
        num(r.h),
        color(fill)
    );
}
fn font<'a>(own: &'a str, document: &'a str) -> &'a str {
    if own.is_empty() { document } else { own }
}
/// 接続線の文字 1 つ（文字の塊・中心・背景・色）。
struct Placed {
    block: Block,
    center: Point,
    background: Option<u32>,
    color: u32,
}
impl Placed {
    fn rect(&self) -> Rect {
        Rect {
            x: self.center.x - self.block.width / 2.,
            y: self.center.y - self.block.height / 2.,
            w: self.block.width,
            h: self.block.height,
        }
    }
}
fn placed(c: &Connector, points: &[Point]) -> Vec<Placed> {
    if points.len() < 2 {
        return vec![];
    }
    let mut out = vec![];
    if !c.label.is_empty() {
        out.push(Placed {
            block: layout(&c.label, c.text.markdown, c.style.label_size)
                .underlined(c.style.underline),
            center: c.style.label_place.map_or_else(
                || connector_area(connector_anchor(points)).center(),
                |p| p.point(points),
            ),
            background: c.style.label_background,
            color: c.text.color,
        });
    }
    out.extend(c.style.labels.iter().map(|l| Placed {
        block: layout(&l.text, l.markdown, l.size),
        center: l.place.point(points),
        background: l.background,
        color: l.color,
    }));
    out
}
/// 位置を決めて置いた線の文字の範囲（当たり判定と図の範囲に使う）。
pub fn placed_rects(c: &Connector, points: &[Point]) -> Vec<Rect> {
    let skip = usize::from(!c.label.is_empty() && c.style.label_place.is_none());
    placed(c, points)
        .iter()
        .skip(skip)
        .map(Placed::rect)
        .collect()
}
/// 接続線の文字の SVG と、それぞれの中心（SVG は中心を原点に書く）。
pub fn connector_svgs(family: &str, c: &Connector, points: &[Point]) -> Vec<(String, Point)> {
    placed(c, points)
        .into_iter()
        .map(|p| {
            let mut s = String::new();
            let center = p.center;
            let r = Placed {
                center: Point::default(),
                ..p
            };
            let area = r.rect();
            if let Some(b) = r.background {
                background(&mut s, area, b);
            }
            let family = font(&c.style.font, family);
            svg(&mut s, family, &r.block, area, Anchor::Center, 0., r.color);
            (s, center)
        })
        .collect()
}
/// 接続線の文字を置く、経路の中ほどの点。折れない線は中点、折れる線は中ほどの頂点。
pub fn connector_anchor(points: &[Point]) -> Point {
    match points {
        [a, b] => Point::new((a.x + b.x) / 2., (a.y + b.y) / 2.),
        _ => points.get(points.len() / 2).copied().unwrap_or_default(),
    }
}
/// 接続線の文字を中央に揃える範囲（従来の位置: 中ほどの点の 18 DIP 上）。
pub fn connector_area(at: Point) -> Rect {
    Rect {
        x: at.x - 80.,
        y: at.y - 30.,
        w: 160.,
        h: 24.,
    }
}

/// Markdown を HTML にする（draw.io の書き出し用）。
pub fn html(text: &str, markdown: bool) -> String {
    let lines = parse(text, markdown);
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push_str("<br>");
        }
        let (open, close) = match line.kind {
            Kind::Heading(1) => ("<b><font style=\"font-size:160%\">", "</font></b>"),
            Kind::Heading(2) => ("<b><font style=\"font-size:135%\">", "</font></b>"),
            Kind::Heading(3) => ("<b><font style=\"font-size:115%\">", "</font></b>"),
            Kind::Code => ("<code>", "</code>"),
            _ => ("", ""),
        };
        if line.kind == Kind::Rule {
            out.push_str("<hr>");
            continue;
        }
        out.push_str(open);
        if line.indent > 0. {
            for _ in 0..(line.indent * 2.) as usize {
                out.push_str("&nbsp;");
            }
        }
        for span in &line.spans {
            let mut t = html_escape(&span.text);
            if span.code && line.kind != Kind::Code {
                t = format!("<code>{t}</code>");
            }
            if span.italic {
                t = format!("<i>{t}</i>");
            }
            if span.bold && !matches!(line.kind, Kind::Heading(_)) {
                t = format!("<b>{t}</b>");
            }
            if span.strike {
                t = format!("<s>{t}</s>");
            }
            if span.link || span.underline {
                t = format!("<u>{t}</u>");
            }
            if span.color.is_some() || span.size.is_some() {
                let mut css = String::new();
                if let Some(c) = span.color {
                    let _ = write!(css, "color:{};", color(c));
                }
                if let Some(v) = span.size {
                    let _ = write!(css, "font-size:{}px;", num(v));
                }
                t = format!("<font style=\"{css}\">{t}</font>");
            }
            out.push_str(&t);
        }
        out.push_str(close);
    }
    out
}
fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace(' ', "&nbsp;")
}

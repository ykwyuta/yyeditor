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

/// 行の中の強調・コード・取り消し線・リンク。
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
pub fn layout(text: &str, markdown: bool, size: f64) -> Block {
    let lines: Vec<_> = parse(text, markdown)
        .into_iter()
        .map(|line| {
            let size = size
                * match line.kind {
                    Kind::Heading(1) => 1.6,
                    Kind::Heading(2) => 1.35,
                    Kind::Heading(3) => 1.15,
                    _ => 1.,
                };
            let width = line.indent * size
                + line
                    .spans
                    .iter()
                    .map(|s| text_width(&s.text, size))
                    .sum::<f64>();
            let height = if line.kind == Kind::Rule {
                size * 0.8
            } else {
                size * LINE_HEIGHT
            };
            Laid {
                line,
                size,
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
}
impl Placement {
    pub fn rect(&self) -> Rect {
        self.block.rect(self.area, self.anchor, self.pad)
    }
}
/// 実際に使う位置（既定を図形ごとの位置にする）。
pub fn position(n: &Node) -> LabelPosition {
    match (n.text.position, n.shape) {
        (_, Shape::Text) => LabelPosition::Center,
        (LabelPosition::Auto, Shape::Icon) => LabelPosition::Bottom,
        (LabelPosition::Auto, _) => LabelPosition::Center,
        (p, _) => p,
    }
}
/// 文字を図形の外に置くか（当たり判定に文字の範囲を足す）。
pub fn outside(n: &Node) -> bool {
    match position(n) {
        LabelPosition::Center => false,
        LabelPosition::Left | LabelPosition::Right => true,
        _ => n.shape != Shape::Icon,
    }
}
fn anchor_of(h: i8, v: i8) -> Anchor {
    ANCHORS[((v + 1) * 3 + h + 1) as usize].0
}
/// 図形の文字の配置。外側の文字は大きさに合わせて図形から一定の間隔を空け、
/// アイコンの名前は名前の大きさに合わせて画像を縮め、重ならないようにする。
pub fn placement(n: &Node) -> Placement {
    let block = layout(&n.label, n.text.markdown, n.font_size);
    let r = n.rect;
    let anchor = n.text.anchor;
    let pad_for = |a: Anchor| {
        if a.horizontal() != 0 || a.vertical() != 0 {
            4.
        } else {
            0.
        }
    };
    if n.shape == Shape::Icon {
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
    Placement {
        block,
        area,
        anchor,
        pad,
        image: None,
    }
}
/// 図形の文字の範囲（文書の座標）。文字がなければ大きさ 0。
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
        let baseline = top + size * BASELINE;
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
                        let w = text_width(&span.text, size);
                        if span.code {
                            let _ = write!(
                                s,
                                "<rect x='{}' y='{}' width='{}' height='{}' rx='2' fill='{}'/>",
                                num(cursor - 1.),
                                num(top + size * 0.1),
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
        fill
    };
    let mut a = format!(" fill='{}'", color(c));
    if span.bold {
        let _ = write!(
            a,
            " stroke='{}' stroke-width='{}' stroke-linejoin='round'",
            color(c),
            num(size * 0.045)
        );
    }
    let decoration = match (span.link, span.strike) {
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
    svg(s, family, &p.block, p.area, p.anchor, p.pad, n.text.color);
}
/// 接続線の文字の SVG（`anchor` は経路の中ほどの点）。
pub fn connector_svg(s: &mut String, family: &str, c: &Connector, at: Point) {
    if c.label.is_empty() {
        return;
    }
    let block = layout(&c.label, c.text.markdown, 14.);
    svg(
        s,
        family,
        &block,
        connector_area(at),
        Anchor::Center,
        0.,
        c.text.color,
    );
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
            if span.link {
                t = format!("<u>{t}</u>");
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

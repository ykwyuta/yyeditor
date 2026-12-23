//! draw.io の文字（平文・HTML）を yydraw の文字（平文・Markdown）に直す。
use crate::label::{self, Kind, Span};

/// Markdown にするか調べる文字の長さの上限（超えるものは平文にする）。
const MARKDOWN_LIMIT: usize = 4096;
/// HTML のタグの入れ子の上限（超える分の書式は無視する）。
const DEPTH: usize = 256;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub spans: Vec<Span>,
    /// 見出しの段階（0 は見出しでない）。
    pub heading: u8,
    pub rule: bool,
}
impl Line {
    fn plain(text: &str, style: &Span) -> Self {
        let mut line = Self::default();
        line.push(text, style);
        line
    }
    fn push(&mut self, text: &str, style: &Span) {
        if text.is_empty() {
            return;
        }
        if let Some(last) = self.spans.last_mut()
            && same_style(last, style)
        {
            last.text.push_str(text);
        } else {
            self.spans.push(Span {
                text: text.to_owned(),
                ..style.clone()
            });
        }
    }
    fn is_empty(&self) -> bool {
        self.spans.is_empty() && !self.rule
    }
    fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }
}
fn same_style(a: &Span, b: &Span) -> bool {
    a.bold == b.bold
        && a.italic == b.italic
        && a.code == b.code
        && a.strike == b.strike
        && a.underline == b.underline
        && a.color == b.color
        && a.size == b.size
}

/// 平文の行。`font_style` は draw.io の fontStyle（1 太字・2 斜体・8 取り消し線）。
pub fn plain(text: &str, font_style: u32) -> Vec<Line> {
    let style = font(font_style);
    text.lines().map(|l| Line::plain(l, &style)).collect()
}
fn font(bits: u32) -> Span {
    Span {
        bold: bits & 1 != 0,
        italic: bits & 2 != 0,
        strike: bits & 8 != 0,
        ..Default::default()
    }
}

#[derive(Clone, Default)]
struct State {
    style: Span,
    heading: u8,
    skip: bool,
}
/// HTML の文字を行に分ける。知らないタグは中の文字だけを残す。
pub fn html(source: &str, font_style: u32) -> Vec<Line> {
    let mut lines: Vec<Line> = vec![];
    let mut current = Line::default();
    let mut state = State {
        style: font(font_style),
        ..Default::default()
    };
    let mut stack: Vec<(String, State)> = vec![];
    let mut lists: Vec<Option<u32>> = vec![];
    // <hr> の直後の <br> は区切り線の行の終わりとみなす
    let mut after_rule = false;
    let mut rest = source;
    while !rest.is_empty() {
        let tag = rest.strip_prefix('<').filter(|r| {
            r.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'))
        });
        let Some(tag) = tag else {
            let skip = usize::from(rest.starts_with('<'));
            let end = rest[skip..].find('<').map_or(rest.len(), |i| i + skip);
            if !state.skip {
                text(&rest[..end], &state, &mut current, &mut lines);
                after_rule &= current.is_empty();
            }
            rest = &rest[end..];
            continue;
        };
        if let Some(comment) = tag.strip_prefix("!--") {
            rest = comment.find("-->").map_or("", |i| &comment[i + 3..]);
            continue;
        }
        let Some(end) = tag_end(tag) else {
            text(rest, &state, &mut current, &mut lines);
            break;
        };
        let body = &tag[..end];
        rest = &tag[end + 1..];
        let closing = body.starts_with('/');
        let name: String = body
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        let mut finish = |current: &mut Line| {
            if !current.is_empty() {
                lines.push(std::mem::take(current));
            }
        };
        if name == "br" {
            if !std::mem::take(&mut after_rule) {
                lines.push(std::mem::take(&mut current));
            }
            continue;
        }
        if name == "hr" {
            finish(&mut current);
            lines.push(Line {
                rule: true,
                ..Default::default()
            });
            after_rule = true;
            continue;
        }
        if matches!(
            name.as_str(),
            "div" | "p" | "li" | "ul" | "ol" | "table" | "tr" | "blockquote" | "pre" | "section"
        ) || heading(&name) > 0
        {
            finish(&mut current);
        }
        if closing {
            match name.as_str() {
                "ul" | "ol" => {
                    lists.pop();
                }
                "td" | "th" => current.push(" ", &state.style),
                _ => {}
            }
            if let Some(i) = stack.iter().rposition(|(n, _)| *n == name) {
                state = stack.swap_remove(i).1;
                stack.truncate(i);
            }
            continue;
        }
        match name.as_str() {
            "ul" if lists.len() < DEPTH => lists.push(None),
            "ol" if lists.len() < DEPTH => lists.push(Some(0)),
            "li" => match lists.last_mut() {
                Some(Some(n)) => {
                    *n += 1;
                    let marker = format!("{n}. ");
                    current.push(&marker, &state.style);
                }
                _ => current.push("• ", &state.style),
            },
            _ => {}
        }
        if body.ends_with('/')
            || matches!(
                name.as_str(),
                "img" | "input" | "meta" | "link" | "col" | "wbr" | "area" | "base"
            )
            || name.is_empty()
            || stack.len() >= DEPTH
        {
            continue;
        }
        stack.push((name.clone(), state.clone()));
        match name.as_str() {
            "b" | "strong" | "th" => state.style.bold = true,
            "i" | "em" => state.style.italic = true,
            "s" | "strike" | "del" => state.style.strike = true,
            "u" | "ins" => state.style.underline = true,
            "code" => state.style.code = true,
            "font" => font_tag(body, &mut state.style),
            "script" | "style" | "head" | "title" => state.skip = true,
            n => {
                if heading(n) > 0 {
                    state.heading = heading(n);
                }
            }
        }
        css(body, &mut state);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}
fn heading(tag: &str) -> u8 {
    match tag.as_bytes() {
        [b'h', n @ b'1'..=b'6'] => n - b'0',
        _ => 0,
    }
}
/// 引用符の中の `>` を飛ばして、タグの終わりを探す。
fn tag_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    for (i, b) in tag.bytes().enumerate() {
        match quote {
            Some(q) if q == b => quote = None,
            Some(_) => {}
            None if matches!(b, b'"' | b'\'') => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
    }
    None
}
fn css(tag: &str, state: &mut State) {
    let lower: String = tag
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let value = |key: &str| {
        lower
            .find(key)
            .map(|i| &lower[i + key.len()..])
            .map(|v| &v[..v.find([';', '"', '\'']).unwrap_or(v.len())])
    };
    if let Some(v) = value("font-weight:") {
        state.style.bold = v == "bold" || v == "bolder" || v.parse().is_ok_and(|n: u32| n >= 600);
    }
    if let Some(v) = value("font-style:") {
        state.style.italic = v == "italic" || v == "oblique";
    }
    if let Some(v) = value("text-decoration:") {
        state.style.strike |= v.contains("line-through");
        state.style.underline |= v.contains("underline");
    }
    // `background-color:` と区別する
    for start in [";color:", "\"color:", "'color:"] {
        if let Some(c) = value(start).and_then(crate::drawio_import::color) {
            state.style.color = c;
        }
    }
    if let Some(v) = value("font-size:")
        && let Some(px) = (v.strip_suffix("px").and_then(|v| v.parse::<f64>().ok()))
            .or_else(|| Some(v.strip_suffix("pt")?.parse::<f64>().ok()? * 4. / 3.))
            .filter(|v| (4.0..=512.).contains(v))
    {
        state.style.size = Some((px * 100.).round() / 100.);
    }
    match value("font-size:") {
        Some("160%") => state.heading = 1,
        Some("135%") => state.heading = 2,
        Some("115%") => state.heading = 3,
        _ => {}
    }
}
/// 古い `<font color size>` の属性。
fn font_tag(body: &str, style: &mut Span) {
    let lower = body.to_ascii_lowercase();
    let value = |key: &str| {
        let rest = &lower[lower.find(key)? + key.len()..];
        let rest = rest.trim_start_matches(['"', '\'']);
        Some(&rest[..rest.find(['"', '\'', ' ']).unwrap_or(rest.len())])
    };
    if let Some(c) = value(" color=").and_then(crate::drawio_import::color) {
        style.color = c;
    }
    let sizes = [10., 13., 16., 18., 24., 32., 48.];
    if let Some(n) = value(" size=").and_then(|v| v.parse::<usize>().ok())
        && let Some(size) = n.checked_sub(1).and_then(|n| sizes.get(n))
    {
        style.size = Some(*size);
    }
}
fn text(source: &str, state: &State, current: &mut Line, lines: &mut Vec<Line>) {
    // draw.io は HTML の文字の改行も <br> とみなす
    for (i, part) in source.split('\n').enumerate() {
        if i > 0 && !current.is_empty() {
            lines.push(std::mem::take(current));
        }
        let mut out = String::with_capacity(part.len());
        let mut space = current.spans.last().is_none_or(|s| s.text.ends_with(' '));
        let mut rest = part;
        while let Some(c) = rest.chars().next() {
            if c == '&'
                && let Some((decoded, length)) = entity(rest)
            {
                out.push(decoded);
                space = false;
                rest = &rest[length..];
                continue;
            }
            rest = &rest[c.len_utf8()..];
            if c.is_ascii_whitespace() {
                if !space {
                    out.push(' ');
                }
                space = true;
            } else if !c.is_control() {
                out.push(if c == '\u{a0}' { ' ' } else { c });
                space = false;
            }
        }
        if !out.is_empty() {
            if current.is_empty() {
                current.heading = state.heading;
            }
            current.push(&out, &state.style);
        }
    }
}
fn entity(s: &str) -> Option<(char, usize)> {
    let end = s.bytes().take(12).position(|b| b == b';')?;
    let name = &s[1..end];
    let c = if let Some(n) = name.strip_prefix('#') {
        let code = match n.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => n.parse().ok()?,
        };
        match char::from_u32(code)? {
            '\u{a0}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        }
    } else {
        match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "nbsp" | "ensp" | "emsp" | "thinsp" => ' ',
            "copy" => '©',
            "reg" => '®',
            "trade" => '™',
            "hellip" => '…',
            "mdash" => '—',
            "ndash" => '–',
            "larr" => '←',
            "uarr" => '↑',
            "rarr" => '→',
            "darr" => '↓',
            "harr" => '↔',
            "times" => '×',
            "divide" => '÷',
            "plusmn" => '±',
            "ne" => '≠',
            "le" => '≤',
            "ge" => '≥',
            "middot" => '·',
            "bull" => '•',
            "deg" => '°',
            "yen" => '¥',
            "euro" => '€',
            "laquo" => '«',
            "raquo" => '»',
            "lsquo" => '‘',
            "rsquo" => '’',
            "ldquo" => '“',
            "rdquo" => '”',
            _ => return None,
        }
    };
    Some((c, end + 1))
}

/// 文字と、Markdown として表示するか。Markdown にしても同じ表示にならないときは平文にする。
pub fn finish(lines: &[Line]) -> (String, bool) {
    let plain = lines.iter().map(Line::text).collect::<Vec<_>>().join("\n");
    if plain.len() <= MARKDOWN_LIMIT {
        for escape in [false, true] {
            let text = markdown(lines, escape);
            if verify(&text, lines) {
                return (text, true);
            }
        }
    }
    (plain, false)
}
/// 書式のない文字のまま使えるか（Markdown と解釈しても同じ表示になるか）。
pub fn is_literal(text: &str) -> bool {
    text.len() <= MARKDOWN_LIMIT && label::parse(text, true) == label::parse(text, false)
}
fn markdown(lines: &[Line], escape: bool) -> String {
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if line.rule {
            out.push_str("---");
            continue;
        }
        if line.heading > 0 {
            out.push_str(&"#".repeat(usize::from(line.heading)));
            out.push(' ');
        }
        for (j, span) in line.spans.iter().enumerate() {
            let mut text = span.text.as_str();
            if j == 0 && line.heading == 0 {
                // 書き出しで記号にした箇条書き・引用を戻す
                let trimmed = text.trim_start_matches(' ');
                let spaces = (text.len() - trimmed.len()) / 3 * 2;
                for (marker, source) in [
                    ("│ ", "> "),
                    ("• ", "- "),
                    ("☐ ", "- [ ] "),
                    ("☑ ", "- [x] "),
                ] {
                    if let Some(rest) = trimmed.strip_prefix(marker) {
                        out.push_str(&" ".repeat(spaces));
                        out.push_str(source);
                        text = rest;
                        break;
                    }
                }
            }
            if text.is_empty() {
                continue;
            }
            let bold = span.bold && line.heading == 0;
            let marks = [(bold, "**"), (span.italic, "*"), (span.strike, "~~")];
            let mut font = String::new();
            if let Some(c) = span.color {
                font.push_str(&format!(" color=\"#{c:06x}\""));
            }
            if let Some(v) = span.size {
                font.push_str(&format!(" size=\"{v}\""));
            }
            if !font.is_empty() {
                out.push_str(&format!("<font{font}>"));
            }
            if span.underline {
                out.push_str("<u>");
            }
            for (_, m) in marks.iter().filter(|m| m.0) {
                out.push_str(m);
            }
            if span.code {
                out.push('`');
                out.push_str(text);
                out.push('`');
            } else if escape {
                for c in text.chars() {
                    if "\\`*_~[]#<>+-.)".contains(c) {
                        out.push('\\');
                    }
                    out.push(c);
                }
            } else {
                out.push_str(text);
            }
            for (_, m) in marks.iter().rev().filter(|m| m.0) {
                out.push_str(m);
            }
            if span.underline {
                out.push_str("</u>");
            }
            if !font.is_empty() {
                out.push_str("</font>");
            }
        }
    }
    out
}
/// Markdown を解釈した結果が、元の行と同じ文字・書式になるか。
fn verify(text: &str, lines: &[Line]) -> bool {
    type Look = ([bool; 5], Option<u32>, Option<u64>);
    type Flat = Vec<(char, Look)>;
    let flat = |spans: &[Span], heading: bool| -> Flat {
        let chars: Flat = spans
            .iter()
            .flat_map(|s| {
                let style = (
                    [s.bold || heading, s.italic, s.strike, s.code, s.underline],
                    s.color,
                    s.size.map(f64::to_bits),
                );
                s.text.chars().map(move |c| (c, style))
            })
            .collect();
        let blank = |c: &(char, Look)| c.0 == ' ';
        let start = chars.iter().take_while(|c| blank(c)).count();
        let end = chars.iter().rev().take_while(|c| blank(c)).count();
        // 空白の書式は見た目に影響しない
        chars[start..chars.len().saturating_sub(end).max(start)]
            .iter()
            .map(|&(c, s)| (c, if c == ' ' { Look::default() } else { s }))
            .collect()
    };
    let expected: Vec<_> = lines
        .iter()
        .map(|l| (l.rule, l.heading, flat(&l.spans, l.heading > 0)))
        .collect();
    let actual: Vec<_> = label::parse(text, true)
        .iter()
        .map(|l| {
            let heading = match l.kind {
                Kind::Heading(n) => n,
                _ => 0,
            };
            (l.kind == Kind::Rule, heading, flat(&l.spans, heading > 0))
        })
        .collect();
    let blank = |l: &(bool, u8, Flat)| !l.0 && l.2.is_empty();
    let trim = |v: &[(bool, u8, Flat)]| v.len() - v.iter().rev().take_while(|l| blank(l)).count();
    expected[..trim(&expected)] == actual[..trim(&actual)]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn convert(s: &str) -> (String, bool) {
        finish(&html(s, 0))
    }
    #[test]
    fn html_becomes_markdown_or_plain_text() {
        for (source, expected) in [
            ("<b>API</b> server", "**API** server"),
            ("a<br>b<div>c</div><div><br></div>d", "a\nb\nc\n\nd"),
            ("1 &lt; 2 &amp;&nbsp;x", "1 < 2 & x"),
            ("<ul><li>x</li><li>y</li></ul>", "- x\n- y"),
            ("<ol><li>x</li><li>y</li></ol>", "1. x\n2. y"),
            ("<h2>T</h2>body", "## T\nbody"),
            (
                "<span style=\"font-weight: 700; color: red\">z</span>",
                "<font color=\"#ff0000\">**z**</font>",
            ),
            ("a <script>alert(1)</script>b", "a b"),
            ("2 < 3 <unknown a='>'>k</unknown>", "2 < 3 k"),
            ("snake_case_name", "snake_case_name"),
        ] {
            assert_eq!(convert(source), (expected.into(), true), "{source}");
        }
        // Markdown の記号は文字のまま表示されるようにする
        for source in ["**x**", "# x", "- x", "1. x", "`x`", "---", "[a](b)"] {
            let (text, md) = convert(source);
            let shown: String = label::parse(&text, md)
                .iter()
                .flat_map(|l| l.spans.iter().map(|s| s.text.clone()))
                .collect();
            assert!(shown == source || source == "1. x", "{source}: {text}");
        }
    }
    #[test]
    fn broken_html_never_panics() {
        for s in [
            "<",
            "<b",
            "<!--",
            "&",
            "&#xffffffff;",
            "</b></b>",
            "<b a=\"",
            "&あ;",
            "<あ>",
            "a\n\nb",
        ] {
            convert(s);
        }
        convert(&"<b>".repeat(5000));
    }
    #[test]
    fn exported_markdown_returns() {
        for source in [
            "# 見出し\n本文 **太字** と *斜体*",
            "- a\n  - b\n- [x] c",
            "> 引用\n---\n1. 番号",
            "~~消~~ `code`",
        ] {
            let (text, md) = convert(&label::html(source, true));
            assert!(md);
            assert_eq!(text, source);
        }
    }
    #[test]
    fn partial_colors_sizes_and_underlines_are_kept() {
        for (source, expected) in [
            ("<u>a</u> b", "<u>a</u> b"),
            (
                "x <font color=\"#FF0000\">y</font>",
                "x <font color=\"#ff0000\">y</font>",
            ),
            (
                "<span style=\"font-size: 18px; color: rgb(0, 0, 255);\"><b>z</b></span>",
                "<font color=\"#0000ff\" size=\"18\">**z**</font>",
            ),
            ("&lt;u&gt;a&lt;/u&gt;", "\\<u\\>a\\</u\\>"),
        ] {
            let (text, md) = convert(source);
            assert_eq!((text.as_str(), md), (expected, true), "{source}");
            // 書き出した HTML からも同じ文字に戻る
            assert_eq!(convert(&label::html(&text, true)).0, text);
        }
    }
}

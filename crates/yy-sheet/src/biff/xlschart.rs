//! `.xls` のグラフ。記録の入れ子を読み、`.xlsx` のグラフの XML にする。

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::xls::{Book, font_at, record, string};
use super::xlslook::Look;
use super::{RELS, Rd, error, pick, text};
use crate::xlsx::xml::{Elem, Num, esc};

const C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const DEPTH: usize = 32;
const MAX_RECORDS: usize = 1_000_000;

/// 新しい形式で残してある XML の、一番外の要素の中身。
fn inner(b: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(b).ok()?;
    let s = &s[s.find("<a:")?..];
    let open = s.find('>')?;
    // 壊れたものを混ぜると、グラフ全体が読めなくなる
    Elem::parse(s.trim_end().as_bytes()).ok()?;
    if s[..open].ends_with('/') {
        return Some(String::new());
    }
    s.get(open + 1..s.rfind("</a:")?).map(str::to_owned)
}

/// 決まった色の番号の表の色。
pub(super) fn palette(i: u32) -> [u8; 3] {
    let c = crate::xlsx::styles::indexed(i);
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// 記録と、その中の記録。
struct Node<'a> {
    id: u16,
    data: &'a [u8],
    kids: Vec<Node<'a>>,
}

impl<'a> Node<'a> {
    fn kid(&self, id: u16) -> Option<&Node<'a>> {
        self.kids.iter().find(|k| k.id == id)
    }

    fn all(&self, id: u16) -> impl Iterator<Item = &Node<'a>> {
        self.kids.iter().filter(move |k| k.id == id)
    }

    fn u16(&self, at: usize) -> Option<u16> {
        Rd(self.data.get(at..)?).u16()
    }

    /// 新しい形式の書式（`0x8A4`）。`part` は、対象の中のどれか。空なら自動。
    fn skin(&self, part: u8) -> Option<String> {
        let k = (self.all(0x8A4)).find(|k| k.data.get(12) == Some(&part))?;
        let n = k.u32(20)? as usize;
        if n == 0 {
            return Some(String::new());
        }
        inner(k.data.get(24..)?.get(..n)?)
    }

    /// 新しい形式の文字の書式（`0x8A5`）か、文字ごとの書式（`0x8A6`）。
    fn dress(&self, id: u16) -> Option<String> {
        let k = self.kid(id)?;
        let n = k.u32(16)? as usize;
        if n == 0 {
            return Some(String::new());
        }
        inner(k.data.get(20..)?.get(..n)?)
    }

    fn u32(&self, at: usize) -> Option<u32> {
        Rd(self.data.get(at..)?).u32()
    }
}

/// `at` の始まりの記録から、終わりまでを読む。
fn tree(b: &[u8], at: usize) -> (Node<'_>, usize) {
    let mut stack = vec![Node {
        id: 0,
        data: &[],
        kids: Vec::new(),
    }];
    let mut at = at;
    let mut skip = 0usize;
    let mut n = 0;
    while let Some((id, data, next)) = record(b, at) {
        at = next;
        n += 1;
        match id {
            0x0A => break,
            _ if n > MAX_RECORDS => break,
            0x1033 => {
                // 直前の記録の中に入る
                let top = stack.last_mut().and_then(|s| s.kids.pop());
                match top {
                    Some(k) if stack.len() < DEPTH => stack.push(k),
                    top => {
                        if let (Some(k), Some(s)) = (top, stack.last_mut()) {
                            s.kids.push(k);
                        }
                        skip += 1;
                    }
                }
            }
            0x1034 if skip > 0 => skip -= 1,
            0x1034 if stack.len() > 1 => {
                if let Some(k) = stack.pop()
                    && let Some(s) = stack.last_mut()
                {
                    s.kids.push(k);
                }
            }
            0x1034 => {}
            _ => {
                if let Some(s) = stack.last_mut() {
                    s.kids.push(Node {
                        id,
                        data,
                        kids: Vec::new(),
                    });
                }
            }
        }
    }
    while stack.len() > 1 {
        if let Some(k) = stack.pop()
            && let Some(s) = stack.last_mut()
        {
            s.kids.push(k);
        }
    }
    let root = stack.pop().unwrap_or(Node {
        id: 0,
        data: &[],
        kids: Vec::new(),
    });
    (root, at)
}

/// 控えの値（種類・系列ごとの、点の番号と値）。
type Cache = BTreeMap<(u16, u16), Vec<(u16, Result<f64, String>)>>;

fn cache(top: &Node<'_>) -> Cache {
    let mut o = Cache::new();
    let mut kind = 0;
    for k in &top.kids {
        let mut one = || -> Option<()> {
            let mut r = Rd(k.data);
            if k.id == 0x1065 {
                kind = r.u16()?;
                return None;
            }
            if !matches!(k.id, 0x203..=0x205) || kind == 0 {
                return None;
            }
            let (row, col) = (r.u16()?, r.u16()?);
            r.take(2)?;
            let v = match k.id {
                0x203 => Ok(r.f64()?),
                0x204 => Err(string(&mut r)?),
                _ => Err(error(r.u8()?).to_owned()),
            };
            o.entry((kind, col)).or_default().push((row, v));
            Some(())
        };
        let _ = one();
    }
    o
}

struct Chart<'a> {
    book: &'a Book,
    look: &'a Look,
    cache: Cache,
    /// 書いた系列の数
    order: usize,
}

/// 系列の中の、項目の参照（0 名前・1 値・2 項目・3 大きさ）。
fn link<'a, 'b>(s: &'b Node<'a>, id: u8) -> Option<&'b Node<'a>> {
    s.all(0x1051).find(|k| k.data.first() == Some(&id))
}

/// 記録のすぐ後の文字。
fn words(s: &Node<'_>) -> Option<String> {
    let mut r = Rd(s.kid(0x100D)?.data);
    r.take(2)?;
    let n = r.u8()?;
    r.narrow(n.into())
}

fn hex(v: u32) -> String {
    let [r, g, b, _] = v.to_le_bytes();
    format!("{r:02X}{g:02X}{b:02X}")
}

fn solid(c: &str) -> String {
    format!("<a:solidFill><a:srgbClr val=\"{c}\"/></a:solidFill>")
}

/// 線（`auto` は、自動のときの色。`None` なら書かない）。
fn line(n: &Node<'_>, auto: Option<String>) -> Option<String> {
    let (style, width, flags) = (n.u16(4)?, n.u16(6)? as i16, n.u16(8)?);
    if flags & 1 != 0 {
        return auto.map(|c| format!("<a:ln w=\"9525\">{}</a:ln>", solid(&c)));
    }
    if style == 5 {
        return Some("<a:ln><a:noFill/></a:ln>".into());
    }
    let w = match width {
        ..0 => 3175,
        0 => 9525,
        1 => 25_400,
        _ => 38_100,
    };
    let dash = pick(
        &["solid", "dash", "sysDot", "dashDot", "lgDashDotDot"],
        style.into(),
    );
    Some(format!(
        "<a:ln w=\"{w}\">{}<a:prstDash val=\"{dash}\"/></a:ln>",
        solid(&hex(n.u32(0)?))
    ))
}

fn area(n: &Node<'_>, auto: Option<String>) -> Option<String> {
    let (kind, flags) = (n.u16(8)?, n.u16(10)?);
    if flags & 1 != 0 {
        return auto.map(|c| solid(&c));
    }
    Some(if kind == 0 {
        "<a:noFill/>".into()
    } else {
        solid(&hex(n.u32(0)?))
    })
}

fn wrap(tag: &str, s: &str) -> String {
    if s.is_empty() {
        String::new()
    } else {
        format!("<c:{tag}>{s}</c:{tag}>")
    }
}

/// 文字ごとの書式の、仮の文字（`x` の並び）を本当の文字に替える。
fn fill_words(rich: &str, w: &str) -> Option<String> {
    let mut o = String::new();
    let mut rest = rich;
    let mut w = w.chars().peekable();
    while let Some(i) = rest.find("<a:t>") {
        let (head, more) = rest.split_at(i + 5);
        let end = more.find("</a:t>")?;
        if o.contains("</a:p>") || head.contains("</a:p>") {
            w.next_if(|c| matches!(c, '\n' | '\r'));
        }
        o.push_str(head);
        let n = more[..end].encode_utf16().count();
        let mut s = String::new();
        let mut units = 0;
        while units < n {
            let c = w.next()?;
            units += c.len_utf16();
            s.push(c);
        }
        o.push_str(&text(&s));
        rest = &more[end..];
    }
    o.push_str(rest);
    w.next().is_none().then_some(o)
}

/// 枠の書式（グラフ全体・プロットなど）。
fn frame(n: Option<&Node<'_>>) -> String {
    let Some(n) = n else { return String::new() };
    if let Some(s) = n.skin(0) {
        return wrap("spPr", &s);
    }
    let f = n.kid(0x100A).and_then(|k| area(k, None));
    let l = n.kid(0x1007).and_then(|k| line(k, None));
    if f.is_none() && l.is_none() {
        return String::new();
    }
    format!(
        "<c:spPr>{}{}</c:spPr>",
        f.unwrap_or_default(),
        l.unwrap_or_default()
    )
}

/// グラフの種類。
#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Bar,
    Line,
    Pie,
    Ring,
    Area,
    Scatter,
    Bubble,
    Radar,
    Surface,
}

fn sort(g: &Node<'_>) -> Option<(Sort, u16)> {
    g.kids.iter().find_map(|k| {
        Some(match k.id {
            0x1017 => (Sort::Bar, k.u16(4)?),
            0x1018 => (Sort::Line, k.u16(0)?),
            0x1019 if k.u16(2)? > 0 => (Sort::Ring, k.u16(2)?),
            0x1019 | 0x1061 => (Sort::Pie, 0),
            0x101A => (Sort::Area, k.u16(0)?),
            0x101B if k.u16(4)? & 1 != 0 => (Sort::Bubble, 0),
            0x101B => (Sort::Scatter, 0),
            0x103E => (Sort::Radar, 0),
            0x1040 => (Sort::Radar, 1),
            0x103F => (Sort::Surface, 0),
            _ => return None,
        })
    })
}

impl Chart<'_> {
    /// 値の参照と、その控え。
    fn values(&self, tag: &str, n: Option<&Node<'_>>, key: (u16, u16), words: bool) -> String {
        let empty = Vec::new();
        let list = self.cache.get(&key).unwrap_or(&empty);
        let words = words && list.iter().any(|v| v.1.is_err());
        let last = list
            .iter()
            .map(|v| v.0)
            .max()
            .map_or(0, |n| u32::from(n) + 1);
        let mut pts = format!("<c:ptCount val=\"{last}\"/>");
        for (i, v) in list {
            let v = match v {
                Ok(n) => Num(*n).to_string(),
                Err(s) => text(s),
            };
            let _ = write!(pts, "<c:pt idx=\"{i}\"><c:v>{v}</c:v></c:pt>");
        }
        let kind = if words { "str" } else { "num" };
        let f = n.filter(|n| n.data.get(1) == Some(&2)).and_then(|n| {
            let size = usize::from(n.u16(6)?);
            self.book.formula(n.data.get(8..8 + size)?, &[], (0, 0))
        });
        match f {
            Some(f) => format!(
                "<c:{tag}><c:{kind}Ref><c:f>{}</c:f><c:{kind}Cache>{pts}</c:{kind}Cache></c:{kind}Ref></c:{tag}>",
                esc(&f)
            ),
            None if list.is_empty() => String::new(),
            None => format!("<c:{tag}><c:{kind}Lit>{pts}</c:{kind}Lit></c:{tag}>"),
        }
    }

    /// 文字の入れ物の中身（題・軸の題）。
    fn title(&self, t: &Node<'_>, plain: Option<String>) -> String {
        let flags = t.u16(24).unwrap_or(0);
        if flags & 0x40 != 0 {
            return String::new();
        }
        let Some(w) = words(t).filter(|w| !w.is_empty()) else {
            // 系列の名前が、そのまま題になる
            if plain.is_none() {
                return String::new();
            }
            return format!(
                "<c:title><c:overlay val=\"0\"/>{}</c:title>",
                wrap("txPr", &t.dress(0x8A5).unwrap_or_default())
            );
        };
        let f = link(t, 0)
            .filter(|n| n.data.get(1) == Some(&2))
            .and_then(|n| {
                let size = usize::from(n.u16(6)?);
                self.book.formula(n.data.get(8..8 + size)?, &[], (0, 0))
            });
        let font =
            (t.kid(0x1026)).and_then(|n| self.look.fonts.get(usize::from(font_at(n.u16(0)?))));
        let mut look = font.map_or(String::new(), |f| {
            format!(" sz=\"{:.0}\" b=\"{}\"", f.size * 100.0, u8::from(f.bold))
        });
        look.push('>');
        if flags & 1 == 0
            && let Some(c) = t.u32(4)
        {
            look.push_str(&solid(&hex(c)));
        }
        let turn = match t.u16(30) {
            Some(255) => " vert=\"eaVert\"".to_owned(),
            Some(n @ 1..=90) => format!(" rot=\"{}\"", -i32::from(n) * 60_000),
            Some(n @ 91..=180) => format!(" rot=\"{}\"", (i32::from(n) - 90) * 60_000),
            _ => String::new(),
        };
        let own = t.dress(0x8A5);
        let rich = (t.dress(0x8A6)).and_then(|r| fill_words(&r, &w));
        let body = match f {
            Some(f) => {
                let dress = own.unwrap_or_else(|| {
                    format!("<a:bodyPr{turn}/><a:p><a:pPr><a:defRPr{look}</a:defRPr></a:pPr></a:p>")
                });
                format!(
                    "<c:tx><c:strRef><c:f>{}</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>{}</c:v></c:pt></c:strCache></c:strRef></c:tx><c:overlay val=\"0\"/>{}",
                    esc(&f),
                    text(&w),
                    wrap("txPr", &dress)
                )
            }
            None if rich.is_some() => format!(
                "<c:tx><c:rich>{}</c:rich></c:tx><c:overlay val=\"0\"/>",
                rich.unwrap_or_default()
            ),
            None => {
                let mut o = format!("<c:tx><c:rich><a:bodyPr{turn}/><a:lstStyle/>");
                for l in w.split(['\n', '\r']) {
                    let _ = write!(
                        o,
                        "<a:p><a:pPr><a:defRPr{look}</a:defRPr></a:pPr><a:r><a:rPr{look}</a:rPr><a:t>{}</a:t></a:r></a:p>",
                        text(l)
                    );
                }
                o.push_str("</c:rich></c:tx><c:overlay val=\"0\"/>");
                o
            }
        };
        format!("<c:title>{body}</c:title>")
    }

    fn format(&self, i: Option<u16>) -> String {
        let Some(i) = i.filter(|i| *i != 0) else {
            return String::new();
        };
        let code = self.look.code(i);
        code.map_or(String::new(), |c| {
            format!("<c:numFmt formatCode=\"{}\" sourceLinked=\"0\"/>", text(&c))
        })
    }

    /// 系列。`i` は、ファイルの中の番号。
    fn series(
        &mut self,
        s: &Node<'_>,
        i: usize,
        kind: Sort,
        shape: Option<&Node<'_>>,
        labels: Option<&Node<'_>>,
    ) -> String {
        let n = self.order;
        self.order += 1;
        let mut o = format!("<c:ser><c:idx val=\"{i}\"/><c:order val=\"{n}\"/>");
        let name = words(s);
        let f = link(s, 0)
            .filter(|n| n.data.get(1) == Some(&2))
            .and_then(|n| {
                let size = usize::from(n.u16(6)?);
                self.book.formula(n.data.get(8..8 + size)?, &[], (0, 0))
            });
        match (f, name) {
            (Some(f), w) => {
                let _ = write!(
                    o,
                    "<c:tx><c:strRef><c:f>{}</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>{}</c:v></c:pt></c:strCache></c:strRef></c:tx>",
                    esc(&f),
                    text(&w.unwrap_or_default())
                );
            }
            (None, Some(w)) => {
                let _ = write!(o, "<c:tx><c:v>{}</c:v></c:tx>", text(&w));
            }
            _ => {}
        }
        // 系列全体の書式と、点ごとの書式
        let whole = s.all(0x1006).find(|k| k.u16(0) == Some(0xFFFF)).or(shape);
        let auto = |base: u32| {
            let [r, g, b] = palette(base + (i % 8) as u32);
            Some(format!("{r:02X}{g:02X}{b:02X}"))
        };
        let lined = matches!(kind, Sort::Line | Sort::Scatter | Sort::Radar);
        let look = |f: &Node<'_>, own: bool| {
            if let Some(s) = f.skin(0) {
                return wrap("spPr", &s);
            }
            let fill = f
                .kid(0x100A)
                .filter(|_| !lined)
                .and_then(|k| area(k, auto(24).filter(|_| own)));
            let edge = f
                .kid(0x1007)
                .and_then(|k| line(k, auto(32).filter(|_| own && lined)));
            let (a, b) = (fill.unwrap_or_default(), edge.unwrap_or_default());
            if a.is_empty() && b.is_empty() {
                String::new()
            } else {
                format!("<c:spPr>{a}{b}</c:spPr>")
            }
        };
        let round = matches!(kind, Sort::Pie | Sort::Ring);
        if let Some(f) = whole {
            o.push_str(&look(f, !round));
        }
        if matches!(kind, Sort::Bar | Sort::Bubble) {
            o.push_str("<c:invertIfNegative val=\"0\"/>");
        }
        let mark = |f: &Node<'_>| -> Option<String> {
            let m = f.kid(0x1009)?;
            let (k, flags) = (m.u16(8)?, m.u16(10)?);
            if flags & 1 != 0 {
                return None;
            }
            let name = pick(
                &[
                    "none", "square", "diamond", "triangle", "x", "star", "dash", "dash", "circle",
                    "plus",
                ],
                k.into(),
            );
            if k == 0 {
                return Some("<c:marker><c:symbol val=\"none\"/></c:marker>".into());
            }
            let size = (m.u32(16)? / 20).clamp(2, 72);
            if let Some(s) = f.skin(1) {
                return Some(format!(
                    "<c:marker><c:symbol val=\"{name}\"/><c:size val=\"{size}\"/>{}</c:marker>",
                    wrap("spPr", &s)
                ));
            }
            let back = if flags & 0x10 != 0 {
                "<a:noFill/>".into()
            } else {
                solid(&hex(m.u32(4)?))
            };
            let fore = if flags & 0x20 != 0 {
                "<a:noFill/>".into()
            } else {
                solid(&hex(m.u32(0)?))
            };
            Some(format!(
                "<c:marker><c:symbol val=\"{name}\"/><c:size val=\"{size}\"/><c:spPr>{back}<a:ln w=\"9525\">{fore}</a:ln></c:spPr></c:marker>"
            ))
        };
        if lined && let Some(m) = whole.and_then(mark) {
            o.push_str(&m);
        }
        for p in s.all(0x1006) {
            let Some(k) = p.u16(0).filter(|k| *k != 0xFFFF) else {
                continue;
            };
            let _ = write!(o, "<c:dPt><c:idx val=\"{k}\"/>");
            if lined && let Some(m) = mark(p) {
                o.push_str(&m);
            }
            o.push_str("<c:bubble3D val=\"0\"/>");
            if let Some(n) = p.kid(0x100B).and_then(|k| k.u16(0)).filter(|n| *n > 0) {
                let _ = write!(o, "<c:explosion val=\"{n}\"/>");
            }
            o.push_str(&look(p, false));
            o.push_str("</c:dPt>");
        }
        o.push_str(&self.labels(labels, whole, kind));
        for t in s.all(0x104B) {
            o.push_str(&trend(s, t));
        }
        let key = i as u16;
        let pair = matches!(kind, Sort::Scatter | Sort::Bubble);
        let (cat, val) = if pair {
            ("xVal", "yVal")
        } else {
            ("cat", "val")
        };
        o.push_str(&self.values(cat, link(s, 2), (2, key), true));
        o.push_str(&self.values(val, link(s, 1), (1, key), false));
        if kind == Sort::Bubble {
            o.push_str(&self.values("bubbleSize", link(s, 3), (3, key), false));
        }
        if matches!(kind, Sort::Line | Sort::Scatter) {
            let on = whole
                .and_then(|f| f.kid(0x105D)?.u16(0))
                .is_some_and(|f| f & 1 != 0);
            let _ = write!(o, "<c:smooth val=\"{}\"/>", u8::from(on));
        }
        o.push_str("</c:ser>");
        o
    }

    /// データ ラベル。
    fn labels(&self, t: Option<&Node<'_>>, whole: Option<&Node<'_>>, kind: Sort) -> String {
        // 値・割合・項目・系列・大きさ
        let mut on = [false; 5];
        if let Some(f) = whole.and_then(|w| w.kid(0x100C)?.u16(0)) {
            on = [
                f & 1 != 0,
                f & 6 != 0,
                f & 0x14 != 0,
                f & 0x40 != 0,
                f & 0x20 != 0,
            ];
        }
        let mut more = String::new();
        if let Some(t) = t {
            let f = t.u16(24).unwrap_or(0);
            on = [
                f & 4 != 0,
                f & 0x1800 != 0,
                f & 0x4800 != 0,
                on[3],
                f & 0x2000 != 0,
            ];
            more = self.format(t.kid(0x104E).and_then(|k| k.u16(0)));
            // 置き方は、4 バイト目からの下の 4 ビット
            let place = t.u16(28).unwrap_or(0) & 15;
            let bar = matches!(kind, Sort::Bar | Sort::Pie);
            let name = match place {
                1 if bar => "outEnd",
                2 if bar => "inEnd",
                3 => "ctr",
                4 if kind == Sort::Bar => "inBase",
                5 if !bar => "t",
                6 if !bar => "b",
                7 if !bar => "l",
                8 if !bar => "r",
                _ => "",
            };
            if !name.is_empty() && !matches!(kind, Sort::Area | Sort::Ring | Sort::Radar) {
                let _ = write!(more, "<c:dLblPos val=\"{name}\"/>");
            }
        }
        if on == [false; 5] {
            return String::new();
        }
        let b = |i: usize| u8::from(on[i]);
        format!(
            "<c:dLbls>{more}<c:showLegendKey val=\"0\"/><c:showVal val=\"{}\"/><c:showCatName val=\"{}\"/><c:showSerName val=\"{}\"/><c:showPercent val=\"{}\"/><c:showBubbleSize val=\"{}\"/></c:dLbls>",
            b(0),
            b(2),
            b(3),
            b(1),
            b(4)
        )
    }

    /// 軸。`value` は値の軸か、`ids` は自分と相手の番号。
    fn axis(
        &self,
        a: Option<&Node<'_>>,
        value: bool,
        ids: (u32, u32),
        pos: &str,
        title: String,
        far: bool,
    ) -> String {
        let tag = if value { "valAx" } else { "catAx" };
        let mut o = format!("<c:{tag}><c:axId val=\"{}\"/><c:scaling>", ids.0);
        let range = a.and_then(|a| a.kid(0x101F));
        let cats = a.and_then(|a| a.kid(0x1020));
        let num = |i: usize, bit: u16| -> Option<f64> {
            let r = range?;
            if r.u16(40)? >> bit & 1 == 1 {
                return None;
            }
            Rd(r.data.get(i * 8..)?).f64().filter(|v| v.is_finite())
        };
        let flags = range.and_then(|r| r.u16(40)).unwrap_or(0);
        let log = value && flags & 0x20 != 0;
        if log {
            o.push_str("<c:logBase val=\"10\"/>");
        }
        let real = |v: f64| if log { 10f64.powf(v) } else { v };
        let back = if value {
            flags & 0x40 != 0
        } else {
            cats.and_then(|c| c.u16(6)).unwrap_or(0) & 4 != 0
        };
        let _ = write!(
            o,
            "<c:orientation val=\"{}\"/>",
            if back { "maxMin" } else { "minMax" }
        );
        if value {
            for (n, i, b) in [("max", 1, 1), ("min", 0, 0)] {
                if let Some(v) = num(i, b) {
                    let _ = write!(o, "<c:{n} val=\"{}\"/>", Num(real(v)));
                }
            }
        }
        let _ = write!(
            o,
            "</c:scaling><c:delete val=\"{}\"/><c:axPos val=\"{pos}\"/>",
            u8::from(a.is_none())
        );
        // 目盛線は、番号の記録のすぐ後の線
        let mut own = None;
        if let Some(a) = a {
            for w in a.kids.windows(2) {
                if w[0].id != 0x1021 || w[1].id != 0x1007 {
                    continue;
                }
                let part = w[0].u16(0);
                let l = a.skin(part.unwrap_or(0) as u8);
                let l = l.or_else(|| line(&w[1], None)).unwrap_or_default();
                let x = wrap("spPr", &l);
                match part {
                    Some(0) => own = Some(x),
                    Some(1) => {
                        let _ = write!(o, "<c:majorGridlines>{x}</c:majorGridlines>");
                    }
                    Some(2) => {
                        let _ = write!(o, "<c:minorGridlines>{x}</c:minorGridlines>");
                    }
                    _ => {}
                }
            }
        }
        o.push_str(&title);
        o.push_str(&self.format(a.and_then(|a| a.kid(0x104E)?.u16(0))));
        if let Some(t) = a.and_then(|a| a.kid(0x101E))
            && let Some(b) = t.data.get(..3)
        {
            const MARKS: [&str; 4] = ["none", "in", "out", "cross"];
            let _ = write!(
                o,
                "<c:majorTickMark val=\"{}\"/><c:minorTickMark val=\"{}\"/><c:tickLblPos val=\"{}\"/>",
                pick(&MARKS, b[0].into()),
                pick(&MARKS, b[1].into()),
                pick(&["none", "low", "high", "nextTo"], b[2].into())
            );
        }
        o.push_str(&own.unwrap_or_default());
        if let Some(s) = a.and_then(|a| a.dress(0x8A5)) {
            o.push_str(&wrap("txPr", &s));
        } else if let Some(f) = a
            .and_then(|a| a.kid(0x1026)?.u16(0))
            .and_then(|i| self.look.fonts.get(usize::from(font_at(i))))
        {
            let _ = write!(
                o,
                "<c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz=\"{:.0}\" b=\"{}\"/></a:pPr></a:p></c:txPr>",
                f.size * 100.0,
                u8::from(f.bold)
            );
        }
        let _ = write!(
            o,
            "<c:crossAx val=\"{}\"/><c:crosses val=\"{}\"/>",
            ids.1,
            if far { "max" } else { "autoZero" }
        );
        if value {
            for (n, i, b) in [("majorUnit", 2, 2), ("minorUnit", 3, 3)] {
                if let Some(v) = num(i, b).filter(|v| *v > 0.0) {
                    let _ = write!(o, "<c:{n} val=\"{}\"/>", Num(real(v)));
                }
            }
        } else if let Some(c) = cats {
            for (n, i) in [("tickLblSkip", 2), ("tickMarkSkip", 4)] {
                if let Some(v) = c.u16(i).filter(|v| *v > 1) {
                    let _ = write!(o, "<c:{n} val=\"{v}\"/>");
                }
            }
        }
        let _ = write!(o, "</c:{tag}>");
        o
    }
}

/// 近似曲線。
fn trend(s: &Node<'_>, t: &Node<'_>) -> String {
    let one = || -> Option<String> {
        let mut r = Rd(t.data);
        let (kind, order, cut) = (r.u8()?, r.u8()?, r.f64()?);
        let (eq, r2, ahead, back) = (r.u8()?, r.u8()?, r.f64()?, r.f64()?);
        let name = match kind {
            0 if order < 2 => "linear",
            0 => "poly",
            1 => "exp",
            2 => "log",
            3 => "power",
            4 => "movingAvg",
            _ => return None,
        };
        let look = (s.all(0x1006).find(|k| k.u16(0) == Some(0xFFFF))).map(|f| {
            f.skin(0)
                .or_else(|| f.kid(0x1007).and_then(|k| line(k, None)))
                .unwrap_or_default()
        });
        let look = wrap("spPr", &look.unwrap_or_default());
        let mut o = format!("<c:trendline>{look}<c:trendlineType val=\"{name}\"/>");
        match name {
            "poly" => {
                let _ = write!(o, "<c:order val=\"{}\"/>", order.clamp(2, 6));
            }
            "movingAvg" => {
                let _ = write!(o, "<c:period val=\"{}\"/>", order.max(2));
            }
            _ => {}
        }
        for (n, v) in [("forward", ahead), ("backward", back)] {
            if v.is_finite() && v > 0.0 {
                let _ = write!(o, "<c:{n} val=\"{}\"/>", Num(v));
            }
        }
        if cut.is_finite() && name != "movingAvg" {
            let _ = write!(o, "<c:intercept val=\"{}\"/>", Num(cut));
        }
        let _ = write!(
            o,
            "<c:dispRSqr val=\"{}\"/><c:dispEq val=\"{}\"/></c:trendline>",
            r2 & 1,
            eq & 1
        );
        Some(o)
    };
    one().unwrap_or_default()
}

/// `at`（グラフの始まりの次）から読み、グラフの部品の XML を返す。
pub(super) fn convert(book: &Book, look: &Look, at: usize) -> Option<String> {
    let (root, _) = tree(&book.data, at);
    let chart = root.kid(0x1002)?;
    let mut c = Chart {
        book,
        look,
        cache: cache(&root),
        order: 0,
    };
    let texts: Vec<_> = chart.all(0x1025).collect();
    let linked = |t: &Node<'_>| -> Option<[u16; 3]> {
        let l = t.kid(0x1027)?;
        Some([l.u16(0)?, l.u16(2)?, l.u16(4)?])
    };
    let series: Vec<_> = chart.all(0x1003).collect();
    // 近似曲線などは、親の系列の中に入れる
    let parent = |s: &Node<'_>| s.kid(0x104A).and_then(|p| p.u16(0));
    let mut plot = String::new();
    let mut axes = String::new();
    let mut legend = String::new();
    let mut boxed = None;
    let plain = (series.iter().filter(|s| parent(s).is_none()).count() == 1)
        .then(|| words(series[0]))
        .flatten();
    let title = texts
        .iter()
        .find(|t| linked(t).is_some_and(|l| l[0] == 1))
        .map_or(String::new(), |t| c.title(t, plain));
    for (side, p) in chart.all(0x1041).enumerate().take(2) {
        boxed = boxed.or(p.kid(0x1032));
        let ids = (side as u32 * 10 + 1, side as u32 * 10 + 2);
        let groups: Vec<_> = (p.all(0x1014))
            .filter_map(|g| Some((g, sort(g)?)))
            .collect();
        let Some((_, (main, form))) = groups.first() else {
            continue;
        };
        let flat = *main == Sort::Bar && form & 1 != 0;
        let mut round = false;
        for (g, (kind, f)) in &groups {
            let own = g.u16(18).unwrap_or(0);
            let deep = g.kid(0x103A).is_some();
            let (stack, full) = match kind {
                Sort::Bar => (f & 2 != 0, f & 4 != 0),
                Sort::Line | Sort::Area => (f & 1 != 0, f & 2 != 0),
                _ => (false, false),
            };
            let group = match (full, stack) {
                (true, _) => "percentStacked",
                (_, true) => "stacked",
                _ if *kind == Sort::Bar => "clustered",
                _ => "standard",
            };
            let tag = match (kind, deep) {
                (Sort::Bar, false) => "barChart",
                (Sort::Bar, true) => "bar3DChart",
                (Sort::Line, false) => "lineChart",
                (Sort::Line, true) => "line3DChart",
                (Sort::Pie, false) => "pieChart",
                (Sort::Pie, true) => "pie3DChart",
                (Sort::Ring, _) => "doughnutChart",
                (Sort::Area, false) => "areaChart",
                (Sort::Area, true) => "area3DChart",
                (Sort::Scatter, _) => "scatterChart",
                (Sort::Bubble, _) => "bubbleChart",
                (Sort::Radar, _) => "radarChart",
                (Sort::Surface, _) => "surface3DChart",
            };
            let mut o = format!("<c:{tag}>");
            match kind {
                Sort::Bar => {
                    let _ = write!(
                        o,
                        "<c:barDir val=\"{}\"/><c:grouping val=\"{group}\"/>",
                        if f & 1 != 0 { "bar" } else { "col" }
                    );
                }
                Sort::Line | Sort::Area => {
                    let _ = write!(o, "<c:grouping val=\"{group}\"/>");
                }
                Sort::Scatter => o.push_str("<c:scatterStyle val=\"lineMarker\"/>"),
                Sort::Radar => {
                    let _ = write!(
                        o,
                        "<c:radarStyle val=\"{}\"/>",
                        if *f == 1 { "filled" } else { "marker" }
                    );
                }
                _ => {}
            }
            let vary = g.u16(16).unwrap_or(0) & 1;
            let _ = write!(o, "<c:varyColors val=\"{vary}\"/>");
            for (i, s) in series.iter().enumerate() {
                let to = s.kid(0x1045).and_then(|k| k.u16(0)).unwrap_or(0);
                if to != own || parent(s).is_some() {
                    continue;
                }
                let label = texts.iter().copied().find(|t| {
                    linked(t).is_some_and(|l| l[0] == 4 && usize::from(l[1]) == i && l[2] == 0xFFFF)
                });
                let mut x = c.series(s, i, *kind, g.kid(0x1006), label);
                let more: String = (series.iter())
                    .filter(|t| parent(t) == Some(i as u16 + 1))
                    .flat_map(|t| t.all(0x104B).map(move |k| trend(t, k)))
                    .collect();
                if !more.is_empty() {
                    let at = ["<c:cat>", "<c:xVal>", "<c:val>", "<c:yVal>"];
                    if let Some(p) = at.iter().filter_map(|a| x.find(a)).min() {
                        x.insert_str(p, &more);
                    }
                }
                o.push_str(&x);
            }
            match kind {
                Sort::Bar => {
                    let b = g.kid(0x1017)?;
                    let lap = -(b.u16(0)? as i16);
                    let gap = b.u16(2)?.min(500);
                    let _ = write!(o, "<c:gapWidth val=\"{gap}\"/>");
                    if !deep {
                        let _ = write!(o, "<c:overlap val=\"{}\"/>", lap.clamp(-100, 100));
                    }
                }
                Sort::Line => {
                    // 高値と安値の線・ローソク
                    for l in g.all(0x101C) {
                        match l.u16(0) {
                            Some(0) => o.push_str("<c:dropLines/>"),
                            Some(1) => o.push_str("<c:hiLowLines/>"),
                            _ => {}
                        }
                    }
                    if g.kid(0x103D).is_some() {
                        o.push_str(
                            "<c:upDownBars><c:gapWidth val=\"150\"/><c:upBars/><c:downBars/></c:upDownBars>",
                        );
                    }
                    if !deep {
                        o.push_str("<c:marker val=\"1\"/>");
                    }
                }
                Sort::Pie | Sort::Ring if !deep => {
                    let turn = g.kid(0x1019).and_then(|k| k.u16(0)).unwrap_or(0);
                    let _ = write!(o, "<c:firstSliceAng val=\"{}\"/>", turn.min(360));
                    if *kind == Sort::Ring {
                        let _ = write!(o, "<c:holeSize val=\"{}\"/>", f.clamp(&10, &90));
                    }
                }
                _ => {}
            }
            if matches!(kind, Sort::Pie | Sort::Ring) {
                round = true;
            } else {
                let _ = write!(o, "<c:axId val=\"{}\"/><c:axId val=\"{}\"/>", ids.0, ids.1);
            }
            let _ = write!(o, "</c:{tag}>");
            plot.push_str(&o);
            if let Some(l) = g.kid(0x1015) {
                let place = match l.data.get(16) {
                    Some(0) => "b",
                    Some(1) => "tr",
                    Some(2) => "t",
                    Some(4) => "l",
                    _ => "r",
                };
                legend = format!(
                    "<c:legend><c:legendPos val=\"{place}\"/><c:overlay val=\"0\"/>{}{}</c:legend>",
                    frame(l.kid(0x1032)),
                    wrap("txPr", &l.dress(0x8A5).unwrap_or_default())
                );
            }
        }
        if round {
            continue;
        }
        let of = |t: u16| p.all(0x101D).find(|a| a.u16(0) == Some(t));
        let name = |k: u16| {
            // 第 2 軸の題は、軸の中にある
            let t = p
                .all(0x1025)
                .chain((texts.iter().copied()).filter(|_| side == 0));
            let mut t = t.filter(|t| linked(t).is_some_and(|l| l[0] == k));
            t.next().map_or(String::new(), |t| c.title(t, None))
        };
        let pair = matches!(main, Sort::Scatter | Sort::Bubble);
        let far = side == 1;
        let (x, y) = match (flat, far) {
            (false, false) => ("b", "l"),
            (false, true) => ("b", "r"),
            (true, false) => ("l", "b"),
            (true, true) => ("l", "t"),
        };
        axes.push_str(&c.axis(of(0), pair, ids, x, name(3), false));
        axes.push_str(&c.axis(of(1), true, (ids.1, ids.0), y, name(2), far));
    }
    if plot.is_empty() {
        return None;
    }
    let blank = chart
        .kid(0x1044)
        .and_then(|k| k.data.get(2))
        .map_or("gap", |b| pick(&["gap", "zero", "span"], (*b).into()));
    let auto = u8::from(title.is_empty());
    Some(format!(
        "<c:chartSpace xmlns:c=\"{C}\" xmlns:a=\"{}\" xmlns:r=\"{RELS}\"><c:roundedCorners val=\"0\"/><c:chart>{title}<c:autoTitleDeleted val=\"{auto}\"/><c:plotArea><c:layout/>{plot}{axes}{}</c:plotArea>{legend}<c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"{blank}\"/></c:chart>{}{}</c:chartSpace>",
        super::xlsdraw::A,
        frame(boxed),
        frame(chart.kid(0x1032)),
        wrap("txPr", &chart.dress(0x8A5).unwrap_or_default())
    ))
}

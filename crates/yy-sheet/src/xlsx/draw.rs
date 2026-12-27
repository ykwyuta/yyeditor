//! グラフ（`chartN.xml`）の読み書き。
//!
//! 読んだグラフは、描くのに使う項目を取り出したうえで元の XML も残す。書き戻すときは参照（`<c:f>`）だけを
//! 今の位置に置き換える。ほかの部品を参照する要素（外部のデータ・画像など）は外す。

use std::fmt::Write as _;
use std::io;
use std::sync::Arc;

use yy_formula::Expr;

use super::chartlook::{details, labels_xml, legend_xml, text_xml, title_xml, trends_xml};
use super::styles::{Theme, hex};
use super::xml::{Elem, Event, Xml, attrs_of, esc, unescape};
use crate::chart::{
    AxisRange, Bars, Chart, ChartKind, Legend, MAX_POINTS, MAX_SERIES, RawChart, Series,
    SeriesName, Split, Stacking, TextLook, points,
};
use crate::formula::{Formula, Kept, find_name};
use crate::{Context, Value, Workbook};

/// 元の XML を残すグラフの大きさの上限。
pub(super) const MAX_RAW: usize = 8 << 20;

// ---- グラフを読む ----------------------------------------------------------------------

#[derive(Default)]
struct RefXml {
    f: String,
    points: Vec<Value>,
    literal: bool,
}

impl RefXml {
    fn formula(self, book: &Workbook) -> Option<Formula> {
        if self.f.trim().is_empty() {
            if self.points.is_empty() {
                return None;
            }
            return Some(literal(self.points));
        }
        Some(reference(&self.f, self.points, book))
    }
}

/// 直接書かれた値。
pub(super) fn literal(points: Vec<Value>) -> Formula {
    let items: Vec<String> = points
        .iter()
        .map(|v| match v {
            Value::Text(t) => format!("\"{}\"", t.replace('"', "\"\"")),
            v => v.general_text(),
        })
        .collect();
    let mut f = Formula::from_expr(Expr::Opaque(
        format!("{{{}}}", items.join(",")).as_str().into(),
    ));
    f.kept = Some(Arc::new(Kept {
        rows: points.len() as u32,
        cols: 1,
        values: points,
        array: false,
    }));
    f
}

/// 参照の文字列（`Sheet1!$A$1:$A$3`）を読む。値を引けない参照なら、保存されていた点を持たせる。
pub(super) fn reference(text: &str, points: Vec<Value>, book: &Workbook) -> Formula {
    let mut f = Formula::parse_kept(&format!("={}", text.trim()));
    let known = match &*f.expr {
        Expr::Ref(r) => r
            .sheet
            .as_deref()
            .is_some_and(|n| book.sheets.iter().any(|s| yy_formula::eq_text(&s.name, n))),
        Expr::Name(n) => find_name(book, 0, n)
            .is_some_and(|n| n.usable() && matches!(&*n.formula.expr, Expr::Ref(_))),
        _ => false,
    };
    if !known && !points.is_empty() {
        f.kept = Some(Arc::new(Kept {
            rows: points.len() as u32,
            cols: 1,
            values: points,
            array: false,
        }));
    }
    f
}

struct Group {
    kind: ChartKind,
    stacking: Stacking,
    axes: Vec<String>,
    series: Vec<SeriesXml>,
    markers: bool,
    bars: Bars,
}

#[derive(Default)]
struct SeriesXml {
    name: RefXml,
    text: String,
    cats: RefXml,
    vals: RefXml,
    sizes: RefXml,
    color: Option<u32>,
    line_color: Option<u32>,
    no_line: bool,
    no_marker: bool,
    marker: bool,
}

#[derive(Default)]
struct Axis {
    id: String,
    value: bool,
    horizontal: bool,
    deleted: bool,
    title: String,
    range: AxisRange,
}

/// グラフの XML を読む。
pub(super) fn chart(b: &[u8], book: &Workbook, theme: &Theme) -> io::Result<Chart> {
    let mut x = Xml::new(b);
    let mut path: Vec<String> = Vec::new();
    let mut groups: Vec<Group> = Vec::new();
    let mut axes: Vec<Axis> = Vec::new();
    let mut c = Chart {
        legend: Legend::None,
        ..Chart::default()
    };
    let mut title = String::new();
    // 題名の要素があるか・題名を消したか
    let (mut titled, mut untitled) = (false, false);
    let mut other = false;
    let mut clr: Option<u32> = None;
    let mut count = 0usize;
    loop {
        let ev = x.next()?;
        match ev {
            Event::Eof => break,
            Event::End(_) => {
                // 色は、明るさの指定を読み終えてから入れる
                let p: Vec<&str> = path.iter().map(String::as_str).collect();
                if let [
                    "chartSpace",
                    "chart",
                    "plotArea",
                    _,
                    "ser",
                    "spPr",
                    rest @ ..,
                ] = &p[..]
                    && let Some(color) = clr
                    && let Some(s) = groups.last_mut().and_then(|g| g.series.last_mut())
                {
                    match rest {
                        ["solidFill", "srgbClr" | "schemeClr" | "sysClr"] => s.color = Some(color),
                        ["ln", "solidFill", "srgbClr" | "schemeClr" | "sysClr"] => {
                            s.line_color = Some(color);
                        }
                        _ => {}
                    }
                }
                match &p[..] {
                    [.., "srgbClr" | "schemeClr" | "sysClr"] => clr = None,
                    ["chartSpace", "chart", "title", .., "p"] => title.push('\n'),
                    ["chartSpace", "chart", "plotArea", _, "title", .., "p"] => {
                        if let Some(a) = axes.last_mut() {
                            a.title.push('\n');
                        }
                    }
                    _ => {}
                }
                path.pop();
            }
            Event::Text(_) | Event::Raw(_) => {
                let t = match ev {
                    Event::Text(t) => unescape(t),
                    Event::Raw(t) => t.into(),
                    _ => continue,
                };
                let p: Vec<&str> = path.iter().map(String::as_str).collect();
                match &p[..] {
                    ["chartSpace", "chart", "title", .., "t" | "v"] => title.push_str(&t),
                    ["chartSpace", "chart", "plotArea", _, "title", .., "t" | "v"] => {
                        if let Some(a) = axes.last_mut() {
                            a.title.push_str(&t);
                        }
                    }
                    ["chartSpace", "chart", "plotArea", _, "ser", what, rest @ ..] => {
                        let Some(s) = groups.last_mut().and_then(|g| g.series.last_mut()) else {
                            continue;
                        };
                        if *what == "tx" && matches!(rest, ["v"]) {
                            s.text.push_str(&t);
                            continue;
                        }
                        let r = match *what {
                            "tx" => &mut s.name,
                            "cat" | "xVal" => &mut s.cats,
                            "val" | "yVal" => &mut s.vals,
                            "bubbleSize" => &mut s.sizes,
                            _ => continue,
                        };
                        match rest {
                            [_, "f"] => r.f.push_str(&t),
                            [k, .., "pt", "v"] => {
                                // 段になった項目名は、いちばん内側（最初の段）だけを使う
                                if let Some(v) = r.points.last_mut() {
                                    *v = match t.trim().parse::<f64>() {
                                        Ok(n) if n.is_finite() && k.starts_with("num") => {
                                            Value::Number(n)
                                        }
                                        _ => Value::text(&t),
                                    };
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            Event::Start(t) => {
                path.push(t.name.to_owned());
                let val = t.raw("val");
                let on = t.flag("val").unwrap_or(true);
                match t.name {
                    "srgbClr" => clr = val.and_then(hex),
                    "sysClr" => clr = t.raw("lastClr").and_then(hex),
                    "schemeClr" => clr = val.and_then(|n| theme.named(n)),
                    "lumMod" | "lumOff" => {
                        let v = t.num::<f64>("val").unwrap_or(0.0) / 100_000.0;
                        clr = clr.map(|c| {
                            let (mul, off) = if t.name == "lumOff" {
                                (1.0 - v, v)
                            } else {
                                (v, 0.0)
                            };
                            crate::shape::lum(c, mul, off, 1.0)
                        });
                    }
                    _ => {}
                }
                let p: Vec<&str> = path.iter().map(String::as_str).collect();
                match &p[..] {
                    // 新しい版向けの別の書き方は読まない（同じ内容の元の書き方がある）
                    [.., "AlternateContent" | "extLst"] => {
                        x.skip()?;
                        path.pop();
                    }
                    ["chartSpace", "chart", "title"] => titled = true,
                    ["chartSpace", "chart", "autoTitleDeleted"] => untitled = on,
                    [
                        "chartSpace",
                        "chart",
                        "plotArea",
                        "valAx",
                        "scaling",
                        "min" | "max",
                    ]
                    | ["chartSpace", "chart", "plotArea", "valAx", "majorUnit"] => {
                        if let Some(a) = axes.last_mut() {
                            let v = t.num::<f64>("val").filter(|v| v.is_finite());
                            match t.name {
                                "min" => a.range.min = v,
                                "max" => a.range.max = v,
                                _ => a.range.major = v.filter(|v| *v > 0.0),
                            }
                        }
                    }
                    ["chartSpace", "chart", "legend"] => c.legend = Legend::Right,
                    ["chartSpace", "chart", "legend", "legendPos"] => {
                        c.legend = match val {
                            Some("b") => Legend::Bottom,
                            Some("t") => Legend::Top,
                            Some("l") => Legend::Left,
                            _ => Legend::Right,
                        };
                    }
                    ["chartSpace", "chart", "plotArea", n] if n.ends_with("Chart") => {
                        let kind = match *n {
                            "barChart" | "bar3DChart" => ChartKind::Column,
                            "lineChart" | "line3DChart" => ChartKind::Line,
                            "areaChart" | "area3DChart" => ChartKind::Area,
                            "pieChart" | "pie3DChart" => ChartKind::Pie,
                            "doughnutChart" => ChartKind::Doughnut,
                            "scatterChart" => ChartKind::Scatter,
                            "bubbleChart" => ChartKind::Bubble,
                            "radarChart" => ChartKind::Radar,
                            "stockChart" => ChartKind::Stock,
                            "surfaceChart" | "surface3DChart" => ChartKind::Surface,
                            "ofPieChart" => ChartKind::OfPie,
                            _ => {
                                other = true;
                                ChartKind::Other
                            }
                        };
                        groups.push(Group {
                            kind,
                            stacking: Stacking::None,
                            axes: Vec::new(),
                            series: Vec::new(),
                            markers: false,
                            bars: Bars::default(),
                        });
                    }
                    [
                        "chartSpace",
                        "chart",
                        "plotArea",
                        n @ ("catAx" | "dateAx" | "valAx" | "serAx"),
                    ] => {
                        axes.push(Axis {
                            value: *n == "valAx",
                            ..Axis::default()
                        });
                    }
                    [
                        "chartSpace",
                        "chart",
                        "plotArea",
                        "catAx" | "dateAx" | "valAx" | "serAx",
                        n,
                    ] => {
                        if let Some(a) = axes.last_mut() {
                            match *n {
                                "axId" => a.id = val.unwrap_or_default().to_owned(),
                                "axPos" => a.horizontal = matches!(val, Some("b" | "t")),
                                "delete" => a.deleted = on,
                                _ => {}
                            }
                        }
                    }
                    ["chartSpace", "chart", "plotArea", _, "ser"] => {
                        count += 1;
                        if count > MAX_SERIES {
                            return Err(super::zip::invalid("グラフの系列が多すぎます"));
                        }
                        if let Some(g) = groups.last_mut() {
                            g.series.push(SeriesXml::default());
                        }
                    }
                    ["chartSpace", "chart", "plotArea", _, "ser", rest @ ..] => {
                        let Some(s) = groups.last_mut().and_then(|g| g.series.last_mut()) else {
                            continue;
                        };
                        match rest {
                            ["spPr", "ln", "noFill"] => s.no_line = true,
                            ["marker", "symbol"] => {
                                s.no_marker = val == Some("none");
                                s.marker = !s.no_marker;
                            }
                            [what, k, .., "pt"] => {
                                let r = match *what {
                                    "tx" => &mut s.name,
                                    "cat" | "xVal" => &mut s.cats,
                                    "val" | "yVal" => &mut s.vals,
                                    "bubbleSize" => &mut s.sizes,
                                    _ => continue,
                                };
                                r.literal |= k.ends_with("Lit");
                                let i = t.num::<usize>("idx").unwrap_or(r.points.len());
                                // 番号の飛んだところは空。2 段目以降（番号が戻る）は使わない
                                if i >= r.points.len() && i < MAX_POINTS {
                                    r.points.resize(i, Value::Empty);
                                    r.points.push(Value::Empty);
                                } else {
                                    x.skip()?;
                                    path.pop();
                                }
                            }
                            _ => {}
                        }
                    }
                    ["chartSpace", "chart", "plotArea", _, n] => {
                        if let Some(g) = groups.last_mut() {
                            match *n {
                                "barDir" if val == Some("bar") => g.kind = ChartKind::Bar,
                                "grouping" => {
                                    g.stacking = match val {
                                        Some("stacked") => Stacking::Stacked,
                                        Some("percentStacked") => Stacking::Percent,
                                        _ => Stacking::None,
                                    }
                                }
                                "marker" => g.markers = on,
                                "gapWidth" => {
                                    g.bars.gap = t
                                        .num::<f64>("val")
                                        .map_or(150, |v| v.clamp(0.0, 500.0) as u16);
                                }
                                "overlap" => {
                                    g.bars.overlap = t
                                        .num::<f64>("val")
                                        .map_or(0, |v| v.clamp(-100.0, 100.0) as i16);
                                }
                                "axId" => g.axes.push(val.unwrap_or_default().to_owned()),
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    let Some(first) = groups.first() else {
        return Err(super::zip::invalid("グラフの中身がありません"));
    };
    // 出来高の棒を重ねた株価は、棒の組が先に書いてある
    let stock = groups.iter().any(|g| g.kind == ChartKind::Stock);
    let main_kind = if stock { ChartKind::Stock } else { first.kind };
    c.kind = if other { ChartKind::Other } else { main_kind };
    c.stacking = first.stacking;
    let clean = |s: &str| -> Arc<str> { s.trim().into() };
    c.title = clean(&title);
    // 系列が 1 つで、題名の文字がない（自動の題名）なら系列の名前
    let single = groups.iter().map(|g| g.series.len()).sum::<usize>() == 1;
    c.auto_title = c.title.is_empty() && !untitled && single;
    if c.title.is_empty() && titled && !single {
        // 文字を入れていない題名
        c.title = "グラフ タイトル".into();
    }
    if let Some(g) = groups
        .iter()
        .find(|g| matches!(g.kind, ChartKind::Column | ChartKind::Bar))
    {
        c.bars = g.bars;
    }
    for a in axes.iter().filter(|a| a.value) {
        let i = if !first.axes.contains(&a.id) {
            1
        } else if first.kind.is_xy() && a.horizontal {
            2
        } else {
            0
        };
        c.ranges[i] = a.range;
    }
    let primary: Vec<&Axis> = axes.iter().filter(|a| first.axes.contains(&a.id)).collect();
    let is_x = |a: &Axis| {
        if first.kind.is_xy() {
            a.horizontal
        } else {
            !a.value
        }
    };
    for a in &primary {
        if a.deleted {
            continue;
        }
        if is_x(a) {
            c.x_title = clean(&a.title);
        } else {
            c.y_title = clean(&a.title);
        }
    }
    let main_axes = first.axes.clone();
    for g in groups {
        let secondary = !g.axes.is_empty() && !g.axes.iter().any(|a| main_axes.contains(a));
        for s in g.series {
            let name = match s.name.formula(book) {
                Some(f) => SeriesName::Ref(f),
                None if !s.text.is_empty() => SeriesName::Text(s.text.as_str().into()),
                None => SeriesName::None,
            };
            let Some(vals) = s.vals.formula(book) else {
                continue;
            };
            let line = matches!(
                g.kind,
                ChartKind::Line | ChartKind::Scatter | ChartKind::Radar
            );
            c.series.push(Series {
                name,
                cats: s.cats.formula(book),
                vals,
                kind: (g.kind != main_kind).then_some(g.kind),
                secondary,
                color: if line {
                    s.line_color.or(s.color)
                } else {
                    s.color
                },
                markers: match g.kind {
                    ChartKind::Line => (g.markers && !s.no_marker) || s.marker,
                    ChartKind::Stock => s.marker,
                    _ => g.kind == ChartKind::Scatter && !s.no_marker,
                },
                lines: g.kind == ChartKind::Scatter && !s.no_line,
                sizes: s.sizes.formula(book),
                labels: None,
                label_code: None,
                trends: Vec::new(),
            });
        }
    }
    if b.len() <= MAX_RAW
        && let Ok(root) = Elem::parse(b)
    {
        details(&root, &mut c, theme);
    }
    Ok(c)
}

// ---- 元の XML --------------------------------------------------------------------------

/// タグの位置。
pub(crate) struct Span<'a> {
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// 局所名
    pub(crate) name: &'a str,
    pub(crate) kind: SpanKind,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum SpanKind {
    Open,
    Close,
    Empty,
}

/// 読めることを確かめた XML の、タグの並び。
pub(crate) fn spans(s: &str) -> Vec<Span<'_>> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(k) = memchr::memchr(b'<', &b[i..]) {
        let start = i + k;
        let rest = &s[start..];
        let jump = |pat: &str| rest.find(pat).map_or(rest.len(), |e| e + pat.len());
        if rest.starts_with("<!--") {
            i = start + jump("-->");
            continue;
        }
        if rest.starts_with("<?") {
            i = start + jump("?>");
            continue;
        }
        if rest.starts_with("<![CDATA[") {
            i = start + jump("]]>");
            continue;
        }
        let mut quote = 0u8;
        let len = rest.bytes().position(|c| {
            if quote != 0 {
                if c == quote {
                    quote = 0;
                }
                return false;
            }
            if c == b'"' || c == b'\'' {
                quote = c;
            }
            c == b'>'
        });
        let Some(len) = len else { break };
        let body = &rest[1..len];
        let kind = if body.starts_with('/') {
            SpanKind::Close
        } else if body.ends_with('/') {
            SpanKind::Empty
        } else {
            SpanKind::Open
        };
        let name = body
            .trim_start_matches('/')
            .split(|c: char| c.is_ascii_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        out.push(Span {
            start,
            end: start + len + 1,
            name: name.split_once(':').map_or(name, |x| x.1),
            kind,
        });
        i = start + len + 1;
    }
    out
}

/// 要素を除く。壊れた形なら `None`。
fn without(s: &str, drop: &[&str]) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    let mut cut: Option<(&str, usize)> = None;
    for t in spans(s) {
        match (&mut cut, t.kind) {
            (None, SpanKind::Open) if drop.contains(&t.name) => {
                out.push_str(&s[at..t.start]);
                cut = Some((t.name, 1));
            }
            (None, SpanKind::Empty) if drop.contains(&t.name) => {
                out.push_str(&s[at..t.start]);
                at = t.end;
            }
            (Some((n, k)), SpanKind::Open) if *n == t.name => *k += 1,
            (Some((n, k)), SpanKind::Close) if *n == t.name => {
                *k -= 1;
                if *k == 0 {
                    cut = None;
                    at = t.end;
                }
            }
            _ => {}
        }
    }
    if cut.is_some() {
        return None;
    }
    out.push_str(&s[at..]);
    Some(out)
}

/// 残す XML を作る。`rel` は関連の番号を、部品の並びの番号にする（`None` が残るなら作らない）。
pub(super) fn raw(
    s: &str,
    book: &Workbook,
    rel: &dyn Fn(&str) -> Option<usize>,
) -> Option<RawChart> {
    if s.len() > MAX_RAW {
        return None;
    }
    let s = s.trim_start_matches('\u{FEFF}');
    let s = without(s, &["externalData"])?;
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    for t in spans(&s) {
        if t.kind == SpanKind::Close {
            continue;
        }
        for (k, v) in attrs_of(&s[t.start..t.end]) {
            let is_rel = k.split_once(':').is_some_and(|(p, l)| {
                p != "xmlns" && matches!(l, "embed" | "link" | "id" | "pict")
            });
            if is_rel && !v.is_empty() {
                let p = v.as_ptr() as usize - s.as_ptr() as usize;
                out.push_str(&s[at..p]);
                let _ = write!(out, "{}{}", crate::shape::REL, rel(&unescape(v))?);
                at = p + v.len();
            }
        }
    }
    out.push_str(&s[at..]);
    let mut refs = Vec::new();
    let mut x = Xml::new(out.as_bytes());
    loop {
        match x.next().ok()? {
            Event::Eof => break,
            Event::Start(t) if t.name == "f" => {
                let f = x.text().ok()?;
                refs.push(reference(&f, Vec::new(), book));
            }
            _ => {}
        }
    }
    Some(RawChart {
        xml: out.into(),
        refs,
    })
}

/// 参照を今の位置に置き換えた XML。
fn with_refs(r: &RawChart, text: &dyn Fn(&Formula) -> String) -> String {
    let s = &*r.xml;
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    let mut refs = r.refs.iter();
    let mut open = None;
    for t in spans(s) {
        if t.name != "f" {
            continue;
        }
        match t.kind {
            SpanKind::Open => open = Some(t.end),
            SpanKind::Close => {
                if let (Some(start), Some(f)) = (open.take(), refs.next()) {
                    out.push_str(&s[at..start]);
                    out.push_str(&esc(&text(f)));
                    at = t.start;
                }
            }
            SpanKind::Empty => {
                refs.next();
            }
        }
    }
    out.push_str(&s[at..]);
    out
}

// ---- 書く ------------------------------------------------------------------------------

pub(super) const C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
pub(super) const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const NS: &str = "xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";

struct Out<'a> {
    o: String,
    book: &'a Workbook,
    ctx: &'a Context,
    sheet: usize,
    text: &'a dyn Fn(&Formula) -> String,
}

impl Out<'_> {
    fn cache(&mut self, kind: &str, items: &[Option<String>], fmt: Option<&str>) {
        let _ = write!(self.o, "<c:{kind}>");
        if kind.starts_with("num") {
            let _ = write!(
                self.o,
                "<c:formatCode>{}</c:formatCode>",
                esc(fmt.unwrap_or("General"))
            );
        }
        let _ = write!(self.o, "<c:ptCount val=\"{}\"/>", items.len());
        for (i, v) in items.iter().enumerate() {
            if let Some(v) = v {
                let _ = write!(self.o, "<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", esc(v));
            }
        }
        let _ = write!(self.o, "</c:{kind}>");
    }

    /// 参照と、保存する値。
    fn reference(&mut self, f: &Formula, num: bool, items: &[Option<String>], fmt: Option<&str>) {
        let k = if num { "num" } else { "str" };
        if matches!(&*f.expr, Expr::Opaque(t) if t.starts_with('{')) {
            return self.cache(&format!("{k}Lit"), items, fmt);
        }
        let _ = write!(self.o, "<c:{k}Ref><c:f>{}</c:f>", esc(&(self.text)(f)));
        // 間引いた・全体を読めない範囲の値は入れない（Excel が開いたときに読み直す）
        if items.len() < MAX_POINTS {
            self.cache(&format!("{k}Cache"), items, fmt);
        }
        let _ = write!(self.o, "</c:{k}Ref>");
    }

    /// 参照の左上のセルの表示形式。
    fn format(&self, f: &Formula) -> Option<Arc<str>> {
        let Expr::Ref(r) = &*f.expr else { return None };
        let s = match &r.sheet {
            None => self.book.sheets.get(self.sheet)?,
            Some(n) => self
                .book
                .sheets
                .iter()
                .find(|s| yy_formula::eq_text(&s.name, n))?,
        };
        s.format_source(r.area.r0, r.area.c0)
    }

    fn series(&mut self, i: usize, s: &Series, kind: ChartKind, c: &Chart) {
        let p = points(self.book, self.ctx, self.sheet, s);
        let _ = write!(self.o, "<c:ser><c:idx val=\"{i}\"/><c:order val=\"{i}\"/>");
        match &s.name {
            SeriesName::None => {}
            SeriesName::Text(t) => {
                let _ = write!(self.o, "<c:tx><c:v>{}</c:v></c:tx>", esc(t));
            }
            SeriesName::Ref(f) => {
                self.o.push_str("<c:tx>");
                self.reference(f, false, &[Some(p.name.clone())], None);
                self.o.push_str("</c:tx>");
            }
        }
        let color = s
            .color
            .map(|c| format!("<a:solidFill><a:srgbClr val=\"{c:06X}\"/></a:solidFill>"));
        let line = matches!(
            kind,
            ChartKind::Line | ChartKind::Scatter | ChartKind::Radar | ChartKind::Stock
        );
        if (kind == ChartKind::Scatter && !s.lines) || kind == ChartKind::Stock {
            self.o
                .push_str("<c:spPr><a:ln w=\"25400\"><a:noFill/></a:ln></c:spPr>");
        } else if let Some(c) = &color {
            if line {
                let _ = write!(self.o, "<c:spPr><a:ln w=\"28575\">{c}</a:ln></c:spPr>");
            } else {
                let _ = write!(self.o, "<c:spPr>{c}</c:spPr>");
            }
        }
        if matches!(kind, ChartKind::Column | ChartKind::Bar | ChartKind::Bubble) {
            self.o.push_str("<c:invertIfNegative val=\"0\"/>");
        }
        if line {
            if s.markers {
                self.o
                    .push_str("<c:marker><c:symbol val=\"circle\"/><c:size val=\"5\"/>");
                if let Some(c) = &color {
                    let _ = write!(self.o, "<c:spPr>{c}</c:spPr>");
                }
                self.o.push_str("</c:marker>");
            } else {
                self.o
                    .push_str("<c:marker><c:symbol val=\"none\"/></c:marker>");
            }
        }
        self.o.push_str(&labels_xml(s, c, kind));
        self.o.push_str(&trends_xml(&s.trends, kind));
        let (cat, val) = if kind.is_xy() {
            ("xVal", "yVal")
        } else {
            ("cat", "val")
        };
        let nums = |v: &[Option<f64>]| -> Vec<Option<String>> {
            v.iter().map(|x| x.map(|x| x.to_string())).collect()
        };
        if let Some(c) = &s.cats {
            let num = !p.xs.is_empty() && p.xs.iter().all(Option::is_some);
            let _ = write!(self.o, "<c:{cat}>");
            if num {
                let fmt = self.format(c);
                self.reference(c, true, &nums(&p.xs), fmt.as_deref());
            } else {
                let items: Vec<Option<String>> = p.cats.iter().cloned().map(Some).collect();
                self.reference(c, false, &items, None);
            }
            let _ = write!(self.o, "</c:{cat}>");
        }
        let fmt = self.format(&s.vals);
        let _ = write!(self.o, "<c:{val}>");
        self.reference(&s.vals, true, &nums(&p.vals), fmt.as_deref());
        let _ = write!(self.o, "</c:{val}>");
        if kind == ChartKind::Bubble {
            if let Some(f) = &s.sizes {
                self.o.push_str("<c:bubbleSize>");
                self.reference(f, true, &nums(&p.sizes), None);
                self.o.push_str("</c:bubbleSize>");
            }
            self.o.push_str("<c:bubble3D val=\"0\"/>");
        }
        if line && kind != ChartKind::Radar {
            self.o.push_str("<c:smooth val=\"0\"/>");
        }
        self.o.push_str("</c:ser>");
    }

    fn axis(
        &mut self,
        (scatter, value, second, bar): (bool, bool, bool, bool),
        (title, title_look): (&str, TextLook),
        look: TextLook,
        range: AxisRange,
    ) {
        let (x, y) = if second { (30, 40) } else { (10, 20) };
        let (id, cross) = if value { (y, x) } else { (x, y) };
        let tag = if value || scatter { "valAx" } else { "catAx" };
        // 横棒は軸が入れ替わる
        let pos = match (value != bar, second) {
            (true, false) => "l",
            (true, true) => "r",
            (false, false) => "b",
            (false, true) => "t",
        };
        let hidden = second && !value;
        let _ = write!(
            self.o,
            "<c:{tag}><c:axId val=\"{id}\"/><c:scaling><c:orientation val=\"minMax\"/>"
        );
        for (n, v) in [("max", range.max), ("min", range.min)] {
            if let Some(v) = v {
                let _ = write!(self.o, "<c:{n} val=\"{v}\"/>");
            }
        }
        let _ = write!(
            self.o,
            "</c:scaling><c:delete val=\"{}\"/><c:axPos val=\"{pos}\"/>",
            u8::from(hidden)
        );
        if value && !second {
            self.o.push_str("<c:majorGridlines><c:spPr><a:ln w=\"9525\"><a:solidFill><a:srgbClr val=\"D9D9D9\"/></a:solidFill></a:ln></c:spPr></c:majorGridlines>");
        }
        if !title.is_empty() {
            self.o.push_str(&title_xml(title, &title_look));
        }
        let _ = write!(
            self.o,
            "<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:majorTickMark val=\"none\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"low\"/>{}<c:crossAx val=\"{cross}\"/><c:crosses val=\"{}\"/>",
            text_xml(&look, "c:txPr"),
            if value && second { "max" } else { "autoZero" }
        );
        if value || scatter {
            let _ = write!(
                self.o,
                "<c:crossBetween val=\"{}\"/>",
                if scatter { "midCat" } else { "between" }
            );
            if let Some(v) = range.major {
                let _ = write!(self.o, "<c:majorUnit val=\"{v}\"/>");
            }
        } else {
            self.o.push_str("<c:auto val=\"1\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset val=\"100\"/><c:noMultiLvlLbl val=\"0\"/>");
        }
        let _ = write!(self.o, "</c:{tag}>");
    }
}

/// グラフのもとのピボットテーブル（`[ブック]シート!名前`）があるか。
fn pivot_there(s: &str, book: &Workbook) -> bool {
    let Some(i) = s.find("pivotSource") else {
        return false;
    };
    let Some(name) = s[i..].find("name>").map(|k| &s[i + k + 5..]) else {
        return false;
    };
    let name = unescape(&name[..name.find('<').unwrap_or(0)]).into_owned();
    let Some((sheet, table)) = name.rsplit_once('!') else {
        return false;
    };
    let sheet = sheet.rsplit(']').next().unwrap_or(sheet).trim_matches('\'');
    book.sheets
        .iter()
        .filter(|s| yy_formula::eq_text(&s.name, sheet))
        .any(|s| s.extra.pivots.iter().any(|p| *p.name == *table))
}

/// グラフの XML。`text` は式をファイルの書き方にする。
pub(super) fn chart_xml(
    c: &Chart,
    book: &Workbook,
    ctx: &Context,
    sheet: usize,
    text: &dyn Fn(&Formula) -> String,
) -> String {
    if let Some(r) = &c.raw {
        let mut s = with_refs(r, text);
        // もとのピボットテーブルがなくなったグラフは、ふつうのグラフにする
        if s.contains("pivotSource") && !pivot_there(&s, book) {
            s = without(&s, &["pivotSource", "pivotFmts"]).unwrap_or(s);
        }
        return if s.starts_with("<?xml") {
            s
        } else {
            format!("{}{s}", super::write::HEAD)
        };
    }
    if c.kind.is_ex() || c.ex_other {
        return super::chartex::chart_xml(c, book, ctx, sheet, text);
    }
    // 大きさを書かないと、Excel は古い既定（題名 18・ほか 10 ポイント）で出す
    let mut sized = c.clone();
    let l = &mut sized.looks;
    l.title.size = l.title.size.or(match l.all.size {
        Some(_) => None,
        None => Some(14.0),
    });
    l.all.size = l.all.size.or(Some(9.0));
    let c = &sized;
    let mut w = Out {
        o: String::from(super::write::HEAD),
        book,
        ctx,
        sheet,
        text,
    };
    let _ = write!(
        w.o,
        "<c:chartSpace {NS}><c:roundedCorners val=\"0\"/><c:chart>"
    );
    if c.title.is_empty() && c.auto_title {
        w.o.push_str("<c:title><c:overlay val=\"0\"/></c:title><c:autoTitleDeleted val=\"0\"/>");
    } else if c.title.is_empty() {
        w.o.push_str("<c:autoTitleDeleted val=\"1\"/>");
    } else {
        w.o.push_str(&title_xml(&c.title, &c.looks.title));
        w.o.push_str("<c:autoTitleDeleted val=\"0\"/>");
    }
    w.o.push_str("<c:plotArea><c:layout/>");
    // 種類と軸ごとにまとめる
    let round = c.kind.is_round();
    let mut groups: Vec<(ChartKind, bool)> = Vec::new();
    let key = |s: &Series| {
        if round {
            (c.kind, false)
        } else {
            (s.kind.unwrap_or(c.kind), s.secondary)
        }
    };
    // 第 1 軸の組を先に
    for second in [false, true] {
        for s in &c.series {
            let k = key(s);
            if k.1 == second && !groups.contains(&k) {
                groups.push(k);
            }
        }
    }
    if c.kind == ChartKind::Surface {
        // 立体の向きは、中身より前に書く
        let p = &c.plus;
        let (up, turn, near) = if p.flat {
            (90.0, 0.0, 0.0)
        } else {
            (p.rot[0], p.rot[1], p.view)
        };
        let view = format!(
            "<c:view3D><c:rotX val=\"{up}\"/><c:rotY val=\"{turn}\"/><c:depthPercent val=\"{}\"/><c:rAngAx val=\"{}\"/><c:perspective val=\"{near}\"/></c:view3D>",
            p.depth,
            u8::from(p.right_angle)
        );
        let at = w.o.len() - "<c:plotArea><c:layout/>".len();
        w.o.insert_str(at, &view);
    }
    for &(kind, second) in &groups {
        let tag = match kind {
            ChartKind::Column | ChartKind::Bar | ChartKind::Other => "barChart",
            ChartKind::Line => "lineChart",
            ChartKind::Area => "areaChart",
            ChartKind::Pie => "pieChart",
            ChartKind::Doughnut => "doughnutChart",
            ChartKind::Scatter => "scatterChart",
            ChartKind::Bubble => "bubbleChart",
            ChartKind::Radar => "radarChart",
            ChartKind::Stock => "stockChart",
            ChartKind::Surface if c.plus.flat => "surfaceChart",
            ChartKind::Surface => "surface3DChart",
            ChartKind::OfPie => "ofPieChart",
            // ほかの種類は、別の形の部品に書く
            _ => "barChart",
        };
        let _ = write!(w.o, "<c:{tag}>");
        let grouping = match (c.stacking, tag) {
            (Stacking::Stacked, _) => "stacked",
            (Stacking::Percent, _) => "percentStacked",
            (_, "barChart") => "clustered",
            _ => "standard",
        };
        match tag {
            "barChart" => {
                let dir = if kind == ChartKind::Bar { "bar" } else { "col" };
                let _ = write!(
                    w.o,
                    "<c:barDir val=\"{dir}\"/><c:grouping val=\"{grouping}\"/>"
                );
            }
            "lineChart" | "areaChart" => {
                let _ = write!(w.o, "<c:grouping val=\"{grouping}\"/>");
            }
            "scatterChart" => w.o.push_str("<c:scatterStyle val=\"lineMarker\"/>"),
            "radarChart" => w.o.push_str("<c:radarStyle val=\"marker\"/>"),
            "surfaceChart" | "surface3DChart" => {
                let _ = write!(w.o, "<c:wireframe val=\"{}\"/>", u8::from(c.plus.wire));
            }
            "ofPieChart" => {
                let t = if c.plus.bar { "bar" } else { "pie" };
                let _ = write!(w.o, "<c:ofPieType val=\"{t}\"/>");
            }
            _ => {}
        }
        if !matches!(kind, ChartKind::Stock | ChartKind::Surface) {
            let _ = write!(w.o, "<c:varyColors val=\"{}\"/>", u8::from(round));
        }
        for (i, s) in c.series.iter().enumerate() {
            if key(s) == (kind, second) {
                w.series(i, s, kind, c);
            }
        }
        match tag {
            "barChart" => {
                let _ = write!(
                    w.o,
                    "<c:gapWidth val=\"{}\"/><c:overlap val=\"{}\"/>",
                    c.bars.gap, c.bars.overlap
                );
            }
            "lineChart" => w.o.push_str("<c:marker val=\"1\"/>"),
            "bubbleChart" => w.o.push_str("<c:bubbleScale val=\"100\"/>"),
            "stockChart" => {
                let dark = "<a:solidFill><a:srgbClr val=\"404040\"/></a:solidFill>";
                let line = format!("<a:ln w=\"9525\">{dark}</a:ln>");
                if c.plus.hilo {
                    let _ = write!(w.o, "<c:hiLowLines><c:spPr>{line}</c:spPr></c:hiLowLines>");
                }
                if c.plus.updown {
                    let fill = |v: Option<u32>, d: u32| {
                        let v = v.unwrap_or(d);
                        format!(
                            "<c:spPr><a:solidFill><a:srgbClr val=\"{v:06X}\"/></a:solidFill>{line}</c:spPr>"
                        )
                    };
                    let _ = write!(
                        w.o,
                        "<c:upDownBars><c:gapWidth val=\"{}\"/><c:upBars>{}</c:upBars><c:downBars>{}</c:downBars></c:upDownBars>",
                        c.plus.gap,
                        fill(c.plus.up, 0xFF_FFFF),
                        fill(c.plus.down, 0x40_4040)
                    );
                }
            }
            "surfaceChart" | "surface3DChart" => {
                w.o.push_str("<c:bandFmts>");
                for (i, b) in c.plus.bands.iter().enumerate() {
                    if let Some(b) = b {
                        let b = format!("<a:solidFill><a:srgbClr val=\"{b:06X}\"/></a:solidFill>");
                        let b = if c.plus.wire {
                            format!("<a:ln>{b}</a:ln>")
                        } else {
                            b
                        };
                        let _ = write!(
                            w.o,
                            "<c:bandFmt><c:idx val=\"{i}\"/><c:spPr>{b}</c:spPr></c:bandFmt>"
                        );
                    }
                }
                w.o.push_str("</c:bandFmts>");
            }
            "ofPieChart" => {
                let (kind, at) = match &c.plus.split {
                    Split::Auto => ("", None),
                    Split::Last(n) => ("pos", Some(*n as f64)),
                    Split::Below(v) => ("val", Some(*v)),
                    Split::Percent(v) => ("percent", Some(*v)),
                    Split::Picked(_) => ("cust", None),
                };
                let _ = write!(w.o, "<c:gapWidth val=\"{}\"/>", c.plus.gap);
                if !kind.is_empty() {
                    let _ = write!(w.o, "<c:splitType val=\"{kind}\"/>");
                }
                if let Some(v) = at {
                    let _ = write!(w.o, "<c:splitPos val=\"{v}\"/>");
                }
                if let Split::Picked(l) = &c.plus.split {
                    w.o.push_str("<c:custSplit>");
                    for i in l {
                        let _ = write!(w.o, "<c:secondPiePt val=\"{i}\"/>");
                    }
                    w.o.push_str("</c:custSplit>");
                }
                let _ = write!(
                    w.o,
                    "<c:secondPieSize val=\"{}\"/><c:serLines><c:spPr><a:ln w=\"9525\"><a:solidFill><a:srgbClr val=\"A6A6A6\"/></a:solidFill></a:ln></c:spPr></c:serLines>",
                    c.plus.size
                );
            }
            "pieChart" => w.o.push_str("<c:firstSliceAng val=\"0\"/>"),
            "doughnutChart" => {
                w.o.push_str("<c:firstSliceAng val=\"0\"/><c:holeSize val=\"50\"/>")
            }
            _ => {}
        }
        if !round {
            let (x, y) = if second { (30, 40) } else { (10, 20) };
            let _ = write!(w.o, "<c:axId val=\"{x}\"/><c:axId val=\"{y}\"/>");
            if kind == ChartKind::Surface {
                w.o.push_str("<c:axId val=\"50\"/>");
            }
        }
        let _ = write!(w.o, "</c:{tag}>");
    }
    if !round {
        for second in [false, true] {
            let Some(&(kind, _)) = groups.iter().find(|g| g.1 == second) else {
                continue;
            };
            let (scatter, bar) = (kind.is_xy(), kind == ChartKind::Bar);
            let looks = c.looks.axis_titles;
            let ticks = c.looks.ticks;
            let (x, y) = if second {
                ("", "")
            } else {
                (&*c.x_title, &*c.y_title)
            };
            let across = if scatter && !second {
                c.ranges[2]
            } else {
                AxisRange::default()
            };
            w.axis(
                (scatter, false, second, bar),
                (x, looks[0]),
                ticks[0],
                across,
            );
            let range = c.ranges[usize::from(second)];
            w.axis((scatter, true, second, bar), (y, looks[1]), ticks[1], range);
            if kind == ChartKind::Surface {
                let _ = write!(
                    w.o,
                    "<c:serAx><c:axId val=\"50\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"b\"/><c:majorTickMark val=\"none\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/>{}<c:crossAx val=\"10\"/><c:crosses val=\"autoZero\"/></c:serAx>",
                    text_xml(&ticks[0], "c:txPr")
                );
            }
        }
    }
    w.o.push_str("</c:plotArea>");
    w.o.push_str(&legend_xml(c.legend, &c.looks.legend));
    w.o.push_str("<c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart>");
    w.o.push_str(&text_xml(&c.looks.all, "c:txPr"));
    w.o.push_str("</c:chartSpace>");
    w.o
}

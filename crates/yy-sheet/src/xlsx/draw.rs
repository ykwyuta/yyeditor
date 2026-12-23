//! 図（`drawingN.xml`）とグラフ（`chartN.xml`）の読み書き。
//!
//! 読んだグラフは、描くのに使う項目を取り出したうえで元の XML も残す。書き戻すときは参照（`<c:f>`）だけを
//! 今の位置に置き換える。ほかの部品を参照する要素（外部のデータ・画像など）は外す。

use std::fmt::Write as _;
use std::io;
use std::sync::Arc;

use yy_formula::Expr;

use super::read::{MAX_PART, rels};
use super::styles::{Theme, hex, tint};
use super::xml::{Event, Xml, esc, unescape};
use super::zip::Zip;
use super::{Lost, MAX_COLS, MAX_ROWS, PX, col_emu, row_emu};
use crate::chart::{
    Chart, ChartKind, Corner, Legend, MAX_CHARTS, MAX_POINTS, MAX_SERIES, RawChart, Series,
    SeriesName, Stacking, points,
};
use crate::formula::{Formula, Kept, find_name};
use crate::{Context, Sheet, Value, Workbook};

/// 元の XML を残すグラフの大きさの上限。
const MAX_RAW: usize = 8 << 20;

// ---- 図 --------------------------------------------------------------------------------

#[derive(Default)]
struct Anchor {
    from: Mark,
    to: Option<Mark>,
    ext: Option<(f64, f64)>,
    pos: Option<(f64, f64)>,
    name: String,
    rel: Option<String>,
}

#[derive(Clone, Copy, Default)]
struct Mark {
    col: u32,
    row: u64,
    dx: f64,
    dy: f64,
}

/// EMU の座標を角の位置にする（`from` から右下へ数える）。
fn walk(s: &Sheet, from: Corner, w: f64, h: f64) -> Corner {
    let (mut c, mut r) = (from.col, from.row);
    let mut x = f64::from(from.x) * col_emu(s, c) + w.max(0.0);
    let mut y = f64::from(from.y) * row_emu(s, r) + h.max(0.0);
    while x >= col_emu(s, c) && c + 1 < MAX_COLS {
        x -= col_emu(s, c);
        c += 1;
    }
    let mut n = 0;
    while y >= row_emu(s, r) && r + 1 < MAX_ROWS && n < 100_000 {
        y -= row_emu(s, r);
        r += 1;
        n += 1;
    }
    Corner {
        row: r,
        col: c,
        x: (x / col_emu(s, c)).clamp(0.0, 1.0) as f32,
        y: (y / row_emu(s, r)).clamp(0.0, 1.0) as f32,
    }
}

impl Mark {
    fn corner(self, s: &Sheet) -> Corner {
        let col = self.col.min(MAX_COLS - 1);
        let row = self.row.min(MAX_ROWS - 1);
        let part = |d: f64, all: f64| {
            if d.is_finite() {
                (d / all).clamp(0.0, 1.0) as f32
            } else {
                0.0
            }
        };
        Corner {
            row,
            col,
            x: part(self.dx, col_emu(s, col)),
            y: part(self.dy, row_emu(s, row)),
        }
    }
}

/// 図からグラフを読む（画像・図形は数えるだけ）。
pub(super) fn read(
    zip: &Zip,
    part: &str,
    index: usize,
    book: &Workbook,
    theme: &Theme,
    lost: &mut Lost,
) -> io::Result<Vec<Chart>> {
    let Some(b) = zip.read(part, MAX_PART)? else {
        return Ok(Vec::new());
    };
    let links = rels(zip, part)?;
    let sheet = &book.sheets[index];
    let mut out = Vec::new();
    let mut x = Xml::new(&b[..]);
    let mut anchor: Option<Anchor> = None;
    // `from`・`to` の中か
    let mut to = false;
    let mut field: Option<&'static str> = None;
    loop {
        match x.next()? {
            Event::Eof => return Ok(out),
            Event::Text(t) => {
                let Some(a) = &mut anchor else { continue };
                let m = if to {
                    a.to.get_or_insert_default()
                } else {
                    &mut a.from
                };
                let t = t.trim();
                match field {
                    Some("col") => m.col = t.parse().unwrap_or(0),
                    Some("row") => m.row = t.parse().unwrap_or(0),
                    Some("colOff") => m.dx = t.parse().unwrap_or(0.0),
                    Some("rowOff") => m.dy = t.parse().unwrap_or(0.0),
                    _ => {}
                }
            }
            Event::End(n) => {
                field = None;
                if !matches!(n, "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor") {
                    continue;
                }
                let Some(a) = anchor.take() else { continue };
                let Some(rel) = a.rel else { continue };
                let Some(link) = links.iter().find(|r| r.id == rel) else {
                    continue;
                };
                if link.kind != "chart" || link.external {
                    lost.add("新しい種類のグラフ（ウォーターフォール・ツリーマップなど）");
                    continue;
                }
                let Some(xml) = zip.read(&link.target, MAX_PART)? else {
                    continue;
                };
                if out.len() >= MAX_CHARTS {
                    lost.add("多すぎるグラフ");
                    continue;
                }
                let mut c = match chart(&xml, book, theme) {
                    Ok(c) => c,
                    Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                        lost.add("読めないグラフ");
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                if c.kind == ChartKind::Other && c.raw.is_none() {
                    lost.add("画像などを含む、表示できない種類のグラフ");
                    continue;
                }
                c.name = a.name.as_str().into();
                c.from = match a.pos {
                    Some((px, py)) => walk(sheet, Corner::default(), px, py),
                    None => a.from.corner(sheet),
                };
                c.to = match (a.to, a.ext) {
                    (Some(t), _) => t.corner(sheet),
                    (None, Some((w, h))) => walk(sheet, c.from, w, h),
                    _ => walk(sheet, c.from, 480.0 * PX, 288.0 * PX),
                };
                if (c.to.row, c.to.col) < (c.from.row, c.from.col) || c.to.col < c.from.col {
                    c.to = walk(sheet, c.from, 480.0 * PX, 288.0 * PX);
                }
                out.push(c);
            }
            Event::Start(t) => match t.name {
                "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor" => {
                    anchor = Some(Anchor::default());
                    to = false;
                }
                "Fallback" => x.skip()?,
                "from" => to = false,
                "to" => to = true,
                "col" => field = Some("col"),
                "row" => field = Some("row"),
                "colOff" => field = Some("colOff"),
                "rowOff" => field = Some("rowOff"),
                "pos" | "ext" if t.prefix == "xdr" || t.prefix.is_empty() => {
                    if let Some(a) = &mut anchor {
                        if t.name == "pos" {
                            a.pos = t.num("x").zip(t.num("y"));
                        } else if a.ext.is_none() {
                            a.ext = t.num("cx").zip(t.num("cy"));
                        }
                    }
                }
                "cNvPr" => {
                    if let Some(a) = &mut anchor
                        && a.name.is_empty()
                    {
                        a.name = t.attr("name").unwrap_or_default().into_owned();
                    }
                }
                "chart" => {
                    if let Some(a) = &mut anchor {
                        if a.rel.is_none() {
                            a.rel = t.rel("id").map(|s| s.into_owned());
                        } else {
                            lost.add("グループにまとめた図形");
                        }
                    }
                }
                "pic" => lost.add("画像"),
                "sp" | "cxnSp" => {
                    lost.add("図形・テキストボックス");
                    x.skip()?;
                }
                _ => {}
            },
            _ => {}
        }
    }
}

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
            // 直接書かれた値
            let items: Vec<String> = self
                .points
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
                rows: self.points.len() as u32,
                cols: 1,
                values: self.points,
                array: false,
            }));
            return Some(f);
        }
        Some(reference(&self.f, self.points, book))
    }
}

/// 参照の文字列（`Sheet1!$A$1:$A$3`）を読む。値を引けない参照なら、保存されていた点を持たせる。
fn reference(text: &str, points: Vec<Value>, book: &Workbook) -> Formula {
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
}

#[derive(Default)]
struct SeriesXml {
    name: RefXml,
    text: String,
    cats: RefXml,
    vals: RefXml,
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
                        clr = clr.map(|c| tint(c, if t.name == "lumOff" { v } else { v - 1.0 }));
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
    c.kind = if other { ChartKind::Other } else { first.kind };
    c.stacking = first.stacking;
    let clean = |s: &str| -> Arc<str> { s.trim().into() };
    c.title = clean(&title);
    // 系列が 1 つで、題名の文字がない（自動の題名）なら系列の名前
    c.auto_title = title.is_empty()
        && has_element(b, b"title")
        && groups.iter().map(|g| g.series.len()).sum::<usize>() == 1;
    let primary: Vec<&Axis> = axes.iter().filter(|a| first.axes.contains(&a.id)).collect();
    let is_x = |a: &Axis| {
        if first.kind == ChartKind::Scatter {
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
    let main_kind = first.kind;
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
            let line = matches!(g.kind, ChartKind::Line | ChartKind::Scatter);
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
                    _ => g.kind == ChartKind::Scatter && !s.no_marker,
                },
                lines: g.kind == ChartKind::Scatter && !s.no_line,
            });
        }
    }
    c.raw = std::str::from_utf8(b).ok().and_then(|s| raw(s, book));
    Ok(c)
}

fn has_element(b: &[u8], name: &[u8]) -> bool {
    memchr::memmem::find_iter(b, name).any(|i| i > 0 && matches!(b[i - 1], b':' | b'<'))
}

// ---- 元の XML --------------------------------------------------------------------------

/// タグの位置。
struct Span<'a> {
    start: usize,
    end: usize,
    /// 局所名
    name: &'a str,
    kind: SpanKind,
}

#[derive(Clone, Copy, PartialEq)]
enum SpanKind {
    Open,
    Close,
    Empty,
}

/// 読めることを確かめた XML の、タグの並び。
fn spans(s: &str) -> Vec<Span<'_>> {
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

/// 残す XML を作る（ほかの部品への参照が残るなら `None`）。
fn raw(s: &str, book: &Workbook) -> Option<RawChart> {
    if s.len() > MAX_RAW {
        return None;
    }
    let s = s.trim_start_matches('\u{FEFF}');
    let drop = ["externalData", "userShapes", "pivotSource", "pivotFmts"];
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
    // 画像・リンクなどの関連が残るなら使えない（書き出すと壊れたファイルになる）
    let mut refs = Vec::new();
    let mut x = Xml::new(out.as_bytes());
    loop {
        match x.next().ok()? {
            Event::Eof => break,
            Event::Start(t) => {
                if t.attrs().any(|(k, _)| {
                    k.split_once(':')
                        .is_some_and(|(p, l)| p != "xmlns" && matches!(l, "embed" | "link" | "id"))
                }) {
                    return None;
                }
                if t.name == "f" {
                    let f = x.text().ok()?;
                    refs.push(reference(&f, Vec::new(), book));
                }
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

const NS: &str = "xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";

/// 図の XML（`rId1` から順にグラフ）。
pub(super) fn drawing(s: &Sheet) -> String {
    let mut o = String::from(super::write::HEAD);
    o.push_str("<xdr:wsDr xmlns:xdr=\"http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\">");
    let last = Corner {
        row: MAX_ROWS - 1,
        col: MAX_COLS - 1,
        x: 1.0,
        y: 1.0,
    };
    for (i, c) in s.charts.iter().enumerate() {
        o.push_str("<xdr:twoCellAnchor>");
        for (n, p) in [("from", c.from), ("to", c.to)] {
            let p = Corner {
                row: p.row.min(last.row),
                col: p.col.min(last.col),
                ..p
            };
            let _ = write!(
                o,
                "<xdr:{n}><xdr:col>{}</xdr:col><xdr:colOff>{}</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>{}</xdr:rowOff></xdr:{n}>",
                p.col,
                (f64::from(p.x.clamp(0.0, 1.0)) * col_emu(s, p.col)) as i64,
                p.row,
                (f64::from(p.y.clamp(0.0, 1.0)) * row_emu(s, p.row)) as i64,
            );
        }
        let name = if c.name.is_empty() {
            format!("グラフ {}", i + 1)
        } else {
            c.name.to_string()
        };
        let _ = write!(
            o,
            "<xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"{}\" name=\"{}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></xdr:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"><c:chart xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" r:id=\"rId{}\"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor>",
            i + 2,
            esc(&name),
            i + 1
        );
    }
    o.push_str("</xdr:wsDr>");
    o
}

struct Out<'a> {
    o: String,
    book: &'a Workbook,
    ctx: &'a Context,
    sheet: usize,
    text: &'a dyn Fn(&Formula) -> String,
}

fn rich(t: &str) -> String {
    let mut o = String::from("<c:title><c:tx><c:rich><a:bodyPr/><a:p>");
    for (i, l) in t.lines().enumerate() {
        if i > 0 {
            o.push_str("</a:p><a:p>");
        }
        let _ = write!(o, "<a:r><a:rPr lang=\"ja-JP\"/><a:t>{}</a:t></a:r>", esc(l));
    }
    o.push_str("</a:p></c:rich></c:tx><c:overlay val=\"0\"/></c:title>");
    o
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

    fn series(&mut self, i: usize, s: &Series, kind: ChartKind) {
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
        let line = matches!(kind, ChartKind::Line | ChartKind::Scatter);
        if kind == ChartKind::Scatter && !s.lines {
            self.o
                .push_str("<c:spPr><a:ln w=\"25400\"><a:noFill/></a:ln></c:spPr>");
        } else if let Some(c) = &color {
            if line {
                let _ = write!(self.o, "<c:spPr><a:ln w=\"28575\">{c}</a:ln></c:spPr>");
            } else {
                let _ = write!(self.o, "<c:spPr>{c}</c:spPr>");
            }
        }
        if matches!(kind, ChartKind::Column | ChartKind::Bar) {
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
        let (cat, val) = if kind == ChartKind::Scatter {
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
        if line {
            self.o.push_str("<c:smooth val=\"0\"/>");
        }
        self.o.push_str("</c:ser>");
    }

    fn axis(&mut self, scatter: bool, value: bool, second: bool, bar: bool, title: &str) {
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
            "<c:{tag}><c:axId val=\"{id}\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"{}\"/><c:axPos val=\"{pos}\"/>",
            u8::from(hidden)
        );
        if value && !second {
            self.o.push_str("<c:majorGridlines><c:spPr><a:ln w=\"9525\"><a:solidFill><a:srgbClr val=\"D9D9D9\"/></a:solidFill></a:ln></c:spPr></c:majorGridlines>");
        }
        if !title.is_empty() {
            self.o.push_str(&rich(title));
        }
        let _ = write!(
            self.o,
            "<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:majorTickMark val=\"none\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"low\"/><c:crossAx val=\"{cross}\"/><c:crosses val=\"{}\"/>",
            if value && second { "max" } else { "autoZero" }
        );
        if value || scatter {
            let _ = write!(
                self.o,
                "<c:crossBetween val=\"{}\"/>",
                if scatter { "midCat" } else { "between" }
            );
        } else {
            self.o.push_str("<c:auto val=\"1\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset val=\"100\"/><c:noMultiLvlLbl val=\"0\"/>");
        }
        let _ = write!(self.o, "</c:{tag}>");
    }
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
        let s = with_refs(r, text);
        return if s.starts_with("<?xml") {
            s
        } else {
            format!("{}{s}", super::write::HEAD)
        };
    }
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
        w.o.push_str(&rich(&c.title));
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
    for &(kind, second) in &groups {
        let tag = match kind {
            ChartKind::Column | ChartKind::Bar | ChartKind::Other => "barChart",
            ChartKind::Line => "lineChart",
            ChartKind::Area => "areaChart",
            ChartKind::Pie => "pieChart",
            ChartKind::Doughnut => "doughnutChart",
            ChartKind::Scatter => "scatterChart",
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
            _ => {}
        }
        let _ = write!(w.o, "<c:varyColors val=\"{}\"/>", u8::from(round));
        for (i, s) in c.series.iter().enumerate() {
            if key(s) == (kind, second) {
                w.series(i, s, kind);
            }
        }
        match tag {
            "barChart" => {
                w.o.push_str("<c:gapWidth val=\"100\"/>");
                if c.stacking != Stacking::None {
                    w.o.push_str("<c:overlap val=\"100\"/>");
                }
            }
            "lineChart" => w.o.push_str("<c:marker val=\"1\"/>"),
            "pieChart" => w.o.push_str("<c:firstSliceAng val=\"0\"/>"),
            "doughnutChart" => {
                w.o.push_str("<c:firstSliceAng val=\"0\"/><c:holeSize val=\"50\"/>")
            }
            _ => {}
        }
        if !round {
            let (x, y) = if second { (30, 40) } else { (10, 20) };
            let _ = write!(w.o, "<c:axId val=\"{x}\"/><c:axId val=\"{y}\"/>");
        }
        let _ = write!(w.o, "</c:{tag}>");
    }
    if !round {
        for second in [false, true] {
            let Some(&(kind, _)) = groups.iter().find(|g| g.1 == second) else {
                continue;
            };
            let (scatter, bar) = (kind == ChartKind::Scatter, kind == ChartKind::Bar);
            let (x, y) = if second {
                ("", "")
            } else {
                (&*c.x_title, &*c.y_title)
            };
            w.axis(scatter, false, second, bar, x);
            w.axis(scatter, true, second, bar, y);
        }
    }
    w.o.push_str("</c:plotArea>");
    let legend = match c.legend {
        Legend::None => "",
        Legend::Right => "r",
        Legend::Bottom => "b",
        Legend::Top => "t",
        Legend::Left => "l",
    };
    if !legend.is_empty() {
        let _ = write!(
            w.o,
            "<c:legend><c:legendPos val=\"{legend}\"/><c:overlay val=\"0\"/></c:legend>"
        );
    }
    w.o.push_str(
        "<c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart></c:chartSpace>",
    );
    w.o
}

//! グラフの文字の書式・データ ラベル・近似曲線の読み書きと、元の XML の書き換え。
//!
//! Excel で作ったグラフを変えるときは、変えたところだけを元の XML に入れる。種類を変えたときは作り
//! 直し、題名・凡例・軸・グラフ全体の書式を元の XML から移す。

use std::fmt::Write as _;

use super::draw::{A, C, chart_xml, raw};
use super::styles::{Theme, hex};
use super::xml::{Elem, esc};
use crate::chart::{
    Chart, ChartKind, LabelPos, Labels, Legend, Looks, Plus, Series, Split, TextLook, Trend,
    TrendKind,
};
use crate::formula::Formula;
use crate::{Arc, Context, Workbook};

// ---- 読む ------------------------------------------------------------------------------

fn val(e: &Elem, name: &str) -> Option<String> {
    e.kid(name).map(|k| k.str("val"))
}

fn num(e: &Elem, name: &str) -> Option<f64> {
    let v: f64 = val(e, name)?.trim().parse().ok()?;
    v.is_finite().then_some(v)
}

/// 子が真か（`val` を書かなければ真）。
fn on(e: &Elem, name: &str) -> bool {
    e.kid(name)
        .is_some_and(|k| k.tag().flag("val").unwrap_or(true))
}

/// 塗りの要素の色。
pub(super) fn fill(e: &Elem, theme: &Theme) -> Option<u32> {
    let c = e.kid("solidFill")?.kids.first()?;
    let mut v = match c.name.as_str() {
        "srgbClr" => hex(&c.str("val"))?,
        "sysClr" => hex(&c.str("lastClr"))?,
        "schemeClr" => theme.named(&c.str("val"))?,
        _ => return None,
    };
    for m in &c.kids {
        let x = m.str("val").parse::<f64>().unwrap_or(100_000.0) / 100_000.0;
        v = match m.name.as_str() {
            "lumMod" => crate::shape::lum(v, x, 0.0, 1.0),
            "lumOff" => crate::shape::lum(v, 1.0, x, 1.0),
            _ => v,
        };
    }
    Some(v)
}

fn run_look(e: &Elem, theme: &Theme) -> TextLook {
    TextLook {
        size: e
            .str("sz")
            .parse::<f32>()
            .ok()
            .filter(|s| (100.0..=400_000.0).contains(s))
            .map(|s| s / 100.0),
        color: fill(e, theme),
        bold: e.tag().flag("b"),
    }
}

/// `txPr`・`rich` の文字の書式。
pub(super) fn text_look(e: Option<&Elem>, theme: &Theme) -> TextLook {
    let Some(p) = e.and_then(|e| e.kid("p")) else {
        return TextLook::default();
    };
    let base = p.kid("pPr").and_then(|p| p.kid("defRPr"));
    let base = base.map_or(TextLook::default(), |r| run_look(r, theme));
    let own = p.kid("r").and_then(|r| r.kid("rPr"));
    own.map_or(base, |r| run_look(r, theme).or(base))
}

fn title_look(t: Option<&Elem>, theme: &Theme) -> TextLook {
    let Some(t) = t else {
        return TextLook::default();
    };
    let rich = t.kid("tx").and_then(|t| t.kid("rich"));
    text_look(rich.or_else(|| t.kid("txPr")), theme)
}

pub(super) fn labels(e: Option<&Elem>, theme: &Theme) -> Option<Labels> {
    let e = e?;
    if on(e, "delete") {
        return None;
    }
    let l = Labels {
        value: on(e, "showVal"),
        category: on(e, "showCatName"),
        series: on(e, "showSerName"),
        percent: on(e, "showPercent"),
        pos: val(e, "dLblPos").map_or(LabelPos::Auto, |v| pos(&v)),
        look: text_look(e.kid("txPr"), theme),
    };
    (l.value || l.category || l.series || l.percent).then_some(l)
}

pub(super) fn pos(v: &str) -> LabelPos {
    let hit = LabelPos::ALL.iter().find(|p| p.2 == v);
    hit.map_or(LabelPos::Auto, |p| p.0)
}

fn trend(e: &Elem, theme: &Theme) -> Trend {
    let n = |name: &str, default: u8| num(e, name).map_or(default, |v| v.clamp(2.0, 255.0) as u8);
    Trend {
        kind: match val(e, "trendlineType").as_deref() {
            Some("exp") => TrendKind::Exponential,
            Some("log") => TrendKind::Logarithmic,
            Some("power") => TrendKind::Power,
            Some("poly") => TrendKind::Polynomial(n("order", 2).min(6)),
            Some("movingAvg") => TrendKind::Average(n("period", 2)),
            _ => TrendKind::Linear,
        },
        name: e.kid("name").map_or(String::new(), |n| n.text.clone()),
        ahead: num(e, "forward").unwrap_or(0.0).max(0.0),
        back: num(e, "backward").unwrap_or(0.0).max(0.0),
        equation: on(e, "dispEq"),
        r2: on(e, "dispRSqr"),
        color: e
            .kid("spPr")
            .and_then(|s| s.kid("ln"))
            .and_then(|l| fill(l, theme)),
    }
}

/// 値のある系列（読んだグラフの系列と同じ並び）。
fn series(root: &Elem) -> Vec<(&Elem, &Elem)> {
    let plot = root.kid("chart").and_then(|c| c.kid("plotArea"));
    let groups = plot.into_iter().flat_map(|p| &p.kids);
    groups
        .filter(|g| g.name.ends_with("Chart"))
        .flat_map(|g| g.all("ser").map(move |s| (g, s)))
        .filter(|(_, s)| has_values(s))
        .collect()
}

fn has_values(s: &Elem) -> bool {
    let v = s.kid("val").or_else(|| s.kid("yVal"));
    v.is_some_and(|v| {
        v.kids.iter().any(|r| {
            let f = r.kid("f").is_some_and(|f| !f.text.trim().is_empty());
            f || r.name.ends_with("Lit") && r.kid("pt").is_some()
                || r.kids.iter().any(|c| c.kid("pt").is_some())
        })
    })
}

/// 軸の役割（0: 項目・横、1: 値・縦）と、その要素。第 1 軸だけ。
fn axes(root: &Elem, xy: bool) -> [Option<&Elem>; 2] {
    let mut out = [None, None];
    let Some(plot) = root.kid("chart").and_then(|c| c.kid("plotArea")) else {
        return out;
    };
    let group = plot.kids.iter().find(|g| g.name.ends_with("Chart"));
    let ids: Vec<String> = group
        .into_iter()
        .flat_map(|g| g.all("axId"))
        .map(|a| a.str("val"))
        .collect();
    for a in plot.kids.iter().filter(|a| a.name.ends_with("Ax")) {
        if !val(a, "axId").is_some_and(|i| ids.contains(&i)) {
            continue;
        }
        let across = matches!(val(a, "axPos").as_deref(), Some("b" | "t"));
        let k = if xy { !across } else { a.name == "valAx" };
        out[usize::from(k)].get_or_insert(a);
    }
    out
}

/// 決めてある表示形式（セルと同じにするものは `None`）。
fn code(e: &Elem) -> Option<Arc<str>> {
    let f = e.kid("numFmt")?;
    let linked = f.tag().flag("sourceLinked").unwrap_or(false);
    let c = f.str("formatCode");
    (!linked && !c.is_empty()).then(|| c.as_str().into())
}

/// 値の軸の表示形式（第 1 軸・第 2 軸・散布図の横軸）。
fn codes(root: &Elem, xy: bool) -> [Option<Arc<str>>; 3] {
    let mut out = [None, None, None];
    let Some(plot) = root.kid("chart").and_then(|c| c.kid("plotArea")) else {
        return out;
    };
    let first: Vec<String> = (plot.kids.iter().find(|g| g.name.ends_with("Chart")))
        .into_iter()
        .flat_map(|g| g.all("axId"))
        .map(|a| a.str("val"))
        .collect();
    for a in plot.all("valAx") {
        let main = val(a, "axId").is_some_and(|i| first.contains(&i));
        let across = matches!(val(a, "axPos").as_deref(), Some("b" | "t"));
        let k = match (xy && across, main) {
            (true, true) => 2,
            (true, false) => continue,
            (_, main) => usize::from(!main),
        };
        out[k] = code(a);
    }
    out
}

/// 株価・等高線・補助円の設定。
fn plus(root: &Elem, theme: &Theme) -> Option<Plus> {
    let chart = root.kid("chart")?;
    let plot = chart.kid("plotArea")?;
    let mut p = Plus::default();
    let get = |e: Option<&Elem>, n: &str| e.and_then(|e| num(e, n));
    for g in &plot.kids {
        if matches!(
            g.name.as_str(),
            "pieChart" | "pie3DChart" | "doughnutChart" | "ofPieChart"
        ) {
            for d in g.kid("ser").into_iter().flat_map(|s| s.all("dPt")) {
                let i = num(d, "idx").unwrap_or(-1.0);
                if (0.0..4000.0).contains(&i) {
                    let i = i as usize;
                    if p.bands.len() <= i {
                        p.bands.resize(i + 1, None);
                    }
                    p.bands[i] = d.kid("spPr").and_then(|s| fill(s, theme));
                }
            }
        }
        match g.name.as_str() {
            "stockChart" => {
                p.hilo = g.kid("hiLowLines").is_some();
                let bars = g.kid("upDownBars");
                p.updown = bars.is_some();
                let of = |n: &str| fill(bars?.kid(n)?.kid("spPr")?, theme);
                (p.up, p.down) = (of("upBars"), of("downBars"));
                p.gap = get(bars, "gapWidth").map_or(150, |v| v.clamp(0.0, 500.0) as u16);
            }
            "surfaceChart" | "surface3DChart" => {
                p.wire = on(g, "wireframe");
                p.flat = g.name == "surfaceChart";
                let v = chart.kid("view3D");
                let near = |n: &str, d: f32| get(v, n).map_or(d, |v| v as f32);
                p.rot = [near("rotX", 15.0), near("rotY", 20.0)];
                p.view = near("perspective", 30.0);
                p.right_angle = v.is_some_and(|v| on(v, "rAngAx"));
                p.depth = get(v, "depthPercent").map_or(100, |v| v.clamp(20.0, 2000.0) as u16);
                for b in g.kid("bandFmts").into_iter().flat_map(|b| b.all("bandFmt")) {
                    let i = num(b, "idx").unwrap_or(-1.0);
                    if (0.0..500.0).contains(&i) {
                        let i = i as usize;
                        if p.bands.len() <= i {
                            p.bands.resize(i + 1, None);
                        }
                        p.bands[i] = b.kid("spPr").and_then(|s| {
                            fill(s, theme).or_else(|| s.kid("ln").and_then(|l| fill(l, theme)))
                        });
                    }
                }
            }
            "ofPieChart" => {
                p.bar = val(g, "ofPieType").as_deref() == Some("bar");
                p.gap = num(g, "gapWidth").map_or(150, |v| v.clamp(0.0, 500.0) as u16);
                p.size = num(g, "secondPieSize").map_or(75, |v| v.clamp(5.0, 200.0) as u16);
                let at = num(g, "splitPos");
                p.split = match (val(g, "splitType").as_deref(), at) {
                    (Some("pos"), Some(v)) => Split::Last(v.clamp(0.0, 1e6) as usize),
                    (Some("val"), Some(v)) => Split::Below(v),
                    (Some("percent"), Some(v)) => Split::Percent(v),
                    (Some("cust"), _) => Split::Picked(
                        g.kid("custSplit")
                            .into_iter()
                            .flat_map(|c| c.all("secondPiePt"))
                            .filter_map(|e| e.str("val").parse().ok())
                            .take(4000)
                            .collect(),
                    ),
                    _ => Split::Auto,
                };
            }
            _ => {}
        }
    }
    Some(p)
}

/// グラフの書式を読み足す。
pub(super) fn details(root: &Elem, c: &mut Chart, theme: &Theme) {
    let chart = root.kid("chart");
    let axis = axes(root, c.kind.is_xy());
    let of = |f: &dyn Fn(&Elem) -> TextLook| axis.map(|a| a.map_or(TextLook::default(), f));
    c.looks = Looks {
        all: text_look(root.kid("txPr"), theme),
        title: title_look(chart.and_then(|c| c.kid("title")), theme),
        legend: text_look(
            chart
                .and_then(|c| c.kid("legend"))
                .and_then(|l| l.kid("txPr")),
            theme,
        ),
        ticks: of(&|a| text_look(a.kid("txPr"), theme)),
        axis_titles: of(&|a| title_look(a.kid("title"), theme)),
    };
    // 書いていない題名の書式の、Excel の既定（18 ポイントか全体の 1.2 倍の太字・軸は太字）
    let l = &mut c.looks;
    let size = l.all.size.map_or(18.0, |s| s * 1.2);
    l.title.size.get_or_insert(size);
    l.title.bold.get_or_insert(true);
    l.all.size.get_or_insert(10.0);
    for t in &mut l.axis_titles {
        t.bold.get_or_insert(true);
    }
    c.plus = plus(root, theme).unwrap_or_default();
    c.codes = codes(root, c.kind.is_xy());
    let list = series(root);
    if list.len() != c.series.len() {
        return;
    }
    for ((g, s), out) in list.into_iter().zip(&mut c.series) {
        out.labels = labels(s.kid("dLbls").or_else(|| g.kid("dLbls")), theme);
        out.label_code = (s.kid("dLbls").or_else(|| g.kid("dLbls"))).and_then(code);
        out.trends = s
            .all("trendline")
            .take(20)
            .map(|t| trend(t, theme))
            .collect();
    }
}

/// 残した XML から、書式を読み直す。
pub(crate) fn reread(c: &mut Chart, theme: &Theme) {
    if let Some(r) = c.raw.clone()
        && !c.kind.is_ex()
        && !c.ex_other
        && let Ok(root) = Elem::parse(r.xml.as_bytes())
    {
        if c.kind == ChartKind::Other {
            // 前の版では描けなかった種類
            let groups: Vec<String> = series(&root).iter().map(|s| s.0.name.clone()).collect();
            let of = |n: &str| match n {
                "stockChart" => Some(ChartKind::Stock),
                "surfaceChart" | "surface3DChart" => Some(ChartKind::Surface),
                "ofPieChart" => Some(ChartKind::OfPie),
                _ => None,
            };
            if let Some(k) = groups.iter().find_map(|g| of(g)) {
                c.kind = k;
            }
        }
        details(&root, c, theme);
    }
}

// ---- 書く ------------------------------------------------------------------------------

fn run_attrs(l: &TextLook) -> String {
    let mut o = String::new();
    if let Some(s) = l.size {
        let _ = write!(o, " sz=\"{}\"", (s * 100.0).round() as u32);
    }
    if let Some(b) = l.bold {
        let _ = write!(o, " b=\"{}\"", u8::from(b));
    }
    o
}

fn solid(c: Option<u32>) -> String {
    c.map_or(String::new(), |c| {
        format!("<a:solidFill><a:srgbClr val=\"{c:06X}\"/></a:solidFill>")
    })
}

/// `txPr`（書式がなければ空）。
pub(super) fn text_xml(l: &TextLook, tag: &str) -> String {
    if *l == TextLook::default() {
        return String::new();
    }
    format!(
        "<{tag}><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr{}>{}</a:defRPr></a:pPr><a:endParaRPr lang=\"ja-JP\"/></a:p></{tag}>",
        run_attrs(l),
        solid(l.color)
    )
}

/// 題名の要素。
pub(super) fn title_xml(t: &str, l: &TextLook) -> String {
    let mut o = String::from("<c:title><c:tx><c:rich><a:bodyPr/><a:p>");
    for (i, line) in t.lines().enumerate() {
        if i > 0 {
            o.push_str("</a:p><a:p>");
        }
        let _ = write!(
            o,
            "<a:r><a:rPr lang=\"ja-JP\"{}>{}</a:rPr><a:t>{}</a:t></a:r>",
            run_attrs(l),
            solid(l.color),
            esc(line)
        );
    }
    o.push_str("</a:p></c:rich></c:tx><c:overlay val=\"0\"/></c:title>");
    o
}

pub(super) fn labels_xml(s: &Series, c: &Chart, kind: ChartKind) -> String {
    let Some(l) = &s.labels else {
        return String::new();
    };
    let mut o = String::from("<c:dLbls>");
    if let Some(f) = &s.label_code {
        let _ = write!(
            o,
            "<c:numFmt formatCode=\"{}\" sourceLinked=\"0\"/>",
            esc(f)
        );
    }
    o.push_str("<c:spPr><a:noFill/><a:ln><a:noFill/></a:ln></c:spPr>");
    o.push_str(&text_xml(&l.look, "c:txPr"));
    let p = LabelPos::ALL.iter().find(|p| p.0 == l.pos);
    if let Some(p) = p.filter(|p| p.0 != LabelPos::Auto && p.0.fits(kind, c.stacking)) {
        let _ = write!(o, "<c:dLblPos val=\"{}\"/>", p.2);
    }
    for (n, v) in [
        ("showLegendKey", false),
        ("showVal", l.value),
        ("showCatName", l.category),
        ("showSerName", l.series),
        ("showPercent", l.percent && kind.is_round()),
        ("showBubbleSize", false),
    ] {
        let _ = write!(o, "<c:{n} val=\"{}\"/>", u8::from(v));
    }
    o.push_str("</c:dLbls>");
    o
}

pub(super) fn trends_xml(list: &[Trend], kind: ChartKind) -> String {
    let mut o = String::new();
    if !takes_trend(kind) {
        return o;
    }
    for t in list {
        o.push_str("<c:trendline>");
        if !t.name.is_empty() {
            let _ = write!(o, "<c:name>{}</c:name>", esc(&t.name));
        }
        let _ = write!(
            o,
            "<c:spPr><a:ln w=\"19050\" cap=\"rnd\">{}<a:prstDash val=\"sysDot\"/></a:ln></c:spPr>",
            solid(t.color)
        );
        let (name, more) = match t.kind {
            TrendKind::Linear => ("linear", String::new()),
            TrendKind::Exponential => ("exp", String::new()),
            TrendKind::Logarithmic => ("log", String::new()),
            TrendKind::Power => ("power", String::new()),
            TrendKind::Polynomial(n) => ("poly", format!("<c:order val=\"{}\"/>", n.clamp(2, 6))),
            TrendKind::Average(n) => ("movingAvg", format!("<c:period val=\"{}\"/>", n.max(2))),
        };
        let _ = write!(o, "<c:trendlineType val=\"{name}\"/>{more}");
        if !matches!(t.kind, TrendKind::Average(_)) {
            for (n, v) in [("forward", t.ahead), ("backward", t.back)] {
                if v > 0.0 && v.is_finite() {
                    let _ = write!(o, "<c:{n} val=\"{v}\"/>");
                }
            }
        }
        let _ = write!(
            o,
            "<c:dispRSqr val=\"{}\"/><c:dispEq val=\"{}\"/></c:trendline>",
            u8::from(t.r2),
            u8::from(t.equation)
        );
    }
    o
}

/// 近似曲線を付けられる種類か。
pub fn takes_trend(kind: ChartKind) -> bool {
    matches!(
        kind,
        ChartKind::Column
            | ChartKind::Bar
            | ChartKind::Line
            | ChartKind::Area
            | ChartKind::Scatter
            | ChartKind::Bubble
    )
}

pub(super) fn legend_xml(l: Legend, look: &TextLook) -> String {
    let p = match l {
        Legend::None => return String::new(),
        Legend::Right => "r",
        Legend::Bottom => "b",
        Legend::Top => "t",
        Legend::Left => "l",
    };
    format!(
        "<c:legend><c:legendPos val=\"{p}\"/><c:overlay val=\"0\"/>{}</c:legend>",
        text_xml(look, "c:txPr")
    )
}

// ---- 元の XML を書き換える --------------------------------------------------------------

const CHART_ORDER: &[&str] = &[
    "title",
    "autoTitleDeleted",
    "pivotFmts",
    "view3D",
    "floor",
    "sideWall",
    "backWall",
    "plotArea",
    "legend",
    "plotVisOnly",
    "dispBlanksAs",
    "showDLblsOverMax",
    "extLst",
];
const AXIS_ORDER: &[&str] = &[
    "axId",
    "scaling",
    "delete",
    "axPos",
    "majorGridlines",
    "minorGridlines",
    "title",
    "numFmt",
    "majorTickMark",
    "minorTickMark",
    "tickLblPos",
    "spPr",
    "txPr",
    "crossAx",
];
const SERIES_ORDER: &[&str] = &[
    "idx",
    "order",
    "tx",
    "spPr",
    "invertIfNegative",
    "pictureOptions",
    "marker",
    "explosion",
    "dPt",
    "dLbls",
    "trendline",
    "errBars",
    "cat",
];
const SPACE_ORDER: &[&str] = &[
    "date1904",
    "lang",
    "roundedCorners",
    "AlternateContent",
    "style",
    "clrMapOvr",
    "pivotSource",
    "protection",
    "chart",
    "spPr",
    "txPr",
];
const LEGEND_ORDER: &[&str] = &[
    "legendPos",
    "legendEntry",
    "layout",
    "overlay",
    "spPr",
    "txPr",
];

/// 書いた部品を木にする（名前空間の宣言は、部品の一番外に付ける）。
fn piece(xml: &str) -> Vec<Elem> {
    let doc = format!("<x xmlns:c=\"{C}\" xmlns:a=\"{A}\">{xml}</x>");
    let Ok(x) = Elem::parse(doc.as_bytes()) else {
        return Vec::new();
    };
    let ns = format!(" xmlns:c=\"{C}\" xmlns:a=\"{A}\"");
    let mut kids = x.kids;
    kids.iter_mut().for_each(|k| k.add_attrs(&ns));
    kids
}

/// 子を、書かれた部品で置き換える（なければ順番の合う所に入れる）。
fn put(e: &mut Elem, name: &str, xml: &str, order: &[&str]) {
    e.kids.retain(|k| k.name != name);
    let after = |n: &str| order.iter().position(|o| *o == n);
    let me = after(name).unwrap_or(order.len());
    let at = e
        .kids
        .iter()
        .position(|k| after(&k.name).unwrap_or(order.len()) > me)
        .unwrap_or(e.kids.len());
    e.kids.splice(at..at, piece(xml));
}

fn kid_mut<'a>(e: &'a mut Elem, name: &str) -> Option<&'a mut Elem> {
    e.kids.iter_mut().find(|k| k.name == name)
}

/// `rPr`・`defRPr` の書式を変える（ほかの属性・子は残す）。
fn restyle(e: &mut Elem, l: &TextLook) {
    if let Some(s) = l.size {
        e.set("sz", &((s * 100.0).round() as u32).to_string());
    }
    if let Some(b) = l.bold {
        e.set("b", if b { "1" } else { "0" });
    }
    if let Some(c) = l.color {
        e.kids.retain(|k| {
            !matches!(
                k.name.as_str(),
                "solidFill" | "gradFill" | "noFill" | "pattFill"
            )
        });
        // 線（`ln`）の後
        let at = usize::from(e.kids.first().is_some_and(|k| k.name == "ln"));
        e.kids.splice(at..at, piece(&solid(Some(c))));
    }
}

fn each(e: &mut Elem, names: &[&str], f: &mut dyn FnMut(&mut Elem)) {
    if names.contains(&e.name.as_str()) {
        f(e);
    }
    e.kids.iter_mut().for_each(|k| each(k, names, f));
}

const RUNS: &[&str] = &["rPr", "defRPr", "endParaRPr"];

/// 文字の書式を変える。`txPr` がなければ足す。
fn look(e: &mut Elem, l: &TextLook, old: &TextLook, order: &[&str]) {
    if l == old {
        return;
    }
    match kid_mut(e, "txPr") {
        Some(t) => each(t, RUNS, &mut |r| restyle(r, l)),
        None => put(e, "txPr", &text_xml(l, "c:txPr"), order),
    }
}

/// 題名を変える（元の題名があれば、置き場所と書式を残す）。
fn title(
    e: &mut Elem,
    (text, l): (&str, &TextLook),
    (was, old): (&str, &TextLook),
    order: &[&str],
) {
    if text == was && l == old {
        return;
    }
    if text.is_empty() {
        if text != was {
            e.kids.retain(|k| k.name != "title");
        } else if let Some(t) = kid_mut(e, "title") {
            look(t, l, old, &["tx", "layout", "overlay", "spPr", "txPr"]);
        }
        return;
    }
    let rich = |t: &mut Elem| -> Option<()> {
        let body = kid_mut(kid_mut(t, "tx")?, "rich")?;
        if text != was {
            let mut first = body.kid("p")?.clone();
            let run = first.kid("r")?.clone();
            first.kids.retain(|k| k.name == "pPr");
            body.kids.retain(|k| k.name != "p");
            for line in text.lines() {
                let mut p = first.clone();
                let mut r = run.clone();
                kid_mut(&mut r, "t")?.text = line.to_owned();
                p.kids.push(r);
                body.kids.push(p);
            }
        }
        if l != old {
            each(body, RUNS, &mut |r| restyle(r, l));
        }
        Some(())
    };
    let done = kid_mut(e, "title").and_then(|t| {
        let mut new = t.clone();
        rich(&mut new)?;
        *t = new;
        Some(())
    });
    if done.is_none() {
        put(e, "title", &title_xml(text, l), order);
    }
}

fn same_series(a: &Chart, b: &Chart) -> bool {
    let key = |s: &Series| {
        (
            s.vals.text.clone(),
            s.cats.as_ref().map(|c| c.text.clone()),
            s.kind,
            s.secondary,
            (s.color, s.markers, s.lines),
        )
    };
    a.series.len() == b.series.len()
        && a.series
            .iter()
            .zip(&b.series)
            .all(|(a, b)| key(a) == key(b))
}

/// 軸の要素（変えるため）。
fn axis_mut<'a>(root: &'a mut Elem, id: &str) -> Option<&'a mut Elem> {
    let plot = kid_mut(kid_mut(root, "chart")?, "plotArea")?;
    plot.kids
        .iter_mut()
        .find(|a| a.name.ends_with("Ax") && val(a, "axId").as_deref() == Some(id))
}

/// 変えたところだけを、元の XML に入れる。
fn patch(root: &mut Elem, old: &Chart, new: &Chart) {
    let (a, b) = (&old.looks, &new.looks);
    look(root, &b.all, &a.all, SPACE_ORDER);
    let ids = axes(root, new.kind.is_xy()).map(|a| a.and_then(|a| val(a, "axId")));
    let titles = [(&new.x_title, &old.x_title), (&new.y_title, &old.y_title)];
    for (i, (now, was)) in titles.into_iter().enumerate() {
        let Some(axis) = ids[i].as_ref().and_then(|id| axis_mut(root, id)) else {
            continue;
        };
        title(
            axis,
            (now, &b.axis_titles[i]),
            (was, &a.axis_titles[i]),
            AXIS_ORDER,
        );
        look(axis, &b.ticks[i], &a.ticks[i], AXIS_ORDER);
    }
    if let Some(c) = kid_mut(root, "chart") {
        title(
            c,
            (&new.title, &b.title),
            (&old.title, &a.title),
            CHART_ORDER,
        );
        if (&new.title, new.auto_title) != (&old.title, old.auto_title) {
            let gone = u8::from(new.title.is_empty() && !new.auto_title);
            if gone == 1 {
                c.kids.retain(|k| k.name != "title");
            }
            let t = format!("<c:autoTitleDeleted val=\"{gone}\"/>");
            put(c, "autoTitleDeleted", &t, CHART_ORDER);
        }
        if new.legend != old.legend {
            let xml = legend_xml(new.legend, &b.legend);
            let kept = kid_mut(c, "legend").filter(|_| new.legend != Legend::None);
            match (
                kept,
                piece(&xml)
                    .first()
                    .and_then(|l| l.kid("legendPos"))
                    .cloned(),
            ) {
                (Some(l), Some(p)) => {
                    let v = p.str("val");
                    match kid_mut(l, "legendPos") {
                        Some(k) => k.set("val", &v),
                        None => put(
                            l,
                            "legendPos",
                            &format!("<c:legendPos val=\"{v}\"/>"),
                            LEGEND_ORDER,
                        ),
                    }
                    // 手で動かした位置は、新しい位置に合わない
                    l.kids.retain(|k| k.name != "layout");
                }
                _ => put(c, "legend", &xml, CHART_ORDER),
            }
        }
        if let Some(l) = kid_mut(c, "legend") {
            look(l, &b.legend, &a.legend, LEGEND_ORDER);
        }
    }
    let Some(plot) = kid_mut(root, "chart").and_then(|c| kid_mut(c, "plotArea")) else {
        return;
    };
    let mut i = 0;
    for g in plot.kids.iter_mut().filter(|g| g.name.ends_with("Chart")) {
        let mut own_labels = false;
        for s in g.kids.iter_mut().filter(|s| s.name == "ser") {
            if !has_values(s) {
                continue;
            }
            let (Some(was), Some(now)) = (old.series.get(i), new.series.get(i)) else {
                return;
            };
            i += 1;
            let kind = now.kind.unwrap_or(new.kind);
            if was.labels != now.labels {
                own_labels = true;
                put(s, "dLbls", &labels_xml(now, new, kind), SERIES_ORDER);
            }
            if was.trends != now.trends {
                put(s, "trendline", &trends_xml(&now.trends, kind), SERIES_ORDER);
            }
        }
        if own_labels {
            // 系列にない分を補う全体の設定は、外したものを戻してしまう
            g.kids.retain(|k| k.name != "dLbls");
        }
    }
}

/// 作り直したグラフに、元のグラフの全体の書式を移す。
fn transplant(new: &mut Elem, old: &Elem, xy: bool) {
    let copy = |to: &mut Elem, from: &Elem, names: &[&str], order: &[&str]| {
        for n in names {
            if let Some(k) = from.kid(n) {
                to.kids.retain(|x| x.name != *n);
                let me = order.iter().position(|o| o == n).unwrap_or(order.len());
                let at = to.kids.iter().position(|x| {
                    order
                        .iter()
                        .position(|o| *o == x.name)
                        .unwrap_or(order.len())
                        > me
                });
                let at = at.unwrap_or(to.kids.len());
                to.kids.insert(at, k.clone());
            }
        }
    };
    let space = ["date1904", "roundedCorners", "clrMapOvr", "spPr", "txPr"];
    copy(new, old, &space, SPACE_ORDER);
    let Some(was) = old.kid("chart") else { return };
    let axis = axes(old, xy);
    let ids = axes(new, xy).map(|a| a.and_then(|a| val(a, "axId")));
    for (a, id) in axis.into_iter().zip(&ids) {
        let to = id.as_ref().and_then(|id| axis_mut(new, id));
        if let (Some(a), Some(to)) = (a, to) {
            copy(
                to,
                a,
                &["title", "spPr", "txPr", "majorGridlines"],
                AXIS_ORDER,
            );
            if a.kid("majorGridlines").is_none() {
                to.kids.retain(|k| k.name != "majorGridlines");
            }
        }
    }
    let Some(chart) = kid_mut(new, "chart") else {
        return;
    };
    copy(
        chart,
        was,
        &["title", "autoTitleDeleted", "legend"],
        CHART_ORDER,
    );
    if let (Some(p), Some(o)) = (kid_mut(chart, "plotArea"), was.kid("plotArea")) {
        copy(p, o, &["spPr"], &["dTable", "spPr"]);
    }
}

/// 変えたグラフを作る。元の XML があれば、扱わない書式も残す。
pub fn change(old: &Chart, mut new: Chart, book: &Workbook, ctx: &Context, sheet: usize) -> Chart {
    let text = |f: &Formula| f.text.trim_start_matches('=').to_owned();
    let plain = |c: &Chart| chart_xml(c, book, ctx, sheet, &text);
    let old_tree = old.raw.is_some() && !old.kind.is_ex() && !new.kind.is_ex();
    let old_tree = old_tree
        .then(|| Elem::parse(plain(old).as_bytes()).ok())
        .flatten();
    new.raw = None;
    if new.kind == ChartKind::Map {
        // 土地の形は、元の XML から移す
        let xml = plain(&new);
        let part = |s: &str| {
            let a = s.find("<cx:geography")?;
            let b = s[a..].find("</cx:geography>")? + "</cx:geography>".len();
            Some((a, a + b))
        };
        // 名前を変えたら、形の合わない古い地図は捨てる（Excel が開いたときに調べ直す）
        let kept = |c: &Chart| {
            c.series
                .first()
                .and_then(|s| s.cats.clone())
                .map(|f| f.text)
        };
        if kept(old) != kept(&new) {
            new.geo = None;
        } else if let Some(r) = &old.raw
            && let (Some(from), Some(to)) = (part(&r.xml), part(&xml))
        {
            let xml = format!("{}{}{}", &xml[..to.0], &r.xml[from.0..from.1], &xml[to.1..]);
            new.raw = raw(&xml, book, &|v| {
                v.strip_prefix(crate::shape::REL)?.parse().ok()
            });
        }
        return new;
    }
    let Some(old_tree) = old_tree else {
        if old.kind.is_ex() != new.kind.is_ex() {
            new.links.clear();
        }
        return new;
    };
    let same = (old.kind, old.stacking, old.bars, old.ranges, &old.plus)
        == (new.kind, new.stacking, new.bars, new.ranges, &new.plus)
        && same_series(old, &new);
    let mut tree = old_tree;
    if !same {
        // 題名などは、変える前のもので作ってから移し、その後で変える
        let mut base = new.clone();
        (base.title, base.auto_title, base.legend) =
            (old.title.clone(), old.auto_title, old.legend);
        (base.x_title, base.y_title) = (old.x_title.clone(), old.y_title.clone());
        base.looks = old.looks;
        let Ok(mut t) = Elem::parse(plain(&base).as_bytes()) else {
            return new;
        };
        transplant(&mut t, &tree, new.kind.is_xy() || old.kind.is_xy());
        patch(&mut t, &base, &new);
        tree = t;
    } else {
        patch(&mut tree, old, &new);
    }
    let mut xml = String::from(super::write::HEAD);
    tree.write(&mut xml, &[], &|v| Some(v.to_owned()));
    // 部品への参照の印は、書いたままの形で残っている
    new.raw = raw(&xml, book, &|v| {
        v.strip_prefix(crate::shape::REL)?.parse().ok()
    });
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_and_label_formats_are_read() {
        let one = "<c:ser><c:dLbls><c:numFmt formatCode=\"0.0\" sourceLinked=\"0\"/><c:showVal val=\"1\"/></c:dLbls><c:val><c:numRef><c:f>A1</c:f></c:numRef></c:val></c:ser>";
        let xml = format!(
            "<c:chartSpace xmlns:c=\"{C}\"><c:chart><c:plotArea><c:barChart>{one}<c:axId val=\"1\"/><c:axId val=\"2\"/></c:barChart><c:catAx><c:axId val=\"1\"/></c:catAx><c:valAx><c:axId val=\"2\"/><c:axPos val=\"l\"/><c:numFmt formatCode=\"0.00\" sourceLinked=\"0\"/></c:valAx><c:valAx><c:axId val=\"3\"/><c:axPos val=\"r\"/><c:numFmt formatCode=\"0%\" sourceLinked=\"1\"/></c:valAx></c:plotArea></c:chart></c:chartSpace>"
        );
        let root = Elem::parse(xml.as_bytes()).unwrap();
        let vals = Formula::parse("=A1").unwrap();
        let mut c = Chart {
            series: vec![Series::new(crate::chart::SeriesName::None, None, vals)],
            ..Chart::default()
        };
        details(&root, &mut c, &Theme::default());
        assert_eq!(
            c.codes.clone().map(|f| f.map(|f| f.to_string())),
            [Some("0.00".into()), None, None]
        );
        assert_eq!(c.series[0].label_code.as_deref(), Some("0.0"));
        // 書式を書いていなければ、Excel の既定
        assert_eq!(
            (c.looks.title.size, c.looks.title.bold),
            (Some(18.0), Some(true))
        );
        assert!(labels_xml(&c.series[0], &c, ChartKind::Column).contains("formatCode=\"0.0\""));
    }
}

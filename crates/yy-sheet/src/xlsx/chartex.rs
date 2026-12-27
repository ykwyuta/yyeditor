//! Excel 2016 からの種類のグラフ（`chartExN.xml`）の読み書き。

use std::fmt::Write as _;

use super::chartlook::{fill, text_look};
use super::draw::{A, literal, raw, reference};
use super::styles::Theme;
use super::xml::{Elem, esc};
use crate::chart::{
    AxisRange, Chart, ChartKind, ExSet, LabelPos, Labels, Legend, Looks, MAX_POINTS, MAX_SERIES,
    Points, Series, SeriesName, TextLook, points,
};
use crate::formula::Formula;
use crate::{Context, Value, Workbook};

pub(super) const CX: &str = "http://schemas.microsoft.com/office/drawing/2014/chartex";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// 参照。Excel が付けた隠れた名前（`_xlchart.v1.0`）は、指す範囲に直す。
fn formula(e: &Elem, book: &Workbook, num: bool) -> Option<Formula> {
    let mut kept = Vec::new();
    // 段になった項目名は、いちばん内側（最初の段）だけを残す
    if let Some(l) = e.kid("lvl") {
        for p in l.all("pt") {
            let i: usize = p.str("idx").parse().unwrap_or(kept.len());
            if i < MAX_POINTS && i >= kept.len() {
                kept.resize(i, Value::Empty);
                kept.push(match p.text.trim().parse::<f64>() {
                    Ok(n) if num && n.is_finite() => Value::Number(n),
                    _ => Value::text(&p.text),
                });
            }
        }
    }
    let f = e.kid("f").map_or("", |f| f.text.trim());
    if f.is_empty() {
        return (!kept.is_empty()).then(|| literal(kept));
    }
    let bare = f.trim_start_matches("[0]!");
    if bare.starts_with("_xlchart.")
        && let Some(n) = book
            .names
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(bare))
    {
        return Some(n.formula.clone());
    }
    Some(reference(f, kept, book))
}

fn title(e: Option<&Elem>) -> (String, bool) {
    let Some(e) = e else {
        return (String::new(), false);
    };
    let Some(tx) = e.kid("tx") else {
        return (String::new(), true);
    };
    let mut out = String::new();
    if let Some(v) = tx.kid("txData").and_then(|t| t.kid("v")) {
        out.push_str(&v.text);
    } else if let Some(r) = tx.kid("rich") {
        for (i, p) in r.all("p").enumerate() {
            if i > 0 {
                out.push('\n');
            }
            p.all("r")
                .filter_map(|r| r.kid("t"))
                .for_each(|t| out.push_str(&t.text));
        }
    }
    (out, true)
}

/// 題名の文字の書式。
fn title_look(e: Option<&Elem>, theme: &Theme) -> TextLook {
    let Some(e) = e else {
        return TextLook::default();
    };
    let own = e.kid("tx").and_then(|t| t.kid("rich"));
    text_look(own, theme).or(text_look(e.kid("txPr"), theme))
}

/// 読む（読めない形なら `None`）。
pub(super) fn chart(b: &[u8], book: &Workbook, theme: &Theme) -> Option<Chart> {
    let root = Elem::parse(b).ok()?;
    if root.name != "chartSpace" {
        return None;
    }
    let body = root.kid("chart")?;
    let area = body.kid("plotArea")?;
    let region = area.kid("plotAreaRegion")?;
    let data = root.kid("chartData")?;
    let list: Vec<&Elem> = region.all("series").take(MAX_SERIES).collect();
    let first = list.iter().find(|s| s.str("layoutId") != "paretoLine")?;
    let pareto = list.iter().any(|s| s.str("layoutId") == "paretoLine");
    let kind = match first.str("layoutId").as_str() {
        "waterfall" => ChartKind::Waterfall,
        "treemap" => ChartKind::Treemap,
        "sunburst" => ChartKind::Sunburst,
        "clusteredColumn" if pareto => ChartKind::Pareto,
        "clusteredColumn" => ChartKind::Histogram,
        "boxWhisker" => ChartKind::Box,
        "funnel" => ChartKind::Funnel,
        "regionMap" => ChartKind::Map,
        _ => ChartKind::Other,
    };
    let num = |e: Option<&Elem>, n: &str| -> Option<f64> {
        let v: f64 = e?.str(n).trim().parse().ok()?;
        v.is_finite().then_some(v)
    };
    let (name, titled) = title(body.kid("title"));
    let mut c = Chart {
        kind,
        ex_other: kind == ChartKind::Other,
        title: name.trim().into(),
        legend: match body.kid("legend").map(|l| l.str("pos")) {
            None => Legend::None,
            Some(p) => match p.as_str() {
                "b" => Legend::Bottom,
                "t" => Legend::Top,
                "l" => Legend::Left,
                _ => Legend::Right,
            },
        },
        bars: crate::chart::Bars::of(kind, crate::chart::Stacking::None),
        ..Chart::default()
    };
    if c.title.is_empty() && titled {
        // 文字を入れていない題名
        c.title = "グラフ タイトル".into();
    }
    for s in list.iter().filter(|s| s.str("layoutId") != "paretoLine") {
        let id = s.kid("dataId").map(|d| d.str("val"));
        let Some(d) = data.all("data").find(|d| Some(d.str("id")) == id) else {
            continue;
        };
        let cats = d.kid("strDim").and_then(|d| formula(d, book, false));
        // 地図は、文字で色分けすることもある
        let words = d.all("strDim").find(|d| d.str("type") == "colorStr");
        let vals = d.kid("numDim").and_then(|d| formula(d, book, true));
        let Some(vals) = vals.or_else(|| formula(words?, book, false)) else {
            continue;
        };
        let tx = s.kid("tx").and_then(|t| t.kid("txData"));
        let text = tx.and_then(|t| t.kid("v")).map_or("", |v| v.text.as_str());
        let name = match tx.and_then(|t| t.kid("f")) {
            Some(f) if !f.text.trim().is_empty() => {
                match tx.and_then(|t| formula(t, book, false)) {
                    Some(f) if !matches!(&*f.expr, yy_formula::Expr::Opaque(_)) => {
                        SeriesName::Ref(f)
                    }
                    _ => SeriesName::Text(text.into()),
                }
            }
            _ if !text.is_empty() => SeriesName::Text(text.into()),
            _ => SeriesName::None,
        };
        let labels = s.kid("dataLabels").map(|l| {
            let see = l.kid("visibility");
            let on = |n: &str, d: bool| see.and_then(|v| v.tag().flag(n)).unwrap_or(d);
            Labels {
                value: on("value", false),
                category: on("categoryName", false),
                series: on("seriesName", false),
                percent: false,
                pos: super::chartlook::pos(&l.str("pos")),
                look: text_look(l.kid("txPr"), theme),
            }
        });
        // 系列の名前をそのまま題名にしたもの
        if list.len() - usize::from(pareto) == 1 && !text.is_empty() && *c.title == *text {
            (c.title, c.auto_title) = ("".into(), true);
        }
        c.series.push(Series {
            color: s.kid("spPr").and_then(|p| fill(p, theme)),
            labels: labels.filter(|l| l.value || l.category || l.series),
            ..Series::new(name, cats, vals)
        });
        let l = s.kid("layoutPr");
        if kind == ChartKind::Map {
            let get = |n: &str| s.kid("valueColors").and_then(|v| v.kid(n)?.kids.first());
            let color = |n: &str| {
                let mut e = Elem::named("x");
                let mut inner = Elem::named("solidFill");
                inner.kids.push(get(n)?.clone());
                e.kids.push(inner);
                fill(&e, theme)
            };
            c.plus.shades = [color("minColor"), color("midColor"), color("maxColor")];
            if let Some(g) = l.and_then(|l| l.kid("geography")) {
                c.plus.projection = g.str("projectionType");
                c.plus.region = g.str("viewedRegionType");
                c.plus.credit = g.str("attribution");
            }
            c.geo = std::str::from_utf8(b)
                .ok()
                .and_then(crate::chart::geo::Geo::of_xml)
                .map(std::sync::Arc::new);
            let accent = |k: f64, up: f64| {
                let c = theme.named("accent1")?;
                Some(crate::shape::lum(c, k, up, 1.0))
            };
            if c.plus.shades == [None; 3] && c.series.last().is_some_and(|s| s.color.is_none()) {
                c.plus.shades = [accent(0.25, 0.75), None, accent(0.75, 0.0)];
            }
        }
        if let Some(t) = l.and_then(|l| l.kid("subtotals")) {
            c.ex.totals = t
                .all("idx")
                .filter_map(|i| i.str("val").parse().ok())
                .take(MAX_POINTS)
                .collect();
        }
        if let Some(b) = l.and_then(|l| l.kid("binning")) {
            let of = |n: &str| {
                num(b.kid(n), "val").or_else(|| {
                    let v: f64 = b.kid(n)?.text.trim().parse().ok()?;
                    v.is_finite().then_some(v)
                })
            };
            c.ex = ExSet {
                width: of("binSize").filter(|v| *v > 0.0),
                count: of("binCount").map(|v| v.clamp(1.0, 1000.0) as u32),
                under: num(Some(b), "underflow"),
                over: num(Some(b), "overflow"),
                ..std::mem::take(&mut c.ex)
            };
        }
    }
    if c.series.is_empty() && kind != ChartKind::Other {
        return None;
    }
    let mut axes: [Option<&Elem>; 2] = [None, None];
    for a in area.all("axis") {
        if let Some(s) = a.kid("catScaling") {
            axes[0].get_or_insert(a);
            if let Some(g) = num(Some(s), "gapWidth") {
                c.bars.gap = (g * 100.0).clamp(0.0, 500.0).round() as u16;
            }
        } else if let Some(s) = a.kid("valScaling")
            && axes[1].is_none()
        {
            axes[1] = Some(a);
            c.ranges[0] = AxisRange {
                min: num(Some(s), "min"),
                max: num(Some(s), "max"),
                major: num(Some(s), "majorUnit"),
            };
        }
    }
    let of = |i: usize| title(axes[i].and_then(|a| a.kid("title"))).0;
    (c.x_title, c.y_title) = (of(0).into(), of(1).into());
    let looks = |f: &dyn Fn(&Elem) -> TextLook| axes.map(|a| a.map_or(TextLook::default(), f));
    c.looks = Looks {
        all: text_look(root.kid("txPr"), theme),
        title: title_look(body.kid("title"), theme),
        legend: text_look(body.kid("legend").and_then(|l| l.kid("txPr")), theme),
        ticks: looks(&|a| text_look(a.kid("txPr"), theme)),
        axis_titles: looks(&|a| title_look(a.kid("title"), theme)),
    };
    Some(c)
}

// ---- 書く ------------------------------------------------------------------------------

fn title_xml(t: &str, l: &TextLook, place: &str) -> String {
    let mut o = format!(
        "<cx:title{place}><cx:tx><cx:txData><cx:v>{}</cx:v></cx:txData></cx:tx>",
        esc(t)
    );
    // 文字の書式は、題名の中の文字にも要る
    if *l != TextLook::default() {
        let body = super::chartlook::text_xml(l, "cx:txPr");
        let end = "<a:endParaRPr lang=\"ja-JP\"/>";
        let i = body.find("<a:defRPr").map_or(0, |i| i + 9);
        let j = body.find("</a:defRPr>").unwrap_or(i);
        let run = format!(
            "<a:r><a:rPr lang=\"ja-JP\"{}</a:rPr><a:t>{}</a:t></a:r>",
            &body[i..j],
            esc(t)
        );
        o.push_str(&body.replace(end, &run));
    }
    o.push_str("</cx:title>");
    o
}

struct Dim<'a> {
    tag: &'a str,
    kind: &'a str,
}

/// `text` は式をファイルの書き方にする。
pub(super) fn chart_xml(
    c: &Chart,
    book: &Workbook,
    ctx: &Context,
    sheet: usize,
    text: &dyn Fn(&Formula) -> String,
) -> String {
    let mut o = String::from(super::write::HEAD);
    let _ = write!(
        o,
        "<cx:chartSpace xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:cx=\"{CX}\"><cx:chartData>"
    );
    let data: Vec<Points> = c
        .series
        .iter()
        .map(|s| points(book, ctx, sheet, s))
        .collect();
    let dim = |o: &mut String,
               d: Dim<'_>,
               f: &Formula,
               items: &[Vec<Option<String>>],
               fmt: Option<&str>| {
        let _ = write!(o, "<cx:{} type=\"{}\">", d.tag, d.kind);
        if !matches!(&*f.expr, yy_formula::Expr::Opaque(t) if t.starts_with('{')) {
            let _ = write!(o, "<cx:f>{}</cx:f>", esc(&text(f)));
        }
        for level in items.iter().filter(|l| l.len() < MAX_POINTS) {
            let _ = write!(o, "<cx:lvl ptCount=\"{}\"", level.len());
            if d.tag == "numDim" {
                let _ = write!(o, " formatCode=\"{}\"", esc(fmt.unwrap_or("General")));
            }
            o.push('>');
            for (i, v) in level.iter().enumerate() {
                if let Some(v) = v {
                    let _ = write!(o, "<cx:pt idx=\"{i}\">{}</cx:pt>", esc(v));
                }
            }
            o.push_str("</cx:lvl>");
        }
        let _ = write!(o, "</cx:{}>", d.tag);
    };
    let trees = matches!(c.kind, ChartKind::Treemap | ChartKind::Sunburst);
    for (i, (s, p)) in c.series.iter().zip(&data).enumerate() {
        let _ = write!(o, "<cx:data id=\"{i}\">");
        if let Some(f) = &s.cats {
            let some = |v: &String| (!v.is_empty()).then(|| v.clone());
            let levels: Vec<Vec<Option<String>>> = if p.levels.is_empty() {
                vec![p.cats.iter().map(some).collect()]
            } else {
                // 内側の段から
                let n = p.levels[0].len();
                (0..n)
                    .rev()
                    .map(|k| p.levels.iter().map(|l| l.get(k).and_then(some)).collect())
                    .collect()
            };
            let d = Dim {
                tag: "strDim",
                kind: "cat",
            };
            dim(&mut o, d, f, &levels, None);
        }
        let vals = p.vals.iter().map(|v| v.map(|v| v.to_string())).collect();
        let d = Dim {
            tag: "numDim",
            kind: match c.kind {
                _ if trees => "size",
                ChartKind::Map => "colorVal",
                _ => "val",
            },
        };
        if c.kind == ChartKind::Map && !p.words.is_empty() {
            let d = Dim {
                tag: "strDim",
                kind: "colorStr",
            };
            let mut l: Vec<Option<String>> = vec![None; p.vals.len()];
            for (i, w) in &p.words {
                l[*i] = Some(w.clone());
            }
            dim(&mut o, d, &s.vals, &[l], None);
        } else {
            dim(&mut o, d, &s.vals, &[vals], p.format.as_deref());
        }
        o.push_str("</cx:data>");
    }
    o.push_str("</cx:chartData><cx:chart>");
    let place = " pos=\"t\" align=\"ctr\" overlay=\"0\"";
    if !c.title.is_empty() {
        o.push_str(&title_xml(&c.title, &c.looks.title, place));
    } else if let ([p], true) = (&data[..], c.auto_title && !data[0].name.is_empty()) {
        o.push_str(&title_xml(&p.name, &c.looks.title, place));
    }
    o.push_str("<cx:plotArea><cx:plotAreaRegion>");
    let id = |i: usize| format!("{{00000000-0000-4000-8000-{:012X}}}", i + 1);
    for (i, (s, p)) in c.series.iter().zip(&data).enumerate() {
        let layout = match c.kind {
            ChartKind::Waterfall => "waterfall",
            ChartKind::Treemap => "treemap",
            ChartKind::Sunburst => "sunburst",
            ChartKind::Box => "boxWhisker",
            ChartKind::Funnel => "funnel",
            ChartKind::Map => "regionMap",
            _ => "clusteredColumn",
        };
        let _ = write!(
            o,
            "<cx:series layoutId=\"{layout}\" uniqueId=\"{}\">",
            id(i)
        );
        if !p.name.is_empty() {
            let f = match &s.name {
                SeriesName::Ref(f) => format!("<cx:f>{}</cx:f>", esc(&text(f))),
                _ => String::new(),
            };
            let _ = write!(
                o,
                "<cx:tx><cx:txData>{f}<cx:v>{}</cx:v></cx:txData></cx:tx>",
                esc(&p.name)
            );
        }
        if let Some(c) = s.color {
            let _ = write!(
                o,
                "<cx:spPr><a:solidFill><a:srgbClr val=\"{c:06X}\"/></a:solidFill></cx:spPr>"
            );
        }
        if c.kind == ChartKind::Map {
            let [a, m, z] = c.plus.shades;
            let mut inner = String::new();
            for (n, v) in [("minColor", a), ("midColor", m), ("maxColor", z)] {
                if let Some(v) = v {
                    let _ = write!(inner, "<cx:{n}><a:srgbClr val=\"{v:06X}\"/></cx:{n}>");
                }
            }
            if !inner.is_empty() {
                let _ = write!(o, "<cx:valueColors>{inner}</cx:valueColors>");
                if m.is_some() {
                    o.push_str("<cx:valueColorPositions count=\"3\"/>");
                }
            }
        }
        if let Some(l) = &s.labels {
            let p = LabelPos::ALL.iter().find(|p| p.0 == l.pos);
            let p = p.filter(|p| p.0 != LabelPos::Auto && p.0.fits(c.kind, c.stacking));
            let p = p.map_or(String::new(), |p| format!(" pos=\"{}\"", p.2));
            let _ = write!(
                o,
                "<cx:dataLabels{p}>{}<cx:visibility seriesName=\"{}\" categoryName=\"{}\" value=\"{}\"/></cx:dataLabels>",
                super::chartlook::text_xml(&l.look, "cx:txPr"),
                u8::from(l.series),
                u8::from(l.category),
                u8::from(l.value)
            );
        }
        let _ = write!(o, "<cx:dataId val=\"{i}\"/>");
        match c.kind {
            ChartKind::Waterfall => {
                o.push_str("<cx:layoutPr><cx:subtotals>");
                for t in &c.ex.totals {
                    let _ = write!(o, "<cx:idx val=\"{t}\"/>");
                }
                o.push_str("</cx:subtotals></cx:layoutPr>");
            }
            ChartKind::Pareto if s.cats.is_some() => {
                o.push_str("<cx:layoutPr><cx:aggregation/></cx:layoutPr>");
            }
            ChartKind::Histogram | ChartKind::Pareto => {
                o.push_str("<cx:layoutPr><cx:binning intervalClosed=\"r\"");
                for (n, v) in [("underflow", c.ex.under), ("overflow", c.ex.over)] {
                    if let Some(v) = v {
                        let _ = write!(o, " {n}=\"{v}\"");
                    }
                }
                o.push('>');
                if let Some(w) = c.ex.width {
                    let _ = write!(o, "<cx:binSize val=\"{w}\"/>");
                } else if let Some(n) = c.ex.count {
                    let _ = write!(o, "<cx:binCount val=\"{n}\"/>");
                }
                o.push_str("</cx:binning></cx:layoutPr>");
            }
            ChartKind::Box => o.push_str("<cx:layoutPr><cx:visibility meanLine=\"0\" meanMarker=\"1\" nonoutliers=\"0\" outliers=\"1\"/><cx:statistics quartileMethod=\"exclusive\"/></cx:layoutPr>"),
            ChartKind::Treemap => o.push_str("<cx:layoutPr><cx:parentLabelLayout val=\"overlapping\"/></cx:layoutPr>"),
            ChartKind::Map => {
                let p = &c.plus;
                let credit = match &*p.credit {
                    "" => "Powered by Bing",
                    c => c,
                };
                o.push_str("<cx:layoutPr><cx:geography");
                for (n, v) in [
                    ("projectionType", &p.projection),
                    ("viewedRegionType", &p.region),
                ] {
                    if !v.is_empty() {
                        let _ = write!(o, " {n}=\"{}\"", esc(v));
                    }
                }
                let _ = write!(
                    o,
                    " cultureLanguage=\"ja-JP\" cultureRegion=\"JP\" attribution=\"{}\"></cx:geography></cx:layoutPr>",
                    esc(credit)
                );
            }
            _ => {}
        }
        if c.kind == ChartKind::Pareto {
            let _ = write!(o, "<cx:axisId val=\"1\"/>");
        }
        o.push_str("</cx:series>");
        if c.kind == ChartKind::Pareto {
            let _ = write!(
                o,
                "<cx:series layoutId=\"paretoLine\" ownerIdx=\"{i}\" uniqueId=\"{}\"><cx:axisId val=\"2\"/></cx:series>",
                id(1000 + i)
            );
        }
    }
    o.push_str("</cx:plotAreaRegion>");
    if !trees && c.kind != ChartKind::Map {
        let gap = f64::from(c.bars.gap) / 100.0;
        let more = |i: usize, t: &str| {
            let title = if t.is_empty() {
                String::new()
            } else {
                title_xml(t, &c.looks.axis_titles[i], "")
            };
            (
                title,
                super::chartlook::text_xml(&c.looks.ticks[i], "cx:txPr"),
            )
        };
        let (title, look) = more(0, &c.x_title);
        let id = u8::from(c.kind == ChartKind::Funnel);
        let _ = write!(
            o,
            "<cx:axis id=\"{id}\"><cx:catScaling gapWidth=\"{gap}\"/>{title}<cx:tickLabels/>{look}</cx:axis>"
        );
        if c.kind != ChartKind::Funnel {
            let (title, look) = more(1, &c.y_title);
            o.push_str("<cx:axis id=\"1\"><cx:valScaling");
            let r = c.ranges[0];
            for (n, v) in [("max", r.max), ("min", r.min), ("majorUnit", r.major)] {
                if let Some(v) = v {
                    let _ = write!(o, " {n}=\"{v}\"");
                }
            }
            let _ = write!(
                o,
                "/>{title}<cx:majorGridlines/><cx:tickLabels/>{look}</cx:axis>"
            );
        }
        if c.kind == ChartKind::Pareto {
            o.push_str("<cx:axis id=\"2\"><cx:valScaling max=\"1\" min=\"0\"/><cx:units unit=\"percentage\"/><cx:tickLabels/></cx:axis>");
        }
    }
    o.push_str("</cx:plotArea>");
    let legend = match c.legend {
        Legend::None => "",
        Legend::Right => "r",
        Legend::Bottom => "b",
        Legend::Top => "t",
        Legend::Left => "l",
    };
    if !legend.is_empty() {
        let _ = write!(
            o,
            "<cx:legend pos=\"{legend}\" align=\"ctr\" overlay=\"0\">{}</cx:legend>",
            super::chartlook::text_xml(&c.looks.legend, "cx:txPr")
        );
    }
    o.push_str("</cx:chart>");
    // `txPr` は `spPr` の後、`chart` の後ろ
    o.push_str(&super::chartlook::text_xml(&c.looks.all, "cx:txPr"));
    o.push_str("</cx:chartSpace>");
    o
}

/// 元の XML を残す（参照の名前は、指す範囲に直してある前提で `refs` に入れる）。
pub(super) fn keep(
    s: &str,
    book: &Workbook,
    rel: &dyn Fn(&str) -> Option<usize>,
) -> Option<crate::chart::RawChart> {
    let mut r = raw(s, book, rel)?;
    for f in &mut r.refs {
        let t = f.text.trim_start_matches('=').to_owned();
        if let Some(n) = book
            .names
            .iter()
            .find(|n| *n.name == *t && t.starts_with("_xlchart."))
        {
            *f = n.formula.clone();
        }
    }
    Some(r)
}

/// 書式の一覧の部品（ないと、Excel がファイルを開かない）。色と、既定の文字だけを決める。
pub(super) fn style_parts() -> [(&'static str, &'static str, String); 2] {
    let ns = format!(
        "xmlns:cs=\"http://schemas.microsoft.com/office/drawing/2012/chartStyle\" xmlns:a=\"{A}\""
    );
    let head = super::write::HEAD;
    let mut colors = format!("{head}<cs:colorStyle {ns} meth=\"cycle\" id=\"10\">");
    for i in 1..=6 {
        let _ = write!(colors, "<a:schemeClr val=\"accent{i}\"/>");
    }
    colors.push_str("<cs:variation/></cs:colorStyle>");
    let mut style = format!("{head}<cs:chartStyle {ns} id=\"395\">");
    for n in [
        "axisTitle",
        "categoryAxis",
        "chartArea",
        "dataLabel",
        "dataLabelCallout",
        "dataPoint",
        "dataPoint3D",
        "dataPointLine",
        "dataPointMarker",
        "dataPointMarkerLayout",
        "dataPointWireframe",
        "dataTable",
        "downBar",
        "dropLine",
        "errorBar",
        "floor",
        "gridlineMajor",
        "gridlineMinor",
        "hiLoLine",
        "leaderLine",
        "legend",
        "plotArea",
        "plotArea3D",
        "seriesAxis",
        "seriesLine",
        "title",
        "trendline",
        "trendlineLabel",
        "upBar",
        "valueAxis",
        "wall",
    ] {
        if n == "dataPointMarkerLayout" {
            style.push_str("<cs:dataPointMarkerLayout symbol=\"circle\" size=\"5\"/>");
            continue;
        }
        let line = |c: &str, w: u32| {
            format!("<a:ln w=\"{w}\"><a:solidFill><a:schemeClr val=\"{c}\"/></a:solidFill></a:ln>")
        };
        let fill = |c: &str| format!("<a:solidFill><a:schemeClr val=\"{c}\"/></a:solidFill>");
        let look = match n {
            "chartArea" => fill("bg1") + &line("bg2", 9525),
            "dataPoint" | "dataPoint3D" => fill("phClr"),
            "dataPointMarker" => fill("phClr") + &line("bg1", 9525),
            "dataPointLine" => line("phClr", 28575),
            "gridlineMajor" | "categoryAxis" | "seriesLine" | "leaderLine" => line("bg2", 9525),
            _ => String::new(),
        };
        let look = if look.is_empty() {
            look
        } else {
            format!("<cs:spPr>{look}</cs:spPr>")
        };
        let auto = if n.starts_with("dataPoint") {
            "><cs:styleClr val=\"auto\"/></cs:"
        } else {
            ""
        };
        let part = |k: &str| match auto {
            "" => format!("<cs:{k} idx=\"0\"/>"),
            a => format!("<cs:{k} idx=\"0\"{a}{k}>"),
        };
        let _ = write!(
            style,
            "<cs:{n}>{}{}<cs:effectRef idx=\"0\"/><cs:fontRef idx=\"minor\"><a:schemeClr val=\"tx1\"/></cs:fontRef>{look}</cs:{n}>",
            part("lnRef"),
            part("fillRef")
        );
    }
    style.push_str("</cs:chartStyle>");
    [
        ("style", "chartStyle", style),
        ("colors", "chartColorStyle", colors),
    ]
}

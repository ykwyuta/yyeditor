//! レーダーと、Excel 2016 からの種類（ウォーターフォールなど）の配置。

use std::cmp::Ordering;

use super::layout::{
    AXIS, Anchor, Box4, Entry, Key, Out, Scale, Shape, TICK, axis_labels, axis_titles, bar_label,
    bar_places, color, label_at, label_look, legend, number, polyline, series_color, strip,
    ticks_up, value_axis,
};
use super::{Bars, Chart, ChartKind, Labels, Points, TextLook};

/// ヒストグラムの区間の数の上限。
const MAX_BINS: usize = 500;

pub(super) fn draw(c: &Chart, data: &[Points], area: Box4, o: &mut Out<'_>) {
    match c.kind {
        ChartKind::Waterfall => waterfall(c, &data[0], area, o),
        ChartKind::Funnel => funnel(c, &data[0], area, o),
        ChartKind::Histogram | ChartKind::Pareto => bins(c, &data[0], area, o),
        ChartKind::Box => boxes(c, data, area, o),
        ChartKind::Treemap => treemap(c, &data[0], area, o),
        ChartKind::Sunburst => sunburst(c, &data[0], area, o),
        ChartKind::Map => super::geo::draw(c, &data[0], area, o),
        _ => {}
    }
}

fn cat(d: &Points, j: usize) -> String {
    match d.cats.get(j) {
        Some(c) => c.clone(),
        None => (j + 1).to_string(),
    }
}

/// 縦の値の軸と、項目名の並ぶ枠。
struct Frame {
    plot: Box4,
    scale: Scale,
    slot: f32,
}

impl Frame {
    fn y(&self, v: f64) -> f32 {
        self.plot.3 - self.scale.at(v) * (self.plot.3 - self.plot.1)
    }
}

/// 軸を描いて、棒を置く枠を決める。`right` は右に空ける幅。
fn frame(
    c: &Chart,
    (values, zero): (&[f64], bool),
    names: &[String],
    format: Option<&str>,
    (mut area, right): (Box4, f32),
    o: &mut Out<'_>,
) -> Option<Frame> {
    let [xt, yt] = o.looks.axis_titles;
    axis_titles((&c.x_title, xt), (&c.y_title, yt), &mut area, o);
    let [x_look, y_look] = o.looks.ticks;
    let line = o.height(y_look);
    let under = strip(o);
    let ticks = ticks_up((area.3 - area.1 - line / 2.0 - under) / o.m.point.1);
    let scale = Scale::new(values.iter().copied(), zero, ticks, c.ranges[0]);
    let (labels, w) = axis_labels(scale, format, y_look, o);
    let plot = (
        area.0 + w + 4.0,
        area.1 + line / 2.0,
        area.2 - right,
        area.3 - under,
    );
    if plot.2 - plot.0 < 5.0 || plot.3 - plot.1 < 5.0 || names.is_empty() {
        return None;
    }
    value_axis(scale, &labels, plot, Some(area.0), false, o);
    let slot = (plot.2 - plot.0) / names.len() as f32;
    let widest = names
        .iter()
        .step_by(names.len().div_ceil(200))
        .map(|n| o.width(n, x_look))
        .fold(0.0, f32::max);
    let every = ((widest.min(120.0) + 6.0) / slot).ceil().max(1.0) as usize;
    let half = (slot * every as f32 / 2.0).max(4.0);
    for (j, n) in names.iter().enumerate().step_by(every) {
        let x = plot.0 + slot * (j as f32 + 0.5);
        o.text(
            (x - half, plot.3 + 1.0, x + half, plot.3 + under),
            n,
            Anchor::Middle,
            x_look,
        );
    }
    let f = Frame { plot, scale, slot };
    let base = f.y(0.0);
    o.line((plot.0, base), (plot.2, base), AXIS);
    Some(f)
}

fn waterfall(c: &Chart, d: &Points, mut area: Box4, o: &mut Out<'_>) {
    let own = c.series[0].color;
    let colors = [own.unwrap_or(color(o.m, 0)), color(o.m, 1), color(o.m, 2)];
    let entries = ["増加", "減少", "合計"].map(str::to_owned);
    let entries: Vec<Entry> = (entries.into_iter().zip(colors))
        .map(|(n, c)| (n, c, Key::Box))
        .collect();
    legend(c.legend, &entries, &mut area, o);
    // 棒の始め・終わり
    let mut sum = 0.0;
    let bars: Vec<(f64, f64, usize)> = d
        .vals
        .iter()
        .enumerate()
        .map(|(j, v)| {
            let v = v.unwrap_or(0.0);
            if c.ex.totals.contains(&(j as u32)) {
                sum = v;
                return (0.0, v, 2);
            }
            let from = sum;
            sum += v;
            (from, sum, usize::from(v < 0.0))
        })
        .collect();
    let ends: Vec<f64> = bars.iter().flat_map(|b| [b.0, b.1]).collect();
    let names: Vec<String> = (0..bars.len()).map(|j| cat(d, j)).collect();
    let format = d.format.as_deref();
    let Some(f) = frame(c, (&ends, true), &names, format, (area, 0.0), o) else {
        return;
    };
    let (w, first, _) = bar_places(f.slot, 1, gaps(c, 50));
    for (j, b) in bars.iter().enumerate() {
        let x = f.plot.0 + f.slot * j as f32 + first;
        let (ya, yb) = (f.y(b.0), f.y(b.1));
        let r = (
            x,
            ya.min(yb),
            x + w.max(1.0),
            ya.max(yb).max(ya.min(yb) + 1.0),
        );
        o.shapes.push(Shape::Rect(r, colors[b.2]));
        if j + 1 < bars.len() {
            o.line((r.2, yb), (r.0 + f.slot, yb), AXIS);
        }
        if let (Some(l), Some(v)) = (&c.series[0].labels, d.vals[j]) {
            let text = text_of(l, d, j, v, o);
            bar_label(&text, r, (b.1 < b.0, false, false), l, o);
        }
    }
}

/// 棒の間隔（決めていなければ、種類ごとの既定）。
fn gaps(c: &Chart, own: u16) -> Bars {
    Bars {
        gap: if c.bars == Bars::default() {
            own
        } else {
            c.bars.gap
        },
        overlap: 0,
    }
}

fn text_of(l: &Labels, d: &Points, j: usize, v: f64, o: &Out<'_>) -> String {
    let mut t = Vec::new();
    if l.series && !d.name.is_empty() {
        t.push(d.name.clone());
    }
    if l.category {
        t.push(cat(d, j));
    }
    if l.value || t.is_empty() {
        t.push(number(v, d.format.as_deref(), o.m));
    }
    t.join("; ")
}

fn funnel(c: &Chart, d: &Points, area: Box4, o: &mut Out<'_>) {
    let n = d.vals.len();
    let look = o.looks.ticks[0];
    let line = o.height(look);
    let names: Vec<String> = (0..n).map(|j| cat(d, j)).collect();
    let wide = names
        .iter()
        .take(200)
        .map(|t| o.width(t, look))
        .fold(0.0, f32::max);
    let left = area.0 + wide.min((area.2 - area.0) * 0.4) + 8.0;
    let max = d.vals.iter().flatten().fold(0.0f64, |a, b| a.max(b.abs()));
    if max <= 0.0 || n == 0 {
        return;
    }
    let slot = (area.3 - area.1) / n as f32;
    let (h, first, _) = bar_places(slot, 1, gaps(c, 6));
    let (mid, full) = ((left + area.2) / 2.0, area.2 - left);
    let every = (line / slot).ceil().max(1.0) as usize;
    for (j, v) in d.vals.iter().enumerate() {
        let v = v.unwrap_or(0.0);
        let y = area.1 + slot * j as f32 + first;
        let w = (v.abs() / max) as f32 * full;
        let r = (mid - w / 2.0, y, mid + w / 2.0, y + h.max(1.0));
        o.shapes.push(Shape::Rect(r, series_color(o.m, c, 0)));
        if j % every == 0 {
            let m = y + h / 2.0;
            o.text(
                (area.0, m - line / 2.0, left - 6.0, m + line / 2.0),
                &names[j],
                Anchor::End,
                look,
            );
        }
        if let Some(l) = &c.series[0].labels {
            let text = text_of(l, d, j, v, o);
            label_at(&text, (mid, y + h / 2.0), l, o);
        }
    }
}

/// ヒストグラムの区間（名前・数）。
fn histogram(c: &Chart, v: &[f64], format: Option<&str>, o: &Out<'_>) -> Vec<(String, f64)> {
    let show = |x: f64| number(super::trend::short(x).parse().unwrap_or(x), format, o.m);
    let n = v.len() as f64;
    let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !(lo.is_finite() && hi.is_finite()) {
        return Vec::new();
    }
    let start = c.ex.under.unwrap_or(lo);
    let end = c.ex.over.filter(|e| *e > start).unwrap_or(hi.max(start));
    let span = end - start;
    let width = match (c.ex.width, c.ex.count) {
        (Some(w), _) if w > 0.0 => w,
        (_, Some(k)) if k > 0 => {
            let edges = u32::from(c.ex.under.is_some()) + u32::from(c.ex.over.is_some());
            span / f64::from(k.saturating_sub(edges).max(1))
        }
        _ => {
            // Excel の自動の幅（Scott の決め方）
            let mean = v.iter().map(|x| x / n).sum::<f64>();
            let var = v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0).max(1.0);
            let w = 3.5 * var.sqrt() / n.cbrt();
            if w > 0.0 {
                span / (span / w).ceil().max(1.0)
            } else {
                span
            }
        }
    };
    let count = if width > 0.0 && width.is_finite() {
        ((span / width - 1e-9).ceil().max(1.0)).min(MAX_BINS as f64) as usize
    } else {
        1
    };
    let mut counts = vec![0.0; count];
    let (mut below, mut above) = (0.0, 0.0);
    for x in v {
        if c.ex.under.is_some_and(|u| *x <= u) {
            below += 1.0;
        } else if c.ex.over.is_some_and(|u| *x > u) {
            above += 1.0;
        } else {
            // 上の端を含む（最初の区間は下の端も）
            let k = if width > 0.0 {
                ((x - start) / width - 1e-9).ceil().max(1.0) as usize - 1
            } else {
                0
            };
            counts[k.min(count - 1)] += 1.0;
        }
    }
    let mut out = Vec::new();
    if let Some(u) = c.ex.under {
        out.push((format!("≤ {}", show(u)), below));
    }
    for (i, k) in counts.iter().enumerate() {
        let (a, b) = (start + width * i as f64, start + width * (i + 1) as f64);
        let open = if i == 0 && c.ex.under.is_none() {
            '['
        } else {
            '('
        };
        out.push((format!("{open}{}, {}]", show(a), show(b)), *k));
    }
    if let Some(u) = c.ex.over {
        out.push((format!("> {}", show(u)), above));
    }
    out
}

fn bins(c: &Chart, d: &Points, area: Box4, o: &mut Out<'_>) {
    let pareto = c.kind == ChartKind::Pareto;
    let mut list: Vec<(String, f64)> = if pareto && !d.cats.is_empty() {
        // 同じ項目はまとめる
        let mut list: Vec<(String, f64)> = Vec::new();
        let mut at = std::collections::HashMap::new();
        for (j, v) in d.vals.iter().enumerate() {
            let name = cat(d, j);
            let k = *at.entry(name.clone()).or_insert_with(|| {
                list.push((name, 0.0));
                list.len() - 1
            });
            list[k].1 += v.unwrap_or(0.0);
        }
        list
    } else {
        let v: Vec<f64> = d.vals.iter().flatten().copied().collect();
        histogram(c, &v, d.format.as_deref(), o)
    };
    if pareto {
        list.sort_by(|a, b| b.1.total_cmp(&a.1));
    }
    let look = o.looks.ticks[1];
    let right = if pareto {
        o.width("100%", look) + 6.0
    } else {
        0.0
    };
    let names: Vec<String> = list.iter().map(|l| l.0.clone()).collect();
    let vals: Vec<f64> = list.iter().map(|l| l.1).collect();
    let format = d.format.as_deref().filter(|_| !d.cats.is_empty());
    let Some(f) = frame(c, (&vals, true), &names, format, (area, right), o) else {
        return;
    };
    let (w, first, _) = bar_places(f.slot, 1, gaps(c, 0));
    let total: f64 = vals.iter().sum();
    let mut sum = 0.0;
    let mut line = Vec::new();
    for (j, v) in vals.iter().enumerate() {
        let x = f.plot.0 + f.slot * j as f32 + first;
        let (ya, yb) = (f.y(0.0), f.y(*v));
        let r = (x, ya.min(yb), (x + w - 1.0).max(x + 1.0), ya.max(yb));
        o.shapes.push(Shape::Rect(r, series_color(o.m, c, 0)));
        if let Some(l) = &c.series[0].labels {
            let text = number(*v, format, o.m);
            bar_label(&text, r, (*v < 0.0, false, false), l, o);
        }
        sum += v;
        let part = if total > 0.0 && total.is_finite() && sum.is_finite() {
            (sum / total).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let y = f.plot.3 - part as f32 * (f.plot.3 - f.plot.1);
        line.push(Some((x + w / 2.0, y)));
    }
    if pareto {
        polyline(&line, false, color(o.m, 1), o);
        let h = o.height(look);
        for k in 0..=5 {
            let y = f.plot.3 - k as f32 / 5.0 * (f.plot.3 - f.plot.1);
            o.text(
                (f.plot.2 + 4.0, y - h / 2.0, area.2, y + h / 2.0),
                &format!("{}%", k * 20),
                Anchor::Start,
                look,
            );
        }
    }
}

/// 四分位数（中央値を含めない数え方。Excel の箱ひげ図の既定）。
fn quartile(v: &[f64], q: f64) -> f64 {
    let p = (q * (v.len() + 1) as f64).clamp(1.0, v.len() as f64);
    let i = p.floor() as usize;
    let a = v[i - 1];
    let b = v.get(i).copied().unwrap_or(a);
    a + (b - a) * (p - i as f64)
}

fn boxes(c: &Chart, data: &[Points], mut area: Box4, o: &mut Out<'_>) {
    let entries: Vec<Entry> = data
        .iter()
        .enumerate()
        .map(|(i, d)| (d.name.clone(), series_color(o.m, c, i), Key::Box))
        .collect();
    legend(c.legend, &entries, &mut area, o);
    let mut names: Vec<String> = Vec::new();
    for d in data {
        for n in &d.cats {
            if !names.contains(n) && names.len() < 1000 {
                names.push(n.clone());
            }
        }
    }
    let single = names.is_empty();
    if single {
        names.push(if data.len() == 1 {
            data[0].name.clone()
        } else {
            "1".into()
        });
    }
    let all: Vec<f64> = data
        .iter()
        .flat_map(|d| d.vals.iter().flatten().copied())
        .collect();
    let format = data[0].format.as_deref();
    let Some(f) = frame(c, (&all, false), &names, format, (area, 0.0), o) else {
        return;
    };
    let bars = Bars {
        overlap: -10,
        ..gaps(c, 100)
    };
    let (w, first, next) = bar_places(f.slot, data.len(), bars);
    for (i, d) in data.iter().enumerate() {
        for (k, name) in names.iter().enumerate() {
            let mut v: Vec<f64> = d
                .vals
                .iter()
                .enumerate()
                .filter(|(j, _)| single || d.cats.get(*j) == Some(name))
                .filter_map(|(_, v)| *v)
                .collect();
            if v.is_empty() {
                continue;
            }
            v.sort_by(f64::total_cmp);
            let [q1, q2, q3] = [0.25, 0.5, 0.75].map(|q| quartile(&v, q));
            let far = 1.5 * (q3 - q1);
            let inside = |x: &&f64| (q1 - far..=q3 + far).contains(*x);
            let lo = v.iter().find(inside).copied().unwrap_or(q1);
            let hi = v.iter().rev().find(inside).copied().unwrap_or(q3);
            let x = f.plot.0 + f.slot * k as f32 + first + next * i as f32;
            let mid = x + w / 2.0;
            let color = series_color(o.m, c, i);
            const EDGE: u32 = 0x59_5959;
            let (top, bottom) = (f.y(q3), f.y(q1));
            o.shapes.push(Shape::Rect(
                (x, top, x + w.max(1.0), bottom.max(top + 1.0)),
                color,
            ));
            for (a, b) in [(q3, hi), (q1, lo)] {
                o.line((mid, f.y(a)), (mid, f.y(b)), EDGE);
                o.line((mid - w / 4.0, f.y(b)), (mid + w / 4.0, f.y(b)), EDGE);
            }
            let ring = [
                (x, top),
                (x + w, top),
                (x + w, bottom),
                (x, bottom),
                (x, top),
            ];
            o.shapes.push(Shape::Line(ring.to_vec(), 1.0, EDGE));
            o.line((x, f.y(q2)), (x + w, f.y(q2)), EDGE);
            // 平均の ×
            let m = f.y(v.iter().map(|x| x / v.len() as f64).sum());
            let s = (w / 6.0).clamp(1.5, 4.0);
            o.line((mid - s, m - s), (mid + s, m + s), EDGE);
            o.line((mid - s, m + s), (mid + s, m - s), EDGE);
            let out = v.iter().filter(|x| !inside(x));
            let dots: Vec<Shape> = out.map(|x| Shape::Dot(mid, f.y(*x), 2.5, color)).collect();
            o.shapes.extend(dots);
        }
    }
}

/// 段になった項目の木。
struct Node {
    name: String,
    value: f64,
    /// 並び順の番号（色に使う）
    top: usize,
    kids: Vec<Node>,
}

fn tree(d: &Points) -> Vec<Node> {
    let mut roots: Vec<Node> = Vec::new();
    for (j, v) in d.vals.iter().enumerate() {
        let v = v.unwrap_or(0.0);
        if !(v > 0.0 && v.is_finite()) {
            continue;
        }
        let one = [cat(d, j)];
        let path: &[String] = match d.levels.get(j) {
            Some(l) => l,
            None => &one,
        };
        let mut list = &mut roots;
        let mut top = None;
        for name in path.iter().filter(|n| !n.is_empty()) {
            let k = match list.iter().rposition(|n| n.name == *name) {
                Some(k) => k,
                None => {
                    list.push(Node {
                        name: name.clone(),
                        value: 0.0,
                        top: top.unwrap_or(list.len()),
                        kids: Vec::new(),
                    });
                    list.len() - 1
                }
            };
            list[k].value += v;
            top.get_or_insert(list[k].top);
            list = &mut list[k].kids;
        }
    }
    sort(&mut roots);
    roots
}

fn sort(list: &mut [Node]) {
    list.sort_by(|a, b| b.value.partial_cmp(&a.value).unwrap_or(Ordering::Equal));
    list.iter_mut().for_each(|n| sort(&mut n.kids));
}

/// 正方形に近い形で敷き詰める。
fn squarify(values: &[f64], mut area: Box4) -> Vec<Box4> {
    let total: f64 = values.iter().sum();
    let size = f64::from(area.2 - area.0) * f64::from(area.3 - area.1);
    let mut out = Vec::with_capacity(values.len());
    if !(total > 0.0 && size > 0.0) {
        return vec![(area.0, area.1, area.0, area.1); values.len()];
    }
    let scaled: Vec<f64> = values.iter().map(|v| v / total * size).collect();
    let mut i = 0;
    while i < scaled.len() {
        let (w, h) = (area.2 - area.0, area.3 - area.1);
        let side = f64::from(w.min(h)).max(1e-6);
        let worst = |sum: f64, min: f64, max: f64| {
            let s2 = sum * sum;
            (side * side * max / s2).max(s2 / (side * side * min))
        };
        let (mut j, mut sum) = (i + 1, scaled[i]);
        let mut best = worst(sum, scaled[i], scaled[i]);
        while j < scaled.len() {
            let next = worst(sum + scaled[j], scaled[j], scaled[i]);
            if next > best {
                break;
            }
            best = next;
            sum += scaled[j];
            j += 1;
        }
        let thick = (sum / side) as f32;
        let mut at = if w >= h { area.1 } else { area.0 };
        for v in &scaled[i..j] {
            let len = (v / sum * side) as f32;
            out.push(if w >= h {
                (area.0, at, area.0 + thick, at + len)
            } else {
                (at, area.1, at + len, area.1 + thick)
            });
            at += len;
        }
        if w >= h {
            area.0 = (area.0 + thick).min(area.2);
        } else {
            area.1 = (area.1 + thick).min(area.3);
        }
        i = j;
    }
    out
}

fn part_label(c: &Chart) -> Labels {
    c.series[0].labels.unwrap_or(Labels {
        category: true,
        ..Labels::default()
    })
}

fn node_text(l: &Labels, n: &Node, d: &Points, o: &Out<'_>) -> String {
    let mut t = Vec::new();
    if l.category {
        t.push(n.name.clone());
    }
    if l.value {
        t.push(number(n.value, d.format.as_deref(), o.m));
    }
    t.join("; ")
}

fn top_entries(m: &super::layout::Metrics<'_>, roots: &[Node]) -> Vec<Entry> {
    let mut e: Vec<&Node> = roots.iter().collect();
    e.sort_by_key(|n| n.top);
    e.iter()
        .map(|n| (n.name.clone(), color(m, n.top), Key::Box))
        .collect()
}

fn treemap(c: &Chart, d: &Points, mut area: Box4, o: &mut Out<'_>) {
    let roots = tree(d);
    legend(c.legend, &top_entries(o.m, &roots), &mut area, o);
    let l = part_label(c);
    let white = TextLook {
        color: Some(0xFF_FFFF),
        ..label_look(&l, o)
    };
    let line = o.height(white);
    fn leaves<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
        if n.kids.is_empty() {
            out.push(n);
        } else {
            n.kids.iter().for_each(|k| leaves(k, out));
        }
    }
    let boxes = squarify(&roots.iter().map(|n| n.value).collect::<Vec<_>>(), area);
    for (n, b) in roots.iter().zip(boxes) {
        let mut list = Vec::new();
        leaves(n, &mut list);
        list.sort_by(|a, b| b.value.total_cmp(&a.value));
        let parts = squarify(&list.iter().map(|n| n.value).collect::<Vec<_>>(), b);
        for (k, (leaf, r)) in list.iter().zip(parts).enumerate() {
            let r = (r.0 + 0.5, r.1 + 0.5, r.2 - 0.5, r.3 - 0.5);
            if r.2 <= r.0 || r.3 <= r.1 {
                continue;
            }
            o.shapes.push(Shape::Rect(r, color(o.m, n.top)));
            let text = node_text(&l, leaf, d, o);
            let own = o.width(&text, white) + 6.0 <= r.2 - r.0 && line <= r.3 - r.1;
            if own && (list.len() > 1 || !n.kids.is_empty() || k == 0) {
                // 左下に項目、左上に大きな分類（Excel の並べ方）
                let head = k == 0 && !n.kids.is_empty() && r.3 - r.1 >= line * 2.0;
                if head {
                    o.text(
                        (r.0 + 3.0, r.1 + 1.0, r.2, r.1 + 1.0 + line),
                        &n.name,
                        Anchor::Start,
                        TextLook {
                            bold: Some(true),
                            ..white
                        },
                    );
                }
                o.text(
                    (r.0 + 3.0, r.3 - line - 1.0, r.2, r.3 - 1.0),
                    &text,
                    Anchor::Start,
                    white,
                );
            }
        }
    }
}

fn sunburst(c: &Chart, d: &Points, mut area: Box4, o: &mut Out<'_>) {
    let roots = tree(d);
    legend(c.legend, &top_entries(o.m, &roots), &mut area, o);
    fn depth(n: &[Node]) -> usize {
        n.iter().map(|n| 1 + depth(&n.kids)).max().unwrap_or(0)
    }
    let rings = depth(&roots).max(1);
    let total: f64 = roots.iter().map(|n| n.value).sum();
    if total <= 0.0 {
        return;
    }
    let (cx, cy) = ((area.0 + area.2) / 2.0, (area.1 + area.3) / 2.0);
    let radius = (area.2 - area.0).min(area.3 - area.1) / 2.0;
    let hole = radius / (rings + 1) as f32;
    let thick = (radius - hole) / rings as f32;
    let l = part_label(c);
    let look = TextLook {
        color: Some(0xFF_FFFF),
        ..label_look(&l, o)
    };
    let line = o.height(look);
    let mut open: Vec<(&[Node], f64, usize)> = vec![(&roots, 0.0, 0)];
    let mut texts = Vec::new();
    while let Some((list, mut from, ring)) = open.pop() {
        for n in list {
            let part = n.value / total;
            let (r0, r1) = (hole + thick * ring as f32, hole + thick * (ring + 1) as f32);
            let steps = ((part * 120.0).ceil() as usize).max(2);
            let arc = |r: f32| {
                (0..=steps).map(move |s| {
                    let t = from + part * s as f64 / steps as f64;
                    let a = (t * std::f64::consts::TAU - std::f64::consts::FRAC_PI_2) as f32;
                    (cx + r * a.cos(), cy + r * a.sin())
                })
            };
            let mut p: Vec<(f32, f32)> = arc(r1).collect();
            let mut inner: Vec<(f32, f32)> = arc(r0).collect();
            inner.reverse();
            p.extend(inner);
            let mut edge = p.clone();
            edge.push(p[0]);
            o.shapes.push(Shape::Polygon(p, color(o.m, n.top)));
            o.shapes.push(Shape::Line(edge, 1.0, 0xFF_FFFF));
            let a =
                ((from + part / 2.0) * std::f64::consts::TAU - std::f64::consts::FRAC_PI_2) as f32;
            let r = (r0 + r1) / 2.0;
            let text = node_text(&l, n, d, o);
            // 入るものだけ
            if o.width(&text, look) + 2.0 <= thick.max(r * part as f32 * std::f32::consts::TAU)
                && (part as f32) * std::f32::consts::TAU * r >= line
            {
                texts.push((text, cx + r * a.cos(), cy + r * a.sin()));
            }
            if !n.kids.is_empty() {
                open.push((&n.kids, from, ring + 1));
            }
            from += part;
        }
    }
    for (t, x, y) in texts {
        let w = o.width(&t, look) + 4.0;
        o.text(
            (x - w / 2.0, y - line / 2.0, x + w / 2.0, y + line / 2.0),
            &t,
            Anchor::Middle,
            look,
        );
    }
}

/// レーダー。
pub(super) fn radar(c: &Chart, data: &[Points], area: Box4, o: &mut Out<'_>) {
    let n = data.iter().map(|d| d.vals.len()).max().unwrap_or(0);
    if n == 0 {
        return;
    }
    let [x_look, y_look] = o.looks.ticks;
    let line = o.height(x_look);
    let (cx, cy) = ((area.0 + area.2) / 2.0, (area.1 + area.3) / 2.0);
    let radius = ((area.2 - area.0).min(area.3 - area.1) / 2.0 - line * 1.3).max(5.0);
    let all = data.iter().flat_map(|d| d.vals.iter().flatten().copied());
    let ticks = ticks_up(radius / o.m.point.1);
    let range = c.ranges[0];
    let top = all.clone().fold(0.0, f64::max);
    let mut s = Scale::new(all, true, ticks, range);
    // レーダーでは、端に余裕を取らない
    if range.max.is_none() && s.hi - s.step >= top && s.hi - s.step > s.lo {
        s.hi -= s.step;
    }
    let at = |j: usize, part: f32| {
        let a = j as f32 / n as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        (cx + radius * part * a.cos(), cy + radius * part * a.sin())
    };
    let format = data[0].format.as_deref();
    let (labels, w) = axis_labels(s, format, y_look, o);
    for (v, text) in &labels {
        let part = s.at(*v);
        let ring: Vec<(f32, f32)> = (0..=n).map(|j| at(j % n, part)).collect();
        o.shapes.push(Shape::Line(ring, 1.0, TICK));
        let y = cy - radius * part;
        let h = o.height(y_look);
        o.text(
            (cx - w - 3.0, y - h / 2.0, cx - 3.0, y + h / 2.0),
            text,
            Anchor::End,
            y_look,
        );
    }
    let names = data.iter().max_by_key(|d| d.cats.len());
    for j in 0..n.min(200) {
        let p = at(j, 1.0);
        o.line((cx, cy), p, TICK);
        let name = names.map_or(String::new(), |d| cat(d, j));
        let w = o.width(&name, x_look) + 4.0;
        let t = at(j, 1.0 + line * 0.7 / radius);
        let (l, anchor) = if (t.0 - cx).abs() < radius * 0.05 {
            (t.0 - w / 2.0, Anchor::Middle)
        } else if t.0 > cx {
            (t.0, Anchor::Start)
        } else {
            (t.0 - w, Anchor::End)
        };
        o.text(
            (
                l.max(area.0),
                t.1 - line / 2.0,
                (l + w).min(area.2),
                t.1 + line / 2.0,
            ),
            &name,
            anchor,
            x_look,
        );
    }
    for (i, d) in data.iter().enumerate() {
        let mut p: Vec<Option<(f32, f32)>> = (0..n)
            .map(|j| d.vals.get(j).copied().flatten().map(|v| at(j, s.at(v))))
            .collect();
        p.push(p[0]);
        polyline(&p, c.series[i].markers, series_color(o.m, c, i), o);
        if let Some(l) = &c.series[i].labels {
            for (j, p) in p[..n].iter().enumerate() {
                if let (Some(p), Some(v)) = (p, d.vals.get(j).copied().flatten()) {
                    let text = text_of(l, d, j, v, o);
                    label_at(&text, (p.0, p.1 - line / 2.0 - 2.0), l, o);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squares_fill_the_area() {
        let r = squarify(
            &[6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0],
            (0.0, 0.0, 600.0, 400.0),
        );
        let size: f32 = r.iter().map(|b| (b.2 - b.0) * (b.3 - b.1)).sum();
        assert!((size - 240_000.0).abs() < 10.0);
        assert!(r.iter().all(|b| b.2 <= 600.1 && b.3 <= 400.1));
        // 広さは値に比例する
        assert!(((r[0].2 - r[0].0) * (r[0].3 - r[0].1) - 60_000.0).abs() < 5.0);
    }

    #[test]
    fn quartiles_leave_out_the_median() {
        let v: Vec<f64> = (1..=7).map(f64::from).collect();
        assert_eq!([0.25, 0.5, 0.75].map(|q| quartile(&v, q)), [2.0, 4.0, 6.0]);
    }

    #[test]
    fn levels_make_a_tree() {
        let d = Points {
            vals: vec![Some(1.0), Some(5.0), Some(2.0)],
            levels: [["東", "a"], ["東", "b"], ["西", "a"]]
                .map(|l| l.map(str::to_owned).to_vec())
                .to_vec(),
            ..Points::default()
        };
        let t = tree(&d);
        assert_eq!((t.len(), t[0].value, t[0].kids.len()), (2, 6.0, 2));
        assert_eq!((t[0].kids[0].name.as_str(), t[1].top), ("b", 1));
    }
}

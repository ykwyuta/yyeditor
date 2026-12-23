//! グラフの配置（描く図形の並びを作る。描画の部品にはよらない）。
//!
//! 座標はグラフの左上を原点とする DIP。色・棒の幅・目盛りの決め方は Excel の既定に近づける。

use yy_numfmt::DateSystem;

use super::{Chart, ChartKind, Legend, Points, Stacking, nice_scale};

/// 系列の色（Office の既定のテーマ）。
pub const COLORS: [u32; 6] = [0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47];
const TEXT: u32 = 0x404040;
const AXIS: u32 = 0xBFBFBF;
const TICK: u32 = 0xE3E3E3;

/// 文字の寄せ方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    Start,
    Middle,
    End,
}

/// 長方形（左・上・右・下）。
pub type Box4 = (f32, f32, f32, f32);

/// 描く図形。
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Rect(Box4, u32),
    /// 折れ線（点・太さ・色）
    Line(Vec<(f32, f32)>, f32, u32),
    /// 塗った多角形
    Polygon(Vec<(f32, f32)>, u32),
    /// 点（中心・半径・色）
    Dot(f32, f32, f32, u32),
    /// 1 行の文字（枠の上下の中央に置く。はみ出した分は切る）
    Text {
        at: Box4,
        text: String,
        anchor: Anchor,
        bold: bool,
        color: u32,
    },
}

/// 配置に使う文字の大きさ。
pub struct Metrics<'a> {
    pub line: f32,
    pub width: &'a dyn Fn(&str) -> f32,
    pub dates: DateSystem,
}

/// `i` 番目の色。一巡したら濃さを変えて、隣と見分けられるようにする。
fn color(i: usize) -> u32 {
    let c = COLORS[i % COLORS.len()];
    let shade = [1.0, 0.6, 0.8, 0.45][i / COLORS.len() % 4];
    [16, 8, 0].into_iter().fold(0, |out, s| {
        out | (((c >> s & 0xFF) as f32 * shade) as u32) << s
    })
}

/// 系列の色（指定がなければ順に）。
fn series_color(c: &Chart, i: usize) -> u32 {
    c.series[i].color.unwrap_or_else(|| color(i))
}

/// 1 本の軸の目盛り。
#[derive(Clone, Copy)]
struct Scale {
    lo: f64,
    hi: f64,
    step: f64,
}

impl Scale {
    /// `zero` なら 0 を含める。そうでなくても、値の幅が狭くなければ 0 から始める（Excel と同じ）。
    fn new(values: impl Iterator<Item = f64>, zero: bool, ticks: usize) -> Scale {
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for v in values.filter(|v| v.is_finite()) {
            lo = lo.min(v);
            hi = hi.max(v);
        }
        if lo > hi {
            (lo, hi) = (0.0, 1.0);
        }
        if lo > 0.0 && (zero || lo < hi * 5.0 / 6.0) {
            lo = 0.0;
        }
        if hi < 0.0 && (zero || hi > lo * 5.0 / 6.0) {
            hi = 0.0;
        }
        let (lo, hi, step) = nice_scale(lo, hi, ticks);
        Scale { lo, hi, step }
    }

    /// 0〜1 の位置（範囲の外は端）。
    fn at(self, v: f64) -> f32 {
        // 大きな値でもあふれないよう、半分にしてから引く
        let span = self.hi / 2.0 - self.lo / 2.0;
        if span <= 0.0 || !span.is_finite() {
            return 0.0;
        }
        ((v / 2.0 - self.lo / 2.0) / span).clamp(0.0, 1.0) as f32
    }

    fn ticks(self) -> Vec<f64> {
        let mut v = Vec::new();
        for i in 0..=50 {
            let t = self.lo + self.step * f64::from(i);
            if !t.is_finite() || t > self.hi + self.step * 1e-6 || (i > 0 && self.step <= 0.0) {
                break;
            }
            // 0.30000000000000004 のような端数を落とす
            v.push(if t.abs() < self.step * 1e-9 { 0.0 } else { t });
        }
        v
    }
}

fn number(v: f64, format: Option<&str>, m: &Metrics<'_>) -> String {
    match format {
        Some(f) => yy_numfmt::format_number(f, v, m.dates),
        None => yy_numfmt::general_fit(v, 10).unwrap_or_else(|| yy_numfmt::general(v)),
    }
}

struct Out<'a> {
    shapes: Vec<Shape>,
    m: &'a Metrics<'a>,
}

impl Out<'_> {
    fn text(&mut self, at: Box4, text: &str, anchor: Anchor) {
        self.styled(at, text, anchor, false);
    }

    fn styled(&mut self, at: Box4, text: &str, anchor: Anchor, bold: bool) {
        if !text.is_empty() && at.2 > at.0 && at.3 > at.1 {
            self.shapes.push(Shape::Text {
                at,
                text: text.chars().take(200).collect(),
                anchor,
                bold,
                color: TEXT,
            });
        }
    }

    fn line(&mut self, a: (f32, f32), b: (f32, f32), color: u32) {
        self.shapes.push(Shape::Line(vec![a, b], 1.0, color));
    }
}

/// グラフを `w` × `h` の大きさに配置する（`data` は系列ごとの値）。
pub fn layout(c: &Chart, data: &[Points], (w, h): (f32, f32), m: &Metrics<'_>) -> Vec<Shape> {
    let mut o = Out {
        shapes: Vec::new(),
        m,
    };
    if !(w > 20.0 && h > 20.0) {
        return o.shapes;
    }
    let pad = 8.0;
    let line = m.line;
    let mut area = (pad, pad, w - pad, h - pad);
    let title = if !c.title.is_empty() {
        c.title.to_string()
    } else if c.auto_title && data.len() == 1 {
        data[0].name.clone()
    } else {
        String::new()
    };
    if !title.is_empty() && h > line * 4.0 {
        o.styled(
            (pad, area.1, w - pad, area.1 + line),
            &title,
            Anchor::Middle,
            true,
        );
        area.1 += line + 4.0;
    }
    if c.kind == ChartKind::Other {
        o.text(area, "この種類のグラフは表示できません", Anchor::Middle);
        return o.shapes;
    }
    if data.iter().all(|d| d.vals.iter().all(Option::is_none)) || data.len() != c.series.len() {
        o.text(area, "値がありません", Anchor::Middle);
        return o.shapes;
    }
    // 凡例（円は項目ごと、ほかは系列ごと）
    let entries: Vec<(String, u32)> = if c.kind.is_round() {
        let d = &data[0];
        (0..d.vals.len())
            .take(200)
            .map(|i| {
                let name = d
                    .cats
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| (i + 1).to_string());
                (name, color(i))
            })
            .collect()
    } else {
        data.iter()
            .enumerate()
            .map(|(i, d)| {
                let name = if d.name.is_empty() {
                    format!("系列{}", i + 1)
                } else {
                    d.name.clone()
                };
                (name, series_color(c, i))
            })
            .collect()
    };
    legend(c.legend, &entries, &mut area, &mut o);
    if area.2 - area.0 < 20.0 || area.3 - area.1 < 20.0 {
        return o.shapes;
    }
    match c.kind {
        ChartKind::Pie | ChartKind::Doughnut => round(c, data, area, &mut o),
        ChartKind::Scatter => scatter(c, data, area, &mut o),
        _ => bars_and_lines(c, data, area, &mut o),
    }
    o.shapes
}

/// 凡例を置き、その分だけ `area` を狭める。
fn legend(at: Legend, entries: &[(String, u32)], area: &mut Box4, o: &mut Out<'_>) {
    let line = o.m.line;
    let swatch = line * 0.5;
    let (aw, ah) = (area.2 - area.0, area.3 - area.1);
    let item = |o: &mut Out<'_>, x: f32, y: f32, right: f32, (name, color): &(String, u32)| {
        let mid = y + line / 2.0;
        o.shapes.push(Shape::Rect(
            (x, mid - swatch / 2.0, x + swatch, mid + swatch / 2.0),
            *color,
        ));
        o.text((x + swatch + 4.0, y, right, y + line), name, Anchor::Start);
    };
    let width = |e: &(String, u32)| (o.m.width)(&e.0) + swatch + 10.0;
    match at {
        Legend::None => {}
        Legend::Right | Legend::Left => {
            let lw = entries.iter().map(width).fold(0.0, f32::max).min(aw * 0.4);
            let fit = ((ah / line) as usize).max(1);
            let n = entries.len().min(fit);
            let x = if at == Legend::Right {
                area.2 -= lw + 8.0;
                area.2 + 8.0
            } else {
                let x = area.0;
                area.0 += lw + 8.0;
                x
            };
            let top = area.1 + ((ah - n as f32 * line) / 2.0).max(0.0);
            for (i, e) in entries.iter().take(n).enumerate() {
                item(o, x, top + i as f32 * line, x + lw, e);
            }
        }
        Legend::Top | Legend::Bottom => {
            // 入るだけ並べて折り返す（3 行まで）
            let mut rows: Vec<Vec<(f32, &(String, u32))>> = vec![Vec::new()];
            let mut used = vec![0.0f32];
            for e in entries {
                let ew = width(e).min(aw);
                if used[rows.len() - 1] + ew > aw && !rows[rows.len() - 1].is_empty() {
                    if rows.len() == 3 {
                        break;
                    }
                    rows.push(Vec::new());
                    used.push(0.0);
                }
                let k = rows.len() - 1;
                rows[k].push((ew, e));
                used[k] += ew;
            }
            let lh = rows.len() as f32 * line;
            let mut y = if at == Legend::Bottom {
                area.3 -= lh + 4.0;
                area.3 + 4.0
            } else {
                let y = area.1;
                area.1 += lh + 4.0;
                y
            };
            for (row, used) in rows.iter().zip(used) {
                let mut x = area.0 + (aw - used) / 2.0;
                for (ew, e) in row {
                    item(o, x, y, x + ew, e);
                    x += ew;
                }
                y += line;
            }
        }
    }
}

/// 円・ドーナツ。
fn round(c: &Chart, data: &[Points], area: Box4, o: &mut Out<'_>) {
    let (cx, cy) = ((area.0 + area.2) / 2.0, (area.1 + area.3) / 2.0);
    let radius = (area.2 - area.0).min(area.3 - area.1) / 2.0;
    let rings = if c.kind == ChartKind::Pie {
        1
    } else {
        data.len()
    };
    let hole = if c.kind == ChartKind::Pie {
        0.0
    } else {
        radius * 0.5
    };
    let thick = (radius - hole) / rings as f32;
    for (k, d) in data.iter().take(rings).enumerate() {
        let (r0, r1) = (hole + thick * k as f32, hole + thick * (k + 1) as f32);
        let vals = || d.vals.iter().map(|v| v.unwrap_or(0.0).abs());
        let max = vals().fold(0.0, f64::max);
        if max <= 0.0 {
            continue;
        }
        // 大きな値の和があふれないよう、最大値で割ってから足す
        let sum: f64 = vals().map(|v| v / max).sum();
        let mut from = 0.0f64;
        for (i, v) in vals().enumerate() {
            let part = v / max / sum;
            if part <= 0.0 {
                continue;
            }
            let to = from + part;
            let color = color(i);
            let steps = ((part * 120.0).ceil() as usize).max(2);
            let arc = |r: f32| {
                (0..=steps).map(move |s| {
                    let t = from + part * s as f64 / steps as f64;
                    let a = (t * std::f64::consts::TAU - std::f64::consts::FRAC_PI_2) as f32;
                    (cx + r * a.cos(), cy + r * a.sin())
                })
            };
            let mut p: Vec<(f32, f32)> = arc(r1).collect();
            if r0 > 0.0 {
                let mut inner: Vec<(f32, f32)> = arc(r0).collect();
                inner.reverse();
                p.extend(inner);
            } else {
                p.push((cx, cy));
            }
            // 区切りの白い線
            let mut edge = p.clone();
            edge.push(p[0]);
            o.shapes.push(Shape::Polygon(p, color));
            if part < 1.0 {
                o.shapes.push(Shape::Line(edge, 1.0, 0xFFFFFF));
            }
            from = to;
        }
    }
}

/// 軸の題名を置き、その分だけ `area` を狭める（横の軸・縦の軸。縦の軸の題名は軸の上に横書き）。
fn axis_titles(bottom: &str, left: &str, area: &mut Box4, o: &mut Out<'_>) {
    let line = o.m.line;
    if !left.is_empty() {
        o.text((area.0, area.1, area.2, area.1 + line), left, Anchor::Start);
        area.1 += line;
    }
    if !bottom.is_empty() {
        o.text(
            (area.0, area.3 - line, area.2, area.3),
            bottom,
            Anchor::Middle,
        );
        area.3 -= line;
    }
}

/// 縦の値の軸（目盛りの線と数字）。数字は `x` の左（`right` なら右）に置く。
fn value_axis(
    s: Scale,
    labels: &[(f64, String)],
    plot: Box4,
    x: Option<f32>,
    right: bool,
    o: &mut Out<'_>,
) {
    let line = o.m.line;
    for (v, text) in labels {
        let y = plot.3 - s.at(*v) * (plot.3 - plot.1);
        if !right {
            o.line((plot.0, y), (plot.2, y), TICK);
        }
        if let Some(x) = x {
            let (at, anchor) = if right {
                (
                    (plot.2 + 4.0, y - line / 2.0, x, y + line / 2.0),
                    Anchor::Start,
                )
            } else {
                (
                    (x, y - line / 2.0, plot.0 - 4.0, y + line / 2.0),
                    Anchor::End,
                )
            };
            o.text(at, text, anchor);
        }
    }
}

fn axis_labels(s: Scale, format: Option<&str>, m: &Metrics<'_>) -> (Vec<(f64, String)>, f32) {
    let v: Vec<(f64, String)> = s
        .ticks()
        .into_iter()
        .map(|t| (t, number(t, format, m)))
        .collect();
    let w = v.iter().map(|l| (m.width)(&l.1)).fold(0.0, f32::max) + 4.0;
    (v, w)
}

/// 高さ（幅）に合う目盛りの数。
fn tick_count(len: f32, each: f32) -> usize {
    ((len / each.max(1.0)) as usize).clamp(1, 10)
}

/// 積み上げの途中（第 2 軸か・種類、正の側・負の側の今の高さ、項目ごとの絶対値の和）。
type Totals = ((bool, ChartKind), Vec<f64>, Vec<f64>, Vec<f64>);

/// 縦棒・横棒・折れ線・面（組み合わせも）。
fn bars_and_lines(c: &Chart, data: &[Points], mut area: Box4, o: &mut Out<'_>) {
    let m = o.m;
    let line = m.line;
    let horizontal = c.kind == ChartKind::Bar;
    let kind = |i: usize| {
        let k = c.series[i].kind.unwrap_or(c.kind);
        // 横棒にほかの種類は重ねられない
        if horizontal { ChartKind::Bar } else { k }
    };
    let n = data
        .iter()
        .map(|d| d.vals.len().max(d.cats.len()))
        .max()
        .unwrap_or(0);
    if n == 0 {
        return;
    }
    let secondary = |i: usize| c.series[i].secondary && !horizontal;
    // 積み上げた値（系列ごとに 始め・終わり）。軸・種類ごとに積む
    let mut spans: Vec<Vec<Option<(f64, f64)>>> = Vec::with_capacity(data.len());
    let group = |i: usize| (secondary(i), kind(i));
    let mut totals: Vec<Totals> = Vec::new();
    for (i, d) in data.iter().enumerate() {
        if c.stacking == Stacking::None {
            spans.push(
                (0..n)
                    .map(|j| d.vals.get(j).copied().flatten().map(|v| (0.0, v)))
                    .collect(),
            );
            continue;
        }
        let g = group(i);
        let t = match totals.iter().position(|t| t.0 == g) {
            Some(t) => t,
            None => {
                let mut sum = vec![0.0; n];
                for (_, e) in data.iter().enumerate().filter(|(k, _)| group(*k) == g) {
                    for (s, v) in sum.iter_mut().zip(&e.vals) {
                        *s += v.unwrap_or(0.0).abs();
                    }
                }
                totals.push((g, vec![0.0; n], vec![0.0; n], sum));
                totals.len() - 1
            }
        };
        let (_, up, down, sum) = &mut totals[t];
        let bars = matches!(g.1, ChartKind::Column | ChartKind::Bar);
        spans.push(
            (0..n)
                .map(|j| {
                    let v = d.vals.get(j).copied().flatten();
                    let mut x = v.unwrap_or(0.0);
                    if c.stacking == Stacking::Percent {
                        x = if sum[j] > 0.0 { x / sum[j] } else { 0.0 };
                    }
                    // 棒は正と負を別に積む
                    let base = if bars && x < 0.0 {
                        &mut down[j]
                    } else {
                        &mut up[j]
                    };
                    let from = *base;
                    *base += x;
                    (v.is_some() || !bars).then_some((from, *base))
                })
                .collect(),
        );
    }
    let has2 = (0..data.len()).any(secondary) && !(0..data.len()).all(secondary);
    let (bottom_title, left_title) = if horizontal {
        (&c.y_title, &c.x_title)
    } else {
        (&c.x_title, &c.y_title)
    };
    axis_titles(bottom_title, left_title, &mut area, o);
    let axis = |second: bool, len: f32, each: f32| {
        let on = |i: &usize| !has2 || secondary(*i) == second;
        let zero = c.stacking != Stacking::None
            || (0..data.len())
                .filter(on)
                .any(|i| kind(i) != ChartKind::Line);
        let values = (0..data.len())
            .filter(on)
            .flat_map(|i| spans[i].iter().flatten())
            .map(|s| s.1);
        let mut s = Scale::new(values, zero, tick_count(len, each));
        if c.stacking == Stacking::Percent {
            // 100% を超える目盛りは出さない
            (s.lo, s.hi) = (s.lo.max(-1.0), s.hi.min(1.0));
        }
        let format = if c.stacking == Stacking::Percent {
            Some("0%")
        } else {
            (0..data.len())
                .find(on)
                .and_then(|i| data[i].format.as_deref())
        };
        let (labels, w) = axis_labels(s, format, m);
        (s, labels, w)
    };
    let cat = |j: usize| -> String {
        data.iter()
            .find_map(|d| d.cats.get(j))
            .cloned()
            .unwrap_or_else(|| {
                if data.iter().all(|d| d.cats.is_empty()) {
                    (j + 1).to_string()
                } else {
                    String::new()
                }
            })
    };
    // 項目名の幅（多ければ間を空けて調べる）
    let cat_w = (0..n)
        .step_by(n.div_ceil(200))
        .map(|j| (m.width)(&cat(j)))
        .fold(0.0, f32::max);
    if horizontal {
        let lw = cat_w.min((area.2 - area.0) * 0.4) + 6.0;
        let (_, _, tick_w) = axis(false, area.2 - area.0, 60.0);
        let plot = (area.0 + lw, area.1, area.2 - tick_w / 2.0, area.3 - line);
        if plot.2 - plot.0 < 5.0 || plot.3 - plot.1 < 5.0 {
            return;
        }
        let (s, labels, _) = axis(false, plot.2 - plot.0, tick_w + 16.0);
        let x_at = |v: f64| plot.0 + s.at(v) * (plot.2 - plot.0);
        for (v, text) in &labels {
            let x = x_at(*v);
            o.line((x, plot.1), (x, plot.3), TICK);
            o.text(
                (x - tick_w, plot.3 + 1.0, x + tick_w, plot.3 + line),
                text,
                Anchor::Middle,
            );
        }
        let slot = (plot.3 - plot.1) / n as f32;
        let bars = if c.stacking == Stacking::None {
            data.len()
        } else {
            1
        };
        let bw = slot / (bars as f32 + 1.0);
        let zero = x_at(0.0);
        for (i, sp) in spans.iter().enumerate() {
            let k = if c.stacking == Stacking::None { i } else { 0 };
            for (j, s) in sp.iter().enumerate() {
                let Some((a, b)) = *s else { continue };
                // 最初の項目・系列が下（Excel と同じ）
                let y = plot.3 - slot * j as f32 - bw * (0.5 + k as f32);
                let (xa, xb) = (x_at(a), x_at(b));
                o.shapes.push(Shape::Rect(
                    (xa.min(xb), y - bw.max(1.0), xa.max(xb), y),
                    series_color(c, i),
                ));
            }
        }
        o.line((zero, plot.1), (zero, plot.3), AXIS);
        let every = (line / slot).ceil().max(1.0) as usize;
        for j in (0..n).step_by(every) {
            let y = plot.3 - slot * (j as f32 + 0.5);
            o.text(
                (area.0, y - line / 2.0, plot.0 - 4.0, y + line / 2.0),
                &cat(j),
                Anchor::End,
            );
        }
        return;
    }
    let height = area.3 - area.1 - line;
    let (s1, labels1, w1) = axis(false, height, line * 1.8);
    let second = has2.then(|| axis(true, height, line * 1.8));
    let w2 = second.as_ref().map_or(0.0, |s| s.2 + 4.0);
    let plot = (
        area.0 + w1 + 4.0,
        area.1 + line / 2.0,
        area.2 - w2,
        area.3 - line,
    );
    if plot.2 - plot.0 < 5.0 || plot.3 - plot.1 < 5.0 {
        return;
    }
    value_axis(s1, &labels1, plot, Some(area.0), false, o);
    if let Some((s, l, _)) = &second {
        value_axis(*s, l, plot, Some(area.2), true, o);
    }
    let scale = |i: usize| match &second {
        Some((s, ..)) if secondary(i) => *s,
        _ => s1,
    };
    let y_at = |s: Scale, v: f64| plot.3 - s.at(v) * (plot.3 - plot.1);
    let slot = (plot.2 - plot.0) / n as f32;
    // 面だけのグラフは端から端まで、ほかは項目の幅の中央
    let edge = (0..data.len()).all(|i| kind(i) == ChartKind::Area) && n > 1;
    let x_at = |j: usize| {
        if edge {
            plot.0 + (plot.2 - plot.0) * j as f32 / (n - 1) as f32
        } else {
            plot.0 + slot * (j as f32 + 0.5)
        }
    };
    // 面・棒・線の順に重ねる
    for (i, sp) in spans.iter().enumerate() {
        if kind(i) != ChartKind::Area {
            continue;
        }
        let s = scale(i);
        let at = |v: Option<(f64, f64)>| v.unwrap_or((0.0, 0.0));
        let mut p: Vec<(f32, f32)> = (0..n).map(|j| (x_at(j), y_at(s, at(sp[j]).1))).collect();
        p.extend((0..n).rev().map(|j| (x_at(j), y_at(s, at(sp[j]).0))));
        o.shapes.push(Shape::Polygon(p, series_color(c, i)));
    }
    let columns: Vec<usize> = (0..data.len())
        .filter(|i| kind(*i) == ChartKind::Column)
        .collect();
    let bars = if c.stacking == Stacking::None {
        columns.len()
    } else {
        1
    };
    let bw = slot / (bars as f32 + 1.0);
    for (k, &i) in columns.iter().enumerate() {
        let k = if c.stacking == Stacking::None { k } else { 0 };
        let s = scale(i);
        for (j, v) in spans[i].iter().enumerate() {
            let Some((a, b)) = *v else { continue };
            let x = plot.0 + slot * j as f32 + bw * (0.5 + k as f32);
            let (ya, yb) = (y_at(s, a), y_at(s, b));
            o.shapes.push(Shape::Rect(
                (x, ya.min(yb), x + bw.max(1.0), ya.max(yb)),
                series_color(c, i),
            ));
        }
    }
    let zero = y_at(s1, 0.0);
    o.line((plot.0, zero), (plot.2, zero), AXIS);
    for (i, sp) in spans.iter().enumerate() {
        if matches!(kind(i), ChartKind::Column | ChartKind::Area) {
            continue;
        }
        let s = scale(i);
        let points: Vec<Option<(f32, f32)>> = sp
            .iter()
            .enumerate()
            .map(|(j, v)| v.map(|v| (x_at(j), y_at(s, v.1))))
            .collect();
        polyline(&points, c.series[i].markers, series_color(c, i), o);
    }
    let every = ((cat_w.min(120.0) + 6.0) / slot).ceil().max(1.0) as usize;
    let half = (slot * every as f32 / 2.0).max(4.0);
    for j in (0..n).step_by(every) {
        let x = x_at(j);
        o.text(
            (x - half, plot.3 + 1.0, x + half, plot.3 + line),
            &cat(j),
            Anchor::Middle,
        );
    }
}

/// 線（値のない所で切る）と点。
fn polyline(points: &[Option<(f32, f32)>], markers: bool, color: u32, o: &mut Out<'_>) {
    for run in points.split(Option::is_none) {
        let run: Vec<(f32, f32)> = run.iter().flatten().copied().collect();
        if run.len() > 1 {
            o.shapes.push(Shape::Line(run.clone(), 2.25, color));
        }
        if markers || run.len() == 1 {
            o.shapes
                .extend(run.iter().map(|p| Shape::Dot(p.0, p.1, 3.0, color)));
        }
    }
}

/// 散布図。
fn scatter(c: &Chart, data: &[Points], mut area: Box4, o: &mut Out<'_>) {
    let m = o.m;
    let line = m.line;
    // x に数値でないものがあれば 1, 2, 3, …（Excel と同じ）
    let xs: Vec<Vec<f64>> = data
        .iter()
        .map(|d| {
            let numeric = !d.xs.is_empty() && d.xs.iter().all(Option::is_some);
            (0..d.vals.len())
                .map(|j| match d.xs.get(j) {
                    Some(Some(x)) if numeric => *x,
                    _ => (j + 1) as f64,
                })
                .collect()
        })
        .collect();
    axis_titles(&c.x_title, &c.y_title, &mut area, o);
    let all_y = data.iter().flat_map(|d| d.vals.iter().flatten().copied());
    let height = area.3 - area.1 - line;
    let sy = Scale::new(all_y, false, tick_count(height, line * 1.8));
    let y_format = data.first().and_then(|d| d.format.as_deref());
    let (y_labels, yw) = axis_labels(sy, y_format, m);
    let x_format = data.first().and_then(|d| d.x_format.as_deref());
    let sx = |ticks| Scale::new(xs.iter().flatten().copied(), false, ticks);
    let xw = axis_labels(sx(5), x_format, m).1;
    let plot = (
        area.0 + yw + 4.0,
        area.1 + line / 2.0,
        area.2 - xw / 2.0,
        area.3 - line,
    );
    if plot.2 - plot.0 < 5.0 || plot.3 - plot.1 < 5.0 {
        return;
    }
    let sx = sx(tick_count(plot.2 - plot.0, xw + 16.0));
    let x_at = |v: f64| plot.0 + sx.at(v) * (plot.2 - plot.0);
    let y_at = |v: f64| plot.3 - sy.at(v) * (plot.3 - plot.1);
    value_axis(sy, &y_labels, plot, Some(area.0), false, o);
    for (v, text) in axis_labels(sx, x_format, m).0 {
        let x = x_at(v);
        o.line((x, plot.1), (x, plot.3), TICK);
        o.text(
            (x - xw, plot.3 + 1.0, x + xw, plot.3 + line),
            &text,
            Anchor::Middle,
        );
    }
    o.line((plot.0, y_at(0.0)), (plot.2, y_at(0.0)), AXIS);
    o.line((x_at(0.0), plot.1), (x_at(0.0), plot.3), AXIS);
    for (i, d) in data.iter().enumerate() {
        let points: Vec<Option<(f32, f32)>> = d
            .vals
            .iter()
            .zip(&xs[i])
            .map(|(v, x)| v.map(|v| (x_at(*x), y_at(v))))
            .collect();
        let color = series_color(c, i);
        let s = &c.series[i];
        if s.lines {
            polyline(&points, s.markers, color, o);
        } else {
            o.shapes.extend(
                points
                    .iter()
                    .flatten()
                    .map(|p| Shape::Dot(p.0, p.1, 3.0, color)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chart::{Series, SeriesName};
    use crate::formula::Formula;

    fn metrics<'a>() -> Metrics<'a> {
        Metrics {
            line: 16.0,
            width: &|s| s.chars().count() as f32 * 7.0,
            dates: DateSystem::D1900,
        }
    }

    fn chart(kind: ChartKind, rows: &[&[Option<f64>]]) -> (Chart, Vec<Points>) {
        let series = rows
            .iter()
            .map(|_| Series::new(SeriesName::None, None, Formula::parse("=A1").unwrap()))
            .collect();
        let data = rows
            .iter()
            .enumerate()
            .map(|(i, r)| Points {
                name: format!("s{i}"),
                cats: (0..r.len()).map(|j| format!("c{j}")).collect(),
                vals: r.to_vec(),
                ..Points::default()
            })
            .collect();
        let c = Chart {
            kind,
            series,
            ..Chart::default()
        };
        (c, data)
    }

    fn rects(s: &[Shape], color: u32) -> Vec<Box4> {
        s.iter()
            .filter_map(|s| match s {
                Shape::Rect(b, c) if *c == color => Some(*b),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn columns_are_proportional_and_stack() {
        let (mut c, d) = chart(
            ChartKind::Column,
            &[&[Some(10.0), Some(20.0)], &[Some(30.0), None]],
        );
        c.legend = Legend::None;
        let s = layout(&c, &d, (400.0, 300.0), &metrics());
        let a = rects(&s, COLORS[0]);
        let h = |b: Box4| b.3 - b.1;
        assert_eq!(a.len(), 2);
        assert!((h(a[1]) - 2.0 * h(a[0])).abs() < 0.01);
        assert_eq!(rects(&s, COLORS[1]).len(), 1);
        c.stacking = Stacking::Stacked;
        let s = layout(&c, &d, (400.0, 300.0), &metrics());
        let (a, b) = (rects(&s, COLORS[0]), rects(&s, COLORS[1]));
        // 2 つ目は 1 つ目の上に載る
        assert!((a[0].1 - b[0].3).abs() < 0.01 && a[0].0 == b[0].0);
        c.stacking = Stacking::Percent;
        let s = layout(&c, &d, (400.0, 300.0), &metrics());
        assert!(
            s.iter()
                .any(|s| matches!(s, Shape::Text { text, .. } if text == "100%"))
        );
        // 横棒は横に伸びる
        c.kind = ChartKind::Bar;
        c.stacking = Stacking::None;
        let s = layout(&c, &d, (400.0, 300.0), &metrics());
        let a = rects(&s, COLORS[0]);
        assert!(((a[1].2 - a[1].0) - 2.0 * (a[0].2 - a[0].0)).abs() < 0.01);
    }

    #[test]
    fn lines_break_at_missing_values() {
        let (c, d) = chart(
            ChartKind::Line,
            &[&[
                Some(1.0),
                Some(2.0),
                None,
                Some(4.0),
                Some(5.0),
                None,
                Some(3.0),
            ]],
        );
        let s = layout(&c, &d, (400.0, 300.0), &metrics());
        let n = |f: fn(&Shape) -> bool| s.iter().filter(|s| f(s)).count();
        assert_eq!(
            n(|s| matches!(s, Shape::Line(p, w, _) if p.len() == 2 && *w > 2.0)),
            2
        );
        // 1 つだけの点は点で描く
        assert_eq!(n(|s| matches!(s, Shape::Dot(..))), 1);
    }

    #[test]
    fn everything_stays_inside_for_any_input() {
        let odd: [&[Option<f64>]; 7] = [
            &[],
            &[None, None],
            &[Some(0.0)],
            &[Some(-5.0), Some(3.0), None],
            &[Some(1e308), Some(-1e308), Some(1.7e308)],
            &[Some(1e-300), Some(5e-324)],
            &[Some(7.0); 300],
        ];
        for kind in ChartKind::ALL.into_iter().chain([ChartKind::Other]) {
            for stacking in [Stacking::None, Stacking::Stacked, Stacking::Percent] {
                for legend in [
                    Legend::None,
                    Legend::Right,
                    Legend::Bottom,
                    Legend::Top,
                    Legend::Left,
                ] {
                    for a in odd {
                        for size in [(0.0, 0.0), (30.0, 25.0), (480.0, 288.0)] {
                            let (mut c, d) = chart(kind, &[a, odd[3]]);
                            c.stacking = stacking;
                            c.legend = legend;
                            c.title = "題".into();
                            c.x_title = "x".into();
                            c.y_title = "y".into();
                            for s in layout(&c, &d, size, &metrics()) {
                                let p = match s {
                                    Shape::Rect(b, _) | Shape::Text { at: b, .. } => {
                                        vec![(b.0, b.1), (b.2, b.3)]
                                    }
                                    Shape::Line(p, ..) | Shape::Polygon(p, _) => p,
                                    Shape::Dot(x, y, ..) => vec![(x, y)],
                                };
                                for (x, y) in p {
                                    assert!(
                                        x.is_finite()
                                            && y.is_finite()
                                            && (-150.0..size.0 + 150.0).contains(&x)
                                            && (-40.0..size.1 + 40.0).contains(&y),
                                        "{kind:?} {stacking:?} {size:?} {x} {y}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn pie_slices_fill_the_circle() {
        let (c, d) = chart(ChartKind::Pie, &[&[Some(1.0), Some(1.0), Some(2.0)]]);
        let s = layout(&c, &d, (300.0, 300.0), &metrics());
        let slices = s.iter().filter(|s| matches!(s, Shape::Polygon(..))).count();
        assert_eq!(slices, 3);
    }
}

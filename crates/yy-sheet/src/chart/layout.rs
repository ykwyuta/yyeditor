//! グラフの配置（描く図形の並びを作る。描画の部品にはよらない）。
//!
//! 座標はグラフの左上を原点とする DIP。色・棒の幅・目盛りの決め方は Excel の既定に近づける。

use yy_numfmt::DateSystem;

use super::{
    AxisRange, Bars, Chart, ChartKind, LabelPos, Labels, Legend, Looks, Points, Stacking, TextLook,
    ex, nice_scale, plus, trend,
};

/// 系列の色（Office の既定のテーマ）。
pub const COLORS: [u32; 6] = [0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47];
pub(super) const TEXT: u32 = 0x404040;
pub(super) const AXIS: u32 = 0xBFBFBF;
pub(super) const TICK: u32 = 0xE3E3E3;

/// 題名の文字の大きさ（目盛りの文字に対する。14 ポイントと 9 ポイント）。
const TITLE: f32 = 14.0 / 9.0;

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
    /// 点線（点・太さ・色）
    Dotted(Vec<(f32, f32)>, f32, u32),
    /// 塗った多角形
    Polygon(Vec<(f32, f32)>, u32),
    /// 点（中心・半径・色）
    Dot(f32, f32, f32, u32),
    /// 1 行の文字（枠の上下の中央に置く。はみ出した分は切る）
    Text {
        at: Box4,
        text: String,
        anchor: Anchor,
        /// 目盛りなどの文字に対する大きさ
        size: f32,
        color: u32,
        bold: bool,
    },
}

/// 配置に使う文字の大きさ。
pub struct Metrics<'a> {
    /// 目盛り・凡例の文字の 1 行の高さ
    pub line: f32,
    /// 1 ポイントの長さ（横・縦。セルの寸法は Excel と少し違うので、図ごとに決まる）
    pub point: (f32, f32),
    pub width: &'a dyn Fn(&str) -> f32,
    pub dates: DateSystem,
    /// 色を決めていない系列の色（テーマのアクセント）
    pub colors: [u32; 6],
}

/// `i` 番目の色。一巡したら濃さを変えて、隣と見分けられるようにする。
pub(super) fn color(m: &Metrics<'_>, i: usize) -> u32 {
    let all = m.colors;
    let c = all[i % all.len()];
    let shade = [1.0, 0.6, 0.8, 0.45][i / all.len() % 4];
    [16, 8, 0].into_iter().fold(0, |out, s| {
        out | (((c >> s & 0xFF) as f32 * shade) as u32) << s
    })
}

/// 系列の色（指定がなければ順に）。
pub(super) fn series_color(m: &Metrics<'_>, c: &Chart, i: usize) -> u32 {
    c.series[i].color.unwrap_or_else(|| color(m, i))
}

/// 円の項目の色。
pub(super) fn slice_color(m: &Metrics<'_>, c: &Chart, i: usize) -> u32 {
    c.plus
        .bands
        .get(i)
        .copied()
        .flatten()
        .unwrap_or(color(m, i))
}

/// 1 本の軸の目盛り。
#[derive(Clone, Copy)]
pub(super) struct Scale {
    pub(super) lo: f64,
    pub(super) hi: f64,
    pub(super) step: f64,
}

impl Scale {
    /// 目盛りを決める（Excel と同じ決め方）。値の幅が狭くなければ 0 から始め、端に 5% の余裕を取り、
    /// `n` 個以下になる一番細かい間隔にする。`zero` ならいつも 0 を含める。
    pub(super) fn new(
        values: impl Iterator<Item = f64>,
        zero: bool,
        n: usize,
        fixed: AxisRange,
    ) -> Scale {
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for v in values.filter(|v| v.is_finite()) {
            lo = lo.min(v);
            hi = hi.max(v);
        }
        if lo > hi || (lo == 0.0 && hi == 0.0) {
            (lo, hi) = (0.0, 0.95);
        }
        let wide = |far: f64| zero || lo == hi || (hi - lo) / far.abs() > 1.0 / 6.0;
        let d = hi - lo;
        if lo >= 0.0 {
            let from = if wide(hi) { 0.0 } else { lo - d / 2.0 };
            (lo, hi) = (from, hi + 0.05 * (hi - from));
        } else if hi <= 0.0 {
            let to = if wide(lo) { 0.0 } else { hi + d / 2.0 };
            (lo, hi) = (lo - 0.05 * (to - lo), to);
        } else {
            (lo, hi) = (lo - 0.05 * d, hi + 0.05 * d);
        }
        let finite = |v: f64| v.clamp(-f64::MAX, f64::MAX);
        (lo, hi) = (finite(lo), finite(hi));
        let (min, max) = (fixed.min, fixed.max);
        if let Some(v) = min {
            lo = v;
        }
        if let Some(v) = max {
            hi = v;
        }
        if lo >= hi {
            // 決めた端の外にしか値がない
            let one = if lo == 0.0 { 1.0 } else { lo.abs() };
            if max.is_none() {
                hi = finite(lo + one);
            } else {
                lo = finite(hi - one);
            }
        }
        let (mut a, mut b, mut step) = nice_scale(lo, hi, n);
        if let Some(s) = fixed.major.filter(|s| (hi / s - lo / s) <= 1000.0) {
            (a, b, step) = ((lo / s).floor() * s, (hi / s - 1e-9).ceil() * s, s);
        }
        Scale {
            lo: min.map_or(a, |_| lo),
            hi: max.map_or(b, |_| hi),
            step,
        }
    }

    /// 0〜1 の位置（範囲の外は端）。
    pub(super) fn at(self, v: f64) -> f32 {
        // 大きな値でもあふれないよう、半分にしてから引く
        let span = self.hi / 2.0 - self.lo / 2.0;
        if span <= 0.0 || !span.is_finite() {
            return 0.0;
        }
        ((v / 2.0 - self.lo / 2.0) / span).clamp(0.0, 1.0) as f32
    }

    pub(super) fn ticks(self) -> Vec<f64> {
        let mut v = Vec::new();
        for i in 0..=1000 {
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

pub(super) fn number(v: f64, format: Option<&str>, m: &Metrics<'_>) -> String {
    match format {
        Some(f) if !f.eq_ignore_ascii_case("General") => yy_numfmt::format_number(f, v, m.dates),
        _ => yy_numfmt::general_fit(v, 10).unwrap_or_else(|| yy_numfmt::general(v)),
    }
}

/// 目盛りなどの文字に対する大きさ（既定は 9 ポイント）。
pub(super) fn scale_of(look: TextLook) -> f32 {
    look.size.map_or(1.0, |s| (s / 9.0).clamp(0.1, 40.0))
}

pub(super) struct Out<'a> {
    pub(super) shapes: Vec<Shape>,
    pub(super) m: &'a Metrics<'a>,
    /// 文字の書式（全体の書式で補ったもの）
    pub(super) looks: Looks,
}

impl Out<'_> {
    pub(super) fn text(&mut self, at: Box4, text: &str, anchor: Anchor, look: TextLook) {
        if !text.is_empty() && at.2 > at.0 && at.3 > at.1 {
            self.shapes.push(Shape::Text {
                at,
                text: text.chars().take(200).collect(),
                anchor,
                size: scale_of(look),
                color: look.color.unwrap_or(TEXT),
                bold: look.bold.unwrap_or(false),
            });
        }
    }

    /// 1 行の高さ。
    pub(super) fn height(&self, look: TextLook) -> f32 {
        self.m.line * scale_of(look)
    }

    pub(super) fn width(&self, text: &str, look: TextLook) -> f32 {
        (self.m.width)(text) * scale_of(look)
    }

    pub(super) fn line(&mut self, a: (f32, f32), b: (f32, f32), color: u32) {
        self.shapes.push(Shape::Line(vec![a, b], 1.0, color));
    }
}

/// グラフを `w` × `h` の大きさに配置する（`data` は系列ごとの値）。
pub fn layout(c: &Chart, data: &[Points], (w, h): (f32, f32), m: &Metrics<'_>) -> Vec<Shape> {
    let base = c.looks.all;
    let l = &c.looks;
    let mut o = Out {
        shapes: Vec::new(),
        m,
        looks: Looks {
            all: base,
            title: l.title.or(TextLook {
                // 題名は、全体の大きさの 1.2 倍（全体の指定がなければ 14 ポイント）
                size: Some(base.size.map_or(9.0 * TITLE, |s| s * 1.2)),
                ..base
            }),
            legend: l.legend.or(base),
            ticks: l.ticks.map(|t| t.or(base)),
            axis_titles: l.axis_titles.map(|t| t.or(base)),
        },
    };
    if !(w > 20.0 && h > 20.0) {
        return o.shapes;
    }
    let line = m.line;
    let (px, py) = m.point;
    let pad = 6.0 * px;
    // 軸のあるグラフは右を広めに空ける（Excel の既定の配置）
    let right = if c.kind.is_round() || c.kind == ChartKind::Other || c.legend == Legend::Right {
        pad
    } else {
        15.0 * px
    };
    let mut area = (pad, 6.0 * py, w - right, h - 6.0 * py);
    let title = if !c.title.is_empty() {
        c.title.to_string()
    } else if c.auto_title && data.len() == 1 {
        data[0].name.clone()
    } else {
        String::new()
    };
    if !title.is_empty() && h > line * 4.0 {
        let look = o.looks.title;
        let bottom = (28.0 * py).max(o.height(look));
        o.text(
            (pad, 2.0 * py, w - pad, bottom),
            &title,
            Anchor::Middle,
            look,
        );
        area.1 = (33.0 * py - line / 2.0).max(bottom);
    }
    if c.kind == ChartKind::Other {
        o.text(
            area,
            "この種類のグラフは表示できません",
            Anchor::Middle,
            base,
        );
        return o.shapes;
    }
    let words = data.iter().any(|d| !d.words.is_empty());
    if !words && data.iter().all(|d| d.vals.iter().all(Option::is_none))
        || data.len() != c.series.len()
    {
        o.text(area, "値がありません", Anchor::Middle, base);
        return o.shapes;
    }
    if c.kind.is_ex() {
        ex::draw(c, data, area, &mut o);
        return o.shapes;
    }
    if c.kind == ChartKind::Surface {
        plus::surface(c, data, area, &mut o);
        return o.shapes;
    }
    // 凡例（円は項目ごと、ほかは系列ごと）
    let mut entries: Vec<Entry> = if c.kind.is_round() {
        let d = &data[0];
        (0..d.vals.len())
            .take(200)
            .map(|i| {
                let name = d
                    .cats
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| (i + 1).to_string());
                (name, slice_color(o.m, c, i), Key::Box)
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
                let key = match c.series[i].kind.unwrap_or(c.kind) {
                    ChartKind::Line | ChartKind::Radar => Key::Line,
                    ChartKind::Scatter | ChartKind::Bubble => Key::Dot,
                    ChartKind::Stock => Key::Blank,
                    _ => Key::Box,
                };
                (name, series_color(o.m, c, i), key)
            })
            .collect()
    };
    if !c.kind.is_round() {
        for i in 0..data.len() {
            for t in &c.series[i].trends {
                let name = if t.name.is_empty() {
                    format!("{} ({})", t.kind.label(), entries[i].0)
                } else {
                    t.name.clone()
                };
                let color = t.color.unwrap_or_else(|| series_color(o.m, c, i));
                entries.push((name, color, Key::Dots));
            }
        }
    }
    legend(c.legend, &entries, &mut area, &mut o);
    if area.2 - area.0 < 20.0 || area.3 - area.1 < 20.0 {
        return o.shapes;
    }
    match c.kind {
        ChartKind::OfPie => plus::of_pie(c, &data[0], area, &mut o),
        ChartKind::Pie | ChartKind::Doughnut => round(c, data, area, &mut o),
        ChartKind::Scatter | ChartKind::Bubble => scatter(c, data, area, &mut o),
        ChartKind::Radar => ex::radar(c, data, area, &mut o),
        _ => bars_and_lines(c, data, area, &mut o),
    }
    o.shapes
}

/// 凡例の見本の形。
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Key {
    Box,
    Line,
    Dot,
    Dots,
    /// 枠だけの四角
    Frame,
    /// 見本なし
    Blank,
}

/// 凡例の 1 つ（名前・色・見本）。
pub(super) type Entry = (String, u32, Key);

/// 凡例を置き、その分だけ `area` を狭める。
pub(super) fn legend(at: Legend, entries: &[Entry], area: &mut Box4, o: &mut Out<'_>) {
    let look = o.looks.legend;
    let line = o.height(look);
    let long = entries.iter().any(|e| matches!(e.2, Key::Line | Key::Dots));
    let box_side = line * 0.5;
    let swatch = if long { line * 1.5 } else { box_side };
    let (aw, ah) = (area.2 - area.0, area.3 - area.1);
    let item = |o: &mut Out<'_>, x: f32, y: f32, right: f32, (name, color, key): &Entry| {
        let mid = y + line / 2.0;
        let c = x + swatch / 2.0;
        let mark = match key {
            Key::Box => {
                let r = box_side / 2.0;
                Shape::Rect((c - r, mid - r, c + r, mid + r), *color)
            }
            Key::Line => Shape::Line(vec![(x, mid), (x + swatch, mid)], 2.25, *color),
            Key::Dots => Shape::Dotted(vec![(x, mid), (x + swatch, mid)], 1.5, *color),
            Key::Dot => Shape::Dot(c, mid, box_side / 2.0, *color),
            Key::Frame => {
                let r = box_side / 2.0;
                let (a, b, l, t) = (c - r, c + r, mid - r, mid + r);
                Shape::Line(vec![(a, l), (b, l), (b, t), (a, t), (a, l)], 1.0, *color)
            }
            Key::Blank => Shape::Rect((c, mid, c, mid), *color),
        };
        if *key != Key::Blank {
            o.shapes.push(mark);
        }
        o.text(
            (x + swatch + 4.0, y, right, y + line),
            name,
            Anchor::Start,
            look,
        );
    };
    let widths: Vec<f32> = entries
        .iter()
        .map(|e| o.width(&e.0, look) + swatch + 10.0)
        .collect();
    match at {
        Legend::None => {}
        Legend::Right | Legend::Left => {
            let lw = widths.iter().copied().fold(0.0, f32::max).min(aw * 0.4);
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
            // 入るだけ並べて折り返す（3 行まで。高さの足りないときは減らす）
            let most = ((ah / line) as usize).clamp(1, 3);
            let mut rows: Vec<Vec<(f32, &Entry)>> = vec![Vec::new()];
            let mut used = vec![0.0f32];
            for (e, w) in entries.iter().zip(&widths) {
                let ew = w.min(aw);
                if used[rows.len() - 1] + ew > aw && !rows[rows.len() - 1].is_empty() {
                    if rows.len() == most {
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
    let mut labels = Vec::new();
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
            let color = slice_color(o.m, c, i);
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
            if let Some(l) = &c.series[k].labels {
                let a = ((from + part / 2.0) * std::f64::consts::TAU - std::f64::consts::FRAC_PI_2)
                    as f32;
                let text = label_text(l, (d, c.series[0].label_code.as_deref()), i, Some(part), o);
                let (tw, th) = label_size(&text, l, o);
                let out = c.kind == ChartKind::Pie
                    && match l.pos {
                        LabelPos::OutsideEnd => true,
                        LabelPos::Auto => (part as f32) * std::f32::consts::TAU * r1 * 0.7 < th,
                        _ => false,
                    };
                let r = match l.pos {
                    _ if out => r1 + th.max(tw * a.cos().abs()) / 2.0 + 2.0,
                    LabelPos::InsideEnd | LabelPos::Auto if c.kind == ChartKind::Pie => {
                        r1 - th.max(tw * a.cos().abs()) / 2.0 - 4.0
                    }
                    _ => (r0 + r1) / 2.0,
                };
                labels.push((text, (cx + r * a.cos(), cy + r * a.sin()), *l));
            }
            from = to;
        }
    }
    for (text, at, l) in labels {
        label_at(&text, at, &l, o);
    }
}

/// データ ラベルの文字。
pub(super) fn label_text(
    l: &Labels,
    (d, code): (&Points, Option<&str>),
    j: usize,
    part: Option<f64>,
    o: &Out<'_>,
) -> String {
    let mut t: Vec<String> = Vec::new();
    if l.series {
        t.push(d.name.clone());
    }
    if l.category {
        let name = d.cats.get(j).cloned();
        t.push(name.unwrap_or_else(|| (j + 1).to_string()));
    }
    if l.value
        && let Some(v) = d.vals.get(j).copied().flatten()
    {
        t.push(number(v, code.or(d.format.as_deref()), o.m));
    }
    if l.percent
        && let Some(p) = part
    {
        t.push(number(p, code.filter(|_| !l.value).or(Some("0%")), o.m));
    }
    t.retain(|t| !t.is_empty());
    t.join("; ")
}

pub(super) fn label_look(l: &Labels, o: &Out<'_>) -> TextLook {
    l.look.or(o.looks.all)
}

fn label_size(text: &str, l: &Labels, o: &Out<'_>) -> (f32, f32) {
    let look = label_look(l, o);
    (o.width(text, look) + 4.0, o.height(look))
}

/// 中央の位置に、データ ラベルを置く。
pub(super) fn label_at(text: &str, (x, y): (f32, f32), l: &Labels, o: &mut Out<'_>) {
    let (w, h) = label_size(text, l, o);
    let look = label_look(l, o);
    let at = (x - w / 2.0, y - h / 2.0, x + w / 2.0, y + h / 2.0);
    o.text(at, text, Anchor::Middle, look);
}

/// 棒のデータ ラベル（`flip` は値が負、`across` は横棒）。
pub(super) fn bar_label(
    text: &str,
    b: Box4,
    (flip, across, inside): (bool, bool, bool),
    l: &Labels,
    o: &mut Out<'_>,
) {
    let (w, h) = label_size(text, l, o);
    let pos = match l.pos {
        LabelPos::Auto if inside => LabelPos::Center,
        LabelPos::Auto => LabelPos::OutsideEnd,
        p => p,
    };
    let (cx, cy) = ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
    // 値の伸びる向きの、端と根元
    let (end, root, half, dir) = if across {
        let (e, r) = if flip { (b.0, b.2) } else { (b.2, b.0) };
        (e, r, w / 2.0, if flip { -1.0 } else { 1.0 })
    } else {
        let (e, r) = if flip { (b.3, b.1) } else { (b.1, b.3) };
        (e, r, h / 2.0, if flip { 1.0 } else { -1.0 })
    };
    let v = match pos {
        LabelPos::InsideEnd => end - dir * half,
        LabelPos::InsideBase => root + dir * half,
        LabelPos::OutsideEnd => end + dir * (half + 1.0),
        _ => (end + root) / 2.0,
    };
    let at = if across { (v, cy) } else { (cx, v) };
    label_at(text, at, l, o);
}

/// 点のデータ ラベル。
fn dot_label(text: &str, (x, y): (f32, f32), l: &Labels, o: &mut Out<'_>) {
    let (w, h) = label_size(text, l, o);
    let at = match l.pos {
        LabelPos::Above => (x, y - h / 2.0 - 4.0),
        LabelPos::Below => (x, y + h / 2.0 + 4.0),
        LabelPos::Left => (x - w / 2.0 - 4.0, y),
        LabelPos::Center => (x, y),
        _ => (x + w / 2.0 + 4.0, y),
    };
    label_at(text, at, l, o);
}

/// 近似曲線。`points` は値の x・y、`at` は画面の位置。
fn trends(
    c: &Chart,
    i: usize,
    points: &[(f64, f64)],
    plot: Box4,
    at: &dyn Fn(f64, f64) -> (f32, f32),
    o: &mut Out<'_>,
) {
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    for t in &c.series[i].trends {
        let (list, fit) = trend::curve(t, &sorted);
        let line: Vec<(f32, f32)> = list
            .iter()
            .map(|p| at(p.0, p.1))
            .map(|p| (p.0, p.1.clamp(plot.1, plot.3)))
            .collect();
        let color = t.color.unwrap_or_else(|| series_color(o.m, c, i));
        if line.len() > 1 {
            o.shapes.push(Shape::Dotted(line.clone(), 1.5, color));
        }
        if let (Some(f), Some(end)) = (fit, line.last()) {
            let mut text = Vec::new();
            if t.equation {
                text.push(f.equation());
            }
            if t.r2 {
                text.push(format!("R² = {}", trend::short(f.r2)));
            }
            let look = o.looks.all;
            let h = o.height(look);
            for (k, t) in text.iter().enumerate() {
                let w = o.width(t, look) + 4.0;
                let y = (end.1 - h * (text.len() - k) as f32).max(plot.1 + h * k as f32);
                let right = end.0.min(plot.2);
                o.text((right - w, y, right, y + h), t, Anchor::End, look);
            }
        }
    }
}

/// 軸の題名を置き、その分だけ `area` を狭める（横の軸・縦の軸。縦の軸の題名は軸の上に横書き）。
pub(super) fn axis_titles(
    (bottom, bottom_look): (&str, TextLook),
    (left, left_look): (&str, TextLook),
    area: &mut Box4,
    o: &mut Out<'_>,
) {
    let line = o.height(left_look);
    if !left.is_empty() {
        o.text(
            (area.0, area.1, area.2, area.1 + line),
            left,
            Anchor::Start,
            left_look,
        );
        area.1 += line;
    }
    let line = o.height(bottom_look);
    if !bottom.is_empty() {
        o.text(
            (area.0, area.3 - line, area.2, area.3),
            bottom,
            Anchor::Middle,
            bottom_look,
        );
        area.3 -= line;
    }
}

/// 縦の値の軸（目盛りの線と数字）。数字は `x` の左（`right` なら右）に置く。
pub(super) fn value_axis(
    s: Scale,
    labels: &[(f64, String)],
    plot: Box4,
    x: Option<f32>,
    right: bool,
    o: &mut Out<'_>,
) {
    let look = o.looks.ticks[1];
    let line = o.height(look);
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
            o.text(at, text, anchor, look);
        }
    }
}

pub(super) fn axis_labels(
    s: Scale,
    format: Option<&str>,
    look: TextLook,
    o: &Out<'_>,
) -> (Vec<(f64, String)>, f32) {
    let m = o.m;
    let v: Vec<(f64, String)> = s
        .ticks()
        .into_iter()
        .map(|t| (t, number(t, format, m)))
        .collect();
    let w = v.iter().map(|l| o.width(&l.1, look)).fold(0.0, f32::max) + 4.0;
    (v, w)
}

/// 縦の軸の高さ（ポイント）に合う目盛りの数（Excel で測った値）。
pub(super) fn ticks_up(len: f32) -> usize {
    ((len + 0.3) / 12.0).clamp(1.0, 10.0) as usize
}

/// 横の軸の幅（ポイント）に合う目盛りの数。数字の幅 `each`（ポイント）が広ければ減らす。
pub(super) fn ticks_across(len: f32, each: f32) -> usize {
    (len / each.max(33.0) + 0.3).clamp(1.0, 10.0) as usize
}

/// 項目名を置く帯の高さ。
pub(super) fn strip(o: &Out<'_>) -> f32 {
    o.height(o.looks.ticks[0]).max(21.0 * o.m.point.1)
}

/// 1 つの項目の幅 `slot` に `n` 本の棒を並べる（棒の幅・最初の棒の位置・次の棒までの間隔）。
pub(super) fn bar_places(slot: f32, n: usize, b: Bars) -> (f32, f32, f32) {
    let n = n.max(1) as f32;
    let step = 1.0 - f32::from(b.overlap.clamp(-100, 100)) / 100.0;
    let gap = f32::from(b.gap.min(500)) / 100.0;
    let w = slot / (1.0 + (n - 1.0) * step + gap);
    (w, w * gap / 2.0, w * step)
}

/// 積み上げの途中（第 2 軸か・種類、正の側・負の側の今の高さ、項目ごとの絶対値の和）。
type Totals = ((bool, ChartKind), Vec<f64>, Vec<f64>, Vec<f64>);

/// 縦棒・横棒・折れ線・面（組み合わせも）。
fn bars_and_lines(c: &Chart, data: &[Points], mut area: Box4, o: &mut Out<'_>) {
    let m = o.m;
    let [x_look, y_look] = o.looks.ticks;
    let line = o.height(x_look);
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
    let axis_look = o.looks.axis_titles;
    let (bottom_title, left_title) = if horizontal {
        ((&*c.y_title, axis_look[1]), (&*c.x_title, axis_look[0]))
    } else {
        ((&*c.x_title, axis_look[0]), (&*c.y_title, axis_look[1]))
    };
    axis_titles(bottom_title, left_title, &mut area, o);
    // 図形を足しながらでも測れるよう、測るだけの側を分ける
    let gauge = Out {
        shapes: Vec::new(),
        m,
        looks: o.looks,
    };
    let axis = |second: bool, ticks: usize| {
        let on = |i: &usize| !has2 || secondary(*i) == second;
        let zero = c.stacking == Stacking::Percent
            || (0..data.len())
                .filter(on)
                .any(|i| kind(i) == ChartKind::Area);
        let values = (0..data.len())
            .filter(on)
            .flat_map(|i| spans[i].iter().flatten())
            .map(|s| s.1);
        let mut s = Scale::new(values, zero, ticks, c.ranges[usize::from(second)]);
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
        let format = c.codes[usize::from(second)].as_deref().or(format);
        let (labels, w) = axis_labels(s, format, y_look, &gauge);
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
        .map(|j| o.width(&cat(j), x_look))
        .fold(0.0, f32::max);
    if horizontal {
        let lw = cat_w.min((area.2 - area.0) * 0.4) + 6.0;
        let (_, _, tick_w) = axis(false, 10);
        let under = strip(o).max(o.height(y_look));
        let plot = (area.0 + lw, area.1, area.2, area.3 - under);
        if plot.2 - plot.0 < 5.0 || plot.3 - plot.1 < 5.0 {
            return;
        }
        let (s, labels, _) = axis(
            false,
            ticks_across((plot.2 - plot.0) / m.point.0, (tick_w + 6.0) / m.point.0),
        );
        let x_at = |v: f64| plot.0 + s.at(v) * (plot.2 - plot.0);
        for (v, text) in &labels {
            let x = x_at(*v);
            o.line((x, plot.1), (x, plot.3), TICK);
            o.text(
                (x - tick_w, plot.3 + 1.0, x + tick_w, plot.3 + under),
                text,
                Anchor::Middle,
                y_look,
            );
        }
        let slot = (plot.3 - plot.1) / n as f32;
        let bars = if c.stacking == Stacking::None {
            data.len()
        } else {
            1
        };
        let (bw, first, next) = bar_places(slot, bars, c.bars);
        let mut labels = Vec::new();
        let zero = x_at(0.0);
        for (i, sp) in spans.iter().enumerate() {
            let k = if c.stacking == Stacking::None { i } else { 0 };
            for (j, s) in sp.iter().enumerate() {
                let Some((a, b)) = *s else { continue };
                // 最初の項目・系列が下（Excel と同じ）
                let y = plot.3 - slot * j as f32 - first - next * k as f32;
                let (xa, xb) = (x_at(a), x_at(b));
                let r = (xa.min(xb), y - bw.max(1.0), xa.max(xb), y);
                o.shapes.push(Shape::Rect(r, series_color(o.m, c, i)));
                if let Some(l) = &c.series[i].labels {
                    let text =
                        label_text(l, (&data[i], c.series[i].label_code.as_deref()), j, None, o);
                    labels.push((text, r, b < a, *l));
                }
            }
        }
        let inside = c.stacking != Stacking::None;
        for (text, r, flip, l) in labels {
            bar_label(&text, r, (flip, true, inside), &l, o);
        }
        o.line((zero, plot.1), (zero, plot.3), AXIS);
        let every = (line / slot).ceil().max(1.0) as usize;
        for j in (0..n).step_by(every) {
            let y = plot.3 - slot * (j as f32 + 0.5);
            o.text(
                (area.0, y - line / 2.0, plot.0 - 4.0, y + line / 2.0),
                &cat(j),
                Anchor::End,
                x_look,
            );
        }
        return;
    }
    let under = strip(o);
    let line = o.height(y_look);
    let ticks = ticks_up((area.3 - area.1 - line / 2.0 - under) / m.point.1);
    let (s1, labels1, w1) = axis(false, ticks);
    let second = has2.then(|| axis(true, ticks));
    let w2 = second.as_ref().map_or(0.0, |s| s.2 + 4.0);
    let plot = (
        area.0 + w1 + 4.0,
        area.1 + line / 2.0,
        area.2 - w2,
        area.3 - under,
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
        o.shapes.push(Shape::Polygon(p, series_color(o.m, c, i)));
    }
    let columns: Vec<usize> = (0..data.len())
        .filter(|i| kind(*i) == ChartKind::Column)
        .collect();
    let mut labels = Vec::new();
    // 第 1 軸と第 2 軸の棒は、別に並べて重ねる
    for second in [false, true] {
        let columns: Vec<usize> = columns
            .iter()
            .copied()
            .filter(|i| (has2 && secondary(*i)) == second)
            .collect();
        let bars = if c.stacking == Stacking::None {
            columns.len()
        } else {
            1
        };
        let (bw, first, next) = bar_places(slot, bars, c.bars);
        for (k, &i) in columns.iter().enumerate() {
            let k = if c.stacking == Stacking::None { k } else { 0 };
            let s = scale(i);
            for (j, v) in spans[i].iter().enumerate() {
                let Some((a, b)) = *v else { continue };
                let x = plot.0 + slot * j as f32 + first + next * k as f32;
                let (ya, yb) = (y_at(s, a), y_at(s, b));
                let r = (x, ya.min(yb), x + bw.max(1.0), ya.max(yb));
                o.shapes.push(Shape::Rect(r, series_color(o.m, c, i)));
                if let Some(l) = &c.series[i].labels {
                    let text =
                        label_text(l, (&data[i], c.series[i].label_code.as_deref()), j, None, o);
                    labels.push((text, r, b < a, *l));
                }
            }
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
        if kind(i) == ChartKind::Stock {
            let dots = points.iter().flatten().filter(|_| c.series[i].markers);
            let dots = dots.map(|p| Shape::Dot(p.0, p.1, 3.0, series_color(o.m, c, i)));
            o.shapes.extend(dots);
            continue;
        }
        polyline(&points, c.series[i].markers, series_color(o.m, c, i), o);
    }
    if let Some(first) = (0..data.len()).find(|i| kind(*i) == ChartKind::Stock) {
        let s = scale(first);
        let values: Vec<Vec<Option<(f64, f32)>>> = (first..data.len())
            .filter(|i| kind(*i) == ChartKind::Stock)
            .map(|i| spans[i].iter().map(|v| v.map(|v| (v.1, y_at(s, v.1)))))
            .map(Iterator::collect)
            .collect();
        plus::stock(&c.plus, &values, &x_at, slot, o);
    }
    if c.stacking == Stacking::None {
        for (i, d) in data.iter().enumerate() {
            let s = scale(i);
            let p: Vec<(f64, f64)> = (0..n)
                .filter_map(|j| Some(((j + 1) as f64, d.vals.get(j).copied().flatten()?)))
                .collect();
            let at = |x: f64, y: f64| {
                let step = if edge {
                    (plot.2 - plot.0) / (n - 1) as f32
                } else {
                    slot
                };
                (x_at(0) + step * (x as f32 - 1.0), y_at(s, y))
            };
            trends(c, i, &p, plot, &at, o);
        }
    }
    let inside = c.stacking != Stacking::None;
    for (text, r, flip, l) in labels {
        bar_label(&text, r, (flip, false, inside), &l, o);
    }
    for (i, sp) in spans.iter().enumerate() {
        let (Some(l), false) = (&c.series[i].labels, kind(i) == ChartKind::Column) else {
            continue;
        };
        let s = scale(i);
        for (j, v) in sp.iter().enumerate() {
            let Some(v) = v else { continue };
            let text = label_text(l, (&data[i], c.series[i].label_code.as_deref()), j, None, o);
            if kind(i) == ChartKind::Area {
                label_at(&text, (x_at(j), y_at(s, (v.0 + v.1) / 2.0)), l, o);
            } else {
                dot_label(&text, (x_at(j), y_at(s, v.1)), l, o);
            }
        }
    }
    let every = ((cat_w.min(120.0) + 6.0) / slot).ceil().max(1.0) as usize;
    let half = (slot * every as f32 / 2.0).max(4.0);
    for j in (0..n).step_by(every) {
        let x = x_at(j);
        o.text(
            (x - half, plot.3 + 1.0, x + half, plot.3 + under),
            &cat(j),
            Anchor::Middle,
            x_look,
        );
    }
}

/// 線（値のない所で切る）と点。
pub(super) fn polyline(points: &[Option<(f32, f32)>], markers: bool, color: u32, o: &mut Out<'_>) {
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
    let [x_look, y_look] = o.looks.ticks;
    let line = o.height(y_look);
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
    let [xt, yt] = o.looks.axis_titles;
    axis_titles((&c.x_title, xt), (&c.y_title, yt), &mut area, o);
    let all_y = data.iter().flat_map(|d| d.vals.iter().flatten().copied());
    let under = strip(o);
    let ticks = ticks_up((area.3 - area.1 - line / 2.0 - under) / m.point.1);
    let sy = Scale::new(all_y, false, ticks, c.ranges[0]);
    let y_format = data.first().and_then(|d| d.format.as_deref());
    let y_format = c.codes[0].as_deref().or(y_format);
    let (y_labels, yw) = axis_labels(sy, y_format, y_look, o);
    let x_format = data.first().and_then(|d| d.x_format.as_deref());
    let x_format = c.codes[2].as_deref().or(x_format);
    let sx = |ticks| Scale::new(xs.iter().flatten().copied(), false, ticks, c.ranges[2]);
    let xw = axis_labels(sx(5), x_format, x_look, o).1;
    let plot = (
        area.0 + yw + 4.0,
        area.1 + line / 2.0,
        area.2,
        area.3 - under,
    );
    if plot.2 - plot.0 < 5.0 || plot.3 - plot.1 < 5.0 {
        return;
    }
    let sx = sx(ticks_across(
        (plot.2 - plot.0) / m.point.0,
        (xw + 6.0) / m.point.0,
    ));
    let x_at = |v: f64| plot.0 + sx.at(v) * (plot.2 - plot.0);
    let y_at = |v: f64| plot.3 - sy.at(v) * (plot.3 - plot.1);
    value_axis(sy, &y_labels, plot, Some(area.0), false, o);
    for (v, text) in axis_labels(sx, x_format, x_look, o).0 {
        let x = x_at(v);
        o.line((x, plot.1), (x, plot.3), TICK);
        o.text(
            (x - xw, plot.3 + 1.0, x + xw, plot.3 + under),
            &text,
            Anchor::Middle,
            x_look,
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
        let color = series_color(o.m, c, i);
        let s = &c.series[i];
        if c.kind == ChartKind::Bubble {
            // 大きさは面積。いちばん大きい泡は、短い辺の 1/4
            let big = data
                .iter()
                .flat_map(|d| d.sizes.iter().flatten())
                .fold(0.0f64, |a, b| a.max(*b));
            let full = (plot.2 - plot.0).min(plot.3 - plot.1) / 8.0;
            for (j, p) in points.iter().enumerate() {
                let size = match d.sizes.get(j) {
                    Some(s) => s.unwrap_or(0.0),
                    None => big.max(1.0),
                };
                let part = if big > 0.0 { size / big } else { 1.0 };
                if let (Some(p), true) = (p, part > 0.0) {
                    let r = full * (part as f32).sqrt();
                    o.shapes.push(Shape::Dot(p.0, p.1, r, color));
                    let ring = (0..=32).map(|k| {
                        let a = k as f32 / 32.0 * std::f32::consts::TAU;
                        (p.0 + r * a.cos(), p.1 + r * a.sin())
                    });
                    o.shapes.push(Shape::Line(ring.collect(), 1.0, 0xFFFFFF));
                }
            }
        } else if s.lines {
            polyline(&points, s.markers, color, o);
        } else {
            o.shapes.extend(
                points
                    .iter()
                    .flatten()
                    .map(|p| Shape::Dot(p.0, p.1, 3.0, color)),
            );
        }
        let real: Vec<(f64, f64)> = d
            .vals
            .iter()
            .zip(&xs[i])
            .filter_map(|(v, x)| Some((*x, (*v)?)))
            .collect();
        trends(c, i, &real, plot, &|x, y| (x_at(x), y_at(y)), o);
        if let Some(l) = &s.labels {
            for (j, p) in points.iter().enumerate() {
                if let Some(p) = p {
                    let mut l = *l;
                    if c.kind == ChartKind::Bubble && l.pos == LabelPos::Auto {
                        l.pos = LabelPos::Center;
                    }
                    let text = label_text(&l, (d, s.label_code.as_deref()), j, None, o);
                    dot_label(&text, *p, &l, o);
                }
            }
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
            point: (96.0 / 72.0, 96.0 / 72.0),
            width: &|s| s.chars().count() as f32 * 7.0,
            dates: DateSystem::D1900,
            colors: COLORS,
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
        let (mut c, d) = chart(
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
        // 凡例のしるしの線は数えない
        c.legend = Legend::None;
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
                                    Shape::Dotted(p, ..) => p,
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

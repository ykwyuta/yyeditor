//! 株価・等高線・補助円のグラフの配置。

use super::layout::{
    AXIS, Anchor, Box4, Entry, Key, Out, Scale, Shape, TICK, axis_labels, color, label_at,
    label_text, legend, number, slice_color, strip, ticks_up,
};
use super::{Chart, Labels, Plus, Points, Split};

/// 等高線で描く格子の、項目・系列の数の上限（多ければ間引く）。
const MAX_GRID: (usize, usize) = (160, 80);

// ---- 株価 ------------------------------------------------------------------------------

/// 高値と安値を結ぶ線と、始値・終値の箱（`values` は系列ごとの値と画面の位置）。
pub(super) fn stock(
    p: &Plus,
    values: &[Vec<Option<(f64, f32)>>],
    x_at: &dyn Fn(usize) -> f32,
    slot: f32,
    o: &mut Out<'_>,
) {
    let n = values.iter().map(Vec::len).max().unwrap_or(0);
    let dark = 0x404040;
    let w = slot / (1.0 + f32::from(p.gap.min(500)) / 100.0);
    for j in 0..n {
        let now = || values.iter().filter_map(|v| v.get(j).copied().flatten());
        let x = x_at(j);
        if p.hilo {
            let (a, b) = now().fold((f32::MAX, f32::MIN), |s, v| (s.0.min(v.1), s.1.max(v.1)));
            if a < b {
                o.shapes.push(Shape::Line(vec![(x, a), (x, b)], 1.0, dark));
            }
        }
        let first = values.first().and_then(|v| v.get(j).copied().flatten());
        let last = values.last().and_then(|v| v.get(j).copied().flatten());
        if let (true, Some(a), Some(b)) = (p.updown && values.len() > 1, first, last) {
            let up = b.0 >= a.0;
            let fill = if up {
                p.up.unwrap_or(0xFF_FFFF)
            } else {
                p.down.unwrap_or(dark)
            };
            let (t, u) = (a.1.min(b.1), a.1.max(b.1).max(a.1.min(b.1) + 1.0));
            let r = (x - w / 2.0, t, x + w / 2.0, u);
            o.shapes.push(Shape::Rect(r, fill));
            let edge = vec![(r.0, t), (r.2, t), (r.2, u), (r.0, u), (r.0, t)];
            o.shapes.push(Shape::Line(edge, 1.0, 0x595959));
        }
    }
}

// ---- 補助円・補助縦棒 ------------------------------------------------------------------

/// 補助のグラフに置く点。
fn second(c: &Chart, vals: &[f64]) -> Vec<bool> {
    let n = vals.len();
    let sum: f64 = vals.iter().sum();
    match &c.plus.split {
        Split::Auto => (0..n).map(|j| j >= n - n.div_ceil(3)).collect(),
        Split::Last(k) => (0..n).map(|j| j + k >= n).collect(),
        Split::Below(v) => vals.iter().map(|x| x < v).collect(),
        Split::Percent(v) => vals.iter().map(|x| x / sum * 100.0 < *v).collect(),
        Split::Picked(l) => (0..n).map(|j| l.contains(&(j as u32))).collect(),
    }
}

pub(super) fn of_pie(c: &Chart, d: &Points, area: Box4, o: &mut Out<'_>) {
    let raw = || d.vals.iter().map(|v| v.unwrap_or(0.0).abs());
    let max = raw().fold(0.0, f64::max);
    if max <= 0.0 {
        return;
    }
    let vals: Vec<f64> = raw().map(|v| v / max).collect();
    let sum: f64 = vals.iter().sum();
    let side = second(c, &vals_scaled(&vals, max, &c.plus.split));
    let rest: f64 = vals.iter().zip(&side).filter(|v| *v.1).map(|v| v.0).sum();
    let (size, gap) = (
        f32::from(c.plus.size.clamp(5, 200)) / 100.0,
        f32::from(c.plus.gap.min(500)) / 100.0,
    );
    let bar = c.plus.bar;
    // 円の半径を 1 としたときの幅と高さ
    let gap = if bar { gap / 2.0 } else { gap };
    let wide = 2.0 + gap + if bar { size } else { size * 2.0 };
    let tall = 2.0 * size.max(1.0);
    let r = ((area.2 - area.0) / wide).min((area.3 - area.1) / tall);
    let cy = (area.1 + area.3) / 2.0;
    let cx = (area.0 + area.2 - wide * r) / 2.0 + r;
    // 「その他」が右の真ん中に来るように回す
    let half = rest / sum / 2.0;
    let mut labels: Vec<(String, (f32, f32), Labels)> = Vec::new();
    let label = c.series[0].labels;
    let wedge = |o: &mut Out<'_>, (cx, cy, r): (f32, f32, f32), a: f64, b: f64, fill: u32| {
        let steps = (((b - a).abs() * 120.0).ceil() as usize).max(2);
        let turn = |t: f64| ((t) * std::f64::consts::TAU) as f32;
        let mut p: Vec<(f32, f32)> = (0..=steps)
            .map(|s| turn(a + (b - a) * s as f64 / steps as f64))
            .map(|t| (cx + r * t.cos(), cy + r * t.sin()))
            .collect();
        p.push((cx, cy));
        let mut edge = p.clone();
        edge.push(p[0]);
        o.shapes.push(Shape::Polygon(p, fill));
        if b - a < 1.0 {
            o.shapes.push(Shape::Line(edge, 1.5, 0xFF_FFFF));
        }
        let t = turn((a + b) / 2.0);
        (cx + r * 0.72 * t.cos(), cy + r * 0.72 * t.sin())
    };
    let (x2, r2) = (cx + r + gap * r, r * size);
    if rest > 0.0 {
        // 区切りの線
        let (sin, cos) = ((half * std::f64::consts::TAU) as f32).sin_cos();
        // 半分を超えるときは、円のいちばん上と下から
        let (dx, dy) = if half > 0.25 {
            (0.0, r)
        } else {
            (r * cos, r * sin)
        };
        let to = if bar { x2 } else { x2 + r2 };
        for s in [-1.0, 1.0] {
            o.line((cx + dx, cy + s * dy), (to, cy + s * r2), 0xA6_A6A6);
        }
    }
    let mut at = half;
    for (j, v) in vals.iter().enumerate().filter(|v| !side[v.0]) {
        if *v <= 0.0 {
            continue;
        }
        let part = v / sum;
        let mid = wedge(o, (cx, cy, r), at, at + part, slice_color(o.m, c, j));
        at += part;
        if let Some(l) = label {
            labels.push((
                label_text(&l, (d, c.series[0].label_code.as_deref()), j, Some(part), o),
                mid,
                l,
            ));
        }
    }
    if rest > 0.0 {
        let mid = wedge(o, (cx, cy, r), -half, half, slice_color(o.m, c, vals.len()));
        if let Some(l) = label {
            let mut other = Points {
                cats: vec!["その他".into()],
                vals: vec![Some(rest * max)],
                name: d.name.clone(),
                format: d.format.clone(),
                ..Points::default()
            };
            other.xs.clear();
            labels.push((
                label_text(
                    &l,
                    (&other, c.series[0].label_code.as_deref()),
                    0,
                    Some(rest / sum),
                    o,
                ),
                mid,
                l,
            ));
        }
        let (mut at, mut y) = (half, cy - r2);
        for (j, v) in vals.iter().enumerate().filter(|v| side[v.0]) {
            if *v <= 0.0 {
                continue;
            }
            let part = v / rest;
            let mid = if bar {
                let b = (x2, y, x2 + r2, y + part as f32 * 2.0 * r2);
                y = b.3;
                o.shapes.push(Shape::Rect(b, slice_color(o.m, c, j)));
                let edge = vec![(b.0, b.1), (b.2, b.1)];
                o.shapes.push(Shape::Line(edge, 1.5, 0xFF_FFFF));
                ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0)
            } else {
                wedge(o, (x2 + r2, cy, r2), at, at + part, slice_color(o.m, c, j))
            };
            at += part;
            if let Some(l) = label {
                labels.push((
                    label_text(
                        &l,
                        (d, c.series[0].label_code.as_deref()),
                        j,
                        Some(v / sum),
                        o,
                    ),
                    mid,
                    l,
                ));
            }
        }
    }
    for (text, at, l) in labels {
        label_at(&text, at, &l, o);
    }
}

/// 値で分けるときは元の大きさに戻す。
fn vals_scaled(vals: &[f64], max: f64, split: &Split) -> Vec<f64> {
    match split {
        Split::Below(_) => vals.iter().map(|v| v * max).collect(),
        _ => vals.to_vec(),
    }
}

// ---- 等高線 ----------------------------------------------------------------------------

/// 立体の点（横・高さ・奥行き）。
type P3 = [f32; 3];

/// 見る向き。
struct Eye {
    x: (f32, f32),
    y: (f32, f32),
    /// 遠近の強さ
    near: f32,
}

impl Eye {
    fn new(p: &Plus) -> Eye {
        let (up, turn) = if p.flat {
            (90.0, 0.0)
        } else {
            (p.rot[0].clamp(-90.0, 90.0), p.rot[1])
        };
        let near = if p.flat || p.right_angle {
            0.0
        } else {
            2.0 * (p.view.clamp(0.0, 120.0).to_radians() / 2.0).tan()
        };
        Eye {
            x: turn.to_radians().sin_cos(),
            y: up.to_radians().sin_cos(),
            near,
        }
    }

    /// 画面の位置（下が正）と、奥行き。
    fn at(&self, p: P3) -> (f32, f32, f32) {
        let x = p[0] * self.x.1 + p[2] * self.x.0;
        let z = p[2] * self.x.1 - p[0] * self.x.0;
        let y = p[1] * self.y.1 + z * self.y.0;
        let depth = z * self.y.1 - p[1] * self.y.0;
        let k = 1.0 / (1.0 + depth * self.near).max(0.2);
        (x * k, -y * k, depth)
    }
}

/// 平らな面を、値の帯で切る（帯の番号と、残った多角形）。
fn cut(p: &[(P3, f64)], lo: f64, hi: f64) -> Vec<(P3, f64)> {
    let side = |p: &[(P3, f64)], at: f64, above: bool| -> Vec<(P3, f64)> {
        let mut out = Vec::new();
        for (i, &(a, va)) in p.iter().enumerate() {
            let (b, vb) = p[(i + 1) % p.len()];
            let (ia, ib) = ((va >= at) == above, (vb >= at) == above);
            if ia {
                out.push((a, va));
            }
            if ia != ib && va != vb {
                let t = ((at - va) / (vb - va)) as f32;
                let q = [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t);
                out.push((q, at));
            }
        }
        out
    };
    let p = side(p, lo, true);
    if p.is_empty() { p } else { side(&p, hi, false) }
}

fn shade(c: u32, k: f32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |out, s| {
        out | (((c >> s & 0xFF) as f32 * k).clamp(0.0, 255.0) as u32) << s
    })
}

pub(super) fn surface(c: &Chart, data: &[Points], mut area: Box4, o: &mut Out<'_>) {
    let p = &c.plus;
    let n = data.iter().map(|d| d.vals.len()).max().unwrap_or(0);
    let m = data.len();
    if n < 2 || m < 2 {
        o.text(
            area,
            "等高線には、2 つ以上の系列と項目が要ります",
            Anchor::Middle,
            o.looks.all,
        );
        return;
    }
    let pick = |n: usize, most: usize| -> Vec<usize> {
        let step = (n - 1).div_ceil(most).max(1);
        let mut v: Vec<usize> = (0..n).step_by(step).collect();
        if v.last() != Some(&(n - 1)) {
            v.push(n - 1);
        }
        v
    };
    let (js, is) = (pick(n, MAX_GRID.0), pick(m, MAX_GRID.1));
    let get = |i: usize, j: usize| data[i].vals.get(j).copied().flatten().unwrap_or(0.0);
    // 目盛りの間隔が、色の帯になる
    let ticks = ticks_up((area.3 - area.1) / o.m.point.1 * 0.36).max(2);
    let all = data.iter().flat_map(|d| d.vals.iter().flatten().copied());
    let s = Scale::new(all, false, ticks, c.ranges[0]);
    let format = data[0].format.as_deref();
    let marks = s.ticks();
    let bands: Vec<(f64, f64)> = marks.windows(2).map(|w| (w[0], w[1])).collect();
    let paint = |k: usize| p.bands.get(k).copied().flatten().unwrap_or(color(o.m, k));
    let entries: Vec<Entry> = bands
        .iter()
        .enumerate()
        .take(100)
        .map(|(k, b)| {
            let text = format!("{}-{}", number(b.0, format, o.m), number(b.1, format, o.m));
            (text, paint(k), if p.wire { Key::Frame } else { Key::Box })
        })
        .collect();
    legend(c.legend, &entries, &mut area, o);
    let [x_look, y_look] = o.looks.ticks;
    let (values, vw) = axis_labels(s, format, y_look, o);
    let name = |i: usize| match data[i].name.is_empty() {
        true => format!("系列{}", i + 1),
        false => data[i].name.clone(),
    };
    let sw = is
        .iter()
        .map(|i| o.width(&name(*i), x_look))
        .fold(0.0, f32::max)
        .min((area.2 - area.0) * 0.25)
        + 6.0;
    let under = strip(o);
    let line = o.height(x_look);
    let left = if p.flat { 0.0 } else { vw + 4.0 };
    let plot = (
        area.0 + left,
        area.1 + line / 2.0,
        area.2 - sw,
        area.3 - under,
    );
    if plot.2 - plot.0 < 10.0 || plot.3 - plot.1 < 10.0 {
        return;
    }
    // 箱の大きさ（横を 1 とする）
    let deep = ((m - 1) as f32 / (n - 1) as f32 * f32::from(p.depth.clamp(20, 2000)) / 100.0)
        .clamp(0.2, 2.0);
    let high = if p.flat { 0.0 } else { 0.4 };
    let eye = Eye::new(p);
    let px = |j: f32| j / (n - 1) as f32 - 0.5;
    let pz = |i: f32| (i / (m - 1) as f32 - 0.5) * deep;
    let py = |v: f64| (s.at(v) - 0.5) * high;
    let (y0, y1) = (-high / 2.0, high / 2.0);
    let corners = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)];
    // 全体が枠に入るように伸ばす
    let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, z) in corners {
        for y in [y0, y1] {
            let q = eye.at([x, y, z * deep]);
            b = (b.0.min(q.0), b.1.min(q.1), b.2.max(q.0), b.3.max(q.1));
        }
    }
    let scale = (
        (plot.2 - plot.0) / (b.2 - b.0).max(1e-6),
        (plot.3 - plot.1) / (b.3 - b.1).max(1e-6),
    );
    let at = |q: P3| {
        let q = eye.at(q);
        (
            plot.0 + (q.0 - b.0) * scale.0,
            plot.1 + (q.1 - b.1) * scale.1,
        )
    };
    // 奥の壁と床の線
    if !p.flat {
        // 手前から遠い側の辺
        let far_z = if eye.x.1 >= 0.0 { 0.5 } else { -0.5 } * deep;
        let far_x = if eye.x.0 >= 0.0 { -0.5 } else { 0.5 };
        for v in &marks {
            let y = py(*v);
            let l = vec![
                at([far_x, y, -far_z]),
                at([far_x, y, far_z]),
                at([-far_x, y, far_z]),
            ];
            o.shapes.push(Shape::Line(l, 1.0, TICK));
        }
        let l = vec![
            at([far_x, y0, -far_z]),
            at([-far_x, y0, -far_z]),
            at([-far_x, y0, far_z]),
        ];
        o.shapes.push(Shape::Line(l, 1.0, AXIS));
    }
    // 面
    struct Face {
        depth: f32,
        poly: Vec<P3>,
        color: u32,
    }
    let light = |a: P3, b: P3, c: P3| -> f32 {
        let (u, v) = (
            [0, 1, 2].map(|k| b[k] - a[k]),
            [0, 1, 2].map(|k| c[k] - a[k]),
        );
        let mut n = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let len = n.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
        let flip = if n[1] < 0.0 { -1.0 } else { 1.0 };
        n = n.map(|x| x / len * flip);
        // 左上の手前から照らす
        (0.62 + 0.45 * (n[0] * -0.5 + n[1] * 0.6 + n[2] * -0.62)).clamp(0.35, 1.15)
    };
    // 平らに見るときも、高さのある面として陰を付ける
    let lift = |q: P3, v: f64| -> P3 {
        if p.flat {
            [q[0], (s.at(v) - 0.5) * 0.4, q[2]]
        } else {
            q
        }
    };
    let mut faces: Vec<Face> = Vec::new();
    let mut wires: Vec<(P3, P3, u32)> = Vec::new();
    for iw in is.windows(2) {
        for jw in js.windows(2) {
            let v = |i: usize, j: usize| {
                let v = get(i, j).clamp(s.lo, s.hi);
                ([px(j as f32), py(v), pz(i as f32)], v)
            };
            let q = [
                v(iw[0], jw[0]),
                v(iw[0], jw[1]),
                v(iw[1], jw[1]),
                v(iw[1], jw[0]),
            ];
            for t in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                let k = light(
                    lift(t[0].0, t[0].1),
                    lift(t[1].0, t[1].1),
                    lift(t[2].0, t[2].1),
                );
                let low = t.iter().fold(f64::MAX, |a, x| a.min(x.1));
                let top = t.iter().fold(f64::MIN, |a, x| a.max(x.1));
                for (n, b) in bands.iter().enumerate() {
                    if b.1 < low || b.0 > top {
                        continue;
                    }
                    let cell = cut(&t, b.0, if n + 1 == bands.len() { f64::MAX } else { b.1 });
                    if cell.len() < 3 {
                        continue;
                    }
                    if p.wire {
                        // 帯の境目の線
                        for (i, a) in cell.iter().enumerate() {
                            let z = cell[(i + 1) % cell.len()];
                            if a.1 == b.0 && z.1 == b.0 && n > 0 {
                                wires.push((a.0, z.0, paint(n - 1)));
                            }
                        }
                        continue;
                    }
                    let mid = cell.iter().map(|q| eye.at(q.0).2).sum::<f32>() / cell.len() as f32;
                    faces.push(Face {
                        depth: mid,
                        poly: cell.iter().map(|q| q.0).collect(),
                        color: shade(paint(n), k),
                    });
                }
            }
        }
    }
    faces.sort_by(|a, b| b.depth.total_cmp(&a.depth));
    for f in faces {
        let mut p: Vec<(f32, f32)> = f.poly.into_iter().map(at).collect();
        o.shapes.push(Shape::Polygon(p.clone(), f.color));
        // 隣の面との隙間を埋める
        p.push(p[0]);
        o.shapes.push(Shape::Line(p, 0.8, f.color));
    }
    if p.wire {
        // 格子の線を、帯の境目で色を変えて引く
        let mut edge = |a: (P3, f64), b: (P3, f64)| {
            for (n, r) in bands.iter().enumerate() {
                let hi = if n + 1 == bands.len() { f64::MAX } else { r.1 };
                if a.1.max(b.1) < r.0 || a.1.min(b.1) > hi || a.1.min(b.1) == hi {
                    continue;
                }
                let t = |v: f64| {
                    if a.1 == b.1 {
                        0.0
                    } else {
                        (((v - a.1) / (b.1 - a.1)) as f32).clamp(0.0, 1.0)
                    }
                };
                let on = |t: f32| [0, 1, 2].map(|k| a.0[k] + (b.0[k] - a.0[k]) * t);
                let ends = if a.1 == b.1 {
                    (0.0, 1.0)
                } else if a.1 < b.1 {
                    (t(r.0), t(hi))
                } else {
                    (t(hi), t(r.0))
                };
                if ends.0 < ends.1 {
                    wires.push((on(ends.0), on(ends.1), paint(n)));
                }
            }
        };
        let v = |i: usize, j: usize| {
            let v = get(i, j).clamp(s.lo, s.hi);
            ([px(j as f32), py(v), pz(i as f32)], v)
        };
        for &i in &is {
            js.windows(2).for_each(|w| edge(v(i, w[0]), v(i, w[1])));
        }
        for &j in &js {
            is.windows(2).for_each(|w| edge(v(w[0], j), v(w[1], j)));
        }
        for (a, b, c) in wires {
            o.shapes.push(Shape::Line(vec![at(a), at(b)], 1.2, c));
        }
    }
    // 目盛り
    let near_z = if eye.x.1 >= 0.0 { -0.5 } else { 0.5 } * deep;
    if !p.flat {
        let x = if eye.x.0 >= 0.0 { -0.5 } else { 0.5 };
        for (v, text) in &values {
            let q = at([x, py(*v), near_z]);
            o.text(
                (
                    q.0 - vw - 4.0,
                    q.1 - line / 2.0,
                    q.0 - 4.0,
                    q.1 + line / 2.0,
                ),
                text,
                Anchor::End,
                y_look,
            );
        }
    }
    let cats: Vec<String> = (0..n)
        .map(|j| {
            let c = data.iter().find_map(|d| d.cats.get(j)).cloned();
            c.unwrap_or_else(|| (j + 1).to_string())
        })
        .collect();
    let wide = cats.iter().map(|c| o.width(c, x_look)).fold(0.0, f32::max);
    let slot = (plot.2 - plot.0) / (n - 1) as f32;
    let every = ((wide.min(120.0) + 6.0) / slot).ceil().max(1.0) as usize;
    for (j, name) in cats.iter().enumerate().step_by(every) {
        let q = at([px(j as f32), y0, near_z]);
        let w = wide.max(slot * every as f32) / 2.0;
        o.text(
            (q.0 - w, q.1 + 2.0, q.0 + w, q.1 + 2.0 + line),
            name,
            Anchor::Middle,
            x_look,
        );
    }
    let x = if p.flat || eye.x.0 >= 0.0 { 0.5 } else { -0.5 };
    let (a, z) = (at([x, y0, pz(0.0)]), at([x, y0, pz((m - 1) as f32)]));
    let every = (line * (m - 1) as f32 / (a.1 - z.1).abs().max(1.0))
        .ceil()
        .max(1.0) as usize;
    for i in (0..m).step_by(every) {
        let q = at([x, y0, pz(i as f32)]);
        o.text(
            (
                q.0 + 5.0,
                q.1 - line / 2.0,
                q.0 + 5.0 + sw,
                q.1 + line / 2.0,
            ),
            &name(i),
            Anchor::Start,
            x_look,
        );
    }
}

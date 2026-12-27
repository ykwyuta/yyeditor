//! 図形を画面の座標に並べる（描画の部品にはよらない）。
//!
//! 座標は図の枠の左上を原点とする DIP。回転・反転はここで済ませ、描く側は点の並びを塗るだけにする
//! （画像と文字だけは、行列を付けて渡す）。

use std::sync::Arc;

use super::geometry::{preset, text_area};
use super::handles;
use super::{Body, Dash, Geometry, Head, HeadKind, Media, Object, Outline, Part, Step, Turn};

type P = (f32, f32);

/// 描くもの。
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// 塗り（輪郭の並び。重なりは交互に抜く）
    Fill {
        paths: Vec<Vec<P>>,
        color: u32,
        alpha: f32,
    },
    Line {
        points: Vec<P>,
        closed: bool,
        width: f32,
        color: u32,
        alpha: f32,
        dash: Dash,
    },
    Image {
        media: Arc<Media>,
        crop: (f32, f32, f32, f32),
        /// 置く範囲（行列を掛ける前の、中心を原点とする大きさ）
        size: (f32, f32),
        matrix: Matrix,
        /// 切り抜く形（四角なら空）
        clip: Vec<Vec<P>>,
    },
    Text {
        body: Arc<Body>,
        size: (f32, f32),
        matrix: Matrix,
    },
    /// グループの中のグラフ（番号・左上・大きさ。中身は、値を読める側で入れる）
    Chart {
        index: usize,
        at: P,
        size: P,
        shapes: Arc<Vec<crate::chart::layout::Shape>>,
    },
}

/// 座標の変換（`x' = a·x + c·y + e`、`y' = b·x + d·y + f`）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Matrix {
    /// 回して（時計回りの度）反転し、中心を `at` に置く。
    fn new(angle: f32, flip_h: bool, flip_v: bool, at: P) -> Matrix {
        let (sin, cos) = angle.to_radians().sin_cos();
        let (h, v) = (
            if flip_h { -1.0 } else { 1.0 },
            if flip_v { -1.0 } else { 1.0 },
        );
        Matrix {
            a: cos * h,
            b: sin * h,
            c: -sin * v,
            d: cos * v,
            e: at.0,
            f: at.1,
        }
    }

    pub fn apply(&self, (x, y): P) -> P {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    /// 逆の変換。
    fn back(&self, p: P) -> Option<P> {
        let det = self.a * self.d - self.b * self.c;
        if det == 0.0 {
            return None;
        }
        let (x, y) = (p.0 - self.e, p.1 - self.f);
        Some((
            (self.d * x - self.c * y) / det,
            (self.a * y - self.b * x) / det,
        ))
    }

    /// 自分の後に `o` を当てる。
    fn then(&self, o: &Matrix) -> Matrix {
        let (e, f) = o.apply((self.e, self.f));
        Matrix {
            a: o.a * self.a + o.c * self.b,
            b: o.b * self.a + o.d * self.b,
            c: o.a * self.c + o.c * self.d,
            d: o.b * self.c + o.d * self.d,
            e,
            f,
        }
    }
}

/// ほぼ横倒し（45〜135 度・225〜315 度）か。このとき図の枠は、縦横を入れ替えて書かれている。
pub fn sideways(angle: f32) -> bool {
    (angle.rem_euclid(180.0) - 90.0).abs() <= 45.0
}

/// 弧を折れ線にする（今の点・半径・始めの角度・回る角度）。
fn arc(from: P, r: P, start: f32, sweep: f32, out: &mut Vec<P>) {
    let s = start.to_radians();
    let c = (from.0 - r.0 * s.cos(), from.1 - r.1 * s.sin());
    let len = r.0.abs().max(r.1.abs()) * sweep.to_radians().abs();
    let n = ((len / 3.0).ceil() as usize).clamp(16, 200);
    for i in 1..=n {
        let t = (start + sweep * i as f32 / n as f32).to_radians();
        out.push((c.0 + r.0 * t.cos(), c.1 + r.1 * t.sin()));
    }
}

/// 輪郭を折れ線にする（点の並びと、閉じているか）。
fn flatten(o: &Outline, scale: impl Fn(P) -> P) -> Vec<(Vec<P>, bool)> {
    let mut out: Vec<(Vec<P>, bool)> = Vec::new();
    let mut now: Vec<P> = Vec::new();
    for s in &o.steps {
        match *s {
            Step::Move(p) => {
                if now.len() > 1 {
                    out.push((std::mem::take(&mut now), false));
                }
                now = vec![scale(p)];
            }
            Step::Line(p) => now.push(scale(p)),
            Step::Cubic([a, b, c]) => {
                let (a, b, c) = (scale(a), scale(b), scale(c));
                let p = now.last().copied().unwrap_or(a);
                let len = (a.0 - p.0).hypot(a.1 - p.1)
                    + (b.0 - a.0).hypot(b.1 - a.1)
                    + (c.0 - b.0).hypot(c.1 - b.1);
                let n = ((len / 4.0).ceil() as usize).clamp(4, 100);
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let u = 1.0 - t;
                    let (k0, k1, k2, k3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    now.push((
                        k0 * p.0 + k1 * a.0 + k2 * b.0 + k3 * c.0,
                        k0 * p.1 + k1 * a.1 + k2 * b.1 + k3 * c.1,
                    ));
                }
            }
            Step::Arc(r, st, sw) => {
                if let Some(&p) = now.last() {
                    arc(p, scale(r), st, sw, &mut now);
                }
            }
            Step::Close => {
                let first = now.first().copied();
                if now.len() > 1 {
                    out.push((std::mem::take(&mut now), true));
                }
                now = first.into_iter().collect();
            }
        }
    }
    if now.len() > 1 {
        out.push((now, false));
    }
    out
}

/// 白（負なら黒）を混ぜた色。
fn shaded(c: u32, by: f32) -> u32 {
    let mix = |s: u32| {
        let v = (c >> s & 0xFF) as f32;
        let to = if by < 0.0 { 0.0 } else { 255.0 };
        ((v + (to - v) * by.abs()).round() as u32) << s
    };
    mix(16) | mix(8) | mix(0)
}

/// 線の端の形を足し、その分だけ線を短くする。大きさは `base`（2 ポイントより細い線は 2 ポイント）の倍数。`end` が端、`back` はその手前の点。
fn head(
    h: Head,
    (width, base): P,
    end: &mut P,
    back: P,
    color: u32,
    alpha: f32,
    out: &mut Vec<Item>,
) {
    let len = (end.0 - back.0).hypot(end.1 - back.1);
    if h.kind == HeadKind::None || len <= 0.0 {
        return;
    }
    let u = ((end.0 - back.0) / len, (end.1 - back.1) / len);
    let (l, w) = (h.length * base, h.width * base / 2.0);
    let tip = *end;
    let at = |along: f32, side: f32| {
        (
            tip.0 - u.0 * along - u.1 * side,
            tip.1 - u.1 * along + u.0 * side,
        )
    };
    let fill = |paths: Vec<P>| Item::Fill {
        paths: vec![paths],
        color,
        alpha,
    };
    match h.kind {
        HeadKind::Triangle | HeadKind::Stealth => {
            let mut p = vec![tip, at(l, w)];
            if h.kind == HeadKind::Stealth {
                p.push(at(l * 0.6, 0.0));
            }
            p.push(at(l, -w));
            out.push(fill(p));
            *end = at((l * 0.6).min(len), 0.0);
        }
        HeadKind::Open => out.push(Item::Line {
            points: vec![at(l, w), tip, at(l, -w)],
            closed: false,
            width,
            color,
            alpha,
            dash: Dash::Solid,
        }),
        HeadKind::Diamond => {
            out.push(fill(vec![
                at(-l / 2.0, 0.0),
                at(0.0, w),
                at(l / 2.0, 0.0),
                at(0.0, -w),
            ]));
        }
        HeadKind::Oval => {
            let p = (0..24)
                .map(|i| {
                    let t = std::f32::consts::TAU * i as f32 / 24.0;
                    at(l / 2.0 * t.cos(), w * t.sin())
                })
                .collect();
            out.push(fill(p));
        }
        HeadKind::None => {}
    }
}

/// 形の行列（中心が原点）と大きさ。
fn spot(p: &Part, (w, h): (f32, f32)) -> (Matrix, P) {
    // 割合の枠を DIP にし、外のグループの回転・反転を内側から当てる
    let (fw, fh) = if sideways(p.outer().angle) {
        (h, w)
    } else {
        (w, h)
    };
    let (ox, oy) = ((w - fw) / 2.0, (h - fh) / 2.0);
    let place = |t: &Turn| -> (P, P) {
        (
            (
                ox + (t.at.0 + t.at.2 / 2.0) * fw,
                oy + (t.at.1 + t.at.3 / 2.0) * fh,
            ),
            (t.at.2 * fw, t.at.3 * fh),
        )
    };
    let (c, size) = place(&p.turn);
    let mut m = Matrix::new(p.turn.angle, p.turn.flip_h, p.turn.flip_v, c);
    for g in &p.groups {
        let (c, _) = place(g);
        let back = Matrix::new(0.0, false, false, (-c.0, -c.1));
        m = m
            .then(&back)
            .then(&Matrix::new(g.angle, g.flip_h, g.flip_v, c));
    }
    (m, size)
}

/// 形・名前・調整値。
type Alone<'a> = (&'a Part, &'a str, &'a [(String, f64)]);

/// 1 つだけの組み込みの形（グループなら `None`）。
fn alone(o: &Object) -> Option<Alone<'_>> {
    match &o.view.parts[..] {
        [p] if p.groups.is_empty() => match &p.geometry {
            Geometry::Preset(n, a) => Some((p, n, a)),
            Geometry::Custom(_) => None,
        },
        _ => None,
    }
}

/// 調整のつまみの位置（図の枠の左上から。DIP）。
pub fn handle_points(o: &Object, at: (f32, f32), zoom: f32) -> Vec<P> {
    let Some((p, name, adj)) = alone(o) else {
        return Vec::new();
    };
    let (m, size) = spot(p, at);
    let pt = |v: f32| f64::from(v / zoom);
    handles::points(name, adj, pt(size.0), pt(size.1))
        .into_iter()
        .map(|q| {
            m.apply((
                q.0 as f32 * zoom - size.0 / 2.0,
                q.1 as f32 * zoom - size.1 / 2.0,
            ))
        })
        .collect()
}

/// `n` 番目のつまみを `to`（図の枠の左上から）へ動かしたときの調整値。
pub fn handle_drag(
    o: &Object,
    at: (f32, f32),
    zoom: f32,
    n: usize,
    to: P,
) -> Option<Vec<(String, f64)>> {
    let (p, name, adj) = alone(o)?;
    let (m, size) = spot(p, at);
    let q = m.back(to)?;
    let pt = |v: f32| f64::from(v / zoom);
    handles::drag(
        name,
        adj,
        (pt(size.0), pt(size.1)),
        n,
        (pt(q.0 + size.0 / 2.0), pt(q.1 + size.1 / 2.0)),
    )
}

/// 線・コネクタ（両端で動かすもの）か。
pub fn is_line(o: &Object) -> bool {
    alone(o).is_some_and(|(_, name, _)| {
        name == "line" || (name.contains("Connector") && !name.starts_with("flow"))
    })
}

/// 文字を置く範囲（図の枠の左上から。左・上・右・下）。回転は戻した位置。
pub fn text_box(o: &Object, at: (f32, f32), zoom: f32) -> Option<(f32, f32, f32, f32)> {
    let [p] = &o.view.parts[..] else { return None };
    let (m, s) = spot(p, at);
    let r = match &p.geometry {
        Geometry::Preset(n, adj) => text_area(n, adj, f64::from(s.0 / zoom), f64::from(s.1 / zoom)),
        Geometry::Custom(_) => [0.0, 0.0, 1.0, 1.0],
    }
    .map(|v| v as f32);
    let i = p.text.as_ref().map_or((7.2, 3.6, 7.2, 3.6), |t| t.inset);
    let (l, t) = (m.e - s.0 / 2.0, m.f - s.1 / 2.0);
    Some((
        l + r[0] * s.0 + i.0 * zoom,
        t + r[1] * s.1 + i.1 * zoom,
        l + r[2] * s.0 - i.2 * zoom,
        t + r[3] * s.1 - i.3 * zoom,
    ))
}

/// 図形を `w` × `h` DIP の枠に置く。`zoom` は 1 ポイントの DIP（等倍なら 96/72）。
pub fn layout(o: &Object, (w, h): (f32, f32), zoom: f32) -> Vec<Item> {
    let mut out = Vec::new();
    if o.view.hidden || !(w.is_finite() && h.is_finite() && zoom > 0.0) {
        return out;
    }
    for p in &o.view.parts {
        let (m, size) = spot(p, (w, h));
        // 幅も高さもない形・表の大きさを超える形は描かない
        if !(size.0 <= 1e6 && size.1 <= 1e6) || (size.0 <= 0.0 && size.1 <= 0.0) {
            continue;
        }
        let half = (size.0 / 2.0, size.1 / 2.0);
        if let Some(index) = p.chart {
            // グラフは傾かない
            out.push(Item::Chart {
                index,
                at: (m.e - half.0, m.f - half.1),
                size,
                shapes: Arc::default(),
            });
            continue;
        }
        let outlines = match &p.geometry {
            Geometry::Preset(n, adj) => {
                preset(n, adj, f64::from(size.0 / zoom), f64::from(size.1 / zoom))
            }
            Geometry::Custom(v) => v.clone(),
        };
        let unit = matches!(p.geometry, Geometry::Custom(_));
        let scale = |q: P| {
            if unit {
                (q.0 * size.0, q.1 * size.1)
            } else {
                (q.0 * zoom, q.1 * zoom)
            }
        };
        let put = |v: Vec<P>| -> Vec<P> {
            v.into_iter()
                .map(|q| m.apply((q.0 - half.0, q.1 - half.1)))
                .filter(|q| q.0.is_finite() && q.1.is_finite())
                .collect()
        };
        type Paths = Vec<(Vec<P>, bool)>;
        let flat: Vec<(Option<f32>, bool, Paths)> = outlines
            .iter()
            .map(|o| {
                let v = flatten(o, scale)
                    .into_iter()
                    .map(|(v, c)| (put(v), c))
                    .filter(|v| v.0.len() > 1)
                    .collect();
                (o.fill.then_some(o.shade), o.stroke, v)
            })
            .collect();
        if let Some((color, alpha)) = p.fill {
            for (shade, _, v) in &flat {
                let Some(shade) = *shade else { continue };
                let color = shaded(color, shade);
                let paths: Vec<Vec<P>> = v.iter().map(|v| v.0.clone()).collect();
                if !paths.is_empty() {
                    out.push(Item::Fill {
                        paths,
                        color,
                        alpha,
                    });
                }
            }
        }
        if let Some(i) = &p.image {
            let plain = matches!(&p.geometry, Geometry::Preset(n, _) if n == "rect");
            out.push(Item::Image {
                media: i.media.clone(),
                crop: i.crop,
                size,
                matrix: m,
                clip: if plain {
                    Vec::new()
                } else {
                    flat.iter()
                        .filter(|f| f.0.is_some())
                        .flat_map(|f| f.2.iter().map(|v| v.0.clone()))
                        .collect()
                },
            });
        }
        if let Some(l) = p.line {
            // 太さ 0 は、いちばん細い線
            let width = (l.width * zoom).max(1.0);
            for (v, closed) in flat.into_iter().filter(|f| f.1).flat_map(|f| f.2) {
                let mut v = v;
                let mut ends = Vec::new();
                if !closed && let [first, second, ..] = v[..] {
                    let n = v.len();
                    let (mut a, mut b) = (first, v[n - 1]);
                    head(
                        l.heads[0],
                        (width, width.max(2.0 * zoom)),
                        &mut a,
                        second,
                        l.color,
                        l.alpha,
                        &mut ends,
                    );
                    head(
                        l.heads[1],
                        (width, width.max(2.0 * zoom)),
                        &mut b,
                        v[n - 2],
                        l.color,
                        l.alpha,
                        &mut ends,
                    );
                    v[0] = a;
                    v[n - 1] = b;
                }
                out.push(Item::Line {
                    points: v,
                    closed,
                    width,
                    color: l.color,
                    alpha: l.alpha,
                    dash: l.dash,
                });
                out.extend(ends);
            }
        }
        if let Some(b) = &p.text {
            let (pw, ph) = (f64::from(size.0 / zoom), f64::from(size.1 / zoom));
            let r = match &p.geometry {
                Geometry::Preset(n, adj) => text_area(n, adj, pw, ph),
                Geometry::Custom(_) => [0.0, 0.0, 1.0, 1.0],
            };
            let r = r.map(|v| v as f32);
            let mid = (
                ((r[0] + r[2]) / 2.0 - 0.5) * size.0,
                ((r[1] + r[3]) / 2.0 - 0.5) * size.1,
            );
            let mut area = ((r[2] - r[0]) * size.0, (r[3] - r[1]) * size.1);
            // 文字は反転しない。上下の反転は 180 度の回転になる（左右の反転は効かない）
            let angle = (-m.c).atan2(m.d).to_degrees() + b.angle;
            if (b.angle - 90.0).abs() < 1.0 || (b.angle - 270.0).abs() < 1.0 {
                area = (area.1, area.0);
            }
            out.push(Item::Text {
                body: Arc::new(b.clone()),
                size: area,
                matrix: Matrix::new(angle, false, false, m.apply(mid)),
            });
        }
    }
    out
}

/// 位置 `p` が、描いたもの（線の太さに `near` を足した範囲・塗り・画像・文字の範囲）の上か。
pub fn hit(items: &[Item], p: P, near: f32) -> bool {
    let inside = |m: &Matrix, size: (f32, f32)| {
        let Some((u, v)) = m.back(p) else {
            return false;
        };
        u.abs() <= size.0 / 2.0 && v.abs() <= size.1 / 2.0
    };
    items.iter().any(|i| match i {
        Item::Fill { paths, .. } => {
            let mut odd = false;
            for v in paths {
                for (k, a) in v.iter().enumerate() {
                    let b = &v[(k + 1) % v.len()];
                    if (a.1 > p.1) != (b.1 > p.1)
                        && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0
                    {
                        odd = !odd;
                    }
                }
            }
            odd
        }
        Item::Line {
            points,
            closed,
            width,
            ..
        } => {
            let far = width / 2.0 + near;
            let on = |a: P, b: P| {
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let len = dx * dx + dy * dy;
                let t = if len > 0.0 {
                    (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (p.0 - a.0 - dx * t).hypot(p.1 - a.1 - dy * t) <= far
            };
            points.windows(2).any(|w| on(w[0], w[1]))
                || (*closed && points.len() > 2 && on(points[points.len() - 1], points[0]))
        }
        Item::Chart { at, size, .. } => {
            (at.0..=at.0 + size.0).contains(&p.0) && (at.1..=at.1 + size.1).contains(&p.1)
        }
        Item::Image { size, matrix, .. } | Item::Text { size, matrix, .. } => inside(matrix, *size),
    })
}

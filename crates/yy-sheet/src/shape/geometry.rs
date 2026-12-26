//! 組み込みの形（`prstGeom`）の輪郭。
//!
//! 寸法は形の幅・高さ（ポイント）。調整値の既定と式は、Office Open XML（ECMA-376）の定義に合わせる。
//! ここにない形は四角で代える。

use super::{Outline, Step};
use std::f64::consts::{PI, TAU};

type P = (f64, f64);

/// 輪郭を作る（座標はポイント）。
#[derive(Default)]
struct Pen {
    out: Vec<Outline>,
}

/// 立体的な形の、明るい面と暗い面。
const LIGHT: f32 = 0.4;
const DARK: f32 = -0.4;

fn f((x, y): P) -> (f32, f32) {
    (x as f32, y as f32)
}

impl Pen {
    fn begin(&mut self, fill: bool, stroke: bool) -> &mut Pen {
        self.out.push(Outline {
            steps: Vec::new(),
            fill,
            stroke,
            shade: 0.0,
        });
        self
    }

    /// 明るさを変えた面（輪郭は描かない）。
    fn face(&mut self, shade: f32) -> &mut Pen {
        self.begin(true, false);
        if let Some(o) = self.out.last_mut() {
            o.shade = shade;
        }
        self
    }

    fn step(&mut self, s: Step) -> &mut Pen {
        if let Some(o) = self.out.last_mut() {
            o.steps.push(s);
        }
        self
    }

    fn go(&mut self, p: P) -> &mut Pen {
        self.step(Step::Move(f(p)))
    }

    fn to(&mut self, p: P) -> &mut Pen {
        self.step(Step::Line(f(p)))
    }

    fn curve(&mut self, a: P, b: P, c: P) -> &mut Pen {
        self.step(Step::Cubic([f(a), f(b), f(c)]))
    }

    /// 今の点から、半径 `r` の弧（度）。
    fn arc(&mut self, r: P, start: f64, sweep: f64) -> &mut Pen {
        self.step(Step::Arc(f(r), start as f32, sweep as f32))
    }

    fn close(&mut self) -> &mut Pen {
        self.step(Step::Close)
    }

    fn poly(&mut self, points: &[P]) -> &mut Pen {
        self.begin(true, true);
        self.path(points).close()
    }

    fn path(&mut self, points: &[P]) -> &mut Pen {
        for (i, p) in points.iter().enumerate() {
            if i == 0 {
                self.go(*p);
            } else {
                self.to(*p);
            }
        }
        self
    }

    fn ellipse(&mut self, c: P, r: P) -> &mut Pen {
        self.go((c.0 - r.0, c.1)).arc(r, 180.0, 360.0).close()
    }
}

/// 弧の見た目の角度（中心から見た向き）を、楕円の媒介変数の角度にする（始め・回る角度。度）。
pub(super) fn eccentric((rx, ry): P, start: f64, sweep: f64) -> (f64, f64) {
    let real = |d: f64| {
        let t = d.to_radians();
        (rx * t.sin()).atan2(ry * t.cos()).to_degrees()
    };
    let (a, b) = (real(start), real(start + sweep));
    let turns = if sweep.abs() >= 360.0 { 360.0 } else { 0.0 };
    let v = if sweep >= 0.0 {
        (b - a).rem_euclid(360.0).max(turns)
    } else {
        -(a - b).rem_euclid(360.0).max(turns)
    };
    (a, v)
}

/// 楕円の上の、中心から見た向き（度）の点。
pub(super) fn point_on(c: P, r: P, angle: f64) -> P {
    let t = eccentric(r, angle, 0.0).0.to_radians();
    (c.0 + r.0 * t.cos(), c.1 + r.1 * t.sin())
}

/// 名前の形の輪郭（`w`・`h` はポイント）。`adj` は調整値。
pub(super) fn preset(name: &str, adj: &[(String, f64)], w: f64, h: f64) -> Vec<Outline> {
    let mut p = Pen::default();
    let ss = w.min(h);
    // 調整値（100000 分率）。`adj` と `adj1` は同じもの
    let a = |i: usize, default: f64| -> f64 {
        let v = adj
            .iter()
            .find(|(k, _)| *k == format!("adj{i}") || (i == 1 && k == "adj"))
            .map_or(default, |x| x.1);
        v / 100_000.0
    };
    let (cx, cy) = (w / 2.0, h / 2.0);
    let on = |x: f64, y: f64| (x * w, y * h);
    // 角ごとの半径で丸めた四角（左上・右上・右下・左下）
    let rounded = |p: &mut Pen, r: [f64; 4]| {
        p.begin(true, true);
        p.go((0.0, r[0]));
        p.arc((r[0], r[0]), 180.0, 90.0);
        p.to((w - r[1], 0.0)).arc((r[1], r[1]), 270.0, 90.0);
        p.to((w, h - r[2])).arc((r[2], r[2]), 0.0, 90.0);
        p.to((r[3], h)).arc((r[3], r[3]), 90.0, 90.0);
        p.close();
    };
    let regular = |p: &mut Pen, n: usize| {
        let pts: Vec<P> = (0..n)
            .map(|i| {
                let t = TAU * i as f64 / n as f64 - PI / 2.0;
                (t.cos(), t.sin())
            })
            .collect();
        let edge = |k: fn(&P) -> f64| {
            let (lo, hi) = pts
                .iter()
                .map(k)
                .fold((f64::MAX, f64::MIN), |m, v| (m.0.min(v), m.1.max(v)));
            (lo, hi - lo)
        };
        // 枠いっぱいに広げる
        let ((x0, xs), (y0, ys)) = (edge(|p| p.0), edge(|p| p.1));
        let pts: Vec<P> = pts
            .iter()
            .map(|q| ((q.0 - x0) / xs * w, (q.1 - y0) / ys * h))
            .collect();
        p.poly(&pts);
    };
    let star = |p: &mut Pen, n: usize, inner: f64, hf: f64, vf: f64| {
        let (rx, ry) = (cx * hf, cy * vf);
        let top = cy * vf;
        let pts: Vec<P> = (0..n * 2)
            .map(|i| {
                let t = PI * i as f64 / n as f64 - PI / 2.0;
                let k = if i % 2 == 0 { 1.0 } else { inner * 2.0 };
                (cx + rx * k * t.cos(), top + ry * k * t.sin())
            })
            .collect();
        p.poly(&pts);
    };
    match name {
        "line" | "straightConnector1" => {
            p.begin(false, true).path(&[(0.0, 0.0), (w, h)]);
        }
        "lineInv" => {
            p.begin(false, true).path(&[(0.0, h), (w, 0.0)]);
        }
        "bentConnector2" => {
            p.begin(false, true).path(&[(0.0, 0.0), (w, 0.0), (w, h)]);
        }
        "bentConnector3" => {
            let x = w * a(1, 50_000.0);
            p.begin(false, true)
                .path(&[(0.0, 0.0), (x, 0.0), (x, h), (w, h)]);
        }
        "bentConnector4" => {
            let (x, y) = (w * a(1, 50_000.0), h * a(2, 50_000.0));
            p.begin(false, true)
                .path(&[(0.0, 0.0), (x, 0.0), (x, y), (w, y), (w, h)]);
        }
        "bentConnector5" => {
            let (x, y, z) = (w * a(1, 50_000.0), h * a(2, 50_000.0), w * a(3, 50_000.0));
            p.begin(false, true)
                .path(&[(0.0, 0.0), (x, 0.0), (x, y), (z, y), (z, h), (w, h)]);
        }
        "curvedConnector2" => {
            p.begin(false, true)
                .go((0.0, 0.0))
                .curve((cx, 0.0), (w, cy), (w, h));
        }
        "curvedConnector3" => {
            let x = w * a(1, 50_000.0);
            p.begin(false, true)
                .go((0.0, 0.0))
                .curve((x / 2.0, 0.0), (x, h / 4.0), (x, cy))
                .curve((x, h * 0.75), ((x + w) / 2.0, h), (w, h));
        }
        "curvedConnector4" => {
            let (x, y) = (w * a(1, 50_000.0), h * a(2, 50_000.0));
            let m = (x + w) / 2.0;
            p.begin(false, true)
                .go((0.0, 0.0))
                .curve((x / 2.0, 0.0), (x, y / 4.0), (x, y / 2.0))
                .curve((x, y * 0.75), ((x + m) / 2.0, y), (m, y))
                .curve(((m + w) / 2.0, y), (w, (y + h) / 2.0), (w, h));
        }
        "curvedConnector5" => {
            let (x, y, z) = (w * a(1, 50_000.0), h * a(2, 50_000.0), w * a(3, 50_000.0));
            let m = (x + z) / 2.0;
            p.begin(false, true)
                .go((0.0, 0.0))
                .curve((x / 2.0, 0.0), (x, y / 4.0), (x, y / 2.0))
                .curve((x, y * 0.75), ((x + m) / 2.0, y), (m, y))
                .curve(
                    ((m + z) / 2.0, y),
                    (z, y + (h - y) / 4.0),
                    (z, (y + h) / 2.0),
                )
                .curve((z, y + (h - y) * 0.75), ((z + w) / 2.0, h), (w, h));
        }
        "ellipse" | "flowChartConnector" => {
            p.begin(true, true).ellipse((cx, cy), (cx, cy));
        }
        "roundRect" | "flowChartAlternateProcess" => {
            let r = ss * a(1, 16_667.0).clamp(0.0, 0.5);
            rounded(&mut p, [r; 4]);
        }
        "round1Rect" => {
            let r = ss * a(1, 16_667.0).clamp(0.0, 0.5);
            rounded(&mut p, [0.0, r, 0.0, 0.0]);
        }
        "round2SameRect" => {
            let r = ss * a(1, 16_667.0).clamp(0.0, 0.5);
            let q = ss * a(2, 0.0).clamp(0.0, 0.5);
            rounded(&mut p, [r, r, q, q]);
        }
        "round2DiagRect" => {
            let r = ss * a(1, 16_667.0).clamp(0.0, 0.5);
            let q = ss * a(2, 0.0).clamp(0.0, 0.5);
            rounded(&mut p, [r, q, r, q]);
        }
        "flowChartTerminator" => {
            let (rx, ry) = (w * 3475.0 / 21_600.0, cy);
            p.begin(true, true)
                .go((rx, 0.0))
                .to((w - rx, 0.0))
                .arc((rx, ry), 270.0, 180.0)
                .to((rx, h))
                .arc((rx, ry), 90.0, 180.0)
                .close();
        }
        "snip1Rect" | "flowChartPunchedCard" => {
            if name == "snip1Rect" {
                let d = ss * a(1, 16_667.0).clamp(0.0, 0.5);
                p.poly(&[(0.0, 0.0), (w - d, 0.0), (w, d), (w, h), (0.0, h)]);
            } else {
                p.poly(&[on(0.2, 0.0), (w, 0.0), (w, h), (0.0, h), on(0.0, 0.2)]);
            }
        }
        "snip2SameRect" => {
            let d = ss * a(1, 16_667.0).clamp(0.0, 0.5);
            let e = ss * a(2, 0.0).clamp(0.0, 0.5);
            p.poly(&[
                (d, 0.0),
                (w - d, 0.0),
                (w, d),
                (w, h - e),
                (w - e, h),
                (e, h),
                (0.0, h - e),
                (0.0, d),
            ]);
        }
        "snip2DiagRect" => {
            let d = ss * a(1, 0.0).clamp(0.0, 0.5);
            let e = ss * a(2, 16_667.0).clamp(0.0, 0.5);
            p.poly(&[
                (d, 0.0),
                (w - e, 0.0),
                (w, e),
                (w, h - d),
                (w - d, h),
                (e, h),
                (0.0, h - e),
                (0.0, d),
            ]);
        }
        "triangle" | "flowChartExtract" => {
            let x = w * a(1, 50_000.0).clamp(0.0, 1.0);
            p.poly(&[(0.0, h), (x, 0.0), (w, h)]);
        }
        "flowChartMerge" => {
            p.poly(&[(0.0, 0.0), (w, 0.0), (cx, h)]);
        }
        "rtTriangle" => {
            p.poly(&[(0.0, h), (0.0, 0.0), (w, h)]);
        }
        "diamond" | "flowChartDecision" => {
            p.poly(&[(0.0, cy), (cx, 0.0), (w, cy), (cx, h)]);
        }
        "flowChartSort" => {
            p.poly(&[(0.0, cy), (cx, 0.0), (w, cy), (cx, h)]);
            p.begin(false, true).path(&[(0.0, cy), (w, cy)]);
        }
        "parallelogram" => {
            let x = (ss * a(1, 25_000.0)).clamp(0.0, w);
            p.poly(&[(0.0, h), (x, 0.0), (w, 0.0), (w - x, h)]);
        }
        "flowChartInputOutput" => {
            p.poly(&[on(0.0, 1.0), on(0.2, 0.0), on(1.0, 0.0), on(0.8, 1.0)]);
        }
        "trapezoid" => {
            let x = (ss * a(1, 25_000.0)).clamp(0.0, cx);
            p.poly(&[(0.0, h), (x, 0.0), (w - x, 0.0), (w, h)]);
        }
        "nonIsoscelesTrapezoid" => {
            let (x, y) = (
                (ss * a(1, 25_000.0)).clamp(0.0, cx),
                (ss * a(2, 25_000.0)).clamp(0.0, cx),
            );
            p.poly(&[(0.0, h), (x, 0.0), (w - y, 0.0), (w, h)]);
        }
        "flowChartManualOperation" => {
            p.poly(&[on(0.0, 0.0), on(1.0, 0.0), on(0.8, 1.0), on(0.2, 1.0)]);
        }
        "flowChartManualInput" => {
            p.poly(&[on(0.0, 0.2), on(1.0, 0.0), on(1.0, 1.0), on(0.0, 1.0)]);
        }
        "flowChartPreparation" => {
            p.poly(&[
                on(0.0, 0.5),
                on(0.2, 0.0),
                on(0.8, 0.0),
                on(1.0, 0.5),
                on(0.8, 1.0),
                on(0.2, 1.0),
            ]);
        }
        "flowChartOffpageConnector" => {
            p.poly(&[
                on(0.0, 0.0),
                on(1.0, 0.0),
                on(1.0, 0.8),
                on(0.5, 1.0),
                on(0.0, 0.8),
            ]);
        }
        "flowChartCollate" => {
            p.poly(&[
                on(0.0, 0.0),
                on(1.0, 0.0),
                on(0.5, 0.5),
                on(1.0, 1.0),
                on(0.0, 1.0),
                on(0.5, 0.5),
            ]);
        }
        "flowChartPredefinedProcess" => {
            p.poly(&[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]);
            for x in [0.125, 0.875] {
                p.begin(false, true).path(&[on(x, 0.0), on(x, 1.0)]);
            }
        }
        "flowChartInternalStorage" => {
            p.poly(&[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]);
            p.begin(false, true).path(&[on(0.125, 0.0), on(0.125, 1.0)]);
            p.begin(false, true).path(&[on(0.0, 0.125), on(1.0, 0.125)]);
        }
        "flowChartDocument" => {
            p.begin(true, true)
                .go((0.0, 0.0))
                .to((w, 0.0))
                .to(on(1.0, 17_322.0 / 21_600.0))
                .curve(
                    on(0.5, 17_322.0 / 21_600.0),
                    on(0.5, 23_922.0 / 21_600.0),
                    on(0.0, 20_172.0 / 21_600.0),
                )
                .close();
        }
        "flowChartDelay" => {
            p.begin(true, true)
                .go((0.0, 0.0))
                .to((cx, 0.0))
                .arc((cx, cy), 270.0, 180.0)
                .to((0.0, h))
                .close();
        }
        "flowChartDisplay" => {
            p.begin(true, true)
                .go(on(0.0, 0.5))
                .to(on(1.0 / 6.0, 0.0))
                .to(on(5.0 / 6.0, 0.0))
                .arc((w / 6.0, cy), 270.0, 180.0)
                .to(on(1.0 / 6.0, 1.0))
                .close();
        }
        "flowChartOr" | "flowChartSummingJunction" => {
            p.begin(true, true).ellipse((cx, cy), (cx, cy));
            let k = std::f64::consts::FRAC_1_SQRT_2;
            let lines = if name == "flowChartOr" {
                [[(cx, 0.0), (cx, h)], [(0.0, cy), (w, cy)]]
            } else {
                let (x, y) = (cx * k, cy * k);
                [
                    [(cx - x, cy - y), (cx + x, cy + y)],
                    [(cx + x, cy - y), (cx - x, cy + y)],
                ]
            };
            for l in &lines {
                p.begin(false, true).path(l);
            }
        }
        "pentagon" => regular(&mut p, 5),
        "heptagon" => regular(&mut p, 7),
        "decagon" => regular(&mut p, 10),
        "dodecagon" => regular(&mut p, 12),
        "hexagon" => {
            let x = (ss * a(1, 25_000.0)).clamp(0.0, cx);
            let dy = (cy * a(2, 115_470.0) * (PI / 3.0).sin()).min(cy);
            p.poly(&[
                (0.0, cy),
                (x, cy - dy),
                (w - x, cy - dy),
                (w, cy),
                (w - x, cy + dy),
                (x, cy + dy),
            ]);
        }
        "octagon" => {
            let d = ss * a(1, 29_289.0).clamp(0.0, 0.5);
            p.poly(&[
                (0.0, d),
                (d, 0.0),
                (w - d, 0.0),
                (w, d),
                (w, h - d),
                (w - d, h),
                (d, h),
                (0.0, h - d),
            ]);
        }
        "star4" => star(&mut p, 4, a(1, 12_500.0).clamp(0.0, 0.5), 1.0, 1.0),
        "star5" => star(&mut p, 5, a(1, 19_098.0).clamp(0.0, 0.5), 1.05146, 1.10557),
        "star6" => star(&mut p, 6, a(1, 28_868.0).clamp(0.0, 0.5), 1.1547, 1.0),
        "star7" => star(&mut p, 7, a(1, 34_601.0).clamp(0.0, 0.5), 1.02572, 1.0521),
        "star8" => star(&mut p, 8, a(1, 37_500.0).clamp(0.0, 0.5), 1.0, 1.0),
        "star10" => star(&mut p, 10, a(1, 42_533.0).clamp(0.0, 0.5), 1.05146, 1.0),
        "star12" => star(&mut p, 12, a(1, 37_500.0).clamp(0.0, 0.5), 1.0, 1.0),
        "star16" => star(&mut p, 16, a(1, 37_500.0).clamp(0.0, 0.5), 1.0, 1.0),
        "star24" => star(&mut p, 24, a(1, 37_500.0).clamp(0.0, 0.5), 1.0, 1.0),
        "star32" => star(&mut p, 32, a(1, 37_500.0).clamp(0.0, 0.5), 1.0, 1.0),
        "rightArrow" | "leftArrow" => {
            let (t, l) = (
                cy * a(1, 50_000.0).clamp(0.0, 1.0),
                (ss * a(2, 50_000.0)).clamp(0.0, w),
            );
            let x = w - l;
            let mut pts = [
                (0.0, cy - t),
                (x, cy - t),
                (x, 0.0),
                (w, cy),
                (x, h),
                (x, cy + t),
                (0.0, cy + t),
            ];
            if name == "leftArrow" {
                pts.iter_mut().for_each(|q| q.0 = w - q.0);
            }
            p.poly(&pts);
        }
        "upArrow" | "downArrow" => {
            let (t, l) = (
                cx * a(1, 50_000.0).clamp(0.0, 1.0),
                (ss * a(2, 50_000.0)).clamp(0.0, h),
            );
            let y = h - l;
            let mut pts = [
                (cx - t, 0.0),
                (cx - t, y),
                (0.0, y),
                (cx, h),
                (w, y),
                (cx + t, y),
                (cx + t, 0.0),
            ];
            if name == "upArrow" {
                pts.iter_mut().for_each(|q| q.1 = h - q.1);
            }
            p.poly(&pts);
        }
        "leftRightArrow" => {
            let (t, l) = (
                cy * a(1, 50_000.0).clamp(0.0, 1.0),
                (ss * a(2, 50_000.0)).clamp(0.0, cx),
            );
            p.poly(&[
                (0.0, cy),
                (l, 0.0),
                (l, cy - t),
                (w - l, cy - t),
                (w - l, 0.0),
                (w, cy),
                (w - l, h),
                (w - l, cy + t),
                (l, cy + t),
                (l, h),
            ]);
        }
        "upDownArrow" => {
            let (t, l) = (
                cx * a(1, 50_000.0).clamp(0.0, 1.0),
                (ss * a(2, 50_000.0)).clamp(0.0, cy),
            );
            p.poly(&[
                (cx, 0.0),
                (w, l),
                (cx + t, l),
                (cx + t, h - l),
                (w, h - l),
                (cx, h),
                (0.0, h - l),
                (cx - t, h - l),
                (cx - t, l),
                (0.0, l),
            ]);
        }
        "notchedRightArrow" => {
            let (t, l) = (
                cy * a(1, 50_000.0).clamp(0.0, 1.0),
                (ss * a(2, 50_000.0)).clamp(0.0, w),
            );
            let x = w - l;
            let n = if cy > 0.0 { t * l / cy } else { 0.0 };
            p.poly(&[
                (0.0, cy - t),
                (x, cy - t),
                (x, 0.0),
                (w, cy),
                (x, h),
                (x, cy + t),
                (0.0, cy + t),
                (n, cy),
            ]);
        }
        "homePlate" => {
            let x = w - (ss * a(1, 50_000.0)).clamp(0.0, w);
            p.poly(&[(0.0, 0.0), (x, 0.0), (w, cy), (x, h), (0.0, h)]);
        }
        "chevron" => {
            let d = (ss * a(1, 50_000.0)).clamp(0.0, w);
            p.poly(&[
                (0.0, 0.0),
                (w - d, 0.0),
                (w, cy),
                (w - d, h),
                (0.0, h),
                (d, cy),
            ]);
        }
        "bentUpArrow" => {
            let (t, q, l) = (
                ss * a(1, 25_000.0).clamp(0.0, 1.0),
                ss * a(2, 25_000.0).clamp(0.0, 0.5),
                ss * a(3, 25_000.0).clamp(0.0, 0.5),
            );
            let x = w - q;
            p.poly(&[
                (0.0, h - t),
                (x - t / 2.0, h - t),
                (x - t / 2.0, l),
                (w - q * 2.0, l),
                (x, 0.0),
                (w, l),
                (x + t / 2.0, l),
                (x + t / 2.0, h),
                (0.0, h),
            ]);
        }
        "plus" | "mathPlus" => {
            if name == "plus" {
                let d = ss * a(1, 25_000.0).clamp(0.0, 0.5);
                cross(&mut p, (0.0, 0.0, w, h), (d, d));
            } else {
                let t = ss * a(1, 23_520.0).clamp(0.0, 0.734_9) / 2.0;
                let (x, y) = (w * 0.734_9 / 2.0, h * 0.734_9 / 2.0);
                cross(&mut p, (cx - x, cy - y, cx + x, cy + y), (x - t, y - t));
            }
        }
        "mathMinus" => {
            let t = h * a(1, 23_520.0).clamp(0.0, 1.0) / 2.0;
            let x = w * 0.734_9 / 2.0;
            p.poly(&[
                (cx - x, cy - t),
                (cx + x, cy - t),
                (cx + x, cy + t),
                (cx - x, cy + t),
            ]);
        }
        "mathMultiply" => {
            let t = ss * a(1, 23_520.0).clamp(0.0, 0.519_65);
            let len = w.hypot(h).max(1e-9);
            let (ux, uy) = (w / len, h / len);
            let r = len * 0.519_65 / 2.0;
            // 2 本の帯を重ねる（枠線は帯ごと）
            for (ux, uy) in [(ux, uy), (ux, -uy)] {
                let (nx, ny) = (-uy * t / 2.0, ux * t / 2.0);
                p.poly(&[
                    (cx - ux * r + nx, cy - uy * r + ny),
                    (cx + ux * r + nx, cy + uy * r + ny),
                    (cx + ux * r - nx, cy + uy * r - ny),
                    (cx - ux * r - nx, cy - uy * r - ny),
                ]);
            }
        }
        "mathEqual" => {
            let t = h * a(1, 23_520.0).clamp(0.0, 0.367_45);
            let gap = h * a(2, 11_760.0).clamp(0.0, 1.0) / 2.0;
            let x = w * 0.734_9 / 2.0;
            for (y0, y1) in [(cy - gap - t, cy - gap), (cy + gap, cy + gap + t)] {
                p.poly(&[(cx - x, y0), (cx + x, y0), (cx + x, y1), (cx - x, y1)]);
            }
        }
        "frame" => {
            let d = ss * a(1, 12_500.0).clamp(0.0, 0.5);
            p.begin(true, true);
            p.path(&[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]).close();
            p.path(&[(d, d), (d, h - d), (w - d, h - d), (w - d, d)])
                .close();
        }
        "halfFrame" => {
            let (x, y) = (
                (ss * a(2, 33_333.0)).clamp(0.0, w),
                (ss * a(1, 33_333.0)).clamp(0.0, h),
            );
            let k = if h > 0.0 { w / h } else { 1.0 };
            p.poly(&[
                (0.0, 0.0),
                (w, 0.0),
                ((w - y * k).max(x), y),
                (x, y),
                (x, (h - x / k.max(1e-9)).max(y)),
                (0.0, h),
            ]);
        }
        "corner" => {
            let (y, x) = (
                (ss * a(1, 50_000.0)).clamp(0.0, h),
                (ss * a(2, 50_000.0)).clamp(0.0, w),
            );
            p.poly(&[
                (0.0, 0.0),
                (x, 0.0),
                (x, h - y),
                (w, h - y),
                (w, h),
                (0.0, h),
            ]);
        }
        "diagStripe" => {
            let k = a(1, 50_000.0).clamp(0.0, 1.0);
            p.poly(&[on(0.0, k), on(k, 0.0), on(1.0, 0.0), on(0.0, 1.0)]);
        }
        "donut" => {
            let d = ss * a(1, 25_000.0).clamp(0.0, 0.5);
            p.begin(true, true).ellipse((cx, cy), (cx, cy));
            p.go((d, cy)).arc((cx - d, cy - d), 180.0, -360.0).close();
        }
        "noSmoking" => {
            let d = ss * a(1, 18_750.0).clamp(0.0, 0.5);
            let (rx, ry) = (cx - d, cy - d);
            p.begin(true, true).ellipse((cx, cy), (cx, cy));
            // 斜めの帯を残して、2 つの弓形を抜く
            let half = (d / 2.0 / rx.min(ry).max(1e-9))
                .clamp(0.0, 1.0)
                .asin()
                .to_degrees();
            for mid in [135.0, 315.0] {
                let start = mid + 90.0 - half;
                let sweep = -(180.0 - 2.0 * half);
                let t = f64::to_radians(start);
                p.go((cx + rx * t.cos(), cy + ry * t.sin()))
                    .arc((rx, ry), start, sweep)
                    .close();
            }
        }
        "blockArc" | "pie" | "chord" | "arc" => {
            let deg = |i: usize, d: f64| {
                (adj.iter()
                    .find(|(k, _)| *k == format!("adj{i}"))
                    .map_or(d, |x| x.1)
                    / 60_000.0)
                    .rem_euclid(360.0)
            };
            let (s, e) = match name {
                "blockArc" => (deg(1, 10_800_000.0), deg(2, 0.0)),
                "pie" => (deg(1, 0.0), deg(2, 16_200_000.0)),
                "chord" => (deg(1, 2_700_000.0), deg(2, 16_200_000.0)),
                _ => (deg(1, 16_200_000.0), deg(2, 0.0)),
            };
            let mut sweep = (e - s).rem_euclid(360.0);
            if sweep == 0.0 {
                sweep = 360.0;
            }
            let at = |d: f64, rx: f64, ry: f64| point_on((cx, cy), (rx, ry), d);
            let turn = |d: f64, sw: f64, rx: f64, ry: f64| eccentric((rx, ry), d, sw);
            let outer = turn(s, sweep, cx, cy);
            match name {
                "blockArc" => {
                    let d = ss * a(3, 25_000.0).clamp(0.0, 0.5);
                    let (rx, ry) = (cx - d, cy - d);
                    let inner = turn(s + sweep, -sweep, rx, ry);
                    p.begin(true, true)
                        .go(at(s, cx, cy))
                        .arc((cx, cy), outer.0, outer.1)
                        .to(at(s + sweep, rx, ry))
                        .arc((rx, ry), inner.0, inner.1)
                        .close();
                }
                "arc" => {
                    p.begin(true, false)
                        .go(at(s, cx, cy))
                        .arc((cx, cy), outer.0, outer.1)
                        .to((cx, cy))
                        .close();
                    p.begin(false, true)
                        .go(at(s, cx, cy))
                        .arc((cx, cy), outer.0, outer.1);
                }
                _ => {
                    p.begin(true, true)
                        .go(at(s, cx, cy))
                        .arc((cx, cy), outer.0, outer.1);
                    if name == "pie" {
                        p.to((cx, cy));
                    }
                    p.close();
                }
            }
        }
        "can" | "flowChartMagneticDisk" => {
            let y = if name == "can" {
                (ss * a(1, 25_000.0) / 2.0).clamp(0.0, cy)
            } else {
                h / 6.0
            };
            p.begin(true, true)
                .go((0.0, y))
                .arc((cx, y), 180.0, 180.0)
                .to((w, h - y))
                .arc((cx, y), 0.0, 180.0)
                .close();
            if name == "can" {
                p.face(LIGHT).ellipse((cx, y), (cx, y));
                p.begin(false, true).go((0.0, y)).arc((cx, y), 180.0, 180.0);
            }
            p.begin(false, true).go((w, y)).arc((cx, y), 0.0, 180.0);
        }
        "flowChartMagneticDrum" => {
            let x = w / 6.0;
            p.begin(true, true)
                .go((x, 0.0))
                .to((w - x, 0.0))
                .arc((x, cy), 270.0, 180.0)
                .to((x, h))
                .arc((x, cy), 90.0, 180.0)
                .close();
            p.begin(false, true)
                .go((w - x, h))
                .arc((x, cy), 90.0, 180.0);
        }
        "flowChartOnlineStorage" => {
            let x = w / 6.0;
            p.begin(true, true)
                .go((x, 0.0))
                .to((w, 0.0))
                .arc((x, cy), 270.0, -180.0)
                .to((x, h))
                .arc((x, cy), 90.0, 180.0)
                .close();
        }
        "cube" => {
            let d = (ss * a(1, 25_000.0)).clamp(0.0, ss);
            p.poly(&[
                (0.0, d),
                (d, 0.0),
                (w, 0.0),
                (w, h - d),
                (w - d, h),
                (0.0, h),
            ]);
            p.face(LIGHT / 2.0)
                .path(&[(0.0, d), (d, 0.0), (w, 0.0), (w - d, d)])
                .close();
            p.face(DARK / 2.0)
                .path(&[(w - d, d), (w, 0.0), (w, h - d), (w - d, h)])
                .close();
            p.begin(false, true).path(&[
                (0.0, d),
                (d, 0.0),
                (w, 0.0),
                (w, h - d),
                (w - d, h),
                (0.0, h),
            ]);
            p.begin(false, true)
                .path(&[(0.0, d), (w - d, d), (w - d, h)]);
            p.begin(false, true).path(&[(w - d, d), (w, 0.0)]);
        }
        "bevel" => {
            let d = ss * a(1, 12_500.0).clamp(0.0, 0.5);
            p.poly(&[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]);
            let (o, i) = (
                [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)],
                [(d, d), (w - d, d), (w - d, h - d), (d, h - d)],
            );
            for (k, shade) in [LIGHT / 2.0, DARK, DARK / 2.0, LIGHT]
                .into_iter()
                .enumerate()
            {
                let n = (k + 1) % 4;
                p.face(shade).path(&[o[k], o[n], i[n], i[k]]).close();
            }
            p.begin(false, true).path(&o).close();
            p.begin(false, true)
                .path(&[(d, d), (w - d, d), (w - d, h - d), (d, h - d)])
                .close();
            for (o, i) in [
                ((0.0, 0.0), (d, d)),
                ((w, 0.0), (w - d, d)),
                ((w, h), (w - d, h - d)),
                ((0.0, h), (d, h - d)),
            ] {
                p.begin(false, true).path(&[o, i]);
            }
        }
        "foldedCorner" => {
            let d = ss * a(1, 16_667.0).clamp(0.0, 0.5);
            p.poly(&[(0.0, 0.0), (w, 0.0), (w, h - d), (w - d, h), (0.0, h)]);
            p.face(DARK / 2.0)
                .path(&[(w - d, h), (w - d * 0.8, h - d * 0.8), (w, h - d)])
                .close();
            p.begin(false, true)
                .path(&[(w - d, h), (w - d * 0.8, h - d * 0.8), (w, h - d)]);
        }
        "plaque" => {
            let d = ss * a(1, 16_667.0).clamp(0.0, 0.5);
            p.begin(true, true)
                .go((0.0, d))
                .arc((d, d), 90.0, -90.0)
                .to((w - d, 0.0))
                .arc((d, d), 180.0, -90.0)
                .to((w, h - d))
                .arc((d, d), 270.0, -90.0)
                .to((d, h))
                .arc((d, d), 0.0, -90.0)
                .close();
        }
        "leftBrace" | "rightBrace" => {
            let k = a(2, 50_000.0).clamp(0.0, 1.0);
            let r = (ss * a(1, 8_333.0)).clamp(0.0, h * k.min(1.0 - k) / 2.0 + 1e-9);
            let y = h * k;
            if name == "leftBrace" {
                p.begin(true, true)
                    .go((w, h))
                    .arc((cx, r), 90.0, 90.0)
                    .to((cx, y + r))
                    .arc((cx, r), 0.0, -90.0)
                    .arc((cx, r), 90.0, -90.0)
                    .to((cx, r))
                    .arc((cx, r), 180.0, 90.0);
            } else {
                p.begin(true, true)
                    .go((0.0, 0.0))
                    .arc((cx, r), 270.0, 90.0)
                    .to((cx, y - r))
                    .arc((cx, r), 180.0, -90.0)
                    .arc((cx, r), 270.0, -90.0)
                    .to((cx, h - r))
                    .arc((cx, r), 0.0, 90.0);
            }
        }
        "leftBracket" | "rightBracket" => {
            let r = (ss * a(1, 8_333.0)).clamp(0.0, cy);
            if name == "leftBracket" {
                p.begin(true, true)
                    .go((w, h))
                    .arc((w, r), 90.0, 90.0)
                    .to((0.0, r))
                    .arc((w, r), 180.0, 90.0);
            } else {
                p.begin(true, true)
                    .go((0.0, 0.0))
                    .arc((w, r), 270.0, 90.0)
                    .to((w, h - r))
                    .arc((w, r), 0.0, 90.0);
            }
        }
        "bracketPair" => {
            let r = ss * a(1, 16_667.0).clamp(0.0, 0.5);
            p.begin(false, true)
                .go((r, h))
                .arc((r, r), 90.0, 90.0)
                .to((0.0, r))
                .arc((r, r), 180.0, 90.0);
            p.begin(false, true)
                .go((w - r, 0.0))
                .arc((r, r), 270.0, 90.0)
                .to((w, h - r))
                .arc((r, r), 0.0, 90.0);
        }
        "bracePair" => {
            let r = ss * a(1, 8_333.0).clamp(0.0, 0.25);
            p.begin(false, true)
                .go((r * 2.0, h))
                .arc((r, r), 90.0, 90.0)
                .to((r, cy + r))
                .arc((r, r), 0.0, -90.0)
                .arc((r, r), 90.0, -90.0)
                .to((r, r))
                .arc((r, r), 180.0, 90.0);
            p.begin(false, true)
                .go((w - r * 2.0, 0.0))
                .arc((r, r), 270.0, 90.0)
                .to((w - r, cy - r))
                .arc((r, r), 180.0, -90.0)
                .arc((r, r), 270.0, -90.0)
                .to((w - r, h - r))
                .arc((r, r), 0.0, 90.0);
        }
        "heart" => {
            p.begin(true, true)
                .go(on(0.5, 0.25))
                .curve(
                    on(0.5 + 10.0 / 48.0, -1.0 / 3.0),
                    on(0.5 + 49.0 / 48.0, 0.25),
                    on(0.5, 1.0),
                )
                .curve(
                    on(0.5 - 49.0 / 48.0, 0.25),
                    on(0.5 - 10.0 / 48.0, -1.0 / 3.0),
                    on(0.5, 0.25),
                )
                .close();
        }
        "cloud" | "cloudCallout" => {
            // 弧の並び（43200 を幅・高さとする）
            const ARCS: [(f64, f64, f64, f64); 11] = [
                (6753.0, 9190.0, -11_429_249.0, 7_426_832.0),
                (5333.0, 7267.0, -8_646_143.0, 5_396_714.0),
                (4365.0, 5945.0, -8_748_475.0, 5_983_381.0),
                (4857.0, 6595.0, -7_859_164.0, 7_034_504.0),
                (5333.0, 7273.0, -4_722_533.0, 6_541_615.0),
                (6775.0, 9220.0, -2_776_035.0, 7_816_140.0),
                (5785.0, 7867.0, 37_501.0, 6_842_000.0),
                (6752.0, 9215.0, 1_347_096.0, 6_910_353.0),
                (7720.0, 10_543.0, 3_974_558.0, 4_542_661.0),
                (4360.0, 5918.0, -16_496_525.0, 8_804_134.0),
                (4345.0, 5945.0, -14_809_710.0, 9_151_131.0),
            ];
            let k = |x: f64, y: f64| on(x / 43_200.0, y / 43_200.0);
            p.begin(true, true).go(k(3900.0, 14_370.0));
            for (rx, ry, st, sw) in ARCS {
                let (st, sw) = eccentric((rx, ry), st / 60_000.0, sw / 60_000.0);
                p.arc(k(rx, ry), st, sw);
            }
            p.close();
            // 中の細い線
            const FOLDS: [(f64, f64, f64, f64, f64, f64); 11] = [
                (4693.0, 26_177.0, 4345.0, 5945.0, 5_204_520.0, 1_585_770.0),
                (6928.0, 34_899.0, 4360.0, 5918.0, 4_416_628.0, 686_848.0),
                (16_478.0, 39_090.0, 6752.0, 9215.0, 8_257_449.0, 844_866.0),
                (28_827.0, 34_751.0, 6752.0, 9215.0, 387_196.0, 959_901.0),
                (
                    34_129.0,
                    22_954.0,
                    5785.0,
                    7867.0,
                    -4_217_541.0,
                    4_255_042.0,
                ),
                (41_798.0, 15_354.0, 5333.0, 7273.0, 1_819_082.0, 1_665_090.0),
                (38_324.0, 5426.0, 4857.0, 6595.0, -824_660.0, 891_534.0),
                (29_078.0, 3952.0, 4857.0, 6595.0, -8_950_887.0, 1_091_722.0),
                (22_141.0, 4720.0, 4365.0, 5945.0, -9_809_656.0, 1_061_181.0),
                (14_000.0, 5192.0, 6753.0, 9190.0, -4_002_417.0, 739_161.0),
                (4127.0, 15_789.0, 6753.0, 9190.0, 9_459_261.0, 711_490.0),
            ];
            for (x, y, rx, ry, st, sw) in FOLDS {
                let (st, sw) = eccentric((rx, ry), st / 60_000.0, sw / 60_000.0);
                p.begin(false, true).go(k(x, y)).arc(k(rx, ry), st, sw);
            }
            if name == "cloudCallout" {
                let (dx, dy) = (w * a(1, -20_833.0), h * a(2, 62_500.0));
                let tip = (cx + dx, cy + dy);
                // 雲の縁から先までに、丸を 3 つ並べる
                let t = (cx * dy).atan2(cy * dx);
                let edge = (cx + cx * t.cos(), cy + cy * t.sin());
                let (gx, gy) = (edge.0 - tip.0, edge.1 - tip.1);
                let far = gx.hypot(gy).max(1e-9);
                let third = (far - ss * 6600.0 / 21_600.0) / 3.0;
                let u = ss / 21_600.0;
                for (d, r) in [
                    (0.0, 600.0),
                    (third + 1800.0 * u, 1200.0),
                    (third * 2.0 + 4800.0 * u, 1800.0),
                ] {
                    let c = (tip.0 + gx / far * d, tip.1 + gy / far * d);
                    p.begin(true, true).ellipse(c, (r * u, r * u));
                }
            }
        }
        "wedgeRectCallout" | "wedgeRoundRectCallout" => {
            let (dx, dy) = (w * a(1, -20_833.0), h * a(2, 62_500.0));
            let tip = (cx + dx, cy + dy);
            let r = if name == "wedgeRoundRectCallout" {
                ss * a(3, 16_667.0).clamp(0.0, 0.5)
            } else {
                0.0
            };
            // 吹き出しの先に近い辺の、12 分の 2〜5（か 7〜10）から出す
            let side = if (dx * h).abs() > (dy * w).abs() {
                if dx > 0.0 { 1 } else { 3 }
            } else if dy > 0.0 {
                2
            } else {
                0
            };
            let near = |d: f64| {
                if d > 0.0 {
                    (7.0 / 12.0, 10.0 / 12.0)
                } else {
                    (2.0 / 12.0, 5.0 / 12.0)
                }
            };
            let (x, y) = (near(dx), near(dy));
            p.begin(true, true).go((r, 0.0));
            if side == 0 {
                p.to((w * x.0, 0.0)).to(tip).to((w * x.1, 0.0));
            }
            p.to((w - r, 0.0)).arc((r, r), 270.0, 90.0);
            if side == 1 {
                p.to((w, h * y.0)).to(tip).to((w, h * y.1));
            }
            p.to((w, h - r)).arc((r, r), 0.0, 90.0);
            if side == 2 {
                p.to((w * x.1, h)).to(tip).to((w * x.0, h));
            }
            p.to((r, h)).arc((r, r), 90.0, 90.0);
            if side == 3 {
                p.to((0.0, h * y.1)).to(tip).to((0.0, h * y.0));
            }
            p.to((0.0, r)).arc((r, r), 180.0, 90.0).close();
        }
        "wedgeEllipseCallout" => {
            let (dx, dy) = (w * a(1, -20_833.0), h * a(2, 62_500.0));
            let mid = (dy * w).atan2(dx * h).to_degrees();
            let start = mid + 11.0;
            let t = start.to_radians();
            p.begin(true, true)
                .go((cx + cx * t.cos(), cy + cy * t.sin()))
                .arc((cx, cy), start, 338.0)
                .to((cx + dx, cy + dy))
                .close();
        }
        "borderCallout1"
        | "callout1"
        | "accentCallout1"
        | "accentBorderCallout1"
        | "borderCallout2"
        | "callout2"
        | "accentCallout2"
        | "accentBorderCallout2"
        | "borderCallout3"
        | "callout3"
        | "accentCallout3"
        | "accentBorderCallout3" => {
            let border = name.to_lowercase().contains("border");
            p.begin(true, border)
                .path(&[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)])
                .close();
            // 引き出し線の点（縦・横の順に並ぶ）
            let points: &[P] = match name.as_bytes().last() {
                Some(b'1') => &[(18_750.0, -8_333.0), (112_500.0, -38_333.0)],
                Some(b'2') => &[
                    (18_750.0, -8_333.0),
                    (18_750.0, -16_667.0),
                    (112_500.0, -46_667.0),
                ],
                _ => &[
                    (18_750.0, -8_333.0),
                    (18_750.0, -16_667.0),
                    (100_000.0, -16_667.0),
                    (112_963.0, -8_333.0),
                ],
            };
            let line: Vec<P> = points
                .iter()
                .enumerate()
                .map(|(i, (y, x))| on(a(i * 2 + 2, *x), a(i * 2 + 1, *y)))
                .collect();
            if name.starts_with("accent") {
                p.begin(false, true)
                    .path(&[(line[0].0, 0.0), (line[0].0, h)]);
            }
            p.begin(false, true).path(&line);
        }
        "teardrop" => {
            let k = a(1, 100_000.0).clamp(0.0, 2.0);
            p.begin(true, true)
                .go((0.0, cy))
                .arc((cx, cy), 180.0, 90.0)
                .curve(
                    (cx + cx * k / 3.0, 0.0),
                    (cx + cx * k * 2.0 / 3.0, cy - cy * k),
                    (cx + cx * k, cy - cy * k),
                )
                .curve(
                    (cx + cx * k, cy - cy * k * 2.0 / 3.0),
                    (w, cy - cy * k / 3.0),
                    (w, cy),
                )
                .arc((cx, cy), 0.0, 180.0)
                .close();
        }
        "moon" => {
            let x = w * a(1, 50_000.0).clamp(0.0, 0.875);
            // 外は左の半円、内は同じ端を通る浅い弧
            p.begin(true, true)
                .go((w, h))
                .arc((w, cy), 90.0, 180.0)
                .curve(
                    (x + (w - x) * 0.25, h * 0.2),
                    (x + (w - x) * 0.25, h * 0.8),
                    (w, h),
                )
                .close();
        }
        "sun" => {
            let d = a(1, 25_000.0).clamp(0.125, 0.468_75);
            p.begin(true, true)
                .ellipse((cx, cy), (w * (0.5 - d), h * (0.5 - d)));
            for i in 0..8 {
                let t = PI * f64::from(i) / 4.0;
                let ray = |t: f64, k: f64| (cx + cx * k * t.cos(), cy + cy * k * t.sin());
                let base = (1.0 - 2.0 * d) * 1.18;
                p.poly(&[ray(t, 1.0), ray(t + 0.24, base), ray(t - 0.24, base)]);
            }
        }
        "lightningBolt" => {
            let pts: Vec<P> = [
                (8472, 0),
                (12860, 6080),
                (11050, 6797),
                (16577, 12007),
                (14767, 12877),
                (21600, 21600),
                (10012, 14915),
                (12222, 13987),
                (5022, 9705),
                (7602, 8382),
                (0, 3890),
            ]
            .iter()
            .map(|&(x, y)| on(f64::from(x) / 21_600.0, f64::from(y) / 21_600.0))
            .collect();
            p.poly(&pts);
        }
        "smileyFace" => {
            p.begin(true, true).ellipse((cx, cy), (cx, cy));
            for x in [7570.0, 14_030.0] {
                let r = 1125.0 / 21_600.0;
                p.begin(true, true)
                    .ellipse(on(x / 21_600.0, 7570.0 / 21_600.0), (w * r, h * r));
            }
            let k = a(1, 4_653.0);
            let (y0, y1) = (0.763_9 - k, 0.763_9 + k * 1.4);
            p.begin(false, true).go(on(0.23, y0)).curve(
                on(0.38, y1 + 0.02),
                on(0.62, y1 + 0.02),
                on(0.77, y0),
            );
        }
        "wave" | "flowChartPunchedTape" => {
            let k = if name == "wave" {
                a(1, 12_500.0).clamp(0.0, 0.2)
            } else {
                0.1
            };
            let d = k * 10.0 / 3.0;
            p.begin(true, true)
                .go(on(0.0, k))
                .curve(on(1.0 / 3.0, k - d), on(2.0 / 3.0, k + d), on(1.0, k))
                .to(on(1.0, 1.0 - k))
                .curve(
                    on(2.0 / 3.0, 1.0 - k + d),
                    on(1.0 / 3.0, 1.0 - k - d),
                    on(0.0, 1.0 - k),
                )
                .close();
        }
        _ => {
            p.poly(&[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]);
        }
    }
    p.out
}

/// 十字（枠と、角の欠け）。
fn cross(p: &mut Pen, (l, t, r, b): (f64, f64, f64, f64), (dx, dy): P) {
    p.poly(&[
        (l + dx, t),
        (r - dx, t),
        (r - dx, t + dy),
        (r, t + dy),
        (r, b - dy),
        (r - dx, b - dy),
        (r - dx, b),
        (l + dx, b),
        (l + dx, b - dy),
        (l, b - dy),
        (l, t + dy),
        (l + dx, t + dy),
    ]);
}

/// 文字を置く範囲（形の幅・高さに対する左・上・右・下）。
pub(super) fn text_area(name: &str, adj: &[(String, f64)], w: f64, h: f64) -> [f64; 4] {
    let a = |default: f64| {
        adj.iter()
            .find(|(k, _)| k == "adj" || k == "adj1")
            .map_or(default, |x| x.1)
            / 100_000.0
    };
    let ss = w.min(h);
    let part = |d: f64| {
        let k = |all: f64| if all > 0.0 { (d / all).min(0.45) } else { 0.0 };
        [k(w), k(h), 1.0 - k(w), 1.0 - k(h)]
    };
    let k = 0.146_45;
    match name {
        "ellipse"
        | "flowChartConnector"
        | "donut"
        | "cloud"
        | "cloudCallout"
        | "wedgeEllipseCallout"
        | "teardrop"
        | "flowChartOr"
        | "flowChartSummingJunction"
        | "smileyFace"
        | "noSmoking" => [k, k, 1.0 - k, 1.0 - k],
        "roundRect" | "flowChartAlternateProcess" | "wedgeRoundRectCallout" => {
            part(ss * a(16_667.0).clamp(0.0, 0.5) * 0.292_89)
        }
        "triangle" | "flowChartExtract" => [0.25, 0.5, 0.75, 1.0],
        "flowChartMerge" => [0.25, 0.0, 0.75, 0.5],
        "rtTriangle" => [1.0 / 12.0, 7.0 / 12.0, 7.0 / 12.0, 11.0 / 12.0],
        "diamond" | "flowChartDecision" | "flowChartSort" => [0.25, 0.25, 0.75, 0.75],
        "hexagon" | "octagon" | "pentagon" | "heptagon" => [0.12, 0.12, 0.88, 0.88],
        "flowChartPreparation" | "flowChartInputOutput" | "flowChartManualOperation" => {
            [0.2, 0.0, 0.8, 1.0]
        }
        "flowChartPredefinedProcess" => [0.125, 0.0, 0.875, 1.0],
        "flowChartDocument" => [0.0, 0.0, 1.0, 0.8],
        "flowChartManualInput" => [0.0, 0.2, 1.0, 1.0],
        "star5" => [0.31, 0.38, 0.69, 0.76],
        "star4" | "star6" | "star8" | "star12" | "star16" => [0.25, 0.25, 0.75, 0.75],
        "heart" => [1.0 / 6.0, 0.25, 5.0 / 6.0, 2.0 / 3.0],
        "can" | "flowChartMagneticDisk" => [0.0, 0.3, 1.0, 0.95],
        "rightArrow" | "leftArrow" | "leftRightArrow" | "notchedRightArrow" => {
            let t = a(50_000.0).clamp(0.0, 1.0) / 2.0;
            [0.0, 0.5 - t, 1.0, 0.5 + t]
        }
        "upArrow" | "downArrow" | "upDownArrow" => {
            let t = a(50_000.0).clamp(0.0, 1.0) / 2.0;
            [0.5 - t, 0.0, 0.5 + t, 1.0]
        }
        "chevron" => {
            let d = if w > 0.0 {
                (ss * 0.5 / w).min(0.45)
            } else {
                0.0
            };
            [d, 0.0, 1.0 - d, 1.0]
        }
        "cube" => {
            let d = ss * a(25_000.0).clamp(0.0, 1.0);
            let q = part(d);
            [0.0, q[1], q[2], 1.0]
        }
        "bevel" | "frame" => part(ss * a(12_500.0).clamp(0.0, 0.5)),
        "wave" | "flowChartPunchedTape" => [0.0, 0.2, 1.0, 0.8],
        _ => [0.0, 0.0, 1.0, 1.0],
    }
}

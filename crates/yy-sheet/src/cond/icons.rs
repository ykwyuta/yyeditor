//! アイコンセットの種類と、アイコンの形。

use crate::chart::layout::{Box4, Shape};

/// アイコンセットの種類（[`SETS`] の番号）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Set(u8);

/// 名前（ファイルでの種類）・アイコンの数・画面での名前。
const SETS: [(&str, u8, &str); 20] = [
    ("3TrafficLights1", 3, "信号（枠なし）"),
    ("3Arrows", 3, "矢印 3 つ（色分け）"),
    ("3ArrowsGray", 3, "矢印 3 つ（灰色）"),
    ("3Flags", 3, "旗 3 つ"),
    ("3TrafficLights2", 3, "信号（枠あり）"),
    ("3Signs", 3, "図形 3 つ"),
    ("3Symbols", 3, "記号 3 つ（丸囲み）"),
    ("3Symbols2", 3, "記号 3 つ（丸囲みなし）"),
    ("4Arrows", 4, "矢印 4 つ（色分け）"),
    ("4ArrowsGray", 4, "矢印 4 つ（灰色）"),
    ("4RedToBlack", 4, "赤と黒の丸 4 つ"),
    ("4Rating", 4, "評価 4 段階"),
    ("4TrafficLights", 4, "信号 4 つ"),
    ("5Arrows", 5, "矢印 5 つ（色分け）"),
    ("5ArrowsGray", 5, "矢印 5 つ（灰色）"),
    ("5Rating", 5, "評価 5 段階"),
    ("5Quarters", 5, "白と黒の丸 5 つ"),
    ("3Stars", 3, "星 3 つ"),
    ("3Triangles", 3, "三角 3 つ"),
    ("5Boxes", 5, "四角 5 つ"),
];

impl Set {
    /// 既定（信号・枠なし）。
    pub const LIGHTS: Set = Set(0);
    pub const ARROWS: Set = Set(1);

    pub fn from_name(n: &str) -> Option<Set> {
        let i = SETS.iter().position(|s| s.0 == n)?;
        Some(Set(i as u8))
    }

    pub fn name(self) -> &'static str {
        SETS[usize::from(self.0)].0
    }

    pub fn label(self) -> &'static str {
        SETS[usize::from(self.0)].2
    }

    pub fn count(self) -> u8 {
        SETS[usize::from(self.0)].1
    }

    /// Excel 2010 からの種類（ファイルの拡張の側にだけ書く）。
    pub(crate) fn modern(self) -> bool {
        self.0 >= 17
    }

    pub fn all() -> impl Iterator<Item = Set> {
        (0..SETS.len() as u8).map(Set)
    }
}

const RED: u32 = 0xD65532;
const YELLOW: u32 = 0xEAC282;
const GREEN: u32 = 0x68A490;
const GRAY: u32 = 0x808080;
const BLACK: u32 = 0x505050;
const LIGHT: u32 = 0xB1B1B1;
const PINK: u32 = 0xF4AF9F;
const BLUE: u32 = 0x4A7EBB;
const WHITE: u32 = 0xFF_FFFF;

/// `n` 個目（小さい値から）のアイコンの形。`at` は正方形の枠。
pub fn shapes(set: Set, n: u8, at: Box4) -> Vec<Shape> {
    let mut p = Pen {
        at,
        out: Vec::new(),
    };
    let three = [RED, YELLOW, GREEN][usize::from(n.min(2))];
    let four = [BLACK, RED, YELLOW, GREEN][usize::from(n.min(3))];
    // 矢印の向き（0 は上、1 は右、2 は下。間は斜め）
    let turn = |k: u8| 2.0 - f32::from(n.min(k - 1)) * 2.0 / f32::from(k - 1);
    match set.name() {
        "3Arrows" => p.arrow(turn(3), three),
        "3ArrowsGray" => p.arrow(turn(3), GRAY),
        "4Arrows" => {
            // 下・右下・右上・上
            let t = [2.0, 1.5, 0.5, 0.0][usize::from(n.min(3))];
            p.arrow(t, [RED, YELLOW, YELLOW, GREEN][usize::from(n.min(3))]);
        }
        "4ArrowsGray" => p.arrow([2.0, 1.5, 0.5, 0.0][usize::from(n.min(3))], GRAY),
        "5Arrows" => {
            let c = [RED, YELLOW, YELLOW, YELLOW, GREEN][usize::from(n.min(4))];
            p.arrow(turn(5), c);
        }
        "5ArrowsGray" => p.arrow(turn(5), GRAY),
        "3Flags" => {
            p.poly(&[(0.2, 0.08), (0.92, 0.36), (0.2, 0.64)], three);
            p.rect(0.12, 0.08, 0.24, 0.95, GRAY);
        }
        "3TrafficLights2" => {
            p.rect(0.04, 0.04, 0.96, 0.96, 0x404040);
            p.dot(0.5, 0.5, 0.33, three);
        }
        "3Signs" => match n {
            0 => p.poly(&[(0.5, 0.02), (0.98, 0.5), (0.5, 0.98), (0.02, 0.5)], RED),
            1 => p.poly(&[(0.5, 0.06), (0.98, 0.92), (0.02, 0.92)], YELLOW),
            _ => p.dot(0.5, 0.5, 0.46, GREEN),
        },
        "3Symbols" => {
            p.dot(0.5, 0.5, 0.47, three);
            match n {
                0 => p.cross(0.3, 0.12, WHITE),
                1 => p.mark(0.2, 0.09, WHITE),
                _ => p.check(0.62, 0.13, WHITE),
            }
        }
        "3Symbols2" => match n {
            0 => p.cross(0.1, 0.2, RED),
            1 => p.mark(0.06, 0.12, YELLOW),
            _ => p.check(1.0, 0.18, GREEN),
        },
        "4RedToBlack" => {
            let c = [BLACK, LIGHT, PINK, RED][usize::from(n.min(3))];
            p.dot(0.5, 0.5, 0.46, c);
        }
        "4TrafficLights" => p.dot(0.5, 0.5, 0.46, four),
        "4Rating" => p.signal(n + 1),
        "5Rating" => p.signal(n),
        "5Quarters" => p.pie(n),
        "3Stars" => p.star(n),
        "3Triangles" => match n {
            0 => p.poly(&[(0.05, 0.28), (0.95, 0.28), (0.5, 0.75)], RED),
            1 => p.rect(0.05, 0.38, 0.95, 0.62, YELLOW),
            _ => p.poly(&[(0.05, 0.72), (0.95, 0.72), (0.5, 0.25)], GREEN),
        },
        "5Boxes" => {
            for k in 0..4u8 {
                // 左下・右下・右上・左上の順に塗る
                let (x, y) =
                    [(0.06, 0.52), (0.52, 0.52), (0.52, 0.06), (0.06, 0.06)][usize::from(k)];
                let c = if k < n { BLUE } else { LIGHT };
                p.rect(x, y, x + 0.42, y + 0.42, c);
            }
        }
        _ => p.dot(0.5, 0.5, 0.46, three),
    }
    p.out
}

/// 1 × 1 の枠の中に描く。
struct Pen {
    at: Box4,
    out: Vec<Shape>,
}

impl Pen {
    fn xy(&self, x: f32, y: f32) -> (f32, f32) {
        let (l, t, r, b) = self.at;
        (l + (r - l) * x, t + (b - t) * y)
    }

    fn poly(&mut self, list: &[(f32, f32)], c: u32) {
        let list = list.iter().map(|&(x, y)| self.xy(x, y)).collect();
        self.out.push(Shape::Polygon(list, c));
    }

    fn rect(&mut self, l: f32, t: f32, r: f32, b: f32, c: u32) {
        let ((l, t), (r, b)) = (self.xy(l, t), self.xy(r, b));
        self.out.push(Shape::Rect((l, t, r, b), c));
    }

    fn dot(&mut self, x: f32, y: f32, r: f32, c: u32) {
        let r = r * (self.at.2 - self.at.0);
        let (x, y) = self.xy(x, y);
        self.out.push(Shape::Dot(x, y, r, c));
    }

    /// 矢印。`turn` は上から右回りの直角の数。
    fn arrow(&mut self, turn: f32, c: u32) {
        let (sin, cos) = (turn * std::f32::consts::FRAC_PI_2).sin_cos();
        let up = [
            (0.0, -0.46),
            (0.42, 0.0),
            (0.17, 0.0),
            (0.17, 0.44),
            (-0.17, 0.44),
            (-0.17, 0.0),
            (-0.42, 0.0),
        ];
        let list: Vec<(f32, f32)> = up
            .iter()
            .map(|(x, y)| (0.5 + x * cos - y * sin, 0.5 + x * sin + y * cos))
            .collect();
        self.poly(&list, c);
    }

    /// ×（`edge` は枠からの余白、`w` は線の太さ）。
    fn cross(&mut self, edge: f32, w: f32, c: u32) {
        let (a, b, h) = (edge, 1.0 - edge, w * 0.7);
        self.poly(&[(a, a + h), (a + h, a), (b, b - h), (b - h, b)], c);
        self.poly(&[(a, b - h), (b - h, a), (b, a + h), (a + h, b)], c);
    }

    /// ！
    fn mark(&mut self, top: f32, w: f32, c: u32) {
        self.rect(0.5 - w, top, 0.5 + w, 0.64, c);
        self.rect(0.5 - w, 0.72, 0.5 + w, 0.9 - top * 0.4, c);
    }

    /// ✓
    fn check(&mut self, size: f32, w: f32, c: u32) {
        let at = |x: f32, y: f32| (0.5 + (x - 0.5) * size, 0.5 + (y - 0.5) * size);
        let w = w / size;
        self.poly(
            &[
                at(0.02, 0.55),
                at(0.02 + w * 0.8, 0.55 - w * 0.8),
                at(0.36, 0.66),
                at(0.86, 0.1),
                at(0.98, 0.1 + w * 0.9),
                at(0.36, 0.94),
            ],
            c,
        );
    }

    /// 電波の強さの棒（4 本のうち `n` 本を塗る）。
    fn signal(&mut self, n: u8) {
        for k in 0..4u8 {
            let x = 0.04 + f32::from(k) * 0.24;
            let c = if k < n { BLUE } else { LIGHT };
            self.rect(x, 0.72 - f32::from(k) * 0.22, x + 0.2, 0.96, c);
        }
    }

    /// 白い丸を 4 分の 1 ずつ塗る。
    fn pie(&mut self, white: u8) {
        // 小さい値ほど白い
        let quarters = white.min(4);
        self.dot(0.5, 0.5, 0.46, BLACK);
        if quarters < 4 {
            self.dot(0.5, 0.5, 0.4, WHITE);
        }
        if (1..4).contains(&quarters) {
            let end = f32::from(quarters) * std::f32::consts::FRAC_PI_2;
            let mut list = vec![(0.5, 0.5)];
            for k in 0..=24u8 {
                let (s, c) = (end * f32::from(k) / 24.0).sin_cos();
                list.push((0.5 + 0.42 * s, 0.5 - 0.42 * c));
            }
            self.poly(&list, BLACK);
        }
    }

    fn star(&mut self, n: u8) {
        let point = |k: usize, r: f32| {
            let (s, c) = (k as f32 * std::f32::consts::PI / 5.0).sin_cos();
            let r = if k.is_multiple_of(2) { r } else { r * 0.4 };
            (0.5 + r * s, 0.53 - r * c)
        };
        let whole: Vec<(f32, f32)> = (0..10).map(|k| point(k, 0.5)).collect();
        if n >= 2 {
            self.poly(&whole, YELLOW);
            return;
        }
        self.poly(&whole, GRAY);
        let inner: Vec<(f32, f32)> = (0..10).map(|k| point(k, 0.38)).collect();
        self.poly(&inner, WHITE);
        if n == 1 {
            let half: Vec<(f32, f32)> = (5..=10).map(|k| point(k % 10, 0.5)).collect();
            self.poly(&half, YELLOW);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_every_icon_inside_its_box() {
        for s in Set::all() {
            assert_eq!(Set::from_name(s.name()), Some(s));
            for n in 0..s.count() {
                let list = shapes(s, n, (10.0, 20.0, 26.0, 36.0));
                assert!(!list.is_empty(), "{} {n}", s.name());
                for x in list {
                    let points = match x {
                        Shape::Polygon(p, _) => p,
                        Shape::Rect((l, t, r, b), _) => vec![(l, t), (r, b)],
                        Shape::Dot(x, y, r, _) => vec![(x - r, y - r), (x + r, y + r)],
                        _ => panic!(),
                    };
                    for (x, y) in points {
                        assert!((9.5..=26.5).contains(&x), "{} {n}: {x}", s.name());
                        assert!((19.5..=36.5).contains(&y), "{} {n}: {y}", s.name());
                    }
                }
            }
        }
    }
}

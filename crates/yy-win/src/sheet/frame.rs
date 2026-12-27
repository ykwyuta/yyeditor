//! 図の枠の計算（回転・反転・つまみ・大きさの変更）。長さは DIP、角度は時計回りの度。

use yy_sheet::shape::sideways;

/// 長方形（左・上・右・下）。
pub(super) type Box4 = (f32, f32, f32, f32);
pub(super) type P = (f32, f32);

/// 図の枠。大きさは、回す前のもの。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Frame {
    pub c: P,
    pub w: f32,
    pub h: f32,
    pub angle: f32,
    pub flip: (bool, bool),
}

/// つかんだ所の向き（左が -1・右が 1、上が -1・下が 1）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Grip(pub i8, pub i8);

pub(super) const GRIPS: [Grip; 8] = [
    Grip(-1, -1),
    Grip(1, -1),
    Grip(1, 1),
    Grip(-1, 1),
    Grip(0, -1),
    Grip(1, 0),
    Grip(0, 1),
    Grip(-1, 0),
];

/// 回すつまみの、上の辺からの距離。
const TURN: f32 = 22.0;

pub(super) fn rotate((x, y): P, angle: f32) -> P {
    let (s, c) = angle.to_radians().sin_cos();
    (x * c - y * s, x * s + y * c)
}

pub(super) fn sign(on: bool) -> f32 {
    if on { -1.0 } else { 1.0 }
}

impl Frame {
    /// セルに合わせた枠から（横倒しの図形は、縦横を入れ替えて置かれている）。
    pub fn of(b: Box4, angle: f32, flip: (bool, bool)) -> Frame {
        let (w, h) = (b.2 - b.0, b.3 - b.1);
        let (w, h) = if sideways(angle) { (h, w) } else { (w, h) };
        Frame {
            c: ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0),
            w,
            h,
            angle,
            flip,
        }
    }

    pub fn bounds(&self) -> Box4 {
        let (w, h) = if sideways(self.angle) {
            (self.h, self.w)
        } else {
            (self.w, self.h)
        };
        let (x, y) = self.c;
        (x - w / 2.0, y - h / 2.0, x + w / 2.0, y + h / 2.0)
    }

    /// 中心から見た点（回す前）の位置。
    pub fn at(&self, p: P) -> P {
        let (x, y) = rotate(p, self.angle);
        (self.c.0 + x, self.c.1 + y)
    }

    /// 位置を、中心から見た点（回す前）に。
    pub fn local(&self, p: P) -> P {
        rotate((p.0 - self.c.0, p.1 - self.c.1), -self.angle)
    }

    pub fn grip(&self, g: Grip) -> P {
        self.at((f32::from(g.0) * self.w / 2.0, f32::from(g.1) * self.h / 2.0))
    }

    pub fn outline(&self) -> Vec<P> {
        GRIPS[..4].iter().map(|g| self.grip(*g)).collect()
    }

    /// 回すつまみと、その線の始まり。
    pub fn turn_handle(&self) -> [P; 2] {
        [self.grip(Grip(0, -1)), self.at((0.0, -self.h / 2.0 - TURN))]
    }

    /// 線の両端（始め・終わり）。
    pub fn ends(&self) -> [P; 2] {
        let (x, y) = (
            self.w / 2.0 * sign(self.flip.0),
            self.h / 2.0 * sign(self.flip.1),
        );
        [self.at((-x, -y)), self.at((x, y))]
    }

    /// 両端から線の枠を作る（傾きの決まった線は、傾きを保つ）。
    pub fn of_ends([a, b]: [P; 2], angle: f32) -> Frame {
        let d = rotate((b.0 - a.0, b.1 - a.1), -angle);
        Frame {
            c: ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0),
            w: d.0.abs(),
            h: d.1.abs(),
            angle,
            flip: (d.0 < 0.0, d.1 < 0.0),
        }
    }

    pub fn shifted(mut self, d: P) -> Frame {
        self.c = (self.c.0 + d.0, self.c.1 + d.1);
        self
    }

    /// 大きさを `w` × `h` に（負なら裏返す）。`g` の向かいの辺を動かさない（`centre` なら中心）。
    pub fn sized(&self, g: Grip, (w, h): P, centre: bool) -> Frame {
        let d = if centre {
            (0.0, 0.0)
        } else {
            (
                (w - self.w) / 2.0 * f32::from(g.0),
                (h - self.h) / 2.0 * f32::from(g.1),
            )
        };
        Frame {
            c: self.at(d),
            w: w.abs(),
            h: h.abs(),
            flip: (self.flip.0 != (w < 0.0), self.flip.1 != (h < 0.0)),
            ..*self
        }
    }

    /// つまみ `g` を `d` だけ動かしたときの大きさ。`keep` なら、角のつまみで縦横の比を保つ。
    pub fn pulled(&self, g: Grip, d: P, keep: bool, centre: bool) -> P {
        let (dx, dy) = rotate(d, -self.angle);
        let k = if centre { 2.0 } else { 1.0 };
        let w = self.w + dx * f32::from(g.0) * k;
        let h = self.h + dy * f32::from(g.1) * k;
        let len = self.w * self.w + self.h * self.h;
        if keep && g.0 != 0 && g.1 != 0 && len > 0.0 {
            let t = (w * self.w + h * self.h) / len;
            return (self.w * t, self.h * t);
        }
        (w, h)
    }

    /// `old` の枠にあった点 `p` の、この枠での位置（つながった線の端を付いて行かせる）。
    pub fn follow(&self, old: &Frame, p: P) -> P {
        let (x, y) = old.local(p);
        let k = |v: f32, a: f32, b: f32| if a > 0.0 { v * b / a } else { v };
        self.at((
            k(x, old.w, self.w) * sign(old.flip.0 != self.flip.0),
            k(y, old.h, self.h) * sign(old.flip.1 != self.flip.1),
        ))
    }
}

/// `step` 度ごとの向きにそろえる。
pub(super) fn snapped(from: P, to: P, step: f32) -> P {
    let (x, y) = (to.0 - from.0, to.1 - from.1);
    let a = (y.atan2(x).to_degrees() / step).round() * step;
    let d = rotate((x, y), -a).0;
    let (x, y) = rotate((d, 0.0), a);
    (from.0 + x, from.1 + y)
}

/// 近い（つまみをつかめる）か。
pub(super) fn near(a: P, b: P) -> bool {
    (a.0 - b.0).abs().max((a.1 - b.1).abs()) <= 6.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: P, b: P) {
        assert!((a.0 - b.0).hypot(a.1 - b.1) < 0.01, "{a:?} {b:?}");
    }

    #[test]
    fn frames_round_trip_and_resize() {
        let b = (100.0, 50.0, 300.0, 150.0);
        for angle in [0.0, 30.0, 90.0, 200.0, 300.0] {
            let f = Frame::of(b, angle, (false, true));
            assert_eq!(f.bounds(), b);
            // 引いたつまみの向かいは動かない
            for g in GRIPS {
                let anchor = Grip(-g.0, -g.1);
                let to = f.sized(g, f.pulled(g, (9.0, -4.0), false, false), false);
                same(to.grip(anchor), f.grip(anchor));
                if g.0 != 0 && g.1 != 0 {
                    let p = f.grip(g);
                    same(to.grip(g), (p.0 + 9.0, p.1 - 4.0));
                }
                let to = f.sized(g, f.pulled(g, (9.0, -4.0), false, true), true);
                same(to.c, f.c);
            }
            same(f.local(f.at((3.0, 4.0))), (3.0, 4.0));
            let l = Frame::of_ends(f.ends(), angle);
            same(l.c, f.c);
            assert!((l.w - f.w).abs() < 0.01 && (l.h - f.h).abs() < 0.01);
            assert_eq!(l.flip, f.flip);
        }
        // 向かいの辺を越えたら裏返る
        let f = Frame::of(b, 0.0, (false, false));
        let to = f.sized(
            Grip(1, 0),
            f.pulled(Grip(1, 0), (-250.0, 0.0), false, false),
            false,
        );
        assert_eq!((to.w, to.flip, to.bounds().0), (50.0, (true, false), 50.0));
        // 比を保つ
        let (w, h) = f.pulled(Grip(1, 1), (40.0, 0.0), true, false);
        assert!((w / h - 2.0).abs() < 1e-4 && w > f.w);
    }

    #[test]
    fn joined_ends_follow() {
        let f = Frame::of((0.0, 0.0, 100.0, 40.0), 0.0, (false, false));
        let to = Frame::of((200.0, 100.0, 400.0, 140.0), 0.0, (false, false));
        same(to.follow(&f, (100.0, 20.0)), (400.0, 120.0));
        let turned = Frame { angle: 90.0, ..f };
        same(turned.follow(&f, (50.0, 0.0)), (70.0, 20.0));
        let flipped = Frame {
            flip: (true, false),
            ..f
        };
        same(flipped.follow(&f, (100.0, 10.0)), (0.0, 10.0));
        same(snapped((0.0, 0.0), (100.0, 9.0), 15.0), (100.0, 0.0));
        same(snapped((0.0, 0.0), (10.0, 10.0), 45.0), (10.0, 10.0));
    }
}

//! ドラッグ中だけ見せる配置ガイド。ほかの図形・用紙との端と中央の揃い、図形どうしの等しい間隔、
//! 同じ大きさを見つけて吸着し、その理由を線と両矢印で示す。
use crate::{editing::Handle, *};

/// 揃ったことを示す線。揃った図形の端から端まで引く。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub a: Point,
    pub b: Point,
}
/// 等しい間隔・同じ大きさを示す両矢印。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub a: Point,
    pub b: Point,
}
impl Span {
    pub fn length(&self) -> f64 {
        self.a.distance(self.b)
    }
}
/// 今の位置で成り立っている揃い方。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Guides {
    pub lines: Vec<Line>,
    pub spans: Vec<Span>,
}
impl Guides {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.spans.is_empty()
    }
}

/// 位置の計算の誤差として等しいとみなす差。
const SAME: f64 = 0.01;
/// 線を図形より外へ伸ばす長さ。
const OUT: f64 = 12.;

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    X,
    Y,
}
/// 向きによらず計算するための、向きに沿った範囲と、それに直交する範囲。
#[derive(Clone, Copy)]
struct Extent {
    lo: f64,
    hi: f64,
    /// 直交する向きの範囲
    from: f64,
    to: f64,
}
impl Extent {
    fn new(r: Rect, axis: Axis) -> Self {
        let (x, y) = ((r.x, r.x + r.w), (r.y, r.y + r.h));
        let (along, across) = if axis == Axis::X { (x, y) } else { (y, x) };
        Self {
            lo: along.0,
            hi: along.1,
            from: across.0,
            to: across.1,
        }
    }
    fn mid(self) -> f64 {
        (self.lo + self.hi) / 2.
    }
    fn size(self) -> f64 {
        self.hi - self.lo
    }
    /// 同じ行（列）に並んでいるか
    fn beside(self, other: Self) -> bool {
        self.from < other.to - SAME && other.from < self.to - SAME
    }
}
fn at(axis: Axis, along: f64, across: f64) -> Point {
    match axis {
        Axis::X => Point::new(along, across),
        Axis::Y => Point::new(across, along),
    }
}
/// いちばん近い候補までの差。
fn nearest(candidates: impl IntoIterator<Item = f64>, limit: f64) -> Option<f64> {
    (candidates.into_iter())
        .filter(|d| d.abs() <= limit)
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
}

/// 揃える相手。ドラッグの初めに 1 度だけ集める。
#[derive(Clone, Debug)]
pub struct Targets {
    rects: Vec<Rect>,
    page: Rect,
}
impl Targets {
    /// `moving`（容器なら中身も）を除き、`view` に見えている図形を相手にする。
    pub fn new(
        doc: &Document,
        moving: &[Id],
        view: Option<Rect>,
        allowed: impl Fn(Id) -> bool,
    ) -> Self {
        let moving: HashSet<Id> = doc.with_contents(moving).into_iter().collect();
        let seen = |r: &Rect| {
            view.is_none_or(|v| {
                r.x < v.x + v.w && v.x < r.x + r.w && r.y < v.y + v.h && v.y < r.y + r.h
            })
        };
        let rects = (doc.nodes.iter())
            .filter(|n| n.shape != Shape::Junction && !moving.contains(&n.id) && allowed(n.id))
            .map(|n| n.frame())
            .filter(seen)
            .collect();
        Self {
            rects,
            page: doc.page_bounds(),
        }
    }
    /// 動かす図形全体の枠。
    pub fn bounds(doc: &Document, moving: &[Id]) -> Option<Rect> {
        let ids: HashSet<Id> = doc.with_contents(moving).into_iter().collect();
        (doc.nodes.iter())
            .filter(|n| ids.contains(&n.id))
            .map(|n| n.frame())
            .reduce(Rect::union)
    }
    /// `bounds` を `raw` だけ動かすときの移動量。`tolerance` 以内に揃う位置があればそこへ吸着し、
    /// なければその向きは `grid`（方眼に合わせた移動量）にする。
    pub fn movement(
        &self,
        bounds: Rect,
        raw: Point,
        grid: Point,
        tolerance: f64,
    ) -> (Point, Guides) {
        let moved = |d: Point| Rect {
            x: bounds.x + d.x,
            y: bounds.y + d.y,
            ..bounds
        };
        let here = moved(raw);
        let snap = |axis| {
            let me = Extent::new(here, axis);
            let aligned = nearest(self.alignments(me, axis), tolerance);
            // 端の揃いと等間隔が同じくらい近ければ、分かりやすい端の揃いを選ぶ
            let spaced = nearest(self.spacings(me, axis), tolerance);
            match (aligned, spaced) {
                (Some(a), Some(s)) if s.abs() + SAME < a.abs() => Some(s),
                (None, spaced) => spaced,
                (aligned, _) => aligned,
            }
        };
        let delta = Point::new(
            snap(Axis::X).map_or(grid.x, |d| raw.x + d),
            snap(Axis::Y).map_or(grid.y, |d| raw.y + d),
        );
        let end = moved(delta);
        let mut guides = Guides::default();
        for axis in [Axis::X, Axis::Y] {
            let me = Extent::new(end, axis);
            self.lines(me, axis, [true, true, true], &mut guides);
            self.gaps(me, axis, &mut guides);
        }
        (delta, guides)
    }
    /// つまみ `handle` で大きさを変えるときの、吸着した位置。揃う相手がない向きは `grid` にする。
    pub fn resize_point(
        &self,
        original: Rect,
        handle: Handle,
        raw: Point,
        grid: Point,
        tolerance: f64,
    ) -> Point {
        let (dx, dy) = handle.direction();
        let snap = |axis, direction: i8, raw: f64, grid: f64| {
            if direction == 0 {
                return raw;
            }
            let me = Extent::new(original, axis);
            let others = || self.rects.iter().map(|r| Extent::new(*r, axis));
            let page = Extent::new(self.page, axis);
            let edges = (others().flat_map(|e| [e.lo, e.hi])).chain([page.lo, page.mid(), page.hi]);
            // ほかの図形と同じ幅・高さになる位置
            let sizes = others().map(|e| {
                if direction > 0 {
                    me.lo + e.size()
                } else {
                    me.hi - e.size()
                }
            });
            nearest(edges.chain(sizes).map(|v| v - raw), tolerance).map_or(grid, |d| raw + d)
        };
        Point::new(
            snap(Axis::X, dx, raw.x, grid.x),
            snap(Axis::Y, dy, raw.y, grid.y),
        )
    }
    /// 大きさを変えた後の枠 `now` で成り立っている揃い方。`gap` は大きさの矢印と図形の間隔。
    pub fn resized(&self, now: Rect, handle: Handle, gap: f64) -> Guides {
        let (dx, dy) = handle.direction();
        let mut guides = Guides::default();
        for (axis, direction) in [(Axis::X, dx), (Axis::Y, dy)] {
            if direction == 0 {
                continue;
            }
            let me = Extent::new(now, axis);
            self.lines(me, axis, [direction < 0, false, direction > 0], &mut guides);
            // 同じ大きさの図形のうち、近いものだけに印を付ける
            let center = now.center();
            let same = (self.rects.iter())
                .filter(|r| (Extent::new(**r, axis).size() - me.size()).abs() < SAME)
                .min_by(|a, b| {
                    (a.center().distance(center)).total_cmp(&b.center().distance(center))
                });
            if let Some(other) = same {
                for e in [me, Extent::new(*other, axis)] {
                    guides.spans.push(Span {
                        a: at(axis, e.lo, e.to + gap),
                        b: at(axis, e.hi, e.to + gap),
                    });
                }
            }
        }
        guides
    }
    /// 端どうし・中央どうしが揃うまでの差。
    fn alignments(&self, me: Extent, axis: Axis) -> impl Iterator<Item = f64> {
        (self.rects.iter()).chain([&self.page]).flat_map(move |r| {
            let e = Extent::new(*r, axis);
            [
                e.lo - me.lo,
                e.hi - me.lo,
                e.lo - me.hi,
                e.hi - me.hi,
                e.mid() - me.mid(),
            ]
        })
    }
    /// 同じ行（列）の、`me` と重ならない図形。始まりの順に並べる。
    fn row(&self, me: Extent, axis: Axis) -> Vec<Extent> {
        let mut row: Vec<Extent> = (self.rects.iter())
            .map(|r| Extent::new(*r, axis))
            .filter(|e| e.beside(me) && (e.hi <= me.mid() || e.lo >= me.mid()))
            .collect();
        row.sort_by(|a, b| a.lo.total_cmp(&b.lo));
        row
    }
    /// 並んだ図形の、間に `me` を挟まない隣どうし。
    fn pairs(row: &[Extent], me: Extent) -> impl Iterator<Item = (Extent, Extent)> {
        row.iter().filter_map(move |a| {
            let next = row.partition_point(|b| b.lo < a.hi + SAME);
            let b = row.get(next)?;
            (a.hi > me.mid() || b.lo < me.mid()).then_some((*a, *b))
        })
    }
    fn neighbours(row: &[Extent], me: Extent) -> (Option<Extent>, Option<Extent>) {
        let before = (row.iter().filter(|e| e.hi <= me.mid())).max_by(|a, b| a.hi.total_cmp(&b.hi));
        let after = row.iter().find(|e| e.lo >= me.mid());
        (before.copied(), after.copied())
    }
    /// 隣との間隔が、反対側の間隔・並んでいるほかの間隔と等しくなるまでの差。
    fn spacings(&self, me: Extent, axis: Axis) -> Vec<f64> {
        let row = self.row(me, axis);
        let (before, after) = Self::neighbours(&row, me);
        let mut out = vec![];
        if let (Some(a), Some(b)) = (before, after)
            && b.lo - a.hi > me.size()
        {
            out.push((a.hi + b.lo) / 2. - me.mid());
        }
        for (a, b) in Self::pairs(&row, me) {
            let gap = b.lo - a.hi;
            out.extend(before.map(|e| e.hi + gap - me.lo));
            out.extend(after.map(|e| e.lo - gap - me.hi));
        }
        out
    }
    /// 今の位置で揃っている線（`which` は始まり・中央・終わりを見るか）。
    fn lines(&self, me: Extent, axis: Axis, which: [bool; 3], out: &mut Guides) {
        let near = |a: f64, b: f64| (a - b).abs() < SAME;
        let find = |v: f64, middle: bool| {
            let mut range: Option<(f64, f64)> = None;
            for r in self.rects.iter().chain([&self.page]) {
                let e = Extent::new(*r, axis);
                let hit = if middle {
                    near(e.mid(), v)
                } else {
                    near(e.lo, v) || near(e.hi, v)
                };
                if hit {
                    let (from, to) = range.unwrap_or((me.from, me.to));
                    range = Some((from.min(e.from), to.max(e.to)));
                }
            }
            range.map(|(from, to)| Line {
                a: at(axis, v, from - OUT),
                b: at(axis, v, to + OUT),
            })
        };
        let lo = which[0].then(|| find(me.lo, false)).flatten();
        let hi = which[2].then(|| find(me.hi, false)).flatten();
        // 両端が揃っていれば中央の線は省く
        let mid = (which[1] && !(lo.is_some() && hi.is_some()))
            .then(|| find(me.mid(), true))
            .flatten();
        out.lines.extend([lo, mid, hi].into_iter().flatten());
    }
    /// 今の位置で隣との間隔と等しい間隔。
    fn gaps(&self, me: Extent, axis: Axis, out: &mut Guides) {
        let row = self.row(me, axis);
        let (before, after) = Self::neighbours(&row, me);
        let mine: Vec<(Extent, Extent)> = (before.map(|b| (b, me)).into_iter())
            .chain(after.map(|a| (me, a)))
            .filter(|(a, b)| b.lo - a.hi > SAME)
            .collect();
        let others: Vec<_> = Self::pairs(&row, me).collect();
        let gap = |p: &(Extent, Extent)| p.1.lo - p.0.hi;
        let same = |a: &(Extent, Extent), b: &(Extent, Extent)| (gap(a) - gap(b)).abs() < SAME;
        let mut shown: Vec<(Extent, Extent)> = vec![];
        for (i, pair) in mine.iter().enumerate() {
            let twin = mine
                .iter()
                .enumerate()
                .any(|(j, p)| i != j && same(p, pair));
            let matching: Vec<_> = others.iter().filter(|p| same(p, pair)).copied().collect();
            if twin || !matching.is_empty() {
                shown.push(*pair);
                for p in matching {
                    if !shown.iter().any(|s| s.0.hi == p.0.hi && s.1.lo == p.1.lo) {
                        shown.push(p);
                    }
                }
            }
        }
        for (a, b) in shown {
            // 向かい合っている部分の中ほどに矢印を置く
            let across = (a.from.max(b.from) + a.to.min(b.to)) / 2.;
            out.spans.push(Span {
                a: at(axis, a.hi, across),
                b: at(axis, b.lo, across),
            });
        }
    }
}

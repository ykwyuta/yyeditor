//! Stable port identifiers: 0..4 retain the original edge midpoints, 4..20 the
//! older fractional points (kept for existing documents). From 20 on, a port is
//! a point on a fixed document grid of [`SPACING`], so points have the same
//! spacing on objects of every size and line up between objects on the grid.
use crate::*;
/// Older fractional ports end here; ids from here on are grid ports.
pub const COUNT: u8 = 20;
/// The distance between grid ports, in document units.
pub const SPACING: f64 = 16.;
/// Grid ports keep this distance from the corners.
const MARGIN: f64 = 4.;
pub fn edge(id: u8) -> u8 {
    if id < 4 {
        id
    } else if id < COUNT {
        ((id - 4) / 4).min(3)
    } else {
        (id - COUNT) % 4
    }
}
/// The span of a displayed edge along its own axis: (start, end, middle).
fn span(r: Rect, side: u8) -> (f64, f64) {
    if side % 2 == 0 {
        (r.x, r.x + r.w)
    } else {
        (r.y, r.y + r.h)
    }
}
/// Grid positions on an edge, in document coordinates along the edge.
fn grid(r: Rect, side: u8) -> impl Iterator<Item = f64> {
    let (a, b) = span(r, side);
    let margin = MARGIN.min((b - a) / 4.);
    let first = ((a + margin) / SPACING).ceil() * SPACING;
    let last = b - margin;
    (0..=((u8::MAX - COUNT) / 4) as usize)
        .map(move |i| first + i as f64 * SPACING)
        .take_while(move |p| *p <= last + 1e-9)
}
/// Ports offered for new connections: equally spaced grid points on each edge.
/// A grid point at the middle of an edge uses the old midpoint id, and an edge
/// too short for a grid point offers its midpoint.
pub fn ids(n: &Node) -> Vec<u8> {
    if n.shape == Shape::Junction {
        return vec![0];
    }
    let mut ids = vec![];
    for side in 0..4u8 {
        let (a, b) = span(n.rect, side);
        let mid = (a + b) / 2.;
        let before = ids.len();
        for (i, p) in grid(n.rect, side).enumerate() {
            ids.push(if (p - mid).abs() < 1e-6 {
                side
            } else {
                COUNT + 4 * i as u8 + side
            });
        }
        if ids.len() == before {
            ids.push(side);
        }
    }
    ids
}
pub fn count(node: &Node) -> u8 {
    ids(node).len() as u8
}
/// The outline as seen, in the node's 0..100 coordinates (flips applied).
fn outline(n: &Node) -> Vec<Vec<Point>> {
    if let Some(g) = shapes::node_geometry(n) {
        return g.outline.contours().to_vec();
    }
    let ellipse = |cy: f64, ry: f64, from: f64, to: f64| -> Vec<Point> {
        (0..=48)
            .map(|i| {
                let a = from + (to - from) * i as f64 / 48.;
                Point::new(50. + 50. * a.cos(), cy + ry * a.sin())
            })
            .collect()
    };
    let mut c = match n.shape {
        Shape::Ellipse => vec![ellipse(50., 50., 0., std::f64::consts::TAU)],
        Shape::Diamond => vec![vec![
            Point::new(50., 0.),
            Point::new(100., 50.),
            Point::new(50., 100.),
            Point::new(0., 50.),
            Point::new(50., 0.),
        ]],
        Shape::Triangle => vec![vec![
            Point::new(50., 0.),
            Point::new(100., 100.),
            Point::new(0., 100.),
            Point::new(50., 0.),
        ]],
        Shape::Cylinder => {
            let ry = (n.rect.h / 6.).min(n.rect.w / 4.) / n.rect.h * 100.;
            let pi = std::f64::consts::PI;
            let mut top = ellipse(ry, ry, pi, 2. * pi);
            top.extend(ellipse(100. - ry, ry, 0., pi));
            top.push(top[0]);
            vec![top]
        }
        _ => vec![vec![
            Point::new(0., 0.),
            Point::new(100., 0.),
            Point::new(100., 100.),
            Point::new(0., 100.),
            Point::new(0., 0.),
        ]],
    };
    if n.flip_h || n.flip_v {
        for p in c.iter_mut().flatten() {
            if n.flip_h {
                p.x = 100. - p.x;
            }
            if n.flip_v {
                p.y = 100. - p.y;
            }
        }
    }
    c
}
/// The first outline point met when moving inward from the displayed edge
/// `side` along the line through `along` (local 0..100 coordinate).
fn project(n: &Node, side: u8, along: f64) -> Option<Point> {
    let mut best: Option<f64> = None;
    for contour in outline(n) {
        for s in contour.windows(2) {
            let (a, b) = (s[0], s[1]);
            // Horizontal edges intersect vertical lines x = along; vertical edges y = along.
            let (pa, pb, qa, qb) = if side % 2 == 0 {
                (a.x, b.x, a.y, b.y)
            } else {
                (a.y, b.y, a.x, b.x)
            };
            if (pa - along) * (pb - along) > 0. || (pa - pb).abs() < 1e-12 {
                continue;
            }
            let q = qa + (qb - qa) * (along - pa) / (pb - pa);
            let better = match best {
                None => true,
                Some(old) => {
                    if side == 0 || side == 3 {
                        q < old
                    } else {
                        q > old
                    }
                }
            };
            if better {
                best = Some(q);
            }
        }
    }
    best.map(|q| {
        let local = if side % 2 == 0 {
            Point::new(along, q)
        } else {
            Point::new(q, along)
        };
        Point::new(
            n.rect.x + n.rect.w * local.x / 100.,
            n.rect.y + n.rect.h * local.y / 100.,
        )
    })
}
/// The point of a grid port.
fn grid_point(n: &Node, id: u8) -> Point {
    let side = (id - COUNT) % 4;
    let index = ((id - COUNT) / 4) as usize;
    let r = n.rect;
    let (a, b) = span(r, side);
    let margin = MARGIN.min((b - a) / 4.);
    let first = ((a + margin) / SPACING).ceil() * SPACING;
    let p = (first + index as f64 * SPACING).clamp(a, b);
    let along = (p - a) / (b - a).max(1e-9) * 100.;
    project(n, side, along).unwrap_or(match side {
        0 => Point::new(p, r.y),
        1 => Point::new(r.x + r.w, p),
        2 => Point::new(p, r.y + r.h),
        _ => Point::new(r.x, p),
    })
}
/// The id of the same older port on the shape before a flip (ids below [`COUNT`]).
fn mirror(id: u8, h: bool, v: bool) -> u8 {
    if id < 4 {
        return match id {
            1 | 3 if h => 4 - id,
            0 | 2 if v => 2 - id,
            _ => id,
        };
    }
    let (mut side, mut k) = ((id - 4) / 4, (id - 4) % 4);
    if h {
        if side % 2 == 1 {
            side = 4 - side;
        } else {
            k = 3 - k;
        }
    }
    if v {
        if side % 2 == 0 {
            side = 2 - side;
        } else {
            k = 3 - k;
        }
    }
    4 + side * 4 + k
}
/// 回転を含めて、接続点が向く辺（0 上・1 右・2 下・3 左）。斜めの図形は近いほうにする。
pub fn facing(n: &Node, id: u8) -> u8 {
    let turns = (n.style.rotation / 90.).round().rem_euclid(4.) as u8;
    (edge(id) + turns) % 4
}
/// 辺の外向きの単位ベクトル。
pub fn direction(side: u8) -> Point {
    match side {
        0 => Point::new(0., -1.),
        1 => Point::new(1., 0.),
        2 => Point::new(0., 1.),
        _ => Point::new(-1., 0.),
    }
}
/// 接続点の位置（文書の座標、回転を含む）。
pub fn point(n: &Node, id: u8) -> Point {
    n.turned(local_point(n, id))
}
/// 接続点の位置（回転する前の座標）。
pub fn local_point(n: &Node, id: u8) -> Point {
    if n.shape == Shape::Junction {
        return n.rect.center();
    }
    if id >= COUNT {
        return grid_point(n, id);
    }
    let t = if id < 4 {
        0.5
    } else {
        [1. / 6., 1. / 3., 2. / 3., 5. / 6.][((id - 4) % 4) as usize]
    };
    if n.tail.is_some()
        && shapes::is_callout(n.shape)
        && let Some(geometry) = shapes::node_geometry(n)
    {
        let p = geometry.port(edge(id), t);
        return Point::new(
            n.rect.x + n.rect.w * p.x / 100.,
            n.rect.y + n.rect.h * p.y / 100.,
        );
    }
    let p = point_on(n.shape, n.rect, mirror(id, n.flip_h, n.flip_v));
    let c = n.rect.center();
    Point::new(
        if n.flip_h { 2. * c.x - p.x } else { p.x },
        if n.flip_v { 2. * c.y - p.y } else { p.y },
    )
}
pub fn point_on(shape: Shape, r: Rect, id: u8) -> Point {
    if shape == Shape::Junction {
        return r.center();
    }
    let side = edge(id);
    let t = if id < 4 {
        0.5
    } else {
        [1. / 6., 1. / 3., 2. / 3., 5. / 6.][((id - 4) % 4) as usize]
    };
    if let Some(geometry) = shapes::geometry(shape) {
        let p = geometry.port(side, t);
        return Point::new(r.x + r.w * p.x / 100., r.y + r.h * p.y / 100.);
    }
    let mut p = match side {
        0 => Point::new(r.x + r.w * t, r.y),
        1 => Point::new(r.x + r.w, r.y + r.h * t),
        2 => Point::new(r.x + r.w * t, r.y + r.h),
        _ => Point::new(r.x, r.y + r.h * t),
    };
    if id < 4 {
        return p;
    } // Old documents keep precisely the same endpoints.
    let cx = r.x + r.w / 2.;
    let cy = r.y + r.h / 2.;
    match shape {
        Shape::Ellipse => {
            let inset = (1. - (t * 2. - 1.).powi(2)).sqrt();
            match side {
                0 => p.y = cy - r.h / 2. * inset,
                1 => p.x = cx + r.w / 2. * inset,
                2 => p.y = cy + r.h / 2. * inset,
                _ => p.x = cx - r.w / 2. * inset,
            }
        }
        Shape::Diamond | Shape::Triangle => {
            let dx = (p.x - cx) / (r.w / 2.);
            let dy = (p.y - cy) / (r.h / 2.);
            let divisor = if shape == Shape::Diamond {
                dx.abs() + dy.abs()
            } else {
                (2. * dx.abs() - dy).max(dy)
            };
            p = Point::new(cx + dx / divisor * r.w / 2., cy + dy / divisor * r.h / 2.);
        }
        Shape::Cylinder if side == 0 || side == 2 => {
            let ry = (r.h / 6.).min(r.w / 4.);
            let inset = (1. - (t * 2. - 1.).powi(2)).sqrt();
            p.y = if side == 0 {
                r.y + ry - ry * inset
            } else {
                r.y + r.h - ry + ry * inset
            };
        }
        _ => {}
    }
    p
}
pub fn exit(n: &Node, id: u8) -> Point {
    let mut p = point(n, id);
    if n.shape == Shape::Junction {
        return p;
    }
    let rect = n.frame();
    match facing(n, id) {
        0 => p.y = rect.y - 16.,
        1 => p.x = rect.x + rect.w + 16.,
        2 => p.y = rect.y + rect.h + 16.,
        _ => p.x = rect.x - 16.,
    };
    p
}
pub fn exit_on(shape: Shape, rect: Rect, id: u8) -> Point {
    let mut p = point_on(shape, rect, id);
    if shape == Shape::Junction {
        return p;
    }
    match edge(id) {
        0 => p.y = rect.y - 16.,
        1 => p.x = rect.x + rect.w + 16.,
        2 => p.y = rect.y + rect.h + 16.,
        _ => p.x = rect.x - 16.,
    };
    p
}
impl Document {
    pub fn nearest_port(&self, p: Point, tolerance: f64) -> Option<Endpoint> {
        let mut best = None;
        let mut distance = tolerance;
        let folded = self.folded_away();
        for n in self
            .nodes
            .iter()
            .rev()
            .filter(|n| n.rect.expand(tolerance).contains(n.unturned(p)))
            .filter(|n| !folded.contains_key(&n.id))
        {
            for side in ids(n) {
                let d = point(n, side).distance(p);
                if d < distance || best.is_none() && d <= distance {
                    distance = d;
                    best = Some(Endpoint::Attached { node: n.id, side });
                }
            }
        }
        best
    }
    pub fn attach_near(&self, p: Point, tolerance: f64) -> Endpoint {
        if let Some(e) = self.nearest_port(p, tolerance) {
            return e;
        }
        let folded = self.folded_away();
        if let Some(n) = self
            .nodes
            .iter()
            .rev()
            .find(|n| n.rect.contains(n.unturned(p)) && !folded.contains_key(&n.id))
        {
            let side = ids(n)
                .into_iter()
                .min_by(|a, b| {
                    point(n, *a)
                        .distance(p)
                        .total_cmp(&point(n, *b).distance(p))
                })
                .unwrap_or(0);
            Endpoint::Attached { node: n.id, side }
        } else {
            Endpoint::Free(self.snap_point(p))
        }
    }
}

use crate::*;

pub fn route(doc: &Document, c: &Connector) -> Vec<Point> {
    crate::router::Router::new(doc).route(c).points
}
/// Tangency points for a quadratic rounded bend; adjacent corners share at most half an edge.
pub fn rounded_corner(path: &[Point], index: usize, radius: f64) -> Option<(Point, Point)> {
    if radius <= 0. || index == 0 || index + 1 >= path.len() {
        return None;
    }
    let a = path[index - 1];
    let b = path[index];
    let c = path[index + 1];
    let incoming = b.distance(a);
    let outgoing = b.distance(c);
    if incoming < 0.01 || outgoing < 0.01 || cross(sub(b, a), sub(c, b)).abs() < 1e-6 {
        return None;
    }
    let r = radius.min(incoming / 2.).min(outgoing / 2.);
    Some((
        Point::new(
            b.x + (a.x - b.x) * r / incoming,
            b.y + (a.y - b.y) * r / incoming,
        ),
        Point::new(
            b.x + (c.x - b.x) * r / outgoing,
            b.y + (c.y - b.y) * r / outgoing,
        ),
    ))
}
pub fn rounded_points(path: &[Point], radius: f64) -> Vec<Point> {
    let Some(first) = path.first() else {
        return vec![];
    };
    let mut out = vec![*first];
    for i in 1..path.len() {
        if let Some((a, b)) = rounded_corner(path, i, radius) {
            out.push(a);
            let corner = path[i];
            for step in 1..=12 {
                let t = step as f64 / 12.;
                let s = 1. - t;
                out.push(Point::new(
                    s * s * a.x + 2. * s * t * corner.x + t * t * b.x,
                    s * s * a.y + 2. * s * t * corner.y + t * t * b.y,
                ));
            }
        } else {
            out.push(path[i]);
        }
    }
    out
}
fn cross(a: Point, b: Point) -> f64 {
    a.x * b.y - a.y * b.x
}
fn sub(a: Point, b: Point) -> Point {
    Point::new(a.x - b.x, a.y - b.y)
}
/// Proper interior crossing only. Shared endpoints, bends and collinear overlaps do not jump.
pub fn intersection(a: Point, b: Point, c: Point, d: Point) -> Option<Point> {
    let r = sub(b, a);
    let s = sub(d, c);
    let den = cross(r, s);
    if den.abs() < 1e-8 {
        return None;
    }
    let t = cross(sub(c, a), s) / den;
    let u = cross(sub(c, a), r) / den;
    if !(1e-6..1. - 1e-6).contains(&t) || !(1e-6..1. - 1e-6).contains(&u) {
        return None;
    }
    Some(Point::new(a.x + t * r.x, a.y + t * r.y))
}
pub fn distance_to_segment(p: Point, a: Point, b: Point) -> f64 {
    let ab = sub(b, a);
    let l = ab.x * ab.x + ab.y * ab.y;
    if l < 1e-8 {
        return p.distance(a);
    }
    let t = (((p.x - a.x) * ab.x + (p.y - a.y) * ab.y) / l).clamp(0., 1.);
    p.distance(Point::new(a.x + ab.x * t, a.y + ab.y * t))
}
/// 制御点を順に通る滑らかな曲線を折れ線で近似する。端の向き（`start`: 出る向き、
/// `end`: 入る向き）があれば、図形の辺に垂直に出入りする。
pub fn curve(controls: &[Point], start: Option<Point>, end: Option<Point>) -> Vec<Point> {
    if controls.len() < 2 {
        return controls.to_vec();
    }
    sample_curve(&curve_segments(controls, start, end))
}
/// 曲線を、点を順に通る 3 次ベジェ（始点・制御点 2 つ・終点）の列にする。
pub fn curve_segments(
    controls: &[Point],
    start: Option<Point>,
    end: Option<Point>,
) -> Vec<[Point; 4]> {
    let n = controls.len();
    if n < 2 {
        return vec![];
    }
    let sub = |a: Point, b: Point| Point::new(a.x - b.x, a.y - b.y);
    let scale = |a: Point, k: f64| Point::new(a.x * k, a.y * k);
    let tangents: Vec<Point> = (0..n)
        .map(|i| {
            if i == 0 {
                let d = controls[0].distance(controls[1]);
                start.map_or_else(|| sub(controls[1], controls[0]), |s| scale(s, d * 1.5))
            } else if i == n - 1 {
                let d = controls[n - 2].distance(controls[n - 1]);
                end.map_or_else(
                    || sub(controls[n - 1], controls[n - 2]),
                    |e| scale(e, d * 1.5),
                )
            } else {
                scale(sub(controls[i + 1], controls[i - 1]), 0.5)
            }
        })
        .collect();
    (0..n - 1)
        .map(|i| {
            let (p0, p3) = (controls[i], controls[i + 1]);
            let p1 = Point::new(p0.x + tangents[i].x / 3., p0.y + tangents[i].y / 3.);
            let p2 = Point::new(p3.x - tangents[i + 1].x / 3., p3.y - tangents[i + 1].y / 3.);
            [p0, p1, p2, p3]
        })
        .collect()
}
/// 両端だけを通り、途中の点へ引かれて曲がるなめらかな線（draw.io の曲線と同じ形）。
pub fn pulled_segments(controls: &[Point]) -> Vec<[Point; 4]> {
    let n = controls.len();
    if n < 2 {
        return vec![];
    }
    let mix = |a: Point, b: Point, t: f64| Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
    let mut from = controls[0];
    (1..n.max(3) - 1)
        .map(|i| {
            // 2 次ベジェを 3 次に直す
            let q = controls[i];
            let to = if i + 2 < n {
                mix(q, controls[i + 1], 0.5)
            } else {
                controls[n - 1]
            };
            let segment = [from, mix(from, q, 2. / 3.), mix(to, q, 2. / 3.), to];
            from = to;
            segment
        })
        .collect()
}
/// `pulled_segments` に渡した点。
pub fn pulled_controls(segments: &[[Point; 4]]) -> Vec<Point> {
    let mut out: Vec<Point> = segments.first().map(|s| s[0]).into_iter().collect();
    for [a, b, _, _] in segments {
        out.push(Point::new(a.x + (b.x - a.x) * 1.5, a.y + (b.y - a.y) * 1.5));
    }
    out.extend(segments.last().map(|s| s[3]));
    out.dedup_by(|a, b| a.distance(*b) < 1e-6);
    out
}
/// ベジェの列を折れ線にする（当たり判定・交差・矢印の向き・draw.io に使う）。
pub fn sample_curve(segments: &[[Point; 4]]) -> Vec<Point> {
    let Some(first) = segments.first() else {
        return vec![];
    };
    let mut out = vec![first[0]];
    for &[p0, p1, p2, p3] in segments {
        let steps = ((p0.distance(p3) / 6.).ceil() as usize).clamp(4, 32);
        for k in 1..=steps {
            let t = k as f64 / steps as f64;
            let u = 1. - t;
            let (a, b, c, d) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
            out.push(Point::new(
                a * p0.x + b * p1.x + c * p2.x + d * p3.x,
                a * p0.y + b * p1.y + c * p2.y + d * p3.y,
            ));
        }
    }
    out
}
/// 経路のうち `p` にいちばん近い点の、経路に沿った割合と、経路の長さ。
pub fn nearest_on(points: &[Point], p: Point) -> Option<(f64, f64)> {
    let mut length = 0.;
    let mut best = (f64::INFINITY, 0.);
    for s in points.windows(2) {
        let (dx, dy) = (s[1].x - s[0].x, s[1].y - s[0].y);
        let l = dx.hypot(dy);
        if l > 0. {
            let t = (((p.x - s[0].x) * dx + (p.y - s[0].y) * dy) / (l * l)).clamp(0., 1.);
            let d = p.distance(Point::new(s[0].x + dx * t, s[0].y + dy * t));
            if d < best.0 {
                best = (d, length + l * t);
            }
        }
        length += l;
    }
    if length > 0. {
        Some((best.1 / length, length))
    } else {
        None
    }
}
/// 折れ線の長さの割合 `t` の位置から、線に垂直に `shift` 離れた点。
pub fn along(points: &[Point], t: f64, shift: f64) -> Point {
    let total: f64 = points.windows(2).map(|w| w[0].distance(w[1])).sum();
    let mut rest = total * t.clamp(0., 1.);
    let last = points.len().saturating_sub(2);
    for (i, w) in points.windows(2).enumerate() {
        let l = w[0].distance(w[1]);
        if l > 0. && (l >= rest || i == last) {
            let (dx, dy) = ((w[1].x - w[0].x) / l, (w[1].y - w[0].y) / l);
            return Point::new(
                w[0].x + dx * rest + dy * shift,
                w[0].y + dy * rest - dx * shift,
            );
        }
        rest -= l;
    }
    points.last().copied().unwrap_or_default()
}
/// 折れ線の両端を、線に沿って `start`・`end` だけ縮める。点の数は変えない。
pub fn trimmed(points: &[Point], start: f64, end: f64) -> Vec<Point> {
    let cut = |points: &mut [Point], amount: f64| {
        let total: f64 = points.windows(2).map(|w| w[0].distance(w[1])).sum();
        // 短い線でも向きが残るだけは残す
        let mut rest = amount.min(total - 0.1);
        for i in 0..points.len().saturating_sub(1) {
            if rest <= 0. {
                break;
            }
            let l = points[i].distance(points[i + 1]);
            let next = points[i + 1];
            let p = if l > rest {
                Point::new(
                    points[i].x + (next.x - points[i].x) * rest / l,
                    points[i].y + (next.y - points[i].y) * rest / l,
                )
            } else {
                next
            };
            points[..=i].fill(p);
            rest -= l;
        }
    };
    let mut out = points.to_vec();
    cut(&mut out, start);
    out.reverse();
    cut(&mut out, end);
    out.reverse();
    out
}
/// 折れ線を横に `d` だけずらした折れ線（進む向きの左が正）。
pub fn parallel(points: &[Point], d: f64) -> Vec<Point> {
    let mut points = points.to_vec();
    points.dedup_by(|a, b| a.distance(*b) < 1e-6);
    let normal = |a: Point, b: Point| {
        let l = a.distance(b);
        Point::new((b.y - a.y) / l, -(b.x - a.x) / l)
    };
    (0..points.len())
        .map(|i| {
            let before = (i > 0).then(|| normal(points[i - 1], points[i]));
            let after = (i + 1 < points.len()).then(|| normal(points[i], points[i + 1]));
            let (a, b) = match (before, after) {
                (Some(a), Some(b)) => (a, b),
                (Some(a), None) | (None, Some(a)) => (a, a),
                (None, None) => return points[i],
            };
            // 角は 2 つの辺をずらした線の交点（折り返しに近い角は伸ばしすぎない）
            let k = d / (1. + a.x * b.x + a.y * b.y).max(0.25);
            Point::new(points[i].x + (a.x + b.x) * k, points[i].y + (a.y + b.y) * k)
        })
        .collect()
}
pub fn hit(doc: &Document, p: Point, tolerance: f64) -> Option<Id> {
    hit_where(doc, p, tolerance, |_| true)
}
/// `allowed` が真の図形・線だけから、見えているいちばん手前のものを選ぶ（非表示のレイヤーは除く）。
pub fn hit_where(
    doc: &Document,
    p: Point,
    tolerance: f64,
    allowed: impl Fn(Id) -> bool,
) -> Option<Id> {
    let shown = doc.shown();
    let doc = &*shown;
    // 描く順と同じく、手前のレイヤーから選ぶ。同じレイヤーでは線が図形の上にある
    let node = doc
        .node_order()
        .into_iter()
        .rev()
        .map(|i| &doc.nodes[i])
        .filter(|n| allowed(n.id))
        .find(|n| {
            let p = n.unturned(p);
            // 図形の外に置いた文字も図形の一部として選べる
            let outside = !n.label.is_empty() && label::outside(n);
            if outside && label::node_label_rect(n).expand(tolerance / 2.).contains(p) {
                return true;
            }
            shapes::visual_rect(n).expand(tolerance / 2.).contains(p)
                && (n.shape != Shape::Frame || !n.rect.expand(-tolerance).contains(p))
                && shapes::node_geometry(n).is_none_or(|g| {
                    (!n.label.is_empty() && g.text_rect(n.rect).contains(p))
                        || g.contains(Point::new(
                            (p.x - n.rect.x) / n.rect.w * 100.,
                            (p.y - n.rect.y) / n.rect.h * 100.,
                        ))
                        || g.near_outline(n.rect, p, tolerance / 2.)
                })
        });
    let node_rank = node.map(|n| doc.layer_rank(n.layer));
    let router = crate::router::Router::new(doc);
    let line = doc
        .connector_order()
        .into_iter()
        .rev()
        .map(|i| &doc.connectors[i])
        .filter(|c| allowed(c.id) && node_rank.is_none_or(|r| doc.layer_rank(c.layer) >= r))
        .find(|c| {
            let route = router.route(c).points;
            LineTarget::new(doc, c, route).hit(p, tolerance)
        });
    line.map(|c| c.id).or(node.map(|n| n.id))
}
/// 位置で選べる線。
pub(crate) struct LineTarget {
    pub id: Id,
    pub route: Vec<Point>,
    /// 角の丸みを折れ線にした、描くとおりの線。
    drawn: Vec<Point>,
    labels: Vec<Rect>,
    half: f64,
    jump: f64,
}
impl LineTarget {
    pub fn new(doc: &Document, c: &Connector, route: Vec<Point>) -> Self {
        Self {
            id: c.id,
            drawn: rounded_points(&route, c.corner_radius),
            labels: label::placed_rects(c, &route),
            half: c.style.wide.as_ref().map_or(0., |w| w.width / 2.),
            jump: if doc.jumps { doc.jump_radius } else { 0. },
            route,
        }
    }
    pub fn hit(&self, p: Point, tolerance: f64) -> bool {
        let reach = tolerance.max(self.half) + self.jump;
        self.labels.iter().any(|r| r.contains(p))
            || (self.drawn.windows(2)).any(|s| distance_to_segment(p, s[0], s[1]) <= reach)
    }
}

/// Index segment bounds, then choose exactly one bridge at each crossing.
pub fn connector_paths(doc: &Document) -> Vec<String> {
    let routes: Vec<_> = crate::router::Router::new(doc)
        .all()
        .into_iter()
        .map(|r| r.points)
        .collect();
    connector_paths_for(doc, &routes)
}
#[derive(Clone, Copy, Debug)]
struct Segment {
    owner: usize,
    index: usize,
    a: Point,
    b: Point,
}
type Crossings = std::collections::BTreeMap<(i64, i64), Vec<(Segment, Point)>>;
fn crossings(segments: &[Segment]) -> Crossings {
    use std::collections::{HashMap, HashSet};
    let mut crossings = Crossings::new();
    let mut tiles = HashMap::<(i32, i32), Vec<usize>>::new();
    let mut large = vec![];
    let mut candidates = HashSet::new();
    for (i, s) in segments.iter().enumerate() {
        let (x0, x1) = (
            (s.a.x.min(s.b.x) / 256.).floor() as i32,
            (s.a.x.max(s.b.x) / 256.).floor() as i32,
        );
        let (y0, y1) = (
            (s.a.y.min(s.b.y) / 256.).floor() as i32,
            (s.a.y.max(s.b.y) / 256.).floor() as i32,
        );
        let is_large =
            (i64::from(x1) - i64::from(x0) + 1) * (i64::from(y1) - i64::from(y0) + 1) > 64;
        candidates.clear();
        if is_large {
            candidates.extend(0..i);
        } else {
            candidates.extend(large.iter().copied());
            for x in x0..=x1 {
                for y in y0..=y1 {
                    if let Some(ids) = tiles.get(&(x, y)) {
                        candidates.extend(ids.iter().copied());
                    }
                }
            }
        }
        for &j in &candidates {
            let t = segments[j];
            if s.owner == t.owner
                || s.a.x.min(s.b.x) > t.a.x.max(t.b.x)
                || t.a.x.min(t.b.x) > s.a.x.max(s.b.x)
                || s.a.y.min(s.b.y) > t.a.y.max(t.b.y)
                || t.a.y.min(t.b.y) > s.a.y.max(s.b.y)
            {
                continue;
            }
            if let Some(p) = intersection(s.a, s.b, t.a, t.b) {
                let bucket = crossings
                    .entry(((p.x * 1e5).round() as i64, (p.y * 1e5).round() as i64))
                    .or_default();
                bucket.push((*s, p));
                bucket.push((t, p));
            }
        }
        if is_large {
            large.push(i);
        } else {
            for x in x0..=x1 {
                for y in y0..=y1 {
                    tiles.entry((x, y)).or_default().push(i);
                }
            }
        }
    }
    crossings
}
pub fn connector_paths_for(doc: &Document, routes: &[Vec<Point>]) -> Vec<String> {
    paths(doc, routes, &[])
}
/// 経路から線の SVG パスを作る。曲線は、交差のアーチがなければベジェのまま書く
/// （折れ線より短く、拡大しても滑らか）。
pub fn route_paths(doc: &Document, routes: &[crate::router::Route]) -> Vec<String> {
    let points: Vec<_> = routes.iter().map(|r| r.points.clone()).collect();
    let curves: Vec<_> = routes.iter().map(|r| r.curve.as_slice()).collect();
    paths(doc, &points, &curves)
}
fn paths(doc: &Document, routes: &[Vec<Point>], curves: &[&[[Point; 4]]]) -> Vec<String> {
    let bridges = bridges(doc, routes);
    routes
        .iter()
        .enumerate()
        .map(|(index, path)| {
            path_with(
                doc,
                index,
                path,
                curves.get(index).copied().unwrap_or(&[]),
                &bridges,
            )
        })
        .collect()
}
/// 交差でアーチを描く位置（線の番号・区間の番号 → 区間の始点からの距離）。
pub type Bridges = std::collections::HashMap<(usize, usize), Vec<f64>>;
/// どの線のどの区間に、交差のアーチを描くか。
pub fn bridges(doc: &Document, routes: &[Vec<Point>]) -> Bridges {
    let crossings = if doc.jumps && doc.connectors.iter().any(|c| c.jump != Jump::Never) {
        let segments: Vec<_> = routes
            .iter()
            .enumerate()
            .flat_map(|(owner, r)| {
                r.windows(2).enumerate().map(move |(index, p)| Segment {
                    owner,
                    index,
                    a: p[0],
                    b: p[1],
                })
            })
            .collect();
        crossings(&segments)
    } else {
        Crossings::new()
    };
    let mut bridges = Bridges::new();
    for participants in crossings.values() {
        let winner = participants
            .iter()
            .map(|(s, _)| s.owner)
            .filter(|i| doc.connectors[*i].jump != Jump::Never)
            .max_by_key(|i| (doc.connectors[*i].jump == Jump::Always, *i));
        if let Some(winner) = winner {
            for (s, p) in participants {
                if s.owner == winner {
                    bridges
                        .entry((s.owner, s.index))
                        .or_default()
                        .push(s.a.distance(*p));
                }
            }
        }
    }
    bridges
}
/// 線 1 本の SVG パス。曲線は、アーチがなければベジェのまま書く（折れ線より短く、
/// 拡大しても滑らか）。
pub fn path_with(
    doc: &Document,
    index: usize,
    points: &[Point],
    curve: &[[Point; 4]],
    bridges: &Bridges,
) -> String {
    if !curve.is_empty() && (0..points.len()).all(|s| !bridges.contains_key(&(index, s))) {
        bezier_path(curve)
    } else {
        build_path(doc, index, points, bridges)
    }
}
fn bezier_path(curve: &[[Point; 4]]) -> String {
    use std::fmt::Write;
    let mut out = format!("M {} {}", curve[0][0].x, curve[0][0].y);
    for [_, a, b, c] in curve {
        let _ = write!(out, " C {} {}, {} {}, {} {}", a.x, a.y, b.x, b.y, c.x, c.y);
    }
    out
}
pub fn connector_path(doc: &Document, index: usize) -> String {
    connector_paths(doc).get(index).cloned().unwrap_or_default()
}
fn build_path(
    doc: &Document,
    index: usize,
    path: &[Point],
    bridges: &std::collections::HashMap<(usize, usize), Vec<f64>>,
) -> String {
    let c = &doc.connectors[index];
    let Some(first) = path.first() else {
        return String::new();
    };
    let mut out = format!("M {} {}", first.x, first.y);
    for (segment_index, segment) in path.windows(2).enumerate() {
        let a = segment[0];
        let b = segment[1];
        let len = a.distance(b);
        if len < 0.01 {
            continue;
        }
        let ux = (b.x - a.x) / len;
        let uy = (b.y - a.y) / len;
        let start_trim = rounded_corner(path, segment_index, c.corner_radius)
            .map_or(0., |(_, exit)| a.distance(exit));
        let corner = rounded_corner(path, segment_index + 1, c.corner_radius);
        let end_trim = corner.map_or(0., |(entry, _)| entry.distance(b));
        let mut jumps = bridges
            .get(&(index, segment_index))
            .cloned()
            .unwrap_or_default();
        jumps.sort_by(f64::total_cmp);
        jumps.dedup_by(|a, b| (*a - *b).abs() < 0.1);
        for (i, &t) in jumps.iter().enumerate() {
            let prev = if i == 0 { 0. } else { jumps[i - 1] };
            let next = if i + 1 == jumps.len() {
                len
            } else {
                jumps[i + 1]
            };
            let r = doc
                .jump_radius
                .min((t - prev) / 2.)
                .min((next - t) / 2.)
                .min(
                    t - start_trim
                        - if segment_index == 0 && c.arrow_start {
                            9. + c.width
                        } else {
                            1.
                        },
                )
                .min(
                    len - t
                        - end_trim
                        - if segment_index + 2 == path.len() && c.arrow_end {
                            9. + c.width
                        } else {
                            1.
                        },
                );
            if r < 1. {
                continue;
            }
            let p = Point::new(a.x + ux * (t - r), a.y + uy * (t - r));
            let q = Point::new(a.x + ux * (t + r), a.y + uy * (t + r));
            let nx = uy;
            let ny = -ux;
            out.push_str(&format!(
                " L {} {} C {} {}, {} {}, {} {}",
                p.x,
                p.y,
                p.x + nx * r * 1.3333,
                p.y + ny * r * 1.3333,
                q.x + nx * r * 1.3333,
                q.y + ny * r * 1.3333,
                q.x,
                q.y
            ));
        }
        if let Some((entry, exit)) = corner {
            out.push_str(&format!(
                " L {} {} Q {} {}, {} {}",
                entry.x, entry.y, b.x, b.y, exit.x, exit.y
            ));
        } else {
            out.push_str(&format!(" L {} {}", b.x, b.y));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tiled_crossings_match_all_pairs_for_short_long_and_diagonal_segments() {
        let mut segments = vec![];
        let mut seed = 71u64;
        let mut coordinate = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((seed >> 32) % 8000) as f64 - 4000.
        };
        for i in 0..320 {
            let a = Point::new(coordinate(), coordinate());
            let mut b = Point::new(coordinate(), coordinate());
            if i % 3 == 0 {
                b.x = a.x;
            }
            if i % 3 == 1 {
                b.y = a.y;
            }
            if i % 17 == 0 {
                b.x += 40000.;
            }
            segments.push(Segment {
                owner: i / 2,
                index: i % 2,
                a,
                b,
            });
        }
        // Tile boundaries, zero length, endpoint touches, and negative coordinates.
        for (a, b) in [
            (Point::new(-256., -512.), Point::new(-256., 512.)),
            (Point::new(-512., 256.), Point::new(512., 256.)),
            (Point::new(0., 0.), Point::new(0., 0.)),
            (Point::new(-256., 256.), Point::new(-128., 384.)),
        ] {
            segments.push(Segment {
                owner: segments.len(),
                index: 0,
                a,
                b,
            });
        }
        let mut expected = Crossings::new();
        for (i, s) in segments.iter().enumerate() {
            for t in &segments[..i] {
                if s.owner == t.owner {
                    continue;
                }
                if let Some(p) = intersection(s.a, s.b, t.a, t.b) {
                    let bucket = expected
                        .entry(((p.x * 1e5).round() as i64, (p.y * 1e5).round() as i64))
                        .or_default();
                    bucket.extend([(*s, p), (*t, p)]);
                }
            }
        }
        let normalized = |crossings: Crossings| {
            crossings
                .into_iter()
                .map(|(key, values)| {
                    let mut owners: Vec<_> = values
                        .into_iter()
                        .map(|(s, _)| (s.owner, s.index))
                        .collect();
                    owners.sort_unstable();
                    (key, owners)
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        assert_eq!(normalized(crossings(&segments)), normalized(expected));
    }
}

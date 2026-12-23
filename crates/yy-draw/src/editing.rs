use crate::*;
pub type Guide = (Point, Point);
/// Capture only the selected geometry once, then apply absolute drag deltas in O(selection).
pub struct MoveSelection {
    nodes: Vec<(usize, Id, Rect)>,
    connectors: Vec<(usize, Connector)>,
}
impl MoveSelection {
    pub fn new(doc: &Document, ids: &[Id]) -> Self {
        let ids = doc.movable(ids);
        Self {
            nodes: (doc.nodes.iter().enumerate())
                .filter(|(_, n)| ids.contains(&n.id))
                .map(|(i, n)| (i, n.id, n.rect))
                .collect(),
            connectors: (doc.connectors.iter().enumerate())
                .filter(|(_, c)| ids.contains(&c.id))
                .map(|(i, c)| (i, c.clone()))
                .collect(),
        }
    }
    pub fn apply(&self, doc: &mut Document, delta: Point) {
        for &(index, id, rect) in &self.nodes {
            let index = if doc.nodes.get(index).is_some_and(|n| n.id == id) {
                Some(index)
            } else {
                doc.nodes.iter().position(|n| n.id == id)
            };
            if let Some(index) = index {
                let n = &mut doc.nodes[index];
                n.rect = rect;
                n.rect.x += delta.x;
                n.rect.y += delta.y;
            }
        }
        for (index, original) in &self.connectors {
            let index = if doc
                .connectors
                .get(*index)
                .is_some_and(|c| c.id == original.id)
            {
                Some(*index)
            } else {
                doc.connectors.iter().position(|c| c.id == original.id)
            };
            if let Some(index) = index {
                let c = &mut doc.connectors[index];
                c.clone_from(original);
                c.shift(delta.x, delta.y);
            }
        }
    }
}
pub fn align(doc: &Document, ids: &[Id], delta: Point, tolerance: f64) -> (Point, Vec<Guide>) {
    let ids: HashSet<_> = doc.with_contents(ids).into_iter().collect();
    let selected = doc.nodes.iter().filter(|n| ids.contains(&n.id));
    let bounds = selected.map(|n| n.frame()).reduce(Rect::union);
    let Some(mut bounds) = bounds else {
        return (delta, vec![]);
    };
    bounds.x += delta.x;
    bounds.y += delta.y;
    let xs = [bounds.x, bounds.x + bounds.w / 2., bounds.x + bounds.w];
    let ys = [bounds.y, bounds.y + bounds.h / 2., bounds.y + bounds.h];
    let mut dx = tolerance;
    let mut dy = tolerance;
    let mut gx = None;
    let mut gy = None;
    for n in doc.nodes.iter().filter(|n| !ids.contains(&n.id)) {
        let r = n.frame();
        for target in [r.x, r.x + r.w / 2., r.x + r.w] {
            for x in xs {
                let d = target - x;
                if d.abs() < dx.abs() {
                    dx = d;
                    gx = Some((
                        Point::new(target, r.y.min(bounds.y) - 12.),
                        Point::new(target, (r.y + r.h).max(bounds.y + bounds.h) + 12.),
                    ));
                }
            }
        }
        for target in [r.y, r.y + r.h / 2., r.y + r.h] {
            for y in ys {
                let d = target - y;
                if d.abs() < dy.abs() {
                    dy = d;
                    gy = Some((
                        Point::new(r.x.min(bounds.x) - 12., target),
                        Point::new((r.x + r.w).max(bounds.x + bounds.w) + 12., target),
                    ));
                }
            }
        }
    }
    (
        Point::new(
            delta.x + if gx.is_some() { dx } else { 0. },
            delta.y + if gy.is_some() { dy } else { 0. },
        ),
        gx.into_iter().chain(gy).collect(),
    )
}
fn projected(p: Point, a: Point, b: Point) -> Point {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx * dx + dy * dy;
    if len < 1e-12 {
        return a;
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len).clamp(0., 1.);
    Point::new(a.x + dx * t, a.y + dy * t)
}
pub fn add_waypoint(doc: &mut Document, id: Id, p: Point) -> Result<usize> {
    let c = doc
        .connectors
        .iter()
        .find(|c| c.id == id)
        .ok_or("線が選択されていません")?;
    if c.waypoints.len() >= 1000 {
        return Err("途中点は 1000 個までです".into());
    }
    let route = geometry::route(doc, c);
    let along = |p: Point| {
        let mut distance = 0.;
        let mut best = (f64::INFINITY, 0., p);
        for s in route.windows(2) {
            let q = projected(p, s[0], s[1]);
            let d = p.distance(q);
            if d < best.0 {
                best = (d, distance + s[0].distance(q), q);
            }
            distance += s[0].distance(s[1]);
        }
        best
    };
    let hit = along(p);
    let index = c
        .waypoints
        .iter()
        .position(|w| along(*w).1 > hit.1)
        .unwrap_or(c.waypoints.len());
    let p = doc.snap_point(hit.2);
    doc.connectors
        .iter_mut()
        .find(|c| c.id == id)
        .unwrap()
        .waypoints
        .insert(index, p);
    Ok(index)
}
pub fn remove_waypoint(doc: &mut Document, id: Id, p: Point, tolerance: f64) -> bool {
    let Some(c) = doc.connectors.iter_mut().find(|c| c.id == id) else {
        return false;
    };
    let index = c
        .waypoints
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.distance(p).total_cmp(&b.distance(p)))
        .filter(|(_, v)| v.distance(p) < tolerance)
        .map(|(i, _)| i);
    if let Some(i) = index {
        c.waypoints.remove(i);
        true
    } else {
        false
    }
}
/// 区間をつかむハンドル（区間番号と中点）。短すぎる区間には出さない。
pub fn segment_handles(doc: &Document, c: &Connector) -> Vec<(usize, Point)> {
    if c.curved {
        // 曲線は制御点の折れ線の区間ごとに、曲線上の中ほどの点に出す
        let controls = curve_controls(doc, c);
        let route = router::Router::new(doc).route(c).points;
        return controls
            .windows(2)
            .enumerate()
            .filter(|(_, s)| s[0].distance(s[1]) >= 16.)
            .map(|(i, s)| {
                let mid = Point::new((s[0].x + s[1].x) / 2., (s[0].y + s[1].y) / 2.);
                let on = route
                    .iter()
                    .copied()
                    .min_by(|a, b| a.distance(mid).total_cmp(&b.distance(mid)))
                    .unwrap_or(mid);
                (i, on)
            })
            .collect();
    }
    let route = router::Router::new(doc).route(c).points;
    route
        .windows(2)
        .enumerate()
        .filter(|(_, s)| s[0].distance(s[1]) >= 16.)
        .map(|(i, s)| {
            (
                i,
                Point::new((s[0].x + s[1].x) / 2., (s[0].y + s[1].y) / 2.),
            )
        })
        .collect()
}
/// 曲線が通る点（両端と途中点）。
fn curve_controls(doc: &Document, c: &Connector) -> Vec<Point> {
    let mut points = vec![doc.line_end(c, false)];
    points.extend(&c.waypoints);
    points.push(doc.line_end(c, true));
    points
}
fn tidy(points: &mut Vec<Point>) {
    points.dedup_by(|a, b| a.distance(*b) < 1e-6);
    let mut i = 1;
    while i + 1 < points.len() {
        let (a, b, c) = (points[i - 1], points[i], points[i + 1]);
        let cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
        let forward = (b.x - a.x) * (c.x - b.x) + (b.y - a.y) * (c.y - b.y) >= 0.;
        if cross.abs() < 1e-6 && forward {
            points.remove(i);
        } else {
            i += 1;
        }
    }
}
/// 区間 `segment` をつかんで `to` へ動かしたときの途中点（`before` の経路から求める）。
///
/// 直交線は区間を垂直な向きへ平行移動し、前後の区間の長さを変える。端の区間は図形から
/// 出る短い区間を残して段差を作る。直線は区間の上に折れ点を足して `to` へ動かす。
pub fn drag_segment(before: &Document, id: Id, segment: usize, to: Point) -> Option<Vec<Point>> {
    let c = before.connectors.iter().find(|c| c.id == id)?;
    let route = if c.curved {
        curve_controls(before, c)
    } else {
        router::Router::new(before).route(c).points
    };
    if segment + 1 >= route.len() {
        return None;
    }
    let (p, q) = (route[segment], route[segment + 1]);
    let horizontal = (p.y - q.y).abs() < 1e-6;
    let vertical = (p.x - q.x).abs() < 1e-6;
    let mut points = route.clone();
    if c.curved || !c.orthogonal || horizontal == vertical {
        points.insert(segment + 1, to);
    } else {
        let shift = |a: Point| {
            if horizontal {
                Point::new(a.x, to.y)
            } else {
                Point::new(to.x, a.y)
            }
        };
        let last = route.len() - 1;
        // 端の区間では、図形から出る向きを保つ短い区間を残す
        let stub = |from: Point, toward: Point| {
            let l = from.distance(toward);
            let t = if l > 0. { (16_f64).min(l / 2.) / l } else { 0. };
            Point::new(
                from.x + (toward.x - from.x) * t,
                from.y + (toward.y - from.y) * t,
            )
        };
        let mut moved = vec![];
        if segment == 0 {
            let e = stub(p, q);
            moved.extend([p, e, shift(e)]);
        } else {
            moved.extend(&route[..segment]);
            moved.push(shift(p));
        }
        if segment + 1 == last {
            let e = stub(q, p);
            moved.extend([shift(e), e, q]);
        } else {
            moved.push(shift(q));
            moved.extend(&route[segment + 2..]);
        }
        points = moved;
    }
    tidy(&mut points);
    if points.len() < 2 || points.len() > 1002 {
        return None;
    }
    Some(points[1..points.len() - 1].to_vec())
}
pub fn junction(doc: &mut Document, p: Point, tolerance: f64) -> Id {
    let routes = router::Router::new(doc).all();
    let mut center = doc.snap_point(p);
    if let Some(q) = routes
        .iter()
        .flat_map(|r| r.points.windows(2))
        .map(|s| projected(p, s[0], s[1]))
        .filter(|q| q.distance(p) < tolerance)
        .min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)))
    {
        center = q;
    }
    let id = doc.add_node(Shape::Junction, center, None);
    let node = doc.nodes.last_mut().unwrap();
    node.rect.x = center.x - 4.;
    node.rect.y = center.y - 4.;
    let original = doc.connectors.len();
    for (i, route) in routes.into_iter().enumerate().take(original) {
        if let Some(segment) = route.points.windows(2).position(|s| {
            geometry::distance_to_segment(center, s[0], s[1]) < 0.01
                && center.distance(route.points[0]) > 1.
                && center.distance(*route.points.last().unwrap()) > 1.
        }) {
            let mut after = doc.connectors[i].clone();
            after.id = doc.id();
            after.attach(false, Endpoint::Attached { node: id, side: 0 });
            after.waypoints = route.points[segment + 1..route.points.len() - 1].to_vec();
            after.arrow_start = false;
            after.label.clear();
            let before = &mut doc.connectors[i];
            before.attach(true, Endpoint::Attached { node: id, side: 0 });
            before.waypoints = route.points[1..segment + 1].to_vec();
            before.arrow_end = false;
            // 端に寄せた文字は、近いほうの線に残す
            after.style.label_place = None;
            after.style.labels.retain(|l| l.place.at > 0.);
            before.style.labels.retain(|l| l.place.at <= 0.);
            doc.connectors.push(after);
        }
    }
    id
}

/// 回転のつまみの位置（回転する前の座標）。
pub fn rotation_handle(r: Rect) -> Point {
    Point::new(r.x + r.w / 2., r.y - 22.)
}
/// 回転のつまみを `p`（文書の座標）へ動かしたときの角度。`step` があればその倍数にそろえる。
pub fn rotation_to(n: &Node, p: Point, step: Option<f64>) -> f64 {
    let c = n.rect.center();
    let angle = (p.x - c.x).atan2(c.y - p.y).to_degrees();
    let angle = match step {
        Some(step) => (angle / step).round() * step,
        None => (angle * 10.).round() / 10.,
    };
    style::normalize_angle(angle)
}

/// サイズ変更のつまみ（四隅と各辺の中央）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}
impl Handle {
    pub const ALL: [Handle; 8] = [
        Handle::TopLeft,
        Handle::Top,
        Handle::TopRight,
        Handle::Right,
        Handle::BottomRight,
        Handle::Bottom,
        Handle::BottomLeft,
        Handle::Left,
    ];
    /// 横・縦の向き（-1 は左・上の辺、1 は右・下の辺、0 は動かさない）。
    pub fn direction(self) -> (i8, i8) {
        match self {
            Handle::TopLeft => (-1, -1),
            Handle::Top => (0, -1),
            Handle::TopRight => (1, -1),
            Handle::Right => (1, 0),
            Handle::BottomRight => (1, 1),
            Handle::Bottom => (0, 1),
            Handle::BottomLeft => (-1, 1),
            Handle::Left => (-1, 0),
        }
    }
    pub fn point(self, r: Rect) -> Point {
        let (dx, dy) = self.direction();
        Point::new(
            r.x + r.w * (f64::from(dx) + 1.) / 2.,
            r.y + r.h * (f64::from(dy) + 1.) / 2.,
        )
    }
    /// `p` から `tolerance` 以内のつまみ（いちばん近いもの）。
    pub fn hit(r: Rect, p: Point, tolerance: f64) -> Option<Handle> {
        Handle::ALL
            .into_iter()
            .map(|h| (h, h.point(r).distance(p)))
            .filter(|(_, d)| *d <= tolerance)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(h, _)| h)
    }
    /// つまみを `p` へ動かしたときの枠。反対側の辺・角は動かさない。`keep_ratio` なら
    /// 元の縦横比を保つ。幅・高さは `min` より小さくしない。
    pub fn resize(self, original: Rect, p: Point, keep_ratio: bool, min: f64) -> Rect {
        let (dx, dy) = self.direction();
        let (mut left, mut top) = (original.x, original.y);
        let (mut right, mut bottom) = (original.x + original.w, original.y + original.h);
        match dx {
            -1 => left = p.x.min(right - min),
            1 => right = p.x.max(left + min),
            _ => {}
        }
        match dy {
            -1 => top = p.y.min(bottom - min),
            1 => bottom = p.y.max(top + min),
            _ => {}
        }
        let mut r = Rect {
            x: left,
            y: top,
            w: right - left,
            h: bottom - top,
        };
        if keep_ratio && original.w > 0. && original.h > 0. {
            let ratio = original.w / original.h;
            let (w, h) = match (dx, dy) {
                // 辺のつまみ: 動かした向きに合わせ、もう一方は中央を保つ
                (0, _) => (r.h * ratio, r.h),
                (_, 0) => (r.w, r.w / ratio),
                // 角: 大きく動かしたほうに合わせる
                _ if r.w / original.w >= r.h / original.h => (r.w, r.w / ratio),
                _ => (r.h * ratio, r.h),
            };
            let (w, h) = if w < min || h < min {
                let k = (min / w).max(min / h);
                (w * k, h * k)
            } else {
                (w, h)
            };
            r.x = match dx {
                -1 => right - w,
                1 => left,
                _ => original.x + (original.w - w) / 2.,
            };
            r.y = match dy {
                -1 => bottom - h,
                1 => top,
                _ => original.y + (original.h - h) / 2.,
            };
            r.w = w;
            r.h = h;
        }
        r
    }
}
impl Document {
    /// 選んだ図形・グループを左右（`horizontal`）または上下に反転する。
    /// 図形はそれぞれの場所で向きだけを変え、グループはメンバーの配置も入れ替える。
    /// 文字は反転しない。つないだ接続線は、図形の同じ場所につないだままにする。
    pub fn flip(&mut self, ids: &[Id], horizontal: bool) {
        self.flip_in(ids, horizontal, None);
    }
    /// `flip` と同じ。`scope` はグループの編集中のグループ。
    pub fn flip_in(&mut self, ids: &[Id], horizontal: bool, scope: Option<Id>) {
        let units = self.layout_units_in(ids, scope);
        let mut moved = HashSet::new();
        let mut olds = vec![];
        for u in units.iter().filter(|u| !u.locked) {
            let c = u.bounds.center();
            let mirror = |p: Point| {
                if horizontal {
                    Point::new(2. * c.x - p.x, p.y)
                } else {
                    Point::new(p.x, 2. * c.y - p.y)
                }
            };
            for &i in &u.nodes {
                let id = self.nodes[i].id;
                moved.insert(id);
                // 接続点の位置を、反転したあとの図形の上で探し直すために覚える
                for c in &self.connectors {
                    for (start, e) in [(true, c.start), (false, c.end)] {
                        if let Endpoint::Attached { node, .. } = e
                            && node == id
                        {
                            olds.push((c.id, start, mirror(self.line_end(c, !start))));
                        }
                    }
                }
            }
            for &i in &u.nodes {
                let n = &mut self.nodes[i];
                let r = n.rect;
                if horizontal {
                    n.rect.x = 2. * c.x - r.x - r.w;
                    n.flip_h = !n.flip_h;
                } else {
                    n.rect.y = 2. * c.y - r.y - r.h;
                    n.flip_v = !n.flip_v;
                }
                n.style.rotation = style::normalize_angle(-n.style.rotation);
            }
            for &i in &u.connectors {
                let con = &mut self.connectors[i];
                for e in [&mut con.start, &mut con.end] {
                    if let Endpoint::Free(p) = e {
                        *p = mirror(*p);
                    }
                }
                for p in &mut con.waypoints {
                    *p = mirror(*p);
                }
            }
        }
        for (id, start, p) in olds {
            let Some(index) = self.connectors.iter().position(|c| c.id == id) else {
                continue;
            };
            let e = if start {
                self.connectors[index].start
            } else {
                self.connectors[index].end
            };
            let Endpoint::Attached { node, .. } = e else {
                continue;
            };
            let Some(n) = self.node(node).filter(|n| moved.contains(&n.id)) else {
                continue;
            };
            let side = ports::ids(n)
                .into_iter()
                .chain(0..ports::COUNT)
                .min_by(|a, b| {
                    ports::point(n, *a)
                        .distance(p)
                        .total_cmp(&ports::point(n, *b).distance(p))
                })
                .unwrap_or(0);
            let e = Endpoint::Attached { node, side };
            let (r, q) = (n.rect, n.unturned(p));
            let ratio = Point::new((q.x - r.x) / r.w, (q.y - r.y) / r.h);
            let c = &mut self.connectors[index];
            let pinned = c.style.pins[usize::from(!start)].is_some();
            c.attach(!start, e);
            c.style.pins[usize::from(!start)] = pinned.then_some((side, ratio));
        }
    }
}

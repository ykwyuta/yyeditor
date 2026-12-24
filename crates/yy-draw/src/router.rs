//! Deterministic orthogonal routing with bounded A* fallback.
use crate::*;
use std::collections::{BinaryHeap, HashMap, HashSet};
pub struct Router<'a> {
    doc: &'a Document,
    index: Index,
}
/// 線につながる線をたどる深さの上限。
pub const MAX_CHAIN: usize = 32;
/// An owned geometry snapshot; labels, icon assets and pages are never cloned.
pub struct Index {
    nodes: HashMap<Id, Node>,
    /// ほかの線がつながる線と、そこからたどれる線。
    lines: HashMap<Id, Connector>,
    /// `lines` の経路。
    paths: HashMap<Id, Vec<Point>>,
    obstacles: Vec<Rect>,
    tiles: HashMap<(i32, i32), Vec<usize>>,
    large: Vec<usize>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub points: Vec<Point>,
    pub resolved: bool,
    /// 曲線の線のベジェ（`points` はこれを折れ線にしたもの）。曲線でなければ空。
    pub curve: Vec<[Point; 4]>,
}
impl<'a> Router<'a> {
    pub fn new(doc: &'a Document) -> Self {
        Self {
            doc,
            index: Index::new(doc),
        }
    }
    pub fn route(&self, c: &Connector) -> Route {
        self.index.route(c)
    }
    pub fn all(&self) -> Vec<Route> {
        self.doc.connectors.iter().map(|c| self.route(c)).collect()
    }
}
impl Index {
    pub fn new(doc: &Document) -> Self {
        let mut index = Self::nodes_only(doc);
        index.lines = carriers(doc);
        for line in index.lines.keys().copied().collect::<Vec<_>>() {
            index.trace_line(line, MAX_CHAIN + 1);
        }
        index
    }
    /// 線につながる端のない線だけを求めるときの索引。
    fn nodes_only(doc: &Document) -> Self {
        let obstacles = doc
            .nodes
            .iter()
            .filter(|n| !matches!(n.shape, Shape::Text | Shape::Frame | Shape::Junction))
            .map(|n| n.frame().expand(8.))
            .collect::<Vec<_>>();
        let mut tiles: HashMap<_, Vec<_>> = HashMap::new();
        let mut large = vec![];
        for (i, r) in obstacles.iter().enumerate() {
            let (x0, y0, x1, y1) = tile_range(*r);
            if i64::from(x1 - x0 + 1) * i64::from(y1 - y0 + 1) > 1000 {
                large.push(i);
                continue;
            }
            for x in x0..=x1 {
                for y in y0..=y1 {
                    tiles.entry((x, y)).or_default().push(i);
                }
            }
        }
        Self {
            nodes: doc.nodes.iter().map(|n| (n.id, port_frame(n))).collect(),
            lines: HashMap::new(),
            paths: HashMap::new(),
            obstacles,
            tiles,
            large,
        }
    }
    /// 線 `line` の、割合 `at` の位置。
    pub fn on_line(&self, line: Id, at: f64) -> Point {
        (self.paths.get(&line)).map_or(Point::default(), |p| crate::geometry::along(p, at, 0.))
    }
    /// 線の経路を、相手の線から順に決める。
    fn trace_line(&mut self, line: Id, depth: usize) {
        if depth == 0 || self.paths.contains_key(&line) {
            return;
        }
        if let Some(c) = self.lines.get(&line).cloned() {
            for target in rests(&c) {
                self.trace_line(target, depth - 1);
            }
            let points = self.route(&c).points;
            self.paths.insert(line, points);
        }
    }
    pub fn endpoint(&self, c: &Connector, end: bool) -> Point {
        match if end { c.end } else { c.start } {
            Endpoint::Free(p) => p,
            Endpoint::Attached { node, side } => self
                .nodes
                .get(&node)
                .map(|n| c.end_on(n, end, side))
                .unwrap_or_default(),
            Endpoint::OnLine { line, at } => self.on_line(line, at),
        }
    }
    fn nearby(&self, r: Rect) -> Vec<Rect> {
        let (x0, y0, x1, y1) = tile_range(r);
        if i64::from(x1 - x0 + 1) * i64::from(y1 - y0 + 1) > 5000 {
            return self
                .obstacles
                .iter()
                .copied()
                .filter(|o| overlap(*o, r))
                .collect();
        }
        let mut ids: HashSet<_> = self.large.iter().copied().collect();
        for x in x0..=x1 {
            for y in y0..=y1 {
                if let Some(v) = self.tiles.get(&(x, y)) {
                    ids.extend(v.iter().copied());
                }
            }
        }
        let mut ids = ids.into_iter().collect::<Vec<_>>();
        ids.sort_unstable();
        ids.into_iter()
            .map(|i| self.obstacles[i])
            .filter(|o| overlap(*o, r))
            .collect()
    }
    /// 接続点から図形の外へ向かう向き（単位ベクトル）。
    fn outward(&self, e: Endpoint) -> Option<Point> {
        let Endpoint::Attached { node, side } = e else {
            return None;
        };
        let n = self.nodes.get(&node)?;
        if n.shape == Shape::Junction {
            return None;
        }
        if n.style.rotation != 0. {
            return Some(ports::direction(ports::facing(n, side)));
        }
        // 接続点にいちばん近い辺の外向き
        let p = ports::point(n, side);
        let r = n.rect;
        [
            ((p.y - r.y).abs(), Point::new(0., -1.)),
            ((r.x + r.w - p.x).abs(), Point::new(1., 0.)),
            ((r.y + r.h - p.y).abs(), Point::new(0., 1.)),
            ((p.x - r.x).abs(), Point::new(-1., 0.)),
        ]
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, d)| d)
    }
    pub fn route(&self, c: &Connector) -> Route {
        self.traced(c, &mut vec![])
    }
    /// 経路と、経路を探すときに見た範囲（この範囲に重なる障害物だけが経路に効く）。
    fn traced(&self, c: &Connector, areas: &mut Vec<Rect>) -> Route {
        let a = self.endpoint(c, false);
        let b = self.endpoint(c, true);
        if c.curved && c.style.pull {
            let path = if c.orthogonal {
                self.orthogonal(c, (a, b), areas)
            } else {
                straight(c, a, b)
            };
            let curve = crate::geometry::pulled_segments(&path.points);
            return Route {
                points: if curve.is_empty() {
                    path.points
                } else {
                    crate::geometry::sample_curve(&curve)
                },
                curve,
                ..path
            };
        }
        if c.curved {
            let mut controls = vec![a];
            controls.extend(&c.waypoints);
            controls.push(b);
            controls.dedup_by(|a, b| a.distance(*b) < 1e-6);
            let into = self.outward(c.end).map(|d| Point::new(-d.x, -d.y));
            let curve = crate::geometry::curve_segments(&controls, self.outward(c.start), into);
            return Route {
                points: if curve.is_empty() {
                    controls
                } else {
                    crate::geometry::sample_curve(&curve)
                },
                resolved: true,
                curve,
            };
        }
        if !c.orthogonal {
            return straight(c, a, b);
        }
        self.orthogonal(c, (a, b), areas)
    }
    fn orthogonal(&self, c: &Connector, (a, b): (Point, Point), areas: &mut Vec<Rect>) -> Route {
        if c.style.pull
            && let Some(mut points) = plain_path(
                (a, self.outward(c.start)),
                (b, self.outward(c.end)),
                &c.waypoints,
            )
        {
            simplify(&mut points);
            return Route {
                points,
                resolved: true,
                curve: vec![],
            };
        }
        let stub = |e: Endpoint, p: Point| match e {
            Endpoint::Attached { node, side }
                if self
                    .nodes
                    .get(&node)
                    .is_some_and(|n| n.shape != Shape::Junction) =>
            {
                let n = &self.nodes[&node];
                let mut out = ports::exit(n, side);
                // 辺に沿った位置は、線の端に合わせる
                if ports::facing(n, side) % 2 == 0 {
                    out.x = p.x;
                } else {
                    out.y = p.y;
                }
                out
            }
            _ => p,
        };
        let mut anchors = vec![stub(c.start, a)];
        anchors.extend(&c.waypoints);
        anchors.push(stub(c.end, b));
        // 線の端（図形から出た点）を囲む図形は、背面に置いた枠代わりの図形などで
        // 避けようがないので障害物にしない
        let ends = [anchors[0], anchors[anchors.len() - 1]];
        let ignore: Vec<Rect> = ends
            .iter()
            .flat_map(|p| {
                self.nearby(Rect {
                    x: p.x,
                    y: p.y,
                    w: 0.,
                    h: 0.,
                })
            })
            .filter(|r| ends.iter().any(|p| r.contains(*p)))
            .collect();
        let mut points = vec![a];
        let mut resolved = true;
        for pair in anchors.windows(2) {
            let (path, ok) = self.between(pair[0], pair[1], &ignore, areas);
            points.extend(path);
            resolved &= ok;
        }
        points.push(b);
        simplify(&mut points);
        Route {
            points,
            resolved,
            curve: vec![],
        }
    }
    fn between(
        &self,
        a: Point,
        b: Point,
        ignore: &[Rect],
        areas: &mut Vec<Rect>,
    ) -> (Vec<Point>, bool) {
        let bounds = Rect {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
            w: (a.x - b.x).abs(),
            h: (a.y - b.y).abs(),
        };
        for margin in [32., 256., 2048.] {
            let area = bounds.expand(margin);
            // 広げた範囲は前の範囲を含むので、最後に見た範囲だけを覚えればよい
            if margin == 32. {
                areas.push(area);
            } else if let Some(last) = areas.last_mut() {
                *last = area;
            }
            let mut obstacles = self.nearby(area);
            obstacles.retain(|r| !ignore.contains(r));
            let clear = |p: &[Point]| {
                p.iter().all(|p| area.contains(*p))
                    && p.windows(2)
                        .all(|s| !obstacles.iter().any(|r| blocked(s[0], s[1], *r)))
            };
            let mut candidates = vec![
                vec![a, Point::new(b.x, a.y), b],
                vec![a, Point::new(a.x, b.y), b],
            ];
            let mut xs = vec![(a.x + b.x) / 2.];
            let mut ys = vec![(a.y + b.y) / 2.];
            for r in &obstacles {
                xs.extend([r.x - 1., r.x + r.w + 1.]);
                ys.extend([r.y - 1., r.y + r.h + 1.]);
            }
            for x in &xs {
                candidates.push(vec![a, Point::new(*x, a.y), Point::new(*x, b.y), b]);
            }
            for y in &ys {
                candidates.push(vec![a, Point::new(a.x, *y), Point::new(b.x, *y), b]);
            }
            let mut best = None;
            let mut cost = f64::INFINITY;
            for mut p in candidates {
                simplify(&mut p);
                if clear(&p) {
                    let c = p.windows(2).map(|s| s[0].distance(s[1])).sum::<f64>()
                        + p.len() as f64 * 12.;
                    if c < cost {
                        cost = c;
                        best = Some(p);
                    }
                }
            }
            if let Some(p) = best {
                return (p, true);
            }
            if obstacles.len() <= 60 {
                xs.extend([a.x, b.x, bounds.x - margin, bounds.x + bounds.w + margin]);
                ys.extend([a.y, b.y, bounds.y - margin, bounds.y + bounds.h + margin]);
                xs.retain(|x| *x >= area.x && *x <= area.x + area.w);
                ys.retain(|y| *y >= area.y && *y <= area.y + area.h);
                if let Some(p) = search(a, b, xs, ys, &obstacles) {
                    return (p, true);
                }
            }
        }
        (vec![a, Point::new(b.x, a.y), b], false)
    }
}

/// 文書が変わるたびに全体の経路を求める（`Router::all` と同じ結果）が、前回から経路が変わり得ない線は
/// 前回の経路を使う。線の経路は、両端の図形と、経路を探した範囲に重なる障害物だけで決まる。
#[derive(Default)]
pub struct Incremental {
    /// 図形ごとの接続点の計算に使う形と、障害物の範囲
    nodes: HashMap<Id, (Node, Option<Rect>)>,
    /// 障害物になる図形の順（同じ費用の経路の選び方が順に依存するため、順が変わったら作り直す）
    order: Vec<Id>,
    routes: HashMap<Id, Traced>,
}
struct Traced {
    connector: Connector,
    ends: Vec<(Id, Node)>,
    areas: Vec<Rect>,
    route: Route,
}
/// draw.io と同じ通り方の直交線: 図形を避けず、少ない折れ方（L 字、中央で折る Z 字、
/// コの字）で結ぶ。`a`・`b` は端の位置と外向き。この折れ方で結べない配置では `None`。
fn plain_path(
    (a, from): (Point, Option<Point>),
    (b, to): (Point, Option<Point>),
    waypoints: &[Point],
) -> Option<Vec<Point>> {
    let mut out = vec![a];
    // 縦に進んでから横に進むときの角と、その逆
    let corner = |vertical: bool, p: Point, q: Point| {
        if vertical {
            Point::new(p.x, q.y)
        } else {
            Point::new(q.x, p.y)
        }
    };
    let aligned = |p: Point, q: Point| (p.x - q.x).abs() < 1e-6 || (p.y - q.y).abs() < 1e-6;
    if !waypoints.is_empty() {
        let mut vertical = from.is_none_or(|d| d.y != 0.);
        for w in waypoints {
            let now = *out.last()?;
            if !aligned(now, *w) {
                out.push(corner(vertical, now, *w));
            } else if now.distance(*w) > 1e-6 {
                // まっすぐ来たら、次は曲がる向きから
                vertical = (now.y - w.y).abs() < 1e-6;
            }
            out.push(*w);
        }
        let now = *out.last()?;
        if !aligned(now, b) {
            out.push(corner(to.map_or(vertical, |d| d.y == 0.), now, b));
        }
        out.push(b);
        return Some(out);
    }
    if aligned(a, b) && (from.is_none() || to.is_none()) {
        return Some(vec![a, b]);
    }
    // 自由な端は、始点は横へ、終点は縦から
    let from = from.unwrap_or(Point::new((b.x - a.x).signum(), 0.));
    let to = to.unwrap_or(Point::new(0., (a.y - b.y).signum()));
    let ahead = |d: Point, p: Point, q: Point| (q.x - p.x) * d.x + (q.y - p.y) * d.y;
    if (from.x == 0.) != (to.x == 0.) {
        let k = corner(from.x == 0., a, b);
        return (ahead(from, a, k) >= 0. && ahead(to, b, k) >= 0.).then(|| vec![a, k, b]);
    }
    let gap = ahead(from, a, b);
    let along = if from == to {
        gap.max(0.) + 20.
    } else if gap >= 20. {
        gap / 2.
    } else {
        return None;
    };
    let p = Point::new(a.x + from.x * along, a.y + from.y * along);
    Some(vec![a, p, corner(from.x != 0., p, b), b])
}
/// 線につながる端の、相手の線（たどれるものすべて）。
fn carriers(doc: &Document) -> HashMap<Id, Connector> {
    let mut wanted: Vec<Id> = doc.connectors.iter().flat_map(rests).collect();
    if wanted.is_empty() {
        return HashMap::new();
    }
    let lines: HashMap<Id, &Connector> = doc.connectors.iter().map(|c| (c.id, c)).collect();
    let mut out = HashMap::new();
    while let Some(id) = wanted.pop() {
        if let Some(c) = lines.get(&id)
            && out.insert(id, (*c).clone()).is_none()
        {
            wanted.extend(rests(c));
        }
    }
    out
}
/// 線の端がつながっている線。
fn rests(c: &Connector) -> impl Iterator<Item = Id> {
    [c.start, c.end].into_iter().filter_map(|e| match e {
        Endpoint::OnLine { line, .. } => Some(line),
        _ => None,
    })
}
fn straight(c: &Connector, a: Point, b: Point) -> Route {
    let mut points = vec![a];
    points.extend(&c.waypoints);
    points.push(b);
    points.dedup_by(|a, b| a.distance(*b) < 1e-6);
    Route {
        points,
        resolved: true,
        curve: vec![],
    }
}
/// 線の経路に関わるところだけを比べる（色・文字などは経路に効かない）。
fn same_path(a: &Connector, b: &Connector) -> bool {
    a.start == b.start
        && a.end == b.end
        && a.orthogonal == b.orthogonal
        && a.curved == b.curved
        && a.style.pull == b.style.pull
        && a.waypoints == b.waypoints
        && a.style.pins == b.style.pins
}
fn attached(c: &Connector) -> impl Iterator<Item = Id> {
    [c.start, c.end].into_iter().filter_map(|e| match e {
        Endpoint::Attached { node, .. } => Some(node),
        _ => None,
    })
}
impl Incremental {
    pub fn all(&mut self, doc: &Document) -> Vec<Route> {
        // 障害物の索引は、求め直す線があるときだけ作る
        let index = std::cell::OnceCell::new();
        let obstacle = |n: &Node| {
            (!matches!(n.shape, Shape::Text | Shape::Frame | Shape::Junction))
                .then(|| n.frame().expand(8.))
        };
        // 前回から変わった障害物の範囲（前の位置と今の位置）
        let mut changed: Vec<Rect> = vec![];
        let mut nodes: HashMap<Id, (Node, Option<Rect>)> = HashMap::with_capacity(doc.nodes.len());
        // 変わっていない図形は、前回の形をそのまま使う
        let mut before = std::mem::take(&mut self.nodes);
        let old_obstacles: HashSet<Id> = (before.iter())
            .filter(|(_, n)| n.1.is_some())
            .map(|(id, _)| *id)
            .collect();
        for n in &doc.nodes {
            let entry = match before.remove(&n.id) {
                Some(old) if same_frame(&old.0, n) => old,
                old => {
                    let entry = (port_frame(n), obstacle(n));
                    let was = old.and_then(|o| o.1);
                    if was != entry.1 {
                        changed.extend(was.into_iter().chain(entry.1));
                    }
                    entry
                }
            };
            nodes.insert(n.id, entry);
        }
        changed.extend(before.into_values().filter_map(|(_, old)| old));
        let order: Vec<Id> = doc
            .nodes
            .iter()
            .filter(|n| nodes[&n.id].1.is_some())
            .map(|n| n.id)
            .collect();
        // 前回からある障害物の並び順が変わっていれば、すべて求め直す
        let kept_old = self
            .order
            .iter()
            .filter(|id| nodes.contains_key(id) && nodes[id].1.is_some());
        let kept_new = order.iter().filter(|id| old_obstacles.contains(id));
        if !kept_old.eq(kept_new) {
            self.routes.clear();
        }
        let mut trace = |c: &Connector| {
            let reuse = self.routes.get(&c.id).filter(|t| {
                same_path(&t.connector, c)
                    && t.ends
                        .iter()
                        .all(|(id, old)| nodes.get(id).is_some_and(|n| n.0 == *old))
                    && attached(c).count() == t.ends.len()
                    && !t
                        .areas
                        .iter()
                        .any(|a| changed.iter().any(|r| overlap(*r, *a)))
            });
            if let Some(t) = reuse {
                return t.route.clone();
            }
            let mut areas = vec![];
            let route = index
                .get_or_init(|| Index::nodes_only(doc))
                .traced(c, &mut areas);
            self.routes.insert(
                c.id,
                Traced {
                    connector: c.clone(),
                    ends: attached(c)
                        .filter_map(|id| nodes.get(&id).map(|n| (id, n.0.clone())))
                        .collect(),
                    areas,
                    route: route.clone(),
                },
            );
            route
        };
        let mut routes: Vec<Option<Route>> = (doc.connectors.iter())
            .map(|c| rests(c).next().is_none().then(|| trace(c)))
            .collect();
        // 線につながる端は、相手の線の経路が決まってから、その位置の自由な端として求める
        let mut waiting: Vec<usize> = (0..routes.len()).filter(|i| routes[*i].is_none()).collect();
        if !waiting.is_empty() {
            let order: HashMap<Id, usize> = (doc.connectors.iter().enumerate())
                .map(|(i, c)| (c.id, i))
                .collect();
            while !waiting.is_empty() {
                let count = waiting.len();
                waiting.retain(|i| {
                    let mut c = doc.connectors[*i].clone();
                    for e in [&mut c.start, &mut c.end] {
                        if let Endpoint::OnLine { line, at } = *e {
                            let p = match order.get(&line).map(|i| &routes[*i]) {
                                Some(None) => return true,
                                Some(Some(r)) => crate::geometry::along(&r.points, at, 0.),
                                None => Point::default(),
                            };
                            *e = Endpoint::Free(p);
                        }
                    }
                    routes[*i] = Some(trace(&c));
                    false
                });
                if waiting.len() == count {
                    break; // 循環（検査を通らない文書だけ）
                }
            }
        }
        let whole = std::cell::OnceCell::new();
        let routes = (routes.into_iter().zip(&doc.connectors))
            .map(|(r, c)| r.unwrap_or_else(|| whole.get_or_init(|| Index::new(doc)).route(c)))
            .collect();
        let ids: HashSet<Id> = doc.connectors.iter().map(|c| c.id).collect();
        self.routes.retain(|id, _| ids.contains(id));
        self.nodes = nodes;
        self.order = order;
        routes
    }
}

/// Prepare once per frame, then route only changed connectors. Camera and style changes
/// leave the obstacle index and route geometry intact.
/// 接続点の計算に必要なところだけの写し（文字は写さない）。
fn port_frame(n: &Node) -> Node {
    Node {
        id: n.id,
        shape: n.shape,
        rect: n.rect,
        label: String::new(),
        fill: 0,
        stroke: 0,
        line_width: 1.,
        font_size: 12.,
        asset: None,
        group: None,
        locked: false,
        flip_h: n.flip_h,
        flip_v: n.flip_v,
        tail: n.tail,
        text: TextStyle::default(),
        icon_color: None,
        layer: 0,
        style: if n.style.rotation == 0. {
            Default::default()
        } else {
            NodeStyle {
                rotation: n.style.rotation,
                ..Default::default()
            }
            .into()
        },
    }
}
/// `port_frame` が写すところが同じ図形か。
fn same_frame(a: &Node, b: &Node) -> bool {
    a.id == b.id
        && a.shape == b.shape
        && a.rect == b.rect
        && a.flip_h == b.flip_h
        && a.flip_v == b.flip_v
        && a.tail == b.tail
        && a.style.rotation == b.style.rotation
}
#[derive(Default)]
pub struct Cache {
    geometry: Vec<Node>,
    index: Option<Index>,
    routes: HashMap<Id, (Connector, Route)>,
}
impl Cache {
    pub fn prepare(&mut self, doc: &Document) {
        let lines = carriers(doc);
        let unchanged = (self.index.as_ref()).is_some_and(|index| index.lines == lines)
            && self.geometry.len() == doc.nodes.len()
            && (self.geometry.iter().zip(&doc.nodes)).all(|(old, n)| same_frame(old, n));
        if unchanged {
            return;
        }
        self.geometry = doc.nodes.iter().map(port_frame).collect();
        self.index = Some(Index::new(doc));
        self.routes.clear();
    }
    pub fn route(&mut self, c: &Connector) -> &Route {
        let unchanged = (self.routes.get(&c.id)).is_some_and(|(old, _)| same_path(old, c));
        if !unchanged {
            // A bounded working set for interactive previews, rather than a second full document.
            if self.routes.len() >= 256 {
                self.routes.clear();
            }
            let route = self
                .index
                .as_ref()
                .expect("prepare the routing cache before use")
                .route(c);
            self.routes.insert(c.id, (c.clone(), route));
        }
        &self.routes[&c.id].1
    }
}
fn tile_range(r: Rect) -> (i32, i32, i32, i32) {
    (
        (r.x / 256.).floor() as i32,
        (r.y / 256.).floor() as i32,
        ((r.x + r.w) / 256.).floor() as i32,
        ((r.y + r.h) / 256.).floor() as i32,
    )
}
pub fn overlap(a: Rect, b: Rect) -> bool {
    a.x <= b.x + b.w && a.x + a.w >= b.x && a.y <= b.y + b.h && a.y + a.h >= b.y
}
pub fn blocked(a: Point, b: Point, r: Rect) -> bool {
    if (a.x - b.x).abs() < 1e-6 {
        a.x > r.x + 1e-6
            && a.x < r.x + r.w - 1e-6
            && a.y.min(b.y) < r.y + r.h - 1e-6
            && a.y.max(b.y) > r.y + 1e-6
    } else {
        a.y > r.y + 1e-6
            && a.y < r.y + r.h - 1e-6
            && a.x.min(b.x) < r.x + r.w - 1e-6
            && a.x.max(b.x) > r.x + 1e-6
    }
}
fn simplify(p: &mut Vec<Point>) {
    p.dedup_by(|a, b| a.distance(*b) < 1e-6);
    let mut i = 1;
    while i + 1 < p.len() {
        let a = p[i - 1];
        let b = p[i];
        let c = p[i + 1];
        if ((a.x - b.x).abs() < 1e-6 && (b.x - c.x).abs() < 1e-6 && (b.y - a.y) * (c.y - b.y) >= 0.)
            || ((a.y - b.y).abs() < 1e-6
                && (b.y - c.y).abs() < 1e-6
                && (b.x - a.x) * (c.x - b.x) >= 0.)
        {
            p.remove(i);
        } else {
            i += 1;
        }
    }
}
fn search(
    a: Point,
    b: Point,
    mut xs: Vec<f64>,
    mut ys: Vec<f64>,
    obstacles: &[Rect],
) -> Option<Vec<Point>> {
    xs.sort_by(f64::total_cmp);
    xs.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    ys.sort_by(f64::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    if xs.len() * ys.len() > 20000 {
        return None;
    }
    let w = xs.len();
    let index = |p: Point| {
        Some(
            ys.iter().position(|y| (*y - p.y).abs() < 1e-6)? * w
                + xs.iter().position(|x| (*x - p.x).abs() < 1e-6)?,
        )
    };
    let start = index(a)?;
    let goal = index(b)?;
    let point = |i: usize| Point::new(xs[i % w], ys[i / w]);
    let mut costs = vec![u64::MAX; w * ys.len() * 3];
    let mut prev = vec![usize::MAX; costs.len()];
    let mut heap = BinaryHeap::new();
    let first = start * 3 + 2;
    costs[first] = 0;
    heap.push(std::cmp::Reverse((0u64, 0u64, first)));
    let mut finish = None;
    while let Some(std::cmp::Reverse((_, cost, state))) = heap.pop() {
        if cost != costs[state] {
            continue;
        }
        let i = state / 3;
        if i == goal {
            finish = Some(state);
            break;
        }
        let x = i % w;
        let y = i / w;
        for (n, dir) in [
            (if x > 0 { Some(i - 1) } else { None }, 0),
            (if x + 1 < w { Some(i + 1) } else { None }, 0),
            (if y > 0 { Some(i - w) } else { None }, 1),
            (if y + 1 < ys.len() { Some(i + w) } else { None }, 1),
        ] {
            let Some(n) = n else {
                continue;
            };
            let p = point(i);
            let q = point(n);
            if obstacles.iter().any(|r| blocked(p, q, *r)) {
                continue;
            }
            let next = n * 3 + dir;
            let next_cost = cost
                + (p.distance(q) * 1024.).round() as u64
                + if state % 3 != dir && state % 3 != 2 {
                    12288
                } else {
                    0
                };
            if next_cost < costs[next] {
                costs[next] = next_cost;
                prev[next] = state;
                let heuristic = ((q.x - b.x).abs() + (q.y - b.y).abs()) * 1024.;
                heap.push(std::cmp::Reverse((
                    next_cost + heuristic.round() as u64,
                    next_cost,
                    next,
                )));
            }
        }
    }
    let mut at = finish?;
    let mut path = vec![];
    loop {
        path.push(point(at / 3));
        if at == first {
            break;
        }
        at = prev[at];
    }
    path.reverse();
    simplify(&mut path);
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_reuses_geometry_but_invalidates_ports_obstacles_and_connector_edits() {
        let mut d = Document::default();
        let a = d.add_node(Shape::Rectangle, Point::new(0., 0.), None);
        let b = d.add_node(Shape::Ellipse, Point::new(400., 160.), None);
        d.connect(
            Endpoint::Attached { node: a, side: 8 },
            Endpoint::Attached { node: b, side: 16 },
            true,
        );
        let mut cache = Cache::default();
        cache.prepare(&d);
        assert_eq!(
            *cache.route(&d.connectors[0]),
            Router::new(&d).route(&d.connectors[0])
        );
        d.nodes[0].label = "label does not change obstacles".into();
        d.connectors[0].color = 0x123456;
        d.connectors[0].corner_radius = 16.;
        cache.prepare(&d);
        assert_eq!(cache.routes.len(), 1);
        assert_eq!(
            *cache.route(&d.connectors[0]),
            Router::new(&d).route(&d.connectors[0])
        );
        for step in 0..5 {
            match step {
                0 => d.nodes[0].rect.x += 32.,
                1 => d.nodes[1].rect.h += 80.,
                2 => d.nodes[1].shape = Shape::Diamond,
                3 => {
                    d.add_node(Shape::Rectangle, Point::new(240., 0.), None);
                }
                _ => {
                    d.nodes.pop();
                }
            }
            cache.prepare(&d);
            assert!(cache.routes.is_empty());
            assert_eq!(
                *cache.route(&d.connectors[0]),
                Router::new(&d).route(&d.connectors[0])
            );
        }
        d.connectors[0].waypoints.push(Point::new(240., -80.));
        d.connectors[0].end = Endpoint::Attached { node: b, side: 19 };
        cache.prepare(&d);
        assert_eq!(
            *cache.route(&d.connectors[0]),
            Router::new(&d).route(&d.connectors[0])
        );
        let mut c = d.connectors[0].clone();
        for i in 0..600 {
            c.id = 1000 + i;
            cache.route(&c);
            assert!(cache.routes.len() <= 256);
        }
        d.nodes.clear();
        c.start = Endpoint::Free(Point::new(0., 0.));
        c.end = Endpoint::Free(Point::new(80., 80.));
        c.orthogonal = false;
        cache.prepare(&d);
        assert_eq!(*cache.route(&c), Router::new(&d).route(&c));
    }
}

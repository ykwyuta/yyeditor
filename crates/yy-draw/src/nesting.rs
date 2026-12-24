//! グループの入れ子と、中身を持つ図形（容器）、折りたたみ。
//!
//! 図形・線の `group` はいちばん内側のグループ。グループの親・容器・折りたたみは
//! `Document::groups` に、既定（親がなく、容器でない）と違うものだけを持つ。
//!
//! - ふつうのグループは、いちばん外側のグループまでをひとまとまりとして選ぶ。
//! - 容器（`GroupInfo::head`）の中身は一つずつ選べ、容器を動かす・複製する・消すときに
//!   一緒に扱う。容器のグループの親は、容器の図形のグループになる。
use crate::*;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

/// グループの深さの上限。
pub const MAX_DEPTH: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GroupInfo {
    /// このグループを含むグループ（容器では使わない）。
    pub parent: Option<Id>,
    /// 中身を持つ図形。
    pub head: Option<Id>,
    /// 折りたたんで中身を隠している。
    pub folded: bool,
    /// 折りたたみを切り替えたときの図形の範囲（容器の左上から）。
    pub other: Vec<(Id, Rect)>,
}

/// 編集中のページのグループの親子。
#[derive(Default)]
pub struct Tree {
    parents: HashMap<Id, Id>,
    /// 容器の図形 → グループ。
    heads: HashMap<Id, Id>,
    containers: HashSet<Id>,
}
impl Tree {
    pub(crate) fn new(groups: &BTreeMap<Id, GroupInfo>, nodes: &[Node]) -> Self {
        let mut out = Self::default();
        if groups.is_empty() {
            return out;
        }
        let wanted: HashMap<Id, Id> = groups
            .iter()
            .filter_map(|(g, info)| Some((info.head?, *g)))
            .collect();
        for n in nodes {
            if let Some(g) = wanted.get(&n.id) {
                out.heads.insert(n.id, *g);
                out.containers.insert(*g);
                out.parents.extend(n.group.map(|p| (*g, p)));
            }
        }
        for (g, info) in groups.iter().filter(|(_, i)| i.head.is_none()) {
            out.parents.extend(info.parent.map(|p| (*g, p)));
        }
        out
    }
    /// グループ自身から外側へ順に。
    pub fn chain(&self, group: Option<Id>) -> impl Iterator<Item = Id> + '_ {
        std::iter::successors(group, |g| self.parents.get(g).copied()).take(MAX_DEPTH + 2)
    }
    /// ひとまとまりとして選ぶグループ。`scope` の中のいちばん外側で、容器は越えない。
    pub fn unit(&self, group: Option<Id>, scope: Option<Id>) -> Option<Id> {
        self.chain(group)
            .take_while(|g| Some(*g) != scope && !self.containers.contains(g))
            .last()
    }
    /// `unit` のすぐ外側（容器か `scope`）。
    pub fn outside(&self, group: Option<Id>, scope: Option<Id>) -> Option<Id> {
        self.chain(group)
            .find(|g| Some(*g) == scope || self.containers.contains(g))
    }
    /// 図形が容器なら、そのグループ。
    pub fn container(&self, head: Id) -> Option<Id> {
        self.heads.get(&head).copied()
    }
    pub fn inside(&self, group: Option<Id>, ancestor: Id) -> bool {
        self.chain(group).any(|g| g == ancestor)
    }
}
impl Endpoint {
    /// 接続先の図形・線。
    pub fn target(self) -> Option<Id> {
        match self {
            Endpoint::Free(_) => None,
            Endpoint::Attached { node, .. } => Some(node),
            Endpoint::OnLine { line, .. } => Some(line),
        }
    }
    /// 接続先を `map` の対応で付け替える（対応のないものはそのまま）。
    pub(crate) fn retarget(&mut self, map: &HashMap<Id, Id>) {
        match self {
            Endpoint::Attached { node: id, .. } | Endpoint::OnLine { line: id, .. } => {
                if let Some(new) = map.get(id) {
                    *id = *new;
                }
            }
            Endpoint::Free(_) => {}
        }
    }
}
impl Connector {
    /// 両端とも `ids` の図形・線につながっているか。
    pub fn between(&self, ids: impl Fn(Id) -> bool) -> bool {
        [self.start, self.end]
            .iter()
            .all(|e| e.target().is_some_and(&ids))
    }
    /// `present` でない図形・線につないだ端を、その位置（`ends`）の自由な端にする。
    pub(crate) fn detach(&mut self, ends: [Point; 2], present: impl Fn(Id) -> bool) {
        for (e, p) in [&mut self.start, &mut self.end].into_iter().zip(ends) {
            if e.target().is_some_and(|t| !present(t)) {
                *e = Endpoint::Free(p);
            }
        }
    }
    /// 線を動かす（図形・線につないだ端は動かさない）。
    pub fn shift(&mut self, dx: f64, dy: f64) {
        for e in [&mut self.start, &mut self.end] {
            if let Endpoint::Free(p) = e {
                p.x += dx;
                p.y += dy;
            }
        }
        for p in &mut self.waypoints {
            p.x += dx;
            p.y += dy;
        }
    }
}

/// 線の端をつなげる線（手前から）。
pub struct LineTargets(Vec<geometry::LineTarget>);
impl LineTargets {
    pub fn attach(&self, p: Point, tolerance: f64) -> Option<Endpoint> {
        let line = self.0.iter().find(|l| l.hit(p, tolerance))?;
        let (at, length) = geometry::nearest_on(&line.route, p)?;
        let at = if (at - 0.5).abs() * length <= tolerance * 1.5 {
            0.5
        } else {
            at
        };
        Some(Endpoint::OnLine { line: line.id, at })
    }
}

impl Document {
    pub fn tree(&self) -> Tree {
        Tree::new(&self.groups, &self.nodes)
    }
    /// 図形・線の ID とグループ。
    fn memberships(&self) -> impl Iterator<Item = (Id, Option<Id>)> + '_ {
        (self.nodes.iter().map(|n| (n.id, n.group)))
            .chain(self.connectors.iter().map(|c| (c.id, c.group)))
    }
    /// 選んだものと同じまとまりの図形・線。`scope` はグループの編集中のグループ。
    pub fn expanded_in(&self, ids: &[Id], scope: Option<Id>) -> Vec<Id> {
        let tree = self.tree();
        let selected: HashSet<_> = ids.iter().copied().collect();
        let units: HashSet<Id> = self
            .memberships()
            .filter(|(id, _)| selected.contains(id))
            .filter_map(|(_, g)| tree.unit(g, scope))
            .collect();
        self.memberships()
            .filter(|(id, g)| {
                selected.contains(id) || tree.unit(*g, scope).is_some_and(|u| units.contains(&u))
            })
            .map(|(id, _)| id)
            .collect()
    }
    /// 選んだものと、その中の容器の中身。
    pub fn with_contents(&self, ids: &[Id]) -> Vec<Id> {
        let tree = self.tree();
        if tree.heads.is_empty() {
            return ids.to_vec();
        }
        let selected: HashSet<_> = ids.iter().copied().collect();
        let open: HashSet<Id> = (tree.heads.iter())
            .filter(|(head, _)| selected.contains(head))
            .map(|(_, g)| *g)
            .collect();
        let mut out = ids.to_vec();
        out.extend(
            self.memberships()
                .filter(|(id, g)| {
                    !selected.contains(id) && tree.chain(*g).any(|g| open.contains(&g))
                })
                .map(|(id, _)| id),
        );
        out
    }
    /// 選んだもののうち、選んだ容器の中身でないもの。
    pub fn without_contents(&self, ids: &[Id]) -> Vec<Id> {
        let tree = self.tree();
        if tree.heads.is_empty() {
            return ids.to_vec();
        }
        let selected: HashSet<_> = ids.iter().copied().collect();
        let open: HashSet<Id> = (tree.heads.iter())
            .filter(|(head, _)| selected.contains(head))
            .map(|(_, g)| *g)
            .collect();
        self.memberships()
            .filter(|(id, g)| selected.contains(id) && !tree.chain(*g).any(|g| open.contains(&g)))
            .map(|(id, _)| id)
            .collect()
    }
    /// 動かすもの（固定した図形と同じまとまりを除き、容器の中身を含む）。
    pub(crate) fn movable(&self, ids: &[Id]) -> HashSet<Id> {
        let tree = self.tree();
        let selected: HashSet<_> = ids.iter().copied().collect();
        let locked: HashSet<Id> = (self.nodes.iter().filter(|n| n.locked))
            .filter_map(|n| tree.unit(n.group, None))
            .collect();
        let fixed: HashSet<Id> = (self.nodes.iter().filter(|n| n.locked))
            .map(|n| n.id)
            .collect();
        let free: Vec<Id> = self
            .memberships()
            .filter(|(id, g)| {
                selected.contains(id)
                    && !fixed.contains(id)
                    && tree.unit(*g, None).is_none_or(|u| !locked.contains(&u))
            })
            .map(|(id, _)| id)
            .collect();
        self.with_contents(&free).into_iter().collect()
    }
    /// 図形・線をグループ `to` へ移す（まとまりは崩さない）。
    pub fn place(&mut self, ids: &[Id], to: Option<Id>, scope: Option<Id>) {
        let tree = self.tree();
        let ids: HashSet<Id> = self.without_contents(ids).into_iter().collect();
        let nodes = self.nodes.iter_mut().map(|n| (n.id, &mut n.group));
        let lines = self.connectors.iter_mut().map(|c| (c.id, &mut c.group));
        for (_, group) in nodes.chain(lines).filter(|(id, _)| ids.contains(id)) {
            match tree.unit(*group, scope) {
                Some(unit) => {
                    if Some(unit) == to || tree.inside(to, unit) {
                        continue;
                    }
                    let info = self.groups.entry(unit).or_default();
                    info.parent = to;
                    if *info == GroupInfo::default() {
                        self.groups.remove(&unit);
                    }
                }
                None => *group = to,
            }
        }
    }
    /// 選んだものを一つのグループにする。元のグループは中に残る。
    pub fn group_in(&mut self, ids: &[Id], scope: Option<Id>) -> Result<Vec<Id>> {
        let mut ids = self.expanded_in(ids, scope);
        let selected: HashSet<Id> = ids.iter().copied().collect();
        ids.extend(
            (self.connectors.iter())
                .filter(|c| !selected.contains(&c.id) && c.between(|id| selected.contains(&id)))
                .map(|c| c.id),
        );
        if ids.len() < 2 {
            return Err("グループ化には2個以上のオブジェクトを選択してください".into());
        }
        let tree = self.tree();
        let selected: HashSet<Id> = self.without_contents(&ids).into_iter().collect();
        let of = |f: &dyn Fn(Option<Id>) -> Option<Id>| -> HashSet<Option<Id>> {
            (self.memberships().filter(|(id, _)| selected.contains(id)))
                .map(|(_, g)| f(g))
                .collect()
        };
        let units = of(&|g| tree.unit(g, scope));
        if units.len() == 1 && !units.contains(&None) {
            return Ok(ids); // すでに一つのグループ
        }
        let outside = of(&|g| tree.outside(g, scope));
        let parent = match outside.len() {
            1 => outside.into_iter().next().flatten(),
            _ => scope,
        };
        let group = self.id();
        self.place(&ids, Some(group), scope);
        if parent.is_some() {
            self.groups.entry(group).or_default().parent = parent;
        }
        Ok(self.expanded_in(&ids, scope))
    }
    /// 選んだもののグループを、いちばん外側の 1 段だけ解く。グループでない容器は、
    /// 中身を外に出して容器でなくす。
    pub fn ungroup_in(&mut self, ids: &[Id], scope: Option<Id>) -> Vec<Id> {
        let members = self.expanded_in(ids, scope);
        let selected: HashSet<Id> = members.iter().copied().collect();
        let tree = self.tree();
        let mut units: HashSet<Id> = (self.memberships())
            .filter(|(id, _)| selected.contains(id))
            .filter_map(|(_, g)| tree.unit(g, scope))
            .collect();
        if units.is_empty() {
            units = (tree.heads.iter())
                .filter(|(head, _)| selected.contains(head))
                .map(|(_, g)| *g)
                .collect();
        }
        for unit in units {
            if self.groups.get(&unit).is_some_and(|i| i.folded) {
                self.toggle_fold(unit);
            }
            self.dissolve(unit, tree.parents.get(&unit).copied());
        }
        members
    }
    fn dissolve(&mut self, group: Id, parent: Option<Id>) {
        let nodes = self.nodes.iter_mut().map(|n| &mut n.group);
        let lines = self.connectors.iter_mut().map(|c| &mut c.group);
        for g in nodes.chain(lines).filter(|g| **g == Some(group)) {
            *g = parent;
        }
        for info in self.groups.values_mut() {
            if info.parent == Some(group) {
                info.parent = parent;
            }
        }
        self.groups.remove(&group);
        self.links.remove(&group);
        self.groups.retain(|_, i| *i != GroupInfo::default());
    }
    /// 図形・線を残して、`gone` のグループだけをなくす。
    pub(crate) fn drop_groups(&mut self, gone: &HashSet<Id>) {
        if gone.is_empty() {
            return;
        }
        let nodes = self.nodes.iter_mut().map(|n| &mut n.group);
        let lines = self.connectors.iter_mut().map(|c| &mut c.group);
        let parents = self.groups.values_mut().map(|i| &mut i.parent);
        for g in nodes.chain(lines).chain(parents) {
            *g = g.filter(|g| !gone.contains(g));
        }
        self.groups
            .retain(|g, i| !gone.contains(g) && *i != GroupInfo::default());
    }
    /// `ids` と一緒に動く、または経路が変わる図形・線。
    pub fn touched(&self, ids: &[Id]) -> HashSet<Id> {
        let mut out: HashSet<Id> = self.with_contents(ids).into_iter().collect();
        loop {
            let before = out.len();
            for c in &self.connectors {
                if [c.start, c.end]
                    .iter()
                    .any(|e| e.target().is_some_and(|t| out.contains(&t)))
                {
                    out.insert(c.id);
                }
            }
            if out.len() == before {
                return out;
            }
        }
    }
    /// 線の端 `p` をつなぐ、近くの線の途中。中ほどの近くは中点に吸着する。`own` は端を動かす線。
    pub fn attach_line(
        &self,
        p: Point,
        tolerance: f64,
        own: Option<Id>,
        allowed: impl Fn(Id) -> bool,
    ) -> Option<Endpoint> {
        self.line_targets(own, allowed).attach(p, tolerance)
    }
    /// `attach_line` でつなげる線（手前から）。端を動かす間はほかの線の経路が変わらないので、
    /// 1 度だけ求めて使い回せる。
    pub fn line_targets(&self, own: Option<Id>, allowed: impl Fn(Id) -> bool) -> LineTargets {
        // 自分と、自分につながる線にはつなげない
        let mut users: HashSet<Id> = own.into_iter().collect();
        loop {
            let before = users.len();
            for c in &self.connectors {
                let on = |e| matches!(e, Endpoint::OnLine { line, .. } if users.contains(&line));
                if on(c.start) || on(c.end) {
                    users.insert(c.id);
                }
            }
            if users.len() == before {
                break;
            }
        }
        let doc = self.shown();
        let router = router::Router::new(&doc);
        LineTargets(
            (doc.connector_order().into_iter().rev())
                .map(|i| &doc.connectors[i])
                .filter(|c| !users.contains(&c.id) && allowed(c.id))
                .map(|c| geometry::LineTarget::new(&doc, c, router.route(c).points))
                .collect(),
        )
    }
    /// 図形が容器なら、そのグループ。
    pub fn container_of(&self, head: Id) -> Option<Id> {
        (self.groups.iter())
            .find(|(_, i)| i.head == Some(head))
            .map(|(g, _)| *g)
    }
    /// 選んだもののうち、いちばん大きい図形を容器にして、残りを中に入れる。
    pub fn make_container(&mut self, ids: &[Id], scope: Option<Id>) -> Result<Id> {
        let ids = self.without_contents(&self.expanded_in(ids, scope));
        let size = |n: &Node| n.rect.w * n.rect.h;
        let head = (self.nodes.iter())
            .filter(|n| ids.contains(&n.id) && n.shape != Shape::Junction)
            .max_by(|a, b| size(a).total_cmp(&size(b)))
            .map(|n| n.id)
            .filter(|_| ids.len() > 1)
            .ok_or("容器にする図形と、中に入れる図形を選択してください")?;
        // 容器と同じグループのもの（見出しの帯など）は、容器の側に残す
        let with_head = self.expanded_in(&[head], scope);
        let contents: Vec<Id> = (ids.into_iter())
            .filter(|id| !with_head.contains(id))
            .collect();
        if contents.is_empty() {
            return Err("中に入れる図形を、容器とは別のグループにしてください".into());
        }
        let group = match self.container_of(head) {
            Some(g) => g,
            None => {
                let g = self.id();
                self.groups.entry(g).or_default().head = Some(head);
                g
            }
        };
        self.place(&contents, Some(group), scope);
        // 中身が容器の後ろに隠れないようにする
        let inner: HashSet<Id> = self.with_contents(&contents).into_iter().collect();
        if let Some(at) = self.nodes.iter().position(|n| inner.contains(&n.id)) {
            let tail = self.nodes.split_off(at);
            let (back, rest): (Vec<_>, Vec<_>) =
                (tail.into_iter()).partition(|n| with_head.contains(&n.id));
            self.nodes.extend(back);
            self.nodes.extend(rest);
        }
        Ok(group)
    }
    /// 選んだものを、入っている容器の外へ出す。
    pub fn leave_container(&mut self, ids: &[Id], scope: Option<Id>) -> bool {
        let ids = self.expanded_in(ids, scope);
        let tree = self.tree();
        let mut moves: BTreeMap<Id, Vec<Id>> = BTreeMap::new();
        for (id, g) in self.memberships().filter(|(id, _)| ids.contains(id)) {
            if let Some(c) = tree.outside(g, scope).filter(|c| Some(*c) != scope) {
                moves.entry(c).or_default().push(id);
            }
        }
        for (container, ids) in &moves {
            self.place(ids, tree.parents.get(container).copied(), scope);
        }
        !moves.is_empty()
    }
    /// 動かした図形を、中心が重なる手前の容器に入れる。容器から出たものは外へ出す。
    pub fn settle(&mut self, ids: &[Id], scope: Option<Id>) {
        let tree = self.tree();
        if tree.heads.is_empty() {
            return;
        }
        let ids = self.without_contents(&self.expanded_in(ids, scope));
        let inner: HashSet<Id> = self.with_contents(&ids).into_iter().collect();
        let ids: HashSet<Id> = ids.into_iter().collect();
        // まとまりごとに、全体の中心で入る容器を決める
        type Unit = (Vec<Id>, Rect, Option<Id>);
        let mut units: BTreeMap<(Option<Id>, Id), Unit> = BTreeMap::new();
        for n in self.nodes.iter().filter(|n| ids.contains(&n.id)) {
            let unit = tree.unit(n.group, scope);
            let key = (unit, if unit.is_some() { 0 } else { n.id });
            let entry = (units.entry(key))
                .or_insert_with(|| (vec![], n.frame(), tree.outside(n.group, scope)));
            entry.0.push(n.id);
            entry.1 = entry.1.union(n.frame());
        }
        // 入れる容器（手前から）
        let targets: Vec<(&Node, Id)> = (self.node_order().into_iter().rev())
            .map(|i| &self.nodes[i])
            .filter(|n| !inner.contains(&n.id))
            .filter_map(|n| {
                let g = *tree.heads.get(&n.id)?;
                let open = self.groups.get(&g).is_some_and(|i| !i.folded);
                (open && scope.is_none_or(|s| tree.inside(Some(g), s))).then_some((n, g))
            })
            .collect();
        let mut moves: BTreeMap<Option<Id>, Vec<Id>> = BTreeMap::new();
        for (ids, r, from) in units.into_values() {
            let p = r.center();
            let to = (targets.iter())
                .find(|(n, _)| n.rect.contains(n.unturned(p)))
                .map(|(_, g)| *g)
                .or(scope);
            if to != from {
                moves.entry(to).or_default().extend(ids);
            }
        }
        for (to, ids) in moves {
            self.place(&ids, to, scope);
        }
    }
    /// 容器を折りたたむ・開く。
    pub fn toggle_fold(&mut self, group: Id) -> bool {
        let Some(info) = self.groups.get(&group).cloned() else {
            return false;
        };
        let Some(head) = info.head.and_then(|h| self.node(h)).cloned() else {
            return false;
        };
        let origin = Point::new(head.rect.x, head.rect.y);
        let mut other = info.other;
        if other.is_empty() {
            // 見出しの帯があればその大きさ、なければ文字 1 行の高さにする
            let r = head.rect;
            let band = (self.nodes.iter())
                .filter(|n| head.group.is_some() && n.group == head.group && n.id != head.id)
                .find(|n| {
                    let b = n.rect;
                    (b.x - r.x).abs() < 1. && (b.y - r.y).abs() < 1. && b.w <= r.w && b.h <= r.h
                })
                .map(|n| n.rect);
            let (w, h) = band.map_or((r.w, r.h.min(head.font_size * 2. + 8.)), |b| (b.w, b.h));
            let small = Rect { x: 0., y: 0., w, h };
            other.push((head.id, small));
        }
        for (id, r) in &mut other {
            if let Some(n) = self.nodes.iter_mut().find(|n| n.id == *id) {
                let now = n.rect;
                n.rect = Rect {
                    x: origin.x + r.x,
                    y: origin.y + r.y,
                    ..*r
                };
                *r = Rect {
                    x: now.x - origin.x,
                    y: now.y - origin.y,
                    ..now
                };
            }
        }
        let info = self.groups.entry(group).or_default();
        info.folded = !info.folded;
        info.other = other;
        true
    }
    /// 折りたたみで見えない図形・線と、代わりに見えている容器。
    pub fn folded_away(&self) -> HashMap<Id, Id> {
        if !self.groups.values().any(|g| g.folded) {
            return HashMap::new();
        }
        let tree = self.tree();
        let heads: HashMap<Id, Id> = (tree.heads.iter())
            .filter(|(_, g)| self.groups[g].folded)
            .map(|(head, g)| (*g, *head))
            .collect();
        self.memberships()
            .filter_map(|(id, g)| {
                let outermost = tree.chain(g).filter_map(|g| heads.get(&g)).last()?;
                Some((id, *outermost))
            })
            .collect()
    }
    /// 画面に描くとおりの文書。折りたたんだ容器の中身を除き、中身につないだ線は容器へつなぐ。
    pub fn shown(&self) -> Cow<'_, Document> {
        let hidden = self.folded_away();
        if hidden.is_empty() {
            return Cow::Borrowed(self);
        }
        let mut doc = self.clone();
        doc.nodes.retain(|n| !hidden.contains_key(&n.id));
        doc.connectors.retain(|c| {
            let ends = [c.start, c.end].map(|e| e.target().and_then(|t| hidden.get(&t)));
            !hidden.contains_key(&c.id) && (ends[0].is_none() || ends[0] != ends[1])
        });
        let nodes: HashMap<Id, &Node> = self.nodes.iter().map(|n| (n.id, n)).collect();
        for c in &mut doc.connectors {
            for end in [false, true] {
                let e = if end { c.end } else { c.start };
                let head = e.target().and_then(|t| hidden.get(&t));
                let Some(head) = head.and_then(|h| nodes.get(h)) else {
                    continue;
                };
                // もう一方の端に向いた辺の中央へつなぐ
                let next = if end {
                    c.waypoints.last()
                } else {
                    c.waypoints.first()
                };
                let far = next.copied().unwrap_or_else(|| {
                    let e = if end { c.start } else { c.end };
                    let hidden = e
                        .target()
                        .and_then(|t| hidden.get(&t))
                        .and_then(|h| nodes.get(h));
                    hidden.map_or_else(|| self.line_end(c, !end), |n| n.frame().center())
                });
                let (r, p) = (head.rect, head.unturned(far));
                let (dx, dy) = ((p.x - r.x - r.w / 2.) / r.w, (p.y - r.y - r.h / 2.) / r.h);
                let side = match (dx.abs() > dy.abs(), dx > 0., dy > 0.) {
                    (true, true, _) => 1,
                    (true, false, _) => 3,
                    (false, _, true) => 2,
                    _ => 0,
                };
                c.attach(
                    end,
                    Endpoint::Attached {
                        node: head.id,
                        side,
                    },
                );
            }
        }
        Cow::Owned(doc)
    }
    /// 線の両端の位置。線につながる端があっても、経路の索引は 1 度だけ作る。
    pub(crate) fn line_ends(&self) -> Vec<[Point; 2]> {
        let index = std::cell::OnceCell::new();
        let end = |c: &Connector, end: bool| match if end { c.end } else { c.start } {
            Endpoint::OnLine { .. } => index
                .get_or_init(|| router::Index::new(self))
                .endpoint(c, end),
            _ => self.line_end(c, end),
        };
        (self.connectors.iter())
            .map(|c| [end(c, false), end(c, true)])
            .collect()
    }
    /// 複製したグループの親・容器を、`map`（図形）・`groups`（グループ）の対応で写す。
    pub(crate) fn copy_groups(
        &mut self,
        source: &BTreeMap<Id, GroupInfo>,
        map: &HashMap<Id, Id>,
        groups: &HashMap<Id, Id>,
    ) {
        for (old, new) in groups {
            let Some(info) = source.get(old) else {
                continue;
            };
            let head = info.head.and_then(|h| map.get(&h).copied());
            let info = GroupInfo {
                parent: info.parent.and_then(|p| groups.get(&p).copied()),
                head,
                folded: info.folded && head.is_some(),
                other: (info.other.iter())
                    .filter_map(|(id, r)| Some((*map.get(id)?, *r)))
                    .collect(),
            };
            if info != GroupInfo::default() {
                self.groups.insert(*new, info);
            }
        }
    }
    /// 使われているグループ（全ページ。中のグループだけを持つものも含む）。
    pub fn live_groups(&self) -> HashSet<Id> {
        let pages = (self.pages.iter()).map(|p| (&p.nodes, &p.connectors));
        let mut out = HashSet::new();
        for (nodes, lines) in pages.chain([(&self.nodes, &self.connectors)]) {
            let tree = Tree::new(&self.groups, nodes);
            let own = (nodes.iter().map(|n| n.group)).chain(lines.iter().map(|c| c.group));
            for g in own.flatten().collect::<HashSet<_>>() {
                out.extend(tree.chain(Some(g)));
            }
            // 中身のなくなった容器も容器のまま
            out.extend(tree.containers);
        }
        out
    }
    pub(crate) fn validate_groups(&self, all: &HashSet<Id>) -> Result<()> {
        let finite = |v: f64| v.is_finite() && v.abs() <= 1e7;
        let id = |id: Id| id != 0 && id < self.next_id;
        let mut heads = HashSet::new();
        for (g, info) in &self.groups {
            if !id(*g)
                || all.contains(g)
                || info.parent.is_some_and(|p| !id(p) || all.contains(&p))
                || info.head.is_some_and(|h| !id(h) || !heads.insert(h))
                || info.folded && info.head.is_none()
                || info.other.len() > 100
                || (info.other.iter()).any(|(node, r)| {
                    !id(*node)
                        || ![r.x, r.y, r.w, r.h].into_iter().all(finite)
                        || r.w < 1.
                        || r.h < 1.
                })
            {
                return Err("グループの情報が不正です".into());
            }
        }
        if self.groups.is_empty() {
            return Ok(());
        }
        for nodes in (self.pages.iter().map(|p| &p.nodes)).chain([&self.nodes]) {
            let tree = Tree::new(&self.groups, nodes);
            // 深さを覚えながら、循環と深すぎる入れ子を探す
            let mut depth: HashMap<Id, usize> = HashMap::new();
            for g in tree.parents.keys() {
                let mut path = vec![];
                let mut base = 0;
                for g in tree.chain(Some(*g)) {
                    if let Some(d) = depth.get(&g) {
                        base = *d;
                        break;
                    }
                    path.push(g);
                }
                if base + path.len() > MAX_DEPTH {
                    return Err("グループの入れ子が深すぎるか、循環しています".into());
                }
                for (i, g) in path.iter().rev().enumerate() {
                    depth.insert(*g, base + i + 1);
                }
            }
        }
        Ok(())
    }
    /// 接続先の線がないか、循環しているか、続きすぎている線。
    pub(crate) fn unsettled_lines(&self) -> Vec<Id> {
        let on = |c: &Connector| -> Vec<Id> {
            ([c.start, c.end].into_iter())
                .filter_map(|e| match e {
                    Endpoint::OnLine { line, .. } => Some(line),
                    _ => None,
                })
                .collect()
        };
        if self.connectors.iter().all(|c| on(c).is_empty()) {
            return vec![];
        }
        // 接続先が決まった線から順に深さを決める
        let mut users: HashMap<Id, Vec<Id>> = HashMap::new();
        let mut waiting: HashMap<Id, usize> = HashMap::new();
        for c in &self.connectors {
            let targets = on(c);
            waiting.insert(c.id, targets.len());
            for t in targets {
                users.entry(t).or_default().push(c.id);
            }
        }
        let mut ready: Vec<(Id, usize)> = (waiting.iter())
            .filter(|(_, n)| **n == 0)
            .map(|(id, _)| (*id, 0))
            .collect();
        let mut depths: HashMap<Id, usize> = HashMap::new();
        while let Some((id, depth)) = ready.pop() {
            waiting.remove(&id);
            for user in users.get(&id).into_iter().flatten() {
                let deepest = depths.entry(*user).or_default();
                *deepest = (*deepest).max(depth + 1);
                if let Some(n) = waiting.get_mut(user) {
                    *n -= 1;
                    if *n == 0 && *deepest <= router::MAX_CHAIN {
                        ready.push((*user, *deepest));
                    }
                }
            }
        }
        waiting.into_keys().collect()
    }
}

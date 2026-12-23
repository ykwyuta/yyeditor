//! グループの編集とリンクしたコピーへの反映。
//!
//! グループを複製・貼り付けすると、コピーは元のグループと同じリンクを持つ。グループの編集
//! （`isolate` で表示した一つのグループだけを編集する）を終えるときに `sync_group` を呼ぶと、
//! 同じリンクのグループ（ほかのページを含む）を編集したグループと同じ内容に置き換える。
//! コピーの位置・レイヤーと、外からつないだ線（同じ順番の図形へ）は保つ。
use crate::*;
use nesting::Tree;
use std::collections::{BTreeMap, HashMap, HashSet};

impl Document {
    /// グループのリンク（複製・貼り付けしたグループどうしで同じ値）。
    pub fn link_of(&self, group: Id) -> Id {
        self.links.get(&group).copied().unwrap_or(group)
    }
    /// 図形・線が属する、いちばん外側のグループ。`scope` はグループの編集中のグループ。
    pub fn unit_of(&self, id: Id, scope: Option<Id>) -> Option<Id> {
        self.tree().unit(self.group_of(id), scope)
    }
    /// 図形・線が属する、いちばん内側のグループ。
    pub fn group_of(&self, id: Id) -> Option<Id> {
        self.node(id).map(|n| n.group).unwrap_or_else(|| {
            self.connectors
                .iter()
                .find(|c| c.id == id)
                .and_then(|c| c.group)
        })
    }
    /// グループの図形と、グループの線・メンバーどうしをつなぐ線の ID。
    pub fn group_members(&self, group: Id) -> Vec<Id> {
        let (nodes, connectors) = members(&self.tree(), &self.nodes, &self.connectors, group);
        nodes
            .iter()
            .map(|i| self.nodes[*i].id)
            .chain(connectors.iter().map(|i| self.connectors[*i].id))
            .collect()
    }
    /// 同じリンクのほかのグループの数（全ページ）。
    pub fn linked_copies(&self, group: Id) -> usize {
        let link = self.link_of(group);
        self.live_groups()
            .into_iter()
            .filter(|g| *g != group && self.link_of(*g) == link)
            .count()
    }
    /// グループのリンクを切り、ほかのコピーへ反映しないようにする。
    pub fn unlink_group(&mut self, group: Id) {
        let id = self.id();
        self.links.insert(group, id);
    }
    /// グループだけを残した文書（グループの編集中の表示・選択に使う）。
    pub fn isolate(&self, group: Id) -> Document {
        let keep: HashSet<_> = self.group_members(group).into_iter().collect();
        let mut doc = self.clone();
        doc.nodes.retain(|n| keep.contains(&n.id));
        doc.connectors.retain(|c| keep.contains(&c.id));
        // 中のグループをまとまりとして扱えるよう、このグループと外側のグループを除く
        let outer: HashSet<Id> = self.tree().chain(Some(group)).collect();
        doc.drop_groups(&outer);
        doc
    }
    /// 編集したグループ `group` の内容を、同じリンクのグループへ反映する。`before` は編集を
    /// 始める前の文書で、コピーの位置合わせに使う。反映したグループの数を返す。
    pub fn sync_group(&mut self, before: &Document, group: Id) -> usize {
        let tree = self.tree();
        let (src_nodes, src_connectors) = members(&tree, &self.nodes, &self.connectors, group);
        let source_nodes: Vec<Node> = src_nodes.iter().map(|i| self.nodes[*i].clone()).collect();
        let source_connectors: Vec<Connector> = src_connectors
            .iter()
            .map(|i| self.connectors[*i].clone())
            .collect();
        // コピーの位置は、編集前の先頭の図形からのずれで合わせる
        let old = before.tree();
        let Some(reference) = before
            .nodes
            .iter()
            .find(|n| old.inside(n.group, group))
            .or(source_nodes.first())
            .map(|n| Point::new(n.rect.x, n.rect.y))
        else {
            return 0;
        };
        let link = self.link_of(group);
        // 中のグループ（内側から）
        let mut inner: Vec<Id> = vec![];
        let own = (source_nodes.iter().map(|n| n.group))
            .chain(source_connectors.iter().map(|c| c.group))
            .chain(source_nodes.iter().map(|n| self.container_of(n.id)));
        for g in own {
            for g in tree.chain(g).take_while(|g| *g != group) {
                if !inner.contains(&g) {
                    inner.push(g);
                }
            }
        }
        // 編集したグループの中・外にあるコピーは、置き換えると中身が入れ子に増えるので除く
        let skip: HashSet<Id> = (inner.iter().copied())
            .chain(tree.chain(Some(group)))
            .collect();
        let template = Template {
            group,
            inner,
            infos: self.groups.clone(),
            links: self.links.clone(),
            nodes: source_nodes,
            connectors: source_connectors,
            reference,
        };
        let mut count = 0;
        let mut next_id = self.next_id;
        let linked = |g: Id| template.link_of(g) == link && !skip.contains(&g);
        let (groups, links) = (&mut self.groups, &mut self.links);
        for (nodes, connectors) in std::iter::once((&mut self.nodes, &mut self.connectors))
            .chain((self.pages.iter_mut()).map(|p| (&mut p.nodes, &mut p.connectors)))
        {
            let mut page = Target {
                nodes,
                connectors,
                groups,
                links,
                next_id: &mut next_id,
            };
            count += template.apply(&mut page, linked);
        }
        self.next_id = next_id;
        count
    }
    /// 貼り付けたグループのリンクを決める。同じ構成のグループが貼り付け先にあればリンクし、
    /// なければ（別の文書から貼り付けた等）新しいリンクにする。
    pub(crate) fn link_pasted(&mut self, source: &Document, groups: &HashMap<Id, Id>) {
        let (ours, theirs) = (self.tree(), source.tree());
        let live = self.live_groups();
        for (old, new) in groups {
            let link = source.link_of(*old);
            let pasted = signature(&theirs, &source.nodes, *old);
            let matched = (live.iter().copied())
                .filter(|g| g != new && !groups.values().any(|v| v == g))
                .any(|g| self.link_of(g) == link && signature(&ours, &self.nodes, g) == pasted);
            if matched && link != *new {
                self.links.insert(*new, link);
            }
        }
    }
}
/// グループの図形の構成（形・素材の並び）。
fn signature(tree: &Tree, nodes: &[Node], group: Id) -> Vec<(Shape, Option<Id>)> {
    nodes
        .iter()
        .filter(|n| tree.inside(n.group, group))
        .map(|n| (n.shape, n.asset))
        .collect()
}
/// グループの図形と線の番号（中のグループのものも含む。配列の順）。
fn members(
    tree: &Tree,
    nodes: &[Node],
    connectors: &[Connector],
    group: Id,
) -> (Vec<usize>, Vec<usize>) {
    let node_index: Vec<usize> = (0..nodes.len())
        .filter(|i| tree.inside(nodes[*i].group, group))
        .collect();
    let ids: HashSet<_> = node_index.iter().map(|i| nodes[*i].id).collect();
    let connector_index = (0..connectors.len())
        .filter(|i| {
            let c = &connectors[*i];
            tree.inside(c.group, group) || c.between(|id| ids.contains(&id))
        })
        .collect();
    (node_index, connector_index)
}
struct Template {
    group: Id,
    inner: Vec<Id>,
    infos: BTreeMap<Id, GroupInfo>,
    links: BTreeMap<Id, Id>,
    nodes: Vec<Node>,
    connectors: Vec<Connector>,
    reference: Point,
}
/// 反映先のページ。
struct Target<'a> {
    nodes: &'a mut Vec<Node>,
    connectors: &'a mut Vec<Connector>,
    groups: &'a mut BTreeMap<Id, GroupInfo>,
    links: &'a mut BTreeMap<Id, Id>,
    next_id: &'a mut Id,
}
impl Template {
    fn link_of(&self, group: Id) -> Id {
        self.links.get(&group).copied().unwrap_or(group)
    }
    fn apply(&self, page: &mut Target, linked: impl Fn(Id) -> bool) -> usize {
        let tree = Tree::new(page.groups, page.nodes);
        let mut targets = vec![];
        for g in page.nodes.iter().filter_map(|n| n.group) {
            for g in tree.chain(Some(g)) {
                if g != self.group && linked(g) && !targets.contains(&g) {
                    targets.push(g);
                }
            }
        }
        for &target in &targets {
            self.replace(page, target);
        }
        targets.len()
    }
    fn replace(&self, page: &mut Target, target: Id) {
        let tree = Tree::new(page.groups, page.nodes);
        let (old_nodes, old_connectors) = members(&tree, page.nodes, page.connectors, target);
        let Some(&first) = old_nodes.first() else {
            return;
        };
        let dx = page.nodes[first].rect.x - self.reference.x;
        let dy = page.nodes[first].rect.y - self.reference.y;
        let layer = page.nodes[first].layer;
        let next_id = &mut *page.next_id;
        let mut fresh = || {
            let id = *next_id;
            *next_id += 1;
            id
        };
        // 中のグループは、同じ順番の図形のグループどうしを対応させる
        let mut groups: HashMap<Id, Id> = HashMap::from([(self.group, target)]);
        let source = Tree::new(&self.infos, &self.nodes);
        let mut old_inner: Vec<Id> = vec![];
        for (i, j) in old_nodes.iter().enumerate() {
            let inner = |tree: &Tree, g: Option<Id>, top: Id| -> Vec<Id> {
                tree.chain(g).take_while(|g| *g != top).collect()
            };
            let theirs = inner(&tree, page.nodes[*j].group, target);
            if let Some(s) = self.nodes.get(i) {
                let ours = inner(&source, s.group, self.group);
                if ours.len() == theirs.len() {
                    for (a, b) in ours.iter().zip(&theirs) {
                        if !groups.contains_key(a) && !groups.values().any(|v| v == b) {
                            groups.insert(*a, *b);
                        }
                    }
                }
            }
            old_inner.extend(theirs);
        }
        for g in &self.inner {
            let new = *groups.entry(*g).or_insert_with(&mut fresh);
            page.links.insert(new, self.link_of(*g));
        }
        let mut map = HashMap::new();
        for (i, s) in self.nodes.iter().enumerate() {
            let old = old_nodes.get(i).map(|j| page.nodes[*j].id);
            map.insert(s.id, old.unwrap_or_else(&mut fresh));
        }
        for (i, s) in self.connectors.iter().enumerate() {
            let old = old_connectors.get(i).map(|j| page.connectors[*j].id);
            map.insert(s.id, old.unwrap_or_else(&mut fresh));
        }
        let mut new_nodes = vec![];
        for (i, s) in self.nodes.iter().enumerate() {
            let old = old_nodes.get(i).map(|j| &page.nodes[*j]);
            let mut n = s.clone();
            n.id = map[&s.id];
            n.group = s.group.and_then(|g| groups.get(&g).copied());
            n.layer = old.map_or(layer, |o| o.layer);
            n.rect.x += dx;
            n.rect.y += dy;
            new_nodes.push(n);
        }
        let mut new_connectors = vec![];
        for (i, s) in self.connectors.iter().enumerate() {
            let old = old_connectors.get(i).map(|j| &page.connectors[*j]);
            let mut c = s.clone();
            c.id = map[&s.id];
            c.group = s.group.and_then(|g| groups.get(&g).copied());
            c.layer = old.map_or(layer, |o| o.layer);
            c.shift(dx, dy);
            for e in [&mut c.start, &mut c.end] {
                e.retarget(&map);
            }
            new_connectors.push(c);
        }
        // 残らない図形・線につないだ外の線は、つないでいた位置で切り離す
        let kept: HashSet<Id> = map.values().copied().collect();
        let old_connector_ids: HashSet<Id> = (old_connectors.iter())
            .map(|i| page.connectors[*i].id)
            .collect();
        let removed: HashSet<Id> = (old_nodes.iter().map(|i| page.nodes[*i].id))
            .chain(old_connector_ids.iter().copied())
            .filter(|id| !kept.contains(id))
            .collect();
        let outside = |c: &Connector| {
            !old_connector_ids.contains(&c.id)
                && [c.start, c.end]
                    .iter()
                    .any(|e| e.target().is_some_and(|t| removed.contains(&t)))
        };
        if page.connectors.iter().any(outside) {
            let before = Document {
                nodes: page.nodes.clone(),
                connectors: page.connectors.clone(),
                ..Default::default()
            };
            let ends = before.line_ends();
            for (c, ends) in page.connectors.iter_mut().zip(ends) {
                if outside(c) {
                    c.detach(ends, |id| !removed.contains(&id));
                }
            }
        }
        for g in old_inner {
            page.groups.remove(&g);
        }
        for g in &self.inner {
            let Some(info) = self.infos.get(g) else {
                continue;
            };
            page.groups.insert(
                groups[g],
                GroupInfo {
                    parent: info.parent.and_then(|p| groups.get(&p).copied()),
                    head: info.head.and_then(|h| map.get(&h).copied()),
                    folded: info.folded,
                    other: (info.other.iter())
                        .filter_map(|(id, r)| Some((*map.get(id)?, *r)))
                        .collect(),
                },
            );
        }
        // 元の重なり順の位置に入れ直す
        let at = first;
        let old_ids: HashSet<_> = old_nodes.iter().map(|i| page.nodes[*i].id).collect();
        let nodes = &mut *page.nodes;
        let connectors = &mut *page.connectors;
        let before_count = nodes[..at]
            .iter()
            .filter(|n| old_ids.contains(&n.id))
            .count();
        nodes.retain(|n| !old_ids.contains(&n.id));
        let at = at - before_count;
        nodes.splice(at..at, new_nodes);
        let at = old_connectors.first().copied().unwrap_or(connectors.len());
        let at = at.min(connectors.len());
        let before_count = connectors[..at]
            .iter()
            .filter(|c| old_connector_ids.contains(&c.id))
            .count();
        connectors.retain(|c| !old_connector_ids.contains(&c.id));
        let at = (at - before_count).min(connectors.len());
        connectors.splice(at..at, new_connectors);
    }
}

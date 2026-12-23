//! グループの編集とリンクしたコピーへの反映。
//!
//! グループを複製・貼り付けすると、コピーは元のグループと同じリンクを持つ。グループの編集
//! （`isolate` で表示した一つのグループだけを編集する）を終えるときに `sync_group` を呼ぶと、
//! 同じリンクのグループ（ほかのページを含む）を編集したグループと同じ内容に置き換える。
//! コピーの位置・レイヤーと、外からつないだ線（同じ順番の図形へ）は保つ。
use crate::*;
use std::collections::{HashMap, HashSet};

impl Document {
    /// グループのリンク（複製・貼り付けしたグループどうしで同じ値）。
    pub fn link_of(&self, group: Id) -> Id {
        self.links.get(&group).copied().unwrap_or(group)
    }
    /// 図形・線が属するグループ。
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
        let (nodes, connectors) = members(&self.nodes, &self.connectors, group);
        nodes
            .iter()
            .map(|i| self.nodes[*i].id)
            .chain(connectors.iter().map(|i| self.connectors[*i].id))
            .collect()
    }
    /// 同じリンクのほかのグループの数（全ページ）。
    pub fn linked_copies(&self, group: Id) -> usize {
        let link = self.link_of(group);
        self.nodes
            .iter()
            .chain(self.pages.iter().flat_map(|p| &p.nodes))
            .filter_map(|n| n.group)
            .filter(|g| *g != group && self.link_of(*g) == link)
            .collect::<HashSet<_>>()
            .len()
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
        doc
    }
    /// 編集したグループ `group` の内容を、同じリンクのグループへ反映する。`before` は編集を
    /// 始める前の文書で、コピーの位置合わせに使う。反映したグループの数を返す。
    pub fn sync_group(&mut self, before: &Document, group: Id) -> usize {
        let (src_nodes, src_connectors) = members(&self.nodes, &self.connectors, group);
        let source_nodes: Vec<Node> = src_nodes.iter().map(|i| self.nodes[*i].clone()).collect();
        let source_connectors: Vec<Connector> = src_connectors
            .iter()
            .map(|i| self.connectors[*i].clone())
            .collect();
        // コピーの位置は、編集前の先頭の図形からのずれで合わせる
        let Some(reference) = before
            .nodes
            .iter()
            .find(|n| n.group == Some(group))
            .or(source_nodes.first())
            .map(|n| Point::new(n.rect.x, n.rect.y))
        else {
            return 0;
        };
        let link = self.link_of(group);
        let template = Template {
            group,
            nodes: source_nodes,
            connectors: source_connectors,
            reference,
        };
        let mut count = 0;
        let mut next_id = self.next_id;
        let links = self.links.clone();
        let link_of = |g: Id| links.get(&g).copied().unwrap_or(g);
        count += template.apply(&mut self.nodes, &mut self.connectors, &mut next_id, |g| {
            link_of(g) == link
        });
        for page in &mut self.pages {
            count += template.apply(&mut page.nodes, &mut page.connectors, &mut next_id, |g| {
                link_of(g) == link
            });
        }
        self.next_id = next_id;
        count
    }
    /// 貼り付けたグループのリンクを決める。同じ構成のグループが貼り付け先にあればリンクし、
    /// なければ（別の文書から貼り付けた等）新しいリンクにする。
    pub(crate) fn link_pasted(&mut self, source: &Document, groups: &HashMap<Id, Id>) {
        for (old, new) in groups {
            let link = source.link_of(*old);
            let pasted = signature(&source.nodes, *old);
            let matched = self
                .nodes
                .iter()
                .filter_map(|n| n.group)
                .filter(|g| g != new && !groups.values().any(|v| v == g))
                .collect::<HashSet<_>>()
                .into_iter()
                .any(|g| self.link_of(g) == link && signature(&self.nodes, g) == pasted);
            self.links.insert(*new, if matched { link } else { *new });
        }
    }
}
/// グループの図形の構成（形・素材の並び）。
fn signature(nodes: &[Node], group: Id) -> Vec<(Shape, Option<Id>)> {
    nodes
        .iter()
        .filter(|n| n.group == Some(group))
        .map(|n| (n.shape, n.asset))
        .collect()
}
/// グループの図形と線の番号（配列の順）。
fn members(nodes: &[Node], connectors: &[Connector], group: Id) -> (Vec<usize>, Vec<usize>) {
    let node_index: Vec<usize> = (0..nodes.len())
        .filter(|i| nodes[*i].group == Some(group))
        .collect();
    let ids: HashSet<_> = node_index.iter().map(|i| nodes[*i].id).collect();
    let connector_index = (0..connectors.len())
        .filter(|i| {
            let c = &connectors[*i];
            c.group == Some(group)
                || matches!((c.start, c.end), (Endpoint::Attached { node: a, .. }, Endpoint::Attached { node: b, .. }) if ids.contains(&a) && ids.contains(&b))
        })
        .collect();
    (node_index, connector_index)
}
struct Template {
    group: Id,
    nodes: Vec<Node>,
    connectors: Vec<Connector>,
    reference: Point,
}
impl Template {
    fn apply(
        &self,
        nodes: &mut Vec<Node>,
        connectors: &mut Vec<Connector>,
        next_id: &mut Id,
        linked: impl Fn(Id) -> bool,
    ) -> usize {
        let mut targets = vec![];
        for g in nodes.iter().filter_map(|n| n.group) {
            if g != self.group && linked(g) && !targets.contains(&g) {
                targets.push(g);
            }
        }
        for &target in &targets {
            self.replace(nodes, connectors, next_id, target);
        }
        targets.len()
    }
    fn replace(
        &self,
        nodes: &mut Vec<Node>,
        connectors: &mut Vec<Connector>,
        next_id: &mut Id,
        target: Id,
    ) {
        let (old_nodes, old_connectors) = members(nodes, connectors, target);
        let Some(&first) = old_nodes.first() else {
            return;
        };
        let dx = nodes[first].rect.x - self.reference.x;
        let dy = nodes[first].rect.y - self.reference.y;
        let layer = nodes[first].layer;
        let mut fresh = || {
            let id = *next_id;
            *next_id += 1;
            id
        };
        let mut map = HashMap::new();
        let mut new_nodes = vec![];
        for (i, s) in self.nodes.iter().enumerate() {
            let old = old_nodes.get(i).map(|j| &nodes[*j]);
            let mut n = s.clone();
            n.id = old.map_or_else(&mut fresh, |o| o.id);
            n.group = Some(target);
            n.layer = old.map_or(layer, |o| o.layer);
            n.rect.x += dx;
            n.rect.y += dy;
            map.insert(s.id, n.id);
            new_nodes.push(n);
        }
        let mut new_connectors = vec![];
        for (i, s) in self.connectors.iter().enumerate() {
            let old = old_connectors.get(i).map(|j| &connectors[*j]);
            let mut c = s.clone();
            c.id = old.map_or_else(&mut fresh, |o| o.id);
            c.group = s.group.map(|_| target);
            c.layer = old.map_or(layer, |o| o.layer);
            for e in [&mut c.start, &mut c.end] {
                match e {
                    Endpoint::Attached { node, .. } => {
                        if let Some(id) = map.get(node) {
                            *node = *id;
                        }
                    }
                    Endpoint::Free(p) => {
                        p.x += dx;
                        p.y += dy;
                    }
                }
            }
            for p in &mut c.waypoints {
                p.x += dx;
                p.y += dy;
            }
            new_connectors.push(c);
        }
        // 残らない図形につないだ外の線は、つないでいた位置で切り離す
        let kept: HashSet<_> = new_nodes.iter().map(|n| n.id).collect();
        let removed: HashMap<Id, Node> = old_nodes
            .iter()
            .map(|i| nodes[*i].clone())
            .filter(|n| !kept.contains(&n.id))
            .map(|n| (n.id, n))
            .collect();
        let old_connector_ids: HashSet<_> =
            old_connectors.iter().map(|i| connectors[*i].id).collect();
        for c in connectors.iter_mut() {
            if old_connector_ids.contains(&c.id) {
                continue;
            }
            for e in [&mut c.start, &mut c.end] {
                if let Endpoint::Attached { node, side } = *e
                    && let Some(n) = removed.get(&node)
                {
                    *e = Endpoint::Free(ports::point(n, side));
                }
            }
        }
        // 元の重なり順の位置に入れ直す
        let at = first;
        let old_ids: HashSet<_> = old_nodes.iter().map(|i| nodes[*i].id).collect();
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

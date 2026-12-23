//! レイヤー（表示・非表示と、レイヤー単位の描画順）。
//!
//! 図形・線はどれか一つのレイヤーに属し、`Document::layers` の奥（先頭）のレイヤーから順に描く。
//! 「最前面へ」「最背面へ」などの順序は同じレイヤーの中での順序になる。
use crate::*;

impl Document {
    pub fn layer(&self, id: Id) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }
    /// レイヤーが表示中か（見つからないレイヤーは表示扱い）。
    pub fn layer_visible(&self, id: Id) -> bool {
        self.layer(id).is_none_or(|l| l.visible)
    }
    /// 図形・線が見えているか（非表示のレイヤーにあるものは選べない）。
    pub fn is_visible(&self, id: Id) -> bool {
        if let Some(n) = self.node(id) {
            return self.layer_visible(n.layer);
        }
        self.connectors
            .iter()
            .find(|c| c.id == id)
            .is_none_or(|c| self.layer_visible(c.layer))
    }
    /// レイヤーの重なり順（奥が 0）。
    pub fn layer_rank(&self, id: Id) -> usize {
        self.layers.iter().position(|l| l.id == id).unwrap_or(0)
    }
    /// 描く順の図形の番号（レイヤーの奥から、同じレイヤーは配列の順）。非表示は除く。
    pub fn node_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.nodes.len())
            .filter(|i| self.layer_visible(self.nodes[*i].layer))
            .collect();
        order.sort_by_key(|i| self.layer_rank(self.nodes[*i].layer));
        order
    }
    /// 描く順の線の番号。
    pub fn connector_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.connectors.len())
            .filter(|i| self.layer_visible(self.connectors[*i].layer))
            .collect();
        order.sort_by_key(|i| self.layer_rank(self.connectors[*i].layer));
        order
    }
    /// 新しいレイヤーを今のレイヤーの手前に足し、今のレイヤーにする。
    pub fn add_layer(&mut self, name: String) -> Result<Id> {
        if name.trim().is_empty() || name.len() > 1024 {
            return Err("レイヤー名は 1～1024 バイトで指定してください".into());
        }
        if self.layers.len() >= 1000 {
            return Err("レイヤーは 1000 枚までです".into());
        }
        let id = self.id();
        let at = self.layer_rank(self.active_layer) + 1;
        self.layers.insert(
            at.min(self.layers.len()),
            Layer {
                id,
                name,
                visible: true,
            },
        );
        self.active_layer = id;
        Ok(id)
    }
    /// レイヤーを削除する。中の図形・線は一つ奥のレイヤーへ移す（最後のレイヤーは消せない）。
    pub fn delete_layer(&mut self, id: Id) -> Result<()> {
        if self.layers.len() <= 1 {
            return Err("最後のレイヤーは削除できません".into());
        }
        let rank = self
            .layers
            .iter()
            .position(|l| l.id == id)
            .ok_or("レイヤーが見つかりません")?;
        self.layers.remove(rank);
        let to = self.layers[rank.saturating_sub(1)].id;
        self.reassign_layer(id, to);
        if self.active_layer == id {
            self.active_layer = to;
        }
        Ok(())
    }
    fn reassign_layer(&mut self, from: Id, to: Id) {
        for n in self
            .nodes
            .iter_mut()
            .chain(self.pages.iter_mut().flat_map(|p| &mut p.nodes))
        {
            if n.layer == from {
                n.layer = to;
            }
        }
        for c in self
            .connectors
            .iter_mut()
            .chain(self.pages.iter_mut().flat_map(|p| &mut p.connectors))
        {
            if c.layer == from {
                c.layer = to;
            }
        }
    }
    pub fn rename_layer(&mut self, id: Id, name: String) -> Result<()> {
        if name.trim().is_empty() || name.len() > 1024 {
            return Err("レイヤー名は 1～1024 バイトで指定してください".into());
        }
        let layer = self
            .layers
            .iter_mut()
            .find(|l| l.id == id)
            .ok_or("レイヤーが見つかりません")?;
        layer.name = name;
        Ok(())
    }
    pub fn set_layer_visible(&mut self, id: Id, visible: bool) {
        if let Some(l) = self.layers.iter_mut().find(|l| l.id == id) {
            l.visible = visible;
        }
    }
    /// レイヤーの重なり順を入れ替える（`up` は手前へ）。動かせたら `true`。
    pub fn move_layer(&mut self, id: Id, up: bool) -> bool {
        let Some(i) = self.layers.iter().position(|l| l.id == id) else {
            return false;
        };
        let j = if up { i + 1 } else { i.wrapping_sub(1) };
        if j >= self.layers.len() {
            return false;
        }
        self.layers.swap(i, j);
        true
    }
    /// 選んだ図形・線を別のレイヤーへ移す。図形をつなぐグループの線も一緒に移す。
    pub fn move_to_layer(&mut self, ids: &[Id], layer: Id) {
        if self.layer(layer).is_none() {
            return;
        }
        let ids = self.expanded_selection(ids);
        for n in &mut self.nodes {
            if ids.contains(&n.id) {
                n.layer = layer;
            }
        }
        for c in &mut self.connectors {
            if ids.contains(&c.id) {
                c.layer = layer;
            }
        }
    }
    pub(crate) fn validate_layers(&self, all: &HashSet<Id>) -> Result<()> {
        let mut seen = HashSet::new();
        if self.layers.is_empty() || self.layers.len() > 1000 {
            return Err("レイヤーの数が不正です".into());
        }
        for l in &self.layers {
            if l.name.trim().is_empty()
                || l.name.len() > 1024
                || !seen.insert(l.id)
                || (l.id != 0 && (l.id >= self.next_id || all.contains(&l.id)))
            {
                return Err("レイヤーの設定が不正です".into());
            }
        }
        if !seen.contains(&self.active_layer)
            || self
                .nodes
                .iter()
                .chain(self.pages.iter().flat_map(|p| &p.nodes))
                .any(|n| !seen.contains(&n.layer))
            || self
                .connectors
                .iter()
                .chain(self.pages.iter().flat_map(|p| &p.connectors))
                .any(|c| !seen.contains(&c.layer))
        {
            return Err("レイヤーに対応しない図形・線があります".into());
        }
        for (group, link) in &self.links {
            if *group == 0 || *link == 0 || *group >= self.next_id || *link >= self.next_id {
                return Err("グループのリンクが不正です".into());
            }
        }
        Ok(())
    }
}

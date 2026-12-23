//! レイヤー（表示・非表示と、レイヤー単位の描画順）。
//!
//! 図形・線はどれか一つのレイヤーに属し、`Document::layers` の奥（先頭）のレイヤーから順に描く。
//! 「最前面へ」「最背面へ」などの順序は同じレイヤーの中での順序になる。
use crate::*;

/// レイヤーの付け替えの途中の印（ID は 10^12 までなので重ならない）。
const MOVED: Id = 1 << 62;

impl Document {
    pub fn layer(&self, id: Id) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }
    /// レイヤーが表示中か（見つからないレイヤーは表示扱い）。
    pub fn layer_visible(&self, id: Id) -> bool {
        self.layer(id).is_none_or(|l| l.visible)
    }
    /// 図形・線が見えているか（非表示のレイヤー・折りたたんだ容器にあるものは選べない）。
    pub fn is_visible(&self, id: Id) -> bool {
        if self.folded_away().contains_key(&id) {
            return false;
        }
        self.on_visible_layer(id)
    }
    /// 図形・線のレイヤーが表示されているか（折りたたみは見ない）。
    pub fn on_visible_layer(&self, id: Id) -> bool {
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
        // このページだけのレイヤーなら、ほかのページには同じレイヤーがない
        let own = self.pages[self.active_page].layers.is_some();
        let mut pages: Vec<&mut Page> = (self.pages.iter_mut())
            .filter(|p| !own && p.layers.is_none())
            .collect();
        for n in (self.nodes.iter_mut()).chain(pages.iter_mut().flat_map(|p| &mut p.nodes)) {
            if n.layer == from {
                n.layer = to;
            }
        }
        for c in
            (self.connectors.iter_mut()).chain(pages.iter_mut().flat_map(|p| &mut p.connectors))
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
        let ids = self.with_contents(&self.expanded_selection(ids));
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
    /// 編集中のページが、ほかのページと別のレイヤーを持つか。
    pub fn own_layers(&self) -> bool {
        self.pages[self.active_page].layers.is_some()
    }
    /// 編集中のページのレイヤーを、このページだけのものにする・全ページ共通に戻す。戻すときは、
    /// 共通のレイヤーにないもの（名前が違うもの）を共通のレイヤーの手前に足す。
    pub fn set_own_layers(&mut self, own: bool) {
        if own == self.own_layers() {
            return;
        }
        if own {
            self.shared_layers = Some(self.current_layers());
            self.pages[self.active_page].layers = Some(PageLayers::default());
            return;
        }
        let page = self.current_layers();
        self.pages[self.active_page].layers = None;
        let shared = self.shared_layers.take().unwrap_or_default();
        (self.layers, self.active_layer) = (shared.layers, shared.active);
        for l in page.layers {
            let found = (self.layers.iter())
                .find(|s| s.name == l.name)
                .map(|s| s.id);
            let to = found.unwrap_or_else(|| {
                let taken = self.layer(l.id).is_some();
                let id = if taken { self.id() } else { l.id };
                self.layers.push(Layer { id, ..l.clone() });
                id
            });
            if l.id == page.active {
                self.active_layer = to;
            }
            // 移した先の番号が、まだ移していないレイヤーと重ならないよう一度に付け替える
            for layer in (self.nodes.iter_mut().map(|n| &mut n.layer))
                .chain(self.connectors.iter_mut().map(|c| &mut c.layer))
            {
                if *layer == l.id {
                    *layer = to | MOVED;
                }
            }
        }
        for layer in (self.nodes.iter_mut().map(|n| &mut n.layer))
            .chain(self.connectors.iter_mut().map(|c| &mut c.layer))
        {
            *layer &= !MOVED;
        }
    }
    fn current_layers(&self) -> PageLayers {
        PageLayers {
            layers: self.layers.clone(),
            active: self.active_layer,
        }
    }
    /// 編集中のページのレイヤーを、ページか共通の控えにしまう。
    pub(crate) fn park_layers(&mut self) {
        let now = PageLayers {
            layers: std::mem::take(&mut self.layers),
            active: self.active_layer,
        };
        match &mut self.pages[self.active_page].layers {
            Some(own) => *own = now,
            None => self.shared_layers = Some(now),
        }
    }
    /// `park_layers` でしまったものから、編集中のページのレイヤーを取り出す。
    pub(crate) fn unpark_layers(&mut self) {
        let now = match &mut self.pages[self.active_page].layers {
            Some(own) => std::mem::take(own),
            None => self.shared_layers.take().unwrap_or_default(),
        };
        (self.layers, self.active_layer) = (now.layers, now.active);
    }
    /// ページのレイヤー（奥から）と、今のレイヤー。
    pub fn page_layers(&self, page: usize) -> (&[Layer], Id) {
        let stored = match &self.pages[page].layers {
            _ if page == self.active_page => None,
            Some(own) => Some(own),
            None => self.shared_layers.as_ref(),
        };
        stored.map_or((&self.layers, self.active_layer), |s| (&s.layers, s.active))
    }
    fn validate_layer_list(
        &self,
        (layers, active): (&[Layer], Id),
        all: &HashSet<Id>,
    ) -> Result<HashSet<Id>> {
        let mut seen = HashSet::new();
        if layers.is_empty() || layers.len() > 1000 {
            return Err("レイヤーの数が不正です".into());
        }
        for l in layers {
            if l.name.trim().is_empty()
                || l.name.len() > 1024
                || !seen.insert(l.id)
                || (l.id != 0 && (l.id >= self.next_id || all.contains(&l.id)))
            {
                return Err("レイヤーの設定が不正です".into());
            }
        }
        if !seen.contains(&active) {
            return Err("今のレイヤーが見つかりません".into());
        }
        Ok(seen)
    }
    pub(crate) fn validate_layers(&self, all: &HashSet<Id>) -> Result<()> {
        if self.shared_layers.is_some() != self.own_layers() {
            return Err("ページのレイヤーの設定が不正です".into());
        }
        let own = &self.pages[self.active_page].layers;
        if own.as_ref().is_some_and(|l| *l != PageLayers::default()) {
            return Err("編集中のページのレイヤーが重複しています".into());
        }
        if let Some(shared) = &self.shared_layers {
            self.validate_layer_list((&shared.layers, shared.active), all)?;
        }
        for (i, page) in self.pages.iter().enumerate() {
            let (nodes, connectors) = if i == self.active_page {
                (&self.nodes, &self.connectors)
            } else {
                (&page.nodes, &page.connectors)
            };
            let seen = self.validate_layer_list(self.page_layers(i), all)?;
            if nodes.iter().any(|n| !seen.contains(&n.layer))
                || connectors.iter().any(|c| !seen.contains(&c.layer))
            {
                return Err("レイヤーに対応しない図形・線があります".into());
            }
        }
        for (group, link) in &self.links {
            if *group == 0 || *link == 0 || *group >= self.next_id || *link >= self.next_id {
                return Err("グループのリンクが不正です".into());
            }
        }
        Ok(())
    }
}

//! レイヤーの一覧（表示・非表示、重なり順）とグループの編集。
use super::*;
use std::collections::HashSet;
use windows::core::PWSTR;

pub const LIST: u16 = 105;
pub const ADD: u16 = 79;
pub const REMOVE: u16 = 80;
pub const UP: u16 = 81;
pub const DOWN: u16 = 82;
pub const MOVE_HERE: u16 = 83;
pub const EDIT_GROUP: u16 = 84;
pub const EXIT_GROUP: u16 = 85;
pub const UNLINK: u16 = 86;
/// レイヤーの一覧の高さ（パレットの下に置く）。
pub const PANEL: i32 = 196;

/// グループの編集中の状態。
pub struct Editing {
    pub group: Id,
    /// 編集を始めたときの文書（コピーの位置合わせに使う）。
    pub start: Document,
}

impl Tab {
    /// 選べる図形・線（非表示のレイヤーと、グループの編集中はグループの外を除く）。
    pub(super) fn allowed(&self) -> impl Fn(Id) -> bool + '_ {
        let members: Option<HashSet<Id>> = self
            .editing
            .as_ref()
            .map(|e| self.doc.group_members(e.group).into_iter().collect());
        move |id| self.doc.is_visible(id) && members.as_ref().is_none_or(|m| m.contains(&id))
    }
    /// クリックで選ぶ単位。グループの編集中はグループの中の一つずつを選ぶ。
    pub(super) fn expand(&self, ids: &[Id]) -> Vec<Id> {
        if self.editing.is_some() {
            let allowed = self.allowed();
            ids.iter().copied().filter(|id| allowed(*id)).collect()
        } else {
            self.doc.expanded_selection(ids)
        }
    }
    /// 選べない図形への接続は、その位置での自由な端にする。
    pub(super) fn usable(&self, e: Endpoint) -> Endpoint {
        match e {
            Endpoint::Attached { node, .. } if !self.allowed()(node) => {
                Endpoint::Free(self.doc.endpoint(e))
            }
            _ => e,
        }
    }
    /// 画面に描く文書（グループの編集中はそのグループだけ）。
    pub(super) fn view(&self) -> Document {
        match &self.editing {
            Some(e) => self.doc.isolate(e.group),
            None => self.doc.clone(),
        }
    }
    /// グループの編集中に足した図形・線をグループに入れる。
    pub(super) fn adopt(&mut self, ids: &[Id]) {
        let Some(group) = self.editing.as_ref().map(|e| e.group) else {
            return;
        };
        let mut old = HashSet::new();
        for n in &mut self.doc.nodes {
            if ids.contains(&n.id) {
                if let Some(g) = n.group.filter(|g| *g != group) {
                    old.insert(g);
                }
                n.group = Some(group);
            }
        }
        for c in &mut self.doc.connectors {
            if ids.contains(&c.id) {
                if let Some(g) = c.group.filter(|g| *g != group) {
                    old.insert(g);
                }
                c.group = Some(group);
            }
        }
        for g in old {
            self.doc.links.remove(&g);
        }
    }
}

impl App {
    pub(super) fn create_layer_panel(&mut self) -> Result<()> {
        self.control(
            w!("STATIC"),
            "レイヤー（✓ 表示・上が手前）",
            0,
            WINDOW_STYLE(0),
            (6, -PANEL, 248, 18),
        )?;
        self.layer_list = self.control(
            WC_LISTVIEWW,
            "",
            LIST,
            WS_BORDER
                | WS_TABSTOP
                | WINDOW_STYLE(
                    LVS_REPORT
                        | LVS_SINGLESEL
                        | LVS_SHOWSELALWAYS
                        | LVS_NOCOLUMNHEADER
                        | LVS_EDITLABELS,
                ),
            (6, -PANEL + 18, 248, 140),
        )?;
        unsafe {
            SendMessageW(
                self.layer_list,
                LVM_SETEXTENDEDLISTVIEWSTYLE,
                Some(WPARAM(0)),
                Some(LPARAM(
                    (LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize,
                )),
            );
            let col = LVCOLUMNW {
                mask: LVCF_WIDTH,
                cx: (220. * self.dpi) as i32,
                ..Default::default()
            };
            SendMessageW(
                self.layer_list,
                LVM_INSERTCOLUMNW,
                Some(WPARAM(0)),
                Some(LPARAM(&col as *const _ as isize)),
            );
        }
        for (i, (id, text)) in [
            (ADD, "追加"),
            (REMOVE, "削除"),
            (UP, "▲"),
            (DOWN, "▼"),
            (MOVE_HERE, "選択を移動"),
        ]
        .into_iter()
        .enumerate()
        {
            let (x, w) = match i {
                0 => (6, 44),
                1 => (52, 44),
                2 => (98, 34),
                3 => (134, 34),
                _ => (170, 84),
            };
            self.control(w!("BUTTON"), text, id, WS_TABSTOP, (x, -34, w, 28))?;
        }
        Ok(())
    }
    /// 文書のレイヤーを一覧へ反映する（変わったときだけ作り直す）。
    pub(super) fn refresh_layers(&mut self) {
        let doc = &self.tabs[self.tab].doc;
        let key = (
            doc.layers.clone(),
            doc.active_layer,
            self.tabs[self.tab].uid,
        );
        if self.layer_shown.as_ref() == Some(&key) {
            return;
        }
        self.layer_updating = true;
        unsafe {
            SendMessageW(self.layer_list, LVM_DELETEALLITEMS, None, None);
            // 上の行ほど手前のレイヤー
            for (row, layer) in doc.layers.iter().rev().enumerate() {
                let text = HSTRING::from(layer.name.as_str());
                let item = LVITEMW {
                    mask: LVIF_TEXT,
                    iItem: row as i32,
                    pszText: PWSTR(text.as_ptr() as *mut _),
                    ..Default::default()
                };
                SendMessageW(
                    self.layer_list,
                    LVM_INSERTITEMW,
                    None,
                    Some(LPARAM(&item as *const _ as isize)),
                );
                let mut state = LVITEMW {
                    stateMask: LIST_VIEW_ITEM_STATE_FLAGS(
                        LVIS_STATEIMAGEMASK.0 | LVIS_SELECTED.0 | LVIS_FOCUSED.0,
                    ),
                    state: LIST_VIEW_ITEM_STATE_FLAGS(
                        (u32::from(layer.visible) + 1) << 12
                            | if layer.id == doc.active_layer {
                                LVIS_SELECTED.0 | LVIS_FOCUSED.0
                            } else {
                                0
                            },
                    ),
                    ..Default::default()
                };
                SendMessageW(
                    self.layer_list,
                    LVM_SETITEMSTATE,
                    Some(WPARAM(row)),
                    Some(LPARAM(&mut state as *mut _ as isize)),
                );
            }
        }
        self.layer_updating = false;
        self.layer_shown = Some(key);
    }
    fn layer_at(&self, row: usize) -> Option<Id> {
        let layers = &self.tabs[self.tab].doc.layers;
        layers.iter().rev().nth(row).map(|l| l.id)
    }
    /// 一覧の通知（チェックで表示を切り替え、選んだ行を今のレイヤーに、名前の変更）。
    pub(super) fn layer_notify(&mut self, header: &NMHDR, lp: LPARAM) -> LRESULT {
        if self.layer_updating {
            return LRESULT(0);
        }
        match header.code {
            LVN_ITEMCHANGED => {
                let nm = unsafe { &*(lp.0 as *const NMLISTVIEW) };
                let Some(id) = usize::try_from(nm.iItem)
                    .ok()
                    .and_then(|r| self.layer_at(r))
                else {
                    return LRESULT(0);
                };
                let (new, old) = (nm.uNewState, nm.uOldState);
                let image = LVIS_STATEIMAGEMASK.0;
                if (new ^ old) & image != 0 && old & image != 0 {
                    let visible = (new & image) >> 12 == 2;
                    self.edit_layers(|doc| doc.set_layer_visible(id, visible));
                    // 隠したものは選べない
                    let tab = &mut self.tabs[self.tab];
                    let doc = &tab.doc;
                    tab.selected.retain(|s| doc.is_visible(*s));
                    self.properties();
                } else if new & LVIS_SELECTED.0 != 0 && old & LVIS_SELECTED.0 == 0 {
                    self.edit_layers(|doc| doc.active_layer = id);
                }
            }
            LVN_ENDLABELEDITW => {
                let nm = unsafe { &*(lp.0 as *const NMLVDISPINFOW) };
                if !nm.item.pszText.is_null()
                    && let Some(id) = usize::try_from(nm.item.iItem)
                        .ok()
                        .and_then(|r| self.layer_at(r))
                {
                    let name = unsafe { nm.item.pszText.to_string() }.unwrap_or_default();
                    let mut error = None;
                    self.edit_layers(|doc| error = doc.rename_layer(id, name).err());
                    if let Some(e) = error {
                        self.status(&e);
                    }
                }
            }
            _ => {}
        }
        LRESULT(0)
    }
    /// レイヤーを変えて履歴に残し、表示を更新する。
    fn edit_layers(&mut self, f: impl FnOnce(&mut Document)) {
        let tab = self.current();
        let before = tab.doc.clone();
        f(&mut tab.doc);
        tab.history.commit(before, &tab.doc);
        self.layer_shown = None;
        self.refresh_tabs();
        self.invalidate();
    }
    /// レイヤー・グループの編集のコマンド。扱ったら `true`。
    pub(super) fn layer_command(&mut self, id: u16) -> bool {
        match id {
            ADD => {
                let n = self.tabs[self.tab].doc.layers.len() + 1;
                let mut error = None;
                self.edit_layers(|doc| error = doc.add_layer(format!("レイヤー {n}")).err());
                if let Some(e) = error {
                    self.status(&e);
                }
            }
            REMOVE => {
                let active = self.tabs[self.tab].doc.active_layer;
                let mut error = None;
                self.edit_layers(|doc| error = doc.delete_layer(active).err());
                self.status(
                    error
                        .as_deref()
                        .unwrap_or("レイヤーを削除し、中の図形は一つ奥のレイヤーへ移しました"),
                );
            }
            UP | DOWN => {
                let active = self.tabs[self.tab].doc.active_layer;
                self.edit_layers(|doc| {
                    doc.move_layer(active, id == UP);
                });
            }
            MOVE_HERE => {
                let tab = &self.tabs[self.tab];
                if tab.selected.is_empty() {
                    self.status("レイヤーへ移す図形・線を選んでください");
                    return true;
                }
                let ids = tab.selected.clone();
                let layer = tab.doc.active_layer;
                self.edit_layers(|doc| doc.move_to_layer(&ids, layer));
            }
            EDIT_GROUP => self.enter_group(),
            EXIT_GROUP => self.exit_group(),
            UNLINK => {
                let tab = &self.tabs[self.tab];
                let groups: HashSet<Id> = tab
                    .selected
                    .iter()
                    .filter_map(|id| tab.doc.group_of(*id))
                    .collect();
                if groups.is_empty() {
                    self.status("リンクを解除するグループを選んでください");
                    return true;
                }
                self.edit_layers(|doc| {
                    for g in groups {
                        doc.unlink_group(g);
                    }
                });
                self.status("グループのリンクを解除しました（編集はほかのコピーへ反映しません）");
            }
            _ => return false,
        }
        true
    }
    /// 選んだグループの編集を始める（そのグループだけを表示する）。
    pub(super) fn enter_group(&mut self) {
        let tab = &self.tabs[self.tab];
        if tab.editing.is_some() {
            return;
        }
        let Some(group) = tab.selected.iter().find_map(|id| tab.doc.group_of(*id)) else {
            self.status("編集するグループを選んでください");
            return;
        };
        let copies = tab.doc.linked_copies(group);
        let tab = self.current();
        tab.editing = Some(Editing {
            group,
            start: tab.doc.clone(),
        });
        tab.selected.clear();
        self.properties();
        self.invalidate();
        self.status(&format!(
            "グループを編集中（リンクしたコピー {copies} 個に反映） / Esc・空白をダブルクリックで終了"
        ));
    }
    /// グループの編集を終え、リンクしたコピーへ反映する。
    pub(super) fn exit_group(&mut self) {
        let tab = self.current();
        let Some(editing) = tab.editing.take() else {
            return;
        };
        let before = tab.doc.clone();
        let count = tab.doc.sync_group(&editing.start, editing.group);
        tab.history.commit(before, &tab.doc);
        tab.selected = tab
            .doc
            .expanded_selection(&tab.doc.group_members(editing.group));
        self.properties();
        self.refresh_tabs();
        self.invalidate();
        self.status(&format!(
            "グループの編集を終了しました（コピー {count} 個に反映）"
        ));
    }
}

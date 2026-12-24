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
pub const CONTAIN: u16 = 88;
pub const LEAVE: u16 = 89;
pub const FOLD: u16 = 90;
pub const OWN: u16 = 91;
/// 折りたたみのつまみの、容器の左上からの位置と大きさ（画面の DIP）。
const FOLD_AT: f64 = 3.;
const FOLD_SIZE: f64 = 13.;
/// レイヤーの一覧の高さ（パレットの下に置く）。
pub const PANEL: i32 = 170 + chrome::STATUS;

/// グループの編集中の状態。
pub struct Editing {
    pub group: Id,
    /// 編集を始めたときの文書（コピーの位置合わせに使う）。
    pub start: Document,
    /// 外側のグループの編集（中のグループの編集に進んだとき）。
    pub outer: Option<Box<Editing>>,
}

impl Tab {
    /// 選べる図形・線（非表示のレイヤーと、グループの編集中はグループの外を除く）。
    pub(super) fn allowed(&self) -> impl Fn(Id) -> bool + '_ {
        let members: Option<HashSet<Id>> = self
            .editing
            .as_ref()
            .map(|e| self.doc.group_members(e.group).into_iter().collect());
        let folded = self.doc.folded_away();
        move |id| {
            !folded.contains_key(&id)
                && self.doc.on_visible_layer(id)
                && members.as_ref().is_none_or(|m| m.contains(&id))
        }
    }
    /// 編集中のグループ。
    pub(super) fn scope(&self) -> Option<Id> {
        self.editing.as_ref().map(|e| e.group)
    }
    /// クリックで選ぶ単位。グループの編集中は、その中の図形・グループを一つずつ選ぶ。
    pub(super) fn expand(&self, ids: &[Id]) -> Vec<Id> {
        let mut out = self.doc.expanded_in(ids, self.scope());
        if self.editing.is_some() {
            let allowed = self.allowed();
            out.retain(|id| allowed(*id));
        }
        out
    }
    /// 選べない図形への接続は、その位置での自由な端にする。
    pub(super) fn usable(&self, e: Endpoint) -> Endpoint {
        match e {
            Endpoint::Free(_) => e,
            _ if e.target().is_some_and(self.allowed()) => e,
            _ => Endpoint::Free(self.doc.endpoint(e)),
        }
    }
    /// 線の端 `e` が図形につながらないとき、`p` の近くの線の途中につなぐ。
    pub(super) fn onto_line(&self, e: Endpoint, p: Point) -> Endpoint {
        if !matches!(e, Endpoint::Free(_)) {
            return e;
        }
        let tolerance = 6. / self.zoom;
        (self.doc.attach_line(p, tolerance, None, self.allowed())).unwrap_or(e)
    }
    /// 折りたたみのつまみ: 容器のグループと、左上の点。
    pub(super) fn folds(&self) -> Vec<(Id, Rect)> {
        let size = FOLD_SIZE / self.zoom;
        let at = FOLD_AT / self.zoom;
        let mut out = vec![];
        if self.doc.groups.values().all(|g| g.head.is_none()) {
            return out;
        }
        let allowed = self.allowed();
        let tree = self.doc.tree();
        for n in &self.doc.nodes {
            let r = n.rect;
            if let Some(g) = tree.container(n.id)
                && r.w.min(r.h) >= size + 2. * at
                && allowed(n.id)
            {
                let corner = n.turned(Point::new(r.x + at + size / 2., r.y + at + size / 2.));
                let r = Rect {
                    x: corner.x - size / 2.,
                    y: corner.y - size / 2.,
                    w: size,
                    h: size,
                };
                out.push((g, r));
            }
        }
        out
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
        let tree = self.doc.tree();
        let outside: Vec<Id> = (ids.iter().copied())
            .filter(|id| !tree.inside(self.doc.group_of(*id), group))
            .collect();
        self.doc.place(&outside, Some(group), None);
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
            (6, -PANEL + 20, 248, 114),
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
            self.control(
                w!("BUTTON"),
                text,
                id,
                WS_TABSTOP,
                (x, -chrome::STATUS - 32, w, 27),
            )?;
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
                    .filter_map(|id| tab.doc.unit_of(*id, tab.scope()))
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
            CONTAIN => {
                let scope = self.tabs[self.tab].scope();
                let ids = self.tabs[self.tab].selected.clone();
                let mut result = Ok(0);
                self.edit_layers(|doc| result = doc.make_container(&ids, scope));
                match result {
                    Ok(group) => {
                        let tab = self.current();
                        let head = tab.doc.groups.get(&group).and_then(|g| g.head);
                        tab.selected = tab.expand(&head.into_iter().collect::<Vec<_>>());
                        self.properties();
                        self.invalidate();
                        self.status("容器にしました（容器を動かすと中身も動きます。中の図形は 1 つずつ選べます）");
                    }
                    Err(e) => self.status(&e),
                }
            }
            LEAVE => {
                let scope = self.tabs[self.tab].scope();
                let ids = self.tabs[self.tab].selected.clone();
                let mut left = false;
                self.edit_layers(|doc| left = doc.leave_container(&ids, scope));
                self.status(if left {
                    "容器の外へ出しました"
                } else {
                    "容器に入っている図形・線を選んでください"
                });
            }
            FOLD => {
                let tab = &self.tabs[self.tab];
                let ids = tab.selected.iter();
                let groups: Vec<Id> = ids.filter_map(|id| tab.doc.container_of(*id)).collect();
                if groups.is_empty() {
                    self.status("折りたたむ容器を選んでください");
                }
                self.toggle_folds(&groups);
            }
            OWN => {
                let own = !self.tabs[self.tab].doc.own_layers();
                self.edit_layers(|doc| doc.set_own_layers(own));
                self.status(if own {
                    "このページだけのレイヤーにしました"
                } else {
                    "全ページ共通のレイヤーに戻しました"
                });
            }
            _ => return false,
        }
        true
    }
    /// 容器を折りたたむ・開く。
    pub(super) fn toggle_folds(&mut self, groups: &[Id]) {
        if groups.is_empty() {
            return;
        }
        self.edit_layers(|doc| {
            for g in groups {
                doc.toggle_fold(*g);
            }
        });
        let tab = &mut self.tabs[self.tab];
        let folded = tab.doc.folded_away();
        tab.selected.retain(|id| !folded.contains_key(id));
        self.properties();
    }
    /// 選んだグループの編集を始める（そのグループだけを表示する）。
    pub(super) fn enter_group(&mut self) {
        let tab = &self.tabs[self.tab];
        let scope = tab.scope();
        let Some(group) = (tab.selected.iter()).find_map(|id| tab.doc.unit_of(*id, scope)) else {
            self.status(if scope.is_some() {
                "中のグループを編集するには、そのグループを選んでください"
            } else {
                "編集するグループを選んでください"
            });
            return;
        };
        let copies = tab.doc.linked_copies(group);
        let tab = self.current();
        tab.editing = Some(Editing {
            group,
            start: tab.doc.clone(),
            outer: tab.editing.take().map(Box::new),
        });
        tab.selected.clear();
        self.properties();
        self.invalidate();
        self.status(&format!(
            "グループを編集中（リンクしたコピー {copies} 個に反映） / Esc・空白をダブルクリックで終了"
        ));
    }
    /// グループの編集を終え、リンクしたコピーへ反映する。中のグループの編集なら外側へ戻る。
    pub(super) fn exit_group(&mut self) {
        let tab = self.current();
        let Some(editing) = tab.editing.take() else {
            return;
        };
        let before = tab.doc.clone();
        let count = tab.doc.sync_group(&editing.start, editing.group);
        tab.history.commit(before, &tab.doc);
        tab.editing = editing.outer.map(|e| *e);
        tab.selected = tab.expand(&tab.doc.group_members(editing.group));
        self.properties();
        self.refresh_tabs();
        self.invalidate();
        self.status(&format!(
            "グループの編集を終了しました（コピー {count} 個に反映）"
        ));
    }
}

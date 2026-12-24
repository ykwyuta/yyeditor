//! 右の書式欄。draw.io と同じく「スタイル」「文字」「配置」「図」に分け、選んだものに関係する行だけを
//! 詰めて並べる。値の欄（`App::fields`）の番号と意味は表示にかかわらず変わらない。
use super::*;

pub const TABS_ID: u16 = 106;
/// 押すと選択肢のメニューを出すボタン
pub const DASH_MENU: u16 = 400;
pub const GRADIENT_MENU: u16 = 401;
pub const START_MENU: u16 = 402;
pub const END_MENU: u16 = 403;

const STYLE: usize = 0;
const TEXT: usize = 1;
const ARRANGE: usize = 2;
const DIAGRAM: usize = 3;
const NAMES: [&str; 4] = ["スタイル", "文字", "配置", "図"];
/// 欄の左端と、行の始まる高さ
const LEFT: i32 = -228;
const FIRST: i32 = 72;

/// 選んでいるものの種類。何も選んでいなければすべて false。
#[derive(Clone, Copy, Default, PartialEq)]
struct Kind {
    node: bool,
    line: bool,
    icon: bool,
}
impl Kind {
    fn none(self) -> bool {
        !self.node && !self.line
    }
}
struct Cell {
    hwnd: HWND,
    x: i32,
    dy: i32,
    w: i32,
    h: i32,
}
struct Row {
    tab: usize,
    show: fn(Kind) -> bool,
    height: i32,
    cells: Vec<Cell>,
}
#[derive(Default)]
pub struct State {
    pub tabs: HWND,
    tab: usize,
    /// 図形・線を選んでいたときに見ていた欄
    last: usize,
    rows: Vec<Row>,
    /// 状態を示すチェックボックス
    checks: Vec<(u16, HWND)>,
    kind: Kind,
}
impl State {
    pub fn windows(&self) -> impl Iterator<Item = HWND> + '_ {
        self.rows
            .iter()
            .flat_map(|r| r.cells.iter().map(|c| c.hwnd))
    }
}
const ANY: fn(Kind) -> bool = |_| true;
const SELECTED: fn(Kind) -> bool = |k| !k.none();
const NODE: fn(Kind) -> bool = |k| k.node;
const LINE: fn(Kind) -> bool = |k| k.line;
/// 図形の書式（何も選んでいなければ、新しく置く図形の設定）
const NODE_OR_NEW: fn(Kind) -> bool = |k| k.node || k.none();
const LINE_OR_NEW: fn(Kind) -> bool = |k| k.line || k.none();

impl App {
    pub(super) fn create_panel(&mut self) -> Result<()> {
        self.panel.tabs = self.control(
            WC_TABCONTROLW,
            "",
            TABS_ID,
            WS_TABSTOP,
            (LEFT - 4, 38, 230, 27),
        )?;
        for (i, name) in NAMES.iter().enumerate() {
            let name = HSTRING::from(*name);
            let item = TCITEMW {
                mask: TCIF_TEXT,
                pszText: windows::core::PWSTR(name.as_ptr() as *mut _),
                ..Default::default()
            };
            unsafe {
                SendMessageW(
                    self.panel.tabs,
                    TCM_INSERTITEMW,
                    Some(WPARAM(i)),
                    Some(LPARAM(&item as *const TCITEMW as isize)),
                );
            }
        }
        for i in 0..FIELDS.len() {
            let h = self.create_field(i)?;
            self.fields.push(h);
        }
        self.style_rows()?;
        self.text_rows()?;
        self.arrange_rows()?;
        self.diagram_rows()?;
        self.panel.tab = DIAGRAM;
        unsafe {
            SendMessageW(self.panel.tabs, TCM_SETCURSEL, Some(WPARAM(DIAGRAM)), None);
        }
        Ok(())
    }
    fn create_field(&mut self, i: usize) -> Result<HWND> {
        let choice = CHOICE_FIELDS.contains(&i);
        let h = self.piece(
            if choice { w!("COMBOBOX") } else { w!("EDIT") },
            "",
            PROP + i as u16,
            WS_BORDER
                | WS_TABSTOP
                | WINDOW_STYLE(if choice {
                    CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0
                } else {
                    ES_AUTOHSCROLL as u32
                }),
        )?;
        for label in choices(i).iter().filter(|_| choice) {
            let label = HSTRING::from(*label);
            unsafe {
                SendMessageW(h, CB_ADDSTRING, None, Some(LPARAM(label.as_ptr() as isize)));
            }
        }
        Ok(h)
    }
    /// 位置を行で決める部品を作る。
    fn piece(&mut self, class: PCWSTR, text: &str, id: u16, style: WINDOW_STYLE) -> Result<HWND> {
        let h = self.control(class, text, id, style, (0, 0, 0, 0))?;
        self.controls.pop();
        Ok(h)
    }
    fn text_cell(&mut self, text: &str, x: i32, w: i32) -> Result<Cell> {
        let hwnd = self.piece(w!("STATIC"), text, 0, WINDOW_STYLE(0))?;
        Ok(Cell {
            hwnd,
            x,
            dy: 4,
            w,
            h: 20,
        })
    }
    fn field_cell(&self, i: usize, x: i32, w: i32) -> Cell {
        Cell {
            hwnd: self.fields[i],
            x,
            dy: 0,
            w,
            // 選択肢の欄の高さは、開いた一覧の高さ
            h: if CHOICE_FIELDS.contains(&i) { 260 } else { 24 },
        }
    }
    fn button_cell(&mut self, id: u16, text: &str, x: i32, w: i32) -> Result<Cell> {
        let hwnd = self.piece(w!("BUTTON"), text, id, WS_TABSTOP)?;
        Ok(Cell {
            hwnd,
            x,
            dy: 0,
            w,
            h: 25,
        })
    }
    fn check_cell(&mut self, id: u16, text: &str, x: i32, w: i32) -> Result<Cell> {
        let style = WS_TABSTOP | WINDOW_STYLE(BS_CHECKBOX as u32);
        let hwnd = self.piece(w!("BUTTON"), text, id, style)?;
        self.panel.checks.push((id, hwnd));
        Ok(Cell {
            hwnd,
            x,
            dy: 0,
            w,
            h: 23,
        })
    }
    fn color_cell(&mut self, id: u16, x: i32) -> Result<Cell> {
        let style = WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32);
        let hwnd = self.piece(w!("BUTTON"), "色…", id, style)?;
        Ok(Cell {
            hwnd,
            x,
            dy: 0,
            w: 56,
            h: 24,
        })
    }
    fn row(&mut self, tab: usize, show: fn(Kind) -> bool, height: i32, cells: Vec<Cell>) {
        self.panel.rows.push(Row {
            tab,
            show,
            height,
            cells,
        });
    }
    /// 見出し・値・色のボタンの行。
    fn color_row(
        &mut self,
        tab: usize,
        show: fn(Kind) -> bool,
        name: &str,
        i: usize,
        id: u16,
    ) -> Result<()> {
        let cells = vec![
            self.text_cell(name, 0, 64)?,
            self.field_cell(i, 66, 90),
            self.color_cell(id, 160)?,
        ];
        self.row(tab, show, 30, cells);
        Ok(())
    }
    /// 見出しと 1 つの欄の行。
    fn field_row(
        &mut self,
        tab: usize,
        show: fn(Kind) -> bool,
        name: &str,
        i: usize,
    ) -> Result<()> {
        let cells = vec![self.text_cell(name, 0, 78)?, self.field_cell(i, 80, 136)];
        self.row(tab, show, 30, cells);
        Ok(())
    }
    /// 同じ幅のボタンの行。
    fn buttons(&mut self, tab: usize, show: fn(Kind) -> bool, items: &[(u16, &str)]) -> Result<()> {
        let w = (216 - 6 * (items.len() as i32 - 1)) / items.len() as i32;
        let mut cells = vec![];
        for (i, (id, text)) in items.iter().enumerate() {
            cells.push(self.button_cell(*id, text, i as i32 * (w + 6), w)?);
        }
        self.row(tab, show, 31, cells);
        Ok(())
    }
    fn checks(
        &mut self,
        tab: usize,
        show: fn(Kind) -> bool,
        items: &[(u16, &str, i32)],
    ) -> Result<()> {
        let mut x = 0;
        let mut cells = vec![];
        for (id, text, w) in items {
            cells.push(self.check_cell(*id, text, x, *w)?);
            x += w;
        }
        self.row(tab, show, 27, cells);
        Ok(())
    }
    fn heading(&mut self, tab: usize, show: fn(Kind) -> bool, text: &str) -> Result<()> {
        let cell = self.text_cell(text, 0, 216)?;
        self.row(tab, show, 26, vec![cell]);
        Ok(())
    }
    fn style_rows(&mut self) -> Result<()> {
        self.heading(STYLE, Kind::none, "新しい図形・線の書式")?;
        self.color_row(STYLE, NODE_OR_NEW, "塗り", 5, colors::FILL)?;
        self.color_row(STYLE, ANY, "線", 6, colors::LINE)?;
        self.checks(
            STYLE,
            NODE,
            &[
                (styles::NO_FILL, "塗りなし", 82),
                (styles::NO_STROKE, "線なし", 72),
                (styles::SHADOW, "影", 62),
            ],
        )?;
        let cells = vec![
            self.text_cell("線幅", 0, 64)?,
            self.field_cell(7, 66, 50),
            self.button_cell(DASH_MENU, "種類 ▾", 122, 94)?,
        ];
        self.row(STYLE, SELECTED, 31, cells);
        let cells = vec![
            self.button_cell(GRADIENT_MENU, "グラデーション ▾", 0, 128)?,
            self.button_cell(styles::OPACITY, "不透明度…", 132, 84)?,
        ];
        self.row(STYLE, NODE, 31, cells);
        self.field_row(STYLE, LINE_OR_NEW, "線の形", 14)?;
        let cells = vec![
            self.text_cell("角・半径", 0, 78)?,
            self.field_cell(9, 80, 76),
            self.field_cell(10, 160, 56),
        ];
        self.row(STYLE, LINE_OR_NEW, 30, cells);
        self.buttons(STYLE, LINE, &[(START_MENU, "始点 ▾"), (END_MENU, "終点 ▾")])?;
        self.field_row(STYLE, LINE, "交差", 8)?;
        self.checks(
            STYLE,
            LINE,
            &[
                (styles::DOUBLE, "二重線", 90),
                (styles::WIDE, "太い矢印", 110),
            ],
        )?;
        self.buttons(
            STYLE,
            LINE,
            &[
                (styles::OPACITY, "不透明度…"),
                (RESET_ROUTE, "折れ点を戻す"),
            ],
        )?;
        self.color_row(STYLE, |k| k.icon, "アイコン", 15, colors::ICON)?;
        self.buttons(
            STYLE,
            |k| k.icon,
            &[(colors::ICON_RESET, "アイコンを元の色に戻す")],
        )
    }
    fn text_rows(&mut self) -> Result<()> {
        self.heading(TEXT, Kind::none, "図形・線を選ぶと文字を編集できます")?;
        self.label = self.piece(
            w!("EDIT"),
            "",
            LABEL,
            WS_BORDER
                | WS_TABSTOP
                | WS_VSCROLL
                | WINDOW_STYLE(ES_MULTILINE as u32 | ES_AUTOVSCROLL as u32 | ES_WANTRETURN as u32),
        )?;
        unsafe {
            SendMessageW(self.label, EM_SETLIMITTEXT, Some(WPARAM(65536)), None);
        }
        let cell = Cell {
            hwnd: self.label,
            x: 0,
            dy: 0,
            w: 216,
            h: 120,
        };
        self.row(TEXT, SELECTED, 126, vec![cell]);
        // 文字を Markdown として整形して表示する
        let style = WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32);
        self.markdown_check = self.piece(w!("BUTTON"), "Markdown で表示", MARKDOWN, style)?;
        let cells = vec![
            Cell {
                hwnd: self.markdown_check,
                x: 0,
                dy: 0,
                w: 134,
                h: 23,
            },
            self.button_cell(APPLY, "適用", 140, 76)?,
        ];
        self.row(TEXT, SELECTED, 32, cells);
        self.color_row(TEXT, ANY, "文字色", 13, colors::TEXT)?;
        self.field_row(TEXT, NODE, "大きさ", 4)?;
        self.field_row(TEXT, NODE, "位置", 11)?;
        self.field_row(TEXT, NODE, "基準", 12)?;
        self.checks(
            TEXT,
            NODE,
            &[
                (styles::WRAP, "折り返し", 84),
                (styles::UNDERLINE, "下線", 64),
                (styles::VERTICAL, "縦向き", 68),
            ],
        )?;
        self.buttons(
            TEXT,
            |k| k.line && !k.node,
            &[
                (styles::START_LABEL, "始点の文字…"),
                (styles::END_LABEL, "終点の文字…"),
            ],
        )?;
        self.buttons(
            TEXT,
            |k| k.line && !k.node,
            &[
                (styles::LABEL_SIZE, "大きさ…"),
                (styles::LABEL_PLACE, "位置…"),
            ],
        )?;
        self.buttons(
            TEXT,
            SELECTED,
            &[(styles::FONT, "フォント…"), (styles::LABEL_BACK, "背景色…")],
        )
    }
    fn arrange_rows(&mut self) -> Result<()> {
        self.heading(ARRANGE, Kind::none, "図形・線を選ぶと配置を変えられます")?;
        for (left, i, right, j) in [("X", 0, "Y", 1), ("幅", 2, "高さ", 3)] {
            let cells = vec![
                self.text_cell(left, 0, 28)?,
                self.field_cell(i, 28, 72),
                self.text_cell(right, 110, 32)?,
                self.field_cell(j, 144, 72),
            ];
            self.row(ARRANGE, NODE, 30, cells);
        }
        self.buttons(
            ARRANGE,
            SELECTED,
            &[(FRONT, "最前面へ"), (BACK, "最背面へ")],
        )?;
        self.heading(ARRANGE, SELECTED, "整列・均等配置")?;
        let mut cells = vec![];
        for (i, (id, tip)) in [
            (ALIGN_LEFT, "左揃え"),
            (CENTER_X, "左右中央揃え"),
            (ALIGN_RIGHT, "右揃え"),
            (ALIGN_TOP, "上揃え"),
            (CENTER_Y, "上下中央揃え"),
            (ALIGN_BOTTOM, "下揃え"),
            (DISTRIBUTE, "左右に均等配置"),
            (DISTRIBUTE_Y, "上下に均等配置"),
        ]
        .into_iter()
        .enumerate()
        {
            let hwnd = self.icon_button(id, tip, (0, 0, 0, 0))?;
            self.controls.pop();
            cells.push(Cell {
                hwnd,
                x: i as i32 * 27,
                dy: 0,
                w: 27,
                h: 28,
            });
        }
        self.row(ARRANGE, SELECTED, 32, cells);
        self.checks(
            ARRANGE,
            SELECTED,
            &[(chrome::PAGE_REFERENCE, "ページを基準にする", 216)],
        )?;
        self.heading(ARRANGE, NODE, "回転・反転")?;
        self.buttons(
            ARRANGE,
            NODE,
            &[
                (styles::ROTATE_LEFT, "左 90°"),
                (styles::ROTATE_RIGHT, "右 90°"),
                (styles::ROTATE, "角度…"),
            ],
        )?;
        self.buttons(
            ARRANGE,
            SELECTED,
            &[(FLIP_H, "左右反転"), (FLIP_V, "上下反転")],
        )?;
        self.heading(ARRANGE, SELECTED, "まとめる")?;
        self.buttons(
            ARRANGE,
            SELECTED,
            &[(GROUP, "グループ化"), (UNGROUP, "解除")],
        )?;
        self.buttons(
            ARRANGE,
            NODE,
            &[(layers::CONTAIN, "容器に入れる"), (layers::LEAVE, "出す")],
        )
    }
    fn diagram_rows(&mut self) -> Result<()> {
        self.heading(DIAGRAM, ANY, "表示と吸着")?;
        self.checks(
            DIAGRAM,
            ANY,
            &[(GRID, "方眼紙", 100), (SNAP, "方眼に吸着", 116)],
        )?;
        self.checks(
            DIAGRAM,
            ANY,
            &[
                (chrome::GUIDES, "配置ガイド", 100),
                (JUMPS, "交差でアーチ", 116),
            ],
        )?;
        self.buttons(DIAGRAM, ANY, &[(37, "方眼の間隔…"), (38, "アーチ…")])?;
        self.heading(DIAGRAM, ANY, "ページ")?;
        self.buttons(
            DIAGRAM,
            ANY,
            &[(54, "寸法…"), (53, "名前…"), (39, "フォント…")],
        )?;
        self.buttons(
            DIAGRAM,
            ANY,
            &[
                (styles::PAGE_COLOR, "背景色…"),
                (styles::PAGE_WHITE, "背景を白に"),
            ],
        )?;
        let hint = self.piece(
            w!("STATIC"),
            "Ctrl+ホイール: 拡大縮小\nSpace+ドラッグ: 表示の移動\nAlt+ドラッグ: 吸着しない\n\n線を引いている間\nShift: 上下左右に固定\nShift+Tab: 折れ点を追加\nBackspace: 折れ点を戻す",
            0,
            WINDOW_STYLE(0),
        )?;
        let cell = Cell {
            hwnd: hint,
            x: 0,
            dy: 10,
            w: 216,
            h: 160,
        };
        self.row(DIAGRAM, ANY, 170, vec![cell]);
        Ok(())
    }
    /// 欄のタブを選んだ。
    pub(super) fn choose_panel(&mut self) {
        let i = unsafe { SendMessageW(self.panel.tabs, TCM_GETCURSEL, None, None).0 };
        self.panel.tab = i.clamp(0, 3) as usize;
        if self.panel.tab != DIAGRAM {
            self.panel.last = self.panel.tab;
        }
        self.layout_panel();
    }
    /// 文字の欄を出して入力できるようにする。
    pub(super) fn edit_label(&mut self) {
        self.panel.kind = self.kind();
        self.open_panel(TEXT);
        unsafe {
            let _ = SetFocus(Some(self.label));
        }
    }
    fn open_panel(&mut self, tab: usize) {
        self.panel.tab = tab;
        unsafe {
            SendMessageW(self.panel.tabs, TCM_SETCURSEL, Some(WPARAM(tab)), None);
        }
        self.layout_panel();
    }
    fn kind(&self) -> Kind {
        let tab = &self.tabs[self.tab];
        let ids: std::collections::HashSet<Id> = tab.selected.iter().copied().collect();
        if ids.is_empty() {
            return Kind::default();
        }
        let nodes = || tab.doc.nodes.iter().filter(|n| ids.contains(&n.id));
        Kind {
            node: nodes().next().is_some(),
            line: tab.doc.connectors.iter().any(|c| ids.contains(&c.id)),
            icon: nodes().any(|n| n.shape == Shape::Icon),
        }
    }
    /// 選択に合わせて欄を切り替え、チェックを今の状態にする。
    pub(super) fn show_panel(&mut self) {
        let kind = self.kind();
        let old = self.panel.kind;
        self.panel.kind = kind;
        if old.none() && !kind.none() && self.panel.tab == DIAGRAM {
            self.open_panel(self.panel.last);
        } else if !old.none() && kind.none() {
            self.open_panel(DIAGRAM);
        } else if old != kind {
            self.layout_panel();
        }
        let doc = &self.tabs[self.tab].doc;
        let mut on = self.style_checks();
        on.extend([
            (GRID, doc.show_grid),
            (SNAP, doc.snap),
            (JUMPS, doc.jumps),
            (chrome::GUIDES, self.smart_guides),
            (
                chrome::PAGE_REFERENCE,
                self.layout_reference == layout::Reference::Page,
            ),
        ]);
        for (id, h) in &self.panel.checks {
            let checked = on.iter().any(|(i, on)| i == id && *on);
            unsafe {
                if (SendMessageW(*h, BM_GETCHECK, None, None).0 == 1) != checked {
                    SendMessageW(*h, BM_SETCHECK, Some(WPARAM(usize::from(checked))), None);
                }
            }
        }
    }
    /// 見せる行を上から詰めて並べる。
    pub(super) fn layout_panel(&mut self) {
        let (tab, kind) = (self.panel.tab, self.panel.kind);
        let mut y = FIRST;
        let mut moves = vec![];
        for row in &self.panel.rows {
            let shown = row.tab == tab && (row.show)(kind);
            for c in &row.cells {
                moves.push((c.hwnd, shown, c.x + LEFT, y + c.dy, c.w, c.h));
            }
            if shown {
                y += row.height;
            }
        }
        unsafe {
            // 隠すものを先に隠し、重なって見える間をなくす
            for (h, ..) in moves.iter().filter(|m| !m.1) {
                let _ = ShowWindow(*h, SW_HIDE);
            }
            for (h, _, x, y, w, height) in moves.iter().filter(|m| m.1) {
                let _ = MoveWindow(
                    *h,
                    self.width + self.px(*x),
                    self.px(*y),
                    self.px(*w),
                    self.px(*height),
                    true,
                );
                let _ = ShowWindow(*h, SW_SHOWNA);
            }
            let edge = RECT {
                left: self.width - self.px(chrome::RIGHT),
                top: self.px(chrome::TOP),
                right: self.width,
                bottom: self.height,
            };
            let _ = InvalidateRect(Some(self.hwnd), Some(&edge), false);
        }
    }
    /// 選択肢のボタンのメニューを出す。
    pub(super) fn popup(hwnd: HWND, id: u16) -> bool {
        if !(DASH_MENU..=END_MENU).contains(&id) {
            return false;
        }
        let target = with(|a| {
            let menu = styles::popup_for(id).ok()?;
            a.update_menu(menu);
            let mut r = RECT::default();
            unsafe {
                GetWindowRect(GetDlgItem(Some(hwnd), i32::from(id)).ok()?, &mut r).ok()?;
            }
            Some((menu, r))
        });
        if let Some(Some((menu, r))) = target {
            unsafe {
                let chosen = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_LEFTBUTTON,
                    r.left,
                    r.bottom,
                    Some(0),
                    hwnd,
                    None,
                )
                .0 as u16;
                let _ = DestroyMenu(menu);
                if chosen != 0 {
                    command(hwnd, chosen);
                }
                let _ = SetFocus(Some(hwnd));
            }
        }
        true
    }
    #[cfg(test)]
    pub(super) fn visible_fields(&self) -> Vec<usize> {
        (0..self.fields.len())
            .filter(|i| {
                self.panel.rows.iter().any(|r| {
                    r.tab == self.panel.tab
                        && (r.show)(self.panel.kind)
                        && r.cells.iter().any(|c| c.hwnd == self.fields[*i])
                })
            })
            .collect()
    }
}

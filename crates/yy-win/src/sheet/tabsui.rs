//! シートの見出し（名前の変更・複製・移動・削除）。

use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};

use yy_sheet::extra::State;

use super::*;

pub(super) const ID_RENAME: u16 = 413;
pub(super) const ID_REMOVE: u16 = 414;
pub(super) const ID_COPY: u16 = 415;
pub(super) const ID_LEFT: u16 = 416;
pub(super) const ID_RIGHT: u16 = 417;
pub(super) const ID_NEXT: u16 = 418;
pub(super) const ID_PREV: u16 = 419;

/// 「シートを追加」の見出し。
pub(super) const PLUS: &str = "＋";

const MENU: [(u16, &str); 16] = [
    (ID_ADD_SHEET, "シートを追加(&I)\tShift+F11"),
    (ID_REMOVE, "シートを削除(&D)"),
    (ID_RENAME, "シートの名前を変更(&R)..."),
    (ID_COPY, "シートを複製(&C)"),
    (0, ""),
    (ID_LEFT, "左へ移動(&L)"),
    (ID_RIGHT, "右へ移動(&G)"),
    (0, ""),
    (ID_TAB_COLOR, "見出しの色(&T)..."),
    (ID_TAB_COLOR_NONE, "見出しの色をなしにする(&N)"),
    (0, ""),
    (sheetui::ID_SHEET_HIDE, "シートを表示しない(&H)"),
    (sheetui::ID_SHEET_SHOW, "シートの再表示(&U)..."),
    (0, ""),
    (sheetui::ID_PROTECT, "シートの保護・解除(&P)..."),
    (sheetui::ID_PROTECT_BOOK, "ブックの保護・解除(&B)..."),
];

pub(super) fn menu() -> Result<HMENU> {
    unsafe {
        let m = CreatePopupMenu()?;
        for (id, t) in MENU {
            let flag = if id == 0 { MF_SEPARATOR } else { MF_STRING };
            AppendMenuW(m, flag, usize::from(id), &HSTRING::from(t))?;
        }
        Ok(m)
    }
}

/// 見出しのダブルクリック・右クリック・ドラッグを受ける。
pub(super) fn watch(tabs: HWND) {
    unsafe {
        let _ = SetWindowSubclass(tabs, Some(proc), 1, 0);
    }
}

fn tab_at(h: HWND, lp: LPARAM) -> Option<usize> {
    let (x, y) = mouse_pos(lp);
    let mut info = TCHITTESTINFO {
        pt: POINT { x, y },
        ..Default::default()
    };
    let i = unsafe {
        SendMessageW(
            h,
            TCM_HITTEST,
            None,
            Some(LPARAM(&mut info as *mut _ as isize)),
        )
    };
    let i = usize::try_from(i.0).ok()?;
    // 非表示のシートの分だけ、番号がずれる
    with(|a| {
        let shown = a.shown_sheets();
        shown.get(i).copied().unwrap_or(a.doc.book.sheets.len())
    })
}

thread_local! {
    /// 押したシートの見出し（番号・x）と、引き始めたか
    static DRAG: std::cell::Cell<Option<(usize, i32, bool)>> = const { std::cell::Cell::new(None) };
}

unsafe extern "system" fn proc(
    h: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    let next = || unsafe { DefSubclassProc(h, msg, wp, lp) };
    let count = || with(|a| a.doc.book.sheets.len()).unwrap_or(0);
    match msg {
        WM_LBUTTONDOWN => {
            let at = tab_at(h, lp).filter(|i| *i < count());
            DRAG.set(at.map(|i| (i, mouse_pos(lp).0, false)));
            next()
        }
        WM_MOUSEMOVE if wp.0 & 1 != 0 => {
            if let Some((i, x, moving)) = DRAG.get() {
                let far = unsafe { GetSystemMetrics(SM_CXDRAG) } * 2;
                if !moving && (mouse_pos(lp).0 - x).abs() > far {
                    DRAG.set(Some((i, x, true)));
                    unsafe {
                        SetCapture(h);
                    }
                    set_status(
                        "離した所へシートを移します（Ctrl を押しながら離すと複製。Esc でやめる）",
                    );
                }
                if moving && let Ok(c) = unsafe { LoadCursorW(None, IDC_SIZEWE) } {
                    unsafe { SetCursor(Some(c)) };
                }
            }
            next()
        }
        WM_LBUTTONUP => {
            let drag = DRAG.take().filter(|d| d.2);
            let r = next();
            if let Some((from, ..)) = drag {
                unsafe {
                    let _ = ReleaseCapture();
                }
                set_status("準備完了");
                let ctrl = wp.0 & MK_CONTROL != 0;
                if let Some(to) = tab_at(h, lp).map(|i| i.min(count().max(1) - 1)) {
                    with(|a| a.sheet_place(from, to, ctrl));
                }
            }
            r
        }
        WM_CAPTURECHANGED => {
            DRAG.set(None);
            next()
        }
        WM_LBUTTONDBLCLK => {
            if tab_at(h, lp).is_some_and(|i| i < count()) {
                DRAG.set(None);
                super::command(ID_RENAME);
                return LRESULT(0);
            }
            next()
        }
        WM_RBUTTONUP => {
            if let Some(i) = tab_at(h, lp).filter(|i| *i < count()) {
                with(|a| {
                    if i != a.sheet {
                        a.switch_sheet(i);
                        a.show_tab();
                    }
                });
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                    if let Ok(m) = menu() {
                        let cmd = TrackPopupMenu(
                            m,
                            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                            pt.x,
                            pt.y,
                            Some(0),
                            h,
                            None,
                        );
                        let _ = DestroyMenu(m);
                        if cmd.0 > 0 {
                            super::command(cmd.0 as u16);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        _ => next(),
    }
}

impl App {
    pub(super) fn show_tab(&self) {
        unsafe {
            let shown = self.shown_sheets();
            let at = shown.iter().position(|n| *n == self.sheet).unwrap_or(0);
            SendMessageW(self.tabs, TCM_SETCURSEL, Some(WPARAM(at)), None);
        }
    }

    /// 表示しているシートの番号（1 つもなければ、先頭のシート）。
    pub(super) fn shown_sheets(&self) -> Vec<usize> {
        let all = self.doc.book.sheets.iter().enumerate();
        let mut v: Vec<usize> = all
            .filter(|(_, s)| s.extra.state == State::Shown)
            .map(|x| x.0)
            .collect();
        if v.is_empty() {
            v.push(0);
        }
        v
    }

    /// `i` に一番近い、表示しているシート。
    fn near_shown(&self, i: usize) -> usize {
        let shown = self.shown_sheets();
        let near = shown.iter().find(|n| **n >= i).or(shown.last());
        near.copied().unwrap_or(0)
    }

    /// シートの並びを変える操作。`map` は、前の番号の新しい番号。
    fn sheets_edit(
        &mut self,
        to: usize,
        map: impl Fn(usize) -> Option<usize>,
        f: impl FnOnce(&mut Workbook),
    ) {
        self.commit_formula_bar();
        self.end_edit(true);
        // 写した図は、元のシートの番号が変わるので切り離す
        let clip = self.clip_kept();
        self.charts.clip = clip;
        let (name, here) = (self.sheet().name.clone(), self.here());
        self.places.insert(name, here);
        let _ = self.doc.edit(|b, _| {
            f(b);
            Ok(())
        });
        self.fixed_paths = std::mem::take(&mut self.fixed_paths)
            .into_iter()
            .filter_map(|(i, p)| Some((map(i)?, p)))
            .collect();
        self.show_sheet(to);
        self.after_edit();
    }

    /// 並びの変わったあと、`i` 番目のシートを出す。
    pub(super) fn show_sheet(&mut self, i: usize) {
        self.chart_deselect();
        self.charts.forget();
        self.forget_looks();
        self.sheet = self.near_shown(i.min(self.doc.book.sheets.len() - 1));
        let place = self.places.get(&self.sheet().name).copied();
        self.go_place(place.unwrap_or_default());
        self.refresh_tabs();
        self.update_scrollbars();
        self.sync_formula();
        self.invalidate();
    }

    /// シート `from` を `to` 番目へ移す（`copy` なら写しをそこへ）。
    fn sheet_place(&mut self, from: usize, to: usize, copy: bool) {
        if copy {
            // 元のシートの右へなら、写しはその分だけ後ろになる
            let to = to + usize::from(to > from);
            self.sheets_edit(
                to,
                |i| {
                    let i = i + usize::from(i > from);
                    // 写しを `from + 1` 番目から `to` 番目へ移した分
                    let i = i - usize::from(i > from + 1);
                    Some(i + usize::from(i >= to))
                },
                |b| {
                    b.copy_sheet(from);
                    b.move_sheet(from + 1, to);
                },
            );
            return;
        }
        if from == to {
            return;
        }
        self.sheets_edit(
            to,
            |i| {
                Some(if i == from {
                    to
                } else {
                    let i = i - usize::from(i > from);
                    i + usize::from(i >= to)
                })
            },
            |b| b.move_sheet(from, to),
        );
    }
}

fn rename() {
    let Some((frame, sheet, mut name)) = with(|a| {
        a.commit_formula_bar();
        a.end_edit(true);
        (a.frame, a.sheet, a.sheet().name.to_string())
    }) else {
        return;
    };
    let old = name.clone();
    loop {
        let Some(t) = crate::goto::prompt_text(frame, "シートの名前", "新しい名前:", &name)
        else {
            return;
        };
        if t == old {
            return;
        }
        let bad = with(|a| a.doc.book.sheet_name_error(&t, Some(sheet))).flatten();
        if let Some(e) = bad {
            info_box(frame, &e);
            name = t;
            continue;
        }
        with(|a| a.sheets_edit(sheet, Some, |b| b.rename_sheet(sheet, &t)));
        return;
    }
}

/// シートの操作なら `true`。
pub(super) fn command(id: u16) -> bool {
    let Some((sheet, count)) = with(|a| (a.sheet, a.doc.book.sheets.len())) else {
        return false;
    };
    match id {
        ID_RENAME => rename(),
        ID_REMOVE => {
            if with(|a| a.shown_sheets().len()) == Some(1) {
                if let Some(f) = with(|a| a.frame) {
                    info_box(f, "シートが 1 つだけのときは削除できません。");
                }
                return true;
            }
            with(|a| {
                let name = a.sheet().name.clone();
                a.sheets_edit(
                    sheet.min(count - 2),
                    |i| (i != sheet).then(|| i - usize::from(i > sheet)),
                    |b| b.remove_sheet(sheet),
                );
                set_status(&format!(
                    "シート「{name}」を削除しました（Ctrl+Z で戻せます）"
                ));
            });
        }
        ID_COPY => {
            with(|a| {
                a.sheets_edit(
                    sheet + 1,
                    |i| Some(i + usize::from(i > sheet)),
                    |b| b.copy_sheet(sheet),
                );
            });
        }
        ID_LEFT if sheet > 0 => {
            with(|a| a.sheet_place(sheet, sheet - 1, false));
        }
        ID_RIGHT if sheet + 1 < count => {
            with(|a| a.sheet_place(sheet, sheet + 1, false));
        }
        ID_LEFT | ID_RIGHT => {}
        ID_NEXT | ID_PREV => {
            with(|a| {
                let shown = a.shown_sheets();
                let to = if id == ID_NEXT {
                    shown.iter().find(|n| **n > sheet)
                } else {
                    shown.iter().rfind(|n| **n < sheet)
                };
                if let Some(&to) = to {
                    a.switch_sheet(to);
                    a.show_tab();
                }
            });
        }
        _ => return false,
    }
    true
}

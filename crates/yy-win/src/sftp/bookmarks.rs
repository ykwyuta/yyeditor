//! yysftp のブックマーク（WinSCP のフォルダのブックマーク）: よく使う接続先のフォルダを覚えて、
//! 一覧から開く。設定フォルダの `yysftp-bookmarks.txt`（1 行に 1 つの `ssh://…`）に残す。

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;
use yy_config::recent::PathList;
use yy_remote::RemoteUri;

use super::{Loc, go, set_status, with};
use crate::goto::{CLASS_BUTTON, Template};
use crate::util::{error_box, info_box};

pub(super) const ID_BOOKMARK_ADD: u16 = 4246;
pub(super) const ID_BOOKMARKS: u16 = 4247;

const FILE: &str = "yysftp-bookmarks.txt";
const LIMIT: usize = 500;
const IDC_LIST: u16 = 100;
const IDC_REMOVE: u16 = 101;
const IDC_UP: u16 = 102;
const IDC_DOWN: u16 = 103;
const IDOK_: u16 = 1;
const IDCANCEL_: u16 = 2;
const CLASS_LISTBOX: u16 = 0x0083;

fn file() -> Option<PathBuf> {
    yy_config::recent::list_file(FILE)
}

fn load(path: &Path) -> PathList {
    PathList::load(path, LIMIT)
}

/// 表示しているフォルダをブックマークに加える。
pub(super) fn add(hwnd: HWND) {
    let Some(loc) = with(|a| a.loc.clone()).flatten() else {
        info_box(hwnd, "先に接続先のフォルダを開いてください。");
        return;
    };
    let Some(path) = file() else {
        error_box(hwnd, "設定のフォルダが分かりません。");
        return;
    };
    let uri = loc.uri().to_string();
    let mut list = load(&path);
    match list.push(Path::new(&uri)) {
        Ok(true) => {}
        Ok(false) => {
            set_status(&format!("{uri} はブックマークにあります"));
            return;
        }
        Err(()) => {
            error_box(hwnd, &format!("ブックマークは {LIMIT} 個までです。"));
            return;
        }
    }
    match list.save(&path) {
        Ok(()) => set_status(&format!("ブックマークに加えました: {uri}")),
        Err(e) => error_box(hwnd, &format!("ブックマークを保存できません。\n{e}")),
    }
}

struct Form {
    items: Vec<String>,
    /// 開くもの
    chosen: Option<usize>,
    changed: bool,
}

fn template() -> Template {
    let mut t = Template::dialog("ブックマーク", 360, 220);
    t.item(
        (WS_BORDER | WS_TABSTOP | WS_VSCROLL | WS_HSCROLL).0
            | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32,
        7,
        7,
        290,
        206,
        IDC_LIST,
        CLASS_LISTBOX,
        "",
    );
    let button = |t: &mut Template, y: i16, id: u16, text: &str, default: bool| {
        let style = if default {
            BS_DEFPUSHBUTTON
        } else {
            BS_PUSHBUTTON
        };
        t.item(
            WS_TABSTOP.0 | style as u32,
            303,
            y,
            50,
            14,
            id,
            CLASS_BUTTON,
            text,
        );
    };
    button(&mut t, 7, IDOK_, "開く", true);
    button(&mut t, 25, IDC_REMOVE, "削除", false);
    button(&mut t, 43, IDC_UP, "上へ", false);
    button(&mut t, 61, IDC_DOWN, "下へ", false);
    button(&mut t, 199, IDCANCEL_, "閉じる", false);
    t
}

unsafe fn fill(hwnd: HWND, items: &[String], select: usize) {
    unsafe {
        let _ = SendDlgItemMessageW(hwnd, IDC_LIST as i32, LB_RESETCONTENT, WPARAM(0), LPARAM(0));
        for s in items {
            let w = HSTRING::from(s.as_str());
            let _ = SendDlgItemMessageW(
                hwnd,
                IDC_LIST as i32,
                LB_ADDSTRING,
                WPARAM(0),
                LPARAM(w.as_ptr() as isize),
            );
        }
        let _ = SendDlgItemMessageW(
            hwnd,
            IDC_LIST as i32,
            LB_SETHORIZONTALEXTENT,
            WPARAM(2000),
            LPARAM(0),
        );
        let _ = SendDlgItemMessageW(
            hwnd,
            IDC_LIST as i32,
            LB_SETCURSEL,
            WPARAM(select.min(items.len().saturating_sub(1))),
            LPARAM(0),
        );
    }
}

extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    unsafe {
        match msg {
            WM_INITDIALOG => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, lparam.0);
                let f = &*(lparam.0 as *const Form);
                fill(hwnd, &f.items, 0);
                1
            }
            WM_COMMAND => {
                let f = &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Form);
                let id = crate::loword(wparam.0) as u16;
                let code = crate::hiword(wparam.0);
                let sel =
                    SendDlgItemMessageW(hwnd, IDC_LIST as i32, LB_GETCURSEL, WPARAM(0), LPARAM(0))
                        .0;
                let sel = (sel >= 0 && (sel as usize) < f.items.len()).then_some(sel as usize);
                match id {
                    IDOK_ => {
                        if let Some(i) = sel {
                            f.chosen = Some(i);
                            let _ = EndDialog(hwnd, IDOK_ as isize);
                        }
                        1
                    }
                    IDC_LIST if code == LBN_DBLCLK => {
                        if let Some(i) = sel {
                            f.chosen = Some(i);
                            let _ = EndDialog(hwnd, IDOK_ as isize);
                        }
                        1
                    }
                    IDC_REMOVE => {
                        if let Some(i) = sel {
                            f.items.remove(i);
                            f.changed = true;
                            fill(hwnd, &f.items, i);
                        }
                        1
                    }
                    IDC_UP | IDC_DOWN => {
                        if let Some(i) = sel {
                            let j = if id == IDC_UP {
                                i.checked_sub(1)
                            } else {
                                (i + 1 < f.items.len()).then_some(i + 1)
                            };
                            if let Some(j) = j {
                                f.items.swap(i, j);
                                f.changed = true;
                                fill(hwnd, &f.items, j);
                            }
                        }
                        1
                    }
                    IDCANCEL_ => {
                        let _ = EndDialog(hwnd, IDCANCEL_ as isize);
                        1
                    }
                    _ => 0,
                }
            }
            _ => 0,
        }
    }
}

/// ブックマークの一覧を出し、選んだものを開く（削除・並べ替えもここで）。
pub(super) fn show(hwnd: HWND) {
    let Some(path) = file() else {
        error_box(hwnd, "設定のフォルダが分かりません。");
        return;
    };
    let list = load(&path);
    if list.is_empty() {
        info_box(
            hwnd,
            "ブックマークはまだありません。フォルダを開いて「このフォルダをブックマーク」（Ctrl+Shift+B）で加えます。",
        );
        return;
    }
    let mut form = Form {
        items: list
            .items()
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        chosen: None,
        changed: false,
    };
    let aligned = template().aligned();
    let r = unsafe {
        DialogBoxIndirectParamW(
            None,
            aligned.as_ptr() as *const DLGTEMPLATE,
            Some(hwnd),
            Some(dialog_proc),
            LPARAM(&mut form as *mut Form as isize),
        )
    };
    if form.changed {
        let text = form.items.join("\n");
        if let Err(e) = PathList::parse(&text, LIMIT).save(&path) {
            error_box(hwnd, &format!("ブックマークを保存できません。\n{e}"));
        }
    }
    if r != IDOK_ as isize {
        return;
    }
    let Some(uri) = form.chosen.and_then(|i| form.items.get(i)) else {
        return;
    };
    match RemoteUri::parse(uri) {
        Some(u) => go(
            Loc {
                target: u.target(),
                path: u.path,
            },
            true,
        ),
        None => error_box(hwnd, &format!("{uri} を読めません。")),
    }
}

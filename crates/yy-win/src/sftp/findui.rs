//! yysftp の検索（WinSCP の「ファイルの検索」）: 表示しているフォルダの下を、ファイルマスクで探す。
//!
//! 探し方は `yy_remote::find`。結果の一覧で選んだものを開く（そのフォルダを表示して選ぶ）。

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;
use yy_remote::RemoteUri;
use yy_remote::filemask::FileMask;
use yy_remote::find::{FindResult, Found};

use super::{browser, set_status, with};
use crate::goto::{CLASS_BUTTON, CLASS_EDIT, CLASS_STATIC, Template};
use crate::util::{error_box, human_size, info_box};

pub(super) const ID_FIND: u16 = 4241;

const IDC_MASK: u16 = 100;
const IDC_DIR: u16 = 101;
const IDC_LIST: u16 = 102;
const IDOK_: u16 = 1;
const IDCANCEL_: u16 = 2;
const CLASS_LISTBOX: u16 = 0x0083;
/// 見つけるものの上限
const LIMIT: usize = 5000;

thread_local! {
    static LAST_MASK: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

struct Form {
    mask: String,
    dir: String,
}

fn text_of(hwnd: HWND, id: u16) -> String {
    let mut buf = vec![0u16; 4096];
    let n = unsafe { GetDlgItemTextW(hwnd, id as i32, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn form_template() -> Template {
    let mut t = Template::dialog("ファイルの検索", 300, 108);
    t.item(
        0,
        7,
        7,
        286,
        9,
        0xFFFF,
        CLASS_STATIC,
        "ファイルマスク（*.log;*.txt|.git/、*>1M、*>=1D など）:",
    );
    let edit = (WS_BORDER | WS_TABSTOP).0 | ES_AUTOHSCROLL as u32;
    t.item(edit, 7, 18, 286, 13, IDC_MASK, CLASS_EDIT, "");
    t.item(
        0,
        7,
        38,
        286,
        9,
        0xFFFF,
        CLASS_STATIC,
        "探すフォルダ（この下をすべて辿ります）:",
    );
    t.item(edit, 7, 49, 286, 13, IDC_DIR, CLASS_EDIT, "");
    t.item(
        0,
        7,
        68,
        286,
        9,
        0xFFFF,
        CLASS_STATIC,
        "フォルダへのリンクはたどりません。探している間は Esc で中止できます。",
    );
    t.item(
        WS_TABSTOP.0 | WS_GROUP.0 | BS_DEFPUSHBUTTON as u32,
        189,
        88,
        50,
        14,
        IDOK_,
        CLASS_BUTTON,
        "探す",
    );
    t.item(
        WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
        243,
        88,
        50,
        14,
        IDCANCEL_,
        CLASS_BUTTON,
        "キャンセル",
    );
    t
}

extern "system" fn form_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    unsafe {
        match msg {
            WM_INITDIALOG => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, lparam.0);
                let f = &*(lparam.0 as *const Form);
                let _ = SetDlgItemTextW(hwnd, IDC_MASK as i32, &HSTRING::from(f.mask.as_str()));
                let _ = SetDlgItemTextW(hwnd, IDC_DIR as i32, &HSTRING::from(f.dir.as_str()));
                1
            }
            WM_COMMAND => match crate::loword(wparam.0) as u16 {
                IDOK_ => {
                    let f = &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Form);
                    f.mask = text_of(hwnd, IDC_MASK).trim().to_owned();
                    f.dir = text_of(hwnd, IDC_DIR).trim().to_owned();
                    let problem = if !f.dir.starts_with('/') {
                        Some("探すフォルダは / で始まるパスで指定してください。".to_owned())
                    } else if f.mask.is_empty() {
                        Some("ファイルマスクを指定してください（すべてなら *）。".to_owned())
                    } else {
                        FileMask::parse(&f.mask).err().map(|e| e.to_string())
                    };
                    match problem {
                        Some(p) => error_box(hwnd, &p),
                        None => {
                            let _ = EndDialog(hwnd, IDOK_ as isize);
                        }
                    }
                    1
                }
                IDCANCEL_ => {
                    let _ = EndDialog(hwnd, IDCANCEL_ as isize);
                    1
                }
                _ => 0,
            },
            _ => 0,
        }
    }
}

/// 結果の一覧の 1 行。
fn row(f: &Found) -> String {
    let path = yy_remote::display(&f.path);
    if f.is_dir {
        format!("{path}/")
    } else {
        format!(
            "{path}\t{}\t{}",
            human_size(f.size),
            super::local_time(f.mtime.max(0) as u64)
        )
    }
}

struct Results {
    rows: Vec<String>,
    title: String,
    /// 選んだ行
    chosen: Option<usize>,
}

fn results_template(title: &str) -> Template {
    let mut t = Template::dialog(title, 420, 260);
    t.item(
        (WS_BORDER | WS_TABSTOP | WS_VSCROLL | WS_HSCROLL).0
            | (LBS_NOTIFY | LBS_USETABSTOPS | LBS_NOINTEGRALHEIGHT) as u32,
        7,
        7,
        406,
        226,
        IDC_LIST,
        CLASS_LISTBOX,
        "",
    );
    t.item(
        WS_TABSTOP.0 | WS_GROUP.0 | BS_DEFPUSHBUTTON as u32,
        309,
        239,
        50,
        14,
        IDOK_,
        CLASS_BUTTON,
        "開く",
    );
    t.item(
        WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
        363,
        239,
        50,
        14,
        IDCANCEL_,
        CLASS_BUTTON,
        "閉じる",
    );
    t
}

extern "system" fn results_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    unsafe {
        match msg {
            WM_INITDIALOG => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, lparam.0);
                let r = &*(lparam.0 as *const Results);
                let _ = SetWindowTextW(hwnd, &HSTRING::from(r.title.as_str()));
                let Ok(list) = GetDlgItem(Some(hwnd), IDC_LIST as i32) else {
                    return 1;
                };
                // 名前・大きさ・日時の列（ダイアログ単位）
                let stops: [i32; 2] = [250, 300];
                SendMessageW(
                    list,
                    LB_SETTABSTOPS,
                    Some(WPARAM(stops.len())),
                    Some(LPARAM(stops.as_ptr() as isize)),
                );
                SendMessageW(list, LB_SETHORIZONTALEXTENT, Some(WPARAM(2000)), None);
                for s in &r.rows {
                    let w = HSTRING::from(s.as_str());
                    SendMessageW(list, LB_ADDSTRING, None, Some(LPARAM(w.as_ptr() as isize)));
                }
                SendMessageW(list, LB_SETCURSEL, Some(WPARAM(0)), None);
                1
            }
            WM_COMMAND => {
                let id = crate::loword(wparam.0) as u16;
                let code = crate::hiword(wparam.0);
                if id == IDOK_ || (id == IDC_LIST && code == LBN_DBLCLK) {
                    let r = &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Results);
                    let i = SendDlgItemMessageW(
                        hwnd,
                        IDC_LIST as i32,
                        LB_GETCURSEL,
                        WPARAM(0),
                        LPARAM(0),
                    )
                    .0;
                    if i >= 0 && (i as usize) < r.rows.len() {
                        r.chosen = Some(i as usize);
                        let _ = EndDialog(hwnd, IDOK_ as isize);
                    }
                    return 1;
                }
                if id == IDCANCEL_ {
                    let _ = EndDialog(hwnd, IDCANCEL_ as isize);
                    return 1;
                }
                0
            }
            _ => 0,
        }
    }
}

fn dialog(owner: HWND, t: Template, proc_: DLGPROC, param: isize) -> isize {
    let aligned = t.aligned();
    unsafe {
        DialogBoxIndirectParamW(
            None,
            aligned.as_ptr() as *const DLGTEMPLATE,
            Some(owner),
            proc_,
            LPARAM(param),
        )
    }
}

/// 検索の画面を出し、探して、結果から選んだものを開く。
pub(super) fn run(hwnd: HWND) {
    let Some(loc) = with(|a| a.loc.clone()).flatten() else {
        info_box(hwnd, "先に接続先のフォルダを開いてください。");
        return;
    };
    let mut form = Form {
        mask: LAST_MASK.with(|m| m.borrow().clone()),
        dir: yy_remote::display(&loc.path),
    };
    if dialog(
        hwnd,
        form_template(),
        Some(form_proc),
        &mut form as *mut Form as isize,
    ) != IDOK_ as isize
    {
        return;
    }
    LAST_MASK.with(|m| *m.borrow_mut() = form.mask.clone());
    let Ok(mask) = FileMask::parse(&form.mask) else {
        return;
    };
    let fs = match browser(&loc.target) {
        Ok((fs, _)) => fs,
        Err(e) => {
            error_box(hwnd, &e);
            return;
        }
    };
    let root = form.dir.clone().into_bytes();
    set_status("探しています…（Esc で中止）");
    let r: std::io::Result<FindResult> = crate::remote::wait(&set_status, move |work| {
        yy_remote::find::find(
            fs.as_ref(),
            &root,
            &mask,
            LIMIT,
            work.cancel_flag(),
            &mut |d| {
                work.report(format!(
                    "探しています: {}（Esc で中止）",
                    yy_remote::display(d)
                ))
            },
        )
    });
    set_status("");
    let r = match r {
        Ok(r) => r,
        Err(e) => {
            error_box(hwnd, &format!("探せませんでした。\n{e}"));
            return;
        }
    };
    let mut note = String::new();
    if r.cancelled {
        note.push_str("（中止）");
    }
    if r.truncated {
        note.push_str(&format!("（{LIMIT} 件で打ち切り）"));
    }
    if !r.skipped.is_empty() {
        note.push_str(&format!("（読めないフォルダ {} 件）", r.skipped.len()));
    }
    if r.found.is_empty() {
        info_box(
            hwnd,
            &format!("{} に合うものはありません。{note}", form.mask),
        );
        return;
    }
    let mut results = Results {
        rows: r.found.iter().map(row).collect(),
        title: format!("検索の結果: {} 件{note}", r.found.len()),
        chosen: None,
    };
    if dialog(
        hwnd,
        results_template("検索の結果"),
        Some(results_proc),
        &mut results as *mut Results as isize,
    ) != IDOK_ as isize
    {
        return;
    }
    if let Some(f) = results.chosen.and_then(|i| r.found.get(i)) {
        super::go_select(RemoteUri {
            user: loc.target.user.clone(),
            host: loc.target.host.clone(),
            port: loc.target.port,
            path: f.path.clone(),
        });
    }
}

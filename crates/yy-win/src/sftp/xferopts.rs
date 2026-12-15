//! yysftp の転送の設定（WinSCP の転送の設定）: アップロード・ダウンロードに使うファイルマスクと、
//! 「新しいものだけ」。起動している間だけ覚える（ドラッグ＆ドロップ・Ctrl+U・Ctrl+D・フォルダの転送に効く）。

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::{BST_CHECKED, CheckDlgButton, IsDlgButtonChecked};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;
use yy_remote::filemask::FileMask;

use super::set_status;
use crate::goto::{CLASS_BUTTON, CLASS_EDIT, CLASS_STATIC, Template};
use crate::util::error_box;

pub(super) const ID_XFER_OPTIONS: u16 = 4242;

const IDC_MASK: u16 = 100;
const IDC_NEWER: u16 = 101;
const IDOK_: u16 = 1;
const IDCANCEL_: u16 = 2;

/// 転送の設定。
#[derive(Clone, Default)]
pub(super) struct Options {
    pub mask: FileMask,
    /// 既にあるものは、送る側が新しいときだけ（確かめずに）置き換える
    pub newer_only: bool,
}

impl Options {
    /// 既定から変えているか（ステータスに出す）。
    pub(super) fn summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        if !self.mask.is_empty() {
            parts.push(format!("マスク {}", self.mask));
        }
        if self.newer_only {
            parts.push("新しいものだけ".to_owned());
        }
        (!parts.is_empty()).then(|| parts.join("、"))
    }
}

thread_local! {
    static OPTIONS: std::cell::RefCell<Options> = std::cell::RefCell::new(Options::default());
}

/// 今の転送の設定。
pub(super) fn current() -> Options {
    OPTIONS.with(|o| o.borrow().clone())
}

struct Form {
    mask: String,
    newer_only: bool,
}

fn template() -> Template {
    let mut t = Template::dialog("転送の設定", 300, 112);
    t.item(
        0,
        7,
        7,
        286,
        9,
        0xFFFF,
        CLASS_STATIC,
        "ファイルマスク（空ならすべて。例: *.txt;*.md|*.bak;.git/、*>=1D）:",
    );
    t.item(
        (WS_BORDER | WS_TABSTOP).0 | ES_AUTOHSCROLL as u32,
        7,
        18,
        286,
        13,
        IDC_MASK,
        CLASS_EDIT,
        "",
    );
    t.item(
        WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
        7,
        38,
        286,
        12,
        IDC_NEWER,
        CLASS_BUTTON,
        "新しいものだけ（送り先の方が新しいか同じなら飛ばし、古ければ確かめずに置き換える）",
    );
    t.item(
        0,
        7,
        56,
        286,
        26,
        0xFFFF,
        CLASS_STATIC,
        "アップロード・ダウンロード（フォルダの中身も）に使います。yysftp を閉じるまで覚えます。\
         同期は同期の画面のマスクを使います。",
    );
    t.item(
        WS_TABSTOP.0 | WS_GROUP.0 | BS_DEFPUSHBUTTON as u32,
        189,
        92,
        50,
        14,
        IDOK_,
        CLASS_BUTTON,
        "OK",
    );
    t.item(
        WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
        243,
        92,
        50,
        14,
        IDCANCEL_,
        CLASS_BUTTON,
        "キャンセル",
    );
    t
}

extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    unsafe {
        match msg {
            WM_INITDIALOG => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, lparam.0);
                let f = &*(lparam.0 as *const Form);
                let _ = SetDlgItemTextW(hwnd, IDC_MASK as i32, &HSTRING::from(f.mask.as_str()));
                if f.newer_only {
                    let _ = CheckDlgButton(hwnd, IDC_NEWER as i32, BST_CHECKED);
                }
                1
            }
            WM_COMMAND => match crate::loword(wparam.0) as u16 {
                IDOK_ => {
                    let f = &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Form);
                    let mut buf = vec![0u16; 4096];
                    let n = GetDlgItemTextW(hwnd, IDC_MASK as i32, &mut buf) as usize;
                    f.mask = String::from_utf16_lossy(&buf[..n]).trim().to_owned();
                    f.newer_only = IsDlgButtonChecked(hwnd, IDC_NEWER as i32) == BST_CHECKED.0;
                    match FileMask::parse(&f.mask) {
                        Ok(_) => {
                            let _ = EndDialog(hwnd, IDOK_ as isize);
                        }
                        Err(e) => error_box(hwnd, &e.to_string()),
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

/// 転送の設定の画面を出す。
pub(super) fn run(hwnd: HWND) {
    let now = current();
    let mut form = Form {
        mask: now.mask.text().to_owned(),
        newer_only: now.newer_only,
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
    if r != IDOK_ as isize {
        return;
    }
    let Ok(mask) = FileMask::parse(&form.mask) else {
        return;
    };
    let options = Options {
        mask,
        newer_only: form.newer_only,
    };
    set_status(&match options.summary() {
        Some(s) => format!("転送の設定: {s}"),
        None => "転送の設定: すべてを転送し、同じ名前があれば確かめます".to_owned(),
    });
    OPTIONS.with(|o| *o.borrow_mut() = options);
}

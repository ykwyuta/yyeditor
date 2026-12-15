//! yysftp の同期（WinSCP の「同期」）: 手元のフォルダと表示している接続先のフォルダを比べ、
//! 確かめてから、フォルダの作成・転送の一覧への追加・削除を行う。
//!
//! 比べ方は `yy_remote::sync`。転送はレジュームできる転送の一覧（`queue`）で行う。

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::{BST_CHECKED, CheckDlgButton, IsDlgButtonChecked};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;
use yy_remote::filemask::FileMask;
use yy_remote::sync::{Action, Direction, Plan, Reason, SyncOptions};
use yy_remote::xfer;

use super::{Loc, refresh, remote_op, set_status, with};
use crate::goto::{CLASS_BUTTON, CLASS_EDIT, CLASS_STATIC, Template};
use crate::util::{error_box, human_size, info_box};

pub(super) const ID_SYNC: u16 = 4240;

const IDC_LOCAL: u16 = 100;
const IDC_BROWSE: u16 = 101;
const IDC_REMOTE: u16 = 102;
const IDC_UP: u16 = 103;
const IDC_DOWN: u16 = 104;
const IDC_BOTH: u16 = 105;
const IDC_DELETE: u16 = 106;
const IDC_MIRROR: u16 = 107;
const IDC_SIZE: u16 = 108;
const IDC_MASK: u16 = 109;
const IDOK_: u16 = 1;
const IDCANCEL_: u16 = 2;

/// 前回の指定（起動している間だけ覚える）。
#[derive(Clone)]
struct Form {
    local: String,
    remote: String,
    direction: Direction,
    delete: bool,
    mirror: bool,
    by_size: bool,
    mask: String,
}

thread_local! {
    static LAST: std::cell::RefCell<Option<Form>> = const { std::cell::RefCell::new(None) };
}

fn template() -> Template {
    let mut t = Template::dialog("同期", 300, 196);
    let label = |t: &mut Template, y: i16, text: &str| {
        t.item(0, 7, y, 286, 9, 0xFFFF, CLASS_STATIC, text);
    };
    let edit = |t: &mut Template, y: i16, w: i16, id: u16| {
        t.item(
            (WS_BORDER | WS_TABSTOP).0 | ES_AUTOHSCROLL as u32,
            7,
            y,
            w,
            13,
            id,
            CLASS_EDIT,
            "",
        );
    };
    label(&mut t, 7, "手元のフォルダ:");
    edit(&mut t, 18, 232, IDC_LOCAL);
    t.item(
        WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
        243,
        18,
        50,
        13,
        IDC_BROWSE,
        CLASS_BUTTON,
        "参照...",
    );
    label(&mut t, 36, "接続先のフォルダ（パス）:");
    edit(&mut t, 47, 286, IDC_REMOTE);
    let radio = |t: &mut Template, y: i16, id: u16, text: &str, first: bool| {
        let group = if first { WS_GROUP.0 } else { 0 };
        t.item(
            WS_TABSTOP.0 | group | BS_AUTORADIOBUTTON as u32,
            7,
            y,
            286,
            11,
            id,
            CLASS_BUTTON,
            text,
        );
    };
    radio(
        &mut t,
        66,
        IDC_UP,
        "手元 → 接続先（接続先を手元に合わせる）",
        true,
    );
    radio(
        &mut t,
        79,
        IDC_DOWN,
        "接続先 → 手元（手元を接続先に合わせる）",
        false,
    );
    radio(
        &mut t,
        92,
        IDC_BOTH,
        "両方（新しい方に合わせる。消さない）",
        false,
    );
    let check = |t: &mut Template, y: i16, id: u16, text: &str, first: bool| {
        let group = if first { WS_GROUP.0 } else { 0 };
        t.item(
            WS_TABSTOP.0 | group | BS_AUTOCHECKBOX as u32,
            7,
            y,
            286,
            11,
            id,
            CLASS_BUTTON,
            text,
        );
    };
    check(
        &mut t,
        110,
        IDC_DELETE,
        "送る側にないものを受ける側から消す",
        true,
    );
    check(
        &mut t,
        123,
        IDC_MIRROR,
        "ミラー（日時が違えば、送る側が古くても送る）",
        false,
    );
    check(&mut t, 136, IDC_SIZE, "大きさが違うものも送る", false);
    label(
        &mut t,
        152,
        "ファイルマスク（例 *.txt;*.md|*.bak;.git/。空ならすべて）:",
    );
    edit(&mut t, 163, 286, IDC_MASK);
    t.item(
        WS_TABSTOP.0 | WS_GROUP.0 | BS_DEFPUSHBUTTON as u32,
        189,
        180,
        50,
        14,
        IDOK_,
        CLASS_BUTTON,
        "比べる",
    );
    t.item(
        WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
        243,
        180,
        50,
        14,
        IDCANCEL_,
        CLASS_BUTTON,
        "キャンセル",
    );
    t
}

fn text_of(hwnd: HWND, id: u16) -> String {
    let mut buf = vec![0u16; 4096];
    let n = unsafe { GetDlgItemTextW(hwnd, id as i32, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn checked(hwnd: HWND, id: u16) -> bool {
    unsafe { IsDlgButtonChecked(hwnd, id as i32) == BST_CHECKED.0 }
}

extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    unsafe {
        match msg {
            WM_INITDIALOG => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, lparam.0);
                let f = &*(lparam.0 as *const Form);
                let set = |id: u16, s: &str| {
                    let _ = SetDlgItemTextW(hwnd, id as i32, &HSTRING::from(s));
                };
                set(IDC_LOCAL, &f.local);
                set(IDC_REMOTE, &f.remote);
                set(IDC_MASK, &f.mask);
                let radio = match f.direction {
                    Direction::Remote => IDC_UP,
                    Direction::Local => IDC_DOWN,
                    Direction::Both => IDC_BOTH,
                };
                let _ = CheckDlgButton(hwnd, radio as i32, BST_CHECKED);
                for (id, on) in [
                    (IDC_DELETE, f.delete),
                    (IDC_MIRROR, f.mirror),
                    (IDC_SIZE, f.by_size),
                ] {
                    if on {
                        let _ = CheckDlgButton(hwnd, id as i32, BST_CHECKED);
                    }
                }
                1
            }
            WM_COMMAND => {
                let id = crate::loword(wparam.0) as u16;
                match id {
                    IDC_BROWSE => {
                        if let Some(p) = crate::grepdlg::browse_folder(hwnd) {
                            let _ = SetDlgItemTextW(
                                hwnd,
                                IDC_LOCAL as i32,
                                &HSTRING::from(p.to_string_lossy().as_ref()),
                            );
                        }
                        1
                    }
                    IDOK_ => {
                        let f = &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Form);
                        f.local = text_of(hwnd, IDC_LOCAL).trim().to_owned();
                        f.remote = text_of(hwnd, IDC_REMOTE).trim().to_owned();
                        f.mask = text_of(hwnd, IDC_MASK).trim().to_owned();
                        f.direction = if checked(hwnd, IDC_DOWN) {
                            Direction::Local
                        } else if checked(hwnd, IDC_BOTH) {
                            Direction::Both
                        } else {
                            Direction::Remote
                        };
                        f.delete = checked(hwnd, IDC_DELETE);
                        f.mirror = checked(hwnd, IDC_MIRROR);
                        f.by_size = checked(hwnd, IDC_SIZE);
                        // 読めないものは閉じずに知らせる
                        let problem = if !Path::new(&f.local).is_dir() {
                            Some("手元のフォルダを指定してください。".to_owned())
                        } else if !f.remote.starts_with('/') {
                            Some("接続先のフォルダは / で始まるパスで指定してください。".to_owned())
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
                }
            }
            _ => 0,
        }
    }
}

fn ask_form(owner: HWND, initial: Form) -> Option<Form> {
    let aligned = template().aligned();
    let mut form = initial;
    let r = unsafe {
        DialogBoxIndirectParamW(
            None,
            aligned.as_ptr() as *const DLGTEMPLATE,
            Some(owner),
            Some(dialog_proc),
            LPARAM(&mut form as *mut Form as isize),
        )
    };
    (r == IDOK_ as isize).then_some(form)
}

fn action_label(a: Action) -> &'static str {
    match a {
        Action::MakeRemoteDir => "接続先にフォルダを作る",
        Action::MakeLocalDir => "手元にフォルダを作る",
        Action::Upload => "送る",
        Action::Download => "受け取る",
        Action::DeleteRemote => "接続先から消す",
        Action::DeleteLocal => "手元から消す（ごみ箱へ）",
    }
}

fn reason_label(r: Reason) -> &'static str {
    match r {
        Reason::Missing => "ない",
        Reason::Newer => "新しい",
        Reason::Older => "古い（ミラー）",
        Reason::SizeDiffers => "大きさが違う",
        Reason::Orphan => "送る側にない",
    }
}

/// 確かめるための説明（件数と最初の項目）。
fn describe(plan: &Plan) -> String {
    let count = |f: &dyn Fn(Action) -> bool| plan.items.iter().filter(|i| f(i.action)).count();
    let up = count(&|a| a == Action::Upload);
    let down = count(&|a| a == Action::Download);
    let dirs = count(&|a| matches!(a, Action::MakeRemoteDir | Action::MakeLocalDir));
    let del = count(&|a| matches!(a, Action::DeleteRemote | Action::DeleteLocal));
    let mut s = format!(
        "送る {up} 件・受け取る {down} 件（合計 {}）\nフォルダの作成 {dirs} 件・削除 {del} 件\n\n",
        human_size(plan.transfer_bytes())
    );
    const SHOWN: usize = 25;
    for i in plan.items.iter().take(SHOWN) {
        s.push_str(&format!(
            "{}: {}{}（{}）\n",
            action_label(i.action),
            i.rel,
            if i.is_dir { "/" } else { "" },
            reason_label(i.reason)
        ));
    }
    if plan.items.len() > SHOWN {
        s.push_str(&format!("…ほか {} 件\n", plan.items.len() - SHOWN));
    }
    if !plan.skipped.is_empty() {
        s.push_str(&format!("\n比べなかったもの {} 件:\n", plan.skipped.len()));
        for (p, why) in plan.skipped.iter().take(5) {
            s.push_str(&format!("{p}: {why}\n"));
        }
    }
    s
}

/// 相対パス（`/` 区切り）を手元のパスにする。
fn local_path(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_owned();
    for part in rel.split('/').filter(|s| !s.is_empty()) {
        p.push(part);
    }
    p
}

/// 同期の画面を出し、比べて、確かめてから行う。
pub(super) fn run(hwnd: HWND) {
    let Some(loc) = with(|a| a.loc.clone()).flatten() else {
        info_box(hwnd, "先に接続先のフォルダを開いてください。");
        return;
    };
    let mut initial = LAST.with(|l| l.borrow().clone()).unwrap_or(Form {
        local: String::new(),
        remote: String::new(),
        direction: Direction::Remote,
        delete: false,
        mirror: false,
        by_size: false,
        mask: String::new(),
    });
    initial.remote = yy_remote::display(&loc.path);
    let Some(form) = ask_form(hwnd, initial) else {
        return;
    };
    LAST.with(|l| *l.borrow_mut() = Some(form.clone()));
    let local = PathBuf::from(&form.local);
    let remote = form.remote.clone().into_bytes();
    let Ok(mask) = FileMask::parse(&form.mask) else {
        return;
    };
    let opts = SyncOptions {
        direction: form.direction,
        delete: form.delete && form.direction != Direction::Both,
        mirror: form.mirror,
        by_size: form.by_size,
        mask,
        ..SyncOptions::default()
    };
    let (l2, r2) = (local.clone(), remote.clone());
    let plan = match remote_op(
        &loc.target,
        "手元と接続先を比べています…（Esc で中止）",
        move |s| yy_remote::sync::compare(&l2, s, &r2, &opts),
    ) {
        Ok(p) => p,
        Err(e) => {
            error_box(hwnd, &format!("比べられませんでした。\n{e}"));
            return;
        }
    };
    if plan.is_empty() {
        let mut msg = "違いはありません。".to_owned();
        if !plan.skipped.is_empty() {
            msg.push_str(&format!("\n\n{}", describe(&plan)));
        }
        info_box(hwnd, &msg);
        return;
    }
    let ok = unsafe {
        MessageBoxW(
            Some(hwnd),
            &HSTRING::from(format!("{}\nこのとおり行いますか？", describe(&plan))),
            &HSTRING::from("同期"),
            MB_OKCANCEL | MB_ICONQUESTION,
        )
    } == IDOK;
    if !ok {
        return;
    }
    let remote_loc = Loc {
        target: loc.target.clone(),
        path: remote,
    };
    execute(hwnd, &remote_loc, &local, plan);
}

/// 計画を行う: フォルダを作り、転送を一覧に入れ、消す。
fn execute(hwnd: HWND, remote: &Loc, local: &Path, plan: Plan) {
    let protocol = super::protocol_for(&remote.target);
    let remote_of = |rel: &str| yy_remote::join_remote(&remote.path, rel.as_bytes());
    // 手元のフォルダ
    for i in plan
        .items
        .iter()
        .filter(|i| i.action == Action::MakeLocalDir)
    {
        let p = local_path(local, &i.rel);
        if let Err(e) = std::fs::create_dir_all(&p) {
            error_box(hwnd, &format!("{} を作れません。\n{e}", p.display()));
            return;
        }
    }
    // 接続先のフォルダ（浅い順に並んでいる）
    let mk: Vec<Vec<u8>> = plan
        .items
        .iter()
        .filter(|i| i.action == Action::MakeRemoteDir)
        .map(|i| remote_of(&i.rel))
        .collect();
    if !mk.is_empty()
        && let Err(e) = remote_op(
            &remote.target,
            "接続先にフォルダを作っています…",
            move |s| {
                for d in &mk {
                    if s.try_stat(d)?.is_none() {
                        s.make_dir(d)?;
                    }
                }
                Ok(())
            },
        )
    {
        error_box(hwnd, &format!("接続先にフォルダを作れませんでした。\n{e}"));
        return;
    }
    // 転送（受ける側にあれば上書き）
    let mut jobs = Vec::new();
    let mut errors = Vec::new();
    for i in &plan.items {
        let mut uri = remote.uri();
        uri.path = remote_of(&i.rel);
        let lp = local_path(local, &i.rel);
        match i.action {
            Action::Upload => {
                let exists = i.reason != Reason::Missing;
                match xfer::upload_job(0, protocol, &lp, uri, exists) {
                    Ok(j) => jobs.push(j),
                    Err(e) => errors.push(format!("{}: {e}", lp.display())),
                }
            }
            Action::Download => {
                let exists = lp.exists();
                jobs.push(xfer::download_job(
                    0,
                    protocol,
                    uri,
                    i.size,
                    i.mtime.max(0) as u64,
                    &lp,
                    exists,
                ));
            }
            _ => {}
        }
    }
    let queued = jobs.len();
    super::queue::enqueue(hwnd, jobs, errors);
    // 削除（転送とは別に、確かめてから）
    let deletes: Vec<_> = plan
        .items
        .iter()
        .filter(|i| matches!(i.action, Action::DeleteRemote | Action::DeleteLocal))
        .cloned()
        .collect();
    let mut deleted = 0usize;
    if !deletes.is_empty() {
        let remote_del: Vec<(Vec<u8>, bool)> = deletes
            .iter()
            .filter(|i| i.action == Action::DeleteRemote)
            .map(|i| (remote_of(&i.rel), i.is_dir))
            .collect();
        if !remote_del.is_empty() {
            let n = remote_del.len();
            match remote_op(
                &remote.target,
                "接続先から消しています…",
                move |s| {
                    for (p, dir) in &remote_del {
                        s.remove(p, *dir)?;
                    }
                    Ok(())
                },
            ) {
                Ok(()) => deleted += n,
                Err(e) => error_box(hwnd, &format!("接続先から消せませんでした。\n{e}")),
            }
        }
        for i in deletes.iter().filter(|i| i.action == Action::DeleteLocal) {
            let p = local_path(local, &i.rel);
            match crate::fm::recycle(&p) {
                Ok(()) => deleted += 1,
                Err(e) => {
                    error_box(hwnd, &format!("{} を消せませんでした。\n{e}", p.display()));
                    break;
                }
            }
        }
    }
    refresh();
    set_status(&format!(
        "同期: {queued} 件を転送の一覧に入れ、{deleted} 件を消しました"
    ));
}

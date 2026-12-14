//! yysftp の「最新に保つ」（WinSCP の keepuptodate）: 手元のフォルダを見張り、増えた・変わったファイルを
//! 表示している接続先のフォルダへ送り続ける（選べば、手元で消したものを接続先からも消す）。
//!
//! 見張りは作業スレッドで 1 秒ごとに様子を取り直し（`yy_remote::keep`）、2 回続けて同じ（書き終えた）
//! 違いをフレームに知らせる。送るのはレジュームできる転送の一覧（`queue`）。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;
use yy_remote::filemask::FileMask;
use yy_remote::keep::{Changes, diff, snapshot};
use yy_remote::xfer;

use super::{Loc, queue, remote_op, set_status, with};
use crate::util::{error_box, info_box};

pub(super) const ID_KEEP: u16 = 4245;
pub(super) const WM_APP_KEEP: u32 = WM_APP + 75;

/// 見張りの間隔
const INTERVAL: Duration = Duration::from_secs(1);
/// 違いがなくても知らせる間隔（転送中で送れなかったものをもう一度送る）
const HEARTBEAT: u32 = 10;

struct Keep {
    local: PathBuf,
    remote: Loc,
    delete: bool,
    stop: Arc<AtomicBool>,
    rx: Receiver<Changes>,
    /// 転送中だったなどで、まだ送れていないファイル（相対パス）
    retry: Vec<String>,
    /// 知らせを処理している（接続先の操作を待つ間に次の知らせが来ても重ねない）
    busy: bool,
}

thread_local! {
    static KEEP: std::cell::RefCell<Option<Keep>> = const { std::cell::RefCell::new(None) };
}

/// 見張っているか。
pub(super) fn active() -> bool {
    KEEP.with(|k| k.borrow().is_some())
}

/// 見張りを止める。
pub(super) fn stop() {
    if let Some(k) = KEEP.with(|k| k.borrow_mut().take()) {
        k.stop.store(true, Ordering::Relaxed);
        set_status(&format!("最新に保つのをやめました: {}", k.local.display()));
    }
}

/// メニューから: 止めているなら始め、見張っているなら止める。
pub(super) fn toggle(hwnd: HWND) {
    if active() {
        stop();
        with(|a| a.update_menu());
        return;
    }
    let Some(remote) = with(|a| a.loc.clone()).flatten() else {
        info_box(hwnd, "先に送り先（接続先のフォルダ）を開いてください。");
        return;
    };
    let Some(local) = crate::grepdlg::browse_folder(hwnd) else {
        return;
    };
    let mask = super::xferopts::current().mask;
    let text = format!(
        "手元のフォルダ\n  {}\nで増えた・変わったファイルを、接続先のフォルダ\n  {}\nへ送り続けます{}。\n\n\
         手元で消したものを接続先からも消しますか？\n\
         「はい」: 消す　「いいえ」: 消さない　「キャンセル」: やめる\n\n\
         今の違いは送りません（先に「同期」で合わせてください）。止めるにはもう一度同じメニューを選びます。",
        local.display(),
        remote.uri(),
        if mask.is_empty() {
            String::new()
        } else {
            format!("（ファイルマスク {mask}）")
        }
    );
    let r = unsafe {
        MessageBoxW(
            Some(hwnd),
            &HSTRING::from(text),
            &HSTRING::from("最新に保つ"),
            MB_YESNOCANCEL | MB_ICONQUESTION,
        )
    };
    let delete = match r {
        IDYES => true,
        IDNO => false,
        _ => return,
    };
    start(hwnd, local, remote, mask, delete);
    with(|a| a.update_menu());
}

fn start(hwnd: HWND, local: PathBuf, remote: Loc, mask: FileMask, delete: bool) {
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    let frame = hwnd.0 as isize;
    let (root, flag) = (local.clone(), stop.clone());
    std::thread::spawn(move || {
        let post = || unsafe {
            let _ = PostMessageW(
                Some(HWND(frame as *mut _)),
                WM_APP_KEEP,
                WPARAM(0),
                LPARAM(0),
            );
        };
        let mut last = snapshot(&root, &mask);
        let mut seen = last.clone();
        let mut quiet = 0u32;
        while !flag.load(Ordering::Relaxed) {
            std::thread::sleep(INTERVAL);
            if flag.load(Ordering::Relaxed) {
                break;
            }
            let now = snapshot(&root, &mask);
            if now != last && now == seen {
                // 1 秒の間に変わらなかった（書き終えた）違いを知らせる
                let changes = diff(&last, &now);
                last = now.clone();
                if tx.send(changes).is_err() {
                    break;
                }
                post();
                quiet = 0;
            } else {
                quiet += 1;
                if quiet >= HEARTBEAT {
                    quiet = 0;
                    post();
                }
            }
            seen = now;
        }
    });
    set_status(&format!(
        "最新に保っています: {} → {}",
        local.display(),
        remote.uri()
    ));
    KEEP.with(|k| {
        *k.borrow_mut() = Some(Keep {
            local,
            remote,
            delete,
            stop,
            rx,
            retry: Vec::new(),
            busy: false,
        })
    });
}

/// 見張りの知らせ（[`WM_APP_KEEP`]）: 違いを接続先に反映する。
pub(super) fn on_changes(hwnd: HWND) {
    // 溜まっている違いをまとめる
    let Some((local, remote, delete, mut changes)) = KEEP.with(|k| {
        let mut k = k.borrow_mut();
        let k = k.as_mut()?;
        if k.busy {
            return None;
        }
        let mut all = Changes::default();
        for c in k.rx.try_iter() {
            all.dirs.extend(c.dirs);
            all.files.extend(c.files);
            all.removed.extend(c.removed);
        }
        all.files.append(&mut k.retry);
        if all.is_empty() {
            return None;
        }
        k.busy = true;
        Some((k.local.clone(), k.remote.clone(), k.delete, all))
    }) else {
        return;
    };
    changes.files.sort();
    changes.files.dedup();
    // 消えてからまた作られたものは消さない
    changes
        .removed
        .retain(|(r, _)| !changes.files.contains(r) && !changes.dirs.contains(r));
    let result = apply(hwnd, &local, &remote, delete, &changes);
    KEEP.with(|k| {
        if let Some(k) = k.borrow_mut().as_mut() {
            k.busy = false;
            if let Ok(retry) = result {
                k.retry = retry;
            }
        }
    });
}

/// 反映する。送れなかったもの（相対パス）を返す。
fn apply(
    hwnd: HWND,
    local: &std::path::Path,
    remote: &Loc,
    delete: bool,
    changes: &Changes,
) -> Result<Vec<String>, ()> {
    let base = remote.path.clone();
    let dirs: Vec<Vec<u8>> = changes
        .dirs
        .iter()
        .map(|d| yy_remote::join_remote(&base, d.as_bytes()))
        .collect();
    let files: Vec<Vec<u8>> = changes
        .files
        .iter()
        .map(|f| yy_remote::join_remote(&base, f.as_bytes()))
        .collect();
    let removed: Vec<(Vec<u8>, bool)> = if delete {
        changes
            .removed
            .iter()
            .map(|(r, d)| (yy_remote::join_remote(&base, r.as_bytes()), *d))
            .collect()
    } else {
        Vec::new()
    };
    let removed_count = removed.len();
    let r = remote_op(
        &remote.target,
        "変わったものを接続先に反映しています…",
        move |s| {
            for d in &dirs {
                if s.try_stat(d)?.is_none() {
                    s.make_dir(d)?;
                }
            }
            for (p, is_dir) in &removed {
                if s.try_stat(p)?.is_some() {
                    s.remove(p, *is_dir)?;
                }
            }
            files
                .iter()
                .map(|p| Ok(s.try_stat(p)?.is_some()))
                .collect::<std::io::Result<Vec<bool>>>()
        },
    );
    let exists = match r {
        Ok(e) => e,
        Err(e) => {
            // 接続できないなどは止めて知らせる（見張りを続けると同じ失敗を繰り返す）
            stop();
            with(|a| a.update_menu());
            error_box(
                hwnd,
                &format!("接続先に反映できないので、最新に保つのをやめました。\n{e}"),
            );
            return Err(());
        }
    };
    let protocol = super::protocol_for(&remote.target);
    let mut jobs = Vec::new();
    let mut retry = Vec::new();
    for (rel, exists) in changes.files.iter().zip(exists) {
        let mut path = local.to_owned();
        for part in rel.split('/') {
            path.push(part);
        }
        match xfer::upload_job(
            0,
            protocol,
            &path,
            remote.child(rel.as_bytes()).uri(),
            exists,
        ) {
            Ok(j) => jobs.push(j),
            // 書き換えの途中で読めないなど: 次の知らせでもう一度
            Err(_) if path.exists() => retry.push(rel.clone()),
            Err(_) => {}
        }
    }
    let (count, _, failed) = queue::add_jobs(jobs);
    for (job, _) in failed {
        // 同じファイルを転送中: 終わってから送り直す
        if let Ok(rel) = job.local.strip_prefix(local) {
            retry.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    let mut parts = Vec::new();
    if count > 0 {
        parts.push(format!("{count} 件を送ります"));
    }
    if removed_count > 0 {
        parts.push(format!("{removed_count} 件を消しました"));
    }
    if !retry.is_empty() {
        parts.push(format!("{} 件は後で送ります", retry.len()));
    }
    if !parts.is_empty() {
        set_status(&format!("最新に保つ: {}", parts.join("、")));
    }
    Ok(retry)
}

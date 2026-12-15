//! yysftp の接続先のファイルの操作（WinSCP のプロパティ・リンク・複製・ハッシュ・容量に当たるもの）。
//!
//! 操作そのものは `yy_remote::ops`（SFTP と SCP用シェル）で行い、ここでは入力を尋ねて結果を見せる。

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    IDCANCEL, IDYES, MB_ICONQUESTION, MB_YESNO, MB_YESNOCANCEL, MessageBoxW,
};
use windows::core::HSTRING;
use yy_remote::ops::{self, HashAlg, ModeChange};

use super::{Item, Loc, local_time, refresh, remote_op, set_status, with};
use crate::goto::prompt_text;
use crate::util::{error_box, human_size, info_box};

pub(super) const ID_PROPERTIES: u16 = 4230;
pub(super) const ID_CHMOD: u16 = 4231;
pub(super) const ID_CHOWN: u16 = 4232;
pub(super) const ID_TOUCH: u16 = 4233;
pub(super) const ID_SYMLINK: u16 = 4234;
pub(super) const ID_DUPLICATE: u16 = 4235;
pub(super) const ID_CHECKSUM: u16 = 4236;
pub(super) const ID_SPACE: u16 = 4237;

/// 選んでいる項目（フルパスと項目）。
type Selected = Vec<(Vec<u8>, Item)>;

/// 選んでいる項目と、表示している場所。
fn selection() -> Option<(Loc, Selected)> {
    with(|a| {
        let loc = a.loc.clone()?;
        let items = a
            .selected()
            .iter()
            .filter_map(|&i| a.items.get(i).cloned())
            .map(|it| (yy_remote::join_remote(&loc.path, &it.name), it))
            .collect();
        Some((loc, items))
    })
    .flatten()
}

fn ask(
    hwnd: HWND,
    text: &str,
    buttons: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE,
) -> i32 {
    unsafe {
        MessageBoxW(
            Some(hwnd),
            &HSTRING::from(text),
            &HSTRING::from("yysftp"),
            buttons | MB_ICONQUESTION,
        )
        .0
    }
}

/// メニューの項目を処理する。処理したら `true`。
pub(super) fn command(hwnd: HWND, id: u16) -> bool {
    match id {
        ID_PROPERTIES => properties(hwnd),
        ID_CHMOD => chmod(hwnd),
        ID_CHOWN => chown(hwnd),
        ID_TOUCH => touch(hwnd),
        ID_SYMLINK => symlink(hwnd),
        ID_DUPLICATE => duplicate(hwnd),
        ID_CHECKSUM => checksum(hwnd),
        ID_SPACE => space(hwnd),
        _ => return false,
    }
    true
}

/// プロパティ（選んでいなければ表示しているフォルダ）。
fn properties(hwnd: HWND) {
    let Some((loc, items)) = selection() else {
        return;
    };
    let path = match items.as_slice() {
        [] => loc.path.clone(),
        [(p, _)] => p.clone(),
        many => {
            let files = many.iter().filter(|(_, i)| !i.is_dir()).count();
            let size: u64 = many
                .iter()
                .filter(|(_, i)| !i.is_dir())
                .filter_map(|(_, i)| i.attrs.size)
                .sum();
            info_box(
                hwnd,
                &format!(
                    "{} 項目（ファイル {files}・フォルダ {}）\nファイルの大きさの合計: {}",
                    many.len(),
                    many.len() - files,
                    human_size(size)
                ),
            );
            return;
        }
    };
    let p = path.clone();
    let r = remote_op(&loc.target, "情報を読んでいます…", move |s| {
        let d = s.details(&p)?;
        let space = if d.is_dir() { s.space(&p).ok() } else { None };
        Ok((d, space, s.kind()))
    });
    match r {
        Ok((d, space, kind)) => {
            let kind_name = if d.is_symlink() {
                "シンボリック リンク"
            } else if d.is_dir() {
                "フォルダ"
            } else {
                "ファイル"
            };
            let attrs = yy_remote::sftp::Attrs {
                permissions: Some(d.mode),
                ..Default::default()
            };
            let who = |name: &str, id: Option<u32>| match (name.is_empty(), id) {
                (false, Some(i)) => format!("{name}（{i}）"),
                (false, None) => name.to_owned(),
                (true, Some(i)) => i.to_string(),
                (true, None) => "不明".into(),
            };
            let mut text = format!(
                "場所: {}:{}\n種類: {kind_name}\n",
                loc.target,
                yy_remote::display(&path)
            );
            if let Some(t) = &d.link_target {
                text.push_str(&format!("リンク先: {}\n", yy_remote::display(t)));
            }
            if !d.is_dir() {
                text.push_str(&format!(
                    "大きさ: {}（{} バイト）\n",
                    human_size(d.size),
                    crate::util::group_digits(d.size)
                ));
            }
            text.push_str(&format!(
                "権限: {}（{:04o}）\n所有者: {}\nグループ: {}\n",
                attrs.mode_string(),
                d.permissions(),
                who(&d.owner, d.uid),
                who(&d.group, d.gid)
            ));
            if let Some(m) = d.mtime {
                text.push_str(&format!("更新日時: {}\n", local_time(m.max(0) as u64)));
            }
            if let Some(a) = d.atime {
                text.push_str(&format!("アクセス日時: {}\n", local_time(a.max(0) as u64)));
            }
            if let Some(sp) = space {
                text.push_str(&format!(
                    "ファイルシステムの空き: {} / {}\n",
                    human_size(sp.available),
                    human_size(sp.total)
                ));
            }
            text.push_str(&format!("（{kind} で取得）"));
            info_box(hwnd, &text);
        }
        Err(e) => error_box(hwnd, &format!("情報を読めませんでした。\n{e}")),
    }
}

/// 権限の変更（chmod）。
fn chmod(hwnd: HWND) {
    let Some((loc, items)) = selection() else {
        return;
    };
    if items.is_empty() {
        return;
    }
    let initial = items[0]
        .1
        .attrs
        .permissions
        .map(|p| format!("{:o}", p & 0o7777))
        .unwrap_or_else(|| "644".into());
    let Some(text) = prompt_text(
        hwnd,
        "権限の変更",
        "新しい権限（8 進数の 644・755、または rwxr-xr-x）:",
        &initial,
    ) else {
        return;
    };
    let Some(mode) = ops::parse_mode(&text) else {
        error_box(
            hwnd,
            &format!("権限（{text}）を読めません。例: 644、0755、rwxr-x---"),
        );
        return;
    };
    let mut recursive = false;
    let mut files_without_x = false;
    if items.iter().any(|(_, i)| i.is_dir()) {
        match ask(
            hwnd,
            "フォルダの中身にも同じ権限を設定しますか？\n\nはい: 中身にも設定する\nいいえ: 選んだものだけ",
            MB_YESNOCANCEL,
        ) {
            r if r == IDCANCEL.0 => return,
            r => recursive = r == IDYES.0,
        }
        if recursive && mode & 0o111 != 0 {
            files_without_x = ask(
                hwnd,
                "中身のファイルからは実行の権限（x）を外しますか？（フォルダには x を付けたままにします）",
                MB_YESNO,
            ) == IDYES.0;
        }
    }
    let paths: Vec<Vec<u8>> = items.into_iter().map(|(p, _)| p).collect();
    let change = ModeChange {
        mode,
        recursive,
        files_without_x,
    };
    let r = remote_op(&loc.target, "権限を変えています…", move |s| {
        let mut n = 0;
        for p in &paths {
            n += s.change_mode(p, change)?;
        }
        Ok(n)
    });
    match r {
        Ok(n) => {
            refresh();
            set_status(&format!("{n} 項目の権限を {mode:04o} にしました"));
        }
        Err(e) => {
            refresh();
            error_box(hwnd, &format!("権限を変えられませんでした。\n{e}"));
        }
    }
}

/// 所有者・グループの変更（chown）。
fn chown(hwnd: HWND) {
    let Some((loc, items)) = selection() else {
        return;
    };
    let Some((first, _)) = items.first() else {
        return;
    };
    let p = first.clone();
    let current = remote_op(&loc.target, "情報を読んでいます…", move |s| {
        Ok((s.details(&p)?, s.kind()))
    });
    let (d, kind) = match current {
        Ok(v) => v,
        Err(e) => {
            error_box(hwnd, &format!("情報を読めませんでした。\n{e}"));
            return;
        }
    };
    // SFTP は番号で設定する
    let numeric = kind == "SFTP";
    let initial = if numeric || d.owner.is_empty() {
        format!(
            "{}:{}",
            d.uid.map(|u| u.to_string()).unwrap_or_default(),
            d.gid.map(|g| g.to_string()).unwrap_or_default()
        )
    } else {
        format!("{}:{}", d.owner, d.group)
    };
    let label = if numeric {
        "所有者:グループ（SFTP では番号。例 1000:1000。片方だけなら 1000 や :1000）:"
    } else {
        "所有者:グループ（名前か番号。片方だけなら yamada や :dev）:"
    };
    let Some(text) = prompt_text(hwnd, "所有者の変更", label, &initial) else {
        return;
    };
    let owner = ops::parse_owner(&text);
    let paths: Vec<Vec<u8>> = items.into_iter().map(|(p, _)| p).collect();
    let r = remote_op(&loc.target, "所有者を変えています…", move |s| {
        for p in &paths {
            s.set_owner(p, &owner)?;
        }
        Ok(paths.len())
    });
    refresh();
    match r {
        Ok(n) => set_status(&format!("{n} 項目の所有者を変えました")),
        Err(e) => error_box(hwnd, &format!("所有者を変えられませんでした。\n{e}")),
    }
}

/// このパソコンの地域の日時を UNIX 時刻にする。
fn local_to_unix((y, mo, d, h, mi, s): (i32, u32, u32, u32, u32, u32)) -> Option<i64> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};
    let local = SYSTEMTIME {
        wYear: y as u16,
        wMonth: mo as u16,
        wDay: d as u16,
        wHour: h as u16,
        wMinute: mi as u16,
        wSecond: s as u16,
        ..Default::default()
    };
    let mut utc = SYSTEMTIME::default();
    let mut ft = FILETIME::default();
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut ft).ok()?;
    }
    let t = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    Some((t / 10_000_000) as i64 - 11_644_473_600)
}

/// 更新日時の変更（touch）。
fn touch(hwnd: HWND) {
    let Some((loc, items)) = selection() else {
        return;
    };
    let Some((_, first)) = items.first() else {
        return;
    };
    let initial = first
        .attrs
        .mtime
        .map(|t| local_time(u64::from(t)))
        .unwrap_or_default();
    let Some(text) = prompt_text(
        hwnd,
        "更新日時の変更",
        "新しい更新日時（このパソコンの時刻。例 2026/12/14 09:30）:",
        &initial,
    ) else {
        return;
    };
    let Some(mtime) = ops::parse_datetime(&text).and_then(local_to_unix) else {
        error_box(
            hwnd,
            &format!("日時（{text}）を読めません。例: 2026/12/14 09:30"),
        );
        return;
    };
    let paths: Vec<Vec<u8>> = items.into_iter().map(|(p, _)| p).collect();
    let r = remote_op(
        &loc.target,
        "更新日時を変えています…",
        move |s| {
            for p in &paths {
                s.set_mtime(p, mtime)?;
            }
            Ok(paths.len())
        },
    );
    refresh();
    match r {
        Ok(n) => set_status(&format!("{n} 項目の更新日時を変えました")),
        Err(e) => error_box(hwnd, &format!("更新日時を変えられませんでした。\n{e}")),
    }
}

/// シンボリックリンクを作る（選んだ項目を指す。選んでいなければ指す先も尋ねる）。
fn symlink(hwnd: HWND) {
    let Some((loc, items)) = selection() else {
        return;
    };
    let (target_initial, name_initial) = match items.as_slice() {
        [(_, it)] => {
            let n = yy_remote::display(&it.name);
            (n.clone(), format!("{n}-link"))
        }
        _ => (String::new(), "link".into()),
    };
    let Some(name) = prompt_text(
        hwnd,
        "シンボリックリンクを作る",
        "リンクの名前（このフォルダに作ります）:",
        &name_initial,
    ) else {
        return;
    };
    let name = name.trim().to_owned();
    if let Err(e) = yy_config::workspace::check_name(&name, true) {
        error_box(hwnd, &e);
        return;
    }
    let Some(target) = prompt_text(
        hwnd,
        "シンボリックリンクを作る",
        "指す先（このフォルダからの相対パスか /で始まるパス）:",
        &target_initial,
    ) else {
        return;
    };
    if target.trim().is_empty() {
        return;
    }
    let link = yy_remote::join_remote(&loc.path, name.as_bytes());
    let target = target.trim().as_bytes().to_vec();
    let r = remote_op(&loc.target, "リンクを作っています…", move |s| {
        s.symlink(&target, &link)
    });
    refresh();
    if let Err(e) = r {
        error_box(hwnd, &format!("リンクを作れませんでした。\n{e}"));
    }
}

/// 接続先の中で複製する（同じフォルダに別の名前で）。
fn duplicate(hwnd: HWND) {
    let Some((loc, items)) = selection() else {
        return;
    };
    let [(from, it)] = items.as_slice() else {
        info_box(hwnd, "複製する項目を 1 つ選んでください。");
        return;
    };
    let name = yy_remote::display(&it.name);
    let initial = yy_config::workspace::copy_name(&name, 1, it.is_dir());
    let Some(new_name) = prompt_text(
        hwnd,
        "接続先で複製",
        "複製の名前（同じフォルダに作ります。フォルダは中身ごと）:",
        &initial,
    ) else {
        return;
    };
    let new_name = new_name.trim().to_owned();
    if let Err(e) = yy_config::workspace::check_name(&new_name, true) {
        error_box(hwnd, &e);
        return;
    }
    let from = from.clone();
    let to = yy_remote::join_remote(&loc.path, new_name.as_bytes());
    let r = remote_op(
        &loc.target,
        "接続先で複製しています…",
        move |s| s.copy(&from, &to),
    );
    refresh();
    match r {
        Ok(()) => set_status(&format!("{name} を {new_name} に複製しました")),
        Err(e) => error_box(hwnd, &format!("複製できませんでした。\n{e}")),
    }
}

/// 選んだファイルのハッシュ（SHA-256）を計算し、表示してクリップボードにコピーする。
fn checksum(hwnd: HWND) {
    let Some((loc, items)) = selection() else {
        return;
    };
    let files: Vec<(Vec<u8>, String)> = items
        .into_iter()
        .filter(|(_, i)| !i.is_dir())
        .map(|(p, i)| (p, yy_remote::display(&i.name)))
        .collect();
    if files.is_empty() {
        info_box(hwnd, "ハッシュを計算するファイルを選んでください。");
        return;
    }
    let r = remote_op(
        &loc.target,
        "ハッシュを計算しています…",
        move |s| {
            files
                .iter()
                .map(|(p, n)| Ok((s.checksum(p, HashAlg::Sha256)?, n.clone())))
                .collect::<std::io::Result<Vec<_>>>()
        },
    );
    match r {
        Ok(list) => {
            // sha256sum と同じ形（照合に使える）
            let text: String = list.iter().map(|(h, n)| format!("{h}  {n}\r\n")).collect();
            let _ = crate::clipboard::set_text(hwnd, &text, false);
            info_box(
                hwnd,
                &format!(
                    "{}（SHA-256）\n\nクリップボードにコピーしました。",
                    text.trim_end()
                ),
            );
        }
        Err(e) => error_box(hwnd, &format!("ハッシュを計算できませんでした。\n{e}")),
    }
}

/// 表示しているフォルダのファイルシステムの空き容量。
fn space(hwnd: HWND) {
    let Some(loc) = with(|a| a.loc.clone()).flatten() else {
        return;
    };
    let p = loc.path.clone();
    match remote_op(&loc.target, "容量を調べています…", move |s| {
        s.space(&p)
    }) {
        Ok(sp) => info_box(
            hwnd,
            &format!(
                "{}:{}\n空き: {}\n全体: {}",
                loc.target,
                yy_remote::display(&loc.path),
                human_size(sp.available),
                human_size(sp.total)
            ),
        ),
        Err(e) => error_box(hwnd, &format!("容量を調べられませんでした。\n{e}")),
    }
}

//! エディタ（yyeditor）・ターミナル（yyterm）から、ファイル転送（yysftp）で開く（13 章）。
//!
//! - フォルダ: `yysftp ssh://接続先/フォルダ`（そのフォルダを開く）
//! - ファイル: `yysftp --select ssh://接続先/ファイル`（そのフォルダを開いてファイルを選ぶ）
//! - ワークスペース: `yysftp --workspace ファイル.yyworkspace`（ツリーにそのワークスペースのリモートの
//!   フォルダを並べる）
//!
//! yysftp はリモート（`ssh://`）だけを扱うので、手元のパスは開かない。

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use yy_remote::RemoteUri;

/// 実行ファイルと同じフォルダの yysftp（なければ `None`）。
pub(crate) fn sftp_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.parent()?.join("yysftp.exe");
    exe.is_file().then_some(exe)
}

/// yysftp で開くもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SftpOpen {
    /// フォルダを開く
    Folder(RemoteUri),
    /// フォルダを開いてファイルを選ぶ
    File(RemoteUri),
    /// ワークスペースのファイル（ツリーに並べる）。あわせて開くフォルダ
    Workspace(PathBuf, Option<RemoteUri>),
}

impl SftpOpen {
    /// yysftp の引数。
    pub(crate) fn args(&self) -> Vec<OsString> {
        match self {
            SftpOpen::Folder(u) => vec![u.to_string().into()],
            SftpOpen::File(u) => vec!["--select".into(), u.to_string().into()],
            SftpOpen::Workspace(file, folder) => {
                let mut v: Vec<OsString> = vec!["--workspace".into(), file.into()];
                if let Some(u) = folder {
                    v.push(u.to_string().into());
                }
                v
            }
        }
    }
}

/// yysftp を起動する。
pub(crate) fn open(what: &SftpOpen) -> Result<(), String> {
    let Some(exe) = sftp_exe() else {
        return Err("yysftp.exe が同じフォルダにありません。".into());
    };
    std::process::Command::new(&exe)
        .args(what.args())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("yysftp を起動できませんでした。\n{e}"))
}

/// ワークスペースの項目（`ssh://…` のパス）を yysftp で開く。`is_dir` でなければファイルを選ぶ。
/// 手元のパスなら `Err`。
pub(crate) fn open_path(path: &Path, is_dir: bool) -> Result<(), String> {
    let Some(u) = path.to_str().and_then(RemoteUri::parse) else {
        return Err("yysftp で開けるのはリモート（ssh://）のファイル・フォルダです。".into());
    };
    open(&if is_dir {
        SftpOpen::Folder(u)
    } else {
        SftpOpen::File(u)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_arguments() {
        let u = RemoteUri::parse("ssh://user@build/home/user/プロジェクト").unwrap();
        let s = u.to_string();
        assert_eq!(SftpOpen::Folder(u.clone()).args(), vec![OsString::from(&s)]);
        assert_eq!(
            SftpOpen::File(u.clone()).args(),
            vec![OsString::from("--select"), OsString::from(&s)]
        );
        let ws = PathBuf::from(r"C:\作業\a b.yyworkspace");
        assert_eq!(
            SftpOpen::Workspace(ws.clone(), Some(u)).args(),
            vec![
                OsString::from("--workspace"),
                ws.clone().into_os_string(),
                OsString::from(&s)
            ]
        );
        assert_eq!(
            SftpOpen::Workspace(ws.clone(), None).args(),
            vec![OsString::from("--workspace"), ws.into_os_string()]
        );
    }
}

//! 接続先での検索（WinSCP の「ファイルの検索」）: フォルダを辿り、ファイルマスク（名前・パス・大きさ・
//! 更新日時）に合うものを集める。
//!
//! 辿るのは [`RemoteFs`] の一覧なので、SFTP・SCP（シェル）・エージェントのどれでも使える。
//! フォルダへのシンボリックリンクはたどらない（循環しないように）。除くフォルダのマスク（`.git/`）に
//! 合うフォルダの中は辿らない。読めないフォルダは飛ばして [`FindResult::skipped`] に残す。

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::RemoteFs;
use crate::filemask::{Candidate, FileMask};

/// 見つかったもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// フルパス
    pub path: Vec<u8>,
    pub is_dir: bool,
    pub size: u64,
    /// 更新日時（UNIX 時刻・秒）
    pub mtime: i64,
}

/// 検索の結果。
#[derive(Debug, Default)]
pub struct FindResult {
    pub found: Vec<Found>,
    /// 読めなかったフォルダと理由
    pub skipped: Vec<(Vec<u8>, String)>,
    /// 件数の上限で打ち切った
    pub truncated: bool,
    /// 中止した
    pub cancelled: bool,
}

/// `root` の下で `mask` に合うものを探す（`limit` 件まで）。`progress` には辿っているフォルダを渡す。
///
/// フォルダは、名前がマスクに（ファイルとして）合えば見つかったものに入れる（`*log*` で `logs/` も）。
pub fn find(
    fs: &dyn RemoteFs,
    root: &[u8],
    mask: &FileMask,
    limit: usize,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&[u8]),
) -> io::Result<FindResult> {
    let root_s = String::from_utf8_lossy(root).into_owned();
    let mut out = FindResult::default();
    let mut stack = vec![root.to_vec()];
    let mut first = true;
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            out.cancelled = true;
            break;
        }
        progress(&dir);
        let mut entries = match fs.read_dir(&dir) {
            Ok(e) => e,
            Err(e) if first => return Err(e),
            Err(e) => {
                out.skipped.push((dir, e.to_string()));
                continue;
            }
        };
        first = false;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let dir_s = String::from_utf8_lossy(&dir).into_owned();
        let mut subdirs = Vec::new();
        for e in entries {
            let name = String::from_utf8_lossy(&e.name).into_owned();
            let path = crate::join_remote(&dir, &e.name);
            let Some(info) = e.info else { continue };
            let is_dir = info.is_dir();
            let mtime = info.id.mtime_ns.div_euclid(1_000_000_000);
            let c = Candidate {
                name: &name,
                dir: &dir_s,
                is_dir: false,
                size: (!is_dir).then_some(info.len()),
                mtime: Some(mtime),
                local: false,
            };
            let hit = if is_dir {
                !mask.is_empty() && mask.matches_path(&c, &root_s)
            } else {
                mask.matches_path(&c, &root_s)
            };
            if hit {
                if out.found.len() >= limit {
                    out.truncated = true;
                    return Ok(out);
                }
                out.found.push(Found {
                    path: path.clone(),
                    is_dir,
                    size: if is_dir { 0 } else { info.len() },
                    mtime,
                });
            }
            if is_dir && !info.link {
                let d = Candidate {
                    is_dir: true,
                    size: None,
                    ..c
                };
                if !mask.excludes_dir(&d) {
                    subdirs.push(path);
                }
            }
        }
        // 名前の順に辿る（スタックなので逆に積む）
        stack.extend(subdirs.into_iter().rev());
    }
    Ok(out)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::local::{LocalTransport, sftp_server};
    use crate::shellfs::ShellFs;
    use crate::{SftpFs, Transport};
    use std::sync::Arc;

    #[test]
    fn finds_by_mask_over_sftp_and_shell() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (p, body) in [
            ("a.log", "1"),
            ("b.txt", "22"),
            ("logs/c.log", "333"),
            ("logs/deep/d.log", "4444"),
            (".git/e.log", "5"),
            ("big.log", &"x".repeat(3000)),
        ] {
            let f = root.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, body).unwrap();
        }
        std::os::unix::fs::symlink(root.join("logs"), root.join("loop")).unwrap();
        let t: Arc<dyn Transport> = Arc::new(LocalTransport::new());
        let mut backends: Vec<Arc<dyn RemoteFs>> =
            vec![Arc::new(ShellFs::connect(t.clone()).unwrap())];
        if sftp_server().is_some() {
            backends.push(Arc::new(SftpFs::connect(t.as_ref()).unwrap()));
        }
        let r = root.display().to_string();
        let rel = |f: &FindResult| -> Vec<String> {
            f.found
                .iter()
                .map(|x| {
                    String::from_utf8_lossy(&x.path)
                        .strip_prefix(&r)
                        .unwrap()
                        .to_owned()
                })
                .collect()
        };
        let cancel = AtomicBool::new(false);
        for fs in backends {
            let mask = FileMask::parse("*.log|.git/").unwrap();
            let f = find(fs.as_ref(), r.as_bytes(), &mask, 100, &cancel, &mut |_| {}).unwrap();
            assert_eq!(
                rel(&f),
                ["/a.log", "/big.log", "/logs/c.log", "/logs/deep/d.log"]
            );
            assert_eq!(f.found[1].size, 3000);
            let mask = FileMask::parse("*log*>1K").unwrap();
            let f = find(fs.as_ref(), r.as_bytes(), &mask, 100, &cancel, &mut |_| {}).unwrap();
            assert_eq!(rel(&f), ["/big.log"]);
            let mask = FileMask::parse("*log*").unwrap();
            let f = find(fs.as_ref(), r.as_bytes(), &mask, 100, &cancel, &mut |_| {}).unwrap();
            assert!(rel(&f).contains(&"/logs".to_owned()), "{:?}", rel(&f));
            let f = find(fs.as_ref(), r.as_bytes(), &mask, 2, &cancel, &mut |_| {}).unwrap();
            assert!(f.truncated && f.found.len() == 2);
            assert!(
                find(
                    fs.as_ref(),
                    b"/nonexistent-yy",
                    &mask,
                    2,
                    &cancel,
                    &mut |_| {}
                )
                .is_err()
            );
        }
    }
}

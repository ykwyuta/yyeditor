//! 「最新に保つ」（WinSCP の keepuptodate）: 手元のフォルダの様子（相対パス・大きさ・更新日時）を
//! 取っておき、前と比べて、接続先に送るもの（新しいフォルダ・増えた・変わったファイル）と、
//! 手元から消えたものを求める。
//!
//! 監視は様子の取り直し（ポーリング）で行う。ネットワークドライブ・WSL のフォルダでも変更の通知に
//! 頼らずに動く。ファイルマスク（[`FileMask`]）に合わないものと、除くフォルダの中は見ない。

use std::collections::BTreeMap;
use std::path::Path;

use crate::filemask::{Candidate, FileMask};

/// 1 つのファイル・フォルダの様子。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub is_dir: bool,
    pub size: u64,
    /// 更新日時（ナノ秒。書きかけでも変わったことが分かるように細かく）
    pub mtime_ns: i128,
}

/// フォルダの様子（`/` 区切りの相対パス → 様子）。
pub type Snapshot = BTreeMap<String, Stamp>;

/// 前と比べた違い。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// 増えたフォルダ（親が先）
    pub dirs: Vec<String>,
    /// 増えた・変わったファイル
    pub files: Vec<String>,
    /// 消えたもの（フォルダの中身は親より先）
    pub removed: Vec<(String, bool)>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.dirs.is_empty() && self.files.is_empty() && self.removed.is_empty()
    }
}

const MAX_DEPTH: usize = 64;

/// `root` の様子を取る（読めないフォルダは飛ばす。フォルダへのリンクはたどらない）。
pub fn snapshot(root: &Path, mask: &FileMask) -> Snapshot {
    let mut out = Snapshot::new();
    let base = slashed(root);
    walk(root, "", 0, mask, &base, &mut out);
    out
}

fn slashed(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn walk(dir: &Path, rel: &str, depth: usize, mask: &FileMask, base: &str, out: &mut Snapshot) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let here = slashed(dir);
    for e in rd.flatten() {
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        let Ok(ft) = e.file_type() else { continue };
        // リンクはリンク先の種類で（フォルダへのリンクはたどらない）
        let Ok(m) = std::fs::metadata(e.path()) else {
            continue;
        };
        let child = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        let mtime_ns = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as i128);
        let c = Candidate {
            name: &name,
            dir: &here,
            is_dir: m.is_dir(),
            size: (!m.is_dir()).then_some(m.len()),
            mtime: Some((mtime_ns / 1_000_000_000) as i64),
            local: true,
        };
        if m.is_dir() {
            if ft.is_symlink() || mask.excludes_dir(&c) {
                continue;
            }
            out.insert(
                child.clone(),
                Stamp {
                    is_dir: true,
                    size: 0,
                    mtime_ns: 0,
                },
            );
            walk(&e.path(), &child, depth + 1, mask, base, out);
        } else if m.is_file() && mask.matches_path(&c, base) {
            out.insert(
                child,
                Stamp {
                    is_dir: false,
                    size: m.len(),
                    mtime_ns,
                },
            );
        }
    }
}

/// 前（`old`）と今（`new`）の違い。
pub fn diff(old: &Snapshot, new: &Snapshot) -> Changes {
    let mut c = Changes::default();
    for (rel, s) in new {
        match old.get(rel) {
            Some(o) if o.is_dir == s.is_dir && (s.is_dir || o == s) => {}
            _ if s.is_dir => c.dirs.push(rel.clone()),
            _ => c.files.push(rel.clone()),
        }
    }
    for (rel, o) in old.iter().rev() {
        match new.get(rel) {
            Some(s) if s.is_dir == o.is_dir => {}
            _ => c.removed.push((rel.clone(), o.is_dir)),
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_changed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/deep")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("src/a.rs"), "a").unwrap();
        std::fs::write(root.join("src/deep/b.rs"), "b").unwrap();
        std::fs::write(root.join("note.bak"), "x").unwrap();
        std::fs::write(root.join(".git/HEAD"), "x").unwrap();
        let mask = FileMask::parse("*|*.bak;.git/").unwrap();
        let first = snapshot(root, &mask);
        let keys: Vec<&str> = first.keys().map(String::as_str).collect();
        assert_eq!(keys, ["src", "src/a.rs", "src/deep", "src/deep/b.rs"]);
        assert!(diff(&first, &snapshot(root, &mask)).is_empty());

        // 変更・追加・削除
        std::fs::write(root.join("src/a.rs"), "changed").unwrap();
        std::fs::create_dir_all(root.join("new/inner")).unwrap();
        std::fs::write(root.join("new/inner/c.rs"), "c").unwrap();
        std::fs::remove_dir_all(root.join("src/deep")).unwrap();
        std::fs::write(root.join("ignored.bak"), "x").unwrap();
        let second = snapshot(root, &mask);
        let c = diff(&first, &second);
        assert_eq!(c.dirs, ["new", "new/inner"]);
        assert_eq!(c.files, ["new/inner/c.rs", "src/a.rs"]);
        assert_eq!(
            c.removed,
            [
                ("src/deep/b.rs".to_owned(), false),
                ("src/deep".to_owned(), true)
            ]
        );
    }
}

//! 同期（WinSCP の「同期」）: 手元のフォルダと接続先のフォルダを比べ、送る・受け取る・消すものを決める。
//!
//! - 向き: 手元 → 接続先（[`Direction::Remote`]）、接続先 → 手元（[`Direction::Local`]）、両方（[`Direction::Both`]）。
//! - 比べ方: 既定は「送る側が新しい」ものを送る。[`SyncOptions::mirror`] なら日時が違えばどちらが新しくても
//!   送る（送る側に合わせる）。[`SyncOptions::by_size`] なら大きさが違うものも送る。日時は秒で比べ、
//!   [`SyncOptions::tolerance`] 秒までの差は同じとみなす（FAT の 2 秒など）。
//! - 消す: [`SyncOptions::delete`] なら、片方の向きで、送る側にないものを受ける側から消す（両方の向きでは消さない）。
//! - マスク: [`FileMask`] に合うものだけを比べる。除いたものは消さない。
//! - 片側にしかないフォルダは、中身をたどってフォルダの作成と 1 つずつの転送にする（マスクを中身にも当てる）。
//! - 接続先のシンボリックリンクは、ファイルを指すものは中身を比べ、フォルダを指すものはたどらない。
//!   手元はリンク先を見る。名前に UTF-8 でないバイト列を含む接続先の項目は比べない（[`Plan::skipped`]）。
//!
//! 決めた結果（[`Plan`]）を転送の一覧と削除で行うのは呼ぶ側（yysftp・スクリプト）。

use std::io;
use std::path::Path;

use crate::RemoteFs;
use crate::filemask::{Candidate, FileMask};

/// 同期の向き。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// 手元 → 接続先
    Remote,
    /// 接続先 → 手元
    Local,
    /// 両方（新しい方に合わせる）
    Both,
}

/// 同期の指定。
#[derive(Clone, Debug)]
pub struct SyncOptions {
    pub direction: Direction,
    /// 受ける側にしかないものを消す（`Both` では使わない）
    pub delete: bool,
    /// 日時が違えば、送る側が古くても送る
    pub mirror: bool,
    /// 大きさが違うものも送る
    pub by_size: bool,
    /// 同じとみなす日時の差（秒）
    pub tolerance: i64,
    pub mask: FileMask,
}

impl Default for SyncOptions {
    fn default() -> Self {
        SyncOptions {
            direction: Direction::Remote,
            delete: false,
            mirror: false,
            by_size: false,
            tolerance: 1,
            mask: FileMask::all(),
        }
    }
}

/// 行うこと。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// 接続先にフォルダを作る
    MakeRemoteDir,
    /// 手元にフォルダを作る
    MakeLocalDir,
    Upload,
    Download,
    /// 接続先から消す（フォルダは中身ごと）
    DeleteRemote,
    /// 手元から消す（フォルダは中身ごと）
    DeleteLocal,
}

/// 送る・消す理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// 受ける側にない
    Missing,
    /// 送る側が新しい
    Newer,
    /// 送る側が古い（ミラー）
    Older,
    /// 大きさが違う
    SizeDiffers,
    /// 送る側にない
    Orphan,
}

/// 1 つの項目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub action: Action,
    pub reason: Reason,
    /// 基準のフォルダからの相対パス（`/` 区切り）
    pub rel: String,
    pub is_dir: bool,
    /// 送る側の大きさと更新日時（UNIX 時刻・秒）
    pub size: u64,
    pub mtime: i64,
}

/// 比べた結果（行う順: フォルダの作成 → 転送 → 削除）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub items: Vec<Item>,
    /// 比べられなかったもの（相対パスと理由）
    pub skipped: Vec<(String, String)>,
}

impl Plan {
    /// 転送する大きさの合計。
    pub fn transfer_bytes(&self) -> u64 {
        self.items
            .iter()
            .filter(|i| matches!(i.action, Action::Upload | Action::Download))
            .map(|i| i.size)
            .sum()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// たどる深さの上限（リンクの輪などに備える）。
const MAX_DEPTH: usize = 64;

/// 片側の項目。
#[derive(Clone, Debug)]
struct Side {
    name: String,
    is_dir: bool,
    size: u64,
    mtime: i64,
}

fn local_list(dir: &Path, skipped: &mut Vec<(String, String)>, rel: &str) -> io::Result<Vec<Side>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let Some(name) = e.file_name().to_str().map(str::to_owned) else {
            skipped.push((
                join(rel, &e.file_name().to_string_lossy()),
                "名前を読めません".into(),
            ));
            continue;
        };
        // リンク先を見る（読めないリンクは飛ばす）
        let m = match std::fs::metadata(e.path()) {
            Ok(m) => m,
            Err(err) => {
                skipped.push((join(rel, &name), err.to_string()));
                continue;
            }
        };
        if !m.is_dir() && !m.is_file() {
            continue;
        }
        out.push(Side {
            name,
            is_dir: m.is_dir(),
            size: if m.is_dir() { 0 } else { m.len() },
            mtime: crate::xfer::mtime_of(&m) as i64,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn remote_list(
    fs: &dyn RemoteFs,
    dir: &[u8],
    skipped: &mut Vec<(String, String)>,
    rel: &str,
) -> io::Result<Vec<Side>> {
    let mut out = Vec::new();
    for e in fs.read_dir(dir)? {
        let Ok(name) = String::from_utf8(e.name.clone()) else {
            skipped.push((
                join(rel, &String::from_utf8_lossy(&e.name)),
                "名前が UTF-8 ではありません".into(),
            ));
            continue;
        };
        let Some(info) = e.info else {
            skipped.push((join(rel, &name), "リンク先がありません".into()));
            continue;
        };
        if info.link && info.kind == yy_proto::FileKind::Dir {
            skipped.push((
                join(rel, &name),
                "フォルダへのシンボリックリンクはたどりません".into(),
            ));
            continue;
        }
        let is_dir = info.kind == yy_proto::FileKind::Dir;
        if !is_dir && info.kind != yy_proto::FileKind::File {
            continue;
        }
        out.push(Side {
            name,
            is_dir,
            size: if is_dir { 0 } else { info.len() },
            mtime: info.id.mtime_ns.div_euclid(1_000_000_000),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn join(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_owned()
    } else {
        format!("{rel}/{name}")
    }
}

struct Ctx<'a> {
    fs: &'a dyn RemoteFs,
    opts: &'a SyncOptions,
    local_root: String,
    remote_root: String,
    plan: Plan,
    deletes: Vec<Item>,
}

impl Ctx<'_> {
    /// マスクに合うか（`local` はどちら側の基準で `./` を読むか）。
    fn wanted(&self, rel: &str, s: &Side, local: bool) -> bool {
        let root = if local {
            &self.local_root
        } else {
            &self.remote_root
        };
        let dir_rel = rel.rsplit_once('/').map_or("", |(d, _)| d);
        let dir = if dir_rel.is_empty() {
            root.clone()
        } else {
            format!("{}/{dir_rel}", root.trim_end_matches('/'))
        };
        self.opts.mask.matches_path(
            &Candidate {
                name: &s.name,
                dir: &dir,
                is_dir: s.is_dir,
                size: (!s.is_dir).then_some(s.size),
                mtime: Some(s.mtime),
                local,
            },
            root,
        )
    }

    fn push(&mut self, action: Action, reason: Reason, rel: &str, s: &Side) {
        let item = Item {
            action,
            reason,
            rel: rel.to_owned(),
            is_dir: s.is_dir,
            size: s.size,
            mtime: s.mtime,
        };
        if matches!(action, Action::DeleteLocal | Action::DeleteRemote) {
            self.deletes.push(item);
        } else {
            self.plan.items.push(item);
        }
    }

    /// 片側にしかないフォルダを、フォルダの作成と中身の転送にする。
    fn copy_tree(
        &mut self,
        from_local: bool,
        local: &Path,
        remote: &[u8],
        rel: &str,
        s: &Side,
        depth: usize,
    ) -> io::Result<()> {
        let mk = if from_local {
            Action::MakeRemoteDir
        } else {
            Action::MakeLocalDir
        };
        self.push(mk, Reason::Missing, rel, s);
        if depth > MAX_DEPTH {
            return Ok(());
        }
        let children = if from_local {
            local_list(local, &mut self.plan.skipped, rel)?
        } else {
            remote_list(self.fs, remote, &mut self.plan.skipped, rel)?
        };
        for c in children {
            let crel = join(rel, &c.name);
            if !self.wanted(&crel, &c, from_local) {
                continue;
            }
            if c.is_dir {
                self.copy_tree(
                    from_local,
                    &local.join(&c.name),
                    &crate::join_remote(remote, c.name.as_bytes()),
                    &crel,
                    &c,
                    depth + 1,
                )?;
            } else {
                let act = if from_local {
                    Action::Upload
                } else {
                    Action::Download
                };
                self.push(act, Reason::Missing, &crel, &c);
            }
        }
        Ok(())
    }

    /// `l`（手元）と `r`（接続先）の両方にあるファイルを比べ、送る向きと理由を決める。
    fn decide(&self, l: &Side, r: &Side) -> Option<(Action, Reason)> {
        let o = self.opts;
        let diff = l.mtime - r.mtime;
        let size_differs = o.by_size && l.size != r.size;
        let newer = |d: i64| d > o.tolerance;
        match o.direction {
            Direction::Remote => {
                if newer(diff) {
                    Some((Action::Upload, Reason::Newer))
                } else if o.mirror && newer(-diff) {
                    Some((Action::Upload, Reason::Older))
                } else if size_differs {
                    Some((Action::Upload, Reason::SizeDiffers))
                } else {
                    None
                }
            }
            Direction::Local => {
                if newer(-diff) {
                    Some((Action::Download, Reason::Newer))
                } else if o.mirror && newer(diff) {
                    Some((Action::Download, Reason::Older))
                } else if size_differs {
                    Some((Action::Download, Reason::SizeDiffers))
                } else {
                    None
                }
            }
            Direction::Both => {
                if newer(diff) {
                    Some((Action::Upload, Reason::Newer))
                } else if newer(-diff) {
                    Some((Action::Download, Reason::Newer))
                } else {
                    // 日時が同じで大きさだけ違うものは、どちらが正しいか決められない
                    None
                }
            }
        }
    }

    fn walk(&mut self, local: &Path, remote: &[u8], rel: &str, depth: usize) -> io::Result<()> {
        if depth > MAX_DEPTH {
            self.plan
                .skipped
                .push((rel.to_owned(), "フォルダが深すぎます".into()));
            return Ok(());
        }
        let ls = local_list(local, &mut self.plan.skipped, rel)?;
        let rs = remote_list(self.fs, remote, &mut self.plan.skipped, rel)?;
        let dir = self.opts.direction;
        let (mut i, mut j) = (0, 0);
        while i < ls.len() || j < rs.len() {
            let ord = match (ls.get(i), rs.get(j)) {
                (Some(l), Some(r)) => l.name.cmp(&r.name),
                (Some(_), None) => std::cmp::Ordering::Less,
                _ => std::cmp::Ordering::Greater,
            };
            match ord {
                std::cmp::Ordering::Less => {
                    // 手元にだけある
                    let l = ls[i].clone();
                    i += 1;
                    let crel = join(rel, &l.name);
                    if !self.wanted(&crel, &l, true) {
                        continue;
                    }
                    match dir {
                        Direction::Remote | Direction::Both if l.is_dir => self.copy_tree(
                            true,
                            &local.join(&l.name),
                            &crate::join_remote(remote, l.name.as_bytes()),
                            &crel,
                            &l,
                            depth + 1,
                        )?,
                        Direction::Remote | Direction::Both => {
                            self.push(Action::Upload, Reason::Missing, &crel, &l)
                        }
                        Direction::Local if self.opts.delete => {
                            self.push(Action::DeleteLocal, Reason::Orphan, &crel, &l)
                        }
                        Direction::Local => {}
                    }
                }
                std::cmp::Ordering::Greater => {
                    // 接続先にだけある
                    let r = rs[j].clone();
                    j += 1;
                    let crel = join(rel, &r.name);
                    if !self.wanted(&crel, &r, false) {
                        continue;
                    }
                    match dir {
                        Direction::Local | Direction::Both if r.is_dir => self.copy_tree(
                            false,
                            &local.join(&r.name),
                            &crate::join_remote(remote, r.name.as_bytes()),
                            &crel,
                            &r,
                            depth + 1,
                        )?,
                        Direction::Local | Direction::Both => {
                            self.push(Action::Download, Reason::Missing, &crel, &r)
                        }
                        Direction::Remote if self.opts.delete => {
                            self.push(Action::DeleteRemote, Reason::Orphan, &crel, &r)
                        }
                        Direction::Remote => {}
                    }
                }
                std::cmp::Ordering::Equal => {
                    let (l, r) = (ls[i].clone(), rs[j].clone());
                    i += 1;
                    j += 1;
                    let crel = join(rel, &l.name);
                    // 送る側のマスクで選ぶ（両方なら、どちらかで合えば）
                    let wanted = match dir {
                        Direction::Remote => self.wanted(&crel, &l, true),
                        Direction::Local => self.wanted(&crel, &r, false),
                        Direction::Both => {
                            self.wanted(&crel, &l, true) || self.wanted(&crel, &r, false)
                        }
                    };
                    if !wanted {
                        continue;
                    }
                    match (l.is_dir, r.is_dir) {
                        (true, true) => self.walk(
                            &local.join(&l.name),
                            &crate::join_remote(remote, r.name.as_bytes()),
                            &crel,
                            depth + 1,
                        )?,
                        (false, false) => {
                            if let Some((action, reason)) = self.decide(&l, &r) {
                                let src = if action == Action::Upload { &l } else { &r };
                                self.push(action, reason, &crel, src);
                            }
                        }
                        _ => self
                            .plan
                            .skipped
                            .push((crel, "片方はファイル、もう片方はフォルダです".into())),
                    }
                }
            }
        }
        Ok(())
    }
}

/// 手元の `local` と接続先の `remote` を比べる。
pub fn compare(
    local: &Path,
    fs: &dyn RemoteFs,
    remote: &[u8],
    opts: &SyncOptions,
) -> io::Result<Plan> {
    if !local.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} はフォルダではありません", local.display()),
        ));
    }
    let mut ctx = Ctx {
        fs,
        opts,
        local_root: local.to_string_lossy().replace('\\', "/"),
        remote_root: String::from_utf8_lossy(remote).into_owned(),
        plan: Plan::default(),
        deletes: Vec::new(),
    };
    ctx.walk(local, remote, "", 0)?;
    let mut plan = ctx.plan;
    plan.items.extend(ctx.deletes);
    Ok(plan)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::fs::SftpFs;
    use crate::local::{LocalTransport, sftp_server};
    use crate::shellfs::ShellFs;
    use std::os::unix::ffi::OsStrExt;
    use std::sync::Arc;
    use std::time::{Duration, UNIX_EPOCH};

    fn write(path: &Path, body: &str, mtime: u64) {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(path, body).unwrap();
        let f = std::fs::File::options().write(true).open(path).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(mtime))
            .unwrap();
    }

    fn summary(plan: &Plan) -> Vec<String> {
        plan.items
            .iter()
            .map(|i| format!("{:?} {:?} {}", i.action, i.reason, i.rel))
            .collect()
    }

    fn backends() -> Vec<Box<dyn RemoteFs>> {
        let t: Arc<dyn crate::Transport> = Arc::new(LocalTransport::new());
        let mut v: Vec<Box<dyn RemoteFs>> = vec![Box::new(ShellFs::connect(t.clone()).unwrap())];
        if sftp_server().is_some() {
            v.push(Box::new(SftpFs::connect(t.as_ref()).unwrap()));
        }
        v
    }

    /// 手元（l）と接続先（r）の木を作る。
    fn setup() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let l = dir.path().join("l");
        let r = dir.path().join("r");
        // 同じ
        write(&l.join("same.txt"), "same", 1000);
        write(&r.join("same.txt"), "same", 1000);
        // 手元が新しい
        write(&l.join("new-local.txt"), "new", 3000);
        write(&r.join("new-local.txt"), "old", 1000);
        // 接続先が新しい
        write(&l.join("sub/new-remote.txt"), "old", 1000);
        write(&r.join("sub/new-remote.txt"), "newer", 3000);
        // 日時は同じで大きさが違う
        write(&l.join("size.txt"), "aaaa", 1000);
        write(&r.join("size.txt"), "a", 1000);
        // 1 秒以内の差は同じ
        write(&l.join("close.txt"), "c", 1001);
        write(&r.join("close.txt"), "c", 1000);
        // 片側にだけある（ファイル・フォルダ）
        write(&l.join("only-local/日本語 a.txt"), "x", 1000);
        write(&l.join("only-local/deep/b.log"), "y", 1000);
        write(&r.join("only-remote.txt"), "z", 1000);
        write(&r.join("only-remote-dir/c.txt"), "w", 1000);
        // マスクで除くもの
        write(&l.join(".git/HEAD"), "h", 1000);
        (dir, l, r)
    }

    #[test]
    fn compares_in_each_direction() {
        for fs in backends() {
            let fs = fs.as_ref();
            let (_d, l, r) = setup();
            let rb = r.as_os_str().as_bytes();
            let mask = FileMask::parse("*|.git/").unwrap();
            let up = compare(
                &l,
                fs,
                rb,
                &SyncOptions {
                    direction: Direction::Remote,
                    delete: true,
                    mask: mask.clone(),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                summary(&up),
                [
                    "Upload Newer new-local.txt",
                    "MakeRemoteDir Missing only-local",
                    "MakeRemoteDir Missing only-local/deep",
                    "Upload Missing only-local/deep/b.log",
                    "Upload Missing only-local/日本語 a.txt",
                    "DeleteRemote Orphan only-remote-dir",
                    "DeleteRemote Orphan only-remote.txt",
                ],
                "{}",
                fs.kind()
            );
            assert_eq!(up.transfer_bytes(), 3 + 1 + 1);
            // 大きさも比べる・ミラー
            let mirror = compare(
                &l,
                fs,
                rb,
                &SyncOptions {
                    direction: Direction::Remote,
                    mirror: true,
                    by_size: true,
                    mask: mask.clone(),
                    ..Default::default()
                },
            )
            .unwrap();
            let s = summary(&mirror);
            assert!(
                s.contains(&"Upload SizeDiffers size.txt".to_owned()),
                "{s:?}"
            );
            assert!(
                s.contains(&"Upload Older sub/new-remote.txt".to_owned()),
                "{s:?}"
            );
            assert!(!s.iter().any(|x| x.contains("close.txt")), "{s:?}");
            assert!(!s.iter().any(|x| x.contains("Delete")), "{s:?}");
            // 接続先 → 手元
            let down = compare(
                &l,
                fs,
                rb,
                &SyncOptions {
                    direction: Direction::Local,
                    delete: true,
                    mask: mask.clone(),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                summary(&down),
                [
                    "MakeLocalDir Missing only-remote-dir",
                    "Download Missing only-remote-dir/c.txt",
                    "Download Missing only-remote.txt",
                    "Download Newer sub/new-remote.txt",
                    "DeleteLocal Orphan only-local",
                ],
                "{}",
                fs.kind()
            );
            // 両方
            let both = compare(
                &l,
                fs,
                rb,
                &SyncOptions {
                    direction: Direction::Both,
                    delete: true,
                    mask,
                    ..Default::default()
                },
            )
            .unwrap();
            let s = summary(&both);
            assert!(
                s.contains(&"Upload Newer new-local.txt".to_owned()),
                "{s:?}"
            );
            assert!(
                s.contains(&"Download Newer sub/new-remote.txt".to_owned()),
                "{s:?}"
            );
            assert!(
                s.contains(&"Download Missing only-remote.txt".to_owned()),
                "{s:?}"
            );
            assert!(
                s.contains(&"Upload Missing only-local/deep/b.log".to_owned()),
                "{s:?}"
            );
            assert!(!s.iter().any(|x| x.contains("Delete")), "{s:?}");
            assert!(!s.iter().any(|x| x.contains("size.txt")), "{s:?}");
        }
    }

    #[test]
    fn masks_limit_what_is_compared_and_deleted() {
        for fs in backends() {
            let fs = fs.as_ref();
            let (_d, l, r) = setup();
            let rb = r.as_os_str().as_bytes();
            // *.txt だけ送り、only-remote.txt と .git は除く（除いたものは消さない）
            let plan = compare(
                &l,
                fs,
                rb,
                &SyncOptions {
                    direction: Direction::Remote,
                    delete: true,
                    mask: FileMask::parse("*.txt|only-remote.txt;.git/").unwrap(),
                    ..Default::default()
                },
            )
            .unwrap();
            let s = summary(&plan);
            // b.log は送らない、only-remote.txt は除いたので消さない
            assert!(!s.iter().any(|x| x.contains("b.log")), "{s:?}");
            assert!(!s.iter().any(|x| x.ends_with(" only-remote.txt")), "{s:?}");
            assert!(
                s.contains(&"Upload Newer new-local.txt".to_owned()),
                "{s:?}"
            );
            assert!(!s.iter().any(|x| x.contains(".git")), "{s:?}");
        }
    }

    #[test]
    fn conflicts_and_names_are_reported() {
        let fs = &backends()[0];
        let (_d, l, r) = setup();
        write(&l.join("kind"), "file", 1000);
        std::fs::create_dir_all(r.join("kind")).unwrap();
        std::os::unix::fs::symlink(&r, r.join("loop")).unwrap();
        let plan = compare(
            &l,
            fs.as_ref(),
            r.as_os_str().as_bytes(),
            &SyncOptions::default(),
        )
        .unwrap();
        let skipped: Vec<&str> = plan.skipped.iter().map(|(p, _)| p.as_str()).collect();
        assert!(skipped.contains(&"kind"), "{skipped:?}");
        assert!(skipped.contains(&"loop"), "{skipped:?}");
        assert!(compare(&l.join("none"), fs.as_ref(), b"/", &SyncOptions::default()).is_err());
    }
}

//! 接続先のファイル操作の共通の口（一覧・情報・フォルダの作成・名前の変更・削除・照合）。
//!
//! エージェント（[`Session`]）、SFTP（[`SftpFs`]）、SCP用シェルで同じように使える。
//! ホスト別のSFTP/SCP指定がある場合は、エディタを含めエージェントを配置しない。

use std::io;

use crate::Session;
use crate::ops::{Details, HashAlg, Owner, Space, hex, unsupported};
use crate::sftp::{Attrs, Entry, Sftp, open};
use yy_proto::{DirEntry, FileId, FileInfo, FileKind};

/// 接続先のファイル操作。パスは接続先のバイト列のまま。
pub trait RemoteFs: Send + Sync {
    /// 何で操作しているか（記録・表示用。「エージェント」「SFTP」）
    fn kind(&self) -> &'static str;
    /// ホームフォルダ
    fn home(&self) -> &[u8];
    /// 絶対パスに直す（`~` と `~/`・相対パスはホームから）
    fn real_path(&self, path: &[u8]) -> io::Result<Vec<u8>>;
    /// 情報（シンボリックリンクはリンク先）
    fn stat(&self, path: &[u8]) -> io::Result<FileInfo>;
    /// フォルダの項目（`.`・`..` を除く。項目の情報はリンク先、リンクは `link`）
    fn read_dir(&self, path: &[u8]) -> io::Result<Vec<DirEntry>>;
    /// フォルダを作る（親のフォルダは既にあること）
    fn make_dir(&self, path: &[u8]) -> io::Result<()>;
    /// 絶対パスに直して一覧も読む（フォルダを開くとき。往復を減らせる方式ではまとめて行う）
    fn open_dir(&self, path: &[u8]) -> io::Result<(Vec<u8>, Vec<DirEntry>)> {
        let real = self.real_path(path)?;
        let entries = self.read_dir(&real)?;
        Ok((real, entries))
    }
    /// 複数の項目の情報（`paths` と同じ並び。ないもの・リンク先がないものは `None`）
    fn stat_many(&self, paths: &[Vec<u8>]) -> io::Result<Vec<Option<FileInfo>>> {
        paths
            .iter()
            .map(|p| match self.stat(p) {
                Ok(i) => Ok(Some(i)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            })
            .collect()
    }
    /// 複数のフォルダを順に作る（親を先に並べること）
    fn make_dirs(&self, paths: &[Vec<u8>]) -> io::Result<()> {
        paths.iter().try_for_each(|p| self.make_dir(p))
    }
    /// 名前を変える（`to` が既にあればエラー）
    fn rename(&self, from: &[u8], to: &[u8]) -> io::Result<()>;
    /// 消す（フォルダは `recursive` なら中身ごと）
    fn remove(&self, path: &[u8], recursive: bool) -> io::Result<()>;
    /// 先頭から `len` バイトの SHA-256（接続先で計算できなければ `None`）
    fn hash(&self, _path: &[u8], _len: u64) -> io::Result<Option<Vec<u8>>> {
        Ok(None)
    }
    fn is_closed(&self) -> bool;

    /// プロパティの情報（シンボリックリンクはリンクそのもの）
    fn details(&self, _path: &[u8]) -> io::Result<Details> {
        Err(unsupported("プロパティの表示", self.kind()))
    }
    /// 権限を変える（`0o7777` の範囲）
    fn set_mode(&self, _path: &[u8], _mode: u32) -> io::Result<()> {
        Err(unsupported("権限の変更", self.kind()))
    }
    /// 更新日時を変える（UNIX 時刻の秒。アクセス日時は変えない）
    fn set_mtime(&self, _path: &[u8], _mtime: i64) -> io::Result<()> {
        Err(unsupported("更新日時の変更", self.kind()))
    }
    /// 所有者・グループを変える
    fn set_owner(&self, _path: &[u8], _owner: &Owner) -> io::Result<()> {
        Err(unsupported("所有者の変更", self.kind()))
    }
    /// シンボリックリンク `link` を作り、`target` を指させる（`link` が既にあればエラー）
    fn symlink(&self, _target: &[u8], _link: &[u8]) -> io::Result<()> {
        Err(unsupported("シンボリックリンクの作成", self.kind()))
    }
    /// シンボリックリンクの指す先
    fn read_link(&self, _path: &[u8]) -> io::Result<Vec<u8>> {
        Err(unsupported("リンク先の読み出し", self.kind()))
    }
    /// 接続先の中で複製する（フォルダは中身ごと。リンクはリンクとして。`to` が既にあればエラー）
    fn copy(&self, _from: &[u8], _to: &[u8]) -> io::Result<()> {
        Err(unsupported("接続先の中での複製", self.kind()))
    }
    /// ファイルのハッシュ（16 進の小文字）
    fn checksum(&self, _path: &[u8], _alg: HashAlg) -> io::Result<String> {
        Err(unsupported("ハッシュの計算", self.kind()))
    }
    /// `path` のあるファイルシステムの容量
    fn space(&self, _path: &[u8]) -> io::Result<Space> {
        Err(unsupported("容量の表示", self.kind()))
    }

    /// `~` で始まるパス・相対パスをホームからのパスにする。
    fn expand_home(&self, path: &[u8]) -> Vec<u8> {
        if path == b"~" || path.is_empty() {
            self.home().to_vec()
        } else if let Some(rest) = path.strip_prefix(b"~/") {
            yy_proto::join_path(self.home(), rest)
        } else {
            yy_proto::join_path(self.home(), path)
        }
    }
}

impl dyn RemoteFs + '_ {
    /// 情報（なければ `None`）。
    pub fn try_stat(&self, path: &[u8]) -> io::Result<Option<FileInfo>> {
        match self.stat(path) {
            Ok(i) => Ok(Some(i)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// 情報を SFTP の形で（なければ `None`）。
    pub fn try_attrs(&self, path: &[u8]) -> io::Result<Option<Attrs>> {
        Ok(self.try_stat(path)?.map(|i| attrs_of(Some(&i))))
    }

    /// 情報を SFTP の形で。
    pub fn attrs(&self, path: &[u8]) -> io::Result<Attrs> {
        Ok(attrs_of(Some(&self.stat(path)?)))
    }

    /// フォルダの項目を SFTP の形で（シンボリックリンクはリンクとして）。
    pub fn entries(&self, path: &[u8]) -> io::Result<Vec<Entry>> {
        Ok(self.read_dir(path)?.into_iter().map(entry_of).collect())
    }

    /// 絶対パスと、その項目を SFTP の形で（[`RemoteFs::open_dir`]）。
    pub fn open_entries(&self, path: &[u8]) -> io::Result<(Vec<u8>, Vec<Entry>)> {
        let (real, entries) = self.open_dir(path)?;
        Ok((real, entries.into_iter().map(entry_of).collect()))
    }

    /// `dirs`（親を先に並べる）のうち、ないものを作る。フォルダでないものがあればエラー。
    pub fn ensure_dirs(&self, dirs: &[Vec<u8>]) -> io::Result<()> {
        if dirs.is_empty() {
            return Ok(());
        }
        let mut missing = Vec::new();
        for (d, info) in dirs.iter().zip(self.stat_many(dirs)?) {
            match info {
                Some(i) if i.is_dir() => {}
                Some(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("{} はフォルダではありません", crate::display(d)),
                    ));
                }
                None => missing.push(d.clone()),
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        self.make_dirs(&missing)
    }
}

fn entry_of(e: DirEntry) -> Entry {
    Entry {
        attrs: if e.info.as_ref().is_none_or(|i| i.link) {
            link_attrs(e.info.as_ref())
        } else {
            attrs_of(e.info.as_ref())
        },
        name: e.name,
        longname: Vec::new(),
    }
}

const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;
const S_IFLNK: u32 = 0o120000;

/// エージェントの情報を SFTP の形にする（`None` は読めないリンク）。
pub fn attrs_of(info: Option<&FileInfo>) -> Attrs {
    let Some(i) = info else {
        return link_attrs(None);
    };
    let kind = match i.kind {
        FileKind::Dir => S_IFDIR,
        FileKind::File => S_IFREG,
        FileKind::Other => 0,
    };
    Attrs {
        size: Some(i.len()),
        permissions: Some(kind | (i.mode & 0o7777)),
        mtime: Some(u32::try_from(i.id.mtime_ns.max(0) / 1_000_000_000).unwrap_or(u32::MAX)),
        ..Attrs::default()
    }
}

/// シンボリックリンクの項目（リンク先の大きさ・日時は見せる）。
fn link_attrs(target: Option<&FileInfo>) -> Attrs {
    let mut a = target.map_or_else(Attrs::default, |i| attrs_of(Some(i)));
    a.permissions = Some(S_IFLNK | 0o777);
    a
}

/// SFTP の情報をエージェントの形にする。
fn info_of(a: &Attrs, link: bool) -> FileInfo {
    let p = a.permissions.unwrap_or(0);
    FileInfo {
        kind: match p & 0o170000 {
            S_IFDIR => FileKind::Dir,
            S_IFREG => FileKind::File,
            _ => FileKind::Other,
        },
        link,
        mode: p & 0o7777,
        nlink: 1,
        id: FileId {
            dev: 0,
            ino: 0,
            len: a.size.unwrap_or(0),
            mtime_ns: i64::from(a.mtime.unwrap_or(0)) * 1_000_000_000,
        },
    }
}

impl RemoteFs for Session {
    fn kind(&self) -> &'static str {
        "エージェント"
    }
    fn home(&self) -> &[u8] {
        Session::home(self)
    }
    fn real_path(&self, path: &[u8]) -> io::Result<Vec<u8>> {
        Session::real_path(self, path)
    }
    fn stat(&self, path: &[u8]) -> io::Result<FileInfo> {
        Session::stat(self, path)
    }
    fn read_dir(&self, path: &[u8]) -> io::Result<Vec<DirEntry>> {
        Session::read_dir(self, path)
    }
    fn make_dir(&self, path: &[u8]) -> io::Result<()> {
        Session::make_dir(self, path)
    }
    fn rename(&self, from: &[u8], to: &[u8]) -> io::Result<()> {
        Session::rename(self, from, to)
    }
    fn remove(&self, path: &[u8], recursive: bool) -> io::Result<()> {
        Session::remove(self, path, recursive)
    }
    fn hash(&self, path: &[u8], len: u64) -> io::Result<Option<Vec<u8>>> {
        Session::hash(self, path, len).map(Some)
    }
    fn is_closed(&self) -> bool {
        Session::is_closed(self)
    }
}

/// SFTP でのファイル操作（接続先に何も置かない）。
pub struct SftpFs {
    sftp: Sftp,
    home: Vec<u8>,
}

impl SftpFs {
    /// SFTP を始めてホームを調べる。
    pub fn connect(t: &dyn crate::Transport) -> io::Result<SftpFs> {
        let sftp = Sftp::connect(t)?;
        let home = sftp.realpath(b".")?;
        Ok(SftpFs { sftp, home })
    }

    pub fn sftp(&self) -> &Sftp {
        &self.sftp
    }
}

impl RemoteFs for SftpFs {
    fn kind(&self) -> &'static str {
        "SFTP"
    }
    fn home(&self) -> &[u8] {
        &self.home
    }
    fn real_path(&self, path: &[u8]) -> io::Result<Vec<u8>> {
        self.sftp.realpath(&self.expand_home(path))
    }
    fn stat(&self, path: &[u8]) -> io::Result<FileInfo> {
        let a = self.sftp.stat(path)?;
        let link = self.sftp.lstat(path).is_ok_and(|l| l.is_symlink());
        Ok(info_of(&a, link))
    }
    fn read_dir(&self, path: &[u8]) -> io::Result<Vec<DirEntry>> {
        let mut out = Vec::new();
        for e in self.sftp.read_dir(path)? {
            let info = if e.attrs.is_symlink() {
                // リンク先（読めなければ `None`）
                let full = yy_proto::join_path(path, &e.name);
                match self.sftp.stat(&full) {
                    Ok(a) => Some(info_of(&a, true)),
                    Err(_) => None,
                }
            } else {
                Some(info_of(&e.attrs, false))
            };
            out.push(DirEntry { name: e.name, info });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }
    fn make_dir(&self, path: &[u8]) -> io::Result<()> {
        self.sftp.mkdir(path)
    }
    fn rename(&self, from: &[u8], to: &[u8]) -> io::Result<()> {
        if self.sftp.lstat(to).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} は既にあります", crate::display(to)),
            ));
        }
        self.sftp.rename(from, to, false)
    }
    fn remove(&self, path: &[u8], recursive: bool) -> io::Result<()> {
        if recursive {
            return self.sftp.remove_all(path);
        }
        let a = self.sftp.lstat(path)?;
        if a.is_dir() {
            self.sftp.rmdir(path)
        } else {
            self.sftp.remove(path)
        }
    }
    fn is_closed(&self) -> bool {
        self.sftp.is_closed()
    }
    fn details(&self, path: &[u8]) -> io::Result<Details> {
        let a = self.sftp.lstat(path)?;
        let (mut owner, mut group) = (String::new(), String::new());
        if let (Some(u), Some(g)) = (a.uid, a.gid)
            && self.sftp.has_extension("users-groups-by-id@openssh.com")
            && let Ok((us, gs)) = self.sftp.names_by_id(&[u], &[g])
        {
            owner = us.into_iter().next().unwrap_or_default();
            group = gs.into_iter().next().unwrap_or_default();
        }
        let link_target = if a.is_symlink() {
            self.sftp.readlink(path).ok()
        } else {
            None
        };
        Ok(Details {
            mode: a.permissions.unwrap_or(0),
            uid: a.uid,
            gid: a.gid,
            owner,
            group,
            size: a.size.unwrap_or(0),
            mtime: a.mtime.map(i64::from),
            atime: a.atime.map(i64::from),
            link_target,
        })
    }
    fn set_mode(&self, path: &[u8], mode: u32) -> io::Result<()> {
        self.sftp.setstat(
            path,
            &Attrs {
                permissions: Some(mode & 0o7777),
                ..Attrs::default()
            },
        )
    }
    fn set_mtime(&self, path: &[u8], mtime: i64) -> io::Result<()> {
        // SFTP v3 は 2 つの日時を一緒に送る（アクセス日時は今のまま）
        let a = self.sftp.stat(path)?;
        let mtime = u32::try_from(mtime).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "SFTP で設定できる日時は 1970〜2106 年です",
            )
        })?;
        self.sftp.setstat(
            path,
            &Attrs {
                atime: Some(a.atime.unwrap_or(mtime)),
                mtime: Some(mtime),
                ..Attrs::default()
            },
        )
    }
    fn set_owner(&self, path: &[u8], owner: &Owner) -> io::Result<()> {
        // SFTP v3 は番号で、所有者とグループを一緒に送る
        let number = |v: &Option<String>, what: &str| -> io::Result<Option<u32>> {
            match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => Ok(None),
                Some(s) => s.parse().map(Some).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("SFTP では{what}を番号で指定します（{s}）"),
                    )
                }),
            }
        };
        let (u, g) = (
            number(&owner.owner, "所有者")?,
            number(&owner.group, "グループ")?,
        );
        if u.is_none() && g.is_none() {
            return Ok(());
        }
        let a = self.sftp.lstat(path)?;
        let (Some(uid), Some(gid)) = (u.or(a.uid), g.or(a.gid)) else {
            return Err(io::Error::other("接続先が所有者の番号を返しません"));
        };
        self.sftp.lsetstat(
            path,
            &Attrs {
                uid: Some(uid),
                gid: Some(gid),
                ..Attrs::default()
            },
        )
    }
    fn symlink(&self, target: &[u8], link: &[u8]) -> io::Result<()> {
        self.sftp.symlink(target, link)
    }
    fn read_link(&self, path: &[u8]) -> io::Result<Vec<u8>> {
        self.sftp.readlink(path)
    }
    fn copy(&self, from: &[u8], to: &[u8]) -> io::Result<()> {
        if self.sftp.lstat(to).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} は既にあります", crate::display(to)),
            ));
        }
        if to.starts_with(from) && to.get(from.len()) == Some(&b'/') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "フォルダをその中に複製できません",
            ));
        }
        sftp_copy(&self.sftp, from, to)
    }
    fn checksum(&self, path: &[u8], alg: HashAlg) -> io::Result<String> {
        if self.sftp.has_extension("check-file-name") {
            let (got, hash) = self.sftp.check_file(path, alg.sftp_name())?;
            if got.eq_ignore_ascii_case(alg.sftp_name()) {
                return Ok(hex(&hash));
            }
        }
        // 拡張がなければ読んで手元で計算する
        sftp_digest(&self.sftp, path, alg)
    }
    fn space(&self, path: &[u8]) -> io::Result<Space> {
        let v = self.sftp.statvfs(path)?;
        Ok(Space {
            total: v.total_bytes(),
            available: v.available_bytes(),
        })
    }
}

/// SFTP で接続先の中に複製する（`copy-data` があれば接続先で写す）。
fn sftp_copy(s: &Sftp, from: &[u8], to: &[u8]) -> io::Result<()> {
    let a = s.lstat(from)?;
    if a.is_symlink() {
        return s.symlink(&s.readlink(from)?, to);
    }
    let keep = Attrs {
        permissions: a.permissions.map(|p| p & 0o7777),
        atime: a.atime,
        mtime: a.mtime,
        ..Attrs::default()
    };
    if a.is_dir() {
        s.mkdir(to)?;
        for e in s.read_dir(from)? {
            sftp_copy(
                s,
                &crate::join_remote(from, &e.name),
                &crate::join_remote(to, &e.name),
            )?;
        }
        return s.setstat(to, &keep);
    }
    let src = s.open(from, open::READ, &Attrs::default())?;
    let dst = match s.open(
        to,
        open::WRITE | open::CREATE | open::EXCLUSIVE,
        &Attrs::default(),
    ) {
        Ok(h) => h,
        Err(e) => {
            let _ = s.close(&src);
            return Err(e);
        }
    };
    let r = if s.has_extension("copy-data") {
        s.copy_data(&src, 0, 0, &dst, 0)
    } else {
        stream_copy(s, &src, &dst)
    };
    let _ = s.close(&src);
    let closed = s.close(&dst);
    r?;
    closed?;
    s.setstat(to, &keep)
}

/// 読んで書く（応答を待たずに並べる）。
fn stream_copy(s: &Sftp, src: &crate::sftp::Handle, dst: &crate::sftp::Handle) -> io::Result<()> {
    let mut offset = 0u64;
    loop {
        let data = s.send_read(src, offset, crate::sftp::CHUNK)?.wait()?;
        if data.is_empty() {
            return Ok(());
        }
        s.send_write(dst, offset, &data)?.wait()?;
        offset += data.len() as u64;
    }
}

/// SFTP で読んでハッシュを計算する（MD5 は対応しない）。
fn sftp_digest(s: &Sftp, path: &[u8], alg: HashAlg) -> io::Result<String> {
    use sha2::Digest;
    enum H {
        Sha256(sha2::Sha256),
        Sha1(sha1::Sha1),
    }
    let mut h = match alg {
        HashAlg::Sha256 => H::Sha256(sha2::Sha256::new()),
        HashAlg::Sha1 => H::Sha1(sha1::Sha1::new()),
        HashAlg::Md5 => return Err(unsupported("MD5 の計算", "SFTP（check-file 拡張なし）")),
    };
    let f = s.open(path, open::READ, &Attrs::default())?;
    let mut offset = 0u64;
    let r = (|| loop {
        // 先に WINDOW 個の読み出しを並べる
        let pending: Vec<_> = (0..crate::sftp::WINDOW as u64)
            .map(|i| {
                s.send_read(
                    &f,
                    offset + i * u64::from(crate::sftp::CHUNK),
                    crate::sftp::CHUNK,
                )
            })
            .collect::<io::Result<_>>()?;
        // 短い応答のあとは位置がずれるので、残りは捨ててその位置から並べ直す（空の応答が終わり）
        let (mut stop, mut eof) = (false, false);
        for p in pending {
            let data = p.wait()?;
            if stop {
                continue;
            }
            if data.is_empty() {
                (stop, eof) = (true, true);
                continue;
            }
            match &mut h {
                H::Sha256(x) => x.update(&data),
                H::Sha1(x) => x.update(&data),
            }
            offset += data.len() as u64;
            stop = (data.len() as u32) < crate::sftp::CHUNK;
        }
        if eof {
            return Ok::<(), io::Error>(());
        }
    })();
    let _ = s.close(&f);
    r?;
    Ok(match h {
        H::Sha256(x) => hex(&x.finalize()),
        H::Sha1(x) => hex(&x.finalize()),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::local::{LocalTransport, sftp_server};
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn sftp_fs_works_like_the_agent() {
        if sftp_server().is_none() {
            eprintln!("sftp-server がないため飛ばします");
            return;
        }
        let t = LocalTransport::new();
        let fs: Box<dyn RemoteFs> = Box::new(SftpFs::connect(&t).unwrap());
        let fs: &dyn RemoteFs = fs.as_ref();
        assert_eq!(fs.kind(), "SFTP");
        assert!(!fs.home().is_empty());
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().as_os_str().as_bytes();
        let sub = yy_proto::join_path(d, b"sub");
        fs.make_dir(&sub).unwrap();
        std::fs::write(dir.path().join("b.txt"), b"12345").unwrap();
        std::os::unix::fs::symlink(dir.path().join("sub"), dir.path().join("link")).unwrap();
        std::os::unix::fs::symlink("/nonexistent/x", dir.path().join("broken")).unwrap();
        let entries = fs.read_dir(d).unwrap();
        let names: Vec<_> = entries.iter().map(|e| e.name.as_slice()).collect();
        assert_eq!(names, [&b"b.txt"[..], b"broken", b"link", b"sub"]);
        assert_eq!(entries[0].info.as_ref().unwrap().len(), 5);
        assert!(entries[1].info.is_none());
        let link = entries[2].info.as_ref().unwrap();
        assert!(link.is_dir() && link.link);
        assert!(entries[3].info.as_ref().unwrap().is_dir());
        // SFTP の形にしたときはリンクはリンク
        let e = fs.entries(d).unwrap();
        assert!(e[2].attrs.is_symlink() && e[3].attrs.is_dir());
        assert_eq!(e[0].attrs.size, Some(5));
        // 名前の変更は上書きしない
        let b = yy_proto::join_path(d, b"b.txt");
        let c = yy_proto::join_path(d, b"c.txt");
        fs.rename(&b, &c).unwrap();
        std::fs::write(dir.path().join("b.txt"), b"x").unwrap();
        let err = fs.rename(&b, &c).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert!(fs.try_stat(b"/nonexistent/zz").unwrap().is_none());
        assert_eq!(fs.attrs(&c).unwrap().size, Some(5));
        fs.remove(&b, false).unwrap();
        std::fs::write(dir.path().join("sub").join("x"), b"x").unwrap();
        fs.remove(&sub, true).unwrap();
        assert!(!dir.path().join("sub").exists());
        // ~ はホームから
        assert_eq!(fs.real_path(b"~").unwrap(), fs.home());
        assert_eq!(fs.hash(&c, 5).unwrap(), None);
    }
}

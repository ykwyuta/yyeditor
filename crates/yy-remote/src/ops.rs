//! 接続先のファイルの詳しい操作（WinSCP のプロパティ・リンク・複製・ハッシュ・容量に当たるもの）。
//!
//! [`RemoteFs`](crate::RemoteFs) の追加の操作で使う型と、それを組み合わせた処理（中身ごとの権限の変更）。
//! SFTP（[`SftpFs`](crate::fs::SftpFs)）は SFTP v3 と OpenSSH の拡張、SCP用シェル
//! （[`ShellFs`](crate::shellfs::ShellFs)）は GNU coreutils（`stat`・`chmod`・`chown`・`touch`・`ln`・
//! `readlink`・`cp`・`sha256sum`・`df`）で行う。エージェントは対応しない（`Unsupported`）。

use std::io;

use crate::RemoteFs;

/// プロパティの画面に出す情報（リンクはリンクそのもの）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Details {
    /// 種類と権限（`st_mode`。`0o100644` など）
    pub mode: u32,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    /// 所有者・グループの名前（分からなければ空）
    pub owner: String,
    pub group: String,
    pub size: u64,
    /// 更新日時・アクセス日時（UNIX 時刻の秒）
    pub mtime: Option<i64>,
    pub atime: Option<i64>,
    /// シンボリックリンクの指す先
    pub link_target: Option<Vec<u8>>,
}

impl Details {
    pub fn is_dir(&self) -> bool {
        self.mode & 0o170000 == 0o040000
    }
    pub fn is_symlink(&self) -> bool {
        self.mode & 0o170000 == 0o120000
    }
    /// 権限の部分（`0o7777`）。
    pub fn permissions(&self) -> u32 {
        self.mode & 0o7777
    }
}

/// ファイルシステムの容量（バイト）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Space {
    pub total: u64,
    /// 一般の利用者が使える空き
    pub available: u64,
}

/// 所有者・グループの変更（`None` は変えない）。名前か番号。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owner {
    pub owner: Option<String>,
    pub group: Option<String>,
}

/// ハッシュの方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HashAlg {
    Sha256,
    Sha1,
    Md5,
}

impl HashAlg {
    /// SFTP の `check-file` の名前。
    pub fn sftp_name(self) -> &'static str {
        match self {
            HashAlg::Sha256 => "sha256",
            HashAlg::Sha1 => "sha1",
            HashAlg::Md5 => "md5",
        }
    }
    /// 接続先のコマンド。
    pub fn command(self) -> &'static str {
        match self {
            HashAlg::Sha256 => "sha256sum",
            HashAlg::Sha1 => "sha1sum",
            HashAlg::Md5 => "md5sum",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            HashAlg::Sha256 => "SHA-256",
            HashAlg::Sha1 => "SHA-1",
            HashAlg::Md5 => "MD5",
        }
    }
}

/// 権限の変え方（WinSCP のプロパティの「中身にも設定」に当たる）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeChange {
    /// 新しい権限（`0o7777` の範囲）
    pub mode: u32,
    /// フォルダの中身にも設定する
    pub recursive: bool,
    /// 中身のうちファイルに設定するときに、実行の権限（x）を外す。
    /// フォルダには `mode` のまま設定する（WinSCP の「X」〔フォルダだけに x〕と同じ考え方）
    pub files_without_x: bool,
}

/// 対応していない操作のエラー。
pub fn unsupported(what: &str, kind: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("{what}は {kind} の接続では使えません"),
    )
}

/// `bytes` を 16 進の文字列にする。
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl dyn RemoteFs + '_ {
    /// 権限を変える（`recursive` ならフォルダの中身にも。シンボリックリンクはたどらず飛ばす）。
    /// 変えた項目の数を返す。
    pub fn change_mode(&self, path: &[u8], change: ModeChange) -> io::Result<usize> {
        let d = self.details(path)?;
        if d.is_symlink() {
            return Ok(0);
        }
        self.set_mode(path, change.mode & 0o7777)?;
        let mut n = 1;
        if change.recursive && d.is_dir() {
            for e in self.read_dir(path)? {
                let child = crate::join_remote(path, &e.name);
                let Some(info) = e.info else { continue };
                if info.link {
                    continue;
                }
                if info.kind == yy_proto::FileKind::Dir {
                    n += self.change_mode(&child, change)?;
                } else {
                    let mode = if change.files_without_x {
                        change.mode & !0o111
                    } else {
                        change.mode
                    };
                    self.set_mode(&child, mode & 0o7777)?;
                    n += 1;
                }
            }
        }
        Ok(n)
    }
}

/// `stat --printf` の出力（`%f %u %g %U %G %s %Y %X` を NUL 区切り）と、続く `L` + リンク先 を読む。
pub(crate) fn parse_stat_details(out: &[u8]) -> Option<Details> {
    let mut f = out.split(|&b| b == 0);
    let mut next = || f.next().map(|s| String::from_utf8_lossy(s).into_owned());
    let mode = u32::from_str_radix(&next()?, 16).ok()?;
    let uid = next()?.parse().ok();
    let gid = next()?.parse().ok();
    let unknown = |s: String| if s == "UNKNOWN" { String::new() } else { s };
    let owner = unknown(next()?);
    let group = unknown(next()?);
    let size = next()?.parse().ok()?;
    let mtime = next()?.parse().ok();
    let atime = next()?.parse().ok();
    let rest = f.next().unwrap_or_default();
    let link_target = rest.strip_prefix(b"L").map(<[u8]>::to_vec);
    Some(Details {
        mode,
        uid,
        gid,
        owner,
        group,
        size,
        mtime,
        atime,
        link_target,
    })
}

/// `df -Pk` の出力（見出しと 1 行）を読む。
pub(crate) fn parse_df(out: &[u8]) -> Option<Space> {
    let text = String::from_utf8_lossy(out);
    let line = text.lines().nth(1)?;
    // 名前に空白があっても後ろから数える（1K ブロック 使用 空き 使用率 マウント先）
    let fields: Vec<&str> = line.split_whitespace().collect();
    let pct = fields.iter().rposition(|f| f.ends_with('%'))?;
    if pct < 3 {
        return None;
    }
    let total: u64 = fields[pct - 3].parse().ok()?;
    let available: u64 = fields[pct - 1].parse().ok()?;
    Some(Space {
        total: total * 1024,
        available: available * 1024,
    })
}

/// `sha256sum` などの出力の先頭の 16 進を読む。
pub(crate) fn parse_sum(out: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(out);
    // 名前に改行・\ があると先頭に \ が付く
    let first = text.split_whitespace().next()?.trim_start_matches('\\');
    (!first.is_empty() && first.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| first.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stat() {
        let d = parse_stat_details(
            b"81a4\x001000\x001000\x00yamada\x00dev\x00123\x001700000000\x001700000001\x00",
        )
        .unwrap();
        assert_eq!(d.permissions(), 0o644);
        assert!(!d.is_dir());
        assert_eq!((d.uid, d.gid), (Some(1000), Some(1000)));
        assert_eq!((d.owner.as_str(), d.group.as_str()), ("yamada", "dev"));
        assert_eq!(d.size, 123);
        assert_eq!(d.mtime, Some(1_700_000_000));
        assert!(d.link_target.is_none());
        let l =
            parse_stat_details(b"a1ff\x000\x000\x00UNKNOWN\x00root\x005\x001\x002\x00L../a b\n")
                .unwrap();
        assert!(l.is_symlink());
        assert_eq!(l.owner, "");
        assert_eq!(l.link_target.as_deref(), Some(&b"../a b\n"[..]));
        assert!(parse_stat_details(b"zz\x00").is_none());
    }

    #[test]
    fn parses_df_and_sums() {
        let out = b"Filesystem     1024-blocks      Used Available Capacity Mounted on\n\
/dev/my disk 1000 400 600 40% /mnt/a b\n";
        assert_eq!(
            parse_df(out),
            Some(Space {
                total: 1000 * 1024,
                available: 600 * 1024
            })
        );
        assert!(parse_df(b"Filesystem\n").is_none());
        assert_eq!(
            parse_sum(b"ABCdef0123  name\n").as_deref(),
            Some("abcdef0123")
        );
        assert_eq!(parse_sum(b"\\abcd  a\\nb\n").as_deref(), Some("abcd"));
        assert!(parse_sum(b"sha256sum: x: No such file\n").is_none());
    }

    /// SFTP（実際の sftp-server）と SCP用シェル（手元の sh と GNU coreutils）で同じ結果になる。
    #[cfg(unix)]
    #[test]
    fn operations_work_over_sftp_and_shell() {
        use crate::fs::SftpFs;
        use crate::local::{LocalTransport, sftp_server};
        use crate::shellfs::ShellFs;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Arc;

        let t: Arc<dyn crate::Transport> = Arc::new(LocalTransport::new());
        let mut backends: Vec<Box<dyn RemoteFs>> =
            vec![Box::new(ShellFs::connect(t.clone()).unwrap())];
        if sftp_server().is_some() {
            backends.push(Box::new(SftpFs::connect(t.as_ref()).unwrap()));
        } else {
            eprintln!("sftp-server がないため SFTP は飛ばします");
        }
        for fs in &backends {
            let fs: &dyn RemoteFs = fs.as_ref();
            let kind = fs.kind();
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let d = root.as_os_str().as_bytes().to_vec();
            let p = |n: &str| crate::join_remote(&d, n.as_bytes());
            std::fs::create_dir_all(root.join("src/sub")).unwrap();
            std::fs::write(root.join("src/日本語 a.txt"), "hello").unwrap();
            std::fs::write(root.join("src/sub/run.sh"), "#!/bin/sh\n").unwrap();
            std::os::unix::fs::symlink("sub/run.sh", root.join("src/link")).unwrap();

            // プロパティ
            let det = fs.details(&p("src/日本語 a.txt")).unwrap();
            assert_eq!(det.size, 5, "{kind}");
            assert!(!det.is_dir() && !det.is_symlink(), "{kind}");
            assert!(det.uid.is_some(), "{kind}");
            let l = fs.details(&p("src/link")).unwrap();
            assert!(l.is_symlink(), "{kind}");
            assert_eq!(l.link_target.as_deref(), Some(&b"sub/run.sh"[..]), "{kind}");
            assert_eq!(
                fs.read_link(&p("src/link")).unwrap(),
                b"sub/run.sh",
                "{kind}"
            );
            assert!(fs.details(&p("none")).is_err(), "{kind}");

            // 権限（中身ごと。ファイルは x を外す。リンクはたどらない）
            let n = fs
                .change_mode(
                    &p("src"),
                    ModeChange {
                        mode: 0o750,
                        recursive: true,
                        files_without_x: true,
                    },
                )
                .unwrap();
            assert_eq!(n, 4, "{kind}");
            let mode = |rel: &str| {
                std::fs::symlink_metadata(root.join(rel))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o7777
            };
            assert_eq!(mode("src"), 0o750, "{kind}");
            assert_eq!(mode("src/sub"), 0o750, "{kind}");
            assert_eq!(mode("src/sub/run.sh"), 0o640, "{kind}");
            assert_eq!(mode("src/日本語 a.txt"), 0o640, "{kind}");
            std::fs::set_permissions(root.join("src"), std::fs::Permissions::from_mode(0o755))
                .unwrap();

            // 更新日時
            fs.set_mtime(&p("src/日本語 a.txt"), 1_000_000_000).unwrap();
            assert_eq!(
                fs.details(&p("src/日本語 a.txt")).unwrap().mtime,
                Some(1_000_000_000),
                "{kind}"
            );

            // 所有者（今のままに設定し直す。番号）
            let me = det.uid.unwrap().to_string();
            fs.set_owner(
                &p("src/日本語 a.txt"),
                &Owner {
                    owner: Some(me),
                    group: None,
                },
            )
            .unwrap();
            fs.set_owner(&p("src/日本語 a.txt"), &Owner::default())
                .unwrap();

            // シンボリックリンク（既にあれば作らない）
            fs.symlink(b"../src", &p("dst-link")).unwrap();
            assert_eq!(
                std::fs::read_link(root.join("dst-link")).unwrap(),
                std::path::Path::new("../src")
            );
            assert!(fs.symlink(b"x", &p("dst-link")).is_err(), "{kind}");

            // 複製（中身ごと、リンクはリンクのまま、日時と権限を保つ。既にあれば・自分の中へは不可）
            fs.copy(&p("src"), &p("copy")).unwrap();
            assert_eq!(
                std::fs::read(root.join("copy/日本語 a.txt")).unwrap(),
                b"hello"
            );
            assert_eq!(
                std::fs::read_link(root.join("copy/link")).unwrap(),
                std::path::Path::new("sub/run.sh")
            );
            assert_eq!(mode("copy/sub/run.sh"), 0o640, "{kind}");
            assert_eq!(
                fs.details(&p("copy/日本語 a.txt")).unwrap().mtime,
                Some(1_000_000_000),
                "{kind}"
            );
            let e = fs.copy(&p("src"), &p("copy")).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{kind}: {e}");
            assert!(fs.copy(&p("src"), &p("src/sub/inner")).is_err(), "{kind}");
            assert!(!root.join("src/sub/inner").exists(), "{kind}");

            // ハッシュ
            assert_eq!(
                fs.checksum(&p("src/日本語 a.txt"), HashAlg::Sha256)
                    .unwrap(),
                "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
                "{kind}"
            );
            assert_eq!(
                fs.checksum(&p("src/日本語 a.txt"), HashAlg::Sha1).unwrap(),
                "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d",
                "{kind}"
            );
            // 大きなファイル（並べた読み出しをまたぐ）
            let big: Vec<u8> = (0..5_000_000u32).map(|i| (i % 253) as u8).collect();
            std::fs::write(root.join("big.bin"), &big).unwrap();
            use sha2::Digest;
            assert_eq!(
                fs.checksum(&p("big.bin"), HashAlg::Sha256).unwrap(),
                hex(&sha2::Sha256::digest(&big)),
                "{kind}"
            );

            // 容量
            let sp = fs.space(&d).unwrap();
            assert!(sp.total > 0 && sp.available <= sp.total, "{kind}: {sp:?}");
        }
    }
}

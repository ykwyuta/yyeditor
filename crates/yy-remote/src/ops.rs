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

/// 権限の入力を読む: 8 進（`644`・`0755`・`4755`）か `rwxr-xr-x` の形（`s`・`S`・`t`・`T` も）。
pub fn parse_mode(text: &str) -> Option<u32> {
    let t = text.trim();
    if !t.is_empty() && t.len() <= 5 && t.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        let m = u32::from_str_radix(t, 8).ok()?;
        return (m <= 0o7777).then_some(m);
    }
    // 先頭の種類の 1 文字（`-`・`d`・`l`）は付けてもよい
    let t = if t.len() == 10 { &t[1..] } else { t };
    let b = t.as_bytes();
    if b.len() != 9 {
        return None;
    }
    let mut m = 0u32;
    for (i, &c) in b.iter().enumerate() {
        let (group, pos) = (i / 3, i % 3);
        let bit = 1 << ((2 - group) * 3 + (2 - pos));
        let special = match group {
            0 => 0o4000,
            1 => 0o2000,
            _ => 0o1000,
        };
        let ok = match (pos, c) {
            (_, b'-') => true,
            (0, b'r') | (1, b'w') | (2, b'x') => {
                m |= bit;
                true
            }
            (2, b's') if group < 2 => {
                m |= bit | special;
                true
            }
            (2, b'S') if group < 2 => {
                m |= special;
                true
            }
            (2, b't') if group == 2 => {
                m |= bit | special;
                true
            }
            (2, b'T') if group == 2 => {
                m |= special;
                true
            }
            _ => false,
        };
        if !ok {
            return None;
        }
    }
    Some(m)
}

/// 所有者・グループの入力（`所有者:グループ`・`所有者`・`:グループ`）を読む。空なら変えない。
pub fn parse_owner(text: &str) -> Owner {
    let t = text.trim();
    let some = |s: &str| {
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_owned())
    };
    match t.split_once(':') {
        Some((o, g)) => Owner {
            owner: some(o),
            group: some(g),
        },
        None => Owner {
            owner: some(t),
            group: None,
        },
    }
}

/// 日時の入力（`2026/12/14 09:30`・`2026-12-14 09:30:15`・`2026/12/14`）を読む（年, 月, 日, 時, 分, 秒）。
pub fn parse_datetime(text: &str) -> Option<(i32, u32, u32, u32, u32, u32)> {
    let t = text.trim();
    let (date, time) = match t.split_once([' ', 'T']) {
        Some((d, tm)) => (d, tm.trim()),
        None => (t, ""),
    };
    let mut d = date.split(['/', '-']);
    let y: i32 = d.next()?.parse().ok()?;
    let mo: u32 = d.next()?.parse().ok()?;
    let da: u32 = d.next()?.parse().ok()?;
    if d.next().is_some() {
        return None;
    }
    let mut tm = time.split(':').filter(|s| !s.is_empty());
    let h: u32 = tm.next().map_or(Some(0), |s| s.parse().ok())?;
    let mi: u32 = tm.next().map_or(Some(0), |s| s.parse().ok())?;
    let se: u32 = tm.next().map_or(Some(0), |s| s.parse().ok())?;
    if tm.next().is_some() {
        return None;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let ok = (1970..=9999).contains(&y)
        && (1..=12).contains(&mo)
        && da >= 1
        && da <= days[(mo - 1) as usize]
        && h < 24
        && mi < 60
        && se < 60;
    ok.then_some((y, mo, da, h, mi, se))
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
    fn parses_inputs() {
        assert_eq!(parse_mode("644"), Some(0o644));
        assert_eq!(parse_mode(" 0755 "), Some(0o755));
        assert_eq!(parse_mode("4755"), Some(0o4755));
        assert_eq!(parse_mode("rwxr-x---"), Some(0o750));
        assert_eq!(parse_mode("-rw-r--r--"), Some(0o644));
        assert_eq!(parse_mode("drwsr-sr-t"), Some(0o7755));
        assert_eq!(parse_mode("rwSr-Sr-T"), Some(0o7644));
        assert_eq!(parse_mode("rwxrwxrwz"), None);
        assert_eq!(parse_mode("8"), None);
        assert_eq!(parse_mode("77777"), None);
        assert_eq!(parse_mode(""), None);
        assert_eq!(
            parse_owner("yamada:dev"),
            Owner {
                owner: Some("yamada".into()),
                group: Some("dev".into())
            }
        );
        assert_eq!(parse_owner(":dev").owner, None);
        assert_eq!(parse_owner("1000").owner.as_deref(), Some("1000"));
        assert_eq!(parse_owner("  "), Owner::default());
        assert_eq!(
            parse_datetime("2026/12/14 09:30"),
            Some((2026, 12, 14, 9, 30, 0))
        );
        assert_eq!(
            parse_datetime("2024-02-29T23:59:59"),
            Some((2024, 2, 29, 23, 59, 59))
        );
        assert_eq!(parse_datetime("2026/12/14"), Some((2026, 12, 14, 0, 0, 0)));
        assert_eq!(parse_datetime("2023-02-29"), None);
        assert_eq!(parse_datetime("2026/13/01"), None);
        assert_eq!(parse_datetime("2026/12/14 24:00"), None);
        assert_eq!(parse_datetime("昨日"), None);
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

//! Optional host-specific directory listing, independent of transfer protocol.
use std::collections::HashSet;
use std::io;
use std::sync::Arc;

use crate::{DirEntry, FileId, FileInfo, FileKind, RemoteFs, Transport, run, shell_quote};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListCommand {
    command: String,
    nul: bool,
    long: bool,
}

impl ListCommand {
    pub fn from_settings(command: Option<&str>, format: Option<&str>) -> io::Result<Option<Self>> {
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidInput, message);
        let Some(command) = command else {
            return if format.is_some() {
                Err(invalid("list_formatにはlist_commandの指定が必要です"))
            } else {
                Ok(None)
            };
        };
        if command.trim().is_empty() || command.contains('\0') {
            return Err(invalid("list_commandに空文字列やNULは指定できません"));
        }
        let (nul, long) = match format.unwrap_or("lines") {
            "lines" => (false, false),
            "nul" => (true, false),
            "ls" => (false, true),
            _ => return Err(invalid("list_formatはlines、nul、lsを指定してください")),
        };
        Ok(Some(Self {
            command: command.to_owned(),
            nul,
            long,
        }))
    }

    #[cfg(test)]
    fn names(&self, output: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        Ok(self.entries(output)?.into_iter().map(|e| e.0).collect())
    }

    /// 一覧の出力を名前（`ls` 長形式なら、その行から読んだ情報も）に分ける。
    /// `lines` でも出力がすべて `ls -l` の行なら長形式として読む
    /// （WinSCP と同じく `ls -la` を一覧コマンドにして、形式を変えずにおいた場合）。
    fn entries(&self, output: &[u8]) -> io::Result<Vec<(Vec<u8>, Option<LsInfo>)>> {
        if self.long || (!self.nul && looks_like_ls_long(output)) {
            let mut names = Vec::new();
            let mut infos = Vec::new();
            for line in output.split(|&b| b == b'\n') {
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                if line.is_empty() {
                    continue;
                }
                if let Some((name, info)) = ls_line(line)?
                    && !matches!(name, b"." | b"..")
                {
                    names.extend(name);
                    names.push(b'\n');
                    infos.push(info);
                }
            }
            // 名前の検査（パス・重複）は lines と同じ
            let plain = Self {
                command: String::new(),
                nul: false,
                long: false,
            };
            let names = plain.names_only(&names)?;
            return Ok(names.into_iter().zip(infos.into_iter().map(Some)).collect());
        }
        Ok(self
            .names_only(output)?
            .into_iter()
            .map(|n| (n, None))
            .collect())
    }

    fn names_only(&self, output: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        if output.is_empty() {
            return Ok(vec![]);
        }
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "list_commandの出力は直下のファイル名だけにしてください（list_formatの区切り、空行、重複、パスを確認してください）",
            )
        };
        let separator = if self.nul { 0 } else { b'\n' };
        let body = if self.nul {
            output.strip_suffix(&[0]).ok_or_else(invalid)?
        } else {
            output.strip_suffix(b"\n").unwrap_or(output)
        };
        let mut names = Vec::new();
        let mut seen = HashSet::new();
        for name in body.split(|&b| b == separator) {
            let name = if self.nul {
                name
            } else {
                name.strip_suffix(b"\r").unwrap_or(name)
            };
            if matches!(name, b"." | b"..") {
                continue;
            }
            if name.is_empty()
                || name.contains(&0)
                || name.contains(&b'/')
                || !seen.insert(name.to_vec())
            {
                return Err(invalid());
            }
            names.push(name.to_vec());
        }
        Ok(names)
    }
}

/// `ls -l` の 1 行から読んだ情報（stat を使えないときに使う）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LsInfo {
    kind: u8,
    mode: u32,
    nlink: u64,
    len: u64,
    /// 接続先の時刻のまま UTC とみなした秒（年が書かれていない行は `None` の年）
    mtime: Option<i64>,
}

impl LsInfo {
    fn file_info(&self) -> FileInfo {
        FileInfo {
            kind: match self.kind {
                b'd' => FileKind::Dir,
                b'-' => FileKind::File,
                _ => FileKind::Other,
            },
            link: self.kind == b'l',
            mode: self.mode,
            nlink: self.nlink,
            id: FileId {
                dev: 0,
                ino: 0,
                len: self.len,
                mtime_ns: self.mtime.unwrap_or(0).saturating_mul(1_000_000_000),
            },
        }
    }
}

/// 出力の空でない行がすべて `ls -l` の行（`total` の行を含む）か。
fn looks_like_ls_long(output: &[u8]) -> bool {
    let mut lines = output
        .split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .filter(|l| !l.is_empty())
        .peekable();
    lines.peek().is_some() && lines.all(|l| ls_line(l).is_ok())
}

/// 権限の 9 文字（`rwxr-sr-t` など）を Unix のモードの下位 12 ビットにする。
fn permission_bits(p: &[u8]) -> u32 {
    let mut mode = 0;
    for (i, &c) in p.iter().take(9).enumerate() {
        let bit = 1 << (8 - i);
        let exec = i % 3 == 2;
        match c {
            b'r' | b'w' | b'x' => mode |= bit,
            b's' | b't' if exec => mode |= bit,
            _ => {}
        }
        if exec && matches!(c, b's' | b'S' | b't' | b'T') {
            mode |= match i {
                2 => 0o4000,
                5 => 0o2000,
                _ => 0o1000,
            };
        }
    }
    mode
}

fn month(m: &[u8]) -> Option<u32> {
    const NAMES: [&[u8]; 12] = [
        b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov",
        b"Dec",
    ];
    NAMES
        .iter()
        .position(|n| n.eq_ignore_ascii_case(m))
        .map(|i| i as u32 + 1)
}

/// 年月日時分秒（UTC とみなす）から UNIX 時刻。
fn unix_time(y: i64, m: u32, d: u32, h: u32, min: u32, sec: u32) -> Option<i64> {
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || min > 59 || sec > 60 {
        return None;
    }
    // Howard Hinnant の days_from_civil
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + i64::from(h) * 3600 + i64::from(min) * 60 + i64::from(sec))
}

fn number<T: std::str::FromStr>(b: &[u8]) -> Option<T> {
    std::str::from_utf8(b).ok()?.parse().ok()
}

/// `HH:MM` または `HH:MM:SS(.frac)`。
fn clock(t: &[u8]) -> Option<(u32, u32, u32)> {
    let mut parts = t.split(|&b| b == b':');
    let h = number(parts.next()?)?;
    let m = number(parts.next()?)?;
    let s = match parts.next() {
        Some(s) => number(s.split(|&b| b == b'.').next()?)?,
        None => 0,
    };
    Some((h, m, s))
}

/// 年が書かれていない日付（半年以内）の年: 今の年で未来になるなら前の年。
fn recent_year(m: u32, d: u32, h: u32, min: u32) -> Option<i64> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    let year = 1970 + now.div_euclid(31_556_952);
    // 年の境目の誤差を避けるため、前後の年から未来でない最も新しいものを選ぶ
    (year - 1..=year + 1)
        .rev()
        .find(|&y| unix_time(y, m, d, h, min, 0).is_some_and(|t| t <= now + 86_400))
}

fn ls_line(mut line: &[u8]) -> io::Result<Option<(&[u8], LsInfo)>> {
    fn bad() -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "ls長形式の一覧を解析できません（ls -la、LC_ALL=C、引用形式、バナーを確認してください）",
        )
    }
    fn token<'a>(line: &mut &'a [u8]) -> io::Result<&'a [u8]> {
        *line = line.trim_ascii_start();
        let end = line
            .iter()
            .position(u8::is_ascii_whitespace)
            .unwrap_or(line.len());
        if end == 0 {
            return Err(bad());
        }
        let value = &line[..end];
        *line = &line[end..];
        Ok(value)
    }
    if let Some(total) = line.strip_prefix(b"total ") {
        if total.trim_ascii().iter().all(u8::is_ascii_digit) {
            return Ok(None);
        }
        return Err(bad());
    }
    let mode = token(&mut line)?;
    if !(10..=11).contains(&mode.len())
        || !b"-dlbcps".contains(&mode[0])
        || mode[1..10].iter().any(|b| !b"rwxstST-".contains(b))
    {
        return Err(bad());
    }
    let nlink = number(token(&mut line)?).unwrap_or(1);
    token(&mut line)?; // owner
    token(&mut line)?; // group
    let size = token(&mut line)?;
    let len = if matches!(mode[0], b'b' | b'c') && size.ends_with(b",") {
        token(&mut line)?;
        0
    } else {
        number(size).ok_or_else(bad)?
    };
    let date = token(&mut line)?;
    let iso = date.len() == 10 && date[4] == b'-' && date[7] == b'-';
    let second = token(&mut line)?;
    let mtime;
    if !iso {
        let third = token(&mut line)?;
        // "Mar 31 2026" / "Sep 8 06:46"（ロケールが C 以外で月が数字の形式は時刻なし）
        mtime = month(date)
            .zip(number::<u32>(second))
            .and_then(|(m, d)| match clock(third) {
                Some((h, min, _)) => {
                    recent_year(m, d, h, min).and_then(|y| unix_time(y, m, d, h, min, 0))
                }
                None => unix_time(number(third)?, m, d, 0, 0, 0),
            });
    } else {
        let (h, min, sec) = clock(second).unwrap_or((0, 0, 0));
        mtime = unix_time(
            number(&date[..4]).ok_or_else(bad)?,
            number(&date[5..7]).ok_or_else(bad)?,
            number(&date[8..10]).ok_or_else(bad)?,
            h,
            min,
            sec,
        );
        let probe = line.trim_ascii_start();
        let zone = probe
            .split(u8::is_ascii_whitespace)
            .next()
            .unwrap_or_default();
        if zone.len() == 5
            && matches!(zone[0], b'+' | b'-')
            && zone[1..].iter().all(u8::is_ascii_digit)
        {
            token(&mut line)?;
        }
    }
    let mut name = line.trim_ascii_start();
    if mode[0] == b'l' {
        let delimiter = b" -> ";
        let mut positions = name
            .windows(delimiter.len())
            .enumerate()
            .filter_map(|(i, w)| (w == delimiter).then_some(i));
        let end = positions.next().ok_or_else(bad)?;
        if positions.next().is_some() {
            return Err(bad());
        }
        name = &name[..end];
    }
    if name.is_empty() || name.starts_with(b"'") || name.starts_with(b"\"") || name.contains(&b'\\')
    {
        return Err(bad());
    }
    let info = LsInfo {
        kind: mode[0],
        mode: permission_bits(&mode[1..10]),
        nlink,
        len,
        mtime,
    };
    Ok(Some((name, info)))
}

/// Override read_dir only; metadata and all other operations retain their backend.
pub struct CommandListFs {
    inner: Arc<dyn RemoteFs>,
    transport: Arc<dyn Transport>,
    listing: ListCommand,
}

impl CommandListFs {
    pub fn new(
        inner: Arc<dyn RemoteFs>,
        transport: Arc<dyn Transport>,
        listing: ListCommand,
    ) -> Self {
        Self {
            inner,
            transport,
            listing,
        }
    }
}

impl RemoteFs for CommandListFs {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }
    fn home(&self) -> &[u8] {
        self.inner.home()
    }
    fn is_closed(&self) -> bool {
        self.inner.is_closed() || self.transport.is_closed()
    }
    fn real_path(&self, path: &[u8]) -> io::Result<Vec<u8>> {
        self.inner.real_path(path)
    }
    fn stat(&self, path: &[u8]) -> io::Result<FileInfo> {
        self.inner.stat(path)
    }
    fn make_dir(&self, path: &[u8]) -> io::Result<()> {
        self.inner.make_dir(path)
    }
    fn rename(&self, from: &[u8], to: &[u8]) -> io::Result<()> {
        self.inner.rename(from, to)
    }
    fn remove(&self, path: &[u8], recursive: bool) -> io::Result<()> {
        self.inner.remove(path, recursive)
    }
    fn hash(&self, path: &[u8], len: u64) -> io::Result<Option<Vec<u8>>> {
        self.inner.hash(path, len)
    }
    fn details(&self, path: &[u8]) -> io::Result<crate::ops::Details> {
        self.inner.details(path)
    }
    fn set_mode(&self, path: &[u8], mode: u32) -> io::Result<()> {
        self.inner.set_mode(path, mode)
    }
    fn set_mtime(&self, path: &[u8], mtime: i64) -> io::Result<()> {
        self.inner.set_mtime(path, mtime)
    }
    fn set_owner(&self, path: &[u8], owner: &crate::ops::Owner) -> io::Result<()> {
        self.inner.set_owner(path, owner)
    }
    fn symlink(&self, target: &[u8], link: &[u8]) -> io::Result<()> {
        self.inner.symlink(target, link)
    }
    fn read_link(&self, path: &[u8]) -> io::Result<Vec<u8>> {
        self.inner.read_link(path)
    }
    fn copy(&self, from: &[u8], to: &[u8]) -> io::Result<()> {
        self.inner.copy(from, to)
    }
    fn checksum(&self, path: &[u8], alg: crate::ops::HashAlg) -> io::Result<String> {
        self.inner.checksum(path, alg)
    }
    fn space(&self, path: &[u8]) -> io::Result<crate::ops::Space> {
        self.inner.space(path)
    }
    fn stat_many(&self, paths: &[Vec<u8>]) -> io::Result<Vec<Option<FileInfo>>> {
        self.inner.stat_many(paths)
    }
    fn make_dirs(&self, paths: &[Vec<u8>]) -> io::Result<()> {
        self.inner.make_dirs(paths)
    }
    fn read_dir(&self, path: &[u8]) -> io::Result<Vec<DirEntry>> {
        self.traced(|| Ok(self.list(path, false)?.1))
    }
    fn open_dir(&self, path: &[u8]) -> io::Result<(Vec<u8>, Vec<DirEntry>)> {
        if self.inner.kind() == crate::shellfs::KIND {
            return self.traced(|| self.list(path, true));
        }
        let real = self.real_path(path)?;
        let entries = self.read_dir(&real)?;
        Ok((real, entries))
    }
}

impl CommandListFs {
    /// `real` なら絶対パスも同じコマンドで調べる（シェルの方式のとき）。
    fn list(&self, path: &[u8], real: bool) -> io::Result<(Vec<u8>, Vec<DirEntry>)> {
        let mut path = self.inner.expand_home(path);
        if path.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "ディレクトリにNULを含められません",
            ));
        }
        let quoted = shell_quote(&path);
        // The configured command is trusted shell code. Quote only the directory,
        // and stop before the command if cd fails. No placeholder substitution.
        let mut command = b"cd ".to_vec();
        command.extend(&quoted);
        command.extend_from_slice(b" || exit $?; ");
        if real {
            command
                .extend_from_slice(b"realpath -e -z -- . || exit $?; YY_LIST_DIRECTORY=$(pwd -P)");
        } else {
            command.extend_from_slice(b"YY_LIST_DIRECTORY=");
            command.extend(&quoted);
        }
        command.extend_from_slice(b"; export YY_LIST_DIRECTORY;\n");
        command.extend_from_slice(self.listing.command.as_bytes());
        let output = run(self.transport.as_ref(), &command, b"")?;
        if !output.success() {
            return Err(io::Error::other(format!(
                "list_commandが失敗しました（終了コード {:?}）: {}",
                output.status,
                output.message()
            )));
        }
        let mut stdout = output.stdout.as_slice();
        if real {
            let end = stdout.iter().position(|&b| b == 0);
            let end = end.filter(|_| stdout.starts_with(b"/")).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "フォルダのパスを読めません")
            })?;
            path = stdout[..end].to_vec();
            stdout = &stdout[end + 1..];
        }
        // Validate the entire response before issuing metadata requests.
        let names = self.listing.entries(stdout)?;
        // 正確な時刻・リンク先のため stat で確かめる（まとめて尋ねる）。stat を使えない接続先
        // （GNU のコマンドがないなど）では、ls の行から読んだ情報を使う（WinSCP と同じ）
        let full: Vec<Vec<u8>> = names
            .iter()
            .map(|(name, _)| crate::join_remote(&path, name))
            .collect();
        let infos = match self.inner.stat_many(&full) {
            Ok(infos) => infos,
            Err(e) if names.iter().any(|(_, ls)| ls.is_none()) => return Err(e),
            Err(_) => names
                .iter()
                .map(|(_, ls)| ls.filter(|ls| ls.kind != b'l').map(|ls| ls.file_info()))
                .collect(),
        };
        let mut entries: Vec<DirEntry> = names
            .into_iter()
            .zip(infos)
            .map(|((name, _), info)| DirEntry { name, info })
            .collect();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok((path, entries))
    }

    fn traced<T>(&self, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let span = self.transport.diagnostics().span("directory.list");
        span.metadata(&[
            ("custom_command", crate::diagnostics::Value::Flag(true)),
            (
                "format",
                crate::diagnostics::Value::Code(if self.listing.long {
                    "ls"
                } else if self.listing.nul {
                    "nul"
                } else {
                    "lines"
                }),
            ),
        ]);
        span.run(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ls_long_names_support_spaces_links_iso_dates_and_reject_banners_and_paths() {
        let listing = ListCommand::from_settings(Some("ls -la"), Some("ls"))
            .unwrap()
            .unwrap();
        let data = "total 12\n-rw-r--r-- 1 user group 12 Oct 25 09:40 a b.txt\nlrwxrwxrwx 1 user group 3 Oct 25 2026 link -> a b.txt\ndrwxr-xr-x 2 user group 4096 2026-10-25 09:40:12.000 +0900 日本語\n-rw-r--r-- 1 u g 0 2026-10-25 09:40 long-iso\n";
        assert_eq!(
            listing.names(data.as_bytes()).unwrap(),
            [
                b"a b.txt".to_vec(),
                b"link".to_vec(),
                "日本語".as_bytes().to_vec(),
                b"long-iso".to_vec()
            ]
        );
        for bad in [
            b"Welcome to gateway\n".as_slice(),
            b"-rw-r--r-- 1 u g 1 Oct 25 12:30 ../escape\n",
            b"-rw-r--r-- 1 u g 1 Oct 25 12:30 'quoted name'\n",
        ] {
            assert!(listing.names(bad).is_err());
        }
    }
    /// `list_command = "ls -la"` のまま `list_format = "lines"` にした接続先（SELinux の `.` 付き）。
    #[test]
    fn ls_long_output_is_read_even_when_the_format_says_lines() {
        let listing = ListCommand::from_settings(Some("ls -la"), Some("lines"))
            .unwrap()
            .unwrap();
        let data = "total 1234\r\n\
drwx------. 5 ec2-user ec2-user 4096 Dec 15 03:53 .\r\n\
drwxr-xr-x. 3 root     root       22 Jan 28  2023 ..\r\n\
-rw-------. 1 ec2-user ec2-user 45104 Nov 30 03:53 .bash_history\r\n\
-rw-r--r--. 1 ec2-user ec2-user 158019 Mar  9  2026 amazon-corretto-25-x64-al2023-jdk.rpm\r\n\
lrwxrwxrwx. 1 ec2-user ec2-user     7 Jan  2  2024 link name -> target\r\n\
drwsr-sr-t+ 2 ec2-user ec2-user  4096 2026-03-09 12:34 dir\r\n";
        let entries = listing.entries(data.as_bytes()).unwrap();
        let names: Vec<&[u8]> = entries.iter().map(|e| e.0.as_slice()).collect();
        assert_eq!(
            names,
            [
                b".bash_history".as_slice(),
                b"amazon-corretto-25-x64-al2023-jdk.rpm",
                b"link name",
                b"dir"
            ]
        );
        let info = |i: usize| entries[i].1.unwrap();
        assert_eq!(
            (info(0).kind, info(0).mode, info(0).len),
            (b'-', 0o600, 45104)
        );
        assert_eq!(info(1).mtime, unix_time(2026, 3, 9, 0, 0, 0));
        assert_eq!(info(1).mtime, Some(1_773_014_400));
        assert!(info(0).mtime.is_some());
        assert_eq!(info(2).kind, b'l');
        assert_eq!(info(3).file_info().kind, FileKind::Dir);
        assert_eq!(info(3).mode, 0o7755);
        assert_eq!(info(3).mtime, unix_time(2026, 3, 9, 12, 34, 0));
        // ファイル名だけの出力は従来どおり名前として読む
        assert_eq!(listing.entries(b"-rw-r--r--\nplain\n").unwrap().len(), 2);
    }

    #[test]
    fn reads_permissions_and_dates() {
        assert_eq!(permission_bits(b"rwxr-xr-x"), 0o755);
        assert_eq!(permission_bits(b"rwSr-Sr-T"), 0o7644);
        assert_eq!(permission_bits(b"rwsr-sr-t"), 0o7755);
        assert_eq!(unix_time(1970, 1, 1, 0, 0, 0), Some(0));
        assert_eq!(unix_time(2000, 2, 29, 12, 0, 0), Some(951_825_600));
        assert_eq!(unix_time(2000, 13, 1, 0, 0, 0), None);
    }

    /// stat を使えない接続先では ls の行から読んだ情報を使う。
    #[test]
    fn falls_back_to_ls_information_when_stat_is_unavailable() {
        struct NoStat;
        impl RemoteFs for NoStat {
            fn kind(&self) -> &'static str {
                "SCP"
            }
            fn home(&self) -> &[u8] {
                b"/home/u"
            }
            fn is_closed(&self) -> bool {
                false
            }
            fn real_path(&self, p: &[u8]) -> io::Result<Vec<u8>> {
                Ok(p.to_vec())
            }
            fn stat(&self, _: &[u8]) -> io::Result<FileInfo> {
                Err(io::Error::other("stat: command not found"))
            }
            fn read_dir(&self, _: &[u8]) -> io::Result<Vec<DirEntry>> {
                unreachable!()
            }
            fn make_dir(&self, _: &[u8]) -> io::Result<()> {
                unreachable!()
            }
            fn rename(&self, _: &[u8], _: &[u8]) -> io::Result<()> {
                unreachable!()
            }
            fn remove(&self, _: &[u8], _: bool) -> io::Result<()> {
                unreachable!()
            }
        }
        /// 一覧コマンドの出力を返すだけの接続（Windows でも動かす）
        struct Fixed;
        impl Transport for Fixed {
            fn is_closed(&self) -> bool {
                false
            }
            fn exec(&self, _: &[u8]) -> io::Result<crate::Process> {
                let out = b"total 8\r\n-rw-r--r--. 1 u g 12 Mar  9  2026 a.txt\r\ndrwxr-xr-x. 2 u g 6 Mar  9  2026 sub\r\n";
                Ok(crate::Process::new(
                    Box::new(io::sink()),
                    Box::new(io::Cursor::new(out.to_vec())),
                    Box::new(|| {
                        Ok(crate::Exit {
                            status: Some(0),
                            stderr: vec![],
                        })
                    }),
                ))
            }
        }
        let listing = ListCommand::from_settings(Some("ls -la"), Some("lines"))
            .unwrap()
            .unwrap();
        let fs = CommandListFs::new(Arc::new(NoStat), Arc::new(Fixed), listing);
        let entries = fs.read_dir(b"/").unwrap();
        assert_eq!(entries.len(), 2);
        let a = entries[0].info.as_ref().unwrap();
        assert_eq!((a.kind, a.mode, a.len()), (FileKind::File, 0o644, 12));
        assert!(entries[1].info.as_ref().unwrap().is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn real_ls_long_listing_retains_names_and_metadata() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a b.txt"), b"abc").unwrap();
        std::fs::create_dir(dir.path().join("日本語")).unwrap();
        std::os::unix::fs::symlink("a b.txt", dir.path().join("link")).unwrap();
        let transport = Arc::new(crate::local::LocalTransport::new());
        let inner = Arc::new(crate::shellfs::ShellFs::connect(transport.clone()).unwrap());
        let listing = ListCommand::from_settings(Some("LC_ALL=C ls -la"), Some("ls"))
            .unwrap()
            .unwrap();
        struct Counting(Arc<dyn Transport>, std::sync::atomic::AtomicUsize);
        impl Transport for Counting {
            fn exec(&self, c: &[u8]) -> io::Result<crate::Process> {
                self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.0.exec(c)
            }
            fn is_closed(&self) -> bool {
                false
            }
        }
        // 項目の数によらず、一覧と、まとめて尋ねる stat の 2 回だけ
        let counted = Arc::new(Counting(transport, Default::default()));
        let shell = Arc::new(crate::shellfs::ShellFs::connect(counted.clone()).unwrap());
        counted.1.store(0, std::sync::atomic::Ordering::Relaxed);
        let fs = CommandListFs::new(shell, counted.clone(), listing.clone());
        use std::os::unix::ffi::OsStrExt;
        fs.open_dir(dir.path().as_os_str().as_bytes()).unwrap();
        assert_eq!(counted.1.load(std::sync::atomic::Ordering::Relaxed), 2);
        let fs = CommandListFs::new(inner, counted, listing);
        let entries = fs.read_dir(dir.path().as_os_str().as_bytes()).unwrap();
        assert_eq!(entries.len(), 3);
        assert!(
            entries
                .iter()
                .any(|e| e.name == b"a b.txt" && e.info.as_ref().unwrap().id.len == 3)
        );
        assert!(
            entries
                .iter()
                .any(|e| e.name == b"link" && e.info.as_ref().unwrap().link)
        );
        assert!(entries.iter().any(|e| e.name == "日本語".as_bytes()));
    }
    #[test]
    fn formats_preserve_names_and_reject_paths_duplicates_and_malformed_output() {
        let lines = ListCommand::from_settings(Some("ls -1A"), None)
            .unwrap()
            .unwrap();
        assert_eq!(
            lines
                .names(".\r\n..\r\n a b \r\n日本語\n".as_bytes())
                .unwrap(),
            vec![b" a b ".to_vec(), "日本語".as_bytes().to_vec()]
        );
        let nul = ListCommand::from_settings(Some("script"), Some("nul"))
            .unwrap()
            .unwrap();
        assert_eq!(
            nul.names(b"a\nb\x00\xff\x00").unwrap(),
            vec![b"a\nb".to_vec(), vec![255]]
        );
        assert!(lines.names(b"").unwrap().is_empty());
        for output in [
            b"../escape\n".as_slice(),
            b"/absolute\n",
            b"a\na\n",
            b"a\n\n",
            b"a\x00b\n",
        ] {
            assert!(lines.names(output).is_err());
        }
        assert!(nul.names(b"missing terminator").is_err());
        assert!(ListCommand::from_settings(None, Some("lines")).is_err());
        assert!(ListCommand::from_settings(Some(""), None).is_err());
        assert!(ListCommand::from_settings(Some("ls"), Some("unknown")).is_err());
        assert!(ListCommand::from_settings(Some("ls\0"), None).is_err());
        assert!(ListCommand::from_settings(None, None).unwrap().is_none());
    }

    #[test]
    fn command_errors_do_not_fall_back_and_invalid_names_never_reach_metadata() {
        use crate::{Exit, FileId, FileKind, Process};
        struct Backend(std::sync::Mutex<Vec<Vec<u8>>>);
        impl RemoteFs for Backend {
            fn kind(&self) -> &'static str {
                "SFTP"
            }
            fn home(&self) -> &[u8] {
                b"/home/quoted 'dir"
            }
            fn is_closed(&self) -> bool {
                false
            }
            fn real_path(&self, p: &[u8]) -> io::Result<Vec<u8>> {
                Ok(self.expand_home(p))
            }
            fn stat(&self, p: &[u8]) -> io::Result<FileInfo> {
                self.0.lock().unwrap().push(p.to_vec());
                Ok(FileInfo {
                    kind: FileKind::File,
                    link: false,
                    mode: 0o644,
                    nlink: 1,
                    id: FileId {
                        dev: 0,
                        ino: 0,
                        len: 8,
                        mtime_ns: 0,
                    },
                })
            }
            fn read_dir(&self, _: &[u8]) -> io::Result<Vec<DirEntry>> {
                panic!("must not fall back")
            }
            fn make_dir(&self, _: &[u8]) -> io::Result<()> {
                unreachable!()
            }
            fn rename(&self, _: &[u8], _: &[u8]) -> io::Result<()> {
                unreachable!()
            }
            fn remove(&self, _: &[u8], _: bool) -> io::Result<()> {
                unreachable!()
            }
        }
        struct Wire {
            data: Vec<u8>,
            status: u32,
            commands: std::sync::Mutex<Vec<Vec<u8>>>,
        }
        impl Transport for Wire {
            fn is_closed(&self) -> bool {
                false
            }
            fn exec(&self, c: &[u8]) -> io::Result<Process> {
                self.commands.lock().unwrap().push(c.to_vec());
                let status = self.status;
                Ok(Process::new(
                    Box::new(io::sink()),
                    Box::new(io::Cursor::new(self.data.clone())),
                    Box::new(move || {
                        Ok(Exit {
                            status: Some(status),
                            stderr: vec![],
                        })
                    }),
                ))
            }
        }
        let listing = ListCommand::from_settings(Some("custom '%s'"), None)
            .unwrap()
            .unwrap();
        for (data, status, success) in [
            (b"file name\n".as_slice(), 0, true),
            (b"file\n../escape\n", 0, false),
            (b"file\n", 1, false),
        ] {
            let backend = Arc::new(Backend(Default::default()));
            let wire = Arc::new(Wire {
                data: data.to_vec(),
                status,
                commands: Default::default(),
            });
            let fs = CommandListFs::new(backend.clone(), wire.clone(), listing.clone());
            let result = fs.read_dir(b".");
            assert_eq!(result.is_ok(), success);
            assert_eq!(backend.0.lock().unwrap().len(), usize::from(success));
            let command = wire.commands.lock().unwrap()[0].clone();
            assert!(command.starts_with(b"cd '/home/quoted '\\''dir/.' || exit $?;"));
            assert!(command.ends_with(b"custom '%s'"));
            assert!(fs.read_dir(b"bad\0path").is_err());
            assert_eq!(wire.commands.lock().unwrap().len(), 1);
        }
    }
}

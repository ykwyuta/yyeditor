//! SCP-only hosts: browse and manage files through a POSIX shell and GNU tools.
//! No SFTP request and no agent deployment. File names remain byte strings.
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::Arc;

use crate::ops::{Details, HashAlg, Owner, Space};
use crate::{DirEntry, FileId, FileInfo, FileKind, RemoteFs, Transport, run, shell_quote};

// A tag plus six NUL-delimited stat fields. Non-UTF8/newline names are preserved.
const INFO: &[u8] = br#"if [ -L "$p" ]; then printf 'link\0'; else printf 'plain\0'; fi; if [ ! -e "$p" ] && [ -L "$p" ]; then printf 'broken\0'; else stat -L --printf='%f\0%h\0%d\0%i\0%s\0%Y\0' -- "$p" || exit 74; fi"#;

/// `RemoteFs::kind` of this backend.
pub(crate) const KIND: &str = "SCP・シェル";

/// Eight NUL-delimited fields of an entry (its own, not of a link's target).
const FIND_FIELDS: &str = r"%f\0%y\0%m\0%n\0%D\0%i\0%s\0%T@\0";
/// The path and six fields in the order of [`stat_info`].
const STAT_FIELDS: &str = r"%n\0%f\0%h\0%d\0%i\0%s\0%Y\0";
/// Size of the quoted paths in one command. A single argument (`sh -c '…'`) is
/// limited to 128 KiB on Linux.
const BATCH_BYTES: usize = 48 << 10;

pub struct ShellFs {
    transport: Arc<dyn Transport>,
    home: Vec<u8>,
}

impl ShellFs {
    /// The target (not the gateway OS) must provide sh, GNU find/stat and coreutils.
    pub fn connect(transport: Arc<dyn Transport>) -> io::Result<Self> {
        let out = checked(transport.as_ref(), b"printf '%s\\0' \"$HOME\"")?;
        let home = one_path(&out)?;
        Ok(Self { transport, home })
    }
    fn path(&self, path: &[u8]) -> io::Result<Vec<u8>> {
        if path.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "パスにNULを含められません",
            ));
        }
        Ok(self.expand_home(path))
    }
    fn command(&self, command: &[u8]) -> io::Result<Vec<u8>> {
        checked(self.transport.as_ref(), command)
    }

    /// List `path` in one command: `find` reads the entries without starting a
    /// process for each of them, and one `stat` reads the targets of the links.
    fn list(&self, path: &[u8], real: bool) -> io::Result<(Option<Vec<u8>>, Vec<DirEntry>)> {
        let path = self.path(path)?;
        let mut cmd = b"p=".to_vec();
        cmd.extend(shell_quote(&path));
        cmd.extend_from_slice(b"; LC_ALL=C; export LC_ALL; ");
        if real {
            cmd.extend_from_slice(b"realpath -e -z -- \"$p\" || exit $?; ");
        }
        cmd.extend_from_slice(
            format!(
                "find -H \"$p\" -mindepth 1 -maxdepth 1 -printf '{FIND_FIELDS}' || exit $?; \
                 printf '\\0'; \
                 find -H \"$p\" -mindepth 1 -maxdepth 1 -type l \
                 -exec stat -L --printf='{STAT_FIELDS}' -- {{}} + 2>/dev/null; exit 0"
            )
            .as_bytes(),
        );
        match self.command(&cmd) {
            Ok(out) => parse_list(&out, real),
            // find without -printf
            Err(e) if e.to_string().contains("printf") => Ok((
                real.then(|| self.real_path(&path)).transpose()?,
                self.list_each(&path)?,
            )),
            Err(e) => Err(e),
        }
    }

    /// List with a shell and `stat` for each entry (`find` without `-printf`).
    fn list_each(&self, path: &[u8]) -> io::Result<Vec<DirEntry>> {
        let mut script = b"for p do printf '%s\\0' \"${p##*/}\"; ".to_vec();
        script.extend_from_slice(INFO);
        script.extend_from_slice(b"; done");
        let mut cmd = b"LC_ALL=C find -H ".to_vec();
        cmd.extend(shell_quote(path));
        cmd.extend_from_slice(b" -mindepth 1 -maxdepth 1 -exec sh -c ");
        cmd.extend(shell_quote(&script));
        cmd.extend_from_slice(b" sh {} +");
        let out = self.command(&cmd)?;
        if out.is_empty() {
            return Ok(vec![]);
        }
        let mut fields = out.strip_suffix(&[0]).ok_or_else(bad)?.split(|&b| b == 0);
        let mut entries = Vec::new();
        while let Some(name) = fields.next() {
            entries.push(DirEntry {
                name: entry_name(name)?,
                info: info(&mut fields)?,
            });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    /// Run `command` with the quoted `paths` as `$1`…, as few times as possible.
    fn batches(
        &self,
        paths: &[Vec<u8>],
        command: &[u8],
        mut each: impl FnMut(Vec<u8>) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut rest = paths.iter().peekable();
        while rest.peek().is_some() {
            let mut cmd = b"set --".to_vec();
            let mut size = 0;
            while let Some(p) = rest.peek() {
                let quoted = shell_quote(&self.path(p)?);
                // the whole command is quoted once more
                let n = shell_quote(&quoted).len();
                if size > 0 && size + n > BATCH_BYTES {
                    break;
                }
                size += n;
                cmd.push(b' ');
                cmd.extend(quoted);
                rest.next();
            }
            cmd.extend_from_slice(b"; ");
            cmd.extend_from_slice(command);
            each(self.command(&cmd)?)?;
        }
        Ok(())
    }
}

fn entry_name(name: &[u8]) -> io::Result<Vec<u8>> {
    if name.is_empty() || name == b"." || name == b".." || name.contains(&b'/') {
        return Err(bad());
    }
    Ok(name.to_vec())
}

/// The fields after the path in [`STAT_FIELDS`]: hexadecimal mode, links, device,
/// inode, size and time.
fn stat_info<'a>(fields: &mut impl Iterator<Item = &'a [u8]>, link: bool) -> io::Result<FileInfo> {
    let mode = u32::try_from(number(field(fields)?, 16)?).map_err(|_| bad())?;
    let kind = match mode & 0o170000 {
        0o040000 => FileKind::Dir,
        0o100000 => FileKind::File,
        _ => FileKind::Other,
    };
    rest_info(fields, link, kind, mode)
}

fn rest_info<'a>(
    fields: &mut impl Iterator<Item = &'a [u8]>,
    link: bool,
    kind: FileKind,
    mode: u32,
) -> io::Result<FileInfo> {
    let nlink = number(field(fields)?, 10)?;
    let dev = number(field(fields)?, 10)?;
    let ino = number(field(fields)?, 10)?;
    let len = number(field(fields)?, 10)?;
    // `find` adds a fraction; `stat` and the other operations use whole seconds
    let time = field(fields)?.split(|&b| b == b'.').next().unwrap_or(b"");
    let seconds = std::str::from_utf8(time)
        .map_err(|_| bad())?
        .parse::<i64>()
        .map_err(|_| bad())?;
    Ok(FileInfo {
        kind,
        link,
        mode: mode & 0o7777,
        nlink,
        id: FileId {
            dev,
            ino,
            len,
            mtime_ns: seconds.saturating_mul(1_000_000_000),
        },
    })
}

/// The output of [`ShellFs::list`]: the real path if asked for, the entries, an
/// empty field, and the targets of the links that could be read.
fn parse_list(out: &[u8], real: bool) -> io::Result<(Option<Vec<u8>>, Vec<DirEntry>)> {
    let mut fields = out.strip_suffix(&[0]).ok_or_else(bad)?.split(|&b| b == 0);
    let real = match real {
        true => match field(&mut fields)? {
            p if p.starts_with(b"/") => Some(p.to_vec()),
            _ => return Err(bad()),
        },
        false => None,
    };
    let mut entries = Vec::new();
    let mut links = HashMap::new();
    loop {
        let name = field(&mut fields)?;
        if name.is_empty() {
            break;
        }
        let name = entry_name(name)?;
        let kind = match field(&mut fields)? {
            b"d" => FileKind::Dir,
            b"f" => FileKind::File,
            b"l" => {
                links.insert(name.clone(), entries.len());
                FileKind::Other
            }
            _ => FileKind::Other,
        };
        let mode = u32::try_from(number(field(&mut fields)?, 8)?).map_err(|_| bad())?;
        let info = rest_info(&mut fields, false, kind, mode)?;
        entries.push(DirEntry {
            info: (!links.contains_key(&name)).then_some(info),
            name,
        });
    }
    while let Some(path) = fields.next() {
        let name = path.rsplit(|&b| b == b'/').next().unwrap_or(path);
        let info = stat_info(&mut fields, true)?;
        // a link made after the first `find` is not listed
        if let Some(&i) = links.get(name) {
            entries[i].info = Some(info);
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok((real, entries))
}

fn checked(t: &dyn Transport, command: &[u8]) -> io::Result<Vec<u8>> {
    let span = t.diagnostics().span("filesystem.shell");
    span.run(|| checked_inner(t, command))
}
fn checked_inner(t: &dyn Transport, command: &[u8]) -> io::Result<Vec<u8>> {
    let out = run(t, command, b"")?;
    if out.success() {
        return Ok(out.stdout);
    }
    let kind = match out.status {
        Some(73) => io::ErrorKind::NotFound,
        Some(75) => io::ErrorKind::AlreadyExists,
        _ => io::ErrorKind::Other,
    };
    Err(io::Error::new(
        kind,
        format!(
            "SCPの一覧・ファイル操作には接続先のPOSIXシェルとGNU find/stat等が必要です: {}",
            out.message()
        ),
    ))
}

fn bad() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "SCP用シェルの応答が不正です（ログインメッセージやコマンドの互換性を確認してください）",
    )
}
fn one_path(out: &[u8]) -> io::Result<Vec<u8>> {
    let path = out.strip_suffix(&[0]).ok_or_else(bad)?;
    if !path.starts_with(b"/") || path.contains(&0) {
        return Err(bad());
    }
    Ok(path.to_vec())
}
fn field<'a>(fields: &mut impl Iterator<Item = &'a [u8]>) -> io::Result<&'a [u8]> {
    fields.next().ok_or_else(bad)
}
fn number(bytes: &[u8], radix: u32) -> io::Result<u64> {
    u64::from_str_radix(std::str::from_utf8(bytes).map_err(|_| bad())?, radix).map_err(|_| bad())
}
fn info<'a>(fields: &mut impl Iterator<Item = &'a [u8]>) -> io::Result<Option<FileInfo>> {
    let link = match field(fields)? {
        b"link" => true,
        b"plain" => false,
        _ => return Err(bad()),
    };
    let mode = field(fields)?;
    if link && mode == b"broken" {
        return Ok(None);
    }
    let mode = u32::try_from(number(mode, 16)?).map_err(|_| bad())?;
    let nlink = number(field(fields)?, 10)?;
    let dev = number(field(fields)?, 10)?;
    let ino = number(field(fields)?, 10)?;
    let len = number(field(fields)?, 10)?;
    let seconds = std::str::from_utf8(field(fields)?)
        .map_err(|_| bad())?
        .parse::<i64>()
        .map_err(|_| bad())?;
    Ok(Some(FileInfo {
        kind: match mode & 0o170000 {
            0o040000 => FileKind::Dir,
            0o100000 => FileKind::File,
            _ => FileKind::Other,
        },
        link,
        mode: mode & 0o7777,
        nlink,
        id: FileId {
            dev,
            ino,
            len,
            mtime_ns: seconds.saturating_mul(1_000_000_000),
        },
    }))
}

impl RemoteFs for ShellFs {
    fn kind(&self) -> &'static str {
        KIND
    }
    fn home(&self) -> &[u8] {
        &self.home
    }
    fn is_closed(&self) -> bool {
        self.transport.is_closed()
    }
    fn real_path(&self, path: &[u8]) -> io::Result<Vec<u8>> {
        let mut cmd = b"realpath -e -z -- ".to_vec();
        cmd.extend(shell_quote(&self.path(path)?));
        one_path(&self.command(&cmd)?)
    }
    fn stat(&self, path: &[u8]) -> io::Result<FileInfo> {
        let mut cmd = b"p=".to_vec();
        cmd.extend(shell_quote(&self.path(path)?));
        cmd.extend_from_slice(b"; if [ ! -e \"$p\" ] && [ ! -L \"$p\" ]; then exit 73; fi; ");
        cmd.extend_from_slice(INFO);
        let out = self.command(&cmd)?;
        let mut fields = out.strip_suffix(&[0]).ok_or_else(bad)?.split(|&b| b == 0);
        let result = info(&mut fields)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "リンク先がありません"))?;
        if fields.next().is_some() {
            return Err(bad());
        }
        Ok(result)
    }
    fn read_dir(&self, path: &[u8]) -> io::Result<Vec<DirEntry>> {
        Ok(self.list(path, false)?.1)
    }
    fn open_dir(&self, path: &[u8]) -> io::Result<(Vec<u8>, Vec<DirEntry>)> {
        let (real, entries) = self.list(path, true)?;
        Ok((real.ok_or_else(bad)?, entries))
    }
    fn stat_many(&self, paths: &[Vec<u8>]) -> io::Result<Vec<Option<FileInfo>>> {
        // `stat` leaves out what it cannot read and goes on. If it failed because it
        // does not know --printf, the second one fails too. Its output is dropped: the
        // `stat` of uutils (Ubuntu 25.10 and later) prints its default text for an empty
        // format.
        let command = format!(
            "stat --printf='%n\\0%f\\0' -- \"$@\" 2>/dev/null || stat --printf=x -- / >/dev/null || exit 74; \
             printf '\\0'; stat -L --printf='{STAT_FIELDS}' -- \"$@\" 2>/dev/null; exit 0"
        );
        let mut found = HashMap::new();
        self.batches(paths, command.as_bytes(), |out| {
            let mut fields = out.strip_suffix(&[0]).ok_or_else(bad)?.split(|&b| b == 0);
            let mut links = HashSet::new();
            loop {
                let path = field(&mut fields)?;
                if path.is_empty() {
                    break;
                }
                if number(field(&mut fields)?, 16)? & 0o170000 == 0o120000 {
                    links.insert(path);
                }
            }
            while let Some(path) = fields.next() {
                let info = stat_info(&mut fields, links.contains(path))?;
                found.insert(path.to_vec(), info);
            }
            Ok(())
        })?;
        paths
            .iter()
            .map(|p| Ok(found.get(&self.path(p)?).cloned()))
            .collect()
    }
    fn make_dirs(&self, paths: &[Vec<u8>]) -> io::Result<()> {
        self.batches(paths, b"mkdir -- \"$@\"", |_| Ok(()))
    }
    fn make_dir(&self, path: &[u8]) -> io::Result<()> {
        let mut cmd = b"mkdir -- ".to_vec();
        cmd.extend(shell_quote(&self.path(path)?));
        self.command(&cmd).map(|_| ())
    }
    fn rename(&self, from: &[u8], to: &[u8]) -> io::Result<()> {
        let from = shell_quote(&self.path(from)?);
        let to = shell_quote(&self.path(to)?);
        let mut cmd = b"if [ -e ".to_vec();
        cmd.extend(&to);
        cmd.extend_from_slice(b" ] || [ -L ");
        cmd.extend(&to);
        cmd.extend_from_slice(b" ]; then exit 75; fi; mv -nT -- ");
        cmd.extend(&from);
        cmd.push(b' ');
        cmd.extend(&to);
        cmd.extend_from_slice(b" && [ ! -e ");
        cmd.extend(&from);
        cmd.extend_from_slice(b" ] && [ ! -L ");
        cmd.extend(&from);
        cmd.extend_from_slice(b" ]");
        self.command(&cmd).map(|_| ())
    }
    fn remove(&self, path: &[u8], recursive: bool) -> io::Result<()> {
        let path = self.path(path)?;
        let mut cmd = if recursive {
            b"rm -r --preserve-root=all -- ".to_vec()
        } else {
            let mut c = b"if [ -d ".to_vec();
            c.extend(shell_quote(&path));
            c.extend_from_slice(b" ] && [ ! -L ");
            c.extend(shell_quote(&path));
            c.extend_from_slice(b" ]; then rmdir -- ");
            c.extend(shell_quote(&path));
            c.extend_from_slice(b"; else rm -- ");
            c
        };
        cmd.extend(shell_quote(&path));
        if !recursive {
            cmd.extend_from_slice(b"; fi");
        }
        self.command(&cmd).map(|_| ())
    }
    fn details(&self, path: &[u8]) -> io::Result<Details> {
        let mut cmd = b"p=".to_vec();
        cmd.extend(shell_quote(&self.path(path)?));
        cmd.extend_from_slice(
            b"; if [ ! -e \"$p\" ] && [ ! -L \"$p\" ]; then exit 73; fi; \
stat --printf='%f\\0%u\\0%g\\0%U\\0%G\\0%s\\0%Y\\0%X\\0' -- \"$p\" || exit 74; \
if [ -L \"$p\" ]; then printf L; readlink -z -- \"$p\"; fi",
        );
        let out = self.command(&cmd)?;
        crate::ops::parse_stat_details(&out).ok_or_else(bad)
    }
    fn set_mode(&self, path: &[u8], mode: u32) -> io::Result<()> {
        let mut cmd = format!("chmod {:o} -- ", mode & 0o7777).into_bytes();
        cmd.extend(shell_quote(&self.path(path)?));
        self.command(&cmd).map(|_| ())
    }
    fn set_mtime(&self, path: &[u8], mtime: i64) -> io::Result<()> {
        let mut cmd = format!("touch -h -m -d @{mtime} -- ").into_bytes();
        cmd.extend(shell_quote(&self.path(path)?));
        self.command(&cmd).map(|_| ())
    }
    fn set_owner(&self, path: &[u8], owner: &Owner) -> io::Result<()> {
        let clean = |v: &Option<String>| -> io::Result<Option<String>> {
            match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => Ok(None),
                Some(s) if s.starts_with('-') || s.contains([':', '\0']) => Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("所有者・グループの名前が正しくありません: {s}"),
                )),
                Some(s) => Ok(Some(s.to_owned())),
            }
        };
        let spec = match (clean(&owner.owner)?, clean(&owner.group)?) {
            (None, None) => return Ok(()),
            (Some(o), None) => o,
            (None, Some(g)) => format!(":{g}"),
            (Some(o), Some(g)) => format!("{o}:{g}"),
        };
        let mut cmd = b"chown -h -- ".to_vec();
        cmd.extend(shell_quote(spec.as_bytes()));
        cmd.push(b' ');
        cmd.extend(shell_quote(&self.path(path)?));
        self.command(&cmd).map(|_| ())
    }
    fn symlink(&self, target: &[u8], link: &[u8]) -> io::Result<()> {
        if target.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "パスにNULを含められません",
            ));
        }
        let link = shell_quote(&self.path(link)?);
        let mut cmd = b"if [ -e ".to_vec();
        cmd.extend(&link);
        cmd.extend_from_slice(b" ] || [ -L ");
        cmd.extend(&link);
        cmd.extend_from_slice(b" ]; then exit 75; fi; ln -s -- ");
        cmd.extend(shell_quote(target));
        cmd.push(b' ');
        cmd.extend(&link);
        self.command(&cmd).map(|_| ())
    }
    fn read_link(&self, path: &[u8]) -> io::Result<Vec<u8>> {
        let mut cmd = b"readlink -z -- ".to_vec();
        cmd.extend(shell_quote(&self.path(path)?));
        let out = self.command(&cmd)?;
        out.strip_suffix(&[0]).map(<[u8]>::to_vec).ok_or_else(bad)
    }
    fn copy(&self, from: &[u8], to: &[u8]) -> io::Result<()> {
        let from = self.path(from)?;
        let to = self.path(to)?;
        if to.starts_with(&from) && to.get(from.len()) == Some(&b'/') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "フォルダをその中に複製できません",
            ));
        }
        let (from, to) = (shell_quote(&from), shell_quote(&to));
        let mut cmd = b"if [ -e ".to_vec();
        cmd.extend(&to);
        cmd.extend_from_slice(b" ] || [ -L ");
        cmd.extend(&to);
        cmd.extend_from_slice(b" ]; then exit 75; fi; cp -pPR -- ");
        cmd.extend(&from);
        cmd.push(b' ');
        cmd.extend(&to);
        self.command(&cmd).map(|_| ())
    }
    fn checksum(&self, path: &[u8], alg: HashAlg) -> io::Result<String> {
        let mut cmd = format!("{} -b -- ", alg.command()).into_bytes();
        cmd.extend(shell_quote(&self.path(path)?));
        crate::ops::parse_sum(&self.command(&cmd)?).ok_or_else(bad)
    }
    fn space(&self, path: &[u8]) -> io::Result<Space> {
        let mut cmd = b"LC_ALL=C df -Pk -- ".to_vec();
        cmd.extend(shell_quote(&self.path(path)?));
        crate::ops::parse_df(&self.command(&cmd)?).ok_or_else(bad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Exit, Process};
    use std::io::Cursor;
    struct Fake {
        commands: std::sync::Mutex<Vec<Vec<u8>>>,
    }
    impl Transport for Fake {
        fn is_closed(&self) -> bool {
            false
        }
        fn exec(&self, cmd: &[u8]) -> io::Result<Process> {
            self.commands.lock().unwrap().push(cmd.to_vec());
            let out = if cmd.starts_with(b"printf") {
                b"/home/test\x00".to_vec()
            } else if cmd.starts_with(b"realpath") {
                b"/home/test/a b\x00".to_vec()
            } else if cmd.windows(5).any(|w| w == b"find ") {
                b"a\nb\xff\x00f\x00644\x001\x001\x002\x003\x001700000000.5\x00broken link\x00l\x00777\x001\x001\x002\x003\x001700000000\x00\x00"
                    .to_vec()
            } else if cmd.starts_with(b"p=") {
                b"plain\x0081a4\x001\x001\x002\x003\x001700000000\x00".to_vec()
            } else {
                vec![]
            };
            Ok(Process::new(
                Box::new(io::sink()),
                Box::new(Cursor::new(out)),
                Box::new(|| {
                    Ok(Exit {
                        status: Some(0),
                        stderr: vec![],
                    })
                }),
            ))
        }
        fn subsystem(&self, _: &str) -> io::Result<Process> {
            panic!("SCP must not use SFTP")
        }
    }
    #[test]
    fn scp_browsing_needs_no_subsystem_and_preserves_binary_names() {
        let t = Arc::new(Fake {
            commands: Default::default(),
        });
        let fs = ShellFs::connect(t.clone()).unwrap();
        assert_eq!(fs.real_path(b"a b").unwrap(), b"/home/test/a b");
        assert_eq!(fs.stat(b"x").unwrap().len(), 3);
        let entries = fs.read_dir(b".").unwrap();
        assert_eq!(entries[0].name, b"a\nb\xff");
        let info = entries[0].info.as_ref().unwrap();
        assert_eq!((info.mode, info.len()), (0o644, 3));
        assert_eq!(info.id.mtime_ns, 1_700_000_000_000_000_000);
        assert!(entries[1].info.is_none());
        fs.make_dir(b"a'; touch bad").unwrap();
        fs.rename(b"from", b"to").unwrap();
        fs.remove(b"dir", true).unwrap();
        fs.remove(b"file", false).unwrap();
        assert!(fs.stat(b"bad\x00name").is_err());
        assert!(
            t.commands
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.ends_with(b"'/home/test/a'\\''; touch bad'"))
        );
    }

    #[test]
    fn shell_file_operations_work_with_real_gnu_tools() {
        struct RealShell {
            executable: std::path::PathBuf,
            dir: std::path::PathBuf,
        }
        impl Transport for RealShell {
            fn is_closed(&self) -> bool {
                false
            }
            fn exec(&self, command: &[u8]) -> io::Result<Process> {
                let script = format!(
                    "PATH=/usr/bin:/bin; export PATH; HOME=$(pwd); export HOME; {}",
                    String::from_utf8_lossy(command)
                );
                let output = std::process::Command::new(&self.executable)
                    .current_dir(&self.dir)
                    .args(["-c", &script])
                    .output()?;
                let exit = Exit {
                    status: output.status.code().map(|n| n as u32),
                    stderr: output.stderr,
                };
                Ok(Process::new(
                    Box::new(io::sink()),
                    Box::new(Cursor::new(output.stdout)),
                    Box::new(move || Ok(exit)),
                ))
            }
            fn subsystem(&self, _: &str) -> io::Result<Process> {
                panic!("SCP must not use SFTP")
            }
        }
        let executable = if cfg!(windows) {
            std::path::PathBuf::from("C:/Program Files/Git/usr/bin/sh.exe")
        } else {
            std::path::PathBuf::from("/bin/sh")
        };
        if !executable.is_file() {
            eprintln!("GNUシェル環境がないため実コマンド試験は省略");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let t = Arc::new(RealShell {
            executable,
            dir: dir.path().to_owned(),
        });
        let fs = Arc::new(ShellFs::connect(t.clone()).unwrap());
        let name = "a b'日本語.txt";
        std::fs::write(dir.path().join(name), b"binary\x00\xff").unwrap();
        std::fs::write(dir.path().join(".hidden"), b"hidden").unwrap();
        let items = fs.read_dir(b".").unwrap();
        assert_eq!(items.len(), 2);
        // まとめて読む一覧・情報は、1 件ずつ読むものと同じ
        for i in &items {
            assert_eq!(i.info.as_ref(), Some(&fs.stat(&i.name).unwrap()));
        }
        let names: Vec<Vec<u8>> = [name.as_bytes(), b"absent", b".hidden", b".", b"-n"]
            .iter()
            .map(|n| n.to_vec())
            .collect();
        let infos = fs.stat_many(&names).unwrap();
        for (n, i) in names.iter().zip(&infos) {
            assert_eq!(i.as_ref(), fs.stat(n).ok().as_ref(), "{n:?}");
        }
        assert!(infos[1].is_none() && infos[4].is_none());
        assert!(fs.stat_many(&[]).unwrap().is_empty());
        let (real, opened) = fs.open_dir(b".").unwrap();
        assert_eq!(real, fs.real_path(b".").unwrap());
        assert_eq!(opened, items);
        assert_eq!(fs.list_each(&real).unwrap(), items);
        assert!(fs.open_dir(b"absent").is_err());
        let custom = crate::listing::CommandListFs::new(
            fs.clone(),
            t.clone(),
            crate::listing::ListCommand::from_settings(Some("ls -1A"), None)
                .unwrap()
                .unwrap(),
        );
        assert_eq!(custom.read_dir(b".").unwrap().len(), 2);
        // Git Bash では、同じフォルダを /tmp と /c/Users/… のどちらでも表すことがある
        let (path, opened) = custom.open_dir(b".").unwrap();
        assert_eq!(opened, items);
        assert_eq!(
            fs.stat(&path).unwrap().id.ino,
            fs.stat(&real).unwrap().id.ino
        );
        let long = crate::listing::CommandListFs::new(
            fs.clone(),
            t.clone(),
            crate::listing::ListCommand::from_settings(Some("LC_ALL=C ls -la"), Some("ls"))
                .unwrap()
                .unwrap(),
        );
        let entries = long.read_dir(b".").unwrap();
        assert_eq!(entries.len(), 2);
        assert!(
            entries
                .iter()
                .any(|entry| entry.name == name.as_bytes()
                    && entry.info.as_ref().unwrap().len() == 8)
        );

        let subset = crate::listing::CommandListFs::new(
            fs.clone(),
            t.clone(),
            crate::listing::ListCommand::from_settings(Some("printf '%s\\0' .hidden"), Some("nul"))
                .unwrap()
                .unwrap(),
        );
        assert_eq!(subset.read_dir(b".").unwrap()[0].name, b".hidden");
        let nested = "nested '日本語";
        std::fs::create_dir(dir.path().join(nested)).unwrap();
        std::fs::write(dir.path().join(nested).join("space file"), b"nested").unwrap();
        assert_eq!(
            custom.read_dir(nested.as_bytes()).unwrap()[0]
                .info
                .as_ref()
                .unwrap()
                .len(),
            6
        );
        fs.remove(nested.as_bytes(), true).unwrap();
        assert_eq!(fs.stat(name.as_bytes()).unwrap().len(), 8);
        assert!(
            fs.real_path(name.as_bytes())
                .unwrap()
                .ends_with(name.as_bytes())
        );
        assert!(
            fs.stat(b"absent")
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        );
        {
            let dyn_fs: &dyn RemoteFs = fs.as_ref();
            let dirs: Vec<Vec<u8>> = [&b"n 'x"[..], b"n 'x/sub", b"n 'x/sub/deep"]
                .iter()
                .map(|d| d.to_vec())
                .collect();
            dyn_fs.ensure_dirs(&dirs[..1]).unwrap();
            dyn_fs.ensure_dirs(&dirs).unwrap();
            assert!(dir.path().join("n 'x/sub/deep").is_dir());
            assert!(
                dyn_fs
                    .ensure_dirs(&[name.as_bytes().to_vec()])
                    .is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists)
            );
            fs.remove(b"n 'x", true).unwrap();
        }
        fs.make_dir(b"folder").unwrap();
        fs.rename(name.as_bytes(), b"folder/renamed").unwrap();
        assert!(dir.path().join("folder/renamed").is_file());
        assert!(
            fs.rename(b".hidden", b"folder/renamed")
                .is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists)
        );
        assert_eq!(
            std::fs::read(dir.path().join("folder/renamed")).unwrap(),
            b"binary\x00\xff"
        );
        fs.remove(b"folder", true).unwrap();
        fs.remove(b".hidden", false).unwrap();
        assert!(fs.read_dir(b".").unwrap().is_empty());
    }
    /// 多くの名前は、引数の長さの上限に収まるよう分けて尋ねる。
    #[test]
    fn many_paths_are_split_into_batches() {
        let t = Arc::new(Fake {
            commands: Default::default(),
        });
        let fs = ShellFs::connect(t.clone()).unwrap();
        let paths: Vec<Vec<u8>> = (0..3000)
            .map(|i| format!("/d/it's a long file name {i}").into_bytes())
            .collect();
        fs.make_dirs(&paths).unwrap();
        let commands = t.commands.lock().unwrap();
        assert!((3..20).contains(&commands.len()), "{}", commands.len());
        assert!(commands.iter().all(|c| shell_quote(c).len() < 100 << 10));
    }

    #[cfg(unix)]
    #[test]
    fn links_are_listed_with_their_targets() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("file"), b"abc").unwrap();
        std::fs::create_dir(d.join("sub")).unwrap();
        for (target, link) in [
            ("file", "to file"),
            ("sub", "to sub"),
            (".", "to here"),
            ("nowhere", "broken"),
            ("loop", "loop"),
        ] {
            symlink(target, d.join(link)).unwrap();
        }
        let t = Arc::new(crate::local::LocalTransport::new());
        let fs = ShellFs::connect(t).unwrap();
        let p = d.as_os_str().as_bytes();
        let entries = fs.read_dir(p).unwrap();
        assert_eq!(entries.len(), 7);
        assert_eq!(entries, fs.list_each(p).unwrap());
        let paths: Vec<Vec<u8>> = entries
            .iter()
            .map(|e| crate::join_remote(p, &e.name))
            .collect();
        let infos: Vec<_> = entries.iter().map(|e| e.info.clone()).collect();
        assert_eq!(fs.stat_many(&paths).unwrap(), infos);
        let get = |n: &[u8]| &entries.iter().find(|e| e.name == n).unwrap().info;
        assert!(get(b"broken").is_none() && get(b"loop").is_none());
        assert!(
            get(b"to here")
                .as_ref()
                .is_some_and(|i| i.link && i.is_dir())
        );
        // フォルダへのリンクも開ける
        let (real, inside) = fs.open_dir(&crate::join_remote(p, b"to sub")).unwrap();
        assert!(real.ends_with(b"/sub") && inside.is_empty());
    }
}

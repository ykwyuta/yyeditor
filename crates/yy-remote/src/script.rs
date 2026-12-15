//! スクリプト（WinSCP の `winscp.com /script` に当たるもの）。1 行に 1 つのコマンドを書く。
//!
//! ```text
//! open sftp://yamada@build01/home/yamada     # scp://… なら SCP、接続名・ユーザー@ホストも可
//! option batch abort                          # 失敗したら止める（既定）。continue なら続ける
//! cd src
//! lcd C:\work
//! put -neweronly *.txt                        # 手元の lcd のフォルダ → 接続先の cd のフォルダ
//! get -delete "log file.txt" logs\           # 受け取ったら接続先から消す
//! synchronize remote -delete -filemask="*|.git/" C:\work /home/yamada/src
//! chmod 644 *.txt
//! call make -C /home/yamada/src               # 接続先でコマンドを実行して出力を表示
//! exit
//! ```
//!
//! コマンド: `open` `close` `exit` `echo` `option` `pwd` `cd` `ls` `lpwd` `lcd` `lls` `get` `put` `rm`
//! `rmdir` `mkdir` `mv` `cp` `chmod` `chown` `ln` `stat` `checksum` `call` `find` `synchronize`。
//! 引数は空白で区切り、空白を含むものは `"` で囲む（`""` で `"` 1 文字）。`#` で始まる行は注釈。
//! 名前の最後の部分に `*`・`?` があれば、その名前に合うもの（[`FileMask`]）すべてを対象にする。
//!
//! 接続は [`Opener`]（実際の SSH・テストでは手元のシェル）で作る。転送はレジュームできる転送
//! （[`crate::xfer`]）で 1 件ずつ最後まで行う。失敗したら終了コードは 1。

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::filemask::{Candidate, FileMask};
use crate::ops::{HashAlg, ModeChange};
use crate::sync::{Action, Direction as SyncDirection, SyncOptions};
use crate::uri::Target;
use crate::xfer::{self, Protocol, State};
use crate::{RemoteFs, RemoteUri, Transport};

/// 開いた接続。
pub struct Conn {
    /// `open` に渡したもの（再接続にも使う）
    pub spec: String,
    pub target: Target,
    pub transport: Arc<dyn Transport>,
    pub fs: Arc<dyn RemoteFs>,
    pub protocol: Protocol,
    /// 最初に開くフォルダ（`sftp://host/path` のパス。なければホーム）
    pub initial_dir: Option<Vec<u8>>,
    /// 接続先ごとの転送の調整（`None` ならスクリプトの既定）
    pub tuning: Option<crate::policy::Tuning>,
}

/// `open` の相手に接続するもの。
pub trait Opener: Sync {
    fn open(&self, spec: &str) -> io::Result<Conn>;
}

/// 1 行を読んだ結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Exit(i32),
}

/// コマンドの行を引数に分ける（`"` で囲む。`""` は `"`）。
pub fn split_args(line: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut has = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cur.push('"');
            }
            '"' => {
                quoted = !quoted;
                has = true;
            }
            c if c.is_whitespace() && !quoted => {
                if has || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => cur.push(c),
        }
    }
    if quoted {
        return Err("\" が閉じていません".into());
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

fn err(msg: impl Into<String>) -> io::Error {
    io::Error::other(msg.into())
}

fn has_wildcard(s: &str) -> bool {
    s.contains(['*', '?', '['])
}

/// `-name` や `-name=value` の指定と、残りの引数に分ける（WinSCP と同じく、どこにあっても指定）。
fn options(args: &[String]) -> (Vec<(String, Option<String>)>, Vec<String>) {
    let mut opts = Vec::new();
    let mut rest = Vec::new();
    for a in args {
        if let Some(o) = a.strip_prefix('-').filter(|o| !o.is_empty()) {
            match o.split_once('=') {
                Some((k, v)) => opts.push((k.to_lowercase(), Some(v.to_owned()))),
                None => opts.push((o.to_lowercase(), None)),
            }
        } else {
            rest.push(a.clone());
        }
    }
    (opts, rest)
}

fn flag(opts: &[(String, Option<String>)], name: &str) -> bool {
    opts.iter().any(|(k, _)| k == name)
}

fn value<'a>(opts: &'a [(String, Option<String>)], name: &str) -> Option<&'a str> {
    opts.iter()
        .find(|(k, _)| k == name)
        .and_then(|(_, v)| v.as_deref())
}

/// スクリプトを動かすもの。
pub struct Script<'a> {
    opener: &'a dyn Opener,
    out: &'a mut dyn Write,
    conn: Option<Conn>,
    /// 接続先の今のフォルダ
    cwd: Vec<u8>,
    /// 手元の今のフォルダ
    lcwd: PathBuf,
    /// 失敗しても続ける（`option batch continue`）
    keep_going: bool,
    /// 失敗があった
    failed: bool,
    /// 対話（失敗しても次の行を待つ）
    interactive: bool,
    /// SCP のアップロードで 1 回に送る量
    pub scp_chunk: u64,
    /// 速度の上限（バイト/秒。0 なら制限しない。接続先の設定がなければこれ）
    pub speed_limit: u64,
    /// `option speed` で決めた速度の上限（接続先の設定より優先）
    speed_override: Option<u64>,
}

impl<'a> Script<'a> {
    pub fn new(opener: &'a dyn Opener, out: &'a mut dyn Write) -> Script<'a> {
        Script {
            opener,
            out,
            conn: None,
            cwd: Vec::new(),
            lcwd: std::env::current_dir().unwrap_or_default(),
            keep_going: false,
            failed: false,
            interactive: false,
            scp_chunk: 32 << 20,
            speed_limit: 0,
            speed_override: None,
        }
    }

    /// 対話にする（失敗しても止めない。終了コードには残す）。
    pub fn set_interactive(&mut self, on: bool) {
        self.interactive = on;
    }

    /// 手元の今のフォルダを決める。
    pub fn set_local_dir(&mut self, dir: PathBuf) {
        self.lcwd = dir;
    }

    fn say(&mut self, s: &str) {
        let _ = writeln!(self.out, "{s}");
    }

    /// 行を順に動かし、終了コードを返す（失敗があれば 1）。
    pub fn run_lines<I: IntoIterator<Item = String>>(&mut self, lines: I) -> i32 {
        for line in lines {
            if let Flow::Exit(code) = self.run_line(&line) {
                return code;
            }
        }
        i32::from(self.failed)
    }

    /// 1 行を動かす。
    pub fn run_line(&mut self, line: &str) -> Flow {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            return Flow::Continue;
        }
        let args = match split_args(t) {
            Ok(a) => a,
            Err(e) => return self.fail(&format!("{t}: {e}")),
        };
        let (cmd, rest) = args.split_first().expect("空でない");
        match self.command(&cmd.to_lowercase(), rest) {
            Ok(Some(code)) => Flow::Exit(if self.failed { code.max(1) } else { code }),
            Ok(None) => Flow::Continue,
            Err(e) => self.fail(&format!("{t}: {e}")),
        }
    }

    fn fail(&mut self, msg: &str) -> Flow {
        self.failed = true;
        let _ = writeln!(self.out, "エラー: {msg}");
        if self.keep_going || self.interactive {
            Flow::Continue
        } else {
            Flow::Exit(1)
        }
    }

    fn conn(&self) -> io::Result<&Conn> {
        self.conn
            .as_ref()
            .ok_or_else(|| err("接続していません（open で接続してください）"))
    }

    fn fs(&self) -> io::Result<Arc<dyn RemoteFs>> {
        Ok(self.conn()?.fs.clone())
    }

    /// 接続先のパス（相対なら今のフォルダから）。
    fn remote_path(&self, p: &str) -> Vec<u8> {
        if p.starts_with('/') {
            p.as_bytes().to_vec()
        } else if p == "~" || p.starts_with("~/") {
            self.conn
                .as_ref()
                .map(|c| c.fs.expand_home(p.as_bytes()))
                .unwrap_or_else(|| p.as_bytes().to_vec())
        } else {
            crate::join_remote(&self.cwd, p.as_bytes())
        }
    }

    fn local_path(&self, p: &str) -> PathBuf {
        let path = Path::new(p);
        if path.is_absolute() {
            path.to_owned()
        } else {
            self.lcwd.join(path)
        }
    }

    /// 接続先の名前（最後の部分に `*`・`?` があれば合うものすべて）。フルパスと、名前・フォルダか。
    fn remote_matches(&self, p: &str) -> io::Result<Vec<(Vec<u8>, bool)>> {
        let fs = self.fs()?;
        let full = self.remote_path(p);
        let (dir, name) = split_remote(&full);
        let name_s = String::from_utf8_lossy(name).into_owned();
        if !has_wildcard(&name_s) {
            let a = fs.stat(&full)?;
            return Ok(vec![(full, a.is_dir())]);
        }
        let mask = FileMask::parse(&name_s).map_err(|e| err(e.to_string()))?;
        let mut out = Vec::new();
        for e in fs.read_dir(dir)? {
            let n = String::from_utf8_lossy(&e.name).into_owned();
            let is_dir = e.info.as_ref().is_some_and(|i| i.is_dir());
            let c = Candidate {
                name: &n,
                is_dir: false,
                ..Default::default()
            };
            // 名前のマスクはファイルにもフォルダにも当てる
            if mask.matches(&c) {
                out.push((crate::join_remote(dir, &e.name), is_dir));
            }
        }
        if out.is_empty() {
            return Err(err(format!("{p} に合うものがありません")));
        }
        Ok(out)
    }

    /// 手元の名前（最後の部分に `*`・`?` があれば合うものすべて）。
    fn local_matches(&self, p: &str) -> io::Result<Vec<PathBuf>> {
        let full = self.local_path(p);
        let name = full
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !has_wildcard(&name) {
            std::fs::metadata(&full)?;
            return Ok(vec![full]);
        }
        let dir = full.parent().unwrap_or(Path::new(".")).to_owned();
        let mask = FileMask::parse(&name).map_err(|e| err(e.to_string()))?;
        let mut out: Vec<PathBuf> = std::fs::read_dir(&dir)?
            .flatten()
            .filter(|e| {
                mask.matches(&Candidate {
                    name: &e.file_name().to_string_lossy(),
                    ..Default::default()
                })
            })
            .map(|e| e.path())
            .collect();
        out.sort();
        if out.is_empty() {
            return Err(err(format!("{p} に合うものがありません")));
        }
        Ok(out)
    }

    fn command(&mut self, cmd: &str, args: &[String]) -> io::Result<Option<i32>> {
        match cmd {
            "exit" | "bye" => {
                self.conn = None;
                return Ok(Some(i32::from(self.failed)));
            }
            "echo" => self.say(&args.join(" ")),
            "option" => self.option(args)?,
            "open" => self.open(args)?,
            "close" => {
                let c = self.conn.take().ok_or_else(|| err("接続していません"))?;
                self.say(&format!("{} を切断しました", c.target));
            }
            "pwd" => {
                self.conn()?;
                let s = crate::display(&self.cwd);
                self.say(&s);
            }
            "lpwd" => {
                let s = self.lcwd.display().to_string();
                self.say(&s);
            }
            "cd" => {
                let fs = self.fs()?;
                let p = match args.first() {
                    Some(p) => self.remote_path(p),
                    None => fs.home().to_vec(),
                };
                let real = fs.real_path(&p)?;
                if !fs.stat(&real)?.is_dir() {
                    return Err(err(format!(
                        "{} はフォルダではありません",
                        crate::display(&real)
                    )));
                }
                self.cwd = real;
                let s = crate::display(&self.cwd);
                self.say(&s);
            }
            "lcd" => {
                let p = self.local_path(
                    args.first()
                        .ok_or_else(|| err("フォルダを指定してください"))?,
                );
                if !p.is_dir() {
                    return Err(err(format!("{} はフォルダではありません", p.display())));
                }
                self.lcwd = std::fs::canonicalize(&p).unwrap_or(p);
                let s = self.lcwd.display().to_string();
                self.say(&s);
            }
            "ls" | "dir" => self.ls(args)?,
            "lls" => {
                let dir = args
                    .first()
                    .map_or(self.lcwd.clone(), |p| self.local_path(p));
                let mut names: Vec<String> = std::fs::read_dir(&dir)?
                    .flatten()
                    .map(|e| {
                        let d = e.file_type().is_ok_and(|t| t.is_dir());
                        format!(
                            "{}{}",
                            e.file_name().to_string_lossy(),
                            if d { "/" } else { "" }
                        )
                    })
                    .collect();
                names.sort();
                for n in names {
                    self.say(&n);
                }
            }
            "get" => self.get(args)?,
            "put" => self.put(args)?,
            "rm" | "rmdir" => {
                let fs = self.fs()?;
                if args.is_empty() {
                    return Err(err("消すものを指定してください"));
                }
                for a in args {
                    for (p, is_dir) in self.remote_matches(a)? {
                        if cmd == "rmdir" && !is_dir {
                            return Err(err(format!(
                                "{} はフォルダではありません",
                                crate::display(&p)
                            )));
                        }
                        fs.remove(&p, is_dir)?;
                        self.say(&format!("消しました: {}", crate::display(&p)));
                    }
                }
            }
            "mkdir" => {
                let fs = self.fs()?;
                for a in args {
                    let p = self.remote_path(a);
                    fs.make_dir(&p)?;
                }
            }
            "mv" | "cp" => {
                let fs = self.fs()?;
                let [srcs @ .., to] = args else {
                    return Err(err("元と先を指定してください"));
                };
                if srcs.is_empty() {
                    return Err(err("元と先を指定してください"));
                }
                let to_p = self.remote_path(to);
                let into_dir = to.ends_with('/') || fs.stat(&to_p).is_ok_and(|a| a.is_dir());
                let mut items = Vec::new();
                for s in srcs {
                    items.extend(self.remote_matches(s)?);
                }
                if items.len() > 1 && !into_dir {
                    return Err(err("複数のものは、フォルダ（末尾に /）へ移します"));
                }
                for (p, _) in items {
                    let dest = if into_dir {
                        crate::join_remote(&to_p, split_remote(&p).1)
                    } else {
                        to_p.clone()
                    };
                    if cmd == "mv" {
                        fs.rename(&p, &dest)?;
                    } else {
                        fs.copy(&p, &dest)?;
                    }
                }
            }
            "chmod" => {
                let fs = self.fs()?;
                let (opts, rest) = options(args);
                let [mode, paths @ ..] = rest.as_slice() else {
                    return Err(err("権限と対象を指定してください"));
                };
                let mode = crate::ops::parse_mode(mode)
                    .ok_or_else(|| err(format!("権限（{mode}）を読めません")))?;
                if paths.is_empty() {
                    return Err(err("対象を指定してください"));
                }
                let change = ModeChange {
                    mode,
                    recursive: flag(&opts, "r") || flag(&opts, "recursive"),
                    files_without_x: false,
                };
                for a in paths {
                    for (p, _) in self.remote_matches(a)? {
                        fs.change_mode(&p, change)?;
                    }
                }
            }
            "chown" | "chgrp" => {
                let fs = self.fs()?;
                let [who, paths @ ..] = args else {
                    return Err(err("所有者と対象を指定してください"));
                };
                let owner = if cmd == "chgrp" {
                    crate::ops::Owner {
                        owner: None,
                        group: Some(who.clone()),
                    }
                } else {
                    crate::ops::parse_owner(who)
                };
                for a in paths {
                    for (p, _) in self.remote_matches(a)? {
                        fs.set_owner(&p, &owner)?;
                    }
                }
            }
            "ln" | "symlink" => {
                let fs = self.fs()?;
                let (_, rest) = options(args);
                let [target, link] = rest.as_slice() else {
                    return Err(err("指す先とリンクの名前を指定してください"));
                };
                fs.symlink(target.as_bytes(), &self.remote_path(link))?;
            }
            "stat" => {
                let fs = self.fs()?;
                for a in args {
                    let p = self.remote_path(a);
                    let d = fs.details(&p)?;
                    let attrs = crate::sftp::Attrs {
                        permissions: Some(d.mode),
                        ..Default::default()
                    };
                    let mut line = format!(
                        "{} {} {} {} {} {}",
                        attrs.mode_string(),
                        if d.owner.is_empty() {
                            d.uid.map(|u| u.to_string()).unwrap_or_default()
                        } else {
                            d.owner.clone()
                        },
                        if d.group.is_empty() {
                            d.gid.map(|g| g.to_string()).unwrap_or_default()
                        } else {
                            d.group.clone()
                        },
                        d.size,
                        d.mtime.unwrap_or(0),
                        crate::display(&p)
                    );
                    if let Some(t) = &d.link_target {
                        line.push_str(&format!(" -> {}", crate::display(t)));
                    }
                    self.say(&line);
                }
            }
            "checksum" => {
                let fs = self.fs()?;
                let [alg, paths @ ..] = args else {
                    return Err(err("方式（sha256・sha1・md5）と対象を指定してください"));
                };
                let alg = match alg.to_lowercase().replace('-', "").as_str() {
                    "sha256" => HashAlg::Sha256,
                    "sha1" => HashAlg::Sha1,
                    "md5" => HashAlg::Md5,
                    other => return Err(err(format!("方式（{other}）は使えません"))),
                };
                for a in paths {
                    for (p, is_dir) in self.remote_matches(a)? {
                        if is_dir {
                            continue;
                        }
                        let h = fs.checksum(&p, alg)?;
                        self.say(&format!("{h}  {}", crate::display(split_remote(&p).1)));
                    }
                }
            }
            "call" => {
                let c = self.conn()?;
                let mut cmdline = b"cd ".to_vec();
                cmdline.extend(crate::shell_quote(&self.cwd));
                cmdline.extend_from_slice(b" && ");
                cmdline.extend_from_slice(args.join(" ").as_bytes());
                let o = crate::run(c.transport.as_ref(), &cmdline, b"")?;
                let _ = self.out.write_all(&o.stdout);
                let _ = self.out.write_all(&o.stderr);
                if !o.success() {
                    return Err(err(format!("コマンドが失敗しました（{}）", o.message())));
                }
            }
            "find" => {
                let fs = self.fs()?;
                let [mask, dir @ ..] = args else {
                    return Err(err("マスクを指定してください（find *.log [フォルダ]）"));
                };
                let mask = FileMask::parse(mask).map_err(|e| err(e.to_string()))?;
                let root = dir
                    .first()
                    .map_or(self.cwd.clone(), |d| self.remote_path(d));
                let cancel = AtomicBool::new(false);
                let r =
                    crate::find::find(fs.as_ref(), &root, &mask, 100_000, &cancel, &mut |_| {})?;
                for f in &r.found {
                    let line = format!(
                        "{}{}",
                        crate::display(&f.path),
                        if f.is_dir { "/" } else { "" }
                    );
                    self.say(&line);
                }
                for (d, why) in &r.skipped {
                    let line = format!("読めませんでした: {}（{why}）", crate::display(d));
                    self.say(&line);
                }
                self.say(&format!("{} 件", r.found.len()));
            }
            "synchronize" | "sync" => self.synchronize(args)?,
            "keepuptodate" => {
                return Err(err(
                    "keepuptodate はスクリプトでは使えません（yysftp の画面を使ってください）",
                ));
            }
            other => return Err(err(format!("コマンド（{other}）を知りません"))),
        }
        Ok(None)
    }

    fn option(&mut self, args: &[String]) -> io::Result<()> {
        let [name, value @ ..] = args else {
            self.say(&format!(
                "batch {}",
                if self.keep_going { "continue" } else { "abort" }
            ));
            return Ok(());
        };
        let v = value.first().map(|s| s.to_lowercase()).unwrap_or_default();
        match name.to_lowercase().as_str() {
            "batch" => match v.as_str() {
                "continue" => self.keep_going = true,
                "abort" | "on" | "off" => self.keep_going = false,
                _ => return Err(err("option batch は abort か continue です")),
            },
            // 速度の上限（KiB/秒。0・unlimited なら制限しない）
            "speed" => {
                self.speed_override = Some(match v.as_str() {
                    "" | "0" | "unlimited" => 0,
                    n => n
                        .parse::<u64>()
                        .map_err(|_| err("option speed は KiB/秒の数か unlimited です"))?
                        .saturating_mul(1024),
                });
            }
            // 確かめる問い合わせはスクリプトでは出さない
            "confirm" | "echo" | "failonnomatch" | "reconnecttime" => {}
            other => return Err(err(format!("option {other} は使えません"))),
        }
        Ok(())
    }

    fn open(&mut self, args: &[String]) -> io::Result<()> {
        let (_, rest) = options(args);
        let spec = rest
            .first()
            .ok_or_else(|| err("接続先を指定してください"))?;
        self.conn = None;
        let c = self.opener.open(spec)?;
        let dir = match &c.initial_dir {
            Some(d) if !d.is_empty() => c.fs.real_path(d)?,
            _ => c.fs.home().to_vec(),
        };
        self.say(&format!(
            "{} に接続しました（{}）: {}",
            c.target,
            c.protocol.name(),
            crate::display(&dir)
        ));
        self.cwd = dir;
        self.conn = Some(c);
        Ok(())
    }

    fn ls(&mut self, args: &[String]) -> io::Result<()> {
        let fs = self.fs()?;
        let (dir, mask) = match args.first() {
            None => (self.cwd.clone(), None),
            Some(a) => {
                let full = self.remote_path(a);
                let (d, n) = split_remote(&full);
                let n = String::from_utf8_lossy(n).into_owned();
                if has_wildcard(&n) {
                    (
                        d.to_vec(),
                        Some(FileMask::parse(&n).map_err(|e| err(e.to_string()))?),
                    )
                } else {
                    (full, None)
                }
            }
        };
        let mut entries = fs.entries(&dir)?;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        for e in entries {
            let name = crate::display(&e.name);
            if let Some(m) = &mask
                && !m.matches(&Candidate {
                    name: &name,
                    ..Default::default()
                })
            {
                continue;
            }
            let line = format!(
                "{} {:>12} {:>10} {}{}",
                e.attrs.mode_string(),
                e.attrs.size.unwrap_or(0),
                e.attrs.mtime.unwrap_or(0),
                name,
                if e.attrs.is_dir() { "/" } else { "" }
            );
            self.say(&line);
        }
        Ok(())
    }

    /// 1 件を最後まで転送する（切れたら接続し直して続ける）。
    fn transfer(&mut self, mut job: xfer::Job) -> io::Result<()> {
        let c = self.conn()?;
        let opener = self.opener;
        let spec = c.spec.clone();
        let first = c.transport.clone();
        let log = crate::log::TransferLog::new(None, String::new);
        let connect =
            move |_: &crate::log::TransferLog, attempt: u64| -> io::Result<Arc<dyn Transport>> {
                if attempt == 0 && !first.is_closed() {
                    return Ok(first.clone());
                }
                Ok(opener.open(&spec)?.transport)
            };
        let cancel = AtomicBool::new(false);
        let mut progress = |_: &xfer::Job| {};
        let tuning = c.tuning;
        let mut cx = xfer::Context {
            connect: &connect,
            log: &log,
            journal: None,
            cancel: &cancel,
            progress: &mut progress,
            retry: xfer::Retry {
                attempts: tuning.map_or(xfer::Retry::default().attempts, |t| t.retries),
                ..xfer::Retry::default()
            },
            scp_chunk: tuning.map_or(self.scp_chunk, |t| t.scp_chunk),
            transport: Some(c.transport.clone()),
            hasher: None,
            speed_limit: self
                .speed_override
                .or(tuning.map(|t| t.speed_limit))
                .unwrap_or(self.speed_limit),
        };
        xfer::run(&mut job, &mut cx);
        match job.state {
            State::Done => {
                let label = job.label();
                self.say(&format!("{label}（{}）", xfer::human(job.size)));
                Ok(())
            }
            _ => Err(err(format!("{}: {}", job.label(), job.message))),
        }
    }

    fn uri(&self, path: &[u8]) -> io::Result<RemoteUri> {
        let t = &self.conn()?.target;
        Ok(RemoteUri {
            user: t.user.clone(),
            host: t.host.clone(),
            port: t.port,
            path: path.to_vec(),
        })
    }

    fn get(&mut self, args: &[String]) -> io::Result<()> {
        let (opts, rest) = options(args);
        let delete = flag(&opts, "delete");
        let newer_only = flag(&opts, "neweronly");
        let (srcs, dest) = match rest.as_slice() {
            [] => return Err(err("受け取るものを指定してください")),
            [one] => (vec![one.clone()], None),
            [srcs @ .., d] => (srcs.to_vec(), Some(d.clone())),
        };
        let mut items = Vec::new();
        for s in &srcs {
            items.extend(self.remote_matches(s)?);
        }
        let (dest_dir, rename) = match &dest {
            None => (self.lcwd.clone(), None),
            Some(d) => {
                let p = self.local_path(d);
                if d.ends_with(['/', '\\']) || p.is_dir() {
                    (p, None)
                } else if items.len() == 1 {
                    (
                        p.parent().map(Path::to_owned).unwrap_or_default(),
                        p.file_name().map(|n| n.to_string_lossy().into_owned()),
                    )
                } else {
                    return Err(err("複数のものは、フォルダ（末尾に \\）へ受け取ります"));
                }
            }
        };
        std::fs::create_dir_all(&dest_dir)?;
        let fs = self.fs()?;
        for (p, is_dir) in items {
            let name = rename
                .clone()
                .unwrap_or_else(|| crate::display(split_remote(&p).1));
            self.get_one(fs.as_ref(), &p, is_dir, &dest_dir.join(&name), newer_only)?;
            if delete {
                fs.remove(&p, is_dir)?;
            }
        }
        Ok(())
    }

    fn get_one(
        &mut self,
        fs: &dyn RemoteFs,
        remote: &[u8],
        is_dir: bool,
        local: &Path,
        newer_only: bool,
    ) -> io::Result<()> {
        if is_dir {
            std::fs::create_dir_all(local)?;
            for e in fs.read_dir(remote)? {
                let Some(info) = e.info else { continue };
                if info.link && info.is_dir() {
                    continue;
                }
                let name = crate::display(&e.name);
                self.get_one(
                    fs,
                    &crate::join_remote(remote, &e.name),
                    info.is_dir(),
                    &local.join(name),
                    newer_only,
                )?;
            }
            return Ok(());
        }
        let info = fs.stat(remote)?;
        let mtime = u64::try_from(info.id.mtime_ns.div_euclid(1_000_000_000)).unwrap_or(0);
        let exists = local.exists();
        if newer_only
            && let Ok(m) = std::fs::metadata(local)
            && xfer::mtime_of(&m) >= mtime
        {
            return Ok(());
        }
        let protocol = self.conn()?.protocol;
        let job = xfer::download_job(
            0,
            protocol,
            self.uri(remote)?,
            info.len(),
            mtime,
            local,
            exists,
        );
        self.transfer(job)
    }

    fn put(&mut self, args: &[String]) -> io::Result<()> {
        let (opts, rest) = options(args);
        let delete = flag(&opts, "delete");
        let newer_only = flag(&opts, "neweronly");
        let (srcs, dest) = match rest.as_slice() {
            [] => return Err(err("送るものを指定してください")),
            [one] => (vec![one.clone()], None),
            [srcs @ .., d] => (srcs.to_vec(), Some(d.clone())),
        };
        let mut items = Vec::new();
        for s in &srcs {
            items.extend(self.local_matches(s)?);
        }
        let fs = self.fs()?;
        let (dest_dir, rename) = match &dest {
            None => (self.cwd.clone(), None),
            Some(d) => {
                let p = self.remote_path(d);
                if d.ends_with('/') || fs.stat(&p).is_ok_and(|a| a.is_dir()) {
                    (p, None)
                } else if items.len() == 1 {
                    let (dir, name) = split_remote(&p);
                    (dir.to_vec(), Some(name.to_vec()))
                } else {
                    return Err(err("複数のものは、フォルダ（末尾に /）へ送ります"));
                }
            }
        };
        for p in items {
            let name = rename.clone().unwrap_or_else(|| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned().into_bytes())
                    .unwrap_or_default()
            });
            self.put_one(
                fs.as_ref(),
                &p,
                &crate::join_remote(&dest_dir, &name),
                newer_only,
            )?;
            if delete {
                if p.is_dir() {
                    std::fs::remove_dir_all(&p)?;
                } else {
                    std::fs::remove_file(&p)?;
                }
            }
        }
        Ok(())
    }

    fn put_one(
        &mut self,
        fs: &dyn RemoteFs,
        local: &Path,
        remote: &[u8],
        newer_only: bool,
    ) -> io::Result<()> {
        let m = std::fs::metadata(local)?;
        if m.is_dir() {
            match fs.try_stat(remote)? {
                Some(a) if a.is_dir() => {}
                Some(_) => {
                    return Err(err(format!(
                        "{} はフォルダではありません",
                        crate::display(remote)
                    )));
                }
                None => fs.make_dir(remote)?,
            }
            let mut entries: Vec<_> = std::fs::read_dir(local)?.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let name = e.file_name().to_string_lossy().into_owned();
                self.put_one(
                    fs,
                    &e.path(),
                    &crate::join_remote(remote, name.as_bytes()),
                    newer_only,
                )?;
            }
            return Ok(());
        }
        let existing = fs.try_stat(remote)?;
        if newer_only
            && let Some(a) = &existing
            && a.id.mtime_ns.div_euclid(1_000_000_000) >= xfer::mtime_of(&m) as i64
        {
            return Ok(());
        }
        let protocol = self.conn()?.protocol;
        let job = xfer::upload_job(0, protocol, local, self.uri(remote)?, existing.is_some())?;
        self.transfer(job)
    }

    fn synchronize(&mut self, args: &[String]) -> io::Result<()> {
        let (opts, rest) = options(args);
        let [dir, paths @ ..] = rest.as_slice() else {
            return Err(err(
                "synchronize local|remote|both [-delete] [-mirror] [-criteria=time|size|either] [-filemask=…] [手元 [接続先]]",
            ));
        };
        let direction = match dir.to_lowercase().as_str() {
            "remote" => SyncDirection::Remote,
            "local" => SyncDirection::Local,
            "both" => SyncDirection::Both,
            other => return Err(err(format!("向き（{other}）は local・remote・both です"))),
        };
        let local = paths
            .first()
            .map_or(self.lcwd.clone(), |p| self.local_path(p));
        let remote = paths
            .get(1)
            .map_or(self.cwd.clone(), |p| self.remote_path(p));
        let criteria = value(&opts, "criteria").unwrap_or("time").to_lowercase();
        let mask = FileMask::parse(value(&opts, "filemask").unwrap_or(""))
            .map_err(|e| err(e.to_string()))?;
        let sync = SyncOptions {
            direction,
            delete: flag(&opts, "delete"),
            mirror: flag(&opts, "mirror"),
            by_size: matches!(criteria.as_str(), "size" | "either"),
            mask,
            ..SyncOptions::default()
        };
        if !matches!(criteria.as_str(), "time" | "size" | "either") {
            return Err(err(format!(
                "-criteria={criteria} は time・size・either です"
            )));
        }
        let fs = self.fs()?;
        let plan = crate::sync::compare(&local, fs.as_ref(), &remote, &sync)?;
        for (p, why) in &plan.skipped {
            self.say(&format!("比べませんでした: {p}（{why}）"));
        }
        if plan.is_empty() {
            self.say("違いはありません");
            return Ok(());
        }
        let local_of = |rel: &str| {
            let mut p = local.clone();
            for part in rel.split('/') {
                p.push(part);
            }
            p
        };
        let remote_of = |rel: &str| crate::join_remote(&remote, rel.as_bytes());
        let protocol = self.conn()?.protocol;
        for i in &plan.items {
            match i.action {
                Action::MakeRemoteDir => {
                    if fs.try_stat(&remote_of(&i.rel))?.is_none() {
                        fs.make_dir(&remote_of(&i.rel))?;
                    }
                }
                Action::MakeLocalDir => std::fs::create_dir_all(local_of(&i.rel))?,
                Action::Upload => {
                    let job = xfer::upload_job(
                        0,
                        protocol,
                        &local_of(&i.rel),
                        self.uri(&remote_of(&i.rel))?,
                        i.reason != crate::sync::Reason::Missing,
                    )?;
                    self.transfer(job)?;
                }
                Action::Download => {
                    let lp = local_of(&i.rel);
                    let exists = lp.exists();
                    let job = xfer::download_job(
                        0,
                        protocol,
                        self.uri(&remote_of(&i.rel))?,
                        i.size,
                        i.mtime.max(0) as u64,
                        &lp,
                        exists,
                    );
                    self.transfer(job)?;
                }
                Action::DeleteRemote => {
                    fs.remove(&remote_of(&i.rel), i.is_dir)?;
                    self.say(&format!(
                        "消しました: {}",
                        crate::display(&remote_of(&i.rel))
                    ));
                }
                Action::DeleteLocal => {
                    let p = local_of(&i.rel);
                    if i.is_dir {
                        std::fs::remove_dir_all(&p)?;
                    } else {
                        std::fs::remove_file(&p)?;
                    }
                    self.say(&format!("消しました: {}", p.display()));
                }
            }
        }
        Ok(())
    }
}

/// 接続先のパスを（フォルダ, 名前）に分ける。
fn split_remote(p: &[u8]) -> (&[u8], &[u8]) {
    match p.iter().rposition(|&b| b == b'/') {
        Some(0) => (b"/", &p[1..]),
        Some(i) => (&p[..i], &p[i + 1..]),
        None => (b".", p),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_arguments_like_winscp() {
        assert_eq!(
            split_args(r#"put "a b.txt" c  "say ""hi""" """#).unwrap(),
            ["put", "a b.txt", "c", "say \"hi\"", ""]
        );
        assert!(split_args(r#"get "open"#).is_err());
        let (o, r) = options(&[
            "-delete".into(),
            "-filemask=*.txt|.git/".into(),
            "remote".into(),
            "-x".into(),
        ]);
        assert!(flag(&o, "delete"));
        assert_eq!(value(&o, "filemask"), Some("*.txt|.git/"));
        assert_eq!(r, ["remote"]);
        assert!(flag(&o, "x"));
        assert_eq!(split_remote(b"/a/b"), (&b"/a"[..], &b"b"[..]));
        assert_eq!(split_remote(b"/a"), (&b"/"[..], &b"a"[..]));
    }

    /// 手元のシェル・sftp-server を接続先に見立てて、スクリプトを最後まで動かす。
    #[cfg(unix)]
    #[test]
    fn runs_a_script_over_sftp_and_scp() {
        use crate::fs::SftpFs;
        use crate::local::{LocalTransport, sftp_server};
        use crate::shellfs::ShellFs;
        use std::os::unix::ffi::OsStrExt;

        struct Local;
        impl Opener for Local {
            fn open(&self, spec: &str) -> io::Result<Conn> {
                let t: Arc<dyn Transport> = Arc::new(LocalTransport::new());
                let (protocol, rest) = match spec.split_once("://") {
                    Some(("scp", r)) => (Protocol::Scp, r),
                    Some((_, r)) => (Protocol::Sftp, r),
                    None => (Protocol::Sftp, spec),
                };
                let (host, path) = match rest.find('/') {
                    Some(i) => (&rest[..i], Some(rest.as_bytes()[i..].to_vec())),
                    None => (rest, None),
                };
                let fs: Arc<dyn RemoteFs> = match protocol {
                    Protocol::Sftp => Arc::new(SftpFs::connect(t.as_ref())?),
                    Protocol::Scp => Arc::new(ShellFs::connect(t.clone())?),
                };
                Ok(Conn {
                    spec: spec.to_owned(),
                    target: Target::parse(host).unwrap(),
                    transport: t,
                    fs,
                    protocol,
                    initial_dir: path,
                    tuning: None,
                })
            }
        }

        let protocols: &[&str] = if sftp_server().is_some() {
            &["sftp", "scp"]
        } else {
            &["scp"]
        };
        for proto in protocols {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let remote = root.join("remote");
            let local = root.join("local");
            std::fs::create_dir_all(remote.join("sub")).unwrap();
            std::fs::create_dir_all(&local).unwrap();
            std::fs::write(remote.join("a.txt"), "aaa").unwrap();
            std::fs::write(remote.join("b.log"), "bb").unwrap();
            std::fs::write(remote.join("sub/c.txt"), "c").unwrap();
            std::fs::write(local.join("up 1.txt"), "up").unwrap();
            std::fs::create_dir_all(local.join("tree/x")).unwrap();
            std::fs::write(local.join("tree/x/y.txt"), "y").unwrap();
            let r = remote.display();
            let l = local.display();
            let script = format!(
                "# 注釈\n\
                 open {proto}://localhost{r}\n\
                 lcd \"{l}\"\n\
                 pwd\n\
                 ls *.txt\n\
                 get *.txt\n\
                 get sub got/\n\
                 put \"up 1.txt\"\n\
                 put tree\n\
                 mkdir made\n\
                 mv b.log made/\n\
                 cp a.txt a-copy.txt\n\
                 chmod 600 a.txt\n\
                 ln a.txt a-link\n\
                 stat a-link\n\
                 checksum sha256 a.txt\n\
                 call echo called-$((1+1))\n\
                 find *.txt sub\n\
                 synchronize local -delete -filemask=*|got/ \"{l}\" \"{r}\"\n\
                 option batch continue\n\
                 rm none-such\n\
                 echo after error\n\
                 exit\n"
            );
            let mut out = Vec::new();
            let code = {
                let opener = Local;
                let mut s = Script::new(&opener, &mut out);
                s.run_lines(script.lines().map(str::to_owned))
            };
            let text = String::from_utf8_lossy(&out).into_owned();
            // rm none-such が失敗したので 1、ただし続けている
            assert_eq!(code, 1, "{proto}\n{text}");
            assert!(text.contains("after error"), "{proto}\n{text}");
            assert!(text.contains("called-2"), "{proto}\n{text}");
            assert!(text.contains("/sub/c.txt\n1 件"), "{proto}\n{text}");
            assert!(
                text.contains(
                    "9834876dcfb05cb167a5c24953eba58c4ac89b1adf57f28f2f9d09af107ee8f0  a.txt"
                ),
                "{proto}\n{text}"
            );
            assert!(text.contains("-> a.txt"), "{proto}\n{text}");
            assert_eq!(std::fs::read(local.join("a.txt")).unwrap(), b"aaa");
            assert_eq!(std::fs::read(local.join("got/sub/c.txt")).unwrap(), b"c");
            assert_eq!(std::fs::read(remote.join("up 1.txt")).unwrap(), b"up");
            assert_eq!(std::fs::read(remote.join("tree/x/y.txt")).unwrap(), b"y");
            assert_eq!(std::fs::read(remote.join("made/b.log")).unwrap(), b"bb");
            assert_eq!(std::fs::read(remote.join("a-copy.txt")).unwrap(), b"aaa");
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(remote.join("a.txt"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            // synchronize local: 接続先にあるもの（made・a-copy.txt など）を受け取る
            assert_eq!(std::fs::read(local.join("made/b.log")).unwrap(), b"bb");
            assert_eq!(std::fs::read(local.join("a-copy.txt")).unwrap(), b"aaa");
            assert!(local.join("got").exists(), "マスクで除いたものは消さない");
            let _ = remote.as_os_str().as_bytes();
        }
    }

    #[test]
    fn stops_at_the_first_error_by_default() {
        struct Never;
        impl Opener for Never {
            fn open(&self, _: &str) -> io::Result<Conn> {
                Err(io::Error::other("接続できません"))
            }
        }
        let mut out = Vec::new();
        let code = Script::new(&Never, &mut out).run_lines(
            ["echo one", "open nowhere", "echo two"]
                .into_iter()
                .map(str::to_owned),
        );
        let text = String::from_utf8_lossy(&out);
        assert_eq!(code, 1);
        assert!(text.contains("one") && !text.contains("two"), "{text}");
        let mut out = Vec::new();
        let code = Script::new(&Never, &mut out)
            .run_lines(["frobnicate", "exit"].into_iter().map(str::to_owned));
        assert_eq!(code, 1);
        let mut out = Vec::new();
        let code = Script::new(&Never, &mut out)
            .run_lines(["echo ok", "exit"].into_iter().map(str::to_owned));
        assert_eq!(code, 0);
    }
}

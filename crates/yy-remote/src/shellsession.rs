//! 1 本のシェルの中でコマンドを順に実行する [`Transport`]（WinSCP の SCP と同じ方式）。
//!
//! SSH ゲートウェイの中には、`exec` や `subsystem` の要求を拒否する、1 つの接続で開けるチャネルを
//! 1 本に限る、チャネルの EOF を中継しない、といったものがある。WinSCP の SCP は、PTY なしの
//! `shell` チャネルを 1 本だけ開き、その中で `ls`・`scp -t` などを 1 つずつ打ち込み、終わりの印
//! （`echo "WinSCP: this is end-of-file:$?"`）で区切って読むので、こうしたゲートウェイでも動く。
//! ここではそれと同じことを、既存の一覧（[`crate::shellfs`]）・転送（[`crate::scp`]・[`crate::xfer`]）が
//! そのまま使える [`Transport`] として作る。
//!
//! - 開くとき: `shell` を要求し（[`Transport::raw_shell`]）、ゲートウェイが PTY を付けていても
//!   バイナリが壊れないよう `stty raw -echo` を試し、開始の印が届くまでのバナー・案内を読み捨てる。
//! - コマンド: `sh -c '…'` で包んで送る（ログインシェルが csh でも動く）。中では開始の印、コマンド
//!   （標準エラー出力は一時ファイルへ）、終了コードと標準エラー出力の長さを書いた終わりの印、標準エラー
//!   出力の順に出す。印の文字列は送った行そのもの（エコー）とは一致しない形にしてある。
//! - 標準入力: `scp` だけがシェルの標準入力を読む。ほかのコマンドは `</dev/null` にする（シェルの
//!   後続の入力を食べない）。`scp -t` は `E` 行で終わらせる（[`crate::scp::upload`]）ので、EOF を
//!   送る必要がない。
//! - 途中でやめたとき（終わりの印を読まずに捨てた）は、印まで読み捨てる（一定の量・時間まで）。
//!   読み切れなければシェルを閉じ、以後は切れた接続として扱う（転送の側が接続し直す）。

use std::io::{self, Read, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, bounded};

use crate::{Exit, Process, Transport, shell_quote};

/// 途中でやめたコマンドの終わりを待つ時間と量の上限。
const DRAIN_TIME: Duration = Duration::from_secs(30);
const DRAIN_BYTES: usize = 8 << 20;

/// 開いたシェル（入出力）。
struct Io {
    stdin: Box<dyn Write + Send>,
    rx: Receiver<Vec<u8>>,
    /// 届いてまだ渡していない出力
    pending: Vec<u8>,
}

impl Io {
    /// 出力を足す（`timeout` を過ぎたら `TimedOut`。シェルが終わったら `UnexpectedEof`）。
    fn fill(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        let chunk = match timeout {
            None => self.rx.recv().map_err(|_| eof()),
            Some(t) => self.rx.recv_timeout(t).map_err(|e| match e {
                RecvTimeoutError::Timeout => {
                    io::Error::new(io::ErrorKind::TimedOut, "シェルの応答がありません")
                }
                RecvTimeoutError::Disconnected => eof(),
            }),
        }?;
        self.pending.extend_from_slice(&chunk);
        Ok(())
    }

    /// `marker` を含む行が届くまで読み捨てる（`marker` の後ろの改行まで）。
    fn skip_to(&mut self, marker: &[u8], deadline: Option<Instant>) -> io::Result<()> {
        let mut skipped = 0usize;
        loop {
            if let Some(i) = find(&self.pending, marker) {
                let mut end = i + marker.len();
                while end >= self.pending.len() {
                    self.fill(remaining(deadline)?)?;
                }
                if self.pending[end] == b'\r' {
                    end += 1;
                    while end >= self.pending.len() {
                        self.fill(remaining(deadline)?)?;
                    }
                }
                if self.pending[end] == b'\n' {
                    end += 1;
                }
                self.pending.drain(..end);
                return Ok(());
            }
            // 印の途中かもしれない末尾は残す
            let keep = marker.len().saturating_sub(1).min(self.pending.len());
            let cut = self.pending.len() - keep;
            skipped += cut;
            self.pending.drain(..cut);
            if skipped > crate::STDERR_LIMIT * 16 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "シェルの開始の印が見つかりません（出力が多すぎます）",
                ));
            }
            self.fill(remaining(deadline)?)?;
        }
    }
}

fn remaining(deadline: Option<Instant>) -> io::Result<Option<Duration>> {
    match deadline {
        None => Ok(None),
        Some(d) => {
            let now = Instant::now();
            if now >= d {
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "シェルの応答が時間切れです（ゲートウェイの案内・メニュー、ログインシェルの設定を確認してください）",
                ))
            } else {
                Ok(Some(d - now))
            }
        }
    }
}

fn eof() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, "シェルの接続が切れました")
}

/// `hay` の末尾のうち、`needle` の先頭と一致する最も長い部分の長さ（`needle` 全体は除く）。
fn partial_suffix(hay: &[u8], needle: &[u8]) -> usize {
    (1..needle.len().min(hay.len() + 1))
        .rev()
        .find(|&n| hay.ends_with(&needle[..n]))
        .unwrap_or(0)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// PTY なしのシェルを開き、開始の印までのバナー・案内を読み捨てる。
fn open_shell(base: &dyn Transport, token: &str, timeout: Duration) -> io::Result<Io> {
    let (stdin, mut stdout, finish) = base.raw_shell()?.into_parts();
    let (tx, rx) = bounded::<Vec<u8>>(64);
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 << 10];
        loop {
            match stdout.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
        // 先に受け渡し口を閉じる（シェルの終わりを待つ間も、読む側に切断が伝わるように）
        drop(tx);
        drop(stdout);
        let _ = finish();
    });
    let mut io = Io {
        stdin,
        rx,
        pending: Vec::new(),
    };
    // PTY が付いていたら素通しにする（エコー・改行の変換をやめる）。csh でも動くよう sh -c で包む
    let mut line = b"sh -c ".to_vec();
    line.extend_from_slice(&shell_quote(
        format!("stty raw -echo 2>/dev/null; printf '%s%s\\n' YYSTART {token}").as_bytes(),
    ));
    line.push(b'\n');
    io.stdin.write_all(&line)?;
    io.stdin.flush()?;
    io.skip_to(
        format!("YYSTART{token}").as_bytes(),
        Some(Instant::now() + timeout),
    )?;
    Ok(io)
}

/// 1 本のシェルの中でコマンドを実行する接続（[モジュールの説明](self)）。
pub struct SessionTransport {
    base: Arc<dyn Transport>,
    io: Arc<Mutex<Option<Io>>>,
    /// シェルを開いたか（開いた後で `io` が `None` なら閉じた）
    started: Mutex<bool>,
    /// 1 つずつ、頼まれた順に実行する
    turns: Arc<Turns>,
    token: String,
    timeout: Duration,
}

impl SessionTransport {
    /// `base` の上に作る。シェルは最初のコマンドで開く（端末だけを使うときにチャネルを増やさない）。
    /// `timeout` は開始の印を待つ時間。
    pub fn new(base: Arc<dyn Transport>, timeout: Duration) -> SessionTransport {
        SessionTransport {
            base,
            io: Arc::new(Mutex::new(None)),
            started: Mutex::new(false),
            turns: Arc::default(),
            token: token(),
            timeout,
        }
    }

    /// [`SessionTransport::new`] に加え、すぐにシェルを開く（開けなければエラー）。
    pub fn open(base: Arc<dyn Transport>, timeout: Duration) -> io::Result<SessionTransport> {
        let s = SessionTransport::new(base, timeout);
        s.start()?;
        Ok(s)
    }

    /// まだならシェルを開く。
    fn start(&self) -> io::Result<()> {
        let mut started = self.started.lock().unwrap();
        if *started {
            return Ok(());
        }
        let span = self.base.diagnostics().span("shell_session.open");
        let io = span.run(|| open_shell(self.base.as_ref(), &self.token, self.timeout))?;
        *self.io.lock().unwrap() = Some(io);
        *started = true;
        Ok(())
    }

    /// シェルを閉じる（以後のコマンドは切れた接続として失敗する）。
    pub fn close(&self) {
        *self.started.lock().unwrap() = true;
        self.io.lock().unwrap().take();
    }
}

/// コマンドの順番待ち（番号札）。続けて転送している間も、後から頼んだ一覧が次に回ってくる
/// （早い者勝ちにすると、転送の次のコマンドに抜かれ続ける）。
#[derive(Default)]
struct Turns {
    /// 次に配る番号と、今の番号
    state: Mutex<(u64, u64)>,
    changed: Condvar,
}

impl Turns {
    fn acquire(&self) {
        let mut s = self.state.lock().unwrap();
        let mine = s.0;
        s.0 += 1;
        while s.1 != mine {
            s = self.changed.wait(s).unwrap();
        }
    }

    fn release(&self) {
        self.state.lock().unwrap().1 += 1;
        self.changed.notify_all();
    }
}

/// 印に使う、送った行には現れない乱数の文字列。
fn token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.write_u32(std::process::id());
    format!("{:016x}", h.finish())
}

/// `sh -c` の中で実行するスクリプト（開始の印・コマンド・終わりの印・標準エラー出力）。
fn wrap(command: &[u8], token: &str, stdin: bool) -> Vec<u8> {
    let mut s =
        format!("printf '%s%s\\n' YYBEG {token}; e=$(mktemp 2>/dev/null) || e=/dev/null; ( ")
            .into_bytes();
    s.extend_from_slice(command);
    s.extend_from_slice(b" ; )");
    if !stdin {
        s.extend_from_slice(b" </dev/null");
    }
    s.extend_from_slice(
        format!(
            " 2>\"$e\"; c=$?; n=$(wc -c <\"$e\" 2>/dev/null | tr -d ' '); \
             printf '%s%s:%s:%s\\n' YYEND {token} \"$c\" \"${{n:-0}}\"; cat \"$e\" 2>/dev/null; \
             [ \"$e\" = /dev/null ] || rm -f \"$e\""
        )
        .as_bytes(),
    );
    let mut line = b"sh -c ".to_vec();
    line.extend_from_slice(&shell_quote(&s));
    line.push(b'\n');
    line
}

/// シェルの標準入力を読むコマンドか（`scp` の送受信）。
fn reads_stdin(command: &[u8]) -> bool {
    command.starts_with(b"scp ")
}

/// 実行中の 1 つのコマンド（標準入出力・終わりの待ちで分け合う）。
struct Command {
    io: Arc<Mutex<Option<Io>>>,
    turns: Arc<Turns>,
    end: Vec<u8>,
    state: Mutex<CmdState>,
}

#[derive(Default)]
struct CmdState {
    /// 終わり（終了コード・標準エラー出力）。`None` はまだ
    exit: Option<Exit>,
    /// 終わりの印まで読んだ（結果を渡した後も立てたまま）
    done: bool,
    failed: Option<String>,
}

impl Command {
    /// 出力を `buf` に読む（終わりの印に着いたら 0）。
    fn read(&self, buf: &mut [u8], deadline: Option<Instant>) -> io::Result<usize> {
        let mut st = self.state.lock().unwrap();
        if st.done {
            return Ok(0);
        }
        if let Some(e) = &st.failed {
            return Err(io::Error::new(io::ErrorKind::ConnectionAborted, e.clone()));
        }
        let mut guard = self.io.lock().unwrap();
        let Some(io) = guard.as_mut() else {
            return Err(eof());
        };
        loop {
            if let Some(i) = find(&io.pending, &self.end) {
                if i > 0 {
                    let n = i.min(buf.len());
                    buf[..n].copy_from_slice(&io.pending[..n]);
                    io.pending.drain(..n);
                    return Ok(n);
                }
                // 終わりの印: `:コード:長さ\n` と標準エラー出力
                match parse_end(io, self.end.len(), deadline) {
                    Ok(exit) => {
                        st.exit = Some(exit);
                        st.done = true;
                        return Ok(0);
                    }
                    Err(e) => {
                        st.failed = Some(e.to_string());
                        guard.take();
                        return Err(e);
                    }
                }
            }
            // 印の書き始めかもしれない末尾だけを残す（対話する手順の応答を待たせない）
            let safe = io.pending.len() - partial_suffix(&io.pending, &self.end);
            if safe > 0 {
                let n = safe.min(buf.len());
                buf[..n].copy_from_slice(&io.pending[..n]);
                io.pending.drain(..n);
                return Ok(n);
            }
            if let Err(e) = remaining(deadline).and_then(|t| io.fill(t)) {
                st.failed = Some(e.to_string());
                guard.take();
                return Err(e);
            }
        }
    }

    /// 終わりまで読み捨てて結果を返す（読み切れなければシェルを閉じる）。
    fn finish(&self) -> io::Result<Exit> {
        let deadline = Some(Instant::now() + DRAIN_TIME);
        let mut drained = 0usize;
        let mut buf = vec![0u8; 64 << 10];
        loop {
            match self.read(&mut buf, deadline) {
                Ok(0) => break,
                Ok(n) => {
                    drained += n;
                    if drained > DRAIN_BYTES {
                        self.io.lock().unwrap().take();
                        let msg = "コマンドの出力を読み切れないため、シェルを閉じました";
                        self.state.lock().unwrap().failed = Some(msg.into());
                        return Err(io::Error::new(io::ErrorKind::ConnectionAborted, msg));
                    }
                }
                Err(e) => {
                    self.io.lock().unwrap().take();
                    return Err(e);
                }
            }
        }
        Ok(self.state.lock().unwrap().exit.take().unwrap_or_default())
    }

    fn write(&self, data: &[u8]) -> io::Result<()> {
        let mut guard = self.io.lock().unwrap();
        let io = guard.as_mut().ok_or_else(eof)?;
        let r = io.stdin.write_all(data);
        if r.is_err() {
            guard.take();
        }
        r
    }

    fn flush(&self) -> io::Result<()> {
        let mut guard = self.io.lock().unwrap();
        let io = guard.as_mut().ok_or_else(eof)?;
        io.stdin.flush()
    }
}

impl Drop for Command {
    fn drop(&mut self) {
        // 終わりを読まずに捨てた: 読み捨てて次のコマンドに備える
        let done = {
            let st = self.state.lock().unwrap();
            st.done || st.failed.is_some()
        };
        if !done {
            let _ = self.finish();
        }
        self.turns.release();
    }
}

fn parse_end(io: &mut Io, marker_len: usize, deadline: Option<Instant>) -> io::Result<Exit> {
    // 行の終わりまで
    let line_end = loop {
        if let Some(i) = io.pending[marker_len..].iter().position(|&b| b == b'\n') {
            break marker_len + i;
        }
        if io.pending.len() > marker_len + 64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "シェルの終わりの印を読めません",
            ));
        }
        io.fill(remaining(deadline)?)?;
    };
    let text = String::from_utf8_lossy(&io.pending[marker_len..line_end])
        .trim_end_matches('\r')
        .to_owned();
    let mut f = text.trim_start_matches(':').split(':');
    let status: Option<u32> = f.next().and_then(|s| s.trim().parse().ok());
    let len: usize = f.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    io.pending.drain(..=line_end);
    while io.pending.len() < len {
        io.fill(remaining(deadline)?)?;
    }
    let stderr: Vec<u8> = io.pending.drain(..len).collect();
    Ok(Exit {
        status,
        stderr: stderr[..stderr.len().min(crate::STDERR_LIMIT)].to_vec(),
    })
}

struct CmdReader(Arc<Command>);

impl Read for CmdReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.0.read(buf, None)
    }
}

struct CmdWriter(Arc<Command>);

impl Write for CmdWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf).map(|()| buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Transport for SessionTransport {
    fn diagnostics(&self) -> crate::diagnostics::Context {
        self.base.diagnostics()
    }

    fn exec(&self, command: &[u8]) -> io::Result<Process> {
        self.start()?;
        self.turns.acquire();
        let begin = format!("YYBEG{}", self.token).into_bytes();
        let started = (|| {
            let mut guard = self.io.lock().unwrap();
            let io = guard.as_mut().ok_or_else(eof)?;
            let line = wrap(command, &self.token, reads_stdin(command));
            let r = io
                .stdin
                .write_all(&line)
                .and_then(|()| io.stdin.flush())
                .and_then(|()| io.skip_to(&begin, Some(Instant::now() + self.timeout)));
            if r.is_err() {
                guard.take();
            }
            r
        })();
        if let Err(e) = started {
            self.turns.release();
            return Err(e);
        }
        let cmd = Arc::new(Command {
            io: self.io.clone(),
            turns: self.turns.clone(),
            end: format!("YYEND{}", self.token).into_bytes(),
            state: Mutex::new(CmdState::default()),
        });
        let c = cmd.clone();
        Ok(Process::new(
            Box::new(CmdWriter(cmd.clone())),
            Box::new(CmdReader(cmd)),
            Box::new(move || c.finish()),
        ))
    }

    fn is_closed(&self) -> bool {
        self.base.is_closed()
            || (*self.started.lock().unwrap() && self.io.lock().unwrap().is_none())
    }

    fn subsystem(&self, name: &str) -> io::Result<Process> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("シェル 1 本の方式（shell_session）ではサブシステム {name} を使いません"),
        ))
    }

    fn sftp(&self) -> io::Result<Process> {
        self.subsystem("sftp")
    }

    fn shell(
        &self,
        term: &str,
        size: (u16, u16),
        command: Option<&[u8]>,
    ) -> io::Result<crate::Shell> {
        self.base.shell(term, size, command)
    }

    fn direct_tcpip(&self, host: &str, port: u16) -> io::Result<Process> {
        self.base.direct_tcpip(host, port)
    }

    fn forward(
        &self,
        f: &crate::Forward,
        note: crate::ForwardNote,
    ) -> io::Result<crate::ActiveForward> {
        self.base.forward(f, note)
    }

    fn raw_shell(&self) -> io::Result<Process> {
        self.base.raw_shell()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::local::LocalTransport;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// exec・サブシステムを拒否し、shell を 1 本だけ許すゲートウェイの代わり。
    struct ShellOnly {
        inner: LocalTransport,
        shells: AtomicUsize,
    }

    impl Transport for ShellOnly {
        fn exec(&self, _: &[u8]) -> io::Result<Process> {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "exec は拒否されました",
            ))
        }
        fn is_closed(&self) -> bool {
            self.inner.is_closed()
        }
        fn raw_shell(&self) -> io::Result<Process> {
            if self.shells.fetch_add(1, Ordering::SeqCst) > 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "チャネルは 1 本までです",
                ));
            }
            // バナーを出してからシェル（ゲートウェイの案内の代わり）
            self.inner
                .exec(b"echo 'Welcome to the gateway'; echo 'YYSTART not-it'; exec sh")
        }
    }

    fn gateway() -> Arc<dyn Transport> {
        Arc::new(ShellOnly {
            inner: LocalTransport::new(),
            shells: AtomicUsize::new(0),
        })
    }

    #[test]
    fn partial_markers() {
        assert_eq!(partial_suffix(b"abcYYE", b"YYEND"), 3);
        assert_eq!(partial_suffix(b"\0", b"YYEND"), 0);
        assert_eq!(partial_suffix(b"Y", b"YYEND"), 1);
        assert_eq!(partial_suffix(b"", b"YYEND"), 0);
    }

    #[test]
    fn runs_commands_in_one_shell() {
        let s = SessionTransport::open(gateway(), Duration::from_secs(10)).unwrap();
        let out = crate::run(&s, b"echo hello; echo err >&2; exit 3", b"").unwrap();
        assert_eq!(out.stdout, b"hello\n");
        assert_eq!(out.stderr, b"err\n");
        assert_eq!(out.status, Some(3));
        // 状態はコマンドごとに独立（sh -c）、シェルは続いている
        let out = crate::run(&s, b"printf 'no newline'", b"").unwrap();
        assert_eq!(out.stdout, b"no newline");
        assert!(out.success());
        // 標準入力を読むコマンドもシェルの後続の入力を食べない
        let out = crate::run(&s, b"cat; echo done", b"").unwrap();
        assert_eq!(out.stdout, b"done\n");
        // 大きな出力（バイナリ）
        let out = crate::run(&s, b"head -c 3000000 /dev/zero | tr '\\0' '\\377'", b"").unwrap();
        assert_eq!(out.stdout.len(), 3_000_000);
        assert!(out.stdout.iter().all(|&b| b == 0xff));
        assert!(!s.is_closed());
    }

    /// 転送が続けてコマンドを頼んでいても、一覧の番が来る。
    #[test]
    fn commands_take_turns() {
        let s = Arc::new(SessionTransport::open(gateway(), Duration::from_secs(10)).unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let transfer = {
            let (s, count, stop) = (s.clone(), count.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    crate::run(s.as_ref(), b"sleep 0.02", b"").unwrap();
                    count.fetch_add(1, Ordering::SeqCst);
                }
            })
        };
        while count.load(Ordering::SeqCst) < 3 {
            std::thread::sleep(Duration::from_millis(5));
        }
        for _ in 0..5 {
            let before = count.load(Ordering::SeqCst);
            crate::run(s.as_ref(), b"true", b"").unwrap();
            assert!(count.load(Ordering::SeqCst) - before <= 2);
        }
        stop.store(true, Ordering::SeqCst);
        transfer.join().unwrap();
    }

    #[test]
    fn abandoned_commands_are_drained() {
        let s = SessionTransport::open(gateway(), Duration::from_secs(10)).unwrap();
        {
            let p = s.exec(b"seq 1 100000").unwrap();
            let (_i, mut o, _f) = p.into_parts();
            let mut b = [0u8; 10];
            o.read_exact(&mut b).unwrap();
            // 途中で捨てる
        }
        let out = crate::run(&s, b"echo next", b"").unwrap();
        assert_eq!(out.stdout, b"next\n");
    }

    #[test]
    fn scp_and_shell_listing_through_one_shell() {
        let has = |c: &str| {
            std::process::Command::new("sh")
                .args(["-c", &format!("command -v {c}")])
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !has("scp") {
            eprintln!("scp がないため飛ばします");
            return;
        }
        use std::os::unix::ffi::OsStrExt;
        let s = SessionTransport::open(gateway(), Duration::from_secs(10)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("日本語 'x'.bin");
        let p = path.as_os_str().as_bytes();
        let data: Vec<u8> = (0..700_000u32).map(|i| (i * 7 % 256) as u8).collect();
        for _ in 0..2 {
            crate::scp::upload(&s, p, 0o600, data.len() as u64, &mut &data[..], &mut |_| {
                true
            })
            .unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), data);
        }
        let mut got = Vec::new();
        crate::scp::download(&s, p, 0, &mut got, &mut |_| true).unwrap();
        assert_eq!(got, data);
        let mut tail = Vec::new();
        crate::scp::download(&s, p, 600_000, &mut tail, &mut |_| true).unwrap();
        assert_eq!(tail, &data[600_000..]);
        assert_eq!(crate::scp::remote_size(&s, p).unwrap(), Some(700_000));
        let e = crate::scp::download(&s, b"/nonexistent/zz", 0, &mut Vec::new(), &mut |_| true)
            .unwrap_err();
        assert!(e.to_string().contains("scp"), "{e}");
        // 失敗の後も続けて使える
        let out = crate::run(&s, b"echo ok", b"").unwrap();
        assert_eq!(out.stdout, b"ok\n");
        // シェルの一覧（GNU の find・stat）
        let s: Arc<dyn Transport> = Arc::new(s);
        let fs = crate::shellfs::ShellFs::connect(s.clone()).unwrap();
        let fs: &dyn crate::RemoteFs = &fs;
        let names: Vec<Vec<u8>> = fs
            .read_dir(dir.path().as_os_str().as_bytes())
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, vec!["日本語 'x'.bin".as_bytes().to_vec()]);
    }

    #[test]
    fn pty_like_echo_is_ignored() {
        // 送った行をそのまま返す（エコー）シェル: 印はエコーと一致しない
        struct Echo(LocalTransport);
        impl Transport for Echo {
            fn exec(&self, c: &[u8]) -> io::Result<Process> {
                self.0.exec(c)
            }
            fn is_closed(&self) -> bool {
                false
            }
            fn raw_shell(&self) -> io::Result<Process> {
                self.0.exec(b"while IFS= read -r l; do printf '%s\\n' \"$l\"; sh -c \"$l\"; printf '$ '; done")
            }
        }
        let s = SessionTransport::open(
            Arc::new(Echo(LocalTransport::new())),
            Duration::from_secs(10),
        )
        .unwrap();
        let out = crate::run(&s, b"echo a; echo b", b"").unwrap();
        assert_eq!(out.stdout, b"a\nb\n");
        let out = crate::run(&s, b"false", b"").unwrap();
        assert_eq!(out.status, Some(1));
    }

    #[test]
    fn times_out_on_interactive_menus() {
        struct Menu(LocalTransport);
        impl Transport for Menu {
            fn exec(&self, c: &[u8]) -> io::Result<Process> {
                self.0.exec(c)
            }
            fn is_closed(&self) -> bool {
                false
            }
            fn raw_shell(&self) -> io::Result<Process> {
                self.0.exec(b"echo 'Select target:'; sleep 30")
            }
        }
        let e = SessionTransport::open(
            Arc::new(Menu(LocalTransport::new())),
            Duration::from_millis(500),
        )
        .err()
        .unwrap();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut, "{e}");
    }
}

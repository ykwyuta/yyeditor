//! SSH 接続先のファイルの編集（11 章）: 接続、取り寄せ、保存、接続中の問い合わせ。
//!
//! 接続・取り寄せ・送り出しはバックグラウンドのスレッドで行い、その間 UI スレッドは
//! [`wait`] でメッセージを処理し続ける（キーボードとマウスの操作は受け付けず、Esc で中止）。
//! パスワードやホスト鍵の確認は、接続中のスレッドが [`WM_APP_REMOTE_PROMPT`] でフレームに頼み、
//! フレームがダイアログを出して答えを返す。

use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Sender, bounded};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;
use yy_config::RemoteConfig;
use yy_config::workspace;
use yy_core::{Document, Encoding, FileId, RemoteFile, SaveError, Upload};
use yy_remote::ssh_config::Resolver;
use yy_remote::uri::{RemoteUri, Target};
use yy_remote::{
    AgentFiles, ConnectLog, Connector, ConnectorFactory, ConnectorOptions, FileInfo, HostKeyCheck,
    HostKeyQuestion, PassphraseRequest, PasswordAnswer, PasswordRequest, PasswordStore, Prompter,
    RemoteFs, Session, SftpFs, Transport, UploadOutcome,
};

use crate::app::with_app;
use crate::credstore::WindowsCredentials;
use crate::util::{group_digits, human_size};

pub(crate) enum EditorConnection {
    Agent(Arc<Session>),
    Native(yy_remote::file_access::FileAccess),
}

impl EditorConnection {
    fn fs(&self) -> Arc<dyn RemoteFs> {
        match self {
            Self::Agent(s) => s.clone(),
            Self::Native(s) => s.fs(),
        }
    }
    pub(crate) fn stat(&self, path: &[u8]) -> std::io::Result<FileInfo> {
        self.fs().stat(path)
    }
    pub(crate) fn make_dir(&self, path: &[u8]) -> std::io::Result<()> {
        self.fs().make_dir(path)
    }
    pub(crate) fn rename(&self, from: &[u8], to: &[u8]) -> std::io::Result<()> {
        self.fs().rename(from, to)
    }
    pub(crate) fn remove(&self, path: &[u8], recursive: bool) -> std::io::Result<()> {
        self.fs().remove(path, recursive)
    }
    pub(crate) fn create_file(&self, path: &[u8]) -> std::io::Result<FileInfo> {
        match self {
            Self::Agent(s) => s.create_file(path),
            Self::Native(s) => {
                let empty = tempfile::NamedTempFile::new()?;
                s.upload(empty.path(), path, None, false, &mut |_, _| true)?
                    .ok_or_else(|| {
                        std::io::Error::new(
                            std::io::ErrorKind::AlreadyExists,
                            "同じ名前のファイルがあります",
                        )
                    })
            }
        }
    }
    fn download(
        &self,
        path: &[u8],
        out: &mut dyn Write,
        progress: &mut dyn FnMut(u64, u64) -> bool,
    ) -> std::io::Result<FileInfo> {
        match self {
            Self::Agent(s) => s.download(path, out, progress),
            Self::Native(s) => s.download(path, out, progress),
        }
    }
}

pub(crate) fn editor_connection(
    target: &Target,
    show: &dyn Fn(&str),
) -> Result<Arc<EditorConnection>, String> {
    if agent_for(target) {
        return session(target, show).map(|s| Arc::new(EditorConnection::Agent(s)));
    }
    let p = protocol(target, yy_remote::xfer::Protocol::Sftp);
    let transport = transport(target, show)?;
    wait(show, move |_| {
        yy_remote::file_access::FileAccess::connect(transport, p)
    })
    .map(|s| Arc::new(EditorConnection::Native(s)))
    .map_err(|e| e.to_string())
}

/// 接続中のスレッドからの問い合わせ（`LPARAM` は `Box<PromptRequest>`）
pub(crate) const WM_APP_REMOTE_PROMPT: u32 = WM_APP + 30;
/// バックグラウンドの処理の進み・終わりを UI スレッドに知らせる
pub(crate) const WM_APP_REMOTE_WAKE: u32 = WM_APP + 31;

/// これより大きなファイルは、全体を取り寄せる前に確かめる（M9.2 で表示範囲だけの取り寄せにする）
const LARGE_FILE: u64 = 256 << 20;

/// 接続先の状態（アプリに 1 つ）。
pub(crate) struct RemoteState {
    factory: Option<ConnectorFactory>,
    connector: Option<Arc<dyn Connector>>,
    sessions: Vec<(Target, Arc<Session>)>,
    /// エージェントを使わない接続（ターミナル）
    transports: Vec<(Target, Arc<dyn Transport>)>,
    config: RemoteConfig,
    /// 最後に使った場所（ファイル選択の初期値）
    pub(crate) last: Option<RemoteUri>,
    /// 従来のエージェント利用の既定値。ホスト別のprotocol/use_agent指定を優先する。
    pub(crate) use_agent: bool,
    /// エージェントを使わないときの一覧・ファイル操作（SFTP）
    sftps: Vec<(Target, Arc<SftpFs>)>,
    /// 接続ごとのポートフォワーディング（ターミナル）
    forwards: Vec<ForwardSet>,
}

/// 1 つの接続のポートフォワーディング。試した指定を覚えて、同じものは二度始めない。
struct ForwardSet {
    transport: std::sync::Weak<dyn Transport>,
    tried: Vec<yy_remote::Forward>,
    /// drop すると止まる
    _active: Vec<yy_remote::ActiveForward>,
}

impl RemoteState {
    fn listing_command(
        &self,
        target: &Target,
    ) -> Result<Option<yy_remote::listing::ListCommand>, String> {
        yy_remote::policy::listing(&self.config, target)
            .map_err(|e| format!("{} の一覧設定: {e}", target.host))
    }
    pub(crate) fn new(factory: Option<ConnectorFactory>, config: RemoteConfig) -> RemoteState {
        RemoteState {
            factory,
            connector: None,
            sessions: Vec::new(),
            transports: Vec::new(),
            config,
            last: None,
            use_agent: true,
            sftps: Vec::new(),
            forwards: Vec::new(),
        }
    }

    /// SSH の実装が組み込まれているか。
    pub(crate) fn available(&self) -> bool {
        self.factory.is_some()
    }

    fn connector(&mut self) -> Option<Arc<dyn Connector>> {
        if self.connector.is_none() {
            let factory = self.factory.as_ref()?;
            let opts = self.connector_options(|| Arc::new(WindowsCredentials));
            self.connector = Some(factory(&opts));
        }
        self.connector.clone()
    }

    fn connector_options(
        &self,
        passwords: impl FnOnce() -> Arc<dyn PasswordStore>,
    ) -> ConnectorOptions {
        let dir = yy_config::config_dir().unwrap_or_else(std::env::temp_dir);
        let mut extra = Vec::new();
        if self.config.read_ssh_known_hosts
            && let Some(home) = std::env::home_dir()
        {
            extra.push(yy_remote::ssh_config::user_known_hosts(&home));
        }
        ConnectorOptions {
            known_hosts: dir.join("known_hosts"),
            extra_known_hosts: extra,
            keepalive: Duration::from_secs(u64::from(self.config.keepalive_secs.max(1))),
            passwords: self.config.remember_passwords.then(passwords),
        }
    }

    /// 尋ねずに認証できるときだけ使う接続（保存したパスワードは読むだけで、消したり書き換えたり
    /// しない）。
    fn quiet_connector(&self) -> Option<Arc<dyn Connector>> {
        let opts = self.connector_options(|| Arc::new(ReadOnlyPasswords(WindowsCredentials)));
        Some(self.factory.as_ref()?(&opts))
    }

    fn resolver(&self) -> Resolver {
        yy_remote::policy::resolver(&self.config)
    }

    /// 接続済みの `target` のセッション（切れていれば捨てる）。
    fn live_session(&mut self, target: &Target) -> Option<Arc<Session>> {
        self.sessions.retain(|(_, s)| !s.is_closed());
        self.sessions
            .iter()
            .find(|(t, _)| t.same(target))
            .map(|(_, s)| s.clone())
    }

    /// 接続済みなら `target` のセッション（接続はしない）。
    pub(crate) fn connected(&mut self, target: &Target) -> Option<Arc<Session>> {
        self.live_session(target)
    }

    /// 接続先の候補（設定の名前、`~/.ssh/config` の Host、接続中・履歴の接続先）。
    pub(crate) fn known_targets(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push = |s: String| {
            if !s.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&s)) {
                out.push(s);
            }
        };
        if let Some(u) = &self.last {
            push(u.target().to_string());
        }
        for (t, _) in &self.sessions {
            push(t.to_string());
        }
        for p in crate::recentdlg::ListKind::History.load().items() {
            if let Some(u) = p.to_str().and_then(RemoteUri::parse) {
                push(u.target().to_string());
            }
        }
        for name in self.config.host.keys() {
            push(name.clone());
        }
        for name in ssh_config_hosts(&self.resolver().ssh_config) {
            push(name);
        }
        out
    }
}

/// `~/.ssh/config` の `Host` に書かれた名前（ワイルドカードと否定を除く）。
fn ssh_config_hosts(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line
            .get(..5)
            .filter(|k| k.eq_ignore_ascii_case("host "))
            .map(|_| &line[5..])
        else {
            continue;
        };
        for name in rest.split_whitespace() {
            if !name.contains(['*', '?', '!']) {
                out.push(name.trim_matches('"').to_owned());
            }
        }
    }
    out
}

// ---- バックグラウンドの処理を待つ ---------------------------------------------

/// `HWND` をスレッドに渡すための入れ物（`PostMessageW` にだけ使う）。
#[derive(Clone, Copy)]
struct SendHwnd(isize);

unsafe impl Send for SendHwnd {}

impl SendHwnd {
    fn post(self, msg: u32, lparam: isize) -> bool {
        unsafe {
            PostMessageW(Some(HWND(self.0 as *mut _)), msg, WPARAM(0), LPARAM(lparam)).is_ok()
        }
    }
}

/// バックグラウンドの処理に渡す、中止の確認と進みの報告。
pub(crate) struct Work {
    cancel: Arc<AtomicBool>,
    status: Arc<Mutex<Option<String>>>,
    frame: SendHwnd,
    last: Mutex<Instant>,
}

impl Work {
    /// 中止の印（[`Work::cancelled`] と同じもの。中止を見る関数に渡す）。
    pub(crate) fn cancel_flag(&self) -> &AtomicBool {
        &self.cancel
    }

    /// 利用者が中止したか（Esc）。
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// 表示する進みを知らせる（頻度は 0.1 秒に 1 回まで）。
    pub(crate) fn report(&self, text: String) {
        let mut last = self.last.lock().unwrap();
        if last.elapsed() < Duration::from_millis(100) {
            return;
        }
        *last = Instant::now();
        *self.status.lock().unwrap() = Some(text);
        self.frame.post(WM_APP_REMOTE_WAKE, 0);
    }
}

/// リモート接続を使うアプリ（エディタ・ターミナル）。
pub(crate) struct Host {
    /// 問い合わせ・進みの知らせを受けるフレームのウィンドウ
    pub frame: HWND,
    /// ステータスバーに表示する
    pub status: fn(&str),
}

thread_local! {
    static STATE: std::cell::RefCell<Option<RemoteState>> = const { std::cell::RefCell::new(None) };
    static HOST: std::cell::RefCell<Option<Host>> = const { std::cell::RefCell::new(None) };
}

/// 接続先の状態とアプリを登録する（UI スレッドで 1 回）。
pub(crate) fn install(state: RemoteState, host: Host) {
    STATE.with(|s| *s.borrow_mut() = Some(state));
    HOST.with(|h| *h.borrow_mut() = Some(host));
}

/// 接続先の状態を使う（モーダルな処理の間は借りたままにしないこと）。
pub(crate) fn with_state<R>(f: impl FnOnce(&mut RemoteState) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// SSH の実装が組み込まれているか。
pub(crate) fn available() -> bool {
    with_state(|r| r.available()).unwrap_or(false)
}

/// 最後に使った場所。
pub(crate) fn last() -> Option<RemoteUri> {
    with_state(|r| r.last.clone()).flatten()
}

pub(crate) fn set_last(uri: RemoteUri) {
    with_state(|r| r.last = Some(uri));
}

/// 接続済みなら `target` のセッション（接続はしない）。
pub(crate) fn connected(target: &Target) -> Option<Arc<Session>> {
    with_state(|r| r.connected(target)).flatten()
}

fn frame() -> HWND {
    HOST.with(|h| h.borrow().as_ref().map(|h| h.frame))
        .unwrap_or_default()
}

/// `f` をバックグラウンドで実行し、終わるまで UI のメッセージを処理しながら待つ。
///
/// 待っている間はキーボードとマウスの操作を受け付けない（Esc で [`Work::cancelled`] になる）。
/// `show` には進みの表示（[`Work::report`]）が渡される。
pub(crate) fn wait<T: Send + 'static>(
    show: &dyn Fn(&str),
    f: impl FnOnce(&Work) -> T + Send + 'static,
) -> T {
    wait_on(frame(), show, f)
}

pub(crate) fn wait_on<T: Send + 'static>(
    owner: HWND,
    show: &dyn Fn(&str),
    f: impl FnOnce(&Work) -> T + Send + 'static,
) -> T {
    let frame = SendHwnd(owner.0 as isize);
    let cancel = Arc::new(AtomicBool::new(false));
    let status = Arc::new(Mutex::new(None));
    let work = Work {
        cancel: cancel.clone(),
        status: status.clone(),
        frame,
        last: Mutex::new(Instant::now() - Duration::from_secs(1)),
    };
    let (tx, rx) = bounded(1);
    std::thread::spawn(move || {
        let r = f(&work);
        let _ = tx.send(r);
        frame.post(WM_APP_REMOTE_WAKE, 0);
    });
    let mut quit = None;
    let mut msg = MSG::default();
    loop {
        if let Ok(r) = rx.try_recv() {
            if let Some(code) = quit {
                unsafe { PostQuitMessage(code) };
            }
            return r;
        }
        unsafe {
            match GetMessageW(&mut msg, None, 0, 0).0 {
                -1 => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                0 => {
                    // 終了の要求は、処理が終わってからメッセージループに戻す
                    quit = Some(msg.wParam.0 as i32);
                    cancel.store(true, Ordering::Relaxed);
                    continue;
                }
                _ => {}
            }
            let m = msg.message;
            if m == WM_APP_REMOTE_WAKE {
                if let Some(text) = status.lock().unwrap().take() {
                    show(&text);
                }
                continue;
            }
            let input = (WM_KEYFIRST..=WM_KEYLAST).contains(&m)
                || (WM_MOUSEFIRST..=WM_MOUSELAST).contains(&m)
                || (WM_NCMOUSEMOVE..=WM_NCXBUTTONDBLCLK).contains(&m);
            if input {
                if m == WM_KEYDOWN && msg.wParam.0 == VK_ESCAPE.0 as usize {
                    cancel.store(true, Ordering::Relaxed);
                }
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// 進みをステータスバーに表示する。
pub(crate) fn show_status(text: &str) {
    if let Some(f) = HOST.with(|h| h.borrow().as_ref().map(|h| h.status)) {
        f(text);
    }
}

// ---- 接続中の問い合わせ -----------------------------------------------------------

enum Question {
    HostKey(HostKeyQuestion),
    /// 3270 の TLS で、検証できないサーバーの証明書
    TlsCert(yy_3270_tls::CertQuestion),
    Password(String),
    /// 保存を選べるパスワード・パスフレーズ（`check` は「保存する」のチェックボックスの文言。
    /// `None` ならチェックボックスを出さない）
    SavableSecret {
        title: &'static str,
        prompt: String,
        check: Option<&'static str>,
    },
    Passphrase(PathBuf),
    Keyboard {
        user_host: String,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
    },
}

enum Answer {
    Yes(bool),
    /// パスワードと「保存する」の選択
    Secret(Option<(String, bool)>),
    Text(Option<String>),
    Texts(Option<Vec<String>>),
}

pub(crate) struct PromptRequest {
    question: Question,
    reply: Sender<Answer>,
}

/// 問い合わせを UI スレッドに頼む [`Prompter`]。
struct UiPrompter {
    frame: SendHwnd,
}

impl UiPrompter {
    fn ask(&self, question: Question) -> Option<Answer> {
        let (tx, rx) = bounded(1);
        let req = Box::into_raw(Box::new(PromptRequest {
            question,
            reply: tx,
        }));
        if !self.frame.post(WM_APP_REMOTE_PROMPT, req as isize) {
            // 届かなかった要求は自分で片付ける
            drop(unsafe { Box::from_raw(req) });
            return None;
        }
        rx.recv().ok()
    }
}

impl Prompter for UiPrompter {
    fn confirm_host_key(&self, q: &HostKeyQuestion) -> bool {
        matches!(
            self.ask(Question::HostKey(q.clone())),
            Some(Answer::Yes(true))
        )
    }

    fn password(&self, user_host: &str) -> Option<String> {
        match self.ask(Question::Password(user_host.to_owned())) {
            Some(Answer::Text(t)) => t,
            _ => None,
        }
    }

    fn ask_password(&self, req: &PasswordRequest<'_>) -> Option<PasswordAnswer> {
        if !req.can_save && req.note.is_none() {
            return self.password(req.label).map(|password| PasswordAnswer {
                password,
                save: false,
            });
        }
        self.ask_secret(
            "パスワード",
            req.note,
            &format!("{} のパスワード:", req.label),
            req.can_save
                .then_some("このパスワードを保存する（Windows の資格情報マネージャー）"),
        )
    }

    fn ask_passphrase(&self, req: &PassphraseRequest<'_>) -> Option<PasswordAnswer> {
        if !req.can_save && req.note.is_none() {
            return self
                .passphrase(req.key_file)
                .map(|password| PasswordAnswer {
                    password,
                    save: false,
                });
        }
        self.ask_secret(
            "秘密鍵のパスフレーズ",
            req.note,
            &format!("秘密鍵 {} のパスフレーズ:", key_name(req.key_file)),
            req.can_save
                .then_some("このパスフレーズを保存する（Windows の資格情報マネージャー）"),
        )
    }

    fn passphrase(&self, key: &Path) -> Option<String> {
        match self.ask(Question::Passphrase(key.to_owned())) {
            Some(Answer::Text(t)) => t,
            _ => None,
        }
    }

    fn keyboard_interactive(
        &self,
        user_host: &str,
        name: &str,
        instructions: &str,
        prompts: &[(String, bool)],
    ) -> Option<Vec<String>> {
        match self.ask(Question::Keyboard {
            user_host: user_host.to_owned(),
            name: name.to_owned(),
            instructions: instructions.to_owned(),
            prompts: prompts.to_vec(),
        }) {
            Some(Answer::Texts(t)) => t,
            _ => None,
        }
    }
}

impl UiPrompter {
    /// 保存を選べるパスワード・パスフレーズを尋ねる（`note` は問いの前に添える）。
    fn ask_secret(
        &self,
        title: &'static str,
        note: Option<&str>,
        prompt: &str,
        check: Option<&'static str>,
    ) -> Option<PasswordAnswer> {
        let prompt = match note {
            Some(n) => format!("{n}\n{prompt}"),
            None => prompt.to_owned(),
        };
        match self.ask(Question::SavableSecret {
            title,
            prompt,
            check,
        }) {
            Some(Answer::Secret(Some((password, save)))) => Some(PasswordAnswer { password, save }),
            _ => None,
        }
    }
}

/// 秘密鍵のファイル名（表示用）。
fn key_name(key: &Path) -> String {
    key.file_name().map_or_else(
        || key.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// 問い合わせのダイアログの持ち主（ファイル選択などのダイアログを開いていればそれ）。
fn prompt_owner(frame: HWND) -> HWND {
    unsafe {
        let active = GetLastActivePopup(frame);
        if active.0.is_null() { frame } else { active }
    }
}

/// [`WM_APP_REMOTE_PROMPT`] を処理する（フレームのウィンドウプロシージャから）。
pub(crate) fn on_prompt(frame: HWND, lparam: LPARAM) {
    let req = unsafe { Box::from_raw(lparam.0 as *mut PromptRequest) };
    let owner = prompt_owner(frame);
    let answer = match req.question {
        Question::HostKey(q) => Answer::Yes(confirm_host_key(owner, &q)),
        Question::TlsCert(q) => Answer::Yes(confirm_tls_cert(owner, &q)),
        Question::Password(user_host) => Answer::Text(crate::goto::prompt_secret(
            owner,
            "パスワード",
            &format!("{user_host} のパスワード:"),
        )),
        Question::SavableSecret {
            title,
            prompt,
            check,
        } => Answer::Secret(match check {
            Some(check) => crate::goto::prompt_secret_with_check(owner, title, &prompt, check),
            None => crate::goto::prompt_secret(owner, title, &prompt).map(|p| (p, false)),
        }),
        Question::Passphrase(key) => {
            let name = key_name(&key);
            Answer::Text(crate::goto::prompt_secret(
                owner,
                "秘密鍵のパスフレーズ",
                &format!("秘密鍵 {name} のパスフレーズ:"),
            ))
        }
        Question::Keyboard {
            user_host,
            name,
            instructions,
            prompts,
        } => {
            let title = if name.trim().is_empty() {
                format!("{user_host} の認証")
            } else {
                name
            };
            if !instructions.trim().is_empty() {
                crate::util::info_box(owner, instructions.trim());
            }
            let mut answers = Some(Vec::new());
            for (prompt, echo) in prompts {
                let a = if echo {
                    crate::goto::prompt_text(owner, &title, prompt.trim(), "")
                } else {
                    crate::goto::prompt_secret(owner, &title, prompt.trim())
                };
                match (a, answers.as_mut()) {
                    (Some(a), Some(v)) => v.push(a),
                    _ => {
                        answers = None;
                        break;
                    }
                }
            }
            Answer::Texts(answers)
        }
    };
    let _ = req.reply.send(answer);
}

fn confirm_host_key(owner: HWND, q: &HostKeyQuestion) -> bool {
    let host = if q.port == 22 {
        q.host.clone()
    } else {
        format!("{}:{}", q.host, q.port)
    };
    match &q.check {
        HostKeyCheck::Unknown => {
            let text = format!(
                "{host} に初めて接続します。\n\n\
                 ホスト鍵の種類: {}\n指紋: {}\n\n\
                 この指紋が、接続先の管理者から知らされたもの（ssh-keygen -lf で表示されるもの）と\n\
                 一致する場合だけ「はい」を選んでください。\n\n\
                 接続して、この鍵を記録しますか？",
                q.algorithm, q.fingerprint
            );
            message_box(owner, &text, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES
        }
        HostKeyCheck::Changed { file, line } => {
            let text = format!(
                "警告: {host} のホスト鍵が記録と違います。\n\n\
                 通信を盗み見られている（中間者攻撃の）おそれがあるため、接続しません。\n\n\
                 記録: {} の {line} 行目\n受け取った鍵: {} {}\n\n\
                 接続先の鍵が正しく変更されたことを管理者に確かめた場合は、記録の該当する行を\n\
                 削除してから接続し直してください。",
                file.display(),
                q.algorithm,
                q.fingerprint
            );
            message_box(owner, &text, MB_OK | MB_ICONERROR);
            false
        }
    }
}

/// 3270 の TLS の証明書を利用者に確かめる [`yy_3270_tls::Confirm`]（接続のスレッドで、[`wait`] の
/// 中から使う）。
pub(crate) fn tls_confirm() -> yy_3270_tls::Confirm {
    let frame = SendHwnd(frame().0 as isize);
    Arc::new(move |q: &yy_3270_tls::CertQuestion| {
        let p = UiPrompter { frame };
        matches!(p.ask(Question::TlsCert(q.clone())), Some(Answer::Yes(true)))
    })
}

fn confirm_tls_cert(owner: HWND, q: &yy_3270_tls::CertQuestion) -> bool {
    let host = format!("{}:{}", q.host, q.port);
    match &q.check {
        yy_3270_tls::CertCheck::Unknown => {
            let text = format!(
                "{host} の TLS の証明書を検証できません。\n\n理由: {}\n\n{}\n\n\
                 この指紋が、接続先の管理者から知らされたものと一致する場合だけ「はい」を選んで\n\
                 ください（社内の認証局が発行した証明書なら、設定の ca_file にその認証局の証明書を\n\
                 書くと、尋ねずに検証できます）。\n\n\
                 接続して、この証明書を記録しますか？",
                q.problem,
                q.cert.describe()
            );
            message_box(owner, &text, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES
        }
        yy_3270_tls::CertCheck::Changed {
            file,
            line,
            recorded,
        } => {
            let text = format!(
                "警告: {host} の TLS の証明書が記録と違います。\n\n\
                 通信を盗み見られている（中間者攻撃の）おそれがあるため、接続しません。\n\n\
                 記録: {} の {line} 行目（指紋 {recorded}）\n\n受け取った証明書:\n{}\n\n\
                 接続先の証明書が正しく更新されたことを管理者に確かめた場合は、記録の該当する行を\n\
                 削除してから接続し直してください。",
                file.display(),
                q.cert.describe()
            );
            message_box(owner, &text, MB_OK | MB_ICONERROR);
            false
        }
    }
}

fn message_box(owner: HWND, text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe {
        MessageBoxW(
            Some(owner),
            &HSTRING::from(text),
            &HSTRING::from(crate::util::app_name()),
            style,
        )
    }
}

// ---- 接続 -------------------------------------------------------------------------

/// `target` のセッション。なければ接続してエージェントを起動する（接続中は `show` に表示）。
pub(crate) fn session(target: &Target, show: &dyn Fn(&str)) -> Result<Arc<Session>, String> {
    if let Some(s) = with_state(|r| r.live_session(target)).flatten() {
        return Ok(s);
    }
    let files = AgentFiles::beside_exe();
    let s = connect(target, show, move |connector, spec, prompter, log| {
        Session::connect(connector.as_ref(), &spec, &prompter, &files, &log)
    })?;
    let s = Arc::new(s);
    with_state(|r| r.sessions.push((target.clone(), s.clone())));
    Ok(s)
}

/// 従来のエージェント利用の既定値。個別ホストにはagent_forを使う。
pub(crate) fn use_agent() -> bool {
    with_state(|r| r.use_agent).unwrap_or(true)
}

pub(crate) fn host_settings(target: &Target) -> Option<yy_config::RemoteHost> {
    host_entry(target).map(|(_, h)| h)
}

/// `target` への転送の調整（接続先の設定、なければ `[transfer]` の値。ゲートウェイは同時に 1 つ）。
pub(crate) fn tuning(
    target: &Target,
    transfer: &yy_config::TransferConfig,
) -> yy_remote::policy::Tuning {
    with_state(|r| yy_remote::policy::tuning(&r.config, transfer, target)).unwrap_or_else(|| {
        yy_remote::policy::tuning(&yy_config::RemoteConfig::default(), transfer, target)
    })
}

/// `target` に使う接続先の設定とその接続名（接続名か、ホスト名・ポートが同じもの）。
pub(crate) fn host_entry(target: &Target) -> Option<(String, yy_config::RemoteHost)> {
    with_state(|r| {
        yy_remote::policy::host_entry(&r.config, target).map(|(n, h)| (n.to_owned(), h.clone()))
    })
    .flatten()
}

pub(crate) fn reload_settings(config: yy_config::RemoteConfig) {
    with_state(|r| {
        r.config = config;
        r.connector = None;
        r.sessions.clear();
        r.transports.clear();
        r.sftps.clear();
    });
}

pub(crate) fn protocol(
    target: &Target,
    fallback: yy_remote::xfer::Protocol,
) -> yy_remote::xfer::Protocol {
    with_state(|r| yy_remote::policy::protocol(&r.config, target, fallback)).unwrap_or(fallback)
}

pub(crate) fn agent_for(target: &Target) -> bool {
    with_state(|r| yy_remote::policy::use_agent(&r.config, target, r.use_agent)).unwrap_or(true)
}

/// Shared location for sheet I/O, workspace copies and downloads.
pub(crate) fn file_location(
    uri: &RemoteUri,
    show: &dyn Fn(&str),
) -> Result<yy_remote::transfer::Loc, String> {
    let target = uri.target();
    if agent_for(&target) {
        return session(&target, show)
            .map(|s| yy_remote::transfer::Loc::Remote(s, uri.path.clone()));
    }
    let protocol = protocol(&target, yy_remote::xfer::Protocol::Sftp);
    let listing = listing_command(&target)?;
    let transport = transport(&target, show)?;
    wait(show, move |_| {
        yy_remote::file_access::FileAccess::connect(transport, protocol)
            .map(|s| s.with_listing(listing))
    })
    .map(|s| yy_remote::transfer::Loc::Native(Arc::new(s), uri.path.clone()))
    .map_err(|e| e.to_string())
}

/// エージェントを使うかを変える（変えた後の一覧・ファイル操作から）。
pub(crate) fn set_use_agent(on: bool) {
    with_state(|r| r.use_agent = on);
}

/// `target` のファイル操作（一覧・情報・作成・名前の変更・削除）。エージェントを使う設定なら
/// エージェント（[`session`]）、でなければ SFTP（接続先に何も置かない）。
pub(crate) fn fs(target: &Target, show: &dyn Fn(&str)) -> Result<Arc<dyn RemoteFs>, String> {
    let listing = listing_command(target)?;
    let inner = base_fs(target, show)?;
    match listing {
        Some(listing) => Ok(Arc::new(yy_remote::listing::CommandListFs::new(
            inner,
            transport(target, show)?,
            listing,
        ))),
        None => Ok(inner),
    }
}
pub(crate) fn base_fs(target: &Target, show: &dyn Fn(&str)) -> Result<Arc<dyn RemoteFs>, String> {
    if agent_for(target) {
        return session(target, show).map(|s| s as Arc<dyn RemoteFs>);
    }
    if protocol(target, yy_remote::xfer::Protocol::Sftp) == yy_remote::xfer::Protocol::Scp {
        let t = transport(target, show)?;
        wait(show, move |_| yy_remote::shellfs::ShellFs::connect(t))
            .map(|f| Arc::new(f) as Arc<dyn RemoteFs>)
            .map_err(|e| e.to_string())
    } else {
        sftp_fs(target, show).map(|f| f as Arc<dyn RemoteFs>)
    }
}

pub(crate) fn listing_command(
    target: &Target,
) -> Result<Option<yy_remote::listing::ListCommand>, String> {
    with_state(|r| r.listing_command(target)).unwrap_or(Ok(None))
}

/// `target` の SFTP（接続先に何も置かない。接続・SFTP の開始は必要なときだけ）。
pub(crate) fn sftp_fs(target: &Target, show: &dyn Fn(&str)) -> Result<Arc<SftpFs>, String> {
    let cached = with_state(|r| {
        r.sftps.retain(|(_, f)| !f.is_closed());
        r.sftps
            .iter()
            .find(|(t, _)| t.same(target))
            .map(|(_, f)| f.clone())
    })
    .flatten();
    if let Some(f) = cached {
        return Ok(f);
    }
    let t = transport(target, show)?;
    show(&format!("{target} で SFTP を始めています…（Esc で中止）"));
    let r = wait(show, move |_| SftpFs::connect(t.as_ref()));
    show("");
    let f = Arc::new(r.map_err(|e| {
        format!(
            "{target} で SFTP を使えません（接続先で sftp-server が使えないなど）。\n\
             エージェントを使う設定にすると、SFTP がなくても一覧を表示できます。\n{e}"
        )
    })?);
    with_state(|r| r.sftps.push((target.clone(), f.clone())));
    Ok(f)
}

/// 転送の照合に使う、接続先のエージェントで SHA-256 を計算する関数（どのスレッドからでも
/// 呼べる）。転送に使っている接続にエージェントを配置して起動する（接続ごとに 1 つ）。
pub(crate) type BackgroundHasher =
    Arc<dyn Fn(&Arc<dyn Transport>, &[u8], u64) -> std::io::Result<Vec<u8>> + Send + Sync>;

pub(crate) fn background_hasher(target: &Target) -> BackgroundHasher {
    let agent_dir = with_state(|r| r.resolver().resolve(target).agent_dir).flatten();
    let files = AgentFiles::beside_exe();
    let target = target.clone();
    let cache: Mutex<Option<(usize, Arc<Session>)>> = Mutex::new(None);
    Arc::new(move |t, path, len| {
        let key = Arc::as_ptr(t) as *const () as usize;
        let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
        let s = match &*c {
            Some((k, s)) if *k == key && !s.is_closed() => s.clone(),
            _ => {
                let log = ConnectLog::new();
                let r = Session::start(t.clone(), &files, agent_dir.as_deref(), &log);
                save_log(&target, &log);
                let s = Arc::new(r?);
                *c = Some((key, s.clone()));
                s
            }
        };
        drop(c);
        s.hash(path, len)
    })
}

/// ポートフォワーディングの結果の 1 行（`true` なら始めた、`false` なら警告）。
pub(crate) type ForwardReport = (bool, String);

/// 接続 `t`（`target` への）でポートフォワーディングを始める（ターミナルだけが呼ぶ。エディタと
/// ファイル転送は呼ばないので、指定があっても無視される）。指定は接続設定・`~/.ssh/config` と
/// `extra`（「SSH で接続」の入力）。同じ接続で試した指定は二度は始めない。始められなかったものは
/// 警告の行にするだけで、接続はそのまま使う。結果は接続の記録にも残す。
pub(crate) fn start_forwards(
    target: &Target,
    t: &Arc<dyn Transport>,
    extra: &[yy_remote::Forward],
    note: yy_remote::ForwardNote,
) -> Vec<ForwardReport> {
    let Some(spec) = with_state(|r| r.resolver().resolve(target)) else {
        return Vec::new();
    };
    // この接続で試したもの（接続が切れたものは止めて忘れる）
    let (first, tried) = with_state(|r| {
        r.forwards
            .retain(|s| s.transport.upgrade().is_some_and(|t| !t.is_closed()));
        match r
            .forwards
            .iter()
            .find(|s| s.transport.upgrade().is_some_and(|x| Arc::ptr_eq(&x, t)))
        {
            Some(s) => (false, s.tried.clone()),
            None => (true, Vec::new()),
        }
    })
    .unwrap_or((true, Vec::new()));
    let mut wanted: Vec<yy_remote::Forward> = Vec::new();
    for f in spec.forwards.iter().chain(extra) {
        if !tried.contains(f) && !wanted.contains(f) {
            wanted.push(f.clone());
        }
    }
    let mut out = Vec::new();
    if first {
        for e in &spec.forward_errors {
            out.push((
                false,
                format!("ポートフォワーディングの指定を読めません: {e}"),
            ));
        }
    }
    let log = ConnectLog::new();
    let mut active = Vec::new();
    for f in &wanted {
        match t.forward(f, note.clone()) {
            Ok(a) => {
                log.note(format!(
                    "ポートフォワーディングを始めました: {}",
                    a.description
                ));
                out.push((true, format!("ポートフォワーディング: {}", a.description)));
                active.push(a);
            }
            Err(e) => {
                log.note(format!("ポートフォワーディング {f} を始められません: {e}"));
                out.push((
                    false,
                    format!(
                        "警告: ポートフォワーディング {f} を始められません: {e}（SSH の接続はそのまま使えます）"
                    ),
                ));
            }
        }
    }
    if !wanted.is_empty() || !out.is_empty() {
        save_log(target, &log);
    }
    with_state(|r| {
        match r
            .forwards
            .iter_mut()
            .find(|s| s.transport.upgrade().is_some_and(|x| Arc::ptr_eq(&x, t)))
        {
            Some(s) => {
                s.tried.extend(wanted);
                s._active.extend(active);
            }
            None => r.forwards.push(ForwardSet {
                transport: Arc::downgrade(t),
                tried: wanted,
                _active: active,
            }),
        }
    });
    out
}

/// パスワードを保存する設定か（`[remote] remember_passwords`）。
pub(crate) fn remember_passwords() -> bool {
    with_state(|r| r.config.remember_passwords).unwrap_or(true)
}

/// `target` への接続済みの SSH の接続（接続しない。なければ `None`）。
pub(crate) fn live_transport(target: &Target) -> Option<Arc<dyn Transport>> {
    with_state(|r| {
        if let Some(s) = r.live_session(target) {
            return Some(s.transport());
        }
        r.transports.retain(|(_, t)| !t.is_closed());
        r.transports
            .iter()
            .find(|(t, _)| t.same(target))
            .map(|(_, t)| t.clone())
    })
    .flatten()
}

/// `target` への SSH の接続（ターミナル用。エージェントは使わない）。接続済みのセッションが
/// あればその接続を使い、なければ接続する（接続中は `show` に表示）。
pub(crate) fn transport(
    target: &Target,
    show: &dyn Fn(&str),
) -> Result<Arc<dyn Transport>, String> {
    let live = with_state(|r| {
        if let Some(s) = r.live_session(target) {
            return Some(s.transport());
        }
        r.transports.retain(|(_, t)| !t.is_closed());
        r.transports
            .iter()
            .find(|(t, _)| t.same(target))
            .map(|(_, t)| t.clone())
    })
    .flatten();
    if let Some(t) = live {
        return Ok(t);
    }
    let t = connect(target, show, move |connector, spec, prompter, log| {
        connector.connect(&spec, &prompter, &log)
    })?;
    with_state(|r| r.transports.push((target.clone(), t.clone())));
    Ok(t)
}

/// 端末（PTY）に使う接続。`ssh.shell_session` のホストは、一覧・転送が使うシェル（チャネル 1 本）と
/// 分けるため、別の接続にする（チャネルを 1 本に限るゲートウェイでも端末とファイル操作を両立する。
/// WinSCP が PuTTY を別の接続で開くのと同じ）。ほかのホストは [`transport`] と同じ接続を使う。
pub(crate) fn terminal_transport(
    target: &Target,
    show: &dyn Fn(&str),
) -> Result<Arc<dyn Transport>, String> {
    if host_settings(target).is_some_and(|h| h.ssh.shell_session) {
        return connect(target, show, move |connector, spec, prompter, log| {
            connector.connect(&spec, &prompter, &log)
        });
    }
    transport(target, show)
}

/// `target` に接続する（`op` を接続中の問い合わせを受けるスレッドで行う）。接続の記録を残し、
/// 失敗したらその最後の部分を添えた説明を返す。
fn connect<T: Send + 'static>(
    target: &Target,
    show: &dyn Fn(&str),
    op: impl FnOnce(
        Arc<dyn Connector>,
        yy_remote::HostSpec,
        UiPrompter,
        Arc<ConnectLog>,
    ) -> std::io::Result<T>
    + Send
    + 'static,
) -> Result<T, String> {
    let log = Arc::new(ConnectLog::new());
    let prepared = with_state(|r| {
        log.note(format!(
            "yyeditor {}、~/.ssh/config: {}、~/.ssh/known_hosts: {}",
            env!("CARGO_PKG_VERSION"),
            if r.config.read_ssh_config {
                "読む"
            } else {
                "読まない"
            },
            if r.config.read_ssh_known_hosts {
                "読む"
            } else {
                "読まない"
            }
        ));
        match yy_remote::policy::lookup(&r.config, target) {
            Ok(Some((name, _))) if name.eq_ignore_ascii_case(&target.host) => {
                log.note(format!("yyeditor の接続設定 [remote.host.{name}] を使います"));
            }
            Ok(Some((name, _))) => log.note(format!(
                "ホスト名が同じ接続設定 [remote.host.{name}] を使います（接続名で接続しても同じです）"
            )),
            Ok(None) => {}
            Err(names) => log.note(format!(
                "ホスト名が同じ接続設定が複数あり（{}）、どれを使うか決められないので使いません。\
                 接続名で接続してください",
                names.join("、")
            )),
        }
        let spec = r.resolver().resolve(target);
        r.connector().map(|c| (c, spec))
    });
    let (connector, spec) = match prepared {
        Some(Some(p)) => p,
        Some(None) => {
            return Err("この yyeditor には SSH の機能が組み込まれていません。".into());
        }
        None => return Err("処理中のため接続できません。".into()),
    };
    show(&format!("{target} に接続しています…（Esc で中止）"));
    let prompter = UiPrompter {
        frame: SendHwnd(frame().0 as isize),
    };
    let l = log.clone();
    let r = wait(show, move |_| op(connector, spec, prompter, l));
    match r {
        Ok(v) => {
            log.note("接続しました");
            save_log(target, &log);
            show(&format!("{target} に接続しました"));
            Ok(v)
        }
        Err(e) => {
            log.note(format!("接続できませんでした: {e}"));
            let saved = save_log(target, &log);
            show("");
            let mut text = format!("{target} に接続できませんでした。\n\n{e}");
            if e.kind() != std::io::ErrorKind::Interrupted {
                text.push_str("\n\n―― 接続の記録（最後の部分）――\n");
                text.push_str(&log.tail(LOG_TAIL).join("\n"));
                if let Some(path) = saved {
                    text.push_str(&format!(
                        "\n\n記録の全体: {}\n（ヘルプ メニューの「リモート接続の記録を開く」でも開けます）",
                        path.display()
                    ));
                }
            }
            Err(text)
        }
    }
}

/// バックグラウンドのスレッドから接続する関数（転送の再接続に使う。13 章）。
pub(crate) type BackgroundConnect = Arc<
    dyn Fn(&yy_remote::log::TransferLog, u64) -> std::io::Result<Arc<dyn Transport>> + Send + Sync,
>;

/// `target` に、どのスレッドからでも接続できる関数を作る（UI スレッドで呼ぶ）。接続中の
/// 問い合わせ（パスワードなど）は UI スレッドのダイアログで尋ね、接続の記録は
/// `remote-ssh.log` と転送の記録の両方に残す。
pub(crate) fn background_connector(target: &Target) -> Result<BackgroundConnect, String> {
    let prepared = with_state(|r| {
        let spec = r.resolver().resolve(target);
        r.connector().map(|c| (c, spec))
    })
    .flatten();
    let Some((connector, spec)) = prepared else {
        return Err("SSH の機能が組み込まれていません。".into());
    };
    let prompter = UiPrompter {
        frame: SendHwnd(frame().0 as isize),
    };
    let target = target.clone();
    Ok(Arc::new(move |tlog, id| {
        let log = ConnectLog::new();
        let r = connector.connect(&spec, &prompter, &log);
        match &r {
            Ok(_) => log.note("接続しました"),
            Err(e) => log.note(format!("接続できませんでした: {e}")),
        }
        save_log(&target, &log);
        tlog.connect_log(Some(id), &log);
        r
    }))
}

/// シェル 1 本の方式の接続先で、一覧と別の接続を転送に使うための接続（ほかの方式では `None`）。
/// 一覧と転送が同じシェルを使うと、転送の間は一覧が順番を待つため。何も尋ねずに認証できる
/// （秘密鍵・保存したパスワード）ときだけつながり、つながらなければ一覧の接続で転送する。
pub(crate) fn transfer_connector(target: &Target) -> Option<BackgroundConnect> {
    if !host_settings(target).is_some_and(|h| h.ssh.shell_session) {
        return None;
    }
    let (connector, spec) =
        with_state(|r| Some((r.quiet_connector()?, r.resolver().resolve(target)))).flatten()?;
    let target = target.clone();
    Some(Arc::new(move |tlog, id| {
        let log = ConnectLog::new();
        log.note("転送に使う、一覧とは別の接続を作ります（何も尋ねずに認証できるときだけ）");
        let r = connector.connect(&spec, &yy_remote::NoPrompt, &log);
        match &r {
            Ok(_) => log.note("接続しました"),
            Err(e) => log.note(format!("別の接続は使いません: {e}")),
        }
        save_log(&target, &log);
        tlog.connect_log(Some(id), &log);
        r
    }))
}

struct ReadOnlyPasswords<T>(T);

impl<T: PasswordStore> PasswordStore for ReadOnlyPasswords<T> {
    fn load(&self, key: &str) -> Option<yy_remote::SavedPassword> {
        self.0.load(key)
    }
    fn save(&self, _: &str, _: &yy_remote::SavedPassword) -> std::io::Result<()> {
        Ok(())
    }
    fn delete(&self, _: &str) {}
}

/// 手元の日時（記録の行の先頭。`2026-10-06 12:34:56.789`）。
pub(crate) fn local_clock() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

/// 資格情報マネージャーに保存したパスワードを確かめて削除する（ヘルプ メニュー）。
pub(crate) fn forget_passwords(owner: HWND) {
    use yy_remote::PasswordStore;
    let store = WindowsCredentials;
    let keys = store.keys();
    if keys.is_empty() {
        crate::util::info_box(
            owner,
            "保存したリモート接続のパスワード・パスフレーズはありません。",
        );
        return;
    }
    let shown: Vec<&str> = keys.iter().take(20).map(String::as_str).collect();
    let more = if keys.len() > shown.len() {
        format!("\n…ほか {} 件", keys.len() - shown.len())
    } else {
        String::new()
    };
    let text = format!(
        "Windows の資格情報マネージャーに保存した、次の {} 件のパスワード・パスフレーズを削除しますか？\n\n{}{more}\n\n\
         削除すると、次に接続するときに尋ねます。",
        keys.len(),
        shown.join("\n")
    );
    if message_box(owner, &text, MB_OKCANCEL | MB_ICONQUESTION) != IDOK {
        return;
    }
    for k in &keys {
        store.delete(k);
    }
    let left = store.keys().len();
    if left == 0 {
        crate::util::info_box(owner, "保存したパスワード・パスフレーズを削除しました。");
    } else {
        message_box(
            owner,
            &format!("{left} 件を削除できませんでした。"),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// 接続に失敗したときに知らせる、接続の記録の行数
const LOG_TAIL: usize = 12;

/// 接続の記録のファイル（`%APPDATA%\yyeditor\logs\remote-ssh.log`）。
pub(crate) fn log_path() -> Option<PathBuf> {
    Some(yy_config::config_dir()?.join("logs").join("remote-ssh.log"))
}

/// 接続の記録をファイルに追記する。書けたらファイルのパスを返す（書けなくても接続は続ける）。
fn save_log(target: &Target, log: &ConnectLog) -> Option<PathBuf> {
    let path = log_path()?;
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let header = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {target}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    yy_remote::log::append_to_file(&path, &header, log)
        .ok()
        .map(|()| path)
}

// ---- 開く ---------------------------------------------------------------------------

/// 開き方。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenAs {
    /// 新しいタブで（既に開いていればそのタブへ）
    NewTab,
    /// 作業中のタブの文書を開き直す（文字コードの指定・バイナリとして）
    Replace,
}

/// 接続先のファイルを取り寄せて開く。
pub(crate) fn open(
    owner: HWND,
    uri: &RemoteUri,
    encoding: Option<Encoding>,
    raw: bool,
    how: OpenAs,
) -> Result<(), String> {
    let location = PathBuf::from(uri.to_string());
    if how == OpenAs::NewTab
        && encoding.is_none()
        && !raw
        && with_app(|a| a.focus_location(&location)) == Some(true)
    {
        return Ok(());
    }
    let session = editor_connection(&uri.target(), &show_status)?;
    let path = uri.path.clone();
    let p = path.clone();
    let s = session.clone();
    let info = wait(&show_status, move |_| s.stat(&p)).map_err(|e| describe(uri, &e))?;
    if info.is_dir() {
        return Err(format!("{uri}\n\nフォルダは開けません。"));
    }
    if info.len() > LARGE_FILE {
        let text = format!(
            "{uri} は {} あります。\n\n今のところ、リモートのファイルは全体を取り寄せてから開きます。\
             続けますか？",
            human_size(info.len())
        );
        if message_box(owner, &text, MB_OKCANCEL | MB_ICONQUESTION) != IDOK {
            return Ok(());
        }
    }
    let cache = yy_io::temp_path("remote");
    let c = cache.clone();
    let total = info.len();
    let r = wait(&show_status, move |work| -> std::io::Result<FileInfo> {
        let mut out = BufWriter::with_capacity(1 << 20, std::fs::File::create(&c)?);
        let info = session.download(&path, &mut out, &mut |done, _| {
            work.report(format!(
                "取り寄せています… {} / {}（Esc で中止）",
                group_digits(done),
                group_digits(total)
            ));
            !work.cancelled()
        })?;
        out.flush()?;
        Ok(info)
    });
    let info = match r {
        Ok(i) => i,
        Err(e) => {
            let _ = std::fs::remove_file(&cache);
            show_status("");
            if e.kind() == std::io::ErrorKind::Interrupted {
                show_status("開くのを中止しました");
                return Ok(());
            }
            return Err(describe(uri, &e));
        }
    };
    let name = yy_proto::display_path(yy_proto::file_name(&uri.path));
    let remote = RemoteFile {
        uri: uri.to_string(),
        name,
        id: Some(info.id),
    };
    let r = with_app(|a| {
        let opts = a.open_options(&location, encoding, raw);
        let doc = Document::open_remote(&cache, &opts, remote).map_err(|e| describe(uri, &e))?;
        match how {
            OpenAs::NewTab => a.add_document(doc),
            OpenAs::Replace => a.set_document(doc),
        }
        set_last(uri.clone());
        a.show_status_message("");
        Ok::<_, String>(())
    });
    match r {
        Some(r) => r?,
        None => {
            let _ = std::fs::remove_file(&cache);
            return Err("処理中のため開けません。".into());
        }
    }
    crate::recentdlg::remember(&location);
    Ok(())
}

fn describe(uri: &RemoteUri, e: &std::io::Error) -> String {
    let what = match e.kind() {
        std::io::ErrorKind::NotFound => "ファイルが見つかりません。".to_owned(),
        std::io::ErrorKind::PermissionDenied => format!("アクセスが拒否されました。\n{e}"),
        _ => e.to_string(),
    };
    format!("{uri}\n\n{what}")
}

// ---- 保存 ---------------------------------------------------------------------------

/// リモートのファイルへの保存先。
#[derive(Clone)]
pub(crate) struct RemoteDest {
    pub(crate) uri: RemoteUri,
    pub(crate) session: Arc<EditorConnection>,
    /// 開いた（前回保存した）ときのファイル。これと違えば外部で変更されている
    pub(crate) expected: Option<FileId>,
    /// 外部で変更されていても置き換える
    pub(crate) force: bool,
}

impl RemoteDest {
    pub(crate) fn file(&self) -> RemoteFile {
        RemoteFile {
            uri: self.uri.to_string(),
            name: yy_proto::display_path(yy_proto::file_name(&self.uri.path)),
            id: None,
        }
    }

    /// 保存の内容を送り出す処理（バックグラウンドの保存ジョブから呼ばれる）。
    pub(crate) fn upload(&self) -> Upload {
        let session = self.session.clone();
        let path = self.uri.path.clone();
        let expected = self.expected;
        let force = self.force;
        Box::new(move |local, progress| {
            if let EditorConnection::Native(access) = session.as_ref() {
                return access
                    .upload(local, &path, expected, force, &mut |n, _| progress(n))?
                    .map(|i| i.id)
                    .ok_or_else(|| {
                        SaveError::Conflict(
                            "保存先が開いた後に変更されたか、同じ名前のファイルがあります。".into(),
                        )
                    });
            }
            let EditorConnection::Agent(session) = session.as_ref() else {
                unreachable!()
            };
            let mut f = std::fs::File::open(local)?;
            match session.upload(&mut f, &path, expected, progress)? {
                UploadOutcome::Saved(info) => Ok(info.id),
                UploadOutcome::Conflict { pending, .. } if force => {
                    Ok(pending.force().map_err(SaveError::Io)?.id)
                }
                UploadOutcome::Conflict { current, .. } => {
                    let msg = match (current, expected) {
                        (Some(_), None) => "保存先に同じ名前のファイルがあります。",
                        _ => {
                            "保存先のファイルが、開いたあとで（ほかの人やプログラムによって）変更されています。"
                        }
                    };
                    Err(SaveError::Conflict(msg.into()))
                }
            }
        })
    }
}

/// 作業中の文書の保存先（上書き保存）。
pub(crate) fn current_dest(file: &RemoteFile) -> Result<RemoteDest, String> {
    let uri = RemoteUri::parse(&file.uri)
        .ok_or_else(|| format!("場所が正しくありません: {}", file.uri))?;
    let session = editor_connection(&uri.target(), &show_status)?;
    Ok(RemoteDest {
        uri,
        session,
        expected: file.id,
        force: false,
    })
}

/// リモートのフォルダの中身（ワークスペースのサイドバー用）。項目のパスは `ssh://…`。
/// フォルダを先に名前順、[`workspace::EXCLUDED`] を除き、[`workspace::MAX_ENTRIES`] を超えた数も返す。
pub(crate) fn list_dir(dir: &RemoteUri) -> Result<(Vec<workspace::Entry>, usize), String> {
    let fs = fs(&dir.target(), &show_status)?;
    let path = dir.path.clone();
    let listed = wait(&show_status, move |_| fs.read_dir(&path));
    show_status("");
    let items = listed.map_err(|e| describe(dir, &e))?;
    let mut entries = Vec::new();
    let mut skipped = 0;
    for e in items {
        let name = yy_proto::display_path(&e.name);
        if workspace::EXCLUDED.contains(&name.as_str()) {
            continue;
        }
        if entries.len() >= workspace::MAX_ENTRIES {
            skipped += 1;
            continue;
        }
        let child = RemoteUri {
            path: yy_proto::join_path(&dir.path, &e.name),
            ..dir.clone()
        };
        entries.push(workspace::Entry {
            name,
            path: PathBuf::from(child.to_string()),
            is_dir: e.info.as_ref().is_some_and(|i| i.is_dir()),
        });
    }
    workspace::sort_entries(&mut entries);
    Ok((entries, skipped))
}

/// 接続先 `uri` でファイル操作をする（接続していなければ接続する。待つ間は進みを表示する）。
pub(crate) fn file_op<T: Send + 'static>(
    uri: &RemoteUri,
    label: &str,
    f: impl FnOnce(&Arc<EditorConnection>) -> std::io::Result<T> + Send + 'static,
) -> Result<T, String> {
    let session = editor_connection(&uri.target(), &show_status)?;
    show_status(label);
    let r = wait(&show_status, move |_| f(&session));
    show_status("");
    r.map_err(|e| e.to_string())
}

/// `ssh://` の場所を開く（履歴・ブックマーク・コマンドラインから）。
pub(crate) fn open_location(
    owner: HWND,
    path: &Path,
    encoding: Option<Encoding>,
) -> Result<(), String> {
    let uri = path
        .to_str()
        .and_then(RemoteUri::parse)
        .ok_or_else(|| format!("場所が正しくありません: {}", path.display()))?;
    open(owner, &uri, encoding, false, OpenAs::NewTab)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_and_agent_policy_are_scoped_to_alias_not_physical_gateway() {
        struct Restore(Option<RemoteState>);
        impl Drop for Restore {
            fn drop(&mut self) {
                STATE.with(|s| *s.borrow_mut() = self.0.take());
            }
        }
        let config = yy_config::Config::from_toml(
            r#"
            [remote.host.scp_target]
            hostname = "gateway.example"
            protocol = "scp"
            [remote.host.sftp_target]
            hostname = "gateway.example"
            protocol = "sftp"
            [remote.host.legacy]
            hostname = "gateway.example"
        "#,
        )
        .unwrap();
        let _restore =
            Restore(STATE.with(|s| s.replace(Some(RemoteState::new(None, config.remote)))));
        let target = |s| Target::parse(s).unwrap();
        use yy_remote::xfer::Protocol;
        assert_eq!(
            protocol(&target("ScP_TaRgEt"), Protocol::Sftp),
            Protocol::Scp
        );
        assert_eq!(
            protocol(&target("sftp_target"), Protocol::Scp),
            Protocol::Sftp
        );
        assert!(!agent_for(&target("scp_target")));
        assert!(!agent_for(&target("sftp_target")));
        assert!(agent_for(&target("legacy")));
        assert_eq!(protocol(&target("legacy"), Protocol::Sftp), Protocol::Sftp);
        assert_eq!(
            protocol(&target("gateway.example"), Protocol::Sftp),
            Protocol::Sftp
        );
    }

    #[test]
    fn listing_commands_are_scoped_to_the_requested_host_alias() {
        let config = yy_config::Config::from_toml(
            r#"
            [remote.host.first]
            hostname = "same.example"
            list_command = "ls -1A"
            [remote.host.second]
            hostname = "same.example"
            list_command = "custom --zero"
            list_format = "nul"
            [remote.host.invalid]
            list_format = "nul"
        "#,
        )
        .unwrap();
        let r = RemoteState::new(None, config.remote);
        let list = |name| r.listing_command(&Target::parse(name).unwrap());
        assert_eq!(list("first").unwrap(), list("FIRST").unwrap());
        assert_ne!(list("first").unwrap(), list("second").unwrap());
        assert!(list("same.example").unwrap().is_none());
        assert!(list("unconfigured").unwrap().is_none());
        assert!(list("invalid").is_err());
    }

    #[test]
    fn lists_ssh_config_hosts() {
        let text = "Host build web\n  HostName x\nHost *.example.com !bad\nhost \"quoted\"\n";
        assert_eq!(ssh_config_hosts(text), ["build", "web", "quoted"]);
    }
}

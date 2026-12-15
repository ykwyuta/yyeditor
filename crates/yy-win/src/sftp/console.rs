//! `yysftpcmd`: スクリプト・対話のコマンドで転送する（WinSCP の `winscp.com` に当たる）。
//!
//! ```text
//! yysftpcmd /script=転送.txt            # ファイルのコマンドを順に（UTF-8）
//! yysftpcmd /command "open sftp://yamada@build01/" "get *.log" "exit"
//! yysftpcmd                              # 対話（yysftp> に 1 行ずつ）
//! ```
//!
//! 接続は yysftp と同じ設定（接続先ごとの方式・ゲートウェイ・一覧のコマンド・保存したパスワード）
//! を使う。パスワード・ホスト鍵の確認はダイアログで尋ねる。コマンドは [`yy_remote::script`]。

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;
use yy_config::Config;
use yy_remote::script::{Conn, Opener, Script};
use yy_remote::uri::Target;
use yy_remote::xfer::Protocol;
use yy_remote::{RemoteFs, RemoteUri};

/// コマンドラインの指定。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ConsoleArgs {
    /// `/script=ファイル`
    pub script: Option<PathBuf>,
    /// `/command` の後のコマンド
    pub commands: Vec<String>,
    /// `/help`
    pub help: bool,
}

impl ConsoleArgs {
    /// `/script=…`・`-script=…`・`/script …`、`/command …`（以降はすべてコマンド）。
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<ConsoleArgs, String> {
        let mut out = ConsoleArgs::default();
        let mut args = args.into_iter();
        while let Some(a) = args.next() {
            let Some(sw) = a.strip_prefix('/').or_else(|| a.strip_prefix('-')) else {
                return Err(format!(
                    "{a} を読めません（/script=ファイル か /command を使います）"
                ));
            };
            let sw = sw.trim_start_matches('-');
            let (name, value) = match sw.split_once(['=', ':']) {
                Some((n, v)) => (n.to_lowercase(), Some(v.to_owned())),
                None => (sw.to_lowercase(), None),
            };
            match name.as_str() {
                "script" => {
                    let v = value
                        .or_else(|| args.next())
                        .ok_or("/script にファイルを指定してください")?;
                    out.script = Some(PathBuf::from(v));
                }
                "command" => {
                    out.commands.extend(value);
                    out.commands.extend(args.by_ref());
                }
                "help" | "?" | "h" => out.help = true,
                // WinSCP の設定ファイル・ログの指定は使わない
                "ini" | "log" | "loglevel" | "nointeractiveinput" | "console" => {}
                other => return Err(format!("/{other} は使えません")),
            }
        }
        Ok(out)
    }
}

const HELP: &str = "\
yysftpcmd /script=ファイル        ファイルのコマンドを順に実行する（UTF-8）
yysftpcmd /command \"コマンド\" …   コマンドを順に実行する
yysftpcmd                         対話（1 行ずつ。exit で終わる）

コマンド: open close exit echo option pwd cd ls lpwd lcd lls get put rm rmdir mkdir mv cp
          chmod chown ln stat checksum call synchronize
例:       open sftp://yamada@build01/home/yamada   （scp:// なら SCP）
          get -neweronly *.log C:\\logs\\
          put -delete \"report 1.txt\"
          synchronize remote -delete -filemask=\"*|.git/\" C:\\work /home/yamada/work
終了コード: すべて成功なら 0、失敗があれば 1";

/// 問い合わせを受けるだけの隠れたウィンドウ。
unsafe extern "system" fn host_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == crate::remote::WM_APP_REMOTE_PROMPT {
        crate::remote::on_prompt(hwnd, lparam);
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn status(text: &str) {
    if !text.is_empty() {
        eprintln!("{text}");
    }
}

/// yysftp と同じ設定で接続する。
struct UiOpener {
    default: Protocol,
    /// `[transfer]`（接続先の設定がない項目の既定）
    transfer: yy_config::TransferConfig,
}

impl Opener for UiOpener {
    fn open(&self, spec: &str) -> io::Result<Conn> {
        let (scheme, rest) = match spec.split_once("://") {
            Some((s, r)) => (Some(s.to_lowercase()), r),
            None => (None, spec),
        };
        let forced = match scheme.as_deref() {
            Some("sftp") => Some(Protocol::Sftp),
            Some("scp") => Some(Protocol::Scp),
            Some("ssh") | None => None,
            Some(other) => {
                return Err(io::Error::other(format!(
                    "{other}:// は使えません（sftp・scp・ssh）"
                )));
            }
        };
        let (target, dir) = parse_place(rest)
            .ok_or_else(|| io::Error::other(format!("接続先（{spec}）を読めません")))?;
        // シェル 1 本の方式の接続先は SFTP を使えない（ゲートウェイが拒否する）ので、sftp:// でも SCP
        let shell_session =
            crate::remote::host_settings(&target).is_some_and(|h| h.ssh.shell_session);
        let protocol = match forced {
            Some(Protocol::Sftp) if shell_session => {
                status(&format!(
                    "{target} はシェル 1 本の方式（shell_session）の接続先なので、SCP で転送します"
                ));
                Protocol::Scp
            }
            Some(p) => p,
            None => crate::remote::protocol(&target, self.default),
        };
        let tuning = crate::remote::tuning(&target, &self.transfer);
        let to_io = io::Error::other;
        let transport = crate::remote::transport(&target, &status).map_err(to_io)?;
        let fs: Arc<dyn RemoteFs> = match protocol {
            Protocol::Scp => {
                let t = transport.clone();
                crate::remote::wait(&status, move |_| yy_remote::shellfs::ShellFs::connect(t))
                    .map(|f| Arc::new(f) as Arc<dyn RemoteFs>)?
            }
            Protocol::Sftp => {
                crate::remote::sftp_fs(&target, &status).map_err(to_io)? as Arc<dyn RemoteFs>
            }
        };
        let fs = match crate::remote::listing_command(&target).map_err(to_io)? {
            Some(listing) => Arc::new(yy_remote::listing::CommandListFs::new(
                fs,
                transport.clone(),
                listing,
            )) as Arc<dyn RemoteFs>,
            None => fs,
        };
        Ok(Conn {
            spec: spec.to_owned(),
            target,
            transport,
            fs,
            protocol,
            initial_dir: dir,
            tuning: Some(tuning),
        })
    }
}

/// `ユーザー@ホスト[:ポート][/パス]`・`ユーザー@ホスト:/パス` を読む。
fn parse_place(rest: &str) -> Option<(Target, Option<Vec<u8>>)> {
    if let Some(uri) = RemoteUri::parse(&format!("ssh://{rest}")) {
        let dir = (uri.path != b"/" || rest.ends_with('/')).then(|| uri.path.clone());
        return Some((uri.target(), dir));
    }
    if let Some((host, path)) = rest.split_once(":/") {
        return Some((Target::parse(host)?, Some(format!("/{path}").into_bytes())));
    }
    Some((Target::parse(rest)?, None))
}

/// `yysftpcmd` を動かし、終了コードを返す。
pub fn run_sftp_console(
    args: impl IntoIterator<Item = String>,
    ssh: Option<yy_remote::ConnectorFactory>,
) -> i32 {
    crate::util::set_app_name("yysftp");
    let args = match ConsoleArgs::parse(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("yysftpcmd: {e}\n\n{HELP}");
            return 1;
        }
    };
    if args.help {
        println!("{HELP}");
        return 0;
    }
    let lines: Option<Vec<String>> = match &args.script {
        Some(path) => match std::fs::read(path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                Some(
                    text.trim_start_matches('\u{feff}')
                        .lines()
                        .map(str::to_owned)
                        .collect(),
                )
            }
            Err(e) => {
                eprintln!("yysftpcmd: {} を読めません: {e}", path.display());
                return 1;
            }
        },
        None if !args.commands.is_empty() => Some(args.commands.clone()),
        None => None,
    };
    let frame = match unsafe { host_window() } {
        Ok(f) => f,
        Err(e) => {
            eprintln!("yysftpcmd: {e}");
            return 1;
        }
    };
    let (config, error) = Config::load();
    if let Some(e) = error {
        eprintln!("yysftpcmd: 設定を読めませんでした（既定の設定で続けます）: {e}");
    }
    crate::remote::install(
        crate::remote::RemoteState::new(ssh, config.remote.clone()),
        crate::remote::Host { frame, status },
    );
    crate::remote::set_use_agent(false);
    let opener = UiOpener {
        default: if config.transfer.protocol.eq_ignore_ascii_case("scp") {
            Protocol::Scp
        } else {
            Protocol::Sftp
        },
        transfer: config.transfer.clone(),
    };
    let mut stdout = io::stdout();
    let mut script = Script::new(&opener, &mut stdout);
    script.scp_chunk = u64::from(config.transfer.scp_chunk_mb.max(1)) << 20;
    script.speed_limit = config.transfer.speed_limit_kb.saturating_mul(1024);
    let code = match lines {
        Some(lines) => script.run_lines(lines),
        None => {
            script.set_interactive(true);
            interactive(&mut script)
        }
    };
    unsafe {
        let _ = DestroyWindow(frame);
    }
    code
}

fn interactive(script: &mut Script) -> i32 {
    let stdin = io::stdin();
    let mut line = String::new();
    loop {
        print!("yysftp> ");
        let _ = io::stdout().flush();
        line.clear();
        match stdin.lock().read_line(&mut line) {
            Ok(0) | Err(_) => return script.run_lines(std::iter::empty()),
            Ok(_) => {}
        }
        if let yy_remote::script::Flow::Exit(code) = script.run_line(&line) {
            return code;
        }
    }
}

unsafe fn host_window() -> windows::core::Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_proc),
            hInstance: instance,
            lpszClassName: w!("yysftpcmd"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("yysftpcmd"),
            w!("yysftp"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parses_arguments() {
        let a = ConsoleArgs::parse(strings(&["/script=C:\\a b\\x.txt"])).unwrap();
        assert_eq!(a.script, Some(PathBuf::from("C:\\a b\\x.txt")));
        let a = ConsoleArgs::parse(strings(&["-script", "x.txt", "/ini=nul"])).unwrap();
        assert_eq!(a.script, Some(PathBuf::from("x.txt")));
        let a = ConsoleArgs::parse(strings(&["/command", "open a@b", "get /x", "exit"])).unwrap();
        assert_eq!(a.commands, ["open a@b", "get /x", "exit"]);
        assert!(ConsoleArgs::parse(strings(&["/nosuch"])).is_err());
        assert!(ConsoleArgs::parse(strings(&["/?"])).unwrap().help);
    }

    #[test]
    fn parses_places() {
        let (t, d) = parse_place("yamada@build01:2222/home/yamada").unwrap();
        assert_eq!(
            (t.user.as_deref(), t.host.as_str(), t.port),
            (Some("yamada"), "build01", Some(2222))
        );
        assert_eq!(d.as_deref(), Some(&b"/home/yamada"[..]));
        let (t, d) = parse_place("build01").unwrap();
        assert_eq!((t.host.as_str(), d), ("build01", None));
        let (_, d) = parse_place("build01/").unwrap();
        assert_eq!(d.as_deref(), Some(&b"/"[..]));
        let (t, d) = parse_place("yamada@build01:/var/log").unwrap();
        assert_eq!(
            (t.host.as_str(), d.as_deref()),
            ("build01", Some(&b"/var/log"[..]))
        );
    }
}

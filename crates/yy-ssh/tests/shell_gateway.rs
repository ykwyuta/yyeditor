//! 実際の SSH 通信で、exec・subsystem・PTY を拒否し、1 つの接続に session チャネルを 1 本しか開かせず、
//! 手元の EOF を中継しないゲートウェイを模擬する。WinSCP の SCP と同じ「シェル 1 本」の方式
//! （`ssh.shell_session`）で、一覧・SCP の送受信ができることを確かめる。
//! ゲートウェイの先は手元の `sh`（と `scp`・GNU の find/stat）。
#![cfg(unix)]

use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::keys::{Algorithm, PrivateKey};
use russh::server::{self, Auth, Msg, Session};
use russh::{Channel, ChannelId, ChannelOpenFailure};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use yy_remote::ssh_config::{HostOverride, Resolver};
use yy_remote::{ConnectLog, Connector, HostKeyQuestion, Prompter, RemoteFs};

struct Gateway {
    channel: Option<Channel<Msg>>,
    opened: usize,
    events: Arc<Mutex<Vec<String>>>,
}

impl server::Handler for Gateway {
    type Error = russh::Error;

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _: &str,
        _: &str,
        response: Option<server::Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        match response {
            Some(mut r) => Ok(if r.next().as_deref() == Some(b"pw") {
                Auth::Accept
            } else {
                Auth::reject()
            }),
            None => Ok(Auth::Partial {
                name: "Gateway".into(),
                instructions: String::new().into(),
                prompts: vec![("Password".into(), false)].into(),
            }),
        }
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.opened += 1;
        self.events
            .lock()
            .unwrap()
            .push(format!("open:{}", self.opened));
        if self.opened > 1 {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
        } else {
            self.channel = Some(channel);
            reply.accept().await;
        }
        Ok(())
    }

    async fn pty_request(
        &mut self,
        id: ChannelId,
        _: &str,
        _: u32,
        _: u32,
        _: u32,
        _: u32,
        _: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.events.lock().unwrap().push("pty".into());
        session.channel_failure(id)?;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        id: ChannelId,
        _: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.events.lock().unwrap().push("exec".into());
        session.channel_failure(id)?;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        _: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.events.lock().unwrap().push("subsystem".into());
        session.channel_failure(id)?;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        id: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.events.lock().unwrap().push("shell".into());
        let Some(channel) = self.channel.take() else {
            session.channel_failure(id)?;
            return Ok(());
        };
        session.channel_success(id)?;
        tokio::spawn(async move {
            let mut child = tokio::process::Command::new("sh")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            let mut stdout = child.stdout.take().unwrap();
            let (mut r, mut w) = tokio::io::split(channel.into_stream());
            w.write_all(b"*** Access gateway: all operations are recorded ***\r\n")
                .await
                .unwrap();
            let down = tokio::spawn(async move {
                let mut buf = vec![0u8; 32 << 10];
                while let Ok(n) = stdout.read(&mut buf).await {
                    if n == 0 || w.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                    let _ = w.flush().await;
                }
            });
            let mut buf = vec![0u8; 32 << 10];
            // 手元の EOF は中継しない（シェルの標準入力は開いたまま）
            while let Ok(n) = r.read(&mut buf).await {
                if n == 0 || stdin.write_all(&buf[..n]).await.is_err() {
                    break;
                }
            }
            let _ = down.await;
            drop(stdin);
            let _ = child.kill().await;
        });
        Ok(())
    }
}

struct Server {
    port: u16,
    events: Arc<Mutex<Vec<String>>>,
    _rt: tokio::runtime::Runtime,
}

impl Server {
    fn new() -> Server {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let config = Arc::new(server::Config {
            keys: vec![PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()],
            auth_rejection_time: Duration::ZERO,
            ..Default::default()
        });
        let events = Arc::new(Mutex::new(Vec::new()));
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let ev = events.clone();
        rt.spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let h = Gateway {
                    channel: None,
                    opened: 0,
                    events: ev.clone(),
                };
                let config = config.clone();
                tokio::spawn(async move {
                    if let Ok(s) = server::run_stream(config, socket, h).await {
                        let _ = s.await;
                    }
                });
            }
        });
        Server {
            port,
            events,
            _rt: rt,
        }
    }
}

struct Answers;
impl Prompter for Answers {
    fn confirm_host_key(&self, _: &HostKeyQuestion) -> bool {
        true
    }
    fn password(&self, _: &str) -> Option<String> {
        Some("pw".into())
    }
    fn passphrase(&self, _: &Path) -> Option<String> {
        None
    }
    fn keyboard_interactive(
        &self,
        _: &str,
        _: &str,
        _: &str,
        q: &[(String, bool)],
    ) -> Option<Vec<String>> {
        Some(vec!["pw".into(); q.len()])
    }
}

fn has(cmd: &str) -> bool {
    std::process::Command::new("sh")
        .args(["-c", &format!("command -v {cmd}")])
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn shell_session_lists_and_transfers_through_a_single_shell_channel() {
    if !has("scp") || !has("find") {
        eprintln!("scp・find がないため飛ばします");
        return;
    }
    let server = Server::new();
    let dir = tempfile::tempdir().unwrap();
    let connector = yy_ssh::SshConnector::new(&yy_remote::ConnectorOptions {
        known_hosts: dir.path().join("known_hosts"),
        extra_known_hosts: vec![],
        keepalive: Duration::from_secs(15),
        passwords: None,
    });
    let mut resolver = Resolver::default();
    resolver.hosts.push((
        "gw".into(),
        HostOverride {
            hostname: Some("127.0.0.1".into()),
            port: Some(server.port),
            user: Some("operator@target-user@target-host".into()),
            ..Default::default()
        },
    ));
    let mut spec = resolver.resolve(&yy_remote::uri::Target::parse("gw").unwrap());
    spec.ssh.shell_session = true;
    spec.ssh.public_key_auth = false;
    spec.identity_files.clear();
    let t = connector
        .connect(&spec, &Answers, &ConnectLog::default())
        .unwrap();

    let data: Vec<u8> = (0..1_500_000u32).map(|i| (i * 31 % 256) as u8).collect();
    let remote_dir = dir.path().join("remote dir");
    std::fs::create_dir(&remote_dir).unwrap();
    let path = remote_dir.join("データ 'q'.bin");
    let p = path.as_os_str().as_bytes();
    yy_remote::scp::upload(
        t.as_ref(),
        p,
        0o640,
        data.len() as u64,
        &mut &data[..],
        &mut |_| true,
    )
    .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), data);
    let mut got = Vec::new();
    yy_remote::scp::download(t.as_ref(), p, 0, &mut got, &mut |_| true).unwrap();
    assert_eq!(got, data);
    let mut tail = Vec::new();
    yy_remote::scp::download(t.as_ref(), p, 1_000_000, &mut tail, &mut |_| true).unwrap();
    assert_eq!(tail, &data[1_000_000..]);

    let fs = yy_remote::shellfs::ShellFs::connect(t.clone()).unwrap();
    let fs: &dyn RemoteFs = &fs;
    let names: Vec<Vec<u8>> = fs
        .read_dir(remote_dir.as_os_str().as_bytes())
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, vec!["データ 'q'.bin".as_bytes().to_vec()]);
    let renamed = remote_dir.join("b.bin");
    fs.rename(p, renamed.as_os_str().as_bytes()).unwrap();
    assert!(renamed.is_file());
    fs.remove(renamed.as_os_str().as_bytes(), false).unwrap();
    assert!(!renamed.exists());
    assert!(!t.is_closed());

    let events = server.events.lock().unwrap().clone();
    assert_eq!(
        events.iter().filter(|e| e.starts_with("open:")).count(),
        1,
        "{events:?}"
    );
    assert!(events.iter().any(|e| e == "shell"), "{events:?}");
    assert!(
        !events
            .iter()
            .any(|e| e == "exec" || e == "subsystem" || e == "pty"),
        "{events:?}"
    );
}

//! Receive hooks use provider arrival order and a durable per-account checkpoint.

mod process;
mod queue;
pub use queue::Worker;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{Read, Seek},
    os::windows::process::CommandExt,
    path::{Component, Path, PathBuf, Prefix},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use yymail::{Account, Error, Message, MessageKey, Page, Provider, Result, Summary};

use crate::{backend::Mailboxes, storage::Store};
use queue::{Payload, Queue};

const MAX_PAGES: usize = 20;
const MAX_CONFIG_BYTES: usize = 128 * 1024;
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(30);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    hooks: Vec<Hook>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hook {
    id: String,
    #[serde(default)]
    enabled: bool,
    executable: PathBuf,
    script: PathBuf,
    #[serde(default)]
    arguments: Vec<String>,
    #[serde(default)]
    from_contains: String,
    #[serde(default)]
    subject_contains: String,
}

#[derive(Default, Deserialize, Serialize)]
struct Checkpoint {
    mailbox_version: Option<u32>,
    position: u64,
    seen_at_position: HashSet<String>,
    completed_hooks: HashMap<String, HashSet<String>>,
}

impl Checkpoint {
    fn contains(&self, position: u64, id: &str) -> bool {
        position < self.position
            || (position == self.position && self.seen_at_position.contains(id))
    }

    fn finish(&mut self, position: u64, id: &str) {
        if position > self.position {
            self.position = position;
            self.seen_at_position.clear();
        }
        self.seen_at_position.insert(id.into());
        self.completed_hooks.remove(id);
    }
}

pub struct Report {
    pub queued: usize,
    pub initialized: bool,
}

impl Report {
    fn new() -> Self {
        Self {
            queued: 0,
            initialized: false,
        }
    }
}

fn problem(message: impl Into<String>) -> Error {
    Error::Message(message.into())
}

fn read_config(store: &Store, id: &str) -> Result<Config> {
    use std::io::ErrorKind;
    let file = match File::open(store.receive_path(id)?) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Config::default()),
        Err(_) => return Err(problem("受信スクリプトの設定を開けませんでした。")),
    };
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| problem("受信スクリプトの設定を読み込めませんでした。"))?;
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(problem("受信スクリプトの設定は 128 KiB までです。"));
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    serde_json::from_slice(bytes).map_err(|error| {
        problem(format!(
            "受信スクリプトの設定を確認してください（{} 行目）。",
            error.line()
        ))
    })
}

pub fn configured(store: &Store, id: &str) -> bool {
    match read_config(store, id) {
        Ok(config) => config.hooks.iter().any(|hook| hook.enabled),
        Err(_) => true,
    }
}

fn local_absolute(path: &Path) -> bool {
    path.is_absolute()
        && matches!(path.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
}

impl Config {
    fn enabled(self) -> Result<Vec<Hook>> {
        let hooks: Vec<_> = self.hooks.into_iter().filter(|hook| hook.enabled).collect();
        if hooks.len() > 16 {
            return Err(problem("有効な受信スクリプトは 16 件までです。"));
        }
        let mut ids = HashSet::new();
        for hook in &hooks {
            if hook.id.is_empty()
                || hook.id.len() > 64
                || !hook
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                || !ids.insert(&hook.id)
            {
                return Err(problem(
                    "スクリプトの ID は重複しない半角英数字、ハイフン、アンダースコアで指定してください。",
                ));
            }
            if hook.from_contains.trim().is_empty() && hook.subject_contains.trim().is_empty() {
                return Err(problem(format!(
                    "受信スクリプト {} に差出人または件名のフィルターを指定してください。",
                    hook.id
                )));
            }
            if !local_absolute(&hook.executable)
                || !local_absolute(&hook.script)
                || !hook
                    .executable
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            {
                return Err(problem(format!(
                    "受信スクリプト {} の実行ファイル（.exe）とスクリプトをローカルの絶対パスで指定してください。",
                    hook.id
                )));
            }
        }
        Ok(hooks)
    }
}

fn arrival(mail: &Summary, imap: bool) -> Result<u64> {
    let position = if imap {
        mail.key
            .mailbox_version
            .and_then(|_| mail.key.id.parse().ok())
    } else {
        mail.received_millis
    };
    position.ok_or_else(|| problem("サーバーから受信順序を取得できませんでした。"))
}

fn unix_millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |duration| {
        u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
    })
}

fn initial(page: &Page, imap: bool, now: u64) -> Result<Checkpoint> {
    let mut checkpoint = Checkpoint {
        mailbox_version: page
            .messages
            .first()
            .and_then(|mail| mail.key.mailbox_version),
        position: if imap { 0 } else { now },
        ..Checkpoint::default()
    };
    for mail in &page.messages {
        let position = arrival(mail, imap)?;
        if position >= checkpoint.position {
            checkpoint.finish(position, &mail.key.id);
        }
    }
    Ok(checkpoint)
}

pub fn sync(
    mail: &mut Mailboxes,
    account_id: &str,
    folder: &str,
    first: &Page,
    started: SystemTime,
) -> Result<Report> {
    let store = mail.store.clone();
    let hooks = read_config(&store, account_id)?.enabled()?;
    let mut report = Report::new();
    if hooks.is_empty() {
        return Ok(report);
    }
    let _lock = store.receive_lock(account_id)?;
    let account = store
        .settings()?
        .accounts
        .into_iter()
        .find(|candidate| candidate.id == account_id)
        .ok_or_else(|| problem("受信スクリプトの対象アカウントが見つかりません。"))?;
    let imap = matches!(account.provider, Provider::Imap { .. });
    let version = first
        .messages
        .first()
        .and_then(|message| message.key.mailbox_version);
    let existing: Option<Checkpoint> = store.receive_state(account_id)?;
    if existing.as_ref().is_none_or(
        |state| matches!((state.mailbox_version, version), (Some(old), Some(new)) if old != new),
    ) {
        let checkpoint = initial(first, imap, unix_millis(started))?;
        store.save_receive_state(account_id, &checkpoint)?;
        report.initialized = true;
        return Ok(report);
    }
    let mut checkpoint = existing.expect("initialized receive checkpoint");
    checkpoint.mailbox_version = version.or(checkpoint.mailbox_version);
    let candidates = new_messages(&checkpoint, imap, first, |cursor| {
        mail.with(account_id, |session| session.list(folder, "", Some(cursor)))
    })?;
    let candidate_ids: HashSet<_> = candidates
        .iter()
        .map(|(_, summary)| summary.key.id.as_str())
        .collect();
    checkpoint
        .completed_hooks
        .retain(|id, _| candidate_ids.contains(id.as_str()));
    report.queued = deliver(
        &account,
        &hooks,
        candidates,
        &mut checkpoint,
        |key| mail.with(account_id, |session| session.read(key)),
        |state| store.save_receive_state(account_id, state),
        |payload| Queue::new(&store).enqueue(payload),
    )?;
    Ok(report)
}

fn new_messages(
    checkpoint: &Checkpoint,
    imap: bool,
    first: &Page,
    mut following: impl FnMut(&str) -> Result<Page>,
) -> Result<Vec<(u64, Summary)>> {
    let mut candidates = Vec::new();
    let mut page = None;
    let mut identifiers = HashSet::new();
    for index in 0..MAX_PAGES {
        let current = page.as_ref().unwrap_or(first);
        let mut beyond_checkpoint = false;
        for summary in &current.messages {
            if imap
                && checkpoint.mailbox_version.is_some()
                && summary.key.mailbox_version != checkpoint.mailbox_version
            {
                return Err(problem(
                    "受信トレイが変わりました。もう一度更新してください。",
                ));
            }
            let position = arrival(summary, imap)?;
            beyond_checkpoint |= position < checkpoint.position;
            if !checkpoint.contains(position, &summary.key.id)
                && identifiers.insert(summary.key.id.clone())
            {
                candidates.push((position, summary.clone()));
            }
        }
        match &current.next {
            Some(_) if !beyond_checkpoint && index + 1 == MAX_PAGES => break,
            Some(next) if !beyond_checkpoint => page = Some(following(next)?),
            _ => {
                candidates.sort_unstable_by(|a, b| {
                    a.0.cmp(&b.0).then_with(|| a.1.key.id.cmp(&b.1.key.id))
                });
                return Ok(candidates);
            }
        }
    }
    Err(problem(
        "受信スクリプトの差分確認が 20 ページを超えました。処理済み位置は維持しています。",
    ))
}

fn deliver(
    account: &Account,
    hooks: &[Hook],
    candidates: Vec<(u64, Summary)>,
    checkpoint: &mut Checkpoint,
    mut read: impl FnMut(&MessageKey) -> Result<Message>,
    mut save: impl FnMut(&Checkpoint) -> Result<()>,
    mut enqueue: impl FnMut(&Payload) -> Result<bool>,
) -> Result<usize> {
    let mut queued = 0;
    for (position, mail) in candidates {
        let mut message = None;
        for hook in hooks {
            if !mail.matches(&hook.from_contains, &hook.subject_contains)
                || checkpoint
                    .completed_hooks
                    .get(&mail.key.id)
                    .is_some_and(|ids| ids.contains(&hook.id))
            {
                continue;
            }
            if message.is_none() {
                message = Some(read(&mail.key)?);
            }
            let event = payload(
                account,
                hook,
                &mail,
                message.as_ref().expect("loaded message"),
            );
            if enqueue(&event)? {
                queued += 1;
            }
            checkpoint
                .completed_hooks
                .entry(mail.key.id.clone())
                .or_default()
                .insert(hook.id.clone());
            save(checkpoint)?;
        }
        checkpoint.finish(position, &mail.key.id);
    }
    save(checkpoint)?;
    Ok(queued)
}

fn payload(account: &Account, hook: &Hook, summary: &Summary, mail: &Message) -> Payload {
    let attachments: Vec<_> = mail
        .attachments
        .iter()
        .map(|file| json!({"name":file.name,"size":file.data.len()}))
        .collect();
    let event_id = format!(
        "{}/{}/{}/{}",
        account.id,
        summary.key.mailbox_version.unwrap_or_default(),
        summary.key.id,
        hook.id
    );
    let mut end = mail.body.len().min(512 * 1024);
    while !mail.body.is_char_boundary(end) {
        end -= 1;
    }
    let input = json!({
        "version":1,
        "event_id":event_id,
        "account":{"id":account.id,"address":account.address,"provider":account.provider.label()},
        "mail":{"key":summary.key,"from":mail.from,"to":mail.to,"subject":mail.subject,
            "received_millis":summary.received_millis,"date":mail.date,"body":&mail.body[..end],
            "body_truncated":end < mail.body.len(),
            "attachments":attachments}
    });
    Payload {
        account: account.id.clone(),
        hook: hook.id.clone(),
        input,
    }
}

fn run_hook(hook: &Hook, input_value: &Value, stop: &AtomicBool) -> Result<bool> {
    if stop.load(Ordering::Relaxed) {
        return Ok(false);
    }
    let fail = || {
        problem(format!(
            "受信スクリプト {} を起動できませんでした。設定とファイルを確認してください。",
            hook.id
        ))
    };
    let mut input = tempfile::tempfile().map_err(|_| fail())?;
    serde_json::to_writer(&mut input, input_value).map_err(|_| fail())?;
    input.rewind().map_err(|_| fail())?;
    let script_dir = hook.script.parent().ok_or_else(fail)?;
    let job = process::ScriptJob::new().map_err(|_| fail())?;
    let mut child = Command::new(&hook.executable)
        .arg(&hook.script)
        .args(&hook.arguments)
        .current_dir(script_dir)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::from(input))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| fail())?;
    if job.attach(&child).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(problem(format!(
            "受信スクリプト {} を終了管理対象に登録できませんでした。",
            hook.id
        )));
    }
    let deadline = Instant::now() + SCRIPT_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(true),
            Ok(Some(status)) => {
                return Err(problem(format!(
                    "受信スクリプト {} が失敗しました（終了コード {}）。",
                    hook.id,
                    status.code().unwrap_or(-1)
                )));
            }
            Ok(None) if stop.load(Ordering::Relaxed) => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(false);
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::park_timeout(Duration::from_millis(25))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(problem(format!(
                    "受信スクリプト {} を制限時間内に確認できませんでした。",
                    hook.id
                )));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn summary(id: &str, arrived: u64, from: &str, subject: &str) -> Summary {
        Summary {
            key: MessageKey {
                id: id.into(),
                folder: "INBOX".into(),
                mailbox_version: None,
            },
            subject: subject.into(),
            from: from.into(),
            date: String::new(),
            unread: true,
            received_millis: Some(arrived),
        }
    }

    fn message() -> Message {
        Message {
            subject: "監視 通知".into(),
            from: "alerts@example.test".into(),
            reply_to: "alerts@example.test".into(),
            to: "me@example.test".into(),
            date: String::new(),
            body: "本文と改行\n& echo この文字列は本文です".into(),
            attachments: vec![yymail::Attachment {
                name: "受信.txt".into(),
                data: vec![1, 2, 3],
            }],
            message_id: None,
            thread_id: None,
        }
    }

    #[test]
    fn finds_new_mail_across_pages_without_replaying_the_baseline() {
        let before = Page {
            messages: vec![summary("old", 100, "alerts@example.test", "通知")],
            next: None,
        };
        let checkpoint = initial(&before, false, 100).unwrap();
        let first = Page {
            messages: vec![summary("new2", 102, "alerts@example.test", "通知")],
            next: Some("page2".into()),
        };
        let candidates = new_messages(&checkpoint, false, &first, |cursor| {
            assert_eq!(cursor, "page2");
            Ok(Page {
                messages: vec![
                    summary("new1", 100, "alerts@example.test", "通知"),
                    summary("old", 100, "alerts@example.test", "通知"),
                    summary("older", 98, "alerts@example.test", "通知"),
                ],
                next: Some("at end of history".into()),
            })
        })
        .unwrap();
        assert_eq!(
            candidates
                .iter()
                .map(|(_, mail)| mail.key.id.as_str())
                .collect::<Vec<_>>(),
            ["new1", "new2"]
        );
    }

    #[test]
    #[ignore = "requires YYMAIL_TEST_PYTHON to point to python.exe"]
    fn python_receives_only_matching_mail_serially_and_retries_after_failure() {
        let python = PathBuf::from(
            std::env::var_os("YYMAIL_TEST_PYTHON").expect("configured Python executable"),
        );
        let temp = tempfile::tempdir().unwrap();
        let store = Store::test_profile(temp.path());
        let script = temp.path().join("受信プローブ.py");
        let log = temp.path().join("events.jsonl");
        let retry_marker = temp.path().join("retry-once");
        let guard = temp.path().join("only-one-script");
        fs::write(&script, include_str!("../tests/receive_probe.py")).unwrap();
        let account = Account {
            id: yymail::auth::random_id().unwrap(),
            address: "me@example.test".into(),
            provider: Provider::Gmail {
                client_id: "unused".into(),
            },
        };
        store
            .register(&account, &yymail::Secrets::default())
            .unwrap();
        let hook = |id: &str, arguments: Vec<String>| {
            json!({
                "id":id,"enabled":true,"executable":python,"script":script,"arguments":arguments,
                "from_contains":"ALERTS@","subject_contains":"通知"
            })
        };
        let log_arg = log.to_string_lossy().into_owned();
        let config = json!({"hooks":[
            hook("first", vec![log_arg.clone(), "--guard".into(), guard.to_string_lossy().into_owned()]),
            hook("second", vec![log_arg.clone(), "--retry-marker".into(), retry_marker.to_string_lossy().into_owned()]),
            hook("third", vec![log_arg]),
        ]});
        fs::write(
            store.receive_path(&account.id).unwrap(),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
        let hooks = read_config(&store, &account.id).unwrap().enabled().unwrap();
        let queue = Queue::new(&store);
        let page = Page {
            messages: vec![
                summary("wrong_sender", 203, "else@example.test", "監視 通知"),
                summary("matching", 202, "alerts@example.test", "監視 通知"),
                summary("wrong_subject", 201, "alerts@example.test", "別件"),
            ],
            next: None,
        };
        let mut state = Checkpoint {
            position: 200,
            ..Checkpoint::default()
        };
        let mut disk = Vec::new();
        let mut read_ids = Vec::new();
        let mut invoke = |state: &mut Checkpoint, disk: &mut Vec<u8>| {
            let candidates = new_messages(state, false, &page, |_| unreachable!()).unwrap();
            deliver(
                &account,
                &hooks,
                candidates,
                state,
                |key| {
                    read_ids.push(key.id.clone());
                    Ok(message())
                },
                |state| {
                    *disk = serde_json::to_vec(state).unwrap();
                    Ok(())
                },
                |payload| queue.enqueue(payload),
            )
        };
        assert_eq!(invoke(&mut state, &mut disk).unwrap(), 3);
        let mut reopened: Checkpoint = serde_json::from_slice(&disk).unwrap();
        assert_eq!(invoke(&mut reopened, &mut disk).unwrap(), 0);
        assert_eq!(read_ids, ["matching"]);
        assert!(!log.exists(), "enqueue must not start the interpreter");

        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let first = scope.spawn(|| Queue::new(&store).run_next(1_000, &stop).unwrap());
            let deadline = Instant::now() + Duration::from_secs(5);
            while !guard.exists() {
                assert!(
                    Instant::now() < deadline,
                    "Python did not reach the running marker"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(
                queue.run_next(1_000, &stop).unwrap().is_none(),
                "a competing runner started another script"
            );
            assert!(first.join().unwrap().unwrap().contains("first"));
        });
        assert!(
            queue
                .run_next(1_000, &stop)
                .unwrap()
                .unwrap()
                .contains("17")
        );
        assert!(
            queue
                .run_next(1_000, &stop)
                .unwrap()
                .unwrap()
                .contains("third")
        );
        assert!(queue.run_next(1_000, &stop).unwrap().is_none());
        assert!(
            queue
                .run_next(61_000, &stop)
                .unwrap()
                .unwrap()
                .contains("second")
        );
        assert!(queue.run_next(61_000, &stop).unwrap().is_none());

        let records: Vec<serde_json::Value> = fs::read_to_string(log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(records.len(), 3);
        for (record, hook) in records.iter().zip(["first", "third", "second"]) {
            assert_eq!(
                record["event_id"],
                format!("{}/0/matching/{hook}", account.id)
            );
        }
        for record in records {
            assert_eq!(record["account"]["address"], "me@example.test");
            assert_eq!(record["mail"]["body"], message().body);
            assert_eq!(
                record["mail"]["attachments"],
                json!([{"name":"受信.txt","size":3}])
            );
        }
    }
}

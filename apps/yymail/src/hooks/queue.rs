use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime},
};
use yymail::Result;
use zeroize::Zeroizing;

use super::{problem, read_config, run_hook, unix_millis};
use crate::storage::{Store, protect};

const MAX_PENDING: usize = 128;
const MAX_RECEIPTS: usize = 4096;

pub struct Queue<'a> {
    store: &'a Store,
}

#[derive(Deserialize, Serialize)]
pub struct Payload {
    pub account: String,
    pub hook: String,
    pub input: Value,
}

#[derive(Default, Deserialize, Serialize)]
struct Index {
    pending: VecDeque<Job>,
    completed: VecDeque<String>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Job {
    key: String,
    #[serde(default)]
    attempts: u32,
    #[serde(default)]
    run_after: u64,
}

impl<'a> Queue<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }

    pub fn enqueue(&self, payload: &Payload) -> Result<bool> {
        let id = payload.input["event_id"]
            .as_str()
            .ok_or_else(|| problem("受信スクリプトのイベント ID がありません。"))?;
        let key = URL_SAFE_NO_PAD.encode(Sha256::digest(id.as_bytes()));
        let _lock = self.store.queue_lock()?;
        let mut index = self.index()?;
        if index.completed.contains(&key) || index.pending.iter().any(|job| job.key == key) {
            return Ok(false);
        }
        if index.pending.len() >= MAX_PENDING {
            return Err(problem(
                "受信スクリプトのキューが上限（128 件）に達しました。空きができたら受信時に再登録します。",
            ));
        }
        let mut plain = Zeroizing::new(serde_json::to_vec(payload).map_err(|_| queue_error())?);
        let encoded = protect(&mut plain, true)?;
        let path = self.payload_path(&key)?;
        self.store.write(&path, &encoded)?;
        index.pending.push_back(Job {
            key,
            attempts: 0,
            run_after: 0,
        });
        self.save(&index)?;
        Ok(true)
    }

    /// Take the global runner lock before choosing work. The index lock is never
    /// held while the interpreter runs, so receipt of new mail can continue.
    pub(super) fn run_next(&self, now: u64, stop: &AtomicBool) -> Result<Option<String>> {
        let Some(_runner) = self.store.try_queue_runner()? else {
            return Ok(None);
        };
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let Some(job) = ({
            let _lock = self.store.queue_lock()?;
            self.index()?
                .pending
                .into_iter()
                .find(|job| job.run_after <= now)
        }) else {
            return Ok(None);
        };

        match self.execute(&job, stop) {
            Ok(Some(notice)) => {
                self.complete(&job)?;
                Ok(Some(notice))
            }
            Ok(None) => Ok(None), // Graceful shutdown leaves the unacknowledged job queued.
            Err(error) => {
                self.retry(&job, now)?;
                Ok(Some(format!("{error} キューから再試行します。")))
            }
        }
    }

    fn execute(&self, job: &Job, stop: &AtomicBool) -> Result<Option<String>> {
        let mut encoded = fs::read(self.payload_path(&job.key)?).map_err(|_| queue_error())?;
        let decoded = Zeroizing::new(protect(&mut encoded, false)?);
        let payload: Payload = serde_json::from_slice(&decoded).map_err(|_| queue_error())?;
        let account_exists = self
            .store
            .settings()?
            .accounts
            .iter()
            .any(|account| account.id == payload.account);
        let hook = if account_exists {
            read_config(self.store, &payload.account)?
                .enabled()?
                .into_iter()
                .find(|hook| hook.id == payload.hook)
        } else {
            None
        };
        let Some(hook) = hook else {
            return Ok(Some(format!(
                "受信スクリプト {} の待機ジョブを取り消しました。",
                payload.hook
            )));
        };
        if run_hook(&hook, &payload.input, stop)? {
            Ok(Some(format!("受信スクリプト {} が完了しました。", hook.id)))
        } else {
            Ok(None)
        }
    }

    fn complete(&self, job: &Job) -> Result<()> {
        let _lock = self.store.queue_lock()?;
        let mut index = self.index()?;
        index.pending.retain(|pending| pending.key != job.key);
        index.completed.push_back(job.key.clone());
        if index.completed.len() > MAX_RECEIPTS {
            index.completed.pop_front();
        }
        self.save(&index)?;
        // The receipt is already written. Failure to remove the protected
        // payload cannot make the script run again.
        let _ = fs::remove_file(self.payload_path(&job.key)?);
        Ok(())
    }

    fn retry(&self, job: &Job, now: u64) -> Result<()> {
        let _lock = self.store.queue_lock()?;
        let mut index = self.index()?;
        let Some(pending) = index
            .pending
            .iter_mut()
            .find(|pending| pending.key == job.key)
        else {
            return Err(queue_error());
        };
        pending.attempts = pending.attempts.saturating_add(1);
        let delay = (60_000 * (1_u64 << job.attempts.min(3))).min(300_000);
        pending.run_after = now.saturating_add(delay);
        self.save(&index)
    }

    fn index_path(&self) -> PathBuf {
        self.store.profile_path("receive-queue.json")
    }

    fn index(&self) -> Result<Index> {
        match fs::read(self.index_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| queue_error()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Index::default()),
            Err(_) => Err(queue_error()),
        }
    }

    fn save(&self, index: &Index) -> Result<()> {
        let bytes = serde_json::to_vec(index).map_err(|_| queue_error())?;
        self.store.write(&self.index_path(), &bytes)
    }

    fn payload_path(&self, key: &str) -> Result<PathBuf> {
        if key.len() != 43
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(queue_error());
        }
        Ok(self.store.profile_path(&format!("receive-job-{key}.dpapi")))
    }
}

fn queue_error() -> yymail::Error {
    problem("受信スクリプトのキューを読み書きできませんでした。")
}

pub struct Worker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(store: Store, notify: impl Fn(String) + Send + 'static) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = thread::Builder::new()
            .name("yymail-receive-queue".into())
            .spawn(move || {
                let queue = Queue::new(&store);
                while !stopped.load(Ordering::Relaxed) {
                    match queue.run_next(unix_millis(SystemTime::now()), &stopped) {
                        Ok(Some(notice)) => notify(notice),
                        Ok(None) => thread::park_timeout(Duration::from_secs(1)),
                        Err(error) => {
                            notify(error.to_string());
                            thread::park_timeout(Duration::from_secs(30));
                        }
                    }
                }
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

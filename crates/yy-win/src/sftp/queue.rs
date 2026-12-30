//! 転送の一覧と記録（yysftp の下の欄。13 章 7）。
//!
//! 転送は 1 本の作業スレッドが順に [`xfer::run`] で行う（切断されたら再接続して続きから送る）。
//! 進みと記録の行はチャネルで UI に送り、フレームには溜まっている間 1 回だけ知らせる。
//! 一時停止・中断した転送はジャーナル（設定のフォルダの `transfers`）に残り、次に起動したときにも
//! 続きから再開できる。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DeleteObject, FF_MODERN,
    FIXED_PITCH, FW_NORMAL, HFONT, OUT_DEFAULT_PRECIS,
};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, Result, w};
use yy_config::TransferConfig;
use yy_remote::filemask::{Candidate, FileMask};
use yy_remote::log::TransferLog;
use yy_remote::xfer::{self, Direction, Job, Journal, Protocol, State};
use yy_remote::{RemoteFs, RemoteUri, Transport};

use super::{
    ID_BOTTOM_TABS, ID_CANCEL_JOB, ID_CLEAR_DONE, ID_JOBS, ID_LOG, ID_OPEN_LOCAL, ID_PAUSE,
    ID_RESUME, ID_RESUME_ALL, ID_SHOW_JOBS, ID_SHOW_LOG, ID_TRANSFER_LOG, WM_APP_XFER_EVENT,
    WM_APP_XFER_REFRESH, with,
};
use crate::remote::BackgroundConnect;
use crate::util::{Context, error_box, info_box};

/// 画面の記録の上限（超えたら古い方から消す。ファイルにはすべて残る）
const LOG_LIMIT: usize = 512 * 1024;
/// フォルダをたどる深さの上限
const MAX_DEPTH: usize = 64;
/// 同時に転送する数の上限
const MAX_PARALLEL: usize = 8;

/// 作業スレッドから UI への知らせ。
enum Event {
    /// 転送の進み・状態（`run` は送り出した回の番号）
    Progress { run: u64, job: Job },
    /// 記録の行
    Line(String),
}

/// 作業スレッドへの 1 件。
struct Work {
    run: u64,
    job: Job,
    cancel: Arc<AtomicBool>,
    /// 取り消し（終わったら途中のファイルとジャーナルを消す）
    discard: Arc<AtomicBool>,
    connect: Option<BackgroundConnect>,
    /// 一覧に使っている接続（同じ SSH の接続にチャネルを足す）
    transport: Option<Arc<dyn Transport>>,
    retry: xfer::Retry,
    scp_chunk: u64,
    /// 速度の上限（バイト/秒。0 なら制限しない）
    speed_limit: u64,
    /// 接続先（同時に転送する数を数える単位）と、そこへ同時に転送してよい数
    host: String,
    host_limit: usize,
    /// 送り終えた内容を接続先のエージェントで SHA-256 を計算して照合する（エージェントを使うとき）
    hasher: Option<crate::remote::BackgroundHasher>,
    /// 一覧とは別の接続を作る（シェル 1 本の方式の接続先。できなければ `transport` を使う）
    separate: Option<BackgroundConnect>,
}

/// UI への知らせの口（溜まっている間はフレームに 1 回だけ知らせる）。
struct Notify {
    frame: isize,
    pending: AtomicBool,
    tx: mpsc::Sender<Event>,
}

impl Notify {
    fn send(&self, e: Event) {
        let _ = self.tx.send(e);
        if !self.pending.swap(true, Ordering::AcqRel) {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self.frame as *mut _)),
                    WM_APP_XFER_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

/// 一覧の 1 行。
struct Entry {
    job: Job,
    run: u64,
    cancel: Arc<AtomicBool>,
    discard: Arc<AtomicBool>,
    /// 速度（バイト/秒）と、計った時刻・量
    speed: f64,
    last: Option<(Instant, u64)>,
}

impl Entry {
    fn active(&self) -> bool {
        matches!(self.job.state, State::Queued | State::Running)
    }

    fn resumable(&self) -> bool {
        matches!(self.job.state, State::Interrupted | State::Failed)
    }
}

pub(super) struct Queue {
    frame: HWND,
    tabs: HWND,
    jobs: HWND,
    log: HWND,
    log_font: HFONT,
    entries: Vec<Entry>,
    tx: Option<mpsc::Sender<Work>>,
    events: mpsc::Receiver<Event>,
    notify: Arc<Notify>,
    /// 作業スレッド（同時に転送する数だけ）
    workers: Vec<std::thread::JoinHandle<()>>,
    journal: Option<Arc<Journal>>,
    tlog: Arc<TransferLog>,
    next_id: u64,
    next_run: u64,
    log_len: usize,
    /// 送り終えたファイル（表示しているフォルダなら一覧を読み直す）
    refresh: Vec<RemoteUri>,
    /// ジャーナルの持ち主の印（開いている間は、ほかの yysftp はジャーナルから再開しない）
    lock: Option<(PathBuf, std::fs::File)>,
    /// 前回の yysftp が正常に終了しなかった（印が残っていた）ときの、その内容
    crashed: Option<String>,
}

/// 転送の記録のファイル（設定のフォルダの `logs\transfer.log`）。
pub(super) fn log_path() -> Option<PathBuf> {
    Some(yy_config::config_dir()?.join("logs").join("transfer.log"))
}

const COLUMNS: [(&str, i32, bool); 8] = [
    ("名前", 220, false),
    ("向き", 90, false),
    ("方式", 50, false),
    ("大きさ", 90, true),
    ("進み", 140, true),
    ("速度", 90, true),
    ("状態", 240, false),
    ("場所", 420, false),
];

impl Queue {
    pub(super) fn create(
        frame: HWND,
        instance: HINSTANCE,
        ui_font: HFONT,
        dpi: u32,
        parallel: usize,
    ) -> Result<Queue> {
        unsafe {
            let child = |class: PCWSTR, style: WINDOW_STYLE, ex: WINDOW_EX_STYLE, id: u16| {
                let h = CreateWindowExW(
                    ex,
                    class,
                    None,
                    WS_CHILD | style,
                    0,
                    0,
                    0,
                    0,
                    Some(frame),
                    Some(HMENU(id as isize as *mut _)),
                    Some(instance),
                    None,
                )?;
                SendMessageW(
                    h,
                    WM_SETFONT,
                    Some(WPARAM(ui_font.0 as usize)),
                    Some(LPARAM(1)),
                );
                Ok::<_, windows::core::Error>(h)
            };
            let tabs = child(
                WC_TABCONTROLW,
                WS_VISIBLE | WS_CLIPSIBLINGS,
                WINDOW_EX_STYLE::default(),
                ID_BOTTOM_TABS,
            )
            .context("CreateWindowExW(tabs)")?;
            for (i, text) in ["転送", "記録"].iter().enumerate() {
                let t = crate::util::wide(text);
                let item = TCITEMW {
                    mask: TCIF_TEXT,
                    pszText: PWSTR(t.as_ptr() as *mut _),
                    ..Default::default()
                };
                SendMessageW(
                    tabs,
                    TCM_INSERTITEMW,
                    Some(WPARAM(i)),
                    Some(LPARAM(&item as *const _ as isize)),
                );
            }
            let jobs = child(
                WC_LISTVIEWW,
                WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(LVS_REPORT | LVS_SHOWSELALWAYS),
                WS_EX_CLIENTEDGE,
                ID_JOBS,
            )
            .context("CreateWindowExW(jobs)")?;
            let _ = windows::Win32::UI::Controls::SetWindowTheme(jobs, w!("Explorer"), None);
            SendMessageW(
                jobs,
                LVM_SETEXTENDEDLISTVIEWSTYLE,
                Some(WPARAM(0)),
                Some(LPARAM(
                    (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize,
                )),
            );
            for (i, (text, width, right)) in COLUMNS.iter().enumerate() {
                let t = crate::util::wide(text);
                let col = LVCOLUMNW {
                    mask: LVCF_TEXT | LVCF_WIDTH | LVCF_FMT,
                    fmt: if *right { LVCFMT_RIGHT } else { LVCFMT_LEFT },
                    cx: width * dpi as i32 / 96,
                    pszText: PWSTR(t.as_ptr() as *mut _),
                    ..Default::default()
                };
                SendMessageW(
                    jobs,
                    LVM_INSERTCOLUMNW,
                    Some(WPARAM(i)),
                    Some(LPARAM(&col as *const _ as isize)),
                );
            }
            let log = child(
                w!("EDIT"),
                WS_TABSTOP
                    | WS_VSCROLL
                    | WS_HSCROLL
                    | WINDOW_STYLE(
                        (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | ES_AUTOHSCROLL) as u32,
                    ),
                WS_EX_CLIENTEDGE,
                ID_LOG,
            )
            .context("CreateWindowExW(log)")?;
            // 記録は等幅（同梱の UDEV Gothic）
            let log_font = CreateFontW(
                -(13 * dpi as i32 / 96),
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (FIXED_PITCH.0 | FF_MODERN.0) as u32,
                w!("UDEV Gothic"),
            );
            if !log_font.is_invalid() {
                SendMessageW(
                    log,
                    WM_SETFONT,
                    Some(WPARAM(log_font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
            SendMessageW(log, EM_SETLIMITTEXT, Some(WPARAM(0)), None);

            let (etx, erx) = mpsc::channel();
            let notify = Arc::new(Notify {
                frame: frame.0 as isize,
                pending: AtomicBool::new(false),
                tx: etx,
            });
            let tlog = Arc::new(TransferLog::new(log_path(), crate::remote::local_clock));
            let n = notify.clone();
            tlog.set_sink(Box::new(move |l| n.send(Event::Line(l.to_owned()))));
            let journal =
                yy_config::config_dir().map(|d| Arc::new(Journal::new(d.join("transfers"))));
            let next_id = journal.as_ref().map_or(1, |j| j.next_id());
            let (lock, crashed) = match &journal {
                Some(j) => take_lock(j.dir()),
                None => (None, None),
            };
            install_panic_log(tlog.clone());
            let (wtx, wrx) = mpsc::channel::<Work>();
            // 同時に転送する数だけ作業スレッドを置き、待ち行列を分け合う（接続先ごとの上限は Shared）
            let wrx = Arc::new(Shared::new(wrx));
            let workers: Vec<_> = (0..parallel.clamp(1, MAX_PARALLEL))
                .filter_map(|n| {
                    let notify = notify.clone();
                    let tlog = tlog.clone();
                    let journal = journal.clone();
                    let wrx = wrx.clone();
                    std::thread::Builder::new()
                        .name(format!("yysftp-transfer-{n}"))
                        .spawn(move || worker(wrx, notify, tlog, journal))
                        .ok()
                })
                .collect();
            tlog.line(
                None,
                &format!(
                    "yysftp {} を起動しました（記録: {}、ジャーナル: {}）",
                    env!("CARGO_PKG_VERSION"),
                    log_path()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "なし".into()),
                    journal
                        .as_ref()
                        .map(|j| j.dir().display().to_string())
                        .unwrap_or_else(|| "なし".into()),
                ),
            );
            Ok(Queue {
                frame,
                tabs,
                jobs,
                log,
                log_font,
                entries: Vec::new(),
                tx: Some(wtx),
                events: erx,
                notify,
                workers,
                journal,
                tlog,
                next_id,
                next_run: 1,
                log_len: 0,
                refresh: Vec::new(),
                lock,
                crashed,
            })
        }
    }

    /// 下の欄の子ウィンドウの位置（タブの行と、その下の一覧・記録）。
    pub(super) fn layout(&self, r: RECT, dpi: i32) -> Vec<(HWND, RECT)> {
        let mut item = RECT::default();
        let ok = unsafe {
            SendMessageW(
                self.tabs,
                TCM_GETITEMRECT,
                Some(WPARAM(0)),
                Some(LPARAM(&mut item as *mut _ as isize)),
            )
            .0 != 0
        };
        let tab_h = if ok && item.bottom > 0 {
            item.bottom + 2
        } else {
            26 * dpi / 96
        };
        let body = RECT {
            left: r.left,
            top: r.top + tab_h,
            right: r.right,
            bottom: r.bottom,
        };
        vec![
            (
                self.tabs,
                RECT {
                    left: r.left,
                    top: r.top,
                    right: r.right,
                    bottom: r.top + tab_h,
                },
            ),
            (self.jobs, body),
            (self.log, body),
        ]
    }

    fn show_tab(&self, i: usize) {
        unsafe {
            SendMessageW(self.tabs, TCM_SETCURSEL, Some(WPARAM(i)), None);
            let _ = ShowWindow(self.jobs, if i == 0 { SW_SHOW } else { SW_HIDE });
            let _ = ShowWindow(self.log, if i == 1 { SW_SHOW } else { SW_HIDE });
        }
        if i == 1 {
            self.scroll_log();
        }
    }

    fn current_tab(&self) -> usize {
        unsafe { SendMessageW(self.tabs, TCM_GETCURSEL, None, None).0.max(0) as usize }
    }

    /// 転送中・待機中の転送があるか。
    pub(super) fn is_running(&self) -> bool {
        self.entries.iter().any(Entry::active)
    }

    /// 終了: 転送を一時停止して（ジャーナルに残す）、作業スレッドを少し待つ。
    pub(super) fn shutdown(&mut self) {
        for e in &self.entries {
            e.cancel.store(true, Ordering::Relaxed);
        }
        self.tx = None;
        let until = Instant::now() + Duration::from_secs(3);
        for h in std::mem::take(&mut self.workers) {
            while !h.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(50));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
        self.tlog.line(None, "yysftp を終了しました");
        // 正常に終了した印として、持ち主の印を消す
        if let Some((path, file)) = self.lock.take() {
            drop(file);
            let _ = std::fs::remove_file(path);
        }
        unsafe {
            let _ = DeleteObject(self.log_font.into());
        }
    }

    // ---- 知らせの処理 -------------------------------------------------------------

    pub(super) fn on_events(&mut self) {
        self.notify.pending.store(false, Ordering::Release);
        let mut lines = String::new();
        let mut finished_uploads = Vec::new();
        while let Ok(e) = self.events.try_recv() {
            match e {
                Event::Line(l) => {
                    for l in l.lines() {
                        lines.push_str(l);
                        lines.push_str("\r\n");
                    }
                }
                Event::Progress { run, job } => {
                    if job.state == State::Done && job.direction == Direction::Upload {
                        finished_uploads.push(job.remote.clone());
                    }
                    self.update(run, job);
                }
            }
        }
        if !lines.is_empty() {
            self.append_log(&lines);
        }
        if !finished_uploads.is_empty() {
            self.refresh_if_shown(&finished_uploads);
        }
    }

    /// 送り終えたファイルのフォルダを表示していれば、一覧を読み直すよう知らせる（状態を
    /// 借りている最中なので、フレームに知らせて後で確かめる）。
    fn refresh_if_shown(&mut self, done: &[RemoteUri]) {
        self.refresh.extend_from_slice(done);
        unsafe {
            let _ = PostMessageW(Some(self.frame), WM_APP_XFER_REFRESH, WPARAM(0), LPARAM(0));
        }
    }

    /// 送り終えたファイルが `loc` のフォルダにあり、そのフォルダへの転送が残っていなければ `true`。
    pub(super) fn take_refresh(&mut self, loc: Option<&super::Loc>) -> bool {
        let done = std::mem::take(&mut self.refresh);
        let Some(loc) = loc else {
            return false;
        };
        let parent = |u: &RemoteUri| {
            let p = &u.path;
            let i = p.iter().rposition(|&b| b == b'/').unwrap_or(0);
            if i == 0 {
                b"/".to_vec()
            } else {
                p[..i].to_vec()
            }
        };
        let here = |u: &RemoteUri| u.target().same(&loc.target) && parent(u) == loc.path;
        done.iter().any(here)
            && !self
                .entries
                .iter()
                .any(|e| e.active() && e.job.direction == Direction::Upload && here(&e.job.remote))
    }

    fn update(&mut self, run: u64, job: Job) {
        let Some(i) = self.entries.iter().position(|e| e.job.id == job.id) else {
            return;
        };
        let e = &mut self.entries[i];
        if e.run != run {
            // 前の回（一時停止した後に再開したなど）の知らせ
            return;
        }
        let now = Instant::now();
        if job.state == State::Running {
            match e.last {
                Some((t, n)) if now.duration_since(t) >= Duration::from_millis(500) => {
                    let dt = now.duration_since(t).as_secs_f64();
                    let v = job.current.saturating_sub(n) as f64 / dt;
                    e.speed = if e.speed == 0.0 {
                        v
                    } else {
                        e.speed * 0.6 + v * 0.4
                    };
                    e.last = Some((now, job.current));
                }
                Some(_) => {}
                None => e.last = Some((now, job.current)),
            }
        } else {
            e.speed = 0.0;
            e.last = None;
        }
        e.job = job;
        self.update_row(i);
    }

    fn row_texts(e: &Entry) -> [String; 8] {
        let j = &e.job;
        let name = match j.direction {
            Direction::Upload => j
                .local
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            Direction::Download => {
                let p = &j.remote.path;
                yy_remote::display(p.rsplit(|&b| b == b'/').next().unwrap_or(p))
            }
        };
        let pos = if j.state == State::Done {
            j.size
        } else {
            j.current.max(j.done)
        };
        let pct = if j.size == 0 {
            if j.state == State::Done { 100.0 } else { 0.0 }
        } else {
            pos as f64 * 100.0 / j.size as f64
        };
        let state = if j.message.is_empty() {
            j.state.label().to_owned()
        } else {
            format!("{}: {}", j.state.label(), j.message)
        };
        [
            name,
            match j.direction {
                Direction::Upload => "↑ アップロード".into(),
                Direction::Download => "↓ ダウンロード".into(),
            },
            j.protocol.name().into(),
            xfer::human(j.size),
            format!("{pct:.1}%  {}", xfer::human(pos)),
            if j.state == State::Running && e.speed > 0.0 {
                format!("{}/s", xfer::human(e.speed as u64))
            } else {
                String::new()
            },
            state,
            j.label(),
        ]
    }

    fn update_row(&self, i: usize) {
        let texts = Self::row_texts(&self.entries[i]);
        for (c, t) in texts.iter().enumerate() {
            super::set_cell(self.jobs, i, c, t);
        }
    }

    fn insert_row(&self, i: usize) {
        let texts = Self::row_texts(&self.entries[i]);
        let t = crate::util::wide(&texts[0]);
        let lv = LVITEMW {
            mask: LVIF_TEXT,
            iItem: i as i32,
            pszText: PWSTR(t.as_ptr() as *mut _),
            ..Default::default()
        };
        unsafe {
            SendMessageW(
                self.jobs,
                LVM_INSERTITEMW,
                None,
                Some(LPARAM(&lv as *const _ as isize)),
            );
        }
        for (c, t) in texts.iter().enumerate().skip(1) {
            super::set_cell(self.jobs, i, c, t);
        }
    }

    fn append_log(&mut self, text: &str) {
        let w = crate::util::wide(text);
        unsafe {
            let len = SendMessageW(self.log, WM_GETTEXTLENGTH, None, None).0 as usize;
            if len + w.len() > LOG_LIMIT {
                // 古い方の 1/4 を消す
                let cut = (len / 4).max(len + w.len() - LOG_LIMIT).min(len);
                SendMessageW(
                    self.log,
                    EM_SETSEL,
                    Some(WPARAM(0)),
                    Some(LPARAM(cut as isize)),
                );
                SendMessageW(
                    self.log,
                    EM_REPLACESEL,
                    Some(WPARAM(0)),
                    Some(LPARAM(w!("").as_ptr() as isize)),
                );
            }
            let len = SendMessageW(self.log, WM_GETTEXTLENGTH, None, None).0 as usize;
            SendMessageW(
                self.log,
                EM_SETSEL,
                Some(WPARAM(len)),
                Some(LPARAM(len as isize)),
            );
            SendMessageW(
                self.log,
                EM_REPLACESEL,
                Some(WPARAM(0)),
                Some(LPARAM(w.as_ptr() as isize)),
            );
            self.log_len = len + w.len();
        }
    }

    fn scroll_log(&self) {
        unsafe {
            let len = SendMessageW(self.log, WM_GETTEXTLENGTH, None, None).0 as usize;
            SendMessageW(
                self.log,
                EM_SETSEL,
                Some(WPARAM(len)),
                Some(LPARAM(len as isize)),
            );
            SendMessageW(self.log, EM_SCROLLCARET, None, None);
        }
    }

    // ---- 追加・再開・一時停止・取り消し ---------------------------------------------

    fn take_id(&mut self) -> u64 {
        // ほかの yysftp が同じジャーナルに書いた番号は使わない
        while self
            .journal
            .as_ref()
            .is_some_and(|j| j.dir().join(format!("{}.job", self.next_id)).exists())
        {
            self.next_id += 1;
        }
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// 一覧に加える（まだ送らない）。
    fn add(&mut self, job: Job) -> usize {
        self.entries.push(Entry {
            job,
            run: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            discard: Arc::new(AtomicBool::new(false)),
            speed: 0.0,
            last: None,
        });
        let i = self.entries.len() - 1;
        self.insert_row(i);
        i
    }

    /// `i` 番目を作業スレッドに送る。
    fn send(
        &mut self,
        i: usize,
        transport: Option<Arc<dyn Transport>>,
        cfg: &TransferConfig,
    ) -> std::result::Result<(), String> {
        let target = self.entries[i].job.remote.target();
        let connect = crate::remote::background_connector(&target)?;
        let run = self.next_run;
        self.next_run += 1;
        let e = &mut self.entries[i];
        e.run = run;
        e.cancel = Arc::new(AtomicBool::new(false));
        e.discard = Arc::new(AtomicBool::new(false));
        e.job.state = State::Queued;
        e.job.message.clear();
        e.speed = 0.0;
        e.last = None;
        if let Some(j) = &self.journal
            && let Err(err) = j.save(&e.job)
        {
            self.tlog
                .line(Some(e.job.id), &format!("ジャーナルを書けません: {err}"));
        }
        // 接続先ごとの調整（ゲートウェイは同時に 1 つなど）
        let tuning = crate::remote::tuning(&target, cfg);
        let retry = xfer::Retry {
            attempts: tuning.retries,
            ..Default::default()
        };
        let work = Work {
            run,
            job: e.job.clone(),
            cancel: e.cancel.clone(),
            discard: e.discard.clone(),
            connect: Some(connect),
            transport,
            retry,
            scp_chunk: tuning.scp_chunk,
            speed_limit: tuning.speed_limit,
            host: host_key(&target),
            host_limit: tuning.parallel,
            hasher: (e.job.protocol != Protocol::Scp && crate::remote::agent_for(&target))
                .then(|| crate::remote::background_hasher(&target)),
            separate: crate::remote::transfer_connector(&target),
        };
        self.tlog.line(
            Some(work.job.id),
            &format!(
                "待ち行列に入れました: {}{}",
                work.job.label(),
                if work.hasher.is_some() {
                    "（送り終えたら、接続先のエージェントで SHA-256 を計算して照合します）"
                } else {
                    ""
                }
            ),
        );
        self.update_row(i);
        self.tx
            .as_ref()
            .ok_or_else(|| "終了しています".to_owned())?
            .send(work)
            .map_err(|_| "転送のスレッドが止まっています".to_owned())
    }

    /// 選んでいる行（なければ空）。
    fn selected(&self) -> Vec<usize> {
        let mut out = Vec::new();
        let mut i = -1isize;
        loop {
            i = unsafe {
                SendMessageW(
                    self.jobs,
                    LVM_GETNEXTITEM,
                    Some(WPARAM(i as usize)),
                    Some(LPARAM(LVNI_SELECTED as isize)),
                )
                .0
            };
            if i < 0 {
                break;
            }
            out.push(i as usize);
        }
        out
    }

    fn pause(&mut self, rows: &[usize]) {
        for &i in rows {
            let Some(e) = self.entries.get_mut(i) else {
                continue;
            };
            if !e.active() {
                continue;
            }
            e.cancel.store(true, Ordering::Relaxed);
            if e.job.state == State::Queued {
                // まだ始まっていない（作業スレッドは始めずに飛ばす）
                e.job.state = State::Interrupted;
                e.job.message = "一時停止しました".into();
                e.run = 0;
                if let Some(j) = &self.journal {
                    let _ = j.save(&e.job);
                }
                self.tlog.line(Some(e.job.id), "一時停止しました（開始前）");
                self.update_row(i);
            } else {
                self.tlog.line(Some(e.job.id), "一時停止を指示しました");
            }
        }
    }

    /// 一覧から外して、作業スレッドに途中のファイルとジャーナルを消させる。
    fn cancel(
        &mut self,
        mut rows: Vec<usize>,
        transport: impl Fn(&RemoteUri) -> Option<Arc<dyn Transport>>,
    ) {
        rows.sort_unstable();
        rows.dedup();
        for &i in rows.iter().rev() {
            if i >= self.entries.len() {
                continue;
            }
            let e = self.entries.remove(i);
            unsafe {
                SendMessageW(self.jobs, LVM_DELETEITEM, Some(WPARAM(i)), None);
            }
            self.tlog.line(Some(e.job.id), "取り消しを指示しました");
            e.discard.store(true, Ordering::Relaxed);
            e.cancel.store(true, Ordering::Relaxed);
            if e.active() && e.run != 0 {
                // 作業スレッドが止めてから片付ける
                continue;
            }
            let work = Work {
                run: 0,
                transport: transport(&e.job.remote),
                job: e.job,
                cancel: e.cancel,
                discard: e.discard,
                connect: None,
                retry: xfer::Retry::default(),
                scp_chunk: 0,
                speed_limit: 0,
                host: String::new(),
                host_limit: 0,
                hasher: None,
                separate: None,
            };
            if let Some(tx) = &self.tx {
                let _ = tx.send(work);
            }
        }
    }

    fn clear_done(&mut self) {
        for i in (0..self.entries.len()).rev() {
            if self.entries[i].job.state == State::Done {
                self.entries.remove(i);
                unsafe {
                    SendMessageW(self.jobs, LVM_DELETEITEM, Some(WPARAM(i)), None);
                }
            }
        }
    }

    /// 同じファイルの転送がすでに一覧にあれば、その行。
    fn find_same(&self, direction: Direction, local: &Path, remote: &RemoteUri) -> Option<usize> {
        self.entries.iter().position(|e| {
            e.job.direction == direction
                && e.job.state != State::Done
                && e.job.local == local
                && e.job.remote.same(remote)
                && e.job.remote.path == remote.path
        })
    }
}

// ---- 異常終了への備え ---------------------------------------------------------------

/// ジャーナルの持ち主の印（`yysftp.lock`）を、ほかから開けないように開く。
///
/// 開けなければ、ほかの yysftp が動いている（`None`）。開けたのに印が残っていたら、前回の
/// yysftp は正常に終了しなかった（落ちた・強制終了された）ので、その内容を返す。印は
/// 終了するときに消す。落ちたときは OS が閉じるので、次に起動したときに開ける。
fn take_lock(dir: &Path) -> (Option<(PathBuf, std::fs::File)>, Option<String>) {
    use std::io::{Read, Seek, Write};
    use std::os::windows::fs::OpenOptionsExt;
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join("yysftp.lock");
    let existed = path.exists();
    let Ok(mut f) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(&path)
    else {
        return (None, None);
    };
    let mut before = String::new();
    let _ = f.read_to_string(&mut before);
    let crashed = existed.then(|| {
        let b = before.trim();
        if b.is_empty() {
            "記録なし".to_owned()
        } else {
            b.to_owned()
        }
    });
    let _ = f.set_len(0);
    let _ = f.rewind();
    let _ = write!(
        f,
        "プロセス {}、{} に起動",
        std::process::id(),
        crate::remote::local_clock()
    );
    let _ = f.sync_all();
    (Some((path, f)), crashed)
}

/// panic を転送の記録に残す（UI のスレッドで落ちるときも、落ちる前に書く）。
fn install_panic_log(tlog: Arc<TransferLog>) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current()
            .name()
            .unwrap_or("（名前なし）")
            .to_owned();
        tlog.line(
            None,
            &format!(
                "異常: スレッド {thread} で panic しました: {info}\n{}",
                std::backtrace::Backtrace::force_capture()
            ),
        );
        prev(info);
    }));
}

// ---- 作業スレッド -----------------------------------------------------------------

/// 同時に転送する数を数える接続先の名前。
fn host_key(target: &yy_remote::uri::Target) -> String {
    target.to_string().to_lowercase()
}

/// 作業スレッドが分け合う待ち行列と、接続先ごとの転送中の数。
///
/// 接続先ごとの上限（ゲートウェイは 1 など）に達している転送は後回しにし、ほかの接続先の転送を
/// 先に始める。後回しにした転送は、その接続先の転送が終わった作業スレッドが拾う。
pub(super) struct Shared {
    rx: std::sync::Mutex<mpsc::Receiver<Work>>,
    state: std::sync::Mutex<Slots>,
}

#[derive(Default)]
struct Slots {
    running: std::collections::HashMap<String, usize>,
    deferred: std::collections::VecDeque<Work>,
    /// 転送のために作った、一覧とは別の接続で、今は使っていないもの（作業スレッドで分け合う。
    /// 同時に 1 つの接続先に、作業スレッドの数だけ接続を作らないように）
    separate: std::collections::HashMap<String, Vec<Arc<dyn Transport>>>,
    /// 別の接続を作れなかった接続先（何度も試さない。失敗を繰り返すとアカウントを止める
    /// ゲートウェイがある）
    refused: std::collections::HashSet<String>,
}

impl Slots {
    /// 始めてよいか（一時停止・取り消しはすぐ処理するので数えない）。
    fn can_start(&self, w: &Work) -> bool {
        w.cancel.load(Ordering::Relaxed)
            || w.connect.is_none()
            || self.has_room(&w.host, w.host_limit)
    }

    fn has_room(&self, host: &str, limit: usize) -> bool {
        self.running.get(host).copied().unwrap_or(0) < limit.max(1)
    }

    fn start(&mut self, w: &Work) {
        self.begin(&w.host);
    }

    fn begin(&mut self, host: &str) {
        *self.running.entry(host.to_owned()).or_default() += 1;
    }

    fn finish(&mut self, host: &str) {
        if let Some(n) = self.running.get_mut(host) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.running.remove(host);
            }
        }
    }
}

impl Shared {
    fn new(rx: mpsc::Receiver<Work>) -> Shared {
        Shared {
            rx: std::sync::Mutex::new(rx),
            state: std::sync::Mutex::new(Slots::default()),
        }
    }

    /// 次に行う転送（なければ届くまで待つ。待ち行列が閉じたら `None`）。返した転送は数に入る。
    fn next(&self) -> Option<Work> {
        loop {
            {
                let mut s = self.state.lock().ok()?;
                if let Some(i) = s.deferred.iter().position(|w| s.can_start(w)) {
                    let w = s.deferred.remove(i)?;
                    s.start(&w);
                    return Some(w);
                }
            }
            let w = self.rx.lock().ok()?.recv().ok()?;
            let mut s = self.state.lock().ok()?;
            if s.can_start(&w) {
                s.start(&w);
                return Some(w);
            }
            s.deferred.push_back(w);
        }
    }

    /// `w` の転送に使う、一覧とは別の接続（なければ作る。作れなければ `None`）。
    fn separate(&self, w: &Work, tlog: &TransferLog) -> Option<Arc<dyn Transport>> {
        let connect = w.separate.as_ref()?;
        {
            let mut s = self.state.lock().ok()?;
            if s.refused.contains(&w.host) {
                return None;
            }
            while let Some(t) = s.separate.get_mut(&w.host).and_then(Vec::pop) {
                if !t.is_closed() {
                    return Some(t);
                }
            }
        }
        match connect(tlog, w.job.id) {
            Ok(t) => Some(t),
            Err(_) => {
                tlog.line(
                    Some(w.job.id),
                    "一覧と同じ接続で転送します（転送のコマンドが終わるたびに、一覧の順番が回ります）",
                );
                self.state.lock().ok()?.refused.insert(w.host.clone());
                None
            }
        }
    }

    /// 使い終えた別の接続を、次の転送のために取っておく。その間に一覧の接続（`shared`）が
    /// 切れていたら、新しい接続を作ると古いものを切るゲートウェイかもしれないので、以後は作らない。
    fn keep_separate(&self, host: &str, shared: Option<&dyn Transport>, t: Arc<dyn Transport>) {
        let Ok(mut s) = self.state.lock() else {
            return;
        };
        if shared.is_some_and(|b| b.is_closed()) {
            s.refused.insert(host.to_owned());
            s.separate.remove(host);
        } else if !t.is_closed() {
            s.separate.entry(host.to_owned()).or_default().push(t);
        }
    }

    fn done(&self, host: &str) {
        if let Ok(mut s) = self.state.lock() {
            s.finish(host);
        }
    }
}

fn worker(
    rx: Arc<Shared>,
    notify: Arc<Notify>,
    tlog: Arc<TransferLog>,
    journal: Option<Arc<Journal>>,
) {
    // 前の転送の接続（同じ接続先なら使い回す）
    let mut reuse: Option<(yy_remote::uri::Target, Arc<dyn Transport>)> = None;
    while let Some(mut w) = rx.next() {
        let host = w.host.clone();
        if !w.cancel.load(Ordering::Relaxed)
            && w.connect.is_some()
            && let Some(t) = rx.separate(&w, &tlog)
        {
            let shared = w.transport.replace(t.clone());
            // 終わった後の接続（途中でつなぎ直したかもしれない）を次の転送に渡す
            let mut used = None;
            run_work(w, &notify, &tlog, journal.as_deref(), &mut used);
            rx.keep_separate(&host, shared.as_deref(), used.map_or(t, |(_, t)| t));
        } else {
            run_work(w, &notify, &tlog, journal.as_deref(), &mut reuse);
        }
        rx.done(&host);
    }
}

/// 1 件の転送を行う（作業スレッドから）。
fn run_work(
    w: Work,
    notify: &Arc<Notify>,
    tlog: &TransferLog,
    journal: Option<&Journal>,
    reuse: &mut Option<(yy_remote::uri::Target, Arc<dyn Transport>)>,
) {
    {
        let mut job = w.job;
        let target = job.remote.target();
        let mut used = w.transport.clone().filter(|t| !t.is_closed()).or_else(|| {
            reuse
                .as_ref()
                .filter(|(r, t)| r.same(&target) && !t.is_closed())
                .map(|(_, t)| t.clone())
        });
        if w.cancel.load(Ordering::Relaxed) || w.connect.is_none() {
            if !w.discard.load(Ordering::Relaxed) {
                job.state = State::Interrupted;
                job.message = "一時停止しました".into();
                if let Some(j) = journal {
                    let _ = j.save(&job);
                }
            }
        } else if let Some(connect) = &w.connect {
            let n = notify.clone();
            let run = w.run;
            let mut progress = move |j: &Job| {
                n.send(Event::Progress {
                    run,
                    job: j.clone(),
                })
            };
            let mut cx = xfer::Context {
                connect: &**connect,
                log: tlog,
                journal,
                cancel: &w.cancel,
                progress: &mut progress,
                retry: w.retry.clone(),
                scp_chunk: w.scp_chunk,
                transport: used.clone(),
                hasher: w.hasher.as_deref().map(|h| h as &xfer::Hasher),
                speed_limit: w.speed_limit,
            };
            // 転送の中の思わぬ失敗（panic）で作業スレッドが止まらないようにする。ジャーナルは
            // 確かな位置までしか進めていないので、その転送も後で再開できる
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                xfer::run(&mut job, &mut cx)
            }));
            if let Err(p) = r {
                let msg = p
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| p.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "（不明）".into());
                job.state = State::Failed;
                job.message = format!("内部エラーで止まりました（再開できます）: {msg}");
                job.current = job.done;
                if let Some(j) = journal {
                    let _ = j.save(&job);
                }
                tlog.line(
                    Some(job.id),
                    &format!(
                        "内部エラーで止まりました: {msg}。{} まで送り終えています（再開できます）",
                        xfer::human(job.done)
                    ),
                );
                used = None;
            }
            if let Some(t) = cx.transport.take() {
                used = Some(t.clone());
                *reuse = Some((target.clone(), t));
            }
        }
        if w.discard.load(Ordering::Relaxed) && job.state != State::Done {
            discard(&job, journal, tlog, used.as_deref());
            return;
        }
        notify.send(Event::Progress { run: w.run, job });
    }
}

/// 取り消した転送の途中のファイルとジャーナルを消す。
fn discard(job: &Job, journal: Option<&Journal>, tlog: &TransferLog, t: Option<&dyn Transport>) {
    if let Some(j) = journal {
        let _ = j.remove(job.id);
    }
    match job.direction {
        Direction::Download => {
            let part = job.local_part();
            match std::fs::remove_file(&part) {
                Ok(()) => tlog.line(
                    Some(job.id),
                    &format!(
                        "取り消しました。途中のファイル {} を消しました",
                        part.display()
                    ),
                ),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    tlog.line(Some(job.id), "取り消しました");
                }
                Err(e) => tlog.line(
                    Some(job.id),
                    &format!(
                        "取り消しました。途中のファイル {} を消せません: {e}",
                        part.display()
                    ),
                ),
            }
        }
        Direction::Upload => {
            let part = job.remote_part();
            let shown = yy_remote::display(&part);
            let r = match t.filter(|t| !t.is_closed()) {
                Some(t) => {
                    let mut cmd = b"rm -f -- ".to_vec();
                    cmd.extend_from_slice(&yy_remote::shell_quote(&part));
                    yy_remote::scp::shell(t, &cmd, "途中のファイルの削除")
                }
                None => Err(std::io::Error::other("接続していません")),
            };
            match r {
                Ok(()) => tlog.line(
                    Some(job.id),
                    &format!("取り消しました。接続先の途中のファイル {shown} を消しました"),
                ),
                Err(e) => tlog.line(
                    Some(job.id),
                    &format!(
                        "取り消しました。接続先に途中のファイル {shown} が残っています（{e}）"
                    ),
                ),
            }
        }
    }
}

// ---- UI からの操作 -----------------------------------------------------------------

pub(super) fn on_notify(hwnd: HWND, hdr: &NMHDR, _lparam: LPARAM) -> LRESULT {
    match (hdr.idFrom as u16, hdr.code) {
        (ID_BOTTOM_TABS, TCN_SELCHANGE) => {
            with(|a| {
                let i = a.queue.current_tab();
                a.queue.show_tab(i);
            });
        }
        (ID_JOBS, NM_RCLICK) => jobs_menu(hwnd),
        (ID_JOBS, NM_DBLCLK) => command(hwnd, ID_OPEN_LOCAL),
        _ => {}
    }
    LRESULT(0)
}

fn jobs_menu(hwnd: HWND) {
    let Some((sel, any_resumable, any_done)) = with(|a| {
        let q = &a.queue;
        let sel = q.selected();
        (
            sel,
            q.entries.iter().any(Entry::resumable),
            q.entries.iter().any(|e| e.job.state == State::Done),
        )
    }) else {
        return;
    };
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
        let Ok(menu) = CreatePopupMenu() else { return };
        let item = |id: u16, text: &str, on: bool| {
            let t = crate::util::wide(text);
            let flags = if on { MF_STRING } else { MF_STRING | MF_GRAYED };
            AppendMenuW(menu, flags, id as usize, PCWSTR(t.as_ptr()))
        };
        let sep = || AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let has = !sel.is_empty();
        let _ = item(ID_PAUSE, "一時停止(&P)", true);
        let _ = item(ID_RESUME, "再開(&R)", has);
        let _ = item(ID_CANCEL_JOB, "取り消し(&C)", has);
        let _ = sep();
        let _ = item(ID_OPEN_LOCAL, "手元のフォルダを開く(&O)", sel.len() == 1);
        let _ = sep();
        let _ = item(ID_RESUME_ALL, "すべて再開(&A)", any_resumable);
        let _ = item(ID_CLEAR_DONE, "完了したものを一覧から消す(&L)", any_done);
        let _ = item(ID_TRANSFER_LOG, "転送の記録を開く(&T)", true);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        if cmd.0 != 0 {
            super::command(hwnd, cmd.0 as u16);
        }
    }
}

/// 一覧に使っている接続（あれば）。
fn browsing_transport(uri: &RemoteUri) -> Option<Arc<dyn Transport>> {
    let target = uri.target();
    with(|a| a.browser(&target).map(|b| b.transport.clone())).flatten()
}

/// 転送のメニュー・一覧の右クリックの操作。
pub(super) fn command(hwnd: HWND, id: u16) {
    match id {
        ID_SHOW_JOBS | ID_SHOW_LOG => {
            with(|a| a.queue.show_tab(usize::from(id == ID_SHOW_LOG)));
        }
        ID_PAUSE => {
            with(|a| {
                let mut rows = a.queue.selected();
                if rows.is_empty() {
                    rows = (0..a.queue.entries.len()).collect();
                }
                a.queue.pause(&rows);
            });
        }
        ID_RESUME | ID_RESUME_ALL => {
            let rows = with(|a| {
                let q = &a.queue;
                let rows: Vec<usize> = if id == ID_RESUME_ALL {
                    (0..q.entries.len()).collect()
                } else {
                    q.selected()
                };
                rows.into_iter()
                    .filter(|&i| q.entries.get(i).is_some_and(Entry::resumable))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
            let mut errors = Vec::new();
            for i in rows {
                let uri = with(|a| a.queue.entries.get(i).map(|e| e.job.remote.clone())).flatten();
                let Some(uri) = uri else { continue };
                let t = browsing_transport(&uri);
                if let Some(Err(e)) = with(|a| {
                    let cfg = a.config.transfer.clone();
                    a.queue.send(i, t, &cfg)
                }) {
                    errors.push(e);
                }
            }
            if !errors.is_empty() {
                errors.dedup();
                error_box(
                    hwnd,
                    &format!("再開できませんでした。\n{}", errors.join("\n")),
                );
            }
        }
        ID_CANCEL_JOB => {
            let Some(rows) = with(|a| a.queue.selected()) else {
                return;
            };
            if rows.is_empty() {
                return;
            }
            let r = unsafe {
                MessageBoxW(
                    Some(hwnd),
                    &HSTRING::from(format!(
                        "選んだ {} 件の転送を取り消しますか？\n途中まで送ったファイル（.yypart）も消します。",
                        rows.len()
                    )),
                    w!("yysftp"),
                    MB_OKCANCEL | MB_ICONQUESTION,
                )
            };
            if r != IDOK {
                return;
            }
            // 接続は先に集める（取り消しの中で状態を借り直さない）
            let transports: Vec<(RemoteUri, Option<Arc<dyn Transport>>)> = with(|a| {
                rows.iter()
                    .filter_map(|&i| a.queue.entries.get(i))
                    .map(|e| {
                        let t = e.job.remote.target();
                        (
                            e.job.remote.clone(),
                            a.browser(&t).map(|b| b.transport.clone()),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
            with(|a| {
                a.queue.cancel(rows, |u| {
                    transports
                        .iter()
                        .find(|(x, _)| x.same(u))
                        .and_then(|(_, t)| t.clone())
                })
            });
        }
        ID_CLEAR_DONE => {
            with(|a| a.queue.clear_done());
        }
        ID_OPEN_LOCAL => {
            let path = with(|a| {
                let q = &a.queue;
                let i = *q.selected().first()?;
                let j = &q.entries.get(i)?.job;
                Some(if j.local.exists() {
                    j.local.clone()
                } else if j.local_part().exists() {
                    j.local_part()
                } else {
                    j.local.parent()?.to_owned()
                })
            })
            .flatten();
            if let Some(p) = path {
                let _ = std::process::Command::new("explorer.exe")
                    .arg(format!("/select,{}", p.display()))
                    .spawn();
            }
        }
        _ => {}
    }
}

/// 起動したとき: ジャーナルに残っている転送を一覧に並べ、再開するか尋ねる。
pub(super) fn offer_resume(frame: HWND) {
    let Some((n, crashed)) = with(|a| {
        let q = &mut a.queue;
        if let Some(c) = &q.crashed {
            q.tlog.line(
                None,
                &format!(
                    "前回の yysftp（{c}）は正常に終了しませんでした。ジャーナルに残った転送は、確かに送り終えた位置から再開できます"
                ),
            );
        }
        if q.lock.is_none() {
            if q.journal.is_some() {
                q.tlog.line(
                    None,
                    "ほかの yysftp がジャーナルを使っているため、前回の転送はそちらで再開してください",
                );
            }
            return (0, false);
        }
        let jobs = q.journal.as_ref().map(|j| j.load()).unwrap_or_default();
        let n = jobs.len();
        for mut job in jobs {
            if job.state == State::Queued || job.state == State::Running {
                job.state = State::Interrupted;
            }
            job.current = job.done;
            a.queue.tlog.line(
                Some(job.id),
                &format!(
                    "ジャーナルから読みました: {}（{} / {}、{}）",
                    job.label(),
                    xfer::human(job.done),
                    xfer::human(job.size),
                    job.state.label()
                ),
            );
            a.queue.add(job);
        }
        (n, a.queue.crashed.is_some())
    }) else {
        return;
    };
    if n == 0 {
        return;
    }
    let head = if crashed {
        "前回の yysftp は正常に終了しませんでした。\n"
    } else {
        ""
    };
    let text = format!(
        "{head}前回終わらなかった転送が {n} 件あります。続きから再開しますか？\n\
         （「いいえ」を選んでも、転送の一覧の右クリックの「再開」で後から続けられます）"
    );
    let r = unsafe {
        MessageBoxW(
            Some(frame),
            &HSTRING::from(text),
            w!("yysftp"),
            MB_YESNO | MB_ICONQUESTION,
        )
    };
    if r == IDYES {
        command(frame, ID_RESUME_ALL);
    }
}

/// 同じ名前のファイルがあるときの答え。
enum Conflict {
    Overwrite,
    Skip,
}

fn ask_conflict(owner: HWND, names: &[String]) -> Option<Conflict> {
    if names.is_empty() {
        return Some(Conflict::Skip);
    }
    let list: Vec<&str> = names.iter().take(10).map(String::as_str).collect();
    let more = if names.len() > 10 {
        format!("\n…ほか {} 件", names.len() - 10)
    } else {
        String::new()
    };
    let text = format!(
        "送り先に同じ名前のファイルが {} 個あります。\n\n{}{more}\n\n\
         「はい」: 置き換える　「いいえ」: そのファイルは飛ばす　「キャンセル」: 転送をやめる",
        names.len(),
        list.join("\n")
    );
    let r = unsafe {
        MessageBoxW(
            Some(owner),
            &HSTRING::from(text),
            w!("yysftp"),
            MB_YESNOCANCEL | MB_ICONQUESTION,
        )
    };
    match r {
        IDYES => Some(Conflict::Overwrite),
        IDNO => Some(Conflict::Skip),
        _ => None,
    }
}

/// 転送するものの絞り込み（転送の設定のファイルマスク）。
pub(super) struct Filter {
    pub mask: FileMask,
    /// 選んだものが入っているフォルダ（`/` 区切り。マスクのパスの基準）
    pub base: String,
    /// マスクで除いたファイルの数
    pub excluded: usize,
}

impl Filter {
    pub(super) fn new(mask: FileMask, base: String) -> Filter {
        Filter {
            mask,
            base,
            excluded: 0,
        }
    }

    fn candidate<'a>(
        name: &'a str,
        dir: &'a str,
        is_dir: bool,
        size: u64,
        mtime: i64,
        local: bool,
    ) -> Candidate<'a> {
        Candidate {
            name,
            dir,
            is_dir,
            size: (!is_dir).then_some(size),
            mtime: (!is_dir).then_some(mtime),
            local,
        }
    }

    /// ファイルを送るか（除いたら数える）。
    fn file(&mut self, name: &str, dir: &str, size: u64, mtime: i64, local: bool) -> bool {
        let ok = self.mask.matches_path(
            &Self::candidate(name, dir, false, size, mtime, local),
            &self.base,
        );
        if !ok {
            self.excluded += 1;
        }
        ok
    }

    /// フォルダの中を辿るか（除くフォルダのマスクに合えば辿らない）。
    fn dir(&self, name: &str, dir: &str, local: bool) -> bool {
        !self
            .mask
            .excludes_dir(&Self::candidate(name, dir, true, 0, 0, local))
    }
}

/// 手元のパスをマスクに当てる形（`/` 区切り）にする。
pub(super) fn slashed(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// 手元のフォルダをたどる: 作るフォルダ（`base` からの相対）と、送るファイル。
fn walk_local(
    dir: &Path,
    rel: &[u8],
    depth: usize,
    filter: &mut Filter,
    dirs: &mut Vec<Vec<u8>>,
    files: &mut Vec<(PathBuf, Vec<u8>)>,
) {
    dirs.push(rel.to_vec());
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    let here = slashed(dir);
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let child = yy_remote::join_remote(rel, name.as_bytes());
        let path = e.path();
        match std::fs::metadata(&path) {
            Ok(m) if m.is_dir() => {
                if filter.dir(&name, &here, true) {
                    walk_local(&path, &child, depth + 1, filter, dirs, files);
                }
            }
            Ok(m)
                if m.is_file()
                    && filter.file(&name, &here, m.len(), xfer::mtime_of(&m) as i64, true) =>
            {
                files.push((path, child));
            }
            _ => {}
        }
    }
}

/// 手元のファイル・フォルダを、表示している接続先のフォルダに送る。
pub(super) fn upload(hwnd: HWND, paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    let Some(Some(loc)) = with(|a| a.loc.clone()) else {
        info_box(hwnd, "先に送り先（接続先のフォルダ）を開いてください。");
        return;
    };
    let protocol = super::protocol_for(&loc.target);
    let options = super::xferopts::current();
    // 送るもの（接続先のパスは表示しているフォルダからの相対）
    let mut dirs: Vec<Vec<u8>> = Vec::new();
    let mut files: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    let base = paths[0].parent().map(slashed).unwrap_or_default();
    let mut filter = Filter::new(options.mask.clone(), base);
    for p in &paths {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let here = p.parent().map(slashed).unwrap_or_default();
        match std::fs::metadata(p) {
            Ok(m) if m.is_dir() => {
                if filter.dir(&name, &here, true) {
                    walk_local(p, name.as_bytes(), 0, &mut filter, &mut dirs, &mut files);
                }
            }
            Ok(m) => {
                if filter.file(&name, &here, m.len(), xfer::mtime_of(&m) as i64, true) {
                    files.push((p.clone(), name.into_bytes()));
                }
            }
            Err(e) => {
                error_box(hwnd, &format!("{} を読めません。\n{e}", p.display()));
                return;
            }
        }
    }
    if files.is_empty() && dirs.is_empty() {
        if filter.excluded > 0 {
            info_box(
                hwnd,
                &format!(
                    "転送の設定のファイルマスク（{}）で、送るものがすべて除かれました（{} 件）。",
                    options.mask, filter.excluded
                ),
            );
        }
        return;
    }
    // 接続先でフォルダを作り、同じ名前のファイルがあるか確かめる
    let base = loc.path.clone();
    let mk: Vec<Vec<u8>> = dirs
        .iter()
        .map(|d| yy_remote::join_remote(&base, d))
        .collect();
    let check: Vec<Vec<u8>> = files
        .iter()
        .map(|(_, r)| yy_remote::join_remote(&base, r))
        .collect();
    let label = if dirs.is_empty() {
        "送り先を確かめています…（Esc で中止）"
    } else {
        "送り先のフォルダを作っています…（Esc で中止）"
    };
    let exists = match super::remote_op(&loc.target, label, move |s: &dyn RemoteFs| {
        s.ensure_dirs(&mk)?;
        // 既にあるものの更新日時（秒）
        Ok(s.stat_many(&check)?
            .into_iter()
            .map(|i| i.map(|i| i.id.mtime_ns.div_euclid(1_000_000_000)))
            .collect::<Vec<Option<i64>>>())
    }) {
        Ok(v) => v,
        Err(e) => {
            error_box(hwnd, &format!("送り先を準備できませんでした。\n{e}"));
            return;
        }
    };
    // 新しいものだけ: 送り先の方が新しいか同じものは飛ばし、残りは確かめずに置き換える
    let mut not_newer = 0usize;
    let mut todo: Vec<(&PathBuf, &Vec<u8>, bool)> = Vec::new();
    for ((local, rel), remote) in files.iter().zip(&exists) {
        match remote {
            Some(r) if options.newer_only => {
                let l = std::fs::metadata(local).map_or(0, |m| xfer::mtime_of(&m) as i64);
                if l <= *r {
                    not_newer += 1;
                } else {
                    todo.push((local, rel, true));
                }
            }
            Some(_) => todo.push((local, rel, true)),
            None => todo.push((local, rel, false)),
        }
    }
    let conflicts: Vec<String> = if options.newer_only {
        Vec::new()
    } else {
        todo.iter()
            .filter(|t| t.2)
            .map(|t| yy_remote::display(t.1))
            .collect()
    };
    let Some(answer) = ask_conflict(hwnd, &conflicts) else {
        return;
    };
    let mut jobs = Vec::new();
    let mut errors = Vec::new();
    for (local, rel, exists) in todo {
        if exists && !options.newer_only && matches!(answer, Conflict::Skip) {
            continue;
        }
        let remote = loc.child(rel).uri();
        match xfer::upload_job(0, protocol, local, remote, exists) {
            Ok(j) => jobs.push(j),
            Err(e) => errors.push(format!("{}: {e}", local.display())),
        }
    }
    enqueue(hwnd, jobs, errors);
    note_skipped(filter.excluded, not_newer);
}

/// 転送の設定で飛ばしたものを知らせる（ステータスバー）。
fn note_skipped(excluded: usize, not_newer: usize) {
    let mut parts = Vec::new();
    if excluded > 0 {
        parts.push(format!("ファイルマスクで除いたもの {excluded} 件"));
    }
    if not_newer > 0 {
        parts.push(format!("送り先の方が新しいか同じもの {not_newer} 件"));
    }
    if !parts.is_empty() {
        super::set_status(&format!("転送しませんでした: {}", parts.join("、")));
    }
}

/// 接続先のフォルダをたどる: 作るフォルダと、受け取るファイル（パス・相対パス・大きさ・更新日時）。
type RemoteFile = (Vec<u8>, Vec<u8>, u64, u64);

fn walk_remote(
    s: &dyn RemoteFs,
    path: &[u8],
    rel: &[u8],
    depth: usize,
    filter: &mut Filter,
    dirs: &mut Vec<Vec<u8>>,
    files: &mut Vec<RemoteFile>,
) -> std::io::Result<()> {
    dirs.push(rel.to_vec());
    if depth > MAX_DEPTH {
        return Ok(());
    }
    let mut entries = s.entries(path)?;
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let here = yy_remote::display(path);
    // リンクの指す先は、まとめて調べる
    let links: Vec<Vec<u8>> = entries
        .iter()
        .filter(|e| e.attrs.is_symlink())
        .map(|e| yy_remote::join_remote(path, &e.name))
        .collect();
    let mut targets = if links.is_empty() {
        Vec::new()
    } else {
        s.stat_many(&links)?
    }
    .into_iter();
    for e in entries {
        if e.name == b"." || e.name == b".." {
            continue;
        }
        let name = yy_remote::display(&e.name);
        let full = yy_remote::join_remote(path, &e.name);
        let child = yy_remote::join_remote(rel, &e.name);
        let attrs = if e.attrs.is_symlink() {
            // リンク先がフォルダなら（輪にならないよう）たどらない
            match targets.next().flatten() {
                Some(i) if i.is_dir() => continue,
                Some(i) => yy_remote::fs::attrs_of(Some(&i)),
                None => continue,
            }
        } else {
            e.attrs
        };
        if attrs.is_dir() {
            if filter.dir(&name, &here, false) {
                walk_remote(s, &full, &child, depth + 1, filter, dirs, files)?;
            }
        } else if filter.file(
            &name,
            &here,
            attrs.size.unwrap_or(0),
            attrs.mtime.map_or(0, i64::from),
            false,
        ) {
            files.push((
                full,
                child,
                attrs.size.unwrap_or(0),
                attrs.mtime.map_or(0, u64::from),
            ));
        }
    }
    Ok(())
}

/// ダウンロードの既定の保存先（設定、なければ「ダウンロード」フォルダ）。
fn default_download_dir() -> PathBuf {
    let cfg = with(|a| a.config.transfer.download_dir.clone()).unwrap_or_default();
    if !cfg.trim().is_empty() {
        return PathBuf::from(cfg.trim());
    }
    std::env::var_os("USERPROFILE")
        .map(|p| PathBuf::from(p).join("Downloads"))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 一覧で選んでいる項目を `dest`（なければ既定の保存先）に受け取る。
pub(super) fn download_selected(dest: Option<PathBuf>) {
    let Some(Some((loc, items))) = with(|a| {
        let loc = a.loc.clone()?;
        let items: Vec<(Vec<u8>, Option<yy_remote::sftp::Attrs>)> = a
            .selected()
            .iter()
            .filter_map(|&i| a.items.get(i))
            .map(|i| (i.name.clone(), Some(i.attrs.clone())))
            .collect();
        Some((loc, items))
    }) else {
        return;
    };
    download_items(loc, items, dest.unwrap_or_else(default_download_dir));
}

/// 接続先のフォルダ（`ssh://…`）を `dest` の中に受け取るよう、転送の一覧に入れる（`yysftp --download`。
/// エディタ・ターミナルの「zip にしてダウンロード」で zip が大きすぎたとき）。
pub(super) fn download_folder(uri: RemoteUri, dest: PathBuf) {
    let name = yy_proto::file_name(&uri.path).to_vec();
    let parent = yy_proto::parent_path(&uri.path);
    let loc = super::Loc {
        target: uri.target(),
        path: parent,
    };
    download_items(loc, vec![(name, None)], dest);
}

/// `loc` の中の `items`（名前と属性。属性がなければ調べる）を `dest` に受け取る。
fn download_items(
    loc: super::Loc,
    items: Vec<(Vec<u8>, Option<yy_remote::sftp::Attrs>)>,
    dest: PathBuf,
) {
    let Some(hwnd) = with(|a| a.frame) else {
        return;
    };
    let protocol = super::protocol_for(&loc.target);
    if items.is_empty() {
        return;
    }
    let base = loc.path.clone();
    let options = super::xferopts::current();
    let mask = options.mask.clone();
    let listed = super::remote_op(
        &loc.target,
        "受け取るものを調べています…（Esc で中止）",
        move |s: &dyn RemoteFs| {
            let mut dirs = Vec::new();
            let mut files = Vec::new();
            let here = yy_remote::display(&base);
            let mut filter = Filter::new(mask.clone(), here.clone());
            for (name, attrs) in &items {
                let n = yy_remote::display(name);
                let full = yy_remote::join_remote(&base, name);
                let attrs = match attrs {
                    Some(a) if !a.is_symlink() => a.clone(),
                    _ => s.attrs(&full)?,
                };
                if attrs.is_dir() {
                    if filter.dir(&n, &here, false) {
                        walk_remote(s, &full, name, 0, &mut filter, &mut dirs, &mut files)?;
                    }
                } else if filter.file(
                    &n,
                    &here,
                    attrs.size.unwrap_or(0),
                    attrs.mtime.map_or(0, i64::from),
                    false,
                ) {
                    files.push((
                        full,
                        name.clone(),
                        attrs.size.unwrap_or(0),
                        attrs.mtime.map_or(0, u64::from),
                    ));
                }
            }
            Ok((dirs, files, filter.excluded))
        },
    );
    let (dirs, files, excluded) = match listed {
        Ok(v) => v,
        Err(e) => {
            error_box(hwnd, &format!("受け取るものを調べられませんでした。\n{e}"));
            return;
        }
    };
    let local_of = |rel: &[u8]| -> PathBuf {
        let mut p = dest.clone();
        for part in String::from_utf8_lossy(rel)
            .split('/')
            .filter(|s| !s.is_empty())
        {
            p.push(sanitize(part));
        }
        p
    };
    if let Err(e) = std::fs::create_dir_all(&dest) {
        error_box(hwnd, &format!("{} を作れません。\n{e}", dest.display()));
        return;
    }
    for d in &dirs {
        let p = local_of(d);
        if let Err(e) = std::fs::create_dir_all(&p) {
            error_box(hwnd, &format!("{} を作れません。\n{e}", p.display()));
            return;
        }
    }
    // 新しいものだけ: 手元の方が新しいか同じものは飛ばし、残りは確かめずに置き換える
    let mut not_newer = 0usize;
    let files: Vec<&RemoteFile> = files
        .iter()
        .filter(|f| {
            if !options.newer_only {
                return true;
            }
            match std::fs::metadata(local_of(&f.1)) {
                Ok(m) if xfer::mtime_of(&m) >= f.3 => {
                    not_newer += 1;
                    false
                }
                _ => true,
            }
        })
        .collect();
    let conflicts: Vec<String> = if options.newer_only {
        Vec::new()
    } else {
        files
            .iter()
            .filter(|f| local_of(&f.1).exists())
            .map(|f| local_of(&f.1).display().to_string())
            .collect()
    };
    let Some(answer) = ask_conflict(hwnd, &conflicts) else {
        return;
    };
    let mut jobs = Vec::new();
    for (full, rel, size, mtime) in files {
        let local = local_of(rel);
        let exists = local.exists();
        if exists && !options.newer_only && matches!(answer, Conflict::Skip) {
            continue;
        }
        let mut uri = loc.uri();
        uri.path = full.clone();
        jobs.push(xfer::download_job(
            0, protocol, uri, *size, *mtime, &local, exists,
        ));
    }
    enqueue(hwnd, jobs, Vec::new());
    note_skipped(excluded, not_newer);
}

/// Windows のファイル名に使えない文字を置き換える。
fn sanitize(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect();
    let trimmed = s.trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        "_".into()
    } else {
        trimmed.to_owned()
    }
}

/// 番号を振って一覧に加え、作業スレッドに送る。
pub(super) fn enqueue(hwnd: HWND, jobs: Vec<Job>, mut errors: Vec<String>) {
    let (count, total, failed) = add_jobs(jobs);
    errors.extend(failed.into_iter().map(|(_, e)| e));
    report_added(hwnd, count, total, errors);
}

/// 一覧に加える（知らせは出さない）。加えた数・大きさと、加えられなかったもの（同じ転送が転送中など）。
pub(super) fn add_jobs(jobs: Vec<Job>) -> (usize, u64, Vec<(Job, String)>) {
    let mut count = 0usize;
    let mut total = 0u64;
    let mut failed = Vec::new();
    for mut job in jobs {
        let t = browsing_transport(&job.remote);
        let r = with(|a| {
            let cfg = a.config.transfer.clone();
            let q = &mut a.queue;
            let i = match q.find_same(job.direction, &job.local, &job.remote) {
                Some(i) if q.entries[i].active() => {
                    return Err(format!("{}: すでに転送中です", job.label()));
                }
                // 中断していた同じ転送は、その続きとして再開する
                Some(i) => i,
                None => {
                    job.id = q.take_id();
                    q.add(job.clone())
                }
            };
            q.send(i, t, &cfg)
        });
        match r {
            Some(Ok(())) => {
                count += 1;
                total += job.size;
            }
            Some(Err(e)) => failed.push((job, e)),
            None => {}
        }
    }
    (count, total, failed)
}

fn report_added(hwnd: HWND, count: usize, total: u64, mut errors: Vec<String>) {
    if count > 0 {
        with(|a| {
            a.queue.show_tab(0);
            a.set_status(&format!(
                "{count} 個のファイル（{}）を転送の一覧に入れました",
                xfer::human(total)
            ));
        });
    }
    if !errors.is_empty() {
        let more = if errors.len() > 10 {
            format!("\n…ほか {} 件", errors.len() - 10)
        } else {
            String::new()
        };
        errors.truncate(10);
        error_box(
            hwnd,
            &format!(
                "転送に加えられなかったものがあります。\n{}{more}",
                errors.join("\n")
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_windows_names() {
        assert_eq!(sanitize("a:b*c?.txt"), "a_b_c_.txt");
        assert_eq!(sanitize("name. "), "name");
        assert_eq!(sanitize("..."), "_");
        assert_eq!(sanitize("日本語.csv"), "日本語.csv");
    }

    #[test]
    fn lock_detects_other_instances_and_crashes() {
        let dir = std::env::temp_dir().join(format!("yysftp-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // 初めて: 持ち主になり、落ちた記録はない
        let (first, crashed) = take_lock(&dir);
        assert!(first.is_some());
        assert!(crashed.is_none());
        // 動いている間は、ほかの yysftp は持ち主になれない
        let (second, _) = take_lock(&dir);
        assert!(second.is_none());
        // 印を消さずに終わった（落ちた）: 次は持ち主になれ、前回の内容が分かる
        drop(first);
        let (third, crashed) = take_lock(&dir);
        assert!(third.is_some());
        assert!(crashed.unwrap().contains("プロセス"));
        // 正常に終了した（印を消した）: 次は落ちた扱いにしない
        let (path, file) = third.unwrap();
        drop(file);
        std::fs::remove_file(path).unwrap();
        let (fourth, crashed) = take_lock(&dir);
        assert!(fourth.is_some() && crashed.is_none());
        drop(fourth);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn limits_transfers_per_host() {
        let mut s = Slots::default();
        // ゲートウェイ（上限 1）は 1 つ転送中なら次を待たせ、ほかの接続先は始める
        assert!(s.has_room("gw", 1));
        s.begin("gw");
        assert!(!s.has_room("gw", 1));
        assert!(s.has_room("web", 2));
        s.begin("web");
        assert!(s.has_room("web", 2));
        s.begin("web");
        assert!(!s.has_room("web", 2));
        s.finish("gw");
        assert!(s.has_room("gw", 1));
        assert!(!s.running.contains_key("gw"));
        // 上限 0 は 1 とみなす
        assert!(s.has_room("other", 0));
    }

    /// 一覧とは別の接続は、転送ごとに作り直さず、作れない接続先では一度だけ試す。
    #[test]
    fn separate_connections_are_reused_and_refusals_remembered() {
        struct Fake(AtomicBool);
        impl Transport for Fake {
            fn exec(&self, _: &[u8]) -> std::io::Result<yy_remote::Process> {
                unreachable!()
            }
            fn is_closed(&self) -> bool {
                self.0.load(Ordering::Relaxed)
            }
        }
        let made = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let work = |host: &str, ok: bool| {
            let made = made.clone();
            let connect: BackgroundConnect = Arc::new(move |_: &TransferLog, _| {
                made.fetch_add(1, Ordering::Relaxed);
                if ok {
                    Ok(Arc::new(Fake(AtomicBool::new(false))) as Arc<dyn Transport>)
                } else {
                    Err(std::io::ErrorKind::Interrupted.into())
                }
            });
            Work {
                run: 1,
                job: xfer::download_job(
                    1,
                    Protocol::Scp,
                    RemoteUri::parse("ssh://u@h/f").unwrap(),
                    1,
                    0,
                    Path::new("f"),
                    true,
                ),
                cancel: Arc::default(),
                discard: Arc::default(),
                connect: None,
                transport: None,
                retry: xfer::Retry::default(),
                scp_chunk: 1,
                speed_limit: 0,
                host: host.into(),
                host_limit: 1,
                hasher: None,
                separate: Some(connect),
            }
        };
        let count = || made.load(Ordering::Relaxed);
        let tlog = TransferLog::new(None, String::new);
        let shared = Shared::new(mpsc::channel().1);
        let t = shared.separate(&work("a", true), &tlog).unwrap();
        shared.keep_separate("a", None, t.clone());
        let again = shared.separate(&work("a", true), &tlog).unwrap();
        assert!(Arc::ptr_eq(&t, &again));
        assert_eq!(count(), 1);
        // 使っている間と、ほかの接続先・切れた接続では、新しく作る
        assert!(shared.separate(&work("a", true), &tlog).is_some());
        assert!(shared.separate(&work("b", true), &tlog).is_some());
        assert_eq!(count(), 3);
        let closed: Arc<dyn Transport> = Arc::new(Fake(AtomicBool::new(true)));
        shared.keep_separate("a", Some(t.as_ref()), closed.clone());
        assert!(shared.separate(&work("a", true), &tlog).is_some());
        assert_eq!(count(), 4);
        for _ in 0..3 {
            assert!(shared.separate(&work("c", false), &tlog).is_none());
        }
        assert_eq!(count(), 5);
        // 別の接続を使う間に一覧の接続が切れた接続先では、以後は作らない
        shared.keep_separate("b", Some(closed.as_ref()), t);
        assert!(shared.separate(&work("b", true), &tlog).is_none());
        assert_eq!(count(), 5);
        // シェル 1 本の方式でない接続先では作らない
        let mut w = work("d", true);
        w.separate = None;
        assert!(shared.separate(&w, &tlog).is_none());
    }

    #[test]
    fn walks_local_folders() {
        let dir = std::env::temp_dir().join(format!("yysftp-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("top").join("sub")).unwrap();
        std::fs::write(dir.join("top").join("a.txt"), b"a").unwrap();
        std::fs::write(dir.join("top").join("sub").join("b.txt"), b"b").unwrap();
        let (mut dirs, mut files) = (Vec::new(), Vec::new());
        let base = slashed(&dir);
        let mut all = Filter::new(FileMask::all(), base.clone());
        walk_local(&dir.join("top"), b"top", 0, &mut all, &mut dirs, &mut files);
        assert_eq!(dirs, vec![b"top".to_vec(), b"top/sub".to_vec()]);
        let rel: Vec<&[u8]> = files.iter().map(|(_, r)| r.as_slice()).collect();
        assert_eq!(rel, vec![&b"top/a.txt"[..], &b"top/sub/b.txt"[..]]);
        // 転送の設定のマスク: 除くフォルダの中は辿らず、合わないファイルは数える
        std::fs::write(dir.join("top").join("c.log"), b"c").unwrap();
        let (mut dirs, mut files) = (Vec::new(), Vec::new());
        let mut f = Filter::new(FileMask::parse("*.txt|sub/").unwrap(), base);
        walk_local(&dir.join("top"), b"top", 0, &mut f, &mut dirs, &mut files);
        assert_eq!(dirs, vec![b"top".to_vec()]);
        let rel: Vec<&[u8]> = files.iter().map(|(_, r)| r.as_slice()).collect();
        assert_eq!(rel, vec![&b"top/a.txt"[..]]);
        assert_eq!(f.excluded, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

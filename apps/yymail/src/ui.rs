//! Three-pane Win32 mailbox. Network and credential work stay off the UI thread.
#![allow(unsafe_code)]

mod native;

use std::{
    cell::RefCell,
    io::Read,
    sync::mpsc::{self, Receiver, Sender},
    time::SystemTime,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::WindowsAndMessaging::*,
};
use yymail::{
    Account, Attachment, Draft, Folder, MAX_SEND_ATTACHMENT_BYTES, Message, MessageKey, Page,
    Provider, Result, Rule, RuleAction, Secrets, Session, Summary, auth, demo, first_matching_rule,
};

use crate::{backend::Mailboxes, hooks, storage::Store};
use native::*;

enum Work {
    Folders(String),
    List {
        account: String,
        folder: String,
        query: String,
        cursor: Option<String>,
    },
    Filter {
        account: String,
        inbox: String,
    },
    Read {
        account: String,
        key: MessageKey,
        unread: bool,
    },
    ReadState {
        account: String,
        key: MessageKey,
        read: bool,
    },
    Trash {
        account: String,
        key: MessageKey,
    },
    Send {
        account: String,
        draft: Draft,
    },
    Register(Account, Secrets),
    Remove(String),
}

enum Reply {
    Folders(Vec<Folder>),
    Listed(Page, bool, Option<FilterReport>),
    Filtered(FilterReport),
    Opened(Message, bool, bool),
    ReadState(bool),
    Trashed,
    Sent,
    Registered(Vec<Account>, String),
    Removed(Vec<Account>),
}

#[derive(Default)]
struct FilterReport {
    moved: Vec<MessageKey>,
    failed: usize,
    hook_status: Option<String>,
}

impl FilterReport {
    fn apply(
        rules: &[Rule],
        page: &mut Page,
        mut execute: impl FnMut(&MessageKey, &RuleAction) -> Result<()>,
    ) -> Self {
        let mut report = Self::default();
        page.messages.retain(|mail| {
            let Some(rule) = first_matching_rule(rules, mail) else {
                return true;
            };
            let result = execute(&mail.key, &rule.action);
            if result.is_ok() {
                report.moved.push(mail.key.clone());
                false
            } else {
                report.failed += 1;
                true
            }
        });
        report
    }

    fn status(&self) -> Option<String> {
        let filtered = (!self.moved.is_empty() || self.failed != 0).then(|| {
            format!(
                "自動振り分け {} 件 · サーバーで確認できなかった移動 {} 件",
                self.moved.len(),
                self.failed
            )
        });
        match (&self.hook_status, filtered) {
            (Some(hooks), Some(filtered)) => Some(format!("{hooks} · {filtered}")),
            (Some(hooks), None) => Some(hooks.clone()),
            (None, filtered) => filtered,
        }
    }
}

fn apply_filters(session: &mut Session, rules: &[Rule], page: &mut Page) -> FilterReport {
    FilterReport::apply(rules, page, |key, action| match action {
        RuleAction::Move { folder, .. } => session.move_to(key, folder),
        RuleAction::Trash => session.trash(key),
    })
}

fn check_inbox(
    mail: &mut Mailboxes,
    account: &str,
    folder: &str,
    page: &mut Page,
    started: SystemTime,
) -> Result<FilterReport> {
    let hook_status = match hooks::sync(mail, account, folder, page, started) {
        Ok(report) if report.initialized => Some("受信スクリプトの開始位置を記録しました。".into()),
        Ok(report) if report.queued != 0 => Some(format!(
            "受信スクリプト {} 件をキューに登録しました。",
            report.queued
        )),
        Ok(_) => None,
        Err(error) => {
            // Keep the messages available so delivery can be retried at the next check.
            return Ok(FilterReport {
                hook_status: Some(error.to_string()),
                ..FilterReport::default()
            });
        }
    };
    let rules = account_rules(&mail.store, account)?;
    let mut report = if rules.is_empty() {
        FilterReport::default()
    } else {
        mail.with(account, |session| Ok(apply_filters(session, &rules, page)))?
    };
    report.hook_status = hook_status;
    Ok(report)
}

impl Work {
    fn perform(self, mail: &mut Mailboxes) -> Result<Reply> {
        use Work::*;
        Ok(match self {
            Folders(account) => Reply::Folders(mail.with(&account, |session| session.folders())?),
            List {
                account,
                folder,
                query,
                cursor,
            } => {
                let started = SystemTime::now();
                let mut page = mail.with(&account, |session| {
                    session.list(&folder, &query, cursor.as_deref())
                })?;
                let report = if folder.eq_ignore_ascii_case("inbox")
                    && query.trim().is_empty()
                    && cursor.is_none()
                {
                    let report = check_inbox(mail, &account, &folder, &mut page, started)?;
                    if !report.moved.is_empty() {
                        // Paging cursors belong to the listing before the mailbox changed.
                        match mail.with(&account, |session| session.list(&folder, "", None)) {
                            Ok(updated) => page = updated,
                            Err(_) => page.next = None,
                        }
                    }
                    Some(report)
                } else {
                    None
                };
                Reply::Listed(page, cursor.is_some(), report)
            }
            Filter { account, inbox } => {
                let started = SystemTime::now();
                let mut page = mail.with(&account, |session| session.list(&inbox, "", None))?;
                let report = check_inbox(mail, &account, &inbox, &mut page, started)?;
                Reply::Filtered(report)
            }
            Read {
                account,
                key,
                unread,
            } => mail.with(&account, |session| {
                let message = session.read(&key)?;
                let marked = unread && session.set_read(&key, true).is_ok();
                Ok(Reply::Opened(message, marked, unread && !marked))
            })?,
            ReadState { account, key, read } => {
                mail.with(&account, |session| session.set_read(&key, read))?;
                Reply::ReadState(read)
            }
            Trash { account, key } => {
                mail.with(&account, |session| session.trash(&key))?;
                Reply::Trashed
            }
            Send { account, draft } => {
                mail.with(&account, |session| session.send(&draft))?;
                Reply::Sent
            }
            Register(account, secrets) => {
                let account = mail.authorize(account, secrets, open_browser)?;
                Reply::Registered(mail.store.settings()?.accounts, account.id)
            }
            Remove(account) => {
                mail.remove(&account)?;
                Reply::Removed(mail.store.settings()?.accounts)
            }
        })
    }
}

fn account_rules(store: &Store, id: &str) -> Result<Vec<Rule>> {
    Ok(store
        .settings()?
        .rules
        .into_iter()
        .filter(|rule| rule.account == id)
        .collect())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Mail,
    Account,
    Compose,
    Rules,
}

struct App {
    window: Window,
    request: Sender<Work>,
    results: Receiver<Result<Reply>>,
    hook_notices: Receiver<String>,
    store: Store,
    accounts: Vec<Account>,
    account: Option<usize>,
    folders: Vec<Folder>,
    folder: Option<usize>,
    messages: Vec<Summary>,
    selected: Option<usize>,
    opened: Option<Message>,
    query: String,
    next: Option<String>,
    busy: bool,
    view: View,
    provider: usize,
    reconnect: bool,
    attachments: Vec<Attachment>,
    reply_id: Option<String>,
    reply_thread: Option<String>,
    rules: Vec<Rule>,
    rule_destinations: Vec<Folder>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

pub fn run(force_demo: bool) -> std::result::Result<(), String> {
    let store = Store::open().map_err(|error| error.to_string())?;
    let accounts = store
        .settings()
        .map_err(|error| error.to_string())?
        .accounts;
    let window = Window::create(frame).map_err(|error| error.to_string())?;
    let hwnd = window.handle;
    let handle = hwnd.0 as isize;
    let (request, work) = mpsc::channel::<Work>();
    let (done, results) = mpsc::channel();
    let (hook_sender, hook_notices) = mpsc::channel();
    let _queue_worker = if force_demo {
        None
    } else {
        Some(
            hooks::Worker::start(store.clone(), move |notice| {
                if hook_sender.send(notice).is_ok() {
                    let _ = post_frame_event(handle, HOOK_NOTICE);
                }
            })
            .map_err(|error| error.to_string())?,
        )
    };
    let worker_store = store.clone();
    std::thread::Builder::new()
        .name("yymail-connection".into())
        .spawn(move || {
            let mut mail = Mailboxes::new(worker_store);
            while let Ok(work) = work.recv() {
                if done.send(work.perform(&mut mail)).is_err() {
                    break;
                }
                if post_frame_event(handle, RESULT_READY).is_err() {
                    break;
                }
            }
        })
        .map_err(|error| error.to_string())?;
    APP.with(|slot| {
        let mut slot = slot.borrow_mut();
        let app = slot.insert(App {
            window,
            request,
            results,
            hook_notices,
            store,
            accounts,
            account: None,
            folders: Vec::new(),
            folder: None,
            messages: Vec::new(),
            selected: None,
            opened: None,
            query: String::new(),
            next: None,
            busy: false,
            view: View::Mail,
            provider: 0,
            reconnect: false,
            attachments: Vec::new(),
            reply_id: None,
            reply_thread: None,
            rules: Vec::new(),
            rule_destinations: Vec::new(),
        });
        let selection = usize::from(!force_demo && !app.accounts.is_empty());
        app.populate_accounts(selection);
        app.switch_account(selection);
        app.window.show();
    });
    let status = message_loop(hwnd);
    APP.with(|slot| slot.borrow_mut().take());
    status.map_err(|error| error.to_string())
}

pub fn startup_error(error: &str) {
    alert(HWND::default(), error);
}

unsafe extern "system" fn frame(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if let Some(result) = native::frame_message(hwnd, message, wparam, lparam) {
        return result;
    }
    let handled = APP.with(|slot| {
        let Ok(mut slot) = slot.try_borrow_mut() else {
            return false;
        };
        let Some(app) = slot.as_mut().filter(|app| app.window.handle == hwnd) else {
            return false;
        };
        match message {
            WM_SIZE | WM_DPICHANGED => app.layout(),
            WM_COMMAND => {
                let id = (wparam.0 & 0xffff) as u16;
                let event = (wparam.0 >> 16) as u16;
                app.command(id, event);
            }
            RESULT_READY => app.on_reply(),
            HOOK_NOTICE => {
                if let Some(notice) = app.hook_notices.try_iter().last() {
                    app.status(&notice);
                }
            }
            WM_TIMER if wparam.0 == RULE_TIMER => app.auto_filter(),
            WM_CLOSE => {
                if app.can_close() {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                }
            }
            _ => return false,
        }
        true
    });
    if handled {
        LRESULT(0)
    } else {
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }
}

impl App {
    fn layout(&self) {
        self.window.layout(self.view, self.provider, self.reconnect);
        self.buttons();
    }

    fn status(&self, text: &str) {
        self.window.set(STATUS, text);
    }

    fn active(&self) -> Option<&Account> {
        self.account.and_then(|index| self.accounts.get(index))
    }

    fn account_id(&self) -> Option<String> {
        self.active().map(|account| account.id.clone())
    }

    fn key(&self) -> Option<MessageKey> {
        self.selected
            .and_then(|index| self.messages.get(index))
            .map(|mail| mail.key.clone())
    }

    fn start(&mut self, work: Work, status: &str) {
        if self.busy {
            return;
        }
        if self.request.send(work).is_err() {
            self.status("通信処理を開始できませんでした。yymail を開き直してください。");
            return;
        }
        self.busy = true;
        self.status(status);
        self.buttons();
    }

    fn buttons(&self) {
        let ready = !self.busy;
        let live = self.active().is_some();
        let selected = self.selected.and_then(|index| self.messages.get(index));
        for id in [
            ACCOUNT_MENU,
            ADD,
            FOLDERS,
            MESSAGES,
            RELOAD,
            SEARCH,
            QUERY,
            BACK,
            PROVIDER,
            SIGN_IN,
            OPEN_HELP,
        ] {
            self.window.enable(id, ready);
        }
        self.window.enable(EDIT_ACCOUNT, ready && live);
        self.window.enable(RULES, ready && live);
        self.window.enable(EDIT_RECEIVE, ready && live);
        self.window.enable(REMOVE_ACCOUNT, ready && self.reconnect);
        self.window.enable(COMPOSE, ready && live);
        self.window.enable(
            REPLY,
            ready
                && live
                && self
                    .opened
                    .as_ref()
                    .is_some_and(|mail| !mail.reply_to.is_empty()),
        );
        self.window.enable(READ_STATE, ready && selected.is_some());
        self.window
            .enable(TRASH, ready && selected.is_some() && live);
        self.window.enable(MORE, ready && self.next.is_some());
        self.window.enable(
            SAVE_ATTACHMENT,
            ready
                && self
                    .opened
                    .as_ref()
                    .is_some_and(|mail| !mail.attachments.is_empty()),
        );
        self.window.enable(SEND, ready && live);
        self.window.enable(ATTACH, ready);
        self.window
            .enable(DETACH, ready && !self.attachments.is_empty());
        self.window.enable(RULE_ADD, ready && live);
        self.window
            .enable(RULE_REMOVE, ready && !self.rules.is_empty());
        for id in [
            ADDRESS,
            CLIENT_ID,
            SECRET,
            TENANT,
            LOGIN,
            IMAP_HOST,
            IMAP_PORT,
            SMTP_HOST,
            SMTP_PORT,
            SMTP_TLS,
            TO,
            CC,
            DRAFT_SUBJECT,
            DRAFT_BODY,
        ] {
            self.window.enable(id, ready);
        }
        self.window.set(
            READ_STATE,
            if selected.is_some_and(|mail| mail.unread) {
                "既読にする"
            } else {
                "未読にする"
            },
        );
    }

    fn populate_accounts(&self, selected: usize) {
        let mut names = vec!["デモメール".to_owned()];
        names.extend(
            self.accounts
                .iter()
                .map(|account| format!("{}  ·  {}", account.address, account.provider.label())),
        );
        self.window
            .items(ACCOUNT_MENU, names.iter().map(String::as_str));
        self.window.select(ACCOUNT_MENU, Some(selected));
    }

    fn switch_account(&mut self, index: usize) {
        self.account = index.checked_sub(1);
        self.rules = self
            .account_id()
            .and_then(|id| account_rules(&self.store, &id).ok())
            .unwrap_or_default();
        self.query.clear();
        self.window.set(QUERY, "");
        self.folders.clear();
        self.folder = None;
        self.window.items(FOLDERS, std::iter::empty::<&str>());
        self.clear_messages();
        self.layout();
        if let Some(account) = self.account_id() {
            self.start(Work::Folders(account), "フォルダーを読み込み中…");
        } else {
            self.loaded_folders(demo::folders());
        }
    }

    fn loaded_folders(&mut self, folders: Vec<Folder>) {
        self.folders = folders;
        self.window.items(
            FOLDERS,
            self.folders.iter().map(|folder| folder.name.as_str()),
        );
        self.folder = self
            .folders
            .iter()
            .position(|folder| {
                folder.id.eq_ignore_ascii_case("inbox")
                    || matches!(folder.name.as_str(), "Inbox" | "受信トレイ")
            })
            .or_else(|| (!self.folders.is_empty()).then_some(0));
        self.window.select(FOLDERS, self.folder);
        if self.folder.is_some() {
            self.fetch(false);
        } else {
            self.status("メールフォルダーがありません。");
        }
    }

    fn clear_messages(&mut self) {
        self.selected = None;
        self.messages.clear();
        self.next = None;
        self.window.items(MESSAGES, std::iter::empty::<&str>());
        self.preview(None);
        self.window.set(LIST_TITLE, "メッセージ");
    }

    fn fetch(&mut self, append: bool) {
        let Some(folder) = self
            .folder
            .and_then(|index| self.folders.get(index))
            .cloned()
        else {
            return;
        };
        let cursor = if append { self.next.clone() } else { None };
        if !append {
            self.clear_messages();
        }
        if let Some(account) = self.account_id() {
            self.start(
                Work::List {
                    account,
                    folder: folder.id,
                    query: self.query.clone(),
                    cursor,
                },
                if self.query.is_empty() {
                    "メールを読み込み中…"
                } else {
                    "メールを検索中…"
                },
            );
        } else {
            self.loaded_page(demo::list(&folder.id, &self.query), append);
        }
    }

    fn loaded_page(&mut self, page: Page, append: bool) {
        let previous = self.messages.len();
        self.next = page.next;
        for message in page.messages {
            if !self
                .messages
                .iter()
                .any(|existing| existing.key == message.key)
            {
                self.messages.push(message);
            }
        }
        self.paint_messages();
        if append && self.messages.len() > previous {
            self.window.scroll_list(MESSAGES, previous);
        }
        self.update_list_title();
        let status = if self.active().is_none() {
            "デモメール · アカウントを追加すると実際のメールを確認できます。"
        } else if self.messages.is_empty() {
            "表示するメールがありません。"
        } else {
            "選択したメールを右側に表示します。"
        };
        self.status(status);
        self.buttons();
    }

    fn update_list_title(&self) {
        let folder = self
            .folder
            .and_then(|index| self.folders.get(index))
            .map(|folder| folder.name.as_str())
            .unwrap_or("メッセージ");
        self.window.set(
            LIST_TITLE,
            &format!("{folder}  ·  {} 件", self.messages.len()),
        );
    }

    fn paint_messages(&self) {
        let rows: Vec<_> = self
            .messages
            .iter()
            .map(|mail| {
                format!(
                    "{}{}\n{}\n{}",
                    if mail.unread { "● " } else { "" },
                    if mail.subject.is_empty() {
                        "(件名なし)".into()
                    } else {
                        one_line(&mail.subject)
                    },
                    one_line(&mail.from),
                    one_line(&display_date(&mail.date)),
                )
            })
            .collect();
        self.window.items(MESSAGES, rows.iter().map(String::as_str));
        self.window.select(MESSAGES, self.selected);
    }

    fn open_selected(&mut self) {
        self.selected = self.window.selection(MESSAGES);
        self.preview(None);
        let Some(mail) = self.selected.and_then(|index| self.messages.get(index)) else {
            return;
        };
        if let Some(account) = self.account_id() {
            self.start(
                Work::Read {
                    account,
                    key: mail.key.clone(),
                    unread: mail.unread,
                },
                "本文を読み込み中…",
            );
        } else if let Some(message) = demo::read(&mail.key) {
            if mail.unread {
                self.paint_read_state(true);
            }
            self.preview(Some(message));
            self.buttons();
        }
    }

    fn preview(&mut self, mail: Option<Message>) {
        let title = mail
            .as_ref()
            .map(|m| {
                if m.subject.is_empty() {
                    "(件名なし)"
                } else {
                    &m.subject
                }
            })
            .unwrap_or("メールを選択");
        self.window.set(PREVIEW_TITLE, &one_line(title));
        self.window.set(
            PREVIEW_INFO,
            &mail
                .as_ref()
                .map(|m| {
                    format!(
                        "差出人  {}\r\n宛先  {}\r\n日時  {}",
                        one_line(&m.from),
                        one_line(&m.to),
                        display_date(&m.date)
                    )
                })
                .unwrap_or_default(),
        );
        self.window.set(
            PREVIEW_BODY,
            &mail.as_ref().map(|m| crlf(&m.body)).unwrap_or_default(),
        );
        self.window.items(
            RECEIVED_FILES,
            mail.iter()
                .flat_map(|m| m.attachments.iter())
                .map(|a| a.name.as_str()),
        );
        self.window.select(
            RECEIVED_FILES,
            mail.as_ref()
                .filter(|m| !m.attachments.is_empty())
                .map(|_| 0),
        );
        self.opened = mail;
    }

    fn paint_read_state(&mut self, read: bool) {
        if let Some(mail) = self.selected.and_then(|index| self.messages.get_mut(index)) {
            mail.unread = !read;
            self.paint_messages();
        }
    }

    fn on_reply(&mut self) {
        let Ok(reply) = self.results.try_recv() else {
            return;
        };
        self.busy = false;
        match reply {
            Ok(Reply::Folders(folders)) => self.loaded_folders(folders),
            Ok(Reply::Listed(page, append, report)) => {
                self.loaded_page(page, append);
                if let Some(status) = report.and_then(|report| report.status()) {
                    self.status(&status);
                }
            }
            Ok(Reply::Filtered(report)) => {
                if self
                    .folder
                    .and_then(|index| self.folders.get(index))
                    .is_some_and(|folder| folder.id.eq_ignore_ascii_case("inbox"))
                    && !report.moved.is_empty()
                {
                    let previous = self.key();
                    self.messages
                        .retain(|mail| !report.moved.contains(&mail.key));
                    self.selected = previous
                        .as_ref()
                        .and_then(|key| self.messages.iter().position(|mail| &mail.key == key));
                    if self.selected.is_none() {
                        self.preview(None);
                    }
                    self.next = None;
                    self.update_list_title();
                    self.paint_messages();
                }
                self.status(
                    &report
                        .status()
                        .unwrap_or_else(|| "受信トレイの確認が完了しました。".into()),
                );
            }
            Ok(Reply::Opened(message, marked, failed)) => {
                if marked {
                    self.paint_read_state(true);
                }
                self.preview(Some(message));
                self.status(if failed {
                    "本文を取得しました。既読への更新は確認できませんでした。"
                } else {
                    "本文を取得しました。"
                });
            }
            Ok(Reply::ReadState(read)) => {
                self.paint_read_state(read);
                self.status(if read {
                    "既読にしました。"
                } else {
                    "未読にしました。"
                });
            }
            Ok(Reply::Trashed) => {
                self.fetch(false);
                self.status("サーバーのゴミ箱へ移動しました。一覧を更新しています…");
            }
            Ok(Reply::Sent) => {
                self.view = View::Mail;
                self.attachments.clear();
                self.clear_draft();
                self.layout();
                self.status("メールを送信しました。");
            }
            Ok(Reply::Registered(accounts, id)) => {
                self.accounts = accounts;
                let selected = self
                    .accounts
                    .iter()
                    .position(|account| account.id == id)
                    .map_or(0, |index| index + 1);
                self.view = View::Mail;
                self.window.set(SECRET, "");
                self.populate_accounts(selected);
                self.switch_account(selected);
            }
            Ok(Reply::Removed(accounts)) => {
                self.accounts = accounts;
                self.view = View::Mail;
                self.populate_accounts(0);
                self.switch_account(0);
                self.status("この PC の yymail からアカウントを削除しました。");
            }
            Err(error) => {
                self.status(&error.to_string());
                alert(self.window.handle, &error.to_string());
            }
        }
        self.buttons();
    }

    fn command(&mut self, id: u16, event: u16) {
        if self.busy {
            return;
        }
        if id == PROVIDER && event == CBN_SELCHANGE as u16 {
            self.provider = self.window.selection(PROVIDER).unwrap_or_default();
            self.window.set(SECRET, "");
            self.layout();
            return;
        }
        if self.view == View::Mail {
            match id {
                ACCOUNT_MENU if event == CBN_SELCHANGE as u16 => {
                    if let Some(index) = self.window.selection(ACCOUNT_MENU) {
                        self.switch_account(index);
                    }
                }
                FOLDERS if event == LBN_SELCHANGE as u16 => {
                    self.folder = self.window.selection(FOLDERS);
                    self.fetch(false);
                }
                MESSAGES if event == LBN_SELCHANGE as u16 => self.open_selected(),
                RELOAD => {
                    if self.folder.is_none() {
                        if let Some(account) = self.account_id() {
                            self.start(Work::Folders(account), "フォルダーを読み込み中…");
                        }
                    } else {
                        self.fetch(false);
                    }
                }
                SEARCH => {
                    let query = self.window.text(QUERY);
                    if query.len() > 512 {
                        self.status("検索語は 512 バイト以内で入力してください。");
                    } else {
                        self.query = query;
                        self.fetch(false);
                    }
                }
                MORE if self.next.is_some() => self.fetch(true),
                ADD => self.show_account(false),
                EDIT_ACCOUNT if self.active().is_some() => self.show_account(true),
                RULES if self.active().is_some() => self.show_rules(),
                EDIT_RECEIVE => self.edit_receive(),
                COMPOSE if self.active().is_some() => self.show_compose(false),
                REPLY if self.active().is_some() && self.opened.is_some() => {
                    self.show_compose(true)
                }
                READ_STATE => {
                    if let Some(index) = self.selected {
                        let read = self.messages[index].unread;
                        if let (Some(account), Some(key)) = (self.account_id(), self.key()) {
                            self.start(Work::ReadState { account, key, read }, "既読状態を更新中…");
                        } else {
                            self.paint_read_state(read);
                        }
                    }
                }
                TRASH => self.trash(),
                SAVE_ATTACHMENT => self.save_attachment(),
                _ => (),
            }
        } else if self.view == View::Account {
            match id {
                SIGN_IN => self.register(),
                REMOVE_ACCOUNT if self.reconnect => self.remove(),
                OPEN_HELP => help(self.window.handle),
                BACK => self.back(),
                _ => (),
            }
        } else if self.view == View::Rules {
            match id {
                RULE_ADD => self.add_rule(),
                RULE_REMOVE => self.remove_rule(),
                BACK => self.back(),
                _ => (),
            }
        } else {
            match id {
                SEND => self.send(),
                ATTACH => self.add_attachment(),
                DETACH => self.remove_attachment(),
                BACK => self.back(),
                _ => (),
            }
        }
        self.buttons();
    }

    fn show_account(&mut self, reconnect: bool) {
        let existing = self.active().filter(|_| reconnect).cloned();
        self.reconnect = existing.is_some();
        self.view = View::Account;
        self.window.set(
            ADDRESS,
            existing
                .as_ref()
                .map(|account| account.address.as_str())
                .unwrap_or(""),
        );
        for field in [CLIENT_ID, SECRET, LOGIN, IMAP_HOST, SMTP_HOST] {
            self.window.set(field, "");
        }
        self.window.set(TENANT, "common");
        self.window.set(IMAP_PORT, "993");
        self.window.set(SMTP_PORT, "587");
        self.window.select(SMTP_TLS, Some(0));
        self.provider = match existing.map(|account| account.provider) {
            Some(Provider::Gmail { client_id }) => {
                self.window.set(CLIENT_ID, &client_id);
                0
            }
            Some(Provider::Microsoft { client_id, tenant }) => {
                self.window.set(CLIENT_ID, &client_id);
                self.window.set(TENANT, &tenant);
                1
            }
            Some(Provider::Imap {
                login,
                imap_host,
                imap_port,
                smtp_host,
                smtp_port,
                smtp_starttls,
            }) => {
                self.window.set(LOGIN, &login);
                self.window.set(IMAP_HOST, &imap_host);
                self.window.set(IMAP_PORT, &imap_port.to_string());
                self.window.set(SMTP_HOST, &smtp_host);
                self.window.set(SMTP_PORT, &smtp_port.to_string());
                self.window
                    .select(SMTP_TLS, Some(usize::from(!smtp_starttls)));
                2
            }
            None => 0,
        };
        self.window.select(PROVIDER, Some(self.provider));
        self.layout();
        self.window.focus(PROVIDER);
        self.status("アカウントを追加すると受信・検索・作成を利用できます。");
    }

    fn register(&mut self) {
        let address = self.window.text(ADDRESS).trim().to_owned();
        let client_id = self.window.text(CLIENT_ID).trim().to_owned();
        let secret = self.window.text(SECRET);
        let mut secrets = Secrets::default();
        let provider = match self.provider {
            0 if !client_id.is_empty() => {
                secrets.client_secret = secret;
                Provider::Gmail { client_id }
            }
            1 if !client_id.is_empty() => {
                let tenant = self.window.text(TENANT).trim().to_owned();
                Provider::Microsoft { client_id, tenant }
            }
            0 | 1 => {
                self.status("OAuth クライアント ID を入力してください。");
                return;
            }
            _ => {
                if let Err(error) = yymail::validate_address(&address) {
                    self.status(&error.to_string());
                    return;
                }
                let imap_host = self.window.text(IMAP_HOST).trim().to_owned();
                let smtp_host = self.window.text(SMTP_HOST).trim().to_owned();
                let imap_port = self.window.text(IMAP_PORT).trim().parse::<u16>();
                let smtp_port = self.window.text(SMTP_PORT).trim().parse::<u16>();
                let (Ok(imap_port @ 1..), Ok(smtp_port @ 1..)) = (imap_port, smtp_port) else {
                    self.status("ポート番号を確認してください。");
                    return;
                };
                if !valid_host(&imap_host) || !valid_host(&smtp_host) || secret.is_empty() {
                    self.status("IMAP と SMTP のホスト名、パスワードを入力してください。");
                    return;
                }
                let login = self.window.text(LOGIN).trim().to_owned();
                secrets.password = secret;
                Provider::Imap {
                    login: if login.is_empty() {
                        address.clone()
                    } else {
                        login
                    },
                    imap_host,
                    imap_port,
                    smtp_host,
                    smtp_port,
                    smtp_starttls: self.window.selection(SMTP_TLS) != Some(1),
                }
            }
        };
        let id = if self.reconnect {
            self.account_id().map(Ok).unwrap_or_else(auth::random_id)
        } else {
            auth::random_id()
        };
        match id {
            Ok(id) => {
                let browser = matches!(
                    provider,
                    Provider::Gmail { .. } | Provider::Microsoft { .. }
                );
                self.window.set(SECRET, "");
                self.start(
                    Work::Register(
                        Account {
                            id,
                            address,
                            provider,
                        },
                        secrets,
                    ),
                    if browser {
                        "既定のブラウザーで認証してください…"
                    } else {
                        "IMAP アカウントを確認中…"
                    },
                );
            }
            Err(error) => self.status(&error.to_string()),
        }
    }

    fn remove(&mut self) {
        if let Some(account) = self.active()
            && confirm(
                self.window.handle,
                &format!("{} をこの PC の yymail から削除しますか？", account.address),
            )
        {
            self.start(Work::Remove(account.id.clone()), "アカウントを削除中…");
        }
    }

    fn auto_filter(&mut self) {
        if self.busy || self.view != View::Mail {
            return;
        }
        let Some(account) = self.account_id() else {
            return;
        };
        if self.rules.is_empty() && !hooks::configured(&self.store, &account) {
            return;
        }
        let Some((inbox_index, inbox)) = self
            .folders
            .iter()
            .enumerate()
            .find(|(_, folder)| folder.id.eq_ignore_ascii_case("inbox"))
        else {
            return;
        };
        if self.folder == Some(inbox_index)
            && self.query.trim().is_empty()
            && self.selected.is_none()
        {
            self.fetch(false);
        } else {
            self.start(
                Work::Filter {
                    account,
                    inbox: inbox.id.clone(),
                },
                "受信トレイの自動処理を確認中…",
            );
        }
    }

    fn edit_receive(&self) {
        let Some(account) = self.account_id() else {
            return;
        };
        match self
            .store
            .receive_config(&account)
            .and_then(|path| edit_receive_file(&path))
        {
            Ok(()) => self
                .status("受信スクリプトの設定を開きました。保存後、受信トレイを更新してください。"),
            Err(error) => self.status(&error.to_string()),
        }
    }

    fn show_rules(&mut self) {
        let Some(account) = self.active() else {
            return;
        };
        let gmail = matches!(account.provider, Provider::Gmail { .. });
        self.rule_destinations = self
            .folders
            .iter()
            .filter(|folder| {
                !folder.id.eq_ignore_ascii_case("inbox")
                    && (!gmail || folder.id.starts_with("Label_"))
            })
            .cloned()
            .collect();
        let mut actions = vec!["サーバーのゴミ箱へ移動"];
        actions.extend(
            self.rule_destinations
                .iter()
                .map(|folder| folder.name.as_str()),
        );
        self.window.items(RULE_DESTINATION, actions);
        self.window.select(RULE_DESTINATION, Some(0));
        self.window.set(RULE_FROM, "");
        self.window.set(RULE_SUBJECT, "");
        self.view = View::Rules;
        self.show_rule_list();
        self.layout();
        self.window.focus(RULE_FROM);
        self.status("上にあるルールから順に確認し、最初に一致したルールを適用します。");
    }

    fn show_rule_list(&self) {
        let labels: Vec<_> = self
            .rules
            .iter()
            .map(|rule| {
                let destination = match &rule.action {
                    RuleAction::Trash => "サーバーのゴミ箱",
                    RuleAction::Move { name, .. } => name,
                };
                let condition = [
                    ("差出人", rule.from_contains.as_str()),
                    ("件名", rule.subject_contains.as_str()),
                ]
                .into_iter()
                .filter(|(_, value)| !value.is_empty())
                .map(|(label, value)| format!("{label}「{value}」"))
                .collect::<Vec<_>>()
                .join(" かつ ");
                format!("{condition} → {destination}")
            })
            .collect();
        self.window
            .items(RULE_LIST, labels.iter().map(String::as_str));
        self.window.select(RULE_LIST, labels.len().checked_sub(1));
    }

    fn add_rule(&mut self) {
        let Some(account) = self.account_id() else {
            return;
        };
        let from_contains = self.window.text(RULE_FROM).trim().to_owned();
        let subject_contains = self.window.text(RULE_SUBJECT).trim().to_owned();
        if from_contains.is_empty() && subject_contains.is_empty() {
            self.status("差出人または件名の条件を入力してください。");
            return;
        }
        let action = if let Some(folder) = self
            .window
            .selection(RULE_DESTINATION)
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| self.rule_destinations.get(index))
        {
            RuleAction::Move {
                folder: folder.id.clone(),
                name: folder.name.clone(),
            }
        } else {
            if !confirm(
                self.window.handle,
                "このルールに一致する受信メールを、自動でサーバーのゴミ箱へ移動します。ルールを追加しますか？",
            ) {
                return;
            }
            RuleAction::Trash
        };
        let result = auth::random_id().and_then(|id| {
            self.store.add_rule(Rule {
                id,
                account: account.clone(),
                from_contains,
                subject_contains,
                action,
            })
        });
        self.update_rules(&account, result);
    }

    fn remove_rule(&mut self) {
        if let (Some(account), Some(index)) = (self.account_id(), self.window.selection(RULE_LIST))
            && let Some(rule) = self.rules.get(index)
        {
            let result = self.store.remove_rule(&account, &rule.id);
            self.update_rules(&account, result);
        }
    }

    fn update_rules(&mut self, account: &str, result: Result<()>) {
        match result.and_then(|()| account_rules(&self.store, account)) {
            Ok(rules) => {
                self.rules = rules;
                self.show_rule_list();
                self.window.set(RULE_FROM, "");
                self.window.set(RULE_SUBJECT, "");
                self.status("ルールを保存しました。次回の受信トレイ更新から有効です。");
            }
            Err(error) => self.status(&error.to_string()),
        }
    }

    fn show_compose(&mut self, reply: bool) {
        self.clear_draft();
        if reply && let Some(message) = &self.opened {
            self.window.set(TO, &message.reply_to);
            let subject = if message
                .subject
                .get(..3)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("re:"))
            {
                message.subject.clone()
            } else {
                format!("Re: {}", message.subject)
            };
            self.window.set(DRAFT_SUBJECT, &one_line(&subject));
            let quote = message
                .body
                .lines()
                .map(|line| format!("> {line}"))
                .collect::<Vec<_>>()
                .join("\r\n");
            self.window.set(
                DRAFT_BODY,
                &format!(
                    "\r\n\r\n{} · {}\r\n{quote}",
                    one_line(&message.from),
                    display_date(&message.date)
                ),
            );
            self.reply_id = message.message_id.clone();
            self.reply_thread = message.thread_id.clone();
        }
        self.view = View::Compose;
        self.layout();
        self.window.focus(if reply { DRAFT_BODY } else { TO });
        self.status("宛先、件名、本文を入力してください。");
    }

    fn clear_draft(&mut self) {
        for id in [TO, CC, DRAFT_SUBJECT, DRAFT_BODY] {
            self.window.set(id, "");
        }
        self.reply_id = None;
        self.reply_thread = None;
        self.attachments.clear();
        self.show_attachments();
    }

    fn send(&mut self) {
        let Some(account) = self.account_id() else {
            return;
        };
        let to = self.window.text(TO);
        if to.trim().is_empty() {
            self.status("宛先を入力してください。");
            self.window.focus(TO);
            return;
        }
        let draft = Draft {
            to,
            cc: self.window.text(CC),
            subject: self.window.text(DRAFT_SUBJECT),
            body: self.window.text(DRAFT_BODY),
            attachments: self.attachments.clone(),
            in_reply_to: self.reply_id.clone(),
            thread_id: self.reply_thread.clone(),
        };
        self.start(Work::Send { account, draft }, "送信中…");
    }

    fn trash(&mut self) {
        if let (Some(account), Some(key)) = (self.account_id(), self.key())
            && confirm(
                self.window.handle,
                "このメールをサーバーのゴミ箱へ移動しますか？",
            )
        {
            self.start(Work::Trash { account, key }, "サーバーのゴミ箱へ移動中…");
        }
    }

    fn add_attachment(&mut self) {
        let Some(path) = choose_file(self.window.handle, None) else {
            return;
        };
        let remaining = MAX_SEND_ATTACHMENT_BYTES
            .saturating_sub(self.attachments.iter().map(|a| a.data.len()).sum());
        let mut data = Vec::new();
        if std::fs::File::open(&path)
            .and_then(|file| file.take(remaining as u64 + 1).read_to_end(&mut data))
            .is_err()
        {
            self.status("添付ファイルを読み込めませんでした。");
            return;
        }
        if data.len() > remaining || self.attachments.len() >= 16 {
            self.status("添付は 16 個、合計 2 MB までです。");
            return;
        }
        if let Some(name) = path.file_name() {
            self.attachments.push(Attachment {
                name: name.to_string_lossy().into_owned(),
                data,
            });
            self.show_attachments();
        }
    }

    fn remove_attachment(&mut self) {
        if let Some(index) = self
            .window
            .selection(SEND_FILES)
            .filter(|&index| index < self.attachments.len())
        {
            self.attachments.remove(index);
            self.show_attachments();
        }
    }

    fn show_attachments(&self) {
        self.window.items(
            SEND_FILES,
            self.attachments.iter().map(|file| file.name.as_str()),
        );
        self.window
            .select(SEND_FILES, self.attachments.len().checked_sub(1));
    }

    fn save_attachment(&self) {
        let file = self.opened.as_ref().and_then(|mail| {
            self.window
                .selection(RECEIVED_FILES)
                .and_then(|index| mail.attachments.get(index))
        });
        if let Some(file) = file
            && let Some(path) = choose_file(self.window.handle, Some(&safe_filename(&file.name)))
        {
            if std::fs::write(&path, &file.data).is_ok() {
                self.status("添付ファイルを保存しました。");
            } else {
                self.status("添付ファイルを保存できませんでした。");
            }
        }
    }

    fn can_close(&self) -> bool {
        if self.busy && self.view == View::Compose {
            alert(self.window.handle, "送信結果を確認してから閉じてください。");
            return false;
        }
        !self.draft_present() || confirm(self.window.handle, "作成中のメールを破棄しますか？")
    }

    fn draft_present(&self) -> bool {
        self.view == View::Compose
            && ([TO, CC, DRAFT_SUBJECT, DRAFT_BODY]
                .iter()
                .any(|&id| !self.window.text(id).trim().is_empty())
                || !self.attachments.is_empty())
    }

    fn back(&mut self) {
        if !self.can_close() {
            return;
        }
        if self.view == View::Account {
            self.window.set(SECRET, "");
        }
        self.view = View::Mail;
        self.clear_draft();
        self.layout();
        self.status("メール一覧に戻りました。");
    }
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':'))
}

fn one_line(text: &str) -> String {
    text.replace(['\r', '\n', '\t'], " ")
}

fn crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

fn display_date(text: &str) -> String {
    if let Some((date, rest)) = text.split_once('T')
        && date.len() == 10
        && rest.contains(':')
    {
        return format!("{date} {}", rest.replace('Z', " UTC"));
    }
    text.to_owned()
}

fn safe_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let name: String = base
        .chars()
        .take(180)
        .map(|character| {
            if character.is_control()
                || matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*')
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    let trimmed = name.trim_matches([' ', '.']);
    if trimmed.is_empty() {
        "attachment".into()
    } else {
        format!("添付-{trimmed}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trash_rule_only_removes_messages_acknowledged_by_the_server() {
        let mail = |id: &str, subject: &str| Summary {
            key: MessageKey {
                id: id.into(),
                folder: "inbox".into(),
                mailbox_version: None,
            },
            from: "alerts@example.test".into(),
            subject: subject.into(),
            date: String::new(),
            unread: true,
            received_millis: None,
        };
        let mut page = Page {
            messages: vec![
                mail("1", "自動通知 A"),
                mail("2", "送付資料"),
                mail("3", "自動通知 B"),
            ],
            next: None,
        };
        let rules = [Rule {
            id: "rule".into(),
            account: "test".into(),
            from_contains: "alerts@".into(),
            subject_contains: "自動通知".into(),
            action: RuleAction::Trash,
        }];
        let mut attempted = Vec::new();
        let report = FilterReport::apply(&rules, &mut page, |key, action| {
            assert!(matches!(action, RuleAction::Trash));
            attempted.push(key.id.clone());
            if key.id == "3" {
                Err(yymail::Error::Network)
            } else {
                Ok(())
            }
        });
        assert_eq!(attempted, ["1", "3"]);
        assert_eq!(report.moved.len(), 1);
        assert_eq!(report.failed, 1);
        assert_eq!(
            page.messages
                .iter()
                .map(|mail| mail.key.id.as_str())
                .collect::<Vec<_>>(),
            ["2", "3"]
        );
    }
}

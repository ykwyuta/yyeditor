use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    mem::size_of,
    path::PathBuf,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, SystemServices::SS_NOPREFIX},
        UI::{
            Controls::{
                DRAWITEMSTRUCT, Dialogs::*, EM_SETCUEBANNER, EM_SETLIMITTEXT, MEASUREITEMSTRUCT,
                ODS_FOCUS, ODS_SELECTED,
            },
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{
                EnableWindow, GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN,
            },
            Shell::ShellExecuteW,
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, PWSTR, Result, w},
};
use yymail::Error;

use super::View;

pub const RESULT_READY: u32 = WM_APP + 91;
pub const HOOK_NOTICE: u32 = WM_APP + 92;
pub const RULE_TIMER: usize = 9;
const BACKGROUND: COLORREF = COLORREF(0xf6f1eb);
const INK: COLORREF = COLORREF(0x493423);
const ACCENT: COLORREF = COLORREF(0x654314);
const MUTED: COLORREF = COLORREF(0x6f6258);
const WHITE: COLORREF = COLORREF(0xffffff);
const SELECTED: COLORREF = COLORREF(0xf5e8d3);
const BORDER: COLORREF = COLORREF(0xeee6df);

macro_rules! ids {
    ($($id:ident),+ $(,)?) => {
        ids!(@assign 100; $($id),+);
    };
    (@assign $next:expr; $id:ident $(, $rest:ident)*) => {
        pub const $id: u16 = $next;
        ids!(@assign ($next + 1); $($rest),*);
    };
    (@assign $next:expr;) => {};
}
ids!(
    TITLE,
    STATUS,
    ACCOUNT_MENU,
    ADD,
    EDIT_ACCOUNT,
    COMPOSE,
    RELOAD,
    RULES,
    EDIT_RECEIVE,
    FOLDER_TITLE,
    FOLDERS,
    QUERY,
    SEARCH,
    LIST_TITLE,
    MESSAGES,
    MORE,
    PREVIEW_TITLE,
    PREVIEW_INFO,
    PREVIEW_BODY,
    REPLY,
    READ_STATE,
    TRASH,
    RECEIVED_FILES,
    SAVE_ATTACHMENT,
    BACK,
    FORM_TITLE,
    PROVIDER,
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
    FORM_NOTE,
    SIGN_IN,
    REMOVE_ACCOUNT,
    OPEN_HELP,
    PROVIDER_LABEL,
    ADDRESS_LABEL,
    CLIENT_LABEL,
    SECRET_LABEL,
    TENANT_LABEL,
    LOGIN_LABEL,
    IMAP_LABEL,
    SMTP_LABEL,
    TLS_LABEL,
    TO_LABEL,
    TO,
    CC_LABEL,
    CC,
    SUBJECT_LABEL,
    DRAFT_SUBJECT,
    DRAFT_BODY,
    SEND_FILES,
    ATTACH,
    DETACH,
    SEND,
    RULE_LIST,
    RULE_FROM,
    RULE_SUBJECT,
    RULE_DESTINATION,
    RULE_ADD,
    RULE_REMOVE,
    RULE_FROM_LABEL,
    RULE_SUBJECT_LABEL,
    RULE_DESTINATION_LABEL,
);

const MAIL: &[u16] = &[
    ACCOUNT_MENU,
    ADD,
    EDIT_ACCOUNT,
    COMPOSE,
    RELOAD,
    RULES,
    EDIT_RECEIVE,
    FOLDER_TITLE,
    FOLDERS,
    QUERY,
    SEARCH,
    LIST_TITLE,
    MESSAGES,
    MORE,
    PREVIEW_TITLE,
    PREVIEW_INFO,
    PREVIEW_BODY,
    REPLY,
    READ_STATE,
    TRASH,
    RECEIVED_FILES,
    SAVE_ATTACHMENT,
];
const RULE_FORM: &[u16] = &[
    BACK,
    FORM_TITLE,
    RULE_LIST,
    RULE_FROM,
    RULE_SUBJECT,
    RULE_DESTINATION,
    RULE_ADD,
    RULE_REMOVE,
    RULE_FROM_LABEL,
    RULE_SUBJECT_LABEL,
    RULE_DESTINATION_LABEL,
    FORM_NOTE,
];
const ACCOUNT_FORM: &[u16] = &[
    BACK,
    FORM_TITLE,
    PROVIDER,
    ADDRESS,
    PROVIDER_LABEL,
    ADDRESS_LABEL,
    FORM_NOTE,
    SIGN_IN,
    OPEN_HELP,
];
const CREDENTIAL_FORM: &[u16] = &[
    CLIENT_ID,
    CLIENT_LABEL,
    SECRET,
    SECRET_LABEL,
    TENANT,
    TENANT_LABEL,
    LOGIN,
    LOGIN_LABEL,
    IMAP_HOST,
    IMAP_PORT,
    IMAP_LABEL,
    SMTP_HOST,
    SMTP_PORT,
    SMTP_LABEL,
    SMTP_TLS,
    TLS_LABEL,
    REMOVE_ACCOUNT,
];
const COMPOSE_FORM: &[u16] = &[
    BACK,
    FORM_TITLE,
    TO_LABEL,
    TO,
    CC_LABEL,
    CC,
    SUBJECT_LABEL,
    DRAFT_SUBJECT,
    DRAFT_BODY,
    SEND_FILES,
    ATTACH,
    DETACH,
    SEND,
];

type Frame = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;
pub struct Window {
    pub handle: HWND,
    controls: HashMap<u16, HWND>,
    dpi: Cell<u32>,
    fonts: RefCell<Vec<HFONT>>,
}

impl Window {
    pub fn create(frame: Frame) -> Result<Self> {
        let instance = unsafe { GetModuleHandleW(None)? };
        yy_ui_win::font::register_gdi();
        let icon = unsafe {
            LoadIconW(
                Some(instance.into()),
                PCWSTR(std::ptr::without_provenance(1)),
            )
        }
        .or_else(|_| unsafe { LoadIconW(None, IDI_APPLICATION) })?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(frame),
            hInstance: instance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }?,
            hIcon: icon,
            hIconSm: icon,
            lpszClassName: w!("YYMailFrame"),
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&class) } == 0 {
            return Err(windows::core::Error::from_thread());
        }
        let handle = unsafe {
            CreateWindowExW(
                WS_EX_CONTROLPARENT,
                class.lpszClassName,
                w!("yymail"),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                1170,
                754,
                None,
                None,
                Some(instance.into()),
                None,
            )?
        };
        let mut window = Self {
            handle,
            controls: HashMap::new(),
            dpi: Cell::new(0),
            fonts: RefCell::new(Vec::new()),
        };
        window.build()?;
        Ok(window)
    }

    fn child(&mut self, id: u16, class: PCWSTR, text: &str, style: u32, edge: bool) -> Result<()> {
        let field = unsafe {
            CreateWindowExW(
                if edge {
                    WS_EX_CLIENTEDGE
                } else {
                    WINDOW_EX_STYLE(0)
                },
                class,
                &HSTRING::from(text),
                WS_CHILD | WINDOW_STYLE(style),
                0,
                0,
                0,
                0,
                Some(self.handle),
                Some(HMENU(id as usize as *mut _)),
                None,
                None,
            )?
        };
        self.controls.insert(id, field);
        Ok(())
    }

    fn build(&mut self) -> Result<()> {
        for (id, label) in [
            (TITLE, "yymail"),
            (STATUS, ""),
            (FOLDER_TITLE, "フォルダー"),
            (LIST_TITLE, "メッセージ"),
            (PREVIEW_TITLE, "メールを選択"),
            (PREVIEW_INFO, ""),
            (FORM_TITLE, ""),
            (FORM_NOTE, ""),
            (PROVIDER_LABEL, "サービス"),
            (ADDRESS_LABEL, "メールアドレス"),
            (CLIENT_LABEL, "OAuth クライアント ID"),
            (SECRET_LABEL, "クライアントシークレット"),
            (TENANT_LABEL, "Microsoft テナント"),
            (LOGIN_LABEL, "ログイン名"),
            (IMAP_LABEL, "IMAP ホストとポート"),
            (SMTP_LABEL, "SMTP ホストとポート"),
            (TLS_LABEL, "SMTP の暗号化"),
            (TO_LABEL, "宛先"),
            (CC_LABEL, "CC"),
            (SUBJECT_LABEL, "件名"),
            (RULE_FROM_LABEL, "差出人に含む"),
            (RULE_SUBJECT_LABEL, "件名に含む"),
            (RULE_DESTINATION_LABEL, "アクション"),
        ] {
            self.child(id, w!("STATIC"), label, SS_NOPREFIX.0, false)?;
        }
        for (id, label) in [
            (ADD, "アカウント追加"),
            (EDIT_ACCOUNT, "再ログイン"),
            (COMPOSE, "新規メール"),
            (RELOAD, "更新"),
            (RULES, "振り分け"),
            (EDIT_RECEIVE, "受信スクリプト"),
            (SEARCH, "検索"),
            (MORE, "さらに表示"),
            (REPLY, "返信"),
            (READ_STATE, "未読にする"),
            (TRASH, "ゴミ箱へ"),
            (SAVE_ATTACHMENT, "添付を保存"),
            (BACK, "戻る"),
            (SIGN_IN, "ログイン"),
            (REMOVE_ACCOUNT, "アカウント削除"),
            (OPEN_HELP, "設定方法"),
            (ATTACH, "添付を追加"),
            (DETACH, "添付を外す"),
            (SEND, "送信"),
            (RULE_ADD, "ルールを追加"),
            (RULE_REMOVE, "選択ルールを削除"),
        ] {
            self.child(
                id,
                w!("BUTTON"),
                label,
                WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
                false,
            )?;
        }
        for id in [
            ACCOUNT_MENU,
            PROVIDER,
            SMTP_TLS,
            RECEIVED_FILES,
            SEND_FILES,
            RULE_DESTINATION,
        ] {
            self.child(
                id,
                w!("COMBOBOX"),
                "",
                WS_TABSTOP.0 | WS_VSCROLL.0 | CBS_DROPDOWNLIST as u32,
                false,
            )?;
        }
        for id in [FOLDERS, MESSAGES, RULE_LIST] {
            let custom = if id == MESSAGES {
                LBS_OWNERDRAWFIXED | LBS_HASSTRINGS
            } else {
                0
            };
            self.child(
                id,
                w!("LISTBOX"),
                "",
                WS_TABSTOP.0
                    | WS_VSCROLL.0
                    | LBS_NOTIFY as u32
                    | LBS_NOINTEGRALHEIGHT as u32
                    | custom as u32,
                true,
            )?;
        }
        for id in [
            QUERY,
            ADDRESS,
            CLIENT_ID,
            SECRET,
            TENANT,
            LOGIN,
            IMAP_HOST,
            SMTP_HOST,
            IMAP_PORT,
            SMTP_PORT,
            TO,
            CC,
            DRAFT_SUBJECT,
            DRAFT_BODY,
            PREVIEW_BODY,
            RULE_FROM,
            RULE_SUBJECT,
        ] {
            let style = match id {
                DRAFT_BODY => ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN,
                PREVIEW_BODY => ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY,
                SECRET => ES_PASSWORD | ES_AUTOHSCROLL,
                IMAP_PORT | SMTP_PORT => ES_NUMBER | ES_AUTOHSCROLL,
                _ => ES_AUTOHSCROLL,
            } as u32;
            let scrollbar = if matches!(id, PREVIEW_BODY | DRAFT_BODY) {
                WS_VSCROLL.0
            } else {
                0
            };
            self.child(id, w!("EDIT"), "", WS_TABSTOP.0 | style | scrollbar, true)?;
            let limit = if id == DRAFT_BODY { 256 * 1024 } else { 4096 };
            unsafe {
                SendMessageW(self.control(id), EM_SETLIMITTEXT, Some(WPARAM(limit)), None);
            }
        }
        unsafe {
            let placeholder = w!("メールを検索");
            SendMessageW(
                self.control(QUERY),
                EM_SETCUEBANNER,
                Some(WPARAM(1)),
                Some(LPARAM(placeholder.0 as isize)),
            );
        }
        self.items(
            PROVIDER,
            [
                "Gmail / Google Workspace",
                "Exchange Online / Outlook.com",
                "IMAP / SMTP",
            ],
        );
        self.items(
            SMTP_TLS,
            ["STARTTLS（通常は 587）", "接続時から TLS（通常は 465）"],
        );
        Ok(())
    }

    fn control(&self, id: u16) -> HWND {
        self.controls[&id]
    }

    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.handle, SW_SHOW);
            SetTimer(Some(self.handle), RULE_TIMER, 180_000, None);
        }
    }

    pub fn focus(&self, id: u16) {
        unsafe {
            let _ = SetFocus(Some(self.control(id)));
        }
    }
    pub fn enable(&self, id: u16, enabled: bool) {
        unsafe {
            let _ = EnableWindow(self.control(id), enabled);
        }
    }
    pub fn set(&self, id: u16, text: &str) {
        let text = text.replace('\0', "�");
        unsafe {
            let _ = SetWindowTextW(self.control(id), &HSTRING::from(text));
        }
    }
    pub fn text(&self, id: u16) -> String {
        let control = self.control(id);
        let mut buffer = vec![0; unsafe { GetWindowTextLengthW(control) }.max(0) as usize + 1];
        let length = unsafe { GetWindowTextW(control, &mut buffer) }.max(0) as usize;
        String::from_utf16_lossy(&buffer[..length])
    }

    fn list(id: u16) -> bool {
        matches!(id, FOLDERS | MESSAGES | RULE_LIST)
    }

    pub fn items<'a>(&self, id: u16, items: impl IntoIterator<Item = &'a str>) {
        let control = self.control(id);
        let (reset, add) = if Self::list(id) {
            (LB_RESETCONTENT, LB_ADDSTRING)
        } else {
            (CB_RESETCONTENT, CB_ADDSTRING)
        };
        unsafe {
            SendMessageW(control, WM_SETREDRAW, Some(WPARAM(0)), None);
            SendMessageW(control, reset, None, None);
            for item in items {
                let item = HSTRING::from(item.replace('\0', "�"));
                SendMessageW(control, add, None, Some(LPARAM(item.as_ptr() as isize)));
            }
            SendMessageW(control, WM_SETREDRAW, Some(WPARAM(1)), None);
            let _ = InvalidateRect(Some(control), None, true);
        }
    }

    pub fn select(&self, id: u16, index: Option<usize>) {
        let message = if Self::list(id) {
            LB_SETCURSEL
        } else {
            CB_SETCURSEL
        };
        unsafe {
            SendMessageW(
                self.control(id),
                message,
                Some(WPARAM(index.unwrap_or(usize::MAX))),
                None,
            );
        }
    }

    pub fn selection(&self, id: u16) -> Option<usize> {
        let message = if Self::list(id) {
            LB_GETCURSEL
        } else {
            CB_GETCURSEL
        };
        unsafe {
            SendMessageW(self.control(id), message, None, None)
                .0
                .try_into()
                .ok()
        }
    }

    pub fn scroll_list(&self, id: u16, index: usize) {
        unsafe {
            SendMessageW(self.control(id), LB_SETTOPINDEX, Some(WPARAM(index)), None);
        }
    }

    fn scale(&self, logical: i32) -> i32 {
        logical * self.dpi.get() as i32 / 96
    }

    fn set_fonts(&self) {
        let current = dpi(self.handle);
        if self.dpi.replace(current) == current {
            return;
        }
        let mut fonts = self.fonts.borrow_mut();
        let new_fonts = [
            make_font(self.scale(14), false, "Yu Gothic UI"),
            make_font(self.scale(26), true, "Yu Gothic UI"),
            make_font(self.scale(18), true, "Yu Gothic UI"),
            make_font(self.scale(15), false, yy_ui_win::font::BUNDLED_FAMILY),
        ];
        for (&id, &control) in &self.controls {
            let font = match id {
                TITLE => new_fonts[1],
                FOLDER_TITLE | LIST_TITLE | PREVIEW_TITLE | FORM_TITLE => new_fonts[2],
                DRAFT_BODY | PREVIEW_BODY => new_fonts[3],
                _ => new_fonts[0],
            };
            unsafe {
                SendMessageW(
                    control,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
        unsafe {
            SendMessageW(
                self.control(MESSAGES),
                LB_SETITEMHEIGHT,
                None,
                Some(LPARAM(self.scale(63) as isize)),
            );
        }
        for font in fonts.drain(..) {
            unsafe {
                let _ = DeleteObject(font.into());
            }
        }
        fonts.extend(new_fonts);
    }

    fn place(&self, id: u16, x: i32, y: i32, width: i32, height: i32) {
        unsafe {
            let _ = SetWindowPos(
                self.control(id),
                None,
                self.scale(x),
                self.scale(y),
                self.scale(width.max(1)),
                self.scale(height.max(1)),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let _ = ShowWindow(self.control(id), SW_SHOW);
        }
    }

    pub fn layout(&self, view: View, provider: usize, reconnect: bool) {
        self.set_fonts();
        let mut client = RECT::default();
        if unsafe { GetClientRect(self.handle, &mut client) }.is_err() {
            return;
        }
        let width = client.right * 96 / self.dpi.get() as i32;
        let height = client.bottom * 96 / self.dpi.get() as i32;
        if width < 100 || height < 100 {
            return;
        }
        let account_controls = match provider {
            0 => &[CLIENT_ID, CLIENT_LABEL, SECRET, SECRET_LABEL][..],
            1 => &[CLIENT_ID, CLIENT_LABEL, TENANT, TENANT_LABEL][..],
            _ => &[
                LOGIN,
                LOGIN_LABEL,
                SECRET,
                SECRET_LABEL,
                IMAP_HOST,
                IMAP_PORT,
                IMAP_LABEL,
                SMTP_HOST,
                SMTP_PORT,
                SMTP_LABEL,
                SMTP_TLS,
                TLS_LABEL,
            ][..],
        };
        let shown = |id| match view {
            View::Mail => MAIL.contains(&id),
            View::Account => {
                ACCOUNT_FORM.contains(&id)
                    || account_controls.contains(&id)
                    || (reconnect && id == REMOVE_ACCOUNT)
            }
            View::Compose => COMPOSE_FORM.contains(&id),
            View::Rules => RULE_FORM.contains(&id),
        };
        for id in MAIL
            .iter()
            .chain(ACCOUNT_FORM)
            .chain(CREDENTIAL_FORM)
            .chain(COMPOSE_FORM)
            .chain(RULE_FORM)
        {
            if !shown(*id) {
                unsafe {
                    let _ = ShowWindow(self.control(*id), SW_HIDE);
                }
            }
        }
        self.place(TITLE, 20, 14, 170, 35);
        self.place(STATUS, 20, height - 28, width - 40, 20);
        match view {
            View::Mail => self.layout_mail(width, height),
            View::Account => self.layout_account(width, provider, reconnect),
            View::Compose => self.layout_compose(width, height),
            View::Rules => self.layout_rules(width, height),
        }
    }

    fn layout_mail(&self, width: i32, height: i32) {
        for (id, x, w) in [
            (ACCOUNT_MENU, 20, 216),
            (ADD, 244, 107),
            (EDIT_ACCOUNT, 357, 88),
            (RULES, 451, 80),
            (EDIT_RECEIVE, 537, 108),
            (COMPOSE, width - 185, 102),
            (RELOAD, width - 75, 55),
        ] {
            self.place(id, x, 60, w, if id == ACCOUNT_MENU { 280 } else { 30 });
        }
        let sidebar = (width / 6).clamp(124, 190);
        let middle = ((width - sidebar) * 43 / 100).clamp(230, 400);
        let listing = 34 + sidebar;
        let preview = listing + middle + 14;
        let content = width - preview - 20;
        self.place(FOLDER_TITLE, 20, 108, sidebar, 26);
        self.place(FOLDERS, 20, 142, sidebar, height - 183);
        self.place(QUERY, listing, 106, middle - 70, 28);
        self.place(SEARCH, listing + middle - 63, 106, 63, 28);
        self.place(LIST_TITLE, listing, 143, middle, 25);
        self.place(MESSAGES, listing, 174, middle, height - 256);
        self.place(MORE, listing, height - 74, 100, 29);
        self.place(PREVIEW_TITLE, preview, 104, content, 27);
        self.place(REPLY, preview, 141, 58, 28);
        self.place(READ_STATE, preview + 64, 141, 93, 28);
        self.place(TRASH, preview + 163, 141, 82, 28);
        self.place(PREVIEW_INFO, preview, 178, content, 65);
        self.place(PREVIEW_BODY, preview, 247, content, height - 329);
        self.place(RECEIVED_FILES, preview, height - 74, content - 106, 171);
        self.place(
            SAVE_ATTACHMENT,
            preview + content - 100,
            height - 74,
            100,
            29,
        );
    }

    fn layout_account(&self, width: i32, provider: usize, reconnect: bool) {
        self.set(
            FORM_TITLE,
            if reconnect {
                "アカウントに再ログイン"
            } else {
                "メールアカウントを追加"
            },
        );
        self.place(BACK, width - 95, 22, 75, 28);
        self.place(FORM_TITLE, 28, 72, width - 56, 27);
        let label = 206;
        let content = (width - 278).min(640);
        let row = |title, id, y| {
            self.place(title, 28, y + 4, label, 23);
            self.place(
                id,
                label + 34,
                y,
                content,
                if matches!(id, PROVIDER | SMTP_TLS) {
                    140
                } else {
                    28
                },
            );
        };
        row(PROVIDER_LABEL, PROVIDER, 112);
        row(ADDRESS_LABEL, ADDRESS, 151);
        let y = match provider {
            0 => {
                row(CLIENT_LABEL, CLIENT_ID, 190);
                self.set(SECRET_LABEL, "デスクトップ用シークレット");
                row(SECRET_LABEL, SECRET, 229);
                self.set(FORM_NOTE, "Google Cloud で Gmail API を有効にし、デスクトップ アプリの OAuth 認証情報を入力します。");
                283
            }
            1 => {
                row(CLIENT_LABEL, CLIENT_ID, 190);
                row(TENANT_LABEL, TENANT, 229);
                self.set(FORM_NOTE, "Microsoft Entra にデスクトップ アプリを登録し、http://localhost と Graph の委任権限を設定します。");
                283
            }
            _ => {
                row(LOGIN_LABEL, LOGIN, 190);
                self.set(SECRET_LABEL, "パスワード（またはアプリ用）");
                row(SECRET_LABEL, SECRET, 229);
                for (title, host, port, y) in [
                    (IMAP_LABEL, IMAP_HOST, IMAP_PORT, 268),
                    (SMTP_LABEL, SMTP_HOST, SMTP_PORT, 307),
                ] {
                    self.place(title, 28, y + 4, label, 23);
                    self.place(host, label + 34, y, content - 80, 28);
                    self.place(port, label + content - 40, y, 74, 28);
                }
                row(TLS_LABEL, SMTP_TLS, 346);
                self.set(FORM_NOTE, "ログイン名が空欄の場合はメールアドレスを使います。IMAP は接続時から TLS を使用します。");
                392
            }
        };
        self.place(FORM_NOTE, 28, y, width - 56, 42);
        self.place(SIGN_IN, 28, y + 48, 132, 32);
        self.place(OPEN_HELP, 168, y + 48, 95, 32);
        if reconnect {
            self.place(REMOVE_ACCOUNT, 271, y + 48, 134, 32);
        }
    }

    fn layout_compose(&self, width: i32, height: i32) {
        self.set(FORM_TITLE, "メールを作成");
        self.place(BACK, width - 95, 22, 75, 28);
        self.place(FORM_TITLE, 28, 69, width - 56, 27);
        for (label, field, y) in [
            (TO_LABEL, TO, 106),
            (CC_LABEL, CC, 145),
            (SUBJECT_LABEL, DRAFT_SUBJECT, 184),
        ] {
            self.place(label, 28, y + 4, 65, 22);
            self.place(field, 97, y, width - 125, 28);
        }
        self.place(DRAFT_BODY, 28, 226, width - 56, height - 318);
        self.place(ATTACH, 28, height - 81, 104, 29);
        self.place(DETACH, 139, height - 81, 104, 29);
        self.place(SEND_FILES, 253, height - 81, width - 395, 150);
        self.place(SEND, width - 128, height - 81, 100, 29);
    }

    fn layout_rules(&self, width: i32, height: i32) {
        self.set(FORM_TITLE, "受信メールの振り分け");
        self.set(
            FORM_NOTE,
            "差出人または件名を指定します。両方を入力した場合は、両方に一致したメールが対象です。",
        );
        self.place(BACK, width - 95, 22, 75, 28);
        self.place(FORM_TITLE, 28, 69, width - 56, 27);
        self.place(FORM_NOTE, 28, 105, width - 56, 32);
        let y = [145, 183, 221];
        for ((label, field), y) in [
            (RULE_FROM_LABEL, RULE_FROM),
            (RULE_SUBJECT_LABEL, RULE_SUBJECT),
            (RULE_DESTINATION_LABEL, RULE_DESTINATION),
        ]
        .into_iter()
        .zip(y)
        {
            self.place(label, 28, y + 4, 130, 22);
            self.place(
                field,
                165,
                y,
                width - 193,
                if field == RULE_DESTINATION { 220 } else { 28 },
            );
        }
        self.place(RULE_ADD, 28, 263, 120, 29);
        self.place(RULE_REMOVE, 154, 263, 158, 29);
        self.place(RULE_LIST, 28, 307, width - 56, height - 348);
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        for font in self.fonts.get_mut().drain(..) {
            unsafe {
                let _ = DeleteObject(font.into());
            }
        }
    }
}

fn dpi(hwnd: HWND) -> u32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 96 } else { dpi }
}

fn make_font(height: i32, bold: bool, family: &str) -> HFONT {
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            if bold { 700 } else { 400 },
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            &HSTRING::from(family),
        )
    }
}

fn fill(dc: HDC, rect: &RECT, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(dc, rect, brush);
        let _ = DeleteObject(brush.into());
    }
}

fn draw_item(item: &DRAWITEMSTRUCT) {
    let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
    fill(
        item.hDC,
        &item.rcItem,
        if selected { SELECTED } else { WHITE },
    );
    if item.itemID == u32::MAX {
        return;
    }
    let length = unsafe {
        SendMessageW(
            item.hwndItem,
            LB_GETTEXTLEN,
            Some(WPARAM(item.itemID as usize)),
            None,
        )
        .0
    };
    if !(0..=131_072).contains(&length) {
        return;
    }
    let mut text = vec![0u16; length as usize + 1];
    unsafe {
        SendMessageW(
            item.hwndItem,
            LB_GETTEXT,
            Some(WPARAM(item.itemID as usize)),
            Some(LPARAM(text.as_mut_ptr() as isize)),
        );
        let point = dpi(item.hwndItem) as i32;
        let font = SendMessageW(item.hwndItem, WM_GETFONT, None, None);
        let previous = SelectObject(item.hDC, HGDIOBJ(font.0 as *mut _));
        SetBkMode(item.hDC, TRANSPARENT);
        for (index, line) in text[..length as usize]
            .split(|&unit| unit == b'\n' as u16)
            .take(3)
            .enumerate()
        {
            let mut line = line.to_vec();
            let y = item.rcItem.top + (5 + 17 * index as i32) * point / 96;
            let mut rect = RECT {
                left: item.rcItem.left + 10 * point / 96,
                right: item.rcItem.right - 8 * point / 96,
                top: y,
                bottom: y + 17 * point / 96,
            };
            SetTextColor(item.hDC, if index == 0 { ACCENT } else { MUTED });
            DrawTextW(
                item.hDC,
                &mut line,
                &mut rect,
                DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }
        let _ = SelectObject(item.hDC, previous);
        let edge = RECT {
            top: item.rcItem.bottom - 1,
            ..item.rcItem
        };
        fill(item.hDC, &edge, BORDER);
        if item.itemState.0 & ODS_FOCUS.0 != 0 {
            let _ = DrawFocusRect(item.hDC, &item.rcItem);
        }
    }
}

pub fn frame_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    unsafe {
        match message {
            WM_DESTROY => PostQuitMessage(0),
            WM_GETMINMAXINFO => {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                let scale = dpi(hwnd) as i32;
                info.ptMinTrackSize.x = 860 * scale / 96;
                info.ptMinTrackSize.y = 558 * scale / 96;
            }
            WM_DPICHANGED => {
                let rect = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return None;
            }
            WM_ERASEBKGND => {
                let mut rect = RECT::default();
                let _ = GetClientRect(hwnd, &mut rect);
                fill(HDC(wparam.0 as *mut _), &rect, BACKGROUND);
                return Some(LRESULT(1));
            }
            WM_CTLCOLORSTATIC => {
                static BRUSH: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
                let child = HWND(lparam.0 as *mut _);
                let id = GetDlgCtrlID(child) as u16;
                let dc = HDC(wparam.0 as *mut _);
                SetTextColor(
                    dc,
                    if matches!(id, TITLE | FORM_TITLE | PREVIEW_TITLE) {
                        ACCENT
                    } else {
                        INK
                    },
                );
                if id == PREVIEW_BODY {
                    SetBkColor(dc, WHITE);
                    return Some(LRESULT(GetStockObject(WHITE_BRUSH).0 as isize));
                }
                SetBkColor(dc, BACKGROUND);
                return Some(LRESULT(
                    *BRUSH.get_or_init(|| CreateSolidBrush(BACKGROUND).0 as isize),
                ));
            }
            WM_MEASUREITEM if wparam.0 == MESSAGES as usize => {
                (*(lparam.0 as *mut MEASUREITEMSTRUCT)).itemHeight = 63 * dpi(hwnd) / 96;
                return Some(LRESULT(1));
            }
            WM_DRAWITEM if wparam.0 == MESSAGES as usize => {
                draw_item(&*(lparam.0 as *const DRAWITEMSTRUCT));
                return Some(LRESULT(1));
            }
            _ => return None,
        }
    }
    Some(LRESULT(0))
}

pub fn post_frame_event(handle: isize, event: u32) -> Result<()> {
    unsafe { PostMessageW(Some(HWND(handle as *mut _)), event, WPARAM(0), LPARAM(0)) }
}

pub fn message_loop(hwnd: HWND) -> Result<()> {
    let mut message = MSG::default();
    unsafe {
        loop {
            let ok = GetMessageW(&mut message, None, 0, 0).0;
            if ok == -1 {
                return Err(windows::core::Error::from_thread());
            }
            if ok == 0 {
                return Ok(());
            }
            if message.message == WM_KEYDOWN {
                let key = message.wParam.0;
                let control = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let command = if control && key == b'N' as usize {
                    Some(COMPOSE)
                } else if control && key == b'R' as usize {
                    Some(RELOAD)
                } else if key == VK_ESCAPE.0 as usize {
                    Some(BACK)
                } else if key == VK_RETURN.0 as usize && GetDlgCtrlID(GetFocus()) as u16 == QUERY {
                    Some(SEARCH)
                } else {
                    None
                };
                if let Some(command) = command {
                    SendMessageW(hwnd, WM_COMMAND, Some(WPARAM(command as usize)), None);
                    continue;
                }
                if control
                    && key == b'F' as usize
                    && let Ok(field) = GetDlgItem(Some(hwnd), QUERY as i32)
                    && IsWindowVisible(field).as_bool()
                {
                    let _ = SetFocus(Some(field));
                    continue;
                }
            }
            if !IsDialogMessageW(hwnd, &message).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

pub fn alert(hwnd: HWND, message: &str) {
    unsafe {
        MessageBoxW(
            Some(hwnd),
            &HSTRING::from(message),
            w!("yymail"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

pub fn confirm(hwnd: HWND, message: &str) -> bool {
    unsafe {
        MessageBoxW(
            Some(hwnd),
            &HSTRING::from(message),
            w!("yymail"),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
        ) == IDYES
    }
}

pub fn open_browser(url: &url::Url) -> yymail::Result<()> {
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(url.as_str()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        return Err(Error::Message(
            "既定のブラウザーを開けませんでした。".into(),
        ));
    }
    Ok(())
}

pub fn edit_receive_file(path: &std::path::Path) -> yymail::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let quote = u16::from(b'"');
    let argument: Vec<_> = std::iter::once(quote)
        .chain(path.as_os_str().encode_wide())
        .chain(std::iter::once(quote))
        .collect();
    let parameters = HSTRING::from_wide(&argument);
    let notepad = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|root| root.join("System32/notepad.exe"))
        .ok_or_else(|| Error::Message("Windows のメモ帳が見つかりません。".into()))?;
    let program = HSTRING::from_wide(&notepad.as_os_str().encode_wide().collect::<Vec<_>>());
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &program,
            &parameters,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        Err(Error::Message(
            "受信スクリプトの設定をメモ帳で開けませんでした。".into(),
        ))
    } else {
        Ok(())
    }
}

pub fn help(hwnd: HWND) {
    alert(
        hwnd,
        "Gmail: Google Cloud で Gmail API を有効にし、デスクトップ アプリの OAuth クライアントを作成します。\r\n\r\nExchange Online / Outlook.com: Microsoft Entra でデスクトップ アプリと http://localhost を登録し、Microsoft Graph の Mail.ReadWrite、Mail.Send、User.Read の委任権限を設定します。\r\n\r\nIMAP: メール提供元の IMAP／SMTP 設定をご確認ください。Yahoo や iCloud ではアプリ用パスワードが必要な場合があります。",
    );
}

pub fn choose_file(hwnd: HWND, save_name: Option<&str>) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut buffer = vec![0u16; 4096];
    if let Some(name) = save_name {
        for (slot, unit) in buffer.iter_mut().zip(name.encode_utf16()) {
            *slot = unit;
        }
    }
    let mut options = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | if save_name.is_some() {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            },
        ..Default::default()
    };
    let succeeded = unsafe {
        if save_name.is_some() {
            GetSaveFileNameW(&mut options)
        } else {
            GetOpenFileNameW(&mut options)
        }
    };
    if !succeeded.as_bool() {
        return None;
    }
    let length = buffer.iter().position(|unit| *unit == 0)?;
    Some(std::ffi::OsString::from_wide(&buffer[..length]).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_panes_fit_at_minimum_window_size() {
        let window = Window::create(super::super::frame).unwrap();
        window.layout(View::Mail, 0, false);
        unsafe {
            SetWindowPos(
                window.handle,
                None,
                0,
                0,
                window.scale(860),
                window.scale(558),
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .unwrap();
        }
        window.layout(View::Mail, 0, false);
        window.items(FOLDERS, ["受信トレイ"]);
        window.select(FOLDERS, Some(0));
        assert_eq!(window.selection(FOLDERS), Some(0));
        let rect = |id| {
            let mut rect = RECT::default();
            unsafe {
                GetWindowRect(window.control(id), &mut rect).unwrap();
            }
            rect
        };
        assert!(rect(EDIT_RECEIVE).right < rect(COMPOSE).left);
        let folders = rect(FOLDERS);
        let messages = rect(MESSAGES);
        let preview = rect(PREVIEW_BODY);
        assert!(folders.right < messages.left && messages.right < preview.left);
        assert!(preview.bottom < rect(STATUS).top);
        assert!(preview.right < rect(STATUS).right + window.scale(2));
        window.layout(View::Account, 2, false);
        assert!(rect(IMAP_PORT).left > rect(IMAP_HOST).right);
        window.layout(View::Rules, 0, false);
        assert!(rect(RULE_LIST).bottom < rect(STATUS).top);
        unsafe {
            DestroyWindow(window.handle).unwrap();
        }
    }
}

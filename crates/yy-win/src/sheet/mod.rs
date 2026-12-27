//! スプレッドシート（yysheet。15 章 12）。
//!
//! フレーム（メニュー・数式バー・シートのタブ・ステータスバー）と格子（独自描画）。格子は見える範囲の
//! セルだけを読んで描く。セルの編集は格子の上に重ねた EDIT コントロールで行う（IME はそのまま使える）。
//! ファイルを開く・CSV の取り込み・保存・書き出しはバックグラウンドで行い、進みをステータスバーに出す
//! （Esc で中止）。
//!
//! 状態 [`App`] は UI スレッドのスレッドローカルに置く。ダイアログ・待ち（`remote::wait`）の間は
//! 状態を借りたままにしない。

mod bar;
mod bulkui;
mod catalogui;
mod cellui;
mod chartui;
mod clipui;
mod condui;
mod contentui;
mod ctlui;
mod dbread;
mod delimui;
mod draw;
mod entry;
mod fillhandle;
mod filter;
mod fixedui;
mod form;
mod format;
mod frame;
mod inkui;
mod linkui;
mod look;
mod mcp;
mod multiui;
mod nav;
mod olepic;
mod pageui;
mod paint;
mod palette;
mod picui;
mod pivotui;
mod previewui;
mod printui;
mod remotefile;
mod richui;
mod ruleui;
mod shapeui;
mod sheetui;
mod slicerui;
mod sparkui;
mod styleui;
mod tableui;
mod tabsui;
mod view;
mod whatifui;
mod workspace;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, DeleteObject, EndPaint, GetDC, GetMonitorInfoW, GetTextMetricsW, HDC,
    HFONT, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    PAINTSTRUCT, ReleaseDC, ScreenToClient, SelectObject, TEXTMETRICW, UpdateWindow,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, FileOpenDialog, FileSaveDialog, HDROP,
    IFileOpenDialog, IFileSaveDialog, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};
use yy_config::Config;
use yy_numfmt::{DateSystem, FmtValue, Parsed};
use yy_sheet::csv::{CsvOptions, ExportOptions};
use yy_sheet::{Context as SheetCtx, Document, Value, Workbook, yys};

use crate::util::{Context, error_box, info_box, wide};
use crate::{default_proc, hiword, loword};
use paint::{ButtonState, GridPainter, Scene};
use yy_sheet::style::HAlign;

/// 0xRRGGBB → (r, g, b)。
fn rgb(c: u32) -> (u8, u8, u8) {
    ((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

const FRAME_CLASS: PCWSTR = w!("YYSheetFrame");
const GRID_CLASS: PCWSTR = w!("YYSheetGrid");

const ID_NEW: u16 = 1;
const ID_OPEN: u16 = 2;
const ID_SAVE: u16 = 3;
const ID_SAVE_AS: u16 = 4;
const ID_EXPORT_CSV: u16 = 5;
const ID_EXIT: u16 = 6;
const ID_OPEN_FIXED: u16 = 7;
const ID_EXPORT_FIXED: u16 = 8;
const ID_OPEN_MULTI: u16 = 9;
const ID_MULTI_LAYOUT: u16 = 27;
const ID_ROW_LAYOUT: u16 = 28;
const ID_AUTO_LAYOUT: u16 = 33;
const ID_ROW_HEIGHT: u16 = 34;
const ID_ROW_AUTOFIT: u16 = 35;
const ID_ROW_HEIGHT_RESET: u16 = 36;
const ID_COL_AUTOFIT: u16 = 37;
const ID_COL_WIDTH_RESET: u16 = 38;
const ID_FIXED_LAYOUT: u16 = 26;
const ID_UNDO: u16 = 10;
const ID_REDO: u16 = 11;
const ID_PASTE_VALUES: u16 = 68;
const ID_PASTE_FORMATS: u16 = 69;
const ID_AUTO_SUM: u16 = 600;
const ID_GOTO: u16 = 601;
const ID_TODAY: u16 = 602;
const ID_TIME: u16 = 603;
const ID_SELECT_COLS: u16 = 604;
const ID_SELECT_ROWS: u16 = 605;
const ID_FILL_RIGHT: u16 = 606;
const ID_CUT: u16 = 12;
const ID_COPY: u16 = 13;
const ID_PASTE: u16 = 14;
const ID_PASTE_TRANSPOSE: u16 = 67;
const ID_DELETE: u16 = 15;
const ID_SELECT_ALL: u16 = 16;
const ID_FILL_DOWN: u16 = 17;
const ID_FIND: u16 = 18;
const ID_FIND_NEXT: u16 = 19;
const ID_REPLACE: u16 = 25;
const ID_DEDUP: u16 = 58;
const ID_TO_NUMBER: u16 = 59;
const ID_TO_TEXT: u16 = 66;
const ID_INSERT_ROWS: u16 = 20;
const ID_DELETE_ROWS: u16 = 21;
const ID_INSERT_COLS: u16 = 22;
const ID_DELETE_COLS: u16 = 23;
const ID_ADD_SHEET: u16 = 24;
const ID_ZOOM_IN: u16 = 30;
const ID_ZOOM_OUT: u16 = 31;
const ID_ZOOM_RESET: u16 = 32;
const ID_SORT_ASC: u16 = 50;
const ID_SORT_DESC: u16 = 51;
const ID_SORT: u16 = 52;
const ID_COMMIT_SORT: u16 = 53;
const ID_FILTER: u16 = 54;
const ID_STAGES: u16 = 55;
const ID_REAPPLY: u16 = 56;
const ID_CLEAR_VIEW: u16 = 57;
const ID_FORMAT_CELLS: u16 = 60;
const ID_BOLD: u16 = 61;
const ID_ITALIC: u16 = 62;
const ID_FILL: u16 = 63;
const ID_FONT_COLOR: u16 = 64;
const ID_CLEAR_FORMAT: u16 = 65;
/// 罫線（なし・格子・外枠・上・下・左・右の順）
const ID_BORDER_BASE: u16 = 70;
/// 表示形式（`format::PRESETS` の順）
const ID_NUMFMT_BASE: u16 = 80;
const ID_MEMORY: u16 = 40;
const ID_ABOUT: u16 = 41;
const ID_HELP: u16 = 42;
const ID_HELP_COBOL: u16 = 43;
const ID_HELP_FUNCS: u16 = 44;
const ID_CRASH_LOGS: u16 = 45;
const ID_ADD_FIXED: u16 = 46;
const ID_ADD_MULTI: u16 = 47;
const ID_CATALOG_APPLY: u16 = 48;
const ID_CATALOG_SAVE: u16 = 49;
const ID_CATALOG_FOLDER: u16 = 29;
const ID_HIDE_ROWS: u16 = 400;
const ID_SHOW_ROWS: u16 = 401;
const ID_HIDE_COLS: u16 = 402;
const ID_SHOW_COLS: u16 = 403;
const ID_MERGE_CENTER: u16 = 404;
const ID_MERGE: u16 = 405;
const ID_UNMERGE: u16 = 406;
const ID_UNDERLINE: u16 = 407;
const ID_STRIKE: u16 = 408;
const ID_WRAP: u16 = 409;
const ID_GRIDLINES: u16 = 410;
const ID_TAB_COLOR: u16 = 411;
const ID_TAB_COLOR_NONE: u16 = 412;

/// マウスのメッセージの wParam（Shift・Ctrl）
const MK_SHIFT: usize = 0x4;
const MK_CONTROL: usize = 0x8;

/// 式の再計算をバックグラウンドで始める（編集のあとにフレームへ送る）
const WM_APP_RECALC: u32 = WM_APP + 40;
/// 式の入力の補助（候補・参照の枠）を出し直す
const WM_APP_ENTRY: u32 = WM_APP + 41;
/// 使わなくなった、接続先から取り寄せたファイルの写しを消す
const WM_APP_FORGET: u32 = WM_APP + 43;
/// 条件付き書式の範囲を、別のスレッドで調べ終わった
const WM_APP_CONDS: u32 = WM_APP + 44;

const IDC_FORMULA: u16 = 100;
const IDC_TABS: u16 = 101;
const IDC_NAME: u16 = 102;

/// 選択範囲の集計を同期で計算するセルの数の上限。
const STATS_LIMIT: u64 = 200_000;
/// コピー・貼り付け・消去を一度に行うセルの数の上限。
const CLIP_LIMIT: u64 = 2_000_000;

/// 開いている文書の元。
#[derive(Clone, Debug)]
enum Origin {
    New,
    Yys,
    Csv(CsvOptions),
    /// 固定長ファイル（設定はシートが持つ）
    Fixed,
    /// Excel のファイル
    Xlsx {
        /// 開いたときに引き継げなかったもの（上書きすると失われる）
        lost: Vec<String>,
        /// 書いたときに入らなかったもの（知らせたら、同じ間は繰り返さない）
        told: Vec<String>,
    },
}

/// セルの編集。
struct Editor {
    hwnd: HWND,
    font: HFONT,
    cell: (u64, u32),
    /// 文字の入力で始めた（矢印で確定して移動する）
    enter_mode: bool,
    /// 文字ごとの書式を入れられる欄なら、セルの書式
    rich: Option<Box<yy_sheet::style::Style>>,
}

/// 見ている所と選択範囲。
#[derive(Clone, Copy, Debug, Default)]
struct Place {
    top: u64,
    left: u32,
    cur: (u64, u32),
    anchor: (u64, u32),
    end: (u64, u32),
    whole: (bool, bool),
}

/// マウスでの操作。
#[derive(Clone, Copy, Debug)]
enum Drag {
    Select,
    /// 式に入れる参照を選んでいる
    Point,
    /// フィルハンドル（広げる先・右ボタン）
    Fill(paint::Range4, bool),
    /// 列の幅（列・始めの x〔DIP〕・始めの幅〔DIP〕）
    ColWidth(u32, f32, f32),
    /// 行の高さ（変える格子の行の始め・終わり〔含む〕・始めの y〔DIP〕・始めの高さ〔DIP〕）
    RowHeight(u64, u64, f32, f32),
    /// グラフの移動・大きさの変更
    Chart(chartui::Moving),
}

struct App {
    frame: HWND,
    grid: HWND,
    formula: HWND,
    name_box: HWND,
    tabs: HWND,
    status: HWND,
    ui_font: HFONT,
    config: Config,
    ctx: Arc<SheetCtx>,
    doc: Document,
    document_id: u64,
    origin: Origin,
    sheet: usize,
    top: u64,
    left: u32,
    /// アクティブなセル（入力するセル）
    cur: (u64, u32),
    /// 選択範囲の、選び始めた角と、動かす角（Enter・Tab で範囲の中を回る間のほかは、`cur` は `anchor`）
    anchor: (u64, u32),
    end: (u64, u32),
    /// Tab で移り始めた列（Enter で戻る）
    tab_from: Option<u32>,
    /// シートごとの、最後に見ていた所
    places: std::collections::HashMap<Arc<str>, Place>,
    /// コピー・切り取りした範囲
    clip: Option<clipui::CellClip>,
    bar: bar::Bar,
    /// 選択範囲の集計（ステータスバー）
    stats: String,
    /// `cur` に入ってきたときの行・列（結合したセルを通り抜けるときに使う）
    lane: (u64, u32),
    looks: look::Looks,
    painter: GridPainter,
    editor: Option<Editor>,
    drag: Option<Drag>,
    /// 最後に描いた配置（列・行・行番号の幅）
    cols: Vec<(u32, f32, f32)>,
    /// 見える行（行・上端・高さ。DIP）
    rows: Vec<(u64, f32, f32)>,
    /// `rows`・`cols` のうち、固定した枠の行・列の数と、固定した部分の幅・高さ
    fixed: (usize, usize),
    split: (f32, f32),
    /// グループの線を出す欄（行・列）と、その大きさ（DIP）
    outline: [HWND; 2],
    gutter: (f32, f32),
    /// 閉じたグループ（行か・段・集計の行や列。外側を閉じても忘れないように）
    folds: std::collections::HashSet<(bool, u8, u64)>,
    /// パスワードで開いた範囲の名前
    opened: std::collections::HashSet<String>,
    /// マウスの下のセル
    hover: Option<(u64, u32)>,
    header_w: f32,
    size_px: (i32, i32),
    /// 列全体・行全体を選んでいる（列見出し・行番号のクリック、すべて選択）
    whole: (bool, bool),
    /// 前の検索・置換
    last_find: Option<yy_sheet::bulk::Replace>,
    /// 式に入れている参照
    point: Option<entry::Point>,
    /// 関数の候補・引数の書き方の小窓
    assist: entry::Assist,
    /// 編集中の式の参照の枠（範囲・色）
    marks: Vec<(paint::Range4, (u8, u8, u8))>,
    /// 別のシートの参照を選んでいる間の、元のシートの表示
    home: Option<entry::Home>,
    /// 直前のフィル（オートフィル オプションのボタン）
    last_fill: Option<fillhandle::LastFill>,
    /// グラフの選択・表示
    charts: chartui::Charts,
    /// 印刷・プレビュー
    pages: printui::State,
    /// 最後に使った固定長ファイルの設定（ダイアログの文字コード・区切りの初期値）
    fixed_last: Option<yy_sheet::fixed::FixedSpec>,
    /// シート → 取り込んだ固定長ファイル（固定長のまま上書きする先。レイアウトはシートごと）
    fixed_paths: std::collections::HashMap<usize, PathBuf>,
    /// ワークスペース（左のサイドバー）
    sidebar: crate::wsbar::Sidebar,
    /// 接続先から取り寄せたファイル（手元の写し → 接続先）
    remote_files: std::collections::HashMap<PathBuf, remotefile::Link>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

thread_local! {
    /// ステータスバー（状態を借りている間にも書けるよう、状態とは別に持つ）
    static STATUS: std::cell::Cell<HWND> = const { std::cell::Cell::new(HWND(std::ptr::null_mut())) };
}

thread_local! {
    /// 前回が異常終了だったときの知らせ（起動したらステータスバーに出す）
    static PREVIOUS_CRASH: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn set_status(text: &str) {
    let h = STATUS.with(|s| s.get());
    if !h.is_invalid() {
        let w = HSTRING::from(text);
        unsafe {
            let _ = SendMessageW(
                h,
                SB_SETTEXTW,
                Some(WPARAM(0)),
                Some(LPARAM(w.as_ptr() as isize)),
            );
        }
    }
}

pub use dbread::DbReadFn;

/// yysheet を起動する。`initial` は開くファイル（`ssh://…` なら接続先のファイル）。`ssh` は接続先の
/// ファイル・フォルダに使う SSH の実装（なければリモートの機能は使えない）。`db` はデータベースを
/// 読む実装（なければ Windows のドライバーで読む）。
pub fn run_sheet(
    initial: Option<PathBuf>,
    ssh: Option<yy_remote::ConnectorFactory>,
    db: Option<DbReadFn>,
) -> Result<()> {
    run_sheet_at(initial, ssh, db, None)
}

pub fn run_sheet_at(
    initial: Option<PathBuf>,
    ssh: Option<yy_remote::ConnectorFactory>,
    db: Option<DbReadFn>,
    target: Option<String>,
) -> Result<()> {
    run_mode(initial, ssh, db, target, false)
}

pub fn run_sheet_mcp(
    initial: Option<PathBuf>,
    ssh: Option<yy_remote::ConnectorFactory>,
    db: Option<DbReadFn>,
) -> Result<()> {
    run_mode(initial, ssh, db, None, true)
}

fn run_mode(
    initial: Option<PathBuf>,
    ssh: Option<yy_remote::ConnectorFactory>,
    db: Option<DbReadFn>,
    target: Option<String>,
    serve_mcp: bool,
) -> Result<()> {
    dbread::set(db);
    crate::util::set_app_name("yysheet");
    let previous_crash = crate::crash::install("yysheet");
    PREVIOUS_CRASH.with(|p| *p.borrow_mut() = previous_crash);
    let r = run_inner(initial, ssh, target, serve_mcp);
    crate::crash::clean_exit();
    if let Err(e) = &r {
        error_box(
            HWND::default(),
            &format!("起動できませんでした。\n{}", crate::util::describe_error(e)),
        );
    }
    r
}

fn run_inner(
    initial: Option<PathBuf>,
    ssh: Option<yy_remote::ConnectorFactory>,
    target: Option<String>,
    serve_mcp: bool,
) -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .context("CoInitializeEx")?;
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_BAR_CLASSES | ICC_TAB_CLASSES | ICC_STANDARD_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
    }
    std::thread::spawn(|| {
        yy_io::remove_stale_temps();
        remotefile::remove_stale();
    });
    if let Ok(m) = unsafe { GetModuleHandleW(None) } {
        crate::help::use_sheet_help(m.into());
    }
    let frame = create(ssh)?;
    if let Some(msg) = PREVIOUS_CRASH.with(|p| p.borrow_mut().take()) {
        set_status(&msg);
    }
    if let Some(p) = initial {
        remotefile::open_item(&p, remotefile::How::Open, false);
        if let Some(target) = target {
            draw::go_to_target(frame, &p, &target);
        }
    }
    if serve_mcp {
        crate::mcp::start(frame, "yysheet", mcp::tools(), mcp::call, set_status)?;
        with(|a| a.update_title());
        unsafe {
            let _ = ShowWindow(frame, SW_SHOW);
        }
    }
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if (msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN) && key_hook(&msg) {
                entry::after_dispatch(&msg);
                continue;
            }
            entry::before_dispatch(&msg);
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            entry::after_dispatch(&msg);
        }
    }
    let app = APP.with(|a| a.borrow_mut().take());
    // 取り寄せたファイルの写しを消す（文書を閉じてから）
    if let Some(app) = app {
        let files: Vec<PathBuf> = app.remote_files.keys().cloned().collect();
        drop(app);
        remotefile::forget_all(files);
    }
    Ok(())
}

/// 入力の欄に入れる文字（改行を欄の形にする）。
fn to_entry(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

fn set_entry(h: HWND, text: &str) {
    unsafe {
        let _ = SetWindowTextW(h, &HSTRING::from(to_entry(text)));
    }
}

/// 入力の欄の文字（セルに入れる形の改行）。
fn entry_text(h: HWND) -> String {
    window_text(h).replace("\r\n", "\n")
}

/// 入力の欄に改行を入れる。
fn line_break(h: HWND) {
    unsafe {
        SendMessageW(
            h,
            EM_REPLACESEL,
            Some(WPARAM(1)),
            Some(LPARAM(w!("\r\n").as_ptr() as isize)),
        );
    }
}

/// 罫線の付け方（`ID_BORDER_BASE` の順）。
const BORDERS: [&str; 7] = [
    "罫線なし(&N)",
    "格子(&A)",
    "外枠(&O)",
    "上罫線(&T)",
    "下罫線(&B)",
    "左罫線(&L)",
    "右罫線(&R)",
];

fn create_menu() -> Result<HMENU> {
    unsafe {
        let bar = CreateMenu()?;
        let add = |m: HMENU, id: u16, text: &str| {
            let _ = AppendMenuW(m, MF_STRING, id as usize, &HSTRING::from(text));
        };
        let sep = |m: HMENU| {
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        };
        let file = CreatePopupMenu()?;
        add(file, ID_NEW, "新規(&N)\tCtrl+N");
        add(file, ID_OPEN, "開く(&O)...\tCtrl+O");
        add(
            file,
            workspace::ID_OPEN_REMOTE,
            "リモートのファイルを開く(&R)...",
        );
        add(
            file,
            delimui::ID_OPEN_DELIMITED,
            "区切りを指定して開く(&T)...",
        );
        add(file, ID_OPEN_FIXED, "固定長ファイルを開く(&F)...");
        add(
            file,
            ID_OPEN_MULTI,
            "固定長ファイルを開く（マルチレイアウト）(&U)...",
        );
        add(
            file,
            ID_ADD_FIXED,
            "固定長ファイルをシートとして追加(&I)...",
        );
        add(
            file,
            ID_ADD_MULTI,
            "固定長ファイルをシートとして追加（マルチレイアウト）(&M)...",
        );
        sep(file);
        add(file, ID_SAVE, "上書き保存(&S)\tCtrl+S");
        add(file, ID_SAVE_AS, "名前を付けて保存(&A)...\tCtrl+Shift+S");
        add(file, ID_EXPORT_CSV, "CSV・TSV に書き出し(&E)...");
        add(
            file,
            delimui::ID_EXPORT_DELIMITED,
            "区切りを指定して書き出し(&D)...",
        );
        add(file, ID_EXPORT_FIXED, "固定長ファイルに書き出し(&L)...");
        sep(file);
        for (id, t) in pageui::FILE_MENU {
            add(file, id, t);
        }
        sep(file);
        add(file, ID_EXIT, "終了(&X)");
        let edit = CreatePopupMenu()?;
        add(edit, ID_UNDO, "元に戻す(&U)\tCtrl+Z");
        add(edit, ID_REDO, "やり直し(&R)\tCtrl+Y");
        sep(edit);
        add(edit, ID_CUT, "切り取り(&T)\tCtrl+X");
        add(edit, ID_COPY, "コピー(&C)\tCtrl+C");
        add(edit, ID_PASTE, "貼り付け(&P)\tCtrl+V");
        add(edit, ID_PASTE_VALUES, "値だけ貼り付け(&V)\tCtrl+Shift+V");
        add(edit, ID_PASTE_FORMATS, "書式だけ貼り付け(&O)");
        add(
            edit,
            ID_PASTE_TRANSPOSE,
            "行列を入れ替えて貼り付け(&E)\tCtrl+Alt+V",
        );
        add(edit, ID_DELETE, "内容を消す(&D)\tDelete");
        add(edit, ID_FILL_DOWN, "下へコピー(&W)\tCtrl+D");
        add(edit, ID_FILL_RIGHT, "右へコピー(&G)\tCtrl+R");
        sep(edit);
        add(edit, ID_FIND, "検索(&F)...\tCtrl+F");
        add(edit, ID_FIND_NEXT, "次を検索(&N)\tF3");
        add(edit, ID_REPLACE, "置換(&H)...\tCtrl+H");
        add(edit, ID_GOTO, "移動(&J)...\tCtrl+G");
        sep(edit);
        add(edit, ID_SELECT_ALL, "すべて選択(&A)\tCtrl+A");
        add(edit, ID_SELECT_COLS, "列全体を選択(&L)\tCtrl+Space");
        add(edit, ID_SELECT_ROWS, "行全体を選択(&S)\tShift+Space");
        let insert = CreatePopupMenu()?;
        add(insert, ID_INSERT_ROWS, "行を挿入(&R)\tCtrl++");
        add(insert, ID_INSERT_COLS, "列を挿入(&C)");
        add(insert, ID_DELETE_ROWS, "行を削除(&D)\tCtrl+-");
        add(insert, ID_DELETE_COLS, "列を削除(&L)");
        sep(insert);
        AppendMenuW(
            insert,
            MF_POPUP,
            chartui::insert_menu()?.0 as usize,
            &HSTRING::from("グラフ(&G)"),
        )?;
        AppendMenuW(
            insert,
            MF_POPUP,
            shapeui::insert_menu()?.0 as usize,
            &HSTRING::from("図形(&P)"),
        )?;
        let pivots = CreatePopupMenu()?;
        for (id, t) in pivotui::MENU {
            if id == 0 {
                sep(pivots);
            } else {
                add(pivots, id, t);
            }
        }
        add(insert, picui::ID_PICTURE, "画像(&I)...");
        add(insert, picui::ID_GROUP, "図をグループ化(&B)");
        add(insert, picui::ID_UNGROUP, "図のグループ解除(&N)");
        let spark = CreatePopupMenu()?;
        for (id, t) in sparkui::MENU {
            if id == 0 {
                sep(spark);
            } else {
                add(spark, id, t);
            }
        }
        AppendMenuW(
            insert,
            MF_POPUP,
            spark.0 as usize,
            &HSTRING::from("スパークライン(&V)"),
        )?;
        sep(insert);
        for (id, t) in cellui::INSERT_MENU {
            if id == 0 {
                sep(insert);
            } else {
                add(insert, id, t);
            }
        }
        sep(insert);
        add(insert, ID_AUTO_SUM, "合計（オート SUM）(&U)\tAlt+Shift+=");
        add(insert, ID_TODAY, "今日の日付(&T)\tCtrl+;");
        add(insert, ID_TIME, "今の時刻(&M)\tCtrl+:");
        let view = CreatePopupMenu()?;
        add(view, ID_ZOOM_IN, "拡大(&I)\tCtrl+ホイール");
        add(view, ID_ZOOM_OUT, "縮小(&O)\tCtrl+ホイール");
        add(view, ID_ZOOM_RESET, "100%(&R)\tCtrl+0");
        sep(view);
        add(view, ID_GRIDLINES, "枠線を表示(&G)");
        AppendMenuW(
            view,
            MF_POPUP,
            sheetui::freeze_menu()?.0 as usize,
            &HSTRING::from("ウィンドウ枠の固定(&F)"),
        )?;
        let page = CreatePopupMenu()?;
        for (id, t) in pageui::MENU {
            if id == 0 {
                sep(page);
            } else {
                add(page, id, t);
            }
        }
        AppendMenuW(
            view,
            MF_POPUP,
            page.0 as usize,
            &HSTRING::from("ページ設定・改ページ(&P)"),
        )?;
        let fmt = CreatePopupMenu()?;
        add(fmt, ID_FORMAT_CELLS, "セルの書式設定(&E)...\tCtrl+1");
        sep(fmt);
        let numfmt = CreatePopupMenu()?;
        for (i, (code, name)) in format::PRESETS.iter().enumerate() {
            add(
                numfmt,
                ID_NUMFMT_BASE + i as u16,
                &format!("{name}\t{code}"),
            );
        }
        AppendMenuW(
            fmt,
            MF_POPUP,
            numfmt.0 as usize,
            &HSTRING::from("表示形式(&N)"),
        )?;
        add(fmt, ID_BOLD, "太字(&B)\tCtrl+B");
        add(fmt, ID_ITALIC, "斜体(&I)\tCtrl+I");
        add(fmt, ID_FILL, "塗りつぶしの色(&F)...");
        add(fmt, ID_FONT_COLOR, "文字の色(&C)...");
        add(fmt, ID_UNDERLINE, "下線(&U)\tCtrl+U");
        add(fmt, ID_STRIKE, "取り消し線(&K)\tCtrl+5");
        add(fmt, styleui::ID_SUPER, "上付き文字(&P)");
        add(fmt, styleui::ID_SUB, "下付き文字(&Q)");
        add(fmt, styleui::ID_EFFECT, "網かけ・グラデーション(&S)...");
        add(fmt, styleui::ID_DIAGONAL, "斜めの罫線(&X)...");
        add(fmt, ID_WRAP, "折り返して全体を表示(&W)");
        sep(fmt);
        add(fmt, ID_MERGE_CENTER, "セルを結合して中央揃え(&M)");
        add(fmt, ID_MERGE, "セルを結合(&G)");
        add(fmt, ID_UNMERGE, "セルの結合を解く(&J)");
        AppendMenuW(
            fmt,
            MF_POPUP,
            condui::menu()?.0 as usize,
            &HSTRING::from("条件付き書式(&O)"),
        )?;
        sep(fmt);
        let ruby = CreatePopupMenu()?;
        for (id, t) in richui::RUBY {
            if id == 0 {
                sep(ruby);
            } else {
                add(ruby, id, t);
            }
        }
        AppendMenuW(
            fmt,
            MF_POPUP,
            ruby.0 as usize,
            &HSTRING::from("ふりがな(&U)"),
        )?;
        sep(fmt);
        add(fmt, ID_ROW_HEIGHT, "行の高さ(&H)...");
        add(fmt, ID_ROW_AUTOFIT, "行の高さを自動調整(&A)");
        add(fmt, ID_ROW_HEIGHT_RESET, "行の高さを既定に戻す(&D)");
        add(fmt, ID_COL_AUTOFIT, "列の幅を自動調整(&W)");
        add(fmt, ID_COL_WIDTH_RESET, "列の幅を既定に戻す(&T)");
        let hide = CreatePopupMenu()?;
        add(hide, ID_HIDE_ROWS, "行を表示しない(&R)\tCtrl+9");
        add(hide, ID_HIDE_COLS, "列を表示しない(&C)");
        add(hide, ID_SHOW_ROWS, "行を再表示(&O)\tCtrl+Shift+9");
        add(hide, ID_SHOW_COLS, "列を再表示(&L)");
        AppendMenuW(
            fmt,
            MF_POPUP,
            hide.0 as usize,
            &HSTRING::from("非表示・再表示(&V)"),
        )?;
        let border = CreatePopupMenu()?;
        for (i, name) in BORDERS.iter().enumerate() {
            add(border, ID_BORDER_BASE + i as u16, name);
        }
        AppendMenuW(fmt, MF_POPUP, border.0 as usize, &HSTRING::from("罫線(&R)"))?;
        sep(fmt);
        add(fmt, ID_CLEAR_FORMAT, "書式のクリア(&L)");
        let data = CreatePopupMenu()?;
        add(data, ID_SORT_ASC, "昇順に並べ替え(&A)");
        add(data, ID_SORT_DESC, "降順に並べ替え(&D)");
        add(data, ID_SORT, "並べ替え(&S)...");
        add(data, ID_COMMIT_SORT, "並べ替えを確定(&C)");
        sep(data);
        add(data, ID_FILTER, "列の絞り込み(&F)...\tCtrl+Shift+L");
        add(data, ID_STAGES, "絞り込みの段階(&G)...");
        add(data, ID_REAPPLY, "再適用(&R)\tCtrl+Alt+L");
        add(data, ID_CLEAR_VIEW, "絞り込み・並べ替えを解除(&X)");
        let more = CreatePopupMenu()?;
        for (id, t) in cellui::FILTER_MENU {
            add(more, id, t);
        }
        AppendMenuW(
            data,
            MF_POPUP,
            more.0 as usize,
            &HSTRING::from("オートフィルター(&E)"),
        )?;
        sep(data);
        add(data, cellui::ID_CHECK, "データの入力規則(&L)...");
        add(data, cellui::ID_CHECK_CLEAR, "入力規則を消す(&Z)");
        sep(data);
        AppendMenuW(
            data,
            MF_POPUP,
            sheetui::outline_menu()?.0 as usize,
            &HSTRING::from("グループ化・アウトライン(&O)"),
        )?;
        let table = CreatePopupMenu()?;
        for (id, t) in tableui::MENU {
            if id == 0 {
                sep(table);
            } else {
                add(table, id, t);
            }
        }
        AppendMenuW(
            data,
            MF_POPUP,
            table.0 as usize,
            &HSTRING::from("テーブルと名前(&B)"),
        )?;
        AppendMenuW(
            data,
            MF_POPUP,
            pivots.0 as usize,
            &HSTRING::from("ピボットテーブル(&P)"),
        )?;
        let whatif = CreatePopupMenu()?;
        for (id, t) in whatifui::MENU {
            if id == 0 {
                sep(whatif);
            } else {
                add(whatif, id, t);
            }
        }
        AppendMenuW(
            data,
            MF_POPUP,
            whatif.0 as usize,
            &HSTRING::from("What-If 分析(&I)"),
        )?;
        add(data, linkui::ID_LINKS, "ほかのブックへのリンク(&K)...");
        add(data, pivotui::ID_TABLE, "データベースの表を更新(&Q)...");
        add(data, ID_DEDUP, "重複の削除(&U)...");
        add(data, ID_FIXED_LAYOUT, "固定長のレイアウト(&Y)...");
        add(data, ID_MULTI_LAYOUT, "マルチレイアウトの設定(&M)...");
        add(data, ID_ROW_LAYOUT, "行のレイアウトを指定(&W)...");
        add(data, ID_AUTO_LAYOUT, "レイアウトの自動割り当て(&T)");
        add(
            data,
            ID_CATALOG_APPLY,
            "レイアウトカタログから当てる(&G)...",
        );
        add(
            data,
            ID_CATALOG_SAVE,
            "シートのレイアウトをカタログに保存(&V)...",
        );
        add(
            data,
            ID_CATALOG_FOLDER,
            "レイアウトカタログのフォルダを開く",
        );
        add(data, ID_TO_NUMBER, "列を数値に変換(&V)");
        add(data, ID_TO_TEXT, "列を文字列に変換(&T)");
        let draw_menu = CreatePopupMenu()?;
        for &(id, title) in draw::MENU {
            if id == 0 {
                sep(draw_menu);
            } else {
                add(draw_menu, id, title);
            }
        }
        let help = CreatePopupMenu()?;
        add(help, crate::sites::ID_MANAGE, "SSH接続先を管理…");
        crate::diagnosticui::append_menu(help)?;
        add(help, ID_HELP, "yysheet ヘルプ(&H)\tF1");
        add(help, ID_HELP_FUNCS, "関数の一覧(&F)");
        add(help, ID_HELP_COBOL, "COBOL の型の一覧(&C)");
        sep(help);
        add(help, ID_MEMORY, "メモリの使用状況(&M)");
        add(help, ID_CRASH_LOGS, "異常終了の記録のフォルダを開く(&L)");
        add(help, ID_ABOUT, "yysheet について(&A)");
        let sheet = tabsui::menu()?;
        for (m, t) in [
            (file, "ファイル(&F)"),
            (edit, "編集(&E)"),
            (insert, "挿入・削除(&I)"),
            (view, "表示(&V)"),
            (fmt, "書式(&O)"),
            (sheet, "シート(&S)"),
            (data, "データ(&D)"),
            (draw_menu, "連携"),
            (help, "ヘルプ(&H)"),
        ] {
            AppendMenuW(bar, MF_POPUP, m.0 as usize, &HSTRING::from(t))?;
        }
        workspace::add_menus(bar, view)?;
        Ok(bar)
    }
}

fn create(ssh: Option<yy_remote::ConnectorFactory>) -> Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let (icon, icon_small) = crate::app_icons(instance);
        let arrow = LoadCursorW(None, IDC_ARROW)?;
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(frame_proc),
            hInstance: instance,
            hCursor: arrow,
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(
                (windows::Win32::Graphics::Gdi::COLOR_BTNFACE.0 + 1) as usize as *mut _,
            ),
            hIcon: icon,
            hIconSm: icon_small,
            lpszClassName: FRAME_CLASS,
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        let grid_class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(grid_proc),
            hInstance: instance,
            hCursor: arrow,
            lpszClassName: GRID_CLASS,
            ..Default::default()
        };
        if RegisterClassExW(&grid_class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        let assist_class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(entry::assist_proc),
            hInstance: instance,
            hCursor: arrow,
            lpszClassName: entry::ASSIST_CLASS,
            ..Default::default()
        };
        if RegisterClassExW(&assist_class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        if !sheetui::register(instance, arrow) || !previewui::register(instance, arrow) {
            return Err(windows::core::Error::from_thread());
        }
        let (config, config_error) = Config::load();
        crate::font::register_gdi();
        let frame = CreateWindowExW(
            WS_EX_ACCEPTFILES,
            FRAME_CLASS,
            w!("yysheet"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1200,
            800,
            None,
            Some(create_menu()?),
            Some(instance),
            None,
        )
        .context("CreateWindowExW(frame)")?;
        let dpi = GetDpiForWindow(frame).max(96);
        if dpi > 96 {
            // 拡大した画面でも、同じ広さ（画面に収まる分）で開く
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(
                MonitorFromWindow(frame, MONITOR_DEFAULTTONEAREST),
                &mut info,
            );
            let (work, mut rc) = (info.rcWork, RECT::default());
            let _ = GetWindowRect(frame, &mut rc);
            let w = (1200 * dpi as i32 / 96).min(work.right - work.left);
            let h = (800 * dpi as i32 / 96).min(work.bottom - work.top);
            if w > 0 && h > 0 {
                let _ = MoveWindow(
                    frame,
                    rc.left.min(work.right - w).max(work.left),
                    rc.top.min(work.bottom - h).max(work.top),
                    w,
                    h,
                    false,
                );
            }
        }
        let ui_font = crate::util::ui_font(dpi);
        let child =
            |class: PCWSTR, text: PCWSTR, style: WINDOW_STYLE, ex: WINDOW_EX_STYLE, id: u16| {
                let h = CreateWindowExW(
                    ex,
                    class,
                    text,
                    WS_CHILD | WS_VISIBLE | style,
                    0,
                    0,
                    10,
                    10,
                    Some(frame),
                    Some(HMENU(id as usize as *mut _)),
                    Some(instance),
                    None,
                )
                .unwrap_or_default();
                SendMessageW(
                    h,
                    WM_SETFONT,
                    Some(WPARAM(ui_font.0 as usize)),
                    Some(LPARAM(1)),
                );
                h
            };
        let name_box = child(
            w!("EDIT"),
            w!("A1"),
            WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            WS_EX_CLIENTEDGE,
            IDC_NAME,
        );
        let formula = child(
            w!("EDIT"),
            w!(""),
            WINDOW_STYLE((ES_AUTOHSCROLL | ES_AUTOVSCROLL | ES_MULTILINE) as u32),
            WS_EX_CLIENTEDGE,
            IDC_FORMULA,
        );
        let grid = child(
            GRID_CLASS,
            w!(""),
            WS_VSCROLL | WS_HSCROLL | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            0,
        );
        let outline = [0; 2].map(|_| {
            let h = child(
                sheetui::OUTLINE_CLASS,
                w!(""),
                WINDOW_STYLE(0),
                WINDOW_EX_STYLE(0),
                0,
            );
            let _ = ShowWindow(h, SW_HIDE);
            h
        });
        let tabs = child(
            WC_TABCONTROLW,
            w!(""),
            WINDOW_STYLE(TCS_BOTTOM | TCS_FOCUSNEVER),
            WINDOW_EX_STYLE(0),
            IDC_TABS,
        );
        tabsui::watch(tabs);
        let status = child(
            STATUSCLASSNAMEW,
            w!(""),
            WINDOW_STYLE(SBARS_SIZEGRIP),
            WINDOW_EX_STYLE(0),
            0,
        );
        let limit = (config.sheet.memory_limit_gb.max(0.5) * (1u64 << 30) as f64) as u64;
        let work_dir = if config.sheet.work_dir.trim().is_empty() {
            std::env::temp_dir()
        } else {
            PathBuf::from(config.sheet.work_dir.trim())
        };
        let ctx = SheetCtx::new(limit, work_dir);
        ctx.set_clock(now);
        catalogui::set_root(&config);
        let painter = GridPainter::new(&config.sheet.font_family, config.sheet.font_size, dpi)?;
        crate::remote::install(
            crate::remote::RemoteState::new(ssh, config.remote.clone()),
            crate::remote::Host {
                frame,
                status: set_status,
            },
        );
        // 接続先の読み書きにエージェントを使うか（設定。メニューで切り替える）
        crate::remote::set_use_agent(config.sheet.use_agent);
        let sidebar = crate::wsbar::Sidebar::create(frame, instance, crate::wsbar::SHEET)?;
        SendMessageW(
            sidebar.tree,
            WM_SETFONT,
            Some(WPARAM(ui_font.0 as usize)),
            Some(LPARAM(1)),
        );
        let bar = bar::Bar::create(frame, instance, dpi)?;
        DragAcceptFiles(frame, true);
        STATUS.with(|s| s.set(status));
        let app = App {
            frame,
            grid,
            formula,
            name_box,
            tabs,
            status,
            ui_font,
            config,
            doc: {
                let mut d = Document::new(ctx.clone());
                d.defer_recalc = true;
                d
            },
            document_id: 1,
            ctx,
            origin: Origin::New,
            sheet: 0,
            top: 0,
            left: 0,
            cur: (0, 0),
            anchor: (0, 0),
            end: (0, 0),
            tab_from: None,
            places: Default::default(),
            clip: None,
            bar,
            stats: String::new(),
            lane: (0, 0),
            looks: Default::default(),
            painter,
            editor: None,
            drag: None,
            cols: Vec::new(),
            rows: Vec::new(),
            fixed: (0, 0),
            split: (0.0, 0.0),
            outline,
            gutter: (0.0, 0.0),
            folds: Default::default(),
            opened: Default::default(),
            hover: None,
            header_w: 40.0,
            size_px: (0, 0),
            whole: (false, false),
            last_find: None,
            point: None,
            assist: entry::Assist::create(frame, instance, ui_font),
            marks: Vec::new(),
            home: None,
            last_fill: None,
            charts: Default::default(),
            pages: Default::default(),
            fixed_last: None,
            fixed_paths: Default::default(),
            sidebar,
            remote_files: Default::default(),
        };
        APP.with(|a| *a.borrow_mut() = Some(app));
        with(|a| {
            a.refresh_tabs();
            a.layout();
            a.update_title();
            a.sync_formula();
        });
        workspace::check_use_agent(frame);
        let _ = ShowWindow(frame, SW_SHOWDEFAULT);
        let _ = UpdateWindow(frame);
        let _ = SetFocus(Some(grid));
        set_status("準備完了");
        if let Some(e) = config_error {
            error_box(
                frame,
                &format!("設定を読めませんでした（既定の設定で起動します）。\n{e}"),
            );
        }
        Ok(frame)
    }
}

/// 手元の日時（`TODAY`・`NOW`）。
fn now() -> yy_numfmt::DateTime {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    yy_numfmt::DateTime {
        year: i32::from(t.wYear),
        month: u32::from(t.wMonth),
        day: u32::from(t.wDay),
        hour: u32::from(t.wHour),
        minute: u32::from(t.wMinute),
        second: u32::from(t.wSecond),
        milli: u32::from(t.wMilliseconds),
    }
}

// ---- 表示 ----------------------------------------------------------------------------

/// 表示形式を当てた値。
#[derive(Debug, Default)]
struct Shown {
    text: String,
    align: HAlign,
    color: Option<(u8, u8, u8)>,
    /// 表示形式の `*` の位置（UTF-16）と、繰り返す文字
    stretch: Option<(usize, char)>,
}

/// セルの表示（表示形式・寄せ方・色）。`exact` なら、入るかどうかは描くときに測る。
fn display(
    v: &Value,
    format: Option<&str>,
    width_chars: f32,
    sys: DateSystem,
    exact: bool,
) -> Shown {
    let plain = |text: String, align| Shown {
        text,
        align,
        ..Shown::default()
    };
    match v {
        Value::Empty => Shown::default(),
        // CBL.LOW-VALUE()・CBL.HIGH-VALUE()（固定長の項目のすべてのバイト）
        Value::Text(s) if yy_sheet::value::figurative_label(s).is_some() => Shown {
            color: Some((31, 111, 208)),
            ..plain(
                yy_sheet::value::figurative_label(s)
                    .unwrap_or_default()
                    .into(),
                HAlign::Center,
            )
        },
        Value::Text(s) => match format {
            Some(f) => {
                let r = yy_numfmt::format::parsed(f).format(FmtValue::Text(s), sys);
                Shown {
                    color: r.color.map(|c| c.rgb()),
                    ..plain(r.text, HAlign::Left)
                }
            }
            None => plain(s.to_string(), HAlign::Left),
        },
        Value::Bool(b) => plain((if *b { "TRUE" } else { "FALSE" }).into(), HAlign::Center),
        Value::Error(e) => plain(e.text().into(), HAlign::Center),
        Value::Number(n) => {
            let width = width_chars.floor().max(1.0) as usize;
            match format {
                Some(f) if !yy_numfmt::format::parsed(f).is_general() => {
                    let r = yy_numfmt::format::parsed(f).format(FmtValue::Number(*n), sys);
                    let long = !exact && r.text.chars().count() > width + 2;
                    Shown {
                        color: r.color.map(|c| c.rgb()),
                        stretch: r.fill.filter(|_| !r.overflow && !long).and_then(|(at, c)| {
                            Some((r.text.get(..at)?.encode_utf16().count(), c))
                        }),
                        ..plain(
                            if r.overflow || long {
                                "#".repeat(width)
                            } else {
                                r.text
                            },
                            HAlign::Right,
                        )
                    }
                }
                _ => plain(
                    yy_numfmt::general_fit(*n, width).unwrap_or_else(|| "#".repeat(width)),
                    HAlign::Right,
                ),
            }
        }
    }
}

/// 式の入力か（`=` で始まり、続きがある）。
fn is_formula(text: &str) -> bool {
    text.len() > 1 && text.starts_with('=')
}

/// 日付・時刻を返す関数の式に付ける表示形式。
fn formula_format(text: &str) -> Option<&'static str> {
    let yy_formula::Expr::Call(f, _) = yy_formula::parse(text).ok()? else {
        return None;
    };
    match f.name() {
        "TODAY" | "DATE" => Some("yyyy/m/d"),
        "NOW" => Some("yyyy/m/d h:mm"),
        "TIME" => Some("h:mm"),
        _ => None,
    }
}

/// 入力された文字列をセルの値にする。
fn parse_entry(text: &str, sys: DateSystem) -> Value {
    if text.is_empty() {
        return Value::Empty;
    }
    if let Some(rest) = text.strip_prefix('\'') {
        return Value::text(rest);
    }
    if let Some(e) = yy_sheet::CellError::parse(text) {
        return Value::Error(e);
    }
    match yy_numfmt::parse_input(text, sys) {
        Parsed::Number(n, _) => Value::Number(n),
        Parsed::Bool(b) => Value::Bool(b),
        Parsed::Text => Value::text(text),
    }
}

/// レイアウト未確定の行の背景と、エラーの文字の色。
const UNDETERMINED_FILL: (u8, u8, u8) = (255, 199, 206);
const UNDETERMINED_FG: (u8, u8, u8) = (156, 0, 6);

/// マルチレイアウトのレイアウトの列のセル（見出し行は除く）か。
fn is_layout_cell(sheet: &yy_sheet::Sheet, r: u64, c: u32) -> bool {
    yy_sheet::fixed::layout_column(sheet) == Some(c)
        && !matches!(sheet.place(r, c), yy_sheet::Place::Header(_))
}

/// 固定長の項目の型に合わない入力の知らせ。
fn type_mismatch(f: &yy_cobol::Field, why: &str) -> String {
    format!(
        "入力が項目の型に合いません。\n項目 {}（{}・{} バイト）: {why}",
        f.name, f.describe, f.len
    )
}

/// 編集のときに見せる値（数式バー・編集の初期値）。
fn edit_text(v: &Value, format: Option<&str>, sys: DateSystem) -> String {
    match v {
        Value::Number(n) => match format {
            Some(f) if yy_numfmt::format::parsed(f).is_date() => {
                let l = f.to_ascii_lowercase();
                let fmt = if l.contains('y') || l.contains('d') {
                    if l.contains('h') {
                        "yyyy/m/d h:mm:ss"
                    } else {
                        "yyyy/m/d"
                    }
                } else {
                    "h:mm:ss"
                };
                yy_numfmt::format_number(fmt, *n, sys)
            }
            _ => yy_numfmt::general(*n),
        },
        Value::Text(s) if yy_numfmt::parse_input(s, sys) != Parsed::Text => format!("'{s}"),
        _ => v.general_text(),
    }
}

impl App {
    fn sheet(&self) -> &yy_sheet::Sheet {
        &self.doc.book.sheets[self.sheet]
    }

    fn sys(&self) -> DateSystem {
        self.doc.book.date_system
    }

    fn col_chars(&self, col: u32) -> f32 {
        self.sheet()
            .col_widths
            .get(&col)
            .copied()
            .unwrap_or_else(|| match &self.sheet().base {
                Some(b) => b.col,
                None => self.config.sheet.column_width,
            })
    }

    fn col_dip(&self, col: u32) -> f32 {
        if self.sheet().col_hidden(col) {
            return 0.0;
        }
        self.chars_px(self.col_chars(col))
    }

    /// 格子の行の高さ（DIP）。高さは絞り込み・並べ替えをしないときの行に付いている。
    fn row_dip(&self, row: u64) -> f32 {
        let s = self.sheet();
        self.row_px(s.row_lines(s.source_row(row)))
    }

    /// 行の高さを変える（格子の行。既定の何倍か）。
    fn set_row_lines(&mut self, rows: &[u64], lines: impl Fn(&Self, u64) -> f32) {
        let values: Vec<(u64, f32)> = rows
            .iter()
            .map(|&r| (self.sheet().source_row(r), lines(self, r)))
            .collect();
        let sheet = self.sheet;
        let pins = self.pins();
        let s = &mut self.doc.book.sheets[sheet];
        for (src, l) in values {
            if s.row_hidden(src) {
                s.hide_rows(src, src, false);
            }
            s.set_row_lines(src, l);
        }
        s.unpin_objects(&pins);
        self.doc.dirty = true;
        self.update_title();
        self.invalidate();
    }

    /// 列の中身が入る幅（文字数）。見出しと、先頭から [`FIT_ROWS`] 行・見えている行の値を 1 行で出したときの
    /// 一番広いもの。何もなければ `None`（既定の幅）。
    fn fit_col_chars(&self, col: u32) -> Option<f32> {
        const FIT_ROWS: u64 = 10_000;
        let rows = self.sheet().extent().0;
        let mut widest: f32 = 0.0;
        let mut measure = |row: u64| {
            let Ok(v) = self.sheet().get(&self.ctx, row, col) else {
                return;
            };
            if matches!(v, Value::Empty) || self.merged(row, col).is_some() {
                return;
            }
            widest = widest.max(self.natural_width(row, col));
        };
        for row in 0..rows.min(FIT_ROWS) {
            measure(row);
        }
        for &(row, _, _) in &self.rows {
            if row >= FIT_ROWS && row < rows {
                measure(row);
            }
        }
        // 絞り込みのボタンの分も空ける
        let button = if col < self.sheet().table.cols() {
            self.painter.button_w() + 4.0
        } else {
            0.0
        };
        (widest > 0.0).then(|| self.px_chars(widest + 8.0 + button).clamp(1.0, 255.0))
    }

    /// 列の幅を変える（`None` なら既定に戻す）。
    fn set_col_chars(&mut self, cols: &[u32], chars: impl Fn(&Self, u32) -> Option<f32>) {
        let values: Vec<(u32, Option<f32>)> = cols.iter().map(|&c| (c, chars(self, c))).collect();
        let sheet = self.sheet;
        let pins = self.pins();
        let s = &mut self.doc.book.sheets[sheet];
        for (c, _) in &values {
            s.hide_cols(*c, *c, false);
        }
        let map = std::sync::Arc::make_mut(&mut s.col_widths);
        for (c, w) in values {
            match w {
                Some(w) => map.insert(c, w),
                None => map.remove(&c),
            };
        }
        s.unpin_objects(&pins);
        self.doc.dirty = true;
        self.update_title();
        self.update_scrollbars();
        self.invalidate();
    }

    /// 選んでいる列（列全体・シート全体を選んでいれば、値のある列まで）。
    fn selected_cols(&self) -> Vec<u32> {
        let (_, l, _, r) = self.selection();
        let used = self.sheet().extent().1.max(1) - 1;
        let r = if self.whole.1 { r.min(used.max(l)) } else { r };
        (l..=r.min(16_383)).collect()
    }

    /// 選んでいる行（多すぎるときは先頭から上限まで）。
    fn selected_rows(&self) -> Vec<u64> {
        const MAX: u64 = 100_000;
        let (t, _, b, _) = self.selection();
        (t..=b.min(t + MAX - 1)).collect()
    }

    /// 選んでいる行の高さを尋ねて変える（既定の行の何倍か。1 で既定）。
    fn ask_row_height(&mut self) {
        let rows = self.selected_rows();
        let cur = self.sheet().row_lines(self.sheet().source_row(self.cur.0));
        // Excel のファイルのシートは、Excel と同じくポイントで決める
        let unit = self.sheet().base.as_ref().map(|b| b.row_pt);
        let label = match unit {
            Some(pt) => format!("行の高さ（ポイント。既定は {pt}）"),
            None => "行の高さ（既定の行の何倍か。例: 3 で 3 行分。1 で既定）".into(),
        };
        let unit = unit.unwrap_or(1.0);
        let Some(text) = crate::goto::prompt_text(
            self.frame,
            "行の高さ",
            &label,
            &format!("{}", (cur * unit * 100.0).round() / 100.0),
        ) else {
            return;
        };
        let Ok(lines) = text.trim().parse::<f32>() else {
            crate::util::error_box(self.frame, "数を入れてください（例: 30）");
            return;
        };
        let lines = lines / unit;
        self.set_row_lines(&rows, |_, _| lines);
    }
    /// セルの表示形式（セルの書式、なければ表の列の既定の形式）。
    fn format_of(&self, row: u64, col: u32) -> Option<Arc<str>> {
        self.sheet().format_at(row, col)
    }

    /// 見える列と行を求める。
    fn compute_layout(&mut self) {
        let (wpx, hpx) = self.size_px;
        let w = self.painter.to_dip(wpx);
        let h = self.painter.to_dip(hpx);
        self.clamp_view();
        let (fr, fc) = self.frozen();
        let mut rows = Vec::new();
        let mut y = 0.0;
        // 固定した行（動く行が 1 行は見えるところまで）
        let mut r = self.next_row(0);
        while r < fr && y < h - self.painter.row_h * 3.0 {
            let rh = self.row_dip(r);
            rows.push((r, y, rh));
            y += rh;
            r = self.next_row(r + 1);
        }
        self.fixed.0 = rows.len();
        self.split.1 = y;
        let mut r = self.next_row(self.top);
        while y < h - self.painter.row_h || rows.len() == self.fixed.0 {
            let rh = self.row_dip(r);
            rows.push((r, y, rh));
            y += rh;
            let next = self.next_row(r + 1);
            // 残りの行がすべて非表示なら、そこで終わる
            if next > r + 1 && next == 1_048_576 {
                r = next;
                break;
            }
            r = next;
        }
        let digits = r.min(rows.last().map_or(r, |x| x.0 + 1)) + 1;
        let digits = digits.to_string().len().max(3) as f32;
        self.header_w = (digits * self.painter.char_w + 14.0).round();
        self.rows = rows;
        let mut cols = Vec::new();
        let mut x = 0.0;
        let mut c = self.next_col(0).filter(|c| *c < fc);
        while let Some(col) = c.filter(|_| x < w - self.header_w - 60.0) {
            let cw = self.col_dip(col);
            cols.push((col, x, cw));
            x += cw;
            c = self.next_col(col + 1).filter(|c| *c < fc);
        }
        self.fixed.1 = cols.len();
        self.split.0 = x;
        let mut c = self.next_col(self.left);
        while let Some(col) = c.filter(|_| x < w - self.header_w) {
            let cw = self.col_dip(col);
            cols.push((col, x, cw));
            x += cw;
            c = self.next_col(col + 1);
        }
        self.cols = cols;
    }

    /// グラフだけのシートか。
    fn chart_sheet(&self) -> bool {
        let s = self.sheet();
        s.extra.is_chart_sheet(s)
    }

    /// 固定した枠の行・列の数。
    fn frozen(&self) -> (u64, u32) {
        if self.pages.on {
            return (0, 0);
        }
        let f = self.sheet().frozen;
        (u64::from(f.0), f.1)
    }

    /// 動く部分の始まりを、固定した枠の外にする。
    fn clamp_view(&mut self) {
        let (r, c) = self.frozen();
        self.top = self.top.max(r);
        self.left = self.left.max(c);
    }

    /// 固定した部分の幅・高さ。
    fn frozen_size(&self) -> (f32, f32) {
        let (r, c) = self.frozen();
        (self.cols_width(0, c), self.rows_height(0, r))
    }

    /// 列の左端の、格子の左端からの位置（`fixed` は固定した側に置くか）。
    fn col_x(&self, col: u32, fixed: bool) -> f32 {
        if fixed {
            self.cols_width(0, col)
        } else {
            self.frozen_size().0 + self.cols_width(self.left, col)
        }
    }

    /// 行の上端の、格子の上端からの位置。
    fn row_y(&self, row: u64, fixed: bool) -> f32 {
        if fixed {
            self.rows_height(0, row)
        } else {
            self.frozen_size().1 + self.rows_height(self.top, row)
        }
    }

    /// 上の行から、全体が見えている行の数（少なくとも 1）。
    fn visible_rows(&self) -> u64 {
        self.rows_fitting_from(self.top)
    }

    /// `top` から下へ、全体が見える行の数（少なくとも 1）。
    fn rows_fitting_from(&self, top: u64) -> u64 {
        let high = self.painter.to_dip(self.size_px.1) - self.painter.row_h;
        let avail = high - self.frozen_size().1;
        let (mut y, mut r) = (0.0, self.next_row(top));
        let mut last = top;
        for _ in 0..10_000 {
            let rh = self.row_dip(r);
            if y + rh > avail {
                break;
            }
            y += rh;
            last = r;
            r = self.next_row(r + 1);
        }
        last - top + 1
    }

    fn visible_cols(&self) -> u32 {
        let w = self.painter.to_dip(self.size_px.0) - self.header_w - self.frozen_size().0;
        let mut x = 0.0;
        let mut n = 0;
        let mut c = self.left;
        while x + self.col_dip(c) <= w && c < 16_384 {
            x += self.col_dip(c);
            n += 1;
            c += 1;
        }
        n.max(1)
    }

    fn paint(&mut self) {
        self.sync_grid_size();
        self.compute_layout();
        self.place_charts();
        // マルチレイアウト: レイアウト未確定の行（背景を赤く、レイアウトの列にエラーを出す）
        let multi_lc = yy_sheet::fixed::layout_column(self.sheet());
        let mut drawn = self.draw_cells();
        if let Some(lc) = multi_lc {
            let head = self.sheet().table.header as u64;
            // 固定長の範囲の外の列だけに何かある行は、レコードでない
            let last_row = self.sheet().record_rows();
            let lines: Vec<_> = drawn
                .iter_mut()
                .flat_map(|p| {
                    let cols = &self.cols[p.cols.clone()];
                    let rows = &self.rows[p.rows.clone()];
                    p.cells.iter_mut().zip(rows).map(move |(l, r)| (l, r, cols))
                })
                .collect();
            for (line, &(row, _, _), cols) in lines {
                let src = self.sheet().source_row(row);
                if row < head || src >= last_row {
                    continue;
                }
                let yy_sheet::fixed::RowLayout::Undetermined(name) =
                    yy_sheet::fixed::row_layout(&self.ctx, self.sheet(), src)
                else {
                    continue;
                };
                for (cell, &(col, _, _)) in line.iter_mut().zip(cols) {
                    cell.fill = Some(UNDETERMINED_FILL);
                    if col == lc {
                        cell.text = match &name {
                            Some(n) => format!("#レイアウト未確定（{n}）"),
                            None => "#レイアウト未確定".into(),
                        };
                        cell.color = Some(UNDETERMINED_FG);
                        cell.align = HAlign::Left;
                        cell.bold = true;
                        cell.used = true;
                        cell.spill = true;
                    }
                }
            }
        }
        let (t, l, b, r) = self.selection();
        let sh = self.sheet();
        let in_view = sh.view.rows.is_some();
        let row_labels: Vec<(u64, bool)> = self
            .rows
            .iter()
            .map(|&(row, _, _)| {
                let data = matches!(sh.place(row, 0), yy_sheet::Place::Data(..));
                (sh.source_row(row) + 1, in_view && data)
            })
            .collect();
        let buttons = self.header_buttons();
        // 固定長: 列見出しに項目の型（マルチレイアウトはアクティブなセルの行のレイアウトの項目名と型）
        let active_src = self.sheet().source_row(self.cur.0);
        let col_types: Vec<(u32, String)> = self
            .cols
            .iter()
            .filter_map(|&(c, _, _)| {
                if multi_lc.is_some() {
                    yy_sheet::fixed::field_for(&self.ctx, self.sheet(), active_src, c)
                        .map(|(_, f)| (c, format!("{} {}", f.name, f.describe)))
                } else {
                    yy_sheet::fixed::column_field(self.sheet(), c)
                        .map(|(_, f)| (c, f.describe.clone()))
                }
            })
            .collect();
        let font = self.sheet_font().map(|f| (f.0.to_owned(), f.1));
        let tips = self.tips();
        let breaks = self.break_marks();
        let scene = Scene {
            col_types: &col_types,
            row_labels: &row_labels,
            buttons: &buttons,
            cols: &self.cols,
            rows: &self.rows,
            header_w: self.header_w,
            cells: &[],
            sel: (t, l, b, r),
            active: self.cur,
            editing: self.editor.is_some() && self.home.is_none(),
            marks: &self.marks,
            point: self
                .point
                .as_ref()
                .filter(|p| p.sheet == self.sheet)
                .and_then(|p| p.range()),
            fill: match self.drag {
                Some(Drag::Fill(t, _)) => Some(t),
                _ => None,
            },
            clip: self.clip_range(),
            handle: self.handle_shown(),
            fill_button: self.fill_button_dip(),
            excel: self.sheet().base.is_some(),
            font: font.as_ref().map(|f| (f.0.as_str(), f.1)),
            indent: self.indent_px(),
            no_grid: self.sheet().no_grid,
            only_pictures: self.chart_sheet(),
            spans: &[],
            outside: &[],
            panes: &drawn,
            split: self.split,
            pick: self.pick_button(),
            tips: &tips,
            breaks: &breaks,
            pen: 0.0,
        };
        let (w, h) = self.size_px;
        for h in self.outline {
            unsafe {
                let _ = InvalidateRect(Some(h), None, false);
            }
        }
        if let Err(e) = self.painter.paint(self.grid, w as u32, h as u32, &scene) {
            set_status(&format!(
                "描画できません: {}",
                crate::util::describe_error(&e)
            ));
        }
    }

    fn selection(&self) -> (u64, u32, u64, u32) {
        let r = (
            self.end.0.min(self.anchor.0),
            self.end.1.min(self.anchor.1),
            self.end.0.max(self.anchor.0),
            self.end.1.max(self.anchor.1),
        );
        if self.whole != (false, false) {
            return r;
        }
        self.covering(r)
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.grid), None, false);
        }
        self.pages.preview.touch();
        self.bar_later();
    }

    fn update_title(&self) {
        let mut name = self
            .doc
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "無題".into());
        // 接続先のファイルは接続先も出す
        if let Some(l) = self
            .doc
            .path
            .as_ref()
            .and_then(|p| self.remote_files.get(p))
        {
            name = format!("{name} [{}]", l.uri.target());
        }
        let star = if self.doc.dirty { "*" } else { "" };
        let ws = self
            .sidebar
            .title()
            .map(|t| format!(" ({t})"))
            .unwrap_or_default();
        let title = format!("{star}{name}{ws} - yysheet{}", crate::mcp::title_suffix());
        unsafe {
            let _ = SetWindowTextW(self.frame, &HSTRING::from(title));
        }
    }

    fn update_scrollbars(&mut self) {
        if self.gutter != self.gutter() {
            self.gutter = self.gutter();
            self.layout();
        }
        self.clamp_view();
        let (fr, fc) = self.frozen();
        let (mut rows, mut cols) = self.sheet().extent();
        for c in self.sheet().charts.iter() {
            rows = rows.max(c.to.row + 1);
            cols = cols.max(c.to.col + 1);
        }
        for c in self.sheet().shapes.iter() {
            rows = rows.max(c.to.row + 1);
            cols = cols.max(c.to.col + 1);
        }
        let vmax = (rows.max(self.top + self.visible_rows()) + 1000).min(i32::MAX as u64) as i32;
        let hmax = (cols.max(self.left + self.visible_cols()) + 30).min(16_384) as i32;
        unsafe {
            let si = SCROLLINFO {
                cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
                fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
                nMin: fr.min(i32::MAX as u64) as i32,
                nMax: vmax,
                nPage: self.visible_rows() as u32,
                nPos: self.top.min(i32::MAX as u64) as i32,
                nTrackPos: 0,
            };
            SetScrollInfo(self.grid, SB_VERT, &si, true);
            let si = SCROLLINFO {
                cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
                fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
                nMin: fc as i32,
                nMax: hmax,
                nPage: self.visible_cols(),
                nPos: self.left as i32,
                nTrackPos: 0,
            };
            SetScrollInfo(self.grid, SB_HORZ, &si, true);
        }
    }

    /// アクティブなセルの名前と値を数式バーに出し、ステータスに選択範囲の集計を出す。
    fn sync_formula(&mut self) {
        let (r, c) = self.cur;
        let (t, l, b, rr) = self.selection();
        let one = self.one_cell();
        let name = self.place_name();
        let text = self.bar_text(r, c);
        unsafe {
            if GetFocus() != self.name_box {
                let _ = SetWindowTextW(self.name_box, &HSTRING::from(name));
            }
            if GetFocus() != self.formula {
                set_entry(self.formula, &text);
            }
        }
        // 選択範囲の集計（Excel と同じ: 個数・数値の合計・平均）
        let cells = (b - t + 1) * (rr - l + 1) as u64;
        self.stats.clear();
        if cells > 1 && !one {
            let msg = if cells <= STATS_LIMIT {
                let (mut count, mut n, mut sum) = (0u64, 0u64, 0.0f64);
                for row in t..=b {
                    for col in l..=rr {
                        match self.sheet().get(&self.ctx, row, col).unwrap_or_default() {
                            Value::Empty => {}
                            Value::Number(x) => {
                                count += 1;
                                n += 1;
                                sum += x;
                            }
                            _ => count += 1,
                        }
                    }
                }
                if n > 0 {
                    format!(
                        "データの個数: {count}　合計: {}　平均: {}",
                        yy_numfmt::general(sum),
                        yy_numfmt::general(sum / n as f64)
                    )
                } else {
                    format!("データの個数: {count}")
                }
            } else {
                // 大きな範囲は表の列をチャンクごとに並列に集計する
                match self.sheet().totals(&self.ctx, t, l, b, rr) {
                    Ok(Some(x)) if x.numbers > 0 => format!(
                        "データの個数: {}　合計: {}　平均: {}",
                        crate::util::group_digits(x.count),
                        yy_numfmt::general(x.sum),
                        yy_numfmt::general(x.sum / x.numbers as f64)
                    ),
                    Ok(Some(x)) => {
                        format!("データの個数: {}", crate::util::group_digits(x.count))
                    }
                    _ => format!("{} セルを選択", crate::util::group_digits(cells)),
                }
            };
            self.stats = msg;
        }
        self.update_fixed_status();
    }

    /// ステータスバーの右の欄: 固定長の設定（文字コード・レコード長。アクティブなセルの列の項目の
    /// 名前・型・位置も）と、選択範囲の集計・表示の大きさ。
    fn update_fixed_status(&self) {
        let sh = self.sheet();
        let text = sh.fixed.as_ref().map(|spec| {
            let src = sh.source_row(self.cur.0);
            let mut t = if spec.is_multi() {
                let row = match yy_sheet::fixed::row_layout(&self.ctx, sh, src) {
                    yy_sheet::fixed::RowLayout::Known(l) => format!(
                        "　行のレイアウト {}（レコード長 {} バイト）",
                        l.name, l.layout.record_len
                    ),
                    yy_sheet::fixed::RowLayout::Undetermined(_) => "　レイアウト未確定の行".into(),
                    yy_sheet::fixed::RowLayout::NotMulti => String::new(),
                };
                format!(
                    "固定長 {}・マルチレイアウト {} 種・1 行 {} バイト{row}",
                    spec.codec.charset.name(),
                    spec.multi.len(),
                    spec.data_len
                )
            } else {
                format!(
                    "固定長 {}・レコード長 {} バイト",
                    spec.codec.charset.name(),
                    spec.layout.record_len
                )
            };
            if let Some((_, f)) = yy_sheet::fixed::field_for(&self.ctx, sh, src, self.cur.1) {
                t.push_str(&format!(
                    "　{}: {}（{}〜{} バイト目）",
                    f.name,
                    f.describe,
                    f.offset + 1,
                    f.offset + f.len
                ));
            }
            t
        });
        unsafe {
            let dpi = GetDpiForWindow(self.frame).max(96) as i32;
            let mut rc = RECT::default();
            let _ = GetClientRect(self.status, &mut rc);
            // 知らせ・固定長の設定・選択範囲の集計・表示の大きさ
            let zoom = rc.right - 78 * dpi / 96;
            let chars = self.stats.chars().count() as i32;
            let stats = zoom - (chars * 11 * dpi / 96).min(rc.right / 2);
            let stats = if chars > 0 {
                stats - 12 * dpi / 96
            } else {
                zoom
            };
            let fixed = match text {
                Some(_) => (stats - 560 * dpi / 96).max(rc.right / 3).min(stats),
                None => stats,
            };
            let parts = [fixed, stats, zoom, -1];
            SendMessageW(
                self.status,
                SB_SETPARTS,
                Some(WPARAM(parts.len())),
                Some(LPARAM(parts.as_ptr() as isize)),
            );
            let list = [
                text.unwrap_or_default(),
                self.stats.clone(),
                self.zoom_text(),
            ];
            for (i, t) in list.into_iter().enumerate() {
                let w = HSTRING::from(t);
                SendMessageW(
                    self.status,
                    SB_SETTEXTW,
                    Some(WPARAM(i + 1)),
                    Some(LPARAM(w.as_ptr() as isize)),
                );
            }
        }
    }

    fn refresh_tabs(&self) {
        unsafe {
            // 見出しに色のあるシートがあれば、自分で描く
            let colored = self.doc.book.sheets.iter().any(|s| s.tab.is_some());
            let style = GetWindowLongPtrW(self.tabs, GWL_STYLE);
            let draw = TCS_OWNERDRAWFIXED as isize;
            let new = if colored { style | draw } else { style & !draw };
            if new != style {
                SetWindowLongPtrW(self.tabs, GWL_STYLE, new);
                let _ = InvalidateRect(Some(self.tabs), None, true);
            }
            SendMessageW(self.tabs, TCM_DELETEALLITEMS, None, None);
            let shown = self.shown_sheets();
            for (i, s) in shown.iter().map(|n| &self.doc.book.sheets[*n]).enumerate() {
                let mut text = wide(&s.name);
                let item = TCITEMW {
                    mask: TCIF_TEXT,
                    pszText: windows::core::PWSTR(text.as_mut_ptr()),
                    ..Default::default()
                };
                SendMessageW(
                    self.tabs,
                    TCM_INSERTITEMW,
                    Some(WPARAM(i)),
                    Some(LPARAM(&item as *const _ as isize)),
                );
            }
            let mut text = wide(tabsui::PLUS);
            let item = TCITEMW {
                mask: TCIF_TEXT,
                pszText: windows::core::PWSTR(text.as_mut_ptr()),
                ..Default::default()
            };
            SendMessageW(
                self.tabs,
                TCM_INSERTITEMW,
                Some(WPARAM(shown.len())),
                Some(LPARAM(&item as *const _ as isize)),
            );
            self.show_tab();
        }
    }

    /// 子ウィンドウを並べる。
    fn layout(&mut self) {
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(self.frame, &mut rc);
            SendMessageW(self.status, WM_SIZE, None, None);
            let mut src = RECT::default();
            let _ = GetWindowRect(self.status, &mut src);
            let status_h = src.bottom - src.top;
            let dpi = GetDpiForWindow(self.frame).max(96) as i32;
            let bar_h = 26 * dpi / 96;
            let tabs_h = 26 * dpi / 96;
            let name_w = 90 * dpi / 96;
            let h = rc.bottom - status_h;
            // 上にツールバー、左にワークスペースのサイドバー
            let y = self.bar.layout(rc.right);
            let side = if self.sidebar.visible {
                (workspace::SIDEBAR_WIDTH * dpi / 96).min(rc.right / 2)
            } else {
                0
            };
            let x = if side > 0 { side + 4 * dpi / 96 } else { 0 };
            let _ = ShowWindow(self.sidebar.tree, if side > 0 { SW_SHOW } else { SW_HIDE });
            if side > 0 {
                let _ = MoveWindow(self.sidebar.tree, 0, y, side, (h - y).max(0), true);
            }
            let w = (rc.right - x).max(1);
            let _ = MoveWindow(self.name_box, x + 2, y + 2, name_w, bar_h - 4, true);
            let _ = MoveWindow(
                self.formula,
                x + name_w + 6,
                y + 2,
                w - name_w - 8,
                bar_h - 4,
                true,
            );
            let top = y + bar_h;
            let grid_h = (h - top - tabs_h).max(1);
            self.gutter = self.gutter();
            let (gw, gh) = (
                self.painter.to_px(self.gutter.0).min(w / 2),
                self.painter.to_px(self.gutter.1).min(grid_h / 2),
            );
            let places = [
                (gw, x, top + gh, gw, grid_h - gh),
                (gh, x + gw, top, w - gw, gh),
            ];
            for (h, (size, x, y, w, high)) in self.outline.into_iter().zip(places) {
                let _ = ShowWindow(h, if size > 0 { SW_SHOWNA } else { SW_HIDE });
                if size > 0 {
                    let _ = MoveWindow(h, x, y, w, high, true);
                }
            }
            let _ = MoveWindow(self.grid, x + gw, top + gh, w - gw, grid_h - gh, true);
            let _ = MoveWindow(self.tabs, x, top + grid_h, w, tabs_h, true);
        }
        self.update_fixed_status();
        // MoveWindow は格子の WM_SIZE をその場で送るが、そのとき状態は借りられていて受け取れないので、
        // ここで大きさを読み直す
        self.sync_grid_size();
    }

    /// 格子の大きさ（クライアント領域）を読み直す。変わっていれば描画先と配置を合わせる。
    fn sync_grid_size(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.grid, &mut rc);
        }
        let size = (rc.right - rc.left, rc.bottom - rc.top);
        if size != self.size_px {
            self.size_px = size;
            self.painter
                .resize_target(size.0.max(1) as u32, size.1.max(1) as u32);
            self.compute_layout();
            self.update_scrollbars();
            self.invalidate();
        }
    }

    /// 横へ `by` 列動かす（非表示の列は数えない）。
    fn scroll_cols(&mut self, by: i32) {
        for _ in 0..by.unsigned_abs() {
            let to = if by > 0 {
                self.next_col(self.left + 1)
            } else {
                self.left.checked_sub(1).and_then(|c| self.prev_col(c))
            };
            self.left = to.unwrap_or(self.left).max(self.frozen().1);
        }
        self.update_scrollbars();
        self.place_editor();
        self.invalidate();
    }

    // ---- 移動・選択 --------------------------------------------------------------------

    /// `from` から `to` までを選ぶ（アクティブなセルは `from`）。
    fn select(&mut self, from: (u64, u32), to: (u64, u32)) {
        self.cur = from;
        self.anchor = from;
        self.end = to;
        self.lane = from;
        self.whole = (false, false);
        self.tab_from = None;
    }

    fn here(&self) -> Place {
        Place {
            top: self.top,
            left: self.left,
            cur: self.cur,
            anchor: self.anchor,
            end: self.end,
            whole: self.whole,
        }
    }

    fn go_place(&mut self, p: Place) {
        self.top = p.top;
        self.left = p.left;
        self.cur = p.cur;
        self.anchor = p.anchor;
        self.end = p.end;
        self.whole = p.whole;
        self.lane = p.cur;
        self.tab_from = None;
    }

    /// 選んでいるのは 1 つのセル（結合したセルを含む）か。
    fn one_cell(&self) -> bool {
        let (r, c) = self.cur;
        self.covering((r, c, r, c)) == self.selection()
    }

    /// Enter・Tab での移動。範囲を選んでいれば、その中を回る（Excel と同じ）。
    fn advance(&mut self, dr: i64, dc: i64) {
        if self.one_cell() {
            if (dr, dc) == (0, 1) && self.table_tab() {
                return;
            }
            let tab = self.tab_from;
            let keep = (dc != 0).then(|| tab.unwrap_or(self.cur.1));
            let (r, c) = self.step(dr, dc);
            // Tab で右へ進んだあとの Enter は、始めの列の次の行へ
            let c = tab.filter(|_| dr > 0).unwrap_or(c);
            self.move_to(r, c, false);
            self.tab_from = keep;
            return;
        }
        let (t, l, b, r) = self.selection();
        let (mut row, mut col) = self.cur;
        for _ in 0..100_000 {
            if dc != 0 {
                (row, col) = match (dc > 0, col == if dc > 0 { r } else { l }) {
                    (true, false) => (row, col + 1),
                    (false, false) => (row, col - 1),
                    (true, true) => (if row == b { t } else { row + 1 }, l),
                    (false, true) => (if row == t { b } else { row - 1 }, r),
                };
            } else {
                (row, col) = match (dr > 0, row == if dr > 0 { b } else { t }) {
                    (true, false) => (row + 1, col),
                    (false, false) => (row - 1, col),
                    (true, true) => (t, if col == r { l } else { col + 1 }),
                    (false, true) => (b, if col == l { r } else { col - 1 }),
                };
            }
            let s = self.sheet();
            if !s.row_hidden(s.source_row(row))
                && !s.col_hidden(col)
                && self.anchor_of((row, col)) == (row, col)
            {
                break;
            }
        }
        self.cur = (row, col);
        self.lane = self.cur;
        self.ensure_visible(self.cur);
        self.update_scrollbars();
        self.sync_formula();
        self.invalidate();
    }

    fn ensure_visible(&mut self, (r, c): (u64, u32)) {
        let vr = self.visible_rows();
        let (fr, fc) = self.frozen();
        if r < fr {
            // 固定した枠の中は、いつも見えている
        } else if r < self.top {
            self.top = r;
        } else if r >= self.top + vr {
            // r が一番下に来るように、上へたどって入るだけ入れる
            let high = self.painter.to_dip(self.size_px.1) - self.painter.row_h;
            let avail = high - self.frozen_size().1;
            let mut top = r;
            let mut y = self.row_dip(r);
            while top > 0 && top > self.top {
                let rh = self.row_dip(top - 1);
                if y + rh > avail {
                    break;
                }
                y += rh;
                top -= 1;
            }
            self.top = top;
        }
        if c < fc {
        } else if c < self.left {
            self.left = c;
        } else {
            while c >= self.left + self.visible_cols() && self.left < c {
                self.left += 1;
            }
        }
    }

    fn move_to(&mut self, r: u64, c: u32, extend: bool) {
        self.lane = (r, c.min(16_383));
        self.end = self.anchor_of(self.lane);
        if !extend {
            self.cur = self.end;
            self.whole = (false, false);
        }
        self.anchor = self.cur;
        self.tab_from = None;
        self.ensure_visible(self.end);
        self.update_scrollbars();
        self.sync_formula();
        self.invalidate();
    }

    /// Ctrl+矢印: データの端へ（値のあるセルの並びの端、なければ次の値のあるセル・端）。
    fn edge(&self, from: (u64, u32), dr: i64, dc: i64) -> (u64, u32) {
        let (rows, cols) = self.sheet().extent();
        let (mut r, mut c) = (from.0 as i64, i64::from(from.1));
        let max_r = rows.max(1) as i64 - 1;
        let max_c = cols.max(1) as i64 - 1;
        let filled = |r: i64, c: i64| {
            r >= 0
                && c >= 0
                && !self
                    .sheet()
                    .get(&self.ctx, r as u64, c as u32)
                    .unwrap_or_default()
                    .is_empty()
        };
        // 上限（値を順に調べる数）。大きな表では端へ飛ぶ
        let mut budget = 100_000;
        let here = filled(r, c);
        let next = filled(r + dr, c + dc);
        if here && next {
            while filled(r + dr, c + dc) && budget > 0 {
                r += dr;
                c += dc;
                budget -= 1;
            }
        } else {
            loop {
                r += dr;
                c += dc;
                budget -= 1;
                if r < 0 || c < 0 || r > max_r || c > max_c || budget == 0 {
                    break;
                }
                if filled(r, c) {
                    break;
                }
            }
        }
        if budget == 0 && dr > 0 {
            r = max_r;
        }
        if budget == 0 && dc > 0 {
            c = max_c;
        }
        let (r, c) = (
            r.clamp(0, max_r.max(from.0 as i64)) as u64,
            c.clamp(0, 16_383) as u32,
        );
        // 隠れている行・列には止まらない
        let s = self.sheet();
        (
            if s.row_hidden(s.source_row(r)) {
                self.prev_row(r).unwrap_or_else(|| self.next_row(r))
            } else {
                r
            },
            self.prev_col(c).or_else(|| self.next_col(c)).unwrap_or(c),
        )
    }

    // ---- 編集 ----------------------------------------------------------------------------

    fn cell_rect_px(&self, row: u64, col: u32) -> Option<RECT> {
        let &(_, x, mut w) = self.cols.iter().find(|c| c.0 == col)?;
        let &(_, y, mut h) = self.rows.iter().find(|r| r.0 == row)?;
        if let Some(m) = self.merged(row, col) {
            w = self.cols_width(col, m.right.saturating_add(1));
            h = self.rows_height(row, m.bottom.saturating_add(1));
        }
        let p = &self.painter;
        Some(RECT {
            left: p.to_px(self.header_w + x),
            top: p.to_px(p.row_h + y),
            right: p.to_px(self.header_w + x + w),
            bottom: p.to_px(p.row_h + y + h),
        })
    }

    fn begin_edit(&mut self, initial: Option<&str>) {
        if self.chart_sheet() {
            return;
        }
        let (r, c) = self.cur;
        if self.editor.is_none() && self.locked((r, c, r, c)) {
            return;
        }
        if self.editor.is_some() {
            return;
        }
        self.ensure_visible(self.cur);
        self.compute_layout();
        let (r, c) = self.cur;
        let Some(rc) = self.cell_rect_px(r, c) else {
            return;
        };
        let enter_mode = initial.is_some();
        let text = match initial {
            Some(t) => t.to_owned(),
            None => self.cell_edit_text(r, c),
        };
        let text = to_entry(&text);
        unsafe {
            // セルの書式のフォントで入力する
            let (face, pt, bold, italic) = self.cell_font(r, c);
            let size = pt * self.painter.size_pt() / 11.0;
            let font_h = -((size * self.painter.dpi() / 72.0).round() as i32);
            let face = match (face.is_empty(), self.config.sheet.font_family.is_empty()) {
                (false, _) => face,
                (_, true) => "Yu Gothic UI".to_owned(),
                _ => self.config.sheet.font_family.clone(),
            };
            let font = CreateFontW(
                font_h,
                0,
                0,
                0,
                if bold { 700 } else { 400 },
                u32::from(italic),
                0,
                0,
                windows::Win32::Graphics::Gdi::DEFAULT_CHARSET,
                windows::Win32::Graphics::Gdi::OUT_DEFAULT_PRECIS,
                windows::Win32::Graphics::Gdi::CLIP_DEFAULT_PRECIS,
                windows::Win32::Graphics::Gdi::CLEARTYPE_QUALITY,
                0,
                &HSTRING::from(face),
            );
            let instance: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
            let Ok(h) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                &HSTRING::from(text.as_str()),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_BORDER
                    | WINDOW_STYLE((ES_AUTOHSCROLL | ES_AUTOVSCROLL | ES_MULTILINE) as u32),
                rc.left,
                rc.top,
                (rc.right - rc.left).max(60),
                rc.bottom - rc.top,
                Some(self.grid),
                None,
                Some(instance),
                None,
            ) else {
                let _ = DeleteObject(HGDIOBJ(font.0));
                return;
            };
            SendMessageW(
                h,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
            let n = text.encode_utf16().count();
            SendMessageW(h, EM_SETSEL, Some(WPARAM(n)), Some(LPARAM(n as isize)));
            let _ = SetFocus(Some(h));
            self.editor = Some(Editor {
                hwnd: h,
                font,
                cell: (r, c),
                enter_mode,
                rich: None,
            });
        }
        if initial.is_none() {
            self.rich_open();
        }
        self.fit_editor();
        self.invalidate();
        self.refresh_assist();
    }

    /// 編集の欄の、入力した行がすべて入る高さ。
    fn editor_height(&self, h: HWND) -> i32 {
        let Some(ed) = self.editor.as_ref().filter(|e| e.hwnd == h) else {
            return 0;
        };
        unsafe {
            let lines = SendMessageW(h, EM_GETLINECOUNT, None, None).0.max(1) as i32;
            if lines == 1 {
                return 0;
            }
            let dc = GetDC(Some(h));
            let old = SelectObject(dc, HGDIOBJ(ed.font.0));
            let mut m = TEXTMETRICW::default();
            let _ = GetTextMetricsW(dc, &mut m);
            SelectObject(dc, old);
            ReleaseDC(Some(h), dc);
            lines * m.tmHeight + 6
        }
    }

    /// 入力した行が増えたら、編集の欄を下へ広げる。
    fn fit_editor(&self) {
        let Some(h) = self.editor.as_ref().map(|e| e.hwnd) else {
            return;
        };
        let need = self.editor_height(h);
        unsafe {
            let mut rc = RECT::default();
            let _ = GetWindowRect(h, &mut rc);
            if rc.bottom - rc.top < need {
                let _ = SetWindowPos(
                    h,
                    None,
                    0,
                    0,
                    rc.right - rc.left,
                    need,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                // 改行で送られた分を戻す
                SendMessageW(h, EM_LINESCROLL, Some(WPARAM(0)), Some(LPARAM(-1000)));
            }
        }
    }

    fn close_editor(&mut self) -> Option<String> {
        let ed = self.editor.take()?;
        let text = entry_text(ed.hwnd);
        self.entry_reset();
        unsafe {
            let _ = DestroyWindow(ed.hwnd);
            let _ = DeleteObject(HGDIOBJ(ed.font.0));
            let _ = SetFocus(Some(self.grid));
        }
        self.invalidate();
        Some(text)
    }

    /// 数式バーをクリックした: セルの編集を数式バーへ移す（内容は映してある。確定しない）。
    fn move_edit_to_formula_bar(&mut self) {
        let Some(ed) = self.editor.take() else {
            return;
        };
        let text = entry_text(ed.hwnd);
        self.point = None;
        unsafe {
            let _ = DestroyWindow(ed.hwnd);
            let _ = DeleteObject(HGDIOBJ(ed.font.0));
            if entry_text(self.formula) != text {
                set_entry(self.formula, &text);
            }
        }
        self.invalidate();
    }

    /// 数式バーで入力していれば確定する（格子をクリックしたとき。Excel と同じ）。
    fn commit_formula_bar(&mut self) {
        if unsafe { GetFocus() } != self.formula {
            return;
        }
        let text = entry_text(self.formula);
        self.entry_reset();
        let (r, c) = self.cur;
        if text != self.bar_text(r, c) {
            self.set_cell(r, c, &text);
        }
    }

    /// 編集を確定する（`false` なら取り消す）。
    /// 入力が受け付けられなかったら `false`。
    fn end_edit(&mut self, commit: bool) -> bool {
        self.shape_text_end();
        let cell = self.editor.as_ref().map(|e| e.cell);
        let base = |e: &Editor| Some(richui::read_runs(e.hwnd, e.rich.as_deref()?));
        let runs = self.editor.as_ref().filter(|_| commit).and_then(base);
        let Some(text) = self.close_editor() else {
            return true;
        };
        if commit && let Some((r, c)) = cell {
            let ok = self.set_cell(r, c, &text);
            if let Some(runs) = runs.filter(|_| ok) {
                self.rich_commit((r, c), runs);
            }
            ok
        } else {
            // 数式バーに映していた入力を戻す
            self.sync_formula();
            true
        }
    }

    /// 確定して移動するキー（Enter・Tab・矢印）: 受け付けられなければ、入力した文字列で編集を
    /// 続ける（式の誤り・型に合わない値を直せるように）。受け付けられたら `true`。
    fn commit_or_reopen(&mut self) -> bool {
        let Some(ed) = self.editor.as_ref() else {
            return true;
        };
        let (text, cell) = (window_text(ed.hwnd), ed.cell);
        if self.end_edit(true) {
            return true;
        }
        self.select(cell, cell);
        self.begin_edit(Some(&text));
        if let Some(e) = self.editor.as_mut() {
            e.enter_mode = false;
        }
        false
    }

    /// 編集のときに見せる文字列（式なら式）。
    fn cell_edit_text(&self, r: u64, c: u32) -> String {
        if let Some(f) = self.sheet().formula_at(r, c) {
            return f.text.to_string();
        }
        let v = self.sheet().get(&self.ctx, r, c).unwrap_or_default();
        let text = edit_text(&v, self.format_of(r, c).as_deref(), self.sys());
        // 英数字の埋め草（COBOL の空白）は編集では見せない（確定すると埋め直す）
        match yy_sheet::fixed::field_at(&self.ctx, self.sheet(), r, c) {
            Some((spec, f)) if !f.kind.is_numeric() => spec.codec.unpad(f, &text).to_string(),
            _ => text,
        }
    }

    /// セルに入力する（式・値）。式の誤り・固定長の項目の型に合わない値なら知らせて、入れずに
    /// `false` を返す。
    fn set_cell(&mut self, r: u64, c: u32, text: &str) -> bool {
        if self.locked((r, c, r, c)) {
            self.sync_formula();
            return true;
        }
        if let Some(done) = self.reject(r, c, text) {
            return done;
        }
        let at = (self.sheet().source_row(r), c);
        let runs = self.sheet().rich.get(&at).cloned();
        let sheet = self.sheet;
        let res = if is_formula(text) {
            let mut bad = None;
            let res = self.doc.edit(|b, ctx| {
                let s = &mut b.sheets[sheet];
                s.set_formula(ctx, r, c, text).map_err(|e| {
                    bad = Some(e.clone());
                    std::io::Error::other(e)
                })?;
                // 日付・時刻を返す式には、表示形式がなければ付ける（Excel と同じ）
                if let Some(f) = formula_format(text)
                    && s.fixed.is_none()
                    && s.format_at(r, c).is_none()
                {
                    let r = s.source_row(r);
                    s.styles.set(
                        yy_sheet::style::Rect::new(r, c, r, c),
                        yy_sheet::style::Style {
                            num_fmt: Some(f.into()),
                            ..Default::default()
                        },
                    );
                }
                Ok(())
            });
            if let Some(e) = bad {
                error_box(self.frame, &format!("式に誤りがあります。\n{e}"));
                self.after_edit();
                return false;
            }
            res
        } else if is_layout_cell(self.sheet(), r, c) {
            // マルチレイアウトの行のレイアウト（行のバイト列をそのレイアウトで読み直す）
            let mut bad = None;
            let res = self.doc.edit(|b, ctx| {
                yy_sheet::fixed::set_row_layout(ctx, &mut b.sheets[sheet], r, text).map_err(|e| {
                    bad = Some(e.clone());
                    std::io::Error::other(e)
                })
            });
            if let Some(e) = bad {
                error_box(
                    self.frame,
                    &format!("行のレイアウトを指定できませんでした。\n{e}"),
                );
                self.after_edit();
                return false;
            }
            res
        } else {
            let v = match yy_sheet::fixed::field_at(&self.ctx, self.sheet(), r, c) {
                Some((spec, f)) => match yy_sheet::fixed::entry_value(spec, f, text) {
                    Ok(v) => v,
                    Err(e) => {
                        error_box(self.frame, &type_mismatch(f, &e));
                        self.after_edit();
                        return false;
                    }
                },
                None => parse_entry(text, self.sys()),
            };
            self.doc.edit(|b, ctx| b.sheets[sheet].set(ctx, r, c, v))
        };
        let ok = res.is_ok();
        if let Err(e) = res {
            error_box(self.frame, &format!("入力できませんでした: {e}"));
        } else if text.contains('\n') && !is_formula(text) && self.sheet().fixed.is_none() {
            // セルの中で改行したら、折り返して全体を表示する（Excel と同じ）
            let src = self.sheet().source_row(r);
            let done = self.doc.edit(|b, _| {
                b.sheets[sheet].styles.set(
                    yy_sheet::style::Rect::new(src, c, src, c),
                    yy_sheet::style::Style {
                        more: yy_sheet::style::More {
                            wrap: Some(true),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                );
                Ok(())
            });
            if done.is_ok() {
                self.doc.join_last();
            }
            self.set_row_lines(&[r], |a, r| a.fit_lines(r).max(a.sheet().row_lines(r)));
        }
        // 文字を直しても、変えていない所の書式は残す（Excel と同じ）
        if ok && let Some(x) = runs.and_then(|x| richui::follow(&x, text)) {
            self.rich_commit((r, c), x.runs);
        }
        if ok && !text.is_empty() {
            let src = self.sheet().source_row(r);
            let at = yy_sheet::style::Rect::new(src, c, src, c);
            self.table_follow(at, is_formula(text));
        }
        self.after_edit();
        ok
    }

    fn after_edit(&mut self) {
        if self.doc.recalc_pending {
            unsafe {
                let _ = PostMessageW(Some(self.frame), WM_APP_RECALC, WPARAM(0), LPARAM(0));
            }
        }
        self.update_title();
        self.update_scrollbars();
        self.sync_formula();
        self.invalidate();
    }

    fn clear_selection(&mut self) {
        let (t, l, b, r) = self.selection();
        if self.locked((t, l, b, r)) {
            return;
        }
        let cells = (b - t + 1) * (r - l + 1) as u64;
        if cells > CLIP_LIMIT {
            error_box(
                self.frame,
                &format!(
                    "一度に消せるのは {} セルまでです。",
                    crate::util::group_digits(CLIP_LIMIT)
                ),
            );
            return;
        }
        let sheet = self.sheet;
        let res = self.doc.edit(|bk, ctx| {
            let s = &mut bk.sheets[sheet];
            let (rows, cols) = s.extent();
            if t >= rows || l >= cols {
                return Ok(());
            }
            s.clear_cells(ctx, (t, l, b.min(rows - 1), r.min(cols - 1)))
        });
        if let Err(e) = res {
            error_box(self.frame, &format!("消せませんでした: {e}"));
        }
        self.after_edit();
    }

    fn copy(&self) -> bool {
        let (t, l, b, r) = self.selection();
        let cells = (b - t + 1) * (r - l + 1) as u64;
        if cells > CLIP_LIMIT {
            error_box(
                self.frame,
                &format!(
                    "コピーできるのは {} セルまでです。大きな範囲は CSV に書き出してください。",
                    crate::util::group_digits(CLIP_LIMIT)
                ),
            );
            return false;
        }
        let sys = self.sys();
        let mut out = String::new();
        for row in t..=b {
            for col in l..=r {
                if col > l {
                    out.push('\t');
                }
                let v = self.sheet().get(&self.ctx, row, col).unwrap_or_default();
                let s = match (&v, self.format_of(row, col)) {
                    (Value::Number(n), Some(f)) => yy_numfmt::format_number(&f, *n, sys),
                    _ => v.general_text(),
                };
                if s.contains(['\t', '\n', '"']) {
                    out.push('"');
                    out.push_str(&s.replace('"', "\"\""));
                    out.push('"');
                } else {
                    out.push_str(&s);
                }
            }
            out.push_str("\r\n");
        }
        crate::clipboard::set_text(self.frame, &out, false)
    }

    /// クリップボードの表を貼り付ける（`transpose` なら行と列を入れ替えて）。
    fn paste(&mut self, text: &str, transpose: bool) {
        let rows: Vec<Vec<Option<String>>> = if transpose {
            transpose_rows(parse_tsv(text))
        } else {
            parse_tsv(text)
                .into_iter()
                .map(|r| r.into_iter().map(Some).collect())
                .collect()
        };
        let cells: u64 = rows.iter().map(|r| r.len() as u64).sum();
        if cells > CLIP_LIMIT {
            error_box(
                self.frame,
                &format!(
                    "貼り付けられるのは {} セルまでです。",
                    crate::util::group_digits(CLIP_LIMIT)
                ),
            );
            return;
        }
        let (r0, c0) = (self.selection().0, self.selection().1);
        let to = yy_sheet::style::Rect::new(
            r0,
            c0,
            r0 + rows.len().max(1) as u64 - 1,
            c0 + rows.iter().map(Vec::len).max().unwrap_or(1).max(1) as u32 - 1,
        );
        // 結合したセル 1 つへの、値 1 つの貼り付けはできる
        if (cells > 1 || self.anchor_of((r0, c0)) != (r0, c0)) && self.refuse_merged(&to) {
            return;
        }
        let sheet = self.sheet;
        let sys = self.sys();
        // 固定長の項目の型に合わない値があれば、貼り付けない
        let mut bad = None;
        let res = self.doc.edit(|b, ctx| {
            let s = &mut b.sheets[sheet];
            for (i, row) in rows.iter().enumerate() {
                for (j, v) in row.iter().enumerate() {
                    // 入れ替えで生まれた穴（元の短い行の先）はそのまま
                    let Some(v) = v else {
                        continue;
                    };
                    let (r, c) = (r0 + i as u64, c0 + j as u32);
                    // 式は式として（読めなければ文字列として）
                    if !(is_formula(v) && s.set_formula(ctx, r, c, v).is_ok()) {
                        if !is_formula(v) && is_layout_cell(s, r, c) {
                            yy_sheet::fixed::set_row_layout(ctx, s, r, v)
                                .map_err(std::io::Error::other)?;
                            continue;
                        }
                        let value = if is_formula(v) {
                            Value::text(v)
                        } else if let Some((spec, f)) = yy_sheet::fixed::field_at(ctx, s, r, c) {
                            match yy_sheet::fixed::entry_value(spec, f, v) {
                                Ok(x) => x,
                                Err(e) => {
                                    let at =
                                        format!("{}{}", yy_sheet::col_name(c), s.source_row(r) + 1);
                                    bad = Some(format!("{at}: {}", type_mismatch(f, &e)));
                                    return Err(std::io::Error::other("type"));
                                }
                            }
                        } else {
                            parse_entry(v, sys)
                        };
                        s.set(ctx, r, c, value)?;
                    }
                }
            }
            Ok(())
        });
        if let Some(m) = bad {
            error_box(self.frame, &format!("貼り付けませんでした。\n{m}"));
            return;
        }
        if let Err(e) = res {
            error_box(self.frame, &format!("貼り付けられませんでした: {e}"));
        }
        let h = rows.len().max(1) as u64;
        let w = rows.iter().map(Vec::len).max().unwrap_or(1).max(1) as u32;
        self.select((r0, c0), (r0 + h - 1, c0 + w - 1));
        self.after_edit();
    }

    /// 選択範囲の 1 行目を下へコピーする（式は相対参照をずらし、行が多ければ共有式にする）。
    fn fill_down(&mut self) {
        self.end_edit(true);
        let (t, l, b, r) = self.selection();
        if b <= t {
            return;
        }
        if self.sheet().view.rows.is_some() {
            info_box(
                self.frame,
                "絞り込み・並べ替えの表示中は下へコピーできません。解除してから行ってください。",
            );
            return;
        }
        if self.refuse_merged(&yy_sheet::style::Rect::new(t, l, b, r)) {
            return;
        }
        // 値のコピーはセルごとに書くので、数を抑える
        let values = (l..=r)
            .filter(|&c| self.sheet().formula_at(t, c).is_none())
            .count() as u64;
        if values * (b - t) > CLIP_LIMIT {
            error_box(
                self.frame,
                &format!(
                    "値を一度に下へコピーできるのは {} セルまでです（式は何行でも共有式にできます）。",
                    crate::util::group_digits(CLIP_LIMIT)
                ),
            );
            return;
        }
        let sheet = self.sheet;
        let res = self.doc.edit(|bk, ctx| {
            bk.sheets[sheet]
                .fill_down(ctx, t, b, l, r)
                .map_err(std::io::Error::other)
        });
        if let Err(e) = res {
            error_box(self.frame, &format!("下へコピーできませんでした: {e}"));
        }
        self.after_edit();
    }

    /// 選択範囲の左端の列を右へコピーする。
    fn fill_right(&mut self) {
        self.end_edit(true);
        let (t, l, b, r) = self.selection();
        if r <= l {
            return;
        }
        if self.sheet().view.rows.is_some() || self.sheet().fixed.is_some() {
            info_box(
                self.frame,
                "絞り込み・並べ替えの表示中と、固定長のシートでは右へコピーできません。",
            );
            return;
        }
        if (b - t + 1) * u64::from(r - l) > CLIP_LIMIT
            || self.refuse_merged(&yy_sheet::style::Rect::new(t, l, b, r))
        {
            return;
        }
        let (sheet, from) = (self.sheet, self.sheet().clone());
        let res = self.doc.edit(|bk, ctx| {
            let all = yy_sheet::paste::What::All;
            bk.paste(ctx, &from, (t, l, b, l), sheet, (t, l + 1, b, r), all)
        });
        if let Err(e) = res {
            error_box(self.frame, &format!("右へコピーできませんでした: {e}"));
        }
        self.after_edit();
    }

    fn insert_or_delete(&mut self, id: u16) {
        if matches!(id, ID_INSERT_ROWS | ID_DELETE_ROWS) && self.sheet().view.rows.is_some() {
            info_box(
                self.frame,
                "絞り込み・並べ替えの表示中は行を挿入・削除できません。\n\
                 解除するか、並べ替えを確定してから行ってください。",
            );
            return;
        }
        let (t, l, b, r) = self.selection();
        let sheet = self.sheet;
        let edit = match id {
            ID_INSERT_ROWS => yy_formula::Edit::InsertRows(t, b - t + 1),
            ID_DELETE_ROWS => yy_formula::Edit::DeleteRows(t, b - t + 1),
            ID_INSERT_COLS => yy_formula::Edit::InsertCols(l, r - l + 1),
            _ => yy_formula::Edit::DeleteCols(l, r - l + 1),
        };
        let res = self.doc.edit(|bk, ctx| bk.edit_rows_cols(ctx, sheet, edit));
        if let Err(e) = res {
            error_box(self.frame, &format!("できませんでした: {e}"));
        }
        self.after_edit();
    }

    fn zoom(&mut self, pt: Option<f32>) {
        let size = match pt {
            Some(d) => self.painter.size_pt() + d,
            None => self.config.sheet.font_size,
        };
        self.shape_text_end();
        let _ = self.painter.set_size(size);
        self.compute_layout();
        self.update_scrollbars();
        self.invalidate();
    }

    /// 取り込んだ固定長ファイルのシートを置く。`add` なら今の文書に新しいシート（名前はファイル名から）として
    /// 足し、そうでなければ文書を置き換える。レイアウトはシートが持つので、シートごとに違ってよい。
    fn place_fixed_sheet(&mut self, mut sheet: yy_sheet::Sheet, path: &Path, add: bool) {
        if !add {
            let mut doc = Document::with_book(
                self.ctx.clone(),
                Workbook {
                    sheets: vec![sheet],
                    date_system: DateSystem::D1900,
                    ..Workbook::default()
                },
            );
            doc.path = Some(path.to_owned());
            self.set_document(doc, Origin::Fixed);
            return;
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "固定長".into());
        let sheets = &self.doc.book.sheets;
        let taken = |n: &str| sheets.iter().any(|x| yy_formula::eq_text(&x.name, n));
        let name = std::iter::once(stem.clone())
            .chain((2..).map(|i| format!("{stem} ({i})")))
            .find(|n| !taken(n))
            .unwrap_or(stem);
        sheet.name = Arc::from(name.as_str());
        let _ = self.doc.edit(|b, _| {
            b.sheets.push(sheet);
            Ok(())
        });
        let last = self.doc.book.sheets.len() - 1;
        self.fixed_paths.insert(last, path.to_owned());
        self.refresh_tabs();
        self.switch_sheet(last);
        self.refresh_tabs();
        self.update_title();
    }

    fn switch_sheet(&mut self, i: usize) {
        if i >= self.doc.book.sheets.len() {
            return;
        }
        self.commit_formula_bar();
        self.end_edit(true);
        let (name, here) = (self.sheet().name.clone(), self.here());
        self.places.insert(name, here);
        self.sheet = i;
        self.charts.selected.clear();
        self.charts.draft = None;
        let place = self.places.get(&self.sheet().name).copied();
        self.go_place(place.unwrap_or_default());
        self.update_scrollbars();
        self.sync_formula();
        self.invalidate();
    }

    fn set_document(&mut self, doc: Document, origin: Origin) {
        self.fixed_paths.clear();
        if let (Origin::Fixed, Some(p)) = (&origin, &doc.path) {
            self.fixed_paths.insert(0, p.clone());
        }
        self.shape_text_end();
        let clip = self.clip_kept();
        self.charts = Default::default();
        self.charts.clip = clip;
        self.forget_looks();
        self.doc = doc;
        self.document_id = self.document_id.wrapping_add(1);
        self.doc.defer_recalc = true;
        self.origin = origin;
        // 前の文書のために取り寄せた写しを片付ける（状態を借りたままなので後で）
        unsafe {
            let _ = PostMessageW(Some(self.frame), WM_APP_FORGET, WPARAM(0), LPARAM(0));
        }
        self.sheet = self.shown_sheets()[0];
        self.folds.clear();
        self.opened.clear();
        self.places.clear();
        self.go_place(Place::default());
        self.clip = None;
        self.refresh_tabs();
        self.update_title();
        self.update_scrollbars();
        self.sync_formula();
        self.invalidate();
    }

    // ---- マウス ----------------------------------------------------------------------------

    /// 位置（ピクセル）のセル。見出しの上なら行・列は `None`。
    fn hit(&self, x: i32, y: i32) -> (Option<u64>, Option<u32>) {
        let xd = self.painter.to_dip(x) - self.header_w;
        let yd = self.painter.to_dip(y) - self.painter.row_h;
        let col = if xd < 0.0 {
            None
        } else {
            self.cols
                .iter()
                .find(|c| xd >= c.1 && xd < c.1 + c.2)
                .map(|c| c.0)
        };
        let row = if yd < 0.0 {
            None
        } else {
            Some(
                self.rows
                    .iter()
                    .find(|r| yd >= r.1 && yd < r.1 + r.2)
                    .or(self.rows.last())
                    .map_or(self.top, |r| r.0),
            )
        };
        (row, col)
    }

    /// 行見出しの境目（行の高さを変える）にあるか。行の下端の近くなら、その行。
    fn row_border(&self, x: i32, y: i32) -> Option<u64> {
        if self.painter.to_dip(x) > self.header_w {
            return None;
        }
        let yd = self.painter.to_dip(y) - self.painter.row_h;
        if yd < 0.0 {
            return None;
        }
        self.rows
            .iter()
            .find(|r| (yd - (r.1 + r.2)).abs() <= 3.0)
            .map(|r| r.0)
    }

    /// 見えている列のうち、見出しに絞り込みのボタンを出す列（表の列）。
    fn header_buttons(&self) -> Vec<(u32, ButtonState)> {
        let s = self.sheet();
        let n = s.table.cols();
        self.cols
            .iter()
            .filter(|c| c.0 < n)
            .map(|c| {
                (
                    c.0,
                    ButtonState {
                        filtered: s.view.filter_of(c.0).is_some(),
                        sorted: s.view.sort.iter().find(|k| k.col == c.0).map(|k| k.desc),
                    },
                )
            })
            .collect()
    }

    /// 列見出しの絞り込みのボタンの上か（列を返す）。
    fn header_button_at(&self, x: i32, y: i32) -> Option<u32> {
        let yd = self.painter.to_dip(y);
        if yd > self.painter.row_h {
            return None;
        }
        let xd = self.painter.to_dip(x) - self.header_w;
        let bw = self.painter.button_w();
        let n = self.sheet().table.cols();
        self.cols
            .iter()
            .find(|c| {
                c.0 < n && c.2 > bw * 2.0 && xd >= c.1 + c.2 - bw - 2.0 && xd < c.1 + c.2 - 2.0
            })
            .map(|c| c.0)
    }

    /// 列見出しの境目（列の幅を変える）にあるか。
    fn col_border(&self, x: i32, y: i32) -> Option<u32> {
        if self.painter.to_dip(y) > self.painter.row_h {
            return None;
        }
        let xd = self.painter.to_dip(x) - self.header_w;
        self.cols
            .iter()
            .find(|c| (xd - (c.1 + c.2)).abs() <= 3.0)
            .map(|c| c.0)
    }
}

fn window_text(h: HWND) -> String {
    unsafe {
        let n = GetWindowTextLengthW(h).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(h, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..got])
    }
}

/// タブ区切り（Excel のクリップボードの形。引用符で囲んだ値の中の改行・タブ・`""`）を読む。
/// 表の行と列を入れ替える（短い行の先は `None`。そこには貼り付けない）。
fn transpose_rows(rows: Vec<Vec<String>>) -> Vec<Vec<Option<String>>> {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut out: Vec<Vec<Option<String>>> = vec![vec![None; rows.len()]; width];
    for (i, row) in rows.into_iter().enumerate() {
        for (j, v) in row.into_iter().enumerate() {
            out[j][i] = Some(v);
        }
    }
    // 各行の最後の値より後ろの穴は要らない
    for r in &mut out {
        while matches!(r.last(), Some(None)) {
            r.pop();
        }
    }
    out
}

pub(crate) fn parse_tsv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    let mut at_start = true;
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                cur.push(c);
            }
            continue;
        }
        match c {
            '"' if at_start => {
                quoted = true;
                at_start = false;
            }
            '\t' => {
                row.push(std::mem::take(&mut cur));
                at_start = true;
            }
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut cur));
                rows.push(std::mem::take(&mut row));
                at_start = true;
            }
            _ => {
                cur.push(c);
                at_start = false;
            }
        }
    }
    if !cur.is_empty() || !row.is_empty() {
        row.push(cur);
        rows.push(row);
    }
    rows
}

// ---- ファイル --------------------------------------------------------------------------

fn file_dialog_result(item: windows::Win32::UI::Shell::IShellItem) -> Option<PathBuf> {
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        path.map(PathBuf::from)
    }
}

fn show_open(owner: HWND) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [
            COMDLG_FILTERSPEC {
                pszName: w!("yysheet・Excel・CSV・TSV (*.yys;*.xlsx;*.xlsm;*.csv;*.tsv;*.txt)"),
                pszSpec: w!("*.yys;*.xlsx;*.xlsm;*.csv;*.tsv;*.txt"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("Excel ブック (*.xlsx;*.xlsm)"),
                pszSpec: w!("*.xlsx;*.xlsm"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("固定長ファイル (*.dat;*.bin)"),
                pszSpec: w!("*.dat;*.bin"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("すべてのファイル (*.*)"),
                pszSpec: w!("*.*"),
            },
        ];
        let _ = dialog.SetFileTypes(&filters);
        dialog.Show(Some(owner)).ok()?;
        file_dialog_result(dialog.GetResult().ok()?)
    }
}

/// 保存先（`csv_only` なら CSV だけ。Excel のファイルを開いているときは `.xlsx` を初めに選ぶ）。
fn show_save(owner: HWND, current: Option<&Path>, csv_only: bool) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let yys = COMDLG_FILTERSPEC {
            pszName: w!("yysheet (*.yys)"),
            pszSpec: w!("*.yys"),
        };
        let xlsx = COMDLG_FILTERSPEC {
            pszName: w!("Excel ブック (*.xlsx)"),
            pszSpec: w!("*.xlsx"),
        };
        let csv = COMDLG_FILTERSPEC {
            pszName: w!("CSV（カンマ区切り）(*.csv)"),
            pszSpec: w!("*.csv"),
        };
        let tsv = COMDLG_FILTERSPEC {
            pszName: w!("TSV（タブ区切り）(*.tsv)"),
            pszSpec: w!("*.tsv"),
        };
        let any = COMDLG_FILTERSPEC {
            pszName: w!("すべてのファイル (*.*)"),
            pszSpec: w!("*.*"),
        };
        let filters: Vec<COMDLG_FILTERSPEC> = if csv_only {
            vec![csv, tsv, any]
        } else {
            vec![yys, xlsx, csv, tsv]
        };
        let _ = dialog.SetFileTypes(&filters);
        let excel = !csv_only && current.is_some_and(is_excel_path);
        let _ = dialog.SetDefaultExtension(match (csv_only, excel) {
            (true, _) => w!("csv"),
            (false, true) => w!("xlsx"),
            (false, false) => w!("yys"),
        });
        if excel {
            let _ = dialog.SetFileTypeIndex(2);
        }
        let stem = current
            .and_then(|p| p.file_stem())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Book1".into());
        let _ = dialog.SetFileName(&HSTRING::from(stem));
        dialog.Show(Some(owner)).ok()?;
        file_dialog_result(dialog.GetResult().ok()?)
    }
}

/// 先頭が `.yys` の印か（拡張子が違っても `.yys` なら開く）。
fn looks_like_yys(p: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 8];
    std::fs::File::open(p)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok()
        && &head == yys::MAGIC
}

fn is_csv_path(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "csv" | "tsv" | "txt"))
}

/// 拡張子（小文字）。
fn extension(p: &Path) -> String {
    p.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

/// Excel のファイル（保存できるのは `.xlsx` だけ）。
fn is_excel_path(p: &Path) -> bool {
    matches!(
        extension(p).as_str(),
        "xlsx" | "xlsm" | "xltx" | "xltm" | "xls" | "xlsb"
    )
}

/// 変更を捨ててよいか（保存するかを尋ねる）。
fn confirm_discard() -> bool {
    let Some((frame, dirty, name)) = with(|a| {
        (
            a.frame,
            a.doc.dirty,
            a.doc
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "無題".into()),
        )
    }) else {
        return true;
    };
    if !dirty {
        return true;
    }
    let r = unsafe {
        MessageBoxW(
            Some(frame),
            &HSTRING::from(format!("{name} への変更を保存しますか？")),
            w!("yysheet"),
            MB_YESNOCANCEL | MB_ICONQUESTION,
        )
    };
    match r {
        IDYES => save(false),
        IDNO => true,
        _ => false,
    }
}

fn new_document() {
    if !confirm_discard() {
        return;
    }
    with(|a| {
        let doc = Document::with_book(a.ctx.clone(), Workbook::default());
        a.set_document(doc, Origin::New);
    });
}

fn open_dialog() {
    if !confirm_discard() {
        return;
    }
    let Some(frame) = with(|a| a.frame) else {
        return;
    };
    if let Some(p) = show_open(frame) {
        open_path(&p);
    }
}

/// ファイルを開く（`.yys`・Excel・CSV、それ以外は固定長として）。
fn open_path(path: &Path) {
    if remotefile::remote_uri(path).is_some() {
        remotefile::open_item(path, remotefile::How::Open, false);
        return;
    }
    let Some((frame, ctx)) = with(|a| (a.frame, a.ctx.clone())) else {
        return;
    };
    if is_csv_path(path) {
        let pv = match yy_sheet::csv::preview(path) {
            Ok(p) => p,
            Err(e) => {
                error_box(
                    frame,
                    &format!("{} を開けませんでした。\n{e}", path.display()),
                );
                return;
            }
        };
        import_csv(path, pv.options);
        return;
    }
    if is_excel_path(path) && !looks_like_yys(path) {
        open_xlsx(path);
        return;
    }
    // .yys・CSV でなければ固定長ファイルとして開く（レイアウトを尋ねる）
    let is_yys = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("yys"));
    if !is_yys && !looks_like_yys(path) {
        fixedui::open_fixed_path(frame, ctx, path, false);
        return;
    }
    let p = path.to_owned();
    let ctx2 = ctx.clone();
    let r = crate::remote::wait(&set_status, move |_| yys::open(ctx2, &p));
    match r {
        Ok(doc) => {
            with(|a| a.set_document(doc, Origin::Yys));
            set_status("開きました");
            view::apply_saved();
        }
        Err(e) => error_box(
            frame,
            &format!("{} を開けませんでした。\n{e}", path.display()),
        ),
    }
}

/// Excel のファイルを開く。引き継げないものはステータスバーに出し、上書きの前にも確かめる。
fn open_xlsx(path: &Path) {
    open_locked(path, None);
}

/// パスワードを尋ねる。`again` は、前のものが違ったとき。
fn ask_password(frame: HWND, path: &Path, again: bool) -> Option<String> {
    let mut f = form::Form::new("パスワード");
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    f.note(
        &format!("「{name}」には、開くためのパスワードが付いています。"),
        2,
    );
    if again {
        f.note("パスワードが違います。大文字と小文字も区別します。", 1);
    }
    let k = f.secret("パスワード(&P):");
    f.ok("開く");
    Some(f.show(frame, &|_| Ok(()))?.text(k).to_owned())
}

fn open_locked(path: &Path, password: Option<String>) {
    let Some((frame, ctx)) = with(|a| (a.frame, a.ctx.clone())) else {
        return;
    };
    let p = path.to_owned();
    let ctx2 = ctx.clone();
    set_status(&format!("{} を開いています…（Esc で中止）", path.display()));
    let r = crate::remote::wait(&set_status, move |w| {
        yy_sheet::xlsx::open_with(&ctx2, &p, password.as_deref(), &mut |done, total| {
            w.report(format!(
                "開いています… {}%（Esc で中止）",
                done.min(total) * 100 / total.max(1)
            ));
            !w.cancelled()
        })
    });
    match r {
        Ok(l) => {
            let mut msg = "開きました".to_string();
            if l.kept > 0 {
                msg.push_str(&format!(
                    "。計算できない式 {} 個は、ファイルにあった値のままです",
                    crate::util::group_digits(l.kept)
                ));
            }
            if !l.lost.is_empty() {
                msg.push_str(&format!("。引き継がないもの: {}", l.lost.join("・")));
            }
            with(|a| {
                let mut doc = Document::with_book(ctx, l.book);
                doc.path = Some(path.to_owned());
                a.set_document(
                    doc,
                    Origin::Xlsx {
                        lost: l.lost,
                        told: Vec::new(),
                    },
                );
                a.fit_new_rows();
                a.invalidate();
            });
            set_status(&msg);
        }
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
            set_status("開くのを中止しました");
        }
        Err(e) if yy_sheet::xlsx::wants_password(&e).is_some() => {
            set_status("");
            let again = yy_sheet::xlsx::wants_password(&e) == Some(true);
            if let Some(p) = ask_password(frame, path, again) {
                open_locked(path, Some(p));
            }
        }
        Err(e) => {
            set_status("");
            error_box(
                frame,
                &format!("{} を開けませんでした。\n{e}", path.display()),
            );
        }
    }
}

/// `.xlsx` に保存する。入らないものがあれば知らせる。
fn save_xlsx(target: &Path) -> bool {
    let Some((frame, ctx, book, active)) =
        with(|a| (a.frame, a.ctx.clone(), a.doc.book.clone(), a.sheet))
    else {
        return false;
    };
    if extension(target) != "xlsx" {
        error_box(
            frame,
            "マクロ付き（.xlsm）や古い形式（.xls）には保存できません。.xlsx で保存してください。",
        );
        return false;
    }
    let t = target.to_owned();
    let r = crate::remote::wait(&set_status, move |w| {
        yy_sheet::xlsx::save(&ctx, &book, active, &t, &mut |done, total| {
            w.report(format!(
                "保存中… {}%（Esc で中止）",
                done.min(total) * 100 / total.max(1)
            ));
            !w.cancelled()
        })
    });
    let report = match r {
        Ok(r) => r,
        Err(e) => {
            if e.kind() == std::io::ErrorKind::Interrupted {
                set_status("保存を中止しました（前のファイルはそのままです）");
            } else {
                set_status("");
                error_box(
                    frame,
                    &format!("{} に保存できませんでした。\n{e}", target.display()),
                );
            }
            return false;
        }
    };
    // 前に知らせたものと同じなら繰り返さない
    let news = with(|a| {
        let known = match &a.origin {
            Origin::Xlsx { told, .. } => *told == report.lost,
            _ => false,
        };
        a.doc.path = Some(target.to_owned());
        a.doc.dirty = false;
        a.origin = Origin::Xlsx {
            lost: Vec::new(),
            told: report.lost.clone(),
        };
        a.update_title();
        !known && !report.lost.is_empty()
    }) == Some(true);
    if !remotefile::push(frame, target) {
        with(|a| {
            a.doc.dirty = true;
            a.update_title();
        });
        return false;
    }
    let remote = remotefile::uri_of(target)
        .map(|u| format!("（{u}）"))
        .unwrap_or_default();
    set_status(&format!("保存しました{remote}"));
    if news {
        info_box(
            frame,
            &format!(
                "保存しました。次のものは .xlsx には入りません（.yys で保存すると残ります）。\n\n・{}",
                report.lost.join("\n・")
            ),
        );
    }
    true
}

/// 区切り文字形式（CSV・TSV など）のファイルを、設定 `opts` で取り込んで文書にする。
fn import_csv(path: &Path, opts: CsvOptions) {
    let Some((frame, ctx)) = with(|a| (a.frame, a.ctx.clone())) else {
        return;
    };
    let p = path.to_owned();
    let label = format!("{} を取り込んでいます…（Esc で中止）", path.display());
    set_status(&label);
    let ctx2 = ctx.clone();
    let o2 = opts.clone();
    let r = crate::remote::wait(&set_status, move |w| {
        yy_sheet::csv::import(&ctx2, &p, &o2, &|done, total| {
            w.report(format!(
                "取り込み中… {}%（Esc で中止）",
                done * 100 / total.max(1)
            ));
            !w.cancelled()
        })
    });
    match r {
        Ok(sheet) => {
            let mut doc = Document::with_book(
                ctx,
                Workbook {
                    sheets: vec![sheet],
                    date_system: DateSystem::D1900,
                    ..Workbook::default()
                },
            );
            doc.path = Some(path.to_owned());
            let rows = doc.book.sheets[0].table.rows;
            let cols = doc.book.sheets[0].table.cols();
            with(|a| a.set_document(doc, Origin::Csv(opts.clone())));
            let end = match &opts.record_end {
                yy_sheet::csv::RecordEnd::Newline => String::new(),
                e => format!("・レコードの終わり {}", e.label()),
            };
            set_status(&format!(
                "{} 行 × {} 列を取り込みました（{}・区切り {}{end}）",
                crate::util::group_digits(rows),
                cols,
                opts.encoding.label(),
                opts.dialect.name()
            ));
        }
        Err(e) => {
            set_status("");
            if e.kind() != std::io::ErrorKind::Interrupted {
                error_box(
                    frame,
                    &format!("{} を取り込めませんでした。\n{e}", path.display()),
                );
            }
        }
    }
}

/// 保存する（`ask` か、まだ保存先がなければ尋ねる）。CSV から開いたものは、CSV のまま保存するかを
/// 尋ねる。
fn save(ask: bool) -> bool {
    let Some((frame, path, origin)) = with(|a| {
        a.end_edit(true);
        (a.frame, a.doc.path.clone(), a.origin.clone())
    }) else {
        return false;
    };
    let target = match (&path, ask, &origin) {
        (Some(p), false, Origin::Yys) => p.clone(),
        (Some(p), false, Origin::Fixed) => {
            // 固定長のまま保存するのは今のシート（取り込んだファイルへ。レイアウトはシートごと）
            let Some((name, src, many)) = with(|a| {
                (
                    a.sheet().name.to_string(),
                    a.fixed_paths.get(&a.sheet).cloned(),
                    a.doc.book.sheets.len() > 1,
                )
            }) else {
                return false;
            };
            let what = match &src {
                Some(s) => format!("{} で上書きする", remotefile::shown(s)),
                None => "書き出す（保存先を尋ねます）".to_string(),
            };
            let others = if many {
                "ほかのシートは、そのシートを選んで同じ操作をしてください。"
            } else {
                ""
            };
            let r = unsafe {
                MessageBoxW(
                    Some(frame),
                    &HSTRING::from(format!(
                        "{} は固定長ファイルです。シート「{name}」を固定長のまま保存しますか？\n\n\
                         はい: このシートを固定長で{what}（文字コードを選べます。色・罫線・式は保存されません。{others}）\n\
                         いいえ: yysheet の形式（.yys）で保存する（すべてのシートとシートごとのレイアウトを保存します）",
                        remotefile::shown(p)
                    )),
                    w!("yysheet"),
                    MB_YESNOCANCEL | MB_ICONQUESTION,
                )
            };
            match r {
                IDYES => return fixedui::export_fixed(src),
                IDNO => match show_save(frame, Some(p), false) {
                    Some(t) => t,
                    None => return false,
                },
                _ => return false,
            }
        }
        (Some(p), false, Origin::Xlsx { lost, .. }) => {
            if extension(p) != "xlsx" {
                // マクロ付きなどは、別の名前の .xlsx にする
                match show_save(frame, Some(p), false) {
                    Some(t) => t,
                    None => return false,
                }
            } else if lost.is_empty() {
                p.clone()
            } else {
                let r = unsafe {
                    MessageBoxW(
                        Some(frame),
                        &HSTRING::from(format!(
                            "{} には、yysheet で扱わないものが入っています。上書きすると失われます。\n\n・{}\n\n\
                             別の名前で保存しますか？\n\n\
                             はい: 別の名前で保存する（元のファイルは残ります）\n\
                             いいえ: 上書きする（上のものは失われます）",
                            remotefile::shown(p),
                            lost.join("\n・")
                        )),
                        w!("yysheet"),
                        MB_YESNOCANCEL | MB_ICONWARNING,
                    )
                };
                match r {
                    IDYES => match show_save(frame, Some(p), false) {
                        Some(t) => t,
                        None => return false,
                    },
                    IDNO => p.clone(),
                    _ => return false,
                }
            }
        }
        (Some(p), false, Origin::Csv(_)) => {
            let r = unsafe {
                MessageBoxW(
                    Some(frame),
                    &HSTRING::from(format!(
                        "{} は CSV です。CSV のまま保存しますか？\n\n\
                         はい: CSV で上書きする（色・罫線・複数のシートは保存されません）\n\
                         いいえ: yysheet の形式（.yys）で保存する",
                        remotefile::shown(p)
                    )),
                    w!("yysheet"),
                    MB_YESNOCANCEL | MB_ICONQUESTION,
                )
            };
            match r {
                IDYES => p.clone(),
                IDNO => match show_save(frame, Some(p), false) {
                    Some(t) => t,
                    None => return false,
                },
                _ => return false,
            }
        }
        _ => match show_save(frame, path.as_deref(), false) {
            Some(t) => t,
            None => return false,
        },
    };
    if is_csv_path(&target) {
        return export_csv(Some(target));
    }
    if is_excel_path(&target) {
        return save_xlsx(&target);
    }
    // 文書は借りたままにしない: ブックを複製（O(1)）して保存し、結果だけ戻す
    let Some((book, state)) = with(|a| (a.doc.book.clone(), a.doc.save_state())) else {
        return false;
    };
    let t = target.clone();
    let res = crate::remote::wait(&set_status, move |w| {
        yys::save_book(&book, state, &t, &mut |done, total| {
            w.report(format!("保存中… {}%", done * 100 / total.max(1)));
            !w.cancelled()
        })
    });
    let res = res.map(|saved| {
        let kind = saved.kind;
        with(|a| {
            a.doc.saved(saved);
            a.origin = Origin::Yys;
        });
        kind
    });
    with(|a| a.update_title());
    match res {
        Ok(kind) => {
            // 接続先から取り寄せたファイルなら送り返す
            if !remotefile::push(frame, &target) {
                with(|a| {
                    a.doc.dirty = true;
                    a.update_title();
                });
                return false;
            }
            let remote = remotefile::uri_of(&target)
                .map(|u| format!("（{u}）"))
                .unwrap_or_default();
            set_status(&match kind {
                yys::SaveKind::Appended => {
                    format!("保存しました{remote}（変わった部分を書き足しました）")
                }
                yys::SaveKind::Rewritten => format!("保存しました{remote}"),
            });
            true
        }
        Err(e) => {
            set_status("");
            error_box(
                frame,
                &format!("{} に保存できませんでした。\n{e}", target.display()),
            );
            false
        }
    }
}

/// CSV に書き出す（`target` がなければ尋ねる）。区切り文字などは、開いたときのもの（別の名前の
/// `.csv`・`.tsv` なら拡張子のもの）。
fn export_csv(target: Option<PathBuf>) -> bool {
    export_csv_with(target, None)
}

/// 書き出しの既定の設定（[`export_csv`]）。
fn default_export(origin: &Origin, doc_path: Option<&Path>, target: &Path) -> ExportOptions {
    let mut o = ExportOptions::default();
    if let Origin::Csv(c) = origin {
        o.dialect = c.dialect;
        o.encoding = c.encoding;
        o.record_end = c.record_end.clone();
    }
    if doc_path != Some(target) {
        let ext = target
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if let Some(d) = ext
            .as_deref()
            .and_then(yy_delimited::Dialect::for_extension)
        {
            o.dialect = d;
            o.record_end = yy_sheet::csv::RecordEnd::Newline;
        }
    }
    o
}

/// 区切り文字形式で書き出す（`target` がなければ尋ねる。`given` がなければ [`default_export`]）。
fn export_csv_with(target: Option<PathBuf>, given: Option<ExportOptions>) -> bool {
    let Some((frame, path, ctx, sheet, sys, origin)) = with(|a| {
        a.end_edit(true);
        (
            a.frame,
            a.doc.path.clone(),
            a.ctx.clone(),
            a.sheet().clone(),
            a.sys(),
            a.origin.clone(),
        )
    }) else {
        return false;
    };
    let target = match target {
        Some(t) => t,
        None => match show_save(frame, path.as_deref(), true) {
            Some(t) => t,
            None => return false,
        },
    };
    let mut sheet = sheet;
    let mut order = None;
    if let Some(rows) = sheet.view.rows.clone() {
        let r = unsafe {
            MessageBoxW(
                Some(frame),
                &HSTRING::from(
                    "絞り込み・並べ替えの表示中です。\n\n\
                     はい: 見えている行を表示の順に書き出す\n\
                     いいえ: すべての行を元の順に書き出す",
                ),
                &HSTRING::from("yysheet"),
                MB_YESNOCANCEL | MB_ICONQUESTION,
            )
        };
        match r {
            IDYES => order = Some(rows),
            IDNO => sheet.view = yy_sheet::View::default(),
            _ => return false,
        }
    }
    let opts = given.unwrap_or_else(|| default_export(&origin, path.as_deref(), &target));
    let written = opts.clone();
    let t = target.clone();
    let r = crate::remote::wait(&set_status, move |w| {
        let order = order.as_deref().map(Vec::as_slice);
        yy_sheet::csv::export(&ctx, &sheet, sys, &t, &opts, order, &|done, total| {
            w.report(format!("書き出し中… {}%", done * 100 / total.max(1)));
            !w.cancelled()
        })
    });
    match r {
        Ok(rep) => {
            let mut msg = format!("{} 行を書き出しました", crate::util::group_digits(rep.rows));
            if rep.unencodable > 0 {
                msg.push_str(&format!(
                    "（文字コードにない文字 {} 個を ? にしました）",
                    rep.unencodable
                ));
                error_box(frame, &msg);
            }
            // 接続先から取り寄せたファイルなら送り返す（送れなければ未保存のまま）
            if !remotefile::push(frame, &target) {
                with(|a| {
                    if a.doc.path.as_deref() == Some(target.as_path()) {
                        a.doc.dirty = true;
                        a.update_title();
                    }
                });
                return false;
            }
            if let Some(u) = remotefile::uri_of(&target) {
                msg.push_str(&format!("（{u}）"));
            }
            set_status(&msg);
            with(|a| {
                if a.doc.path.as_deref() == Some(target.as_path())
                    && let Origin::Csv(o) = &mut a.origin
                {
                    // 次の上書き保存も、書いた区切り・文字コードで
                    o.dialect = written.dialect;
                    o.encoding = written.encoding;
                    o.record_end = written.record_end.clone();
                    a.doc.dirty = false;
                    a.update_title();
                }
            });
            true
        }
        Err(e) => {
            set_status("");
            if e.kind() != std::io::ErrorKind::Interrupted {
                error_box(
                    frame,
                    &format!("{} に書き出せませんでした。\n{e}", target.display()),
                );
            }
            false
        }
    }
}

/// 任された式の再計算を、バックグラウンドのスレッドで行う（その間の入力は捨てる）。
fn recalc_in_background() {
    let Some((book, ctx)) = with(|a| a.doc.take_recalc().map(|b| (b, a.ctx.clone()))).flatten()
    else {
        return;
    };
    let mut book = book;
    let before = window_text(STATUS.with(|s| s.get()));
    let started = std::time::Instant::now();
    let book = crate::remote::wait(&set_status, move |w| {
        w.report("再計算中…".into());
        yy_sheet::formula::recalc(&mut book, &ctx);
        book
    });
    with(|a| {
        a.doc.put_recalc(book);
        a.charts.forget();
        a.update_scrollbars();
        a.sync_formula();
        a.invalidate();
    });
    let secs = started.elapsed().as_secs_f64();
    if secs >= 0.5 {
        set_status(&format!("再計算しました（{secs:.1} 秒）"));
    } else {
        // すぐに終わったら、編集の結果の知らせを残す
        set_status(&before);
    }
}

fn show_memory() {
    let Some((frame, text)) = with(|a| {
        let b = &a.ctx.budget;
        let mut t = format!(
            "上限: {}（設定 [sheet] memory_limit_gb）\n\n",
            crate::util::human_size(b.limit())
        );
        for p in yy_sheet::budget::Part::ALL {
            t.push_str(&format!(
                "{}: {} ／ {}\n",
                p.label(),
                crate::util::human_size(b.used(p)),
                crate::util::human_size(b.of(p))
            ));
        }
        t.push_str(&format!("\nキャッシュのチャンク: {}", a.ctx.cache.len()));
        (a.frame, t)
    }) else {
        return;
    };
    info_box(frame, &text);
}

fn command(id: u16) {
    if id == crate::mcp::TOGGLE {
        with(|a| {
            crate::mcp::toggle(a.frame);
            a.update_title();
        });
        return;
    }
    if draw::command(id) {
        return;
    }
    if let Some(frame) = with(|a| a.frame) {
        if crate::diagnosticui::command(frame, id) {
            return;
        }
        if id == crate::sites::ID_MANAGE {
            if let Some(config) = crate::sites::manage(frame) {
                with(|a| {
                    a.config.remote = config;
                    a.sidebar.rebuild();
                });
            }
            return;
        }
    }

    if sheetui::refused(id) {
        return;
    }
    if bar::command(id)
        || tabsui::command(id)
        || sheetui::command(id)
        || cellui::command(id)
        || sparkui::command(id)
        || pivotui::command(id)
        || linkui::command(id)
        || slicerui::command(id)
        || pageui::command(id)
        || tableui::command(id)
        || styleui::command(id)
        || ruleui::command(id)
    {
        return;
    }
    if workspace::command(id) || delimui::command(id) || chartui::command(id) || condui::command(id)
    {
        return;
    }
    match id {
        ID_NEW => new_document(),
        ID_OPEN => open_dialog(),
        ID_SAVE => {
            save(false);
        }
        ID_SAVE_AS => {
            save(true);
        }
        ID_EXPORT_CSV => {
            export_csv(None);
        }
        ID_OPEN_FIXED => fixedui::open_fixed(false),
        ID_ADD_FIXED => fixedui::open_fixed(true),
        ID_ADD_MULTI => multiui::open_multi(true),
        ID_EXPORT_FIXED => {
            fixedui::export_fixed(None);
        }
        ID_FIXED_LAYOUT => fixedui::layout_dialog(),
        ID_OPEN_MULTI => multiui::open_multi(false),
        ID_MULTI_LAYOUT => multiui::multi_layout_dialog(),
        ID_ROW_LAYOUT => multiui::row_layout_dialog(),
        ID_AUTO_LAYOUT => multiui::auto_assign_layouts(),
        ID_CATALOG_APPLY => catalogui::apply_from_catalog(),
        ID_CATALOG_SAVE => catalogui::save_sheet_layout(),
        ID_CATALOG_FOLDER => catalogui::open_root_folder(),
        ID_EXIT => {
            if let Some(f) = with(|a| a.frame) {
                unsafe {
                    let _ = PostMessageW(Some(f), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
        ID_UNDO | ID_REDO => {
            with(|a| {
                a.end_edit(false);
                let names = |a: &App| -> Vec<Arc<str>> {
                    a.doc.book.sheets.iter().map(|s| s.name.clone()).collect()
                };
                let before = names(a);
                let ok = if id == ID_UNDO {
                    a.doc.undo()
                } else {
                    a.doc.redo()
                };
                if ok {
                    let after = names(a);
                    if before != after {
                        // シートの並びが変わった: 同じ名前のシート、なければ戻ったシートを出す
                        a.fixed_paths.clear();
                        let clip = a.clip_kept();
                        a.charts.clip = clip;
                        let old = &before[a.sheet];
                        let to = after
                            .iter()
                            .position(|n| !before.contains(n))
                            .or_else(|| after.iter().position(|n| n == old));
                        a.show_sheet(to.unwrap_or(a.sheet));
                    }
                    a.refresh_tabs();
                    a.after_edit();
                }
            });
        }
        ID_COPY | ID_CUT => {
            with(|a| a.cells_copy(id == ID_CUT));
        }
        ID_PASTE_FORMATS => {
            if with(|a| a.cells_paste(yy_sheet::paste::What::Formats)) == Some(false) {
                set_status("書式を貼り付けるには、先に yysheet のセルをコピーしてください");
            }
        }
        ID_PASTE | ID_PASTE_VALUES => {
            let what = if id == ID_PASTE {
                yy_sheet::paste::What::All
            } else {
                yy_sheet::paste::What::Values
            };
            if with(|a| a.cells_paste(what)) == Some(true) {
                return;
            }
            let Some(frame) = with(|a| a.frame) else {
                return;
            };
            if let Some((text, _)) = crate::clipboard::get_text(frame) {
                with(|a| a.paste(&text, false));
            }
        }
        ID_PASTE_TRANSPOSE => {
            let Some(frame) = with(|a| a.frame) else {
                return;
            };
            if let Some((text, _)) = crate::clipboard::get_text(frame) {
                with(|a| {
                    a.end_edit(true);
                    a.paste(&text, true);
                });
            }
        }
        ID_DELETE => {
            with(|a| a.clear_selection());
        }
        ID_FILL_DOWN => {
            with(|a| a.fill_down());
        }
        ID_FILL_RIGHT => {
            with(|a| a.fill_right());
        }
        ID_AUTO_SUM => {
            with(|a| a.auto_sum());
        }
        ID_TODAY | ID_TIME => {
            with(|a| a.enter_now(id == ID_TIME));
        }
        ID_SELECT_COLS | ID_SELECT_ROWS => {
            with(|a| {
                let (rows, cols) = a.sheet().extent();
                let (t, l, b, r) = a.selection();
                let cur = a.cur;
                let whole = if id == ID_SELECT_COLS {
                    a.select((0, l), (rows.max(1) - 1, r));
                    (true, false)
                } else {
                    a.select((t, 0), (b, cols.max(1) - 1));
                    (false, true)
                };
                a.cur = cur;
                a.whole = whole;
                a.sync_formula();
                a.invalidate();
            });
        }
        ID_GOTO => {
            let name = with(|a| {
                a.commit_formula_bar();
                a.end_edit(true);
                a.name_box
            });
            if let Some(h) = name {
                unsafe {
                    let _ = SetFocus(Some(h));
                }
                set_status(
                    "移る先を入力して Enter を押してください（B5・A1:C3・Sheet2!A1・名前・テーブル）",
                );
            }
        }
        ID_FIND => bulkui::find_dialog(),
        ID_FIND_NEXT => bulkui::find_next(),
        ID_REPLACE => bulkui::replace_dialog(),
        ID_DEDUP => bulkui::remove_duplicates(),
        ID_TO_NUMBER => bulkui::convert_columns(yy_sheet::bulk::Convert::Number),
        ID_TO_TEXT => bulkui::convert_columns(yy_sheet::bulk::Convert::Text),
        ID_SELECT_ALL => {
            with(|a| {
                let (rows, cols) = a.sheet().extent();
                a.select((0, 0), (rows.saturating_sub(1), cols.saturating_sub(1)));
                a.whole = (true, true);
                a.sync_formula();
                a.invalidate();
            });
        }
        ID_INSERT_ROWS | ID_DELETE_ROWS | ID_INSERT_COLS | ID_DELETE_COLS => {
            with(|a| a.insert_or_delete(id));
        }
        ID_ADD_SHEET => {
            with(|a| {
                let n = a.doc.book.sheets.len();
                let name = (1..)
                    .map(|i| format!("Sheet{}", n + i))
                    .find(|s| !a.doc.book.sheets.iter().any(|x| &*x.name == s.as_str()))
                    .unwrap_or_else(|| "Sheet".into());
                let _ = a.doc.edit(|b, _| {
                    let mut s = yy_sheet::Sheet::new(&name);
                    // 標準のフォントと寸法はブックで共通
                    s.base = b.sheets.first().and_then(|s| s.base.clone());
                    b.sheets.push(s);
                    Ok(())
                });
                a.refresh_tabs();
                let last = a.doc.book.sheets.len() - 1;
                a.switch_sheet(last);
                a.refresh_tabs();
                a.update_title();
            });
        }
        ID_ZOOM_IN => {
            with(|a| a.zoom(Some(1.0)));
        }
        ID_ZOOM_OUT => {
            with(|a| a.zoom(Some(-1.0)));
        }
        ID_ZOOM_RESET => {
            with(|a| a.zoom(None));
        }
        ID_SORT_ASC => view::sort_active(false),
        ID_SORT_DESC => view::sort_active(true),
        ID_SORT => view::sort_dialog(),
        ID_COMMIT_SORT => view::commit_sort(),
        ID_FILTER => view::filter_column(None),
        ID_STAGES => view::stages_dialog(),
        ID_REAPPLY => view::reapply(),
        ID_CLEAR_VIEW => view::clear(),
        ID_FORMAT_CELLS => format::format_dialog(),
        ID_ROW_HEIGHT => {
            with(|a| a.ask_row_height());
        }
        ID_ROW_AUTOFIT => {
            with(|a| {
                let rows = a.selected_rows();
                a.set_row_lines(&rows, |a, r| a.fit_lines(r));
            });
        }
        ID_COL_AUTOFIT => {
            with(|a| {
                let cols = a.selected_cols();
                a.set_col_chars(&cols, |a, c| a.fit_col_chars(c));
            });
        }
        ID_COL_WIDTH_RESET => {
            with(|a| {
                let cols = a.selected_cols();
                a.set_col_chars(&cols, |_, _| None);
            });
        }
        ID_ROW_HEIGHT_RESET => {
            with(|a| {
                let rows = a.selected_rows();
                a.set_row_lines(&rows, |_, _| 1.0);
            });
        }
        ID_BOLD | ID_ITALIC | ID_UNDERLINE | ID_STRIKE | ID_WRAP => format::toggle(id),
        ID_HIDE_ROWS | ID_SHOW_ROWS => {
            with(|a| a.hide(true, id == ID_HIDE_ROWS));
        }
        ID_HIDE_COLS | ID_SHOW_COLS => {
            with(|a| a.hide(false, id == ID_HIDE_COLS));
        }
        ID_MERGE_CENTER | ID_MERGE => {
            with(|a| a.merge_cells(id == ID_MERGE_CENTER));
        }
        ID_UNMERGE => {
            with(|a| a.unmerge_cells());
        }
        ID_GRIDLINES => format::sheet_look(|s| s.no_grid = !s.no_grid),
        ID_TAB_COLOR => format::tab_color(),
        ID_TAB_COLOR_NONE => format::sheet_look(|s| s.tab = None),
        ID_FILL => format::choose_color(true),
        ID_FONT_COLOR => format::choose_color(false),
        ID_CLEAR_FORMAT => format::clear_format(),
        id if (ID_BORDER_BASE..ID_BORDER_BASE + 7).contains(&id) => {
            use yy_sheet::style::{BorderPreset as B, Line, LineStyle};
            let preset = [
                B::None,
                B::All,
                B::Outline,
                B::Top,
                B::Bottom,
                B::Left,
                B::Right,
            ][(id - ID_BORDER_BASE) as usize];
            format::apply_border(
                preset,
                Line {
                    style: LineStyle::Thin,
                    color: 0,
                },
            );
        }
        id if (ID_NUMFMT_BASE..ID_NUMFMT_BASE + format::PRESETS.len() as u16).contains(&id) => {
            format::set_number_format(format::PRESETS[(id - ID_NUMFMT_BASE) as usize].0);
        }
        ID_HELP | ID_HELP_COBOL | ID_HELP_FUNCS => {
            let section = match id {
                ID_HELP_COBOL => Some("cobol-types"),
                ID_HELP_FUNCS => Some("functions"),
                _ => None,
            };
            if let Err(e) = crate::help::show(section)
                && let Some(f) = with(|a| a.frame)
            {
                error_box(
                    f,
                    &format!(
                        "ヘルプを表示できません: {}",
                        crate::util::describe_error(&e)
                    ),
                );
            }
        }
        ID_MEMORY => show_memory(),
        ID_CRASH_LOGS => crate::crash::open_log_dir(),
        ID_ABOUT => {
            if let Some(f) = with(|a| a.frame) {
                info_box(
                    f,
                    &format!(
                        "yysheet {}\n\n大量のデータ（50 億セル）を扱うスプレッドシート。\n\
                         独自形式（.yys）・Excel（.xlsx）・RFC 4180 の CSV に対応します。",
                        env!("CARGO_PKG_VERSION")
                    ),
                );
            }
        }
        _ => {}
    }
}

/// メッセージループでのキーの横取り（ショートカット、編集中の Enter・Esc・Tab・矢印）。
fn key_hook(msg: &MSG) -> bool {
    let vk = VIRTUAL_KEY(msg.wParam.0 as u16);
    // F1（ヘルプのウィンドウの中では、そのウィンドウのキーのまま）
    if vk == VK_F1 && msg.message == WM_KEYDOWN && !crate::help::contains(msg.hwnd) {
        command(ID_HELP);
        return true;
    }
    if let Some(used) = previewui::key(msg) {
        return used;
    }
    let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
    // 式の入力（候補の一覧・F4・矢印での参照）
    if msg.message == WM_KEYDOWN
        && with(|a| {
            a.entry_target()
                .filter(|t| *t == msg.hwnd)
                .is_some_and(|t| a.entry_key(t, vk, shift, ctrl))
        }) == Some(true)
    {
        return true;
    }
    // 編集中のセル
    let editing = with(|a| a.editor.as_ref().map(|e| (e.hwnd, e.enter_mode))).flatten();
    if let Some((h, enter_mode)) = editing
        && msg.hwnd == h
    {
        let mv = |dr: i64, dc: i64| {
            with(|a| {
                if !a.commit_or_reopen() {
                    return;
                }
                if vk == VK_RETURN || vk == VK_TAB {
                    a.advance(dr, dc);
                    return;
                }
                let (r, c) = a.step(dr, dc);
                a.move_to(r, c, false);
            });
        };
        let alt = unsafe { GetKeyState(VK_MENU.0 as i32) } < 0;
        match vk {
            // セルの中の改行
            VK_RETURN if alt => line_break(h),
            VK_RETURN if ctrl => {
                with(|a| a.fill_entry());
            }
            VK_RETURN => mv(if shift { -1 } else { 1 }, 0),
            VK_TAB => mv(0, if shift { -1 } else { 1 }),
            VK_ESCAPE => {
                with(|a| a.end_edit(false));
            }
            VK_UP if enter_mode => mv(-1, 0),
            VK_DOWN if enter_mode => mv(1, 0),
            VK_LEFT if enter_mode => mv(0, -1),
            VK_RIGHT if enter_mode => mv(0, 1),
            _ if richui::key(h, vk, shift, ctrl) => {}
            _ => return ctrl && now_key(vk, shift),
        }
        return true;
    }
    // 図形の文字の編集
    if with(|a| a.charts.text.as_ref().is_some_and(|t| t.hwnd == msg.hwnd)) == Some(true) {
        match vk {
            VK_ESCAPE => {
                with(|a| a.shape_text_end());
            }
            VK_A if ctrl && !shift => unsafe {
                SendMessageW(msg.hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            },
            VK_Z if ctrl && !shift => command(ID_UNDO),
            VK_C | VK_X | VK_V if ctrl => return false,
            _ if !ctrl => return false,
            _ => return shortcut(msg, vk, shift),
        }
        return true;
    }
    // 数式バー
    if let Some(f) = with(|a| a.formula)
        && msg.hwnd == f
    {
        match vk {
            VK_RETURN if unsafe { GetKeyState(VK_MENU.0 as i32) } < 0 => {
                line_break(f);
                return true;
            }
            VK_RETURN | VK_TAB => {
                with(|a| {
                    let text = entry_text(a.formula);
                    // 別のシートを表示していれば元のシートに戻してから
                    a.entry_reset();
                    let (r, c) = a.cur;
                    if !a.set_cell(r, c, &text) {
                        // 直せるよう数式バーに入力を残す
                        unsafe {
                            set_entry(a.formula, &text);
                            let _ = SetFocus(Some(a.formula));
                        }
                        return;
                    }
                    unsafe {
                        let _ = SetFocus(Some(a.grid));
                    }
                    let d = if shift { -1 } else { 1 };
                    if vk == VK_TAB {
                        a.advance(0, d);
                    } else {
                        a.advance(d, 0);
                    }
                });
                return true;
            }
            VK_ESCAPE => {
                with(|a| {
                    a.entry_reset();
                    unsafe {
                        let _ = SetFocus(Some(a.grid));
                    }
                    a.sync_formula();
                });
                return true;
            }
            _ => return ctrl && now_key(vk, shift),
        }
    }
    if with(|a| a.bar.has(msg.hwnd)) == Some(true) {
        return bar::combo_key(msg.hwnd, vk);
    }
    // 名前ボックス
    if with(|a| a.name_box == msg.hwnd) == Some(true) {
        match vk {
            VK_RETURN => with(|a| a.name_enter()),
            VK_ESCAPE | VK_TAB => with(|a| a.name_leave()),
            _ if !ctrl || matches!(vk, VK_A | VK_C | VK_V | VK_X | VK_Z) => return false,
            _ => return shortcut(msg, vk, shift),
        };
        return true;
    }
    if msg.message == WM_KEYDOWN {
        let grid = with(|a| a.grid == msg.hwnd) == Some(true);
        let id = match vk {
            VK_F3 if !ctrl => ID_FIND_NEXT,
            VK_F3 if shift => tableui::ID_NAMES_FROM,
            VK_F3 => tableui::ID_NAMES,
            VK_F2 if grid && shift && !ctrl => cellui::ID_NOTE,
            VK_F2 if ctrl && !shift => pageui::ID_PREVIEW,
            VK_F5 if !ctrl && !shift => ID_GOTO,
            VK_F11 if shift && !ctrl => ID_ADD_SHEET,
            VK_F12 if !ctrl && !shift => ID_SAVE_AS,
            VK_SPACE if grid && ctrl != shift => {
                if ctrl {
                    ID_SELECT_COLS
                } else {
                    ID_SELECT_ROWS
                }
            }
            _ => 0,
        };
        if id != 0 {
            command(id);
            return true;
        }
    }
    ctrl && (now_key(vk, shift) || shortcut(msg, vk, shift))
}

/// Ctrl+;（今日の日付）・Ctrl+:（今の時刻）。キーの並びは言語で違うので、文字で見分ける。
fn now_key(vk: VIRTUAL_KEY, shift: bool) -> bool {
    let c = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_CHAR) };
    let id = match (char::from_u32(c), shift) {
        (Some(';'), false) => ID_TODAY,
        // 日本語のキーボードの「:」と、英語のキーボードの Shift+「;」
        (Some(':'), false) => ID_TIME,
        (Some(';'), true) if vk != VK_OEM_PLUS => ID_TIME,
        _ => return false,
    };
    command(id);
    true
}

/// Ctrl を押しながらのショートカット。
fn shortcut(msg: &MSG, vk: VIRTUAL_KEY, shift: bool) -> bool {
    let alt = unsafe { GetKeyState(VK_MENU.0 as i32) } < 0;
    // 行列を入れ替えて貼り付け（格子にフォーカスがあるときだけ）
    if vk == VK_V && alt && !shift {
        if with(|a| a.grid == msg.hwnd) == Some(true) {
            command(ID_PASTE_TRANSPOSE);
            return true;
        }
        return false;
    }
    if vk == VK_L && (shift || alt) {
        command(if alt { ID_REAPPLY } else { ID_FILTER });
        return true;
    }
    // 列全体を選んでいれば列を、ほかは行を
    let cols = with(|a| a.whole == (true, false)) == Some(true);
    let id = match (vk, shift) {
        (VK_V, true) => ID_PASTE_VALUES,
        (VK_G, false) => ID_GOTO,
        (VK_R, false) => ID_FILL_RIGHT,
        (VK_PRIOR, false) => tabsui::ID_PREV,
        (VK_NEXT, false) => tabsui::ID_NEXT,
        (VK_OEM_PLUS | VK_ADD, _) if cols => ID_INSERT_COLS,
        (VK_OEM_MINUS | VK_SUBTRACT, false) if cols => ID_DELETE_COLS,
        (VK_0 | VK_NUMPAD0, true) => ID_SHOW_COLS,
        (VK_N, false) => ID_NEW,
        (VK_O, false) => ID_OPEN,
        (VK_S, false) => ID_SAVE,
        (VK_P, false) => pageui::ID_PRINT,
        (VK_S, true) => ID_SAVE_AS,
        (VK_Z, false) => ID_UNDO,
        (VK_Y, false) => ID_REDO,
        (VK_A, false) => ID_SELECT_ALL,
        (VK_OEM_PLUS | VK_ADD, _) => ID_INSERT_ROWS,
        (VK_OEM_MINUS | VK_SUBTRACT, false) => ID_DELETE_ROWS,
        (VK_0 | VK_NUMPAD0, false) => ID_ZOOM_RESET,
        (VK_1, false) => ID_FORMAT_CELLS,
        (VK_B, false) => ID_BOLD,
        (VK_D, false) => ID_FILL_DOWN,
        (VK_F, false) => ID_FIND,
        (VK_H, false) => ID_REPLACE,
        (VK_I, false) => ID_ITALIC,
        (VK_U, false) => ID_UNDERLINE,
        (VK_5, false) => ID_STRIKE,
        (VK_9, false) => ID_HIDE_ROWS,
        (VK_9, true) => ID_SHOW_ROWS,
        (VK_E, true) => workspace::ID_SIDEBAR,
        (VK_K, false) => cellui::ID_LINK,
        (VK_T, false) => tableui::ID_TABLE,
        (VK_T, true) => tableui::ID_TABLE_TOTALS,
        // コピー・貼り付けは格子にフォーカスがあるときだけ（数式バーの EDIT では EDIT に任せる）
        (VK_C | VK_X | VK_V, false) => {
            let Some(grid) = with(|a| a.grid) else {
                return false;
            };
            if msg.hwnd != grid {
                return false;
            }
            match vk {
                VK_C => ID_COPY,
                VK_X => ID_CUT,
                _ => ID_PASTE,
            }
        }
        _ => return false,
    };
    command(id);
    true
}

// ---- ウィンドウプロシージャ ------------------------------------------------------------

/// 右クリックのメニュー（列全体・行全体を選んでいれば、それに合うもの）。
fn cell_menu(whole: (bool, bool)) -> Vec<(u16, &'static str)> {
    let mut m = vec![
        (ID_CUT, "切り取り(&T)\tCtrl+X"),
        (ID_COPY, "コピー(&C)\tCtrl+C"),
        (ID_PASTE, "貼り付け(&P)\tCtrl+V"),
        (ID_PASTE_VALUES, "値だけ貼り付け(&V)\tCtrl+Shift+V"),
        (ID_PASTE_FORMATS, "書式だけ貼り付け(&R)"),
        (ID_PASTE_TRANSPOSE, "行列を入れ替えて貼り付け"),
        (0, ""),
    ];
    let rows = [
        (ID_INSERT_ROWS, "行を挿入(&I)\tCtrl++"),
        (ID_DELETE_ROWS, "行を削除(&D)\tCtrl+-"),
    ];
    let cols = [(ID_INSERT_COLS, "列を挿入"), (ID_DELETE_COLS, "列を削除")];
    match whole {
        (true, false) => {
            m.extend([
                (ID_INSERT_COLS, "列を挿入(&I)\tCtrl++"),
                (ID_DELETE_COLS, "列を削除(&D)\tCtrl+-"),
                (ID_DELETE, "内容を消す(&N)\tDelete"),
                (0, ""),
                (ID_COL_AUTOFIT, "列の幅を自動調整(&W)"),
                (ID_COL_WIDTH_RESET, "列の幅を既定に戻す"),
                (ID_HIDE_COLS, "列を表示しない(&H)"),
                (ID_SHOW_COLS, "列を再表示(&U)"),
                (0, ""),
                (ID_SORT_ASC, "昇順に並べ替え"),
                (ID_SORT_DESC, "降順に並べ替え"),
                (ID_FILTER, "列の絞り込み(&E)...\tCtrl+Shift+L"),
            ]);
        }
        (false, true) => {
            m.extend(rows);
            m.extend([
                (ID_DELETE, "内容を消す(&N)\tDelete"),
                (0, ""),
                (ID_ROW_HEIGHT, "行の高さ(&W)..."),
                (ID_ROW_AUTOFIT, "行の高さを自動調整"),
                (ID_HIDE_ROWS, "行を表示しない(&H)\tCtrl+9"),
                (ID_SHOW_ROWS, "行を再表示(&U)\tCtrl+Shift+9"),
            ]);
        }
        _ => {
            m.extend(rows);
            m.extend(cols);
            m.extend([
                (ID_DELETE, "内容を消す(&N)\tDelete"),
                (0, ""),
                (ID_SORT_ASC, "昇順に並べ替え"),
                (ID_SORT_DESC, "降順に並べ替え"),
                (ID_FILTER, "列の絞り込み(&E)...\tCtrl+Shift+L"),
            ]);
        }
    }
    if whole == (false, false) {
        m.extend([
            (0, ""),
            (cellui::ID_NOTE, "メモの挿入・編集(&M)...\tShift+F2"),
            (cellui::ID_COMMENT, "コメント・返信(&B)..."),
            (cellui::ID_NOTE_DELETE, "メモ・コメントを削除"),
            (cellui::ID_LINK, "リンク(&K)...\tCtrl+K"),
            (cellui::ID_LINK_DELETE, "リンクを外す"),
            (cellui::ID_PICK, "リストから選ぶ(&Q)\tAlt+↓"),
        ]);
    }
    m.extend([(0, ""), (ID_FORMAT_CELLS, "セルの書式設定(&F)...\tCtrl+1")]);
    m
}

extern "system" fn frame_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            with(|a| {
                a.layout();
                a.place_editor();
            });
            LRESULT(0)
        }
        bar::WM_APP_BAR => {
            with(|a| {
                if wparam.0 == 1 {
                    a.bar.redraw();
                }
                a.sync_bar();
            });
            LRESULT(0)
        }
        WM_INITMENUPOPUP => {
            with(|a| a.menu_marks());
            default_proc(hwnd, msg, wparam, lparam)
        }
        WM_SETFOCUS => {
            if let Some(g) = with(|a| a.grid) {
                unsafe {
                    let _ = SetFocus(Some(g));
                }
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = loword(wparam.0) as u16;
            let code = hiword(wparam.0);
            if id == bar::IDC_FONT || id == bar::IDC_SIZE {
                bar::on_combo(id, code);
                return LRESULT(0);
            }
            if id == IDC_NAME {
                if code == EN_SETFOCUS {
                    // クリックした位置に置かれたカーソルのあとで、すべて選ぶ
                    let h = HWND(lparam.0 as *mut _);
                    unsafe {
                        let _ = PostMessageW(Some(h), EM_SETSEL, WPARAM(0), LPARAM(-1));
                    }
                } else if code == EN_KILLFOCUS {
                    with(|a| a.sync_formula());
                }
                return LRESULT(0);
            }
            if id == IDC_FORMULA {
                if code == EN_SETFOCUS {
                    with(|a| a.move_edit_to_formula_bar());
                }
                if code == EN_SETFOCUS || code == EN_KILLFOCUS {
                    unsafe {
                        let _ = PostMessageW(Some(hwnd), WM_APP_ENTRY, WPARAM(0), LPARAM(0));
                    }
                }
                return LRESULT(0);
            }
            command(id);
            LRESULT(0)
        }
        WM_NOTIFY => {
            let hdr = unsafe { &*(lparam.0 as *const NMHDR) };
            if hdr.idFrom == usize::from(bar::IDC_BAR) {
                match hdr.code {
                    NM_CUSTOMDRAW => {
                        let d = unsafe { &*(lparam.0 as *const NMTBCUSTOMDRAW) };
                        return with(|a| a.bar.draw(d)).unwrap_or_else(|| {
                            // 状態を使っている間に描かれた: 描き直す
                            if d.nmcd.dwDrawStage == CDDS_PREPAINT {
                                unsafe {
                                    let _ = PostMessageW(
                                        Some(hwnd),
                                        bar::WM_APP_BAR,
                                        WPARAM(1),
                                        LPARAM(0),
                                    );
                                }
                            }
                            LRESULT(CDRF_SKIPDEFAULT as isize)
                        });
                    }
                    TBN_DROPDOWN => {
                        bar::on_drop(unsafe { &*(lparam.0 as *const NMTOOLBARW) });
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            if hdr.code == NM_CLICK && Some(hdr.hwndFrom) == with(|a| a.status) {
                let part = unsafe { (*(lparam.0 as *const NMMOUSE)).dwItemSpec };
                if part == 3 {
                    bar::zoom_menu();
                }
                return LRESULT(0);
            }
            if hdr.idFrom == crate::wsbar::ID_TREE as usize {
                return workspace::on_notify(hwnd, hdr, lparam);
            }
            if hdr.idFrom == IDC_TABS as usize && hdr.code == TCN_SELCHANGE {
                let plus = with(|a| {
                    let i = unsafe { SendMessageW(a.tabs, TCM_GETCURSEL, None, None) }.0;
                    let shown = a.shown_sheets();
                    if i as usize == shown.len() {
                        a.show_tab();
                        return true;
                    }
                    let i = shown.get(i.max(0) as usize).map_or(-1, |n| *n as isize);
                    // 式の入力中なら、そのシートのセルを参照として選べるようにする
                    if i >= 0 && a.point_sheet(i as usize) {
                        return false;
                    }
                    if i >= 0 {
                        a.switch_sheet(i as usize);
                    }
                    unsafe {
                        let _ = SetFocus(Some(a.grid));
                    }
                    false
                });
                if plus == Some(true) {
                    command(ID_ADD_SHEET);
                }
            }
            LRESULT(0)
        }
        WM_DRAWITEM => {
            let d = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
            if d.CtlID == u32::from(IDC_TABS) {
                with(|a| look::draw_tab(a, d));
                return LRESULT(1);
            }
            default_proc(hwnd, msg, wparam, lparam)
        }
        WM_DROPFILES => {
            let drop = HDROP(wparam.0 as *mut _);
            let mut buf = [0u16; 1024];
            let n = unsafe { DragQueryFileW(drop, 0, Some(&mut buf)) } as usize;
            unsafe { DragFinish(drop) };
            let p = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
            if n > 0 && p.is_dir() {
                // フォルダはワークスペースに加える
                workspace::add_local_folder(&p);
            } else if n > 0 && picui::is_image(&p) {
                if with(|a| a.denied("objects")) == Some(false) {
                    picui::insert_files(&[p]);
                }
            } else if n > 0 && confirm_discard() {
                open_path(&p);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = hiword(wparam.0);
            with(|a| {
                a.painter.set_dpi(dpi);
                let f = crate::util::ui_font(dpi);
                for h in [a.formula, a.name_box, a.tabs, a.status, a.sidebar.tree] {
                    unsafe {
                        SendMessageW(h, WM_SETFONT, Some(WPARAM(f.0 as usize)), Some(LPARAM(1)));
                    }
                }
                let old = std::mem::replace(&mut a.ui_font, f);
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(old.0));
                }
            });
            let r = unsafe { &*(lparam.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if confirm_discard() {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        crate::remote::WM_APP_REMOTE_WAKE => LRESULT(0),
        crate::mcp::REQUEST => {
            crate::mcp::dispatch();
            LRESULT(0)
        }
        crate::mcp::DISCONNECTED => {
            crate::mcp::disconnected();
            with(|a| a.update_title());
            if with(|a| !a.doc.dirty && !mcp::manual_edit(a)).unwrap_or(false) {
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        m if m == crate::remote::WM_APP_REMOTE_PROMPT => {
            crate::remote::on_prompt(hwnd, lparam);
            LRESULT(0)
        }
        workspace::WM_APP_SHEET_REMOTE_DIR => {
            workspace::load_remote_dir(hwnd, wparam.0, lparam.0 as usize);
            LRESULT(0)
        }
        WM_APP_FORGET => {
            remotefile::forget_unused();
            LRESULT(0)
        }
        WM_APP_RECALC => {
            recalc_in_background();
            LRESULT(0)
        }
        WM_APP_CONDS => {
            with(|a| a.conds_ready());
            LRESULT(0)
        }
        WM_APP_ENTRY => {
            with(|a| a.refresh_assist());
            LRESULT(0)
        }
        WM_ACTIVATE | WM_MOVE => {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_APP_ENTRY, WPARAM(0), LPARAM(0));
            }
            default_proc(hwnd, msg, wparam, lparam)
        }
        _ => default_proc(hwnd, msg, wparam, lparam),
    }
}

fn mouse_pos(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam.0 & 0xFFFF) as i16 as i32,
        ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
    )
}

extern "system" fn grid_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                BeginPaint(hwnd, &mut ps);
            }
            with(|a| a.paint());
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            let (w, h) = (
                loword(lparam.0 as usize) as i32,
                hiword(lparam.0 as usize) as i32,
            );
            with(|a| {
                a.size_px = (w, h);
                a.painter.resize_target(w as u32, h as u32);
                a.compute_layout();
                a.update_scrollbars();
                a.invalidate();
            });
            LRESULT(0)
        }
        WM_GETDLGCODE => LRESULT((DLGC_WANTARROWS | DLGC_WANTCHARS | DLGC_WANTTAB) as isize),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = mouse_pos(lparam);
            let shift = wparam.0 & MK_SHIFT != 0;
            let ctrl = wparam.0 & MK_CONTROL != 0;
            // 式の入力中なら、クリックしたセル・列・行を参照として入れる
            if with(|a| a.point_click(x, y, shift)) == Some(true) {
                unsafe {
                    SetCapture(hwnd);
                }
                return LRESULT(0);
            }
            // 別のシートの参照を選んでいる途中で参照を入れられない位置なら、確定して元のシートへ
            if with(|a| a.home.is_some()) == Some(true) {
                with(|a| {
                    a.commit_formula_bar();
                    a.end_edit(true);
                });
                return LRESULT(0);
            }
            with(|a| a.commit_formula_bar());
            // オートフィル オプションのボタン
            if let Some((pt, dates, checked)) = with(|a| a.fill_button_down(x, y)).flatten() {
                if let Some(id) = fillhandle::options_menu(hwnd, pt.x, pt.y, dates, checked) {
                    with(|a| a.refill(id));
                }
                return LRESULT(0);
            }
            with(|a| a.last_fill = None);
            unsafe {
                let _ = SetFocus(Some(hwnd));
                SetCapture(hwnd);
            }
            if with(|a| a.chart_down(x, y, msg == WM_LBUTTONDBLCLK)) == Some(true) {
                if with(|a| a.charts.open.is_some()) == Some(true) {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    ctlui::open_list();
                }
                if with(|a| a.charts.level.is_some()) == Some(true) {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    slicerui::open_level();
                }
                return LRESULT(0);
            }
            // フィルハンドル
            if with(|a| a.handle_down(x, y, msg == WM_LBUTTONDBLCLK, ctrl, false)) == Some(true) {
                if msg == WM_LBUTTONDBLCLK {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                return LRESULT(0);
            }
            if msg == WM_LBUTTONDOWN
                && let Some(p) = with(|a| a.pressed(x, y)).flatten()
            {
                unsafe {
                    let _ = ReleaseCapture();
                }
                cellui::press(p);
                return LRESULT(0);
            }
            let button = with(|a| a.header_button_at(x, y)).flatten();
            if let Some(c) = button {
                unsafe {
                    let _ = ReleaseCapture();
                }
                with(|a| {
                    a.end_edit(true);
                    let at = (a.cur.0, c);
                    a.select(at, at);
                    a.sync_formula();
                    a.invalidate();
                });
                view::filter_column(Some(c));
                return LRESULT(0);
            }
            with(|a| {
                a.end_edit(true);
                if let Some(c) = a.col_border(x, y).filter(|_| !a.denied("formatColumns")) {
                    if msg == WM_LBUTTONDBLCLK {
                        // ダブルクリック: 中身に合わせる（列全体を選んでいて、その中の列なら選んだ列すべて）
                        let (_, l, _, r) = a.selection();
                        let cols = if a.whole.0 && (l..=r).contains(&c) {
                            a.selected_cols()
                        } else {
                            vec![c]
                        };
                        a.set_col_chars(&cols, |a, c| a.fit_col_chars(c));
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        return;
                    }
                    let start = a.painter.to_dip(x);
                    a.charts.pins = None;
                    a.drag = Some(Drag::ColWidth(c, start, a.col_dip(c)));
                    return;
                }
                if let Some(r) = a.row_border(x, y).filter(|_| !a.denied("formatRows")) {
                    // 行全体を選んでいて、その中の行なら選んだ行すべて
                    let (t, _, b, _) = a.selection();
                    let (first, last) = if a.whole.1 && (t..=b).contains(&r) {
                        (t, b.min(t + 99_999))
                    } else {
                        (r, r)
                    };
                    let rows: Vec<u64> = (first..=last).collect();
                    if msg == WM_LBUTTONDBLCLK {
                        // ダブルクリック: 中身に合わせる
                        a.set_row_lines(&rows, |a, r| a.fit_lines(r));
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        return;
                    }
                    let start = a.painter.to_dip(y);
                    a.charts.pins = None;
                    a.drag = Some(Drag::RowHeight(first, last, start, a.row_dip(r)));
                    return;
                }
                let (row, col) = a.hit(x, y);
                match (row, col) {
                    (Some(r), Some(c)) => {
                        a.move_to(r, c, shift);
                        if msg == WM_LBUTTONDBLCLK {
                            if a.pivot_here().is_some() {
                                unsafe {
                                    let _ = PostMessageW(
                                        Some(a.frame),
                                        WM_COMMAND,
                                        WPARAM(usize::from(pivotui::ID_DOUBLE)),
                                        LPARAM(0),
                                    );
                                }
                                return;
                            }
                            a.begin_edit(None);
                            return;
                        }
                    }
                    (None, Some(c)) => {
                        // 列全体
                        let rows = a.sheet().extent().0.max(1);
                        let from = if shift { a.anchor.1 } else { c };
                        a.select((0, from), (rows - 1, c));
                        a.whole = (true, false);
                        a.sync_formula();
                        a.invalidate();
                    }
                    (Some(r), None) => {
                        let cols = a.sheet().extent().1.max(1);
                        let from = if shift { a.anchor.0 } else { r };
                        a.select((from, 0), (r, cols - 1));
                        a.whole = (false, true);
                        a.sync_formula();
                        a.invalidate();
                    }
                    (None, None) => {}
                }
                a.drag = Some(Drag::Select);
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = mouse_pos(lparam);
            with(|a| match a.drag {
                Some(Drag::Point) => a.point_drag(x, y),
                Some(Drag::Chart(_)) => a.chart_drag(x, y),
                None if a
                    .charts
                    .draft
                    .and_then(|k| yy_sheet::shape::KINDS.get(k))
                    .is_some_and(|k| k.line) =>
                {
                    let at = (a.painter.to_dip(x), a.painter.to_dip(y));
                    a.show_sites(Some(at), None);
                }
                Some(Drag::Fill(..)) => {
                    unsafe {
                        if let Ok(c) = LoadCursorW(None, IDC_CROSS) {
                            SetCursor(Some(c));
                        }
                    }
                    a.handle_drag(x, y);
                }
                Some(Drag::Select) => {
                    let (row, col) = a.hit(x, y);
                    let r = row.unwrap_or(a.top);
                    let c = col.unwrap_or(a.cols.last().map(|c| c.0).unwrap_or(0));
                    let to = a.anchor_of((r, c));
                    if to != a.end {
                        a.lane = (r, c);
                        // 見出しから引いたら、列全体・行全体のまま広げる
                        a.end = match a.whole {
                            (true, _) => (a.end.0, to.1),
                            (_, true) => (to.0, a.end.1),
                            _ => to,
                        };
                        a.ensure_visible(match a.whole {
                            (true, _) => (a.top, to.1),
                            (_, true) => (to.0, a.left),
                            _ => to,
                        });
                        a.update_scrollbars();
                        a.sync_formula();
                        a.invalidate();
                    }
                }
                Some(Drag::ColWidth(c, start, w0)) => {
                    let w = (w0 + a.painter.to_dip(x) - start).max(8.0);
                    let chars = a.px_chars(w);
                    let sheet = a.sheet;
                    let pins = a.pins();
                    let s = &mut a.doc.book.sheets[sheet];
                    std::sync::Arc::make_mut(&mut s.col_widths).insert(c, chars);
                    s.unpin_objects(&pins);
                    a.doc.dirty = true;
                    a.invalidate();
                }
                Some(Drag::RowHeight(first, last, start, h0)) => {
                    let unit = a.row_px(1.0);
                    let h = (h0 + a.painter.to_dip(y) - start).max(unit * 0.5);
                    let lines = h / unit;
                    let rows: Vec<u64> = (first..=last).collect();
                    a.set_row_lines(&rows, |_, _| lines);
                }
                None => {
                    a.hover_at(x, y);
                    let cursor = if let Some(c) = a.chart_cursor(x, y) {
                        Some(c)
                    } else if a.col_border(x, y).is_some() {
                        Some(IDC_SIZEWE)
                    } else if a.row_border(x, y).is_some() {
                        Some(IDC_SIZENS)
                    } else if a.on_handle(x, y) {
                        Some(IDC_CROSS)
                    } else if a.on_link(x, y) {
                        Some(IDC_HAND)
                    } else {
                        None
                    };
                    if let Some(id) = cursor {
                        unsafe {
                            if let Ok(c) = LoadCursorW(None, id) {
                                SetCursor(Some(c));
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            unsafe {
                let _ = ReleaseCapture();
            }
            let ctrl = wparam.0 & MK_CONTROL != 0;
            // 動かさずに放したリンクのセルは、リンク先を開く
            let (x, y) = mouse_pos(lparam);
            let link = with(|a| a.clicked_link(x, y)).flatten();
            with(|a| {
                a.chart_drop();
                if matches!(a.drag, Some(Drag::ColWidth(..) | Drag::RowHeight(..))) {
                    a.update_title();
                    a.update_scrollbars();
                }
                if matches!(a.drag, Some(Drag::Fill(_, false))) {
                    a.handle_up(ctrl);
                } else if !matches!(a.drag, Some(Drag::Fill(_, true))) {
                    let picked = matches!(a.drag, Some(Drag::Select));
                    a.drag = None;
                    if picked {
                        a.sync_formula();
                    }
                }
                a.invalidate();
            });
            if let Some(at) = link {
                cellui::open_link(at);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with(|a| a.hover_end());
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let ctrl = wparam.0 & MK_CONTROL != 0;
            let shift = wparam.0 & MK_SHIFT != 0;
            let mut at = {
                let (x, y) = mouse_pos(lparam);
                POINT { x, y }
            };
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut at);
            }
            with(|a| {
                if ctrl {
                    a.zoom(Some(if delta > 0 { 1.0 } else { -1.0 }));
                    return;
                }
                if !shift && a.slicer_wheel(at.x, at.y, i64::from(-delta.signum())) {
                    return;
                }
                if shift {
                    a.scroll_cols(-delta.signum() * 3);
                    return;
                }
                // 非表示の行は数えない
                for _ in 0..(delta / 120 * 3).unsigned_abs() {
                    a.top = if delta < 0 {
                        a.next_row(a.next_row(a.top) + 1)
                    } else {
                        let up = a.top.saturating_sub(1);
                        a.prev_row(up).unwrap_or(0).max(a.frozen().0)
                    };
                }
                a.update_scrollbars();
                a.invalidate();
                // 編集中はそのまま（式に入れる参照を選べるように）。欄をセルに合わせる
                a.place_editor();
            });
            LRESULT(0)
        }
        WM_MOUSEHWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            with(|a| a.scroll_cols(i32::from(delta.signum())));
            LRESULT(0)
        }
        WM_VSCROLL | WM_HSCROLL => {
            let code = SCROLLBAR_COMMAND(loword(wparam.0) as i32);
            let vert = msg == WM_VSCROLL;
            with(|a| {
                let page = if vert {
                    a.visible_rows() as i64
                } else {
                    a.visible_cols() as i64
                };
                let pos = if vert { a.top as i64 } else { a.left as i64 };
                let track = || unsafe {
                    let mut si = SCROLLINFO {
                        cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
                        fMask: SIF_TRACKPOS,
                        ..Default::default()
                    };
                    let _ = GetScrollInfo(hwnd, if vert { SB_VERT } else { SB_HORZ }, &mut si);
                    si.nTrackPos as i64
                };
                let new = match code {
                    SB_LINEUP => pos - 1,
                    SB_LINEDOWN => pos + 1,
                    SB_PAGEUP => pos - page,
                    SB_PAGEDOWN => pos + page,
                    SB_THUMBTRACK | SB_THUMBPOSITION => track(),
                    SB_TOP => 0,
                    _ => pos,
                }
                .max(0);
                if vert {
                    a.top = new as u64;
                } else {
                    a.left = (new as u32).min(16_383);
                }
                a.clamp_view();
                a.update_scrollbars();
                a.place_editor();
                a.invalidate();
            });
            LRESULT(0)
        }
        // Alt+矢印（図形を回す）。上・下は F10 のようなメニューのキーではないので、扱わなければ既定へ
        WM_SYSKEYDOWN
            if matches!(VIRTUAL_KEY(wparam.0 as u16), VK_LEFT | VK_RIGHT)
                && unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0
                && with(|a| a.picked().is_empty()) == Some(true) =>
        {
            let left = VIRTUAL_KEY(wparam.0 as u16) == VK_LEFT;
            command(if left {
                sheetui::ID_UNGROUP
            } else {
                sheetui::ID_GROUP
            });
            LRESULT(0)
        }
        WM_SYSKEYDOWN
            if VIRTUAL_KEY(wparam.0 as u16) == VK_DOWN
                && with(|a| a.picked().is_empty()) == Some(true) =>
        {
            command(cellui::ID_PICK);
            LRESULT(0)
        }
        WM_SYSKEYDOWN if with(|a| a.chart_key(VIRTUAL_KEY(wparam.0 as u16))) == Some(true) => {
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let (h, dc) = (HWND(lparam.0 as *mut _), HDC(wparam.0 as *mut _));
            match with(|a| a.shape_text_color(h, dc)).flatten() {
                Some(b) => LRESULT(b.0 as isize),
                None => default_proc(hwnd, msg, wparam, lparam),
            }
        }
        WM_COMMAND if hiword(wparam.0) == EN_CHANGE => {
            with(|a| {
                a.shape_text_place();
                a.fit_editor();
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY(wparam.0 as u16);
            let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            if with(|a| a.chart_key(vk)) == Some(true) {
                return LRESULT(0);
            }
            with(|a| {
                // Shift を押していれば、動かす角から
                let (r, c) = if shift { a.end } else { a.cur };
                let step = |a: &mut App, dr: i64, dc: i64| {
                    let (nr, nc) = if ctrl {
                        a.edge((r, c), dr, dc)
                    } else {
                        a.step_from((r, c), dr, dc)
                    };
                    a.move_to(nr, nc, shift);
                };
                match vk {
                    VK_UP => step(a, -1, 0),
                    VK_DOWN => step(a, 1, 0),
                    VK_LEFT => step(a, 0, -1),
                    VK_RIGHT => step(a, 0, 1),
                    VK_PRIOR => {
                        let p = a.visible_rows();
                        a.top = a.top.saturating_sub(p);
                        a.move_to(r.saturating_sub(p), c, shift);
                    }
                    VK_NEXT => {
                        let p = a.visible_rows();
                        a.top += p;
                        a.move_to(r + p, c, shift);
                    }
                    VK_HOME if ctrl => a.move_to(0, 0, shift),
                    VK_HOME => a.move_to(r, 0, shift),
                    VK_END if ctrl => {
                        let (rows, cols) = a.sheet().extent();
                        a.move_to(rows.saturating_sub(1), cols.saturating_sub(1), shift);
                    }
                    VK_TAB | VK_RETURN => {
                        let d = if shift { -1 } else { 1 };
                        if vk == VK_TAB {
                            a.advance(0, d);
                        } else if !a.clip_enter() {
                            a.advance(d, 0);
                        }
                    }
                    VK_F2 => a.begin_edit(None),
                    VK_DELETE => a.clear_selection(),
                    VK_ESCAPE if !a.clip_forget() && !a.one_cell() => {
                        a.move_to(a.cur.0, a.cur.1, false);
                    }
                    _ => {}
                }
            });
            LRESULT(0)
        }
        // Alt+Shift+=（オート SUM）
        WM_SYSCHAR if wparam.0 == '=' as usize => {
            command(ID_AUTO_SUM);
            LRESULT(0)
        }
        // BackSpace: 空にして入力を始める
        WM_CHAR if wparam.0 == 8 => {
            with(|a| {
                if a.picked().is_empty() {
                    a.begin_edit(Some(""));
                }
            });
            LRESULT(0)
        }
        WM_CHAR => {
            let ch = wparam.0 as u32;
            if ch >= 0x20
                && ch != 0x7F
                && let Some(c) = char::from_u32(ch)
            {
                let mut b = [0u8; 4];
                let s = c.encode_utf8(&mut b).to_owned();
                with(|a| {
                    if !a.chart_char(&s) {
                        a.begin_edit(Some(&s));
                    }
                });
            }
            LRESULT(0)
        }
        WM_IME_STARTCOMPOSITION => {
            // 日本語の入力を始めたら、セルの編集を始めて IME の入力を編集の欄に移す
            with(|a| {
                if !a.chart_char("") {
                    a.begin_edit(Some(""));
                }
            });
            default_proc(hwnd, msg, wparam, lparam)
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            with(|a| a.invalidate());
            LRESULT(0)
        }
        WM_CONTEXTMENU => {
            let (x, y) = mouse_pos(lparam);
            if chartui::context_menu(hwnd, x, y) {
                return LRESULT(0);
            }
            unsafe {
                if let Ok(menu) = CreatePopupMenu() {
                    let whole = with(|a| a.whole).unwrap_or_default();
                    let mut list = cell_menu(whole);
                    if with(|a| a.pivot_here().is_some()) == Some(true) {
                        list.extend(pivotui::CELL_MENU);
                    }
                    for (id, t) in list {
                        if id == 0 {
                            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                        } else {
                            let _ = AppendMenuW(menu, MF_STRING, id as usize, &HSTRING::from(t));
                        }
                    }
                    let mut pt = POINT { x, y };
                    if x == -1 && y == -1 {
                        // キーボードから: アクティブなセルの下
                        if let Some(Some(r)) = with(|a| a.cell_rect_px(a.cur.0, a.cur.1)) {
                            pt = POINT {
                                x: r.left,
                                y: r.bottom,
                            };
                        }
                        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut pt);
                    }
                    let cmd = TrackPopupMenu(
                        menu,
                        TPM_RETURNCMD | TPM_RIGHTBUTTON,
                        pt.x,
                        pt.y,
                        Some(0),
                        hwnd,
                        None,
                    );
                    let _ = DestroyMenu(menu);
                    if cmd.0 > 0 {
                        command(cmd.0 as u16);
                    }
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            unsafe {
                let _ = ReleaseCapture();
            }
            let Some((target, dates)) = with(|a| a.take_right_fill()).flatten() else {
                return default_proc(hwnd, msg, wparam, lparam);
            };
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            match fillhandle::options_menu(hwnd, pt.x, pt.y, dates, 0) {
                Some(id) => {
                    with(|a| a.right_fill(target, id));
                }
                None => set_status("準備完了"),
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let (x, y) = mouse_pos(lparam);
            if with(|a| a.chart_right_down(x, y)) == Some(true) {
                unsafe {
                    let _ = SetFocus(Some(hwnd));
                }
                return LRESULT(0);
            }
            // 右ボタンでフィルハンドルをドラッグ（離すと仕方のメニュー）
            if with(|a| a.handle_down(x, y, false, false, true)) == Some(true) {
                unsafe {
                    let _ = SetFocus(Some(hwnd));
                    SetCapture(hwnd);
                }
                return LRESULT(0);
            }
            with(|a| {
                let (row, col) = a.hit(x, y);
                let (t, l, b, rr) = a.selection();
                let (rows, cols) = a.sheet().extent();
                match (row, col) {
                    (Some(r), Some(c)) => {
                        if !((t..=b).contains(&r) && (l..=rr).contains(&c)) {
                            a.move_to(r, c, false);
                        }
                        return;
                    }
                    // 見出し: 選んでいなければ、その列・行を選ぶ
                    (None, Some(c)) if !(a.whole.0 && (l..=rr).contains(&c)) => {
                        a.select((0, c), (rows.max(1) - 1, c));
                        a.whole = (true, false);
                    }
                    (Some(r), None) if !(a.whole.1 && (t..=b).contains(&r)) => {
                        a.select((r, 0), (r, cols.max(1) - 1));
                        a.whole = (false, true);
                    }
                    _ => return,
                }
                a.sync_formula();
                a.invalidate();
            });
            let _ = ScreenToClient;
            LRESULT(0)
        }
        _ => default_proc(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_help_exposes_shared_connection_manager_and_diagnostics() {
        unsafe {
            let menu = create_menu().unwrap();
            // Menu command lookup recursively visits the Help submenu.
            for id in [crate::sites::ID_MANAGE, 62004, 62005, 62006] {
                assert_ne!(GetMenuState(menu, id as u32, MF_BYCOMMAND), u32::MAX);
            }
            DestroyMenu(menu).unwrap();
        }
    }

    #[test]
    fn tsv_parsing() {
        assert_eq!(
            parse_tsv("a\tb\r\n\"x\ty\"\t\"q\"\"q\"\r\n"),
            vec![vec!["a", "b"], vec!["x\ty", "q\"q"]]
        );
        assert_eq!(parse_tsv("1\t2"), vec![vec!["1", "2"]]);
        assert_eq!(parse_tsv("\"改\n行\"\tz\n"), vec![vec!["改\n行", "z"]]);
    }

    #[test]
    fn transposes_pasted_tables() {
        let s = |v: &str| Some(v.to_owned());
        assert_eq!(
            transpose_rows(parse_tsv("a\tb\tc\n1\t2\t3\n")),
            vec![
                vec![s("a"), s("1")],
                vec![s("b"), s("2")],
                vec![s("c"), s("3")]
            ]
        );
        // 長さの違う行: 短い行の先は穴（貼り付けない）
        assert_eq!(
            transpose_rows(parse_tsv("a\tb\tc\n1\n")),
            vec![vec![s("a"), s("1")], vec![s("b")], vec![s("c")]]
        );
        assert_eq!(
            transpose_rows(parse_tsv("a\n1\tx\n")),
            vec![vec![s("a"), s("1")], vec![None, s("x")]]
        );
        // 1 行は 1 列に
        assert_eq!(
            transpose_rows(parse_tsv("=A1*2\t\"x\ty\"")),
            vec![vec![s("=A1*2")], vec![s("x\ty")]]
        );
        assert!(transpose_rows(Vec::new()).is_empty());
    }

    #[test]
    fn date_formulas_get_a_format() {
        assert_eq!(formula_format("=today()"), Some("yyyy/m/d"));
        assert_eq!(formula_format("=NOW()"), Some("yyyy/m/d h:mm"));
        assert_eq!(formula_format("=YEAR(TODAY())"), None);
        assert_eq!(formula_format("=TODAY()+1"), None);
        assert_eq!(formula_format("=("), None);
    }

    #[test]
    fn entries_and_display() {
        let sys = DateSystem::D1900;
        assert_eq!(parse_entry("123", sys), Value::Number(123.0));
        assert_eq!(parse_entry("'123", sys), Value::text("123"));
        assert_eq!(
            parse_entry("#N/A", sys),
            Value::Error(yy_sheet::CellError::NA)
        );
        assert_eq!(parse_entry("2026/10/7", sys), Value::Number(46302.0));
        let s = display(&Value::Number(46302.0), Some("yyyy/m/d"), 10.0, sys, false);
        assert_eq!((s.text.as_str(), s.align), ("2026/10/7", HAlign::Right));
        let t = display(&Value::Number(1234567890123.0), None, 8.0, sys, false).text;
        assert_eq!(t, "1.23E+12");
        assert_eq!(
            edit_text(&Value::Number(46302.0), Some("yyyy/m/d"), sys),
            "2026/10/7"
        );
        assert_eq!(edit_text(&Value::text("00123"), None, sys), "00123");
        assert_eq!(edit_text(&Value::text("123"), None, sys), "'123");
    }
}

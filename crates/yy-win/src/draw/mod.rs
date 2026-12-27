//! Native yydraw shell; the same portable scene is used on screen and during export.
mod arrange;
mod association;
mod chrome;
mod colors;
mod connection_points;
mod features;
mod interaction;
mod layers;
mod mcp;
mod paint;
mod palette;
mod panel;
mod sheet;
mod styles;
mod wire;
mod work;
use crate::util::{error_box, info_box};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET,
            DeleteObject, EndPaint, FF_DONTCARE, HFONT, HGDIOBJ, InvalidateRect,
            OUT_DEFAULT_PRECIS, PAINTSTRUCT,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree,
            },
            LibraryLoader::GetModuleHandleW,
        },
        UI::{
            Controls::*,
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                SetProcessDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::*,
            Shell::{
                Common::COMDLG_FILTERSPEC, DragAcceptFiles, DragFinish, DragQueryFileW,
                FileOpenDialog, FileSaveDialog, HDROP, IFileOpenDialog, IFileSaveDialog,
                SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, Result, w},
};
use yy_draw::{
    guides::{Guides, Targets},
    render::{Export, Renderer},
    *,
};

const CLASS: PCWSTR = w!("YYDrawFrame");
const NEW: u16 = 1;
const OPEN: u16 = 2;
const SAVE: u16 = 3;
const SAVE_AS: u16 = 4;
const SVG: u16 = 5;
const PNG: u16 = 6;
const DRAWIO: u16 = 71;
const RESET_ROUTE: u16 = 72;
const CURVE: u16 = 78;
/// 表示移動ツール（左ドラッグで方眼紙ごと表示をずらす）
const PAN: u16 = 87;
const MARKDOWN: u16 = 140;
const IMPORT: u16 = 7;
const CLOSE: u16 = 8;
const UNDO: u16 = 10;
const REDO: u16 = 11;
const DELETE: u16 = 12;
const DUPLICATE: u16 = 13;
const SELECT_ALL: u16 = 14;
const SELECT: u16 = 15;
const STRAIGHT: u16 = 16;
const ORTHO: u16 = 17;
const GRID: u16 = 18;
const SNAP: u16 = 19;
const JUMPS: u16 = 20;
const FIT: u16 = 21;
const APPLY: u16 = 22;
const GROUP: u16 = 23;
const UNGROUP: u16 = 24;
const FRONT: u16 = 25;
const BACK: u16 = 26;
const ALIGN_LEFT: u16 = 27;
const ALIGN_TOP: u16 = 28;
const CENTER_X: u16 = 29;
const DISTRIBUTE: u16 = 30;
const ALIGN_RIGHT: u16 = 43;
const ALIGN_BOTTOM: u16 = 44;
const CENTER_Y: u16 = 45;
const DISTRIBUTE_Y: u16 = 46;
const ALIGN_SELECTION: u16 = 47;
const ALIGN_PAGE: u16 = 48;
const FLIP_H: u16 = 49;
const FLIP_V: u16 = 69;
const HELP: u16 = 31;
const COPY: u16 = 32;
const PASTE: u16 = 33;
const CUT: u16 = 34;
const EXPORT_OPTIONS: u16 = 35;
const CANCEL: u16 = 64;
const PAGES: u16 = 103;
const WORK_TIMER: usize = 701;
const PALETTE: u16 = 100;
const TABS: u16 = 101;
const FILTER: u16 = 102;
const LABEL: u16 = 110;
const PROP: u16 = 120;
const FIELDS: &[&str] = &[
    "X",
    "Y",
    "幅",
    "高さ",
    "文字の大きさ",
    "塗り",
    "線",
    "線幅",
    "交差",
    "角の形",
    "角の半径",
    "文字の位置",
    "文字の基準",
    "文字色",
    "線の形",
    "アイコンの色",
];
/// 選択肢から選ぶ欄（交差・角の形・文字の位置・文字の基準・線の形）。
const CHOICE_FIELDS: [usize; 5] = [8, 9, 11, 12, 14];
/// 線が交差したときの跨ぎ方
const JUMP_NAMES: [&str; 3] = ["自動", "優先して跨ぐ", "跨がない"];
const LINE_SHAPES: [&str; 3] = ["直交", "直線（斜め可）", "曲線"];
fn choices(field: usize) -> Vec<&'static str> {
    match field {
        8 => JUMP_NAMES.to_vec(),
        9 => vec!["尖角", "丸角"],
        11 => LABEL_POSITIONS.iter().map(|p| p.1).collect(),
        12 => ANCHORS.iter().map(|a| a.1).collect(),
        _ => LINE_SHAPES.to_vec(),
    }
}
#[derive(Clone, Copy)]
enum Tool {
    Select,
    Shape(Shape),
    Icon(Id),
    LibraryIcon(Id),
    CatalogIcon(usize),
    Connect(bool),
    /// 左ドラッグで表示を移動する
    Pan,
}
/// 表示移動ツールの案内
const PAN_HINT: &str = "ドラッグで表示（方眼紙）を移動 / Esc: 選択ツールへ戻る / ホイール・中ボタン・Space+ドラッグでも移動できます";
/// 線のツールの案内
const CONNECT_HINT: &str =
    "ドラッグで接続 / Shift: 上下左右 / Shift+Tab: 折れ点 / Backspace: 折れ点を戻す";
struct Tab {
    uid: u64,
    doc: Document,
    saved: Document,
    path: Option<PathBuf>,
    /// 読み込んだ draw.io 形式のファイル。タブの名前と保存先の候補にだけ使い、上書きしない。
    imported: Option<PathBuf>,
    history: History,
    selected: Vec<Id>,
    zoom: f64,
    origin: Point,
    /// グループの編集中（そのグループだけを表示・編集する）。
    editing: Option<layers::Editing>,
}
impl Tab {
    fn new(doc: Document, path: Option<PathBuf>) -> Self {
        Self {
            uid: NEXT_TAB.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            saved: doc.clone(),
            doc,
            path,
            imported: None,
            history: History::default(),
            selected: vec![],
            zoom: 1.,
            origin: Point::new(-24., -24.),
            editing: None,
        }
    }
    fn dirty(&self) -> bool {
        self.doc != self.saved
    }
}
enum Drag {
    Waypoint {
        before: Document,
        id: Id,
        index: usize,
    },
    Endpoint {
        before: Document,
        id: Id,
        start: bool,
        /// つなげる線（最初に要るときに求める）。
        lines: Option<yy_draw::nesting::LineTargets>,
    },
    Move {
        before: Document,
        start: Point,
        selection: editing::MoveSelection,
        /// 動かす図形の枠と、揃える相手（最初に要るときに求める）。
        targets: Option<Option<(Rect, Targets)>>,
    },
    Resize {
        before: Document,
        id: Id,
        handle: editing::Handle,
        targets: Option<Targets>,
    },
    Tail {
        before: Document,
        id: Id,
    },
    /// 回転のつまみで図形を回す。
    Rotate {
        before: Document,
        id: Id,
    },
    Pan {
        start: Point,
        origin: Point,
    },
    Box {
        start: Point,
        current: Point,
    },
    Connect {
        start: Endpoint,
        draft: drawing::Draft,
        orthogonal: bool,
    },
    /// 線の区間をつかんで折れる位置を動かす。
    Segment {
        before: Document,
        id: Id,
        segment: usize,
    },
}
struct App {
    hwnd: HWND,
    tabs: Vec<Tab>,
    tab: usize,
    tool: Tool,
    drag: Option<Drag>,
    renderer: Renderer,
    routing: router::Cache,
    painter: paint::Painter,
    palette: HWND,
    palette_tools: Vec<Tool>,
    palette_state: palette::State,
    filter: HWND,
    tabs_hwnd: HWND,
    label: HWND,
    fields: Vec<HWND>,
    controls: Vec<(HWND, i32, i32, i32, i32)>,
    font: HFONT,
    width: i32,
    height: i32,
    dpi: f64,
    dirty: bool,
    pixels: Vec<u8>,
    pixsize: (u32, u32),
    pixel_revision: u64,
    image_camera: Option<interaction::Camera>,
    image_uid: u64,
    view_deadline: Option<std::time::Instant>,
    zoom_motion: Option<interaction::ZoomMotion>,
    fill_color: u32,
    line_color: u32,
    text_color: u32,
    /// 接続点からドラッグして引く線を直交線にするか（直線ツールで斜めにできる）。
    orthogonal_lines: bool,
    /// 線を曲線で引く（直線・直交線のツールで切り替える）。
    curved_lines: bool,
    markdown_check: HWND,
    layer_list: HWND,
    /// 一覧に出しているレイヤー（変わったときだけ作り直す）。
    layer_shown: Option<(Vec<Layer>, Id, u64)>,
    layer_updating: bool,
    rounded_lines: bool,
    corner_radius: f64,
    layout_reference: layout::Reference,
    pending_connector: Option<(u64, Id)>,
    hover_node: Option<Id>,
    hover_port: Option<Endpoint>,
    custom_colors: [windows::Win32::Foundation::COLORREF; 16],
    sprite: Option<work::Sprite>,
    preview_visible: bool,
    preview_ids: std::collections::HashSet<Id>,
    drag_offset: Point,
    property_dirty: bool,
    property_values: Vec<String>,
    property_label: String,
    updating: bool,
    clipboard: Option<(Document, Vec<Id>)>,
    transparent: bool,
    export_grid: bool,
    export_scale: f64,
    export_scope: u16,
    export_text: bool,
    export_margin: f64,
    export_color: u32,
    library: Document,
    work: Option<yy_draw::jobs::Task<work::Outcome>>,
    mcp_reply: Option<crate::mcp::Reply>,
    frame: Option<(u64, yy_draw::jobs::Task<work::Frame>)>,
    /// 描画中の画像がどの文書タブのものか
    frame_uid: u64,
    revision: u64,
    close_after: Option<u64>,
    closing_all: bool,
    guides: Guides,
    /// 配置ガイドを使うか
    smart_guides: bool,
    chrome: chrome::State,
    panel: panel::State,
    small_font: HFONT,
    pending_error: Option<String>,
}
static NEXT_TAB: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
thread_local! {static APP:RefCell<Option<App>>=const{RefCell::new(None)};}
fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}
fn point(lp: LPARAM) -> Point {
    Point::new(
        (lp.0 as u16 as i16) as f64,
        ((lp.0 >> 16) as u16 as i16) as f64,
    )
}
fn key(v: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(v.0 as i32) < 0 }
}

pub fn run_draw(initial: Option<PathBuf>) -> Result<()> {
    run_draw_at(initial, None)
}

pub fn run_draw_at(initial: Option<PathBuf>, focus: Option<(usize, Id)>) -> Result<()> {
    run_mode(initial, focus, false)
}

pub fn run_draw_mcp(initial: Option<PathBuf>) -> Result<()> {
    run_mode(initial, None, true)
}

fn run_mode(initial: Option<PathBuf>, focus: Option<(usize, Id)>, serve_mcp: bool) -> Result<()> {
    crate::crash::install("yydraw");
    crate::util::set_app_name("yydraw");
    let result = run(initial, focus, serve_mcp);
    crate::crash::clean_exit();
    result
}
fn run(initial: Option<PathBuf>, focus: Option<(usize, Id)>, serve_mcp: bool) -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let ic = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TAB_CLASSES,
        };
        let _ = InitCommonControlsEx(&ic);
        crate::font::register_gdi();
        let instance = GetModuleHandleW(None)?;
        let (large, small) = crate::app_icons(instance.into());
        let class = WNDCLASSEXW {
            style: CS_DBLCLKS,
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            hInstance: instance.into(),
            lpfnWndProc: Some(proc),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: large,
            hIconSm: small,
            ..Default::default()
        };
        RegisterClassExW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("yydraw"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1200,
            820,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let (config, _) = yy_config::Config::load();
        let doc = Document {
            font_family: config.editor.font_family,
            font_size: f64::from(config.editor.font_size) * 96. / 72.,
            ..Default::default()
        };
        let mut app = App::new(hwnd, doc, None)?;
        app.create_controls()?;
        SetMenu(hwnd, Some(menu()?))?;
        app.refresh_tabs();
        app.properties();
        app.layout();
        APP.with(|a| *a.borrow_mut() = Some(app));
        SetTimer(Some(hwnd), WORK_TIMER, 16, None);
        DragAcceptFiles(hwnd, true);
        let _ = ShowWindow(hwnd, SW_SHOW);
        if let Some(path) = initial {
            open_path_at(path, focus);
        }
        if serve_mcp {
            crate::mcp::start(hwnd, "yydraw", mcp::tools(), mcp::call, mcp::status)?;
            mcp::title(hwnd);
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let is_edit = with(|a| {
                a.label == msg.hwnd
                    || a.fields.contains(&msg.hwnd)
                    || a.filter == msg.hwnd
                    || a.palette == msg.hwnd
                    || a.palette_state.category == msg.hwnd
            })
            .unwrap_or(false);
            let cancel_drag = msg.wParam.0 == VK_ESCAPE.0 as usize
                && with(|a| a.drag.is_some() || a.palette_state.drag.is_some()).unwrap_or(false);
            if msg.message == WM_KEYDOWN
                && (!is_edit || cancel_drag)
                && shortcut(hwnd, msg.wParam.0 as u16)
            {
                continue;
            }
            // 値の欄の Enter、文字の欄の Ctrl+Enter で反映する
            if msg.message == WM_KEYDOWN
                && msg.wParam.0 == VK_RETURN.0 as usize
                && with(|a| a.fields.contains(&msg.hwnd) || a.label == msg.hwnd && key(VK_CONTROL))
                    .unwrap_or(false)
            {
                command(hwnd, APPLY);
                continue;
            }
            if msg.message == WM_KEYUP && msg.wParam.0 == VK_SHIFT.0 as usize {
                with(|a| a.refresh_wire_constraint());
            }
            // Space を押している間は、キャンバスの上で手のひらの形にする
            if (msg.message == WM_KEYDOWN || msg.message == WM_KEYUP)
                && msg.wParam.0 == VK_SPACE.0 as usize
                && !is_edit
                && !with(|a| a.pan_cursor()).unwrap_or(true)
            {
                let _ = SetCursor(LoadCursorW(None, IDC_ARROW).ok());
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        APP.with(|a| {
            if let Some(a) = a.borrow_mut().take() {
                let _ = DeleteObject(HGDIOBJ(a.font.0));
                let _ = DeleteObject(HGDIOBJ(a.small_font.0));
            }
        });
    }
    Ok(())
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        crate::mcp::REQUEST => {
            crate::mcp::dispatch();
            LRESULT(0)
        }
        crate::mcp::DISCONNECTED => {
            crate::mcp::disconnected();
            mcp::title(hwnd);
            if with(|a| {
                a.work.is_none()
                    && !a.property_dirty
                    && a.drag.is_none()
                    && a.tabs.iter().all(|t| !t.dirty() && t.editing.is_none())
            })
            .unwrap_or(false)
            {
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_MEASUREITEM => {
            let item = unsafe { &mut *(lp.0 as *mut MEASUREITEMSTRUCT) };
            if item.CtlID == u32::from(PALETTE) {
                item.itemHeight = unsafe { GetDpiForWindow(hwnd) } * 64 / 96;
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_DRAWITEM => {
            let item = unsafe { &*(lp.0 as *const DRAWITEMSTRUCT) };
            if item.CtlID == u32::from(PALETTE) {
                with(|a| a.draw_palette_item(item));
                return LRESULT(1);
            }
            if [colors::FILL, colors::LINE, colors::TEXT, colors::ICON]
                .contains(&(item.CtlID as u16))
            {
                with(|a| a.draw_color_button(item));
                return LRESULT(1);
            }
            if item.CtlType == ODT_BUTTON {
                with(|a| a.draw_icon_button(item));
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        // 見出し・チェックボックスの地の色を窓に合わせる
        WM_CTLCOLORSTATIC => unsafe {
            use windows::Win32::Graphics::Gdi::*;
            let dc = HDC(wp.0 as *mut _);
            let back = colors::colorref(chrome::BACK_COLOR);
            SetBkColor(dc, back);
            SetTextColor(dc, colors::colorref(0x243044));
            SetDCBrushColor(dc, back);
            LRESULT(GetStockObject(DC_BRUSH).0 as isize)
        },
        WM_INITMENUPOPUP => {
            with(|a| a.update_menu(HMENU(wp.0 as *mut _)));
            LRESULT(0)
        }
        WM_CONTEXTMENU => {
            arrange::context_menu(hwnd, point(lp));
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wp.0 as u16;
            let notification = (wp.0 >> 16) as u16;
            if (id == FILTER && notification == EN_CHANGE as u16)
                || (id == palette::CATEGORY && notification == CBN_SELCHANGE as u16)
            {
                with(|a| a.rebuild_palette());
            } else if id == PALETTE && notification == LBN_SELCHANGE as u16 {
                with(|a| a.choose_palette());
            } else if id == MARKDOWN && notification == BN_CLICKED as u16 {
                with(|a| a.toggle_markdown());
            } else if (id == LABEL || (PROP..PROP + FIELDS.len() as u16).contains(&id))
                && (notification == EN_CHANGE as u16 || notification == CBN_SELCHANGE as u16)
            {
                with(|a| {
                    if !a.updating {
                        a.property_dirty = true;
                        // 文字の位置・基準・線の形は選んだらすぐ反映する
                        if notification == CBN_SELCHANGE as u16
                            && [8, 9, 11, 12, 14].contains(&usize::from(id - PROP))
                            && a.apply_properties()
                        {
                            a.properties();
                        }
                    }
                });
            } else if id == LABEL || (PROP..PROP + FIELDS.len() as u16).contains(&id) {
                // 欄を離れたら反映する
                if notification == EN_KILLFOCUS as u16 {
                    with(|a| a.apply_properties());
                }
            } else if id != 0 && !App::popup(hwnd, id) {
                command(hwnd, id);
            }
            LRESULT(0)
        }
        WM_NOTIFY => {
            let header = unsafe { &*(lp.0 as *const NMHDR) };
            if header.idFrom == layers::LIST as usize {
                return with(|a| a.layer_notify(header, lp)).unwrap_or(LRESULT(0));
            }
            if header.idFrom == panel::TABS_ID as usize && header.code == TCN_SELCHANGE {
                with(|a| a.choose_panel());
            }
            if header.idFrom == PAGES as usize && header.code == TCN_SELCHANGE {
                with(|a| a.choose_page());
            }
            if header.idFrom == PAGES as usize && header.code == NM_RCLICK {
                features::page_menu(hwnd);
                return LRESULT(1);
            }
            if header.idFrom == TABS as usize && header.code == TCN_SELCHANGE {
                with(|a| {
                    a.exit_group();
                    if !a.apply_properties() {
                        unsafe {
                            SendMessageW(a.tabs_hwnd, TCM_SETCURSEL, Some(WPARAM(a.tab)), None);
                        }
                        return;
                    }
                    let i = unsafe { SendMessageW(a.tabs_hwnd, TCM_GETCURSEL, None, None).0 };
                    if i >= 0 && (i as usize) < a.tabs.len() {
                        a.tab = i as usize;
                        a.tool = Tool::Select;
                        a.rebuild_palette();
                        a.properties();
                        a.invalidate();
                    }
                });
            }
            LRESULT(0)
        }
        WM_SIZE => {
            with(|a| {
                a.width = (lp.0 as u16) as i32;
                a.height = ((lp.0 >> 16) as u16) as i32;
                a.layout();
            });
            LRESULT(0)
        }
        WM_TIMER if wp.0 == WORK_TIMER => {
            with(|a| {
                a.tick_zoom(std::time::Instant::now());
            });
            with(|a| {
                a.poll_thumbnails();
                a.poll_chrome();
            });
            let next = with(|a| a.poll_work()).flatten();
            if let Some(next) = next {
                unsafe {
                    let _ = PostMessageW(Some(hwnd), next, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        work::CLOSE_SAVED => {
            close_tab(hwnd);
            LRESULT(0)
        }
        work::ERROR_READY => {
            if let Some(e) = with(|a| a.pending_error.take()).flatten() {
                error_box(hwnd, &e);
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let info = unsafe { &mut *(lp.0 as *const MINMAXINFO as *mut MINMAXINFO) };
            let dpi = with(|a| a.dpi).unwrap_or(1.);
            info.ptMinTrackSize.x = (980. * dpi) as i32;
            info.ptMinTrackSize.y = (640. * dpi) as i32;
            LRESULT(0)
        }
        WM_DPICHANGED => {
            with(|a| {
                a.dpi = (wp.0 as u16) as f64 / 96.;
                if let Ok(painter) = paint::Painter::new(a.dpi) {
                    a.painter = painter;
                }
                a.palette_state.dpi_changed();
                a.scale_font();
                a.rebuild_palette();
                a.layout();
            });
            let r = unsafe { &*(lp.0 as *const RECT) };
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
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                BeginPaint(hwnd, &mut ps);
            }
            let error = with(|a| a.paint()).and_then(|r| r.err());
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            if let Some(e) = error {
                with(|a| a.status(&e));
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR
            if wp.0 as *mut std::ffi::c_void == hwnd.0
                && (lp.0 & 0xffff) as u32 == HTCLIENT
                && with(|a| a.pan_cursor()).unwrap_or(false) =>
        {
            LRESULT(1)
        }
        WM_LBUTTONDOWN => {
            with(|a| a.down(point(lp), false));
            LRESULT(0)
        }
        WM_MBUTTONDOWN => {
            with(|a| a.down(point(lp), true));
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            with(|a| a.motion(point(lp)));
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_MBUTTONUP => {
            with(|a| {
                if !a.finish_palette_drag(point(lp)) {
                    a.up(point(lp));
                }
            });
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            with(|a| {
                let had_palette = a.palette_state.drag.take().is_some();
                let drag = a.drag.take();
                let had_drag = drag.is_some();
                if let Some(
                    Drag::Waypoint { before, .. }
                    | Drag::Segment { before, .. }
                    | Drag::Move { before, .. }
                    | Drag::Resize { before, .. }
                    | Drag::Tail { before, .. }
                    | Drag::Rotate { before, .. }
                    | Drag::Endpoint { before, .. },
                ) = drag
                {
                    a.tabs[a.tab].doc = before;
                    a.drag_offset = Point::default();
                }
                if had_drag || had_palette {
                    a.guides = Guides::default();
                    a.invalidate();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            with(|a| a.double_click(point(lp)));
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            with(|a| {
                let delta = ((wp.0 >> 16) as u16 as i16) as f64;
                let raw = point(lp);
                let mut cursor = windows::Win32::Foundation::POINT {
                    x: raw.x as i32,
                    y: raw.y as i32,
                };
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut cursor);
                }
                a.wheel(
                    Point::new(cursor.x as f64, cursor.y as f64),
                    delta,
                    key(VK_CONTROL),
                    key(VK_SHIFT),
                );
            });
            LRESULT(0)
        }
        WM_DROPFILES => {
            let drop = HDROP(wp.0 as *mut _);
            let len = unsafe { DragQueryFileW(drop, 0, None) };
            let mut buf = vec![0u16; len as usize + 1];
            unsafe {
                DragQueryFileW(drop, 0, Some(&mut buf));
                DragFinish(drop);
            }
            if let Ok(p) = String::from_utf16(&buf[..len as usize]) {
                open_path(hwnd, PathBuf::from(p));
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            with(|a| a.closing_all = true);
            if close_all(hwnd) {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
impl App {
    fn scale_font(&mut self) {
        unsafe {
            let old = [self.font, self.small_font];
            self.make_fonts();
            for h in (self.controls.iter().map(|c| c.0)).chain(self.panel.windows()) {
                SendMessageW(
                    h,
                    WM_SETFONT,
                    Some(WPARAM(self.font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
            for font in old {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
        }
    }
    /// 部品の文字と、図形の一覧の小さい文字。
    fn make_fonts(&mut self) {
        let family = HSTRING::from(&self.tabs[self.tab].doc.font_family);
        let font = |size: f64| unsafe {
            CreateFontW(
                (-(size * self.dpi)) as i32,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                FF_DONTCARE.0 as u32,
                &family,
            )
        };
        (self.font, self.small_font) = (font(13.), font(11.));
    }
    fn new(hwnd: HWND, doc: Document, path: Option<PathBuf>) -> Result<Self> {
        unsafe {
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client)?;
            Ok(Self {
                hwnd,
                tabs: vec![Tab::new(doc, path)],
                tab: 0,
                tool: Tool::Select,
                drag: None,
                renderer: Renderer::new(Some(crate::font::BUNDLED_FONT)),
                routing: router::Cache::default(),
                painter: paint::Painter::new(f64::from(GetDpiForWindow(hwnd)) / 96.)?,
                palette: HWND::default(),
                palette_tools: vec![],
                palette_state: palette::State::default(),
                filter: HWND::default(),
                tabs_hwnd: HWND::default(),
                label: HWND::default(),
                fields: vec![],
                controls: vec![],
                font: HFONT::default(),
                width: client.right.max(1),
                height: client.bottom.max(1),
                dpi: f64::from(GetDpiForWindow(hwnd)) / 96.,
                dirty: true,
                pixels: vec![],
                pixsize: (0, 0),
                pixel_revision: 0,
                image_camera: None,
                image_uid: 0,
                view_deadline: None,
                zoom_motion: None,
                fill_color: 0xf0f6ff,
                line_color: 0x345782,
                text_color: TEXT_COLOR,
                orthogonal_lines: true,
                curved_lines: false,
                markdown_check: HWND::default(),
                layer_list: HWND::default(),
                layer_shown: None,
                layer_updating: false,
                rounded_lines: false,
                corner_radius: 12.,
                layout_reference: layout::Reference::Selection,
                pending_connector: None,
                hover_node: None,
                hover_port: None,
                custom_colors: [windows::Win32::Foundation::COLORREF(0xffffff); 16],
                sprite: None,
                preview_visible: false,
                preview_ids: Default::default(),
                drag_offset: Point::default(),
                property_dirty: false,
                property_values: vec![],
                property_label: String::new(),
                updating: false,
                clipboard: None,
                transparent: true,
                export_grid: false,
                export_scale: 2.,
                export_scope: 61,
                export_text: false,
                export_margin: 16.,
                export_color: 0xffffff,
                library: features::load_library(),
                work: None,
                frame: None,
                frame_uid: 0,
                revision: 0,
                close_after: None,
                closing_all: false,
                guides: Guides::default(),
                smart_guides: chrome::load_guides(),
                chrome: chrome::State::default(),
                panel: panel::State::default(),
                small_font: HFONT::default(),
                pending_error: None,
                mcp_reply: None,
            })
        }
    }

    fn current(&mut self) -> &mut Tab {
        &mut self.tabs[self.tab]
    }
    fn control(
        &mut self,
        class: PCWSTR,
        text: &str,
        id: u16,
        style: WINDOW_STYLE,
        rect: (i32, i32, i32, i32),
    ) -> Result<HWND> {
        unsafe {
            let h = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                &HSTRING::from(text),
                WS_CHILD | WS_VISIBLE | style,
                0,
                0,
                1,
                1,
                Some(self.hwnd),
                Some(HMENU(id as usize as *mut _)),
                None,
                None,
            )?;
            SendMessageW(
                h,
                WM_SETFONT,
                Some(WPARAM(self.font.0 as usize)),
                Some(LPARAM(1)),
            );
            self.controls.push((h, rect.0, rect.1, rect.2, rect.3));
            Ok(h)
        }
    }
    fn create_controls(&mut self) -> Result<()> {
        unsafe {
            self.make_fonts();
            self.create_toolbar()?;
            self.tabs_hwnd = self.control(
                WC_TABCONTROLW,
                "",
                TABS,
                WS_TABSTOP,
                (0, chrome::TOOLBAR, 1000, 27),
            )?;
            self.filter = self.control(
                w!("EDIT"),
                "",
                FILTER,
                WS_BORDER | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                (6, 68, 248, 24),
            )?;
            SendMessageW(
                self.filter,
                EM_SETCUEBANNER,
                Some(WPARAM(1)),
                Some(LPARAM(w!("全図形・アイコンから検索").0 as isize)),
            );
            self.palette = self.control(
                w!("LISTBOX"),
                "",
                PALETTE,
                WS_BORDER
                    | WS_VSCROLL
                    | WINDOW_STYLE(
                        (LBS_NOTIFY | LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_NOINTEGRALHEIGHT)
                            as u32,
                    ),
                (6, palette::LIST_TOP, 248, 600),
            )?;
            self.palette_state.category = self.control(
                w!("COMBOBOX"),
                "",
                palette::CATEGORY,
                WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
                (6, 96, 248, 500),
            )?;
            palette::install(self.palette, self.hwnd);
            self.create_panel()?;
            self.create_status_bar()?;
            self.create_layer_panel()?;
            self.rebuild_palette();
            Ok(())
        }
    }
    fn choose_palette(&mut self) {
        let i = unsafe { SendMessageW(self.palette, LB_GETCURSEL, None, None).0 };
        if i >= 0 {
            let i = i as usize * self.palette_state.columns.max(1) + self.palette_state.column;
            if let Some(tool) = self.palette_tools.get(i) {
                self.tool = *tool;
            }
        }
        self.status("キャンバスをクリックして配置");
    }
    fn layout(&mut self) {
        unsafe {
            for &(h, x, y, w, height) in &self.controls {
                let x = if x < 0 {
                    self.width + (x as f64 * self.dpi) as i32
                } else {
                    (x as f64 * self.dpi) as i32
                };
                let middle = self.width - self.px(chrome::RIGHT);
                let w = if h == self.tabs_hwnd {
                    middle
                } else if h == self.chrome.pages {
                    middle - x - self.px(38)
                } else if h == self.chrome.status {
                    middle - x
                } else {
                    (w as f64 * self.dpi) as i32
                };
                let height = if h == self.palette {
                    (self.height - self.px(palette::LIST_TOP + layers::PANEL + 8)).max(20)
                } else {
                    (height as f64 * self.dpi) as i32
                };
                // y が負なら下端から（レイヤーの一覧）
                let y = if y < 0 {
                    self.height + (y as f64 * self.dpi) as i32
                } else {
                    (y as f64 * self.dpi) as i32
                };
                let _ = MoveWindow(h, x, y, w.max(1), height, true);
            }
        }
        self.layout_panel();
        self.invalidate();
    }
    fn viewport(&self) -> (i32, i32, u32, u32) {
        let l = (palette::WIDTH as f64 * self.dpi) as i32;
        let top = self.px(chrome::TOP);
        let w = (self.width - l - self.px(chrome::RIGHT)).max(1) as u32;
        let bottom = self.px(chrome::STATUS + chrome::PAGE_ROW);
        let h = (self.height - top - bottom).max(1) as u32;
        (l, top, w, h)
    }
    /// 画面に見えている文書の範囲。
    fn visible_rect(&self) -> Option<Rect> {
        let (_, _, w, h) = self.viewport();
        let tab = &self.tabs[self.tab];
        let scale = self.dpi * tab.zoom;
        Some(Rect {
            x: tab.origin.x,
            y: tab.origin.y,
            w: f64::from(w) / scale,
            h: f64::from(h) / scale,
        })
    }
    fn document_point(&self, p: Point) -> Point {
        let (l, t, _, _) = self.viewport();
        let tab = &self.tabs[self.tab];
        let scale = self.dpi * tab.zoom;
        Point::new(
            (p.x - l as f64) / scale + tab.origin.x,
            (p.y - t as f64) / scale + tab.origin.y,
        )
    }
    fn invalidate(&mut self) {
        self.zoom_motion = None;
        self.view_deadline = None;
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        // 形を変え続けるドラッグ中は描画を取り消さない。取り消すとマウスが止まるまで
        // 1 枚も描き終わらず、図形が追従しないため、描き終えた画像から順に見せる。
        if let Some((_, task)) = &self.frame
            && !self.live_edit()
        {
            task.control.cancel();
        }
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }
    /// サイズ変更・尻尾・途中点・線の端のドラッグ中（毎回の移動で文書が変わる）
    pub(super) fn live_edit(&self) -> bool {
        matches!(
            self.drag,
            Some(
                Drag::Resize { .. }
                    | Drag::Tail { .. }
                    | Drag::Rotate { .. }
                    | Drag::Waypoint { .. }
                    | Drag::Segment { .. }
                    | Drag::Endpoint { .. }
            )
        )
    }
    fn invalidate_overlay(&self) {
        let (l, t, w, h) = self.viewport();
        let r = RECT {
            left: l,
            top: t,
            right: l + w as i32,
            bottom: t + h as i32,
        };
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), Some(&r), false);
        }
    }
    /// 表示を移動できる状態でキャンバスの上にいれば、カーソルを手のひら（移動中は十字矢印）にする。
    fn pan_cursor(&self) -> bool {
        let dragging = matches!(self.drag, Some(Drag::Pan { .. }));
        if !dragging && !matches!(self.tool, Tool::Pan) && !key(VK_SPACE) {
            return false;
        }
        let mut p = windows::Win32::Foundation::POINT::default();
        unsafe {
            if GetCursorPos(&mut p).is_err()
                || !windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut p).as_bool()
            {
                return false;
            }
        }
        let (l, t, w, h) = self.viewport();
        if !dragging && (p.x < l || p.y < t || p.x > l + w as i32 || p.y > t + h as i32) {
            return false;
        }
        unsafe {
            let cursor = LoadCursorW(None, if dragging { IDC_SIZEALL } else { IDC_HAND });
            SetCursor(cursor.ok());
        }
        true
    }
    fn refresh_tabs(&mut self) {
        self.show_tabs();
        self.refresh_pages();
        self.refresh_layers();
        self.status(if self.tabs[self.tab].editing.is_some() {
            "グループを編集中 / Esc・空白をダブルクリックで終了"
        } else {
            match self.tool {
                Tool::Pan => PAN_HINT,
                Tool::Connect(_) => CONNECT_HINT,
                _ => "ドラッグで範囲選択 / Space+ドラッグ・中ボタン・ホイールで表示を移動 / Ctrl+ホイールで拡大縮小 / F1 操作ガイド",
            }
        });
    }
    fn paint(&mut self) -> std::result::Result<(), String> {
        let (l, t, w, h) = self.viewport();
        if self.frame_ready() && self.frame.is_none() {
            let tab = &self.tabs[self.tab];
            let scale = self.dpi * tab.zoom;
            let options = Export {
                bounds: Rect {
                    x: tab.origin.x - interaction::OVERSCAN / scale,
                    y: tab.origin.y - interaction::OVERSCAN / scale,
                    w: (w as f64 + 2. * interaction::OVERSCAN) / scale,
                    h: (h as f64 + 2. * interaction::OVERSCAN) / scale,
                },
                // 白地と方眼は画面側（GPU）で描く。CPU では図形・線だけを透明の上に描き、
                // 編集のたびに方眼を描き直す手間を省く。
                background: None,
                grid: false,
                text: false,
                selected: tab.selected.clone(),
            };
            // グループの編集中はそのグループだけを描く
            let (doc, moving) = if let Some(Drag::Move { before, .. }) = &self.drag {
                let doc = match &tab.editing {
                    Some(e) => before.isolate(e.group),
                    None => before.clone(),
                };
                (doc, Some(tab.selected.clone()))
            } else {
                (tab.view(), None)
            };
            let renderer = self.renderer.clone();
            let revision = self.revision;
            self.frame_uid = tab.uid;
            self.frame = Some((
                revision,
                yy_draw::jobs::Task::spawn(move |control| {
                    work::draw_frame(&renderer, doc, options, scale, moving, control)
                }),
            ));
            self.dirty = false;
        }
        let arrow_preview = self.arrow_preview();
        let tab = &self.tabs[self.tab];
        let scale = self.dpi * tab.zoom;
        let screen = |p: Point| {
            Point::new(
                (p.x - tab.origin.x) * scale + l as f64,
                (p.y - tab.origin.y) * scale + t as f64,
            )
        };
        let page = tab.doc.page_bounds();
        let corners = [
            Point::new(page.x, page.y),
            Point::new(page.x + page.w, page.y),
            Point::new(page.x + page.w, page.y + page.h),
            Point::new(page.x, page.y + page.h),
        ];
        let mut overlay: Vec<_> = (0..4)
            .map(|i| (screen(corners[i]), screen(corners[(i + 1) % 4]), 0xb7bfcc))
            .collect();
        // 容器の折りたたみのつまみ
        if tab.zoom >= 0.4 {
            for (group, r) in tab.folds() {
                let (a, b) = (
                    screen(Point::new(r.x, r.y)),
                    screen(Point::new(r.x + r.w, r.y + r.h)),
                );
                let (x, y) = ((a.x + b.x) / 2., (a.y + b.y) / 2.);
                if b.x < l as f64
                    || b.y < t as f64
                    || a.x > (l + w as i32) as f64
                    || a.y > (t + h as i32) as f64
                {
                    continue;
                }
                let gap = 3. * self.dpi;
                let mut line = |x0, y0, x1, y1| {
                    overlay.push((Point::new(x0, y0), Point::new(x1, y1), 0x66758a));
                };
                line(a.x, a.y, b.x, a.y);
                line(b.x, a.y, b.x, b.y);
                line(b.x, b.y, a.x, b.y);
                line(a.x, b.y, a.x, a.y);
                line(a.x + gap, y, b.x - gap, y);
                if tab.doc.groups.get(&group).is_some_and(|g| g.folded) {
                    line(x, a.y + gap, x, b.y - gap);
                }
            }
        }
        if let Some(Drag::Box { start, current }) = self.drag {
            let corners = [
                start,
                Point::new(current.x, start.y),
                current,
                Point::new(start.x, current.y),
            ];
            overlay.extend(
                (0..4).map(|i| (screen(corners[i]), screen(corners[(i + 1) % 4]), 0x3974d7)),
            );
        }
        let origin = screen(Point::default());
        let show_image = self.image_uid == tab.uid;
        overlay.push((
            Point::new(origin.x, t as f64),
            Point::new(origin.x, (t + h as i32) as f64),
            0x85a8bc,
        ));
        overlay.push((
            Point::new(l as f64, origin.y),
            Point::new((l + w as i32) as f64, origin.y),
            0x85a8bc,
        ));
        if self.preview_visible && show_image {
            let doc = tab.doc.shown();
            self.routing.prepare(&doc);
            for c in &doc.connectors {
                if self.preview_ids.contains(&c.id) {
                    let route = self.routing.route(c);
                    overlay.extend(
                        route
                            .points
                            .windows(2)
                            .map(|p| (screen(p[0]), screen(p[1]), c.color)),
                    );
                }
            }
        }
        let sprite = if let Some(drag) = &self.palette_state.drag
            && drag.active
        {
            self.palette_state
                .thumbs
                .get(&drag.key)
                .map(|thumb| paint::Layer {
                    pixels: &thumb.pixels,
                    size: (thumb.size, thumb.size),
                    position: screen(Point::new(drag.ghost().x, drag.ghost().y)),
                    destination: (drag.ghost().w * scale, drag.ghost().h * scale),
                    key: format!("palette:{}:{}", drag.key, thumb.size),
                    opacity: 0.8,
                })
        } else if self.preview_visible && show_image {
            self.sprite.as_ref().map(|sprite| paint::Layer {
                pixels: &sprite.pixels,
                size: sprite.size,
                position: screen(Point::new(
                    sprite.bounds.x + self.drag_offset.x,
                    sprite.bounds.y + self.drag_offset.y,
                )),
                destination: (sprite.bounds.w * scale, sprite.bounds.h * scale),
                key: format!("move:{}", self.pixel_revision),
                opacity: 1.,
            })
        } else {
            None
        };
        let visible = origin.x >= l as f64
            && origin.x < (l + w as i32) as f64
            && origin.y >= t as f64
            && origin.y < (t + h as i32) as f64;
        let origin_label = if visible {
            "原点 (0, 0)  X →  Y ↓".to_owned()
        } else {
            format!(
                "原点 (0, 0) は左上から X={:.0}, Y={:.0} px",
                origin.x - l as f64,
                origin.y - t as f64
            )
        };
        let camera = interaction::Camera {
            origin: tab.origin,
            scale,
        };
        let cached = self.image_camera.unwrap_or(camera);
        let ratio = scale / cached.scale;
        let view = paint::View {
            viewport: Rect {
                x: l as f64,
                y: t as f64,
                w: w as f64,
                h: h as f64,
            },
            background: tab.doc.pages[tab.doc.active_page]
                .background
                .unwrap_or(0xffffff),
            strokes: arrow_preview.into_iter().collect(),
            ports: self.connection_markers(),
            grid: if tab.doc.show_grid {
                Some((tab.doc.grid * scale, scale))
            } else {
                None
            },
            base: paint::Layer {
                pixels: &self.pixels,
                size: if show_image { self.pixsize } else { (0, 0) },
                position: camera.position(cached, Point::new(l as f64, t as f64)),
                destination: (self.pixsize.0 as f64 * ratio, self.pixsize.1 as f64 * ratio),
                key: format!("base:{}", self.pixel_revision),
                opacity: 1.,
            },
            sprite,
            origin,
            origin_label,
            badge: self.drag_badge(),
            lines: (self.guides.lines.iter())
                .map(|l| (screen(l.a), screen(l.b)))
                .collect(),
            spans: (self.guides.spans.iter())
                .map(|s| (screen(s.a), screen(s.b), format!("{:.0}", s.length())))
                .collect(),
        };
        self.painter
            .paint(
                self.hwnd,
                (self.width.max(1) as u32, self.height.max(1) as u32),
                &view,
                &overlay,
            )
            .map_err(|e| e.to_string())
    }
    fn properties(&mut self) {
        self.updating = true;
        let tab = &self.tabs[self.tab];
        let id = tab.selected.first().copied();
        let mut values = vec![String::new(); FIELDS.len()];
        values[5] = format!("{:06X}", self.fill_color);
        values[6] = format!("{:06X}", self.line_color);
        values[11] = LABEL_POSITIONS[0].1.into();
        values[12] = ANCHORS[Anchor::Center.index() as usize].1.into();
        values[13] = format!("{:06X}", self.text_color);
        values[14] = LINE_SHAPES[if self.curved_lines {
            2
        } else {
            usize::from(!self.orthogonal_lines)
        }]
        .into();
        let mut markdown = true;
        values[9] = if self.rounded_lines {
            "丸角"
        } else {
            "尖角"
        }
        .into();
        values[10] = self.corner_radius.to_string();
        let mut text = String::new();
        if let Some(n) = id.and_then(|id| tab.doc.node(id)) {
            let r = n.rect;
            values = vec![
                r.x.to_string(),
                r.y.to_string(),
                r.w.to_string(),
                r.h.to_string(),
                n.font_size.to_string(),
                format!("{:06X}", n.fill),
                format!("{:06X}", n.stroke),
                n.line_width.to_string(),
                JUMP_NAMES[0].into(),
                values[9].clone(),
                values[10].clone(),
                LABEL_POSITIONS[n.text.position.index() as usize].1.into(),
                ANCHORS[n.text.anchor.index() as usize].1.into(),
                format!("{:06X}", n.text.color),
                values[14].clone(),
                n.icon_color.map(|c| format!("{c:06X}")).unwrap_or_default(),
            ];
            markdown = n.text.markdown;
            text = n.label.clone();
        } else if let Some(c) = id.and_then(|id| tab.doc.connectors.iter().find(|c| c.id == id)) {
            values[6] = format!("{:06X}", c.color);
            values[7] = c.width.to_string();
            values[8] = match c.jump {
                Jump::Auto => JUMP_NAMES[0],
                Jump::Always => JUMP_NAMES[1],
                Jump::Never => JUMP_NAMES[2],
            }
            .into();
            values[9] = if c.corner_radius > 0. {
                "丸角"
            } else {
                "尖角"
            }
            .into();
            values[10] = if c.corner_radius > 0. {
                c.corner_radius
            } else {
                self.corner_radius
            }
            .to_string();
            values[13] = format!("{:06X}", c.text.color);
            values[14] = LINE_SHAPES[if c.curved {
                2
            } else {
                usize::from(!c.orthogonal)
            }]
            .into();
            markdown = c.text.markdown;
            text = c.label.clone();
        }
        unsafe {
            let _ = SetWindowTextW(self.label, &HSTRING::from(&text));
            for (h, value) in self.fields.iter().zip(&values) {
                let _ = SetWindowTextW(*h, &HSTRING::from(value));
            }
            for i in CHOICE_FIELDS {
                let index = choices(i).iter().position(|c| *c == values[i]).unwrap_or(0);
                SendMessageW(self.fields[i], CB_SETCURSEL, Some(WPARAM(index)), None);
            }
            SendMessageW(
                self.markdown_check,
                BM_SETCHECK,
                Some(WPARAM(if markdown { 1 } else { 0 })),
                None,
            );
        }
        self.property_values = values;
        self.property_label = text;
        self.property_dirty = false;
        self.updating = false;
        unsafe {
            for id in [colors::FILL, colors::LINE, colors::TEXT, colors::ICON] {
                if let Ok(button) = GetDlgItem(Some(self.hwnd), i32::from(id)) {
                    let _ = InvalidateRect(Some(button), None, false);
                }
            }
        }
    }
    /// 「Markdown で表示」を選択中の図形・線へ反映する。
    fn toggle_markdown(&mut self) {
        let on = unsafe { SendMessageW(self.markdown_check, BM_GETCHECK, None, None).0 } == 1;
        if !self.apply_properties() {
            return;
        }
        let tab = self.current();
        let before = tab.doc.clone();
        let ids = tab.selected.clone();
        for n in &mut tab.doc.nodes {
            if ids.contains(&n.id) {
                n.text.markdown = on;
            }
        }
        for c in &mut tab.doc.connectors {
            if ids.contains(&c.id) {
                c.text.markdown = on;
            }
        }
        tab.history.commit(before, &tab.doc);
        self.refresh_tabs();
        self.invalidate();
    }
    fn apply_properties(&mut self) -> bool {
        let values: Vec<_> = self.fields.iter().map(|h| text(*h)).collect();
        let label = text(self.label);
        if !self.property_dirty && values == self.property_values && label == self.property_label {
            return true;
        }
        let mut next = self.tabs[self.tab].doc.clone();
        let ids = self.tabs[self.tab].selected.clone();
        let changed: Vec<_> = values
            .iter()
            .enumerate()
            .map(|(i, v)| self.property_values.get(i) != Some(v))
            .collect();
        for (i, value) in values.iter().enumerate() {
            if changed[i] && !CHOICE_FIELDS.contains(&i) {
                let valid = if i == 15 && value.trim().is_empty() {
                    true
                } else if matches!(i, 5 | 6 | 13 | 15) {
                    u32::from_str_radix(value.trim_start_matches('#'), 16)
                        .is_ok_and(|v| v <= 0xffffff)
                } else {
                    value.parse::<f64>().is_ok_and(|v| v.is_finite())
                };
                if !valid {
                    self.status(&format!("{} の値を確認してください", FIELDS[i]));
                    return false;
                }
                if i == 10
                    && !value
                        .parse::<f64>()
                        .is_ok_and(|v| (0.1..=10000.).contains(&v))
                {
                    self.status("角の半径は 0.1～10000 DIP で指定してください");
                    return false;
                }
            }
        }
        for n in &mut next.nodes {
            if ids.contains(&n.id) {
                let fields = [
                    &mut n.rect.x,
                    &mut n.rect.y,
                    &mut n.rect.w,
                    &mut n.rect.h,
                    &mut n.font_size,
                ];
                for (i, (field, value)) in fields.into_iter().zip(&values).enumerate() {
                    if !changed[i] {
                        continue;
                    }
                    if let Ok(v) = value.parse::<f64>() {
                        *field = v;
                    }
                }
                if let Ok(v) = u32::from_str_radix(values[5].trim_start_matches('#'), 16)
                    && changed[5]
                {
                    n.fill = v;
                }
                if let Ok(v) = u32::from_str_radix(values[6].trim_start_matches('#'), 16)
                    && changed[6]
                {
                    n.stroke = v;
                }
                if let Ok(v) = values[7].parse()
                    && changed[7]
                {
                    n.line_width = v;
                }
                if label != self.property_label {
                    n.label = label.clone();
                }
                if changed[11]
                    && let Some(p) = LABEL_POSITIONS.iter().find(|p| p.1 == values[11])
                {
                    n.text.position = p.0;
                }
                if changed[12]
                    && let Some(a) = ANCHORS.iter().find(|a| a.1 == values[12])
                {
                    n.text.anchor = a.0;
                }
                if let Ok(v) = u32::from_str_radix(values[13].trim_start_matches('#'), 16)
                    && changed[13]
                {
                    n.text.color = v;
                }
                // アイコンの色は空欄なら素材の元の色に戻す
                if changed[15] && n.shape == Shape::Icon {
                    n.icon_color =
                        u32::from_str_radix(values[15].trim().trim_start_matches('#'), 16).ok();
                }
            }
        }
        // 容器の位置を変えたら、中身も一緒に動かす
        let doc = &self.tabs[self.tab].doc;
        for id in &ids {
            if doc.container_of(*id).is_some()
                && let (Some(old), Some(new)) = (doc.node(*id), next.node(*id))
            {
                let d = Point::new(new.rect.x - old.rect.x, new.rect.y - old.rect.y);
                let inner = doc.with_contents(&[*id]);
                let inner: Vec<Id> = inner.into_iter().filter(|i| !ids.contains(i)).collect();
                if d != Point::default() {
                    next.shift(&inner, d);
                }
            }
        }
        for c in &mut next.connectors {
            if ids.contains(&c.id) {
                if label != self.property_label {
                    c.label = label.clone();
                }
                if let Ok(v) = u32::from_str_radix(values[6].trim_start_matches('#'), 16)
                    && changed[6]
                {
                    c.color = v;
                }
                if let Ok(v) = values[7].parse()
                    && changed[7]
                {
                    c.width = v;
                }
                if changed[8] {
                    c.jump = match values[8].as_str() {
                        v if v == JUMP_NAMES[1] => Jump::Always,
                        v if v == JUMP_NAMES[2] => Jump::Never,
                        _ => Jump::Auto,
                    };
                }
                if let Ok(v) = u32::from_str_radix(values[13].trim_start_matches('#'), 16)
                    && changed[13]
                {
                    c.text.color = v;
                }
                if changed[14] {
                    // 形を変えたら経路を自動に戻す（直線は斜めの 1 本になる）
                    c.orthogonal = values[14] == LINE_SHAPES[0];
                    c.curved = values[14] == LINE_SHAPES[2];
                    c.style.pull = false;
                    c.waypoints.clear();
                }
                if changed[9] || changed[10] {
                    c.corner_radius = if values[9] == "丸角" {
                        values[10].parse().unwrap_or(self.corner_radius)
                    } else {
                        0.
                    };
                }
            }
        }
        match next.validate() {
            Ok(()) => {
                if changed[9] {
                    self.rounded_lines = values[9] == "丸角";
                }
                if changed[10] {
                    self.corner_radius = values[10].parse().unwrap_or(self.corner_radius);
                }
                if changed[13]
                    && let Ok(v) = u32::from_str_radix(values[13].trim_start_matches('#'), 16)
                {
                    self.text_color = v;
                }
                if changed[14] {
                    self.orthogonal_lines = values[14] == LINE_SHAPES[0];
                    self.curved_lines = values[14] == LINE_SHAPES[2];
                }
                let tab = self.current();
                let before = std::mem::replace(&mut tab.doc, next);
                tab.history.commit(before, &tab.doc);
                self.property_dirty = false;
                self.property_values = values;
                self.property_label = label;
                self.refresh_tabs();
                self.invalidate();
                true
            }
            Err(e) => {
                self.status(&e);
                false
            }
        }
    }
    fn down(&mut self, p: Point, pan: bool) {
        self.stop_zoom();
        let (l, t, w, h) = self.viewport();
        if p.x < l as f64
            || p.y < t as f64
            || p.x > (l as u32 + w) as f64
            || p.y > (t as u32 + h) as f64
        {
            return;
        }
        if !self.apply_properties() {
            return;
        }
        let q = self.document_point(p);
        self.update_port_hover(p);
        unsafe {
            let _ = SetFocus(Some(self.hwnd));
            SetCapture(self.hwnd);
        }
        if pan || key(VK_SPACE) || matches!(self.tool, Tool::Pan) {
            self.drag = Some(Drag::Pan {
                start: p,
                origin: self.tabs[self.tab].origin,
            });
            self.pan_cursor();
            return;
        }
        match self.tool {
            Tool::Shape(_) | Tool::Icon(_) | Tool::LibraryIcon(_) | Tool::CatalogIcon(_) => {
                let service_label = if let Tool::CatalogIcon(index) = self.tool {
                    yy_draw::catalog::all().get(index).map(|e| e.name.clone())
                } else {
                    None
                };
                let asset = if let Tool::CatalogIcon(index) = self.tool {
                    yy_draw::catalog::place(&mut self.tabs[self.tab].doc, index).ok()
                } else if let Tool::LibraryIcon(id) = self.tool {
                    let asset = self.library.assets.iter().find(|a| a.id == id).cloned();
                    if let Some(asset) = asset {
                        let mut bundle = Document::default();
                        bundle.assets.push(asset.clone());
                        bundle.next_id = self.library.next_id;
                        bundle.packs = self
                            .library
                            .packs
                            .iter()
                            .filter(|p| p.assets.contains(&id))
                            .cloned()
                            .map(|mut p| {
                                p.assets = vec![id];
                                p
                            })
                            .collect();
                        self.tabs[self.tab].doc.paste(&bundle, Point::default());
                        self.tabs[self.tab]
                            .doc
                            .assets
                            .iter()
                            .find(|a| a.svg == asset.svg)
                            .map(|a| a.id)
                    } else {
                        None
                    }
                } else if let Tool::Icon(id) = self.tool {
                    Some(id)
                } else {
                    None
                };
                let shape = if asset.is_some() {
                    Shape::Icon
                } else {
                    shape_from_tool(self.tool)
                };
                let fill = self.fill_color;
                let line = self.line_color;
                let text_color = self.text_color;
                let tab = self.current();
                let before = tab.doc.clone();
                let id = if shape == Shape::Junction {
                    yy_draw::editing::junction(&mut tab.doc, q, 10. / tab.zoom)
                } else {
                    tab.doc.add_node(shape, q, asset)
                };
                if let Some(n) = tab.doc.nodes.iter_mut().find(|n| n.id == id) {
                    n.fill = fill;
                    n.stroke = line;
                    n.text.color = text_color;
                }
                tab.adopt(&[id]);
                let scope = tab.scope();
                tab.doc.settle(&[id], scope);
                if let Some(label) = service_label
                    && let Some(n) = tab.doc.nodes.iter_mut().find(|n| n.id == id)
                {
                    n.label = label;
                }
                tab.selected = vec![id];
                tab.history.commit(before, &tab.doc);
                self.tool = Tool::Select;
                self.properties();
                self.refresh_tabs();
                self.invalidate();
            }
            Tool::Connect(orthogonal) => {
                let tab = &self.tabs[self.tab];
                let start = tab.usable(tab.doc.attach_near(q, 10. / tab.zoom));
                let start = if key(VK_MENU) {
                    start
                } else {
                    tab.onto_line(start, q)
                };
                self.drag = Some(Drag::Connect {
                    start,
                    draft: drawing::Draft::new(self.tabs[self.tab].doc.endpoint(start)),
                    orthogonal,
                });
            }
            Tool::Pan => {}
            Tool::Select => {
                let folds = self.tabs[self.tab].folds();
                if let Some((group, _)) = folds.iter().rev().find(|(_, r)| r.contains(q)) {
                    self.toggle_folds(&[*group]);
                    return;
                }
                let doc = &self.tabs[self.tab].doc;
                // Visible handles (the callout tail and the eight resize squares)
                // take precedence over ports and objects behind them.
                if let [id] = self.tabs[self.tab].selected.as_slice()
                    && let Some(n) = doc.node(*id).filter(|n| !n.locked)
                {
                    let zoom = self.tabs[self.tab].zoom;
                    if shapes::tail_point(n).is_some_and(|t| t.distance(q) < 8. / zoom) {
                        self.drag = Some(Drag::Tail {
                            before: doc.clone(),
                            id: *id,
                        });
                        return;
                    }
                    let q = n.unturned(q);
                    if n.shape != Shape::Junction
                        && editing::rotation_handle(n.rect).distance(q) < 7. / zoom
                    {
                        self.drag = Some(Drag::Rotate {
                            before: doc.clone(),
                            id: *id,
                        });
                        return;
                    }
                    if let Some(handle) = editing::Handle::hit(n.rect, q, 6. / zoom) {
                        self.drag = Some(Drag::Resize {
                            before: doc.clone(),
                            id: *id,
                            handle,
                            targets: None,
                        });
                        return;
                    }
                }
                if let Some((id, index)) = doc
                    .connectors
                    .iter()
                    .filter(|c| self.tabs[self.tab].selected.contains(&c.id))
                    .find_map(|c| {
                        c.waypoints
                            .iter()
                            .position(|p| p.distance(q) < 10. / self.tabs[self.tab].zoom)
                            .map(|i| (c.id, i))
                    })
                {
                    self.drag = Some(Drag::Waypoint {
                        before: doc.clone(),
                        id,
                        index,
                    });
                    return;
                }
                let shown = doc.shown();
                if let Some((id, start)) = doc
                    .connectors
                    .iter()
                    .filter(|c| self.tabs[self.tab].selected.contains(&c.id))
                    .find_map(|c| {
                        // 折りたたんだ容器の中につながる線は、見えている端でつかむ
                        let c = shown.connectors.iter().find(|s| s.id == c.id)?;
                        let near = 10. / self.tabs[self.tab].zoom;
                        if shown.line_end(c, false).distance(q) < near {
                            Some((c.id, true))
                        } else if shown.line_end(c, true).distance(q) < near {
                            Some((c.id, false))
                        } else {
                            None
                        }
                    })
                {
                    self.drag = Some(Drag::Endpoint {
                        before: doc.clone(),
                        id,
                        start,
                        lines: None,
                    });
                    return;
                }
                // 線を 1 本だけ選んでいるときは、区間の■で折れる位置を動かせる
                if let [id] = self.tabs[self.tab].selected.as_slice()
                    && let Some(c) = doc.connectors.iter().find(|c| c.id == *id)
                    && let Some((segment, _)) = editing::segment_handles(doc, c)
                        .into_iter()
                        .find(|(_, p)| p.distance(q) < 8. / self.tabs[self.tab].zoom)
                {
                    self.drag = Some(Drag::Segment {
                        before: doc.clone(),
                        id: *id,
                        segment,
                    });
                    return;
                }
                if !key(VK_MENU)
                    && let Some(start) = doc
                        .nearest_port(q, 6. / self.tabs[self.tab].zoom)
                        .filter(|e| self.tabs[self.tab].usable(*e) == *e)
                {
                    self.drag = Some(Drag::Connect {
                        start,
                        draft: drawing::Draft::new(doc.endpoint(start)),
                        orthogonal: self.orthogonal_lines,
                    });
                    self.invalidate_overlay();
                    return;
                }
                let hit = {
                    let tab = &self.tabs[self.tab];
                    geometry::hit_where(&tab.doc, q, 6. / tab.zoom, tab.allowed())
                };
                let tab = self.current();
                if let Some(id) = hit {
                    let unit = if key(VK_CONTROL) {
                        vec![id]
                    } else {
                        tab.expand(&[id])
                    };
                    if key(VK_SHIFT) {
                        if unit.iter().all(|id| tab.selected.contains(id)) {
                            let ids: std::collections::HashSet<_> = unit.into_iter().collect();
                            tab.selected.retain(|id| !ids.contains(id));
                        } else {
                            let mut ids: std::collections::HashSet<_> =
                                tab.selected.iter().copied().collect();
                            tab.selected
                                .extend(unit.into_iter().filter(|id| ids.insert(*id)));
                        }
                    } else if !tab.selected.contains(&id) {
                        tab.selected = unit;
                    }
                    if !key(VK_CONTROL) {
                        tab.selected = tab.expand(&tab.selected);
                    }
                    let resize = if tab.selected.len() == 1 {
                        tab.doc.node(id).filter(|n| !n.locked).and_then(|n| {
                            editing::Handle::hit(n.rect, n.unturned(q), 12. / tab.zoom)
                        })
                    } else {
                        None
                    };
                    self.drag = Some(if let Some(handle) = resize {
                        Drag::Resize {
                            before: self.tabs[self.tab].doc.clone(),
                            id,
                            handle,
                            targets: None,
                        }
                    } else {
                        Drag::Move {
                            before: self.tabs[self.tab].doc.clone(),
                            start: q,
                            selection: editing::MoveSelection::new(
                                &self.tabs[self.tab].doc,
                                &self.tabs[self.tab].selected,
                            ),
                            targets: None,
                        }
                    });
                    self.drag_offset = Point::default();
                    self.preview_visible = false;
                } else {
                    if !key(VK_SHIFT) {
                        tab.selected.clear();
                    }
                    self.drag = Some(Drag::Box {
                        start: q,
                        current: q,
                    });
                }
                self.properties();
                self.invalidate();
            }
        }
    }
    /// サイズ変更・しっぽ移動・移動の最中に、変化が分かる寸法を指す位置の近くへ出す。
    fn drag_badge(&self) -> Option<(Point, String)> {
        let tab = &self.tabs[self.tab];
        let (at, text) = match &self.drag {
            Some(Drag::Resize {
                before, id, handle, ..
            }) => {
                let (old, new) = (before.node(*id)?.rect, tab.doc.node(*id)?.rect);
                let text = format!(
                    "{:.0} × {:.0}  (元 {:.0} × {:.0}, {:+.0}, {:+.0})",
                    new.w,
                    new.h,
                    old.w,
                    old.h,
                    new.w - old.w,
                    new.h - old.h
                );
                (tab.doc.node(*id)?.turned(handle.point(new)), text)
            }
            Some(Drag::Rotate { id, .. }) => {
                let n = tab.doc.node(*id)?;
                let at = n.turned(editing::rotation_handle(n.rect));
                (at, format!("{}°", n.style.rotation))
            }
            Some(Drag::Tail { id, .. }) => {
                let n = tab.doc.node(*id)?;
                let p = shapes::tail_point(n)?;
                (p, format!("しっぽの先 X {:.0}, Y {:.0}", p.x, p.y))
            }
            Some(Drag::Move { .. }) if self.drag_offset != Point::default() => {
                let r = tab
                    .selected
                    .iter()
                    .filter_map(|id| tab.doc.node(*id))
                    .map(|n| n.rect)
                    .reduce(Rect::union)?;
                let text = format!(
                    "X {:.0}, Y {:.0}  ({:+.0}, {:+.0})",
                    r.x, r.y, self.drag_offset.x, self.drag_offset.y
                );
                (Point::new(r.x + r.w, r.y + r.h), text)
            }
            _ => self.tooltip()?,
        };
        let (l, t, _, _) = self.viewport();
        let scale = tab.zoom * self.dpi;
        Some((
            Point::new(
                l as f64 + (at.x - tab.origin.x) * scale,
                t as f64 + (at.y - tab.origin.y) * scale,
            ),
            text,
        ))
    }
    fn motion(&mut self, p: Point) {
        self.follow_zoom_pointer(p, std::time::Instant::now());
        self.update_port_hover(p);
        if let Some(drag) = &mut self.palette_state.drag {
            drag.current = p;
            drag.active |= p.distance(drag.start) > 4. * self.dpi;
            self.move_palette_drag(p);
            self.invalidate_overlay();
            return;
        }
        let q = self.document_point(p);
        let view = self.visible_rect();
        let tab = &mut self.tabs[self.tab];
        let moved = |d: Point| d.distance(Point::default()) * tab.zoom > 3.;
        match &mut self.drag {
            Some(Drag::Waypoint { id, index, .. }) => {
                let q = if key(VK_MENU) {
                    q
                } else {
                    tab.doc.snap_point(q)
                };
                if let Some(c) = tab.doc.connectors.iter_mut().find(|c| c.id == *id)
                    && let Some(p) = c.waypoints.get_mut(*index)
                {
                    *p = q;
                }
            }
            Some(Drag::Segment {
                before,
                id,
                segment,
            }) => {
                let q = if key(VK_MENU) {
                    q
                } else {
                    tab.doc.snap_point(q)
                };
                if let Some(waypoints) = editing::drag_segment(before, *id, *segment, q)
                    && let Some(c) = tab.doc.connectors.iter_mut().find(|c| c.id == *id)
                {
                    c.waypoints = waypoints;
                }
            }
            Some(Drag::Endpoint {
                id, start, lines, ..
            }) => {
                let mut endpoint = tab.usable(tab.doc.attach_near(q, 10. / tab.zoom));
                if !key(VK_MENU) && matches!(endpoint, Endpoint::Free(_)) {
                    let lines =
                        lines.get_or_insert_with(|| tab.doc.line_targets(Some(*id), tab.allowed()));
                    endpoint = lines.attach(q, 6. / tab.zoom).unwrap_or(endpoint);
                }
                if let Some(c) = tab.doc.connectors.iter_mut().find(|c| c.id == *id) {
                    c.attach(!*start, endpoint);
                }
            }
            Some(Drag::Move {
                before,
                start,
                selection,
                targets,
            }) => {
                let mut d = Point::new(q.x - start.x, q.y - start.y);
                self.guides = Guides::default();
                if !key(VK_MENU) {
                    let grid = tab.doc.snap_point(d);
                    let targets = targets.get_or_insert_with(|| {
                        let bounds = Targets::bounds(before, &tab.selected)?;
                        let targets = Targets::new(before, &tab.selected, view, tab.allowed());
                        Some((bounds, targets))
                    });
                    // 少し動かしただけのクリックで、近くの図形へ吸い付かないようにする
                    d = match targets {
                        Some((bounds, targets)) if self.smart_guides && moved(d) => {
                            let (d, guides) = targets.movement(*bounds, d, grid, 6. / tab.zoom);
                            self.guides = guides;
                            d
                        }
                        _ => grid,
                    };
                }
                selection.apply(&mut tab.doc, d);
                self.drag_offset = d;
            }
            Some(Drag::Resize {
                before,
                id,
                handle,
                targets,
            }) => {
                self.guides = Guides::default();
                let original = before.node(*id).unwrap();
                let grid = original.unturned(if key(VK_MENU) {
                    q
                } else {
                    tab.doc.snap_point(q)
                });
                // 回した図形は辺が揃わないので、ガイドは出さない
                let guided = self.smart_guides && !key(VK_MENU) && original.style.rotation == 0.;
                let q = if guided {
                    let targets = targets
                        .get_or_insert_with(|| Targets::new(before, &[*id], view, tab.allowed()));
                    targets.resize_point(original.rect, *handle, q, grid, 6. / tab.zoom)
                } else {
                    grid
                };
                if let Some(n) = tab.doc.nodes.iter_mut().find(|n| n.id == *id) {
                    let keep_ratio = n.shape == Shape::Icon && !n.style.outline || key(VK_SHIFT);
                    n.rect = original.rect;
                    n.reframe(handle.resize(original.rect, q, keep_ratio, 16.));
                    if let (true, Some(targets)) = (guided, targets) {
                        self.guides = targets.resized(n.rect, *handle, 10. / tab.zoom);
                    }
                }
            }
            Some(Drag::Rotate { id, .. }) => {
                // 15° ずつ。Alt を押している間は細かく回す
                let step = (!key(VK_MENU)).then_some(15.);
                if let Some(n) = tab.doc.nodes.iter_mut().find(|n| n.id == *id) {
                    n.style.rotation = editing::rotation_to(n, q, step);
                }
            }
            Some(Drag::Tail { before, id }) => {
                let q = if key(VK_MENU) {
                    q
                } else {
                    tab.doc.snap_point(q)
                };
                if let (Some(n), Some(original)) = (
                    tab.doc.nodes.iter_mut().find(|n| n.id == *id),
                    before.node(*id),
                ) {
                    n.rect = original.rect;
                    n.tail = original.tail;
                    shapes::move_tail(n, q);
                }
            }
            Some(Drag::Pan { start, origin }) => {
                tab.origin = Point::new(
                    origin.x - (p.x - start.x) / (tab.zoom * self.dpi),
                    origin.y - (p.y - start.y) / (tab.zoom * self.dpi),
                );
            }
            Some(Drag::Box { current, .. }) => *current = q,
            Some(Drag::Connect { draft, .. }) => {
                let pointer = if key(VK_MENU) {
                    q
                } else {
                    tab.doc.snap_point(q)
                };
                draft.update(pointer, key(VK_SHIFT));
            }
            None => return,
        }
        if matches!(
            self.drag,
            Some(Drag::Move { .. } | Drag::Connect { .. } | Drag::Box { .. })
        ) {
            self.invalidate_overlay();
        } else if matches!(self.drag, Some(Drag::Pan { .. })) {
            self.view_changed();
        } else {
            self.invalidate();
        }
        self.update_port_hover(p);
    }
    fn up(&mut self, p: Point) {
        let line_color = self.line_color;
        let curved = self.curved_lines;
        let radius = if self.rounded_lines {
            self.corner_radius
        } else {
            0.
        };
        self.motion(p);
        if let Some(drag) = self.drag.take() {
            let moved = self.drag_offset != Point::default();
            let tab = self.current();
            match drag {
                Drag::Move { before, .. } => {
                    if moved {
                        // 動かした先の容器に入れる・容器から出す
                        let (ids, scope) = (tab.selected.clone(), tab.scope());
                        tab.doc.settle(&ids, scope);
                    }
                    tab.history.commit(before, &tab.doc);
                }
                Drag::Waypoint { before, .. }
                | Drag::Segment { before, .. }
                | Drag::Resize { before, .. }
                | Drag::Tail { before, .. }
                | Drag::Rotate { before, .. }
                | Drag::Endpoint { before, .. } => tab.history.commit(before, &tab.doc),
                Drag::Box { start, current } => {
                    let r = Rect {
                        x: start.x.min(current.x),
                        y: start.y.min(current.y),
                        w: (start.x - current.x).abs(),
                        h: (start.y - current.y).abs(),
                    };
                    let mut picked = tab.selected.clone();
                    {
                        let allowed = tab.allowed();
                        for n in &tab.doc.nodes {
                            if r.contains(n.rect.center())
                                && !picked.contains(&n.id)
                                && allowed(n.id)
                            {
                                picked.push(n.id);
                            }
                        }
                    }
                    tab.selected = tab.expand(&picked);
                }
                Drag::Connect {
                    start,
                    draft,
                    orthogonal,
                } => {
                    if tab.doc.endpoint(start).distance(draft.current) > 4.
                        || !draft.bends.is_empty()
                    {
                        let before = tab.doc.clone();
                        let mut end = tab.usable(draft.endpoint(&tab.doc, 10. / tab.zoom));
                        if !key(VK_MENU) && !key(VK_SHIFT) {
                            end = tab.onto_line(end, draft.current);
                        }
                        let id = tab.doc.connect(start, end, orthogonal && !draft.manual);
                        let c = tab.doc.connectors.last_mut().unwrap();
                        c.color = line_color;
                        c.corner_radius = radius;
                        c.curved = curved && !draft.manual;
                        c.waypoints = draft.bends;
                        tab.adopt(&[id]);
                        tab.selected = vec![id];
                        tab.history.commit(before, &tab.doc);
                        self.pending_connector = Some((tab.uid, id));
                    }
                }
                Drag::Pan { .. } => {}
            }
        }
        unsafe {
            let _ = ReleaseCapture();
        }
        self.refresh_tabs();
        self.properties();
        self.guides = Guides::default();
        self.invalidate();
    }
}
fn shape_from_tool(t: Tool) -> Shape {
    if let Tool::Shape(s) = t {
        s
    } else {
        Shape::Icon
    }
}
fn text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut data = vec![0; len + 1];
        let n = GetWindowTextW(hwnd, &mut data);
        String::from_utf16_lossy(&data[..n.max(0) as usize])
    }
}

/// メニューの項目を足す。番号 0 は区切り。
fn fill_menu(menu: HMENU, items: &[(u16, &str)]) -> Result<()> {
    for (id, label) in items {
        let flags = if *id == 0 { MF_SEPARATOR } else { MF_STRING };
        unsafe { AppendMenuW(menu, flags, usize::from(*id), &HSTRING::from(*label))? };
    }
    Ok(())
}
/// `parent` に、`items` を並べた下の階層のメニューを足す。
fn submenu(parent: HMENU, name: &str, items: &[(u16, &str)]) -> Result<HMENU> {
    unsafe {
        let popup = CreatePopupMenu()?;
        fill_menu(popup, items)?;
        AppendMenuW(parent, MF_POPUP, popup.0 as usize, &HSTRING::from(name))?;
        Ok(popup)
    }
}
fn menu() -> Result<HMENU> {
    let root = unsafe { CreateMenu()? };
    let file = submenu(
        root,
        "ファイル",
        &[
            (NEW, "新規\tCtrl+N"),
            (OPEN, "開く…\tCtrl+O"),
            (SAVE, "保存\tCtrl+S"),
            (SAVE_AS, "名前を付けて保存…\tCtrl+Shift+S"),
            (0, ""),
            (SVG, "SVG にエクスポート…"),
            (PNG, "PNG にエクスポート…"),
            (DRAWIO, "draw.io にエクスポート…"),
        ],
    )?;
    features::add_export_menu(file)?;
    fill_menu(file, &[(0, ""), (CLOSE, "タブを閉じる\tCtrl+W")])?;
    submenu(
        root,
        "編集",
        &[
            (UNDO, "元に戻す\tCtrl+Z"),
            (REDO, "やり直す\tCtrl+Y"),
            (0, ""),
            (CUT, "切り取り\tCtrl+X"),
            (COPY, "コピー\tCtrl+C"),
            (58, "PNG 画像としてコピー"),
            (59, "SVG としてコピー"),
            (PASTE, "貼り付け\tCtrl+V"),
            (DUPLICATE, "複製\tCtrl+D"),
            (DELETE, "削除\tDelete"),
            (0, ""),
            (SELECT_ALL, "すべて選択\tCtrl+A"),
        ],
    )?;
    submenu(root, "連携", sheet::MENU)?;
    submenu(
        root,
        "表示",
        &[
            (chrome::ZOOM_IN, "拡大\tCtrl++"),
            (chrome::ZOOM_OUT, "縮小\tCtrl+-"),
            (chrome::ZOOM_100, "100%\tCtrl+0"),
            (FIT, "図全体を表示\tCtrl+Shift+0"),
            (0, ""),
            (GRID, "方眼紙の表示"),
            (SNAP, "方眼に吸着"),
            (37, "方眼の間隔…"),
            (chrome::GUIDES, "配置ガイド"),
            (0, ""),
            (SELECT, "選択ツール\tEsc"),
            (PAN, "表示移動ツール（ドラッグで方眼紙をずらす）"),
            (0, ""),
            (39, "フォント…"),
        ],
    )?;
    let arrange = submenu(root, "配置", arrange::ORDER)?;
    submenu(arrange, "整列", arrange::ALIGN)?;
    submenu(arrange, "回転・反転", arrange::TURN)?;
    fill_menu(arrange, &[(0, "")])?;
    fill_menu(arrange, arrange::GROUPS)?;
    submenu(arrange, "容器", arrange::CONTAINERS)?;
    submenu(
        root,
        "線",
        &[
            (STRAIGHT, "直線・矢印"),
            (ORTHO, "直交線・矢印"),
            (CURVE, "曲線・矢印"),
            (0, ""),
            (40, "選択線の終点矢印を切り替え"),
            (41, "選択線の始点矢印を切り替え"),
            (42, "選択線の破線を切り替え"),
            (RESET_ROUTE, "選択線の折れ点をリセット"),
            (0, ""),
            (JUMPS, "交差でアーチを描く"),
            (38, "アーチの半径…"),
        ],
    )?;
    styles::add_menu(root)?;
    submenu(root, "ページ", features::PAGE_ITEMS)?;
    submenu(
        root,
        "レイヤー",
        &[
            (layers::ADD, "レイヤーを追加"),
            (layers::REMOVE, "今のレイヤーを削除"),
            (layers::UP, "今のレイヤーを手前へ"),
            (layers::DOWN, "今のレイヤーを奥へ"),
            (0, ""),
            (layers::MOVE_HERE, "選択を今のレイヤーへ移動"),
            (layers::OWN, "このページだけのレイヤーにする"),
        ],
    )?;
    submenu(
        root,
        "素材",
        &[
            (IMPORT, "SVG・PNG 素材を追加…"),
            (36, "素材フォルダを追加…"),
            (0, ""),
            (55, "素材パックを追加…"),
            (56, "素材パックの版を選択…"),
            (70, "素材パックの版を削除…"),
        ],
    )?;
    submenu(
        root,
        "ヘルプ",
        &[(HELP, "操作ガイド\tF1"), (57, ".yyd の関連付けを登録")],
    )?;
    Ok(root)
}
fn shortcut(hwnd: HWND, k: u16) -> bool {
    if with(|a| a.wire_key(k)).unwrap_or(false) {
        return true;
    }
    let ctrl = key(VK_CONTROL);
    let shift = key(VK_SHIFT);
    let id = if ctrl {
        match k {
            0x4e => NEW,
            0x4f => OPEN,
            0x53 => {
                if shift {
                    SAVE_AS
                } else {
                    SAVE
                }
            }
            0x57 => CLOSE,
            0x45 => layers::EDIT_GROUP,
            0x5a => {
                if shift {
                    REDO
                } else {
                    UNDO
                }
            }
            0x59 => REDO,
            0x44 => DUPLICATE,
            0x41 => SELECT_ALL,
            0x43 => COPY,
            0x56 => {
                if shift {
                    FLIP_V
                } else {
                    PASTE
                }
            }
            0x48 if shift => FLIP_H,
            0x46 if shift => FRONT,
            0x42 if shift => BACK,
            0xbb | 0x6b => chrome::ZOOM_IN,
            0xbd | 0x6d => chrome::ZOOM_OUT,
            0x30 if shift => FIT,
            0x30 | 0x60 => chrome::ZOOM_100,
            0x58 => CUT,
            0x47 => {
                if shift {
                    UNGROUP
                } else {
                    GROUP
                }
            }
            _ => 0,
        }
    } else {
        match k {
            0x2e => DELETE,
            0x1b => SELECT,
            0x71 => {
                with(|a| a.edit_label());
                return true;
            }
            0x70 => HELP,
            0x25..=0x28 => {
                with(|a| {
                    // 何も選んでいないときは表示を移動する（画面の 1/8、Shift で 1/2）
                    if a.tabs[a.tab].selected.is_empty() {
                        let (_, _, w, h) = a.viewport();
                        let scale = a.dpi * a.tabs[a.tab].zoom;
                        let part = if shift { 0.5 } else { 0.125 };
                        let (sx, sy) = (w as f64 * part / scale, h as f64 * part / scale);
                        let (dx, dy) = match k {
                            0x25 => (-sx, 0.),
                            0x26 => (0., -sy),
                            0x27 => (sx, 0.),
                            _ => (0., sy),
                        };
                        let tab = a.current();
                        tab.origin.x += dx;
                        tab.origin.y += dy;
                        a.view_changed();
                        return;
                    }
                    let step = if shift { 1. } else { a.tabs[a.tab].doc.grid };
                    let (dx, dy) = match k {
                        0x25 => (-step, 0.),
                        0x26 => (0., -step),
                        0x27 => (step, 0.),
                        _ => (0., step),
                    };
                    let tab = a.current();
                    let before = tab.doc.clone();
                    tab.doc.translate(&tab.selected, dx, dy);
                    tab.history.commit(before, &tab.doc);
                    a.properties();
                    a.refresh_tabs();
                    a.invalidate();
                });
                return true;
            }
            _ => 0,
        }
    };
    if id == 0 {
        false
    } else {
        command(hwnd, id);
        true
    }
}
fn command(hwnd: HWND, id: u16) {
    if id == crate::mcp::TOGGLE {
        crate::mcp::toggle(hwnd);
        mcp::title(hwnd);
        return;
    }
    if sheet::command(hwnd, id) {
        return;
    }
    if styles::handle(hwnd, id) || id >= 100 {
        return;
    }
    if id == CANCEL {
        features::handle(hwnd, id);
        return;
    }
    if matches!(id, chrome::ZOOM_IN | chrome::ZOOM_OUT | chrome::ZOOM_100) {
        with(|a| a.zoom_command(id));
        return;
    }
    if id == chrome::GUIDES {
        with(|a| a.toggle_guides());
        return;
    }
    let id = match id {
        chrome::FILL_COLOR => colors::FILL,
        chrome::LINE_COLOR => colors::LINE,
        chrome::PAGE_REFERENCE => {
            let page = with(|a| a.layout_reference == layout::Reference::Page).unwrap_or(false);
            if page { ALIGN_SELECTION } else { ALIGN_PAGE }
        }
        id => id,
    };
    if [colors::FILL, colors::LINE, colors::TEXT, colors::ICON].contains(&id) {
        colors::choose(hwnd, id);
        return;
    }
    if id == colors::ICON_RESET {
        with(|a| a.reset_icon_color());
        return;
    }
    if !with(|a| a.apply_properties()).unwrap_or(true) {
        return;
    }
    if with(|a| a.layer_command(id)).unwrap_or(false) {
        return;
    }
    if arrange::handle(hwnd, id) {
        return;
    }
    if features::handle(hwnd, id) {
        return;
    }
    if matches!(id, OPEN | IMPORT | 36) {
        let folder = id == 36;
        let path = if id == OPEN {
            choose(hwnd, false, OPEN_TYPES, false, "")
        } else {
            dialog(hwnd, false, "svg;*.png;*.jpg;*.jpeg;*.gif;*.webp", folder)
        };
        if let Some(path) = path {
            if id == OPEN {
                open_path(hwnd, path);
            } else {
                import_assets(hwnd, path);
            }
        }
        return;
    }
    if matches!(id, SAVE | SAVE_AS) {
        save_current(hwnd, id == SAVE_AS);
        return;
    }
    if matches!(id, SVG | PNG | DRAWIO) {
        if with(|a| a.busy()).unwrap_or(true) {
            return;
        }
        let ext = match id {
            SVG => "svg",
            PNG => "png",
            _ => "drawio",
        };
        if let Some(path) = dialog(hwnd, true, ext, false) {
            with(|a| match a.export_document() {
                Ok((doc, options)) => {
                    let renderer = a.renderer.clone();
                    let scale = a.export_scale;
                    let background = a.export_background();
                    a.work = Some(yy_draw::jobs::Task::spawn(move |c| {
                        c.checkpoint(5, "図を出力中")?;
                        let bytes = match id {
                            SVG => renderer.svg(&doc, &options)?.into_bytes(),
                            PNG => renderer.png(&doc, &options, scale)?,
                            // draw.io は図形の範囲・余白を持たないため、背景色だけを使う
                            _ => yy_draw::drawio::export(&doc, background)?.into_bytes(),
                        };
                        c.checkpoint(70, "出力を保存中")?;
                        format::atomic_write_control(&path, &bytes, &c)?;
                        Ok(work::Outcome::Exported)
                    }));
                }
                Err(e) => a.status(&e),
            });
        }
        return;
    }
    if id == CLOSE {
        close_tab(hwnd);
        return;
    }
    if id == HELP {
        info_box(hwnd, include_str!("../../help/draw.md"));
        return;
    }
    if id == EXPORT_OPTIONS {
        let initial = with(|a| a.export_scale.to_string()).unwrap_or_default();
        if let Some(value) = crate::goto::prompt_text(hwnd, "PNG 出力", "倍率 (0.1～8)", &initial)
        {
            match value.parse::<f64>() {
                Ok(v) if (0.1..=8.).contains(&v) => {
                    with(|a| a.export_scale = v);
                }
                _ => error_box(hwnd, "倍率を確認してください"),
            }
        }
        return;
    }
    if matches!(id, 37..=39) {
        let initial = with(|a| match id {
            37 => a.tabs[a.tab].doc.grid.to_string(),
            38 => a.tabs[a.tab].doc.jump_radius.to_string(),
            _ => a.tabs[a.tab].doc.font_family.clone(),
        })
        .unwrap_or_default();
        if let Some(value) = crate::goto::prompt_text(
            hwnd,
            "図の設定",
            match id {
                37 => "格子間隔 (1～1000 DIP)",
                38 => "アーチの半径 (0.5～100 DIP)",
                _ => "フォント名",
            },
            &initial,
        ) {
            with(|a| {
                let tab = a.current();
                let before = tab.doc.clone();
                match id {
                    37 => {
                        if let Ok(v) = value.parse() {
                            tab.doc.grid = v
                        }
                    }
                    38 => {
                        if let Ok(v) = value.parse() {
                            tab.doc.jump_radius = v
                        }
                    }
                    _ => tab.doc.font_family = value,
                }
                if tab.doc.validate().is_err() {
                    tab.doc = before;
                } else {
                    tab.history.commit(before, &tab.doc);
                }
                a.refresh_tabs();
                a.invalidate();
            });
        }
        return;
    }
    with(|a| {
        a.apply_properties();
        if id == NEW {
            let source = &a.tabs[a.tab].doc;
            let doc = Document {
                font_family: source.font_family.clone(),
                font_size: source.font_size,
                ..Default::default()
            };
            a.tabs.push(Tab::new(doc, None));
            a.tab = a.tabs.len() - 1;
            a.rebuild_palette();
        } else if id == APPLY {
            a.properties();
        } else if id == SELECT {
            // グループの編集中の Esc は、選択を外し、何も選んでいなければ編集を終える
            if matches!(a.tool, Tool::Select) && a.drag.is_none() && a.tabs[a.tab].editing.is_some()
            {
                if a.tabs[a.tab].selected.is_empty() {
                    a.exit_group();
                } else {
                    a.tabs[a.tab].selected.clear();
                    a.properties();
                    a.invalidate();
                }
                return;
            }
            a.palette_state.drag = None;
            a.tool = Tool::Select;
            if let Some(
                Drag::Waypoint { before, .. }
                | Drag::Segment { before, .. }
                | Drag::Move { before, .. }
                | Drag::Resize { before, .. }
                | Drag::Tail { before, .. }
                | Drag::Rotate { before, .. }
                | Drag::Endpoint { before, .. },
            ) = a.drag.take()
            {
                a.tabs[a.tab].doc = before;
                a.drag_offset = Point::default();
            }
            unsafe {
                let _ = ReleaseCapture();
            }
        } else if id == PAN {
            a.palette_state.drag = None;
            a.tool = Tool::Pan;
            a.status(PAN_HINT);
        } else if id == STRAIGHT || id == ORTHO || id == CURVE {
            a.tool = Tool::Connect(id == ORTHO);
            // 接続点からドラッグして引く線も同じ形にする
            a.orthogonal_lines = id == ORTHO;
            a.curved_lines = id == CURVE;
            if a.tabs[a.tab].selected.is_empty() {
                a.properties();
            }
            a.status(CONNECT_HINT);
        } else if id == FIT {
            let (_, _, w, h) = a.viewport();
            let dpi = a.dpi;
            let tab = a.current();
            let b = tab.doc.bounds();
            tab.zoom = ((w as f64 / b.w).min(h as f64 / b.h) / dpi).clamp(0.1, 8.);
            tab.origin = Point::new(b.x, b.y);
        } else {
            let tab = &mut a.tabs[a.tab];
            let before = tab.doc.clone();
            match id {
                UNDO => {
                    tab.history.undo(&mut tab.doc);
                    tab.selected.clear();
                }
                REDO => {
                    tab.history.redo(&mut tab.doc);
                    tab.selected.clear();
                }
                DELETE => {
                    tab.doc.delete(&tab.selected);
                    tab.selected.clear();
                }
                DUPLICATE => {
                    let scope = tab.scope();
                    tab.selected = tab.doc.duplicate_in(&tab.selected, scope);
                    let selected = tab.selected.clone();
                    tab.adopt(&selected);
                }
                COPY | CUT => {
                    let fragment = tab.doc.fragment_in(&tab.selected, tab.scope());
                    if !features::copy_shapes(a.hwnd, &fragment) {
                        return;
                    }
                    a.clipboard = Some((
                        fragment.clone(),
                        fragment
                            .nodes
                            .iter()
                            .map(|n| n.id)
                            .chain(fragment.connectors.iter().map(|c| c.id))
                            .collect(),
                    ));
                    if id == CUT {
                        tab.doc.delete(&tab.selected);
                        tab.selected.clear();
                    }
                }
                PASTE => {
                    if let Some(source) = features::pasted_shapes(a.hwnd, &a.clipboard) {
                        tab.selected = tab.doc.paste(&source, Point::new(16., 16.));
                        let selected = tab.selected.clone();
                        tab.adopt(&selected);
                    }
                }
                SELECT_ALL => {
                    let all: Vec<Id> = {
                        let allowed = tab.allowed();
                        tab.doc
                            .nodes
                            .iter()
                            .map(|n| n.id)
                            .chain(tab.doc.connectors.iter().map(|c| c.id))
                            .filter(|id| allowed(*id))
                            .collect()
                    };
                    tab.selected = all;
                }
                GRID => tab.doc.show_grid = !tab.doc.show_grid,
                SNAP => tab.doc.snap = !tab.doc.snap,
                JUMPS => tab.doc.jumps = !tab.doc.jumps,
                FRONT | BACK => {
                    let selected = tab.doc.with_contents(&tab.selected);
                    let selected: std::collections::HashSet<Id> = selected.into_iter().collect();
                    tab.doc.nodes.sort_by_key(|n| {
                        if id == FRONT {
                            selected.contains(&n.id)
                        } else {
                            !selected.contains(&n.id)
                        }
                    });
                    tab.doc.connectors.sort_by_key(|c| {
                        if id == FRONT {
                            selected.contains(&c.id)
                        } else {
                            !selected.contains(&c.id)
                        }
                    });
                }
                RESET_ROUTE => {
                    for c in &mut tab.doc.connectors {
                        if tab.selected.contains(&c.id) {
                            c.waypoints.clear();
                        }
                    }
                }
                40..=42 => {
                    for c in &mut tab.doc.connectors {
                        if tab.selected.contains(&c.id) {
                            match id {
                                40 => c.arrow_end = !c.arrow_end,
                                41 => c.arrow_start = !c.arrow_start,
                                _ => c.dashed = !c.dashed,
                            }
                        }
                    }
                }
                _ => {}
            }
            if !matches!(id, UNDO | REDO) {
                tab.history.commit(before, &tab.doc);
            }
        }
        a.properties();
        a.rebuild_palette();
        a.refresh_tabs();
        a.invalidate();
    });
}
fn open_path(_hwnd: HWND, path: PathBuf) {
    open_path_at(path, None);
}

fn open_path_at(path: PathBuf, focus: Option<(usize, Id)>) {
    with(|a| a.begin_open(path, focus));
}
fn save_current(hwnd: HWND, save_as: bool) -> bool {
    // 保存する前にグループの編集を終え、コピーへ反映する
    with(|a| a.exit_group());
    if !with(|a| a.apply_properties()).unwrap_or(false) || with(|a| a.busy()).unwrap_or(true) {
        return false;
    }
    let (current, imported) = with(|a| {
        let tab = &a.tabs[a.tab];
        (tab.path.clone(), tab.imported.clone())
    })
    .unwrap_or_default();
    let path = if save_as || current.is_none() {
        let name = imported
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        choose(hwnd, true, &[("yyd", "yyd")], false, &name)
    } else {
        current
    };
    let Some(path) = path else {
        return false;
    };
    if is_foreign(&path) {
        with(|a| {
            a.status("独自形式は .yyd の名前で保存してください（draw.io 形式は「draw.io にエクスポート」）")
        });
        return false;
    }
    with(|a| a.begin_save(path)).unwrap_or(false)
}
fn close_tab(hwnd: HWND) -> bool {
    if with(|a| a.busy()).unwrap_or(false) {
        return false;
    }
    if !with(|a| a.apply_properties()).unwrap_or(false) {
        return false;
    }
    let dirty = with(|a| a.tabs[a.tab].dirty()).unwrap_or(false);
    if dirty {
        match unsafe {
            MessageBoxW(
                Some(hwnd),
                w!("変更を保存しますか？"),
                w!("yydraw"),
                MB_YESNOCANCEL | MB_ICONQUESTION,
            )
        } {
            IDCANCEL => {
                with(|a| a.closing_all = false);
                return false;
            }
            IDYES => {
                if save_current(hwnd, false) {
                    with(|a| a.close_after = Some(a.tabs[a.tab].uid));
                }
                return false;
            }
            _ => {}
        }
    }
    with(|a| {
        a.tabs.remove(a.tab);
        if a.tabs.is_empty() {
            a.tabs.push(Tab::new(Document::default(), None));
        }
        a.tab = a.tab.min(a.tabs.len() - 1);
        a.rebuild_palette();
        a.refresh_tabs();
        a.properties();
        a.invalidate();
    });
    true
}
fn close_all(hwnd: HWND) -> bool {
    let count = with(|a| a.tabs.len()).unwrap_or(0);
    for _ in 0..count {
        if !close_tab(hwnd) {
            return false;
        }
    }
    true
}
/// 開けるファイルの種類（名前、拡張子）。
const OPEN_TYPES: &[(&str, &str)] = &[
    ("yydraw・draw.io の図", "yyd;*.drawio;*.xml"),
    ("yydraw の図", "yyd"),
    ("draw.io の図", "drawio;*.xml"),
];
/// 独自形式を書き込むと元のデータを失う、他の形式の拡張子か。
fn is_foreign(path: &Path) -> bool {
    path.extension().is_some_and(|e| {
        ["drawio", "xml"]
            .iter()
            .any(|ext| e.eq_ignore_ascii_case(ext))
    })
}
fn dialog(hwnd: HWND, save: bool, ext: &str, folder: bool) -> Option<PathBuf> {
    let title = if folder { "素材フォルダ" } else { ext };
    choose(hwnd, save, &[(title, ext)], folder, "")
}
/// ファイルを選ぶ。保存では最初の種類の拡張子を既定にし、`name` を名前の候補にする。
pub(crate) fn choose(
    hwnd: HWND,
    save: bool,
    types: &[(&str, &str)],
    folder: bool,
    name: &str,
) -> Option<PathBuf> {
    unsafe {
        let types: Vec<_> = types
            .iter()
            .map(|(title, ext)| {
                (
                    HSTRING::from(*title),
                    HSTRING::from(format!("*.{ext}")),
                    HSTRING::from(*ext),
                )
            })
            .collect();
        let filter: Vec<_> = types
            .iter()
            .map(|(title, spec, _)| COMDLG_FILTERSPEC {
                pszName: PCWSTR(title.as_ptr()),
                pszSpec: PCWSTR(spec.as_ptr()),
            })
            .collect();
        let item = if save {
            let d: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            d.SetFileTypes(&filter).ok()?;
            d.SetDefaultExtension(&types.first()?.2).ok()?;
            if !name.is_empty() {
                d.SetFileName(&HSTRING::from(name)).ok()?;
            }
            d.Show(Some(hwnd)).ok()?;
            d.GetResult().ok()?
        } else {
            let d: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            if folder {
                d.SetOptions(d.GetOptions().ok()? | windows::Win32::UI::Shell::FOS_PICKFOLDERS)
                    .ok()?;
            } else {
                d.SetFileTypes(&filter).ok()?;
            }
            d.Show(Some(hwnd)).ok()?;
            d.GetResult().ok()?
        };
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0.cast()));
        path
    }
}
fn import_assets(_hwnd: HWND, path: PathBuf) {
    with(|a| {
        a.begin_import(move |renderer, c| {
            fn visit(
                path: &Path,
                out: &mut Vec<PathBuf>,
                depth: usize,
                c: &yy_draw::jobs::Control,
            ) -> std::result::Result<(), String> {
                c.checkpoint(10, "素材を検索中")?;
                if depth > 12 || out.len() >= 5000 {
                    return Err("素材フォルダは 12 階層・5000 個までです".into());
                }
                if path.is_file() {
                    if path.extension().is_some_and(|e| {
                        ["svg", "png", "jpg", "jpeg", "gif", "webp"]
                            .iter()
                            .any(|x| e.eq_ignore_ascii_case(x))
                    }) {
                        out.push(path.to_owned());
                    }
                } else {
                    for item in std::fs::read_dir(path).map_err(|e| e.to_string())? {
                        let item = item.map_err(|e| e.to_string())?;
                        if !item.file_type().map_err(|e| e.to_string())?.is_symlink() {
                            visit(&item.path(), out, depth + 1, c)?;
                        }
                    }
                }
                Ok(())
            }
            use std::io::Read;
            let mut files = vec![];
            visit(&path, &mut files, 0, c)?;
            files.sort();
            if files.is_empty() {
                return Err("SVG・PNG 素材が見つかりません".into());
            }
            let mut doc = Document::default();
            for (i, file) in files.iter().enumerate() {
                c.checkpoint(10 + (i * 40 / files.len()) as u32, "素材を変換中")?;
                let mut bytes = vec![];
                std::fs::File::open(file)
                    .map_err(|e| e.to_string())?
                    .take(8 * 1024 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                let id = doc.id();
                let name = file
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .replace('_', " ");
                doc.assets.push(
                    renderer.normalize_asset(
                        &bytes,
                        name,
                        file.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                        id,
                    )?,
                );
            }
            let ids = doc.assets.iter().map(|a| a.id).collect::<Vec<_>>();
            let digest = yy_draw::library::digest(&doc, &ids);
            doc.packs.push(yy_draw::library::Pack {
                id: format!(
                    "local-{}",
                    path.file_stem().unwrap_or_default().to_string_lossy()
                ),
                version: digest[..12].into(),
                source: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                terms: "利用者が追加した素材。提供元の条件に従って利用してください。".into(),
                digest,
                assets: ids,
                enabled: true,
            });
            doc.validate()?;
            Ok(doc)
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    struct ShiftGuard([u8; 256]);
    impl ShiftGuard {
        fn press() -> Self {
            unsafe {
                let mut state = [0; 256];
                GetKeyboardState(&mut state).unwrap();
                let original = state;
                state[VK_SHIFT.0 as usize] |= 0x80;
                SetKeyboardState(&state).unwrap();
                Self(original)
            }
        }
    }
    impl Drop for ShiftGuard {
        fn drop(&mut self) {
            unsafe {
                SetKeyboardState(&self.0).unwrap();
            }
        }
    }
    struct TestWindow(HWND);
    impl Drop for TestWindow {
        fn drop(&mut self) {
            unsafe {
                let font = APP.with(|a| a.borrow_mut().take().map(|a| a.font));
                let _ = DestroyWindow(self.0);
                if let Some(font) = font {
                    let _ = DeleteObject(HGDIOBJ(font.0));
                }
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, WM_QUIT, WM_QUIT, PM_REMOVE).as_bool() {}
            }
        }
    }
    fn mouse(hwnd: HWND, msg: u32, p: Point) {
        unsafe {
            SendMessageW(
                hwnd,
                msg,
                None,
                Some(LPARAM(
                    ((p.y as i32 as u32) << 16 | (p.x as i32 as u32 & 0xffff)) as isize,
                )),
            );
        }
    }
    fn screen(p: Point) -> Point {
        with(|a| {
            let (l, t, _, _) = a.viewport();
            let tab = &a.tabs[a.tab];
            Point::new(
                l as f64 + (p.x - tab.origin.x) * a.dpi * tab.zoom,
                t as f64 + (p.y - tab.origin.y) * a.dpi * tab.zoom,
            )
        })
        .unwrap()
    }
    fn wait_canvas() {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if with(|a| {
                a.tick_zoom(std::time::Instant::now());
                a.poll_work();
                a.paint().unwrap();
                a.frame.is_none() && !a.dirty
            })
            .unwrap()
            {
                return;
            }
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    fn wait_work() {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let done = with(|a| {
                a.poll_work();
                assert!(a.pending_error.is_none(), "{:?}", a.pending_error);
                a.work.is_none()
            })
            .unwrap();
            if done {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "job timed out");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn yydraw_sheet_link_selects_the_target_on_a_different_page() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("構成 図.yyd");
        let mut doc = Document::default();
        let page = doc.add_page("別ページ".into()).unwrap();
        let id = doc.add_node(Shape::Rectangle, Point::new(280., 320.), None);
        doc.switch_page(0).unwrap();
        format::save(&path, &doc).unwrap();

        let _window = open_window(Document::default());
        open_path_at(path, Some((page, id)));
        wait_work();
        with(|a| {
            let tab = a.current();
            assert_eq!(tab.doc.active_page, page);
            assert_eq!(tab.selected, vec![id]);
            assert!(!tab.dirty());
        })
        .unwrap();
    }
    #[test]
    fn yydraw_native_edit_connect_save_and_export() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            crate::font::register_gdi();
            let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_TAB_CLASSES,
            });
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                hInstance: GetModuleHandleW(None).unwrap().into(),
                lpszClassName: CLASS,
                lpfnWndProc: Some(proc),
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!("yydraw native test"),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                0,
                0,
                1200,
                850,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let window = TestWindow(hwnd);
            let mut app = App::new(hwnd, Document::default(), None).unwrap();
            // Exercise the canvas on a 1024 x 768 logical desktop as well as
            // on high-DPI desktops, without requiring a larger CI monitor.
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                (1024. * app.dpi) as i32,
                (768. * app.dpi) as i32,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .unwrap();
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client).unwrap();
            app.width = client.right;
            app.height = client.bottom;
            app.create_controls().unwrap();
            app.layout();
            app.refresh_tabs();
            app.properties();
            APP.with(|a| *a.borrow_mut() = Some(app));
            assert_eq!(with(|a| a.palette_state.items.len()).unwrap(), SHAPES.len());
            // Shape subcategories use the same native picker and editable nodes.
            let category = with(|a| {
                let index = a
                    .palette_state
                    .categories
                    .iter()
                    .position(|c| c == "基本図形 / 演算子")
                    .unwrap();
                SendMessageW(
                    a.palette_state.category,
                    CB_SETCURSEL,
                    Some(WPARAM(index)),
                    None,
                );
                a.palette_state.category
            })
            .unwrap();
            SendMessageW(
                hwnd,
                WM_COMMAND,
                Some(WPARAM(
                    palette::CATEGORY as usize | ((CBN_SELCHANGE as usize) << 16),
                )),
                Some(LPARAM(category.0 as isize)),
            );
            assert_eq!(with(|a| a.palette_state.items.len()).unwrap(), 6);
            let filter = with(|a| a.filter).unwrap();
            // 名前にない別名で見つけたときは、一致した言葉を分類の横に出す。
            SetWindowTextW(filter, w!("足し算")).unwrap();
            with(|a| {
                assert!(matches!(a.palette_tools[0], Tool::Shape(Shape::Plus)));
                assert!(
                    a.palette_state.items[0]
                        .category
                        .contains("「足し算」に一致")
                );
            });
            SetWindowTextW(filter, w!("+")).unwrap();
            with(|a| {
                // 検索は分類をまたぐ。名前「＋ 加算」は全角でも「+」に一致し、最初に出る。
                assert!(a.palette_state.items.len() > 1);
                assert!(matches!(a.palette_tools[0], Tool::Shape(Shape::Plus)));
                SendMessageW(a.palette, LB_SETCURSEL, Some(WPARAM(0)), None);
                a.choose_palette();
            });
            mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(40., 40.)));
            mouse(hwnd, WM_LBUTTONUP, screen(Point::new(40., 40.)));
            with(|a| {
                assert_eq!(a.tabs[0].doc.nodes[0].shape, Shape::Plus);
                let bytes = format::encode(&a.tabs[0].doc).unwrap();
                assert_eq!(format::decode(&bytes).unwrap(), a.tabs[0].doc);
            });
            command(hwnd, UNDO);
            SetWindowTextW(filter, w!("")).unwrap();
            SendMessageW(category, CB_SETCURSEL, Some(WPARAM(0)), None);
            SendMessageW(
                hwnd,
                WM_COMMAND,
                Some(WPARAM(
                    palette::CATEGORY as usize | ((CBN_SELCHANGE as usize) << 16),
                )),
                Some(LPARAM(category.0 as isize)),
            );
            assert!(with(|a| a.tabs[0].doc.nodes.is_empty()).unwrap());
            for (shape, p) in [
                (Shape::Rounded, Point::new(40., 40.)),
                (Shape::Cylinder, Point::new(360., 160.)),
            ] {
                with(|a| a.tool = Tool::Shape(shape));
                mouse(hwnd, WM_LBUTTONDOWN, screen(p));
                mouse(hwnd, WM_LBUTTONUP, screen(p));
            }
            let ids =
                with(|a| a.tabs[0].doc.nodes.iter().map(|n| n.id).collect::<Vec<_>>()).unwrap();
            assert_eq!(ids.len(), 2);
            let label = with(|a| {
                a.tabs[0].selected = vec![ids[0]];
                a.properties();
                a.label
            })
            .unwrap();
            SetWindowTextW(label, w!("日本語ラベル\r\nArchitecture")).unwrap();
            command(hwnd, APPLY);
            assert!(with(|a| a.tabs[0].doc.nodes[0].label.starts_with("日本語ラベル")).unwrap());
            with(|a| a.tool = Tool::Connect(true));
            wait_canvas();
            mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(184., 80.)));
            let revision = with(|a| a.revision).unwrap();
            mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(360., 200.)));
            with(|a| {
                a.paint().unwrap();
                assert_eq!(a.revision, revision);
                assert!(a.frame.is_none());
                assert_eq!(a.tabs[0].doc.connectors.len(), 0);
                let preview = a.arrow_preview().unwrap();
                assert!(preview.points.len() >= 2);
                assert!(preview.arrow_size > 0.);
            });
            mouse(hwnd, WM_LBUTTONUP, screen(Point::new(360., 200.)));
            assert!(with(|a|matches!(a.tabs[0].doc.connectors[0].start,Endpoint::Attached{node,..}if node==ids[0])).unwrap());
            let endpoints = with(|a| {
                let d = &a.tabs[0].doc;
                (
                    d.endpoint(d.connectors[0].start),
                    d.endpoint(d.connectors[0].end),
                )
            })
            .unwrap();
            with(|a| {
                a.tool = Tool::Select;
                a.tabs[0].selected.clear();
            });
            mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(90., 70.)));
            let revision = with(|a| a.revision).unwrap();
            mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(122., 94.)));
            assert_eq!(
                with(|a| a.revision).unwrap(),
                revision,
                "moving a sprite must not restart full-scene rendering"
            );
            mouse(hwnd, WM_LBUTTONUP, screen(Point::new(122., 94.)));
            let moved = with(|a| {
                let d = &a.tabs[0].doc;
                d.endpoint(d.connectors[0].start)
            })
            .unwrap();
            assert_eq!(moved, Point::new(endpoints.0.x + 32., endpoints.0.y + 24.));
            command(hwnd, UNDO);
            assert_eq!(
                with(|a| {
                    let d = &a.tabs[0].doc;
                    d.endpoint(d.connectors[0].start)
                })
                .unwrap(),
                endpoints.0
            );
            command(hwnd, REDO);
            // Changing a shared property must not collapse the positions of a multiple selection.
            let field = with(|a| {
                a.tabs[0].selected = ids.clone();
                a.properties();
                a.fields[5]
            })
            .unwrap();
            SetWindowTextW(field, w!("FFDD88")).unwrap();
            command(hwnd, APPLY);
            assert!(
                with(
                    |a| a.tabs[0].doc.nodes[0].rect.x != a.tabs[0].doc.nodes[1].rect.x
                        && a.tabs[0].doc.nodes.iter().all(|n| n.fill == 0xffdd88)
                )
                .unwrap()
            );
            command(hwnd, COPY);
            with(|a| assert!(a.apply_chosen_color(colors::FILL, 0x1090d0)));
            assert!(with(|a| a.tabs[0].doc.nodes.iter().all(|n| n.fill == 0x1090d0)).unwrap());
            command(hwnd, UNDO);
            assert!(with(|a| a.tabs[0].doc.nodes.iter().all(|n| n.fill == 0xffdd88)).unwrap());
            with(|a| {
                a.tabs[0].selected = ids.clone();
                a.properties();
            });
            command(hwnd, PASTE);
            assert_eq!(with(|a| a.tabs[0].doc.nodes.len()).unwrap(), 4);
            with(|a| a.tabs[0].doc.validate().unwrap());
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("test.yyd");
            with(|a| a.tabs[0].path = Some(path.clone()));
            assert!(save_current(hwnd, false));
            wait_work();
            let saved = format::load(&path).unwrap();
            assert_eq!(saved, with(|a| a.tabs[0].doc.clone()).unwrap());
            assert!(!with(|a| a.tabs[0].dirty()).unwrap());
            // Invalid property edits must leave both the document and saved file unchanged.
            let field = with(|a| a.fields[2]).unwrap();
            SetWindowTextW(field, w!("-10")).unwrap();
            assert!(!save_current(hwnd, false));
            assert_eq!(format::load(&path).unwrap(), saved);
            with(|a| a.properties());
            with(|a| {
                a.paint().unwrap();
                let o = Export::document(&a.tabs[0].doc);
                let png = a.renderer.png(&a.tabs[0].doc, &o, 1.).unwrap();
                assert!(png.len() > 500);
                let svg = a.renderer.svg(&a.tabs[0].doc, &o).unwrap();
                assert!(svg.contains("<path"));
                assert!(!svg.contains("<text"));
            });
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                let done = with(|a| {
                    a.poll_work();
                    a.paint().unwrap();
                    !a.pixels.is_empty() && a.frame.is_none() && !a.dirty
                })
                .unwrap();
                if done {
                    break;
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            // Search and place a built-in cloud service icon.
            with(|a| {
                let camera = a.image_camera.unwrap();
                let displayed = interaction::Camera {
                    origin: a.tabs[0].origin,
                    scale: a.tabs[0].zoom * a.dpi,
                };
                let revision = a.pixel_revision;
                let cursor = Point::new(600., 300.);
                let anchor = a.document_point(cursor);
                for _ in 0..4 {
                    a.wheel(cursor, 120., true, false);
                    a.paint().unwrap();
                    assert!(a.frame.is_none());
                    assert_eq!(a.pixel_revision, revision);
                    assert_eq!(a.image_camera, Some(camera));
                    assert!(a.document_point(cursor).distance(anchor) < 1e-8);
                }
                let start = std::time::Instant::now();
                let mut previous = a.tabs[0].zoom;
                let target = displayed.scale / a.dpi * 1.15f64.powi(4);
                for ms in [16, 32, 48, 64] {
                    assert!(a.tick_zoom(start + std::time::Duration::from_millis(ms)));
                    assert!(a.tabs[0].zoom > previous && a.tabs[0].zoom < target);
                    assert!(a.document_point(cursor).distance(anchor) < 1e-8);
                    previous = a.tabs[0].zoom;
                }
                let moved = Point::new(650., 340.);
                let now = start + std::time::Duration::from_millis(64);
                let before = a.tabs[0].origin;
                a.follow_zoom_pointer(moved, now);
                assert!(a.tabs[0].origin.distance(before) < 1e-8);
                let moved_anchor = a.document_point(moved);
                a.tick_zoom(start + std::time::Duration::from_millis(96));
                assert!(a.document_point(moved).distance(moved_anchor) < 1e-8);
                a.tick_zoom(start + std::time::Duration::from_millis(250));
                assert!(a.zoom_motion.is_none());
                assert!((a.tabs[0].zoom - target).abs() < 1e-8);
                assert_eq!(a.pixel_revision, revision);
                let dpi = a.dpi;
                a.dpi = 1.25;
                let anchor = a.document_point(moved);
                a.wheel(moved, -120., true, false);
                a.tick_zoom(std::time::Instant::now() + std::time::Duration::from_millis(250));
                assert!((a.tabs[0].zoom - target / 1.15).abs() < 1e-8);
                assert!(a.document_point(moved).distance(anchor) < 1e-8);
                a.dpi = dpi;
                a.tabs[0].origin = displayed.origin;
                a.tabs[0].zoom = displayed.scale / a.dpi;
                a.view_changed();
                a.view_deadline = Some(std::time::Instant::now());
            });
            wait_canvas();
            let filter = with(|a| a.filter).unwrap();
            SetWindowTextW(filter, w!("Azure")).unwrap();
            with(|a| {
                // 選んでいる分類（基本図形）にかかわらず全体から探す。
                assert!(
                    !a.palette_tools.is_empty(),
                    "search must cover every category"
                );
                assert!(a.palette_state.items[0].category.starts_with("Azure / "));
            });
            SetWindowTextW(filter, w!("")).unwrap();
            let combo = with(|a| {
                let i = a
                    .palette_state
                    .categories
                    .iter()
                    .position(|c| c.starts_with("Azure / "))
                    .unwrap();
                SendMessageW(
                    a.palette_state.category,
                    CB_SETCURSEL,
                    Some(WPARAM(i)),
                    None,
                );
                a.palette_state.category
            })
            .unwrap();
            SendMessageW(
                hwnd,
                WM_COMMAND,
                Some(WPARAM(
                    palette::CATEGORY as usize | ((CBN_SELCHANGE as usize) << 16),
                )),
                Some(LPARAM(combo.0 as isize)),
            );
            with(|a| {
                let category = text(a.palette_state.category);
                let expected = yy_draw::catalog::all()
                    .iter()
                    .filter(|e| e.category_path() == category)
                    .count();
                assert_eq!(a.palette_tools.len(), expected);
                assert!(expected >= 3);
                assert!(expected < 714);
            });
            // Original business/IT and friendly illustration icons appear before cloud categories.
            let (azure_index, business_index, friendly_index) = with(|a| {
                let categories = &a.palette_state.categories;
                let business_start = 2 + yy_draw::shapes::CATEGORIES.len();
                assert!(categories[business_start].starts_with("業務・IT / 01 "));
                let friendly = categories
                    .iter()
                    .position(|c| c.starts_with("イラスト / 01 "))
                    .unwrap();
                let aws = categories
                    .iter()
                    .position(|c| c.starts_with("AWS / "))
                    .unwrap();
                assert!(friendly > business_start && friendly < aws);
                let azure =
                    SendMessageW(a.palette_state.category, CB_GETCURSEL, None, None).0 as usize;
                let business = categories
                    .iter()
                    .position(|c| c.starts_with("業務・IT / 03 "))
                    .unwrap();
                (azure, business, friendly)
            })
            .unwrap();
            SetWindowTextW(filter, w!("")).unwrap();
            SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(friendly_index)), None);
            SendMessageW(
                hwnd,
                WM_COMMAND,
                Some(WPARAM(
                    palette::CATEGORY as usize | ((CBN_SELCHANGE as usize) << 16),
                )),
                None,
            );
            assert_eq!(with(|a| a.palette_tools.len()).unwrap(), 10);
            SetWindowTextW(filter, w!("")).unwrap();
            SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(business_index)), None);
            SendMessageW(
                hwnd,
                WM_COMMAND,
                Some(WPARAM(
                    palette::CATEGORY as usize | ((CBN_SELCHANGE as usize) << 16),
                )),
                None,
            );
            assert_eq!(with(|a| a.palette_tools.len()).unwrap(), 10);
            SetWindowTextW(filter, w!("eTl")).unwrap();
            with(|a| {
                assert_eq!(a.palette_state.items[0].label, "ETL・データ変換");
                a.tool = a.palette_tools[0];
            });
            mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(280., 280.)));
            mouse(hwnd, WM_LBUTTONUP, screen(Point::new(280., 280.)));
            with(|a| {
                let d = &a.tabs[0].doc;
                let node = d.nodes.last().unwrap();
                assert_eq!(node.label, "ETL・データ変換");
                assert_eq!(
                    d.assets
                        .iter()
                        .find(|asset| Some(asset.id) == node.asset)
                        .unwrap()
                        .source,
                    "yydraw:business-icons/v1"
                );
            });
            command(hwnd, UNDO);
            SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(azure_index)), None);
            SetWindowTextW(filter, w!("Azure")).unwrap();
            SendMessageW(
                hwnd,
                WM_COMMAND,
                Some(WPARAM(
                    palette::CATEGORY as usize | ((CBN_SELCHANGE as usize) << 16),
                )),
                None,
            );
            with(|a| {
                let bmp = a.test_palette_image();
                if let Some(path) = std::env::var_os("YYDRAW_QA_PALETTE") {
                    std::fs::write(path, bmp).unwrap();
                }
            });
            let palette = with(|a| a.palette).unwrap();
            let count = with(|a| a.tabs[0].doc.nodes.len()).unwrap();
            mouse(palette, WM_LBUTTONDOWN, Point::new(16., 20.));
            assert!(with(|a| a.palette_state.drag.is_some()).unwrap());
            mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(320., 40.)));
            assert!(with(|a| a.palette_state.drag.as_ref().unwrap().active).unwrap());
            with(|a| a.paint().unwrap());
            mouse(hwnd, WM_LBUTTONUP, screen(Point::new(320., 40.)));
            assert_eq!(with(|a| a.tabs[0].doc.nodes.len()).unwrap(), count + 1);
            command(hwnd, UNDO);
            with(|a| {
                SendMessageW(a.palette, LB_SETCURSEL, Some(WPARAM(0)), None);
                a.choose_palette();
            });
            mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(320., 40.)));
            mouse(hwnd, WM_LBUTTONUP, screen(Point::new(320., 40.)));
            assert_eq!(
                with(|a| a.tabs[0].doc.nodes.last().unwrap().shape).unwrap(),
                Shape::Icon
            );
            // The moving layer is prepared once, then the same GPU texture follows
            // pointer motion without a new full-scene worker for every mouse event.
            mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(360., 60.)));
            with(|a| a.paint().unwrap());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                if with(|a| {
                    a.poll_work();
                    a.paint().unwrap();
                    a.preview_visible && a.sprite.is_some() && a.frame.is_none()
                })
                .unwrap()
                {
                    break;
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let revision = with(|a| a.revision).unwrap();
            for i in 0..12 {
                mouse(
                    hwnd,
                    WM_MOUSEMOVE,
                    screen(Point::new(360. + i as f64 * 2., 60. + i as f64)),
                );
                with(|a| a.paint().unwrap());
            }
            assert_eq!(with(|a| a.revision).unwrap(), revision);
            assert!(with(|a| a.frame.is_none()).unwrap());
            command(hwnd, SELECT);
            // Explicit points and editable waypoints are actual native canvas tools.
            // Resizing and reconnecting edit only the target, keeping embedded SVG allocations.
            let (original, corner, svg_allocation) = with(|a| {
                let resize_id = a.tabs[0].doc.nodes.last().unwrap().id;
                a.tabs[0].selected = vec![resize_id];
                a.properties();
                let d = &a.tabs[0].doc;
                let r = d.node(resize_id).unwrap().rect;
                (
                    d.clone(),
                    Point::new(r.x + r.w, r.y + r.h),
                    d.assets[0].svg.as_ptr() as usize,
                )
            })
            .unwrap();
            let click = screen(corner);
            with(|a| {
                let (l, t, w, h) = a.viewport();
                assert!(
                    click.x >= l as f64
                        && click.x < (l as u32 + w) as f64
                        && click.y >= t as f64
                        && click.y < (t as u32 + h) as f64,
                    "resize handle {click:?} outside viewport {:?}, dpi {}, corner {corner:?}",
                    a.viewport(),
                    a.dpi,
                );
            });
            mouse(hwnd, WM_LBUTTONDOWN, click);
            assert!(with(|a| matches!(a.drag, Some(Drag::Resize { .. }))).unwrap());
            for offset in [Point::new(32., 16.), Point::new(16., 32.)] {
                mouse(
                    hwnd,
                    WM_MOUSEMOVE,
                    screen(Point::new(corner.x + offset.x, corner.y + offset.y)),
                );
                assert_eq!(
                    with(|a| a.tabs[0].doc.assets[0].svg.as_ptr() as usize).unwrap(),
                    svg_allocation
                );
            }
            command(hwnd, SELECT);
            assert_eq!(with(|a| a.tabs[0].doc.clone()).unwrap(), original);
            let (end, svg_allocation) = with(|a| {
                let id = a.tabs[0].doc.connectors[0].id;
                a.tabs[0].selected = vec![id];
                a.properties();
                let d = &a.tabs[0].doc;
                (
                    d.endpoint(d.connectors[0].end),
                    d.assets[0].svg.as_ptr() as usize,
                )
            })
            .unwrap();
            mouse(hwnd, WM_LBUTTONDOWN, screen(end));
            assert!(with(|a| matches!(a.drag, Some(Drag::Endpoint { .. }))).unwrap());
            mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(300., 320.)));
            assert_eq!(
                with(|a| a.tabs[0].doc.assets[0].svg.as_ptr() as usize).unwrap(),
                svg_allocation
            );
            command(hwnd, SELECT);
            assert_eq!(with(|a| a.tabs[0].doc.clone()).unwrap(), original);
            with(|a| {
                a.tabs[0].doc.connect(
                    Endpoint::Free(Point::new(80., 480.)),
                    Endpoint::Free(Point::new(480., 480.)),
                    false,
                );
                a.tabs[0].doc.connect(
                    Endpoint::Free(Point::new(280., 400.)),
                    Endpoint::Free(Point::new(280., 600.)),
                    false,
                );
                a.tool = Tool::Shape(Shape::Junction);
            });
            mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(280., 480.)));
            mouse(hwnd, WM_LBUTTONUP, screen(Point::new(280., 480.)));
            assert!(
                with(|a| a.tabs[0]
                    .doc
                    .nodes
                    .iter()
                    .any(|n| n.shape == Shape::Junction))
                .unwrap()
            );
            with(|a| {
                let id = a.tabs[0].doc.connect(
                    Endpoint::Free(Point::new(80., 360.)),
                    Endpoint::Free(Point::new(480., 360.)),
                    false,
                );
                a.tabs[0].selected = vec![id];
                a.tool = Tool::Select;
            });
            mouse(hwnd, WM_LBUTTONDBLCLK, screen(Point::new(200., 360.)));
            assert_eq!(
                with(|a| a.tabs[0].doc.connectors.last().unwrap().waypoints.len()).unwrap(),
                1
            );
            mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(200., 360.)));
            let svg_allocation = with(|a| a.tabs[0].doc.assets[0].svg.as_ptr() as usize).unwrap();
            mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(216., 376.)));
            assert_eq!(
                with(|a| a.tabs[0].doc.assets[0].svg.as_ptr() as usize).unwrap(),
                svg_allocation
            );
            mouse(hwnd, WM_LBUTTONUP, screen(Point::new(216., 376.)));
            assert_eq!(
                with(|a| a.tabs[0].doc.connectors.last().unwrap().waypoints[0]).unwrap(),
                Point::new(216., 376.)
            );
            with(|a| {
                a.tabs[0].doc.add_page("Second".into()).unwrap();
                a.tabs[0]
                    .doc
                    .add_node(Shape::Triangle, Point::new(80., 80.), None);
                a.refresh_pages();
            });
            let pages = with(|a| a.chrome.pages).unwrap();
            assert_eq!(SendMessageW(pages, TCM_GETITEMCOUNT, None, None).0, 2);
            SendMessageW(pages, TCM_SETCURSEL, Some(WPARAM(0)), None);
            let header = NMHDR {
                hwndFrom: pages,
                idFrom: PAGES as usize,
                code: TCN_SELCHANGE,
            };
            SendMessageW(
                hwnd,
                WM_NOTIFY,
                Some(WPARAM(PAGES as usize)),
                Some(LPARAM(&header as *const _ as isize)),
            );
            assert_eq!(with(|a| a.tabs[0].doc.active_page).unwrap(), 0);
            command(hwnd, 52);
            assert_eq!(with(|a| a.tabs[0].doc.pages.len()).unwrap(), 3);
            command(hwnd, 62);
            command(hwnd, 63);
            with(|a| {
                a.tabs[0].selected = vec![a.tabs[0].doc.nodes[0].id];
                let (d, o) = a.export_document().unwrap();
                assert_eq!(d.nodes.len(), 1);
                assert!(o.text);
            });
            // Visible extra handles create exact, persistent connections in selection mode.
            let ports = with(|a| {
                a.tool = Tool::Select;
                a.tabs[0].selected.clear();
                let d = &a.tabs[0].doc;
                let first = &d.nodes[0];
                let second = &d.nodes[1];
                // 格子間隔の接続点（中点以外）を選ぶ。
                let grid = |n: &Node| {
                    let ids = ports::ids(n);
                    ids.iter().copied().find(|&i| i >= 20).unwrap_or(ids[0])
                };
                let start = Endpoint::Attached {
                    node: first.id,
                    side: grid(first),
                };
                let end = Endpoint::Attached {
                    node: second.id,
                    side: grid(second),
                };
                (
                    start,
                    end,
                    d.endpoint(start),
                    d.endpoint(end),
                    d.connectors.len(),
                    ports::ids(first).len(),
                    ports::ids(second).len(),
                )
            })
            .unwrap();
            mouse(hwnd, WM_MOUSEMOVE, screen(ports.2));
            with(|a| {
                assert_eq!(a.hover_port, Some(ports.0));
                assert_eq!(a.connection_markers().len(), ports.5);
                assert!(a.connection_markers().iter().any(|p| p.active));
            });
            mouse(hwnd, WM_LBUTTONDOWN, screen(ports.2));
            assert!(with(|a| matches!(a.drag, Some(Drag::Connect { .. }))).unwrap());
            mouse(hwnd, WM_MOUSEMOVE, screen(ports.3));
            with(|a| {
                assert_eq!(a.hover_port, Some(ports.1));
                assert_eq!(a.connection_markers().len(), ports.5 + ports.6);
            });
            mouse(hwnd, WM_LBUTTONUP, screen(ports.3));
            with(|a| {
                let d = &a.tabs[0].doc;
                assert_eq!(d.connectors.len(), ports.4 + 1);
                let c = d.connectors.last().unwrap();
                assert_eq!(c.start, ports.0);
                assert_eq!(c.end, ports.1);
                assert_eq!(
                    yy_draw::format::decode(&yy_draw::format::encode(d).unwrap()).unwrap(),
                    *d
                );
            });
            // Shift and Tab build a manual cardinal route; settings affect preview and exports.
            with(|a| {
                a.tabs[0].selected.clear();
                a.tool = Tool::Connect(false);
                a.properties();
            });
            let (corners, radius) = with(|a| (a.fields[9], a.fields[10])).unwrap();
            SendMessageW(corners, CB_SETCURSEL, Some(WPARAM(1)), None);
            SendMessageW(
                hwnd,
                WM_COMMAND,
                Some(WPARAM(
                    (PROP + 9) as usize | ((CBN_SELCHANGE as usize) << 16),
                )),
                None,
            );
            SetWindowTextW(radius, w!("16")).unwrap();
            command(hwnd, APPLY);
            assert!(with(|a| a.rounded_lines && a.corner_radius == 16.).unwrap());
            let shift = ShiftGuard::press();
            mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(40., 440.)));
            mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(160., 456.)));
            assert!(shortcut(hwnd, VK_TAB.0));
            mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(120., 504.)));
            assert!(shortcut(hwnd, VK_TAB.0));
            assert!(shortcut(hwnd, VK_BACK.0));
            assert!(shortcut(hwnd, VK_TAB.0));
            mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(280., 480.)));
            with(|a| {
                let revision = a.revision;
                let preview = a.arrow_preview().unwrap();
                assert_eq!(preview.corner_radius, 16. * a.dpi * a.tabs[0].zoom);
                assert_eq!(preview.points.len(), 4);
                a.paint().unwrap();
                assert_eq!(a.revision, revision);
            });
            mouse(hwnd, WM_LBUTTONUP, screen(Point::new(280., 480.)));
            drop(shift);
            with(|a| {
                let d = &a.tabs[0].doc;
                let c = d.connectors.last().unwrap();
                assert_eq!(
                    c.waypoints,
                    vec![Point::new(160., 440.), Point::new(160., 504.)]
                );
                assert_eq!(d.endpoint(c.end), Point::new(280., 504.));
                assert!(!c.orthogonal);
                assert_eq!(c.corner_radius, 16.);
                assert!(geometry::connector_path(d, d.connectors.len() - 1).contains(" Q "));
                assert_eq!(format::decode(&format::encode(d).unwrap()).unwrap(), *d);
            });
            SendMessageW(corners, CB_SETCURSEL, Some(WPARAM(0)), None);
            command(hwnd, APPLY);
            assert_eq!(
                with(|a| a.tabs[0].doc.connectors.last().unwrap().corner_radius).unwrap(),
                0.
            );
            SendMessageW(corners, CB_SETCURSEL, Some(WPARAM(1)), None);
            SetWindowTextW(radius, w!("-1")).unwrap();
            assert!(!with(|a| a.apply_properties()).unwrap());
            SetWindowTextW(radius, w!("8")).unwrap();
            command(hwnd, APPLY);
            assert_eq!(
                with(|a| a.tabs[0].doc.connectors.last().unwrap().corner_radius).unwrap(),
                8.
            );
            command(hwnd, UNDO);
            assert_eq!(
                with(|a| a.tabs[0].doc.connectors.last().unwrap().corner_radius).unwrap(),
                0.
            );
            command(hwnd, REDO);
            assert_eq!(
                with(|a| a.tabs[0].doc.connectors.last().unwrap().corner_radius).unwrap(),
                8.
            );
            let count = with(|a| a.tabs[0].doc.connectors.len()).unwrap();
            with(|a| a.tool = Tool::Connect(true));
            let shift = ShiftGuard::press();
            mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(40., 440.)));
            mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(80., 440.)));
            assert!(shortcut(hwnd, VK_TAB.0));
            assert!(shortcut(hwnd, VK_ESCAPE.0));
            drop(shift);
            assert_eq!(with(|a| a.tabs[0].doc.connectors.len()).unwrap(), count);
            // Group-aware selection, menu state, both alignment references and Undo.
            let original_tab = with(|a| {
                let old = a.tab;
                let mut d = Document::default();
                for p in [
                    Point::new(40., 40.),
                    Point::new(240., 120.),
                    Point::new(440., 220.),
                ] {
                    d.add_node(Shape::Rectangle, p, None);
                    let n = d.nodes.last_mut().unwrap();
                    n.rect.w = 100.;
                    n.rect.h = 60.;
                }
                d.connect(
                    Endpoint::Attached {
                        node: d.nodes[0].id,
                        side: 1,
                    },
                    Endpoint::Attached {
                        node: d.nodes[1].id,
                        side: 3,
                    },
                    true,
                );
                a.tabs.push(Tab::new(d, None));
                a.tab = a.tabs.len() - 1;
                a.tabs[a.tab].selected =
                    vec![a.tabs[a.tab].doc.nodes[0].id, a.tabs[a.tab].doc.nodes[1].id];
                a.properties();
                a.refresh_tabs();
                a.invalidate();
                old
            })
            .unwrap();
            let mut keys = [0; 256];
            GetKeyboardState(&mut keys).unwrap();
            let restore = ShiftGuard(keys);
            keys[VK_CONTROL.0 as usize] |= 0x80;
            SetKeyboardState(&keys).unwrap();
            assert!(shortcut(hwnd, 0x47));
            drop(restore);
            with(|a| {
                let t = &a.tabs[a.tab];
                assert_eq!(t.selected.len(), 3);
                assert_eq!(t.doc.nodes[0].group, t.doc.connectors[0].group);
            });
            with(|a| a.tabs[a.tab].selected.clear());
            mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(80., 70.)));
            mouse(hwnd, WM_LBUTTONUP, screen(Point::new(80., 70.)));
            assert_eq!(with(|a| a.tabs[a.tab].selected.len()).unwrap(), 3);
            let shift = ShiftGuard::press();
            mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(480., 250.)));
            mouse(hwnd, WM_LBUTTONUP, screen(Point::new(480., 250.)));
            drop(shift);
            assert_eq!(with(|a| a.tabs[a.tab].selected.len()).unwrap(), 4);
            command(hwnd, ALIGN_BOTTOM);
            with(|a| {
                let d = &a.tabs[a.tab].doc;
                assert_eq!(d.nodes[1].rect.y - d.nodes[0].rect.y, 80.);
                assert_eq!(
                    d.nodes[1].rect.y + d.nodes[1].rect.h,
                    d.nodes[2].rect.y + d.nodes[2].rect.h
                );
                let bytes = format::encode(d).unwrap();
                assert_eq!(format::decode(&bytes).unwrap(), *d);
                let id = d.nodes[0].id;
                a.tabs[a.tab].selected = d.expanded_selection(&[id]);
            });
            command(hwnd, ALIGN_PAGE);
            command(hwnd, CENTER_X);
            with(|a| {
                let t = &a.tabs[a.tab];
                let units = t.doc.layout_units(&t.selected);
                assert_eq!(units[0].bounds.center().x, t.doc.page_bounds().w / 2.);
                let menu = CreatePopupMenu().unwrap();
                fill_menu(menu, arrange::ALIGN).unwrap();
                a.update_menu(menu);
                assert_ne!(
                    GetMenuState(menu, DISTRIBUTE as u32, MF_BYCOMMAND) & MF_GRAYED.0,
                    0
                );
                assert_eq!(
                    GetMenuState(menu, CENTER_X as u32, MF_BYCOMMAND) & MF_GRAYED.0,
                    0
                );
                DestroyMenu(menu).unwrap();
            });
            command(hwnd, UNGROUP);
            with(|a| {
                let t = &mut a.tabs[a.tab];
                assert!(t.doc.nodes.iter().all(|n| n.group.is_none()));
                assert!(t.doc.connectors[0].group.is_none());
                t.selected = t.doc.nodes.iter().map(|n| n.id).collect();
            });
            command(hwnd, DISTRIBUTE);
            let arranged = with(|a| a.tabs[a.tab].doc.clone()).unwrap();
            let r: Vec<_> = arranged.nodes.iter().map(|n| n.rect).collect();
            let mut xs = r.clone();
            xs.sort_by(|a, b| a.x.total_cmp(&b.x));
            assert!((xs[1].x - xs[0].x - xs[0].w - (xs[2].x - xs[1].x - xs[1].w)).abs() < 1e-8);
            command(hwnd, UNDO);
            command(hwnd, REDO);
            assert_eq!(with(|a| a.tabs[a.tab].doc.clone()).unwrap(), arranged);
            with(|a| {
                a.tabs.pop();
                a.tab = original_tab;
                a.layout_reference = layout::Reference::Selection;
                a.properties();
                a.refresh_tabs();
                a.invalidate();
            });
            // A save snapshot must not clear edits made while its worker is running.
            assert!(save_current(hwnd, false));
            with(|a| {
                a.close_after = Some(a.tabs[0].uid);
                a.tabs[0].doc.nodes[0]
                    .label
                    .push_str(" changed during save")
            });
            wait_work();
            assert!(with(|a| a.tabs[0].dirty()).unwrap());
            assert_eq!(with(|a| a.tabs.len()).unwrap(), 1);
            assert!(with(|a| a.close_after.is_none()).unwrap());
            // A cancelled read must not create a tab even when its result is already queued.
            with(|a| {
                let task = yy_draw::jobs::Task::spawn(|_| {
                    Ok(work::Outcome::Opened {
                        path: PathBuf::from("cancelled.yyd"),
                        doc: Document::default(),
                        converted: false,
                        focus: None,
                    })
                });
                task.control.cancel();
                a.work = Some(task);
            });
            wait_work();
            assert_eq!(with(|a| a.tabs.len()).unwrap(), 1);
            // draw.io 形式は保存先のない文書として開き、元のファイルを上書きしない
            let source = dir.path().join("構成.drawio");
            let xml =
                yy_draw::drawio::export(&with(|a| a.tabs[0].doc.clone()).unwrap(), None).unwrap();
            std::fs::write(&source, &xml).unwrap();
            open_path(hwnd, source.clone());
            wait_work();
            with(|a| {
                assert!(a.pending_error.is_none(), "{:?}", a.pending_error);
                assert_eq!((a.tabs.len(), a.tab), (2, 1));
                let (original, tab) = (&a.tabs[0], &a.tabs[1]);
                // 開いた文書は先頭のページから表示するため、ページごとに比べる
                let counts = |doc: &Document| -> Vec<_> {
                    let mut doc = doc.clone();
                    (0..doc.pages.len())
                        .map(|i| {
                            doc.switch_page(i).unwrap();
                            (doc.nodes.len(), doc.connectors.len())
                        })
                        .collect()
                };
                assert_eq!(counts(&tab.doc), counts(&original.doc));
                assert!(tab.path.is_none() && !tab.dirty());
                assert_eq!(tab.imported.as_deref(), Some(source.as_path()));
            });
            // 保存先にも元のファイルを選べない（選んだとみなして保存を呼ぶ）
            with(|a| a.tabs[1].path = Some(source.clone()));
            assert!(!save_current(hwnd, false));
            assert!(!with(|a| a.busy()).unwrap());
            assert_eq!(std::fs::read_to_string(&source).unwrap(), xml);
            let converted = dir.path().join("構成.yyd");
            with(|a| a.tabs[1].path = Some(converted.clone()));
            assert!(save_current(hwnd, false));
            wait_work();
            assert_eq!(
                format::load(&converted).unwrap(),
                with(|a| a.tabs[1].doc.clone()).unwrap()
            );
            assert!(with(|a| a.tabs[1].imported.is_none()).unwrap());
            // 壊れたファイルはタブを増やさずエラーにする
            std::fs::write(&source, "<mxfile><diagram>壊れ").unwrap();
            open_path(hwnd, source);
            let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while with(|a| {
                a.poll_work();
                a.work.is_some()
            })
            .unwrap()
            {
                assert!(std::time::Instant::now() < end, "job timed out");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            with(|a| {
                assert!(a.pending_error.take().is_some());
                assert_eq!(a.tabs.len(), 2);
                a.tabs.pop();
                a.tab = 0;
                a.properties();
                a.refresh_tabs();
            });
            // Close is authorized only after the unchanged snapshot has reached disk.
            assert!(save_current(hwnd, false));
            with(|a| a.close_after = Some(a.tabs[0].uid));
            let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                let message = with(|a| a.poll_work()).flatten();
                if let Some(message) = message {
                    assert_eq!(message, work::CLOSE_SAVED);
                    break;
                }
                assert!(std::time::Instant::now() < end);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert!(!with(|a| a.tabs[0].dirty()).unwrap());
            drop(window);
        }
    }
    #[test]
    fn yydraw_styles_rotate_and_keep_line_ends() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            crate::font::register_gdi();
            let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_TAB_CLASSES | ICC_LISTVIEW_CLASSES,
            });
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                hInstance: GetModuleHandleW(None).unwrap().into(),
                lpszClassName: CLASS,
                lpfnWndProc: Some(proc),
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!("yydraw styles test"),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                0,
                0,
                1024,
                768,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let window = TestWindow(hwnd);
            let mut doc = Document {
                snap: false,
                ..Default::default()
            };
            let a = doc.add_node(Shape::Rectangle, Point::new(100., 100.), None);
            let b = doc.add_node(Shape::Ellipse, Point::new(400., 100.), None);
            doc.nodes[0].style.meta.tooltip = "説明".into();
            let line = doc.connect(
                Endpoint::Attached { node: a, side: 1 },
                Endpoint::Attached { node: b, side: 3 },
                false,
            );
            let mut app = App::new(hwnd, doc, None).unwrap();
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client).unwrap();
            app.width = client.right;
            app.height = client.bottom;
            app.create_controls().unwrap();
            app.layout();
            app.refresh_tabs();
            app.properties();
            APP.with(|a| *a.borrow_mut() = Some(app));
            let rect = with(|a| a.tabs[0].doc.nodes[0].rect).unwrap();
            let select = |ids: Vec<Id>| {
                with(|a| {
                    a.tabs[0].selected = ids;
                    a.properties();
                });
            };
            select(vec![a]);
            // 上のつまみを右へ引くと時計回りに 90° 回る。Esc で元に戻る
            let handle = editing::rotation_handle(rect);
            let center = rect.center();
            let right = Point::new(center.x + 80., center.y + 1.);
            for keep in [false, true] {
                mouse(hwnd, WM_LBUTTONDOWN, screen(handle));
                assert!(with(|a| matches!(a.drag, Some(Drag::Rotate { .. }))).unwrap());
                mouse(hwnd, WM_MOUSEMOVE, screen(right));
                assert_eq!(
                    with(|a| (
                        a.tabs[0].doc.nodes[0].style.rotation,
                        a.drag_badge().unwrap().1
                    )),
                    Some((90., "90°".into()))
                );
                if keep {
                    mouse(hwnd, WM_LBUTTONUP, screen(right));
                } else {
                    command(hwnd, SELECT);
                    assert_eq!(with(|a| a.tabs[0].doc.nodes[0].style.rotation), Some(0.));
                }
            }
            // 回転後の見た目の右下（回転前の右上）をつかむと、反対側の角は動かない
            let node = with(|a| a.tabs[0].doc.nodes[0].clone()).unwrap();
            let corner = node.turned(Point::new(rect.x + rect.w, rect.y));
            let fixed = node.turned(Point::new(rect.x, rect.y + rect.h));
            mouse(hwnd, WM_LBUTTONDOWN, screen(corner));
            assert!(with(|a| matches!(a.drag, Some(Drag::Resize { .. }))).unwrap());
            mouse(
                hwnd,
                WM_LBUTTONUP,
                screen(Point::new(corner.x + 20., corner.y + 40.)),
            );
            let node = with(|a| a.tabs[0].doc.nodes[0].clone()).unwrap();
            assert!(node.rect.w > rect.w + 30. && node.rect.h > rect.h + 10.);
            let now = node.turned(Point::new(node.rect.x, node.rect.y + node.rect.h));
            assert!(now.distance(fixed) < 1e-6, "{now:?} {fixed:?}");
            // 「書式」の切り替えは元に戻せ、メニューに今の状態が出る
            select(vec![a, line]);
            let before = with(|a| a.tabs[0].doc.clone()).unwrap();
            command(hwnd, 204);
            let shadows = with(|a| {
                let d = &a.tabs[0].doc;
                (d.nodes[0].style.shadow, d.connectors[0].style.shadow)
            });
            assert_eq!(shadows, Some((true, true)));
            let menu = menu().unwrap();
            with(|a| a.update_menu(menu));
            assert_ne!(GetMenuState(menu, 204, MF_BYCOMMAND) & MF_CHECKED.0, 0);
            assert_eq!(GetMenuState(menu, 205, MF_BYCOMMAND) & MF_CHECKED.0, 0);
            DestroyMenu(menu).unwrap();
            command(hwnd, UNDO);
            assert_eq!(with(|a| a.tabs[0].doc.clone()).unwrap(), before);
            // 端を付け替えると、任意の位置の指定は消える
            with(|a| {
                let end = Point::new(1., 0.25);
                a.tabs[0].doc.connectors[0].style.pins[0] = Some((1, end));
                a.tabs[0].doc.validate().unwrap();
            });
            select(vec![line]);
            let start = with(|a| {
                let d = &a.tabs[0].doc;
                d.line_end(&d.connectors[0], false)
            })
            .unwrap();
            let free = Point::new(300., 300.);
            mouse(hwnd, WM_LBUTTONDOWN, screen(start));
            assert!(with(|a| matches!(a.drag, Some(Drag::Endpoint { .. }))).unwrap());
            mouse(hwnd, WM_LBUTTONUP, screen(free));
            with(|a| {
                let d = &a.tabs[0].doc;
                assert_eq!(d.connectors[0].style.pins[0], None);
                assert!(d.line_end(&d.connectors[0], false).distance(free) < 1.);
            });
            // 図形を指すとツールチップが出る
            select(vec![]);
            mouse(hwnd, WM_MOUSEMOVE, screen(node.rect.center()));
            assert_eq!(with(|a| a.drag_badge().unwrap().1), Some("説明".into()));
            // ページの背景色は出力の背景より優先する
            with(|a| {
                a.tabs[0].doc.pages[0].background = Some(0x102030);
                assert_eq!(a.export_document().unwrap().1.background, Some(0x102030));
                a.tabs[0].doc.pages[0].background = None;
                assert_eq!(a.export_document().unwrap().1.background, None);
            });
            drop(window);
        }
    }
    /// `doc` を開いた、CI の画面にも収まる大きさの窓を作る。
    fn open_window(doc: Document) -> TestWindow {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            crate::font::register_gdi();
            let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_TAB_CLASSES | ICC_LISTVIEW_CLASSES,
            });
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                hInstance: GetModuleHandleW(None).unwrap().into(),
                lpszClassName: CLASS,
                lpfnWndProc: Some(proc),
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!("yydraw guides test"),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                0,
                0,
                1024,
                768,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let window = TestWindow(hwnd);
            let mut app = App::new(hwnd, doc, None).unwrap();
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client).unwrap();
            app.width = client.right;
            app.height = client.bottom;
            app.create_controls().unwrap();
            app.layout();
            app.refresh_tabs();
            app.properties();
            app.poll_chrome();
            APP.with(|a| *a.borrow_mut() = Some(app));
            window
        }
    }
    #[test]
    fn yydraw_guides_appear_only_while_dragging_and_panel_follows_selection() {
        let mut doc = Document::default();
        for (x, y) in [(40., 40.), (201., 160.)] {
            doc.add_node(Shape::Rectangle, Point::new(x, y), None);
            let n = doc.nodes.last_mut().unwrap();
            n.rect = Rect {
                x,
                y,
                w: 100.,
                h: 60.,
            };
        }
        let window = open_window(doc);
        let hwnd = window.0;
        let screen = |p: Point| {
            with(|a| {
                let (l, t, _, _) = a.viewport();
                let (origin, scale) = (a.tabs[0].origin, a.dpi * a.tabs[0].zoom);
                Point::new(
                    f64::from(l) + (p.x - origin.x) * scale,
                    f64::from(t) + (p.y - origin.y) * scale,
                )
            })
            .unwrap()
        };
        let mouse = |target: HWND, msg, p: Point| unsafe {
            let lp = LPARAM(((p.y as i32) << 16 | (p.x as i32 & 0xffff)) as isize);
            SendMessageW(target, msg, Some(WPARAM(1)), Some(lp));
        };
        let rect = |i: usize| with(|a| a.tabs[0].doc.nodes[i].rect).unwrap();
        let fields = || with(|a| a.visible_fields()).unwrap();
        let guides = || with(|a| (a.guides.lines.len(), a.guides.spans.len())).unwrap();
        assert!(fields().is_empty(), "未選択では図の設定だけを出す");

        // 左端が 3 だけ離れた位置まで動かすと、方眼（8）ではなく相手の 201 に揃う
        mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(90., 70.)));
        mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(248., 70.)));
        assert_eq!(rect(0).x, 201.);
        assert_eq!(guides(), (2, 0));
        with(|a| a.paint().unwrap());
        mouse(hwnd, WM_LBUTTONUP, screen(Point::new(248., 70.)));
        assert_eq!(guides(), (0, 0), "離したら消える");
        assert_eq!(rect(0).x, 201.);
        with(|a| a.poll_chrome());
        assert_eq!(fields(), [5, 6, 7]);
        command(hwnd, UNDO);
        assert_eq!(rect(0).x, 40., "1 回の操作として戻せる");

        // 右下のつまみで、相手と同じ高さ・幅へ
        with(|a| {
            a.tabs[0].doc.nodes[1].rect.w = 131.;
            a.tabs[0].doc.nodes[1].rect.h = 83.;
            a.tabs[0].selected = vec![a.tabs[0].doc.nodes[0].id];
            a.properties();
        });
        mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(140., 100.)));
        mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(174., 120.)));
        assert_eq!((rect(0).w, rect(0).h), (131., 83.));
        assert_eq!(guides().1, 4);
        with(|a| a.paint().unwrap());
        mouse(hwnd, WM_LBUTTONUP, screen(Point::new(174., 120.)));
        assert_eq!(guides(), (0, 0));

        // 一覧から引き出したときも揃い、見えていた位置に置く
        let list = with(|a| a.palette).unwrap();
        mouse(list, WM_LBUTTONDOWN, Point::new(16., 20.));
        mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(300., 290.)));
        let size = shapes::default_size(Shape::Rectangle);
        let near = Point::new(203. + size.0 / 2., 290.);
        mouse(hwnd, WM_MOUSEMOVE, screen(near));
        assert!(guides().0 > 0);
        let place = with(|a| a.palette_state.drag.as_ref().unwrap().place).unwrap();
        assert_eq!(place.unwrap().x, 201.);
        with(|a| a.paint().unwrap());
        mouse(hwnd, WM_LBUTTONUP, screen(near));
        assert_eq!(guides(), (0, 0));
        assert_eq!(Some(Point::new(rect(2).x, rect(2).y)), place);
        command(hwnd, UNDO);

        // 切ると方眼だけに合わせる
        command(hwnd, chrome::GUIDES);
        let before = rect(0);
        mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(90., 70.)));
        mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(248., 70.)));
        assert_eq!((rect(0).x, guides()), (before.x + 160., (0, 0)));
        mouse(hwnd, WM_LBUTTONUP, screen(Point::new(248., 70.)));
        command(hwnd, UNDO);
        command(hwnd, chrome::GUIDES);

        // 線を選ぶと線の欄に替わり、交差の選択肢が効く
        with(|a| {
            let ids: Vec<_> = a.tabs[0].doc.nodes.iter().map(|n| n.id).collect();
            let line = a.tabs[0].doc.connect(
                Endpoint::Attached {
                    node: ids[0],
                    side: 1,
                },
                Endpoint::Attached {
                    node: ids[1],
                    side: 3,
                },
                true,
            );
            a.tabs[0].selected = vec![line];
            a.properties();
            a.poll_chrome();
        });
        assert_eq!(fields(), [6, 7, 8, 9, 10, 14]);
        let jump = with(|a| a.fields[8]).unwrap();
        unsafe {
            SendMessageW(jump, CB_SETCURSEL, Some(WPARAM(2)), None);
            let wp = WPARAM((PROP + 8) as usize | ((CBN_SELCHANGE as usize) << 16));
            SendMessageW(hwnd, WM_COMMAND, Some(wp), None);
        }
        assert_eq!(
            with(|a| a.tabs[0].doc.connectors[0].jump).unwrap(),
            Jump::Never
        );
        // 文字の編集はその欄を開き、選択を外すと図の設定に戻る
        with(|a| a.edit_label());
        assert_eq!(fields(), [13]);
        with(|a| {
            a.tabs[0].selected.clear();
            a.properties();
            a.poll_chrome();
        });
        assert!(fields().is_empty());
        // 倍率のボタンはキャンバスの中央を保つ
        command(hwnd, chrome::ZOOM_IN);
        with(|a| {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(1);
            a.tick_zoom(end);
            assert!((a.tabs[0].zoom - 1.3225).abs() < 1e-6);
        });
        command(hwnd, chrome::ZOOM_100);
        with(|a| {
            a.tick_zoom(std::time::Instant::now() + std::time::Duration::from_secs(1));
            assert!((a.tabs[0].zoom - 1.).abs() < 1e-9);
        });
        // 格子の一覧は左右のキーで隣へ動く
        unsafe {
            SendMessageW(list, LB_SETCURSEL, Some(WPARAM(0)), None);
            with(|a| a.palette_state.column = 0);
            for _ in 0..4 {
                SendMessageW(list, WM_KEYDOWN, Some(WPARAM(0x27)), None);
            }
            assert_eq!(SendMessageW(list, LB_GETCURSEL, None, None).0, 1);
        }
        with(|a| {
            assert_eq!(a.palette_state.column, 1);
            let chosen = a.palette_state.items[4].tool;
            assert!(matches!((a.tool, chosen), (Tool::Shape(x), Tool::Shape(y)) if x == y));
        });
        drop(window);
    }
    #[test]
    fn yydraw_layers_group_edit_and_curves() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            crate::font::register_gdi();
            let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_TAB_CLASSES | ICC_LISTVIEW_CLASSES,
            });
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                hInstance: GetModuleHandleW(None).unwrap().into(),
                lpszClassName: CLASS,
                lpfnWndProc: Some(proc),
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!("yydraw layers test"),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                0,
                0,
                1024,
                768,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let window = TestWindow(hwnd);
            // 背面の大きな図形と、グループ（図形 2 つと線）とそのコピー
            let mut doc = Document {
                snap: false,
                ..Default::default()
            };
            let back = doc.add_node(Shape::Rectangle, Point::new(0., 0.), None);
            doc.nodes[0].rect.w = 600.;
            doc.nodes[0].rect.h = 400.;
            let a = doc.add_node(Shape::Rectangle, Point::new(40., 40.), None);
            let b = doc.add_node(Shape::Ellipse, Point::new(240., 40.), None);
            doc.connect(
                Endpoint::Attached { node: a, side: 1 },
                Endpoint::Attached { node: b, side: 3 },
                true,
            );
            let members = doc.group_objects(&[a, b]).unwrap();
            let copies = doc.duplicate(&members);
            doc.translate(&copies, 0., 200.);
            let copy_a = copies[0];
            let mut app = App::new(hwnd, doc, None).unwrap();
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client).unwrap();
            app.width = client.right;
            app.height = client.bottom;
            app.create_controls().unwrap();
            app.layout();
            app.refresh_tabs();
            app.properties();
            APP.with(|a| *a.borrow_mut() = Some(app));
            let list = with(|a| a.layer_list).unwrap();
            let rows = || SendMessageW(list, LVM_GETITEMCOUNT, None, None).0;
            assert_eq!(rows(), 1);

            // レイヤーを足すと一覧の先頭（手前）に出て、今のレイヤーになる
            command(hwnd, layers::ADD);
            assert_eq!(rows(), 2);
            let top = with(|a| a.tabs[0].doc.active_layer).unwrap();
            assert_ne!(top, 0);
            // 選択を手前のレイヤーへ移す
            with(|app| app.tabs[0].selected = vec![a]);
            command(hwnd, layers::MOVE_HERE);
            assert!(
                with(|a| a.tabs[0]
                    .doc
                    .nodes
                    .iter()
                    .filter(|n| n.layer == top)
                    .count())
                .unwrap()
                    == 2
            );
            // 一覧のチェックを外すと奥のレイヤー（2 行目）を隠し、選べなくなる
            let mut state = LVITEMW {
                stateMask: LVIS_STATEIMAGEMASK,
                state: LIST_VIEW_ITEM_STATE_FLAGS(1 << 12),
                ..Default::default()
            };
            SendMessageW(
                list,
                LVM_SETITEMSTATE,
                Some(WPARAM(1)),
                Some(LPARAM(&mut state as *mut _ as isize)),
            );
            assert!(!with(|a| a.tabs[0].doc.layer_visible(0)).unwrap());
            let empty = screen(Point::new(420., 350.));
            mouse(hwnd, WM_LBUTTONDOWN, empty);
            mouse(hwnd, WM_LBUTTONUP, empty);
            assert!(with(|a| a.tabs[0].selected.is_empty()).unwrap());
            assert!(!with(|a| a.tabs[0].doc.is_visible(back)).unwrap());
            // 元に戻すと表示も戻る
            command(hwnd, UNDO);
            assert!(with(|a| a.tabs[0].doc.layer_visible(0)).unwrap());
            // 今のレイヤーを奥へ
            command(hwnd, layers::DOWN);
            assert_eq!(with(|a| a.tabs[0].doc.layers[0].id).unwrap(), top);
            command(hwnd, UNDO);
            assert_eq!(with(|a| a.tabs[0].doc.layers[1].id).unwrap(), top);

            // グループの編集: 図形をダブルクリックして入ると、ほかのものは選べない
            let inside = screen(Point::new(60., 60.));
            mouse(hwnd, WM_LBUTTONDBLCLK, inside);
            assert!(with(|a| a.tabs[0].editing.is_some()).unwrap());
            let copy = screen(Point::new(60., 260.));
            mouse(hwnd, WM_LBUTTONDOWN, copy);
            mouse(hwnd, WM_LBUTTONUP, copy);
            assert!(with(|a| a.tabs[0].selected.is_empty()).unwrap());
            // 中の図形は一つずつ選べる
            mouse(hwnd, WM_LBUTTONDOWN, inside);
            mouse(hwnd, WM_LBUTTONUP, inside);
            assert_eq!(with(|a| a.tabs[0].selected.clone()).unwrap(), vec![a]);
            let fill = with(|a| a.fields[5]).unwrap();
            SetWindowTextW(fill, w!("FFCC66")).unwrap();
            command(hwnd, APPLY);
            // Esc で選択を外し、もう一度で編集を終えてコピーへ反映する
            command(hwnd, SELECT);
            assert!(with(|a| a.tabs[0].editing.is_some()).unwrap());
            command(hwnd, SELECT);
            assert!(with(|a| a.tabs[0].editing.is_none()).unwrap());
            assert_eq!(
                with(|a| a.tabs[0].doc.node(copy_a).unwrap().fill).unwrap(),
                0xffcc66
            );
            // 反映は 1 回の操作で元に戻せる
            command(hwnd, UNDO);
            assert_ne!(
                with(|a| a.tabs[0].doc.node(copy_a).unwrap().fill).unwrap(),
                0xffcc66
            );
            assert_eq!(
                with(|app| app.tabs[0].doc.node(a).unwrap().fill).unwrap(),
                0xffcc66
            );
            command(hwnd, REDO);

            // 曲線ツールで引いた線は曲線になり、線の形の欄にも出る
            command(hwnd, CURVE);
            let from = screen(Point::new(400., 330.));
            let to = screen(Point::new(470., 380.));
            mouse(hwnd, WM_LBUTTONDOWN, from);
            mouse(hwnd, WM_MOUSEMOVE, to);
            mouse(hwnd, WM_LBUTTONUP, to);
            let c = with(|a| a.tabs[0].doc.connectors.last().unwrap().clone()).unwrap();
            assert!(c.curved, "{c:?}");
            assert_eq!(c.layer, top);
            with(|a| {
                a.tabs[0].selected = vec![c.id];
                a.properties();
            });
            assert_eq!(with(|a| text(a.fields[14])).unwrap(), LINE_SHAPES[2]);
            with(|a| a.tabs[0].doc.validate().unwrap());
            // 表示移動ツール: 左ドラッグで表示（方眼紙）がずれ、図形は動かない
            let before = with(|a| (a.tabs[0].origin, a.tabs[0].doc.clone())).unwrap();
            command(hwnd, PAN);
            let from = screen(Point::new(300., 200.));
            let to = Point::new(from.x - 60., from.y - 30.);
            mouse(hwnd, WM_LBUTTONDOWN, from);
            mouse(hwnd, WM_MOUSEMOVE, to);
            mouse(hwnd, WM_LBUTTONUP, to);
            let (origin, doc, zoom, dpi) = with(|a| {
                (
                    a.tabs[0].origin,
                    a.tabs[0].doc.clone(),
                    a.tabs[0].zoom,
                    a.dpi,
                )
            })
            .unwrap();
            assert!(
                (origin.x - (before.0.x + 60. / (zoom * dpi))).abs() < 1e-6,
                "{origin:?}"
            );
            assert!((origin.y - (before.0.y + 30. / (zoom * dpi))).abs() < 1e-6);
            assert_eq!(doc, before.1);
            // Esc で選択ツールへ戻り、何も選んでいなければ矢印キーで表示が動く
            command(hwnd, SELECT);
            with(|a| {
                a.tabs[0].selected.clear();
            });
            assert!(shortcut(hwnd, 0x27));
            let moved = with(|a| a.tabs[0].origin).unwrap();
            assert!(moved.x > origin.x && moved.y == origin.y);
            assert_eq!(with(|a| a.tabs[0].doc.clone()).unwrap(), before.1);
            // 保存・読み直しでもレイヤー・リンク・曲線を保つ
            let doc = with(|a| a.tabs[0].doc.clone()).unwrap();
            assert_eq!(format::decode(&format::encode(&doc).unwrap()).unwrap(), doc);
            // 容器: 背面の大きな図形に入れると、容器を動かしたとき一緒に動く
            with(|app| {
                app.tabs[0].origin = Point::new(-24., -24.);
                let all: Vec<Id> = app.tabs[0].doc.nodes.iter().map(|n| n.id).collect();
                app.tabs[0].selected = all;
            });
            command(hwnd, layers::CONTAIN);
            assert_eq!(with(|a| a.tabs[0].selected.clone()).unwrap(), vec![back]);
            let place = |id: Id| with(|a| a.tabs[0].doc.node(id).unwrap().rect).unwrap();
            let before = place(copy_a);
            let edge = Point::new(100., 370.);
            mouse(hwnd, WM_LBUTTONDOWN, screen(edge));
            mouse(
                hwnd,
                WM_MOUSEMOVE,
                screen(Point::new(edge.x + 40., edge.y + 20.)),
            );
            mouse(
                hwnd,
                WM_LBUTTONUP,
                screen(Point::new(edge.x + 40., edge.y + 20.)),
            );
            let moved = place(copy_a);
            assert!(
                moved.x > before.x + 20. && moved.y > before.y + 10.,
                "{moved:?}"
            );
            assert_eq!(place(back).x - moved.x, -before.x);
            // 左上のつまみで折りたたむと中身は選べず、もう一度押すと元に戻る
            let whole = place(back);
            let knob = || screen(Point::new(whole.x + 9., whole.y + 9.));
            mouse(hwnd, WM_LBUTTONDOWN, knob());
            mouse(hwnd, WM_LBUTTONUP, knob());
            assert!(!with(|a| a.tabs[0].doc.is_visible(copy_a)).unwrap());
            assert!(place(back).h < whole.h);
            mouse(hwnd, WM_LBUTTONDOWN, knob());
            mouse(hwnd, WM_LBUTTONUP, knob());
            assert!(with(|a| a.tabs[0].doc.is_visible(copy_a)).unwrap());
            assert_eq!(place(back), whole);
            // 線の途中へ線の端を落とすとつながる
            let line = with(|app| {
                let t = &mut app.tabs[0];
                t.origin.x += 700.;
                let at = Point::new(700., 100.);
                let to = Point::new(900., 100.);
                t.selected.clear();
                t.doc.connect(Endpoint::Free(at), Endpoint::Free(to), false)
            })
            .unwrap();
            command(hwnd, STRAIGHT);
            mouse(hwnd, WM_LBUTTONDOWN, screen(Point::new(800., 200.)));
            mouse(hwnd, WM_MOUSEMOVE, screen(Point::new(802., 102.)));
            mouse(hwnd, WM_LBUTTONUP, screen(Point::new(802., 102.)));
            let end = with(|a| a.tabs[0].doc.connectors.last().unwrap().end).unwrap();
            assert_eq!(end, Endpoint::OnLine { line, at: 0.5 });
            // このページだけのレイヤー
            command(hwnd, layers::OWN);
            assert!(with(|a| a.tabs[0].doc.own_layers()).unwrap());
            with(|a| a.tabs[0].doc.validate().unwrap());
            drop(window);
        }
    }
}

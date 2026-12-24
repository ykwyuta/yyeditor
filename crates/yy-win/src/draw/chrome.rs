//! ツールバー・下端のページのタブと状態の表示。draw.io の画面に合わせ、よく使う操作をアイコンで並べる。
use super::*;
use std::collections::HashMap;
use windows::Win32::{
    Foundation::COLORREF,
    Graphics::Gdi::*,
    UI::Shell::{DefSubclassProc, SetWindowSubclass},
};

pub const ZOOM_IN: u16 = 92;
pub const ZOOM_OUT: u16 = 93;
pub const ZOOM_100: u16 = 94;
/// 配置ガイドの表示を切り替える
pub const GUIDES: u16 = 95;
/// 整列の基準をページと選択範囲とで切り替える
pub const PAGE_REFERENCE: u16 = 96;
pub const ADD_PAGE: u16 = 50;
/// ツールバーの塗り・線の色（右の欄のボタンと番号を分ける）
pub const FILL_COLOR: u16 = 97;
pub const LINE_COLOR: u16 = 98;

const SS_NOPREFIX: u32 = 0x80;
const SS_CENTERIMAGE: u32 = 0x200;
const SS_ENDELLIPSIS: u32 = 0x4000;

/// 画面の区切り（96 DPI の画素）。
pub const TOOLBAR: i32 = 36;
pub const TOP: i32 = 64;
pub const STATUS: i32 = 24;
pub const PAGE_ROW: i32 = 28;
pub const RIGHT: i32 = 236;
/// キャンバスの外側の地の色
pub const BACK_COLOR: u32 = 0xf5f7fa;

/// ツールバーの並び。番号 0 は区切り。
const TOOLBAR_ITEMS: &[(u16, &str)] = &[
    (NEW, "新規 (Ctrl+N)"),
    (OPEN, "開く (Ctrl+O)"),
    (SAVE, "保存 (Ctrl+S)"),
    (0, ""),
    (UNDO, "元に戻す (Ctrl+Z)"),
    (REDO, "やり直す (Ctrl+Y)"),
    (0, ""),
    (SELECT, "選択ツール (Esc)"),
    (PAN, "表示移動ツール（Space+ドラッグでも移動）"),
    (0, ""),
    (STRAIGHT, "直線・矢印"),
    (ORTHO, "直交線・矢印"),
    (CURVE, "曲線・矢印"),
    (0, ""),
    (DUPLICATE, "複製 (Ctrl+D)"),
    (DELETE, "削除 (Delete)"),
    (0, ""),
    (FILL_COLOR, "塗りの色"),
    (LINE_COLOR, "線の色"),
    (0, ""),
    (FRONT, "最前面へ (Ctrl+Shift+F)"),
    (BACK, "最背面へ (Ctrl+Shift+B)"),
    (0, ""),
    (ALIGN_LEFT, "左揃え"),
    (CENTER_X, "左右中央揃え"),
    (ALIGN_RIGHT, "右揃え"),
    (ALIGN_TOP, "上揃え"),
    (CENTER_Y, "上下中央揃え"),
    (ALIGN_BOTTOM, "下揃え"),
    (DISTRIBUTE, "左右に均等配置"),
    (DISTRIBUTE_Y, "上下に均等配置"),
    (0, ""),
    (GROUP, "グループ化 (Ctrl+G)"),
    (UNGROUP, "グループ解除 (Ctrl+Shift+G)"),
    (0, ""),
    (GRID, "方眼紙の表示"),
    (SNAP, "方眼に吸着"),
    (GUIDES, "配置ガイド（ドラッグ中に揃う位置を表示）"),
];
/// アイコンの SVG の中身（20×20、線の色は `#3b4a5e`）。
fn icon(id: u16) -> Option<&'static str> {
    Some(match id {
        NEW => "<path d='M5 2.5h6.5L15 6v11.5H5z M11.5 2.5V6H15'/>",
        OPEN => "<path d='M2.5 16V4.5H8l1.5 2h7V9 M2.5 16l3-7h12.5l-3 7z'/>",
        SAVE => "<path d='M3 3h11l3 3v11H3z M6 3v4.5h7V3 M6 17v-6h8v6'/>",
        UNDO => "<path d='M7 4L3 8l4 4 M3 8h8.5a4.5 4.5 0 0 1 0 9H8'/>",
        REDO => "<path d='M13 4l4 4-4 4 M17 8H8.5a4.5 4.5 0 0 0 0 9H12'/>",
        SELECT => "<path d='M5 2.5v13l3.3-3 2.2 5 2.2-1-2.2-4.8H15z' fill='#3b4a5e'/>",
        PAN => {
            "<path d='M10 2.5v15 M2.5 10h15 M7.8 4.7L10 2.5l2.2 2.2 M7.8 15.3l2.2 2.2 2.2-2.2 M4.7 7.8L2.5 10l2.2 2.2 M15.3 7.8l2.2 2.2-2.2 2.2'/>"
        }
        STRAIGHT => "<path d='M3 17L16.5 3.5 M10.5 3.5h6v6'/>",
        ORTHO => "<path d='M3 15.5h7v-10h7 M13.5 2l3.5 3.5L13.5 9'/>",
        CURVE => "<path d='M3 15.5c9 0 4-10 14-10 M13.5 2l3.5 3.5L13.5 9'/>",
        DUPLICATE => "<path d='M3 3h10v10H3z' /><path d='M7 7h10v10H7z' fill='#fff'/>",
        DELETE => {
            "<path d='M3.5 5.5h13 M8 5.5v-2h4v2 M5 5.5l.8 12h8.4l.8-12 M8.3 8.5v6 M11.7 8.5v6'/>"
        }
        FRONT => "<path d='M8 8h9.5v9.5H8z'/><path d='M2.5 2.5H12V12H2.5z' fill='#8fb8ea'/>",
        BACK => {
            "<path d='M2.5 2.5H12V12H2.5z' fill='#8fb8ea'/><path d='M8 8h9.5v9.5H8z' fill='#fff'/>"
        }
        ALIGN_LEFT => {
            "<path d='M3 2v16'/><path d='M5.5 4.5h11v4h-11z M5.5 11.5h6.5v4H5.5z' fill='#8fb8ea'/>"
        }
        CENTER_X => {
            "<path d='M10 2v16'/><path d='M4 4.5h12v4H4z M6.5 11.5h7v4h-7z' fill='#8fb8ea'/>"
        }
        ALIGN_RIGHT => {
            "<path d='M17 2v16'/><path d='M3.5 4.5h11v4h-11z M8 11.5h6.5v4H8z' fill='#8fb8ea'/>"
        }
        ALIGN_TOP => {
            "<path d='M2 3h16'/><path d='M4.5 5.5h4v11h-4z M11.5 5.5h4V12h-4z' fill='#8fb8ea'/>"
        }
        CENTER_Y => {
            "<path d='M2 10h16'/><path d='M4.5 4h4v12h-4z M11.5 6.5h4v7h-4z' fill='#8fb8ea'/>"
        }
        ALIGN_BOTTOM => {
            "<path d='M2 17h16'/><path d='M4.5 3.5h4v11h-4z M11.5 8h4v6.5h-4z' fill='#8fb8ea'/>"
        }
        DISTRIBUTE => "<path d='M2.5 2v16 M17.5 2v16'/><path d='M7.5 5h5v10h-5z' fill='#8fb8ea'/>",
        DISTRIBUTE_Y => "<path d='M2 2.5h16 M2 17.5h16'/><path d='M5 7.5h10v5H5z' fill='#8fb8ea'/>",
        GROUP => {
            "<path d='M2.5 2.5h15v15h-15z' stroke-dasharray='2.4 1.6'/><path d='M5.5 5.5H11V11H5.5z M9 9h5.5v5.5H9z' fill='#8fb8ea'/>"
        }
        UNGROUP => "<path d='M2.5 2.5h7v7h-7z M10.5 10.5h7v7h-7z' fill='#8fb8ea'/>",
        GRID => "<path d='M2.5 2.5h15v15h-15z M7.5 2.5v15 M12.5 2.5v15 M2.5 7.5h15 M2.5 12.5h15'/>",
        SNAP => "<path d='M4 3v7a6 6 0 0 0 12 0V3h-4v7a2 2 0 0 1-4 0V3z M4 6.5h4 M12 6.5h4'/>",
        GUIDES => {
            "<path d='M10 1.5v17' stroke='#e0592a' stroke-dasharray='2.4 1.6'/><path d='M3 4h14v4H3z M6 12h8v4H6z' fill='#8fb8ea'/>"
        }
        _ => return None,
    })
}
#[derive(Default)]
pub struct State {
    pub status: HWND,
    pub zoom: HWND,
    pub pages: HWND,
    tooltip: HWND,
    /// ツールバーの部品
    buttons: Vec<HWND>,
    /// マウスが重なっているボタン
    hot: Option<HWND>,
    /// SVG と大きさごとの、描いたアイコン（乗算済み RGBA）
    icons: HashMap<(String, u32), Vec<u8>>,
    message: RefCell<String>,
    title: RefCell<String>,
    tab_names: Vec<String>,
    page_names: Vec<String>,
    /// 前回ボタンへ反映した状態
    shown: Option<Key>,
}
/// ボタン・欄の見た目を決める状態。変わったときだけ反映する。
#[derive(PartialEq)]
struct Key {
    uid: u64,
    revision: u64,
    selected: Vec<Id>,
    tool: u8,
    zoom: u32,
    guides: bool,
    page: bool,
    colors: (u32, u32),
}
unsafe extern "system" fn button_proc(
    button: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    parent: usize,
) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEMOVE => {
                let entered = with(|a| {
                    let old = a.chrome.hot.replace(button);
                    if let Some(old) = old.filter(|o| *o != button) {
                        let _ = InvalidateRect(Some(old), None, false);
                    }
                    old != Some(button)
                });
                if entered == Some(true) {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: button,
                        ..Default::default()
                    };
                    let _ = TrackMouseEvent(&mut track);
                    let _ = InvalidateRect(Some(button), None, false);
                }
            }
            windows::Win32::UI::Controls::WM_MOUSELEAVE => {
                with(|a| a.chrome.hot = None);
                let _ = InvalidateRect(Some(button), None, false);
            }
            _ => {}
        }
        let result = DefSubclassProc(button, msg, wp, lp);
        if msg == WM_LBUTTONUP {
            // キーの操作（Space での移動・Delete など）がキャンバスに届くようにする
            let _ = SetFocus(Some(HWND(parent as *mut _)));
        }
        result
    }
}
impl App {
    pub(super) fn px(&self, v: i32) -> i32 {
        (f64::from(v) * self.dpi) as i32
    }
    pub(super) fn create_toolbar(&mut self) -> Result<()> {
        unsafe {
            self.chrome.tooltip = CreateWindowExW(
                WS_EX_TOPMOST,
                TOOLTIPS_CLASSW,
                w!(""),
                WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
                0,
                0,
                0,
                0,
                Some(self.hwnd),
                None,
                None,
                None,
            )?;
        }
        let mut x = 5;
        for (id, tip) in TOOLBAR_ITEMS {
            if *id == 0 {
                x += 7;
                continue;
            }
            self.icon_button(*id, tip, (x, 4, 27, 28))?;
            x += 27;
        }
        Ok(())
    }
    /// アイコンだけのボタン（名前はツールチップと読み上げに使う）。
    pub(super) fn icon_button(
        &mut self,
        id: u16,
        tip: &str,
        rect: (i32, i32, i32, i32),
    ) -> Result<HWND> {
        let h = self.control(
            w!("BUTTON"),
            tip,
            id,
            WINDOW_STYLE(BS_OWNERDRAW as u32),
            rect,
        )?;
        let text = HSTRING::from(tip);
        let info = TTTOOLINFOW {
            cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
            uFlags: TTF_IDISHWND | TTF_SUBCLASS,
            hwnd: self.hwnd,
            uId: h.0 as usize,
            lpszText: windows::core::PWSTR(text.as_ptr() as *mut _),
            ..Default::default()
        };
        unsafe {
            let _ = SetWindowSubclass(h, Some(button_proc), 8902, self.hwnd.0 as usize);
            SendMessageW(
                self.chrome.tooltip,
                TTM_ADDTOOLW,
                None,
                Some(LPARAM(&info as *const _ as isize)),
            );
        }
        self.chrome.buttons.push(h);
        Ok(h)
    }
    /// 下端のページのタブ・案内・拡大率。
    pub(super) fn create_status_bar(&mut self) -> Result<()> {
        let y = -(STATUS + PAGE_ROW) + 2;
        self.chrome.pages = self.control(
            WC_TABCONTROLW,
            "",
            PAGES,
            WS_TABSTOP,
            (palette::WIDTH, y, 0, 25),
        )?;
        self.control(
            w!("BUTTON"),
            "＋",
            ADD_PAGE,
            WS_TABSTOP,
            (-RIGHT - 34, y, 30, 24),
        )?;
        let y = -STATUS + 1;
        self.chrome.status = self.control(
            w!("STATIC"),
            "",
            0,
            WINDOW_STYLE(SS_NOPREFIX | SS_ENDELLIPSIS | SS_CENTERIMAGE),
            (8, y, 0, 22),
        )?;
        for (id, label, x, w) in [
            (ZOOM_OUT, "－", -228, 28),
            (ZOOM_100, "100%", -200, 56),
            (ZOOM_IN, "＋", -144, 28),
            (FIT, "全体表示", -112, 104),
        ] {
            let h = self.control(w!("BUTTON"), label, id, WS_TABSTOP, (x, y, w, 22))?;
            if id == ZOOM_100 {
                self.chrome.zoom = h;
            }
        }
        Ok(())
    }
    pub(super) fn status(&self, s: &str) {
        if *self.chrome.message.borrow() == s {
            return;
        }
        *self.chrome.message.borrow_mut() = s.to_owned();
        unsafe {
            let _ = SetWindowTextW(self.chrome.status, &HSTRING::from(s));
        }
    }
    fn set_title(&self) {
        let name = &self.chrome.tab_names[self.tab];
        let title = format!("{name} - yydraw");
        if *self.chrome.title.borrow() != title {
            unsafe {
                let _ = SetWindowTextW(self.hwnd, &HSTRING::from(&title));
            }
            *self.chrome.title.borrow_mut() = title;
        }
    }
    /// 文書のタブとタイトルを今の文書に合わせる（変わったときだけ作り直し、ちらつきを防ぐ）。
    pub(super) fn show_tabs(&mut self) {
        let names: Vec<String> = (self.tabs.iter().enumerate())
            .map(|(i, t)| {
                let name = (t.path.as_ref().or(t.imported.as_ref()))
                    .and_then(|p| p.file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("図{}", i + 1));
                format!("{}{name}", if t.dirty() { "* " } else { "" })
            })
            .collect();
        if self.chrome.tab_names != names {
            fill_tabs(self.tabs_hwnd, &names);
            self.chrome.tab_names = names;
        }
        unsafe {
            SendMessageW(self.tabs_hwnd, TCM_SETCURSEL, Some(WPARAM(self.tab)), None);
        }
        self.set_title();
    }
    pub(super) fn refresh_pages(&mut self) {
        if self.chrome.pages.0.is_null() {
            return;
        }
        let doc = &self.tabs[self.tab].doc;
        let names: Vec<String> = doc.pages.iter().map(|p| p.name.clone()).collect();
        let active = doc.active_page;
        if self.chrome.page_names != names {
            fill_tabs(self.chrome.pages, &names);
            self.chrome.page_names = names;
        }
        unsafe {
            SendMessageW(self.chrome.pages, TCM_SETCURSEL, Some(WPARAM(active)), None);
        }
    }
    /// 下端のタブで選んだページへ切り替える。
    pub(super) fn choose_page(&mut self) {
        let index = unsafe { SendMessageW(self.chrome.pages, TCM_GETCURSEL, None, None).0 };
        if index < 0 || !self.apply_properties() {
            self.refresh_pages();
            return;
        }
        self.exit_group();
        let tab = self.current();
        let _ = tab.doc.switch_page(index as usize);
        let _ = tab.saved.switch_page(index as usize);
        tab.selected.clear();
        self.properties();
        self.refresh_pages();
        self.invalidate();
    }
    /// ボタンで選んだ倍率へ、キャンバスの中央を保って変える。
    pub(super) fn zoom_command(&mut self, id: u16) {
        let (l, t, w, h) = self.viewport();
        let center = Point::new(
            f64::from(l) + f64::from(w) / 2.,
            f64::from(t) + f64::from(h) / 2.,
        );
        let now = self.tabs[self.tab].zoom;
        // `wheel` は 120 ごとに 1.15 倍する
        let delta = match id {
            ZOOM_IN => 240.,
            ZOOM_OUT => -240.,
            _ => {
                self.stop_zoom();
                120. * (1. / now).ln() / 1.15f64.ln()
            }
        };
        self.wheel(center, delta, true, false);
    }
    /// 操作が今できるか。
    fn enabled(&self, id: u16, units: usize, grouped: bool) -> bool {
        let tab = &self.tabs[self.tab];
        let any = !tab.selected.is_empty();
        let page = self.layout_reference == layout::Reference::Page;
        match id {
            UNDO => tab.history.can_undo(),
            REDO => tab.history.can_redo(),
            DUPLICATE | DELETE | FRONT | BACK => any,
            GROUP => tab.selected.len() >= 2,
            UNGROUP => grouped,
            DISTRIBUTE | DISTRIBUTE_Y => units >= if page { 2 } else { 3 },
            ALIGN_LEFT | CENTER_X | ALIGN_RIGHT | ALIGN_TOP | CENTER_Y | ALIGN_BOTTOM => {
                units >= if page { 1 } else { 2 }
            }
            _ => true,
        }
    }
    fn pressed(&self, id: u16) -> bool {
        let doc = &self.tabs[self.tab].doc;
        match (id, self.tool) {
            (GRID, _) => doc.show_grid,
            (SNAP, _) => doc.snap,
            (GUIDES, _) => self.smart_guides,
            (SELECT, Tool::Select) | (PAN, Tool::Pan) => true,
            (ORTHO, Tool::Connect(orthogonal)) => orthogonal,
            (CURVE, Tool::Connect(false)) => self.curved_lines,
            (STRAIGHT, Tool::Connect(false)) => !self.curved_lines,
            _ => false,
        }
    }
    /// 選択・道具・文書が変わったら、ボタンの状態・拡大率・右の欄へ反映する。
    pub(super) fn poll_chrome(&mut self) {
        let tab = &self.tabs[self.tab];
        let key = Key {
            uid: tab.uid,
            revision: self.revision,
            selected: tab.selected.clone(),
            tool: match self.tool {
                Tool::Select => 0,
                Tool::Pan => 1,
                Tool::Connect(false) => 2 + u8::from(self.curved_lines),
                Tool::Connect(true) => 4,
                _ => 5,
            },
            zoom: (tab.zoom * 100.).round() as u32,
            guides: self.smart_guides,
            page: self.layout_reference == layout::Reference::Page,
            colors: (
                self.active_color(colors::FILL),
                self.active_color(colors::LINE),
            ),
        };
        let old = self.chrome.shown.as_ref();
        // 形を変え続けるドラッグの間は、毎回数え直さない
        if old == Some(&key) || self.live_edit() {
            return;
        }
        if old.is_none_or(|o| o.zoom != key.zoom) {
            unsafe {
                let _ = SetWindowTextW(self.chrome.zoom, &HSTRING::from(format!("{}%", key.zoom)));
            }
        }
        self.chrome.shown = Some(key);
        let (units, grouped, _) = self.selection_units();
        for h in &self.chrome.buttons {
            unsafe {
                let id = GetDlgCtrlID(*h) as u16;
                let on = self.enabled(id, units, grouped);
                if IsWindowEnabled(*h).as_bool() != on {
                    let _ = EnableWindow(*h, on);
                }
                let _ = InvalidateRect(Some(*h), None, false);
            }
        }
        self.show_panel();
    }
    pub(super) fn draw_icon_button(&mut self, item: &DRAWITEMSTRUCT) {
        let id = item.CtlID as u16;
        let color = match id {
            FILL_COLOR => Some((
                "<path d='M9 3l6.5 6-6 5.5L3 9z M9 3L7 1' fill='#fff'/><path d='M16.5 10.5q2 3 0 3.5-2-.5 0-3.5z' fill='#3b4a5e'/>",
                self.active_color(colors::FILL),
            )),
            LINE_COLOR => Some((
                "<path d='M4 13.5l1-3.5 8-8 2.5 2.5-8 8z M11.3 3.7l2.5 2.5' fill='#fff'/>",
                self.active_color(colors::LINE),
            )),
            _ => None,
        };
        let body = match color {
            Some((shape, c)) => {
                format!("{shape}<path d='M2.5 16h15v2.5h-15z' fill='#{c:06x}' stroke-width='.6'/>")
            }
            None => icon(id).unwrap_or_default().to_owned(),
        };
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20' viewBox='0 0 20 20'><g fill='none' stroke='#3b4a5e' stroke-width='1.4' stroke-linejoin='round' stroke-linecap='round'>{body}</g></svg>"
        );
        let size = (20. * self.dpi).round() as u32;
        if self.chrome.icons.len() > 200 {
            self.chrome.icons.clear();
        }
        let renderer = &self.renderer;
        let pixels = (self.chrome.icons.entry((svg, size))).or_insert_with_key(|(svg, size)| {
            (renderer.thumbnail(svg, *size)).map_or_else(|_| vec![], |p| p.data().to_vec())
        });
        let state = item.itemState.0;
        let hot = self.chrome.hot == Some(item.hwndItem);
        let on = self.tabs.get(self.tab).is_some();
        let pixels = pixels.clone();
        let pressed = on && self.pressed(id);
        let back = match (state & ODS_SELECTED.0 != 0, pressed, hot) {
            (true, ..) => 0xc3d8f2,
            (_, true, _) => 0xd5e5f8,
            (_, _, true) => 0xe3e9f1,
            _ => BACK_COLOR,
        };
        let faded = if state & ODS_DISABLED.0 != 0 { 3 } else { 10 };
        let bgra: Vec<u8> = pixels
            .chunks_exact(4)
            .flat_map(|p| {
                let mix = |c: u8, back: u32| {
                    let (c, a, back) = (u32::from(c), u32::from(p[3]), back & 255);
                    let full = c + back * (255 - a) / 255;
                    ((full * faded + back * (10 - faded)) / 10).min(255) as u8
                };
                [
                    mix(p[2], back),
                    mix(p[1], back >> 8),
                    mix(p[0], back >> 16),
                    255,
                ]
            })
            .collect();
        unsafe {
            let brush = CreateSolidBrush(colors::colorref(back));
            FillRect(item.hDC, &item.rcItem, brush);
            let _ = DeleteObject(brush.into());
            if pressed {
                let brush = CreateSolidBrush(COLORREF(0x00d8a870));
                FrameRect(item.hDC, &item.rcItem, brush);
                let _ = DeleteObject(brush.into());
            }
            if !bgra.is_empty() {
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: size as i32,
                        biHeight: -(size as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let r = item.rcItem;
                SetDIBitsToDevice(
                    item.hDC,
                    (r.left + r.right - size as i32) / 2,
                    (r.top + r.bottom - size as i32) / 2,
                    size,
                    size,
                    0,
                    0,
                    0,
                    size,
                    bgra.as_ptr().cast(),
                    &info,
                    DIB_RGB_COLORS,
                );
            }
            if state & ODS_FOCUS.0 != 0 && state & ODS_NOFOCUSRECT.0 == 0 {
                let _ = DrawFocusRect(item.hDC, &item.rcItem);
            }
        }
    }
    /// 配置ガイドの表示を切り替え、次の起動でも同じにする。
    pub(super) fn toggle_guides(&mut self) {
        self.smart_guides = !self.smart_guides;
        self.status(if self.smart_guides {
            "配置ガイドを表示します"
        } else {
            "配置ガイドを表示しません"
        });
        #[cfg(not(test))]
        if let Some(path) = settings_path() {
            let text = format!("smart_guides={}\n", self.smart_guides);
            let saved = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&path, text));
            if let Err(e) = saved {
                self.status(&format!("画面の設定を保存できません: {e}"));
            }
        }
    }
}
#[cfg(not(test))]
fn settings_path() -> Option<PathBuf> {
    Some(features::library_path().ok()?.with_file_name("view.txt"))
}
/// 配置ガイドを表示するか（保存していなければ表示する）。
pub fn load_guides() -> bool {
    #[cfg(not(test))]
    if let Some(text) = settings_path().and_then(|p| std::fs::read_to_string(p).ok()) {
        return !text.lines().any(|l| l.trim() == "smart_guides=false");
    }
    true
}
fn fill_tabs(tabs: HWND, names: &[String]) {
    unsafe {
        SendMessageW(tabs, TCM_DELETEALLITEMS, None, None);
        for (i, name) in names.iter().enumerate() {
            let name = HSTRING::from(name);
            let item = TCITEMW {
                mask: TCIF_TEXT,
                pszText: windows::core::PWSTR(name.as_ptr() as *mut _),
                ..Default::default()
            };
            SendMessageW(
                tabs,
                TCM_INSERTITEMW,
                Some(WPARAM(i)),
                Some(LPARAM((&item as *const TCITEMW) as isize)),
            );
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_toolbar_button_has_a_readable_icon_and_fits_the_smallest_window() {
        let renderer = Renderer::new(None);
        let mut width = 5;
        for (id, tip) in TOOLBAR_ITEMS {
            if *id == 0 {
                width += 7;
                continue;
            }
            width += 27;
            assert!(!tip.is_empty());
            if matches!(*id, FILL_COLOR | LINE_COLOR) {
                continue;
            }
            let body = icon(*id).unwrap_or_else(|| panic!("{tip}: no icon"));
            let svg = format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20'><g fill='none' stroke='#3b4a5e'>{body}</g></svg>"
            );
            let image = renderer.thumbnail(&svg, 20).unwrap();
            let painted = image.pixels().iter().filter(|p| p.alpha() > 60).count();
            assert!(painted > 20, "{tip}: {painted}");
        }
        assert!(width <= 960, "{width}");
    }
}

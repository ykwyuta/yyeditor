//! 印刷プレビューのウィンドウ。

use windows::Win32::Graphics::Gdi::{COLOR_BTNFACE, HBRUSH, ScreenToClient};

use super::chartui::held;
use super::paint::PageArt;
use super::printui::{Pages, What};
use super::{pageui, *};

const CLASS: PCWSTR = w!("YySheetPreview");
const VIEW: PCWSTR = w!("YySheetPreviewPage");
/// ボタン（番号・名前・幅）。
const BUTTONS: [(u16, &str, i32); 7] = [
    (1, "◀ 前(&B)", 70),
    (2, "次(&N) ▶", 70),
    (3, "拡大(&Z)", 70),
    (pageui::ID_PAGE, "ページ設定(&S)...", 120),
    (pageui::ID_PRINT, "印刷(&P)...", 90),
    (pageui::ID_PDF, "PDF に保存(&F)...", 130),
    (8, "閉じる(&C)", 80),
];
const LABEL: u16 = 9;
const BAR: i32 = 40;

/// プレビューの状態。
#[derive(Default)]
pub(super) struct Preview {
    hwnd: Option<HWND>,
    view: HWND,
    label: HWND,
    what: What,
    /// 作ったページと、そのときの文書・シート
    pages: Option<((u64, u64), usize, Pages)>,
    art: Option<(usize, PageArt)>,
    at: usize,
    /// 100% の何倍か（`None` はページ全体が入る大きさ）
    zoom: Option<f32>,
    /// 拡大しているときの、ずらした量（DIP）
    scroll: (f32, f32),
}

impl Preview {
    pub(super) fn window(&self) -> Option<HWND> {
        self.hwnd
    }

    /// 中身が変わったかもしれない。
    pub(super) fn touch(&self) {
        if self.hwnd.is_some() {
            unsafe {
                let _ = InvalidateRect(Some(self.view), None, false);
            }
        }
    }
}

pub(super) fn register(instance: HINSTANCE, arrow: HCURSOR) -> bool {
    let class = |name, f: WNDPROC, brush| WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: f,
        hInstance: instance,
        hCursor: arrow,
        hbrBackground: brush,
        lpszClassName: name,
        ..Default::default()
    };
    let gray = HBRUSH((COLOR_BTNFACE.0 + 1) as usize as *mut _);
    unsafe {
        RegisterClassExW(&class(CLASS, Some(frame_proc), gray)) != 0
            && RegisterClassExW(&class(VIEW, Some(view_proc), HBRUSH::default())) != 0
    }
}

/// プレビューを開く（開いていれば手前に出す）。
pub(super) fn open() {
    let Some((frame, font, open)) = with(|a| (a.frame, a.ui_font, a.pages.preview.hwnd)) else {
        return;
    };
    if let Some(h) = open {
        unsafe {
            let _ = SetForegroundWindow(h);
        }
        return;
    }
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        let instance: HINSTANCE = module.into();
        let mut rc = RECT::default();
        let _ = GetWindowRect(frame, &mut rc);
        let Ok(h) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("印刷プレビュー"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            rc.left + 40,
            rc.top + 30,
            (rc.right - rc.left - 80).max(700),
            (rc.bottom - rc.top - 60).max(500),
            Some(frame),
            None,
            Some(instance),
            None,
        ) else {
            return;
        };
        let child = |class: PCWSTR, text: &str, style: WINDOW_STYLE, id: u16| {
            let c = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                &HSTRING::from(text),
                WS_CHILD | WS_VISIBLE | style,
                0,
                0,
                10,
                10,
                Some(h),
                Some(HMENU(id as usize as *mut _)),
                Some(instance),
                None,
            )
            .unwrap_or_default();
            SendMessageW(
                c,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
            c
        };
        for (id, name, _) in BUTTONS {
            child(w!("BUTTON"), name, WS_TABSTOP, id);
        }
        let label = child(w!("STATIC"), "", WINDOW_STYLE(0), LABEL);
        let view = child(VIEW, "", WS_TABSTOP, 0);
        with(|a| {
            a.commit_formula_bar();
            a.end_edit(true);
            a.forget_paper();
            a.pages.preview = Preview {
                hwnd: Some(h),
                view,
                label,
                ..Preview::default()
            };
        });
        layout(h);
        let _ = ShowWindow(h, SW_SHOW);
        let _ = SetFocus(Some(view));
    }
}

fn layout(h: HWND) {
    unsafe {
        let k = |v: i32| v * GetDpiForWindow(h).max(96) as i32 / 96;
        let mut rc = RECT::default();
        let _ = GetClientRect(h, &mut rc);
        let mut x = k(6);
        for (id, _, w) in BUTTONS {
            if let Ok(b) = GetDlgItem(Some(h), i32::from(id)) {
                let _ = MoveWindow(b, x, k(6), k(w), k(28), true);
            }
            x += k(w) + k(4);
        }
        if let Ok(l) = GetDlgItem(Some(h), i32::from(LABEL)) {
            let _ = MoveWindow(
                l,
                x + k(6),
                k(12),
                (rc.right - x - k(8)).max(0),
                k(22),
                true,
            );
        }
        let view = with(|a| a.pages.preview.view).unwrap_or_default();
        let _ = MoveWindow(view, 0, k(BAR), rc.right, (rc.bottom - k(BAR)).max(0), true);
    }
}

impl App {
    fn paint_preview(&mut self, h: HWND) {
        let key = (self.doc.stamp(), self.sheet);
        let mut v = std::mem::take(&mut self.pages.preview);
        if !matches!(&v.pages, Some((s, i, _)) if (*s, *i) == key) {
            v.pages = Some((key.0, key.1, self.make_pages(v.what)));
            v.art = None;
        }
        let Some((_, _, pages)) = &v.pages else {
            self.pages.preview = v;
            return;
        };
        let n = pages.len();
        v.at = v.at.min(n.saturating_sub(1));
        if v.art.as_ref().is_none_or(|a| a.0 != v.at) {
            v.art = self.page_art(pages, v.at).map(|a| (v.at, a));
        }
        let text = if n == 0 {
            "印刷するものがありません".to_owned()
        } else {
            format!("{} / {n} ページ", v.at + 1)
        };
        if window_text(v.label) != text {
            unsafe {
                let _ = SetWindowTextW(v.label, &HSTRING::from(text));
            }
        }
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(h, &mut rc);
        }
        let dpi = unsafe { GetDpiForWindow(h) }.max(96) as f32 / 96.0;
        let (w, hh) = (rc.right as f32, rc.bottom as f32);
        let art = v.art.as_ref().map(|a| &a.1);
        let (mut at, mut zoom) = ((0.0, 0.0), 1.0);
        if let Some(a) = art {
            let gap = 16.0 * dpi;
            let fit = ((w - gap * 2.0) / a.paper.0).min((hh - gap * 2.0) / a.paper.1);
            zoom = v.zoom.map_or(fit, |z| z * dpi).max(0.05);
            let axis = |room: f32, size: f32, scroll: &mut f32| {
                let spare = room - size;
                if spare >= gap * 2.0 {
                    *scroll = 0.0;
                    spare / 2.0
                } else {
                    *scroll = scroll.clamp(0.0, gap * 2.0 - spare);
                    gap - *scroll
                }
            };
            at = (
                axis(w, a.paper.0 * zoom, &mut v.scroll.0),
                axis(hh, a.paper.1 * zoom, &mut v.scroll.1),
            );
        }
        self.paint_paper(h, (rc.right as u32, rc.bottom as u32), art, at, zoom);
        self.pages.preview = v;
    }
}

fn change(f: impl FnOnce(&mut Preview, usize)) {
    with(|a| {
        let p = &mut a.pages.preview;
        let n = p.pages.as_ref().map_or(0, |p| p.2.len());
        f(p, n);
        p.touch();
    });
}

fn turn(by: i64) {
    change(|p, n| {
        let at = (p.at as i64 + by).clamp(0, n.max(1) as i64 - 1) as usize;
        if at != p.at {
            p.at = at;
            p.scroll = (0.0, 0.0);
        }
    });
}

fn press(h: HWND, id: u16) {
    match id {
        1 => turn(-1),
        2 => turn(1),
        3 => change(|p, _| p.zoom = if p.zoom.is_some() { None } else { Some(1.0) }),
        8 => unsafe {
            let _ = DestroyWindow(h);
        },
        id => {
            pageui::command(id);
            change(|_, _| ());
        }
    }
}

/// プレビューのキー。使ったら `true`。
pub(super) fn key(msg: &MSG) -> Option<bool> {
    let (h, view) = with(|a| a.pages.preview.hwnd.map(|h| (h, a.pages.preview.view))).flatten()?;
    if msg.hwnd != h && !unsafe { IsChild(h, msg.hwnd) }.as_bool() {
        return None;
    }
    let vk = VIRTUAL_KEY(msg.wParam.0 as u16);
    let step = 60.0;
    match vk {
        VK_ESCAPE => press(h, 8),
        VK_NEXT => turn(1),
        VK_PRIOR => turn(-1),
        VK_HOME => turn(-1_000_000),
        VK_END => turn(1_000_000),
        VK_P if held(VK_CONTROL) => press(h, pageui::ID_PRINT),
        VK_UP if msg.hwnd == view => change(|p, _| p.scroll.1 -= step),
        VK_DOWN if msg.hwnd == view => change(|p, _| p.scroll.1 += step),
        VK_LEFT if msg.hwnd == view => change(|p, _| p.scroll.0 -= step),
        VK_RIGHT if msg.hwnd == view => change(|p, _| p.scroll.0 += step),
        _ => return Some(unsafe { IsDialogMessageW(h, msg) }.as_bool()),
    }
    Some(true)
}

extern "system" fn frame_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            layout(h);
            LRESULT(0)
        }
        WM_COMMAND => {
            press(h, (wp.0 & 0xFFFF) as u16);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => wheel(wp, lp),
        WM_DESTROY => {
            with(|a| {
                a.pages.preview = Preview::default();
                a.forget_paper();
            });
            LRESULT(0)
        }
        _ => default_proc(h, msg, wp, lp),
    }
}

fn wheel(wp: WPARAM, _lp: LPARAM) -> LRESULT {
    let d = f32::from((wp.0 >> 16) as i16) / 120.0;
    if wp.0 & 8 != 0 {
        // Ctrl + ホイール: 拡大・縮小
        change(|p, _| {
            let z = p.zoom.unwrap_or(1.0) * 1.2f32.powf(d);
            p.zoom = Some(z.clamp(0.1, 5.0));
        });
    } else if with(|a| a.pages.preview.zoom.is_some()) == Some(true) {
        change(|p, _| p.scroll.1 -= d * 80.0);
    } else {
        turn(if d < 0.0 { 1 } else { -1 });
    }
    LRESULT(0)
}

extern "system" fn view_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                BeginPaint(h, &mut ps);
                with(|a| a.paint_preview(h));
                let _ = EndPaint(h, &ps);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            with(|a| a.resize_paper(h));
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let mut p = POINT::default();
            unsafe {
                let _ = SetFocus(Some(h));
                let _ = GetCursorPos(&mut p);
                let _ = ScreenToClient(h, &mut p);
            }
            // クリックで、その場所を拡大する・全体に戻す
            let size = with(|a| a.preview_place(h)).flatten();
            change(|v, _| {
                let dpi = unsafe { GetDpiForWindow(h) }.max(96) as f32 / 96.0;
                v.zoom = match (v.zoom, size) {
                    (None, Some((at, z))) => {
                        let k = dpi / z;
                        let to =
                            |c: i32, a: f32| ((c as f32 - a) * k - c as f32 + 16.0 * dpi).max(0.0);
                        v.scroll = (to(p.x, at.0), to(p.y, at.1));
                        Some(1.0)
                    }
                    _ => None,
                };
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => wheel(wp, lp),
        _ => default_proc(h, msg, wp, lp),
    }
}

impl App {
    /// 全体を出しているときの、紙の左上と倍率。
    fn preview_place(&self, h: HWND) -> Option<((f32, f32), f32)> {
        let a = &self.pages.preview.art.as_ref()?.1;
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(h, &mut rc);
        }
        let gap = 16.0 * unsafe { GetDpiForWindow(h) }.max(96) as f32 / 96.0;
        let (w, hh) = (rc.right as f32, rc.bottom as f32);
        let z = ((w - gap * 2.0) / a.paper.0).min((hh - gap * 2.0) / a.paper.1);
        let z = z.max(0.05);
        Some((((w - a.paper.0 * z) / 2.0, (hh - a.paper.1 * z) / 2.0), z))
    }
}

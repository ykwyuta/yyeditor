//! 色の一覧（ツールバーの塗りつぶし・文字・線の色）。
//!
//! テーマの色と標準の色から選ぶ。矢印キーと Enter でも選べる（Esc でやめる）。

use std::cell::RefCell;

use windows::Win32::Foundation::{COLORREF, SIZE};
use windows::Win32::Graphics::Gdi::*;
use yy_sheet::style::Rgb;

use super::*;

const CLASS: PCWSTR = w!("YYSheetPalette");

/// 標準の色。
const STANDARD: [Rgb; 10] = [
    0xC00000, 0xFF0000, 0xFFC000, 0xFFFF00, 0x92D050, 0x00B050, 0x00B0F0, 0x0070C0, 0x002060,
    0x7030A0,
];

/// 選んだもの。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Choice {
    /// 色なし・自動
    Clear,
    Color(Rgb),
    /// ダイアログで選ぶ
    Other,
}

struct Open {
    rows: Vec<[Rgb; 10]>,
    clear: &'static str,
    /// 指している所: 行（0 は色なし、最後は「その他の色」）・列
    hot: Option<(usize, usize)>,
    font: HFONT,
    dpi: i32,
    done: Option<Option<Choice>>,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

impl Open {
    fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    fn size(&self) -> SIZE {
        let last = self.item((self.rows.len() + 1, 0));
        SIZE {
            cx: self.px(10 * 22 + 12),
            cy: last.bottom + self.px(6),
        }
    }

    /// 色・項目の場所。
    fn item(&self, (row, col): (usize, usize)) -> RECT {
        let n = self.rows.len();
        let r = |l, t, w, h| RECT {
            left: self.px(l),
            top: self.px(t),
            right: self.px(l + w),
            bottom: self.px(t + h),
        };
        if row == 0 {
            return r(6, 6, 220, 24);
        }
        // テーマの色の 1 行目と、標準の色の前を空ける
        let y =
            36 + 22 * (row as i32 - 1) + if row > 1 { 4 } else { 0 } + if row >= n { 8 } else { 0 };
        if row > n {
            return r(6, y + 4, 220, 24);
        }
        r(6 + 22 * col as i32, y, 22, 22)
    }

    fn at(&self, x: i32, y: i32) -> Option<(usize, usize)> {
        let hit = |p: (usize, usize)| {
            let r = self.item(p);
            (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
        };
        (0..self.rows.len() + 2)
            .flat_map(|r| (0..10).map(move |c| (r, c)))
            .find(|p| hit(*p))
    }

    fn choice(&self, (row, col): (usize, usize)) -> Choice {
        match row {
            0 => Choice::Clear,
            r if r > self.rows.len() => Choice::Other,
            r => Choice::Color(self.rows[r - 1][col]),
        }
    }

    fn key(&mut self, vk: VIRTUAL_KEY) {
        let end = self.rows.len() + 1;
        let (r, c) = self.hot.unwrap_or((0, 0));
        self.hot = Some(match vk {
            VK_ESCAPE => {
                self.done = Some(None);
                return;
            }
            VK_RETURN | VK_SPACE => {
                self.done = Some(self.hot.map(|h| self.choice(h)));
                return;
            }
            _ if self.hot.is_none() => (0, 0),
            VK_UP => (r.checked_sub(1).unwrap_or(end), c),
            VK_DOWN => (if r == end { 0 } else { r + 1 }, c),
            VK_LEFT => (r, c.checked_sub(1).unwrap_or(9)),
            VK_RIGHT => (r, (c + 1) % 10),
            _ => return,
        });
    }

    fn draw(&self, dc: HDC) {
        unsafe {
            let size = self.size();
            let all = RECT {
                left: 0,
                top: 0,
                right: size.cx,
                bottom: size.cy,
            };
            FillRect(dc, &all, GetSysColorBrush(COLOR_WINDOW));
            FrameRect(dc, &all, GetSysColorBrush(COLOR_GRAYTEXT));
            SetBkMode(dc, TRANSPARENT);
            let old = SelectObject(dc, HGDIOBJ(self.font.0));
            let hot = |r: &RECT| {
                let brush = CreateSolidBrush(COLORREF(0x00F3_E5D5));
                FillRect(dc, r, brush);
                let _ = DeleteObject(HGDIOBJ(brush.0));
            };
            for (row, text) in [(0, self.clear), (self.rows.len() + 1, "その他の色...")] {
                let mut r = self.item((row, 0));
                if self.hot.is_some_and(|h| h.0 == row) {
                    hot(&r);
                }
                r.left += self.px(6);
                SetTextColor(dc, COLORREF(GetSysColor(COLOR_WINDOWTEXT)));
                let mut t: Vec<u16> = text.encode_utf16().collect();
                DrawTextW(dc, &mut t, &mut r, DT_SINGLELINE | DT_VCENTER);
            }
            for (i, list) in self.rows.iter().enumerate() {
                for (c, color) in list.iter().enumerate() {
                    let at = (i + 1, c);
                    let r = self.item(at);
                    let inner = |d: i32| RECT {
                        left: r.left + d,
                        top: r.top + d,
                        right: r.right - d,
                        bottom: r.bottom - d,
                    };
                    if self.hot == Some(at) {
                        let brush = CreateSolidBrush(COLORREF(0x0027_69D8));
                        FillRect(dc, &r, brush);
                        let _ = DeleteObject(HGDIOBJ(brush.0));
                    }
                    FillRect(dc, &inner(self.px(2)), GetSysColorBrush(COLOR_BTNSHADOW));
                    let brush = CreateSolidBrush(format::colorref(*color));
                    FillRect(dc, &inner(self.px(2) + 1), brush);
                    let _ = DeleteObject(HGDIOBJ(brush.0));
                }
            }
            SelectObject(dc, old);
        }
    }
}

extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let edit = |f: &mut dyn FnMut(&mut Open)| OPEN.with(|o| o.borrow_mut().as_mut().map(f));
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let dc = BeginPaint(h, &mut ps);
                edit(&mut |o| o.draw(dc));
                let _ = EndPaint(h, &ps);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = mouse_pos(lp);
            let mut changed = false;
            edit(&mut |o| {
                let at = o.at(x, y);
                changed = at != o.hot;
                o.hot = at;
            });
            if changed {
                unsafe {
                    let _ = InvalidateRect(Some(h), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = mouse_pos(lp);
            edit(&mut |o| {
                if let Some(at) = o.at(x, y) {
                    o.done = Some(Some(o.choice(at)));
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            let (x, y) = mouse_pos(lp);
            edit(&mut |o| {
                let s = o.size();
                if !(0..s.cx).contains(&x) || !(0..s.cy).contains(&y) {
                    o.done = Some(None);
                }
            });
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            edit(&mut |o| {
                o.done.get_or_insert(None);
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

/// `at`（画面の座標のボタン）の下に色の一覧を出し、選ぶのを待つ。
pub(super) fn pick(
    frame: HWND,
    at: &RECT,
    theme: &[[Rgb; 10]; 6],
    clear: &'static str,
) -> Option<Choice> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        // 2 回目からは登録済みで失敗するだけ
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW).ok()?,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let dpi = GetDpiForWindow(frame).max(96);
        let mut rows = theme.to_vec();
        rows.push(STANDARD);
        let open = Open {
            rows,
            clear,
            hot: None,
            font: crate::util::ui_font(dpi),
            dpi: dpi as i32,
            done: None,
        };
        let (size, font) = (open.size(), open.font);
        // 画面からはみ出すなら、左・上へ寄せる
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(MonitorFromRect(at, MONITOR_DEFAULTTONEAREST), &mut info);
        let work = info.rcWork;
        let x = at.left.min(work.right - size.cx).max(work.left);
        let y = if at.bottom + size.cy > work.bottom {
            at.top - size.cy
        } else {
            at.bottom
        };
        OPEN.with(|o| *o.borrow_mut() = Some(open));
        let h = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            CLASS,
            w!("色"),
            WS_POPUP,
            x,
            y,
            size.cx,
            size.cy,
            Some(frame),
            None,
            Some(instance),
            None,
        );
        let mut chosen = None;
        if let Ok(h) = h {
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            SetCapture(h);
            let mut msg = MSG::default();
            loop {
                if let Some(d) = OPEN.with(|o| o.borrow().as_ref().and_then(|o| o.done)) {
                    chosen = d;
                    break;
                }
                let got = GetMessageW(&mut msg, None, 0, 0).0;
                if got <= 0 {
                    // 終了の知らせは、外側のループへ回す
                    if got == 0 {
                        PostQuitMessage(msg.wParam.0 as i32);
                    }
                    break;
                }
                match msg.message {
                    WM_KEYDOWN | WM_SYSKEYDOWN => {
                        let vk = VIRTUAL_KEY(msg.wParam.0 as u16);
                        OPEN.with(|o| {
                            if let Some(o) = o.borrow_mut().as_mut() {
                                o.key(vk);
                            }
                        });
                        let _ = InvalidateRect(Some(h), None, false);
                    }
                    WM_KEYUP | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR => {}
                    _ => {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
            OPEN.with(|o| o.borrow_mut().take());
            let _ = ReleaseCapture();
            let _ = DestroyWindow(h);
        }
        OPEN.with(|o| o.borrow_mut().take());
        let _ = DeleteObject(HGDIOBJ(font.0));
        chosen
    }
}

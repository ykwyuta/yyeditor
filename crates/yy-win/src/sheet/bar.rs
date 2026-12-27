//! ツールバー。選んでいるもの（セル・グラフ・図形）に合わせて、よく使う操作を並べる。
//!
//! 共通コントロールのツールバーに、アイコンの書体（Segoe MDL2 Assets）と簡単な線で絵を描く。
//! 入り切らない分は右端の「»」のメニューに出す。状態は、描き直しのたびに送るメッセージで合わせる。

use std::cell::Cell;

use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Gdi::*;
use yy_sheet::chart::ChartKind;
use yy_sheet::shape::Edit;
use yy_sheet::style::{HAlign, More, NO_COLOR, Rgb, Style, Underline};

use super::chartui::Pick;
use super::palette::Choice;
use super::*;

/// 状態を合わせる
pub(super) const WM_APP_BAR: u32 = WM_APP + 45;

pub(super) const IDC_BAR: u16 = 103;
pub(super) const IDC_FONT: u16 = 104;
pub(super) const IDC_SIZE: u16 = 105;

/// 前に選んだ色を付ける（色を選ぶのは、横の矢印）
const ID_FILL_LAST: u16 = 610;
const ID_COLOR_LAST: u16 = 611;
const ID_LINE_LAST: u16 = 612;
const ID_LEFT: u16 = 613;
const ID_CENTER: u16 = 614;
const ID_RIGHT: u16 = 615;
const ID_DEC_UP: u16 = 616;
const ID_DEC_DOWN: u16 = 617;
// 開くだけのもの
const ID_BORDERS: u16 = 620;
const ID_NUMFMT: u16 = 621;
const ID_COND: u16 = 622;
const ID_SORTS: u16 = 623;
const ID_CHARTS: u16 = 624;
const ID_SHAPES: u16 = 625;
const ID_TURN: u16 = 626;
const ID_WIDTHS: u16 = 627;
const ID_KINDS: u16 = 628;
const ID_LEGENDS: u16 = 629;
const ID_MORE: u16 = 630;
/// 表示の大きさ（[`ZOOMS`] の順）
const ID_ZOOM_TO: u16 = 640;
const ZOOMS: [u16; 7] = [50, 75, 100, 125, 150, 200, 300];

const HEIGHT: i32 = 34;
const BUTTON: i32 = 28;

/// ボタンの絵。
#[derive(Clone, Copy)]
enum Art {
    Glyph(u16),
    /// 絵と、下の色の帯
    Color(u16),
    Text(&'static str),
    Two(&'static str, &'static str),
    /// 今の表示形式の名前
    Format,
    Grid,
    Merge,
    Cond,
    Chart,
    Shapes,
    Front,
    Back,
    Widths,
}

/// 横・全体の矢印。
#[derive(Clone, Copy, PartialEq)]
enum Drop {
    No,
    Split,
    Whole,
}

struct Tool {
    id: u16,
    text: &'static str,
    art: Art,
    drop: Drop,
}

const fn tool(id: u16, text: &'static str, art: Art) -> Tool {
    Tool {
        id,
        text,
        art,
        drop: Drop::No,
    }
}

const fn split(id: u16, text: &'static str, art: Art) -> Tool {
    Tool {
        id,
        text,
        art,
        drop: Drop::Split,
    }
}

const fn whole(id: u16, text: &'static str, art: Art) -> Tool {
    Tool {
        id,
        text,
        art,
        drop: Drop::Whole,
    }
}

const SEP: Tool = tool(0, "", Art::Text(""));
const NEW: Tool = tool(ID_NEW, "新規 (Ctrl+N)", Art::Glyph(0xE7C3));
const OPEN: Tool = tool(ID_OPEN, "開く (Ctrl+O)", Art::Glyph(0xE838));
const SAVE: Tool = tool(ID_SAVE, "上書き保存 (Ctrl+S)", Art::Glyph(0xE74E));
const UNDO: Tool = tool(ID_UNDO, "元に戻す (Ctrl+Z)", Art::Glyph(0xE7A7));
const REDO: Tool = tool(ID_REDO, "やり直し (Ctrl+Y)", Art::Glyph(0xE7A6));
const CUT: Tool = tool(ID_CUT, "切り取り (Ctrl+X)", Art::Glyph(0xE8C6));
const COPY: Tool = tool(ID_COPY, "コピー (Ctrl+C)", Art::Glyph(0xE8C8));
const PASTE: Tool = tool(ID_PASTE, "貼り付け (Ctrl+V)", Art::Glyph(0xE77F));
const BOLD: Tool = tool(ID_BOLD, "太字 (Ctrl+B)", Art::Glyph(0xE8DD));
const ITALIC: Tool = tool(ID_ITALIC, "斜体 (Ctrl+I)", Art::Glyph(0xE8DB));
const UNDERLINE: Tool = tool(ID_UNDERLINE, "下線 (Ctrl+U)", Art::Glyph(0xE8DC));
const FILL: Tool = split(ID_FILL_LAST, "塗りつぶしの色", Art::Color(0xE771));
const COLOR: Tool = split(ID_COLOR_LAST, "文字の色", Art::Color(0));
const CHARTS: Tool = whole(ID_CHARTS, "グラフを挿入", Art::Chart);
const SHAPES: Tool = whole(ID_SHAPES, "図形を挿入", Art::Shapes);
const FRONT: Tool = tool(shapeui::ID_FRONT, "最前面へ移動", Art::Front);
const BACK: Tool = tool(shapeui::ID_BACK, "最背面へ移動", Art::Back);

static CELLS: [Tool; 41] = [
    NEW,
    OPEN,
    SAVE,
    SEP,
    UNDO,
    REDO,
    SEP,
    CUT,
    COPY,
    split(ID_PASTE, "貼り付け (Ctrl+V)", Art::Glyph(0xE77F)),
    SEP,
    tool(IDC_FONT, "フォント", Art::Text("")),
    tool(IDC_SIZE, "文字の大きさ", Art::Text("")),
    BOLD,
    ITALIC,
    UNDERLINE,
    SEP,
    FILL,
    COLOR,
    whole(ID_BORDERS, "罫線", Art::Grid),
    SEP,
    tool(ID_LEFT, "左揃え", Art::Glyph(0xE8E4)),
    tool(ID_CENTER, "中央揃え", Art::Glyph(0xE8E3)),
    tool(ID_RIGHT, "右揃え", Art::Glyph(0xE8E2)),
    tool(ID_WRAP, "折り返して全体を表示", Art::Two("ab", "c↵")),
    split(ID_MERGE_CENTER, "セルを結合して中央揃え", Art::Merge),
    SEP,
    whole(ID_NUMFMT, "表示形式", Art::Format),
    tool(ID_NUMFMT_BASE + 4, "パーセント", Art::Text("%")),
    tool(ID_NUMFMT_BASE + 2, "桁区切り", Art::Text(",")),
    tool(ID_DEC_UP, "小数点以下の桁を増やす", Art::Two(".0", "→.00")),
    tool(
        ID_DEC_DOWN,
        "小数点以下の桁を減らす",
        Art::Two(".00", "→.0"),
    ),
    SEP,
    whole(ID_COND, "条件付き書式", Art::Cond),
    SEP,
    tool(ID_AUTO_SUM, "合計 (Alt+Shift+=)", Art::Text("Σ")),
    whole(ID_SORTS, "並べ替え", Art::Glyph(0xE8CB)),
    tool(ID_FILTER, "列の絞り込み (Ctrl+Shift+L)", Art::Glyph(0xE71C)),
    SEP,
    CHARTS,
    SHAPES,
];

static SHAPE: [Tool; 28] = [
    SAVE,
    SEP,
    UNDO,
    REDO,
    SEP,
    CUT,
    COPY,
    PASTE,
    SEP,
    FILL,
    split(ID_LINE_LAST, "線の色", Art::Color(0xE70F)),
    whole(ID_WIDTHS, "線の太さ", Art::Widths),
    SEP,
    tool(shapeui::ID_EDIT_TEXT, "文字を編集 (F2)", Art::Glyph(0xE8AC)),
    BOLD,
    ITALIC,
    UNDERLINE,
    COLOR,
    SEP,
    whole(ID_TURN, "回転・反転", Art::Glyph(0xE7AD)),
    FRONT,
    BACK,
    SEP,
    tool(
        chartui::ID_REMOVE,
        "図形を削除 (Delete)",
        Art::Glyph(0xE74D),
    ),
    SEP,
    CHARTS,
    SHAPES,
    SEP,
];

static CHART: [Tool; 23] = [
    SAVE,
    SEP,
    UNDO,
    REDO,
    SEP,
    CUT,
    COPY,
    PASTE,
    SEP,
    whole(ID_KINDS, "グラフの種類", Art::Chart),
    whole(ID_LEGENDS, "凡例の位置", Art::Glyph(0xE8FD)),
    tool(chartui::ID_TITLE, "グラフの題名", Art::Glyph(0xE8D3)),
    tool(
        chartui::ID_RANGE,
        "選んでいるセルをデータにする",
        Art::Glyph(0xE8B3),
    ),
    SEP,
    FRONT,
    BACK,
    SEP,
    tool(
        chartui::ID_REMOVE,
        "グラフを削除 (Delete)",
        Art::Glyph(0xE74D),
    ),
    SEP,
    CHARTS,
    SHAPES,
    SEP,
    SEP,
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Mode {
    #[default]
    Cells,
    Chart,
    Shape,
}

/// 操作の番号と、入・切（使えるかどうか）。
type Marks = Vec<(u16, bool)>;

/// 表示している状態（変わった所だけ直す）。
#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    marks: Marks,
    able: Marks,
    font: String,
    size: String,
    format: String,
    name: String,
    zoom: i32,
}

pub(super) struct Bar {
    hwnd: HWND,
    font: HWND,
    size: HWND,
    icons: HFONT,
    text: HFONT,
    small: HFONT,
    dpi: i32,
    mode: Mode,
    /// 出している数と、出し切れないか（残りは「»」）
    shown: usize,
    /// 並べたときの（種類, 幅）
    built: Option<(Mode, i32)>,
    state: State,
    fill: Rgb,
    color: Rgb,
    line: Rgb,
    filled: bool,
    /// 状態を合わせるメッセージを送ってある
    posted: Cell<bool>,
}

impl Bar {
    pub(super) fn create(frame: HWND, instance: HINSTANCE, dpi: u32) -> Result<Bar> {
        let child = |class: PCWSTR, style: u32, id: u16, h: i32| unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WINDOW_STYLE(style),
                0,
                0,
                10,
                h,
                Some(frame),
                Some(HMENU(id as usize as *mut _)),
                Some(instance),
                None,
            )
        };
        let dpi = dpi as i32;
        unsafe {
            let combo = WS_VSCROLL.0 | CBS_AUTOHSCROLL as u32;
            let font = child(
                w!("COMBOBOX"),
                WS_VSCROLL.0 | (CBS_DROPDOWNLIST | CBS_SORT) as u32,
                IDC_FONT,
                400 * dpi / 96,
            )?;
            let size = child(
                w!("COMBOBOX"),
                combo | CBS_DROPDOWN as u32,
                IDC_SIZE,
                400 * dpi / 96,
            )?;
            // あとに作ったツールバーは、欄の後ろになる
            let hwnd = child(
                TOOLBARCLASSNAMEW,
                TBSTYLE_FLAT
                    | TBSTYLE_TOOLTIPS
                    | (CCS_NODIVIDER | CCS_NORESIZE | CCS_NOPARENTALIGN) as u32,
                IDC_BAR,
                HEIGHT,
            )?;
            SendMessageW(
                hwnd,
                TB_BUTTONSTRUCTSIZE,
                Some(WPARAM(std::mem::size_of::<TBBUTTON>())),
                None,
            );
            SendMessageW(
                hwnd,
                TB_SETEXTENDEDSTYLE,
                None,
                Some(LPARAM(
                    (TBSTYLE_EX_DRAWDDARROWS | TBSTYLE_EX_DOUBLEBUFFER) as isize,
                )),
            );
            let side = (BUTTON * dpi / 96) as isize;
            SendMessageW(hwnd, TB_SETBITMAPSIZE, None, Some(LPARAM(0)));
            // 文字は出さず、吹き出しと読み上げに使う
            SendMessageW(hwnd, TB_SETMAXTEXTROWS, Some(WPARAM(0)), None);
            SendMessageW(
                hwnd,
                TB_SETBUTTONSIZE,
                None,
                Some(LPARAM(side << 16 | side)),
            );
            let make = |name: PCWSTR, h: i32, weight: i32| {
                CreateFontW(
                    -h * dpi / 96,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    0,
                    name,
                )
            };
            let text = crate::util::ui_font(dpi as u32);
            for h in [font, size] {
                SendMessageW(
                    h,
                    WM_SETFONT,
                    Some(WPARAM(text.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
            for z in format::SIZES {
                let t = HSTRING::from(z);
                SendMessageW(size, CB_ADDSTRING, None, Some(LPARAM(t.as_ptr() as isize)));
            }
            Ok(Bar {
                hwnd,
                font,
                size,
                icons: make(w!("Segoe MDL2 Assets"), 16, 400),
                text: make(w!("Yu Gothic UI"), 17, 600),
                small: make(w!("Segoe UI"), 10, 600),
                dpi,
                mode: Mode::Cells,
                shown: 0,
                built: None,
                state: State::default(),
                fill: 0xFFFF00,
                color: 0xFF0000,
                line: 0x0070C0,
                filled: false,
                posted: Cell::new(false),
            })
        }
    }

    pub(super) fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    fn tools(&self) -> &'static [Tool] {
        match self.mode {
            Mode::Cells => &CELLS,
            Mode::Chart => &CHART,
            Mode::Shape => &SHAPE,
        }
    }

    fn width(&self, t: &Tool) -> i32 {
        self.px(match (t.id, t.art, t.drop) {
            (0, ..) => 9,
            (IDC_FONT, ..) => 136,
            (IDC_SIZE, ..) => 58,
            (_, Art::Format, _) => 96,
            (.., Drop::No) => BUTTON,
            _ => BUTTON + 14,
        })
    }

    /// 上に並べる。使った高さを返す。
    pub(super) fn layout(&mut self, width: i32) -> i32 {
        let h = self.px(HEIGHT);
        unsafe {
            let _ = MoveWindow(self.hwnd, 0, 0, width, h, true);
        }
        if self.built != Some((self.mode, width)) {
            self.built = Some((self.mode, width));
            self.build(width);
        }
        h
    }

    fn build(&mut self, width: i32) {
        let tools = self.tools();
        let left = self.px(4);
        let total: i32 = tools.iter().map(|t| self.width(t)).sum();
        let more = self.px(BUTTON);
        self.shown = tools.len();
        if left + total > width {
            let mut x = left;
            self.shown = tools
                .iter()
                .position(|t| {
                    x += self.width(t);
                    x + more > width
                })
                .unwrap_or(0);
        }
        unsafe {
            while SendMessageW(self.hwnd, TB_DELETEBUTTON, Some(WPARAM(0)), None).0 != 0 {}
            SendMessageW(self.hwnd, TB_SETINDENT, Some(WPARAM(left as usize)), None);
            let mut x = left;
            let mut combos = [None, None];
            let extra = tool(ID_MORE, "そのほかの操作", Art::Text("»"));
            let extra = Tool {
                drop: Drop::Whole,
                ..extra
            };
            let list = tools[..self.shown]
                .iter()
                .chain((self.shown < tools.len()).then_some(&extra));
            for t in list {
                let w = if t.id == ID_MORE { more } else { self.width(t) };
                let combo = match t.id {
                    IDC_FONT => Some(0),
                    IDC_SIZE => Some(1),
                    _ => None,
                };
                if let Some(i) = combo {
                    combos[i] = Some((x, w));
                }
                // フォントの欄の場所は、使えないボタンで空ける（区切りには線が出る）
                let sep = t.id == 0;
                let mut text = wide(t.text);
                let b = TBBUTTON {
                    iBitmap: if sep { w } else { I_IMAGENONE },
                    idCommand: i32::from(t.id),
                    fsState: if combo.is_some() { 0 } else { TBSTATE_ENABLED } as u8,
                    fsStyle: match (sep, t.drop) {
                        (true, _) => BTNS_SEP,
                        (_, Drop::No) => BTNS_BUTTON,
                        (_, Drop::Split) => BTNS_DROPDOWN,
                        (_, Drop::Whole) => BTNS_WHOLEDROPDOWN,
                    } as u8
                        | BTNS_NOPREFIX as u8,
                    iString: if sep { 0 } else { text.as_mut_ptr() as isize },
                    ..Default::default()
                };
                SendMessageW(
                    self.hwnd,
                    TB_ADDBUTTONSW,
                    Some(WPARAM(1)),
                    Some(LPARAM(&b as *const _ as isize)),
                );
                x += w;
            }
            for (h, at) in [self.font, self.size].into_iter().zip(combos) {
                let _ = ShowWindow(h, if at.is_some() { SW_SHOW } else { SW_HIDE });
                if let Some((x, w)) = at {
                    let mut rc = RECT::default();
                    let _ = GetWindowRect(h, &mut rc);
                    let y = (self.px(HEIGHT) - (rc.bottom - rc.top)) / 2;
                    let _ = MoveWindow(h, x + 1, y, w - self.px(3), self.px(400), true);
                    // 大きさを変えると選ばれてしまう文字を、選んでいない状態に戻す
                    SendMessageW(h, CB_SETEDITSEL, None, Some(LPARAM(0)));
                }
            }
            SendMessageW(self.hwnd, TB_SETPADDING, None, Some(LPARAM(0)));
            // 幅と高さは、足すたびに計算し直されるので、すべて並べてから決める
            SendMessageW(
                self.hwnd,
                TB_SETBUTTONSIZE,
                None,
                Some(LPARAM((more << 16 | more) as isize)),
            );
            for t in tools[..self.shown].iter().filter(|t| t.id != 0) {
                self.set_width(t.id, self.width(t));
            }
            self.set_width(ID_MORE, more);
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
        let state = self.state.clone();
        self.show(&state, true);
    }

    fn set_width(&self, id: u16, w: i32) {
        let info = TBBUTTONINFOW {
            cbSize: std::mem::size_of::<TBBUTTONINFOW>() as u32,
            dwMask: TBIF_SIZE,
            cx: w as u16,
            ..Default::default()
        };
        unsafe {
            SendMessageW(
                self.hwnd,
                TB_SETBUTTONINFOW,
                Some(WPARAM(usize::from(id))),
                Some(LPARAM(&info as *const _ as isize)),
            );
        }
    }

    /// ボタンの状態を合わせる。
    fn show(&mut self, now: &State, all: bool) {
        for t in &self.tools()[..self.shown] {
            let get = |l: &[(u16, bool)]| l.iter().find(|m| m.0 == t.id).map(|m| m.1);
            let new = (get(&now.marks), get(&now.able));
            if matches!(t.id, 0 | IDC_FONT | IDC_SIZE)
                || !all && new == (get(&self.state.marks), get(&self.state.able))
            {
                continue;
            }
            let mut s = 0;
            if new.0 == Some(true) {
                s |= TBSTATE_CHECKED;
            }
            if new.1 != Some(false) {
                s |= TBSTATE_ENABLED;
            }
            unsafe {
                SendMessageW(
                    self.hwnd,
                    TB_SETSTATE,
                    Some(WPARAM(usize::from(t.id))),
                    Some(LPARAM(s as isize)),
                );
            }
        }
        if all || now.format != self.state.format {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    // ---- 絵 --------------------------------------------------------------------------

    /// ツールバーの描画の知らせ。
    pub(super) fn draw(&self, d: &NMTBCUSTOMDRAW) -> LRESULT {
        let stage = d.nmcd.dwDrawStage;
        if stage == CDDS_PREPAINT {
            return LRESULT(CDRF_NOTIFYITEMDRAW as isize);
        }
        if stage != CDDS_ITEMPREPAINT {
            return LRESULT(0);
        }
        let id = d.nmcd.dwItemSpec as u16;
        let more = tool(ID_MORE, "", Art::Text("»"));
        let t = match self.tools().iter().find(|t| t.id == id) {
            _ if id == ID_MORE => &more,
            Some(t) if id != 0 => t,
            _ => return LRESULT(0),
        };
        if matches!(id, IDC_FONT | IDC_SIZE) {
            return LRESULT(CDRF_SKIPDEFAULT as isize);
        }
        let on = |f: NMCUSTOMDRAW_DRAW_STATE_FLAGS| d.nmcd.uItemState.0 & f.0 != 0;
        let (hot, off) = (on(CDIS_HOT), on(CDIS_DISABLED));
        let (down, checked) = (on(CDIS_SELECTED), on(CDIS_CHECKED));
        let (dc, r) = (d.nmcd.hdc, d.nmcd.rc);
        unsafe {
            if !off && (hot || down || checked) {
                let c = if down || checked && hot {
                    0x00E8_CCB0
                } else if checked {
                    0x00F0_DCC8
                } else {
                    0x00F8_ECE0
                };
                self.fill(dc, r, c);
                self.outline(dc, r, 0x00D8_A878, 1);
            }
            let ink = if off {
                GetSysColor(COLOR_GRAYTEXT)
            } else {
                GetSysColor(COLOR_BTNTEXT)
            };
            SetBkMode(dc, TRANSPARENT);
            let mut art = r;
            if t.drop != Drop::No {
                // 右の矢印
                art.right -= self.px(14);
                let (cx, cy) = ((art.right + r.right) / 2 - 1, (r.top + r.bottom) / 2);
                for i in 0..self.px(4) {
                    let h = RECT {
                        left: cx - self.px(4) + i,
                        right: cx + self.px(4) - i,
                        top: cy - self.px(2) + i,
                        bottom: cy - self.px(2) + i + 1,
                    };
                    self.fill(dc, h, ink);
                }
                if t.drop == Drop::Split && hot {
                    let line = RECT {
                        left: art.right,
                        right: art.right + 1,
                        ..r
                    };
                    self.fill(dc, line, 0x00D8_A878);
                }
            }
            self.art(dc, t, art, ink);
        }
        LRESULT(CDRF_SKIPDEFAULT as isize)
    }

    fn fill(&self, dc: HDC, r: RECT, c: u32) {
        unsafe {
            let b = CreateSolidBrush(COLORREF(c));
            FillRect(dc, &r, b);
            let _ = DeleteObject(HGDIOBJ(b.0));
        }
    }

    fn outline(&self, dc: HDC, r: RECT, c: u32, w: i32) {
        for e in [
            RECT {
                bottom: r.top + w,
                ..r
            },
            RECT {
                top: r.bottom - w,
                ..r
            },
            RECT {
                right: r.left + w,
                ..r
            },
            RECT {
                left: r.right - w,
                ..r
            },
        ] {
            self.fill(dc, e, c);
        }
    }

    fn art(&self, dc: HDC, t: &Tool, r: RECT, ink: u32) {
        let text = |s: &str, f: HFONT, r: RECT, flags: DRAW_TEXT_FORMAT| unsafe {
            let old = SelectObject(dc, HGDIOBJ(f.0));
            SetTextColor(dc, COLORREF(ink));
            // 空の文字を渡すと、DrawText が落ちることがある
            let mut w: Vec<u16> = if s.is_empty() { " " } else { s }.encode_utf16().collect();
            let mut r = r;
            DrawTextW(dc, &mut w, &mut r, flags | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(dc, old);
        };
        let glyph = |c: u16, r: RECT| {
            text(
                &String::from_utf16_lossy(&[c]),
                self.icons,
                r,
                DT_CENTER | DT_VCENTER,
            );
        };
        // 16×16 の絵の升目
        let (x, y) = (
            (r.left + r.right) / 2 - self.px(8),
            (r.top + r.bottom) / 2 - self.px(8),
        );
        let at = |l: i32, t: i32, w: i32, h: i32| RECT {
            left: x + self.px(l),
            top: y + self.px(t),
            right: x + self.px(l + w),
            bottom: y + self.px(t + h),
        };
        let line = self.px(1).max(1);
        const BLUE: u32 = 0x00C4_7244;
        match t.art {
            Art::Glyph(c) => glyph(c, r),
            Art::Color(c) => {
                let up = RECT {
                    bottom: r.bottom - self.px(6),
                    ..r
                };
                if c == 0 {
                    text("A", self.text, up, DT_CENTER | DT_VCENTER);
                } else {
                    glyph(c, up);
                }
                let color = match t.id {
                    ID_FILL_LAST => self.fill,
                    ID_COLOR_LAST => self.color,
                    _ => self.line,
                };
                let band = at(0, 14, 16, 3);
                if color == NO_COLOR {
                    self.outline(dc, band, ink, line);
                } else {
                    self.fill(dc, band, format::colorref(color).0);
                }
            }
            Art::Text(s) => text(s, self.text, r, DT_CENTER | DT_VCENTER),
            Art::Two(a, b) => {
                let mid = (r.top + r.bottom) / 2;
                let side = self.px(3);
                let up = RECT {
                    left: r.left + side,
                    bottom: mid + self.px(1),
                    ..r
                };
                let low = RECT {
                    left: r.left + side,
                    top: mid - self.px(2),
                    ..r
                };
                text(a, self.small, up, DT_BOTTOM);
                text(b, self.small, low, DT_TOP);
            }
            Art::Format => {
                let r = RECT {
                    left: r.left + self.px(6),
                    ..r
                };
                let f = HFONT(unsafe { SendMessageW(self.font, WM_GETFONT, None, None) }.0 as _);
                text(&self.state.format, f, r, DT_VCENTER | DT_END_ELLIPSIS);
            }
            Art::Grid => {
                self.outline(dc, at(1, 1, 14, 14), ink, line);
                self.fill(dc, at(1, 7, 14, 1), ink);
                self.fill(dc, at(7, 1, 1, 14), ink);
            }
            Art::Merge => {
                self.outline(dc, at(0, 2, 16, 12), ink, line);
                self.fill(dc, at(3, 7, 10, 1), BLUE);
                for i in 0..3 {
                    self.fill(dc, at(3 + i, 7 - i, 1, 2 * i + 1), BLUE);
                    self.fill(dc, at(12 - i, 7 - i, 1, 2 * i + 1), BLUE);
                }
            }
            Art::Cond => {
                self.outline(dc, at(1, 1, 14, 14), ink, line);
                self.fill(dc, at(3, 3, 9, 3), 0x006B_69F8);
                self.fill(dc, at(3, 7, 5, 3), BLUE);
                self.fill(dc, at(3, 11, 7, 2), 0x007B_BE63);
            }
            Art::Chart => {
                self.fill(dc, at(1, 8, 3, 7), BLUE);
                self.fill(dc, at(6, 3, 3, 12), 0x0031_7DED);
                self.fill(dc, at(11, 6, 3, 9), 0x0047_AD70);
                self.fill(dc, at(0, 15, 16, 1), ink);
            }
            Art::Shapes => unsafe {
                let pen = CreatePen(PS_SOLID, line, COLORREF(ink));
                let old = SelectObject(dc, HGDIOBJ(pen.0));
                let b = SelectObject(dc, GetStockObject(NULL_BRUSH));
                let c = at(0, 0, 10, 10);
                let _ = Ellipse(dc, c.left, c.top, c.right, c.bottom);
                SelectObject(dc, old);
                SelectObject(dc, b);
                let _ = DeleteObject(HGDIOBJ(pen.0));
                let sq = at(6, 6, 10, 10);
                self.fill(dc, sq, 0x00F0_D8C0);
                self.outline(dc, sq, BLUE, line);
            },
            Art::Front | Art::Back => {
                let (a, b) = (at(0, 0, 11, 11), at(5, 5, 11, 11));
                let (first, second) = if matches!(t.art, Art::Front) {
                    (b, a)
                } else {
                    (a, b)
                };
                // 選んだ図（青）が手前か奥か
                let blue = |r| {
                    self.fill(dc, r, 0x00F0_C8A0);
                    self.outline(dc, r, BLUE, line);
                };
                let plain = |r| {
                    self.fill(dc, r, 0x00FF_FFFF);
                    self.outline(dc, r, ink, line);
                };
                if matches!(t.art, Art::Front) {
                    plain(first);
                    blue(second);
                } else {
                    blue(first);
                    plain(second);
                }
            }
            Art::Widths => {
                self.fill(dc, at(0, 2, 16, 1), ink);
                self.fill(dc, at(0, 6, 16, 2), ink);
                self.fill(dc, at(0, 11, 16, 4), ink);
            }
        }
    }

    pub(super) fn has(&self, h: HWND) -> bool {
        h == self.font || h == self.size || unsafe { GetParent(h) } == Ok(self.size)
    }
}

impl App {
    /// ツールバーを今の選択に合わせるよう、あとで知らせる。
    pub(super) fn bar_later(&self) {
        if !self.bar.posted.replace(true) {
            unsafe {
                let _ = PostMessageW(Some(self.frame), WM_APP_BAR, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// ツールバー・ステータスバー・名前ボックスを、今の選択に合わせる。
    pub(super) fn sync_bar(&mut self) {
        self.bar.posted.set(false);
        let picks = self.picked();
        let mode = match picks[..] {
            [] => Mode::Cells,
            [Pick::Chart(_)] => Mode::Chart,
            _ => Mode::Shape,
        };
        if mode != self.bar.mode {
            self.bar.mode = mode;
            let mut rc = RECT::default();
            unsafe {
                let _ = GetClientRect(self.frame, &mut rc);
            }
            self.bar.layout(rc.right);
        }
        let (r, c) = self.cur;
        let (mut font, size, ..) = self.cell_font(r, c);
        if font.is_empty() {
            font = self.base_font().0;
        }
        let code = self.sheet().format_at(r, c);
        let code = code
            .as_deref()
            .filter(|c| !c.is_empty())
            .unwrap_or("General");
        let format = format::PRESETS
            .iter()
            .find(|p| p.0 == code)
            .map_or("ユーザー定義", |p| p.1);
        let base = self.config.sheet.font_size.max(1.0);
        let (marks, able) = self.marks();
        let now = State {
            marks,
            able,
            font,
            size: size.to_string(),
            format: format.to_owned(),
            name: self.place_name(),
            zoom: (self.painter.size_pt() / base * 100.0).round() as i32,
        };
        if now == self.bar.state {
            return;
        }
        self.bar.show(&now, false);
        let old = std::mem::replace(&mut self.bar.state, now);
        let now = &self.bar.state;
        unsafe {
            if old.font != now.font {
                let t = HSTRING::from(now.font.as_str());
                let at = Some(LPARAM(t.as_ptr() as isize));
                let h = self.bar.font;
                let found =
                    SendMessageW(h, CB_FINDSTRINGEXACT, Some(WPARAM(usize::MAX)), at).0 >= 0;
                if !found {
                    SendMessageW(h, CB_ADDSTRING, None, at);
                }
                SendMessageW(h, CB_SELECTSTRING, Some(WPARAM(usize::MAX)), at);
            }
            if old.size != now.size {
                let _ = SetWindowTextW(self.bar.size, &HSTRING::from(now.size.as_str()));
            }
            if old.name != now.name && GetFocus() != self.name_box {
                let _ = SetWindowTextW(self.name_box, &HSTRING::from(now.name.as_str()));
            }
        }
        if old.zoom != now.zoom {
            self.update_fixed_status();
        }
    }

    pub(super) fn zoom_text(&self) -> String {
        let base = self.config.sheet.font_size.max(1.0);
        format!("{:.0}%", self.painter.size_pt() / base * 100.0)
    }

    /// 入・切と、使えるかどうか（メニューと同じ番号）。
    fn marks(&self) -> (Marks, Marks) {
        let (r, c) = self.cur;
        let s = self.sheet();
        let st = s.style_at(r, c);
        let on = |v: Option<bool>| v.unwrap_or(false);
        let line = !matches!(st.more.underline, None | Some(Underline::None));
        let (bold, italic, underline) =
            self.shape_marks()
                .unwrap_or((on(st.bold), on(st.italic), line));
        let align = st.align.unwrap_or_default();
        let merged = self.merged(r, c).is_some();
        let marks = vec![
            (ID_BOLD, bold),
            (ID_ITALIC, italic),
            (ID_UNDERLINE, underline),
            (ID_STRIKE, on(st.more.strike)),
            (ID_WRAP, on(st.more.wrap)),
            (ID_LEFT, align == HAlign::Left),
            (ID_CENTER, align == HAlign::Center),
            (ID_RIGHT, align == HAlign::Right),
            (ID_MERGE_CENTER, merged),
            (ID_GRIDLINES, !s.no_grid),
            (super::pageui::ID_BREAK_SHOW, self.pages.show_breaks),
        ];
        let kinds = self.shape_kinds();
        let n = self.doc.book.sheets.len();
        let sorted = !s.view.sort.is_empty();
        let viewed = s.view.rows.is_some();
        let (t, l, b, rr) = self.selection();
        let able = vec![
            (ID_UNDO, self.doc.can_undo()),
            (ID_REDO, self.doc.can_redo()),
            (ID_FILL_DOWN, b > t || !self.picked().is_empty()),
            (ID_FILL_RIGHT, rr > l),
            (ID_CLEAR_VIEW, viewed),
            (ID_REAPPLY, viewed),
            (ID_COMMIT_SORT, sorted),
            (tabsui::ID_REMOVE, n > 1),
            (tabsui::ID_LEFT, self.sheet > 0),
            (tabsui::ID_RIGHT, self.sheet + 1 < n),
            (shapeui::ID_EDIT_TEXT, kinds.one_text()),
        ];
        (marks, able)
    }

    /// メニューを開くとき、項目の印と使えるかどうかを合わせる。
    pub(super) fn menu_marks(&self) {
        let (marks, able) = self.marks();
        let r = self.bar.state.format.clone();
        unsafe {
            let m = GetMenu(self.frame);
            for (id, on) in marks.into_iter().chain(self.ruby_marks()) {
                let f = if on { MF_CHECKED } else { MF_UNCHECKED };
                CheckMenuItem(m, u32::from(id), (MF_BYCOMMAND | f).0);
            }
            for (i, p) in format::PRESETS.iter().enumerate() {
                let f = if p.1 == r { MF_CHECKED } else { MF_UNCHECKED };
                let id = u32::from(ID_NUMFMT_BASE) + i as u32;
                CheckMenuItem(m, id, (MF_BYCOMMAND | f).0);
            }
            for (id, on) in able {
                let f = if on { MF_ENABLED } else { MF_GRAYED };
                let _ = EnableMenuItem(m, u32::from(id), MF_BYCOMMAND | f);
            }
        }
    }

    /// 色を付ける（`None` は色なし・自動）。
    fn paint_color(&mut self, id: u16, c: Option<Rgb>) {
        match id {
            ID_FILL_LAST => self.bar.fill = c.unwrap_or(NO_COLOR),
            ID_COLOR_LAST => self.bar.color = c.unwrap_or(NO_COLOR),
            _ => self.bar.line = c.unwrap_or(NO_COLOR),
        }
        unsafe {
            let _ = InvalidateRect(Some(self.bar.hwnd), None, false);
        }
    }
}

/// 選んだ色を、選んでいるものに付ける。
fn put_color(id: u16, c: Option<Rgb>) {
    let shapes = with(|a| {
        a.paint_color(id, c);
        !a.picked().is_empty()
    });
    if shapes == Some(true) {
        with(|a| {
            a.shapes_edit(match id {
                ID_FILL_LAST => Edit::Fill(c),
                ID_COLOR_LAST => Edit::TextColor(c.unwrap_or(0)),
                _ => Edit::Line(c),
            });
        });
        return;
    }
    let c = Some(c.unwrap_or(NO_COLOR));
    format::apply_style(if id == ID_FILL_LAST {
        Style {
            fill: c,
            ..Style::default()
        }
    } else {
        Style {
            color: c,
            ..Style::default()
        }
    });
}

fn put_align(align: HAlign) {
    // もう一度押すと標準に戻す
    let now = with(|a| a.sheet().style_at(a.cur.0, a.cur.1).align).flatten();
    format::apply_style(Style {
        align: Some(if now == Some(align) {
            HAlign::General
        } else {
            align
        }),
        ..Style::default()
    });
}

fn put_decimals(up: bool) {
    let Some(code) = with(|a| {
        let (r, c) = a.cur;
        let s = a.sheet();
        let v = s.get(&a.ctx, r, c).unwrap_or_default();
        let code = s.format_at(r, c);
        let code = code.as_deref().filter(|c| !c.is_empty() && *c != "General");
        match (code, v) {
            (Some(c), _) => c.to_owned(),
            // 標準なら、今見えている桁から
            (None, Value::Number(n)) => {
                let t = yy_numfmt::general(n);
                let d = t
                    .split_once('.')
                    .map_or(0, |d| d.1.bytes().take_while(u8::is_ascii_digit).count());
                if d == 0 {
                    "0".into()
                } else {
                    format!("0.{}", "0".repeat(d))
                }
            }
            _ => "0".into(),
        }
    }) else {
        return;
    };
    format::set_number_format(&decimals(&code, up));
}

/// 表示形式の、小数点以下の桁を 1 つ増やす・減らす。
fn decimals(code: &str, up: bool) -> String {
    let mut out = String::new();
    let mut section = Vec::new();
    // 引用符・角かっこ・`\` の中の文字は、桁の記号ではない
    let (mut quote, mut bracket, mut escape) = (false, false, false);
    let flush = |s: &mut Vec<(char, bool)>, out: &mut String| {
        let digit = |x: &(char, bool)| x.1 && matches!(x.0, '0' | '#' | '?');
        // 指数の部分は数えない
        let end = s
            .iter()
            .position(|x| x.1 && matches!(x.0, 'E' | 'e'))
            .unwrap_or(s.len());
        if let Some(p) = s[..end].iter().position(|x| x.1 && x.0 == '.') {
            let n = s[p + 1..end].iter().take_while(|x| digit(x)).count();
            if up && n < 30 {
                s.insert(p + 1 + n, ('0', true));
            } else if !up && n > 1 {
                s.remove(p + n);
            } else if !up {
                s.drain(p..p + 1 + n);
            }
        } else if up && let Some(p) = s[..end].iter().rposition(digit) {
            s.splice(p + 1..p + 1, [('.', true), ('0', true)]);
        }
        out.extend(s.drain(..).map(|x| x.0));
    };
    for c in code.chars() {
        let plain = !quote && !bracket && !escape;
        let was = escape;
        escape = !was && !quote && matches!(c, '\\' | '_' | '*');
        if !was {
            match c {
                '"' if !bracket => quote = !quote,
                '[' if !quote => bracket = true,
                ']' if !quote => bracket = false,
                ';' if plain => {
                    flush(&mut section, &mut out);
                    out.push(';');
                    continue;
                }
                _ => {}
            }
        }
        section.push((c, plain && !escape));
    }
    flush(&mut section, &mut out);
    out
}

/// 項目を並べたメニュー。
fn list(items: &[(u16, &str)]) -> Result<HMENU> {
    unsafe {
        let m = CreatePopupMenu()?;
        for (id, t) in items {
            let f = if *id == 0 { MF_SEPARATOR } else { MF_STRING };
            AppendMenuW(m, f, usize::from(*id), &HSTRING::from(*t))?;
        }
        Ok(m)
    }
}

/// ボタンの横（全体）の矢印のメニュー。
fn drop_menu(id: u16) -> Result<HMENU> {
    let checked = |m: HMENU, id: Option<usize>, base: u16| {
        if let Some(i) = id {
            let id = u32::from(base) + i as u32;
            unsafe { CheckMenuItem(m, id, (MF_BYCOMMAND | MF_CHECKED).0) };
        }
        m
    };
    match id {
        ID_PASTE => list(&[
            (ID_PASTE, "貼り付け(&P)\tCtrl+V"),
            (ID_PASTE_VALUES, "値だけ貼り付け(&V)\tCtrl+Shift+V"),
            (ID_PASTE_FORMATS, "書式だけ貼り付け(&R)"),
            (
                ID_PASTE_TRANSPOSE,
                "行列を入れ替えて貼り付け(&E)\tCtrl+Alt+V",
            ),
        ]),
        ID_BORDERS => {
            let names = BORDERS.iter().enumerate();
            let mut items: Vec<(u16, &str)> = names
                .map(|(i, t)| (ID_BORDER_BASE + i as u16, *t))
                .collect();
            items.push((0, ""));
            items.push((ID_FORMAT_CELLS, "線の種類・色(&S)...\tCtrl+1"));
            list(&items)
        }
        ID_MERGE_CENTER => list(&[
            (ID_MERGE_CENTER, "セルを結合して中央揃え(&C)"),
            (ID_MERGE, "セルを結合(&M)"),
            (ID_UNMERGE, "セルの結合を解く(&U)"),
        ]),
        ID_NUMFMT => {
            let names: Vec<String> = format::PRESETS
                .iter()
                .map(|(code, name)| format!("{name}\t{code}"))
                .collect();
            let mut items: Vec<(u16, &str)> = names
                .iter()
                .enumerate()
                .map(|(i, t)| (ID_NUMFMT_BASE + i as u16, t.as_str()))
                .collect();
            items.push((0, ""));
            items.push((ID_FORMAT_CELLS, "そのほかの表示形式(&M)...\tCtrl+1"));
            let now = with(|a| a.bar.state.format.clone()).unwrap_or_default();
            let at = format::PRESETS.iter().position(|p| p.1 == now);
            Ok(checked(list(&items)?, at, ID_NUMFMT_BASE))
        }
        ID_COND => condui::menu(),
        ID_SORTS => list(&[
            (ID_SORT_ASC, "昇順（小さい順・あいうえお順）(&A)"),
            (ID_SORT_DESC, "降順（大きい順）(&D)"),
            (ID_SORT, "条件を指定して並べ替え(&S)..."),
            (0, ""),
            (ID_COMMIT_SORT, "並べ替えを確定(&C)"),
            (ID_CLEAR_VIEW, "絞り込み・並べ替えを解除(&X)"),
        ]),
        ID_CHARTS => chartui::insert_menu(),
        ID_SHAPES => shapeui::insert_menu(),
        ID_TURN => list(&shapeui::TURNS),
        ID_WIDTHS => shapeui::width_menu(with(|a| a.shape_kinds()).as_ref()),
        ID_KINDS => {
            let kind = with(|a| a.picked_chart().map(|c| c.kind)).flatten();
            let names = ChartKind::ALL.iter().enumerate();
            let items: Vec<(u16, &str)> = names
                .map(|(i, k)| (chartui::ID_KIND + i as u16, k.label()))
                .collect();
            let at = ChartKind::ALL.iter().position(|k| Some(*k) == kind);
            Ok(checked(list(&items)?, at, chartui::ID_KIND))
        }
        ID_LEGENDS => {
            let legend = with(|a| a.picked_chart().map(|c| c.legend)).flatten();
            let names = chartui::LEGENDS.iter().enumerate();
            let items: Vec<(u16, &str)> = names
                .map(|(i, l)| (chartui::ID_LEGEND + i as u16, l.0))
                .collect();
            let at = chartui::LEGENDS.iter().position(|l| Some(l.1) == legend);
            Ok(checked(list(&items)?, at, chartui::ID_LEGEND))
        }
        ID_MORE => {
            let rest = with(|a| &a.bar.tools()[a.bar.shown..]).unwrap_or_default();
            let m = unsafe { CreatePopupMenu()? };
            let mut last = 0;
            for t in rest {
                if matches!(t.id, IDC_FONT | IDC_SIZE) || t.id == 0 && last == 0 {
                    continue;
                }
                let pops = t.drop == Drop::Whole || t.drop == Drop::Split && !is_color(t.id);
                let sub = if pops { Some(drop_menu(t.id)?) } else { None };
                let (f, id) = match sub {
                    Some(s) => (MF_POPUP, s.0 as usize),
                    None if t.id == 0 => (MF_SEPARATOR, 0),
                    None => (MF_STRING, usize::from(t.id)),
                };
                unsafe { AppendMenuW(m, f, id, &HSTRING::from(t.text))? };
                last = t.id;
            }
            Ok(m)
        }
        _ => Err(windows::core::Error::from_hresult(
            windows::Win32::Foundation::E_INVALIDARG,
        )),
    }
}

fn is_color(id: u16) -> bool {
    matches!(id, ID_FILL_LAST | ID_COLOR_LAST | ID_LINE_LAST)
}

/// メニューを出し、選んだ操作をする。
fn track(m: HMENU, at: &RECT, up: bool) -> u16 {
    let Some(frame) = with(|a| {
        // 印と、使えない項目
        let (marks, able) = a.marks();
        unsafe {
            for (id, on) in marks.into_iter().filter(|x| x.1) {
                let _ = on;
                CheckMenuItem(m, u32::from(id), (MF_BYCOMMAND | MF_CHECKED).0);
            }
            for (id, _) in able.into_iter().filter(|x| !x.1) {
                let _ = EnableMenuItem(m, u32::from(id), MF_BYCOMMAND | MF_GRAYED);
            }
        }
        a.frame
    }) else {
        return 0;
    };
    unsafe {
        let (y, edge) = if up {
            (at.top, TPM_BOTTOMALIGN)
        } else {
            (at.bottom, TPM_TOPALIGN)
        };
        let id = TrackPopupMenu(m, TPM_RETURNCMD | edge, at.left, y, Some(0), frame, None);
        let _ = DestroyMenu(m);
        id.0 as u16
    }
}

fn open_colors(id: u16, at: &RECT) {
    let Some((frame, theme)) = with(|a| (a.frame, yy_sheet::shape::look(&a.doc.book).palette()))
    else {
        return;
    };
    let clear = match id {
        ID_FILL_LAST => "塗りつぶしなし",
        ID_COLOR_LAST => "自動（黒）",
        _ => "線なし",
    };
    match palette::pick(frame, at, &theme, clear) {
        None => {}
        Some(Choice::Clear) => put_color(id, None),
        Some(Choice::Color(c)) => put_color(id, Some(c)),
        Some(Choice::Other) => {
            let now = with(|a| match id {
                ID_FILL_LAST => a.bar.fill,
                ID_COLOR_LAST => a.bar.color,
                _ => a.bar.line,
            });
            if let Some(c) = format::pick_color(frame, now.unwrap_or(0)) {
                put_color(id, Some(c));
            }
        }
    }
}

/// 矢印が押された。
pub(super) fn on_drop(n: &NMTOOLBARW) {
    let mut at = n.rcButton;
    unsafe {
        let points = std::slice::from_raw_parts_mut((&raw mut at).cast::<POINT>(), 2);
        MapWindowPoints(Some(n.hdr.hwndFrom), None, points);
    }
    open(n.iItem as u16, &at);
}

fn open(id: u16, at: &RECT) {
    if is_color(id) {
        open_colors(id, at);
        return;
    }
    let Ok(m) = drop_menu(id) else { return };
    let cmd = track(m, at, false);
    if is_color(cmd) {
        open_colors(cmd, at);
    } else if cmd != 0 {
        super::command(cmd);
    }
}

/// ステータスバーの表示の大きさをクリックした。
pub(super) fn zoom_menu() {
    let names = ZOOMS.map(|z| format!("{z}%"));
    let items: Vec<(u16, &str)> = names
        .iter()
        .enumerate()
        .map(|(i, t)| (ID_ZOOM_TO + i as u16, t.as_str()))
        .collect();
    let Ok(m) = list(&items) else { return };
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    let at = RECT {
        left: p.x,
        top: p.y,
        right: p.x,
        bottom: p.y,
    };
    let id = track(m, &at, true);
    if id != 0 {
        command(id);
    }
}

/// フォント・大きさの欄の知らせ。
pub(super) fn on_combo(id: u16, code: u32) {
    let Some((h, grid, fill)) = with(|a| {
        let h = if id == IDC_FONT {
            a.bar.font
        } else {
            a.bar.size
        };
        // 名前の一覧は、フォントの欄を開いたときに作る
        let fill = id == IDC_FONT && code == CBN_DROPDOWN && !a.bar.filled;
        a.bar.filled |= fill;
        (h, a.grid, fill)
    }) else {
        return;
    };
    match code {
        CBN_DROPDOWN if fill => fill_fonts(h),
        CBN_SELENDOK => unsafe {
            let i = SendMessageW(h, CB_GETCURSEL, None, None).0;
            if i < 0 {
                return;
            }
            let mut buf = [0u16; 128];
            let n = SendMessageW(h, CB_GETLBTEXTLEN, Some(WPARAM(i as usize)), None).0;
            if !(0..127).contains(&n) {
                return;
            }
            let to = Some(LPARAM(buf.as_mut_ptr() as isize));
            SendMessageW(h, CB_GETLBTEXT, Some(WPARAM(i as usize)), to);
            let text = String::from_utf16_lossy(&buf[..n as usize]);
            let _ = SetFocus(Some(grid));
            put_font(id, &text);
        },
        CBN_SELENDCANCEL => unsafe {
            let _ = SetFocus(Some(grid));
        },
        _ => {}
    }
}

fn put_font(id: u16, text: &str) {
    let mut more = More::default();
    if id == IDC_FONT {
        // 標準のフォントは、名前を持たない
        let base = with(|a| a.base_font().0);
        more.font = Some(if base.as_deref() == Some(text) {
            Arc::from("")
        } else {
            Arc::from(text)
        });
    } else {
        match text.trim().parse::<f32>() {
            Ok(z) if (1.0..=409.0).contains(&z) => more.size = Some(z),
            _ => {
                set_status("文字の大きさは 1 〜 409 の数で入力してください");
                with(|a| {
                    a.bar.state.size.clear();
                    a.bar_later();
                });
                return;
            }
        }
    }
    format::apply_style(Style {
        more,
        ..Style::default()
    });
}

/// 入っているフォントの名前を欄に入れる。
fn fill_fonts(h: HWND) {
    unsafe extern "system" fn each(
        f: *const LOGFONTW,
        _: *const TEXTMETRICW,
        _: u32,
        p: LPARAM,
    ) -> i32 {
        let (f, out) = unsafe { (&*f, &mut *(p.0 as *mut Vec<String>)) };
        let n = f.lfFaceName.iter().position(|c| *c == 0).unwrap_or(32);
        let name = String::from_utf16_lossy(&f.lfFaceName[..n]);
        // 縦書きの名前は除く
        if !name.starts_with('@') {
            out.push(name);
        }
        1
    }
    let mut names: Vec<String> = Vec::new();
    unsafe {
        let dc = GetDC(Some(h));
        let f = LOGFONTW {
            lfCharSet: DEFAULT_CHARSET,
            ..Default::default()
        };
        EnumFontFamiliesExW(dc, &f, Some(each), LPARAM(&raw mut names as isize), 0);
        ReleaseDC(Some(h), dc);
        names.sort();
        names.dedup();
        let now = window_text(h);
        SendMessageW(h, WM_SETREDRAW, Some(WPARAM(0)), None);
        SendMessageW(h, CB_RESETCONTENT, None, None);
        if !names.contains(&now) {
            names.push(now.clone());
        }
        for n in &names {
            let t = HSTRING::from(n.as_str());
            SendMessageW(h, CB_ADDSTRING, None, Some(LPARAM(t.as_ptr() as isize)));
        }
        let t = HSTRING::from(now);
        SendMessageW(
            h,
            CB_SELECTSTRING,
            Some(WPARAM(usize::MAX)),
            Some(LPARAM(t.as_ptr() as isize)),
        );
        SendMessageW(h, WM_SETREDRAW, Some(WPARAM(1)), None);
    }
}

/// フォント・大きさの欄での Enter・Esc・Tab。
pub(super) fn combo_key(h: HWND, vk: VIRTUAL_KEY) -> bool {
    if !matches!(vk, VK_RETURN | VK_ESCAPE | VK_TAB) {
        return false;
    }
    let Some((id, text, grid, open)) = with(|a| {
        let id = if h == a.bar.font { IDC_FONT } else { IDC_SIZE };
        let c = if id == IDC_FONT {
            a.bar.font
        } else {
            a.bar.size
        };
        let open = unsafe { SendMessageW(c, CB_GETDROPPEDSTATE, None, None) }.0 != 0;
        (id, window_text(c), a.grid, open)
    }) else {
        return false;
    };
    if open {
        return false;
    }
    unsafe {
        let _ = SetFocus(Some(grid));
    }
    if vk == VK_RETURN {
        put_font(id, &text);
    } else {
        with(|a| {
            a.bar.state.size.clear();
            a.bar_later();
        });
    }
    true
}

/// ツールバーの操作なら `true`。
pub(super) fn command(id: u16) -> bool {
    match id {
        ID_FILL_LAST | ID_COLOR_LAST | ID_LINE_LAST => {
            let c = with(|a| match id {
                ID_FILL_LAST => a.bar.fill,
                ID_COLOR_LAST => a.bar.color,
                _ => a.bar.line,
            });
            if let Some(c) = c {
                put_color(id, Some(c).filter(|c| *c != NO_COLOR));
            }
        }
        ID_LEFT => put_align(HAlign::Left),
        ID_CENTER => put_align(HAlign::Center),
        ID_RIGHT => put_align(HAlign::Right),
        ID_DEC_UP | ID_DEC_DOWN => put_decimals(id == ID_DEC_UP),
        id if (ID_ZOOM_TO..ID_ZOOM_TO + ZOOMS.len() as u16).contains(&id) => {
            let z = f32::from(ZOOMS[usize::from(id - ID_ZOOM_TO)]);
            with(|a| {
                let to = a.config.sheet.font_size * z / 100.0;
                a.zoom(Some(to - a.painter.size_pt()));
            });
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::decimals;

    #[test]
    fn changes_decimal_places() {
        for (code, up, down) in [
            ("0", "0.0", "0"),
            ("0.00", "0.000", "0.0"),
            ("0.0", "0.00", "0"),
            ("#,##0", "#,##0.0", "#,##0"),
            ("0%", "0.0%", "0%"),
            ("0.00E+00", "0.000E+00", "0.0E+00"),
            (
                "\"¥\"#,##0;[Red]-#,##0",
                "\"¥\"#,##0.0;[Red]-#,##0.0",
                "\"¥\"#,##0;[Red]-#,##0",
            ),
            ("0\"0.\"", "0.0\"0.\"", "0\"0.\""),
            ("yyyy/m/d", "yyyy/m/d", "yyyy/m/d"),
            ("@", "@", "@"),
        ] {
            assert_eq!(decimals(code, true), up);
            assert_eq!(decimals(code, false), down);
        }
    }
}

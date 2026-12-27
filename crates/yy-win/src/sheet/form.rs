//! 設定のダイアログを、項目の並びから作る。
//!
//! 項目は上から順に、左に名前・右に入力の欄を置く。縦に入りきらなければ列を分ける。値が正しくなければ
//! 知らせて、開いたままにする。

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    COLOR_GRAYTEXT, COLOR_WINDOW, CreateSolidBrush, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DeleteObject, DrawFocusRect, DrawTextW, FillRect, FrameRect, GetSysColorBrush, HGDIOBJ,
    InvalidateRect, SetBkMode, TRANSPARENT,
};
use windows::Win32::UI::Controls::{
    BST_CHECKED, CheckDlgButton, DRAWITEMSTRUCT, EM_SETSEL, IsDlgButtonChecked, ODS_FOCUS,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;

use yy_sheet::style::Rgb;

use super::filter::{add_string, message, run, send, state};
use crate::goto::{CLASS_BUTTON, CLASS_EDIT, CLASS_STATIC, Template};

const CLASS_LIST: u16 = 0x0083;
const CLASS_COMBO: u16 = 0x0085;
/// 項目の番号の始め（ラベルは `LABEL` から）
const FIRST: u16 = 100;
const LABEL: u16 = 1000;
const BUTTON: u16 = 2000;
const IDOK_: u16 = 1;
const IDCANCEL_: u16 = 2;
/// 名前の欄の幅・列の幅・列の高さ（ダイアログ単位）
const NAME_W: i16 = 88;
const COL_W: i16 = 262;
const MAX_H: i16 = 262;

#[derive(Clone)]
enum Kind {
    /// 説明の文（行の数）
    Note(i16),
    Text(String),
    Secret,
    /// 複数行の文字（行の数）
    Lines(String, i16),
    Check(bool),
    Choice(Vec<String>, usize),
    /// 選ぶことも書くこともできる欄
    Combo(Vec<String>, String),
    /// 色（`None` の名前があれば、色なしも選べる）
    Color(Option<Rgb>, Option<String>),
    /// 一覧（選んだもの・行の数・複数選べる）
    List(Vec<(String, bool)>, i16, bool),
}

/// ダイアログ。項目を足す関数は、値を取り出すときの番号を返す。
pub(super) struct Form {
    title: String,
    items: Vec<(String, Kind)>,
    buttons: Vec<String>,
    ok: String,
    only_close: bool,
    /// 始めに選ぶ欄
    focus: Option<usize>,
}

/// 入れられた値。
#[derive(Clone, Debug, PartialEq)]
enum Value {
    None,
    Text(String),
    On(bool),
    Pick(Vec<usize>),
    Color(Option<Rgb>),
}

#[derive(Clone, Debug, Default)]
pub(super) struct Answers {
    values: Vec<Value>,
    /// 押したボタン（OK は `None`）
    pub(super) button: Option<usize>,
}

impl Answers {
    pub(super) fn text(&self, i: usize) -> &str {
        match &self.values[i] {
            Value::Text(t) => t,
            _ => "",
        }
    }

    pub(super) fn on(&self, i: usize) -> bool {
        self.values[i] == Value::On(true)
    }

    /// 選んだもの（なければ 0）。
    pub(super) fn pick(&self, i: usize) -> usize {
        self.picks(i).first().copied().unwrap_or(0)
    }

    pub(super) fn picks(&self, i: usize) -> &[usize] {
        match &self.values[i] {
            Value::Pick(p) => p,
            _ => &[],
        }
    }

    pub(super) fn color(&self, i: usize) -> Option<Rgb> {
        match self.values[i] {
            Value::Color(c) => c,
            _ => None,
        }
    }

    /// 数（書かれていなければ `None`、数でなければエラー）。
    pub(super) fn number(&self, i: usize, name: &str) -> Result<Option<f64>, String> {
        let t = self.text(i).trim();
        if t.is_empty() {
            return Ok(None);
        }
        match yy_numfmt::parse_input(t, yy_numfmt::DateSystem::D1900) {
            yy_numfmt::Parsed::Number(v, _) if v.is_finite() => Ok(Some(v)),
            _ => Err(format!("{name}には数を入れてください。")),
        }
    }
}

type Check<'a> = &'a dyn Fn(&Answers) -> Result<(), String>;

struct State<'a> {
    form: &'a Form,
    check: Check<'a>,
    /// 項目ごとの、選んでいる色
    colors: Vec<Option<Rgb>>,
    result: Option<Answers>,
}

impl Form {
    pub(super) fn new(title: &str) -> Form {
        Form {
            title: title.to_owned(),
            items: Vec::new(),
            buttons: Vec::new(),
            ok: "OK".into(),
            only_close: false,
            focus: None,
        }
    }

    fn add(&mut self, name: &str, k: Kind) -> usize {
        self.items.push((name.to_owned(), k));
        self.items.len() - 1
    }

    /// 説明の文。
    pub(super) fn note(&mut self, text: &str, lines: i16) {
        self.add(text, Kind::Note(lines));
    }

    pub(super) fn text(&mut self, name: &str, now: &str) -> usize {
        self.add(name, Kind::Text(now.to_owned()))
    }

    pub(super) fn secret(&mut self, name: &str) -> usize {
        self.add(name, Kind::Secret)
    }

    pub(super) fn lines(&mut self, name: &str, now: &str, lines: i16) -> usize {
        self.add(name, Kind::Lines(now.to_owned(), lines))
    }

    pub(super) fn check(&mut self, name: &str, on: bool) -> usize {
        self.add(name, Kind::Check(on))
    }

    pub(super) fn choice<T: AsRef<str>>(&mut self, name: &str, all: &[T], now: usize) -> usize {
        let all = all.iter().map(|t| t.as_ref().to_owned()).collect();
        self.add(name, Kind::Choice(all, now))
    }

    pub(super) fn combo<T: AsRef<str>>(&mut self, name: &str, all: &[T], now: &str) -> usize {
        let all = all.iter().map(|t| t.as_ref().to_owned()).collect();
        self.add(name, Kind::Combo(all, now.to_owned()))
    }

    /// 色を選ぶ欄。`none` は、色なしの名前（選べなければ `None`）。
    pub(super) fn color(&mut self, name: &str, now: Option<Rgb>, none: Option<&str>) -> usize {
        self.add(name, Kind::Color(now, none.map(str::to_owned)))
    }

    /// 1 つを選ぶ一覧。
    pub(super) fn list<T: AsRef<str>>(
        &mut self,
        name: &str,
        all: &[T],
        now: usize,
        lines: i16,
    ) -> usize {
        let all = all.iter().enumerate();
        let all = all
            .map(|(i, t)| (t.as_ref().to_owned(), i == now))
            .collect();
        self.add(name, Kind::List(all, lines, false))
    }

    /// いくつでも選べる一覧（クリックで付け外しする）。
    pub(super) fn checks(&mut self, name: &str, all: Vec<(String, bool)>, lines: i16) -> usize {
        self.add(name, Kind::List(all, lines, true))
    }

    /// OK・キャンセルの左に置くボタン（押すと、確かめずに閉じる）。
    pub(super) fn button(&mut self, name: &str) -> usize {
        self.buttons.push(name.to_owned());
        self.buttons.len() - 1
    }

    pub(super) fn ok(&mut self, name: &str) {
        self.ok = name.to_owned();
    }

    /// 「OK」「キャンセル」の代わりに「閉じる」だけを出す。
    pub(super) fn only_close(&mut self) {
        self.ok("閉じる");
        self.only_close = true;
    }

    pub(super) fn focus(&mut self, item: usize) {
        self.focus = Some(item);
    }

    /// 出す。取り消したら `None`。
    pub(super) fn show(&self, owner: HWND, check: Check<'_>) -> Option<Answers> {
        let mut st = State {
            form: self,
            check,
            colors: self
                .items
                .iter()
                .map(|(_, k)| match k {
                    Kind::Color(c, _) => *c,
                    _ => None,
                })
                .collect(),
            result: None,
        };
        run(&self.template(), owner, &mut st, Some(form_proc));
        st.result
    }

    fn template(&self) -> Template {
        let height = |k: &Kind| match k {
            Kind::Note(n) => n * 9 + 5,
            Kind::Lines(_, n) | Kind::List(_, n, _) => n * 9 + 8,
            _ => 17,
        };
        // 置く場所（列・上）
        let (mut col, mut y, mut bottom) = (0, 7, 0);
        let mut at = Vec::new();
        for (_, k) in &self.items {
            let h = height(k);
            if y > 7 && y + h > MAX_H {
                col += 1;
                y = 7;
            }
            at.push((7 + col * COL_W, y));
            y += h;
            bottom = bottom.max(y);
        }
        let extra: Vec<i16> = self.buttons.iter().map(|b| button_width(b)).collect();
        let need = extra.iter().map(|w| w + 4).sum::<i16>() + 2 * 58 + 14;
        let width = ((col + 1) * COL_W + 4).max(need);
        let mut t = Template::dialog(&self.title, width, bottom + 24);
        // ボタンが多くて広いときは、1 列の欄も広げる
        let full = if col == 0 { width - 14 } else { COL_W - 10 };
        let border = (WS_BORDER | WS_TABSTOP).0;
        for (i, ((name, k), (x, y))) in self.items.iter().zip(at).enumerate() {
            let id = FIRST + i as u16;
            let mut label = |x: i16, y: i16, w: i16, h: i16| {
                t.item(0, x, y, w, h, LABEL + i as u16, CLASS_STATIC, name);
            };
            let h = height(k);
            // 名前がなければ、欄を幅いっぱいに置く
            let (cx, cw) = if name.is_empty() {
                (x, full)
            } else {
                (x + NAME_W, full - NAME_W)
            };
            match k {
                Kind::Note(_) => label(x, y, full, h - 3),
                Kind::Check(_) => {
                    let style = WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32;
                    t.item(style, x, y + 1, full, 12, id, CLASS_BUTTON, name);
                }
                Kind::Text(_) | Kind::Secret => {
                    label(x, y + 2, NAME_W - 3, 10);
                    let secret = if matches!(k, Kind::Secret) {
                        ES_PASSWORD
                    } else {
                        0
                    };
                    let style = border | (ES_AUTOHSCROLL | secret) as u32;
                    t.item(style, cx, y, cw, 13, id, CLASS_EDIT, "");
                }
                Kind::Color(..) => {
                    label(x, y + 2, NAME_W - 3, 10);
                    let style = WS_TABSTOP.0 | BS_OWNERDRAW as u32;
                    t.item(style, cx, y, cw.min(110), 13, id, CLASS_BUTTON, name);
                }
                Kind::Lines(..) => {
                    label(x, y + 2, NAME_W - 3, 20);
                    let style = border
                        | WS_VSCROLL.0
                        | (ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL) as u32;
                    t.item(style, cx, y, cw, h - 4, id, CLASS_EDIT, "");
                }
                Kind::Choice(..) | Kind::Combo(..) => {
                    label(x, y + 2, NAME_W - 3, 10);
                    let kind = if matches!(k, Kind::Choice(..)) {
                        CBS_DROPDOWNLIST
                    } else {
                        CBS_DROPDOWN | CBS_AUTOHSCROLL
                    };
                    let style = (WS_TABSTOP | WS_VSCROLL).0 | kind as u32;
                    t.item(style, cx, y, cw, 160, id, CLASS_COMBO, "");
                }
                Kind::List(_, _, many) => {
                    label(x, y + 2, NAME_W - 3, 20);
                    let many = if *many { LBS_MULTIPLESEL } else { 0 };
                    let style =
                        border | WS_VSCROLL.0 | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT | many) as u32;
                    t.item(style, cx, y, cw, h - 4, id, CLASS_LIST, "");
                }
            }
        }
        let y = bottom + 4;
        let mut x = 7;
        for (i, (b, w)) in self.buttons.iter().zip(extra).enumerate() {
            let style = WS_TABSTOP.0 | BS_PUSHBUTTON as u32;
            t.item(style, x, y, w, 14, BUTTON + i as u16, CLASS_BUTTON, b);
            x += w + 4;
        }
        let style = WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32;
        // 続けて変える画面には、取り消しがない（Esc で閉じる）
        if self.only_close {
            t.item(style, width - 61, y, 54, 14, IDOK_, CLASS_BUTTON, &self.ok);
            return t;
        }
        t.item(style, width - 119, y, 54, 14, IDOK_, CLASS_BUTTON, &self.ok);
        let style = WS_TABSTOP.0 | BS_PUSHBUTTON as u32;
        t.item(
            style,
            width - 61,
            y,
            54,
            14,
            IDCANCEL_,
            CLASS_BUTTON,
            "キャンセル",
        );
        t
    }

    fn fill(&self, hwnd: HWND) {
        for (i, (_, k)) in self.items.iter().enumerate() {
            let id = FIRST + i as u16;
            let set = |t: &str| unsafe {
                let t = super::to_entry(t);
                let _ = SetDlgItemTextW(hwnd, i32::from(id), &HSTRING::from(t));
            };
            match k {
                Kind::Note(_) | Kind::Secret | Kind::Color(..) => {}
                Kind::Text(t) | Kind::Lines(t, _) => set(t),
                Kind::Check(on) => {
                    if *on {
                        let _ = unsafe { CheckDlgButton(hwnd, i32::from(id), BST_CHECKED) };
                    }
                }
                Kind::Choice(all, now) => {
                    for t in all {
                        add_string(hwnd, id, CB_ADDSTRING, t);
                    }
                    send(hwnd, id, CB_SETCURSEL, *now, 0);
                }
                Kind::Combo(all, now) => {
                    for t in all {
                        add_string(hwnd, id, CB_ADDSTRING, t);
                    }
                    set(now);
                }
                Kind::List(all, _, many) => {
                    for (n, (t, on)) in all.iter().enumerate() {
                        add_string(hwnd, id, LB_ADDSTRING, t);
                        if *on && *many {
                            send(hwnd, id, LB_SETSEL, 1, n as isize);
                        } else if *on {
                            send(hwnd, id, LB_SETCURSEL, n, 0);
                        }
                    }
                    if *many {
                        send(hwnd, id, LB_SETTOPINDEX, 0, 0);
                    }
                }
            }
        }
    }

    fn read(&self, hwnd: HWND, colors: &[Option<Rgb>]) -> Vec<Value> {
        let one = |(i, (_, k)): (usize, &(String, Kind))| {
            let id = FIRST + i as u16;
            match k {
                Kind::Note(_) => Value::None,
                Kind::Color(..) => Value::Color(colors[i]),
                Kind::Text(_) | Kind::Secret | Kind::Lines(..) | Kind::Combo(..) => {
                    let h = unsafe { GetDlgItem(Some(hwnd), i32::from(id)) };
                    Value::Text(h.map_or(String::new(), super::entry_text))
                }
                Kind::Check(_) => {
                    let on = unsafe { IsDlgButtonChecked(hwnd, i32::from(id)) };
                    Value::On(on == BST_CHECKED.0)
                }
                Kind::Choice(..) => {
                    let n = send(hwnd, id, CB_GETCURSEL, 0, 0);
                    Value::Pick(usize::try_from(n).into_iter().collect())
                }
                Kind::List(_, _, false) => {
                    let n = send(hwnd, id, LB_GETCURSEL, 0, 0);
                    Value::Pick(usize::try_from(n).into_iter().collect())
                }
                Kind::List(all, _, true) => {
                    let on = |n: &usize| send(hwnd, id, LB_GETSEL, *n, 0) > 0;
                    Value::Pick((0..all.len()).filter(on).collect())
                }
            }
        };
        self.items.iter().enumerate().map(one).collect()
    }
}

fn button_width(t: &str) -> i16 {
    let n: i16 = t.chars().map(|c| if c.is_ascii() { 4 } else { 8 }).sum();
    (n + 10).max(44)
}

extern "system" fn form_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    unsafe {
        match msg {
            WM_INITDIALOG => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, lparam.0);
                let st = state::<State<'_>>(hwnd);
                st.form.fill(hwnd);
                if let Some(i) = st.form.focus
                    && let Ok(h) = GetDlgItem(Some(hwnd), i32::from(FIRST) + i as i32)
                {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(h));
                    SendMessageW(h, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    return 0;
                }
                // 入れる所のないダイアログは、ほかのボタンではなく OK から始める
                if (st.form.items.iter()).all(|(_, k)| matches!(k, Kind::Note(_)))
                    && let Ok(h) = GetDlgItem(Some(hwnd), IDOK_ as i32)
                {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(h));
                    return 0;
                }
                1
            }
            WM_COMMAND if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != 0 => {
                let id = crate::loword(wparam.0) as u16;
                let note = crate::hiword(wparam.0);
                let st = state::<State<'_>>(hwnd);
                let item = id.checked_sub(FIRST).map(usize::from);
                let list = item.and_then(|i| st.form.items.get(i));
                let twice =
                    note == LBN_DBLCLK && matches!(list, Some((_, Kind::List(_, _, false))));
                if let (Some((_, Kind::Color(_, none))), Some(i)) = (list, item) {
                    if let Some(c) = choose(hwnd, id, st.colors[i], none.as_deref()) {
                        st.colors[i] = c;
                        if let Ok(h) = GetDlgItem(Some(hwnd), i32::from(id)) {
                            let _ = InvalidateRect(Some(h), None, true);
                        }
                    }
                    return 1;
                }
                let button = id.checked_sub(BUTTON).map(usize::from);
                let button = button.filter(|b| *b < st.form.buttons.len());
                if id == IDOK_ || twice || button.is_some() {
                    let a = Answers {
                        values: st.form.read(hwnd, &st.colors),
                        button,
                    };
                    if button.is_none()
                        && let Err(e) = (st.check)(&a)
                    {
                        message(hwnd, &e);
                        return 1;
                    }
                    st.result = Some(a);
                    let _ = EndDialog(hwnd, IDOK_ as isize);
                    return 1;
                }
                if id == IDCANCEL_ {
                    let _ = EndDialog(hwnd, IDCANCEL_ as isize);
                    return 1;
                }
                0
            }
            WM_DRAWITEM if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != 0 => {
                let d = &*(lparam.0 as *const DRAWITEMSTRUCT);
                let st = state::<State<'_>>(hwnd);
                let i = (d.CtlID as usize).wrapping_sub(usize::from(FIRST));
                if let Some((_, Kind::Color(_, none))) = st.form.items.get(i) {
                    draw_color(d, st.colors[i], none.as_deref().unwrap_or(""));
                    return 1;
                }
                0
            }
            _ => 0,
        }
    }
}

/// よく使う色。
const COLORS: [(&str, Rgb); 14] = [
    ("黒", 0),
    ("白", 0xFF_FFFF),
    ("灰色", 0x80_8080),
    ("薄い灰色", 0xD9_D9D9),
    ("濃い赤", 0xC0_0000),
    ("赤", 0xFF_0000),
    ("オレンジ", 0xFF_C000),
    ("黄", 0xFF_FF00),
    ("黄緑", 0x92_D050),
    ("緑", 0x00_B050),
    ("水色", 0x00_B0F0),
    ("青", 0x00_70C0),
    ("紺", 0x00_2060),
    ("紫", 0x70_30A0),
];

/// 色をメニューから選ぶ（やめたら `None`）。
fn choose(hwnd: HWND, id: u16, now: Option<Rgb>, none: Option<&str>) -> Option<Option<Rgb>> {
    unsafe {
        let m = CreatePopupMenu().ok()?;
        let add = |i: usize, t: &str, on: bool| {
            let flag = if on {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            let _ = AppendMenuW(m, flag, i, &HSTRING::from(t));
        };
        if let Some(t) = none {
            add(1, t, now.is_none());
        }
        for (i, (t, c)) in COLORS.iter().enumerate() {
            add(i + 10, t, now == Some(*c));
        }
        add(2, "その他の色...", false);
        let mut r = RECT::default();
        if let Ok(h) = GetDlgItem(Some(hwnd), i32::from(id)) {
            let _ = GetWindowRect(h, &mut r);
        }
        let n = TrackPopupMenu(m, TPM_RETURNCMD, r.left, r.bottom, Some(0), hwnd, None);
        let _ = DestroyMenu(m);
        match n.0 {
            0 => None,
            1 => Some(None),
            2 => super::format::pick_color(hwnd, now.unwrap_or(0)).map(Some),
            i => COLORS.get(i as usize - 10).map(|c| Some(c.1)),
        }
    }
}

/// 色の欄（色の見本と、名前か番号）を描く。
fn draw_color(d: &DRAWITEMSTRUCT, c: Option<Rgb>, none: &str) {
    unsafe {
        let mut r = d.rcItem;
        FillRect(d.hDC, &r, GetSysColorBrush(COLOR_WINDOW));
        FrameRect(d.hDC, &r, GetSysColorBrush(COLOR_GRAYTEXT));
        if d.itemState.0 & ODS_FOCUS.0 != 0 {
            let f = RECT {
                left: r.left + 2,
                top: r.top + 2,
                right: r.right - 2,
                bottom: r.bottom - 2,
            };
            let _ = DrawFocusRect(d.hDC, &f);
        }
        let h = r.bottom - r.top;
        if let Some(c) = c {
            let b = CreateSolidBrush(super::format::colorref(c));
            let s = RECT {
                left: r.left + 5,
                top: r.top + 5,
                right: r.left + 5 + h * 2,
                bottom: r.bottom - 5,
            };
            FillRect(d.hDC, &s, b);
            FrameRect(d.hDC, &s, GetSysColorBrush(COLOR_GRAYTEXT));
            let _ = DeleteObject(HGDIOBJ(b.0));
            r.left += h * 2 + 5;
        }
        let t = match c {
            None => none.to_owned(),
            Some(c) => match COLORS.iter().find(|x| x.1 == c) {
                Some(x) => x.0.to_owned(),
                None => format!("#{c:06X}"),
            },
        };
        r.left += 6;
        SetBkMode(d.hDC, TRANSPARENT);
        let mut w: Vec<u16> = t.encode_utf16().collect();
        DrawTextW(
            d.hDC,
            &mut w,
            &mut r,
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }
}

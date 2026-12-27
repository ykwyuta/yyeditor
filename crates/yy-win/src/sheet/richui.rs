//! セルの中の文字の一部だけの書式。
//!
//! 書式を付ける（または、付いている）ときだけ、入力の欄をリッチエディットに替える。確定するときに、
//! 文字ごとの書式を読み取ってセルに入れる。

use std::collections::HashMap;

use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::UI::Controls::RichEdit::*;
use yy_sheet::rich::Rich;
use yy_sheet::ruby::{Align, Kind, Ruby};
use yy_sheet::style::{Script, Style, Underline};

use super::*;

/// ふりがなの表示・配置・字の種類
pub(super) const ID_RUBY: u16 = 880;
pub(super) const RUBY_LAST: u16 = ID_RUBY + 7;
pub(super) const RUBY: [(u16, &str); 10] = [
    (ID_RUBY, "ふりがなの表示(&S)"),
    (0, ""),
    (ID_RUBY + 1, "左揃え(&L)"),
    (ID_RUBY + 2, "中央揃え(&C)"),
    (ID_RUBY + 3, "均等割り付け(&D)"),
    (ID_RUBY + 4, "続けて並べる(&N)"),
    (0, ""),
    (ID_RUBY + 5, "ひらがな(&H)"),
    (ID_RUBY + 6, "全角カタカナ(&K)"),
    (ID_RUBY + 7, "半角カタカナ(&F)"),
];

/// ふりがなのメニュー。
pub(super) fn ruby_command(id: u16) -> bool {
    if !(ID_RUBY..=RUBY_LAST).contains(&id) {
        return false;
    }
    with(|a| {
        a.end_edit(true);
        let rects = match super::format::selection_rects(a) {
            Ok(r) => r,
            Err(e) => {
                info_box(a.frame, &e);
                return;
            }
        };
        let s = a.sheet();
        let inside = |r: u64, c: u32| {
            (rects.iter())
                .any(|a| (a.top..=a.bottom).contains(&r) && (a.left..=a.right).contains(&c))
        };
        let list: Vec<_> = (s.rubies.iter())
            .filter(|((r, c), _)| inside(*r, *c))
            .map(|(at, x)| (*at, x.clone()))
            .collect();
        if list.is_empty() {
            set_status("選んだセルには、ふりがながありません");
            return;
        }
        let show = !list.iter().all(|(_, x)| x.look.show);
        let change = |x: &Ruby| {
            let mut x = x.clone();
            match id - ID_RUBY {
                0 => x.look.show = show,
                1 => x.look.align = Align::Left,
                2 => x.look.align = Align::Center,
                3 => x.look.align = Align::Spread,
                4 => x.look.align = Align::Free,
                5 => x.kind = Kind::Hiragana,
                6 => x.kind = Kind::Katakana,
                _ => x.kind = Kind::Half,
            }
            Arc::new(x)
        };
        // 同じふりがなは、直した後も 1 つにする
        let mut made: HashMap<*const Ruby, Arc<Ruby>> = HashMap::new();
        let sheet = a.sheet;
        let _ = a.doc.edit(|b, _| {
            let all = Arc::make_mut(&mut b.sheets[sheet].rubies);
            for (at, x) in &list {
                let new = made.entry(Arc::as_ptr(x)).or_insert_with(|| change(x));
                all.insert(*at, new.clone());
            }
            Ok(())
        });
        if id == ID_RUBY && show {
            // 高さを決めていない行は、ふりがなの分だけ高くする
            let s = a.sheet();
            let rows = a.selected_rows().into_iter().filter(|r| {
                let at = s.source_row(*r);
                !s.row_heights.contains_key(&at) && !s.row_hidden(at)
            });
            let rows: Vec<u64> = rows.collect();
            if rows.len() <= 1000 {
                a.set_row_lines(&rows, |a, r| a.fit_lines(r));
            }
        }
        a.after_edit();
    });
    true
}

impl App {
    /// メニューの印（今のセルのふりがな）。
    pub(super) fn ruby_marks(&self) -> [(u16, bool); 8] {
        let s = self.sheet();
        let x = s.rubies.get(&(s.source_row(self.cur.0), self.cur.1));
        let on = |i: u16, f: fn(&Ruby) -> bool| (ID_RUBY + i, x.is_some_and(|x| f(x)));
        [
            on(0, |x| x.look.show),
            on(1, |x| x.look.align == Align::Left),
            on(2, |x| x.look.align == Align::Center),
            on(3, |x| x.look.align == Align::Spread),
            on(4, |x| x.look.align == Align::Free),
            on(5, |x| x.kind == Kind::Hiragana),
            on(6, |x| x.kind == Kind::Katakana),
            on(7, |x| x.kind == Kind::Half),
        ]
    }
}

type Runs = Vec<(u32, Option<Style>)>;

/// 書式を読み取る文字数の上限（Excel のセルの上限）。
const MAX_TEXT: usize = 32_767;
/// 下線の種類（`CFU_UNDERLINE`・`CFU_UNDERLINEDOUBLE`）
const SINGLE: u8 = 1;
const DOUBLE: u8 = 3;

/// リッチエディットを作れるようにする。
fn load() -> bool {
    use std::sync::OnceLock;
    static LOADED: OnceLock<bool> = OnceLock::new();
    *LOADED.get_or_init(|| unsafe { LoadLibraryW(w!("Msftedit.dll")).is_ok() })
}

fn send(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    unsafe { SendMessageW(h, msg, Some(WPARAM(w)), Some(LPARAM(l))).0 }
}

fn char_format() -> CHARFORMAT2W {
    let mut f = CHARFORMAT2W::default();
    f.Base.cbSize = std::mem::size_of::<CHARFORMAT2W>() as u32;
    f
}

/// 書式を、リッチエディットの形にする（書いてある項目だけ）。
fn to_format(st: &Style) -> CHARFORMAT2W {
    let mut f = char_format();
    let b = &mut f.Base;
    let flag = |b: &mut CHARFORMATW, v: Option<bool>, m: CFM_MASK, e: CFE_EFFECTS| {
        if let Some(on) = v {
            b.dwMask |= m;
            if on {
                b.dwEffects |= e;
            }
        }
    };
    flag(b, st.bold, CFM_BOLD, CFE_BOLD);
    flag(b, st.italic, CFM_ITALIC, CFE_ITALIC);
    flag(b, st.more.strike, CFM_STRIKEOUT, CFE_STRIKEOUT);
    if let Some(u) = st.more.underline {
        b.dwMask |= CFM_UNDERLINE | CFM_UNDERLINETYPE;
        if u != Underline::None {
            b.dwEffects |= CFE_UNDERLINE;
        }
        f.bUnderlineType = match u {
            Underline::Double | Underline::DoubleLow => DOUBLE,
            _ => SINGLE,
        };
    }
    let b = &mut f.Base;
    if let Some(c) = st.color {
        b.dwMask |= CFM_COLOR;
        // 標準の色は黒
        b.crTextColor = format::colorref(if c == yy_sheet::style::NO_COLOR { 0 } else { c });
    }
    if let Some(z) = st.more.size.filter(|z| *z > 0.0) {
        b.dwMask |= CFM_SIZE;
        b.yHeight = (z * 20.0).round() as i32;
    }
    if let Some(s) = st.more.script {
        b.dwMask |= CFM_SUBSCRIPT | CFM_SUPERSCRIPT;
        b.dwEffects |= match s {
            Script::Super => CFE_SUPERSCRIPT,
            Script::Sub => CFE_SUBSCRIPT,
            Script::Base => CFE_EFFECTS(0),
        };
    }
    if let Some(n) = st.more.font.as_deref().filter(|n| !n.is_empty()) {
        b.dwMask |= CFM_FACE | CFM_CHARSET;
        b.bCharSet = windows::Win32::Graphics::Gdi::DEFAULT_CHARSET;
        for (d, s) in b.szFaceName.iter_mut().take(31).zip(n.encode_utf16()) {
            *d = s;
        }
    }
    f
}

/// リッチエディットの書式を、すべての項目を書いた書式にする。
fn from_format(f: &CHARFORMAT2W) -> Style {
    let b = &f.Base;
    let on = |e: CFE_EFFECTS| Some(b.dwEffects.0 & e.0 != 0);
    let end = b.szFaceName.iter().position(|c| *c == 0).unwrap_or(32);
    let c = b.crTextColor.0;
    let color = ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF);
    let auto = b.dwEffects.0 & CFE_AUTOCOLOR.0 != 0;
    Style {
        bold: on(CFE_BOLD),
        italic: on(CFE_ITALIC),
        color: (!auto && color != 0).then_some(color),
        more: yy_sheet::style::More {
            strike: on(CFE_STRIKEOUT),
            underline: Some(match on(CFE_UNDERLINE) {
                Some(true) if f.bUnderlineType == DOUBLE => Underline::Double,
                Some(true) => Underline::Single,
                _ => Underline::None,
            }),
            script: Some(match (on(CFE_SUPERSCRIPT), on(CFE_SUBSCRIPT)) {
                (Some(true), _) => Script::Super,
                (_, Some(true)) => Script::Sub,
                _ => Script::Base,
            }),
            size: Some(b.yHeight as f32 / 20.0),
            font: Some(String::from_utf16_lossy(&b.szFaceName[..end]).into()),
            ..Default::default()
        },
        ..Style::default()
    }
}

fn select(h: HWND, a: i32, b: i32) {
    let r = CHARRANGE { cpMin: a, cpMax: b };
    send(h, EM_EXSETSEL, 0, &r as *const CHARRANGE as isize);
}

fn put(h: HWND, st: &Style) {
    let f = to_format(st);
    let scope = SCF_SELECTION as usize;
    send(h, EM_SETCHARFORMAT, scope, &f as *const _ as isize);
}

/// 選んでいる範囲の書式と、範囲の中で同じか。
fn get(h: HWND) -> (CHARFORMAT2W, bool) {
    let mut f = char_format();
    let scope = SCF_SELECTION as usize;
    send(h, EM_GETCHARFORMAT, scope, &mut f as *mut _ as isize);
    let all = CFM_BOLD
        | CFM_ITALIC
        | CFM_STRIKEOUT
        | CFM_UNDERLINE
        | CFM_UNDERLINETYPE
        | CFM_COLOR
        | CFM_SIZE
        | CFM_SUBSCRIPT
        | CFM_FACE;
    (f, f.Base.dwMask.0 & all.0 == all.0)
}

/// `a..b` の書式を、同じ所ごとに分けて集める。
fn collect(h: HWND, a: i32, b: i32, out: &mut Vec<(i32, Style)>) {
    select(h, a, b);
    let (f, same) = get(h);
    if same || b - a <= 1 {
        let st = from_format(&f);
        if out.last().is_none_or(|l| l.1 != st) {
            out.push((a, st));
        }
        return;
    }
    let m = a + (b - a) / 2;
    collect(h, a, m, out);
    collect(h, m, b, out);
}

/// 欄の文字ごとの書式。`base`（セルの書式）と同じ所は `None`。
pub(super) fn read_runs(h: HWND, base: &Style) -> Runs {
    let n = entry_text(h).encode_utf16().count().min(MAX_TEXT) as i32;
    if n == 0 {
        return Vec::new();
    }
    send(h, WM_SETREDRAW, 0, 0);
    let mut list = Vec::new();
    collect(h, 0, n, &mut list);
    send(h, WM_SETREDRAW, 1, 0);
    list.into_iter()
        .map(|(at, st)| (at as u32, (st != *base).then_some(st)))
        .collect()
}

/// 変えた文字の並びに合わせて、文字ごとの書式を動かす（前と後ろの同じ文字を対応させる）。
pub(super) fn follow(old: &Rich, new: &str) -> Option<Rich> {
    let a: Vec<u16> = old.text.encode_utf16().collect();
    let b: Vec<u16> = new.encode_utf16().collect();
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let most = a.len().min(b.len()) - head;
    let back = a.iter().rev().zip(b.iter().rev()).take(most);
    let tail = back.take_while(|(x, y)| x == y).count();
    let (cut, moved) = (a.len() - tail, b.len() - tail);
    let mut runs: Runs = Vec::new();
    let mut last = None;
    for (at, st) in &old.runs {
        let at = *at as usize;
        if at <= head {
            runs.push((at as u32, st.clone()));
        } else if at >= cut {
            break;
        }
        last = Some(st);
    }
    // 入れた文字は、直前の文字の書式を引き継ぐ。後ろは元の書式に戻す
    let after = old.runs.iter().rev().find(|r| r.0 as usize <= cut);
    if tail > 0
        && let (Some(r), true) = (after, last.is_some())
    {
        runs.push((moved as u32, r.1.clone()));
    }
    for (at, st) in &old.runs {
        if *at as usize > cut && tail > 0 {
            runs.push((*at - cut as u32 + moved as u32, st.clone()));
        }
    }
    runs.retain(|r| (r.0 as usize) < b.len());
    Rich::new(new, runs)
}

impl App {
    /// セルの文字の書式（すべての項目を書いたもの）。
    fn base_style(&self, row: u64, col: u32) -> Style {
        let st = self.sheet().style_at(row, col);
        let (font, size, bold, italic) = self.cell_font(row, col);
        let font = if font.is_empty() {
            "Yu Gothic UI".to_owned()
        } else {
            font
        };
        let c = st.color_rgb().filter(|c| *c != 0);
        Style {
            bold: Some(bold),
            italic: Some(italic),
            color: c,
            more: yy_sheet::style::More {
                font: Some(font.into()),
                size: Some((size * 20.0).round() / 20.0),
                underline: Some(match st.more.underline {
                    None | Some(Underline::None) => Underline::None,
                    Some(Underline::Double | Underline::DoubleLow) => Underline::Double,
                    _ => Underline::Single,
                }),
                strike: Some(st.more.strike.unwrap_or(false)),
                script: Some(st.more.script.unwrap_or(Script::Base)),
                ..Default::default()
            },
            ..Style::default()
        }
    }

    /// 編集を始めるとき、セルに文字ごとの書式があれば、欄をリッチエディットにする。
    pub(super) fn rich_open(&mut self) {
        let Some(ed) = &self.editor else { return };
        let (r, c) = ed.cell;
        let s = self.sheet();
        let Some(rich) = s.rich.get(&(s.source_row(r), c)).cloned() else {
            return;
        };
        if s.formula_at(r, c).is_none() && *rich.text == *entry_text(ed.hwnd) {
            self.rich_swap(Some(&rich));
        }
    }

    /// 入力の欄をリッチエディットに替える。
    fn rich_swap(&mut self, rich: Option<&Rich>) -> bool {
        let Some(ed) = &self.editor else {
            return false;
        };
        if ed.rich.is_some() {
            return true;
        }
        let text = window_text(ed.hwnd);
        if is_formula(&text) || !load() {
            return false;
        }
        let (old, cell) = (ed.hwnd, ed.cell);
        let base = self.base_style(cell.0, cell.1);
        let zoom = (self.painter.size_pt() / 11.0 * 1000.0).round() as usize;
        unsafe {
            let (mut a, mut b) = (0u32, 0u32);
            SendMessageW(
                old,
                EM_GETSEL,
                Some(WPARAM(&mut a as *mut u32 as usize)),
                Some(LPARAM(&mut b as *mut u32 as isize)),
            );
            // リッチエディットは、改行を 1 文字と数える
            let units: Vec<u16> = text.encode_utf16().collect();
            let at = |p: u32| {
                let n = (p as usize).min(units.len());
                (n - units[..n].iter().filter(|c| **c == 13).count()) as i32
            };
            let (a, b) = (at(a), at(b));
            let mut rc = RECT::default();
            let _ = GetWindowRect(old, &mut rc);
            let mut p = [
                POINT {
                    x: rc.left,
                    y: rc.top,
                },
                POINT {
                    x: rc.right,
                    y: rc.bottom,
                },
            ];
            windows::Win32::Graphics::Gdi::MapWindowPoints(None, Some(self.grid), &mut p);
            let instance: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
            let style =
                (ES_AUTOHSCROLL | ES_AUTOVSCROLL | ES_MULTILINE) as u32 | ES_NOHIDESEL as u32;
            let Ok(h) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                MSFTEDIT_CLASS,
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_BORDER | WINDOW_STYLE(style),
                p[0].x,
                p[0].y,
                p[1].x - p[0].x,
                p[1].y - p[0].y,
                Some(self.grid),
                None,
                Some(instance),
                None,
            ) else {
                return false;
            };
            send(h, EM_EXLIMITTEXT, 0, MAX_TEXT as isize);
            // 言語ごとにフォントを替えない（読み取った書式が、付けたものと変わらないように）
            let opts = send(h, EM_GETLANGOPTIONS, 0, 0);
            let keep = !(IMF_AUTOFONT | IMF_AUTOFONTSIZEADJUST | IMF_DUALFONT) as isize;
            send(h, EM_SETLANGOPTIONS, 0, opts & keep);
            send(h, EM_SETZOOM, zoom, 1000);
            let all = to_format(&base);
            let every = SCF_ALL as usize;
            send(h, EM_SETCHARFORMAT, 0, &all as *const _ as isize);
            let _ = SetWindowTextW(h, &HSTRING::from(text.as_str()));
            send(h, EM_SETCHARFORMAT, every, &all as *const _ as isize);
            let n = units.len() as u32;
            for (i, (from, st)) in rich.iter().flat_map(|r| r.runs.iter()).enumerate() {
                let next = rich.and_then(|r| r.runs.get(i + 1)).map_or(n, |r| r.0);
                if let Some(st) = st {
                    select(h, *from as i32, next as i32);
                    put(h, st);
                }
            }
            select(h, a, b);
            send(h, EM_SETMODIFY, 0, 0);
            send(h, EM_SETEVENTMASK, 0, ENM_CHANGE as isize);
            if let Some(ed) = &mut self.editor {
                ed.hwnd = h;
                ed.rich = Some(Box::new(base));
            }
            let _ = SetFocus(Some(h));
            let _ = DestroyWindow(old);
        }
        true
    }

    /// 入力中なら、選んでいる文字に書式を付けて `true`。
    pub(super) fn rich_style(&mut self, st: &Style) -> bool {
        let only_text = Style {
            fill: None,
            align: None,
            num_fmt: None,
            ..st.clone()
        } == *st
            && st.border.iter().all(Option::is_none)
            && st.more.wrap.is_none();
        let font = st.bold.is_some()
            || st.italic.is_some()
            || st.color.is_some()
            || st.more != yy_sheet::style::More::default();
        if self.editor.is_none() || !only_text || !font {
            return false;
        }
        if !self.rich_swap(None) {
            return false;
        }
        let Some(ed) = &self.editor else {
            return false;
        };
        let mut st = st.clone();
        // 「標準のフォント」は、セルのフォントに戻す
        if st.more.font.as_deref() == Some("") {
            st.more.font = ed.rich.as_ref().and_then(|b| b.more.font.clone());
        }
        put(ed.hwnd, &st);
        unsafe {
            let _ = SetFocus(Some(ed.hwnd));
        }
        self.fit_editor();
        true
    }

    /// 入力中なら、選んでいる文字の書式。
    pub(super) fn rich_now(&self) -> Option<Style> {
        let ed = self.editor.as_ref()?;
        if ed.rich.is_none() {
            let (r, c) = ed.cell;
            return (!is_formula(&entry_text(ed.hwnd))).then(|| self.base_style(r, c));
        }
        let (f, _) = get(ed.hwnd);
        // 混ざっている項目は、付いていないとみなす（切り替えると付く）
        let mut st = from_format(&f);
        let mask = |m: CFM_MASK| f.Base.dwMask.0 & m.0 != 0;
        st.bold = st.bold.filter(|_| mask(CFM_BOLD));
        st.italic = st.italic.filter(|_| mask(CFM_ITALIC));
        st.more.strike = st.more.strike.filter(|_| mask(CFM_STRIKEOUT));
        st.more.underline = st.more.underline.filter(|_| mask(CFM_UNDERLINE));
        st.more.script = st.more.script.filter(|_| mask(CFM_SUBSCRIPT));
        Some(st)
    }

    /// 確定した文字に、文字ごとの書式を付ける（入力と 1 つの編集にまとめる）。
    pub(super) fn rich_commit(&mut self, (r, c): (u64, u32), runs: Runs) {
        let at = (self.sheet().source_row(r), c);
        let Ok(Value::Text(t)) = self.sheet().get(&self.ctx, r, c) else {
            return;
        };
        if self.sheet().formula_at(r, c).is_some() {
            return;
        }
        let new = Rich::new(&t, runs).map(Arc::new);
        if self.sheet().rich.get(&at) == new.as_ref() {
            return;
        }
        let sheet = self.sheet;
        let done = self.doc.edit(|b, _| {
            let list = Arc::make_mut(&mut b.sheets[sheet].rich);
            match new {
                Some(x) => list.insert(at, x),
                None => list.remove(&at),
            };
            Ok(())
        });
        if done.is_ok() {
            self.doc.join_last();
        }
        self.after_edit();
    }
}

/// リッチエディットでのキー。貼り付けは、書式のない文字にする。
pub(super) fn key(h: HWND, vk: VIRTUAL_KEY, shift: bool, ctrl: bool) -> bool {
    let rich = with(|a| {
        a.editor
            .as_ref()
            .is_some_and(|e| e.hwnd == h && e.rich.is_some())
    });
    if rich == Some(true) {
        let paste = ctrl && vk == VK_V || shift && !ctrl && vk == VK_INSERT;
        if paste {
            // CF_UNICODETEXT
            send(h, EM_PASTESPECIAL, 13, 0);
            return true;
        }
        // 配置や行間など、セルにない書式のショートカットは使わない
        if ctrl && matches!(vk, VK_E | VK_J | VK_L | VK_R | VK_1 | VK_2) {
            return true;
        }
    }
    let id = match (vk, shift) {
        (VK_B | VK_2, false) => ID_BOLD,
        (VK_I | VK_3, false) => ID_ITALIC,
        (VK_U | VK_4, false) => ID_UNDERLINE,
        (VK_5, false) => ID_STRIKE,
        _ => return false,
    };
    if ctrl {
        format::toggle(id);
    }
    ctrl
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bold() -> Option<Style> {
        Some(Style {
            bold: Some(true),
            ..Style::default()
        })
    }

    #[test]
    fn runs_follow_changed_text() {
        let old = Rich::new("abcdef", vec![(0, None), (2, bold()), (4, None)]).unwrap();
        let runs = |t: &str| follow(&old, t).map(|r| r.runs);
        assert_eq!(runs("abcdef"), Some(old.runs.clone()));
        assert_eq!(
            runs("XXabcdef"),
            Some(vec![(0, None), (4, bold()), (6, None)])
        );
        assert_eq!(
            runs("abcXdef"),
            Some(vec![(0, None), (2, bold()), (5, None)])
        );
        assert_eq!(runs("abc"), Some(vec![(0, None), (2, bold())]));
        assert_eq!(runs("zz"), None);
    }

    #[test]
    fn formats_go_both_ways() {
        let st = Style {
            bold: Some(true),
            italic: Some(false),
            color: Some(0x12_3456),
            more: yy_sheet::style::More {
                strike: Some(true),
                underline: Some(Underline::Double),
                script: Some(Script::Super),
                size: Some(10.5),
                font: Some("Arial".into()),
                ..Default::default()
            },
            ..Style::default()
        };
        assert_eq!(from_format(&to_format(&st)), st);
    }
}

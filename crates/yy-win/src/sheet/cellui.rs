//! セルに付くもの: 入力規則・メモとコメント・リンク・オートフィルターのボタン。

use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Shell::ShellExecuteW;
use yy_sheet::autofilter::{self, Filter};
use yy_sheet::extra::*;
use yy_sheet::formula::Formula;
use yy_sheet::query::{Cmp, Cond, Key, TextOp};
use yy_sheet::style::{NO_COLOR, Rect, Style, Underline};

use super::filter::{self, FilterChoice};
use super::form::Form;
use super::paint::{Range4, Tip};
use super::*;

pub(super) const ID_CHECK: u16 = 720;
pub(super) const ID_CHECK_CLEAR: u16 = 721;
pub(super) const ID_NOTE: u16 = 722;
pub(super) const ID_NOTE_DELETE: u16 = 723;
pub(super) const ID_NOTE_SHOW: u16 = 724;
pub(super) const ID_COMMENT: u16 = 725;
pub(super) const ID_COMMENT_DONE: u16 = 726;
pub(super) const ID_LINK: u16 = 727;
pub(super) const ID_LINK_OPEN: u16 = 728;
pub(super) const ID_LINK_DELETE: u16 = 729;
pub(super) const ID_AUTOFILTER: u16 = 730;
pub(super) const ID_BY_VALUE: u16 = 731;
pub(super) const ID_BY_FILL: u16 = 732;
pub(super) const ID_BY_COLOR: u16 = 733;
pub(super) const ID_BY_ICON: u16 = 734;
pub(super) const ID_PICK: u16 = 735;

const NOTE_BG: (u8, u8, u8) = (255, 255, 225);
const COMMENT_BG: (u8, u8, u8) = (255, 255, 255);
/// リンクの文字の色
const LINK_FG: u32 = 0x05_63C1;

type Outcome<T> = std::result::Result<T, String>;

/// 「挿入・削除」メニューの項目。
pub(super) const INSERT_MENU: [(u16, &str); 11] = [
    (ID_LINK, "リンク(&K)...\tCtrl+K"),
    (ID_LINK_OPEN, "リンク先を開く(&E)"),
    (ID_LINK_DELETE, "リンクを外す(&X)"),
    (0, ""),
    (ID_NOTE, "メモの挿入・編集(&N)...\tShift+F2"),
    (ID_NOTE_SHOW, "メモを常に表示・隠す(&S)"),
    (ID_COMMENT, "コメント・返信(&B)..."),
    (ID_COMMENT_DONE, "コメントを解決・再開(&V)"),
    (ID_NOTE_DELETE, "メモ・コメントを削除(&O)"),
    (0, ""),
    (ID_PICK, "リストから選ぶ(&J)\tAlt+↓"),
];

pub(super) const FILTER_MENU: [(u16, &str); 5] = [
    (ID_AUTOFILTER, "オートフィルターを付ける・外す(&F)"),
    (ID_BY_VALUE, "選んだセルの値で絞り込み(&V)"),
    (ID_BY_FILL, "選んだセルの塗りつぶしの色で絞り込み(&C)"),
    (ID_BY_COLOR, "選んだセルの文字の色で絞り込み(&T)"),
    (ID_BY_ICON, "選んだセルのアイコンで絞り込み(&I)"),
];

fn user() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}

/// 今の日時（`2024-01-02T03:04:05.00`）。
fn stamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetSystemTime() };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:02}",
        t.wYear,
        t.wMonth,
        t.wDay,
        t.wHour,
        t.wMinute,
        t.wSecond,
        t.wMilliseconds / 10
    )
}

/// コメントの時刻（協定世界時）を、この PC の時刻の表示にする。
pub(super) fn local_time(t: &str) -> String {
    use windows::Win32::Foundation::SYSTEMTIME;
    use windows::Win32::System::Time::SystemTimeToTzSpecificLocalTime;
    let n = |a: usize, b: usize| t.get(a..b)?.parse::<u16>().ok();
    let parts = || {
        Some(SYSTEMTIME {
            wYear: n(0, 4)?,
            wMonth: n(5, 7)?,
            wDay: n(8, 10)?,
            wHour: n(11, 13)?,
            wMinute: n(14, 16)?,
            ..SYSTEMTIME::default()
        })
    };
    let mut l = SYSTEMTIME::default();
    match parts() {
        Some(utc) if unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut l) }.is_ok() => {
            format!(
                "{}/{:02}/{:02} {}:{:02}",
                l.wYear, l.wMonth, l.wDay, l.wHour, l.wMinute
            )
        }
        _ => yy_sheet::extra::short_time(t),
    }
}

impl App {
    /// アクティブなセルの、絞り込みをしないときの位置。
    pub(super) fn cur_source(&self) -> (u64, u32) {
        (self.sheet().source_row(self.cur.0), self.cur.1)
    }

    /// 見えているセルの位置（DIP。左・上・右・下）。
    pub(super) fn cell_dip(&self, row: u64, col: u32) -> Option<(f32, f32, f32, f32)> {
        let r = self.rows.iter().find(|r| r.0 == row)?;
        let c = self.cols.iter().find(|c| c.0 == col)?;
        let (x, y) = (self.header_w + c.1, self.painter.row_h + r.1);
        let (mut w, mut h) = (c.2, r.2);
        if let Some(m) = self.merged(row, col) {
            w = self.cols_width(m.left, m.right + 1);
            h = self.rows_height(m.top, m.bottom + 1);
        }
        Some((x, y, x + w, y + h))
    }

    /// 位置（px）のセル（見出し・表の外は `None`）。
    fn cell_at(&self, x: i32, y: i32) -> Option<(u64, u32)> {
        let (r, c) = self.hit(x, y);
        let at = self.anchor_of((r?, c?));
        let b = self.cell_dip(at.0, at.1);
        let (x, y) = (self.painter.to_dip(x), self.painter.to_dip(y));
        b.filter(|b| x < b.2 && y < b.3).map(|_| at)
    }

    /// 入力規則のリストのボタン（DIP）。アクティブなセルの右の外に出す。
    pub(super) fn pick_button(&self) -> Option<(f32, f32, f32, f32)> {
        if self.sheet().extra.checks.is_empty() || self.editor.is_some() || self.chart_sheet() {
            return None;
        }
        let (r, c) = self.cur_source();
        let k = self.sheet().extra.check_at(r, c)?;
        if k.kind != CheckKind::List || !k.dropdown {
            return None;
        }
        let b = self.cell_dip(self.cur.0, self.cur.1)?;
        let w = self.painter.button_w();
        Some((b.2 + 1.0, (b.3 - w).max(b.1), b.2 + 1.0 + w, b.3))
    }

    /// 出しておくメモ・規則の説明。
    pub(super) fn tips(&self) -> Vec<Tip> {
        let s = self.sheet();
        let x = &s.extra;
        let mut out = Vec::new();
        if self.chart_sheet() || s.view.rows.is_some() {
            return out;
        }
        let note = |at: (u64, u32), n: &Note| -> Option<Tip> {
            let b = self.cell_dip(at.0, at.1)?;
            let mut tip = Tip {
                at: (b.2 + 14.0, (b.1 - 8.0).max(0.0)),
                from: Some((b.2, b.1)),
                text: n.shown_with(&local_time),
                fill: if n.posts.is_empty() {
                    NOTE_BG
                } else {
                    COMMENT_BG
                },
                ..Tip::default()
            };
            if let Some(p) = n.place.filter(|_| n.shown) {
                // 決めた位置に置く（セルからの列・行の差と、ピクセルのずれ）
                let z = self.scale();
                let px = |i: usize| p[i].1 as f32 * z;
                let col = |d: i32| at.1.saturating_add_signed(d);
                let row = |d: i32| at.0.saturating_add_signed(i64::from(d));
                let x0 = b.0 + self.cols_width(at.1, col(p[0].0)) + px(0);
                let y0 = b.1 + self.rows_height(at.0, row(p[1].0)) + px(1);
                let x1 = b.0 + self.cols_width(at.1, col(p[2].0)) + px(2);
                let y1 = b.1 + self.rows_height(at.0, row(p[3].0)) + px(3);
                tip.at = (x0, y0);
                tip.size = Some(((x1 - x0).max(20.0), (y1 - y0).max(12.0)));
            }
            Some(tip)
        };
        for (at, n) in x.notes.iter().filter(|(_, n)| n.shown) {
            out.extend(note(*at, n));
        }
        if self.editor.is_some() || self.drag.is_some() {
            return out;
        }
        if let Some(at) = self.hover {
            if let Some(n) = x.notes.get(&at).filter(|n| !n.shown) {
                out.extend(note(at, n));
            } else if let Some(l) = self.doc.book.link_of(&self.ctx, self.sheet, at)
                && let Some(b) = self.cell_dip(at.0, at.1)
            {
                let to = match (l.target.is_empty(), l.location.is_empty()) {
                    (false, false) => format!("{}#{}", l.target, l.location),
                    (true, _) => l.location.clone(),
                    _ => l.target.clone(),
                };
                let text = if l.tip.is_empty() {
                    format!("{to}\nクリックすると開きます")
                } else {
                    format!("{}\n{to}", l.tip)
                };
                out.push(Tip {
                    at: (b.0 + 8.0, b.3 + 4.0),
                    text,
                    fill: NOTE_BG,
                    ..Tip::default()
                });
            }
        }
        // 入力するときのメッセージ
        let (r, c) = self.cur_source();
        if let Some(k) = x.check_at(r, c).filter(|k| k.show_input)
            && k.prompt != Default::default()
            && let Some(b) = self.cell_dip(self.cur.0, self.cur.1)
        {
            let (title, text) = &k.prompt;
            let gap = if title.is_empty() || text.is_empty() {
                ""
            } else {
                "\n"
            };
            out.push(Tip {
                at: ((b.0 + b.2) / 2.0, b.3 + 6.0),
                text: format!("{title}{gap}{text}"),
                bold: title.encode_utf16().count() as u32,
                fill: NOTE_BG,
                ..Tip::default()
            });
        }
        out
    }

    /// マウスの下のセルが変わったら、メモ・リンクの説明を出し入れする。
    pub(super) fn hover_at(&mut self, x: i32, y: i32) {
        let at = self.cell_at(x, y);
        if at == self.hover {
            return;
        }
        let has = |a: &App, at: Option<(u64, u32)>| {
            at.is_some_and(|at| {
                a.sheet().extra.notes.contains_key(&at)
                    || a.doc.book.link_of(&a.ctx, a.sheet, at).is_some()
            })
        };
        let redraw = has(self, self.hover) || has(self, at);
        self.hover = at;
        if redraw {
            self.invalidate();
            let mut t = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.grid,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut t);
            }
        }
    }

    pub(super) fn hover_end(&mut self) {
        if self.hover.take().is_some() {
            self.invalidate();
        }
    }

    /// 指の形にするか（リンク・ボタンの上）。
    pub(super) fn on_link(&self, x: i32, y: i32) -> bool {
        self.pressed(x, y).is_some()
            || self
                .cell_at(x, y)
                .is_some_and(|at| self.doc.book.link_of(&self.ctx, self.sheet, at).is_some())
    }

    /// 押して放したセルに、リンクがあればその位置。
    pub(super) fn clicked_link(&self, x: i32, y: i32) -> Option<(u64, u32)> {
        let still = matches!(self.drag, Some(Drag::Select))
            && self.whole == (false, false)
            && self.end == self.cur
            && self.anchor == self.cur
            && self.editor.is_none();
        let keys = unsafe { GetKeyState(VK_CONTROL.0 as i32) | GetKeyState(VK_SHIFT.0 as i32) } < 0;
        if !still || keys || self.cell_at(x, y) != Some(self.cur) {
            return None;
        }
        let at = self.cur_source();
        self.doc.book.link_of(&self.ctx, self.sheet, at).map(|_| at)
    }

    /// セルの中のボタン（フィルター・リスト）の上か。
    pub(super) fn pressed(&self, x: i32, y: i32) -> Option<Pressed> {
        let (dx, dy) = (self.painter.to_dip(x), self.painter.to_dip(y));
        let inside = |b: (f32, f32, f32, f32)| dx >= b.0 && dx < b.2 && dy >= b.1 && dy < b.3;
        if self.pick_button().is_some_and(inside) {
            return Some(Pressed::Pick);
        }
        let (r, c) = self.cell_at(x, y)?;
        let src = self.sheet().source_row(r);
        let b = self.cell_dip(r, c)?;
        let w = self.painter.button_w().min(b.2 - b.0);
        let button = inside((b.2 - w - 1.0, b.3 - w - 1.0, b.2, b.3));
        if self.pivot_mark(src, c).is_some() {
            let s = self.sheet().style_at(r, c);
            let x = b.0 + f32::from(s.more.indent.unwrap_or(0)) * self.indent_px() * self.scale();
            let wide = 16.0 * self.scale();
            return inside((x, b.1, x + wide, b.3)).then_some(Pressed::Toggle(r, c));
        }
        if let Some((_, _, fields)) = self.pivot_button(src, c) {
            return button.then(|| Pressed::Pivot(r, c, fields.to_vec()));
        }
        self.sheet().filter_button(src, c)?;
        button.then_some(Pressed::Filter(r, c))
    }

    /// 入れようとしている値が入力規則に合わないときに知らせる。入れてよければ `None`、入れずに
    /// 終わるなら `Some(true)`、入力し直すなら `Some(false)`。
    pub(super) fn reject(&mut self, r: u64, c: u32, text: &str) -> Option<bool> {
        let (sheet, src) = (self.sheet, self.sheet().source_row(r));
        let k = self.sheet().extra.check_at(src, c)?;
        if !k.show_error || k.kind == CheckKind::Any || text.is_empty() {
            return None;
        }
        let mut trial = self.doc.book.clone();
        let s = &mut trial.sheets[sheet];
        if is_formula(text) {
            s.set_formula(&self.ctx, r, c, text).ok()?;
            yy_sheet::formula::recalc(&mut trial, &self.ctx);
        } else {
            s.set(&self.ctx, r, c, parse_entry(text, self.sys())).ok()?;
        }
        let k = trial.check_failed(&self.ctx, sheet, (src, c))?;
        let (title, body) = &k.error;
        let title = if title.is_empty() {
            "入力規則"
        } else {
            title
        };
        let body = if body.is_empty() {
            "この値は、このセルに設定されている入力規則に合いません。"
        } else {
            body
        };
        let (more, style) = match k.alert {
            Alert::Stop => ("", MB_RETRYCANCEL | MB_ICONERROR),
            Alert::Warning => ("\n\nこのまま入れますか？", MB_YESNOCANCEL | MB_ICONWARNING),
            Alert::Info => ("", MB_OKCANCEL | MB_ICONINFORMATION),
        };
        let answer = unsafe {
            MessageBoxW(
                Some(self.frame),
                &HSTRING::from(format!("{body}{more}")),
                &HSTRING::from(title),
                style,
            )
        };
        match answer {
            IDYES | IDOK => None,
            IDRETRY | IDNO => Some(false),
            _ => {
                self.sync_formula();
                self.invalidate();
                Some(true)
            }
        }
    }

    /// Excel と同じ絞り込み・並べ替え（行を隠す・入れ替える）を使うシートか。
    fn excel_like(&self) -> bool {
        let s = self.sheet();
        s.table.cols() == 0
            && s.view.is_empty()
            && s.fixed.is_none()
            && (s.base.is_some() || !s.filters().is_empty())
            || self.filter_here().is_some()
    }

    /// アクティブなセルを含むフィルター。
    fn filter_here(&self) -> Option<Filter> {
        let (r, c) = self.cur_source();
        let list = self.sheet().filters();
        list.into_iter().find(|f| f.area.contains(r, c))
    }
}

/// 押したボタン。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Pressed {
    Pick,
    Filter(u64, u32),
    /// ピボットテーブルの見出しのボタン（選べる列）
    Pivot(u64, u32, Vec<usize>),
    /// ピボットテーブルの項目を開く・閉じる
    Toggle(u64, u32),
}

pub(super) fn press(p: Pressed) {
    match p {
        Pressed::Pick => pick(),
        Pressed::Pivot(r, c, fields) => {
            with(|a| {
                a.end_edit(true);
                a.move_to(r, c, false);
            });
            if !sheetui::refused(pivotui::ID_LAST) {
                pivotui::choose(&fields);
            }
        }
        Pressed::Toggle(r, c) => {
            with(|a| {
                a.end_edit(true);
                a.move_to(r, c, false);
            });
            if !sheetui::refused(pivotui::ID_LAST) {
                pivotui::toggle(false);
            }
        }
        Pressed::Filter(r, c) => {
            with(|a| {
                a.end_edit(true);
                a.move_to(r, c, false);
            });
            if !sheetui::refused(ID_FILTER) {
                filter_dialog(c);
            }
        }
    }
}

// ---- 入力規則 ----------------------------------------------------------------------------

/// 一覧をメニューで出し、選んだ番号を返す。
pub(super) fn menu_of(grid: HWND, at: POINT, list: &[String], now: Option<usize>) -> Option<usize> {
    unsafe {
        let m = CreatePopupMenu().ok()?;
        for (i, t) in list.iter().enumerate() {
            let flag = if Some(i) == now {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            let t = t.replace('&', "&&").replace('\t', " ");
            let _ = AppendMenuW(m, flag, i + 1, &HSTRING::from(t));
        }
        let id = TrackPopupMenu(m, TPM_RETURNCMD, at.x, at.y, Some(0), grid, None);
        let _ = DestroyMenu(m);
        (id.0 > 0).then(|| id.0 as usize - 1)
    }
}

/// リストから選ぶ。
fn pick() {
    let Some((grid, at, list, now)) = with(|a| {
        a.end_edit(true);
        let at = a.cur_source();
        let b = a.cell_dip(a.cur.0, a.cur.1)?;
        let mut p = POINT {
            x: a.painter.to_px(b.0),
            y: a.painter.to_px(b.3),
        };
        unsafe {
            let _ = ClientToScreen(a.grid, &mut p);
        }
        let list = a.doc.book.check_list(&a.ctx, a.sheet, at);
        // 規則がなければ、列に入っている文字
        let list = list.unwrap_or_else(|| a.column_words());
        let now = a.sheet().get(&a.ctx, a.cur.0, a.cur.1).unwrap_or_default();
        Some((a.grid, p, list, now.general_text()))
    })
    .flatten() else {
        return;
    };
    if list.is_empty() {
        set_status("選べる値がありません");
        return;
    }
    let chosen = if list.len() > 60 {
        let Some(frame) = with(|a| a.frame) else {
            return;
        };
        let mut f = Form::new("リストから選ぶ");
        let at = list.iter().position(|t| *t == now).unwrap_or(0);
        let k = f.list("", &list, at, 20);
        f.show(frame, &|_| Ok(())).map(|a| a.pick(k))
    } else {
        menu_of(grid, at, &list, list.iter().position(|t| *t == now))
    };
    if let Some(i) = chosen {
        with(|a| {
            let (r, c) = a.cur;
            let text = &list[i];
            // 文字の一覧の「=」で始まる値は、式にしない
            let text = if is_formula(text) {
                format!("'{text}")
            } else {
                text.clone()
            };
            a.set_cell(r, c, &text);
        });
    }
}

impl App {
    /// 同じ列の、上下に続く文字（重なりなし）。
    fn column_words(&self) -> Vec<String> {
        let (r, c) = self.cur_source();
        let s = self.sheet();
        let mut out = std::collections::BTreeSet::new();
        let mut look = |r: u64| match s.get_source(&self.ctx, r, c) {
            Ok(Value::Text(t)) => {
                out.insert(t.to_string());
                true
            }
            Ok(v) => !v.is_empty(),
            Err(_) => false,
        };
        let _ = (r.saturating_sub(5_000)..r).rev().all(&mut look);
        let _ = (r + 1..r + 5_000).all(&mut look);
        out.into_iter().take(1000).collect()
    }
}

/// 式か値の文字を、規則の式にする。
fn bound(kind: CheckKind, text: &str, sys: DateSystem) -> Outcome<Option<Formula>> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    let source = if t.starts_with('=') {
        t.to_owned()
    } else if kind == CheckKind::List {
        format!("=\"{}\"", t.replace('"', "\"\""))
    } else {
        match yy_numfmt::parse_input(t, sys) {
            Parsed::Number(n, _) => format!("={n}"),
            _ => return Err(format!("「{t}」は数・日付・式ではありません。")),
        }
    };
    let f = Formula::parse(&source)?;
    if kind == CheckKind::List && t.encode_utf16().count() > 255 && !t.starts_with('=') {
        return Err(
            "直に書くリストは 255 文字までです。長いものは、セルに書いて範囲を指定してください。"
                .into(),
        );
    }
    Ok(Some(f))
}

/// 規則の式を、画面の文字にする。
fn bound_text(kind: CheckKind, f: &Option<Formula>, sys: DateSystem) -> String {
    let Some(f) = f else { return String::new() };
    match (&*f.expr, kind) {
        (yy_formula::Expr::Text(t), CheckKind::List) => t.to_string(),
        (yy_formula::Expr::Num(n), CheckKind::Date) => {
            yy_numfmt::format_number("yyyy/m/d", *n, sys)
        }
        (yy_formula::Expr::Num(n), CheckKind::Time) => yy_numfmt::format_number("h:mm:ss", *n, sys),
        (yy_formula::Expr::Num(n), _) => yy_numfmt::general(*n),
        _ => f.text.to_string(),
    }
}

fn check_dialog() {
    let Some((frame, now, rects, sys)) = with(|a| {
        a.commit_formula_bar();
        a.end_edit(true);
        let (r, c) = a.cur_source();
        let k = a.sheet().extra.check_at(r, c).cloned();
        (a.frame, k, format::selection_rects(a), a.sys())
    }) else {
        return;
    };
    let rects = match rects {
        Ok(r) => r,
        Err(e) => return info_box(frame, &e),
    };
    let k = now.clone().unwrap_or(Check {
        blank: true,
        dropdown: true,
        show_input: true,
        show_error: true,
        ..Check::default()
    });
    let names = |list: &[&'static str]| list.to_vec();
    let mut f = Form::new("データの入力規則");
    let kinds = names(&CHECK_KINDS.map(|k| k.2));
    let at = |i: Option<usize>| i.unwrap_or(0);
    let kind = f.choice(
        "入力値の種類:",
        &kinds,
        at(CHECK_KINDS.iter().position(|x| x.0 == k.kind)),
    );
    let op = f.choice(
        "データ:",
        &CHECK_OPS.map(|k| k.2),
        at(CHECK_OPS.iter().position(|x| x.0 == k.op)),
    );
    let a = f.text("値・最小値・リスト:", &bound_text(k.kind, &k.a, sys));
    let b = f.text("最大値:", &bound_text(k.kind, &k.b, sys));
    f.note(
        "リストは「はい,いいえ」のようにカンマで区切るか、「=$A$1:$A$9」のように範囲を書きます。ユーザー設定は、選んだ範囲の左上のセルから見た式を書きます。",
        3,
    );
    let blank = f.check("空白を無視する", k.blank);
    let drop = f.check("リストから選ぶボタンを出す", k.dropdown);
    let same = f.check("同じ規則のほかのセルも変える", now.is_some());
    let show_input = f.check("セルを選んだときに説明を出す", k.show_input);
    let title = f.text("説明の題名:", &k.prompt.0);
    let text = f.lines("説明:", &k.prompt.1, 4);
    let show_error = f.check("合わない値を入れたときに知らせる", k.show_error);
    let alert = f.choice(
        "知らせ方:",
        &ALERTS.map(|k| k.2),
        at(ALERTS.iter().position(|x| x.0 == k.alert)),
    );
    let e_title = f.text("知らせの題名:", &k.error.0);
    let e_text = f.lines("知らせ:", &k.error.1, 4);
    let clear = f.button("すべてクリア");
    let made = |ans: &super::form::Answers| -> Outcome<Check> {
        let kind = CHECK_KINDS[ans.pick(kind)].0;
        let op = CHECK_OPS[ans.pick(op)].0;
        let (mut x, mut y) = (
            bound(kind, ans.text(a), sys)?,
            bound(kind, ans.text(b), sys)?,
        );
        let two = matches!(op, CheckOp::Between | CheckOp::NotBetween);
        match kind {
            CheckKind::Any => (x, y) = (None, None),
            CheckKind::List | CheckKind::Custom => y = None,
            _ if !two => y = None,
            _ if y.is_none() => return Err("最大値を入れてください。".into()),
            _ => {}
        }
        if kind != CheckKind::Any && x.is_none() {
            return Err("値を入れてください。".into());
        }
        let pair = |t: usize, m: usize, most: usize| {
            let (t, m) = (ans.text(t).to_owned(), ans.text(m).replace("\r\n", "\n"));
            if t.encode_utf16().count() > 32 || m.encode_utf16().count() > most {
                return Err(format!("題名は 32 文字、文は {most} 文字までです。"));
            }
            Ok((t, m))
        };
        Ok(Check {
            ranges: Vec::new(),
            kind,
            op,
            a: x,
            b: y,
            blank: ans.on(blank),
            dropdown: ans.on(drop),
            show_input: ans.on(show_input),
            show_error: ans.on(show_error),
            alert: ALERTS[ans.pick(alert)].0,
            prompt: pair(title, text, 255)?,
            error: pair(e_title, e_text, 225)?,
            ime: k.ime.clone(),
        })
    };
    let Some(ans) = f.show(frame, &|ans| made(ans).map(|_| ())) else {
        return;
    };
    let new = if ans.button == Some(clear) {
        None
    } else {
        made(&ans).ok()
    };
    let same = ans.on(same) || ans.button == Some(clear) && now.is_some();
    with(|a| {
        let cell = a.cur_source();
        a.extra_edit(|x| {
            let mut ranges = rects;
            if same
                && let Some(i) = x
                    .checks
                    .iter()
                    .position(|c| c.ranges.iter().any(|r| r.contains(cell.0, cell.1)))
            {
                let old = x.checks.remove(i);
                // 式は、元の規則の左上から見たもののままにする
                if let Some(n) = new {
                    x.checks.push(Check {
                        ranges: old.ranges,
                        ..n
                    });
                }
                return;
            }
            for r in &ranges {
                x.checks.retain_mut(|c| c.cut(r));
            }
            if let Some(n) =
                new.filter(|n| n.kind != CheckKind::Any || n.prompt != Default::default())
            {
                x.checks.push(Check {
                    ranges: std::mem::take(&mut ranges),
                    ..n
                });
            }
        });
    });
}

// ---- メモ・コメント ------------------------------------------------------------------------

/// メモを変える（`None` なら消す）。
fn put_note(f: impl FnOnce(Option<Note>) -> Option<Note>) {
    with(|a| {
        let at = a.cur_source();
        a.extra_edit(|x| {
            let old = x.notes.remove(&at).map(|n| (*n).clone());
            if let Some(n) = f(old) {
                x.notes.insert(at, Arc::new(n));
            }
        });
    });
}

fn current_note() -> Option<(HWND, Option<Arc<Note>>)> {
    with(|a| {
        a.commit_formula_bar();
        a.end_edit(true);
        (a.frame, a.sheet().extra.notes.get(&a.cur_source()).cloned())
    })
}

fn note_dialog() {
    let Some((frame, now)) = current_note() else {
        return;
    };
    if now.as_ref().is_some_and(|n| !n.posts.is_empty()) {
        return comment_dialog();
    }
    let n = now.map(|n| (*n).clone()).unwrap_or_default();
    let mut f = Form::new("メモ");
    let text = f.lines("", &n.text, 9);
    let shown = f.check("いつも表示する", n.shown);
    f.focus(text);
    let Some(ans) = f.show(frame, &|_| Ok(())) else {
        return;
    };
    let new = ans.text(text).replace("\r\n", "\n");
    let shown = ans.on(shown);
    put_note(|old| {
        if new.trim().is_empty() {
            return None;
        }
        let mut n = old.unwrap_or(Note {
            author: user().into(),
            ..Note::default()
        });
        n.rich = n.rich.filter(|r| *r.text == *new);
        n.text = new.into();
        n.shown = shown;
        Some(n)
    });
}

fn comment_dialog() {
    let Some((frame, now)) = current_note() else {
        return;
    };
    if now.as_ref().is_some_and(|n| n.posts.is_empty()) {
        info_box(
            frame,
            "このセルにはメモがあります。コメントにするには、先にメモを削除してください。",
        );
        return;
    }
    let mut f = Form::new(if now.is_some() {
        "コメントへの返信"
    } else {
        "コメント"
    });
    if let Some(n) = &now {
        f.lines("", &n.shown_with(&local_time), 12);
    }
    let text = f.lines("", "", 6);
    f.focus(text);
    let Some(ans) = f.show(frame, &|a| {
        if a.text(text).trim().is_empty() {
            Err("コメントを入れてください。".into())
        } else {
            Ok(())
        }
    }) else {
        return;
    };
    let post = Post {
        author: user(),
        user: user(),
        provider: "None".into(),
        time: stamp(),
        text: ans.text(text).replace("\r\n", "\n"),
    };
    put_note(|old| {
        let mut n = old.unwrap_or_default();
        n.posts.push(post);
        n.done = false;
        Some(n)
    });
}

// ---- リンク --------------------------------------------------------------------------------

/// 開いてよい（ブラウザー・メールで開く）種類の URL か。
fn is_web(url: &str) -> bool {
    let l = url.trim().to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|p| l.starts_with(p))
}

/// リンク先を開く。Web とメールのほかは、確かめてから開く。
pub(super) fn open_link(at: (u64, u32)) {
    let Some((frame, link, folder)) = with(|a| {
        let l = a.doc.book.link_of(&a.ctx, a.sheet, at)?;
        let folder = a
            .doc
            .path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_owned));
        Some((a.frame, l, folder))
    })
    .flatten() else {
        set_status("リンクがありません");
        return;
    };
    if link.target.is_empty() {
        if with(|a| a.go_to(&link.location)) != Some(true) {
            info_box(
                frame,
                &format!("リンク先「{}」が見つかりません。", link.location),
            );
        }
        return;
    }
    let mut target = link.target.trim().to_owned();
    if is_web(&target) {
        if !link.location.is_empty() {
            target = format!("{target}#{}", link.location);
        }
    } else {
        let path = target.strip_prefix("file:///").unwrap_or(&target);
        let mut p = PathBuf::from(path.replace("%20", " "));
        if p.is_relative()
            && let Some(f) = folder
        {
            p = f.join(p);
        }
        target = p.to_string_lossy().into_owned();
        let q = format!(
            "次のファイルまたは場所を開きます。信頼できるものだけを開いてください。\n\n{target}\n\n開きますか？"
        );
        let answer = unsafe {
            MessageBoxW(
                Some(frame),
                &HSTRING::from(q),
                w!("リンク先を開く"),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            )
        };
        if answer != IDYES {
            return;
        }
        // 表のファイルは yysheet で開く
        if (looks_like_yys(&p) || is_excel_path(&p) || is_csv_path(&p))
            && let Ok(exe) = std::env::current_exe()
        {
            if let Err(e) = std::process::Command::new(exe).arg(&p).spawn() {
                error_box(frame, &format!("開けませんでした: {e}"));
            }
            return;
        }
    }
    let r = unsafe {
        ShellExecuteW(
            Some(frame),
            w!("open"),
            &HSTRING::from(&target),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if r.0 as usize <= 32 {
        error_box(frame, &format!("「{target}」を開けませんでした。"));
    }
}

fn link_dialog() {
    let Some((frame, now, text, sheets)) = with(|a| {
        a.commit_formula_bar();
        a.end_edit(true);
        let (r, c) = a.cur_source();
        let now = a.sheet().extra.link_at(r, c).cloned();
        let sheets: Vec<String> = a
            .doc
            .book
            .sheets
            .iter()
            .map(|s| format!("{}A1", yy_formula::sheet_prefix(&s.name)))
            .collect();
        (a.frame, now, a.cell_edit_text(a.cur.0, a.cur.1), sheets)
    }) else {
        return;
    };
    let l = now.clone().unwrap_or_default();
    let mut f = Form::new("リンク");
    let shown = f.text("表示する文字:", &text);
    let target = f.text("URL・ファイル:", &l.target);
    let place = f.combo("ブックの中の場所:", &sheets, &l.location);
    f.note(
        "Web のページは https:// から、メールは mailto: から書きます。ブックの中へのリンクは、URL を空にして「Sheet1!A1」のような場所か、名前を書きます。",
        3,
    );
    let tip = f.text("ヒント:", &l.tip);
    let remove = f.button("リンクを外す");
    f.focus(target);
    let Some(ans) = f.show(frame, &|a| {
        if a.text(target).trim().is_empty() && a.text(place).trim().is_empty() {
            Err("URL か、ブックの中の場所を入れてください。".into())
        } else {
            Ok(())
        }
    }) else {
        return;
    };
    if ans.button == Some(remove) {
        return drop_link();
    }
    let mut to = ans.text(target).trim().to_owned();
    if to.starts_with("www.") {
        to = format!("https://{to}");
    } else if to.contains('@') && !to.contains([':', '/', '\\', ' ']) {
        to = format!("mailto:{to}");
    }
    let place = ans.text(place).trim().trim_start_matches('=').to_owned();
    let mut shown = ans.text(shown).to_owned();
    if shown.is_empty() {
        shown = if to.is_empty() {
            place.clone()
        } else {
            to.clone()
        };
    }
    with(|a| {
        let (r, c, b, e) = a.selection();
        let one = Rect::new(a.sheet().source_row(r), c, a.sheet().source_row(b), e);
        let own = shown != text;
        if own {
            let (r, c) = a.cur;
            if !a.set_cell(r, c, &shown) {
                return;
            }
        }
        let sheet = a.sheet;
        let _ = a.doc.edit(|bk, _| {
            let s = &mut bk.sheets[sheet];
            let x = Arc::make_mut(&mut s.extra);
            match now
                .as_ref()
                .and_then(|n| x.links.iter().position(|l| l == n))
            {
                Some(i) => {
                    let l = &mut x.links[i];
                    (l.target, l.location, l.tip) = (to, place, ans.text(tip).to_owned());
                }
                None => {
                    x.links
                        .retain(|l| !l.range.is_some_and(|r| r.intersects(&one)));
                    x.links.push(Hyper {
                        range: Some(one),
                        target: to,
                        location: place,
                        tip: ans.text(tip).to_owned(),
                        display: String::new(),
                    });
                    s.styles.set(one, link_style(true));
                }
            }
            Ok(())
        });
        if own {
            a.doc.join_last();
        }
        a.after_edit();
    });
}

/// リンクの文字の書式（`on` でなければ、元に戻す）。
fn link_style(on: bool) -> Style {
    Style {
        color: Some(if on { LINK_FG } else { NO_COLOR }),
        more: yy_sheet::style::More {
            underline: Some(if on {
                Underline::Single
            } else {
                Underline::None
            }),
            ..Default::default()
        },
        ..Style::default()
    }
}

fn drop_link() {
    with(|a| {
        let (t, l, b, r) = a.selection();
        let s = a.sheet();
        let area = Rect::new(s.source_row(t), l, s.source_row(b), r);
        let hit = |r: &Rect| r.intersects(&area);
        let gone: Vec<Rect> = s
            .extra
            .links
            .iter()
            .filter_map(|l| l.range)
            .filter(hit)
            .collect();
        if gone.is_empty() {
            set_status("リンクがありません");
            return;
        }
        let sheet = a.sheet;
        let _ = a.doc.edit(|bk, _| {
            let s = &mut bk.sheets[sheet];
            let x = Arc::make_mut(&mut s.extra);
            x.links.retain(|l| !l.range.as_ref().is_some_and(hit));
            for r in gone {
                s.styles.set(r, link_style(false));
            }
            Ok(())
        });
        a.after_edit();
    });
}

// ---- オートフィルター -----------------------------------------------------------------------

/// フィルターを付ける・外す。
fn toggle_filter() {
    with(|a| {
        a.end_edit(true);
        let here = a.filter_here().map(|f| f.owner);
        let sheet = a.sheet;
        let (r, c) = a.cur_source();
        let in_table = a.sheet().table_at(r, c).is_some();
        let on_sheet = a.sheet().extra.filter.is_some();
        let table = a.sheet().tables.iter().position(|d| d.table.contains(r, c));
        let (t, l, b, e) = a.selection();
        let area = if (t, l) == (b, e) || a.whole != (false, false) {
            a.sheet().region(&a.ctx, r, c)
        } else {
            Rect::new(t, l, b, e)
        };
        if here.is_none() && !in_table && !on_sheet && area.top == area.bottom {
            info_box(
                a.frame,
                "見出しのある表の中のセルを選ぶか、見出しを含む範囲を選んでから行ってください。",
            );
            return;
        }
        let _ = a.doc.edit(|bk, ctx| {
            let s = &mut bk.sheets[sheet];
            if let Some(i) = table {
                let d = &mut Arc::make_mut(&mut s.tables)[i];
                d.filter = !d.filter && d.table.header;
                d.tests.clear();
                d.sort.clear();
            } else {
                let x = Arc::make_mut(&mut s.extra);
                x.filter = if on_sheet {
                    None
                } else {
                    Some(autofilter::new_filter(area))
                };
            }
            autofilter::apply(bk, ctx, sheet);
            Ok(())
        });
        a.after_edit();
    });
}

/// 条件を変えて、行を隠し直す。
fn put_filter(f: &Filter, cols: Vec<FilterCol>, sort: Vec<SortMark>) {
    with(|a| {
        let sheet = a.sheet;
        let _ = a.doc.edit(|bk, ctx| {
            bk.sheets[sheet].set_filter(f.owner, cols, sort);
            autofilter::apply(bk, ctx, sheet);
            Ok(())
        });
        a.compute_layout();
        a.clamp_view();
        a.after_edit();
        report(a, f);
    });
}

/// 残った行の数を知らせる。
fn report(a: &App, f: &Filter) {
    let s = a.sheet();
    let Some(f) = s.filters().into_iter().find(|x| x.owner == f.owner) else {
        return;
    };
    let all = f.area.bottom - f.area.top;
    let gone = s.filtered_rows.count(f.area.top + 1, f.area.bottom + 1);
    if gone > 0 {
        let n = crate::util::group_digits;
        set_status(&format!(
            "{} 行のうち {} 行を表示しています",
            n(all),
            n(all - gone)
        ));
    } else {
        set_status("すべての行を表示しています");
    }
}

/// 列の条件を入れる。
fn with_test(f: &Filter, col: u32, test: FilterTest) -> Vec<FilterCol> {
    let mut cols = f.cols.clone();
    let c = col - f.area.left;
    match cols.iter_mut().find(|x| x.col == c) {
        Some(x) => x.test = test,
        None => cols.push(FilterCol {
            col: c,
            no_button: false,
            test,
        }),
    }
    cols.retain(|c| c.no_button || c.test != FilterTest::None);
    cols.sort_by_key(|c| c.col);
    cols
}

/// 画面の条件 → 列の条件（1 つの条件なら比べ方を 1 つか 2 つ）。
fn tests_of(c: &Cond) -> Option<Vec<(FilterOp, String)>> {
    let num = yy_numfmt::general;
    let esc = |t: &str| {
        let mut o = String::new();
        for c in t.chars() {
            if matches!(c, '*' | '?' | '~') {
                o.push('~');
            }
            o.push(c);
        }
        o
    };
    Some(match c {
        Cond::Number { op, value } => {
            let op = match op {
                Cmp::Eq => FilterOp::Equal,
                Cmp::Ne => FilterOp::NotEqual,
                Cmp::Gt => FilterOp::Greater,
                Cmp::Ge => FilterOp::GreaterEqual,
                Cmp::Lt => FilterOp::Less,
                Cmp::Le => FilterOp::LessEqual,
            };
            vec![(op, num(*value))]
        }
        Cond::Between(a, b) => vec![
            (FilterOp::GreaterEqual, num(*a)),
            (FilterOp::LessEqual, num(*b)),
        ],
        Cond::Text {
            op,
            pattern,
            negate,
        } => {
            let t = match op {
                TextOp::Equals => esc(pattern),
                TextOp::Contains => format!("*{}*", esc(pattern)),
                TextOp::BeginsWith => format!("{}*", esc(pattern)),
                TextOp::EndsWith => format!("*{}", esc(pattern)),
                TextOp::Wildcard => pattern.clone(),
            };
            vec![(
                if *negate {
                    FilterOp::NotEqual
                } else {
                    FilterOp::Equal
                },
                t,
            )]
        }
        Cond::Blank => vec![(FilterOp::Equal, " ".into())],
        Cond::NonBlank => vec![(FilterOp::NotEqual, " ".into())],
        _ => return None,
    })
}

fn to_test(c: &Cond, entries: &[autofilter::Entry]) -> Outcome<FilterTest> {
    let custom = |and: bool, a: Vec<_>, b: Vec<_>| {
        let tests: Vec<_> = a.into_iter().chain(b).collect();
        if tests.len() > 2 {
            return Err("条件が多すぎます。1 つの列に付けられるのは 2 つまでです（範囲は 2 つに数えます）。".into());
        }
        Ok(FilterTest::Custom { and, tests })
    };
    match c {
        Cond::Values { values, blanks } => {
            let on = |e: &&autofilter::Entry| {
                values.contains(&Key::Text(e.text.to_lowercase())) && !e.text.is_empty()
            };
            let on: Vec<_> = entries.iter().filter(on).collect();
            Ok(FilterTest::Values {
                blank: *blanks,
                dates: on.iter().filter_map(|e| e.date.clone()).collect(),
                values: on
                    .iter()
                    .filter(|e| e.date.is_none())
                    .map(|e| e.text.clone())
                    .collect(),
            })
        }
        Cond::Top { n, bottom, percent } => Ok(FilterTest::Top {
            bottom: *bottom,
            percent: *percent,
            n: *n as f64,
            limit: None,
        }),
        Cond::Average { above } => Ok(FilterTest::Dynamic {
            kind: if *above {
                "aboveAverage"
            } else {
                "belowAverage"
            }
            .into(),
            from: None,
            to: None,
        }),
        Cond::And(a, b) | Cond::Or(a, b) => match (tests_of(a), tests_of(b)) {
            (Some(x), Some(y)) => custom(matches!(c, Cond::And(..)), x, y),
            _ => Err("上位・下位と平均の条件は、ほかの条件と組み合わせられません。".into()),
        },
        c => custom(true, tests_of(c).unwrap_or_default(), Vec::new()),
    }
}

/// 列の条件 → 画面の条件（色・アイコン・日付の期間は `None`）。
fn to_cond(t: &FilterTest, entries: &[autofilter::Entry]) -> Option<Cond> {
    let one = |(op, v): &(FilterOp, String)| -> Cond {
        if v.trim().is_empty() {
            return if *op == FilterOp::Equal {
                Cond::Blank
            } else {
                Cond::NonBlank
            };
        }
        let num = match yy_numfmt::parse_input(v, DateSystem::D1900) {
            Parsed::Number(n, _) => Some(n),
            _ => None,
        };
        match num {
            Some(value) => Cond::Number {
                op: match op {
                    FilterOp::Equal => Cmp::Eq,
                    FilterOp::NotEqual => Cmp::Ne,
                    FilterOp::Greater => Cmp::Gt,
                    FilterOp::GreaterEqual => Cmp::Ge,
                    FilterOp::Less => Cmp::Lt,
                    FilterOp::LessEqual => Cmp::Le,
                },
                value,
            },
            None => Cond::Text {
                op: if v.contains(['*', '?']) {
                    TextOp::Wildcard
                } else {
                    TextOp::Equals
                },
                pattern: v.clone(),
                negate: *op == FilterOp::NotEqual,
            },
        }
    };
    Some(match t {
        FilterTest::Values {
            blank,
            values,
            dates,
        } => {
            let hit = |e: &&autofilter::Entry| {
                values
                    .iter()
                    .any(|v| v.to_lowercase() == e.text.to_lowercase())
                    || e.date.as_ref().is_some_and(|d| {
                        let mut d = d.clone();
                        d.resize(6, 0);
                        dates.iter().any(|x| d.starts_with(x))
                    })
            };
            let on = entries.iter().filter(|e| !e.text.is_empty()).filter(hit);
            Cond::Values {
                values: on.map(|e| Key::Text(e.text.to_lowercase())).collect(),
                blanks: *blank,
            }
        }
        FilterTest::Custom { and, tests } => match &tests[..] {
            [a] => one(a),
            [a, b] => {
                let (a, b) = (Box::new(one(a)), Box::new(one(b)));
                if *and {
                    Cond::And(a, b)
                } else {
                    Cond::Or(a, b)
                }
            }
            _ => return None,
        },
        FilterTest::Top {
            bottom, percent, n, ..
        } => Cond::Top {
            n: *n as u64,
            bottom: *bottom,
            percent: *percent,
        },
        FilterTest::Dynamic { kind, .. } if kind == "aboveAverage" => Cond::Average { above: true },
        FilterTest::Dynamic { kind, .. } if kind == "belowAverage" => {
            Cond::Average { above: false }
        }
        _ => return None,
    })
}

fn filter_dialog(col: u32) {
    let Some((frame, sheet, book, ctx, f, name)) = with(|a| {
        a.end_edit(true);
        let f = a
            .filter_here()
            .filter(|f| (f.area.left..=f.area.right).contains(&col))?;
        let head = a
            .sheet()
            .get_source(&a.ctx, f.area.top, col)
            .unwrap_or_default();
        let name = format!("{}: {}", yy_sheet::col_name(col), head.general_text());
        Some((a.frame, a.sheet, a.doc.book.clone(), a.ctx.clone(), f, name))
    })
    .flatten() else {
        return;
    };
    let area = f.clone();
    let Some((list, cut)) = view::run_bg("値の一覧を作っています…", move || {
        Ok(autofilter::entries(&book, &ctx, sheet, &area, col, 10_000))
    }) else {
        return;
    };
    set_status("");
    let entries = list
        .iter()
        .map(|e| filter::Entry {
            label: if e.text.is_empty() {
                "（空白）".into()
            } else {
                e.text.clone()
            },
            key: (!e.text.is_empty()).then(|| Key::Text(e.text.to_lowercase())),
            count: e.count,
        })
        .collect();
    let test = f.test(col);
    let now = to_cond(test, &list);
    let sys = with(|a| a.sys()).unwrap_or_default();
    match filter::filter_dialog(frame, &name, entries, cut, now.as_ref(), sys) {
        FilterChoice::Cancel => {}
        FilterChoice::Clear => put_filter(&f, with_test(&f, col, FilterTest::None), f.sort.clone()),
        FilterChoice::SortAsc => sort_filter(&f, vec![(col, false)]),
        FilterChoice::SortDesc => sort_filter(&f, vec![(col, true)]),
        FilterChoice::Set(c) => match to_test(&c, &list) {
            Ok(t) => put_filter(&f, with_test(&f, col, t), f.sort.clone()),
            Err(e) => info_box(frame, &e),
        },
    }
}

/// フィルターの範囲の行を並べ替える。
fn sort_filter(f: &Filter, keys: Vec<(u32, bool)>) {
    let body = Rect {
        top: f.area.top + 1,
        ..f.area
    };
    let marks = keys.iter().map(|k| (k.0 - f.area.left, k.1)).collect();
    if sort_area(body, &keys) {
        put_filter(f, f.cols.clone(), marks);
        with(|a| a.doc.join_last());
    }
}

fn sort_area(area: Rect, keys: &[(u32, bool)]) -> bool {
    if area.top > area.bottom {
        return false;
    }
    with(|a| {
        if a.locked((area.top, area.left, area.bottom, area.right)) {
            return false;
        }
        let sheet = a.sheet;
        let r = a
            .doc
            .edit(|b, ctx| autofilter::sort_rows(b, ctx, sheet, area, keys));
        a.after_edit();
        if let Err(e) = r {
            error_box(a.frame, &format!("並べ替えられませんでした: {e}"));
            return false;
        }
        set_status("行を並べ替えました（元に戻すは Ctrl+Z）");
        true
    })
    .unwrap_or(false)
}

/// 並べ替える範囲と、見出しがあるか。
fn sort_target(a: &App) -> (Rect, bool) {
    if let Some(f) = a.filter_here() {
        return (f.area, true);
    }
    let (t, l, b, r) = a.selection();
    let area = if t != b && a.whole == (false, false) {
        Rect::new(t, l, b, r)
    } else {
        a.sheet().region(&a.ctx, a.cur.0, a.cur.1)
    };
    // 1 行目がすべて文字で、2 行目に数がある列があれば、見出しとみなす
    let s = a.sheet();
    let at = |r, c| s.get_source(&a.ctx, r, c).unwrap_or_default();
    let text = (area.left..=area.right).all(|c| matches!(at(area.top, c), Value::Text(_)));
    let number = (area.left..=area.right).any(|c| matches!(at(area.top + 1, c), Value::Number(_)));
    let bold = s.style_at(area.top, area.left).bold == Some(true)
        && s.style_at(area.top + 1, area.left).bold != Some(true);
    (area, text && (number || bold))
}

fn sort_by(desc: bool) {
    let Some((area, head, col, f)) = with(|a| {
        a.end_edit(true);
        let (area, head) = sort_target(a);
        (area, head, a.cur.1, a.filter_here())
    }) else {
        return;
    };
    match f {
        Some(f) => sort_filter(&f, vec![(col, desc)]),
        None => {
            let body = Rect {
                top: area.top + u64::from(head),
                ..area
            };
            sort_area(body, &[(col, desc)]);
        }
    }
}

fn sort_dialog() {
    let Some((frame, area, head, col, f)) = with(|a| {
        a.end_edit(true);
        let (area, head) = sort_target(a);
        (a.frame, area, head, a.cur.1, a.filter_here())
    }) else {
        return;
    };
    let names: Vec<String> = with(|a| {
        (area.left..=area.right)
            .map(|c| {
                let v = a
                    .sheet()
                    .get_source(&a.ctx, area.top, c)
                    .unwrap_or_default();
                if head {
                    format!("{}: {}", yy_sheet::col_name(c), v.general_text())
                } else {
                    yy_sheet::col_name(c)
                }
            })
            .collect()
    })
    .unwrap_or_default();
    let mut form = Form::new("並べ替え");
    let mut none = vec!["（なし）".to_owned()];
    none.extend(names.iter().cloned());
    let order = ["昇順", "降順"];
    let old = f.as_ref().map(|f| f.sort.clone()).unwrap_or_default();
    let mut keys = Vec::new();
    for i in 0..4 {
        let now = old.get(i).copied();
        let label = if i == 0 {
            "最優先の列:"
        } else {
            "次に優先する列:"
        };
        let first = if i == 0 && old.is_empty() {
            (col.saturating_sub(area.left) + 1) as usize
        } else {
            0
        };
        let c = form.choice(label, &none, now.map_or(first, |k| k.0 as usize + 1));
        let d = form.choice("順序:", &order, usize::from(now.is_some_and(|k| k.1)));
        keys.push((c, d));
    }
    let head_box = f
        .is_none()
        .then(|| form.check("1 行目は見出し（動かさない）", head));
    let Some(ans) = form.show(frame, &|a| {
        if keys.iter().all(|k| a.pick(k.0) == 0) {
            Err("列を選んでください。".into())
        } else {
            Ok(())
        }
    }) else {
        return;
    };
    let keys: Vec<(u32, bool)> = keys
        .iter()
        .filter(|k| ans.pick(k.0) > 0)
        .map(|k| (area.left + ans.pick(k.0) as u32 - 1, ans.pick(k.1) == 1))
        .collect();
    match f {
        Some(f) => sort_filter(&f, keys),
        None => {
            let head = head_box.is_some_and(|h| ans.on(h));
            let body = Rect {
                top: area.top + u64::from(head),
                ..area
            };
            sort_area(body, &keys);
        }
    }
}

/// 選んだセルの値・色・アイコンで絞り込む。
fn filter_by(id: u16) {
    if with(|a| a.filter_here().is_none()) == Some(true) {
        toggle_filter();
    }
    let Some((f, col, test)) = with(|a| {
        let f = a.filter_here()?;
        let (r, c) = a.cur_source();
        if r == f.area.top {
            return None;
        }
        let st = a.shown_style(r, c);
        let test = match id {
            ID_BY_FILL => FilterTest::Color {
                cell: true,
                color: st.0.fill_rgb(),
            },
            ID_BY_COLOR => FilterTest::Color {
                cell: false,
                color: st.0.color_rgb(),
            },
            ID_BY_ICON => FilterTest::Icon {
                set: st.1.map_or("3TrafficLights1", |i| i.0.name()).into(),
                id: st.1.map(|i| u32::from(i.1)),
            },
            _ => {
                let s = a.sheet();
                let v = s.get_source(&a.ctx, r, c).unwrap_or_default();
                let fmt = s.format_source(r, c);
                let date = match &v {
                    Value::Number(_)
                        if fmt
                            .as_deref()
                            .is_some_and(|f| yy_numfmt::format::parsed(f).is_date()) =>
                    {
                        let list =
                            autofilter::entries(&a.doc.book, &a.ctx, a.sheet, &f, c, 100_000).0;
                        let t = autofilter::shown_text(&v, fmt.as_deref(), a.sys());
                        list.into_iter().find(|e| e.text == t).and_then(|e| e.date)
                    }
                    _ => None,
                };
                let text = autofilter::shown_text(&v, fmt.as_deref(), a.sys());
                FilterTest::Values {
                    blank: text.is_empty(),
                    values: if text.is_empty() || date.is_some() {
                        Vec::new()
                    } else {
                        vec![text]
                    },
                    dates: date.into_iter().collect(),
                }
            }
        };
        Some((f, c, test))
    })
    .flatten() else {
        if let Some(f) = with(|a| a.frame) {
            info_box(f, "表の、見出しでないセルを選んでから行ってください。");
        }
        return;
    };
    put_filter(&f, with_test(&f, col, test), f.sort.clone());
}

/// Excel と同じ形で行う絞り込み・並べ替えの命令なら、行って `true`。
fn excel_view(id: u16) -> bool {
    if !matches!(
        id,
        ID_FILTER | ID_SORT_ASC | ID_SORT_DESC | ID_SORT | ID_REAPPLY | ID_CLEAR_VIEW
    ) || with(|a| a.excel_like()) != Some(true)
    {
        return false;
    }
    match id {
        ID_FILTER => match with(|a| a.filter_here().map(|_| a.cur.1)).flatten() {
            Some(c) => filter_dialog(c),
            None => toggle_filter(),
        },
        ID_SORT_ASC | ID_SORT_DESC => sort_by(id == ID_SORT_DESC),
        ID_SORT => sort_dialog(),
        _ => {
            let list = with(|a| a.sheet().filters()).unwrap_or_default();
            let one = with(|a| a.filter_here()).flatten();
            for f in one.map_or(list, |f| vec![f]) {
                if id == ID_REAPPLY {
                    let keys: Vec<_> = f.sort.iter().map(|k| (k.0 + f.area.left, k.1)).collect();
                    if keys.is_empty() {
                        put_filter(&f, f.cols.clone(), Vec::new());
                    } else {
                        sort_filter(&f, keys);
                    }
                } else {
                    let mut cols = f.cols.clone();
                    cols.retain(|c| c.no_button);
                    cols.iter_mut().for_each(|c| c.test = FilterTest::None);
                    put_filter(&f, cols, Vec::new());
                }
            }
        }
    }
    true
}

pub(super) fn command(id: u16) -> bool {
    if excel_view(id) {
        return true;
    }
    match id {
        ID_CHECK => check_dialog(),
        ID_CHECK_CLEAR => {
            with(|a| {
                let Ok(rects) = format::selection_rects(a) else {
                    return;
                };
                a.extra_edit(|x| {
                    for r in &rects {
                        x.checks.retain_mut(|c| c.cut(r));
                    }
                });
            });
        }
        ID_NOTE => note_dialog(),
        ID_COMMENT => comment_dialog(),
        ID_NOTE_SHOW => {
            if let Some((_, Some(_))) = current_note() {
                put_note(|n| {
                    n.map(|n| Note {
                        shown: !n.shown,
                        ..n
                    })
                });
            }
        }
        ID_COMMENT_DONE => match current_note() {
            Some((_, Some(n))) if !n.posts.is_empty() => {
                put_note(|n| n.map(|n| Note { done: !n.done, ..n }));
            }
            _ => set_status("コメントがありません"),
        },
        ID_NOTE_DELETE => {
            with(|a| {
                let (t, l, b, r): Range4 = a.selection();
                let s = a.sheet();
                let area = Rect::new(s.source_row(t), l, s.source_row(b), r);
                a.extra_edit(|x| x.notes.retain(|k, _| !area.contains(k.0, k.1)));
            });
        }
        ID_LINK => link_dialog(),
        ID_LINK_OPEN => {
            if let Some(at) = with(|a| a.cur_source()) {
                open_link(at);
            }
        }
        ID_LINK_DELETE => drop_link(),
        ID_AUTOFILTER => toggle_filter(),
        ID_BY_VALUE..=ID_BY_ICON => filter_by(id),
        ID_PICK => pick(),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_go_both_ways() {
        let entry = |t: &str, date: Option<DateGroup>| autofilter::Entry {
            text: t.into(),
            date,
            count: 1,
        };
        let list = [
            entry("Apple", None),
            entry("2024/1/2", Some(vec![2024, 1, 2])),
            entry("", None),
        ];
        let c = Cond::Values {
            values: ["apple", "2024/1/2"].map(|t| Key::Text(t.into())).into(),
            blanks: true,
        };
        let t = to_test(&c, &list).unwrap();
        assert_eq!(
            t,
            FilterTest::Values {
                blank: true,
                values: vec!["Apple".into()],
                dates: vec![vec![2024, 1, 2]],
            }
        );
        assert_eq!(to_cond(&t, &list), Some(c));
        let two = Cond::And(
            Box::new(Cond::Number {
                op: Cmp::Ge,
                value: 2.0,
            }),
            Box::new(Cond::Text {
                op: TextOp::Contains,
                pattern: "a*".into(),
                negate: true,
            }),
        );
        let t = to_test(&two, &list).unwrap();
        let FilterTest::Custom { and: true, tests } = &t else {
            panic!("{t:?}");
        };
        assert_eq!(tests[1], (FilterOp::NotEqual, "*a~**".into()));
        let many = Cond::And(Box::new(Cond::Between(1.0, 2.0)), Box::new(Cond::NonBlank));
        assert!(to_test(&many, &list).is_err());
    }

    #[test]
    fn only_web_links_open_at_once() {
        assert!(is_web("https://example.com/") && is_web("MAILTO:a@example.com"));
        assert!(!is_web("file:///C:/a.exe") && !is_web("\\\\server\\a") && !is_web("a.exe"));
        assert!(!is_web("javascript:alert(1)"));
    }
}

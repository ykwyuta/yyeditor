//! シートの見せ方と守り方: ウィンドウ枠の固定・グループ化（アウトライン）・シートの非表示・保護。

use windows::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, CreatePen, CreateSolidBrush, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DrawTextW,
    FillRect, GetSysColorBrush, LineTo, MoveToEx, PS_SOLID, Rectangle, SetBkMode, TRANSPARENT,
};
use windows::Win32::Security::Cryptography::*;
use yy_sheet::extra::{Extra, GUARDS, Levels, MAX_LEVEL, Password, Protect, State};
use yy_sheet::style::Rect;

use super::form::Form;
use super::paint::Range4;
use super::*;

pub(super) const ID_FREEZE: u16 = 700;
pub(super) const ID_FREEZE_ROW: u16 = 701;
pub(super) const ID_FREEZE_COL: u16 = 702;
pub(super) const ID_UNFREEZE: u16 = 703;
pub(super) const ID_GROUP: u16 = 704;
pub(super) const ID_UNGROUP: u16 = 705;
pub(super) const ID_CLEAR_OUTLINE: u16 = 706;
pub(super) const ID_DETAIL_HIDE: u16 = 707;
pub(super) const ID_DETAIL_SHOW: u16 = 708;
pub(super) const ID_OUTLINE_SIDE: u16 = 709;
pub(super) const ID_SHEET_HIDE: u16 = 710;
pub(super) const ID_SHEET_SHOW: u16 = 711;
pub(super) const ID_PROTECT: u16 = 712;
pub(super) const ID_PROTECT_BOOK: u16 = 713;

pub(super) const OUTLINE_CLASS: PCWSTR = w!("YYSheetOutline");
/// グループの 1 段の幅（DIP）
const STEP: f32 = 16.0;

fn sub(items: &[(u16, &str)]) -> Result<HMENU> {
    unsafe {
        let m = CreatePopupMenu()?;
        for (id, t) in items {
            let flag = if *id == 0 { MF_SEPARATOR } else { MF_STRING };
            AppendMenuW(m, flag, usize::from(*id), &HSTRING::from(*t))?;
        }
        Ok(m)
    }
}

pub(super) fn freeze_menu() -> Result<HMENU> {
    sub(&[
        (ID_FREEZE, "選んだセルの上と左を固定(&F)"),
        (ID_FREEZE_ROW, "先頭の行を固定(&R)"),
        (ID_FREEZE_COL, "先頭の列を固定(&C)"),
        (0, ""),
        (ID_UNFREEZE, "固定を解除(&U)"),
    ])
}

pub(super) fn outline_menu() -> Result<HMENU> {
    sub(&[
        (ID_GROUP, "グループ化(&G)\tAlt+Shift+→"),
        (ID_UNGROUP, "グループ解除(&U)\tAlt+Shift+←"),
        (ID_CLEAR_OUTLINE, "アウトラインのクリア(&C)"),
        (0, ""),
        (ID_DETAIL_HIDE, "詳細を隠す(&H)"),
        (ID_DETAIL_SHOW, "詳細を表示(&S)"),
        (ID_OUTLINE_SIDE, "集計の行・列の位置(&P)..."),
    ])
}

// ---- パスワード --------------------------------------------------------------------------

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode(b: &[u8]) -> String {
    let mut o = String::new();
    for c in b.chunks(3) {
        let n = c.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - c.len()));
        for i in 0..4 {
            o.push(if i <= c.len() {
                char::from(BASE64[(n >> (18 - 6 * i) & 63) as usize])
            } else {
                '='
            });
        }
    }
    o
}

fn decode(t: &str) -> Option<Vec<u8>> {
    let mut o = Vec::new();
    let (mut n, mut bits) = (0u32, 0);
    for c in t.bytes().filter(|c| *c != b'=') {
        n = n << 6 | BASE64.iter().position(|b| *b == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            o.push((n >> bits) as u8);
            n &= (1 << bits) - 1;
        }
    }
    Some(o)
}

/// パスワードの照合の値（塩と文字の要約を、`spin` 回くり返す）。
fn digest(algorithm: &str, salt: &[u8], password: &str, spin: u32) -> Option<Vec<u8>> {
    let kind = match algorithm {
        "SHA-512" => BCRYPT_SHA512_ALG_HANDLE,
        "SHA-384" => BCRYPT_SHA384_ALG_HANDLE,
        "SHA-256" => BCRYPT_SHA256_ALG_HANDLE,
        "SHA-1" => BCRYPT_SHA1_ALG_HANDLE,
        "MD5" => BCRYPT_MD5_ALG_HANDLE,
        _ => return None,
    };
    let size = match algorithm {
        "SHA-512" => 64,
        "SHA-384" => 48,
        "SHA-256" => 32,
        "SHA-1" => 20,
        _ => 16,
    };
    let hash = |data: &[u8]| {
        let mut o = vec![0u8; size];
        let r = unsafe { BCryptHash(kind, None, data, &mut o) };
        r.is_ok().then_some(o)
    };
    let mut first = salt.to_vec();
    first.extend(password.encode_utf16().flat_map(u16::to_le_bytes));
    let mut h = hash(&first)?;
    // 大きすぎる回数は、壊れたファイル
    for i in 0..spin.min(10_000_000) {
        h.extend(i.to_le_bytes());
        h = hash(&h)?;
    }
    Some(h)
}

/// 新しいパスワード（空ならなし）。
fn new_password(text: &str) -> Password {
    if text.is_empty() {
        return Password::default();
    }
    let mut salt = [0u8; 16];
    unsafe {
        let _ = BCryptGenRandom(None, &mut salt, BCRYPT_USE_SYSTEM_PREFERRED_RNG);
    }
    let spin = 100_000;
    match digest("SHA-512", &salt, text, spin) {
        Some(h) => Password {
            algorithm: "SHA-512".into(),
            hash: encode(&h),
            salt: encode(&salt),
            spin,
            ..Password::default()
        },
        None => Password {
            legacy: format!("{:04X}", yy_sheet::extra::legacy_hash(text)),
            ..Password::default()
        },
    }
}

fn matches_password(p: &Password, text: &str) -> bool {
    if p.is_empty() {
        return true;
    }
    if p.hash.is_empty() {
        let own = format!("{:04X}", yy_sheet::extra::legacy_hash(text));
        return p.legacy.trim_start_matches('0') == own.trim_start_matches('0');
    }
    let salt = decode(&p.salt).unwrap_or_default();
    digest(&p.algorithm, &salt, text, p.spin)
        .is_some_and(|h| decode(&p.hash).as_deref() == Some(&h[..]))
}

/// パスワードを尋ねて確かめる（パスワードがなければ尋ねない）。
fn ask_password(owner: HWND, title: &str, p: &Password) -> bool {
    if p.is_empty() {
        return true;
    }
    let mut f = Form::new(title);
    let pw = f.secret("パスワード:");
    f.focus(pw);
    f.show(owner, &|a| {
        if matches_password(p, a.text(pw)) {
            Ok(())
        } else {
            Err("パスワードが違います。大文字と小文字も確かめてください。".into())
        }
    })
    .is_some()
}

// ---- 保護 --------------------------------------------------------------------------------

/// 保護したシートで、操作に要る許し。`Cells` は、選んだセルのロックを調べる。
enum Need {
    Free,
    Cells,
    Name(&'static str),
    /// ブックの構成
    Book,
}

fn need(id: u16) -> Need {
    use Need::{Book, Cells, Free, Name};
    match id {
        ID_ADD_SHEET
        | ID_TAB_COLOR
        | ID_TAB_COLOR_NONE
        | ID_SHEET_HIDE
        | ID_SHEET_SHOW
        | tabsui::ID_RENAME..=tabsui::ID_RIGHT => Book,
        cellui::ID_PICK
        | ID_CUT
        | ID_PASTE
        | ID_PASTE_VALUES
        | ID_PASTE_TRANSPOSE
        | ID_DELETE
        | ID_FILL_DOWN
        | ID_FILL_RIGHT
        | ID_AUTO_SUM
        | ID_TODAY
        | ID_TIME => Cells,
        super::whatifui::ID_SCENARIOS => Name("scenarios"),
        ID_PASTE_FORMATS
        | ID_FORMAT_CELLS
        | ID_BOLD
        | ID_ITALIC
        | ID_UNDERLINE
        | ID_STRIKE
        | ID_WRAP
        | ID_FILL
        | ID_FONT_COLOR
        | ID_CLEAR_FORMAT
        | ID_BORDER_BASE..=89
        | condui::BASE..=condui::ID_LAST
        | styleui::ID_SUPER..=styleui::ID_DIAGONAL
        | richui::ID_RUBY..=richui::RUBY_LAST
        | ruleui::ID_RULES
        | ruleui::ID_RULE_NEW => Name("formatCells"),
        ID_ROW_HEIGHT | ID_ROW_AUTOFIT | ID_ROW_HEIGHT_RESET | ID_HIDE_ROWS | ID_SHOW_ROWS => {
            Name("formatRows")
        }
        ID_COL_AUTOFIT | ID_COL_WIDTH_RESET | ID_HIDE_COLS | ID_SHOW_COLS => Name("formatColumns"),
        ID_INSERT_ROWS => Name("insertRows"),
        ID_INSERT_COLS => Name("insertColumns"),
        ID_DELETE_ROWS => Name("deleteRows"),
        ID_DELETE_COLS => Name("deleteColumns"),
        ID_SORT_ASC | ID_SORT_DESC | ID_SORT | ID_COMMIT_SORT => Name("sort"),
        ID_FILTER | ID_STAGES | ID_REAPPLY | ID_CLEAR_VIEW => Name("autoFilter"),
        cellui::ID_LINK | cellui::ID_LINK_DELETE => Name("insertHyperlinks"),
        cellui::ID_NOTE | cellui::ID_NOTE_DELETE..=cellui::ID_COMMENT_DONE => Name("objects"),
        cellui::ID_BY_VALUE..=cellui::ID_BY_ICON => Name("autoFilter"),
        cellui::ID_CHECK | cellui::ID_CHECK_CLEAR | cellui::ID_AUTOFILTER => Name(""),
        _ if chartui::edits(id) => Name("objects"),
        ctlui::ID_NEW..=inkui::ID_LAST => Name("objects"),
        pivotui::ID_NEW | pivotui::ID_TABLE => Name(""),
        821..=pivotui::ID_LAST | slicerui::ID_SLICER..=slicerui::ID_LAST => Name("pivotTables"),
        ID_MERGE
        | ID_MERGE_CENTER
        | ID_UNMERGE
        | ID_DEDUP
        | ID_TO_NUMBER
        | ID_TO_TEXT
        | ID_REPLACE
        | ID_FIXED_LAYOUT
        | ID_MULTI_LAYOUT
        | ID_ROW_LAYOUT
        | ID_AUTO_LAYOUT
        | ID_CATALOG_APPLY
        | ID_GROUP..=ID_CLEAR_OUTLINE
        | tableui::ID_TABLE..=tableui::ID_TABLE_DROP
        | ID_OUTLINE_SIDE => Name(""),
        _ => Free,
    }
}

const TABLE_PART: &str = "データ テーブルの一部だけは変えられません。表の値・式や入力のセルを変えると、結果は計算し直します。設定は「データ」メニューの「What-If 分析」→「データ テーブル」で変えられます。";

/// 保護されていてできない操作なら、知らせて `true`。
pub(super) fn refused(id: u16) -> bool {
    let why = with(|a| {
        let need = need(id);
        let p = a.sheet().extra.protect.as_ref().filter(|p| p.on);
        let sheet = "このシートは保護されています。変えるには、「シート」メニューの「シートの保護」で保護を解除してください。";
        match need {
            Need::Free => None,
            Need::Book => a
                .doc
                .book
                .protect
                .as_ref()
                .is_some_and(|p| p.structure)
                .then_some("ブックの構成は保護されています。変えるには、「シート」メニューの「ブックの保護」で保護を解除してください。"),
            Need::Cells if a.in_pivot(a.selection()) => Some(
                "ピボットテーブルの中のセルは、直接には変えられません。「データ」メニューの「ピボットテーブル」で変えてください。",
            ),
            Need::Cells if a.in_data_table(a.selection()) => Some(TABLE_PART),
            Need::Cells => (!a.may_write(a.selection())).then_some(sheet),
            Need::Name(n) => p.filter(|p| n.is_empty() || p.denies(n)).map(|_| sheet),
        }
        .map(|t| (a.frame, t))
    })
    .flatten();
    if let Some((f, t)) = why {
        info_box(f, t);
        return true;
    }
    false
}

impl App {
    /// 保護されていて、`name` の操作ができないか。
    pub(super) fn denied(&self, name: &str) -> bool {
        let p = &self.sheet().extra.protect;
        p.as_ref().is_some_and(|p| p.denies(name))
    }

    /// ピボットテーブルに掛かるか。
    pub(super) fn in_pivot(&self, (t, l, b, r): Range4) -> bool {
        let s = self.sheet();
        if s.extra.pivots.is_empty() {
            return false;
        }
        let area = Rect::new(s.source_row(t), l, s.source_row(b), r);
        let mut all = s.extra.pivots.iter();
        all.any(|p| p.area.intersects(&area) || p.whole().intersects(&area))
    }

    /// 範囲が、データ テーブルの結果の一部に掛かるか。
    pub(super) fn in_data_table(&self, (t, l, b, r): Range4) -> bool {
        let s = self.sheet();
        s.cuts_data_table(&Rect::new(s.source_row(t), l, s.source_row(b), r))
    }

    /// セルに書いてよいか（保護されていて、ロックされたセルがあれば書けない）。
    pub(super) fn may_write(&self, (t, l, b, r): Range4) -> bool {
        let s = self.sheet();
        let x = &s.extra;
        if self.in_pivot((t, l, b, r)) || self.in_data_table((t, l, b, r)) {
            return false;
        }
        if !x.protect.as_ref().is_some_and(|p| p.on) {
            return true;
        }
        let open = |row, col| {
            x.open_ranges.iter().any(|o| {
                (o.password.is_empty() || self.opened.contains(&o.name))
                    && o.ranges.iter().any(|r| r.contains(row, col))
            })
        };
        if (b - t + 1).saturating_mul(u64::from(r - l + 1)) > STATS_LIMIT {
            return false;
        }
        (t..=b).all(|row| {
            let src = s.source_row(row);
            (l..=r).all(|col| s.style_at(row, col).more.unlocked == Some(true) || open(src, col))
        })
    }

    /// 数式バーに出す文字。シートを保護していて、数式を見せない設定のセルでは空。
    pub(super) fn bar_text(&self, row: u64, col: u32) -> String {
        let s = self.sheet();
        let hide = s.extra.protect.as_ref().is_some_and(|p| p.on)
            && s.style_at(row, col).more.hidden == Some(true)
            && s.formula_source(s.source_row(row), col).is_some()
            && !self.may_write((row, col, row, col));
        if hide {
            String::new()
        } else if let Some(t) = s.data_table_at(s.source_row(row), col) {
            t.text()
        } else {
            self.cell_edit_text(row, col)
        }
    }

    /// セルに書けなければ、知らせて `true`。パスワードで開ける範囲なら尋ねる。
    pub(super) fn locked(&mut self, at: Range4) -> bool {
        if self.may_write(at) {
            return false;
        }
        if self.in_pivot(at) {
            info_box(
                self.frame,
                "ピボットテーブルの中のセルは、直接には変えられません。「データ」メニューの「ピボットテーブル」で変えてください。",
            );
            return true;
        }
        if self.in_data_table(at) {
            info_box(self.frame, TABLE_PART);
            return true;
        }
        let s = self.sheet();
        let rect = Rect::new(s.source_row(at.0), at.1, s.source_row(at.2), at.3);
        let hit = s.extra.open_ranges.iter().find(|o| {
            !o.password.is_empty() && o.ranges.iter().any(|r| r.contains(rect.top, rect.left))
        });
        if let Some(o) = hit.cloned() {
            let title = format!("範囲「{}」のパスワード", o.name);
            if ask_password(self.frame, &title, &o.password) {
                self.opened.insert(o.name);
                return !self.may_write(at);
            }
            return true;
        }
        info_box(
            self.frame,
            "このセルは保護されています。変えるには、「シート」メニューの「シートの保護」で保護を解除してください。",
        );
        true
    }

    /// シートの設定を変える。
    pub(super) fn extra_edit(&mut self, f: impl FnOnce(&mut Extra)) {
        let sheet = self.sheet;
        let _ = self.doc.edit(|b, _| {
            f(Arc::make_mut(&mut b.sheets[sheet].extra));
            Ok(())
        });
        self.after_edit();
    }

    // ---- グループ化 ----------------------------------------------------------------------

    /// 選んでいるのが行全体・列全体か、どちらをまとめるか尋ねるなら `None`。
    fn outline_axis(&self) -> Option<bool> {
        match self.whole {
            (true, false) => Some(false),
            (false, true) => Some(true),
            _ => None,
        }
    }

    /// グループの深さを変える（`rows` なら行）。
    fn regroup(&mut self, rows: bool, up: bool) {
        let (t, l, b, r) = self.selection();
        let (a, b) = if rows {
            (t, b)
        } else {
            (u64::from(l), u64::from(r))
        };
        let x = &self.sheet().extra;
        let levels = if rows { &x.row_levels } else { &x.col_levels };
        if !up && (a..=b.min(a + 100_000)).all(|n| levels.at(n) == 0) {
            info_box(self.frame, "選んだ範囲はグループ化されていません。");
            return;
        }
        let sheet = self.sheet;
        let _ = self.doc.edit(|bk, _| {
            let s = &mut bk.sheets[sheet];
            let x = Arc::make_mut(&mut s.extra);
            let levels = if rows {
                &mut x.row_levels
            } else {
                &mut x.col_levels
            };
            levels.change(a, b, |n| {
                if up {
                    (n + 1).min(MAX_LEVEL)
                } else {
                    n.saturating_sub(1)
                }
            });
            if !up {
                // 閉じたまま外すと開けなくなるので、出す
                show(s, rows, a, b, true);
            }
            Ok(())
        });
        self.after_edit();
    }

    /// `level` より深い行・列を隠し、ほかのグループの行・列を出す。
    fn show_level(&mut self, rows: bool, level: u8) {
        let sheet = self.sheet;
        let _ = self.doc.edit(|bk, _| {
            let s = &mut bk.sheets[sheet];
            let x = &s.extra;
            let levels = if rows { &x.row_levels } else { &x.col_levels }.clone();
            for (a, b, l) in levels.0 {
                show(s, rows, a, b, l < level);
            }
            Ok(())
        });
        self.after_edit();
    }

    /// グループを開く・閉じる。
    fn fold(&mut self, rows: bool, (a, b): (u64, u64), open: bool, level: u8) {
        let sheet = self.sheet;
        let _ = self.doc.edit(|bk, _| {
            let s = &mut bk.sheets[sheet];
            if !open {
                show(s, rows, a, b, false);
                return Ok(());
            }
            // 中の閉じたグループは、閉じたままにする
            let x = &s.extra;
            let (levels, before) = if rows {
                (x.row_levels.clone(), x.sum_above)
            } else {
                (x.col_levels.clone(), x.sum_left)
            };
            let marks = self.folds.clone();
            show(s, rows, a, b, true);
            for l in level + 1..=levels.max() {
                for g in levels.groups(l) {
                    let at = if before { g.0.wrapping_sub(1) } else { g.1 + 1 };
                    if g.0 >= a && g.1 <= b && marks.contains(&(rows, l, at)) {
                        show(s, rows, g.0, g.1, false);
                    }
                }
            }
            Ok(())
        });
        self.note_folds();
        self.after_edit();
    }

    /// 閉じているグループを覚える（外側を閉じて開いたとき、内側を元のままにする）。
    fn note_folds(&mut self) {
        for rows in [true, false] {
            for g in self.groups_of(rows) {
                let key = (rows, g.level, g.sum);
                if g.closed && !g.inside {
                    self.folds.insert(key);
                } else if !g.closed {
                    self.folds.remove(&key);
                }
            }
        }
    }

    /// 選んだ所を含む、一番内側のグループを開く・閉じる。
    fn fold_here(&mut self, open: bool) {
        let (r, c) = self.cur;
        for rows in match self.outline_axis() {
            Some(x) => vec![x],
            None => vec![true, false],
        } {
            let at = if rows { r } else { u64::from(c) };
            let hit = self
                .groups_of(rows)
                .into_iter()
                .filter(|g| {
                    (g.sum == at || (g.range.0..=g.range.1).contains(&at)) && g.closed == open
                })
                .max_by_key(|g| g.level);
            if let Some(g) = hit {
                self.fold(rows, g.range, open, g.level);
                return;
            }
        }
        set_status(if open {
            "開くグループがありません"
        } else {
            "閉じるグループがありません"
        });
    }

    fn groups_of(&self, rows: bool) -> Vec<Group> {
        let s = self.sheet();
        let x = &s.extra;
        let (levels, before, hidden) = if rows {
            (&x.row_levels, x.sum_above, &s.hidden_rows)
        } else {
            (&x.col_levels, x.sum_left, &s.hidden_cols)
        };
        let shut = |(a, b): (u64, u64)| hidden.find(a).is_some_and(|h| h.1 >= b);
        let mut out: Vec<Group> = Vec::new();
        for level in 1..=levels.max() {
            for range in levels.groups(level) {
                let closed = shut(range);
                // 外側が閉じていて見えない
                let inside = closed
                    && out.iter().any(|g| {
                        g.closed
                            && g.level < level
                            && g.range.0 <= range.0
                            && g.range.1 >= range.1
                            && g.range != range
                    });
                out.push(Group {
                    level,
                    range,
                    sum: if before {
                        range.0.wrapping_sub(1)
                    } else {
                        range.1 + 1
                    },
                    closed,
                    inside,
                });
            }
        }
        out
    }

    /// グループの線を出す欄の幅（行の左）・高さ（列の上。DIP）。
    pub(super) fn gutter(&self) -> (f32, f32) {
        let s = self.sheet();
        let x = &s.extra;
        if s.view.rows.is_some() || x.is_chart_sheet(s) {
            return (0.0, 0.0);
        }
        let size = |l: &Levels| match l.max() {
            0 => 0.0,
            n => f32::from(n + 1) * STEP + 4.0,
        };
        (size(&x.row_levels), size(&x.col_levels))
    }

    /// 欄の中身の配置（グループの線・ボタン・段の番号）。
    fn gutter_items(&self, rows: bool) -> Vec<Item> {
        let mut out = Vec::new();
        let head = if rows {
            self.painter.row_h
        } else {
            self.header_w
        };
        let max = {
            let x = &self.sheet().extra;
            if rows { &x.row_levels } else { &x.col_levels }.max()
        };
        let lines: Vec<(u64, f32, f32)> = if rows {
            self.rows.clone()
        } else {
            self.cols
                .iter()
                .map(|c| (u64::from(c.0), c.1, c.2))
                .collect()
        };
        for n in 0..=max {
            let at = 2.0 + f32::from(n) * STEP;
            let y = (head - STEP) / 2.0;
            out.push(Item {
                at: (at, y, at + STEP - 2.0, y + STEP - 2.0),
                what: What::Level(n + 1),
            });
        }
        for g in self.groups_of(rows) {
            let at = 2.0 + f32::from(g.level - 1) * STEP;
            let seen = |n: u64| lines.iter().find(|l| l.0 == n);
            let button = seen(g.sum).map(|l| head + l.1 + (l.2 - STEP) / 2.0 + 1.0);
            if !g.closed {
                let mut part = lines
                    .iter()
                    .filter(|l| (g.range.0..=g.range.1).contains(&l.0));
                if let Some(first) = part.next() {
                    let last = part.next_back().unwrap_or(first);
                    let (mut a, mut b) = (head + first.1 + 2.0, head + last.1 + last.2);
                    if let Some(p) = button {
                        if g.sum < g.range.0 {
                            a = a.min(p);
                        } else {
                            b = b.max(p);
                        }
                    }
                    let mid = at + STEP / 2.0 - 1.0;
                    out.push(Item {
                        at: (mid, a, mid + 2.0, b),
                        what: What::Line(g.sum < g.range.0),
                    });
                }
            }
            if let Some(p) = button.filter(|_| !g.inside) {
                out.push(Item {
                    at: (at, p, at + STEP - 2.0, p + STEP - 2.0),
                    what: What::Fold(g.range, g.closed, g.level),
                });
            }
        }
        if !rows {
            for i in &mut out {
                // 段の番号は、列の見出しの左に縦に並べる。位置は横と縦を入れ替える
                let (l, t, r, b) = i.at;
                i.at = (t, l, b, r);
            }
        }
        out
    }
}

struct Group {
    level: u8,
    range: (u64, u64),
    /// ボタンを置く行・列
    sum: u64,
    closed: bool,
    inside: bool,
}

struct Item {
    at: (f32, f32, f32, f32),
    what: What,
}

enum What {
    Level(u8),
    /// 線（集計が前にあるか）
    Line(bool),
    Fold((u64, u64), bool, u8),
}

/// 行・列を出す・隠す（図の位置を保つ）。
fn show(s: &mut yy_sheet::Sheet, rows: bool, a: u64, b: u64, on: bool) {
    let pins = s.pin_objects();
    if rows {
        s.hide_rows(a, b, !on);
    } else {
        s.hide_cols(a as u32, b.min(16_383) as u32, !on);
    }
    s.unpin_objects(&pins);
}

pub(super) fn register(instance: HINSTANCE, arrow: HCURSOR) -> bool {
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(outline_proc),
        hInstance: instance,
        hCursor: arrow,
        lpszClassName: OUTLINE_CLASS,
        ..Default::default()
    };
    unsafe { RegisterClassExW(&class) != 0 }
}

extern "system" fn outline_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let dc = BeginPaint(h, &mut ps);
                with(|a| a.paint_outline(h, dc));
                let _ = EndPaint(h, &ps);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONDOWN => {
            let (x, y) = mouse_pos(lp);
            if refused_outline() {
                return LRESULT(0);
            }
            with(|a| {
                let rows = h == a.outline[0];
                let (x, y) = (a.painter.to_dip(x), a.painter.to_dip(y));
                a.commit_formula_bar();
                a.end_edit(true);
                let hit = a.gutter_items(rows).into_iter().find(|i| {
                    let (l, t, r, b) = i.at;
                    !matches!(i.what, What::Line(_)) && x >= l && x < r && y >= t && y < b
                });
                match hit.map(|i| i.what) {
                    Some(What::Level(n)) => a.show_level(rows, n),
                    Some(What::Fold(range, closed, level)) => a.fold(rows, range, closed, level),
                    _ => {}
                }
            });
            LRESULT(0)
        }
        _ => default_proc(h, msg, wp, lp),
    }
}

/// 保護したシートでは、グループの開け閉めもできない（Excel と同じ）。
fn refused_outline() -> bool {
    refused(ID_GROUP)
}

impl App {
    fn paint_outline(&self, h: HWND, dc: HDC) {
        let rows = h == self.outline[0];
        let p = &self.painter;
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(h, &mut rc);
            FillRect(dc, &rc, GetSysColorBrush(COLOR_BTNFACE));
            let old_font = SelectObject(dc, HGDIOBJ(self.ui_font.0));
            SetBkMode(dc, TRANSPARENT);
            let gray = windows::Win32::Foundation::COLORREF(0x60_6060);
            let pen = CreatePen(PS_SOLID, 1, gray);
            let old_pen = SelectObject(dc, HGDIOBJ(pen.0));
            let white = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0xFF_FFFF));
            let old_brush = SelectObject(dc, HGDIOBJ(white.0));
            for i in self.gutter_items(rows) {
                let (l, t, r, b) = i.at;
                let mut q = RECT {
                    left: p.to_px(l),
                    top: p.to_px(t),
                    right: p.to_px(r),
                    bottom: p.to_px(b),
                };
                let text = match i.what {
                    What::Line(before) => {
                        let len = p.to_px(5.0);
                        let _ = MoveToEx(dc, q.left, q.top, None);
                        let _ = LineTo(
                            dc,
                            if rows { q.left } else { q.right },
                            if rows { q.bottom } else { q.top },
                        );
                        // 端の折り返し
                        let end = match (rows, before) {
                            (true, false) => (q.left, q.top),
                            (true, true) => (q.left, q.bottom),
                            (false, false) => (q.left, q.top),
                            (false, true) => (q.right, q.top),
                        };
                        let _ = MoveToEx(dc, end.0, end.1, None);
                        let _ = if rows {
                            LineTo(dc, end.0 + len, end.1)
                        } else {
                            LineTo(dc, end.0, end.1 + len)
                        };
                        continue;
                    }
                    What::Level(n) => n.to_string(),
                    What::Fold(_, closed, _) => (if closed { "+" } else { "−" }).to_owned(),
                };
                let _ = Rectangle(dc, q.left, q.top, q.right, q.bottom);
                let mut t: Vec<u16> = text.encode_utf16().collect();
                DrawTextW(dc, &mut t, &mut q, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            SelectObject(dc, old_brush);
            SelectObject(dc, old_pen);
            SelectObject(dc, old_font);
            let _ = DeleteObject(HGDIOBJ(pen.0));
            let _ = DeleteObject(HGDIOBJ(white.0));
        }
    }
}

// ---- 命令 --------------------------------------------------------------------------------

/// 行か列か（選び方でわからなければ尋ねる）。
fn axis(title: &str) -> Option<bool> {
    let (frame, known) = with(|a| (a.frame, a.outline_axis()))?;
    if known.is_some() {
        return known;
    }
    let mut f = Form::new(title);
    let k = f.choice("対象:", &["行", "列"], 0);
    f.show(frame, &|_| Ok(())).map(|a| a.pick(k) == 0)
}

fn freeze(id: u16) {
    with(|a| {
        a.end_edit(true);
        let (r, c) = a.cur;
        let to = match id {
            ID_FREEZE_ROW => (1, 0),
            ID_FREEZE_COL => (0, 1),
            ID_UNFREEZE => (0, 0),
            _ => (r as u32, c),
        };
        if id == ID_FREEZE && to == (0, 0) {
            info_box(
                a.frame,
                "固定する行のすぐ下・列のすぐ右のセルを選んでから行ってください。",
            );
            return;
        }
        // 固定した部分だけで画面がいっぱいになると、残りが見られない
        let (w, h) = (a.cols_width(0, to.1), a.rows_height(0, u64::from(to.0)));
        let (tw, th) = (a.painter.to_dip(a.size_px.0), a.painter.to_dip(a.size_px.1));
        if w > tw - a.header_w - 80.0 || h > th - a.painter.row_h * 3.0 {
            info_box(
                a.frame,
                "固定する部分が大きすぎて、残りの部分が見えなくなります。もっと左上に近いセルを選んでください。",
            );
            return;
        }
        let (sheet, was) = (a.sheet, a.frozen());
        let _ = a.doc.edit(|b, _| {
            b.sheets[sheet].frozen = to;
            Ok(())
        });
        if to == (0, 0) {
            // 固定した枠のすぐ下・右を見ていたら、元の並びの続きにする
            if was.0 == a.top {
                a.top = 0;
            }
            if was.1 == a.left {
                a.left = 0;
            }
            a.ensure_visible(a.cur);
        }
        a.after_edit();
    });
}

fn hide_sheet() {
    with(|a| {
        let shown = a.shown_sheets();
        if shown.len() < 2 {
            info_box(
                a.frame,
                "表示しているシートが 1 つだけのときは、非表示にできません。",
            );
            return;
        }
        let i = a.sheet;
        a.extra_edit(|x| x.state = State::Hidden);
        let to = shown
            .iter()
            .find(|n| **n > i)
            .or(shown.iter().rfind(|n| **n < i));
        a.show_sheet(*to.unwrap_or(&0));
    });
}

fn show_sheets() {
    let Some((frame, list)) = with(|a| {
        let hidden = a.doc.book.sheets.iter().enumerate();
        let hidden = hidden.filter(|(_, s)| s.extra.state != State::Shown);
        let v: Vec<(usize, String)> = hidden.map(|(i, s)| (i, s.name.to_string())).collect();
        (a.frame, v)
    }) else {
        return;
    };
    if list.is_empty() {
        info_box(frame, "非表示のシートはありません。");
        return;
    }
    let mut f = Form::new("シートの再表示");
    f.note("表示するシートを選んでください（いくつでも選べます）。", 1);
    let names = list.iter().enumerate();
    let names = names.map(|(i, s)| (s.1.clone(), i == 0)).collect();
    let k = f.checks("", names, 10);
    let Some(ans) = f.show(frame, &|a| {
        if a.picks(k).is_empty() {
            Err("シートを選んでください。".into())
        } else {
            Ok(())
        }
    }) else {
        return;
    };
    let on: Vec<usize> = ans.picks(k).iter().map(|i| list[*i].0).collect();
    with(|a| {
        let _ = a.doc.edit(|b, _| {
            for i in &on {
                Arc::make_mut(&mut b.sheets[*i].extra).state = State::Shown;
            }
            Ok(())
        });
        a.show_sheet(on[0]);
        a.after_edit();
    });
}

fn protect_sheet() {
    let Some((frame, now)) = with(|a| {
        a.commit_formula_bar();
        a.end_edit(true);
        (a.frame, a.sheet().extra.protect.clone())
    }) else {
        return;
    };
    if let Some(p) = now.as_ref().filter(|p| p.on) {
        if ask_password(frame, "シートの保護の解除", &p.password) {
            with(|a| a.extra_edit(|x| x.protect = None));
            set_status("シートの保護を解除しました");
        }
        return;
    }
    let mut f = Form::new("シートの保護");
    f.note(
        "ロックしたセル（既定はすべてのセル）を書き換えられないようにします。書き換えてよいセルは、先に「セルの書式設定」の「保護」でロックを外してください。",
        3,
    );
    let pw = f.secret("パスワード:");
    let again = f.secret("もう一度:");
    f.note("パスワードは省けます。忘れると解除できません。", 1);
    let p = now.unwrap_or_default();
    let list = GUARDS.iter().zip(p.denied);
    let list = list.map(|(g, no)| (g.1.to_owned(), !no)).collect();
    let ok = f.checks("許す操作:", list, 13);
    let Some(ans) = f.show(frame, &|a| {
        if a.text(pw) == a.text(again) {
            Ok(())
        } else {
            Err("2 つのパスワードが違います。".into())
        }
    }) else {
        return;
    };
    let mut p = Protect {
        password: new_password(ans.text(pw)),
        ..Protect::default()
    };
    for (i, d) in p.denied.iter_mut().enumerate() {
        *d = !ans.picks(ok).contains(&i);
    }
    with(|a| {
        a.opened.clear();
        a.extra_edit(|x| x.protect = Some(p));
    });
    set_status("シートを保護しました");
}

fn protect_book() {
    let Some((frame, now)) = with(|a| (a.frame, a.doc.book.protect.clone())) else {
        return;
    };
    let set = |p| {
        with(|a| {
            let _ = a.doc.edit(|b, _| {
                b.protect = p;
                Ok(())
            });
            a.after_edit();
        });
    };
    if let Some(p) = now.as_ref().filter(|p| p.structure || p.windows) {
        if ask_password(frame, "ブックの保護の解除", &p.password) {
            set(None);
            set_status("ブックの保護を解除しました");
        }
        return;
    }
    let mut f = Form::new("ブックの保護");
    f.note(
        "シートの追加・削除・名前の変更・移動・非表示・再表示をできないようにします。",
        2,
    );
    let pw = f.secret("パスワード:");
    let again = f.secret("もう一度:");
    f.note("パスワードは省けます。忘れると解除できません。", 1);
    let Some(ans) = f.show(frame, &|a| {
        if a.text(pw) == a.text(again) {
            Ok(())
        } else {
            Err("2 つのパスワードが違います。".into())
        }
    }) else {
        return;
    };
    set(Some(Arc::new(yy_sheet::extra::BookProtect {
        structure: true,
        windows: false,
        password: new_password(ans.text(pw)),
    })));
    set_status("ブックを保護しました");
}

fn outline_side() {
    let Some((frame, x)) = with(|a| (a.frame, a.sheet().extra.clone())) else {
        return;
    };
    let mut f = Form::new("集計の行・列の位置");
    let below = f.check("集計の行は、詳細の下にある", !x.sum_above);
    let right = f.check("集計の列は、詳細の右にある", !x.sum_left);
    if let Some(ans) = f.show(frame, &|_| Ok(())) {
        with(|a| {
            a.extra_edit(|x| {
                x.sum_above = !ans.on(below);
                x.sum_left = !ans.on(right);
            });
        });
    }
}

pub(super) fn command(id: u16) -> bool {
    match id {
        ID_FREEZE..=ID_UNFREEZE => freeze(id),
        ID_GROUP | ID_UNGROUP => {
            let up = id == ID_GROUP;
            let title = if up {
                "グループ化"
            } else {
                "グループ解除"
            };
            if let Some(rows) = axis(title) {
                with(|a| a.regroup(rows, up));
            }
        }
        ID_CLEAR_OUTLINE => {
            with(|a| {
                let sheet = a.sheet;
                let _ = a.doc.edit(|b, _| {
                    let s = &mut b.sheets[sheet];
                    for rows in [true, false] {
                        let x = Arc::make_mut(&mut s.extra);
                        let l = if rows {
                            std::mem::take(&mut x.row_levels)
                        } else {
                            std::mem::take(&mut x.col_levels)
                        };
                        for (p, q) in l.groups(1) {
                            show(s, rows, p, q, true);
                        }
                    }
                    Ok(())
                });
                a.after_edit();
            });
        }
        ID_DETAIL_HIDE | ID_DETAIL_SHOW => {
            if !refused_outline() {
                with(|a| a.fold_here(id == ID_DETAIL_SHOW));
            }
        }
        ID_OUTLINE_SIDE => outline_side(),
        ID_SHEET_HIDE => hide_sheet(),
        ID_SHEET_SHOW => show_sheets(),
        ID_PROTECT => protect_sheet(),
        ID_PROTECT_BOOK => protect_book(),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_match_only_themselves() {
        let p = new_password("ひみつ1");
        assert_eq!(p.algorithm, "SHA-512");
        assert!(matches_password(&p, "ひみつ1"));
        assert!(!matches_password(&p, "ひみつ2"));
        let old = Password {
            legacy: "83AF".into(),
            ..Password::default()
        };
        assert!(matches_password(&old, "password") && !matches_password(&old, "passwore"));
        assert!(matches_password(&Password::default(), ""));
        for n in 0..5usize {
            let b: Vec<u8> = (0..n as u8).map(|i| i * 77).collect();
            assert_eq!(decode(&encode(&b)), Some(b));
        }
        assert_eq!(decode("%%"), None);
    }
}

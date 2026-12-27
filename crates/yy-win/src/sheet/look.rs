//! セルの見え方: テーブルの見た目・セルの書式・条件付き書式を重ね、結合・非表示の行と列を扱う。

use std::collections::HashMap;
use std::sync::Mutex;

use windows::Win32::Foundation::COLORREF;
use yy_sheet::cond::{Stats, View};
use yy_sheet::style::{HAlign, NO_COLOR, Pattern, Rect, Style, Underline, VAlign};
use yy_sheet::table_look::TableLook;
use yy_sheet::tables::TableDef;
use yy_sheet::xlsx::Theme;

use super::paint::{Cell, Pane, Range4, Scene, Span};
use super::*;

/// 描くときに条件付き書式の範囲を読んで待たせてよい、セルの数。
const READ_NOW: u64 = 500_000;
/// 左の外から続く文字を探す列の数。
const OUTSIDE_COLS: u32 = 64;
/// 開いたときに行の高さを決めるために見るセルの数。
const FIT_CELLS: usize = 20_000;
/// `.xlsx` の行の数。
const EXCEL_ROWS: u64 = 1_048_576;

/// 文書の変更の番号（編集・再計算）。
type Stamp = (u64, u64);

/// 別のスレッドで調べた、条件付き書式の範囲の全体。
type Read = (Stamp, usize, Vec<(usize, Arc<Stats>)>);
static READ: Mutex<Option<Read>> = Mutex::new(None);

/// 見え方の計算の控え。
#[derive(Default)]
pub(super) struct Looks {
    theme: Option<Theme>,
    tables: HashMap<String, Option<Arc<TableLook>>>,
    view: Option<(Stamp, View)>,
    busy: bool,
    sparks: Option<(Stamp, usize, yy_sheet::spark::Cache)>,
    pub(super) pivots: Option<((Stamp, usize), Vec<super::pivotui::Shown>)>,
}

/// 描くテーブル。
type Tables<'a> = Vec<(&'a TableDef, Arc<TableLook>)>;

fn theme_of(s: &yy_sheet::Sheet) -> Theme {
    let xml = s.base.as_ref().map(|b| b.font.theme.clone());
    xml.filter(|x| !x.is_empty())
        .and_then(|x| Theme::read(x.as_bytes()).ok())
        .unwrap_or_default()
}

impl App {
    // ---- 寸法 ------------------------------------------------------------------------

    /// 100% に対する大きさ。
    pub(super) fn scale(&self) -> f32 {
        self.painter.size_pt() / 11.0
    }

    /// 既定の何倍かの行の高さ（DIP）。
    pub(super) fn row_px(&self, lines: f32) -> f32 {
        if lines <= 0.0 {
            return 0.0;
        }
        match &self.sheet().base {
            Some(b) => self.painter.snap(b.row_pt * self.painter.point() * lines),
            None => (self.painter.row_h * lines).round(),
        }
    }

    /// 文字数の列の幅（DIP）。
    pub(super) fn chars_px(&self, chars: f32) -> f32 {
        match &self.sheet().base {
            Some(b) => self.painter.snap((chars * b.digit + 5.0) * self.scale()),
            None => self.painter.col_px(chars),
        }
    }

    /// 幅（DIP）の文字数。
    pub(super) fn px_chars(&self, dip: f32) -> f32 {
        match &self.sheet().base {
            Some(b) => ((dip / self.scale() - 5.0) / b.digit).max(0.0),
            None => self.painter.col_chars(dip),
        }
    }

    /// `row` 以降の、表示している最初の行。
    pub(super) fn next_row(&self, row: u64) -> u64 {
        let s = self.sheet();
        let mut r = row;
        if s.hidden_rows.is_empty() && s.filtered_rows.is_empty() {
            return r;
        }
        while s.row_hidden(s.source_row(r)) {
            let end = if s.view.rows.is_none() {
                let a = s.hidden_rows.find(r).map(|x| x.1);
                let b = s.filtered_rows.find(r).map(|x| x.1);
                a.max(b).unwrap_or(r)
            } else {
                r
            };
            r = end.saturating_add(1);
        }
        r
    }

    /// `row` 以前の、表示している最後の行。
    pub(super) fn prev_row(&self, row: u64) -> Option<u64> {
        let s = self.sheet();
        let mut r = row;
        while s.row_hidden(s.source_row(r)) {
            let start = if s.view.rows.is_none() {
                let a = s.hidden_rows.find(r).map(|x| x.0);
                let b = s.filtered_rows.find(r).map(|x| x.0);
                a.into_iter().chain(b).min().unwrap_or(r)
            } else {
                r
            };
            r = start.checked_sub(1)?;
        }
        Some(r)
    }

    pub(super) fn next_col(&self, col: u32) -> Option<u32> {
        (col..16_384).find(|c| !self.sheet().col_hidden(*c))
    }

    pub(super) fn prev_col(&self, col: u32) -> Option<u32> {
        (0..=col).rev().find(|c| !self.sheet().col_hidden(*c))
    }

    // ---- 結合 ------------------------------------------------------------------------

    /// セルを含む結合の範囲。絞り込み・並べ替えの表示中は、行がばらばらになるので使わない。
    pub(super) fn merged(&self, row: u64, col: u32) -> Option<Rect> {
        let s = self.sheet();
        if s.merges.is_empty() || s.view.rows.is_some() {
            return None;
        }
        s.merge_at(row, col)
    }

    /// セルか、結合していればその左上。
    pub(super) fn anchor_of(&self, at: (u64, u32)) -> (u64, u32) {
        self.merged(at.0, at.1).map_or(at, |m| (m.top, m.left))
    }

    /// 結合を途中で切らないように広げた範囲。
    pub(super) fn covering(&self, (t, l, b, r): Range4) -> Range4 {
        let s = self.sheet();
        if s.merges.is_empty() || s.view.rows.is_some() {
            return (t, l, b, r);
        }
        let x = s.cover_merges(Rect::new(t, l, b, r));
        (x.top, x.left, x.bottom, x.right)
    }

    /// 範囲に、結合の一部だけ・隠れたセルが入るか（貼り付け・フィルができない）。
    pub(super) fn cuts_merges(&self, r: &Rect) -> bool {
        let s = self.sheet();
        s.view.rows.is_none() && s.merges.iter().any(|m| m.intersects(r))
    }

    /// 矢印キーなどの 1 つ先のセル（非表示の行・列と、結合の中は飛ばす）。
    pub(super) fn step(&self, dr: i64, dc: i64) -> (u64, u32) {
        self.step_from(self.cur, dr, dc)
    }

    pub(super) fn step_from(&self, from: (u64, u32), dr: i64, dc: i64) -> (u64, u32) {
        // 結合したセルを通り抜けるときは、入ってきた行・列を保つ
        let m = self.merged(from.0, from.1);
        let (mut r, mut c) = match m {
            Some(m) if m.contains(self.lane.0, self.lane.1) => self.lane,
            _ => from,
        };
        let m = m.unwrap_or(Rect::new(r, c, r, c));
        match dr {
            0 => {}
            1.. => r = self.next_row(m.bottom + dr as u64),
            _ => {
                let up = m.top.checked_sub(dr.unsigned_abs());
                r = up.and_then(|r| self.prev_row(r)).unwrap_or(m.top);
            }
        }
        match dc {
            0 => {}
            1.. => {
                let to = m.right.saturating_add(dc as u32);
                c = self.next_col(to).unwrap_or(m.left);
            }
            _ => {
                let to = m.left.checked_sub(dc.unsigned_abs() as u32);
                c = to.and_then(|c| self.prev_col(c)).unwrap_or(m.left);
            }
        }
        (r, c)
    }

    // ---- 見え方 ----------------------------------------------------------------------

    /// シートのテーブルのうち、範囲に重なるものの見た目。
    fn table_looks(&mut self, area: &Rect) {
        let book = &self.doc.book;
        let s = &book.sheets[self.sheet];
        for d in s.tables.iter() {
            let Some(name) = d.style.name.as_deref() else {
                continue;
            };
            let t = &d.table;
            if !Rect::new(t.r0, t.c0, t.r1, t.c1()).intersects(area)
                || self.looks.tables.contains_key(name)
            {
                continue;
            }
            let theme = self.looks.theme.get_or_insert_with(|| theme_of(s));
            let own = book.table_looks.iter().find(|l| &*l.name == name);
            let look = own.cloned().or_else(|| TableLook::builtin(name, theme));
            self.looks
                .tables
                .insert(name.to_owned(), look.map(Arc::new));
        }
    }

    /// 色を決めていない系列の色。
    pub(super) fn accents(&self) -> [u32; 6] {
        match &self.looks.theme {
            Some(t) => t.accents(),
            None => theme_of(self.sheet()).accents(),
        }
    }

    /// ブックの色。
    pub(super) fn theme(&mut self) -> &Theme {
        let s = &self.doc.book.sheets[self.sheet];
        self.looks.theme.get_or_insert_with(|| theme_of(s))
    }

    fn tables_in(&self, area: &Rect) -> Tables<'_> {
        let s = self.sheet();
        if s.view.rows.is_some() {
            return Vec::new();
        }
        s.tables
            .iter()
            .filter(|d| {
                let t = &d.table;
                Rect::new(t.r0, t.c0, t.r1, t.c1()).intersects(area)
            })
            .filter_map(|d| {
                let l = self.looks.tables.get(d.style.name.as_deref()?)?;
                Some((d, l.clone()?))
            })
            .collect()
    }

    /// 見えているセルの条件付き書式を計算しておく。
    fn refresh_conds(&mut self, cells: &[(u64, u32)]) {
        if self.sheet().conds.is_empty() || cells.is_empty() {
            self.looks.view = None;
            return;
        }
        let stamp = self.doc.stamp();
        let fresh =
            matches!(&self.looks.view, Some((s, v)) if *s == stamp && v.sheet() == self.sheet);
        if !fresh {
            let v = View::new(&self.doc.book, self.sheet);
            self.looks.view = Some((stamp, v));
        }
        let rows = cells.iter().map(|c| c.0);
        let cols = cells.iter().map(|c| c.1);
        let area = Rect::new(
            rows.clone().min().unwrap_or(0),
            cols.clone().min().unwrap_or(0),
            rows.max().unwrap_or(0),
            cols.max().unwrap_or(0),
        );
        let Some((_, view)) = &mut self.looks.view else {
            return;
        };
        if let Some((s, i, list)) = READ.lock().unwrap_or_else(|e| e.into_inner()).take()
            && s == stamp
            && i == view.sheet()
        {
            view.put(list);
        }
        let (missing, n) = view.missing(&area);
        if !missing.is_empty() {
            // 印刷は、読み終わるまで待つ
            if n <= READ_NOW || self.pages.on {
                let list = view.read(&self.ctx, &missing);
                view.put(list);
            } else if !self.looks.busy {
                self.looks.busy = true;
                let (copy, ctx) = (view.copy(), self.ctx.clone());
                let frame = self.frame.0 as usize;
                let sheet = self.sheet;
                std::thread::spawn(move || {
                    let list = copy.read(&ctx, &missing);
                    *READ.lock().unwrap_or_else(|e| e.into_inner()) = Some((stamp, sheet, list));
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(frame as *mut _)),
                            WM_APP_CONDS,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                });
            }
        }
        view.fill(&self.ctx, &area, cells.iter().copied());
    }

    /// 見えているスパークラインの値を読んでおく。
    fn refresh_sparks(&mut self, cells: impl Iterator<Item = (u64, u32)>) {
        if self.sheet().extra.sparks.is_empty() {
            self.looks.sparks = None;
            return;
        }
        let (stamp, sheet) = (self.doc.stamp(), self.sheet);
        let mut cache = match self.looks.sparks.take() {
            Some((s, i, c)) if s == stamp && i == sheet => c,
            _ => yy_sheet::spark::Cache::new(&self.sheet().extra.sparks),
        };
        for at in cells {
            cache.load(&self.doc.book, &self.ctx, sheet, at);
        }
        self.looks.sparks = Some((stamp, sheet, cache));
    }

    /// 条件付き書式の範囲を調べ終わった。
    pub(super) fn conds_ready(&mut self) {
        self.looks.busy = false;
        self.invalidate();
    }

    /// 文書を開き直した。
    pub(super) fn forget_looks(&mut self) {
        self.looks = Looks {
            busy: self.looks.busy,
            ..Looks::default()
        };
    }

    /// セルに重なる書式（テーブルの見た目・セルの書式・条件付き書式）。
    fn full_style(&self, row: u64, col: u32, tables: &Tables<'_>) -> Style {
        let s = self.sheet();
        let mut st = Style::default();
        for (d, l) in tables {
            let t = &d.table;
            if Rect::new(t.r0, t.c0, t.r1, t.c1()).contains(row, col) {
                st = l.at(d, row, col);
            }
        }
        if self.looks.pivots.is_some()
            && let Some(p) = self.pivot_style(s.source_row(row), col)
        {
            st.apply(&p);
        }
        st.apply(&s.style_at(row, col));
        if let Some((_, v)) = &self.looks.view
            && let Some(o) = v.get(s.source_row(row), col)
        {
            st.apply(&o.style);
        }
        st
    }

    /// 条件付き書式も含めた書式と、アイコン（絞り込みをしないときの位置）。
    pub(super) fn shown_style(&self, row: u64, col: u32) -> (Style, Option<yy_sheet::cond::Icon>) {
        let mut st = self.sheet().styles.at(row, col);
        let out = self.looks.view.as_ref().and_then(|v| v.1.get(row, col));
        if let Some(o) = out {
            st.apply(&o.style);
        }
        (st, out.and_then(|o| o.icon))
    }

    /// 描くセルを作る。`width` は幅（DIP）、`tall` は高くした行か（Excel の寸法でないシートで折り返す）。
    pub(super) fn compose(
        &self,
        row: u64,
        col: u32,
        width: f32,
        tall: bool,
        tables: &Tables<'_>,
    ) -> Cell {
        let s = self.sheet();
        let sys = self.sys();
        let v = s
            .get(&self.ctx, row, col)
            .unwrap_or(Value::Error(yy_sheet::CellError::Value));
        let st = self.full_style(row, col, tables);
        let m = &st.more;
        let size = m.size.filter(|z| *z > 0.0);
        let out = match &self.looks.view {
            Some((_, view)) => view.get(s.source_row(row), col),
            None => None,
        };
        let mut cell = Cell {
            used: !v.is_empty(),
            table_head: s.base.is_none() && matches!(s.place(row, col), yy_sheet::Place::Header(_)),
            fill: st.fill_rgb().map(rgb),
            bold: st.bold.unwrap_or(false),
            italic: st.italic.unwrap_or(false),
            font: m.font.clone().filter(|f| !f.is_empty()),
            size,
            underline: m.underline.unwrap_or(Underline::None),
            strike: m.strike.unwrap_or(false),
            script: m.script.unwrap_or_default(),
            valign: m.valign.unwrap_or_else(|| match &s.base {
                Some(b) => b.font.valign,
                None if tall => VAlign::Top,
                None => VAlign::Center,
            }),
            wrap: m.wrap.unwrap_or(s.base.is_none() && tall),
            shrink: m.shrink.unwrap_or(false),
            indent: m.indent.unwrap_or(0),
            rotation: m.rotation.unwrap_or(0),
            pattern: m.pattern.clone().filter(|p| *p != Pattern::Plain),
            diagonal: m.diagonal,
            bar: out.and_then(|o| o.bar),
            icon: out.and_then(|o| o.icon),
            ..Cell::default()
        };
        let src = s.source_row(row);
        if let Some((_, _, c)) = &self.looks.sparks {
            cell.spark = c.get((src, col)).cloned();
        }
        cell.note = s.extra.notes.get(&(src, col)).map(|n| !n.posts.is_empty());
        cell.drop = s
            .filter_button(src, col)
            .or_else(|| self.pivot_button(src, col).map(|b| (b.0, b.1)))
            .map(|(filtered, sorted)| ButtonState { filtered, sorted });
        for (side, b) in cell.borders.iter_mut().enumerate() {
            *b = st.line(side).map(|l| {
                let c = if l.color == NO_COLOR { 0 } else { l.color };
                (l.style, rgb(c))
            });
        }
        let fmt = st.num_fmt.clone().or_else(|| self.format_of(row, col));
        let chars = match &s.base {
            Some(b) => {
                let digit = b.digit * size.map_or(1.0, |z| z / b.font.size.max(1.0));
                (width / self.scale() - 5.0) / digit
            }
            None => self.painter.col_chars(width),
        };
        let shown = display(&v, fmt.as_deref(), chars, sys, s.base.is_some());
        cell.align = match st.align {
            None | Some(HAlign::General) => match cell.rotation {
                0 => shown.align,
                255 => HAlign::Center,
                1..90 | 180 => HAlign::Left,
                _ => HAlign::Right,
            },
            Some(a) => a,
        };
        // 表示形式の色（[赤] など）が書式の文字の色より優先（Excel と同じ）
        cell.color = shown.color.or(st.color_rgb().map(rgb));
        cell.number = matches!(v, Value::Number(_));
        cell.spill = matches!(v, Value::Text(_));
        cell.stretch = shown.stretch;
        cell.text = shown.text;
        if !self.pages.on
            && let Some(closed) = self.pivot_mark(src, col)
        {
            cell.text = format!("{} {}", if closed { "⊞" } else { "⊟" }, cell.text);
        }
        if out.is_some_and(|o| o.hide_value) {
            cell.text.clear();
        }
        if let Value::Text(t) = &v
            && let Some(rich) = s.rich.get(&(s.source_row(row), col))
            && rich.text == *t
            && *cell.text == **t
        {
            cell.runs = rich.runs.clone();
        }
        if let Value::Text(t) = &v
            && let Some(ruby) = s.rubies.get(&(s.source_row(row), col))
            && ruby.look.show
            && ruby.text == *t
            && *cell.text == **t
        {
            cell.ruby = Some(ruby.clone());
        }
        cell
    }

    /// 結合の見えている位置（格子の左上から）。
    fn span_place(&self, m: &Rect, frozen: (bool, bool)) -> (f32, f32, f32, f32) {
        (
            self.col_x(m.left, frozen.1),
            self.row_y(m.top, frozen.0),
            self.cols_width(m.left, m.right.saturating_add(1)),
            self.rows_height(m.top, m.bottom.saturating_add(1)),
        )
    }

    /// 見えているセルの見え方を作る。
    pub(super) fn draw_cells(&mut self) -> Vec<Pane> {
        let (nr, nc) = self.fixed;
        let mut out = Vec::new();
        for (rows, top) in [(0..nr, true), (nr..self.rows.len(), false)] {
            for (cols, left) in [(0..nc, true), (nc..self.cols.len(), false)] {
                if !rows.is_empty() && !cols.is_empty() {
                    out.push(self.draw_pane(rows.clone(), cols, (top, left)));
                }
            }
        }
        out
    }

    /// 固定した枠で分けた 1 つの部分（`frozen` は、行・列が固定した側か）。
    fn draw_pane(
        &mut self,
        at_rows: std::ops::Range<usize>,
        at_cols: std::ops::Range<usize>,
        frozen: (bool, bool),
    ) -> Pane {
        let rows = self.rows[at_rows.clone()].to_vec();
        let cols = self.cols[at_cols.clone()].to_vec();
        let (l, r) = (cols[0].0, cols[cols.len() - 1].0);
        let area = Rect::new(rows[0].0, l, rows[rows.len() - 1].0, r);
        let s = self.sheet();
        let merges: Vec<Rect> = if s.view.rows.is_some() {
            Vec::new()
        } else {
            s.merges
                .iter()
                .filter(|m| m.intersects(&area))
                .copied()
                .collect()
        };
        if !s.conds.is_empty() {
            let mut at: Vec<(u64, u32)> = Vec::new();
            for &(row, ..) in &rows {
                let src = s.source_row(row);
                at.extend(cols.iter().map(|c| (src, c.0)));
            }
            at.extend(merges.iter().map(|m| (m.top, m.left)));
            self.refresh_conds(&at);
        } else {
            self.looks.view = None;
        }
        let at: Vec<(u64, u32)> = if self.sheet().extra.sparks.is_empty() {
            Vec::new()
        } else {
            let s = self.sheet();
            let own = rows.iter().map(|r| s.source_row(r.0));
            own.flat_map(|r| cols.iter().map(move |c| (r, c.0)))
                .chain(merges.iter().map(|m| (m.top, m.left)))
                .collect()
        };
        self.refresh_sparks(at.into_iter());
        self.table_looks(&area);
        self.refresh_pivots();
        let tables = self.tables_in(&area);
        let tall = |h: f32| h > self.painter.row_h * 1.2;
        let mut cells = Vec::with_capacity(rows.len());
        let mut outside = Vec::new();
        for (ri, &(row, _, rh)) in rows.iter().enumerate() {
            let line: Vec<Cell> = cols
                .iter()
                .map(|&(col, _, cw)| {
                    let mut c = self.compose(row, col, cw, tall(rh), &tables);
                    if merges.iter().any(|m| m.contains(row, col)) {
                        c = Cell {
                            covered: true,
                            borders: c.borders,
                            ..Cell::default()
                        };
                    }
                    c
                })
                .collect();
            // 左の外の文字が、空のセルへ続いているか
            if line.first().is_some_and(|c| !c.used && !c.covered) && !frozen.1 && l > 0 {
                let stop = l.saturating_sub(OUTSIDE_COLS);
                for col in (stop..l).rev() {
                    if self.merged(row, col).is_some() {
                        break;
                    }
                    match self.sheet().get(&self.ctx, row, col) {
                        Ok(Value::Empty) => continue,
                        Ok(Value::Text(_)) if !self.sheet().col_hidden(col) => {
                            let w = self.col_dip(col);
                            let c = self.compose(row, col, w, tall(rh), &tables);
                            if !c.wrap {
                                outside.push((ri, cols[0].1 - self.cols_width(col, l), w, c));
                            }
                        }
                        _ => {}
                    }
                    break;
                }
            }
            cells.push(line);
        }
        let spans = merges
            .iter()
            .filter_map(|m| {
                let at = self.span_place(m, frozen);
                (at.2 > 0.0 && at.3 > 0.0).then(|| Span {
                    range: (m.top, m.left, m.bottom, m.right),
                    at,
                    cell: self.compose(m.top, m.left, at.2, tall(at.3), &tables),
                })
            })
            .collect();
        Pane {
            rows: at_rows,
            cols: at_cols,
            cells,
            spans,
            outside,
        }
    }

    /// 文字の大きさを測るための、中身のない場面。
    fn blank_scene(&self) -> Scene<'_> {
        Scene {
            cols: &[],
            rows: &[],
            header_w: 0.0,
            cells: &[],
            sel: (0, 0, 0, 0),
            active: (0, 0),
            editing: false,
            row_labels: &[],
            buttons: &[],
            col_types: &[],
            marks: &[],
            point: None,
            fill: None,
            clip: None,
            handle: false,
            fill_button: None,
            excel: self.sheet().base.is_some(),
            font: self.sheet_font(),
            indent: 0.0,
            no_grid: false,
            spans: &[],
            outside: &[],
            ..Scene::default()
        }
    }

    /// シートの標準のフォント。
    pub(super) fn sheet_font(&self) -> Option<(&str, f32)> {
        self.sheet()
            .base
            .as_ref()
            .map(|b| (b.font.name.as_str(), b.font.size))
    }

    /// 標準のフォントの名前（画面に出すもの）と大きさ。
    pub(super) fn base_font(&self) -> (String, f32) {
        let own = &self.config.sheet.font_family;
        match self.sheet_font() {
            Some((n, z)) if !n.is_empty() => (n.to_owned(), z),
            f => {
                let own = if own.is_empty() { "Yu Gothic UI" } else { own };
                (own.to_owned(), f.map_or(11.0, |f| f.1))
            }
        }
    }

    /// インデント 1 つの幅（100% のときのピクセル）。
    pub(super) fn indent_px(&self) -> f32 {
        // 標準のフォントの空白 3 つ分
        let s = Scene {
            indent: 0.0,
            ..self.blank_scene()
        };
        let c = Cell {
            text: "   ".into(),
            ..Cell::default()
        };
        let w = self.painter.cell_size(&s, &c, None).0 / self.scale();
        (w / 3.0).round() * 3.0
    }

    /// 文字の大きさを測る場面（インデントの幅も入れる）。
    pub(super) fn fit_scene(&self) -> Scene<'_> {
        Scene {
            indent: self.indent_px(),
            ..self.blank_scene()
        }
    }

    /// 行の中身が入る高さ（既定の何倍か）。
    pub(super) fn fit_lines(&self, row: u64) -> f32 {
        let cols = self.sheet().extent().1.min(512);
        let scene = self.fit_scene();
        let mut high = 0.0f32;
        for col in 0..cols {
            if self.sheet().col_hidden(col) || self.merged(row, col).is_some() {
                continue;
            }
            if !matches!(self.sheet().get(&self.ctx, row, col), Ok(v) if !v.is_empty()) {
                continue;
            }
            let w = self.col_dip(col);
            let mut c = self.compose(row, col, w, true, &Vec::new());
            if c.number && c.rotation == 0 {
                c.wrap = false;
            }
            high = high.max(self.painter.cell_size(&scene, &c, Some(w)).1);
        }
        let unit = self.row_px(1.0);
        let lines = match &self.sheet().base {
            // 標準の 1 行は、既定の高さに入る
            Some(_) => high / unit,
            None => {
                let probe = Cell {
                    text: "0".into(),
                    ..Cell::default()
                };
                let one = self.painter.cell_size(&scene, &probe, None).1.max(1.0);
                (high / one).round()
            }
        };
        if lines <= 1.05 {
            1.0
        } else {
            lines.min(yy_sheet::sheet::ROW_LINES_MAX)
        }
    }

    /// セルを 1 行で出したときの幅（DIP）。
    pub(super) fn natural_width(&self, row: u64, col: u32) -> f32 {
        let c = self.compose(row, col, 1.0e5, false, &Vec::new());
        let indent = f32::from(c.indent) * self.indent_px() * self.scale();
        self.painter.cell_size(&self.blank_scene(), &c, None).0 + indent
    }

    /// セルの書式（編集の欄のフォントに使う）。
    pub(super) fn cell_font(&self, row: u64, col: u32) -> (String, f32, bool, bool) {
        let st = self.sheet().style_at(row, col);
        let (name, size) = self.sheet_font().unwrap_or(("", 11.0));
        let name = st
            .more
            .font
            .as_deref()
            .filter(|f| !f.is_empty())
            .unwrap_or(name);
        (
            name.to_owned(),
            st.more.size.filter(|z| *z > 0.0).unwrap_or(size),
            st.bold.unwrap_or(false),
            st.italic.unwrap_or(false),
        )
    }

    /// 開いたファイルに高さのない行のうち、折り返し・大きい文字のある行の高さを決める（Excel と同じ）。
    pub(super) fn fit_new_rows(&mut self) {
        for i in 0..self.doc.book.sheets.len() {
            self.sheet = i;
            let s = self.sheet();
            let Some(base) = &s.base else { continue };
            if base.row_set {
                continue;
            }
            let size = base.font.size;
            let mut rows: Vec<u64> = s
                .cells
                .keys()
                .take(FIT_CELLS)
                .filter(|(r, c)| {
                    if s.row_heights.contains_key(r) || s.row_hidden(*r) {
                        return false;
                    }
                    let m = s.styles.at(*r, *c).more;
                    m.wrap == Some(true)
                        || m.size.is_some_and(|z| z > size)
                        || m.rotation.is_some_and(|a| a != 0)
                })
                .map(|(r, _)| *r)
                .collect();
            let ruby = s.rubies.iter().filter(|(_, x)| x.look.show);
            let ruby = ruby.map(|(&(r, _), _)| r).take(FIT_CELLS);
            rows.extend(ruby.filter(|r| !s.row_heights.contains_key(r) && !s.row_hidden(*r)));
            rows.sort_unstable();
            rows.dedup();
            let fit: Vec<(u64, f32)> = rows
                .into_iter()
                .map(|r| (r, self.fit_lines(r)))
                .filter(|(_, l)| *l > 1.0)
                .collect();
            if fit.is_empty() {
                continue;
            }
            let s = &mut self.doc.book.sheets[i];
            let pins = s.pin_objects();
            for (r, l) in fit {
                s.set_row_lines(r, l);
            }
            s.unpin_objects(&pins);
        }
        self.sheet = 0;
    }

    // ---- 操作 ------------------------------------------------------------------------

    /// 選んだ行・列を隠す・表示する。
    pub(super) fn hide(&mut self, rows: bool, hide: bool) {
        self.end_edit(true);
        let (t, l, b, r) = self.selection();
        let sheet = self.sheet;
        let s = self.sheet();
        let mut list: Vec<(u64, u64)> = Vec::new();
        if !rows {
            list.push((u64::from(l), u64::from(r)));
        } else if s.view.rows.is_none() {
            list.push((t, b));
        } else {
            list.extend(self.selected_rows().iter().map(|&r| {
                let r = s.source_row(r);
                (r, r)
            }));
        }
        if !hide {
            // 隣の隠れた行・列も表示する（1 行だけ選んで、その前後を出せるように）
            let hidden = |n: u64| {
                if rows {
                    s.hidden_rows.find(n).or(s.filtered_rows.find(n))
                } else {
                    s.hidden_cols.find(n)
                }
            };
            for x in &mut list {
                if let Some((a, _)) = x.0.checked_sub(1).and_then(hidden) {
                    x.0 = a;
                }
                if let Some((_, b)) = hidden(x.1 + 1) {
                    x.1 = b;
                }
            }
        }
        let all = if rows { EXCEL_ROWS } else { 16_384 };
        if hide && list.iter().any(|x| x.0 == 0 && x.1 + 1 >= all) {
            info_box(self.frame, "すべてを非表示にはできません。");
            return;
        }
        let _ = self.doc.edit(|bk, _| {
            let s = &mut bk.sheets[sheet];
            let pins = s.pin_objects();
            for (a, b) in list {
                if rows {
                    s.hide_rows(a, b, hide);
                } else {
                    s.hide_cols(a as u32, b.min(16_383) as u32, hide);
                }
            }
            s.unpin_objects(&pins);
            Ok(())
        });
        self.after_edit();
    }

    /// 選択範囲を結合する（`center` なら中央に寄せる）。
    pub(super) fn merge_cells(&mut self, center: bool) {
        self.end_edit(true);
        let (t, l, b, r) = self.selection();
        let rect = Rect::new(t, l, b, r);
        let s = self.sheet();
        if s.view.rows.is_some() {
            info_box(
                self.frame,
                "絞り込み・並べ替えの表示中はセルを結合できません。解除してから行ってください。",
            );
            return;
        }
        let in_table = |d: &TableDef| {
            let t = &d.table;
            Rect::new(t.r0, t.c0, t.r1, t.c1()).intersects(&rect)
        };
        if s.tables.iter().any(in_table) {
            info_box(self.frame, "テーブルの中のセルは結合できません。");
            return;
        }
        // 値が 2 つ以上あれば確かめる
        let (rows, cols) = s.extent();
        let mut values = 0;
        'all: for row in t..=b.min(rows.saturating_sub(1)) {
            for col in l..=r.min(cols.saturating_sub(1)) {
                if s.get(&self.ctx, row, col).is_ok_and(|v| !v.is_empty()) {
                    values += 1;
                    if values > 1 {
                        break 'all;
                    }
                }
            }
        }
        if values > 1 {
            let ok = unsafe {
                MessageBoxW(
                    Some(self.frame),
                    w!("セルを結合すると、左上の値だけが残り、ほかの値は消えます。続けますか？"),
                    w!("yysheet"),
                    MB_OKCANCEL | MB_ICONWARNING,
                )
            };
            if ok != IDOK {
                return;
            }
        }
        let sheet = self.sheet;
        let res = self.doc.edit(|bk, ctx| {
            let s = &mut bk.sheets[sheet];
            s.merge(ctx, rect)?;
            if center {
                s.styles.set(
                    rect,
                    Style {
                        align: Some(HAlign::Center),
                        ..Style::default()
                    },
                );
            }
            Ok(())
        });
        if let Err(e) = res {
            error_box(self.frame, &format!("結合できませんでした: {e}"));
        }
        self.select((t, l), (t, l));
        self.after_edit();
    }

    /// 選択範囲の結合を解く。
    pub(super) fn unmerge_cells(&mut self) {
        self.end_edit(true);
        let (t, l, b, r) = self.selection();
        let rect = Rect::new(t, l, b, r);
        if !self.cuts_merges(&rect) {
            return;
        }
        let sheet = self.sheet;
        let _ = self.doc.edit(|bk, _| {
            bk.sheets[sheet].unmerge(&rect);
            Ok(())
        });
        self.after_edit();
    }

    /// 結合したセルにかかる貼り付け・フィルを断る。断ったら `true`。
    pub(super) fn refuse_merged(&self, r: &Rect) -> bool {
        let hit = self.cuts_merges(r);
        if hit {
            info_box(
                self.frame,
                "結合したセルのある範囲には行えません。結合を解いてから行ってください。",
            );
        }
        hit
    }
}

/// 色のあるシートの見出しを描く（選んでいるシートは白い地に色の線、ほかは色で塗る）。
pub(super) fn draw_tab(a: &App, d: &DRAWITEMSTRUCT) {
    use windows::Win32::Graphics::Gdi::{
        CreateSolidBrush, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DrawTextW, FillRect,
        SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    };
    // 最後の見出しは「シートを追加」
    let shown = a.shown_sheets();
    let sheet = shown.get(d.itemID as usize);
    let sheet = sheet.map(|n| &a.doc.book.sheets[*n]);
    let (tab, name) = sheet.map_or((None, tabsui::PLUS), |s| (s.tab, &*s.name));
    let selected = d.itemState.0 & ODS_SELECTED.0 != 0;
    let gdi = |c: u32| COLORREF((c & 0xFF) << 16 | c & 0xFF00 | c >> 16 & 0xFF);
    let back = match tab {
        Some(c) if !selected => c,
        _ if selected => 0xFF_FFFF,
        _ => 0xF0_F0F0,
    };
    // 濃い色の上は白い文字
    let light = (back >> 16 & 0xFF) * 3 + (back >> 8 & 0xFF) * 6 + (back & 0xFF);
    let paint = |rc: &RECT, c: u32| unsafe {
        let b = CreateSolidBrush(gdi(c));
        FillRect(d.hDC, rc, b);
        let _ = DeleteObject(HGDIOBJ(b.0));
    };
    let mut rc = d.rcItem;
    paint(&rc, back);
    if let Some(c) = tab.filter(|_| selected) {
        let line = RECT {
            top: rc.bottom - (rc.bottom - rc.top) / 7,
            ..rc
        };
        paint(&line, c);
    }
    let mut text: Vec<u16> = name.encode_utf16().collect();
    unsafe {
        let old = SelectObject(d.hDC, HGDIOBJ(a.ui_font.0));
        SetBkMode(d.hDC, TRANSPARENT);
        SetTextColor(d.hDC, gdi(if light < 1300 { 0xFF_FFFF } else { 0 }));
        DrawTextW(
            d.hDC,
            &mut text,
            &mut rc,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(d.hDC, old);
    }
}

//! 印刷: ページの作成・印刷（PDF も）。設定のダイアログは `pageui`、プレビューは `previewui`。

use std::collections::HashSet;

use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Graphics::Gdi::{
    DEVMODEA, DEVMODEW, DM_COPIES, DM_IN_BUFFER, DM_IN_PROMPT, DM_ORIENTATION, DM_OUT_BUFFER,
    DM_PAPERSIZE,
};
use windows::Win32::Graphics::Printing::PrintTicket::{
    PTCloseProvider, PTConvertDevModeToPrintTicket, PTOpenProvider, kPTJobScope,
};
use windows::Win32::Graphics::Printing::{
    ClosePrinter, DocumentPropertiesW, EnumPrintersW, OpenPrinterW, PRINTER_ENUM_CONNECTIONS,
    PRINTER_ENUM_LOCAL, PRINTER_HANDLE, PRINTER_INFO_4W,
};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{IStream, STGM_CREATE, STGM_READWRITE, STREAM_SEEK_SET};
use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;

use yy_sheet::extra::Print;
use yy_sheet::page::{self, Page, Plan, Sizes, Values};
use yy_sheet::style::{LineStyle, Rect};
use yy_sheet::xlsx::headpic;

use super::form::Form;
use super::paint::{Band, ChartBox, HeadArt, Heads, NoteLine, PageArt, PrintJob};
use super::*;
use crate::term::printer::{PDF_PRINTER, default_printer};

/// メモの印刷の仕方（`.xlsx` の値）。
pub(super) const AT_END: &str = "atEnd";
pub(super) const DISPLAYED: &str = "asDisplayed";

/// 文字がはみ出す列を探す行の数。
const SPILL_ROWS: u64 = 5000;

/// 印刷するもの。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum What {
    #[default]
    Sheet,
    Book,
    Selection,
}

/// 画面に出す改ページの線（行か・位置・手動か）。
type Breaks = Vec<(bool, u64, bool)>;

/// 印刷の状態。
#[derive(Default)]
pub(super) struct State {
    /// ページを作っている間は、画面の固定した枠などを使わない
    pub(super) on: bool,
    painter: Option<GridPainter>,
    pub(super) preview: super::previewui::Preview,
    /// 画面に出す改ページ（文書の番号・シート・線）
    pub(super) show_breaks: bool,
    breaks: Option<((u64, u64), usize, Breaks)>,
    /// 前に選んだプリンターと、その設定
    printer: Option<String>,
    mode: Option<(String, Vec<u8>)>,
}

/// 1 枚のシートのページ。
pub(super) struct SheetPages {
    sheet: usize,
    print: Print,
    plan: Plan,
    /// はじめのページの番号
    first: i64,
    /// 印刷する範囲の右端
    right: u32,
    /// 表のあとに出す、メモの一覧のページ
    notes: Vec<Vec<NoteLine>>,
}

impl SheetPages {
    fn len(&self) -> usize {
        self.plan.pages.len() + self.notes.len()
    }
}

/// 印刷するページの全体。
pub(super) struct Pages {
    pub(super) sheets: Vec<SheetPages>,
}

impl Pages {
    pub(super) fn len(&self) -> usize {
        self.sheets.iter().map(SheetPages::len).sum()
    }

    fn at(&self, mut n: usize) -> Option<(&SheetPages, usize)> {
        for s in &self.sheets {
            if n < s.len() {
                return Some((s, n));
            }
            n -= s.len();
        }
        None
    }
}

impl App {
    /// 100% の大きさで、画面とは別の描画の道具を使って `f` を動かす。
    fn with_page<R>(&mut self, sheet: usize, f: impl FnOnce(&mut App) -> R) -> Option<R> {
        let mut painter = match self.pages.painter.take() {
            Some(p) => p,
            None => GridPainter::new(&self.config.sheet.font_family, 11.0, 96).ok()?,
        };
        std::mem::swap(&mut painter, &mut self.painter);
        let looks = std::mem::take(&mut self.looks);
        let charts = std::mem::take(&mut self.charts);
        let drag = self.drag.take();
        let old = (
            std::mem::replace(&mut self.sheet, sheet),
            std::mem::take(&mut self.rows),
            std::mem::take(&mut self.cols),
            (self.top, self.left, self.fixed, self.split),
            (self.header_w, self.size_px),
        );
        self.pages.on = true;
        self.fixed = (0, 0);
        self.split = (0.0, 0.0);
        self.header_w = 0.0;
        let r = f(self);
        self.pages.on = false;
        (self.sheet, self.rows, self.cols) = (old.0, old.1, old.2);
        (self.top, self.left, self.fixed, self.split) = old.3;
        (self.header_w, self.size_px) = old.4;
        self.drag = drag;
        self.charts = charts;
        self.looks = looks;
        std::mem::swap(&mut painter, &mut self.painter);
        self.pages.painter = Some(painter);
        Some(r)
    }

    /// 印刷する設定（絞り込み・並べ替えの表示中は、行の位置を使うものを除く）。
    fn print_settings(&self) -> Print {
        let mut p = self.sheet().extra.print.clone();
        if self.sheet().view.rows.is_some() {
            p.area.clear();
            p.row_breaks.clear();
            p.title_rows = None;
        }
        p.row_breaks.sort_unstable();
        p.col_breaks.sort_unstable();
        p
    }

    /// 印刷範囲を決めていないときに印刷する範囲（値・図・罫線や塗りのある所）。
    fn used_area(&mut self) -> Option<Rect> {
        let s = self.sheet();
        let (mut rows, mut cols) = s.extent();
        let corners = s.charts.iter().map(|c| &c.to);
        for c in corners.chain(s.shapes.iter().map(|o| &o.to)) {
            rows = rows.max(c.row + 1);
            cols = cols.max(c.col + 1);
        }
        if s.extra.print.notes == DISPLAYED {
            let shown = |n: &&Arc<yy_sheet::extra::Note>| n.shown && n.posts.is_empty();
            for ((row, col), n) in s.extra.notes.iter().filter(|(_, n)| shown(n)) {
                let f = n.frame(*row);
                rows = rows.max(row.saturating_add_signed(i64::from(f[3].0)) + 1);
                cols = cols.max(col.saturating_add_signed(f[2].0) + 1);
            }
        }
        for m in s.merges.iter() {
            rows = rows.max(m.bottom + 1);
            cols = cols.max(m.right + 1);
        }
        if s.view.rows.is_none() {
            for l in s.styles.layers().iter().filter(|l| !l.clear) {
                let seen = l.style.fill_rgb().is_some()
                    || (0..4).any(|i| l.style.line(i).is_some_and(|b| b.style != LineStyle::None));
                // 行・列の全体の書式は、ページを増やさない
                if seen && l.rect.bottom < 1_048_575 && l.rect.right < 16_383 {
                    rows = rows.max(l.rect.bottom + 1);
                    cols = cols.max(l.rect.right + 1);
                }
            }
        }
        if rows == 0 || cols == 0 {
            return None;
        }
        let (rows, mut cols) = (rows.min(1_048_576), cols.min(16_384));
        // 右へはみ出す文字の列まで
        let used = self.sheet().extent().1;
        for row in 0..rows.min(SPILL_ROWS) {
            let last = (0..used.min(512))
                .rev()
                .find(|c| matches!(self.sheet().get(&self.ctx, row, *c), Ok(v) if !v.is_empty()));
            let Some(c) = last else { continue };
            if !matches!(self.sheet().get(&self.ctx, row, c), Ok(Value::Text(_)))
                || self.merged(row, c).is_some()
            {
                continue;
            }
            let mut need = self.text_reach(row, c);
            let mut at = c;
            while need > 0.0 && at < 16_383 {
                need -= self.col_dip(at);
                at += 1;
            }
            cols = cols.max(at);
        }
        Some(Rect::new(0, 0, rows - 1, cols - 1))
    }

    fn plan_sheet(&mut self, only: Option<Rect>) -> Option<(Print, Plan, u32)> {
        let mut print = self.print_settings();
        if self.chart_sheet() {
            let plan = Plan {
                scale: 1.0,
                pages: vec![Page {
                    rows: (0, 0),
                    cols: (0, 0),
                    title_rows: None,
                    title_cols: None,
                }],
                ..Plan::default()
            };
            return Some((print, plan, 0));
        }
        let areas = if let Some(r) = only {
            print.title_rows = None;
            print.title_cols = None;
            vec![r]
        } else {
            let used = self.used_area();
            if print.area.is_empty() {
                vec![used?]
            } else {
                // 行全体・列全体の範囲は、使っている所まで
                let used = used.unwrap_or(Rect::new(0, 0, 0, 0));
                let fit = |r: &Rect| Rect {
                    bottom: if r.bottom >= 1_048_575 {
                        used.bottom.max(r.top)
                    } else {
                        r.bottom
                    },
                    right: if r.right >= 16_383 {
                        used.right.max(r.left)
                    } else {
                        r.right
                    },
                    ..*r
                };
                print.area.iter().map(fit).collect()
            }
        };
        let heads = if print.headings {
            let last = areas.iter().map(|a| a.bottom + 1).max().unwrap_or(1);
            (self.page_head_w(last), self.painter.row_h)
        } else {
            (0.0, 0.0)
        };
        let sizes = Sizes {
            row: &|r| {
                let s = self.sheet();
                if s.row_hidden(s.source_row(r)) {
                    0.0
                } else {
                    self.row_dip(r)
                }
            },
            col: &|c| self.col_dip(c),
            heads,
        };
        let plan = page::plan(&print, &areas, &sizes);
        let right = areas.iter().map(|a| a.right).max().unwrap_or(0);
        Some((print, plan, right))
    }

    /// セルの文字が、列の左端から届く幅（折り返すセルなどは 0）。
    fn text_reach(&mut self, row: u64, col: u32) -> f32 {
        let w = self.col_dip(col);
        let scene = self.fit_scene();
        let c = self.compose(row, col, w, false, &Vec::new());
        if c.wrap
            || c.shrink
            || c.rotation != 0
            || !matches!(c.align, HAlign::General | HAlign::Left)
        {
            return 0.0;
        }
        self.painter.cell_size(&scene, &c, None).0
    }

    /// プレビューの紙を描く（`at`・`zoom` は画面の点）。
    pub(super) fn paint_paper(
        &mut self,
        h: HWND,
        size: (u32, u32),
        art: Option<&PageArt>,
        at: (f32, f32),
        zoom: f32,
    ) {
        if let Some(p) = &mut self.pages.painter
            && let Err(e) = p.paint_page(h, size, art, at, zoom)
        {
            set_status(&format!(
                "描画できません: {}",
                crate::util::describe_error(&e)
            ));
        }
    }

    pub(super) fn resize_paper(&mut self, h: HWND) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(h, &mut rc);
        }
        if let Some(p) = &mut self.pages.painter {
            p.resize_target(rc.right as u32, rc.bottom as u32);
        }
    }

    /// プレビューのウィンドウを開いた・閉じた。
    pub(super) fn forget_paper(&mut self) {
        if let Some(p) = &mut self.pages.painter {
            p.forget_target();
        }
    }

    fn page_head_w(&self, last: u64) -> f32 {
        let digits = last.to_string().len().max(3) as f32;
        (digits * self.painter.char_w + 14.0).round()
    }

    /// ページに分ける。
    pub(super) fn make_pages(&mut self, what: What) -> Pages {
        let list: Vec<usize> = match what {
            What::Book => (0..self.doc.book.sheets.len())
                .filter(|i| self.doc.book.sheets[*i].extra.state == yy_sheet::extra::State::Shown)
                .collect(),
            _ => vec![self.sheet],
        };
        let (t, l, b, r) = self.selection();
        let only = (what == What::Selection).then(|| Rect::new(t, l, b, r));
        let mut out = Pages { sheets: Vec::new() };
        let mut next = 1i64;
        for sheet in list {
            let made = self.with_page(sheet, |a| {
                let (print, plan, right) = a.plan_sheet(only)?;
                let notes = a.note_pages(&print, &plan);
                Some((print, plan, right, notes))
            });
            let Some((print, plan, right, notes)) = made.flatten() else {
                continue;
            };
            let first = print.first_page.map_or(next, i64::from);
            next = first + (plan.pages.len() + notes.len()) as i64;
            out.sheets.push(SheetPages {
                notes,
                sheet,
                print,
                plan,
                first,
                right,
            });
        }
        out
    }

    /// 改ページの線（表示しているシート）。
    pub(super) fn break_marks(&mut self) -> Vec<(bool, u64, bool)> {
        if !self.pages.show_breaks || self.chart_sheet() {
            return Vec::new();
        }
        let key = (self.doc.stamp(), self.sheet);
        if let Some((s, i, list)) = &self.pages.breaks
            && (*s, *i) == key
        {
            return list.clone();
        }
        let sheet = self.sheet;
        let made = self.with_page(sheet, |a| a.plan_sheet(None)).flatten();
        let mut list = Vec::new();
        if let Some((print, plan, _)) = made {
            let own = print.fit.is_none();
            let rows: HashSet<u64> = print.row_breaks.iter().copied().collect();
            let cols: HashSet<u32> = print.col_breaks.iter().copied().collect();
            let ends = plan.pages.iter().map(|p| (p.rows.1 + 1, p.cols.1 + 1));
            let last = ends.fold((0, 0), |a, b| (a.0.max(b.0), a.1.max(b.1)));
            let r = plan.row_starts.iter().filter(|r| **r > 0);
            list.extend(r.map(|r| (true, *r, own && rows.contains(r))));
            let c = plan.col_starts.iter().filter(|c| **c > 0);
            list.extend(c.map(|c| (false, u64::from(*c), own && cols.contains(c))));
            list.push((true, last.0, false));
            list.push((false, u64::from(last.1), false));
        }
        self.pages.breaks = Some((key.0, key.1, list.clone()));
        list
    }

    /// 印刷する 1 ページの中身を作る（`n` は 0 から）。
    pub(super) fn page_art(&mut self, pages: &Pages, n: usize) -> Option<PageArt> {
        let (s, i) = pages.at(n)?;
        let total = pages.len() as i64;
        let values = self.head_values(s, i, total);
        self.with_page(s.sheet, |a| a.make_art(s, i, &values))
    }

    fn head_values(&self, s: &SheetPages, i: usize, total: i64) -> Values {
        let path = self.doc.path.as_deref();
        let n = now();
        Values {
            page: s.first + i as i64,
            pages: total,
            date: format!("{}/{}/{}", n.year, n.month, n.day),
            time: format!("{}:{:02}", n.hour, n.minute),
            file: path
                .and_then(|p| p.file_name())
                .map_or("無題".into(), |n| n.to_string_lossy().into_owned()),
            folder: path
                .and_then(|p| p.parent())
                .map_or(String::new(), |p| format!("{}\\", p.display())),
            sheet: self.doc.book.sheets[s.sheet].name.to_string(),
        }
    }

    fn make_art(&mut self, s: &SheetPages, i: usize, values: &Values) -> PageArt {
        let p = &s.print;
        let paper = page::paper_size(p);
        let m = page::margins(p);
        let scale = s.plan.scale;
        let room = (
            (paper.0 - m[0] - m[1]).max(1.0),
            (paper.1 - m[2] - m[3]).max(1.0),
        );
        let mut art = PageArt {
            paper,
            scale,
            font: self.sheet_font().map(|f| (f.0.to_owned(), f.1)),
            excel: self.sheet().base.is_some(),
            indent: self.indent_px(),
            grid: p.grid,
            only_pictures: self.chart_sheet(),
            ..PageArt::default()
        };
        self.page_edges(s, i, values, &mut art);
        if let Some(n) = i.checked_sub(s.plan.pages.len()) {
            art.notes.clone_from(&s.notes[n]);
            return art;
        }
        if art.only_pictures {
            art.scale = 1.0;
            self.size_px = (room.0 as i32, room.1 as i32);
            self.place_charts();
            art.bands.push(Band {
                at: (m[0], m[2]),
                size: room,
                charts: std::mem::take(&mut self.painter.charts),
                ..Band::default()
            });
            return art;
        }
        let page = s.plan.pages[i];
        let heads = if p.headings {
            (self.page_head_w(page.rows.1 + 1), self.painter.row_h)
        } else {
            (0.0, 0.0)
        };
        art.head_w = heads.0;
        let rows = [page.title_rows, Some(page.rows)];
        let cols = [page.title_cols, Some(page.cols)];
        let high = rows.map(|r| r.map_or(0.0, |r| self.rows_height(r.0, r.1 + 1)));
        let wide = cols.map(|c| c.map_or(0.0, |c| self.cols_width(c.0, c.1 + 1)));
        let all = (
            (heads.0 + wide[0] + wide[1]) * scale,
            (heads.1 + high[0] + high[1]) * scale,
        );
        let left = m[0]
            + if p.center.0 {
                ((room.0 - all.0) / 2.0).max(0.0)
            } else {
                0.0
            };
        let top = m[2]
            + if p.center.1 {
                ((room.1 - all.1) / 2.0).max(0.0)
            } else {
                0.0
            };
        let mut y = heads.1;
        for (r, h) in rows.iter().zip(high) {
            let mut x = heads.0;
            for (k, (c, w)) in cols.iter().zip(wide).enumerate() {
                if let (Some(r), Some(c)) = (r, c) {
                    let mut b = self.make_band(*r, *c, p);
                    b.at = (left + x * scale, top + y * scale);
                    // いちばん右の列の文字は、余白までははみ出してよい
                    let edge = k == 1 && c.1 >= s.right && !p.grid;
                    let w = if edge { w.max(room.0 / scale - x) } else { w };
                    b.size = (w, h);
                    b.heads = (p.headings && x == heads.0, p.headings && y == heads.1);
                    art.bands.push(b);
                }
                x += w;
            }
            y += h;
        }
        art
    }

    /// 表の一部を描くものを作る。
    fn make_band(&mut self, rows: (u64, u64), cols: (u32, u32), p: &Print) -> Band {
        self.rows.clear();
        self.cols.clear();
        let mut y = 0.0;
        let mut r = self.next_row(rows.0);
        while r <= rows.1 {
            let h = self.row_dip(r);
            self.rows.push((r, y, h));
            y += h;
            r = self.next_row(r + 1);
        }
        let mut x = 0.0;
        for c in cols.0..=cols.1 {
            if !self.sheet().col_hidden(c) {
                let w = self.col_dip(c);
                self.cols.push((c, x, w));
                x += w;
            }
        }
        // 図の位置は、始めの行・列から測る
        (self.top, self.left) = (rows.0, cols.0);
        self.size_px = (
            x.ceil() as i32 + 1,
            (y + self.painter.row_h).ceil() as i32 + 1,
        );
        let mut panes = if self.rows.is_empty() || self.cols.is_empty() {
            Vec::new()
        } else {
            self.draw_cells()
        };
        for pane in &mut panes {
            let own = pane.cells.iter_mut().flatten();
            let spans = pane.spans.iter_mut().map(|s| &mut s.cell);
            for c in own
                .chain(spans)
                .chain(pane.outside.iter_mut().map(|o| &mut o.3))
            {
                for_paper(c, p);
            }
        }
        let charts: Vec<ChartBox> = if p.draft {
            Vec::new()
        } else {
            self.place_charts();
            std::mem::take(&mut self.painter.charts)
        };
        let mut charts = charts;
        if p.notes == DISPLAYED {
            self.paper_notes(&mut charts);
        }
        Band {
            rows: std::mem::take(&mut self.rows),
            cols: std::mem::take(&mut self.cols),
            panes,
            charts,
            ..Band::default()
        }
    }

    /// いつも表示しているメモの枠を、表の部分に足す。
    fn paper_notes(&self, out: &mut Vec<ChartBox>) {
        let s = self.sheet();
        if s.view.rows.is_some() {
            return;
        }
        let (dx, dy) = (
            -self.cols_width(0, self.left),
            -self.rows_height(0, self.top),
        );
        let (w, h) = (self.size_px.0 as f32, self.size_px.1 as f32);
        let shown = |n: &&Arc<yy_sheet::extra::Note>| n.shown && n.posts.is_empty();
        for ((row, col), n) in s.extra.notes.iter().filter(|(_, n)| shown(n)) {
            let f = n.frame(*row);
            let x = |i: usize| {
                let c = col.saturating_add_signed(f[i].0);
                dx + self.cols_width(0, c) + f[i].1 as f32
            };
            let y = |i: usize| {
                let r = row.saturating_add_signed(i64::from(f[i].0));
                dy + self.painter.row_h + self.rows_height(0, r) + f[i].1 as f32
            };
            let at = (x(0), y(1), x(2).max(x(0) + 20.0), y(3).max(y(1) + 12.0));
            // セルの右上から、枠の角へ引く線
            let from = (
                dx + self.cols_width(0, col + 1),
                dy + self.painter.row_h + self.rows_height(0, *row),
            );
            let all = (
                at.0.min(from.0),
                at.1.min(from.1),
                at.2.max(from.0),
                at.3.max(from.1),
            );
            if all.2 < 0.0 || all.3 < 0.0 || all.0 > w || all.1 > h {
                continue;
            }
            let to = if from.0 < at.0 { at.0 } else { at.2 };
            let mut items = vec![yy_sheet::shape::layout::Item::Line {
                points: vec![(from.0 - at.0, from.1 - at.1), (to - at.0, 0.0)],
                closed: false,
                width: 0.75,
                color: 0,
                alpha: 1.0,
                dash: Default::default(),
            }];
            items.extend(n.drawn((at.2 - at.0, at.3 - at.1)));
            out.push(ChartBox {
                at,
                clip: None,
                content: super::paint::Picture::Shape(Arc::new(items)),
                marks: None,
            });
        }
    }

    /// 表のあとに出す、メモの一覧（「シートの末尾」のとき）。
    fn note_pages(&self, p: &Print, plan: &Plan) -> Vec<Vec<NoteLine>> {
        let s = self.sheet();
        if p.notes != AT_END || self.chart_sheet() {
            return Vec::new();
        }
        let seen = |row: u64, col: u32| {
            plan.pages.iter().any(|p| {
                let mut rows = p.rows.0..=p.rows.1;
                (p.cols.0..=p.cols.1).contains(&col)
                    && if s.view.rows.is_some() {
                        rows.any(|r| s.source_row(r) == row)
                    } else {
                        rows.contains(&row)
                    }
            })
        };
        // （左の見出し, 文字）
        let mut parts: Vec<(&str, String)> = Vec::new();
        for ((row, col), n) in &s.extra.notes {
            if !seen(*row, *col) {
                continue;
            }
            if !parts.is_empty() {
                parts.push(("", String::new()));
            }
            parts.push(("セル:", format!("{}{}", yy_sheet::col_name(*col), row + 1)));
            if n.posts.is_empty() {
                parts.push(("メモ:", n.text.replace('\r', "")));
            }
            for (i, c) in n.posts.iter().enumerate() {
                let label = if i == 0 { "コメント:" } else { "返信:" };
                let time = super::cellui::local_time(&c.time);
                parts.push((label, format!("{}\n{}\n{time}", c.author, c.text)));
            }
        }
        if parts.is_empty() {
            return Vec::new();
        }
        let paper = page::paper_size(p);
        let m = page::margins(p);
        let font = self.sheet_font().map(|f| (f.0.to_owned(), f.1));
        let font = font.as_ref();
        let label = (parts.iter().map(|x| x.0).collect::<HashSet<_>>().iter())
            .map(|t| self.painter.note_width(t, font))
            .fold(0.0, f32::max);
        let left = m[0] + label;
        let x = left + 4.0;
        let step = self.row_px(1.0).max(8.0);
        let bottom = (paper.1 - m[3]).max(m[2] + step);
        let mut out = vec![Vec::new()];
        let mut y = m[2];
        for (label, text) in parts {
            let lines = self.painter.note_lines(&text, font, paper.0 - m[1] - x);
            for (i, text) in lines.into_iter().enumerate() {
                if y + step > bottom + 0.01 {
                    if out.len() >= page::MAX_PAGES {
                        return out;
                    }
                    out.push(Vec::new());
                    y = m[2];
                }
                let Some(page) = out.last_mut() else { break };
                let mut put = |at: f32, text: String, label: bool| {
                    if !text.is_empty() {
                        page.push(NoteLine {
                            at: (at, y),
                            text,
                            label,
                        });
                    }
                };
                if i == 0 {
                    put(left, label.to_owned(), true);
                }
                put(x, text, false);
                y += step;
            }
        }
        out
    }

    /// ヘッダーとフッター。
    fn page_edges(&self, s: &SheetPages, i: usize, values: &Values, art: &mut PageArt) {
        let p = &s.print;
        let m = page::margins(p);
        let kind = match () {
            _ if p.first && i == 0 => 2,
            _ if p.odd_even && values.page % 2 == 0 => 1,
            _ => 0,
        };
        let pair = &p.heads[kind];
        let images = headpic::list(self.sheet().extra.head_images.as_ref());
        let own = 0.7 * page::INCH as f32;
        let (l, r) = if p.no_align { (own, own) } else { (m[0], m[1]) };
        for (text, footer) in [(&pair.0, false), (&pair.1, true)] {
            if text.is_empty() {
                continue;
            }
            let mut pictures = [None, None, None];
            for x in &images {
                if x.at.page == kind && x.at.footer == footer {
                    pictures[x.at.side] = Some(HeadArt {
                        media: x.media.clone(),
                        size: x.size,
                        crop: x.crop,
                    });
                }
            }
            art.heads.push(Heads {
                pictures,
                runs: page::head_runs(text, values),
                sides: (l, art.paper.0 - r),
                edge: if footer { art.paper.1 - m[5] } else { m[4] },
                footer,
                scale: if p.no_scale { 1.0 } else { s.plan.scale },
            });
        }
    }
}

/// 画面だけのものを除き、白黒・エラーの出し方を当てる。
fn for_paper(c: &mut super::paint::Cell, p: &Print) {
    c.note = None;
    c.drop = None;
    c.table_head = false;
    let error = matches!(
        c.text.as_str(),
        "#N/A"
            | "#DIV/0!"
            | "#VALUE!"
            | "#REF!"
            | "#NAME?"
            | "#NUM!"
            | "#NULL!"
            | "#SPILL!"
            | "#CALC!"
    );
    if error {
        match p.errors.as_str() {
            "blank" => c.text.clear(),
            "dash" => c.text = "--".into(),
            "NA" => c.text = "#N/A".into(),
            _ => {}
        }
    }
    if p.mono {
        c.color = None;
        c.fill = None;
        c.pattern = None;
        c.bar = None;
        for b in c.borders.iter_mut().flatten() {
            b.1 = (0, 0, 0);
        }
    }
}

// ---- プリンター ------------------------------------------------------------------------------

/// 使えるプリンターの名前。
fn printers() -> Vec<String> {
    let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
    let (mut need, mut count) = (0u32, 0u32);
    unsafe {
        let _ = EnumPrintersW(flags, None, 4, None, &mut need, &mut count);
        if need == 0 {
            return Vec::new();
        }
        // 構造体の並びに合わせた置き場所
        let mut buf = vec![0u64; (need as usize).div_ceil(8)];
        let bytes = std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), need as usize);
        if EnumPrintersW(flags, None, 4, Some(bytes), &mut need, &mut count).is_err() {
            return Vec::new();
        }
        let list =
            std::slice::from_raw_parts(buf.as_ptr().cast::<PRINTER_INFO_4W>(), count as usize);
        list.iter()
            .filter_map(|p| p.pPrinterName.to_string().ok())
            .collect()
    }
}

/// プリンターの設定（`DEVMODEW`）。`from` を元にし、`ask` ならプリンターの設定の画面を出す。
fn dev_mode(
    printer: &str,
    from: Option<&[u8]>,
    change: impl FnOnce(&mut DEVMODEW),
    ask: Option<HWND>,
) -> Option<Vec<u8>> {
    let name = HSTRING::from(printer);
    unsafe {
        let mut h = PRINTER_HANDLE::default();
        OpenPrinterW(&name, &mut h, None).ok()?;
        let owner = ask.unwrap_or_default();
        let run = || {
            let n = DocumentPropertiesW(Some(owner), h, &name, None, None, 0);
            let n = usize::try_from(n)
                .ok()
                .filter(|n| *n >= size_of::<DEVMODEW>())?;
            let mut buf = vec![0u64; n.div_ceil(8)];
            let mode = buf.as_mut_ptr().cast::<DEVMODEW>();
            let get = DM_OUT_BUFFER.0;
            if DocumentPropertiesW(Some(owner), h, &name, Some(mode), None, get) < 0 {
                return None;
            }
            if let Some(f) = from.filter(|f| f.len() == n) {
                std::ptr::copy_nonoverlapping(f.as_ptr(), buf.as_mut_ptr().cast(), n);
            }
            change(&mut *mode);
            let mut flags = DM_IN_BUFFER.0 | DM_OUT_BUFFER.0;
            if ask.is_some() {
                flags |= DM_IN_PROMPT.0;
            }
            let r = DocumentPropertiesW(Some(owner), h, &name, Some(mode), Some(mode), flags);
            // 1 は OK、2 は取り消し
            (r == 1).then(|| std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), n).to_vec())
        };
        let out = run();
        let _ = ClosePrinter(h);
        out
    }
}

/// シートの用紙・向きを当てた、プリンターへの指示。
fn ticket(printer: &str, from: Option<&[u8]>, p: &Print, copies: u32) -> Option<IStream> {
    let mode = dev_mode(
        printer,
        from,
        |m| unsafe {
            let own = &mut m.Anonymous1.Anonymous1;
            own.dmOrientation = if p.landscape { 2 } else { 1 };
            own.dmPaperSize = if p.paper == 0 { 9 } else { p.paper as i16 };
            own.dmCopies = copies.clamp(1, 9999) as i16;
            m.dmFields |= DM_ORIENTATION | DM_PAPERSIZE | DM_COPIES;
        },
        None,
    )?;
    unsafe {
        let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true).ok()?;
        let provider = PTOpenProvider(&HSTRING::from(printer), 1).ok()?;
        let mut aligned = vec![0u64; mode.len().div_ceil(8)];
        std::ptr::copy_nonoverlapping(mode.as_ptr(), aligned.as_mut_ptr().cast(), mode.len());
        let r = PTConvertDevModeToPrintTicket(
            provider,
            mode.len() as u32,
            aligned.as_ptr().cast::<DEVMODEA>(),
            kPTJobScope,
            &stream,
        );
        let _ = PTCloseProvider(provider);
        r.ok()?;
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        Some(stream)
    }
}

/// 印刷する。`file` があれば、そこに PDF を作る。
fn run(
    pages: &Pages,
    range: (usize, usize),
    printer: &str,
    copies: u32,
    file: Option<&Path>,
) -> std::result::Result<usize, String> {
    let why = |e: windows::core::Error| crate::util::describe_error(&e);
    let mut out = None;
    // 書き終えるまで、今あるファイルを残す
    let temp = file.map(|f| f.with_extension("pdf.tmp"));
    if let Some(t) = &temp {
        let mode = (STGM_CREATE | STGM_READWRITE).0;
        let s =
            unsafe { SHCreateStreamOnFileEx(&HSTRING::from(t.as_path()), mode, 0x80, true, None) };
        out = Some(s.map_err(why)?);
    }
    let r = with(|a| {
        let name = a.head_values_name();
        let mode = a.pages.mode.clone().filter(|m| m.0 == printer).map(|m| m.1);
        let tickets: Vec<Option<IStream>> = pages
            .sheets
            .iter()
            .map(|s| ticket(printer, mode.as_deref(), &s.print, copies))
            .collect();
        let first = pages.at(range.0).map(|(s, _)| s.sheet);
        let at = |sheet: usize| pages.sheets.iter().position(|s| s.sheet == sheet);
        let start = first.and_then(at).and_then(|i| tickets[i].clone());
        let mut painter = match a.pages.painter.take() {
            Some(p) => p,
            None => GridPainter::new(&a.config.sheet.font_family, 11.0, 96).map_err(why)?,
        };
        let job = PrintJob::new(&mut painter, printer, &name, out.as_ref(), start.as_ref());
        a.pages.painter = Some(painter);
        let mut job = job.map_err(why)?;
        let mut n = 0;
        for i in range.0..=range.1 {
            if unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } < 0 {
                return Err("印刷をやめました。".into());
            }
            set_status(&format!(
                "印刷しています... {} / {} ページ（Esc で中止）",
                i + 1 - range.0,
                range.1 + 1 - range.0
            ));
            let Some(art) = a.page_art(pages, i) else {
                break;
            };
            let own = pages.at(i).and_then(|(s, _)| at(s.sheet));
            let t = own.and_then(|k| tickets[k].clone());
            if let Some(t) = &t {
                let _ = unsafe { t.Seek(0, STREAM_SEEK_SET, None) };
            }
            let Some(p) = &mut a.pages.painter else { break };
            job.page(p, &art, t.as_ref()).map_err(why)?;
            n += 1;
        }
        let Some(p) = &mut a.pages.painter else {
            return Err("描画の準備ができません。".into());
        };
        job.finish(p).map_err(why)?;
        Ok(n)
    })
    .unwrap_or_else(|| Err("今は印刷できません。".into()));
    drop(out);
    if let (Some(t), Some(f)) = (&temp, file) {
        match &r {
            Ok(_) => wait_pdf(t)
                .and_then(|()| std::fs::rename(t, f).map_err(|e| format!("書き込めません: {e}")))?,
            Err(_) => {
                let _ = std::fs::remove_file(t);
            }
        }
    }
    r
}

/// PDF はプリンターの側で書き終わる。末尾の印が書かれるまで待つ。
fn wait_pdf(file: &Path) -> std::result::Result<(), String> {
    use std::io::{Read, Seek, SeekFrom};
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let done = std::fs::File::open(file).is_ok_and(|mut f| {
            let mut tail = Vec::new();
            let n = f.metadata().map_or(0, |m| m.len()).min(64);
            n > 0
                && f.seek(SeekFrom::End(-(n as i64))).is_ok()
                && f.read_to_end(&mut tail).is_ok()
                && tail.windows(5).any(|w| w == b"%%EOF")
        });
        if done {
            return Ok(());
        }
        if std::time::Instant::now() > end {
            return Err("PDF を書き終えられませんでした。".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

impl App {
    fn head_values_name(&self) -> String {
        let path = self.doc.path.as_deref();
        path.and_then(|p| p.file_name())
            .map_or("無題".into(), |n| n.to_string_lossy().into_owned())
    }
}

fn owner() -> HWND {
    with(|a| a.pages.preview.window().unwrap_or(a.frame)).unwrap_or_default()
}

/// 「印刷」のダイアログを出して印刷する。
pub(super) fn print() {
    let owner = owner();
    let mut list = printers();
    if list.is_empty() {
        info_box(
            owner,
            "プリンターがありません。Windows の設定でプリンターを追加してください。",
        );
        return;
    }
    list.sort();
    let last = with(|a| a.pages.printer.clone()).flatten();
    let mut now = last
        .or_else(default_printer)
        .and_then(|n| list.iter().position(|p| *p == n))
        .unwrap_or(0);
    let (mut what, mut from, mut to, mut copies) =
        (0, String::new(), String::new(), "1".to_owned());
    loop {
        let mut f = Form::new("印刷");
        let p = f.choice("プリンター", &list, now);
        let w = f.choice(
            "印刷するもの",
            &["表示しているシート", "ブック全体", "選んだ範囲"],
            what,
        );
        let a = f.text("ページの始め（空なら全部）", &from);
        let b = f.text("ページの終わり", &to);
        let c = f.text("部数", &copies);
        let set = f.button("プリンターの設定(&S)...");
        f.ok("印刷");
        let check = |x: &super::form::Answers| {
            for (i, name) in [(a, "ページの始め"), (b, "ページの終わり"), (c, "部数")]
            {
                if x.number(i, name)?
                    .is_some_and(|n| n < 1.0 || n.fract() != 0.0)
                {
                    return Err(format!("{name}は 1 以上の整数で入れてください。"));
                }
            }
            Ok(())
        };
        let Some(x) = f.show(owner, &check) else {
            return;
        };
        now = x.pick(p);
        what = x.pick(w);
        (from, to, copies) = (x.text(a).into(), x.text(b).into(), x.text(c).into());
        let printer = &list[now];
        if x.button == Some(set) {
            let old = with(|a| a.pages.mode.clone()).flatten();
            let old = old.filter(|m| m.0 == *printer).map(|m| m.1);
            if let Some(m) = dev_mode(printer, old.as_deref(), |_| {}, Some(owner)) {
                with(|a| a.pages.mode = Some((printer.clone(), m)));
            }
            continue;
        }
        let what = [What::Sheet, What::Book, What::Selection][what];
        let Some(pages) = with(|a| {
            a.pages.printer = Some(printer.clone());
            a.make_pages(what)
        }) else {
            return;
        };
        let n = |i| x.number(i, "").ok().flatten().map(|v| v as usize);
        let first = n(a).unwrap_or(1);
        let end = n(b).unwrap_or(pages.len()).min(pages.len());
        if first > end {
            info_box(owner, "印刷するページがありません。");
            return;
        }
        let r = run(
            &pages,
            (first - 1, end - 1),
            printer,
            n(c).unwrap_or(1) as u32,
            None,
        );
        report(owner, r, &format!("ページを「{printer}」に送りました"));
        return;
    }
}

fn report(owner: HWND, r: std::result::Result<usize, String>, done: &str) {
    match r {
        Ok(n) => set_status(&format!("{n} {done}")),
        Err(e) => {
            set_status("印刷できませんでした");
            error_box(owner, &format!("印刷できませんでした。\n{e}"));
        }
    }
}

/// PDF にして保存する。
pub(super) fn save_pdf() {
    let owner = owner();
    if !printers().iter().any(|p| p == PDF_PRINTER) {
        info_box(
            owner,
            "PDF を作るには、Windows の「Microsoft Print to PDF」が必要です。Windows の「オプション機能」で有効にしてください。",
        );
        return;
    }
    let mut f = Form::new("PDF に保存");
    let w = f.choice(
        "保存するもの",
        &["表示しているシート", "ブック全体", "選んだ範囲"],
        0,
    );
    let Some(x) = f.show(owner, &|_| Ok(())) else {
        return;
    };
    let what = [What::Sheet, What::Book, What::Selection][x.pick(w)];
    let Some((pages, path)) = with(|a| (a.make_pages(what), a.doc.path.clone())) else {
        return;
    };
    if pages.len() == 0 {
        info_box(owner, "印刷するページがありません。");
        return;
    }
    let Some(file) = ask_pdf(owner, path.as_deref()) else {
        return;
    };
    let r = run(&pages, (0, pages.len() - 1), PDF_PRINTER, 1, Some(&file));
    report(
        owner,
        r,
        &format!("ページを {} に保存しました", file.display()),
    );
}

fn ask_pdf(owner: HWND, current: Option<&Path>) -> Option<PathBuf> {
    unsafe {
        let d: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = d.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("PDF (*.pdf)"),
            pszSpec: w!("*.pdf"),
        }]);
        let _ = d.SetDefaultExtension(w!("pdf"));
        let stem = current.and_then(|p| p.file_stem());
        let stem = stem.map_or("Book1".into(), |n| n.to_string_lossy().into_owned());
        let _ = d.SetFileName(&HSTRING::from(stem));
        d.Show(Some(owner)).ok()?;
        file_dialog_result(d.GetResult().ok()?)
    }
}

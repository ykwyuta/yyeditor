//! グラフと図形（格子の上に置く図）の表示と操作。
//!
//! 挿入（選択範囲から）・選択・移動・大きさの変更・削除と、種類・題名・凡例の変更。配置は
//! [`yy_sheet::chart::layout`] が計算し、描くのは格子の描画（[`super::paint`]）。図形・線・画像は
//! Excel のファイルから読んだものだけで、選択・移動・大きさの変更・削除ができる。

use std::collections::HashMap;
use std::sync::Arc;

use yy_formula::Area;
use yy_sheet::chart::layout::{Metrics, Shape, layout};
use yy_sheet::chart::{self, Bars, Chart, ChartKind, Corner, Legend, MAX_CHARTS, Points, Stacking};
use yy_sheet::geom::Pins;
use yy_sheet::shape::layout::Item;
use yy_sheet::shape::{self, Object};

use super::paint::{CHART_HANDLE, ChartBox, Picture};
use super::*;

const ID_INSERT: u16 = 300;
const ID_KIND: u16 = 310;
const ID_STACKING: u16 = 320;
const ID_LEGEND: u16 = 330;
const ID_TITLE: u16 = 340;
const ID_X_TITLE: u16 = 341;
const ID_Y_TITLE: u16 = 342;
const ID_RANGE: u16 = 343;
const ID_REMOVE: u16 = 344;

/// 作るときの大きさ（DIP）。
const SIZE: (f32, f32) = (480.0, 288.0);
/// 一番小さい大きさ（DIP）。
const MIN_SIZE: (f32, f32) = (60.0, 40.0);

/// 長方形（左・上・右・下。DIP。格子のウィンドウの左上が原点）。
type Box4 = (f32, f32, f32, f32);

/// つかんだ所（動かす辺。4 つとも動かすなら移動）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Grip {
    left: bool,
    top: bool,
    right: bool,
    bottom: bool,
}

const MOVE: Grip = Grip {
    left: true,
    top: true,
    right: true,
    bottom: true,
};

/// 図（シートの中の番号）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Pick {
    Chart(usize),
    Shape(usize),
}

/// 動かしている途中。
#[derive(Clone, Copy, Debug)]
pub(super) struct Moving {
    pick: Pick,
    grip: Grip,
    start: (f32, f32),
    from: Box4,
    now: Box4,
}

/// 図形を作ったときの大きさ（変わったら作り直す）。
type ShapeKey = (u32, u32, u32);

/// グラフの表示の状態。
#[derive(Default)]
pub(super) struct Charts {
    pub(super) selected: Option<Pick>,
    /// 行・列の境目を引き始めたときの図の位置（途中で縮めても、戻せば元の大きさになる）
    pub(super) pins: Option<Arc<Pins>>,
    /// 読んだ値と作った図形（文書が変わったら捨てる）
    seen: (u64, usize),
    points: HashMap<usize, Arc<Vec<Points>>>,
    shapes: HashMap<usize, (ShapeKey, Arc<Vec<Shape>>)>,
    items: HashMap<usize, (ShapeKey, Arc<Vec<Item>>)>,
}

impl Charts {
    /// 読んだ値を捨てる（計算し直した・文書を替えたとき）。
    pub(super) fn forget(&mut self) {
        self.points.clear();
        self.shapes.clear();
        self.items.clear();
    }
}

/// 動かす量 `d` だけ `b` の辺を動かす（小さくなりすぎない）。
fn moved(b: Box4, grip: Grip, d: (f32, f32), min: (f32, f32)) -> Box4 {
    let mut r = b;
    if grip == MOVE {
        return (b.0 + d.0, b.1 + d.1, b.2 + d.0, b.3 + d.1);
    }
    if grip.left {
        r.0 = (b.0 + d.0).min(b.2 - min.0);
    }
    if grip.right {
        r.2 = (b.2 + d.0).max(b.0 + min.0);
    }
    if grip.top {
        r.1 = (b.1 + d.1).min(b.3 - min.1);
    }
    if grip.bottom {
        r.3 = (b.3 + d.1).max(b.1 + min.1);
    }
    r
}

/// 選んだグラフのつまみ（位置と、つかんだときに動かす辺）。
fn grip_at(b: Box4, x: f32, y: f32) -> Option<Grip> {
    let near = |a: f32, b: f32| (a - b).abs() <= CHART_HANDLE;
    let (mx, my) = ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
    let g = Grip {
        left: near(x, b.0),
        right: near(x, b.2),
        top: near(y, b.1),
        bottom: near(y, b.3),
    };
    let corner = (g.left || g.right) && (g.top || g.bottom);
    let side = (near(x, mx) && (g.top || g.bottom)) || (near(y, my) && (g.left || g.right));
    // 小さなグラフで向かい合う辺の両方に近ければ、右・下を優先する
    (corner || side).then_some(Grip {
        left: g.left && !g.right,
        top: g.top && !g.bottom,
        right: g.right,
        bottom: g.bottom,
    })
}

impl App {
    /// 選んでいるグラフの番号（元に戻すなどでなくなっていれば `None`）。
    fn chart_selected(&self) -> Option<usize> {
        match self.picked()? {
            Pick::Chart(i) => Some(i),
            Pick::Shape(_) => None,
        }
    }

    /// 選んでいる図（元に戻すなどでなくなっていれば `None`）。
    fn picked(&self) -> Option<Pick> {
        self.charts.selected.filter(|p| match *p {
            Pick::Chart(i) => i < self.sheet().charts.len(),
            Pick::Shape(i) => i < self.sheet().shapes.len(),
        })
    }

    /// 行の高さ・列の幅を変える前の、図の位置。
    pub(super) fn pins(&mut self) -> Arc<Pins> {
        let new = || Arc::new(self.sheet().pin_objects());
        if !matches!(self.drag, Some(Drag::ColWidth(..) | Drag::RowHeight(..))) {
            return new();
        }
        let pins = self.charts.pins.clone().unwrap_or_else(new);
        self.charts.pins = Some(pins.clone());
        pins
    }

    /// 選択を外す。
    pub(super) fn chart_deselect(&mut self) {
        if self.charts.selected.take().is_some() {
            self.invalidate();
        }
    }

    /// 行 `a` から行 `b` まで（`b` を含まない）の高さ（DIP。`b < a` なら負）。
    pub(super) fn rows_height(&self, a: u64, b: u64) -> f32 {
        if b < a {
            return -self.rows_height(b, a);
        }
        let s = self.sheet();
        let plain = self.row_px(1.0);
        if s.view.rows.is_none() {
            let extra: f32 = s
                .row_heights
                .range(a..b)
                .filter(|(r, _)| !s.row_hidden(**r))
                .map(|(_, lines)| self.row_px(*lines) - plain)
                .sum();
            return (b - a - s.rows_away(a, b)) as f32 * plain + extra;
        }
        // 絞り込み・並べ替えの表示中は行ごとに調べる（離れすぎた所は既定の高さとみなす）
        let near = b.min(a + 50_000);
        (a..near).map(|r| self.row_dip(r)).sum::<f32>() + (b - near) as f32 * plain
    }

    pub(super) fn cols_width(&self, a: u32, b: u32) -> f32 {
        if b < a {
            return -self.cols_width(b, a);
        }
        let b = b.min(16_384);
        if a >= b {
            return 0.0;
        }
        let s = self.sheet();
        // 幅を決めていない列はどれも同じ
        let plain = self.chars_px(match &s.base {
            Some(b) => b.col,
            None => self.config.sheet.column_width,
        });
        let extra: f32 = s
            .col_widths
            .range(a..b)
            .filter(|(c, _)| !s.col_hidden(**c))
            .map(|(c, _)| self.col_dip(*c) - plain)
            .sum();
        let away = s.hidden_cols.count(u64::from(a), u64::from(b)) as u32;
        (b - a - away) as f32 * plain + extra
    }

    /// 角の位置（DIP）。
    fn chart_corner(&self, c: &Corner) -> (f32, f32) {
        (
            self.header_w + self.cols_width(self.left, c.col) + self.col_dip(c.col) * c.x.min(1.0),
            self.painter.row_h
                + self.rows_height(self.top, c.row)
                + self.row_dip(c.row) * c.y.min(1.0),
        )
    }

    /// 位置（DIP）の角。表の外（左・上）は端にする。
    fn corner_at(&self, x: f32, y: f32) -> Corner {
        let mut out = Corner::default();
        let mut x = x - self.header_w;
        let mut col = self.left;
        while x < 0.0 && col > 0 {
            col -= 1;
            x += self.col_dip(col);
        }
        loop {
            col = self.next_col(col).unwrap_or(16_383);
            let w = self.col_dip(col).max(1.0);
            if x < w || col >= 16_383 {
                out.col = col;
                out.x = (x / w).clamp(0.0, 1.0);
                break;
            }
            x -= w;
            col += 1;
        }
        let mut y = y - self.painter.row_h;
        let mut row = self.top;
        while y < 0.0 && row > 0 {
            row = self.prev_row(row - 1).unwrap_or(0);
            y += self.row_dip(row);
        }
        loop {
            row = self.next_row(row);
            let h = self.row_dip(row).max(1.0);
            if y < h {
                out.row = row;
                out.y = (y / h).clamp(0.0, 1.0);
                break;
            }
            y -= h;
            row += 1;
        }
        out
    }

    /// 図の位置（DIP）。
    fn chart_box(&self, p: Pick) -> Box4 {
        if let Some(Drag::Chart(m)) = self.drag
            && m.pick == p
        {
            return m.now;
        }
        // 図形は、幅か高さのないもの（まっすぐな線）もある
        let (from, to, min) = match p {
            Pick::Chart(i) => {
                let c = &self.sheet().charts[i];
                (&c.from, &c.to, 10.0)
            }
            Pick::Shape(i) => {
                let c = &self.sheet().shapes[i];
                (&c.from, &c.to, 0.0)
            }
        };
        let (l, t) = self.chart_corner(from);
        let (r, b) = self.chart_corner(to);
        (l, t, r.max(l + min), b.max(t + min))
    }

    /// 図を、奥から手前の順に。
    fn stacked(&self) -> Vec<Pick> {
        let s = self.sheet();
        let charts = s
            .charts
            .iter()
            .enumerate()
            .map(|(i, c)| (c.z, Pick::Chart(i)));
        let shapes = s
            .shapes
            .iter()
            .enumerate()
            .map(|(i, c)| (c.z, Pick::Shape(i)));
        let mut v: Vec<(u32, Pick)> = charts.chain(shapes).collect();
        v.sort_by_key(|x| x.0);
        v.into_iter().map(|x| x.1).collect()
    }

    /// 描く図を格子の描画に渡す（見えるものだけ）。
    pub(super) fn place_charts(&mut self) {
        self.painter.charts.clear();
        if self.sheet().charts.is_empty() && self.sheet().shapes.is_empty() {
            return;
        }
        let seen = (self.doc.generation(), self.sheet);
        if self.charts.seen != seen {
            self.charts.forget();
            self.charts.seen = seen;
        }
        let (w, h) = (
            self.painter.to_dip(self.size_px.0),
            self.painter.to_dip(self.size_px.1),
        );
        let (charts, shapes) = (self.sheet().charts.clone(), self.sheet().shapes.clone());
        for p in self.stacked() {
            let at = self.chart_box(p);
            // 回した図形・矢印は枠から少しはみ出す
            let out = match p {
                Pick::Chart(_) => 0.0,
                Pick::Shape(_) => (at.2 - at.0).max(at.3 - at.1) + 20.0,
            };
            if at.0 - out > w
                || at.1 - out > h
                || at.2 + out < self.header_w
                || at.3 + out < self.painter.row_h
            {
                continue;
            }
            let size = (at.2 - at.0, at.3 - at.1);
            let content = match p {
                Pick::Chart(i) => Picture::Chart(self.chart_shapes(i, &charts[i], size)),
                Pick::Shape(i) => Picture::Shape(self.shape_items(i, &shapes[i], size)),
            };
            self.painter.charts.push(ChartBox {
                at,
                content,
                selected: self.charts.selected == Some(p),
            });
        }
    }

    fn shape_items(&mut self, i: usize, o: &Object, size: (f32, f32)) -> Arc<Vec<Item>> {
        let key = (
            size.0.to_bits(),
            size.1.to_bits(),
            self.painter.size_pt().to_bits(),
        );
        if let Some((k, s)) = self.charts.items.get(&i)
            && *k == key
        {
            return s.clone();
        }
        // セルの値を出す図形は、今の値にする
        let linked = shape::linked(o, &self.doc.book, &self.ctx, self.sheet);
        let o = linked.as_ref().unwrap_or(o);
        let s = Arc::new(shape::layout(o, size, self.painter.point()));
        self.charts.items.insert(i, (key, s.clone()));
        s
    }

    fn chart_shapes(&mut self, i: usize, c: &Chart, size: (f32, f32)) -> Arc<Vec<Shape>> {
        let key = (
            size.0.to_bits(),
            size.1.to_bits(),
            self.painter.size_pt().to_bits(),
        );
        if let Some((k, s)) = self.charts.shapes.get(&i)
            && *k == key
        {
            return s.clone();
        }
        let points = match self.charts.points.get(&i) {
            Some(p) => p.clone(),
            None => {
                let p: Vec<Points> = c
                    .series
                    .iter()
                    .map(|s| chart::points(&self.doc.book, &self.ctx, self.sheet, s))
                    .collect();
                let p = Arc::new(p);
                self.charts.points.insert(i, p.clone());
                p
            }
        };
        let (text, line) = self.painter.chart_line();
        // 目盛りの数は、Excel での大きさで決める
        let (_, _, w, h) = self.sheet().object_box(&c.from, &c.to);
        let point = |dip: f32, emu: f64| {
            let pt = (emu / yy_sheet::geom::PT) as f32;
            if pt > 1.0 {
                dip / pt
            } else {
                self.painter.point()
            }
        };
        let m = Metrics {
            line,
            point: (point(size.0, w), point(size.1, h)),
            width: &|t| self.painter.text_width(t) * text,
            dates: self.sys(),
        };
        let s = Arc::new(layout(c, &points, size, &m));
        self.charts.shapes.insert(i, (key, s.clone()));
        s
    }

    /// 位置（ピクセル）の図と、つかむ所。
    fn chart_at(&self, x: i32, y: i32) -> Option<(Pick, Grip)> {
        let (x, y) = (self.painter.to_dip(x), self.painter.to_dip(y));
        if x < self.header_w || y < self.painter.row_h {
            return None;
        }
        if self.sheet().charts.is_empty() && self.sheet().shapes.is_empty() {
            return None;
        }
        if let Some(p) = self.picked()
            && let Some(g) = grip_at(self.chart_box(p), x, y)
        {
            return Some((p, g));
        }
        self.stacked()
            .into_iter()
            .rev()
            .find(|p| {
                let b = self.chart_box(*p);
                match p {
                    Pick::Chart(_) => (b.0..=b.2).contains(&x) && (b.1..=b.3).contains(&y),
                    // 線・塗りのない図形は、線の上だけ
                    Pick::Shape(i) => self
                        .charts
                        .items
                        .get(i)
                        .is_some_and(|s| shape::hit(&s.1, (x - b.0, y - b.1), 4.0)),
                }
            })
            .map(|p| (p, MOVE))
    }

    /// 左ボタンを押した。図の上なら選んで動かし始める。
    pub(super) fn chart_down(&mut self, x: i32, y: i32) -> bool {
        let Some((pick, grip)) = self.chart_at(x, y) else {
            self.chart_deselect();
            return false;
        };
        self.end_edit(true);
        self.charts.selected = Some(pick);
        let from = self.chart_box(pick);
        self.drag = Some(Drag::Chart(Moving {
            pick,
            grip,
            start: (self.painter.to_dip(x), self.painter.to_dip(y)),
            from,
            now: from,
        }));
        self.invalidate();
        true
    }

    /// 右ボタンを押した。図の上なら選ぶ。
    pub(super) fn chart_right_down(&mut self, x: i32, y: i32) -> bool {
        match self.chart_at(x, y) {
            Some((p, _)) => {
                self.end_edit(true);
                self.charts.selected = Some(p);
                self.invalidate();
                true
            }
            None => {
                self.chart_deselect();
                false
            }
        }
    }

    pub(super) fn chart_drag(&mut self, x: i32, y: i32) {
        if let Some(Drag::Chart(mut m)) = self.drag {
            let d = (
                self.painter.to_dip(x) - m.start.0,
                self.painter.to_dip(y) - m.start.1,
            );
            let min = match m.pick {
                Pick::Chart(_) => MIN_SIZE,
                Pick::Shape(_) => (0.0, 0.0),
            };
            m.now = moved(m.from, m.grip, d, min);
            self.drag = Some(Drag::Chart(m));
            self.invalidate();
        }
    }

    /// ボタンを離した。動いていれば位置を変える（元に戻せる）。
    pub(super) fn chart_drop(&mut self) {
        let Some(Drag::Chart(m)) = self.drag.take() else {
            return;
        };
        let d = |a: f32, b: f32| (a - b).abs();
        if d(m.now.0, m.from.0) + d(m.now.1, m.from.1) + d(m.now.2, m.from.2) + d(m.now.3, m.from.3)
            < 2.0
        {
            return;
        }
        let mut b = m.now;
        if m.grip == MOVE {
            // 表の左・上へはみ出したら、大きさを変えずに端へ寄せる
            let from = self.chart_corner(&self.corner_at(b.0, b.1));
            let (dx, dy) = ((from.0 - b.0).max(0.0), (from.1 - b.1).max(0.0));
            b = (b.0 + dx, b.1 + dy, b.2 + dx, b.3 + dy);
        }
        let (from, to) = (self.corner_at(b.0, b.1), self.corner_at(b.2, b.3));
        match m.pick {
            Pick::Chart(i) => self.chart_edit(i, |c| (c.from, c.to) = (from, to)),
            Pick::Shape(i) => {
                let sheet = self.sheet;
                let _ = self.doc.edit(|b, _| {
                    if let Some(c) = Arc::make_mut(&mut b.sheets[sheet].shapes).get_mut(i) {
                        (c.from, c.to) = (from, to);
                    }
                    Ok(())
                });
                self.after_edit();
            }
        }
    }

    /// グラフを変える（1 回の操作として元に戻せる）。
    fn chart_edit(&mut self, i: usize, f: impl FnOnce(&mut Chart)) {
        let sheet = self.sheet;
        let r = self.doc.edit(|b, _| {
            if let Some(c) = Arc::make_mut(&mut b.sheets[sheet].charts).get_mut(i) {
                f(c);
            }
            Ok(())
        });
        if let Err(e) = r {
            error_box(self.frame, &format!("グラフを変えられませんでした: {e}"));
        }
        self.after_edit();
    }

    fn chart_remove(&mut self) {
        let Some(p) = self.picked() else {
            return;
        };
        self.charts.selected = None;
        let sheet = self.sheet;
        let _ = self.doc.edit(|b, _| {
            let s = &mut b.sheets[sheet];
            match p {
                Pick::Chart(i) => drop(Arc::make_mut(&mut s.charts).remove(i)),
                Pick::Shape(i) => drop(Arc::make_mut(&mut s.shapes).remove(i)),
            }
            Ok(())
        });
        self.after_edit();
        set_status(match p {
            Pick::Chart(_) => "グラフを削除しました（Ctrl+Z で戻せます）",
            Pick::Shape(_) => "図形を削除しました（Ctrl+Z で戻せます）",
        });
    }

    /// グラフにする範囲（元の行の番号）。1 つのセルだけなら、続いているデータに広げる。
    fn chart_area(&self) -> Area {
        let (t, l, b, r) = self.selection();
        let s = self.sheet();
        let (t, b) = (s.source_row(t), s.source_row(b));
        let mut a = Area {
            r0: t.min(b),
            c0: l,
            r1: t.max(b),
            c1: r,
            ..Area::cell(0, 0)
        };
        if (a.r0, a.c0) != (a.r1, a.c1) {
            return a;
        }
        let (rows, cols) = s.source_extent();
        let table = s.table.cols();
        if table > 0 && a.r0 < s.table.grid_rows() && a.c0 < table {
            a.r0 = 0;
            a.c0 = 0;
            a.r1 = s.table.grid_rows() - 1;
            a.c1 = table - 1;
            return a;
        }
        let used = |r0: u64, c0: u32, r1: u64, c1: u32| {
            (r0..=r1.min(r0 + 1000)).any(|r| {
                (c0..=c1.min(c0 + 200)).any(|c| {
                    s.get_source(&self.ctx, r, c)
                        .is_ok_and(|v| v != Value::Empty)
                })
            })
        };
        for _ in 0..5000 {
            let before = a;
            if a.c0 > 0 && used(a.r0, a.c0 - 1, a.r1, a.c0 - 1) {
                a.c0 -= 1;
            }
            if a.c1 + 1 < cols && used(a.r0, a.c1 + 1, a.r1, a.c1 + 1) {
                a.c1 += 1;
            }
            if a.r0 > 0 && used(a.r0 - 1, a.c0, a.r0 - 1, a.c1) {
                a.r0 -= 1;
            }
            if a.r1 + 1 < rows && used(a.r1 + 1, a.c0, a.r1 + 1, a.c1) {
                a.r1 += 1;
            }
            if (a.r0, a.c0, a.r1, a.c1) == (before.r0, before.c0, before.r1, before.c1) {
                break;
            }
        }
        a
    }

    fn chart_insert(&mut self, kind: ChartKind) -> std::result::Result<(), String> {
        self.end_edit(true);
        if self.sheet().charts.len() >= MAX_CHARTS {
            return Err(format!(
                "1 枚のシートに置けるグラフは {MAX_CHARTS} 個までです。"
            ));
        }
        let area = self.chart_area();
        let mut c = chart::from_selection(&self.doc.book, &self.ctx, self.sheet, area, kind)?;
        // 選択範囲の右に置く。見えない所になるなら、見えている所へ
        self.compute_layout();
        let (l, t) = self.chart_corner(&c.from);
        let (w, h) = (
            self.painter.to_dip(self.size_px.0),
            self.painter.to_dip(self.size_px.1),
        );
        let (l0, t0) = (self.header_w + 20.0, self.painter.row_h * 2.0);
        let l = if l < self.header_w || l + SIZE.0 > w {
            (w - SIZE.0 - 20.0).max(l0)
        } else {
            l
        };
        let t = if t < self.painter.row_h || t + SIZE.1 > h {
            t0
        } else {
            t
        };
        // 前のグラフとぴったり重ならないようにずらす
        let shift = (self.sheet().charts.len() % 8) as f32 * 16.0;
        let (l, t) = (l + shift, t + shift);
        c.from = self.corner_at(l, t);
        c.to = self.corner_at(l + SIZE.0, t + SIZE.1);
        let sheet = self.sheet;
        self.doc
            .edit(|b, _| {
                Arc::make_mut(&mut b.sheets[sheet].charts).push(c);
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        self.charts.selected = Some(Pick::Chart(self.sheet().charts.len() - 1));
        self.after_edit();
        Ok(())
    }

    /// 選んでいるグラフの辺・角の上なら、マウスカーソルの形。
    pub(super) fn chart_cursor(&self, x: i32, y: i32) -> Option<PCWSTR> {
        let (_, g) = self.chart_at(x, y)?;
        Some(match g {
            MOVE => IDC_SIZEALL,
            g if (g.left || g.right) && !(g.top || g.bottom) => IDC_SIZEWE,
            g if (g.top || g.bottom) && !(g.left || g.right) => IDC_SIZENS,
            g if (g.left && g.top) || (g.right && g.bottom) => IDC_SIZENWSE,
            _ => IDC_SIZENESW,
        })
    }

    /// キー（グラフを選んでいるとき）。扱ったら `true`。
    pub(super) fn chart_key(&mut self, vk: VIRTUAL_KEY) -> bool {
        if self.picked().is_none() {
            return false;
        }
        match vk {
            VK_DELETE | VK_BACK => self.chart_remove(),
            VK_ESCAPE => {
                self.drag = None;
                self.chart_deselect();
            }
            VK_SHIFT | VK_CONTROL | VK_MENU => {}
            _ => {
                self.chart_deselect();
                return false;
            }
        }
        true
    }
}

/// 挿入のメニュー（「挿入・削除」に足す）。
pub(super) fn insert_menu() -> Result<HMENU> {
    unsafe {
        let m = CreatePopupMenu()?;
        for (i, k) in ChartKind::ALL.into_iter().enumerate() {
            AppendMenuW(
                m,
                MF_STRING,
                usize::from(ID_INSERT) + i,
                &HSTRING::from(k.label()),
            )?;
        }
        Ok(m)
    }
}

/// 選んでいる図のメニューを出す（図を選んでいなければ `false`）。
pub(super) fn context_menu(hwnd: HWND, x: i32, y: i32) -> bool {
    let Some(Some((c, at))) = with(|a| {
        let p = a.picked()?;
        let b = a.chart_box(p);
        let at = (a.painter.to_px(b.0) + 10, a.painter.to_px(b.1) + 10);
        let c = match p {
            Pick::Chart(i) => Some(a.sheet().charts[i].clone()),
            Pick::Shape(_) => None,
        };
        Some((c, at))
    }) else {
        return false;
    };
    let shown = unsafe {
        (|| -> Result<u16> {
            let menu = CreatePopupMenu()?;
            let sub = |name: &str, base: u16, items: &[(&str, bool)]| -> Result<()> {
                let m = CreatePopupMenu()?;
                for (i, (t, on)) in items.iter().enumerate() {
                    let flag = if *on { MF_CHECKED } else { MF_UNCHECKED };
                    AppendMenuW(
                        m,
                        MF_STRING | flag,
                        usize::from(base) + i,
                        &HSTRING::from(*t),
                    )?;
                }
                AppendMenuW(menu, MF_POPUP, m.0 as usize, &HSTRING::from(name))
            };
            let item =
                |id: u16, t: &str| AppendMenuW(menu, MF_STRING, usize::from(id), &HSTRING::from(t));
            if let Some(c) = c.as_ref().filter(|c| c.kind != ChartKind::Other) {
                let kinds = ChartKind::ALL.map(|k| (k.label(), k == c.kind));
                sub("グラフの種類(&K)", ID_KIND, &kinds)?;
                if !c.kind.is_round() && c.kind != ChartKind::Scatter {
                    let s = [
                        ("重ねない", Stacking::None),
                        ("積み上げ", Stacking::Stacked),
                        ("100% 積み上げ", Stacking::Percent),
                    ]
                    .map(|(t, s)| (t, s == c.stacking));
                    sub("積み上げ(&S)", ID_STACKING, &s)?;
                }
                let l = LEGENDS.map(|(t, l)| (t, l == c.legend));
                sub("凡例(&L)", ID_LEGEND, &l)?;
                item(ID_TITLE, "題名(&T)...")?;
                if !c.kind.is_round() {
                    item(ID_X_TITLE, "項目の軸の題名(&X)...")?;
                    item(ID_Y_TITLE, "値の軸の題名(&Y)...")?;
                }
                item(ID_RANGE, "選んでいるセルをデータにする(&D)")?;
                AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
            }
            item(
                ID_REMOVE,
                if c.is_some() {
                    "グラフを削除(&R)\tDelete"
                } else {
                    "図形を削除(&R)\tDelete"
                },
            )?;
            let mut pt = POINT { x, y };
            if x == -1 && y == -1 {
                pt = POINT { x: at.0, y: at.1 };
                let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut pt);
            }
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                Some(0),
                hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            Ok(cmd.0 as u16)
        })()
    };
    if let Ok(id) = shown
        && id != 0
    {
        super::command(id);
    }
    true
}

const LEGENDS: [(&str, Legend); 5] = [
    ("なし", Legend::None),
    ("右", Legend::Right),
    ("下", Legend::Bottom),
    ("上", Legend::Top),
    ("左", Legend::Left),
];

/// 選んでいるグラフの中身を変える。Excel で作ったグラフなら、失われる書式があることを確かめる。
fn change(f: impl FnOnce(&mut Chart)) {
    let Some(Some((frame, i, raw))) = with(|a| {
        let i = a.chart_selected()?;
        Some((a.frame, i, a.sheet().charts[i].raw.is_some()))
    }) else {
        return;
    };
    if raw {
        let r = unsafe {
            MessageBoxW(
                Some(frame),
                w!(
                    "Excel のファイルから読んだグラフです。変更すると、文字の大きさ・目盛りの範囲・データ ラベルなど、yysheet で扱わない書式は失われます。\n\n変更しますか？"
                ),
                w!("yysheet"),
                MB_OKCANCEL | MB_ICONWARNING,
            )
        };
        if r != IDOK {
            return;
        }
    }
    with(|a| {
        a.chart_edit(i, |c| {
            f(c);
            c.raw = None;
        });
    });
}

/// 題名などの文字を尋ねる。
fn ask_text(title: &str, prompt: &str, get: impl FnOnce(&Chart) -> String) -> Option<String> {
    let (frame, now) = with(|a| {
        let i = a.chart_selected()?;
        Some((a.frame, get(&a.sheet().charts[i])))
    })
    .flatten()?;
    let t = crate::goto::prompt_text(frame, title, prompt, &now)?;
    (t != now).then_some(t)
}

/// メニュー・ショートカット。グラフのものなら `true`。
pub(super) fn command(id: u16) -> bool {
    let nth = |base: u16, n: usize| id.checked_sub(base).map(usize::from).filter(|i| *i < n);
    if let Some(i) = nth(ID_INSERT, ChartKind::ALL.len()) {
        if let Some((frame, Err(e))) = with(|a| (a.frame, a.chart_insert(ChartKind::ALL[i]))) {
            info_box(frame, &e);
        }
        return true;
    }
    match with(|a| a.picked()).flatten() {
        None => return false,
        Some(Pick::Chart(_)) => {}
        Some(Pick::Shape(_)) => {
            match id {
                ID_REMOVE | ID_DELETE => {
                    with(|a| a.chart_remove());
                }
                ID_CUT | ID_COPY => set_status(
                    "図形の切り取り・コピーはできません（セルを写すには、先にセルをクリックしてください）",
                ),
                _ => return false,
            }
            return true;
        }
    }
    if let Some(i) = nth(ID_KIND, ChartKind::ALL.len()) {
        let k = ChartKind::ALL[i];
        change(|c| {
            c.kind = k;
            for s in &mut c.series {
                s.kind = None;
                s.markers = k == ChartKind::Scatter;
                s.lines = false;
                if k == ChartKind::Bar || k.is_round() {
                    s.secondary = false;
                }
            }
            if k.is_round() || k == ChartKind::Scatter {
                c.stacking = Stacking::None;
            }
            if k.is_round() && c.legend == Legend::None {
                c.legend = Legend::Right;
            }
            c.bars = Bars::of(k, c.stacking);
        });
        return true;
    }
    if let Some(i) = nth(ID_STACKING, 3) {
        change(|c| {
            c.stacking = [Stacking::None, Stacking::Stacked, Stacking::Percent][i];
            c.bars = Bars::of(c.kind, c.stacking);
        });
        return true;
    }
    if let Some(i) = nth(ID_LEGEND, LEGENDS.len()) {
        change(|c| c.legend = LEGENDS[i].1);
        return true;
    }
    match id {
        ID_TITLE => {
            if let Some(t) = ask_text(
                "グラフの題名",
                "題名（空にすると出しません）:",
                |c| c.title.to_string(),
            ) {
                change(|c| {
                    c.auto_title = false;
                    c.title = t.into();
                });
            }
        }
        ID_X_TITLE => {
            if let Some(t) = ask_text("軸の題名", "項目の軸の題名:", |c| {
                c.x_title.to_string()
            }) {
                change(|c| c.x_title = t.into());
            }
        }
        ID_Y_TITLE => {
            if let Some(t) = ask_text("軸の題名", "値の軸の題名:", |c| {
                c.y_title.to_string()
            }) {
                change(|c| c.y_title = t.into());
            }
        }
        ID_RANGE => {
            let made = with(|a| {
                let i = a.chart_selected()?;
                let kind = a.sheet().charts[i].kind;
                let area = a.chart_area();
                Some((
                    a.frame,
                    chart::from_selection(&a.doc.book, &a.ctx, a.sheet, area, kind),
                ))
            })
            .flatten();
            match made {
                Some((_, Ok(n))) => change(|c| {
                    c.series = n.series;
                    c.auto_title = c.title.is_empty() && n.auto_title;
                }),
                Some((frame, Err(e))) => info_box(frame, &e),
                None => {}
            }
        }
        ID_REMOVE | ID_DELETE => {
            with(|a| a.chart_remove());
        }
        ID_CUT | ID_COPY => {
            set_status(
                "グラフの切り取り・コピーはできません（セルを写すには、先にセルをクリックしてください）",
            );
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grips_move_the_right_edges() {
        let b = (100.0, 50.0, 300.0, 250.0);
        assert_eq!(
            moved(b, MOVE, (10.0, -5.0), MIN_SIZE),
            (110.0, 45.0, 310.0, 245.0)
        );
        let g = grip_at(b, 300.0, 250.0).unwrap();
        assert!(g.right && g.bottom && !g.left && !g.top);
        assert_eq!(
            moved(b, g, (20.0, 30.0), MIN_SIZE),
            (100.0, 50.0, 320.0, 280.0)
        );
        // 小さくしすぎない
        assert_eq!(
            moved(b, g, (-900.0, -900.0), MIN_SIZE),
            (100.0, 50.0, 100.0 + MIN_SIZE.0, 50.0 + MIN_SIZE.1)
        );
        let g = grip_at(b, 100.0, 150.0).unwrap();
        assert!(g.left && !g.right && !g.top && !g.bottom);
        assert_eq!(moved(b, g, (500.0, 9.0), MIN_SIZE).0, 300.0 - MIN_SIZE.0);
        // 図形は、つぶれるまで細くできる
        assert_eq!(moved(b, g, (500.0, 9.0), (0.0, 0.0)).0, 300.0);
        // 中と、辺の途中はつまみではない
        assert!(grip_at(b, 200.0, 150.0).is_none());
        assert!(grip_at(b, 150.0, 50.0).is_none());
    }
}

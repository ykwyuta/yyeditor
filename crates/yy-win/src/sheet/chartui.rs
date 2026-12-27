//! グラフと図形（格子の上に置く図）の表示と操作。
//!
//! 挿入（選択範囲から）・選択・移動・大きさの変更・削除と、種類・題名・凡例の変更。配置は
//! [`yy_sheet::chart::layout`] が計算し、描くのは格子の描画（[`super::paint`]）。選択・つまみでの
//! 操作は図形と共通。図形だけの操作（作る・文字・色・写す）は [`super::shapeui`]。

use std::collections::HashMap;
use std::sync::Arc;

use yy_formula::Area;
use yy_sheet::chart::layout::{Metrics, Shape, layout};
use yy_sheet::chart::{
    self, Bars, Chart, ChartKind, Corner, LabelPos, Labels, Legend, MAX_CHARTS, Points, Split,
    Stacking, TextLook, Trend, TrendKind,
};
use yy_sheet::geom::Pins;
use yy_sheet::shape::layout::Item;
use yy_sheet::shape::{self, Object};
use yy_sheet::xlsx::{change_chart, takes_trend};

use super::form::Form;
use super::frame::{Frame, GRIPS, Grip, near, snapped};
use super::paint::{ChartBox, Marks, Picture};
use super::shapeui::{Clip, TextEdit};
use super::*;

const ID_INSERT: u16 = 1000;
pub(super) const ID_KIND: u16 = 1020;
const ID_LABELS: u16 = 1040;
const ID_TREND: u16 = 1050;
const ID_SERIES: u16 = 345;
const ID_LOOKS: u16 = 346;
const ID_STACKING: u16 = 320;
pub(super) const ID_LEGEND: u16 = 330;
pub(super) const ID_TITLE: u16 = 340;
const ID_X_TITLE: u16 = 341;
const ID_Y_TITLE: u16 = 342;
pub(super) const ID_RANGE: u16 = 343;
pub(super) const ID_REMOVE: u16 = 344;

/// 作るときの大きさ（DIP）。
const SIZE: (f32, f32) = (480.0, 288.0);
/// 一番小さい大きさ（DIP）。
const MIN_SIZE: (f32, f32) = (60.0, 40.0);

/// 図（シートの中の番号）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Pick {
    Chart(usize),
    Shape(usize),
}

/// 図のつかんだ所。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum How {
    Move,
    Size(Grip),
    /// 線の始め（0）・終わり（1）
    End(usize),
    Turn,
    /// 形を調整するつまみ
    Adjust(usize),
    /// 新しい図形の大きさを決めている
    Draw,
    /// スクロール バーのつまみ
    Thumb,
}

/// 動かさずに離したときにすること。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Click {
    Nothing,
    /// つかんだ図だけを選ぶ
    Only,
    /// つかんだ図を選択から外す
    Drop,
}

/// 動かしている途中。
#[derive(Clone, Copy, Debug)]
pub(super) struct Moving {
    pub(super) how: How,
    lead: Pick,
    pub(super) start: (f32, f32),
    pub(super) now: (f32, f32),
    /// 引き始めた（少しのぶれでは動かさない）
    pub(super) moved: bool,
    click: Click,
}

impl Moving {
    pub(super) fn draw(at: (f32, f32)) -> Moving {
        Moving::of(How::Draw, at)
    }

    pub(super) fn of(how: How, at: (f32, f32)) -> Moving {
        Moving {
            how,
            lead: Pick::Shape(usize::MAX),
            start: at,
            now: at,
            moved: false,
            click: Click::Nothing,
        }
    }
}

/// 動かしている図の、始めと今の枠。
#[derive(Clone, Copy, Debug)]
pub(super) struct Live {
    pub(super) pick: Pick,
    pub(super) from: Frame,
    pub(super) now: Frame,
}

/// 左・上・右・下。
type Box4 = (f32, f32, f32, f32);

/// 図形を作ったときの大きさ（変わったら作り直す）。
type ShapeKey = (u32, u32, u32);

/// グラフの表示の状態。
#[derive(Default)]
pub(super) struct Charts {
    pub(super) selected: Vec<Pick>,
    /// 動かしている途中の図と、調整している値
    pub(super) live: Vec<Live>,
    adjust: Option<Vec<(String, f64)>>,
    /// 動かしている線の端が吸い付いた所と、それに合わせた線の形・傾き
    pub(super) joint: Option<super::picui::Joint>,
    pub(super) route: Option<(&'static str, f32)>,
    /// つまみを動かしているスクロール バー（図形の番号・始めの値・今の値）
    pub(super) thumb: Option<(usize, i64, i64)>,
    /// 一覧を開くコントロール（図形の番号）
    pub(super) open: Option<usize>,
    /// 単位を選ぶタイムライン・選んでいる途中の期間・動かしたスライサーの位置
    pub(super) level: Option<usize>,
    pub(super) span: Option<super::slicerui::Span>,
    pub(super) scrolls: HashMap<(usize, String), f64>,
    /// 見せている、つなげる場所（DIP）
    pub(super) sites: Vec<(f32, f32)>,
    /// 作ろうとしている図形（種類の番号）
    pub(super) draft: Option<usize>,
    /// 手書きの途中の跡（DIP）と、ペンの設定
    pub(super) track: Vec<(f32, f32)>,
    pub(super) pens: super::inkui::Pens,
    /// 文字の編集
    pub(super) text: Option<TextEdit>,
    /// 写した図
    pub(super) clip: Option<Clip>,
    /// 行・列の境目を引き始めたときの図の位置（途中で縮めても、戻せば元の大きさになる）
    pub(super) pins: Option<Arc<Pins>>,
    /// 読んだ値と作った図形（文書が変わったら捨てる）
    seen: (u64, usize),
    points: HashMap<usize, Arc<Vec<Points>>>,
    shapes: HashMap<usize, (ShapeKey, Arc<Vec<Shape>>)>,
    pub(super) items: HashMap<usize, (ShapeKey, Arc<Vec<Item>>)>,
}

impl Charts {
    /// 読んだ値を捨てる（計算し直した・文書を替えたとき）。
    pub(super) fn forget(&mut self) {
        self.points.clear();
        self.shapes.clear();
        self.items.clear();
    }
}

impl App {
    /// 選んでいるグラフの番号（グラフを 1 つだけ選んでいるとき）。
    /// 図の名前（名前ボックスに出す）。
    pub(super) fn object_name(&self, p: Pick) -> String {
        match p {
            Pick::Chart(i) => self.sheet().charts[i].name.to_string(),
            Pick::Shape(i) => self.sheet().shapes[i].name.to_string(),
        }
    }

    /// 選んでいるグラフ（1 つだけのとき）。
    pub(super) fn picked_chart(&self) -> Option<&Chart> {
        self.chart_selected().map(|i| &self.sheet().charts[i])
    }

    fn chart_selected(&self) -> Option<usize> {
        match self.picked()[..] {
            [Pick::Chart(i)] => Some(i),
            _ => None,
        }
    }

    /// 選んでいる図（元に戻すなどでなくなったものは除く）。
    pub(super) fn picked(&self) -> Vec<Pick> {
        let s = self.sheet();
        let mut v = self.charts.selected.clone();
        v.retain(|p| match *p {
            Pick::Chart(i) => i < s.charts.len(),
            Pick::Shape(i) => i < s.shapes.len(),
        });
        v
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
        if !self.charts.selected.is_empty() {
            self.charts.selected.clear();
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
    pub(super) fn chart_corner(&self, c: &Corner) -> (f32, f32) {
        self.corner_in(c, self.side_of(c))
    }

    /// 角が、固定した枠の中（行・列）にあるか。
    pub(super) fn side_of(&self, c: &Corner) -> (bool, bool) {
        let (r, k) = self.frozen();
        (c.row < r, c.col < k)
    }

    /// 固定した側（`side`）か、動く側の並びでの、角の位置（DIP）。
    fn corner_in(&self, c: &Corner, side: (bool, bool)) -> (f32, f32) {
        (
            self.header_w + self.col_x(c.col, side.1) + self.col_dip(c.col) * c.x.min(1.0),
            self.painter.row_h + self.row_y(c.row, side.0) + self.row_dip(c.row) * c.y.min(1.0),
        )
    }

    /// 位置（DIP）が、固定した枠の中（行・列）か。
    fn side_at(&self, x: f32, y: f32) -> (bool, bool) {
        let (w, h) = self.frozen_size();
        let (r, c) = self.frozen();
        (
            r > 0 && y - self.painter.row_h < h,
            c > 0 && x - self.header_w < w,
        )
    }

    /// 位置（DIP）の角。表の外（左・上）は端にする。
    pub(super) fn corner_at(&self, x: f32, y: f32) -> Corner {
        self.corner_from(x, y, self.side_at(x, y))
    }

    /// 図の枠の左上・右下の角（右下は、左上と同じ側の並びで測る）。
    pub(super) fn corners_at(&self, b: (f32, f32, f32, f32)) -> (Corner, Corner) {
        let side = self.side_at(b.0, b.1);
        (
            self.corner_from(b.0, b.1, side),
            self.corner_from(b.2, b.3, side),
        )
    }

    fn corner_from(&self, x: f32, y: f32, side: (bool, bool)) -> Corner {
        let mut out = Corner::default();
        let mut x = x - self.header_w;
        let mut col = 0;
        if !side.1 {
            col = self.left;
            x -= self.frozen_size().0;
        }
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
        let mut row = 0;
        if !side.0 {
            row = self.top;
            y -= self.frozen_size().1;
        }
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

    /// 図の枠（DIP）。
    pub(super) fn frame_of(&self, p: Pick) -> Frame {
        if let Some(l) = self.charts.live.iter().find(|l| l.pick == p) {
            return l.now;
        }
        if self.chart_sheet() {
            // グラフだけのシートでは、窓いっぱいに出す
            let (w, h) = self.size_px;
            let all = (0.0, 0.0, self.painter.to_dip(w), self.painter.to_dip(h));
            return Frame::of(all, 0.0, (false, false));
        }
        // 図形は、幅か高さのないもの（まっすぐな線）もある
        let (from, to, min, turn) = match p {
            Pick::Chart(i) => {
                let c = &self.sheet().charts[i];
                (&c.from, &c.to, 10.0, Default::default())
            }
            Pick::Shape(i) => {
                let c = &self.sheet().shapes[i];
                (&c.from, &c.to, 0.0, c.view.turn())
            }
        };
        let (l, t) = self.chart_corner(from);
        let (r, b) = self.corner_in(to, self.side_of(from));
        let b = (l, t, r.max(l + min), b.max(t + min));
        Frame::of(b, turn.angle, (turn.flip_h, turn.flip_v))
    }

    /// 今の枠での図形（動かしている途中なら、その向き・形にしたもの）。
    fn shape_now(&self, i: usize, f: &Frame) -> Option<Object> {
        let o = &self.sheet().shapes[i];
        let t = o.view.turn();
        let adjust = self
            .charts
            .adjust
            .as_ref()
            .filter(|_| self.charts.live.iter().any(|l| l.pick == Pick::Shape(i)));
        let route = self
            .charts
            .route
            .filter(|_| self.charts.live.iter().any(|l| l.pick == Pick::Shape(i)));
        if adjust.is_none()
            && route.is_none()
            && t.angle == f.angle
            && (t.flip_h, t.flip_v) == f.flip
        {
            return None;
        }
        let mut o = o.clone();
        let v = Arc::make_mut(&mut o.view);
        v.set_turn(f.angle, f.flip.0, f.flip.1);
        if let Some(a) = adjust {
            v.set_adjust(a.clone());
        }
        if let Some((p, _)) = route
            && v.preset() != Some(p)
        {
            v.set_preset(p);
        }
        Some(o)
    }

    /// 選んでいる図の枠とつまみ。
    fn marks_of(&self, p: Pick, f: &Frame) -> Marks {
        let grips = || GRIPS.map(|g| f.grip(g)).to_vec();
        let Pick::Shape(i) = p else {
            return Marks {
                outline: f.outline(),
                grips: grips(),
                ..Marks::default()
            };
        };
        let now = self.shape_now(i, f);
        let o = now.as_ref().unwrap_or(&self.sheet().shapes[i]);
        let b = f.bounds();
        let adjust = shape::handle_points(o, (b.2 - b.0, b.3 - b.1), self.painter.point())
            .into_iter()
            .map(|p| (b.0 + p.0, b.1 + p.1))
            .collect();
        if shape::is_line(o) {
            return Marks {
                grips: f.ends().to_vec(),
                adjust,
                ..Marks::default()
            };
        }
        Marks {
            outline: f.outline(),
            grips: grips(),
            turn: Some(f.turn_handle()),
            adjust,
            ..Marks::default()
        }
    }

    /// 図を、奥から手前の順に。
    pub(super) fn stacked(&self) -> Vec<Pick> {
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
        self.painter.rough =
            matches!(self.drag, Some(Drag::Chart(m)) if m.moved && matches!(m.how, How::Size(_)));
        self.place_drawn();
        if !self.charts.sites.is_empty() {
            self.painter.charts.push(ChartBox {
                at: (0.0, 0.0, 0.0, 0.0),
                clip: None,
                content: Picture::Shape(Arc::default()),
                marks: Some(Marks {
                    sites: self.charts.sites.clone(),
                    ..Marks::default()
                }),
            });
        }
    }

    fn place_drawn(&mut self) {
        if let Some(Drag::Chart(m)) = self.drag
            && m.how == How::Draw
            && m.moved
            && let Some((o, f, _)) = self.drafted(&m)
        {
            let at = f.bounds();
            let items = shape::layout(&o, (at.2 - at.0, at.3 - at.1), self.painter.point());
            let content = Picture::Shape(Arc::new(items));
            // ほかの図の後（一番手前）に描く
            self.place_all();
            self.painter.charts.push(ChartBox {
                at,
                clip: None,
                content,
                marks: None,
            });
            return;
        }
        self.place_all();
        if let Some(line) = self.ink_shown() {
            // 線は、画面の位置で持っている
            let at = (
                0.0,
                0.0,
                self.painter.to_dip(self.size_px.0),
                self.painter.to_dip(self.size_px.1),
            );
            self.painter.charts.push(ChartBox {
                at,
                clip: None,
                content: Picture::Shape(Arc::new(vec![line])),
                marks: None,
            });
        }
    }

    fn place_all(&mut self) {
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
        // 写しながら動かしている間は、元の図も出す
        let copying = match self.drag {
            Some(Drag::Chart(m)) => m.how == How::Move && held(VK_CONTROL),
            _ => false,
        };
        let mut list: Vec<(Pick, Option<Frame>)> = Vec::new();
        for p in self.stacked() {
            if copying && let Some(l) = self.charts.live.iter().find(|l| l.pick == p) {
                list.push((p, Some(l.from)));
            }
            list.push((p, None));
        }
        let editing = self.charts.text.as_ref().map(|t| t.index);
        for (p, old) in list {
            let mut f = old.unwrap_or_else(|| self.frame_of(p));
            // 文字を編集している間は、傾けずに出す
            if editing.map(Pick::Shape) == Some(p) {
                f.angle = 0.0;
            }
            let at = f.bounds();
            // 回した図形・矢印は枠から少しはみ出す
            let out = match p {
                Pick::Chart(_) => 0.0,
                Pick::Shape(_) => (at.2 - at.0).max(at.3 - at.1) + 40.0,
            };
            let panes = self.panes_of(p, at, out, (w, h));
            if panes.is_empty() {
                continue;
            }
            // 動かす間の計算の誤差で作り直さないように、細かい端数を落とす
            let side = |v: f32| (v * 64.0).round() / 64.0;
            let size = (side(at.2 - at.0), side(at.3 - at.1));
            let content = match p {
                Pick::Chart(i) => Picture::Chart(self.chart_shapes(i, &charts[i], size)),
                Pick::Shape(i) if editing == Some(i) => {
                    let mut o = self.shape_now(i, &f).unwrap_or_else(|| shapes[i].clone());
                    if let [part] = &mut Arc::make_mut(&mut o.view).parts[..] {
                        part.text = None;
                    }
                    let items = self.shape_layout(&o, size);
                    Picture::Shape(Arc::new(items))
                }
                Pick::Shape(i) => match self.shape_now(i, &f) {
                    Some(o) => {
                        let linked = shape::linked(&o, &self.doc.book, &self.ctx, self.sheet);
                        let o = linked.as_ref().unwrap_or(&o);
                        let items = self.shape_layout(o, size);
                        Picture::Shape(Arc::new(items))
                    }
                    None => Picture::Shape(self.shape_items(i, &shapes[i], size)),
                },
            };
            let marked = old.is_none() && editing.is_none() && self.charts.selected.contains(&p);
            let marks = marked.then(|| self.marks_of(p, &f));
            let picture = match &content {
                Picture::Chart(s) => (Some(s.clone()), None),
                Picture::Shape(s) => (None, Some(s.clone())),
            };
            // 固定した枠にまたがる図は、部分ごとに分けて描く
            for (k, (dx, dy, clip)) in panes.into_iter().enumerate() {
                let content = match &picture {
                    (Some(s), _) => Picture::Chart(s.clone()),
                    (_, Some(s)) => Picture::Shape(s.clone()),
                    _ => continue,
                };
                self.painter.charts.push(ChartBox {
                    at: (at.0 + dx, at.1 + dy, at.2 + dx, at.3 + dy),
                    clip,
                    content,
                    marks: marks.clone().filter(|_| k == 0),
                });
            }
        }
    }

    /// 図を出す部分（枠からのずれと、出してよい範囲）。`frame_of` の位置のある部分を先にする。
    fn panes_of(
        &self,
        p: Pick,
        at: Box4,
        out: f32,
        (w, h): (f32, f32),
    ) -> Vec<(f32, f32, Option<Box4>)> {
        let hits = |b: Box4, a: Box4| {
            b.0 - out <= a.2 && b.1 - out <= a.3 && b.2 + out >= a.0 && b.3 + out >= a.1
        };
        let (hw, hh) = (self.header_w, self.painter.row_h);
        if self.chart_sheet() {
            return if p == Pick::Chart(0) {
                vec![(0.0, 0.0, Some((0.0, 0.0, w, h)))]
            } else {
                Vec::new()
            };
        }
        let (fr, fc) = self.frozen();
        if (fr, fc) == (0, 0) {
            let a = (hw, hh, w, h);
            return if hits(at, a) {
                vec![(0.0, 0.0, None)]
            } else {
                Vec::new()
            };
        }
        let from = match p {
            Pick::Chart(i) => self.sheet().charts[i].from,
            Pick::Shape(i) => self.sheet().shapes[i].from,
        };
        let live = self.charts.live.iter().any(|l| l.pick == p);
        let base = if live {
            self.side_at(at.0, at.1)
        } else {
            self.side_of(&from)
        };
        // 固定した側の並びから見た、動く側の並びのずれ
        let (fw, fh) = self.frozen_size();
        let shift = (
            fw - self.cols_width(0, self.left),
            fh - self.rows_height(0, self.top),
        );
        let mut list = Vec::new();
        for y in [base.0, !base.0] {
            for x in [base.1, !base.1] {
                if (y && fr == 0) || (x && fc == 0) {
                    continue;
                }
                let d = |fixed: bool, base: bool, s: f32| match (base, fixed) {
                    (true, false) => s,
                    (false, true) => -s,
                    _ => 0.0,
                };
                let (dx, dy) = (d(x, base.1, shift.0), d(y, base.0, shift.1));
                let area = (
                    if x { hw } else { hw + fw },
                    if y { hh } else { hh + fh },
                    if x { hw + fw } else { w },
                    if y { hh + fh } else { h },
                );
                if hits((at.0 + dx, at.1 + dy, at.2 + dx, at.3 + dy), area) {
                    list.push((dx, dy, Some(area)));
                }
            }
        }
        list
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
        let s = Arc::new(self.shape_layout(o, size));
        self.charts.items.insert(i, (key, s.clone()));
        s
    }

    /// 図形を並べ、中のグラフに値を入れる。
    fn shape_layout(&self, o: &Object, size: (f32, f32)) -> Vec<Item> {
        let zoom = self.painter.point();
        if let shape::Sort::Control(_) = o.sort() {
            let moved = self.charts.thumb.and_then(|(i, _, v)| {
                Arc::ptr_eq(&self.sheet().shapes.get(i)?.xml, &o.xml).then_some(v)
            });
            let book = &self.doc.book;
            let items = book.control_items(&self.ctx, self.sheet, o, size, zoom, moved);
            if let Some(items) = items {
                return items;
            }
        }
        if matches!(o.sort(), shape::Sort::Slicer | shape::Sort::Timeline)
            && let Some(mut s) = self.doc.book.slicer(self.sheet, o)
        {
            if let Some(t) = self.slicer_span(o) {
                s = t;
            }
            let scroll = self.slicer_scroll(&s.name);
            return self.doc.book.slicer_draw(&self.ctx, &s, size, zoom, scroll);
        }
        let mut items = shape::layout(o, size, zoom);
        if o.charts.is_empty() {
            return items;
        }
        let (_, _, w, h) = self.sheet().object_box(&o.from, &o.to);
        let k = |emu: f64, dip: f32| if dip > 0.0 { emu / f64::from(dip) } else { 0.0 };
        let (kx, ky) = (k(w, size.0), k(h, size.1));
        for i in &mut items {
            if let Item::Chart {
                index,
                size,
                shapes,
                ..
            } = i
                && let Some(c) = o.charts.get(*index)
            {
                let real = (f64::from(size.0) * kx, f64::from(size.1) * ky);
                *shapes = Arc::new(self.chart_draw(c, &self.chart_points(c), *size, real));
            }
        }
        items
    }

    fn chart_points(&self, c: &Chart) -> Vec<Points> {
        c.series
            .iter()
            .map(|s| chart::points(&self.doc.book, &self.ctx, self.sheet, s))
            .collect()
    }

    /// グラフを並べる（`real` は Excel での大きさ。EMU）。
    fn chart_draw(
        &self,
        c: &Chart,
        points: &[Points],
        size: (f32, f32),
        real: (f64, f64),
    ) -> Vec<Shape> {
        let (text, line) = self.painter.chart_line();
        // 目盛りの数は、Excel での大きさで決める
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
            point: (point(size.0, real.0), point(size.1, real.1)),
            width: &|t| self.painter.text_width(t) * text,
            dates: self.sys(),
            colors: self.accents(),
        };
        layout(c, points, size, &m)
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
                let p = Arc::new(self.chart_points(c));
                self.charts.points.insert(i, p.clone());
                p
            }
        };
        let (_, _, w, h) = self.sheet().object_box(&c.from, &c.to);
        let s = Arc::new(self.chart_draw(c, &points, size, (w, h)));
        self.charts.shapes.insert(i, (key, s.clone()));
        s
    }

    /// 位置（ピクセル）の図と、つかむ所。
    pub(super) fn chart_at(&self, x: i32, y: i32) -> Option<(Pick, How)> {
        let at = (self.painter.to_dip(x), self.painter.to_dip(y));
        if at.0 < self.header_w || at.1 < self.painter.row_h {
            return None;
        }
        if self.sheet().charts.is_empty() && self.sheet().shapes.is_empty() {
            return None;
        }
        if self.chart_sheet() {
            return Some((Pick::Chart(0), How::Move));
        }
        for p in self.picked().into_iter().rev() {
            let m = self.marks_of(p, &self.frame_of(p));
            let find = |list: &[(f32, f32)]| list.iter().position(|q| near(*q, at));
            if let Some(n) = find(&m.adjust) {
                return Some((p, How::Adjust(n)));
            }
            if let Some(n) = find(&m.grips) {
                return Some((
                    p,
                    if m.grips.len() == 2 {
                        How::End(n)
                    } else {
                        How::Size(GRIPS[n])
                    },
                ));
            }
            if m.turn.is_some_and(|t| near(t[1], at)) {
                return Some((p, How::Turn));
            }
        }
        self.stacked()
            .into_iter()
            .rev()
            .find(|p| {
                let b = self.frame_of(*p).bounds();
                match p {
                    Pick::Chart(_) => (b.0..=b.2).contains(&at.0) && (b.1..=b.3).contains(&at.1),
                    // 線・塗りのない図形は、線の上だけ
                    Pick::Shape(i) => self
                        .charts
                        .items
                        .get(i)
                        .is_some_and(|s| shape::hit(&s.1, (at.0 - b.0, at.1 - b.1), 4.0)),
                }
            })
            .map(|p| (p, How::Move))
    }

    /// 左ボタンを押した。図の上なら選んで動かし始める。
    pub(super) fn chart_down(&mut self, x: i32, y: i32, twice: bool) -> bool {
        self.charts.live.clear();
        self.charts.adjust = None;
        let start = (self.painter.to_dip(x), self.painter.to_dip(y));
        if self.charts.draft.is_some() {
            if start.0 < self.header_w || start.1 < self.painter.row_h {
                self.charts.draft = None;
                return false;
            }
            self.end_edit(true);
            self.charts.selected.clear();
            if self.inking() {
                self.charts.track = vec![start];
                self.invalidate();
            }
            self.drag = Some(Drag::Chart(Moving::draw(start)));
            return true;
        }
        let Some((pick, how)) = self.chart_at(x, y) else {
            self.chart_deselect();
            return false;
        };
        self.end_edit(true);
        if how == How::Move
            && let Pick::Shape(i) = pick
            && self.slicer_press(i, start)
        {
            return true;
        }
        if how == How::Move
            && !held(VK_CONTROL)
            && !self.charts.selected.contains(&pick)
            && let Pick::Shape(i) = pick
            && self.control_press(i, start)
        {
            return true;
        }
        if twice
            && how == How::Move
            && let Pick::Shape(i) = pick
        {
            self.charts.selected = vec![pick];
            self.shape_text_begin(i, "");
            return true;
        }
        if self.chart_sheet() || (how != How::Draw && self.denied("objects")) {
            // 選ぶだけ（動かさない）
            self.charts.selected = vec![pick];
            self.sync_formula();
            self.invalidate();
            return true;
        }
        let more = held(VK_SHIFT) || held(VK_CONTROL);
        let there = self.charts.selected.contains(&pick);
        let click = match (there, more, how) {
            (true, true, How::Move) => Click::Drop,
            (true, false, How::Move) => Click::Only,
            _ => Click::Nothing,
        };
        if !there {
            if !more {
                self.charts.selected.clear();
            }
            self.charts.selected.push(pick);
        }
        let picks = match how {
            How::End(_) | How::Adjust(_) => vec![pick],
            _ => self.picked(),
        };
        self.charts.live = self.live_of(&picks);
        self.drag = Some(Drag::Chart(Moving {
            how,
            lead: pick,
            start,
            now: start,
            moved: false,
            click,
        }));
        self.invalidate();
        true
    }

    pub(super) fn live_of(&self, picks: &[Pick]) -> Vec<Live> {
        let live = |p: &Pick| {
            let f = self.frame_of(*p);
            Live {
                pick: *p,
                from: f,
                now: f,
            }
        };
        picks.iter().map(live).collect()
    }

    /// 右ボタンを押した。図の上なら選ぶ。
    pub(super) fn chart_right_down(&mut self, x: i32, y: i32) -> bool {
        self.charts.draft = None;
        match self.chart_at(x, y) {
            Some((p, _)) => {
                self.end_edit(true);
                if !self.charts.selected.contains(&p) {
                    self.charts.selected = vec![p];
                }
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
        let Some(Drag::Chart(mut m)) = self.drag else {
            return;
        };
        m.now = (self.painter.to_dip(x), self.painter.to_dip(y));
        if m.how == How::Draw && self.inking() {
            if self.charts.track.last() != Some(&m.now) && self.charts.track.len() < 20_000 {
                self.charts.track.push(m.now);
                self.invalidate();
            }
            return;
        }
        let d = (m.now.0 - m.start.0, m.now.1 - m.start.1);
        if !m.moved && d.0.abs() + d.1.abs() < 2.0 {
            return;
        }
        m.moved = true;
        self.drag = Some(Drag::Chart(m));
        self.invalidate();
        if m.how == How::Thumb {
            if self.charts.span.is_some() {
                self.span_drag(m.now);
                return;
            }
            self.thumb_drag(d);
            return;
        }
        let (shift, ctrl) = (held(VK_SHIFT), held(VK_CONTROL));
        let Some(lead) = self.charts.live.iter().find(|l| l.pick == m.lead).copied() else {
            return;
        };
        let f = lead.from;
        match m.how {
            How::Thumb => {}
            How::Draw => {
                let line = self
                    .charts
                    .draft
                    .and_then(|k| shape::KINDS.get(k))
                    .is_some_and(|k| k.line);
                self.show_sites(line.then_some(m.now), None);
            }
            How::Move => {
                // Shift: 縦か横だけに動かす
                let d = match (shift, d.0.abs() >= d.1.abs()) {
                    (true, true) => (d.0, 0.0),
                    (true, false) => (0.0, d.1),
                    _ => d,
                };
                for l in &mut self.charts.live {
                    l.now = l.from.shifted(d);
                }
            }
            How::Size(g) => {
                let keep = shift
                    || matches!(m.lead, Pick::Shape(i)
                        if shape::keeps_aspect(&self.sheet().shapes[i]));
                let to = f.pulled(g, d, keep, ctrl);
                let k = |a: f32, b: f32| if b > 0.0 { a / b } else { 1.0 };
                let (kw, kh) = (k(to.0, f.w), k(to.1, f.h));
                for l in &mut self.charts.live {
                    let to = if l.pick == m.lead {
                        to
                    } else {
                        (l.from.w * kw, l.from.h * kh)
                    };
                    l.now = l.from.sized(g, l.limited(to), ctrl);
                }
            }
            How::End(n) => {
                let mut ends = f.ends();
                let to = (ends[n].0 + d.0, ends[n].1 + d.1);
                // コネクタは、図形の決まった場所につながる
                let own = match m.lead {
                    Pick::Shape(i) if self.sheet().shapes[i].xml.contains("cxnSp") => Some(i),
                    _ => None,
                };
                let joint = own
                    .filter(|_| !shift)
                    .and_then(|i| self.joint_at(m.now, Some(i)));
                self.show_sites(own.map(|_| m.now), own);
                ends[n] = match joint {
                    Some(j) => j.at,
                    None if shift => snapped(ends[1 - n], to, 15.0),
                    None => to,
                };
                self.charts.joint = joint;
                self.charts.route = own.and_then(|i| {
                    let mut at = [joint; 2];
                    at[1 - n] = self.joint_of(i, 1 - n);
                    let name = self.sheet().shapes[i].view.preset()?.to_owned();
                    self.route(&name, at)
                });
                let angle = self.charts.route.map_or(f.angle, |r| r.1);
                if let [l] = &mut self.charts.live[..] {
                    l.now = Frame::of_ends(ends, angle);
                }
            }
            How::Turn => {
                let a = |p: (f32, f32)| (p.1 - f.c.1).atan2(p.0 - f.c.0).to_degrees();
                let to = f.angle + a(m.now) - a(m.start);
                let step = if shift { 15.0 } else { 1.0 };
                let by = (to / step).round() * step - f.angle;
                for l in &mut self.charts.live {
                    if let Pick::Shape(_) = l.pick {
                        l.now.angle = (l.from.angle + by).rem_euclid(360.0);
                    }
                }
            }
            How::Adjust(n) => {
                if let Pick::Shape(i) = m.lead {
                    let b = f.bounds();
                    self.charts.adjust = shape::handle_drag(
                        &self.sheet().shapes[i],
                        (b.2 - b.0, b.3 - b.1),
                        self.painter.point(),
                        n,
                        (m.now.0 - b.0, m.now.1 - b.1),
                    );
                }
            }
        }
    }

    /// 動かすのをやめる（元の位置のまま）。
    fn chart_cancel(&mut self) {
        self.drag = None;
        self.charts.live.clear();
        self.charts.adjust = None;
        self.charts.sites.clear();
        self.charts.track.clear();
        self.charts.thumb = None;
        self.charts.span = None;
        self.charts.items.clear();
        (self.charts.joint, self.charts.route) = (None, None);
        self.invalidate();
    }

    /// ボタンを離した。動いていれば位置を変える（元に戻せる）。
    pub(super) fn chart_drop(&mut self) {
        let Some(Drag::Chart(m)) = self.drag.take() else {
            return;
        };
        let live = std::mem::take(&mut self.charts.live);
        let adjust = self.charts.adjust.take();
        self.charts.sites.clear();
        if m.how == How::Thumb {
            if self.charts.span.is_some() {
                self.span_drop();
                return;
            }
            self.thumb_drop();
            return;
        }
        if m.how == How::Draw && self.inking() {
            self.ink_drop();
            return;
        }
        if m.how == How::Draw {
            self.shape_draw(&m);
            return;
        }
        if !m.moved {
            match m.click {
                Click::Nothing => {}
                Click::Only => self.charts.selected = vec![m.lead],
                Click::Drop => self.charts.selected.retain(|p| *p != m.lead),
            }
            return;
        }
        if m.how == How::Move && held(VK_CONTROL) {
            self.copy_to(&live);
            return;
        }
        self.settle(live, m.how, adjust);
        (self.charts.joint, self.charts.route) = (None, None);
    }

    /// グラフを変える（1 回の操作として元に戻せる）。
    fn chart_edit(&mut self, i: usize, f: impl FnOnce(&mut Chart)) {
        let sheet = self.sheet;
        let r = self.doc.edit(|b, ctx| {
            if let Some(old) = b.sheets[sheet].charts.get(i).cloned() {
                let mut c = old.clone();
                f(&mut c);
                let c = change_chart(&old, c, b, ctx, sheet);
                Arc::make_mut(&mut b.sheets[sheet].charts)[i] = c;
            }
            Ok(())
        });
        if let Err(e) = r {
            error_box(self.frame, &format!("グラフを変えられませんでした: {e}"));
        }
        self.after_edit();
    }

    /// 選んでいる図を消す。`cut` は切り取り（貼り付けるときのため、スライサーの設定を残す。残ったものは
    /// 保存するときに除く）。
    pub(super) fn chart_remove(&mut self, cut: bool) {
        let mut picks = self.picked();
        if picks.is_empty() {
            return;
        }
        self.charts.selected.clear();
        // 番号がずれないよう、後ろから
        picks.sort_unstable();
        let sheet = self.sheet;
        let _ = self.doc.edit(|b, _| {
            let s = &mut b.sheets[sheet];
            for p in picks.iter().rev() {
                match *p {
                    Pick::Chart(i) => drop(Arc::make_mut(&mut s.charts).remove(i)),
                    Pick::Shape(i) => drop(Arc::make_mut(&mut s.shapes).remove(i)),
                }
            }
            if !cut {
                b.tidy_slicers();
            }
            Ok(())
        });
        self.after_edit();
        set_status(match picks[..] {
            [Pick::Chart(_)] => "グラフを削除しました（Ctrl+Z で戻せます）",
            _ => "図形を削除しました（Ctrl+Z で戻せます）",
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
        (c.from, c.to) = self.corners_at((l, t, l + SIZE.0, t + SIZE.1));
        let sheet = self.sheet;
        self.doc
            .edit(|b, _| {
                Arc::make_mut(&mut b.sheets[sheet].charts).push(c);
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        self.charts.selected = vec![Pick::Chart(self.sheet().charts.len() - 1)];
        self.after_edit();
        Ok(())
    }

    /// 図・つまみの上なら、マウスカーソルの形。
    pub(super) fn chart_cursor(&self, x: i32, y: i32) -> Option<PCWSTR> {
        if self.charts.draft.is_some() {
            return Some(IDC_CROSS);
        }
        let (p, how) = self.chart_at(x, y)?;
        if how == How::Move
            && let Pick::Shape(i) = p
            && !self.charts.selected.contains(&p)
            && self.is_control(i)
        {
            return Some(IDC_HAND);
        }
        if how == How::Move
            && let Pick::Shape(i) = p
            && self.slicer_hot(i, (self.painter.to_dip(x), self.painter.to_dip(y)))
        {
            return Some(IDC_HAND);
        }
        Some(match how {
            How::Move => IDC_SIZEALL,
            How::Turn => IDC_HAND,
            How::Adjust(_) => IDC_ARROW,
            How::End(_) | How::Draw => IDC_CROSS,
            How::Thumb => IDC_ARROW,
            // 回した図形では、つまみの向きも回る
            How::Size(g) => {
                let a = f32::from(g.1).atan2(f32::from(g.0)).to_degrees();
                match ((a + self.frame_of(p).angle).rem_euclid(180.0) / 45.0).round() as i32 % 4 {
                    0 => IDC_SIZEWE,
                    1 => IDC_SIZENWSE,
                    2 => IDC_SIZENS,
                    _ => IDC_SIZENESW,
                }
            }
        })
    }

    /// キー（図を選んでいるとき）。扱ったら `true`。
    pub(super) fn chart_key(&mut self, vk: VIRTUAL_KEY) -> bool {
        if self.charts.draft.is_some() && vk == VK_ESCAPE {
            self.charts.draft = None;
            self.chart_cancel();
            set_status("準備完了");
            return true;
        }
        let picks = self.picked();
        if picks.is_empty() {
            return false;
        }
        if vk == VK_ESCAPE {
            // 引いている途中なら、引くのだけをやめる
            if matches!(self.drag, Some(Drag::Chart(_))) {
                self.chart_cancel();
            } else {
                self.chart_deselect();
            }
            return true;
        }
        if self.drag.is_some() {
            return true;
        }
        let (shift, ctrl, alt) = (held(VK_SHIFT), held(VK_CONTROL), held(VK_MENU));
        let to = match vk {
            VK_LEFT => (-1.0, 0.0),
            VK_RIGHT => (1.0, 0.0),
            VK_UP => (0.0, -1.0),
            VK_DOWN => (0.0, 1.0),
            VK_DELETE | VK_BACK => {
                self.chart_remove(false);
                return true;
            }
            VK_TAB => {
                let all = self.stacked();
                let at = picks.last().and_then(|p| all.iter().position(|q| q == p));
                let step = if shift { all.len() - 1 } else { 1 };
                self.charts.selected = vec![all[(at.unwrap_or(0) + step) % all.len()]];
                self.invalidate();
                return true;
            }
            VK_F2 | VK_RETURN => {
                if let [Pick::Shape(i)] = picks[..] {
                    self.shape_text_begin(i, "");
                }
                return true;
            }
            // 選んでいないセルは動かさない
            VK_PRIOR | VK_NEXT | VK_HOME | VK_END => return true,
            _ => return false,
        };
        let mut live = self.live_of(&picks);
        let how = if alt {
            // Alt+左・右: 回す
            if to.0 == 0.0 {
                return false;
            }
            let by = if ctrl { 1.0 } else { 15.0 } * to.0;
            for l in &mut live {
                if let Pick::Shape(i) = l.pick
                    && !shape::is_line(&self.sheet().shapes[i])
                {
                    l.now.angle = (l.from.angle + by).rem_euclid(360.0);
                }
            }
            How::Turn
        } else if shift {
            // Shift+矢印: 中心を保って大きさを変える（上・右で大きく）
            let by = if ctrl { 0.01 } else { 0.1 };
            let (kw, kh) = (1.0 + by * to.0, 1.0 - by * to.1);
            for l in &mut live {
                let size = l.limited((l.from.w * kw, l.from.h * kh));
                l.now = l.from.sized(Grip(1, 1), size, true);
            }
            How::Size(Grip(1, 1))
        } else {
            // 矢印: 画面の 1 点
            let by = self.painter.to_dip(1);
            for l in &mut live {
                l.now = l.from.shifted((to.0 * by, to.1 * by));
            }
            How::Move
        };
        self.settle(live, how, None);
        true
    }
}

impl Live {
    /// 大きさの下限（グラフは裏返らず、小さくなりすぎない）。
    fn limited(&self, to: (f32, f32)) -> (f32, f32) {
        match self.pick {
            Pick::Chart(_) => (to.0.max(MIN_SIZE.0), to.1.max(MIN_SIZE.1)),
            Pick::Shape(_) => to,
        }
    }
}

/// キーを押しているか。
pub(super) fn held(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(i32::from(vk.0)) < 0 }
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
    let Some(Some((c, shapes, at, groups))) = with(|a| {
        let b = a.frame_of(*a.picked().first()?).bounds();
        let at = (a.painter.to_px(b.0) + 10, a.painter.to_px(b.1) + 10);
        let c = a.chart_selected().map(|i| a.sheet().charts[i].clone());
        Some((c, a.shape_kinds(), at, a.can_group()))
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
                if stacks(c.kind) {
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
                if has_axes(c.kind) {
                    item(ID_X_TITLE, "項目の軸の題名(&X)...")?;
                    item(ID_Y_TITLE, "値の軸の題名(&Y)...")?;
                }
                let now = c.series.first().and_then(|s| s.labels);
                let l = LABELS.map(|(t, l)| (t, same_labels(l, now)));
                sub("データ ラベル(&B)", ID_LABELS, &l)?;
                if takes_trend(c.kind) {
                    let now = c.series.first().and_then(|s| s.trends.first());
                    let l = TRENDS.map(|(t, k)| (t, now.map(|t| t.kind) == k));
                    sub("近似曲線(&N)", ID_TREND, &l)?;
                }
                item(ID_SERIES, "系列の設定(&I)...")?;
                item(ID_LOOKS, "グラフの設定(&F)...")?;
                item(ID_RANGE, "選んでいるセルをデータにする(&D)")?;
                AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
            }
            if with(|a| a.picked_content().is_some()) == Some(true) {
                item(super::contentui::ID_CONTENT, "中身を編集(&E)...\tF2")?;
                AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
            }
            if with(|a| a.picked_part().is_some()) == Some(true) {
                item(super::ctlui::ID_SETUP, "部品の設定(&P)...")?;
                AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
            }
            if with(|a| a.picked_slicer().is_some()) == Some(true) {
                for (id, t) in super::slicerui::MENU {
                    item(id, t)?;
                }
                AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
            }
            for (id, t) in [
                (ID_CUT, "切り取り\tCtrl+X"),
                (ID_COPY, "コピー\tCtrl+C"),
                (ID_PASTE, "貼り付け\tCtrl+V"),
                (ID_FILL_DOWN, "複製\tCtrl+D"),
            ] {
                item(id, t)?;
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
            super::shapeui::append_menu(menu, &shapes, groups)?;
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

pub(super) const LEGENDS: [(&str, Legend); 5] = [
    ("なし", Legend::None),
    ("右", Legend::Right),
    ("下", Legend::Bottom),
    ("上", Legend::Top),
    ("左", Legend::Left),
];

/// 積み上げられる種類か。
fn stacks(k: ChartKind) -> bool {
    matches!(
        k,
        ChartKind::Column | ChartKind::Bar | ChartKind::Line | ChartKind::Area
    )
}

/// 横と縦の軸のある種類か。
fn has_axes(k: ChartKind) -> bool {
    !k.is_round()
        && !matches!(
            k,
            ChartKind::Map | ChartKind::Radar | ChartKind::Treemap | ChartKind::Sunburst
        )
}

const fn shows(value: bool, category: bool, series: bool, percent: bool) -> Option<Labels> {
    Some(Labels {
        value,
        category,
        series,
        percent,
        pos: LabelPos::Auto,
        look: TextLook {
            size: None,
            color: None,
            bold: None,
        },
    })
}

/// データ ラベルに出すもの。
const LABELS: [(&str, Option<Labels>); 7] = [
    ("なし", None),
    ("値", shows(true, false, false, false)),
    ("項目名", shows(false, true, false, false)),
    ("系列名", shows(false, false, true, false)),
    ("割合（円・ドーナツ）", shows(false, false, false, true)),
    ("項目名と値", shows(true, true, false, false)),
    (
        "項目名と割合（円・ドーナツ）",
        shows(false, true, false, true),
    ),
];

fn same_labels(a: Option<Labels>, b: Option<Labels>) -> bool {
    let key = |l: Option<Labels>| l.map(|l| (l.value, l.category, l.series, l.percent));
    key(a) == key(b)
}

/// 近似曲線の種類。
const TRENDS: [(&str, Option<TrendKind>); 7] = [
    ("なし", None),
    ("線形近似", Some(TrendKind::Linear)),
    ("指数近似", Some(TrendKind::Exponential)),
    ("対数近似", Some(TrendKind::Logarithmic)),
    ("累乗近似", Some(TrendKind::Power)),
    ("多項式近似（2 次）", Some(TrendKind::Polynomial(2))),
    ("移動平均（2 区間）", Some(TrendKind::Average(2))),
];

/// 選んでいるグラフの中身を変える。Excel で作ったグラフの、変えない書式は残る。
fn change(f: impl FnOnce(&mut Chart)) {
    with(|a| {
        if let Some(i) = a.chart_selected() {
            a.chart_edit(i, f);
        }
    });
}

/// ラベルを変える（置き場所と文字の書式は残す）。
fn set_labels(s: &mut chart::Series, l: Option<Labels>) {
    let old = s.labels.unwrap_or_default();
    s.labels = l.map(|l| Labels {
        pos: old.pos,
        look: old.look,
        ..l
    });
}

/// 系列の設定（ラベル・近似曲線・色）。
fn series_dialog() {
    let Some((frame, c, names)) = with(|a| {
        let i = a.chart_selected()?;
        let c = a.sheet().charts[i].clone();
        let names: Vec<String> = c
            .series
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let n = chart::points(&a.doc.book, &a.ctx, a.sheet, s).name;
                if n.is_empty() {
                    format!("系列{}", i + 1)
                } else {
                    n
                }
            })
            .collect();
        Some((a.frame, c, names))
    })
    .flatten() else {
        return;
    };
    let mut k = 0;
    if names.len() > 1 {
        let mut f = Form::new("系列の設定");
        let l = f.list("系列:", &names, 0, 10);
        f.ok("次へ");
        let Some(a) = f.show(frame, &|_| Ok(())) else {
            return;
        };
        k = a.pick(l);
    }
    let Some(s) = c.series.get(k) else { return };
    let kind = s.kind.unwrap_or(c.kind);
    let mut f = Form::new(&format!("系列の設定 - {}", names[k]));
    let shown = LABELS.iter().position(|l| same_labels(l.1, s.labels));
    let shown = f.choice("データ ラベル:", &LABELS.map(|l| l.0), shown.unwrap_or(1));
    let places: Vec<_> = LabelPos::ALL
        .iter()
        .filter(|p| p.0 == LabelPos::Auto || p.0.fits(kind, c.stacking))
        .collect();
    let old = s.labels.unwrap_or_default();
    let place = places.iter().position(|p| p.0 == old.pos).unwrap_or(0);
    let list: Vec<&str> = places.iter().map(|p| p.1).collect();
    let place = f.choice("ラベルの位置:", &list, place);
    let size = |s: Option<f32>| s.map_or(String::new(), |s| s.to_string());
    let label_size = f.text("ラベルの大きさ (pt):", &size(old.look.size));
    let color = s.color.map_or(String::new(), |c| format!("{c:06X}"));
    let color = f.text("色 (RRGGBB):", &color);
    let t = s.trends.first().cloned();
    let trend = takes_trend(kind).then(|| {
        let now = t.clone().unwrap_or_default();
        let at = |k: TrendKind| match k {
            TrendKind::Linear => 1,
            TrendKind::Exponential => 2,
            TrendKind::Logarithmic => 3,
            TrendKind::Power => 4,
            TrendKind::Polynomial(_) => 5,
            TrendKind::Average(_) => 6,
        };
        let all = [
            "なし",
            "線形近似",
            "指数近似",
            "対数近似",
            "累乗近似",
            "多項式近似",
            "移動平均",
        ];
        let n = match now.kind {
            TrendKind::Polynomial(n) | TrendKind::Average(n) => n,
            _ => 2,
        };
        (
            f.choice("近似曲線:", &all, t.as_ref().map_or(0, |t| at(t.kind))),
            f.text("次数・区間:", &n.to_string()),
            f.text("前方補外:", &now.ahead.to_string()),
            f.text("後方補外:", &now.back.to_string()),
            f.check("グラフに数式を表示する", now.equation),
            f.check("グラフに R-2 乗値を表示する", now.r2),
        )
    });
    let read = |a: &super::form::Answers| -> std::result::Result<chart::Series, String> {
        let mut s = s.clone();
        s.color = match a.text(color).trim().trim_start_matches('#') {
            "" => None,
            t => Some(
                u32::from_str_radix(t, 16)
                    .ok()
                    .filter(|_| t.len() == 6)
                    .ok_or("色は 4472C4 のような 16 進の 6 桁で入れてください。")?,
            ),
        };
        s.labels = LABELS[a.pick(shown)].1.map(|l| Labels {
            pos: places[a.pick(place)].0,
            look: old.look,
            ..l
        });
        let size = text_size(a, label_size)?;
        if let Some(l) = &mut s.labels {
            l.look.size = size;
        }
        if let Some((kind, n, ahead, back, equation, r2)) = trend {
            let n = a.number(n, "次数・区間")?.unwrap_or(2.0).clamp(2.0, 255.0) as u8;
            let kind = match a.pick(kind) {
                0 => None,
                1 => Some(TrendKind::Linear),
                2 => Some(TrendKind::Exponential),
                3 => Some(TrendKind::Logarithmic),
                4 => Some(TrendKind::Power),
                5 => Some(TrendKind::Polynomial(n.min(6))),
                _ => Some(TrendKind::Average(n)),
            };
            match kind {
                None => s.trends.clear(),
                Some(kind) => {
                    let t = Trend {
                        kind,
                        ahead: a.number(ahead, "前方補外")?.unwrap_or(0.0).max(0.0),
                        back: a.number(back, "後方補外")?.unwrap_or(0.0).max(0.0),
                        equation: a.on(equation),
                        r2: a.on(r2),
                        ..s.trends.first().cloned().unwrap_or_default()
                    };
                    s.trends.truncate(1);
                    s.trends = std::iter::once(t)
                        .chain(s.trends.drain(..).skip(1))
                        .collect();
                }
            }
        }
        Ok(s)
    };
    if let Some(a) = f.show(frame, &|a| read(a).map(drop))
        && let Ok(s) = read(&a)
    {
        change(|c| c.series[k] = s);
    }
}

/// 文字の大きさ（空なら既定）。
fn text_size(a: &super::form::Answers, i: usize) -> std::result::Result<Option<f32>, String> {
    match a.number(i, "文字の大きさ")? {
        None => Ok(None),
        Some(v) if (1.0..=409.0).contains(&v) => Ok(Some(v as f32)),
        _ => Err("文字の大きさは 1～409 で入れてください。".into()),
    }
}

/// グラフ全体の設定（文字の大きさ・軸の範囲・種類ごとの設定）。
fn looks_dialog() {
    let Some((frame, c)) = with(|a| {
        let i = a.chart_selected()?;
        Some((a.frame, a.sheet().charts[i].clone()))
    })
    .flatten() else {
        return;
    };
    let mut f = Form::new("グラフの設定");
    f.note("文字の大きさ（ポイント。空にすると既定の大きさ）", 1);
    let l = &c.looks;
    let sizes = [
        ("グラフの全体:", l.all),
        ("題名:", l.title),
        ("凡例:", l.legend),
        ("項目の軸:", l.ticks[0]),
        ("値の軸:", l.ticks[1]),
        ("項目の軸の題名:", l.axis_titles[0]),
        ("値の軸の題名:", l.axis_titles[1]),
    ];
    let shown = if has_axes(c.kind) { 7 } else { 3 };
    let size = |s: Option<f32>| s.map_or(String::new(), |s| s.to_string());
    let ids: Vec<usize> = sizes[..shown]
        .iter()
        .map(|(n, l)| f.text(n, &size(l.size)))
        .collect();
    let bold = f.check("題名を太字にする", l.title.bold == Some(true));
    let num = |v: Option<f64>| v.map_or(String::new(), |v| v.to_string());
    let axis = has_axes(c.kind).then(|| {
        f.note("値の軸の範囲（空にすると自動）", 1);
        let r = c.ranges[0];
        [
            f.text("最小値:", &num(r.min)),
            f.text("最大値:", &num(r.max)),
            f.text("目盛りの間隔:", &num(r.major)),
        ]
    });
    let gap = matches!(c.kind, ChartKind::Column | ChartKind::Bar)
        .then(|| f.text("棒の間隔 (%):", &c.bars.gap.to_string()));
    let totals = (c.kind == ChartKind::Waterfall).then(|| {
        let t: Vec<String> = c.ex.totals.iter().map(|t| (t + 1).to_string()).collect();
        f.text("合計にする棒の番号:", &t.join(","))
    });
    let bins = matches!(c.kind, ChartKind::Histogram | ChartKind::Pareto).then(|| {
        [
            f.text("区間の幅:", &num(c.ex.width)),
            f.text("区間の数:", &num(c.ex.count.map(f64::from))),
            f.text("これより大きい値をまとめる:", &num(c.ex.over)),
            f.text("これ以下の値をまとめる:", &num(c.ex.under)),
        ]
    });
    let p = &c.plus;
    let surface = (c.kind == ChartKind::Surface).then(|| {
        [
            f.check("真上から見る（等高線）", p.flat),
            f.check("線だけで描く（ワイヤーフレーム）", p.wire),
            f.text("上下の角度 (-90〜90):", &p.rot[0].to_string()),
            f.text("左右の回転 (0〜360):", &p.rot[1].to_string()),
            f.text("遠近の強さ (0〜120):", &p.view.to_string()),
        ]
    });
    let stock = (c.kind == ChartKind::Stock).then(|| {
        [
            f.check("高値と安値を線で結ぶ", p.hilo),
            f.check("始値と終値を箱で表す", p.updown),
            f.color("上がった日の色:", Some(p.up.unwrap_or(0xFF_FFFF)), None),
            f.color("下がった日の色:", Some(p.down.unwrap_or(0x40_4040)), None),
        ]
    });
    let splits = [
        "自動（後ろの 1/3）",
        "後ろの個数",
        "この値より小さいもの",
        "この割合 (%) より小さいもの",
    ];
    let of_pie = (c.kind == ChartKind::OfPie).then(|| {
        let (k, v) = match &p.split {
            Split::Last(n) => (1, n.to_string()),
            Split::Below(v) => (2, v.to_string()),
            Split::Percent(v) => (3, v.to_string()),
            _ => (0, String::new()),
        };
        [
            f.check("補助のグラフを縦棒にする", p.bar),
            f.choice("補助のグラフに置くもの:", &splits, k),
            f.text("個数・値・割合:", &v),
            f.text("補助のグラフの大きさ (%):", &p.size.to_string()),
            f.text("間隔 (%):", &p.gap.to_string()),
        ]
    });
    let read = |a: &super::form::Answers| -> std::result::Result<Chart, String> {
        let mut c = c.clone();
        let p = &mut c.plus;
        if let Some([flat, wire, up, turn, view]) = surface {
            (p.flat, p.wire) = (a.on(flat), a.on(wire));
            let near = |i, n, lo: f64, hi: f64, d: f32| -> std::result::Result<f32, String> {
                Ok(a.number(i, n)?.map_or(d, |v| v.clamp(lo, hi) as f32))
            };
            p.rot = [
                near(up, "上下の角度", -90.0, 90.0, 15.0)?,
                near(turn, "左右の回転", 0.0, 360.0, 20.0)?,
            ];
            p.view = near(view, "遠近の強さ", 0.0, 120.0, 30.0)?;
        }
        if let Some([hilo, updown, up, down]) = stock {
            (p.hilo, p.updown) = (a.on(hilo), a.on(updown));
            (p.up, p.down) = (a.color(up), a.color(down));
        }
        if let Some([bar, split, v, size, gap]) = of_pie {
            p.bar = a.on(bar);
            let n = a.number(v, "個数・値・割合")?;
            p.split = match (a.pick(split), n) {
                (0, _) if matches!(p.split, Split::Picked(_)) => p.split.clone(),
                (0, _) => Split::Auto,
                (_, None) => {
                    return Err("補助のグラフに置くものの個数・値・割合を入れてください。".into());
                }
                (1, Some(n)) => Split::Last(n.clamp(0.0, 4000.0) as usize),
                (2, Some(n)) => Split::Below(n),
                (_, Some(n)) => Split::Percent(n),
            };
            p.size = a.number(size, "大きさ")?.unwrap_or(75.0).clamp(5.0, 200.0) as u16;
            p.gap = a.number(gap, "間隔")?.unwrap_or(100.0).clamp(0.0, 500.0) as u16;
        }
        let l = &mut c.looks;
        let [t0, t1] = &mut l.ticks;
        let [a0, a1] = &mut l.axis_titles;
        let all = [&mut l.all, &mut l.title, &mut l.legend, t0, t1, a0, a1];
        for (look, id) in all.into_iter().zip(&ids) {
            look.size = text_size(a, *id)?;
        }
        if a.on(bold) != (l.title.bold == Some(true)) {
            l.title.bold = Some(a.on(bold));
        }
        if let Some([min, max, major]) = axis {
            let r = &mut c.ranges[0];
            r.min = a.number(min, "最小値")?;
            r.max = a.number(max, "最大値")?;
            r.major = a.number(major, "目盛りの間隔")?;
            if r.min.zip(r.max).is_some_and(|(a, b)| a >= b) {
                return Err("最大値は最小値より大きくしてください。".into());
            }
            if r.major.is_some_and(|m| m <= 0.0) {
                return Err("目盛りの間隔は 0 より大きくしてください。".into());
            }
        }
        if let Some(g) = gap {
            c.bars.gap = a.number(g, "棒の間隔")?.unwrap_or(150.0).clamp(0.0, 500.0) as u16;
        }
        if let Some(t) = totals {
            c.ex.totals.clear();
            for p in a.text(t).split([',', '、', ' ']).filter(|p| !p.is_empty()) {
                let n: u32 = p
                    .trim()
                    .parse()
                    .map_err(|_| "棒の番号は 1,5 のように入れてください。")?;
                c.ex.totals.push(n.max(1) - 1);
            }
        }
        if let Some([w, n, over, under]) = bins {
            c.ex.width = a.number(w, "区間の幅")?.filter(|w| *w > 0.0);
            let n = a.number(n, "区間の数")?;
            c.ex.count = n.map(|n| n.clamp(1.0, 1000.0) as u32);
            c.ex.over = a.number(over, "値")?;
            c.ex.under = a.number(under, "値")?;
        }
        Ok(c)
    };
    if let Some(a) = f.show(frame, &|a| read(a).map(drop))
        && let Ok(n) = read(&a)
    {
        change(|c| *c = n);
    }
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
/// 図を変える命令か（保護したシートで断る）。
pub(super) fn edits(id: u16) -> bool {
    (310..=399).contains(&id) || (470..=599).contains(&id) || (ID_INSERT..1200).contains(&id)
}

pub(super) fn command(id: u16) -> bool {
    let nth = |base: u16, n: usize| id.checked_sub(base).map(usize::from).filter(|i| *i < n);
    if let Some(i) = nth(ID_INSERT, ChartKind::ALL.len()) {
        if let Some((frame, Err(e))) = with(|a| (a.frame, a.chart_insert(ChartKind::ALL[i]))) {
            info_box(frame, &e);
        }
        return true;
    }
    if super::shapeui::command(id) {
        return true;
    }
    if with(|a| a.chart_selected()).flatten().is_none() {
        return false;
    }
    if let Some(i) = nth(ID_KIND, ChartKind::ALL.len()) {
        let k = ChartKind::ALL[i];
        if k == ChartKind::Stock {
            let done = with(|a| {
                let i = a.chart_selected()?;
                let mut c = a.sheet().charts[i].clone();
                let volume = chart::is_volume(&a.doc.book, &a.ctx, a.sheet, &c.series);
                Some((
                    a.frame,
                    c.to_stock(volume).map(|()| a.chart_edit(i, |x| *x = c)),
                ))
            });
            if let Some(Some((frame, Err(e)))) = done {
                info_box(frame, &e);
            }
            return true;
        }
        change(|c| {
            let stock = c.kind == ChartKind::Stock;
            if c.kind.is_round() != k.is_round() || k == ChartKind::Surface {
                c.plus.bands.clear();
            }
            c.kind = k;
            if k == ChartKind::OfPie {
                c.plus.gap = 100;
            }
            for s in &mut c.series {
                s.kind = None;
                s.markers = k == ChartKind::Scatter;
                s.lines = false;
                if stock || !matches!(k, ChartKind::Column | ChartKind::Line | ChartKind::Area) {
                    s.secondary = false;
                }
                if !takes_trend(k) {
                    s.trends.clear();
                }
                if let Some(l) = &mut s.labels {
                    if !l.pos.fits(k, c.stacking) {
                        l.pos = LabelPos::Auto;
                    }
                    if l.percent && !k.is_round() {
                        (l.percent, l.value) = (false, true);
                    }
                }
            }
            if !stacks(k) {
                c.stacking = Stacking::None;
            }
            if (k.is_round() || k == ChartKind::Map) && c.legend == Legend::None {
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
    if let Some(i) = nth(ID_LABELS, LABELS.len()) {
        change(|c| c.series.iter_mut().for_each(|s| set_labels(s, LABELS[i].1)));
        return true;
    }
    if let Some(i) = nth(ID_TREND, TRENDS.len()) {
        change(|c| {
            for s in &mut c.series {
                s.trends = TRENDS[i]
                    .1
                    .into_iter()
                    .map(|kind| Trend {
                        kind,
                        ..Trend::default()
                    })
                    .collect();
            }
        });
        return true;
    }
    match id {
        ID_SERIES => series_dialog(),
        ID_LOOKS => looks_dialog(),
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
        _ => return false,
    }
    true
}

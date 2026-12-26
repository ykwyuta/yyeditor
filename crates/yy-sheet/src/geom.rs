//! シートの既定の寸法と、図（グラフ・図形）の置き場所の計算。
//!
//! Excel のファイルの図は「セルと、セルの角からの距離（EMU）」で置かれる。行の高さ・列の幅の既定は、
//! ブックの標準のフォントで変わるので、読んだ値を [`Base`] に残して同じ寸法で書き戻す。

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use yy_formula::Edit;

use crate::Sheet;
use crate::chart::Corner;

/// 1 ピクセル（96 dpi）・1 ポイントの EMU。
pub const PX: f64 = 9525.0;
pub const PT: f64 = 12_700.0;
/// `.xlsx` の行・列の数。
pub(crate) const MAX_ROWS: u64 = 1_048_576;
pub(crate) const MAX_COLS: u32 = 16_384;
/// セルの中の割合の上限（幅の見積もりと実際の差で 1 を少し超えることがある）。
const PART_MAX: f64 = 16.0;

/// ブックの標準のフォント。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BaseFont {
    pub name: String,
    pub size: f32,
    pub family: Option<u8>,
    pub charset: Option<u8>,
    /// テーマの本文のフォントを使う
    pub minor: bool,
    /// ブックのテーマの XML（色・書体・線の太さ。空なら既定）
    pub theme: Arc<str>,
    /// 標準の縦の配置
    pub valign: crate::style::VAlign,
}

impl Default for BaseFont {
    /// 日本語版 Excel の標準。
    fn default() -> BaseFont {
        BaseFont {
            name: "游ゴシック".into(),
            size: 11.0,
            family: Some(3),
            charset: Some(128),
            minor: false,
            theme: "".into(),
            valign: crate::style::VAlign::Center,
        }
    }
}

/// シートの既定の寸法。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Base {
    /// ブックに 1 つ（`.yys` には分けて書く）
    #[serde(skip)]
    pub font: Arc<BaseFont>,
    /// 標準のフォントの数字の幅（ピクセル。見積もり）
    pub digit: f32,
    /// 既定の列の幅（文字数。余白を除く）
    pub col: f32,
    /// ファイルに既定の列の幅が書かれていた
    pub col_set: bool,
    /// 既定の行の高さ（ポイント）と、利用者が決めた高さか
    pub row_pt: f32,
    pub row_set: bool,
}

impl Default for Base {
    /// 日本語版 Excel の標準。
    fn default() -> Base {
        Base {
            font: Arc::default(),
            digit: 8.0,
            col: 8.38,
            col_set: false,
            row_pt: 18.75,
            row_set: false,
        }
    }
}

/// フォントの数字の幅（ピクセル）の見積もり。
pub(crate) fn digit_px(name: &str, size: f32) -> f32 {
    let n = name.to_lowercase();
    let ratio = if n.contains("calibri") {
        0.507
    } else if n.contains("ｍｓ") || n.contains("ms ") || n.contains("times") {
        0.53
    } else if n.contains("aptos") || n.contains("tahoma") || n.contains("segoe") {
        0.54
    } else if n.contains("verdana") || n.contains("メイリオ") || n.contains("meiryo") {
        0.63
    } else {
        0.555
    };
    let size = if size.is_finite() {
        size.clamp(1.0, 409.0)
    } else {
        11.0
    };
    (size * 96.0 / 72.0 * ratio).round().max(1.0)
}

impl Base {
    /// 計算に使える値か（壊れたファイルを避ける）。
    pub(crate) fn usable(&self) -> bool {
        (1.0..=1000.0).contains(&self.digit)
            && (0.0..=256.0).contains(&self.col)
            && (1.0..=500.0).contains(&self.row_pt)
    }

    /// ファイルの列の幅が含む余白（文字数）。
    pub(crate) fn pad(&self) -> f32 {
        5.0 / self.digit
    }

    /// 幅の指定がないときの、既定の列の幅（8 文字と余白を 8 ピクセルの倍数にしたもの）。
    pub(crate) fn plain_col(digit: f32) -> f32 {
        (((8.0 * digit + 5.0) / 8.0).ceil() * 8.0 - 5.0) / digit
    }
}

/// 図を、セルの寸法や行・列の数が変わったときにどう合わせるか。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Placement {
    /// セルに合わせて移動し、大きさも変える
    #[default]
    TwoCell,
    /// 移動するが、大きさは変えない
    OneCell,
    /// 移動も大きさの変更もしない
    Absolute,
}

/// 図の位置と大きさ（EMU。左・上・幅・高さ）。
pub type EmuBox = (f64, f64, f64, f64);

/// セルの寸法を変える前の図の位置（[`Sheet::pin_objects`]）。
#[derive(Clone, Debug, Default)]
pub struct Pins {
    pub(crate) charts: Vec<EmuBox>,
    pub(crate) shapes: Vec<EmuBox>,
}

impl Sheet {
    pub(crate) fn base(&self) -> std::borrow::Cow<'_, Base> {
        match &self.base {
            Some(b) => std::borrow::Cow::Borrowed(b),
            None => std::borrow::Cow::Owned(Base::default()),
        }
    }

    pub(crate) fn col_emu(&self, c: u32) -> f64 {
        if self.col_hidden(c) {
            return 0.0;
        }
        let (digit, col) = match &self.base {
            Some(b) => (b.digit, b.col),
            None => (8.0, 8.38),
        };
        let w = self.col_widths.get(&c).copied().unwrap_or(col);
        ((f64::from(w) * f64::from(digit) + 5.0).round() * PX).max(PX)
    }

    fn row_unit(&self) -> f64 {
        f64::from(self.base.as_ref().map_or(18.75, |b| b.row_pt)).max(0.1) * PT
    }

    pub(crate) fn row_emu(&self, r: u64) -> f64 {
        let lines = f64::from(self.row_lines(r));
        if lines == 0.0 {
            return 0.0;
        }
        (lines * self.row_unit()).max(1.0)
    }

    /// `r` 行から続く非表示の行の最後。
    fn hidden_until(&self, r: u64) -> Option<u64> {
        let a = self.hidden_rows.find(r).map(|x| x.1);
        let b = self.filtered_rows.find(r).map(|x| x.1);
        a.max(b)
    }

    /// 角の位置（シートの左上から）。
    fn corner_emu(&self, c: &Corner) -> (f64, f64) {
        let col = c.col.min(MAX_COLS - 1);
        let mut x: f64 = (0..col).map(|c| self.col_emu(c)).sum();
        x += f64::from(c.x.min(1.0)) * self.col_emu(col);
        let unit = self.row_unit();
        let extra: f64 = self
            .row_heights
            .range(..c.row)
            .filter(|(r, _)| !self.row_hidden(**r))
            .map(|(_, l)| (f64::from(*l) - 1.0) * unit)
            .sum();
        let away = self.rows_away(0, c.row);
        let y =
            (c.row - away) as f64 * unit + extra + f64::from(c.y.min(1.0)) * self.row_emu(c.row);
        (x, y)
    }

    /// `a` 以上 `b` 未満の非表示の行の数。
    pub fn rows_away(&self, a: u64, b: u64) -> u64 {
        if self.filtered_rows.is_empty() {
            return self.hidden_rows.count(a, b);
        }
        let mut all = self.hidden_rows.clone();
        self.filtered_rows.iter().for_each(|(a, b)| all.add(a, b));
        all.count(a, b)
    }

    /// 図の位置と大きさ。
    pub fn object_box(&self, from: &Corner, to: &Corner) -> EmuBox {
        let (l, t) = self.corner_emu(from);
        let (r, b) = self.corner_emu(to);
        (l, t, (r - l).max(0.0), (b - t).max(0.0))
    }

    /// `from` から右下へ `w`・`h` 進んだ角。
    pub(crate) fn walk(&self, from: Corner, w: f64, h: f64) -> Corner {
        let ok = |v: f64| if v.is_finite() { v.max(0.0) } else { 0.0 };
        let mut c = from.col.min(MAX_COLS - 1);
        let mut x = f64::from(from.x.min(1.0)) * self.col_emu(c) + ok(w);
        while x >= self.col_emu(c) && c + 1 < MAX_COLS {
            x -= self.col_emu(c);
            c += 1;
        }
        let mut r = from.row.min(MAX_ROWS - 1);
        let mut y = f64::from(from.y.min(1.0)) * self.row_emu(r) + ok(h);
        let unit = self.row_unit();
        while r + 1 < MAX_ROWS {
            if let Some(end) = self.hidden_until(r) {
                r = (end + 1).min(MAX_ROWS - 1);
                continue;
            }
            if self.row_heights.contains_key(&r) {
                let own = self.row_emu(r);
                if y < own {
                    break;
                }
                y -= own;
                r += 1;
                continue;
            }
            // 既定の高さの行が続くところはまとめて進む
            let tall = self.row_heights.range(r..).next().map(|(k, _)| *k);
            let next = [&self.hidden_rows, &self.filtered_rows]
                .into_iter()
                .filter_map(|l| l.next(r))
                .chain(tall)
                .fold(MAX_ROWS - 1, u64::min);
            let gap = (next - r) as f64 * unit;
            if y < gap {
                let n = (y / unit).floor();
                y -= n * unit;
                r += n as u64;
                break;
            }
            y -= gap;
            r = next;
        }
        let part = |d: f64, all: f64| {
            if all > 0.0 {
                (d / all).clamp(0.0, 1.0) as f32
            } else {
                0.0
            }
        };
        Corner {
            row: r,
            col: c,
            x: part(x, self.col_emu(c)),
            y: part(y, self.row_emu(r)),
        }
    }

    /// セルと、角からの距離（EMU）の角。
    pub(crate) fn corner(&self, row: u64, col: u32, dx: f64, dy: f64) -> Corner {
        let (row, col) = (row.min(MAX_ROWS - 1), col.min(MAX_COLS - 1));
        let part = |d: f64, all: f64| {
            if d.is_finite() && all > 0.0 {
                (d / all).clamp(0.0, PART_MAX) as f32
            } else {
                0.0
            }
        };
        Corner {
            row,
            col,
            x: part(dx, self.col_emu(col)),
            y: part(dy, self.row_emu(row)),
        }
    }

    /// 行の高さ・列の幅を変える前に、図の位置を控える。変えたあとで [`Sheet::unpin_objects`] に渡す。
    pub fn pin_objects(&self) -> Pins {
        let at = |place, from: &Corner, to: &Corner| match place {
            // 両端の、セルの左上からの距離
            Placement::TwoCell => (
                f64::from(from.x) * self.col_emu(from.col),
                f64::from(from.y) * self.row_emu(from.row),
                f64::from(to.x) * self.col_emu(to.col),
                f64::from(to.y) * self.row_emu(to.row),
            ),
            _ => self.object_box(from, to),
        };
        Pins {
            charts: self
                .charts
                .iter()
                .map(|c| at(c.place, &c.from, &c.to))
                .collect(),
            shapes: self
                .shapes
                .iter()
                .map(|c| at(c.place, &c.from, &c.to))
                .collect(),
        }
    }

    /// 控えた寸法に合わせる。セルに合わせて伸び縮みする図も、角のセルの左上からの距離は変えない
    /// （Excel と同じ。セルより大きくなれば、セルの端）。
    pub fn unpin_objects(&mut self, pins: &Pins) {
        let mut charts = std::mem::take(&mut self.charts);
        if !charts.is_empty() {
            for (c, at) in Arc::make_mut(&mut charts).iter_mut().zip(&pins.charts) {
                self.restore(c.place, &mut c.from, &mut c.to, *at);
            }
        }
        self.charts = charts;
        let mut shapes = std::mem::take(&mut self.shapes);
        if !shapes.is_empty() {
            for (c, at) in Arc::make_mut(&mut shapes).iter_mut().zip(&pins.shapes) {
                self.restore(c.place, &mut c.from, &mut c.to, *at);
            }
        }
        self.shapes = shapes;
    }

    fn restore(&self, place: Placement, from: &mut Corner, to: &mut Corner, at: EmuBox) {
        if place != Placement::TwoCell {
            return self.repin(place, from, to, at);
        }
        for (c, dx, dy) in [(from, at.0, at.1), (to, at.2, at.3)] {
            for (v, d, size) in [
                (&mut c.x, dx, self.col_emu(c.col)),
                (&mut c.y, dy, self.row_emu(c.row)),
            ] {
                let new = if size > 0.0 { d / size } else { 0.0 };
                // 大きさの変わらないセルは、値をそのまま残す
                if (new - f64::from(*v)).abs() > 1e-6 {
                    *v = new.min(1.0) as f32;
                }
            }
        }
    }

    /// 行・列の挿入と削除のあとで、大きさ・位置を変えない図を控えた寸法に戻す。
    pub(crate) fn repin_objects(&mut self, pins: &Pins) {
        if self.charts.iter().any(|c| c.place != Placement::TwoCell) {
            let mut charts = std::mem::take(&mut self.charts);
            for (c, at) in Arc::make_mut(&mut charts).iter_mut().zip(&pins.charts) {
                self.repin(c.place, &mut c.from, &mut c.to, *at);
            }
            self.charts = charts;
        }
        if self.shapes.iter().any(|c| c.place != Placement::TwoCell) {
            let mut shapes = std::mem::take(&mut self.shapes);
            for (c, at) in Arc::make_mut(&mut shapes).iter_mut().zip(&pins.shapes) {
                self.repin(c.place, &mut c.from, &mut c.to, *at);
            }
            self.shapes = shapes;
        }
    }

    /// 次に置く図の重なりの順。
    pub fn top_z(&self) -> u32 {
        let z = self.charts.iter().map(|c| c.z);
        z.chain(self.shapes.iter().map(|c| c.z))
            .max()
            .map_or(0, |z| z.saturating_add(1))
    }

    pub(crate) fn repin(&self, place: Placement, from: &mut Corner, to: &mut Corner, at: EmuBox) {
        match place {
            Placement::TwoCell => return,
            Placement::OneCell => {}
            Placement::Absolute => *from = self.walk(Corner::default(), at.0, at.1),
        }
        *to = self.walk(*from, at.2, at.3);
    }
}

/// 行・列の挿入と削除に、図の角を合わせる。範囲ごと消えれば `false`。
pub(crate) fn shift(edit: Edit, place: Placement, from: &mut Corner, to: &mut Corner) -> bool {
    let gone = match edit {
        Edit::DeleteRows(at, n) => from.row >= at && to.row < at + n,
        Edit::DeleteCols(at, n) => from.col >= at && to.col < at + n,
        _ => false,
    };
    if gone && place == Placement::TwoCell {
        return false;
    }
    for c in [from, to] {
        match edit {
            Edit::InsertRows(at, n) if c.row >= at => c.row += n,
            Edit::InsertCols(at, n) if c.col >= at => c.col += n,
            Edit::DeleteRows(at, n) if c.row >= at + n => c.row -= n,
            Edit::DeleteRows(at, _) if c.row >= at => (c.row, c.y) = (at, 0.0),
            Edit::DeleteCols(at, n) if c.col >= at + n => c.col -= n,
            Edit::DeleteCols(at, _) if c.col >= at => (c.col, c.x) = (at, 0.0),
            _ => {}
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: EmuBox, b: EmuBox) -> bool {
        [a.0 - b.0, a.1 - b.1, a.2 - b.2, a.3 - b.3]
            .iter()
            .all(|d| d.abs() < 40.0)
    }

    #[test]
    fn walks_across_custom_rows_and_columns() {
        let mut s = Sheet::new("a");
        s.set_row_lines(3, 4.0);
        s.set_row_lines(4, 0.5);
        s.set_row_lines(900, 2.0);
        Arc::make_mut(&mut s.col_widths).insert(2, 30.0);
        for (x, y, w, h) in [
            (0.0, 0.0, 1.0e6, 1.0e6),
            (3.0e6, 9.0e5, 2.0e6, 5.0e6),
            (1.0e5, 2.0e8, 9.0e6, 2.0e7),
        ] {
            let from = s.walk(Corner::default(), x, y);
            let to = s.walk(from, w, h);
            assert!(near(s.object_box(&from, &to), (x, y, w, h)), "{x} {y}");
        }
        // 端で止まる
        let end = s.walk(Corner::default(), 1.0e15, 1.0e15);
        assert_eq!((end.row, end.col), (MAX_ROWS - 1, MAX_COLS - 1));
        s.walk(Corner::default(), f64::NAN, f64::INFINITY);
    }

    #[test]
    fn placement_keeps_the_size() {
        let mut s = Sheet::new("a");
        let chart = |place| crate::chart::Chart {
            place,
            from: Corner {
                row: 2,
                col: 2,
                x: 0.5,
                y: 0.5,
            },
            to: Corner {
                row: 9,
                col: 6,
                x: 0.25,
                y: 0.25,
            },
            ..Default::default()
        };
        s.charts = Arc::new(
            [Placement::TwoCell, Placement::OneCell, Placement::Absolute]
                .map(chart)
                .to_vec(),
        );
        let at = |s: &Sheet, i: usize| s.object_box(&s.charts[i].from, &s.charts[i].to);
        let old = at(&s, 0);
        let pins = s.pin_objects();
        Arc::make_mut(&mut s.col_widths).insert(0, 40.0);
        Arc::make_mut(&mut s.col_widths).insert(4, 40.0);
        s.unpin_objects(&pins);
        assert!(at(&s, 0).0 > old.0 && at(&s, 0).2 > old.2);
        assert!(at(&s, 1).0 > old.0 && (at(&s, 1).2 - old.2).abs() < 40.0);
        assert!(near(at(&s, 2), old));
        // 角のセルを縮めると、セルの端まで
        let mut t = s.clone();
        let (from, pins) = (t.charts[0].from, t.pin_objects());
        let dx = f64::from(from.x) * t.col_emu(from.col);
        Arc::make_mut(&mut t.col_widths).insert(from.col, 60.0);
        t.unpin_objects(&pins);
        let now = f64::from(t.charts[0].from.x) * t.col_emu(from.col);
        assert!((now - dx).abs() < 40.0);
        Arc::make_mut(&mut t.col_widths).insert(from.col, 0.1);
        t.unpin_objects(&pins);
        assert!(t.charts[0].from.x <= 1.0);
        // 行の挿入・削除
        let ctx = crate::Context::for_tests();
        let old = [0, 1, 2].map(|i| at(&s, i));
        s.insert_rows(&ctx, 5, 3).unwrap();
        assert!(at(&s, 0).3 > old[0].3);
        assert!(near(at(&s, 1), old[1]) && near(at(&s, 2), old[2]));
        s.delete_rows(&ctx, 0, 40).unwrap();
        assert_eq!(s.charts.len(), 2);
        assert!(near(at(&s, 1), old[2]));
    }

    #[test]
    fn digit_widths_like_excel() {
        for (n, s, w) in [
            ("Calibri", 11.0, 7.0),
            ("游ゴシック", 11.0, 8.0),
            ("ＭＳ Ｐゴシック", 11.0, 8.0),
            ("Arial", 10.0, 7.0),
        ] {
            assert_eq!(digit_px(n, s), w, "{n}");
        }
        assert_eq!(Base::plain_col(8.0), 8.375);
    }
}

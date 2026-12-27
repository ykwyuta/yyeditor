//! What-If の道具: データ テーブル（式の入力の値を替えた結果の表）と、シナリオ（値の組）。

use std::io;
use std::sync::Arc;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use yy_formula::Edit;

use crate::Context;
use crate::sheet::{Sheet, Workbook};
use crate::style::Rect;
use crate::value::Value;

/// セル（行・列）。
pub type At = (u64, u32);

/// データ テーブル。結果はふつうの値としてセルに置き、式が変わると計算し直す。
///
/// 上の行と左の列に、入れ替える値と式がある: `row` だけなら上の行の値と左の列の式、`col` だけなら
/// 左の列の値と上の行の式、両方なら上の行と左の列の値と、角の式。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DataTable {
    /// 結果の範囲
    pub area: Rect,
    /// 上の行の値を入れるセル
    pub row: Option<At>,
    /// 左の列の値を入れるセル
    pub col: Option<At>,
}

/// 計算し直す組み合わせの数の上限。
pub const MAX_CASES: u64 = 100_000;

impl DataTable {
    /// 値と式の行・列も含む範囲 `whole` に作る。
    pub fn new(whole: Rect, row: Option<At>, col: Option<At>) -> Result<DataTable, &'static str> {
        if whole.bottom <= whole.top || whole.right <= whole.left {
            return Err("値と式の行・列を含めて、2 行 2 列以上を選んでください");
        }
        if row.is_none() && col.is_none() {
            return Err("値を入れるセルを、1 つ以上指定してください");
        }
        if [row, col]
            .iter()
            .flatten()
            .any(|x| whole.contains(x.0, x.1))
        {
            return Err("値を入れるセルは、表の外のセルにしてください");
        }
        if row == col {
            return Err("値を入れるセルには、別々のセルを指定してください");
        }
        let t = DataTable {
            area: Rect::new(whole.top + 1, whole.left + 1, whole.bottom, whole.right),
            row,
            col,
        };
        if t.cases() > MAX_CASES {
            return Err("表が大きすぎます（10 万通りまで）");
        }
        Ok(t)
    }

    /// 形が正しいか（ファイルから読んだもの）。
    pub(crate) fn sound(&self) -> bool {
        let a = &self.area;
        a.top > 0 && a.left > 0 && a.bottom < 1 << 40 && a.right < u32::MAX && self.cases() > 0
    }

    fn size(&self) -> (u64, u64) {
        let a = &self.area;
        (
            a.bottom.saturating_sub(a.top) + 1,
            u64::from(a.right.saturating_sub(a.left)) + 1,
        )
    }

    fn cases(&self) -> u64 {
        let (h, w) = self.size();
        match (self.row, self.col) {
            (Some(_), Some(_)) => h.saturating_mul(w),
            (Some(_), None) => w,
            (None, Some(_)) => h,
            _ => 0,
        }
    }

    /// 値と式の行・列も含む範囲。
    pub fn whole(&self) -> Rect {
        let a = &self.area;
        Rect::new(a.top - 1, a.left - 1, a.bottom, a.right)
    }

    /// 式のある範囲。
    pub(crate) fn masters(&self) -> Rect {
        let w = self.whole();
        match (self.row, self.col) {
            (Some(_), Some(_)) => Rect::new(w.top, w.left, w.top, w.left),
            (Some(_), None) => Rect::new(self.area.top, w.left, w.bottom, w.left),
            _ => Rect::new(w.top, self.area.left, w.top, w.right),
        }
    }

    /// 数式バーに出す文字。
    pub fn text(&self) -> String {
        let name = |x: Option<At>| {
            x.map_or(String::new(), |(r, c)| {
                yy_formula::area_text(&yy_formula::Area::cell(r, c))
            })
        };
        format!("{{=TABLE({},{})}}", name(self.row), name(self.col))
    }

    fn shifted(&self, edit: Edit) -> Option<DataTable> {
        let cell = |x: Option<At>| match x {
            None => Some(None),
            Some((r, c)) => Rect::new(r, c, r, c)
                .shifted(edit)
                .map(|r| Some((r.top, r.left))),
        };
        // 値と式の行・列が消えたら、値だけを残す
        self.whole().shifted(edit).filter(|w| {
            let a = self.area.shifted(edit);
            a.is_some_and(|a| (a.top, a.left) == (w.top + 1, w.left + 1))
        })?;
        Some(DataTable {
            area: self.area.shifted(edit)?,
            row: cell(self.row)?,
            col: cell(self.col)?,
        })
    }

    /// 結果を計算する（行優先）。
    fn values(&self, book: &Workbook, ctx: &Context, sheet: usize) -> io::Result<Vec<Value>> {
        let (h, w) = self.size();
        let a = self.area;
        let mut base = book.clone();
        for s in &mut base.sheets {
            if !s.extra.tables.is_empty() {
                Arc::make_mut(&mut s.extra).tables.clear();
            }
        }
        let read = |b: &Workbook, r: u64, c: u32| b.sheets[sheet].get_source(ctx, r, c);
        let top = |i: u64| read(book, a.top - 1, a.left + i as u32);
        let left = |i: u64| read(book, a.top + i, a.left - 1);
        let put =
            |b: &mut Workbook, at: At, v: Value| b.sheets[sheet].set_source(ctx, at.0, at.1, v);
        let n = self.cases() as usize;
        let cases: Vec<Vec<Value>> = (0..n)
            .into_par_iter()
            .with_min_len((n / 64).max(1))
            .map_init(
                || base.clone(),
                |b, i| {
                    let i = i as u64;
                    match (self.row, self.col) {
                        (Some(r), Some(c)) => {
                            put(b, r, top(i % w)?)?;
                            put(b, c, left(i / w)?)?;
                        }
                        (Some(r), None) => put(b, r, top(i)?)?,
                        (None, Some(c)) => put(b, c, left(i)?)?,
                        _ => {}
                    }
                    crate::formula::recalc(b, ctx);
                    let m = self.masters();
                    let mut out = Vec::new();
                    for r in m.top..=m.bottom {
                        for c in m.left..=m.right {
                            out.push(read(b, r, c)?);
                        }
                    }
                    Ok(out)
                },
            )
            .collect::<io::Result<_>>()?;
        let mut out = Vec::with_capacity((h * w) as usize);
        for r in 0..h as usize {
            for c in 0..w as usize {
                out.push(match (self.row, self.col) {
                    (Some(_), Some(_)) => cases[r * w as usize + c][0].clone(),
                    (Some(_), None) => cases[c][r].clone(),
                    _ => cases[r][c].clone(),
                });
            }
        }
        Ok(out)
    }
}

/// 計算し直して、変わった値をセルに置く。変わったら `true`。
pub(crate) fn refill(book: &mut Workbook, ctx: &Context, sheet: usize, i: usize) -> bool {
    let Some(t) = book.sheets[sheet].extra.tables.get(i).copied() else {
        return false;
    };
    if t.cases() > MAX_CASES || t.size().0.saturating_mul(t.size().1) > 10 * MAX_CASES {
        return false;
    }
    let Ok(all) = t.values(book, ctx, sheet) else {
        return false;
    };
    let s = &mut book.sheets[sheet];
    let mut changed = false;
    let mut all = all.into_iter();
    for r in t.area.top..=t.area.bottom {
        for c in t.area.left..=t.area.right {
            let v = match all.next() {
                // 空のセルを指す式と同じく、空は 0
                Some(Value::Empty) | None => 0.0.into(),
                Some(v) => v,
            };
            let same = s.formula_source(r, c).is_none()
                && s.get_source(ctx, r, c).is_ok_and(|old| old == v);
            if !same {
                changed |= s.set_source(ctx, r, c, v).is_ok();
            }
        }
    }
    changed
}

/// シナリオ（セルに入れる値の組）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scenario {
    pub name: String,
    /// セルと、入力する文字
    pub cells: Vec<(At, String)>,
    pub comment: String,
    /// 作った人（ファイルにあったものを残す）
    pub user: String,
    pub locked: bool,
    pub hidden: bool,
}

impl Scenario {
    /// 1 つのシナリオのセルの数の上限（Excel と同じ）。
    pub const MAX_CELLS: usize = 32;
}

/// 1 つのシートのシナリオの数の上限。
pub(crate) const MAX_SCENARIOS: usize = 1000;

impl Sheet {
    /// データ テーブルを足す（値は、次の再計算で入る）。重なるものは入れ替える。
    pub fn add_data_table(&mut self, t: DataTable) {
        let x = Arc::make_mut(&mut self.extra);
        x.tables.retain(|o| !o.area.intersects(&t.area));
        x.tables.push(t);
        let w = t.whole();
        self.formulas.touch(w.top, w.left, w.bottom, w.right);
    }

    /// セルの入るデータ テーブル。
    pub fn data_table_at(&self, row: u64, col: u32) -> Option<&DataTable> {
        let mut all = self.extra.tables.iter();
        all.find(|t| t.area.contains(row, col))
    }

    /// 範囲がデータ テーブルの一部だけに掛かるか。
    pub fn cuts_data_table(&self, r: &Rect) -> bool {
        self.extra.tables.iter().any(|t| {
            let a = &t.area;
            let whole =
                r.top <= a.top && r.left <= a.left && r.bottom >= a.bottom && r.right >= a.right;
            a.intersects(r) && !whole
        })
    }
}

/// 行・列の挿入と削除に合わせる。
pub(crate) fn shift(tables: &mut Vec<DataTable>, scenarios: &mut Vec<Scenario>, edit: Edit) {
    *tables = tables.iter().filter_map(|t| t.shifted(edit)).collect();
    for s in scenarios.iter_mut() {
        s.cells.retain_mut(
            |(at, _)| match Rect::new(at.0, at.1, at.0, at.1).shifted(edit) {
                Some(r) => {
                    *at = (r.top, r.left);
                    true
                }
                None => false,
            },
        );
    }
    scenarios.retain(|s| !s.cells.is_empty());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::Document;

    fn start() -> Document {
        let mut d = Document::with_book(Context::for_tests(), Workbook::default());
        d.edit(|b, ctx| {
            let s = &mut b.sheets[0];
            for (r, v) in [0.05, 12.0, 1000.0].into_iter().enumerate() {
                s.set(ctx, r as u64, 1, v.into())?;
            }
            s.set_formula(ctx, 3, 1, "=B3*(1+B1)^B2").unwrap();
            Ok(())
        })
        .unwrap();
        d
    }

    fn near(d: &Document, r: u64, c: u32, x: f64) {
        match d.book.sheets[0].get(&d.ctx, r, c).unwrap() {
            Value::Number(n) => assert!((n - x).abs() < 1e-6, "{n} {x}"),
            v => panic!("{v:?}"),
        }
    }

    fn table(d: &mut Document, whole: Rect, row: Option<At>, col: Option<At>) {
        let t = DataTable::new(whole, row, col).unwrap();
        d.edit(|b, _| {
            b.sheets[0].add_data_table(t);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn fills_data_tables() {
        let mut d = start();
        d.edit(|b, ctx| {
            let s = &mut b.sheets[0];
            s.set_formula(ctx, 0, 4, "=B4").unwrap();
            s.set_formula(ctx, 0, 5, "=B1*2").unwrap();
            for r in 1..5 {
                s.set(ctx, r, 3, (r as f64 / 100.0).into())?;
            }
            // 2 変数
            s.set_formula(ctx, 11, 3, "=B4").unwrap();
            for i in 1..4u32 {
                s.set(ctx, 11, 3 + i, (f64::from(i) * 6.0).into())?;
                s.set(ctx, 11 + u64::from(i), 3, (f64::from(i) / 50.0).into())?;
            }
            // 結果を使う式
            s.set_formula(ctx, 0, 9, "=SUM(E2:E5)").unwrap();
            Ok(())
        })
        .unwrap();
        table(&mut d, Rect::new(0, 3, 4, 5), None, Some((0, 1)));
        table(&mut d, Rect::new(11, 3, 14, 6), Some((1, 1)), Some((0, 1)));
        let f = |rate: f64, n: f64, base: f64| base * (1.0 + rate).powf(n);
        near(&d, 2, 4, f(0.02, 12.0, 1000.0));
        near(&d, 2, 5, 0.04);
        near(&d, 13, 5, f(0.04, 12.0, 1000.0));
        near(&d, 14, 6, f(0.06, 18.0, 1000.0));
        let sum = |b| (1..5).map(|r| f(f64::from(r) / 100.0, 12.0, b)).sum();
        near(&d, 0, 9, sum(1000.0));
        // もとの値・表の値を変えると計算し直す。入力のセルは変わらない
        d.edit(|b, ctx| b.sheets[0].set(ctx, 2, 1, 2000.0.into()))
            .unwrap();
        near(&d, 2, 4, f(0.02, 12.0, 2000.0));
        near(&d, 0, 9, sum(2000.0));
        near(&d, 0, 1, 0.05);
        d.edit(|b, ctx| b.sheets[0].set(ctx, 2, 3, 0.5.into()))
            .unwrap();
        near(&d, 2, 4, f(0.5, 12.0, 2000.0));
        // 中のセルは、書き換えても戻る
        d.edit(|b, ctx| b.sheets[0].set(ctx, 1, 4, 7.0.into()))
            .unwrap();
        near(&d, 1, 4, f(0.01, 12.0, 2000.0));
        // 行・列の挿入で動き、途中には入れられない
        assert!(
            d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::InsertRows(3, 1)))
                .is_err()
        );
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::InsertCols(0, 1)))
            .unwrap();
        let t = d.book.sheets[0].extra.tables[1];
        assert_eq!(t.text(), "{=TABLE(C2,C1)}");
        d.edit(|b, ctx| b.sheets[0].set(ctx, 2, 2, 100.0.into()))
            .unwrap();
        near(&d, 13, 6, f(0.04, 12.0, 100.0));
        // 入力のセルが消えたら、値だけが残る
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::DeleteRows(1, 1)))
            .err();
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::DeleteCols(2, 1)))
            .unwrap();
        assert!(d.book.sheets[0].extra.tables.is_empty());
        near(&d, 13, 5, f(0.04, 12.0, 100.0));
    }

    #[test]
    fn refuses_bad_tables() {
        let at = Some((0, 0));
        let r = Rect::new(2, 2, 5, 5);
        assert!(DataTable::new(r, None, None).is_err());
        assert!(DataTable::new(r, at, at).is_err());
        assert!(DataTable::new(r, Some((3, 3)), None).is_err());
        assert!(DataTable::new(Rect::new(2, 2, 2, 5), at, None).is_err());
        assert!(DataTable::new(Rect::new(2, 2, 200_005, 5), None, at).is_err());
    }
}

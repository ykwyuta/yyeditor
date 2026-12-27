//! テーブル（`.xlsx` から読んだもの。`表1[金額]` の参照に使う）。
//!
//! 見出しのセルの文字列と列の名前は、いつも同じにしておく（違うと Excel が「修復」してしまう）。

use std::sync::Arc;

use yy_formula::{Edit, Expr, Table, TableRef, eq_text};

use crate::formula::Formula;
use crate::{Context, Sheet, Value, Workbook};

/// テーブルの列の設定（書き戻すときに使う）。
#[derive(Clone, Debug, Default)]
pub struct ColumnInfo {
    /// ファイルの中の番号（スライサーが指す。0 は未定）
    pub id: u32,
    /// 集計行の種類（`sum`・`custom` など）
    pub total: Option<Arc<str>>,
    /// 列の式（Excel が行を足すときに使う）
    pub formula: Option<Formula>,
}

/// テーブルの見た目（色の付け方の名前と印）。
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TableStyle {
    pub name: Option<String>,
    pub first_col: bool,
    pub last_col: bool,
    pub row_stripes: bool,
    pub col_stripes: bool,
}

/// テーブル。
#[derive(Clone, Debug)]
pub struct TableDef {
    pub table: Table,
    /// 列の設定（`table.columns` と同じ数）
    pub info: Vec<ColumnInfo>,
    pub style: TableStyle,
    /// 見出しに絞り込みのボタンがある
    pub filter: bool,
    /// 絞り込みの条件と、並べ替えの状態
    pub tests: Vec<crate::extra::FilterCol>,
    pub sort: Vec<crate::extra::SortMark>,
    /// ファイルの中の番号（スライサーが指す。0 は未定）
    pub id: u32,
    /// データベースから読んだ表の設定（`queryTable` の部品。[`crate::qtable`]）
    pub query: Option<Arc<str>>,
}

/// 名前のテーブル（シートの番号も）。
pub fn find_table<'a>(book: &'a Workbook, name: &str) -> Option<(usize, &'a TableDef)> {
    book.sheets
        .iter()
        .enumerate()
        .find_map(|(i, s)| Some((i, s.tables.iter().find(|t| eq_text(&t.table.name, name))?)))
}

/// `base`・`base2`・`base3` … のうち、使っていない名前。
fn unique(base: &str, used: &dyn Fn(&str) -> bool) -> Arc<str> {
    if !used(base) {
        return base.into();
    }
    (2..)
        .map(|k| format!("{base}{k}"))
        .find(|n| !used(n))
        .unwrap_or_default()
        .into()
}

impl TableDef {
    /// 行・列の挿入と削除に合わせる。なくなったら `false`。
    fn shift(&mut self, edit: Edit) -> bool {
        let left = self.table.c0;
        crate::extra::shift_filter_cols(&mut self.tests, &mut self.sort, left, edit);
        let t = &mut self.table;
        match edit {
            Edit::InsertRows(at, n) => {
                if at <= t.r0 {
                    t.r0 += n;
                }
                if at <= t.r1 {
                    t.r1 += n;
                }
            }
            Edit::DeleteRows(at, n) => {
                let end = at + n;
                let gone = |r: u64| (at..end).contains(&r);
                if at <= t.r0 && end > t.r1 {
                    return false;
                }
                t.header &= !gone(t.r0);
                t.totals &= !gone(t.r1);
                let before = |r: u64| r - (end.min(r).saturating_sub(at));
                let rows = t.r1 + 1 - t.r0 - (end.min(t.r1 + 1).saturating_sub(at.max(t.r0)));
                t.r0 = before(t.r0);
                // データの行は 1 行は残す
                if rows <= u64::from(t.header) + u64::from(t.totals) {
                    t.totals = false;
                    t.r1 = t.r0 + u64::from(t.header);
                } else {
                    t.r1 = t.r0 + rows - 1;
                }
            }
            Edit::InsertCols(at, n) => {
                if at <= t.c0 {
                    t.c0 += n;
                } else if at <= t.c1() {
                    let i = (at - t.c0) as usize;
                    for k in 0..n as usize {
                        let name = (1..)
                            .map(|k| format!("列{k}"))
                            .find(|x| !t.columns.iter().any(|c| eq_text(c, x)))
                            .unwrap_or_default()
                            .into();
                        t.columns.insert(i + k, name);
                        self.info.insert(i + k, ColumnInfo::default());
                    }
                }
            }
            Edit::DeleteCols(at, n) => {
                let end = at + n;
                let (c0, c1) = (t.c0, t.c1());
                if at <= c0 && end > c1 {
                    return false;
                }
                let (a, b) = (at.max(c0), end.min(c1 + 1));
                if a < b {
                    let r = (a - c0) as usize..(b - c0) as usize;
                    t.columns.drain(r.clone());
                    self.info.drain(r);
                }
                t.c0 -= end.min(c0).saturating_sub(at);
            }
        }
        true
    }
}

impl Sheet {
    /// `at` 行目から `n` 行を消すと、見出しか集計行を残してデータの行がすべてなくなるテーブルの、
    /// データの最初の行（上から順に）。
    pub(crate) fn emptied_tables(&self, at: u64, n: u64) -> Vec<u64> {
        let end = at + n;
        let mut rows: Vec<u64> = self
            .tables
            .iter()
            .filter_map(|d| {
                let t = &d.table;
                let first = t.r0 + u64::from(t.header);
                let after = t.r1 + 1 - u64::from(t.totals);
                let whole = at <= t.r0 && end > t.r1;
                (first < after && at <= first && end >= after && !whole).then_some(first)
            })
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    }

    pub(crate) fn shift_tables(&mut self, edit: Edit) {
        if self.tables.is_empty() {
            return;
        }
        let list = Arc::make_mut(&mut self.tables);
        list.retain_mut(|t| t.shift(edit));
        // 行を残したために重なったテーブルは外す
        let mut kept: Vec<TableDef> = Vec::with_capacity(list.len());
        for d in list.drain(..) {
            let t = &d.table;
            let hit = kept.iter().any(|k| {
                let k = &k.table;
                k.r0 <= t.r1 && t.r0 <= k.r1 && k.c0 <= t.c1() && t.c0 <= k.c1()
            });
            if !hit {
                kept.push(d);
            }
        }
        *list = kept;
    }

    /// 式がこのシートのテーブルの、`own` に重なる列を参照するか。
    pub(crate) fn uses_table_col(&self, e: &Expr, own: &yy_formula::Area) -> bool {
        let mut hit = false;
        yy_formula::tables_in(e, &mut |r| {
            hit |= r
                .table
                .as_ref()
                .and_then(|n| self.tables.iter().find(|t| eq_text(&t.table.name, n)))
                .and_then(|t| t.table.area_of(r, None).ok())
                .is_some_and(|a| a.intersects(own));
        });
        hit
    }

    /// `row` 行 `col` 列（絞り込みをしないときの位置）を含むテーブル。
    pub fn table_at(&self, row: u64, col: u32) -> Option<&TableDef> {
        self.tables.iter().find(|t| t.table.contains(row, col))
    }

    /// `[@金額]` のようにテーブルの名前を省いた参照に、式のあるテーブルの名前を付ける。
    pub(crate) fn name_tables(&self, f: Formula, row: u64, col: u32) -> Formula {
        let Some(t) = self.table_at(row, col) else {
            return f;
        };
        let e = yy_formula::map_tables(&f.expr, &|e| match e {
            Expr::Table(r) if r.table.is_none() => Some(Expr::Table(Arc::new(TableRef {
                table: Some(t.table.name.clone()),
                ..(**r).clone()
            }))),
            _ => None,
        });
        if e == *f.expr {
            return f;
        }
        Formula {
            kept: f.kept.clone(),
            ..Formula::from_expr(e)
        }
    }
}

/// 変わった列の名前（前・後）。
type Renames = Vec<(Arc<str>, Arc<str>)>;

/// 見出しのセルを変えたあと、列の名前と、それを使う式をそろえる。空・重なる名前は Excel と同じように
/// 直してセルに書く。
pub(crate) fn sync(book: &mut Workbook, ctx: &Context) -> std::io::Result<()> {
    if book.sheets.iter().all(|s| s.tables.is_empty()) {
        return Ok(());
    }
    // テーブルの名前 → 変わった列（前・後）
    let mut renamed: Vec<(Arc<str>, Renames)> = Vec::new();
    for s in &mut book.sheets {
        for k in 0..s.tables.len() {
            let t = s.tables[k].table.clone();
            if !t.header {
                continue;
            }
            let mut names = t.columns.clone();
            let mut fix = Vec::new();
            for (i, old) in t.columns.iter().enumerate() {
                let col = t.c0 + i as u32;
                let v = s.get_source(ctx, t.r0, col)?;
                let formula = s.formulas.cells.contains_key(&(t.r0, col));
                if !formula && matches!(&v, Value::Text(x) if x == old) {
                    continue;
                }
                let want: Arc<str> = match &v {
                    Value::Text(x) if !x.is_empty() => x.clone(),
                    Value::Number(n) => n.to_string().into(),
                    Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
                    _ => old.clone(),
                };
                let name = unique(&want, &|x| {
                    names
                        .iter()
                        .enumerate()
                        .any(|(j, c)| j != i && eq_text(c, x))
                });
                if formula || !matches!(&v, Value::Text(x) if *x == name) {
                    fix.push((col, name.clone()));
                }
                names[i] = name;
            }
            for (col, name) in fix {
                s.set_source(ctx, t.r0, col, Value::Text(name))?;
            }
            let changed: Vec<_> = t
                .columns
                .iter()
                .zip(&names)
                .filter(|(a, b)| a != b)
                .map(|(a, b)| (a.clone(), b.clone()))
                .collect();
            if !changed.is_empty() {
                Arc::make_mut(&mut s.tables)[k].table.columns = names;
                renamed.push((t.name, changed));
            }
        }
    }
    if renamed.is_empty() {
        return Ok(());
    }
    let map = |e: &Expr| {
        let Expr::Table(r) = e else { return None };
        let (_, list) = renamed
            .iter()
            .find(|(n, _)| r.table.as_ref().is_some_and(|t| eq_text(t, n)))?;
        let (a, b) = r.cols.as_ref()?;
        let to = |c: &Arc<str>| {
            list.iter()
                .find(|(old, _)| eq_text(old, c))
                .map_or_else(|| c.clone(), |(_, new)| new.clone())
        };
        Some(Expr::Table(Arc::new(TableRef {
            cols: Some((to(a), b.as_ref().map(to))),
            ..(**r).clone()
        })))
    };
    each_formula(book, &mut |f| {
        let e = yy_formula::map_tables(&f.expr, &map);
        if e != *f.expr {
            *f = Formula {
                kept: f.kept.take(),
                ..Formula::from_expr(e)
            };
        }
    });
    Ok(())
}

/// ブックのすべての式（グラフを除く）。
fn each_formula(book: &mut Workbook, f: &mut dyn FnMut(&mut Formula)) {
    for n in Arc::make_mut(&mut book.names) {
        f(&mut n.formula);
    }
    for s in &mut book.sheets {
        for n in Arc::make_mut(&mut s.names) {
            f(&mut n.formula);
        }
        for x in Arc::make_mut(&mut s.formulas.cells).values_mut() {
            f(x);
        }
        for x in Arc::make_mut(&mut s.formulas.shared).iter_mut() {
            f(&mut x.formula);
        }
        for t in Arc::make_mut(&mut s.tables) {
            t.info
                .iter_mut()
                .filter_map(|c| c.formula.as_mut())
                .for_each(&mut *f);
        }
    }
}

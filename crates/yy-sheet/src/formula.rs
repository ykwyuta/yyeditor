//! 数式の保管と再計算（15 章 7.4）。
//!
//! 式はシートごとに（絞り込みをしないときの行, 列）→ 式で持ち、計算の結果（スピルした分を含む）は
//! 別に持つ。セルの値を読むと、結果があれば結果を返す。編集のたびに、式どうしの依存の順（参照する
//! 範囲にほかの式があれば、そちらを先に）ですべての式を計算し直す。循環する式は `#CALC!`。
//!
//! 評価は `yy-formula` に、ブックの読み方（[`yy_formula::Grid`]）を渡して行う。表の列は列ごとに
//! まとめて読む。

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Arc;

use yy_formula::{Cell, Edit, Expr, Grid, Val};

use rayon::prelude::*;

use crate::Context;
use crate::arealist::AreaList;
use crate::chunk::CellRef;
use crate::gridmap::GridMap;
use crate::shared::{Shared, results_column};
use crate::sheet::{Place, Workbook};
use crate::style::Rect;
use crate::value::{CellError, Value};

/// 式。
#[derive(Clone, Debug)]
pub struct Formula {
    /// 入力した文字列（`=` から）
    pub text: Arc<str>,
    pub expr: Arc<Expr>,
    /// 計算できない式（`.xlsx` にあった未対応の関数・構造化参照など）の、保存されていた値。再計算では
    /// 式を評価せず、この値をそのまま結果にする。
    pub kept: Option<Arc<Kept>>,
}

/// 保存されていた値（行優先。ふつうは 1 つ、スピルした式は範囲の分）。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Kept {
    pub rows: u32,
    pub cols: u32,
    pub values: Vec<Value>,
    /// 配列の式（`{=…}`・スピルする式）だった（書き戻すときに使う）
    pub array: bool,
}

impl Kept {
    pub fn one(v: Value) -> Kept {
        Kept {
            rows: 1,
            cols: 1,
            values: vec![v],
            array: false,
        }
    }

    fn to_val(&self) -> Val {
        if self.values.len() == 1
            || self.values.len() as u64 != u64::from(self.rows) * u64::from(self.cols)
        {
            return self.values.first().map(to_val).unwrap_or_default();
        }
        Val::Array(Arc::new(yy_formula::Array::new(
            self.rows as usize,
            self.cols as usize,
            self.values.iter().map(to_val).collect(),
        )))
    }
}

/// 定義された名前（`.xlsx` から読んだもの。式の中で使える）。
#[derive(Clone, Debug)]
pub struct Name {
    pub name: Arc<str>,
    pub formula: Formula,
    /// 名前の一覧に出さない印（書き戻すときに使う）
    pub hidden: bool,
}

impl Name {
    /// 計算に使えるか（相対参照・未対応の関数を含まない。中の名前が使えるかは計算で分かる）。
    pub fn usable(&self) -> bool {
        fn fixed(e: &Expr) -> bool {
            match e {
                Expr::Ref(r) => {
                    let a = &r.area;
                    match a.kind {
                        yy_formula::AreaKind::Cols => a.abs[1] && a.abs[3],
                        yy_formula::AreaKind::Rows => a.abs[0] && a.abs[2],
                        _ => a.abs == [true; 4],
                    }
                }
                Expr::Neg(x) | Expr::Plus(x) | Expr::Percent(x) | Expr::Paren(x) | Expr::At(x) => {
                    fixed(x)
                }
                Expr::Bin(_, l, r) => fixed(l) && fixed(r),
                Expr::Call(_, args) => args.iter().all(fixed),
                _ => true,
            }
        }
        yy_formula::evaluable(&self.formula.expr, &|_| true) && fixed(&self.formula.expr)
    }
}

/// 計算に使える名前（定義された名前・テーブル・ほかのブックのシート `[Book2.xlsx]Sheet1`）か。
pub(crate) fn known(book: &Workbook, sheet: usize, name: &str) -> bool {
    if name.starts_with('[') && !name.contains("]!") {
        return crate::links::find_sheet(&book.links, name).is_some();
    }
    // 値を持たないほかのブックの名前は、`#REF!` と保存されている
    find_name(book, sheet, name).is_some_and(|n| {
        n.usable() && !(name.starts_with('[') && matches!(*n.formula.expr, Expr::Err(_)))
    }) || crate::tables::find_table(book, name).is_some()
}

/// `sheet` の式から見える名前（シートの名前が、ブックの名前に優先する）。
pub fn find_name<'a>(book: &'a Workbook, sheet: usize, name: &str) -> Option<&'a Name> {
    if name.starts_with('[') {
        return crate::links::find_name(&book.links, name);
    }
    let hit = |list: &'a [Name]| list.iter().find(|n| yy_formula::eq_text(&n.name, name));
    hit(&book.sheets[sheet].names).or_else(|| hit(&book.names))
}

impl Formula {
    /// 解釈できない式も文字列のまま持つ（ファイルを読むとき）。
    pub fn parse_kept(text: &str) -> Formula {
        Formula::from_expr(yy_formula::parse_kept(text))
    }

    pub fn from_expr(expr: Expr) -> Formula {
        Formula {
            text: Arc::from(yy_formula::formula_text(&expr).as_str()),
            expr: Arc::new(expr),
            kept: None,
        }
    }

    /// `シート!範囲` の式。
    pub fn reference(sheet: &Arc<str>, area: yy_formula::Area) -> Formula {
        Formula::from_expr(Expr::Ref(yy_formula::Ref {
            sheet: Some(sheet.clone()),
            area,
        }))
    }

    /// 行・列の挿入と削除に参照を合わせる。
    pub(crate) fn adjust(&mut self, edit: Edit, hits: &dyn Fn(Option<&str>) -> bool) {
        let mut e = (*self.expr).clone();
        if yy_formula::adjust(&mut e, edit, hits) {
            self.text = Arc::from(yy_formula::formula_text(&e).as_str());
            self.expr = Arc::new(e);
        }
    }

    /// 式を付け替える。
    pub(crate) fn map(&mut self, f: impl FnOnce(&Expr) -> Expr) {
        let e = f(&self.expr);
        if e != *self.expr {
            self.text = Arc::from(yy_formula::formula_text(&e).as_str());
            self.expr = Arc::new(e);
        }
    }

    /// 解析する。
    pub fn parse(text: &str) -> Result<Formula, String> {
        let expr = yy_formula::parse(text).map_err(|e| e.to_string())?;
        Ok(Formula {
            text: Arc::from(yy_formula::formula_text(&expr).as_str()),
            expr: Arc::new(expr),
            kept: None,
        })
    }
}

/// シートの式と結果。
#[derive(Clone, Debug, Default)]
pub struct Formulas {
    /// （行, 列）→ 式
    pub cells: Arc<GridMap<(u64, u32), Formula>>,
    /// （列, 行）→ 結果（スピルした分を含む）
    pub results: Arc<GridMap<(u32, u64), Value>>,
    /// 式のセル → スピルした大きさ（行数, 列数）
    pub spills: Arc<BTreeMap<(u64, u32), (u64, u32)>>,
    /// 式のセル → あふれようとして止められた大きさ（`#SPILL!`。止めた値が消えたら計算し直す）
    pub blocked: Arc<BTreeMap<(u64, u32), (u64, u32)>>,
    /// `CBL.MOVE` の式のセル → 値を置いた受け取り範囲（シートの番号・範囲。ほかのシートのこともある）
    pub moves: Arc<BTreeMap<(u64, u32), (usize, yy_formula::Area)>>,
    /// 共有式（列の多数の行に入れた、行ごとに相対的に同じ式）
    pub shared: Arc<AreaList<Shared>>,
    /// 前回の計算から変わったセル（計算し直す式を決める。保存しない）
    pub(crate) touched: Touched,
}

/// 変わったセル（範囲）の記録。多すぎればすべて計算し直す。
#[derive(Clone, Debug, Default)]
pub(crate) struct Touched {
    pub(crate) all: bool,
    /// 絞り込みが変わった（`SUBTOTAL` を計算し直す）
    pub(crate) view: bool,
    pub(crate) rects: Vec<yy_formula::Area>,
}

/// これを超えて範囲が変わったら、すべての式を計算し直す。
const TOUCH_LIMIT: usize = 4096;

impl Formulas {
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.results.is_empty() && self.shared.is_empty()
    }

    /// セルを含む共有式の番号。
    pub fn shared_at(&self, row: u64, col: u32) -> Option<usize> {
        self.shared.at(row, col)
    }

    /// 共有式から 1 行を抜く（そのセルに値や別の式を入れるとき）。
    pub(crate) fn split_shared(&mut self, row: u64, col: u32) {
        let Some(i) = self.shared_at(row, col) else {
            return;
        };
        let shared = Arc::make_mut(&mut self.shared);
        let old = shared.remove(i);
        shared.extend(old.without(row));
        self.touch(old.r0, old.col, old.r1, old.col);
    }

    /// 範囲を共有式から抜く（範囲のセルをまとめて書き換える前に）。
    pub(crate) fn cut_shared(&mut self, a: &yy_formula::Area) {
        let hit: Vec<usize> = self.shared.touching(a).collect();
        if hit.is_empty() {
            return;
        }
        let shared = Arc::make_mut(&mut self.shared);
        let mut areas = Vec::new();
        let mut gone = vec![false; shared.len()];
        for &i in &hit {
            let s = shared[i].clone();
            gone[i] = true;
            if s.r0 < a.r0 {
                shared.push(s.part(s.r0, a.r0 - 1));
            }
            if s.r1 > a.r1 {
                shared.push(s.part(a.r1 + 1, s.r1));
            }
            areas.push(s.area());
        }
        let mut gone = gone.into_iter();
        shared.retain(|_| !gone.next().unwrap_or(false));
        for a in areas {
            self.touch(a.r0, a.c0, a.r1, a.c1);
        }
    }

    /// 共有式を足す（範囲の個別の式は消す）。
    pub(crate) fn add_shared(&mut self, s: Shared) {
        let cells = Arc::make_mut(&mut self.cells);
        let gone: Vec<(u64, u32)> = cells
            .range((s.r0, 0)..=(s.r1, u32::MAX))
            .filter(|((_, c), _)| *c == s.col)
            .map(|(k, _)| *k)
            .collect();
        for k in gone {
            self.remove(k.0, k.1);
        }
        let shared = Arc::make_mut(&mut self.shared);
        // 重なる共有式は、重なった部分を抜く
        let mut kept = Vec::new();
        for old in shared.drain(..) {
            if old.col != s.col || old.r1 < s.r0 || old.r0 > s.r1 {
                kept.push(old);
                continue;
            }
            if old.r0 < s.r0 {
                kept.extend(
                    old.edited(Edit::DeleteRows(s.r0, old.r1 + 1 - s.r0))
                        .into_iter()
                        .filter(|p| p.r1 < s.r0),
                );
            }
            if old.r1 > s.r1 {
                let lower = old.without(s.r1).pop().filter(|p| p.r0 > s.r1);
                kept.extend(lower);
            }
        }
        kept.push(s.clone());
        **shared = kept;
        self.touch(s.r0, s.col, s.r1, s.col);
    }

    /// セル（範囲）が変わったことを記録する。
    pub(crate) fn touch(&mut self, r0: u64, c0: u32, r1: u64, c1: u32) {
        let t = &mut self.touched;
        if t.all {
            return;
        }
        // 貼り付けなどで順に変わるセルは、1 つの範囲にまとめる（記録と、式との突き合わせを減らす）
        if let Some(l) = t.rects.last_mut() {
            if l.r0 <= r0 && r1 <= l.r1 && l.c0 <= c0 && c1 <= l.c1 {
                return;
            }
            let right = l.r0 == r0 && l.r1 == r1 && l.c1.checked_add(1) == Some(c0);
            let below = l.c0 == c0 && l.c1 == c1 && l.r1.checked_add(1) == Some(r0);
            if right || below {
                (l.r1, l.c1) = (r1, c1);
                while let [.., a, b] = &mut t.rects[..]
                    && (a.c0, a.c1) == (b.c0, b.c1)
                    && a.r1.checked_add(1) == Some(b.r0)
                {
                    a.r1 = b.r1;
                    t.rects.pop();
                }
                return;
            }
        }
        if t.rects.len() >= TOUCH_LIMIT {
            t.all = true;
            t.rects.clear();
            return;
        }
        t.rects.push(yy_formula::Area {
            r0,
            c0,
            r1,
            c1,
            ..yy_formula::Area::cell(r0, c0)
        });
    }

    /// 絞り込みが変わったことを記録する（`SUBTOTAL`・`AGGREGATE` を計算し直す）。
    pub fn touch_view(&mut self) {
        self.touched.view = true;
    }

    /// すべての式を計算し直すようにする（行・列の挿入と削除、表の作り直しのあと）。
    pub fn touch_all(&mut self) {
        self.touched.all = true;
        self.touched.rects.clear();
    }

    /// 式を消す（結果とスピルした分も消し、参照していた式を計算し直すようにする）。
    pub(crate) fn remove(&mut self, row: u64, col: u32) {
        if Arc::make_mut(&mut self.cells).remove(&(row, col)).is_none() {
            return;
        }
        let (h, w) = self.spills.get(&(row, col)).copied().unwrap_or((1, 1));
        let results = Arc::make_mut(&mut self.results);
        for c in col..col + w {
            for r in row..row + h {
                results.remove(&(c, r));
            }
        }
        Arc::make_mut(&mut self.spills).remove(&(row, col));
        Arc::make_mut(&mut self.blocked).remove(&(row, col));
        self.touch(row, col, row + h - 1, col + w - 1);
        // CBL.MOVE の置いた値は、次の計算の初めに消す（ほかのシートのこともあるので [`recalc`] で）
    }

    pub fn result(&self, row: u64, col: u32) -> Option<&Value> {
        if self.results.is_empty() {
            return None;
        }
        self.results.get(&(col, row))
    }

    /// 行・列の挿入と削除で、式のセルの位置をずらす（参照の付け替えは [`adjust_refs`]）。
    pub(crate) fn shift(&mut self, edit: Edit) {
        self.touch_all();
        if !self.shared.is_empty() {
            let moved = self.shared.iter().flat_map(|s| s.edited(edit)).collect();
            self.shared = Arc::new(moved);
        }
        if self.cells.is_empty() {
            return;
        }
        let cells = std::mem::take(Arc::make_mut(&mut self.cells));
        let moved = cells
            .into_iter()
            .filter_map(|((r, c), f)| {
                let pos = match edit {
                    Edit::InsertRows(at, n) => Some((if r >= at { r + n } else { r }, c)),
                    Edit::DeleteRows(at, n) => {
                        if r >= at && r < at + n {
                            None
                        } else {
                            Some((if r >= at + n { r - n } else { r }, c))
                        }
                    }
                    Edit::InsertCols(at, n) => Some((r, if c >= at { c + n } else { c })),
                    Edit::DeleteCols(at, n) => {
                        if c >= at && c < at + n {
                            None
                        } else {
                            Some((r, if c >= at + n { c - n } else { c }))
                        }
                    }
                };
                pos.map(|p| (p, f))
            })
            .collect();
        self.cells = Arc::new(moved);
    }
}

/// 式の置き場所（相対参照の見方が違う）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Spot {
    /// 1 つのセル・名前・グラフなど
    One,
    /// 列の行ごと（共有式・テーブルの列の式）
    Column,
    /// 範囲のセルごと（条件付き書式）
    Area,
}

/// ブックのすべての式を、式のあるシート（ブックの名前は `None`）と置き場所を付けて渡す。
pub(crate) fn each_formula(
    book: &mut Workbook,
    f: &(dyn Fn(Option<usize>, Spot, &mut Formula) + Sync),
) {
    for (i, s) in book.sheets.iter_mut().enumerate() {
        let i = Some(i);
        if !s.names.is_empty() {
            Arc::make_mut(&mut s.names)
                .iter_mut()
                .for_each(|n| f(i, Spot::One, &mut n.formula));
        }
        if !s.charts.is_empty() {
            Arc::make_mut(&mut s.charts)
                .iter_mut()
                .for_each(|c| c.each_ref(&mut |x| f(i, Spot::One, x)));
        }
        if s.shapes.iter().any(|c| !c.charts.is_empty()) {
            Arc::make_mut(&mut s.shapes)
                .iter_mut()
                .flat_map(|c| &mut c.charts)
                .for_each(|c| c.each_ref(&mut |x| f(i, Spot::One, x)));
        }
        if s.shapes.iter().any(|c| !c.text_links.is_empty()) {
            Arc::make_mut(&mut s.shapes)
                .iter_mut()
                .flat_map(|c| &mut c.text_links)
                .for_each(|x| f(i, Spot::One, x));
        }
        if !s.formulas.cells.is_empty() {
            Arc::make_mut(&mut s.formulas.cells)
                .update(|x| f(i, Spot::One, x), |a, b| Arc::ptr_eq(&a.expr, &b.expr));
        }
        if !s.formulas.shared.is_empty() {
            Arc::make_mut(&mut s.formulas.shared)
                .iter_mut()
                .for_each(|sh| f(i, Spot::Column, &mut sh.formula));
        }
        if !s.conds.is_empty() {
            Arc::make_mut(&mut s.conds)
                .iter_mut()
                .flat_map(|r| r.formulas_mut())
                .for_each(|x| f(i, Spot::Area, x));
        }
        if s.extra.has_formulas() {
            Arc::make_mut(&mut s.extra).each_formula(&mut |spot, x| f(i, spot, x));
        }
        if s.extra.controls.iter().any(|c| !c.ole) {
            crate::ctlmake::each_formula(Arc::make_mut(&mut s.extra), &mut |x| f(i, Spot::One, x));
        }
        if !s.tables.is_empty() {
            Arc::make_mut(&mut s.tables)
                .iter_mut()
                .flat_map(|t| &mut t.info)
                .filter_map(|c| c.formula.as_mut())
                .for_each(|x| f(i, Spot::Column, x));
        }
    }
    if !book.names.is_empty() {
        Arc::make_mut(&mut book.names)
            .iter_mut()
            .for_each(|n| f(None, Spot::One, &mut n.formula));
    }
}

/// シート `sheet` の行・列の編集に合わせて、ブックのすべての式の参照を付け替える。
pub fn adjust_refs(book: &mut Workbook, sheet: usize, edit: Edit) {
    let name = book.sheets[sheet].name.clone();
    each_formula(book, &|i, _, f| {
        f.adjust(edit, &|r| match r {
            None => i == Some(sheet),
            Some(n) => yy_formula::eq_text(n, &name),
        });
    });
}

pub(crate) fn to_val(v: &Value) -> Val {
    match v {
        Value::Empty => Val::Empty,
        Value::Number(n) => Val::Num(*n),
        Value::Text(s) => Val::Text(s.clone()),
        Value::Bool(b) => Val::Bool(*b),
        Value::Error(e) => Val::Err(yy_formula::Error::from_code(e.code()).expect("same order")),
    }
}

fn to_cell(v: CellRef<'_>) -> Cell<'_> {
    match v {
        CellRef::Empty => Cell::Empty,
        CellRef::Number(n) => Cell::Num(n),
        CellRef::Text(s) => Cell::Text(s),
        CellRef::Bool(b) => Cell::Bool(b),
        CellRef::Error(e) => Cell::Err(yy_formula::Error::from_code(e.code()).expect("same order")),
    }
}

/// 値を写さずに渡す。
fn value_cell(v: &Value) -> Cell<'_> {
    to_cell(CellRef::of(v))
}

pub(crate) fn from_val(v: &Val) -> Value {
    match v {
        Val::Empty => Value::Empty,
        Val::Num(n) => Value::Number(*n),
        Val::Text(s) => Value::Text(s.clone()),
        Val::Bool(b) => Value::Bool(*b),
        Val::Err(e) => Value::Error(CellError::from_code(e.code()).expect("same order")),
        Val::Array(a) => a.data.first().map(from_val).unwrap_or_default(),
        Val::Lambda(_) => Value::Error(CellError::Calc),
    }
}

/// 覚えておく `XLOOKUP` の索引の数。
const LOOKUP_KEEP: usize = 8;

/// 覚えている `XLOOKUP` の索引。
#[derive(Debug)]
pub(crate) struct LookupEntry {
    /// 列（データを共有しているかで比べる。持っている間はデータも消えない）
    column: crate::Column,
    header: bool,
    rows: Range<u64>,
    index: Arc<yy_formula::ExactIndex>,
    bytes: u64,
}

/// スピルした大きさ（式のセルの行・列 → 行数・列数）。
type Spills = BTreeMap<(u64, u32), (u64, u32)>;

/// ブックの読み方（計算中の結果を重ねる）。
struct BookGrid<'a> {
    book: &'a Workbook,
    ctx: &'a Context,
    /// 計算の途中の結果（計算し終えたブックを読むだけなら `None`）
    work: Option<Work<'a>>,
    /// シートごとの覚え書き
    hidden: &'a [SheetMemo],
    /// 計算して初めて分かった、読んだ範囲
    reads: std::cell::RefCell<Vec<(usize, yy_formula::Area)>>,
    /// 覚え書き（1 つの式・共有式を計算する間だけ）: 最後に使った索引
    memo: std::cell::RefCell<GridMemo>,
    /// 計算している式のセルと、式がそれを読んだか（自分を参照する範囲を持つ式だけ）
    own: Option<(usize, u64, u32)>,
    hit: std::cell::Cell<bool>,
}

/// 計算の途中の結果（どれもシートごと）。
#[derive(Clone, Copy)]
struct Work<'a> {
    results: &'a [GridMap<(u32, u64), Value>],
    /// （列, 行）→ 式の番号
    formulas: &'a [BTreeMap<(u32, u64), usize>],
    /// 共有式の結果（`formulas.shared` と同じ並び）
    shared: &'a [Vec<Option<crate::Column>>],
    /// スピルした大きさ
    spills: &'a [Spills],
    /// 計算が済んだか（式の番号ごと）
    done: &'a [bool],
}

/// 索引の範囲（シート・列・行）。
type IndexKey = (usize, u32, Range<u64>);

#[derive(Default)]
struct GridMemo {
    index: Option<(IndexKey, Arc<yy_formula::ExactIndex>)>,
}

/// 1 回の計算の間の、シートの覚え書き（式ごとに調べ直さない）。
#[derive(Default)]
struct SheetMemo {
    /// 隠れた行
    hidden: std::cell::OnceCell<Hidden>,
    /// 計算を始めたときの使っている範囲
    used: std::cell::OnceCell<(u64, u32)>,
    /// 計算の途中で値を置いた範囲（スピル・`CBL.MOVE`）
    grown: std::cell::Cell<(u64, u32)>,
    /// 計算が済んでいて、この回の間は変わらないと確かめた範囲（上の行・左右の列 → 下の行）
    settled: std::cell::RefCell<HashMap<(u64, u32, u32), u64>>,
    /// 計算の済んだ範囲（1 列）の完全一致の索引。初めて引かれたときは作らず、引かれたことだけを覚える
    index: std::cell::RefCell<HashMap<Area4, Option<Arc<yy_formula::ExactIndex>>>>,
}

/// 範囲（上・左・下・右）。
type Area4 = (u64, u32, u64, u32);

/// 索引を作る範囲の行数の下限（短ければ順に見る）。
const INDEX_ROWS: u64 = 32;

impl SheetMemo {
    /// 値を置いて範囲の値が変わったので、覚えたことを捨てる。
    fn forget(&self) {
        self.settled.borrow_mut().clear();
        self.index.borrow_mut().clear();
    }

    fn grow(&self, a: &yy_formula::Area) {
        let (r, c) = self.grown.get();
        self.grown.set((r.max(a.r1 + 1), c.max(a.c1 + 1)));
    }
}

/// 絞り込みで見えている表の行（ビットの並び。絞り込みがなければ `None`）。
struct Hidden {
    header: u64,
    rows: u64,
    shown: Option<Vec<u64>>,
}

impl Hidden {
    fn new(s: &crate::Sheet) -> Hidden {
        let rows = s.table.rows;
        let shown = match &s.view.rows {
            Some(list) if !s.view.filters.is_empty() => {
                let mut bits = vec![0u64; rows.div_ceil(64) as usize];
                for &r in list.iter() {
                    if let Some(b) = bits.get_mut(r as usize / 64) {
                        *b |= 1 << (r % 64);
                    }
                }
                Some(bits)
            }
            _ => None,
        };
        Hidden {
            header: s.table.header as u64,
            rows,
            shown,
        }
    }

    fn contains(&self, row: u64) -> bool {
        match (&self.shown, row.checked_sub(self.header)) {
            (Some(bits), Some(r)) if r < self.rows => bits[r as usize / 64] >> (r % 64) & 1 == 0,
            _ => false,
        }
    }
}

impl<'a> BookGrid<'a> {
    /// 計算し終えたブックを読む。
    fn still(book: &'a Workbook, ctx: &'a Context, hidden: &'a [SheetMemo]) -> BookGrid<'a> {
        BookGrid {
            book,
            ctx,
            work: None,
            hidden,
            reads: Default::default(),
            memo: Default::default(),
            own: None,
            hit: Default::default(),
        }
    }

    fn results(&self, sheet: usize) -> &'a GridMap<(u32, u64), Value> {
        match self.work {
            Some(w) => &w.results[sheet],
            None => &self.book.sheets[sheet].formulas.results,
        }
    }

    fn spills(&self, sheet: usize) -> &'a Spills {
        match self.work {
            Some(w) => &w.spills[sheet],
            None => &self.book.sheets[sheet].formulas.spills,
        }
    }

    /// 共有式の結果の列。
    fn shared(&self, sheet: usize, i: usize) -> Option<&'a crate::Column> {
        match self.work {
            Some(w) => w.shared[sheet][i].as_ref(),
            None => self.book.sheets[sheet].formulas.shared[i].results.as_ref(),
        }
    }

    /// ほかのブックのシート（番号は、このブックのシートの後ろに続く）。
    fn link(&self, sheet: usize) -> Option<&crate::links::LinkSheet> {
        crate::links::sheet(&self.book.links, sheet.checked_sub(self.book.sheets.len())?)
    }

    /// 共有式の結果（範囲に入っていれば。計算前なら空）。
    fn shared_value(&self, sheet: usize, row: u64, col: u32) -> Option<Value> {
        let list = &self.book.sheets[sheet].formulas.shared;
        let i = list.at(row, col)?;
        Some(match self.shared(sheet, i) {
            Some(c) => c
                .get(self.ctx, row - list[i].r0)
                .unwrap_or(Value::Error(CellError::Ref)),
            None => Value::Empty,
        })
    }

    /// 1 列の `rows` を読む（共有式を除く）。
    fn scan_plain(
        &self,
        sheet: usize,
        col: u32,
        rows: Range<u64>,
        f: &mut dyn FnMut(u64, Cell<'_>),
    ) {
        let s = &self.book.sheets[sheet];
        // 行の順に読むので、結果も順に進める
        let mut res = self
            .results(sheet)
            .range((col, rows.start)..(col, rows.end))
            .map(|(&(_, r), v)| (r, v))
            .peekable();
        let mut result = |row: u64| {
            while res.next_if(|x| x.0 < row).is_some() {}
            res.next_if(|x| x.0 == row).map(|x| x.1)
        };
        let t = &s.table;
        let head = t.header as u64;
        let mut row = rows.start;
        // 表の列: 列をまとめて読む
        if col < t.cols() && row < t.grid_rows() {
            if t.header && row == 0 {
                match result(0) {
                    Some(v) => f(0, to_val(v).cell()),
                    None => f(0, Cell::Text(&t.columns[col as usize].name)),
                }
                row = 1;
            }
            let end = rows.end.min(t.grid_rows());
            if row < end {
                let c = &t.columns[col as usize];
                let r = c.for_each(self.ctx, row - head..end - head, |tr, v| {
                    let gr = tr + head;
                    match result(gr) {
                        Some(x) => f(gr, value_cell(x)),
                        None => f(gr, to_cell(v)),
                    }
                });
                if r.is_err() {
                    for gr in row..end {
                        f(gr, Cell::Err(yy_formula::Error::Ref));
                    }
                }
                row = end;
            }
        }
        // 使っている範囲の外は空（`A2:A1048576` のような大きな範囲を 1 セルずつ調べない）
        let used = self.used(sheet).0.clamp(row, rows.end.max(row));
        // 表の外: 自由なセル（疎）と結果
        for r in row..used {
            match result(r) {
                Some(v) => f(r, value_cell(v)),
                None => match s.cells.get(&(r, col)) {
                    Some(v) => f(r, value_cell(v)),
                    None => f(r, Cell::Empty),
                },
            }
        }
        for r in used..rows.end {
            f(r, Cell::Empty);
        }
    }

    fn exact_index_uncached(
        &self,
        sheet: usize,
        col: u32,
        rows: Range<u64>,
    ) -> Option<Arc<yy_formula::ExactIndex>> {
        // 表の列（式・結果を含まない）だけ。データが同じなら前に作った索引を使う
        let t = &self.book.sheets[sheet].table;
        if col >= t.cols() || rows.end > t.grid_rows() || rows.is_empty() {
            return None;
        }
        let area = yy_formula::Area {
            r0: rows.start,
            c0: col,
            r1: rows.end - 1,
            c1: col,
            ..yy_formula::Area::cell(rows.start, col)
        };
        if !self.plain(sheet, &area) {
            return None;
        }
        let column = &t.columns[col as usize];
        {
            let mut lookups = self.ctx.lookups.lock().unwrap();
            if let Some(i) = lookups
                .iter()
                .position(|e| e.column.same_data(column) && e.header == t.header && e.rows == rows)
            {
                let e = lookups.remove(i);
                let ix = e.index.clone();
                lookups.push(e);
                return Some(ix);
            }
        }
        let index = Arc::new(yy_formula::ExactIndex::build(
            self,
            sheet,
            col,
            rows.clone(),
        ));
        let bytes = index.heap_bytes() as u64;
        let mut lookups = self.ctx.lookups.lock().unwrap();
        let budget = &self.ctx.budget;
        // 予算（索引の分）に入るまで古いものを捨てる
        while !lookups.is_empty()
            && (lookups.len() >= LOOKUP_KEEP || !budget.fits(crate::budget::Part::Index, bytes))
        {
            let old = lookups.remove(0);
            budget.sub(crate::budget::Part::Index, old.bytes);
        }
        budget.add(crate::budget::Part::Index, bytes);
        lookups.push(LookupEntry {
            column: column.clone(),
            header: t.header,
            rows,
            index: index.clone(),
            bytes,
        });
        Some(index)
    }

    /// 範囲に式・式の結果がないか。
    fn plain(&self, sheet: usize, a: &yy_formula::Area) -> bool {
        let shared = &self.book.sheets[sheet].formulas.shared;
        if shared.touching(a).next().is_some() {
            return false;
        }
        (a.c0..=a.c1).all(|c| {
            let at = (c, a.r0)..=(c, a.r1);
            self.work
                .is_none_or(|w| w.formulas[sheet].range(at.clone()).next().is_none())
                && self.results(sheet).range(at).next().is_none()
        })
    }

    /// 範囲の式の計算がすべて済んでいるか（済んだ範囲は、値を置く式が覚え書きを捨てるまで変わらない）。
    fn settled(&self, sheet: usize, a: &yy_formula::Area) -> bool {
        let Some(w) = self.work else {
            return true;
        };
        let memo = &self.hidden[sheet].settled;
        // 下へ伸びていく範囲（累計）は、伸びた所だけを調べる
        let key = (a.r0, a.c0, a.c1);
        let known = memo.borrow().get(&key).copied();
        if known.is_some_and(|r| r >= a.r1) {
            return true;
        }
        let a = &yy_formula::Area {
            r0: known.map_or(a.r0, |r| r + 1),
            ..*a
        };
        let shared = &self.book.sheets[sheet].formulas.shared;
        let ok = shared.touching(a).all(|i| w.shared[sheet][i].is_some())
            && (a.c0..=a.c1).all(|c| {
                w.formulas[sheet]
                    .range((c, a.r0)..=(c, a.r1))
                    .all(|(_, &j)| w.done[j])
            });
        if ok {
            memo.borrow_mut().insert(key, a.r1);
        }
        ok
    }

    /// 計算の済んだ範囲の索引（この回の間だけ使う）。同じ範囲が 2 回目に引かれたら作る。
    fn exact_index_settled(
        &self,
        sheet: usize,
        col: u32,
        rows: Range<u64>,
    ) -> Option<Arc<yy_formula::ExactIndex>> {
        if rows.end - rows.start < INDEX_ROWS || rows.end - rows.start > u64::from(u32::MAX) {
            return None;
        }
        let key = (rows.start, col, rows.end - 1, col);
        let memo = &self.hidden[sheet].index;
        let seen = memo.borrow().get(&key).cloned();
        match seen {
            Some(Some(ix)) => return Some(ix),
            Some(None) => {}
            None => {
                memo.borrow_mut().insert(key, None);
                return None;
            }
        }
        let area = yy_formula::Area {
            r1: rows.end - 1,
            ..yy_formula::Area::cell(rows.start, col)
        };
        if !self.settled(sheet, &area) {
            return None;
        }
        let ix = Arc::new(yy_formula::ExactIndex::build(self, sheet, col, rows));
        let mut memo = memo.borrow_mut();
        if memo.values().flatten().count() >= LOOKUP_KEEP {
            memo.values_mut().for_each(|x| *x = None);
        }
        memo.insert(key, Some(ix.clone()));
        Some(ix)
    }

    /// 式・結果を除いた値（絞り込みをしないときの位置）。
    fn base(&self, sheet: usize, row: u64, col: u32) -> Value {
        let s = &self.book.sheets[sheet];
        match s.place_source(row, col) {
            Place::Header(c) => Value::Text(s.table.columns[c as usize].name.clone()),
            Place::Data(r, c) => s.table.columns[c as usize]
                .get(self.ctx, r)
                .unwrap_or(Value::Error(CellError::Ref)),
            Place::Free => s.cells.get(&(row, col)).cloned().unwrap_or_default(),
        }
    }
}

impl Grid for BookGrid<'_> {
    fn reads(&self, sheet: usize, area: &yy_formula::Area) {
        if self.link(sheet).is_none() {
            self.reads.borrow_mut().push((sheet, *area));
        }
    }

    fn sheet_count(&self) -> usize {
        self.book.sheets.len()
    }

    fn sheet_name(&self, sheet: usize) -> Option<Arc<str>> {
        let Some(other) = sheet.checked_sub(self.book.sheets.len()) else {
            return Some(self.book.sheets[sheet].name.clone());
        };
        let mut all = self
            .book
            .links
            .iter()
            .flat_map(|l| l.sheets.iter().map(|s| (&l.name, &s.name)));
        all.nth(other)
            .map(|(book, name)| format!("[{book}]{name}").into())
    }

    fn book_path(&self) -> Option<Arc<str>> {
        self.book.file.clone()
    }

    fn look(&self, sheet: usize, row: u64, col: u32) -> yy_formula::Look {
        let Some(s) = self.book.sheets.get(sheet) else {
            return yy_formula::Look::default();
        };
        let style = s.style_at(row, col);
        yy_formula::Look {
            format: style.num_fmt,
            align: match style.align {
                Some(crate::style::HAlign::Center) => yy_formula::Align::Center,
                Some(crate::style::HAlign::Right) => yy_formula::Align::Right,
                _ => yy_formula::Align::Left,
            },
            width: s.col_widths.get(&col).map(|w| f64::from(*w)),
        }
    }

    fn table(&self, name: &str) -> Option<(usize, &yy_formula::Table)> {
        crate::tables::find_table(self.book, name).map(|(i, t)| (i, &t.table))
    }

    fn table_at(&self, sheet: usize, row: u64, col: u32) -> Option<&yy_formula::Table> {
        let s = self.book.sheets.get(sheet)?;
        s.table_at(row, col).map(|t| &t.table)
    }

    fn spill(&self, sheet: usize, row: u64, col: u32) -> Option<(u64, u32)> {
        if sheet >= self.book.sheets.len() {
            return None;
        }
        // 1 つの値の配列の式も `A1#` で参照できる
        self.spills(sheet).get(&(row, col)).copied().or_else(|| {
            let f = self.book.sheets[sheet].formulas.cells.get(&(row, col))?;
            yy_formula::needs_array(&f.expr, &|_| None).then_some((1, 1))
        })
    }

    fn is_hidden(&self, sheet: usize, row: u64) -> bool {
        sheet < self.hidden.len()
            && self.hidden[sheet]
                .hidden
                .get_or_init(|| Hidden::new(&self.book.sheets[sheet]))
                .contains(row)
            || self
                .book
                .sheets
                .get(sheet)
                .is_some_and(|s| s.filtered_rows.contains(row))
    }

    fn is_put_away(&self, sheet: usize, row: u64) -> bool {
        self.book
            .sheets
            .get(sheet)
            .is_some_and(|s| s.hidden_rows.contains(row))
    }

    fn cobol_move(&self, src: (usize, yy_formula::Area), dst: (usize, yy_formula::Area)) -> Val {
        crate::fixed::cobol_move(self.ctx, self.book, src, dst, &|s, r, c| self.get(s, r, c))
    }

    fn stable(&self, sheet: usize, a: &yy_formula::Area) -> bool {
        if sheet >= self.book.sheets.len() {
            return true;
        }
        self.settled(sheet, a)
    }

    fn exact_index(
        &self,
        sheet: usize,
        col: u32,
        rows: Range<u64>,
    ) -> Option<Arc<yy_formula::ExactIndex>> {
        if let Some((key, ix)) = &self.memo.borrow().index
            && *key == (sheet, col, rows.clone())
        {
            return Some(ix.clone());
        }
        if sheet >= self.book.sheets.len() {
            return None;
        }
        let ix = self
            .exact_index_uncached(sheet, col, rows.clone())
            .or_else(|| self.exact_index_settled(sheet, col, rows.clone()))?;
        self.memo.borrow_mut().index = Some(((sheet, col, rows), ix.clone()));
        Some(ix)
    }

    fn phonetic(&self, sheet: usize, row: u64, col: u32, text: &str) -> Option<String> {
        let ruby = self.book.sheets.get(sheet)?.rubies.get(&(row, col))?;
        (*ruby.text == *text).then(|| ruby.reading())
    }

    fn name(&self, sheet: usize, name: &str) -> Option<Arc<Expr>> {
        find_name(self.book, sheet, name)
            .filter(|n| n.usable())
            .map(|n| n.formula.expr.clone())
    }

    fn formula(&self, sheet: usize, row: u64, col: u32) -> Option<Arc<Expr>> {
        let f = &self.book.sheets.get(sheet)?.formulas;
        if let Some(x) = f.cells.get(&(row, col)) {
            return Some(x.expr.clone());
        }
        let s = &f.shared[f.shared_at(row, col)?];
        Some(Arc::new(yy_formula::shift(
            &s.formula.expr,
            (row - s.r0) as i64,
        )))
    }

    fn is_subtotal(&self, sheet: usize, row: u64, col: u32) -> bool {
        let Some(s) = self.book.sheets.get(sheet) else {
            return false;
        };
        let f = &s.formulas;
        match f.cells.get(&(row, col)) {
            Some(x) => yy_formula::has_subtotal(&x.expr),
            None => f
                .shared_at(row, col)
                .is_some_and(|i| yy_formula::has_subtotal(&f.shared[i].formula.expr)),
        }
    }

    fn sheet(&self, name: &str) -> Option<usize> {
        self.book
            .sheets
            .iter()
            .position(|s| yy_formula::eq_text(&s.name, name))
            .or_else(|| {
                crate::links::find_sheet(&self.book.links, name).map(|i| self.book.sheets.len() + i)
            })
    }

    fn get(&self, sheet: usize, row: u64, col: u32) -> Val {
        if let Some(s) = self.link(sheet) {
            return s.cells.get(&(col, row)).map(to_val).unwrap_or_default();
        }
        if self.own == Some((sheet, row, col)) {
            self.hit.set(true);
        }
        if let Some(v) = self.results(sheet).get(&(col, row)) {
            return to_val(v);
        }
        if let Some(v) = self.shared_value(sheet, row, col) {
            return to_val(&v);
        }
        to_val(&self.base(sheet, row, col))
    }

    fn used(&self, sheet: usize) -> (u64, u32) {
        if let Some(s) = self.link(sheet) {
            return s.used;
        }
        let m = &self.hidden[sheet];
        let (r, c) = *(m.used).get_or_init(|| self.book.sheets[sheet].source_extent());
        let (rows, cols) = m.grown.get();
        (rows.max(r), cols.max(c))
    }

    fn scan(&self, sheet: usize, col: u32, rows: Range<u64>, f: &mut dyn FnMut(u64, Cell<'_>)) {
        if let Some(s) = self.link(sheet) {
            let mut next = rows.start;
            for (&(_, r), v) in s.cells.range((col, rows.start)..(col, rows.end)) {
                (next..r).for_each(|r| f(r, Cell::Empty));
                f(r, to_val(v).cell());
                next = r + 1;
            }
            (next..rows.end).for_each(|r| f(r, Cell::Empty));
            return;
        }
        if self
            .own
            .is_some_and(|o| (o.0, o.2) == (sheet, col) && rows.contains(&o.1))
        {
            self.hit.set(true);
        }
        // 共有式の範囲は結果の列から、それ以外はふつうに読む
        let list = &self.book.sheets[sheet].formulas.shared;
        let parts: Vec<usize> = if list.is_empty() || rows.is_empty() {
            Vec::new()
        } else {
            list.in_col(col, rows.start, rows.end - 1).collect()
        };
        if parts.is_empty() {
            return self.scan_plain(sheet, col, rows, f);
        }
        let mut row = rows.start;
        for i in parts {
            let s = &list[i];
            let lo = s.r0.max(row);
            let hi = (s.r1 + 1).min(rows.end);
            if row < lo {
                self.scan_plain(sheet, col, row..lo, f);
            }
            match self.shared(sheet, i) {
                Some(c) => {
                    let base = s.r0;
                    if c.for_each(self.ctx, lo - base..hi - base, |r, v| {
                        f(r + base, to_cell(v))
                    })
                    .is_err()
                    {
                        for r in lo..hi {
                            f(r, Cell::Err(yy_formula::Error::Ref));
                        }
                    }
                }
                None => {
                    for r in lo..hi {
                        f(r, Cell::Empty);
                    }
                }
            }
            row = hi;
        }
        if row < rows.end {
            self.scan_plain(sheet, col, row..rows.end, f);
        }
    }
}

/// 計算し終えたブックで、式を計算する（条件付き書式）。
pub(crate) struct Evaluator<'a> {
    book: &'a Workbook,
    ctx: &'a Context,
    hidden: Vec<SheetMemo>,
    cache: yy_formula::Cache,
    now: Option<yy_numfmt::DateTime>,
}

impl<'a> Evaluator<'a> {
    pub(crate) fn new(book: &'a Workbook, ctx: &'a Context) -> Evaluator<'a> {
        Evaluator {
            book,
            ctx,
            hidden: book.sheets.iter().map(|_| Default::default()).collect(),
            cache: Default::default(),
            now: ctx.now(),
        }
    }

    /// `(row, col)` のセルにある式としての値（配列なら先頭の値）。
    pub(crate) fn eval(&self, sheet: usize, at: (u64, u32), e: &Expr) -> Val {
        match self.eval_all(sheet, at, e) {
            Val::Array(a) => a.data.first().cloned().unwrap_or_default(),
            v => v,
        }
    }

    /// `(row, col)` のセルにある式としての値。
    pub(crate) fn eval_all(&self, sheet: usize, (row, col): (u64, u32), e: &Expr) -> Val {
        let grid = BookGrid::still(self.book, self.ctx, &self.hidden);
        yy_formula::eval(
            e,
            &yy_formula::Context {
                grid: &grid,
                sheet,
                sys: self.book.date_system,
                cache: Some(&self.cache),
                offset: 0,
                row,
                col,
                now: self.now,
                scope: None,
                depth: 0,
            },
        )
    }

    pub(crate) fn get(&self, sheet: usize, row: u64, col: u32) -> Val {
        BookGrid::still(self.book, self.ctx, &self.hidden).get(sheet, row, col)
    }

    /// 使っている範囲（行数・列数）。
    pub(crate) fn used(&self, sheet: usize) -> (u64, u32) {
        BookGrid::still(self.book, self.ctx, &self.hidden).used(sheet)
    }

    /// 1 列の値を行の順に渡す。
    pub(crate) fn scan(
        &self,
        sheet: usize,
        col: u32,
        rows: Range<u64>,
        f: &mut dyn FnMut(u64, Cell<'_>),
    ) {
        BookGrid::still(self.book, self.ctx, &self.hidden).scan(sheet, col, rows, f);
    }
}

/// 式と、式が使う定義された名前の中身（名前の中の名前も。同じものは 1 回）を渡す。
fn with_names(e: &Expr, sheet: usize, book: &Workbook, f: &mut dyn FnMut(&Expr)) {
    f(e);
    let mut seen: Vec<*const Name> = Vec::new();
    let mut next: Vec<&Name> = Vec::new();
    let mut collect = |e: &Expr, next: &mut Vec<_>| {
        yy_formula::names_in(e, &mut |n| {
            if let Some(n) = find_name(book, sheet, n).filter(|n| n.usable())
                && !seen.contains(&std::ptr::from_ref(n))
            {
                seen.push(n);
                next.push(n);
            }
        });
    };
    collect(e, &mut next);
    while let Some(n) = next.pop() {
        f(&n.formula.expr);
        collect(&n.formula.expr, &mut next);
    }
}

/// 式の参照する範囲（シートの番号・範囲）。`row` は式のある行（共有式など、決まらなければ `None`）。
pub(crate) fn refs(
    e: &Expr,
    sheet: usize,
    row: Option<u64>,
    book: &Workbook,
    out: &mut Vec<(usize, yy_formula::Area)>,
) {
    with_names(e, sheet, book, &mut |x| {
        own_refs(x, sheet, book, out);
        let mut add = |r: &yy_formula::TableRef| {
            if let Some((s, t)) = r
                .table
                .as_ref()
                .and_then(|n| crate::tables::find_table(book, n))
            {
                out.extend(t.table.area_of(r, row).ok().map(|a| (s, a)));
            }
        };
        yy_formula::tables_in(x, &mut add);
        yy_formula::names_in(x, &mut |n| {
            if let Some((_, t)) = crate::tables::find_table(book, n) {
                add(&yy_formula::TableRef::data(&t.table.name));
            }
        });
    });
}

fn own_refs(e: &Expr, sheet: usize, book: &Workbook, out: &mut Vec<(usize, yy_formula::Area)>) {
    match e {
        Expr::Ref(r) => {
            let find = |n: &str| {
                book.sheets
                    .iter()
                    .position(|x| yy_formula::eq_text(&x.name, n))
            };
            // `Sheet1:Sheet3!A1` は間のシートすべて（ほかのブックの値は変わらないので入れない）
            let ends = match r.sheet.as_deref() {
                None => Some((sheet, sheet)),
                Some(n) => find(n).map(|s| (s, s)).or_else(|| {
                    let (a, b) = n.split_once(':')?;
                    find(a).zip(find(b))
                }),
            };
            if let Some((a, b)) = ends {
                out.extend((a.min(b)..=a.max(b)).map(|s| (s, r.area)));
            }
        }
        Expr::Neg(x) | Expr::Plus(x) | Expr::Percent(x) | Expr::Paren(x) | Expr::At(x) => {
            own_refs(x, sheet, book, out)
        }
        Expr::Bin(_, l, r) => {
            own_refs(l, sheet, book, out);
            own_refs(r, sheet, book, out);
        }
        // CBL.MOVE の受け取り範囲は形と型を見るだけ（値は読まない。値はそこに置く）
        Expr::Call(yy_formula::Func::CblMove, args) => {
            if let Some(a) = args.first() {
                own_refs(a, sheet, book, out)
            }
        }
        // OFFSET の基準は位置を見るだけ（読む範囲は計算して分かる）
        Expr::Call(yy_formula::Func::Lib(f), args)
            if f.name() == "OFFSET" && matches!(args.first(), Some(Expr::Ref(_))) =>
        {
            args[1..].iter().for_each(|a| own_refs(a, sheet, book, out))
        }
        // 位置・形・式だけを見る関数は、参照の値を読まない
        Expr::Call(yy_formula::Func::Lib(f), args) if f.looks_only(args) => args
            .iter()
            .filter(|a| !matches!(a, Expr::Ref(_)))
            .for_each(|a| own_refs(a, sheet, book, out)),
        Expr::Call(_, args) => args.iter().for_each(|a| own_refs(a, sheet, book, out)),
        _ => {}
    }
}

/// 式が `=CBL.MOVE(送り出し, 受け取り)` なら、受け取り範囲（シートの番号・範囲。ほかのシートでもよい）。
fn move_target(e: &Expr, sheet: usize, book: &Workbook) -> Option<(usize, yy_formula::Area)> {
    let Expr::Call(yy_formula::Func::CblMove, args) = e else {
        return None;
    };
    let Some(Expr::Ref(r)) = args.get(1) else {
        return None;
    };
    if !matches!(
        r.area.kind,
        yy_formula::AreaKind::Cell | yy_formula::AreaKind::Range
    ) {
        return None;
    }
    let s = match &r.sheet {
        None => sheet,
        Some(n) => book
            .sheets
            .iter()
            .position(|x| yy_formula::eq_text(&x.name, n))?,
    };
    Some((s, r.area))
}

/// 式が `CBL.MOVE` を含むか。
pub(crate) fn contains_move(e: &Expr) -> bool {
    match e {
        Expr::Neg(x) | Expr::Plus(x) | Expr::Percent(x) | Expr::Paren(x) | Expr::At(x) => {
            contains_move(x)
        }
        Expr::Bin(_, l, r) => contains_move(l) || contains_move(r),
        Expr::Call(yy_formula::Func::CblMove, _) => true,
        Expr::Call(_, args) => args.iter().any(contains_move),
        _ => false,
    }
}

fn rect(r: u64, c: u32, (h, w): (u64, u32)) -> yy_formula::Area {
    yy_formula::Area {
        r0: r,
        c0: c,
        r1: r + h - 1,
        c1: c + w - 1,
        ..yy_formula::Area::cell(r, c)
    }
}

/// 再計算の単位（1 つの式か、共有式）。
struct Node {
    sheet: usize,
    row: u64,
    col: u32,
    expr: Arc<Expr>,
    /// 共有式なら番号（シートの `formulas.shared` の中の）と行数
    shared: Option<(usize, u64)>,
    /// `=CBL.MOVE(…)` の式なら受け取り範囲（シートの番号・範囲。値は式のセルでなくここに置く）
    target: Option<(usize, yy_formula::Area)>,
    /// 計算しない式の値
    kept: Option<Arc<Kept>>,
    /// 計算のたびに計算し直す（`NOW` などと、`OFFSET`・`A1:INDEX(…)` のように読む範囲が計算するまで
    /// 分からないもの）
    volatile: bool,
    /// `SUBTOTAL`・`AGGREGATE` を含む
    subtotal: bool,
}

/// 見つけた式: シートの番号・セル（行, 列）・式・共有式なら番号と行数。
type Found<'a> = (usize, (u64, u32), &'a Formula, Option<(usize, u64)>);

impl Node {
    fn new(sheet: usize, (row, col): (u64, u32), f: &Formula, book: &Workbook) -> Node {
        let (mut volatile, mut subtotal) = (false, false);
        if f.kept.is_none() {
            with_names(&f.expr, sheet, book, &mut |e| {
                volatile |= yy_formula::is_volatile(e) || yy_formula::is_dynamic(e);
                subtotal |= yy_formula::has_subtotal(e);
            });
        }
        Node {
            sheet,
            row,
            col,
            expr: f.expr.clone(),
            shared: None,
            target: move_target(&f.expr, sheet, book),
            kept: f.kept.clone(),
            volatile,
            subtotal,
        }
    }

    fn own(&self) -> yy_formula::Area {
        let rows = self.shared.map_or(1, |s| s.1);
        rect(self.row, self.col, (rows, 1))
    }
}

/// 式の並びをまとめる節の、子の数。
const FAN: usize = 16;

/// 列ごとに行の順に並べた式と、そのまとまりを表す節。
///
/// 大きな範囲を参照する式が多いと、式と式を 1 つずつつなぐ依存の数は（式の数 × 範囲の行数）になる。
/// 範囲を、続いた式のまとまり（節）に分けてつなぎ、範囲の大きさによらず少ない数で済ませる。節の番号は
/// 式の番号の後ろに続く。
struct Ranges {
    /// シートごと: 列 → （行, 式の番号）
    cols: Vec<BTreeMap<u32, Vec<(u64, usize)>>>,
    /// （シート, 列, 段, 何番目か）→ 節の番号
    nodes: HashMap<(usize, u32, u32, usize), usize>,
}

impl Ranges {
    fn new(index: &[BTreeMap<(u32, u64), usize>]) -> Ranges {
        let cols = index
            .iter()
            .map(|ix| {
                let mut cols: BTreeMap<u32, Vec<(u64, usize)>> = BTreeMap::new();
                for (&(c, r), &i) in ix {
                    cols.entry(c).or_default().push((r, i));
                }
                cols
            })
            .collect();
        Ranges {
            cols,
            nodes: HashMap::new(),
        }
    }

    /// 節の番号。なければ作り、中の式（か、下の段の節）につなぐ。
    fn node(
        &mut self,
        (s, c, level, at): (usize, u32, u32, usize),
        deps: &mut Vec<Vec<usize>>,
    ) -> usize {
        if let Some(&v) = self.nodes.get(&(s, c, level, at)) {
            return v;
        }
        let below = if level == 1 {
            self.cols[s][&c][at * FAN..(at + 1) * FAN]
                .iter()
                .map(|x| x.1)
                .collect()
        } else {
            (at * FAN..(at + 1) * FAN)
                .map(|k| self.node((s, c, level - 1, k), deps))
                .collect()
        };
        deps.push(below);
        self.nodes.insert((s, c, level, at), deps.len() - 1);
        deps.len() - 1
    }

    /// 範囲 `a` にある式を `out` に足す。`at` は参照する式のセル（シート・列・行。その式は除く）。
    fn add(
        &mut self,
        s: usize,
        a: &yy_formula::Area,
        at: Option<(usize, u32, u64)>,
        deps: &mut Vec<Vec<usize>>,
        out: &mut Vec<usize>,
    ) {
        let cols: Vec<u32> = if ((a.c1 - a.c0) as usize) < self.cols[s].len() {
            (a.c0..=a.c1).collect()
        } else {
            let all = self.cols[s].range(a.c0..=a.c1);
            all.map(|x| *x.0).collect()
        };
        for c in cols {
            let Some(list) = self.cols[s].get(&c) else {
                continue;
            };
            let lo = list.partition_point(|x| x.0 < a.r0);
            let hi = lo + list[lo..].partition_point(|x| x.0 <= a.r1);
            // 節には自分を含めない（自分を含む範囲は、自分の前と後ろに分ける）
            let own = match at {
                Some((ms, mc, mr)) if (ms, mc) == (s, c) && (a.r0..=a.r1).contains(&mr) => {
                    Some(lo + list[lo..hi].partition_point(|x| x.0 < mr))
                }
                _ => None,
            };
            let parts = match own {
                Some(k) => [(lo, k), (k + 1, hi)],
                None => [(lo, hi), (hi, hi)],
            };
            for (mut x, end) in parts {
                while x < end {
                    // 入る最も大きいまとまり
                    let (mut level, mut size) = (0, 1);
                    while x % (size * FAN) == 0 && x + size * FAN <= end {
                        size *= FAN;
                        level += 1;
                    }
                    out.push(if level == 0 {
                        self.cols[s][&c][x].1
                    } else {
                        self.node((s, c, level, x / size), deps)
                    });
                    x += size;
                }
            }
        }
    }
}

/// 前回スピルした範囲（行の順）と、その式の番号。
struct Spilled {
    list: Vec<(yy_formula::Area, usize)>,
    /// 最も高い範囲の行数
    height: u64,
}

impl Spilled {
    fn new(spills: &Spills, index: &BTreeMap<(u32, u64), usize>) -> Spilled {
        let list: Vec<_> = spills
            .iter()
            .filter_map(|(&(r, c), &size)| Some((rect(r, c, size), *index.get(&(c, r))?)))
            .collect();
        let height = list.iter().map(|x| x.0.rows()).max().unwrap_or(0);
        Spilled { list, height }
    }

    /// 範囲 `a` に重なるものの、式の番号を渡す。
    fn each(&self, a: &yy_formula::Area, mut f: impl FnMut(usize)) {
        let from = self.list.partition_point(|x| x.0.r0 + self.height <= a.r0);
        self.list[from..]
            .iter()
            .take_while(|x| x.0.r0 <= a.r1)
            .filter(|x| x.0.intersects(a))
            .for_each(|x| f(x.1));
    }
}

/// まだ計算していない依存の先（節なら、その中の式）。済んだ節は済みとして覚える。
fn unfinished_dep(j: usize, n: usize, deps: &[Vec<usize>], done: &mut [bool]) -> Option<usize> {
    if done[j] {
        return None;
    }
    if j < n {
        return Some(j);
    }
    let found = deps[j]
        .iter()
        .find_map(|&k| unfinished_dep(k, n, deps, done));
    done[j] = found.is_none();
    found
}

/// 1 つずつの式に分ける共有式の行数の合計の上限。
const EXPAND_MAX: u64 = 300_000;

/// 依存の順（Kahn）に並べた `on` の番号と、並べられずに残った（循環する）もの。
fn sorted(deps: &[Vec<usize>], users: &[Vec<usize>], on: &[bool]) -> (Vec<usize>, Vec<bool>) {
    let mut indeg: Vec<usize> = deps
        .iter()
        .map(|d| d.iter().filter(|&&j| on[j]).count())
        .collect();
    let mut order: Vec<usize> = (0..deps.len())
        .filter(|&i| on[i] && indeg[i] == 0)
        .collect();
    let mut k = 0;
    while k < order.len() {
        let i = order[k];
        k += 1;
        for &u in users[i].iter().filter(|&&u| on[u]) {
            indeg[u] -= 1;
            if indeg[u] == 0 {
                order.push(u);
            }
        }
    }
    let mut cyclic = on.to_vec();
    for &i in &order {
        cyclic[i] = false;
    }
    (order, cyclic)
}

/// `cyclic` から、循環の後ろにつながるだけの式を外す（使う側のない式から順に）。
fn loops(users: &[Vec<usize>], cyclic: &[bool]) -> Vec<bool> {
    let mut left = cyclic.to_vec();
    let mut outs: Vec<usize> = users
        .iter()
        .map(|u| u.iter().filter(|&&j| cyclic[j]).count())
        .collect();
    let mut makers: Vec<Vec<usize>> = vec![Vec::new(); users.len()];
    for (j, us) in users.iter().enumerate() {
        for &i in us {
            makers[i].push(j);
        }
    }
    let mut stack: Vec<usize> = (0..users.len())
        .filter(|&i| left[i] && outs[i] == 0)
        .collect();
    while let Some(i) = stack.pop() {
        left[i] = false;
        for &j in &makers[i] {
            if left[j] {
                outs[j] -= 1;
                if outs[j] == 0 {
                    stack.push(j);
                }
            }
        }
    }
    left
}

fn users_of(deps: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut users: Vec<Vec<usize>> = vec![Vec::new(); deps.len()];
    for (i, d) in deps.iter().enumerate() {
        for &j in d {
            users[j].push(i);
        }
    }
    users
}

/// 循環に入っている共有式を 1 つずつの式に分ける。分けたら `true`。
fn expand_cyclic(
    book: &mut Workbook,
    list: &[Node],
    users: &[Vec<usize>],
    cyclic: &[bool],
) -> bool {
    if !cyclic
        .iter()
        .zip(list)
        .any(|(c, n)| *c && n.shared.is_some())
    {
        return false;
    }
    let left = loops(users, cyclic);
    let picks: Vec<(usize, usize, u64)> = list
        .iter()
        .zip(&left)
        .filter(|(_, l)| **l)
        .filter_map(|(n, _)| n.shared.map(|(k, rows)| (n.sheet, k, rows)))
        .collect();
    expand(book, &picks)
}

/// 共有式（シート・番号・行数）を 1 つずつの式に分ける（多すぎれば `false`）。
fn expand(book: &mut Workbook, picks: &[(usize, usize, u64)]) -> bool {
    if picks.is_empty() || picks.iter().map(|p| p.2).sum::<u64>() > EXPAND_MAX {
        return false;
    }
    for (si, s) in book.sheets.iter_mut().enumerate() {
        let gone: Vec<usize> = picks.iter().filter(|p| p.0 == si).map(|p| p.1).collect();
        if gone.is_empty() {
            continue;
        }
        let f = &mut s.formulas;
        let cells = Arc::make_mut(&mut f.cells);
        let mut kept = Vec::new();
        for (k, sh) in f.shared.iter().enumerate() {
            if gone.contains(&k) {
                for r in sh.r0..=sh.r1 {
                    cells.insert((r, sh.col), sh.formula_at(r));
                }
            } else {
                kept.push(sh.clone());
            }
        }
        f.shared = Arc::new(kept.into());
    }
    // 変わったセルの記録は使い終わっているので、すべて計算し直す
    book.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
    true
}

/// 式を計算し直す。前回から変わったセルに関わる式（と、それに依存する式）だけを、依存の順に計算する。
/// 行・列の挿入と削除のあとなどは、すべての式を計算する。
pub fn recalc(book: &mut Workbook, ctx: &Context) {
    // LAMBDA の再帰は深くなり得るので、大きなスタックのスレッドで計算する
    let deep = book
        .sheets
        .iter()
        .flat_map(|s| s.names.iter())
        .chain(book.names.iter())
        .any(|n| yy_formula::has_lambda(&n.formula.expr))
        || book.sheets.iter().any(|s| {
            let f = &s.formulas;
            f.cells.values().any(|x| yy_formula::has_lambda(&x.expr))
                || f.shared
                    .iter()
                    .any(|x| yy_formula::has_lambda(&x.formula.expr))
        });
    if deep {
        let done = std::thread::scope(|s| {
            std::thread::Builder::new()
                .stack_size(DEEP_STACK)
                .spawn_scoped(s, || recalc_all(&mut *book, ctx))
                .is_ok_and(|t| t.join().is_ok())
        });
        if done {
            return;
        }
        // スレッドを作れなければ、すべて計算し直す（再帰の深い式のほかは計算できる）
        book.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
    }
    recalc_all(book, ctx);
}

/// `LAMBDA` を計算するスレッドのスタック（使った分だけメモリーを使う）。
const DEEP_STACK: usize = 512 << 20;
/// スピルした範囲が変わったために計算し直す回数の上限。
const MAX_PASSES: usize = 16;
/// 反復計算で、循環を探し直す回数の上限。
const MAX_ROUNDS: usize = 1000;
/// 反復計算で、式を計算する回数（式の数 × 回数）の上限。
const MAX_STEPS: usize = 20_000_000;

/// 循環する式の計算のしかた（反復計算）。
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Iterate {
    pub on: bool,
    /// 回数の上限
    pub count: u32,
    /// 値の変化がこれより小さくなったら止める
    pub change: f64,
}

impl Iterate {
    pub const MAX_COUNT: u32 = 32_767;
}

impl Default for Iterate {
    fn default() -> Self {
        Iterate {
            on: false,
            count: 100,
            change: 0.001,
        }
    }
}

fn recalc_all(book: &mut Workbook, ctx: &Context) {
    // データ テーブルは、結果を使う式より先に計算できないので、変わった値を置いて計算し直す
    let mut times: HashMap<(usize, usize), u32> = HashMap::new();
    let mut first = true;
    loop {
        let mut stale = Vec::new();
        for _ in 0..MAX_PASSES {
            let more = recalc_once(book, ctx, &mut stale, first);
            first = false;
            if !more {
                break;
            }
        }
        stale.sort_unstable();
        stale.dedup();
        let mut changed = false;
        for (sheet, i) in stale {
            // 計算のたびに変わる式があっても止まるように、2 回まで
            let n = times.entry((sheet, i)).or_default();
            *n += 1;
            if *n <= 2 {
                changed |= crate::whatif::refill(book, ctx, sheet, i);
            }
        }
        if !changed {
            break;
        }
    }
}

/// 1 回計算する。スピルした範囲が変わって、もう一度計算する式があれば `true`。計算し直すデータ
/// テーブル（シート・番号）を `stale` に足す。`tick` なら、循環する式を（変わっていなくても）進める。
fn recalc_once(
    book: &mut Workbook,
    ctx: &Context,
    stale: &mut Vec<(usize, usize)>,
    tick: bool,
) -> bool {
    let clear_touched = |book: &mut Workbook| {
        for s in book.sheets.iter_mut() {
            s.formulas.touched = Touched::default();
        }
    };
    // 消えた CBL.MOVE の式が置いた値を消す（受け取り範囲を参照する式は計算し直す）
    for si in 0..book.sheets.len() {
        let f = &book.sheets[si].formulas;
        let gone: Vec<((u64, u32), (usize, yy_formula::Area))> = f
            .moves
            .iter()
            .filter(|(k, _)| !f.cells.contains_key(k))
            .map(|(k, v)| (*k, *v))
            .collect();
        for (k, (ts, a)) in gone {
            Arc::make_mut(&mut book.sheets[si].formulas.moves).remove(&k);
            if let Some(t) = book.sheets.get_mut(ts) {
                let res = Arc::make_mut(&mut t.formulas.results);
                for c in a.c0..=a.c1 {
                    for r in a.r0..=a.r1 {
                        res.remove(&(c, r));
                    }
                }
                t.formulas.touch(a.r0, a.c0, a.r1, a.c1);
            }
        }
    }
    if book.sheets.iter().all(|s| s.formulas.is_empty()) {
        clear_touched(book);
        return false;
    }
    // 式の一覧と、（シート, 列, 行）→ 番号
    let mut found: Vec<Found<'_>> = Vec::new();
    let mut index: Vec<BTreeMap<(u32, u64), usize>> = Vec::with_capacity(book.sheets.len());
    let mut shared_nodes: Vec<Vec<usize>> = vec![Vec::new(); book.sheets.len()];
    for (si, s) in book.sheets.iter().enumerate() {
        let start = found.len();
        found.extend((s.formulas.cells.iter()).map(|(&at, f)| (si, at, f, None)));
        let at = found[start..].iter().enumerate();
        index.push(at.map(|(i, x)| ((x.1.1, x.1.0), start + i)).collect());
        for (k, sh) in s.formulas.shared.iter().enumerate() {
            shared_nodes[si].push(found.len());
            let shared = Some((k, sh.rows()));
            found.push((si, (sh.r0, sh.col), &sh.formula, shared));
        }
    }
    // 式ごとに調べること（種類・参照する範囲）は互いに関わらないので、並列に行う
    let (list, mut ref_lists): (Vec<Node>, Vec<Vec<(usize, yy_formula::Area)>>) = found
        .into_par_iter()
        .with_min_len(256)
        .map(|(si, at, f, shared)| {
            let mut node = Node::new(si, at, f, book);
            node.shared = shared;
            if shared.is_some() {
                node.target = None;
            }
            let mut rs = Vec::new();
            if node.kept.is_none() {
                let row = shared.is_none().then_some(node.row);
                refs(&node.expr, node.sheet, row, book, &mut rs);
            }
            if let Some((_, rows)) = shared {
                for r in rs.iter_mut() {
                    r.1 = yy_formula::spread(&r.1, rows);
                }
            }
            (node, rs)
        })
        .unzip();
    // 依存（参照する範囲にある式・共有式・前回スピルした範囲が重なる式・受け取り範囲が重なる CBL.MOVE）
    let n = list.len();
    let movers: Vec<usize> = (0..n).filter(|&i| list[i].target.is_some()).collect();
    let mut deps: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut ranges = Ranges::new(&index);
    let spilled: Vec<Spilled> = (book.sheets.iter().zip(&index))
        .map(|(s, ix)| Spilled::new(&s.formulas.spills, ix))
        .collect();
    for (i, node) in list.iter().enumerate() {
        let mut own = Vec::new();
        let at = (node.shared.is_none()).then_some((node.sheet, node.col, node.row));
        for &(s, a) in &ref_lists[i] {
            ranges.add(s, &a, at, &mut deps, &mut own);
            let f = &book.sheets[s].formulas;
            own.extend(f.shared.touching(&a).map(|k| shared_nodes[s][k]));
            spilled[s].each(&a, |j| own.push(j));
            for &j in &movers {
                if list[j]
                    .target
                    .is_some_and(|(ts, t)| ts == s && t.intersects(&a))
                {
                    own.push(j);
                }
            }
        }
        own.retain(|&j| j != i);
        deps[i] = own;
    }
    drop(ranges);
    // 式と節の数
    let total = deps.len();
    // 反復計算をするなら、自分を読む式も循環として扱う
    let iterate = book.iterate.filter(|i| i.on);
    if iterate.is_some() {
        for (i, node) in list.iter().enumerate() {
            let own = |x: &(usize, yy_formula::Area)| {
                x.0 == node.sheet && x.1.contains(node.row, node.col)
            };
            if node.shared.is_none() && ref_lists[i].iter().any(own) {
                deps[i].push(i);
            }
        }
    }
    let users = users_of(&deps);
    let all = vec![true; total];
    let early = iterate.map(|_| sorted(&deps, &users, &all));
    // 計算し直す式
    let full = book.sheets.iter().any(|s| s.formulas.touched.all)
        || book.sheets.iter().all(|s| {
            s.formulas.results.is_empty()
                && s.formulas.blocked.is_empty()
                && s.formulas.shared.iter().all(|x| x.results.is_none())
        });
    let mut dirty = vec![full; total];
    if !full {
        let touched = |s: usize, a: &yy_formula::Area| {
            book.sheets[s]
                .formulas
                .touched
                .rects
                .iter()
                .any(|t| t.intersects(a))
        };
        for (i, node) in list.iter().enumerate() {
            let f = &book.sheets[node.sheet].formulas;
            let (r, c) = (node.row, node.col);
            let (own, fresh) = match node.shared {
                Some((k, _)) => (node.own(), f.shared[k].results.is_none()),
                None => (
                    f.spills
                        .get(&(r, c))
                        .or_else(|| f.blocked.get(&(r, c)))
                        .map_or(yy_formula::Area::cell(r, c), |&size| rect(r, c, size)),
                    !f.results.contains_key(&(c, r)),
                ),
            };
            dirty[i] = touched(node.sheet, &own)
                || ref_lists[i].iter().any(|(s, a)| touched(*s, a))
                // 受け取り範囲に値・式を入れた・消した
                || node.target.is_some_and(|(ts, t)| touched(ts, &t))
                // まだ結果のない式（新しく入れた式）
                || fresh
                // 計算のたびに変わる関数（`NOW`・`RAND` など）
                || node.volatile
                || (node.subtotal && book.sheets.iter().any(|s| s.formulas.touched.view));
        }
        // 循環している式は、計算のたびに進む
        if let Some((_, cyclic)) = early.as_ref().filter(|_| tick) {
            for (d, l) in dirty[..n].iter_mut().zip(loops(&users, cyclic)) {
                *d |= l;
            }
        }
        let mut stack: Vec<usize> = (0..n).filter(|&i| dirty[i]).collect();
        while let Some(i) = stack.pop() {
            for &u in &users[i] {
                if !dirty[u] {
                    dirty[u] = true;
                    stack.push(u);
                }
            }
        }
    }
    for (si, s) in book.sheets.iter().enumerate() {
        for (k, t) in s.extra.tables.iter().enumerate() {
            let area = |r: Rect| yy_formula::Area {
                r1: r.bottom,
                c1: r.right,
                ..yy_formula::Area::cell(r.top, r.left)
            };
            let (whole, m) = (area(t.whole()), t.masters());
            let moved = s
                .formulas
                .touched
                .rects
                .iter()
                .any(|x| x.intersects(&whole));
            let from = |c: u32| {
                let own = index[si].range((c, m.top)..=(c, m.bottom)).map(|x| *x.1);
                own.collect::<Vec<_>>()
            };
            let shared = s.formulas.shared.touching(&area(m));
            if full
                || moved
                || (m.left..=m.right).any(|c| from(c).iter().any(|&i| dirty[i]))
                || shared.map(|k| shared_nodes[si][k]).any(|i| dirty[i])
            {
                stale.push((si, k));
            }
        }
    }
    clear_touched(book);
    if !dirty.iter().any(|&d| d) {
        return false;
    }
    // 依存の順。残ったものは循環
    let (order, cyclic) = early.unwrap_or_else(|| sorted(&deps, &users, &all));
    // 共有式どうしの循環（残高の列など、行ごとに見れば循環しないもの）は、1 つずつの式に分けて計算し直す
    if expand_cyclic(book, &list, &users, &cyclic) {
        return true;
    }
    // 計算し直す式の前回の結果を消す（ほかの式の結果は残す）
    let mut results: Vec<GridMap<(u32, u64), Value>> = Vec::with_capacity(book.sheets.len());
    let mut spills: Vec<BTreeMap<(u64, u32), (u64, u32)>> = Vec::new();
    let mut blocked: Vec<BTreeMap<(u64, u32), (u64, u32)>> = Vec::new();
    let mut moves: Vec<BTreeMap<(u64, u32), (usize, yy_formula::Area)>> = Vec::new();
    let mut shared_res: Vec<Vec<Option<crate::Column>>> = Vec::new();
    for s in &book.sheets {
        if full {
            results.push(GridMap::new());
            spills.push(BTreeMap::new());
            blocked.push(BTreeMap::new());
            moves.push(BTreeMap::new());
            shared_res.push(vec![None; s.formulas.shared.len()]);
        } else {
            results.push((*s.formulas.results).clone());
            spills.push((*s.formulas.spills).clone());
            blocked.push((*s.formulas.blocked).clone());
            moves.push((*s.formulas.moves).clone());
            shared_res.push(
                s.formulas
                    .shared
                    .iter()
                    .map(|x| x.results.clone())
                    .collect(),
            );
        }
    }
    if !full {
        for (i, node) in list.iter().enumerate() {
            if !dirty[i] {
                continue;
            }
            let (si, r, c) = (node.sheet, node.row, node.col);
            if let Some((k, _)) = node.shared {
                shared_res[si][k] = None;
                continue;
            }
            let (h, w) = spills[si].remove(&(r, c)).unwrap_or((1, 1));
            blocked[si].remove(&(r, c));
            for cc in c..c + w {
                for rr in r..r + h {
                    results[si].remove(&(cc, rr));
                }
            }
            if let Some((ts, a)) = moves[si].remove(&(r, c)) {
                for cc in a.c0..=a.c1 {
                    for rr in a.r0..=a.r1 {
                        results[ts].remove(&(cc, rr));
                    }
                }
            }
        }
    }
    let calc_err = || Value::Error(CellError::Calc);
    for (i, node) in list.iter().enumerate() {
        if cyclic[i] && dirty[i] && (iterate.is_none() || node.shared.is_some()) {
            match node.shared {
                Some((k, rows)) => {
                    shared_res[node.sheet][k] = results_column(ctx, |push| {
                        for _ in 0..rows {
                            push(to_val(&calc_err()));
                        }
                    })
                    .ok();
                }
                None => {
                    results[node.sheet].insert((node.col, node.row), calc_err());
                }
            }
        }
    }
    let sys = book.date_system;
    let now = ctx.now();
    let cache = yy_formula::Cache::default();
    let hidden: Vec<SheetMemo> = book.sheets.iter().map(|_| Default::default()).collect();
    // 結果をセルの項目の型に合わせる（固定長。15 章 6.5）
    // 空のセルを参照した結果は、Excel と同じく 0（ファイルから読んだ値のままの式は、空のまま）
    let fit = |si: usize, r: u64, c: u32, v: Val, kept: bool| -> Val {
        let sh = &book.sheets[si];
        if crate::fixed::needs_fit(ctx, sh, r, c, &v) {
            to_val(&crate::fixed::fit_formula_result(
                ctx,
                sh,
                r,
                c,
                from_val(&v),
            ))
        } else if !kept && matches!(v, Val::Empty) {
            Val::Num(0.0)
        } else {
            v
        }
    };
    // まだ計算していない式で、範囲に値を置くもの
    let unfinished = |done: &[bool], (s, a): &(usize, yy_formula::Area), out: &mut Vec<usize>| {
        let mut add = |j: usize| {
            if !done[j] && !out.contains(&j) {
                out.push(j);
            }
        };
        let max_c = index[*s].keys().next_back().map_or(0, |k| k.0);
        for c in a.c0..=a.c1.min(max_c) {
            index[*s]
                .range((c, a.r0)..=(c, a.r1))
                .for_each(|(_, &j)| add(j));
        }
        let f = &book.sheets[*s].formulas;
        (f.shared.touching(a)).for_each(|k| add(shared_nodes[*s][k]));
        spilled[*s].each(a, &mut add);
        for &j in &movers {
            if list[j]
                .target
                .is_some_and(|(ts, t)| ts == *s && t.intersects(a))
            {
                add(j);
            }
        }
    };
    // 計算が済んだか（計算し直さない式・循環する式は済み）
    let mut done: Vec<bool> = (0..total)
        .map(|i| {
            let failed = |i: usize| iterate.is_none() || list[i].shared.is_some();
            !dirty[i] || (i < n && cyclic[i] && failed(i))
        })
        .collect();
    // 計算の順の番号（スピルした範囲が変わったとき、先に計算した式を見つける）
    let mut finished: Vec<usize> = vec![0; n];
    let mut clock = 0;
    let mut waiters: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut waiting = iterate.is_some() && cyclic[..n].contains(&true);
    let mut rounds = 0;
    // 自分の列を読む共有式（1 つずつの式に分ける）
    let mut split: Vec<(usize, usize, u64)> = Vec::new();
    let mut queue: std::collections::VecDeque<usize> = order
        .iter()
        .copied()
        .filter(|&i| i < n && dirty[i])
        .collect();
    loop {
        let Some(i) = queue.pop_front() else {
            // 残ったのは、循環する式と、それを待つ式
            let Some(how) = iterate.filter(|_| rounds < MAX_ROUNDS) else {
                break;
            };
            rounds += 1;
            let on: Vec<bool> = (0..total).map(|i| i >= n || !done[i]).collect();
            let users = users_of(&deps);
            let (order, cyclic) = sorted(&deps, &users, &on);
            queue.extend(order.into_iter().filter(|&i| i < n));
            if !queue.is_empty() {
                continue;
            }
            let ring = loops(&users, &cyclic);
            let mut ring: Vec<usize> = (0..n).filter(|&i| ring[i]).collect();
            // 分けられなかった共有式があれば、計算できない
            if ring.is_empty() || ring.iter().any(|&i| list[i].shared.is_some()) {
                break;
            }
            // Excel と同じく、上の行から、左から。前の値から始める
            ring.sort_by_key(|&i| (list[i].sheet, list[i].row, list[i].col));
            for &i in &ring {
                let (si, at) = (list[i].sheet, (list[i].col, list[i].row));
                let old = match book.sheets[si].formulas.results.get(&at) {
                    None | Some(Value::Empty | Value::Error(CellError::Calc)) => 0.0.into(),
                    Some(v) => v.clone(),
                };
                results[si].insert(at, old);
                done[i] = true;
            }
            let most = (MAX_STEPS / ring.len()).max(1);
            let mut found = false;
            for step in 0..(how.count.max(1) as usize).min(most) {
                let mut change = 0.0f64;
                for &i in &ring {
                    let node = &list[i];
                    let (si, r, c) = (node.sheet, node.row, node.col);
                    cache.forget();
                    hidden.iter().for_each(SheetMemo::forget);
                    let grid = BookGrid {
                        book,
                        ctx,
                        work: Some(Work {
                            results: &results,
                            formulas: &index,
                            shared: &shared_res,
                            spills: &spills,
                            done: &done,
                        }),
                        hidden: &hidden,
                        reads: Default::default(),
                        memo: Default::default(),
                        own: None,
                        hit: Default::default(),
                    };
                    let cx = yy_formula::Context {
                        grid: &grid,
                        sheet: si,
                        sys,
                        cache: Some(&cache),
                        offset: 0,
                        row: r,
                        col: c,
                        now,
                        scope: None,
                        depth: 0,
                    };
                    let v = match yy_formula::eval(&node.expr, &cx) {
                        // 循環の中では、範囲にあふれる式・値を置く式は使えない
                        Val::Array(a) if a.rows * a.cols > 1 => calc_err(),
                        _ if contains_move(&node.expr) => calc_err(),
                        Val::Array(a) => from_val(&fit(si, r, c, a.get(0, 0).clone(), false)),
                        v => from_val(&fit(si, r, c, v, false)),
                    };
                    if step == 0 {
                        // 計算して初めて、まだ計算していない式を読むと分かったなら、そちらを先に
                        let mut reads = std::mem::take(&mut *grid.reads.borrow_mut());
                        let mut wait = Vec::new();
                        reads.iter().for_each(|x| unfinished(&done, x, &mut wait));
                        found |= !wait.is_empty();
                        deps[i].extend(wait);
                        ref_lists[i].append(&mut reads);
                    }
                    let old = results[si].insert((c, r), v.clone());
                    change = change.max(match (&old, &v) {
                        (Some(Value::Number(a)), Value::Number(b)) => (a - b).abs(),
                        (Some(a), b) if a == b => 0.0,
                        _ => f64::INFINITY,
                    });
                }
                if found || change < how.change {
                    break;
                }
            }
            cache.forget();
            hidden.iter().for_each(SheetMemo::forget);
            for &i in &ring {
                if found {
                    done[i] = false;
                } else {
                    finish(
                        i,
                        &mut done,
                        &mut finished,
                        &mut clock,
                        &mut waiters,
                        &mut queue,
                    );
                }
            }
            continue;
        };
        if done[i] {
            continue;
        }
        // 後に回した式を待つ式
        if waiting
            && let Some(j) = (deps[i].iter()).find_map(|&j| unfinished_dep(j, n, &deps, &mut done))
        {
            waiters[j].push(i);
            continue;
        }
        let node = &list[i];
        let (si, r, c) = (node.sheet, node.row, node.col);
        let mut reads: Vec<(usize, yy_formula::Area)> = Vec::new();
        if let Some((k, rows)) = node.shared {
            if contains_move(&node.expr) {
                shared_res[si][k] = results_column(ctx, |push| {
                    for _ in 0..rows {
                        push(Val::Err(yy_formula::Error::Value));
                    }
                })
                .ok();
                finish(
                    i,
                    &mut done,
                    &mut finished,
                    &mut clock,
                    &mut waiters,
                    &mut queue,
                );
                continue;
            }
            let col = {
                let grid = BookGrid {
                    book,
                    ctx,
                    work: Some(Work {
                        results: &results,
                        formulas: &index,
                        shared: &shared_res,
                        spills: &spills,
                        done: &done,
                    }),
                    hidden: &hidden,
                    reads: Default::default(),
                    memo: Default::default(),
                    own: None,
                    hit: Default::default(),
                };
                let cx = yy_formula::Context {
                    grid: &grid,
                    sheet: si,
                    sys,
                    cache: Some(&cache),
                    offset: 0,
                    row: r,
                    col: c,
                    now,
                    scope: None,
                    depth: 0,
                };
                let col = results_column(ctx, |push| {
                    yy_formula::eval_rows(&node.expr, &cx, rows, &mut |i, v| {
                        push(fit(si, r + i, c, v, false))
                    })
                });
                reads.append(&mut grid.reads.borrow_mut());
                col
            };
            let mut wait = Vec::new();
            reads.iter().for_each(|x| unfinished(&done, x, &mut wait));
            if wait.contains(&i) {
                split.push((si, k, rows));
                continue;
            }
            if let Some(&j) = wait.first() {
                waiting = true;
                waiters[j].push(i);
                deps[i].extend(wait);
                continue;
            }
            shared_res[si][k] = col.ok();
            ref_lists[i].append(&mut reads);
            finish(
                i,
                &mut done,
                &mut finished,
                &mut clock,
                &mut waiters,
                &mut queue,
            );
            continue;
        }
        let mut hit = false;
        let v = {
            let grid = BookGrid {
                book,
                ctx,
                work: Some(Work {
                    results: &results,
                    formulas: &index,
                    shared: &shared_res,
                    spills: &spills,
                    done: &done,
                }),
                hidden: &hidden,
                reads: Default::default(),
                memo: Default::default(),
                own: (ref_lists[i].iter())
                    .any(|x| x.0 == si && x.1.contains(r, c))
                    .then_some((si, r, c)),
                hit: Default::default(),
            };
            if node.target.is_none() && contains_move(&node.expr) {
                // CBL.MOVE は式の全体でだけ使える（ほかの式の中では受け取り範囲に置けない）。
                // 受け取り範囲がないシートなら #REF!
                let no_sheet = matches!(
                    &*node.expr,
                    Expr::Call(yy_formula::Func::CblMove, args)
                        if matches!(args.get(1), Some(Expr::Ref(x)) if x.sheet.is_some()
                            && matches!(x.area.kind, yy_formula::AreaKind::Cell | yy_formula::AreaKind::Range))
                );
                let e = if no_sheet {
                    CellError::Ref
                } else {
                    CellError::Value
                };
                results[si].insert((c, r), Value::Error(e));
                finish(
                    i,
                    &mut done,
                    &mut finished,
                    &mut clock,
                    &mut waiters,
                    &mut queue,
                );
                continue;
            }
            if let Some(k) = &node.kept {
                k.to_val()
            } else {
                let v = yy_formula::eval(
                    &node.expr,
                    &yy_formula::Context {
                        grid: &grid,
                        sheet: si,
                        sys,
                        cache: Some(&cache),
                        offset: 0,
                        row: r,
                        col: c,
                        now,
                        scope: None,
                        depth: 0,
                    },
                );
                reads.append(&mut grid.reads.borrow_mut());
                hit = grid.hit.get();
                v
            }
        };
        // 自分を直接に読む式は循環
        if hit {
            results[si].insert((c, r), calc_err());
            finish(
                i,
                &mut done,
                &mut finished,
                &mut clock,
                &mut waiters,
                &mut queue,
            );
            continue;
        }
        if !reads.is_empty() {
            let mut wait = Vec::new();
            reads.iter().for_each(|x| unfinished(&done, x, &mut wait));
            // 自分を読む式は循環
            if !wait.contains(&i)
                && let Some(&j) = wait.first()
            {
                waiting = true;
                waiters[j].push(i);
                deps[i].extend(wait);
                continue;
            }
            if wait.contains(&i) && iterate.is_some() {
                waiting = true;
                deps[i].extend(wait);
                continue;
            }
            if wait.contains(&i) {
                results[si].insert((c, r), calc_err());
                finish(
                    i,
                    &mut done,
                    &mut finished,
                    &mut clock,
                    &mut waiters,
                    &mut queue,
                );
                continue;
            }
            ref_lists[i].append(&mut reads);
        }
        finish(
            i,
            &mut done,
            &mut finished,
            &mut clock,
            &mut waiters,
            &mut queue,
        );
        if let Some((ts, t)) = node.target {
            let Val::Array(a) = v else {
                results[si].insert((c, r), from_val(&v));
                continue;
            };
            // 受け取り範囲に値・式・共有式・ほかの結果があるか、式のセルが中にあれば #SPILL!
            let grid = BookGrid {
                book,
                ctx,
                work: Some(Work {
                    results: &results,
                    formulas: &index,
                    shared: &shared_res,
                    spills: &spills,
                    done: &done,
                }),
                hidden: &hidden,
                reads: Default::default(),
                memo: Default::default(),
                own: None,
                hit: Default::default(),
            };
            let blocked_at = (ts == si && t.contains(r, c))
                || (t.r0..=t.r1).any(|rr| {
                    (t.c0..=t.c1).any(|cc| {
                        index[ts].contains_key(&(cc, rr))
                            || results[ts].contains_key(&(cc, rr))
                            || book.sheets[ts].formulas.shared_at(rr, cc).is_some()
                            || !grid.base(ts, rr, cc).is_empty()
                    })
                });
            if blocked_at {
                results[si].insert((c, r), Value::Error(CellError::Spill));
                continue;
            }
            for dr in 0..a.rows {
                for dc in 0..a.cols {
                    let (rr, cc) = (t.r0 + dr as u64, t.c0 + dc as u32);
                    results[ts].insert(
                        (cc, rr),
                        from_val(&fit(ts, rr, cc, a.get(dr, dc).clone(), true)),
                    );
                }
            }
            hidden[ts].grow(&t);
            cache.forget();
            hidden[ts].forget();
            moves[si].insert((r, c), (ts, t));
            // 式のセル: 送れなかった値があれば（最初の）エラー、なければ置いた先
            let summary = match a.data.iter().find(|x| matches!(x, Val::Err(_))) {
                Some(e) => from_val(e),
                None => Value::text(&format!(
                    "CBL.MOVE → {}{}（{} 行）",
                    if ts == si {
                        String::new()
                    } else {
                        yy_formula::sheet_prefix(&book.sheets[ts].name)
                    },
                    yy_formula::area_text(&t),
                    t.rows()
                )),
            };
            results[si].insert((c, r), summary);
            continue;
        }
        match v {
            // シートの列に入らない大きさ
            Val::Array(a) if u64::from(c) + a.cols as u64 > u64::from(yy_formula::MAX_COL) + 1 => {
                results[si].insert((c, r), Value::Error(CellError::Spill));
            }
            Val::Array(a) if a.rows * a.cols > 1 => {
                // あふれる先に値・式・共有式・ほかのスピルがあれば #SPILL!
                let grid = BookGrid {
                    book,
                    ctx,
                    work: Some(Work {
                        results: &results,
                        formulas: &index,
                        shared: &shared_res,
                        spills: &spills,
                        done: &done,
                    }),
                    hidden: &hidden,
                    reads: Default::default(),
                    memo: Default::default(),
                    own: None,
                    hit: Default::default(),
                };
                let is_blocked = (0..a.rows).any(|dr| {
                    (0..a.cols).any(|dc| {
                        if dr == 0 && dc == 0 {
                            return false;
                        }
                        let (rr, cc) = (r + dr as u64, c + dc as u32);
                        index[si].contains_key(&(cc, rr))
                            || results[si].contains_key(&(cc, rr))
                            || book.sheets[si].formulas.shared_at(rr, cc).is_some()
                            || !grid.base(si, rr, cc).is_empty()
                    })
                });
                let size = (a.rows as u64, a.cols as u32);
                if is_blocked {
                    results[si].insert((c, r), Value::Error(CellError::Spill));
                    blocked[si].insert((r, c), size);
                } else {
                    for dr in 0..a.rows {
                        for dc in 0..a.cols {
                            let (rr, cc) = (r + dr as u64, c + dc as u32);
                            results[si].insert(
                                (cc, rr),
                                from_val(&fit(
                                    si,
                                    rr,
                                    cc,
                                    a.get(dr, dc).clone(),
                                    node.kept.is_some(),
                                )),
                            );
                        }
                    }
                    hidden[si].grow(&rect(r, c, size));
                    cache.forget();
                    hidden[si].forget();
                    spills[si].insert((r, c), size);
                }
            }
            v => {
                results[si].insert((c, r), from_val(&fit(si, r, c, v, node.kept.is_some())));
            }
        }
    }
    // 互いに待ったまま終わった共有式も、行ごとに見れば循環しないかもしれない
    for (i, node) in list.iter().enumerate() {
        if let Some((k, rows)) = node.shared
            && !done[i]
            && !split.contains(&(node.sheet, k, rows))
        {
            split.push((node.sheet, k, rows));
        }
    }
    if expand(book, &split) {
        return true;
    }
    // 待ったまま終わった式は循環
    for (i, node) in list.iter().enumerate() {
        if done[i] {
            continue;
        }
        match node.shared {
            Some((k, rows)) => {
                shared_res[node.sheet][k] = results_column(ctx, |push| {
                    for _ in 0..rows {
                        push(to_val(&calc_err()));
                    }
                })
                .ok();
            }
            None => {
                results[node.sheet].insert((node.col, node.row), calc_err());
            }
        }
    }
    // スピルした範囲が変わって、先に計算した式がその値を読んでいたら、もう一度計算する
    let changed: Vec<(usize, usize, yy_formula::Area)> = list
        .iter()
        .enumerate()
        .filter(|(j, node)| dirty[*j] && node.shared.is_none())
        .flat_map(|(j, node)| {
            let key = (node.row, node.col);
            let old = book.sheets[node.sheet].formulas.spills.get(&key);
            let new = spills[node.sheet].get(&key);
            let sizes = if old == new { [None; 2] } else { [old, new] };
            sizes
                .into_iter()
                .flatten()
                .map(move |&size| (j, node.sheet, rect(node.row, node.col, size)))
                .collect::<Vec<_>>()
        })
        .collect();
    let mut again = Vec::new();
    // 調べるだけで時間のかかる数なら、すべて計算し直す
    let every = changed.len().saturating_mul(n) > 50_000_000;
    if !every {
        for (j, sheet, a) in changed {
            let late = (0..n).any(|i| {
                i != j
                    && !(dirty[i] && done[i] && finished[i] > finished[j])
                    && ref_lists[i]
                        .iter()
                        .any(|(s, x)| *s == sheet && x.intersects(&a))
            });
            if late {
                again.push((sheet, a));
            }
        }
    }
    for (si, s) in book.sheets.iter_mut().enumerate() {
        s.formulas.results = Arc::new(std::mem::take(&mut results[si]));
        s.formulas.spills = Arc::new(std::mem::take(&mut spills[si]));
        s.formulas.blocked = Arc::new(std::mem::take(&mut blocked[si]));
        s.formulas.moves = Arc::new(std::mem::take(&mut moves[si]));
        if !s.formulas.shared.is_empty() {
            let res = std::mem::take(&mut shared_res[si]);
            for (sh, r) in Arc::make_mut(&mut s.formulas.shared).iter_mut().zip(res) {
                sh.results = r;
            }
        }
    }
    let more = every || !again.is_empty();
    if every {
        book.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
    }
    for (s, a) in again {
        book.sheets[s].formulas.touch(a.r0, a.c0, a.r1, a.c1);
    }
    more
}

/// 式の計算が済んだことを記録し、待っていた式を並べ直す。
fn finish(
    i: usize,
    done: &mut [bool],
    finished: &mut [usize],
    clock: &mut usize,
    waiters: &mut [Vec<usize>],
    queue: &mut std::collections::VecDeque<usize>,
) {
    done[i] = true;
    *clock += 1;
    finished[i] = *clock;
    queue.extend(std::mem::take(&mut waiters[i]));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::{Chunk, Data};
    use crate::column::{Column, Piece};
    use crate::sheet::{Document, Table};

    fn val(d: &Document, row: u64, col: u32) -> Value {
        d.book.sheets[0].get(&d.ctx, row, col).unwrap()
    }

    fn put(d: &mut Document, row: u64, col: u32, v: Value) {
        d.edit(|b, ctx| b.sheets[0].set(ctx, row, col, v)).unwrap();
    }

    fn formula(d: &mut Document, row: u64, col: u32, f: &str) {
        d.edit(|b, ctx| {
            b.sheets[0]
                .set_formula(ctx, row, col, f)
                .map_err(std::io::Error::other)
        })
        .unwrap();
    }

    #[test]
    fn recalculates_in_dependency_order() {
        let ctx = Context::for_tests();
        let mut d = Document::with_book(ctx, Workbook::default());
        put(&mut d, 0, 0, 2.0.into());
        put(&mut d, 1, 0, 3.0.into());
        // C1 が先に入っても B1 のあとに計算する
        formula(&mut d, 0, 2, "=b1*2");
        formula(&mut d, 0, 1, "=A1*A2+1");
        assert_eq!(val(&d, 0, 1), 7.0.into());
        assert_eq!(val(&d, 0, 2), 14.0.into());
        assert_eq!(&*d.book.sheets[0].formula_at(0, 2).unwrap().text, "=B1*2");
        put(&mut d, 0, 0, 3.0.into());
        assert_eq!(val(&d, 0, 2), 20.0.into());
        // 値で上書きすれば式は消える
        put(&mut d, 0, 1, 1.0.into());
        assert!(d.book.sheets[0].formula_at(0, 1).is_none());
        assert_eq!(val(&d, 0, 2), 2.0.into());
        // Undo で式に戻る
        assert!(d.undo());
        assert_eq!(val(&d, 0, 2), 20.0.into());
        // 循環（自分を読む式も）
        formula(&mut d, 3, 4, "=E4+1");
        formula(&mut d, 4, 4, "=SUM(E1:E9)");
        formula(&mut d, 5, 4, "=ROW(E6)");
        assert_eq!(val(&d, 3, 4), Value::Error(CellError::Calc));
        assert_eq!(val(&d, 4, 4), Value::Error(CellError::Calc));
        assert_eq!(val(&d, 5, 4), 6.0.into());
        formula(&mut d, 5, 0, "=A7+1");
        formula(&mut d, 6, 0, "=A6");
        assert_eq!(val(&d, 5, 0), Value::Error(CellError::Calc));
    }

    fn name(n: &str, f: &str) -> Name {
        Name {
            name: n.into(),
            formula: Formula::parse_kept(f),
            hidden: false,
        }
    }

    #[test]
    fn defined_names_drive_recalculation() {
        let mut d = Document::with_book(Context::for_tests(), Workbook::default());
        d.edit(|b, _| {
            b.names = Arc::new(vec![
                name("税率", "=Sheet1!$A$1"),
                name("一覧", "=Sheet1!$A$1:$A$3"),
                name("相対", "=Sheet1!A1"),
            ]);
            b.sheets[0].names = Arc::new(vec![name("税率", "=Sheet1!$A$2")]);
            Ok(())
        })
        .unwrap();
        put(&mut d, 0, 0, 1.0.into());
        put(&mut d, 1, 0, 2.0.into());
        formula(&mut d, 0, 1, "=税率*10");
        formula(&mut d, 1, 1, "=SUM(一覧)");
        formula(&mut d, 2, 1, "=相対");
        // シートの名前が優先
        assert_eq!(val(&d, 0, 1), 20.0.into());
        assert_eq!(val(&d, 1, 1), 3.0.into());
        assert_eq!(val(&d, 2, 1), Value::Error(CellError::Name));
        put(&mut d, 1, 0, 5.0.into());
        assert_eq!(val(&d, 0, 1), 50.0.into());
        assert_eq!(val(&d, 1, 1), 6.0.into());
        // 行の挿入で名前の範囲も動く
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::InsertRows(0, 1)))
            .unwrap();
        assert_eq!(&*d.book.names[1].formula.text, "=Sheet1!$A$2:$A$4");
        assert_eq!(val(&d, 2, 1), 6.0.into());
    }

    #[test]
    fn waits_for_cells_found_while_calculating() {
        let mut d = Document::with_book(Context::for_tests(), Workbook::default());
        put(&mut d, 0, 0, 1.0.into());
        // 先に計算される位置の式が、後の式を読む
        formula(&mut d, 0, 1, "=INDIRECT(\"D5\")*2");
        formula(&mut d, 1, 1, "=B1+1");
        formula(&mut d, 4, 3, "=OFFSET(E5,0,0)+1");
        formula(&mut d, 4, 4, "=A1*10");
        assert_eq!(val(&d, 0, 1), 22.0.into());
        assert_eq!(val(&d, 1, 1), 23.0.into());
        put(&mut d, 0, 0, 2.0.into());
        assert_eq!(val(&d, 4, 3), 21.0.into());
        assert_eq!(val(&d, 0, 1), 42.0.into());
        assert_eq!(val(&d, 1, 1), 43.0.into());
        // 合計の式の上までの合計（自分を基準にしても循環ではない）
        formula(&mut d, 5, 0, "=SUM(A1:OFFSET(A6,-1,0))");
        assert_eq!(val(&d, 5, 0), 2.0.into());
        // 範囲の途中のセルが変わっても計算し直す
        formula(&mut d, 6, 5, "=SUM(G1:IF(TRUE,G3))");
        put(&mut d, 1, 6, 4.0.into());
        assert_eq!(val(&d, 6, 5), 4.0.into());
        // 循環
        formula(&mut d, 9, 0, "=INDIRECT(\"A11\")");
        formula(&mut d, 10, 0, "=INDIRECT(\"A10\")");
        assert_eq!(val(&d, 9, 0), Value::Error(CellError::Calc));
        formula(&mut d, 12, 0, "=INDIRECT(\"A13\")");
        assert_eq!(val(&d, 12, 0), Value::Error(CellError::Calc));
        // すべてを計算し直しても同じ
        d.edit(|b, _| {
            b.sheets[0].formulas.touch_all();
            Ok(())
        })
        .unwrap();
        assert_eq!(val(&d, 1, 1), 43.0.into());
        assert_eq!(val(&d, 5, 0), 2.0.into());
    }

    #[test]
    fn iterates_circular_formulas() {
        let mut d = Document::with_book(Context::for_tests(), Workbook::default());
        let on = |count, change| {
            Some(Iterate {
                on: true,
                count,
                change,
            })
        };
        formula(&mut d, 0, 0, "=A1+1");
        formula(&mut d, 0, 1, "=A1*10");
        assert_eq!(val(&d, 0, 0), Value::Error(CellError::Calc));
        d.edit(|b, _| {
            b.iterate = on(10, 0.001);
            Ok(())
        })
        .unwrap();
        // 循環する式は、関わらない編集でも進む（Excel と同じ）
        assert_eq!(val(&d, 0, 0), 10.0.into());
        assert_eq!(val(&d, 0, 1), 100.0.into());
        put(&mut d, 0, 9, 5.0.into());
        assert_eq!(val(&d, 0, 1), 200.0.into());
        assert!(d.undo());
        assert_eq!(val(&d, 0, 0), 10.0.into());
        // 収束する循環と、その後ろの式（循環より上にある）
        let mut d = Document::with_book(Context::for_tests(), Workbook::default());
        d.book.iterate = on(100, 0.001);
        put(&mut d, 0, 4, 100.0.into());
        formula(&mut d, 0, 0, "=E2+E3");
        formula(&mut d, 1, 4, "=E1-E3");
        formula(&mut d, 2, 4, "=E2*0.1");
        let near = |d: &Document, r, c, x: f64| match val(d, r, c) {
            Value::Number(n) => assert!((n - x).abs() < 0.01, "{n} {x}"),
            v => panic!("{v:?}"),
        };
        near(&d, 1, 4, 90.909);
        near(&d, 0, 0, 100.0);
        put(&mut d, 0, 4, 50.0.into());
        near(&d, 0, 0, 50.0);
        // 計算して初めて分かる循環・エラー・範囲の式
        formula(&mut d, 4, 0, "=INDIRECT(\"B5\")*0.5+1");
        formula(&mut d, 4, 1, "=A5");
        formula(&mut d, 4, 2, "=B5+1");
        near(&d, 4, 2, 3.0);
        formula(&mut d, 6, 0, "=SEQUENCE(2)+A7");
        assert_eq!(val(&d, 6, 0), Value::Error(CellError::Calc));
        // 下へコピーした式の列どうしの循環
        d.edit(|b, ctx| {
            for r in 10..60 {
                let s = &mut b.sheets[0];
                s.set_formula(ctx, r, 0, &format!("=B{}*0.5+1", r + 1))
                    .unwrap();
                s.set_formula(ctx, r, 1, &format!("=A{}", r + 1)).unwrap();
            }
            Ok(())
        })
        .unwrap();
        for r in 10..60 {
            near(&d, r, 1, 2.0);
        }
    }

    #[test]
    fn lookups_and_running_sums_over_formulas() {
        let mut d = Document::with_book(Context::for_tests(), Workbook::default());
        let n = 300u64;
        d.edit(|b, ctx| {
            let s = &mut b.sheets[0];
            for r in 0..n {
                let k = r + 1;
                s.set(ctx, r, 0, Value::Number(k as f64))?;
                // 式の列（下の行から計算しても、引く前にそろう）
                for (c, f) in [
                    (1, format!("A{k}*2")),
                    (2, format!("SUM($B$1:B{k})")),
                    (3, format!("MATCH({},$B$1:$B${n},0)", 2 * (n - r))),
                    (4, format!("SUMIFS($A$1:$A${n},$B$1:$B${n},B{k})")),
                ] {
                    s.set_formula(ctx, r, c, &f).unwrap();
                }
            }
            Ok(())
        })
        .unwrap();
        let num = |x: u64| Value::Number(x as f64);
        let check = |d: &Document, r: u64| {
            assert_eq!(val(d, r, 2), num((r + 1) * (r + 2)));
            assert_eq!(val(d, r, 3), num(n - r));
            assert_eq!(val(d, r, 4), num(r + 1));
        };
        (0..n).for_each(|r| check(&d, r));
        // 引く先が変わると、索引も作り直す
        put(&mut d, 9, 0, 1000.0.into());
        assert_eq!(val(&d, n - 10, 3), Value::Error(CellError::NA));
        assert_eq!(val(&d, 9, 4), 1000.0.into());
        assert_eq!(val(&d, n - 1, 2), num(n * (n + 1) - 20 + 2000));
        assert!(d.undo());
        (0..n).for_each(|r| check(&d, r));
    }

    #[test]
    fn touched_cells_are_joined() {
        let mut f = Formulas::default();
        for r in 5..100 {
            for c in 2..6 {
                f.touch(r, c, r, c);
            }
        }
        let list = |f: &Formulas| -> Vec<_> {
            let rects = f.touched.rects.iter();
            rects.map(|a| (a.r0, a.c0, a.r1, a.c1)).collect()
        };
        assert_eq!(list(&f), [(5, 2, 99, 5)]);
        f.touch(50, 3, 50, 3);
        f.touch(200, 0, 200, 0);
        assert_eq!(list(&f), [(5, 2, 99, 5), (200, 0, 200, 0)]);
    }

    #[test]
    fn empty_references_are_zero() {
        let mut d = Document::with_book(Context::for_tests(), Workbook::default());
        put(&mut d, 0, 0, 1.0.into());
        formula(&mut d, 0, 2, "=A9");
        formula(&mut d, 0, 3, "=A1:A2");
        formula(&mut d, 5, 2, "=C1&\"/\"&A9&\"/\"&ISBLANK(C1)");
        assert_eq!(val(&d, 0, 2), 0.0.into());
        assert_eq!(val(&d, 1, 3), 0.0.into());
        assert_eq!(val(&d, 5, 2), "0//FALSE".into());
    }

    #[test]
    fn spilled_ranges_reach_their_readers() {
        let mut d = Document::with_book(Context::for_tests(), Workbook::default());
        put(&mut d, 0, 0, 2.0.into());
        formula(&mut d, 0, 1, "=SEQUENCE(A1)");
        formula(&mut d, 0, 2, "=SUM(B1#)");
        formula(&mut d, 0, 3, "=B4*10");
        assert_eq!(val(&d, 0, 2), 3.0.into());
        assert_eq!(val(&d, 0, 3), 0.0.into());
        // スピルが広がると、広がった先を読む式も変わる
        put(&mut d, 0, 0, 5.0.into());
        assert_eq!(val(&d, 0, 2), 15.0.into());
        assert_eq!(val(&d, 0, 3), 40.0.into());
        put(&mut d, 0, 0, 3.0.into());
        assert_eq!(val(&d, 0, 2), 6.0.into());
        assert_eq!(val(&d, 0, 3), 0.0.into());
        // シートに入らない列の数
        formula(&mut d, 20, 0, "=SEQUENCE(1,16385)");
        assert_eq!(val(&d, 20, 0), Value::Error(CellError::Spill));
    }

    #[test]
    fn lambdas_in_names_recurse() {
        let mut d = Document::with_book(Context::for_tests(), Workbook::default());
        d.edit(|b, _| {
            b.names = Arc::new(vec![
                name("deep", "=LAMBDA(n,IF(n<1,Sheet1!$A$1,1+deep(n-1)))"),
                name("二倍", "=LAMBDA(x,x*倍率)"),
                name("倍率", "=Sheet1!$A$2"),
                name("動く", "=OFFSET(Sheet1!$A$1,0,0,COUNT(Sheet1!$A:$A),1)"),
            ]);
            Ok(())
        })
        .unwrap();
        put(&mut d, 0, 0, 5.0.into());
        put(&mut d, 1, 0, 2.0.into());
        formula(&mut d, 0, 1, "=deep(3000)");
        formula(&mut d, 1, 1, "=二倍(4)");
        formula(&mut d, 2, 1, "=SUM(動く)");
        assert_eq!(val(&d, 0, 1), 3005.0.into());
        assert_eq!(val(&d, 1, 1), 8.0.into());
        assert_eq!(val(&d, 2, 1), 7.0.into());
        // 名前の中の名前・参照が変わっても計算し直す
        put(&mut d, 1, 0, 3.0.into());
        put(&mut d, 0, 0, 6.0.into());
        put(&mut d, 2, 0, 1.0.into());
        assert_eq!(val(&d, 0, 1), 3006.0.into());
        assert_eq!(val(&d, 1, 1), 12.0.into());
        assert_eq!(val(&d, 2, 1), 10.0.into());
        // 名前が名前を呼び続けても止まる
        d.edit(|b, _| {
            Arc::make_mut(&mut b.names).push(name("環", "=環+1"));
            Ok(())
        })
        .unwrap();
        formula(&mut d, 3, 1, "=環");
        assert_eq!(val(&d, 3, 1), Value::Error(CellError::Num));
    }

    #[test]
    fn subtotal_skips_filtered_rows() {
        let ctx = Context::for_tests();
        let values: Vec<Value> = (0..200).map(|i| Value::Number(f64::from(i))).collect();
        let mut book = Workbook::default();
        book.sheets[0].table = Table {
            columns: Arc::new(vec![col(&ctx, "値", &values)]),
            rows: 200,
            header: true,
        };
        let mut d = Document::with_book(ctx, book);
        formula(&mut d, 0, 2, "=SUBTOTAL(9,A:A)");
        formula(&mut d, 1, 2, "=AGGREGATE(9,5,A:A)");
        formula(&mut d, 2, 2, "=AGGREGATE(9,4,A:A)");
        formula(&mut d, 3, 2, "=SUM(C1:C2)");
        assert_eq!(val(&d, 0, 2), 19900.0.into());
        let view = crate::View {
            filters: vec![crate::query::ColFilter {
                col: 0,
                cond: crate::query::Cond::Blank,
            }],
            rows: Some(Arc::new(vec![1, 70, 199])),
            ..Default::default()
        };
        d.set_view(0, view);
        let at = |d: &Document, r| d.book.sheets[0].formulas.result(r, 2).cloned().unwrap();
        assert_eq!(at(&d, 0), 270.0.into());
        assert_eq!(at(&d, 1), 270.0.into());
        assert_eq!(at(&d, 2), 19900.0.into());
        assert_eq!(at(&d, 3), 540.0.into());
        d.set_view(0, Default::default());
        assert_eq!(at(&d, 0), 19900.0.into());
    }

    #[test]
    fn keeps_values_of_unsupported_formulas() {
        let mut d = Document::with_book(Context::for_tests(), Workbook::default());
        put(&mut d, 0, 0, 1.0.into());
        d.edit(|b, _| {
            let f = &mut b.sheets[0].formulas;
            let cells = Arc::make_mut(&mut f.cells);
            let mut one = Formula::parse_kept("=FOO(A1,0,0)*7");
            one.kept = Some(Arc::new(Kept::one(42.0.into())));
            cells.insert((0, 1), one);
            let mut two = Formula::parse_kept("=表1[#All]");
            two.kept = Some(Arc::new(Kept {
                rows: 2,
                cols: 1,
                values: vec!["a".into(), "b".into()],
                array: true,
            }));
            cells.insert((0, 3), two);
            Ok(())
        })
        .unwrap();
        formula(&mut d, 0, 2, "=B1+1");
        assert_eq!(val(&d, 0, 1), 42.0.into());
        assert_eq!(val(&d, 0, 2), 43.0.into());
        assert_eq!(val(&d, 1, 3), "b".into());
        // 参照するセルを変えても、保存されていた値のまま
        put(&mut d, 0, 0, 9.0.into());
        assert_eq!(val(&d, 0, 1), 42.0.into());
        // 行を挿入すると参照は動き、値は残る
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::InsertRows(0, 1)))
            .unwrap();
        assert_eq!(
            &*d.book.sheets[0].formula_at(1, 1).unwrap().text,
            "=FOO(A2,0,0)*7"
        );
        assert_eq!(val(&d, 1, 1), 42.0.into());
        assert_eq!(val(&d, 2, 3), "b".into());
        // 入力し直せば、ふつうの（未対応の）式になる
        formula(&mut d, 1, 1, "=FOO(A2,0,0)");
        assert_eq!(val(&d, 1, 1), Value::Error(CellError::Name));
    }

    #[test]
    fn volatile_formulas_follow_the_clock() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static DAY: AtomicU32 = AtomicU32::new(7);
        let ctx = Context::for_tests();
        ctx.set_clock(|| yy_numfmt::DateTime {
            year: 2026,
            month: 10,
            day: DAY.load(Ordering::SeqCst),
            ..Default::default()
        });
        let mut d = Document::with_book(ctx, Workbook::default());
        formula(&mut d, 0, 0, "=TODAY()");
        formula(&mut d, 0, 1, "=A1+1");
        assert_eq!(val(&d, 0, 1), 46303.0.into());
        DAY.store(8, Ordering::SeqCst);
        put(&mut d, 5, 5, 1.0.into());
        assert_eq!(val(&d, 0, 1), 46304.0.into());
    }

    #[test]
    fn functions_that_look_at_the_book() {
        let ctx = Context::for_tests();
        let mut d = Document::with_book(ctx, Workbook::default());
        d.path = Some("C:\\data\\売上.xlsx".into());
        let sheet = d.book.sheets[0].name.clone();
        // 自分のセルを指しても循環しない
        formula(&mut d, 0, 0, "=ROW(A1)+COLUMNS(A1:C1)+SHEET(A1)");
        assert_eq!(val(&d, 0, 0), 5.0.into());
        formula(&mut d, 0, 1, "=FORMULATEXT(A1)");
        formula(&mut d, 0, 2, "=ISFORMULA(A1)");
        formula(&mut d, 0, 3, "=SHEETS()");
        formula(&mut d, 0, 4, "=CELL(\"filename\",A1)");
        formula(&mut d, 0, 5, "=CELL(\"width\",H1)");
        assert_eq!(val(&d, 0, 1), "=ROW(A1)+COLUMNS(A1:C1)+SHEET(A1)".into());
        assert_eq!(val(&d, 0, 2), Value::Bool(true));
        assert_eq!(val(&d, 0, 3), 1.0.into());
        let file = format!("C:\\data\\[売上.xlsx]{sheet}");
        assert_eq!(val(&d, 0, 4), file.as_str().into());
        // 参照先の式・シートの数・列の幅が変われば付いてくる
        put(&mut d, 0, 0, 1.0.into());
        assert_eq!(val(&d, 0, 1), Value::Error(CellError::NA));
        assert_eq!(val(&d, 0, 2), Value::Bool(false));
        d.edit(|b, _| {
            b.sheets.push(crate::Sheet::new("Second"));
            Arc::make_mut(&mut b.sheets[0].col_widths).insert(7, 20.0);
            Ok(())
        })
        .unwrap();
        assert_eq!(val(&d, 0, 3), 2.0.into());
        assert_eq!(val(&d, 0, 5), 20.0.into());
        // 外部への接続が要る関数は、入力しても接続せずにエラーになる
        formula(&mut d, 1, 0, "=WEBSERVICE(\"http://example.invalid/\")");
        assert_eq!(val(&d, 1, 0), Value::Error(CellError::Value));
    }

    #[test]
    fn mutually_dependent_columns_are_split() {
        // B = 前の行の C + A、C = B * 1（列どうしは互いに参照するが、行ごとには循環しない）
        let ctx = Context::for_tests();
        let mut b = Workbook::default();
        for r in 0..100 {
            b.sheets[0].set(&ctx, r, 0, 1.0.into()).unwrap();
        }
        let f = &mut b.sheets[0].formulas;
        for (col, text) in [(1, "=C1+A2"), (2, "=B2")] {
            f.add_shared(Shared {
                col,
                r0: 1,
                r1: 99,
                formula: Formula::parse(text).unwrap(),
                results: None,
            });
        }
        // 循環の後ろの共有式は分けない
        f.add_shared(Shared {
            col: 3,
            r0: 1,
            r1: 99,
            formula: Formula::parse("=C2*2").unwrap(),
            results: None,
        });
        recalc(&mut b, &ctx);
        assert_eq!(b.sheets[0].get(&ctx, 99, 2).unwrap(), 99.0.into());
        assert_eq!(b.sheets[0].get(&ctx, 99, 3).unwrap(), 198.0.into());
        assert_eq!(b.sheets[0].formulas.shared.len(), 1);
        assert_eq!(b.sheets[0].formulas.cells.len(), 198);
    }

    #[test]
    fn subtotals_skip_nested_subtotals() {
        let mut d = Document::with_book(Context::for_tests(), Workbook::default());
        for r in 0..3 {
            put(&mut d, r, 0, 10.0.into());
        }
        formula(&mut d, 3, 0, "=SUBTOTAL(9,A1:A3)");
        formula(&mut d, 4, 0, "=SUBTOTAL(9,A1:A4)");
        assert_eq!(val(&d, 4, 0), 30.0.into());
    }

    #[test]
    fn spills_and_blocks() {
        let ctx = Context::for_tests();
        let mut d = Document::with_book(ctx, Workbook::default());
        formula(&mut d, 0, 3, "=TEXTSPLIT(\"a,b,c\",\",\")");
        assert_eq!(val(&d, 0, 3), "a".into());
        assert_eq!(val(&d, 0, 5), "c".into());
        assert_eq!(d.book.sheets[0].extent(), (1, 6));
        // スピルした先を参照する式
        formula(&mut d, 1, 0, "=F1&\"!\"");
        assert_eq!(val(&d, 1, 0), "c!".into());
        // あふれる先に値があれば #SPILL!
        put(&mut d, 0, 4, 1.0.into());
        assert_eq!(val(&d, 0, 3), Value::Error(CellError::Spill));
        assert_eq!(val(&d, 0, 5), Value::Empty);
        assert_eq!(val(&d, 1, 0), "!".into());
    }

    #[test]
    fn references_follow_row_and_col_edits() {
        let ctx = Context::for_tests();
        let mut d = Document::with_book(ctx, Workbook::default());
        put(&mut d, 0, 0, 5.0.into());
        formula(&mut d, 2, 1, "=A1*2");
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::InsertRows(0, 2)))
            .unwrap();
        let f = d.book.sheets[0].formula_at(4, 1).unwrap();
        assert_eq!(&*f.text, "=A3*2");
        assert_eq!(val(&d, 4, 1), 10.0.into());
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::DeleteRows(2, 1)))
            .unwrap();
        assert_eq!(val(&d, 3, 1), Value::Error(CellError::Ref));
    }

    fn col(ctx: &Context, name: &str, vals: &[Value]) -> Column {
        let ch = Chunk::create(ctx, Data::from_values(vals.iter().map(CellRef::of))).unwrap();
        Column::from_pieces(
            name,
            vec![Piece {
                len: ch.rows,
                chunk: ch,
                start: 0,
            }],
        )
    }

    #[test]
    fn table_columns_and_files() {
        let ctx = Context::for_tests();
        let mut book = Workbook::default();
        let s = &mut book.sheets[0];
        s.table = Table {
            columns: Arc::new(vec![
                col(&ctx, "地域", &["東京".into(), "大阪".into(), "東京".into()]),
                col(&ctx, "売上", &[100.0.into(), 200.0.into(), 50.0.into()]),
            ]),
            rows: 3,
            header: true,
        };
        let mut d = Document::with_book(ctx.clone(), book);
        formula(&mut d, 0, 3, "=SUMIFS(B:B,A:A,\"東京\")");
        formula(&mut d, 1, 3, "=XLOOKUP(\"大阪\",A:A,B:B)");
        formula(&mut d, 2, 3, "=COUNTIFS(A2:A4,\"東京\",B2:B4,\">60\")");
        assert_eq!(val(&d, 0, 3), 150.0.into());
        assert_eq!(val(&d, 1, 3), 200.0.into());
        assert_eq!(val(&d, 2, 3), 1.0.into());
        // 表のセルを直せば計算し直す
        put(&mut d, 2, 1, 250.0.into());
        assert_eq!(val(&d, 1, 3), 250.0.into());
        // 保存して開けば式と結果が戻る
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.yys");
        crate::yys::save(&mut d, &path, &mut |_, _| true).unwrap();
        let d2 = crate::yys::open(ctx.clone(), &path).unwrap();
        assert_eq!(val(&d2, 0, 3), 150.0.into());
        assert_eq!(
            &*d2.book.sheets[0].formula_at(1, 3).unwrap().text,
            "=XLOOKUP(\"大阪\",A:A,B:B)"
        );
    }
}

#[cfg(test)]
mod incremental_tests {
    use super::*;
    use crate::sheet::Document;

    /// 計算の回数を数える代わりに、結果の Arc が変わったかで計算し直したかを見る。
    #[test]
    fn recalculates_only_affected_formulas() {
        let ctx = Context::for_tests();
        let mut d = Document::with_book(ctx, Workbook::default());
        let set = |d: &mut Document, r: u64, c: u32, v: Value| {
            d.edit(|b, ctx| b.sheets[0].set(ctx, r, c, v)).unwrap();
        };
        let formula = |d: &mut Document, r: u64, c: u32, f: &str| {
            d.edit(|b, ctx| {
                b.sheets[0]
                    .set_formula(ctx, r, c, f)
                    .map_err(std::io::Error::other)
            })
            .unwrap();
        };
        set(&mut d, 0, 0, 1.0.into());
        set(&mut d, 0, 1, 10.0.into());
        formula(&mut d, 1, 0, "=A1*2");
        formula(&mut d, 1, 1, "=B1*2");
        formula(&mut d, 2, 0, "=A2+B2");
        let get = |d: &Document, r, c| d.book.sheets[0].get(&d.ctx, r, c).unwrap();
        assert_eq!(get(&d, 2, 0), 22.0.into());
        // 関係のないセルを変えても結果は変わらない（計算もしない）
        let before = d.book.sheets[0].formulas.results.clone();
        set(&mut d, 9, 9, 5.0.into());
        assert!(Arc::ptr_eq(&before, &d.book.sheets[0].formulas.results));
        // A1 を変えると A2 と A3 だけ（B2 はそのまま）
        set(&mut d, 0, 0, 4.0.into());
        assert_eq!(get(&d, 1, 0), 8.0.into());
        assert_eq!(get(&d, 2, 0), 28.0.into());
        assert_eq!(get(&d, 1, 1), 20.0.into());
        // スピルを止めていた値を消すとスピルする
        formula(&mut d, 5, 0, "=TEXTSPLIT(\"x,y\",\",\")");
        set(&mut d, 5, 1, 1.0.into());
        assert_eq!(get(&d, 5, 0), Value::Error(CellError::Spill));
        set(&mut d, 5, 1, Value::Empty);
        assert_eq!(get(&d, 5, 1), "y".into());
        // 式を消すと結果も消え、参照していた式は計算し直す
        formula(&mut d, 6, 0, "=B6&\"!\"");
        assert_eq!(get(&d, 6, 0), "y!".into());
        set(&mut d, 5, 0, Value::Empty);
        assert_eq!(get(&d, 5, 1), Value::Empty);
        assert_eq!(get(&d, 6, 0), "!".into());
    }
}

#[cfg(test)]
mod deferred_tests {
    use super::*;
    use crate::sheet::Document;

    #[test]
    fn deferred_recalc_is_handed_to_the_caller() {
        let ctx = Context::for_tests();
        let mut d = Document::with_book(ctx.clone(), Workbook::default());
        d.defer_recalc = true;
        // 式がなければ任せるものもない
        d.edit(|b, ctx| b.sheets[0].set(ctx, 0, 0, 2.0.into()))
            .unwrap();
        assert!(d.take_recalc().is_none());
        d.edit(|b, ctx| {
            b.sheets[0]
                .set_formula(ctx, 0, 1, "=A1*3")
                .map_err(std::io::Error::other)
        })
        .unwrap();
        assert_eq!(d.book.sheets[0].get(&ctx, 0, 1).unwrap(), Value::Empty);
        let mut book = d.take_recalc().unwrap();
        assert!(d.take_recalc().is_none());
        recalc(&mut book, &ctx);
        d.put_recalc(book);
        assert_eq!(d.book.sheets[0].get(&ctx, 0, 1).unwrap(), 6.0.into());
        // Undo で計算済みの前の状態に戻る
        assert!(d.undo());
        assert!(d.book.sheets[0].formula_at(0, 1).is_none());
    }
}

#[cfg(test)]
mod shared_tests {
    use super::*;
    use crate::chunk::{Chunk, Data};
    use crate::column::{Column, Piece};
    use crate::sheet::{Document, Table};

    fn get(d: &Document, r: u64, c: u32) -> Value {
        d.book.sheets[0].get(&d.ctx, r, c).unwrap()
    }

    fn text(d: &Document, r: u64, c: u32) -> String {
        d.book.sheets[0]
            .formula_at(r, c)
            .map(|f| f.text.to_string())
            .unwrap_or_default()
    }

    #[test]
    fn fill_down_makes_shared_formulas() {
        let ctx = Context::for_tests();
        let mut d = Document::with_book(ctx, Workbook::default());
        d.edit(|b, ctx| {
            for r in 0..100 {
                b.sheets[0].set(ctx, r, 0, Value::Number(r as f64))?;
            }
            b.sheets[0]
                .set_formula(ctx, 0, 1, "=A1*2")
                .map_err(std::io::Error::other)
        })
        .unwrap();
        d.edit(|b, ctx| {
            b.sheets[0]
                .fill_down(ctx, 0, 99, 1, 1)
                .map_err(std::io::Error::other)
        })
        .unwrap();
        let s = &d.book.sheets[0];
        assert_eq!(s.formulas.shared.len(), 1);
        assert!(s.formulas.cells.is_empty());
        assert_eq!(get(&d, 50, 1), 100.0.into());
        assert_eq!(text(&d, 50, 1), "=A51*2");
        // 参照する式（共有式に依存）
        d.edit(|b, ctx| {
            b.sheets[0]
                .set_formula(ctx, 0, 2, "=SUMIFS(B1:B100,A1:A100,\">=98\")")
                .map_err(std::io::Error::other)
        })
        .unwrap();
        assert_eq!(get(&d, 0, 2), 394.0.into());
        // 元の値を直すと、その行と依存する式が変わる
        d.edit(|b, ctx| b.sheets[0].set(ctx, 99, 0, 1000.0.into()))
            .unwrap();
        assert_eq!(get(&d, 99, 1), 2000.0.into());
        assert_eq!(get(&d, 0, 2), 2196.0.into());
        // 範囲の中に値を入れると分かれる
        d.edit(|b, ctx| b.sheets[0].set(ctx, 20, 1, "x".into()))
            .unwrap();
        assert_eq!(d.book.sheets[0].formulas.shared.len(), 2);
        assert_eq!(get(&d, 20, 1), "x".into());
        assert_eq!(text(&d, 21, 1), "=A22*2");
        assert_eq!(get(&d, 21, 1), 42.0.into());
        assert_eq!(get(&d, 19, 1), 38.0.into());
        // 行の挿入: 挿入した行は空、下の行は式がずれる
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::InsertRows(30, 2)))
            .unwrap();
        assert_eq!(get(&d, 30, 1), Value::Empty);
        assert_eq!(text(&d, 32, 1), "=A33*2");
        assert_eq!(get(&d, 32, 1), 60.0.into());
        assert_eq!(text(&d, 0, 2), "=SUMIFS(B1:B102,A1:A102,\">=98\")");
        // 保存して開いても同じ
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.yys");
        crate::yys::save(&mut d, &path, &mut |_, _| true).unwrap();
        let d2 = crate::yys::open(d.ctx.clone(), &path).unwrap();
        assert_eq!(d2.book.sheets[0].formulas.shared.len(), 3);
        assert_eq!(get(&d2, 32, 1), 60.0.into());
        assert_eq!(get(&d2, 0, 2), get(&d, 0, 2));
        // Undo で 1 つの共有式に戻る
        assert!(d.undo());
        assert!(d.undo());
        assert_eq!(d.book.sheets[0].formulas.shared.len(), 1);
    }

    #[test]
    fn row_function_follows_the_cell() {
        let ctx = Context::for_tests();
        let mut d = Document::with_book(ctx, Workbook::default());
        d.edit(|b, ctx| {
            let s = &mut b.sheets[0];
            s.set_formula(ctx, 4, 0, "=ROW()")
                .map_err(std::io::Error::other)?;
            s.set_formula(ctx, 0, 1, "=ROW()*10+ROW(A2)")
                .map_err(std::io::Error::other)?;
            s.set_formula(ctx, 0, 2, "=IFS(MOD(ROW(),2)=0,\"偶\",TRUE,\"奇\")")
                .map_err(std::io::Error::other)
        })
        .unwrap();
        d.edit(|b, ctx| {
            b.sheets[0]
                .fill_down(ctx, 0, 49, 1, 2)
                .map_err(std::io::Error::other)
        })
        .unwrap();
        assert!(!d.book.sheets[0].formulas.shared.is_empty());
        assert_eq!(get(&d, 4, 0), 5.0.into());
        assert_eq!(get(&d, 0, 1), 12.0.into());
        assert_eq!(get(&d, 20, 1), 232.0.into());
        assert_eq!(get(&d, 20, 2), "奇".into());
        assert_eq!(get(&d, 21, 2), "偶".into());
        // 上に行を挿入すると、式のある行が変わる（参照のない式も計算し直す）
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::InsertRows(0, 3)))
            .unwrap();
        assert_eq!(get(&d, 7, 0), 8.0.into());
        assert_eq!(get(&d, 23, 1), 265.0.into());
        assert_eq!(get(&d, 23, 2), "偶".into());
    }

    #[test]
    fn self_referencing_fill_stays_individual() {
        let ctx = Context::for_tests();
        let mut d = Document::with_book(ctx, Workbook::default());
        d.edit(|b, ctx| {
            b.sheets[0].set(ctx, 0, 0, 1.0.into())?;
            b.sheets[0]
                .set_formula(ctx, 1, 0, "=A1+1")
                .map_err(std::io::Error::other)?;
            b.sheets[0]
                .fill_down(ctx, 1, 49, 0, 0)
                .map_err(std::io::Error::other)
        })
        .unwrap();
        assert!(d.book.sheets[0].formulas.shared.is_empty());
        assert_eq!(get(&d, 49, 0), 50.0.into());
    }

    #[test]
    fn shared_formulas_over_table_columns() {
        let ctx = Context::for_tests();
        let n = 200_000usize;
        let vals: Vec<Value> = (0..n).map(|i| Value::Number(i as f64)).collect();
        let mut pieces = Vec::new();
        for part in vals.chunks(65_536) {
            let ch = Chunk::create(&ctx, Data::from_values(part.iter().map(CellRef::of))).unwrap();
            pieces.push(Piece {
                len: ch.rows,
                chunk: ch,
                start: 0,
            });
        }
        let mut book = Workbook::default();
        book.sheets[0].table = Table {
            columns: Arc::new(vec![Column::from_pieces("値", pieces)]),
            rows: n as u64,
            header: true,
        };
        let mut d = Document::with_book(ctx, book);
        d.edit(|b, ctx| {
            let s = &mut b.sheets[0];
            s.set_formula(ctx, 1, 1, "=A2*3+1")
                .map_err(std::io::Error::other)?;
            s.fill_down(ctx, 1, n as u64, 1, 1)
                .map_err(std::io::Error::other)?;
            s.set_formula(ctx, 0, 2, "=SUMIFS(B:B,A:A,\">=199990\")")
                .map_err(std::io::Error::other)
        })
        .unwrap();
        assert_eq!(
            get(&d, n as u64, 1),
            Value::Number((n - 1) as f64 * 3.0 + 1.0)
        );
        let want: f64 = (199_990..200_000).map(|i| i as f64 * 3.0 + 1.0).sum();
        assert_eq!(get(&d, 0, 2), want.into());
    }
}

#[cfg(test)]
mod totals_tests {
    use super::*;
    use crate::chunk::{Chunk, Data};
    use crate::column::{Column, Piece};
    use crate::sheet::{Document, Table};

    #[test]
    fn totals_match_cell_by_cell() {
        let ctx = Context::for_tests();
        let n = 3000usize;
        let mk = |f: &dyn Fn(usize) -> Value| {
            let vals: Vec<Value> = (0..n).map(f).collect();
            let pieces = vals
                .chunks(700)
                .map(|part| {
                    let ch = Chunk::create(&ctx, Data::from_values(part.iter().map(CellRef::of)))
                        .unwrap();
                    Piece {
                        len: ch.rows,
                        chunk: ch,
                        start: 0,
                    }
                })
                .collect();
            Column::from_pieces("c", pieces)
        };
        let mut book = Workbook::default();
        book.sheets[0].table = Table {
            columns: Arc::new(vec![
                mk(&|i| Value::Number(i as f64)),
                mk(&|i| {
                    if i % 3 == 0 {
                        Value::text("x")
                    } else if i % 3 == 1 {
                        Value::Number(0.5)
                    } else {
                        Value::Empty
                    }
                }),
            ]),
            rows: n as u64,
            header: true,
        };
        let mut d = Document::with_book(ctx, book);
        d.edit(|b, ctx| {
            let s = &mut b.sheets[0];
            s.set(ctx, 10, 0, Value::text("edited"))?;
            s.set(ctx, 20, 1, 7.0.into())?;
            s.set(ctx, n as u64 + 5, 0, 100.0.into())?;
            s.set(ctx, 5, 3, 2.0.into())?;
            s.set_formula(ctx, 30, 0, "=1+1")
                .map_err(std::io::Error::other)?;
            s.set_formula(ctx, 1, 2, "=A2*2")
                .map_err(std::io::Error::other)?;
            s.fill_down(ctx, 1, 2000, 2, 2)
                .map_err(std::io::Error::other)?;
            s.set_formula(ctx, 100, 1, "=5")
                .map_err(std::io::Error::other)
        })
        .unwrap();
        let s = &d.book.sheets[0];
        for (t, l, b, r) in [
            (0, 0, n as u64 + 10, 3),
            (5, 0, 2500, 2),
            (0, 1, 0, 1),
            (1500, 2, 2600, 2),
        ] {
            let got = s.totals(&d.ctx, t, l, b, r).unwrap().unwrap();
            let mut want = crate::bulk::Totals::default();
            for row in t..=b {
                for col in l..=r {
                    want.add_value(&s.get(&d.ctx, row, col).unwrap());
                }
            }
            assert_eq!(
                (got.count, got.numbers),
                (want.count, want.numbers),
                "{t},{l},{b},{r}"
            );
            assert!(
                (got.sum - want.sum).abs() < 1e-6,
                "{} {}",
                got.sum,
                want.sum
            );
        }
    }
}

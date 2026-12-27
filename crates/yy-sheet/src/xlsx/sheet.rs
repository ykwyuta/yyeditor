//! シートの XML（`sheetN.xml`）を順に読む。
//!
//! * 値: 少なければ自由なセル、[`FREE_MAX`] を超えたら表（列ごとのチャンク）に移す。
//! * 式: 列に続く同じ式は共有式（1 つの式と、結果の列）にまとめる。
//! * 書式: 行ごとに同じ書式の並びを見つけ、上の行と同じなら縦につなげて長方形にする。

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::sync::Arc;

use yy_formula::{Area, Expr};

use super::extra;
use super::read::{Meter, Strings, rich_text};
use super::styles::Xfs;
use super::xml::{Elem, Event, Xml, decode_x};
use super::zip::{EntryReader, invalid};
use super::{Lost, MAX_COLS, MAX_ROWS};
use crate::chunk::{self, Builder, CellRef, Chunk, Data};
use crate::column::{Column, Piece};
use crate::formula::{Formula, Kept, find_name, refs};
use crate::geom::{Base, BaseFont, digit_px};
use crate::gridmap::GridMap;
use crate::ranges::Ranges;
use crate::rich::{Rich, Riches};
use crate::ruby::{Rubies, Ruby};
use crate::shared::Shared;
use crate::sheet::Table;
use crate::style::{Layer, NO_COLOR, Rect, Rgb, Style, Styles};
use crate::whatif::DataTable;
use crate::{CellError, Context, Sheet, Value, Workbook};

/// 自由なセルに置く数の上限（超えたら表にする）。
const FREE_MAX: usize = 50_000;
/// 読む行の高さの下限（既定の何倍か。画面で変えるときの下限より低い行も残す）。
const ROW_LINES_FILE: f32 = 0.02;
/// 表の右に離れたセルを自由なセルに置く数の上限。
const FAR_MAX: usize = 200_000;
/// 表にするとき、列の数がこれまでなら離れていても表に入れる。
const NEAR_COLS: u32 = 256;
/// 同じ式がこれだけ続いたら共有式にする。
const RUN_MIN: usize = 16;
/// シートの共有式の数の上限（多いと、セルから探すのが遅くなる）。
const RUNS_MAX: usize = 2000;
/// 書式の長方形の数の上限。
const RECTS_MAX: usize = 100_000;
/// 複数のセルにまたがる配列の式の、1 つの大きさと、同時に開ける数の上限。
const ARRAY_MAX: u64 = 1 << 20;
const ARRAYS_OPEN: usize = 2000;
/// 高さを持つ行の数の上限。
const HEIGHTS_MAX: usize = 200_000;

pub(super) struct Input<'a> {
    pub ctx: &'a Context,
    /// シートの名前と定義された名前（中身はまだ途中）
    pub book: &'a Workbook,
    pub index: usize,
    pub strings: &'a Strings,
    pub xfs: &'a Xfs,
    pub used: &'a mut [bool],
    pub lost: &'a mut Lost,
    /// 標準のフォント
    pub font: &'a Arc<BaseFont>,
    /// 絞り込みの条件のあるテーブルの行の範囲
    pub filtered: Vec<(u64, u64)>,
}

/// ほかの部品を使う設定（番号は、関連を読んでから解く）。
#[derive(Default)]
pub(super) struct Linked {
    /// 囲む要素の名前空間の宣言
    pub ns: Vec<(String, String)>,
    /// 外のリンク（リンクの番号・関連の番号）
    pub links: Vec<(usize, String)>,
    pub controls: Vec<(bool, Elem)>,
    pub exts: Vec<Elem>,
    /// メモなどの枠・ヘッダーの画像・背景の画像
    pub legacy: Option<String>,
    pub legacy_head: Option<String>,
    pub picture: Option<String>,
}

pub(super) struct Output {
    pub sheet: Sheet,
    /// 図の関連の番号
    pub drawing: Option<String>,
    pub linked: Linked,
    /// 計算できず、保存されていた値のままの式の数
    pub kept: u64,
    /// 値が保存されていない式がある
    pub stale: bool,
}

// ---- 値 --------------------------------------------------------------------------------

/// 列に順に足していく。
#[derive(Default)]
struct ColBuild {
    pieces: Vec<Piece>,
    b: Builder,
    rows: u64,
}

impl ColBuild {
    fn flush(&mut self, ctx: &Context) -> io::Result<()> {
        if !self.b.is_empty() {
            let c = Chunk::create(ctx, std::mem::take(&mut self.b).finish())?;
            self.pieces.push(Piece {
                len: c.rows,
                chunk: c,
                start: 0,
            });
        }
        Ok(())
    }

    /// `row` 行まで空で埋める。
    fn pad(&mut self, ctx: &Context, empty: &Arc<Chunk>, row: u64) -> io::Result<()> {
        let mut gap = row.saturating_sub(self.rows);
        self.rows += gap;
        if gap > 512 {
            self.flush(ctx)?;
            while gap > 0 {
                let n = gap.min(u64::from(empty.rows)) as u32;
                self.pieces.push(Piece {
                    chunk: empty.clone(),
                    start: 0,
                    len: n,
                });
                gap -= u64::from(n);
            }
            return Ok(());
        }
        for _ in 0..gap {
            self.push(ctx, CellRef::Empty, chunk::MAX_ROWS)?;
        }
        Ok(())
    }

    fn push(&mut self, ctx: &Context, v: CellRef<'_>, limit: usize) -> io::Result<()> {
        self.b.push(v);
        if self.b.len() >= limit.min(chunk::MAX_ROWS) {
            self.flush(ctx)?;
        }
        Ok(())
    }

    fn finish(mut self, ctx: &Context, name: &str) -> io::Result<Column> {
        self.flush(ctx)?;
        Ok(Column::from_pieces(name, self.pieces))
    }
}

/// シートの値。
struct Cells<'a> {
    ctx: &'a Context,
    free: GridMap<(u64, u32), Value>,
    /// 表（見出しの行を除く）。始めるまでは `None`
    cols: Option<Vec<ColBuild>>,
    header: Option<Vec<Arc<str>>>,
    /// 表に入れる列の上限
    limit: u32,
    empty: Option<Arc<Chunk>>,
    /// 1 行目にある式の列
    head_formula: bool,
    rows: u64,
}

impl Cells<'_> {
    fn put(&mut self, row: u64, col: u32, v: Value) -> io::Result<()> {
        if v.is_empty() {
            return Ok(());
        }
        if self.cols.is_some() && col < self.limit {
            return self.push(row, col, &v);
        }
        self.free.insert((row, col), v);
        if self.cols.is_none() {
            if self.free.len() > FREE_MAX {
                self.start()?;
            }
        } else if self.free.len() > FAR_MAX && self.limit < MAX_COLS {
            self.limit = MAX_COLS;
            self.drain()?;
        }
        Ok(())
    }

    fn push(&mut self, row: u64, col: u32, v: &Value) -> io::Result<()> {
        let Some(cols) = &mut self.cols else {
            return Ok(());
        };
        let row = row - u64::from(self.header.is_some());
        if cols.len() <= col as usize {
            cols.resize_with(col as usize + 1, ColBuild::default);
        }
        // 列が多いときは、まだ書いていない分のメモリを抑える
        let limit = match cols.len() {
            0..=256 => chunk::MAX_ROWS,
            257..=1024 => 16_384,
            _ => 2048,
        };
        let empty = match &self.empty {
            Some(e) => e.clone(),
            None => {
                let e = Chunk::create(self.ctx, Data::Empty(chunk::MAX_ROWS))?;
                self.empty = Some(e.clone());
                e
            }
        };
        let c = &mut cols[col as usize];
        c.pad(self.ctx, &empty, row)?;
        c.push(self.ctx, CellRef::of(v), limit)?;
        c.rows += 1;
        self.rows = self.rows.max(row + 1);
        Ok(())
    }

    /// 表にする。1 行目がすべて文字列なら見出しにする。
    fn start(&mut self) -> io::Result<()> {
        let mut used: Vec<u32> = self.free.keys().map(|k| k.1).collect();
        used.sort_unstable();
        used.dedup();
        let wide = (used.len() as u32).saturating_mul(2).max(NEAR_COLS);
        self.limit = wide.min(MAX_COLS);
        let last = used.iter().rev().find(|&&c| c < self.limit).copied();
        self.cols = Some(Vec::new());
        let Some(last) = last else { return Ok(()) };
        let head: Vec<Arc<str>> = (0..=last)
            .map_while(|c| match self.free.get(&(0, c)) {
                Some(Value::Text(t)) if !t.is_empty() => Some(t.clone()),
                _ => None,
            })
            .collect();
        // 2 行目より下に数値などがあるか（文字だけの表でも、見出しとみなす）
        if head.len() == last as usize + 1 && !self.head_formula {
            for c in 0..=last {
                self.free.remove(&(0, c));
            }
            self.header = Some(head);
        }
        self.drain()
    }

    /// 自由なセルのうち、表に入れる列のものを移す（行の順なので、列に順に足せる）。
    fn drain(&mut self) -> io::Result<()> {
        let all = std::mem::take(&mut self.free);
        for ((r, c), v) in all {
            let head = self.header.is_some() && r == 0;
            if c < self.limit && !head {
                self.push(r, c, &v)?;
            } else {
                self.free.insert((r, c), v);
            }
        }
        Ok(())
    }

    fn finish(mut self, sheet: &mut Sheet) -> io::Result<()> {
        if let Some(cols) = self.cols.take() {
            let mut out = Vec::with_capacity(cols.len());
            let empty = self.empty.clone();
            let mut names = self.header.clone().unwrap_or_default();
            // 見出しより右に列が増えた（見出しの行のセルは空）
            names.resize(cols.len(), Arc::from(""));
            for (mut c, n) in cols.into_iter().zip(names) {
                if let Some(e) = &empty {
                    c.pad(self.ctx, e, self.rows)?;
                }
                out.push(c.finish(self.ctx, &n)?);
            }
            sheet.table = Table {
                columns: Arc::new(out),
                rows: self.rows,
                header: self.header.is_some(),
            };
            // 見出しの行にあった、表の列のセル
            let grid = sheet.table.cols();
            if let Some(columns) = self.header.as_ref().map(|_| &mut sheet.table.columns) {
                let head: Vec<(u64, u32)> = self
                    .free
                    .range((0, 0)..(1, 0))
                    .map(|(k, _)| *k)
                    .filter(|k| k.1 < grid)
                    .collect();
                for k in head {
                    if let Some(v) = self.free.remove(&k) {
                        Arc::make_mut(columns)[k.1 as usize].name = v.general_text().into();
                    }
                }
            }
        }
        sheet.cells = Arc::new(self.free);
        Ok(())
    }
}

// ---- 式 --------------------------------------------------------------------------------

/// 列に続く同じ式。
struct Run {
    r0: u64,
    n: u64,
    base: Arc<Expr>,
    /// ファイルの共有式の番号
    si: Option<u32>,
    /// 共有式にできる（自分の列を参照しない・計算できる）
    ok: bool,
    /// 初めのうちは値で、長くなったら列で持つ
    first: Vec<Value>,
    col: ColBuild,
    missing: bool,
}

struct Runs<'a> {
    ctx: &'a Context,
    book: &'a Workbook,
    index: usize,
    open: HashMap<u32, Run>,
    cells: GridMap<(u64, u32), Formula>,
    results: GridMap<(u32, u64), Value>,
    spills: BTreeMap<(u64, u32), (u64, u32)>,
    shared: Vec<Shared>,
    kept: u64,
    stale: bool,
}

impl Runs<'_> {
    fn evaluable(&self, e: &Expr) -> bool {
        yy_formula::evaluable(e, &|n| crate::formula::known(self.book, self.index, n))
    }

    /// 計算できなければ、保存されていた値を持たせる。
    fn single(&mut self, row: u64, col: u32, expr: Expr, v: Option<Value>) {
        let ok = self.evaluable(&expr);
        let mut f = Formula::from_expr(expr);
        match v {
            Some(v) => {
                if !ok {
                    f.kept = Some(Arc::new(Kept::one(v.clone())));
                    self.kept += 1;
                }
                self.results.insert((col, row), v);
            }
            None => self.stale = true,
        }
        self.cells.insert((row, col), f);
    }

    /// 1 つのセルの配列の式。
    fn array(&mut self, row: u64, col: u32, expr: Expr, v: Option<Value>) -> io::Result<()> {
        if self.evaluable(&expr) {
            return self.add(row, col, expr, None, v);
        }
        self.close(col)?;
        self.single(row, col, expr, v);
        if let Some(k) = self
            .cells
            .get_mut(&(row, col))
            .and_then(|f| f.kept.as_mut())
        {
            Arc::make_mut(k).array = true;
        }
        Ok(())
    }

    fn add(
        &mut self,
        row: u64,
        col: u32,
        expr: Expr,
        si: Option<u32>,
        v: Option<Value>,
    ) -> io::Result<()> {
        let next = self.open.get(&col).is_some_and(|r| {
            r.r0 + r.n == row
                && ((si.is_some() && r.si == si) || yy_formula::shift(&r.base, r.n as i64) == expr)
        });
        if !next {
            self.close(col)?;
            self.open.insert(
                col,
                Run {
                    r0: row,
                    n: 0,
                    base: Arc::new(expr),
                    si,
                    ok: true,
                    first: Vec::new(),
                    col: ColBuild::default(),
                    missing: false,
                },
            );
        }
        let Some(run) = self.open.get_mut(&col) else {
            return Ok(());
        };
        run.n += 1;
        run.missing |= v.is_none();
        let v = v.unwrap_or_default();
        if run.first.len() + 1 < RUN_MIN && run.n < RUN_MIN as u64 {
            run.first.push(v);
            return Ok(());
        }
        if run.n == RUN_MIN as u64 {
            // ここで共有式にできるかを決める
            let base = run.base.clone();
            let ok = self.shared.len() + self.open.len() < RUNS_MAX
                && self.evaluable(&base)
                && !self.uses_col(&base, col)
                && !crate::formula::contains_move(&base);
            let Some(run) = self.open.get_mut(&col) else {
                return Ok(());
            };
            run.ok = ok;
            if ok {
                for x in std::mem::take(&mut run.first) {
                    run.col.push(self.ctx, CellRef::of(&x), chunk::MAX_ROWS)?;
                }
            } else {
                let mut all = std::mem::take(&mut run.first);
                all.push(v);
                let (r0, missing) = (run.r0, run.missing);
                for (i, x) in all.into_iter().enumerate() {
                    let e = yy_formula::shift(&base, i as i64);
                    self.single(r0 + i as u64, col, e, (!missing).then_some(x));
                }
                return Ok(());
            }
        }
        let Some(run) = self.open.get_mut(&col) else {
            return Ok(());
        };
        if run.ok {
            run.col.push(self.ctx, CellRef::of(&v), chunk::MAX_ROWS)?;
        } else {
            let e = yy_formula::shift(&run.base, run.n as i64 - 1);
            let missing = run.missing;
            self.single(row, col, e, (!missing).then_some(v));
        }
        Ok(())
    }

    fn uses_col(&self, e: &Expr, col: u32) -> bool {
        let mut rs = Vec::new();
        refs(e, self.index, None, self.book, &mut rs);
        rs.iter()
            .any(|(s, a)| *s == self.index && (a.c0..=a.c1).contains(&col))
    }

    fn close(&mut self, col: u32) -> io::Result<()> {
        let Some(run) = self.open.remove(&col) else {
            return Ok(());
        };
        if run.n < RUN_MIN as u64 {
            for (i, v) in run.first.into_iter().enumerate() {
                let e = yy_formula::shift(&run.base, i as i64);
                self.single(run.r0 + i as u64, col, e, (!run.missing).then_some(v));
            }
        } else if run.ok {
            self.stale |= run.missing;
            let results = if run.missing {
                None
            } else {
                Some(run.col.finish(self.ctx, "")?)
            };
            self.shared.push(Shared {
                col,
                r0: run.r0,
                r1: run.r0 + run.n - 1,
                formula: Formula::from_expr((*run.base).clone()),
                results,
            });
        }
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        let mut cols: Vec<u32> = self.open.keys().copied().collect();
        cols.sort_unstable();
        cols.into_iter().try_for_each(|c| self.close(c))
    }
}

/// 複数のセルにまたがる配列の式（読んでいる途中）。
struct ArrayRun {
    area: Area,
    expr: Expr,
    values: Vec<Value>,
}

// ---- 書式 ------------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Open {
    c0: u32,
    c1: u32,
    id: u32,
    r0: u64,
}

struct StyleRuns {
    /// 列の既定の書式（始め・終わり・番号）
    cols: Vec<(u32, u32, u32)>,
    /// 今の行の書式
    row_style: Option<u32>,
    row: u64,
    cur: Vec<Open>,
    open: Vec<Open>,
    /// 行全体の書式
    rows: Vec<(u64, u64, u32)>,
    rects: Vec<(Rect, u32)>,
    full: bool,
}

impl StyleRuns {
    fn base(&self, c: u32) -> u32 {
        self.row_style.unwrap_or_else(|| {
            let i = self.cols.partition_point(|x| x.1 < c);
            self.cols.get(i).filter(|x| x.0 <= c).map_or(0, |x| x.2)
        })
    }

    fn cell(&mut self, c: u32, id: u32) {
        if id == self.base(c) {
            return;
        }
        match self.cur.last_mut() {
            Some(o) if o.id == id && o.c1 + 1 == c => o.c1 = c,
            _ => self.cur.push(Open {
                c0: c,
                c1: c,
                id,
                r0: self.row,
            }),
        }
    }

    fn emit(&mut self, o: Open, r1: u64) {
        if self.rects.len() >= RECTS_MAX {
            self.full = true;
            return;
        }
        self.rects.push((Rect::new(o.r0, o.c0, r1, o.c1), o.id));
    }

    /// 次の行に進む（`row` は次の行）。
    fn next_row(&mut self, row: u64) {
        // 上の行と同じ並びならつなげる
        let mut old = std::mem::take(&mut self.open);
        let mut cur = std::mem::take(&mut self.cur);
        let done = self.row;
        let mut k = 0;
        for o in &mut cur {
            while k < old.len() && old[k].c0 < o.c0 {
                k += 1;
            }
            if k < old.len() && old[k].c0 == o.c0 && old[k].c1 == o.c1 && old[k].id == o.id {
                o.r0 = old[k].r0;
                old[k].id = u32::MAX;
            }
        }
        for o in old.into_iter().filter(|o| o.id != u32::MAX) {
            self.emit(o, done.saturating_sub(1));
        }
        if row == done + 1 {
            self.open = cur;
        } else {
            for o in cur {
                self.emit(o, done);
            }
        }
        self.row = row;
        self.row_style = None;
    }

    fn set_row(&mut self, id: u32) {
        if self.rows.len() >= RECTS_MAX {
            self.full = true;
            return;
        }
        self.row_style = Some(id);
        match self.rows.last_mut() {
            Some(x) if x.2 == id && x.1 + 1 == self.row => x.1 = self.row,
            _ => self.rows.push((self.row, self.row, id)),
        }
    }

    fn finish(mut self, xfs: &Xfs, lost: &mut Lost) -> Styles {
        self.next_row(u64::MAX);
        if self.full {
            lost.add("書式の一部（種類の違う書式が多すぎます）");
        }
        let mut by_id = HashMap::new();
        for x in &xfs.list {
            by_id.entry(x.id).or_insert_with(|| x.style.clone());
        }
        let style = |id: u32| by_id.get(&id).cloned().unwrap_or_default();
        let mut out = Vec::new();
        for (a, b, id) in &self.cols {
            if *id != 0 {
                out.push(Layer {
                    rect: Rect::new(0, *a, u64::MAX, *b),
                    clear: false,
                    style: style(*id),
                });
            }
        }
        let has_cols = !out.is_empty();
        for (a, b, id) in self.rows {
            if id != 0 || has_cols {
                out.push(Layer {
                    rect: Rect::new(a, 0, b, u32::MAX),
                    clear: true,
                    style: style(id),
                });
            }
        }
        // 上から順に並べる（保存したときの大きさと、索引の作りやすさのため）
        self.rects.sort_by_key(|(r, _)| (r.top, r.left));
        out.extend(self.rects.into_iter().map(|(rect, id)| Layer {
            rect,
            clear: true,
            style: style(id),
        }));
        Styles::from_layers(out)
    }
}

// ---- 読む ------------------------------------------------------------------------------

/// `B12` → （行, 列）。
pub(super) fn cell_ref(s: &str) -> Option<(u64, u32)> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut col = 0u32;
    while i < b.len() && b[i].is_ascii_alphabetic() {
        col = col * 26 + u32::from(b[i].to_ascii_uppercase() - b'A') + 1;
        i += 1;
        if i > 3 {
            return None;
        }
    }
    if i == 0 || i == b.len() || b.len() - i > 7 {
        return None;
    }
    let mut row = 0u64;
    for &c in &b[i..] {
        if !c.is_ascii_digit() {
            return None;
        }
        row = row * 10 + u64::from(c - b'0');
    }
    ((1..=MAX_ROWS).contains(&row) && col <= MAX_COLS).then(|| (row - 1, col - 1))
}

/// `A1:B3` → 範囲。
pub(super) fn area_ref(s: &str) -> Option<Area> {
    let (a, b) = s.split_once(':').unwrap_or((s, s));
    let ((r0, c0), (r1, c1)) = (cell_ref(a)?, cell_ref(b)?);
    Some(Area {
        r0: r0.min(r1),
        c0: c0.min(c1),
        r1: r0.max(r1),
        c1: c0.max(c1),
        ..Area::cell(r0, c0)
    })
}

/// 行・列の固定の数の上限（画面に収まらない固定で動けなくならないように）。
const FROZEN_MAX: u32 = 1000;

#[derive(Default)]
struct Cell {
    row: u64,
    col: u32,
    kind: CellKind,
    style: usize,
    value: String,
    has_value: bool,
    formula: Option<FormulaXml>,
    ruby: Option<Arc<Ruby>>,
    /// ふりがなを出す
    show: bool,
    rich: Option<Arc<Rich>>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum CellKind {
    #[default]
    Number,
    Shared,
    Text,
    Inline,
    Bool,
    Error,
    Date,
}

/// データ テーブルの式。
fn data_table(t: &super::xml::Tag<'_>) -> Option<DataTable> {
    if t.raw("t") != Some("dataTable") || t.flag("del1") == Some(true) {
        return None;
    }
    let two = t.flag("dt2D") == Some(true);
    let cell = |n| {
        let a = t.raw(n).and_then(area_ref)?;
        ((a.r0, a.c0) == (a.r1, a.c1)).then_some((a.r0, a.c0))
    };
    let one = cell("r1")?;
    let (row, col) = match (two, t.flag("dtr") == Some(true)) {
        (true, _) if t.flag("del2") == Some(true) => return None,
        (true, _) => (Some(one), Some(cell("r2")?)),
        (_, true) => (Some(one), None),
        _ => (None, Some(one)),
    };
    let a = t.raw("ref").and_then(area_ref)?;
    let area = Rect::new(a.r0, a.c0, a.r1, a.c1);
    Some(DataTable { area, row, col }).filter(DataTable::sound)
}

/// 1 つのシートのデータ テーブルの数の上限。
const TABLES_MAX: usize = 10_000;

#[derive(Default)]
struct FormulaXml {
    text: String,
    kind: FormulaKind,
    area: Option<Area>,
    si: Option<u32>,
    table: Option<DataTable>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum FormulaKind {
    #[default]
    Normal,
    Shared,
    Array,
    DataTable,
}

struct Reader<'a> {
    cells: Cells<'a>,
    runs: Runs<'a>,
    arrays: Vec<ArrayRun>,
    masters: HashMap<u32, (u64, u32, Expr)>,
    strings: &'a Strings,
    rubies: Rubies,
    /// セルに出すふりがな（もとのものの場所 → もとのものと、出すもの）
    shown: HashMap<usize, (Arc<Ruby>, Arc<Ruby>)>,
    rich: Riches,
    xfs: &'a Xfs,
    font: &'a BaseFont,
    tables: Vec<DataTable>,
    bad_tables: u64,
}

impl Reader<'_> {
    /// セルの値（空なら `None`）。
    fn value(&mut self, c: &Cell, sys: yy_numfmt::DateSystem) -> io::Result<Option<Value>> {
        if !c.has_value {
            return Ok(None);
        }
        let v = c.value.trim();
        Ok(Some(match c.kind {
            CellKind::Shared => {
                let s = v
                    .parse()
                    .ok()
                    .and_then(|i| self.strings.get(i))
                    .ok_or_else(|| invalid("ファイルが壊れています（共有文字列の番号）"))?;
                Value::text(s)
            }
            CellKind::Text | CellKind::Inline => Value::text(&decode_x(&c.value)),
            CellKind::Bool => Value::Bool(v == "1" || v.eq_ignore_ascii_case("true")),
            CellKind::Error => Value::Error(CellError::parse(v).unwrap_or(CellError::Value)),
            CellKind::Date => match yy_numfmt::parse_input(v, sys) {
                yy_numfmt::Parsed::Number(n, _) => Value::Number(n),
                _ => iso(v, sys).map_or_else(|| Value::text(v), Value::Number),
            },
            CellKind::Number if v.is_empty() => return Ok(None),
            CellKind::Number => match v.parse::<f64>() {
                Ok(n) if n.is_finite() => Value::Number(n),
                _ => Value::text(v),
            },
        }))
    }

    fn cell(&mut self, c: Cell, sys: yy_numfmt::DateSystem) -> io::Result<()> {
        let v = self.value(&c, sys)?;
        if c.formula.is_none() && self.rubies.len() < crate::ruby::MAX_CELLS {
            let ruby = match c.kind {
                CellKind::Shared => {
                    let i = c.value.trim().parse().ok();
                    i.and_then(|i| self.strings.ruby(i)).cloned()
                }
                _ => c.ruby,
            };
            if let Some(mut r) = ruby {
                if c.show {
                    // 同じ文字列の、出すものと出さないもの
                    let key = Arc::as_ptr(&r) as usize;
                    let shown = self.shown.entry(key).or_insert_with(|| {
                        let mut x = (*r).clone();
                        x.look.show = true;
                        (r.clone(), Arc::new(x))
                    });
                    r = shown.1.clone();
                }
                self.rubies.insert((c.row, c.col), r);
            }
        }
        if c.formula.is_none() && self.rich.len() < crate::ruby::MAX_CELLS {
            let rich = match c.kind {
                CellKind::Shared => {
                    let i = c.value.trim().parse().ok();
                    i.and_then(|i| self.strings.rich(i)).cloned()
                }
                _ => c.rich,
            };
            if let Some(r) = rich {
                let cell = self.xfs.get(c.style).map(|x| &x.style);
                let r = fit_runs(r, cell, self.font);
                if !r.runs.is_empty() {
                    self.rich.insert((c.row, c.col), r);
                }
            }
        }
        let (row, col) = (c.row, c.col);
        // 再計算のたびに変わる式があふれたセルには、中身のない `<f ca="1"/>` が付く
        let formula = c
            .formula
            .filter(|f| f.kind != FormulaKind::Normal || !f.text.trim().is_empty());
        let Some(f) = formula else {
            // 配列の式の結果
            if let Some(a) = self.arrays.iter_mut().find(|a| a.area.contains(row, col)) {
                let i = (row - a.area.r0) as usize * a.area.cols() as usize
                    + (col - a.area.c0) as usize;
                a.values[i] = v.unwrap_or_default();
                return Ok(());
            }
            return match v {
                Some(v) => self.cells.put(row, col, v),
                None => Ok(()),
            };
        };
        self.cells.head_formula |= row == 0;
        let legacy = |r: &Runs<'_>, e: Expr| {
            yy_formula::from_legacy(e, &|n| {
                find_name(r.book, r.index, n).map(|n| n.formula.expr.clone())
            })
        };
        let links = self.runs.book.links.clone();
        let parse = |t: &str| super::read::localize(yy_formula::parse_file(t), &links);
        match f.kind {
            FormulaKind::DataTable => {
                match f.table.filter(|_| self.tables.len() < TABLES_MAX) {
                    Some(t) => self.tables.push(t),
                    None => self.bad_tables += 1,
                }
                match v {
                    Some(v) => self.cells.put(row, col, v),
                    None => Ok(()),
                }
            }
            FormulaKind::Array => {
                let expr = parse(&f.text);
                match f.area.filter(|a| (a.r0, a.c0) == (row, col)) {
                    Some(area)
                        if area.rows() * u64::from(area.cols()) > 1
                            && area.rows() * u64::from(area.cols()) <= ARRAY_MAX
                            && self.arrays.len() < ARRAYS_OPEN =>
                    {
                        let n = area.rows() as usize * area.cols() as usize;
                        let mut values = vec![Value::Empty; n];
                        self.runs.stale |= v.is_none();
                        values[0] = v.unwrap_or_default();
                        self.arrays.push(ArrayRun { area, expr, values });
                    }
                    _ => self.runs.array(row, col, expr, v)?,
                }
                Ok(())
            }
            FormulaKind::Shared => {
                let Some(si) = f.si else {
                    return self.runs.add(row, col, parse(&f.text), None, v);
                };
                if !f.text.trim().is_empty() {
                    let e = legacy(&self.runs, parse(&f.text));
                    self.masters.insert(si, (row, col, e.clone()));
                    // 新しい共有式の始まり。番号の使い回しでつながらないように、式も比べる
                    return self.runs.add(row, col, e, None, v);
                }
                let Some((r, c, e)) = self.masters.get(&si) else {
                    // 元の式がない: 値だけを残す
                    return match v {
                        Some(v) => self.cells.put(row, col, v),
                        None => Ok(()),
                    };
                };
                let e =
                    yy_formula::shift_by(e, row as i64 - *r as i64, i64::from(col) - i64::from(*c));
                self.runs.add(row, col, e, Some(si), v)
            }
            FormulaKind::Normal => {
                if f.text.trim().is_empty() {
                    return match v {
                        Some(v) => self.cells.put(row, col, v),
                        None => Ok(()),
                    };
                }
                let e = legacy(&self.runs, parse(&f.text));
                self.runs.add(row, col, e, None, v)
            }
        }
    }

    /// 終わった配列の式を片付ける（`row` より上で終わるもの）。
    fn close_arrays(&mut self, row: u64) {
        let mut i = 0;
        while i < self.arrays.len() {
            if self.arrays[i].area.r1 >= row {
                i += 1;
                continue;
            }
            let a = self.arrays.swap_remove(i);
            let (r0, c0) = (a.area.r0, a.area.c0);
            let (h, w) = (a.area.rows(), a.area.cols());
            let ok = self.runs.evaluable(&a.expr);
            let mut f = Formula::from_expr(a.expr);
            for (k, v) in a.values.iter().enumerate() {
                let (r, c) = (r0 + k as u64 / u64::from(w), c0 + k as u32 % w);
                self.runs.results.insert((c, r), v.clone());
            }
            if !ok {
                f.kept = Some(Arc::new(Kept {
                    rows: h as u32,
                    cols: w,
                    values: a.values,
                    array: true,
                }));
                self.runs.kept += 1;
            }
            self.runs.spills.insert((r0, c0), (h, w));
            self.runs.cells.insert((r0, c0), f);
        }
    }
}

/// `2026-10-07T12:30:00Z` → 日付の通し番号。
fn iso(s: &str, sys: yy_numfmt::DateSystem) -> Option<f64> {
    let s = s.trim_end_matches('Z');
    let (d, t) = s.split_once('T').unwrap_or((s, "0:0:0"));
    let mut d = d.splitn(3, '-');
    let y = d.next()?.parse().ok()?;
    let m = d.next()?.parse().ok()?;
    let day = d.next()?.parse().ok()?;
    let mut t = t.splitn(3, ':');
    let h: u32 = t.next()?.parse().ok()?;
    let mi: u32 = t.next().unwrap_or("0").parse().ok()?;
    let sec: f64 = t.next().unwrap_or("0").parse().ok()?;
    if h > 24 || mi > 59 || !(0.0..60.0).contains(&sec) {
        return None;
    }
    Some(
        yy_numfmt::date::serial_from_date(sys, y, m, day)?
            + yy_numfmt::date::time_fraction(h, mi, sec as u32, ((sec % 1.0) * 1000.0) as u32),
    )
}

/// 結合セルの数の上限。
const MERGES_MAX: usize = 1_000_000;

/// 重なる結合を除く（壊れたファイル）。
fn apart(mut list: Vec<Rect>) -> Vec<Rect> {
    list.retain(|r| r.top != r.bottom || r.left != r.right);
    list.sort_by_key(|r| (r.top, r.left));
    // 今の行にかかっている結合
    let mut live: Vec<Rect> = Vec::new();
    list.retain(|r| {
        live.retain(|l| l.bottom >= r.top);
        let ok = !live.iter().any(|l| l.intersects(r));
        if ok {
            live.push(*r);
        }
        ok
    });
    list
}

/// セルの文字の書式と同じ項目を、文字ごとの書式から除く。文字ごとの書式は、書かれていない項目が標準に戻る。
fn fit_runs(r: Arc<Rich>, cell: Option<&Style>, base: &BaseFont) -> Arc<Rich> {
    let plain = Style::default();
    let cell = cell.unwrap_or(&plain);
    let fit = |s: &Style| {
        let mut s = s.clone();
        let (m, c) = (&mut s.more, &cell.more);
        let size = m.size.unwrap_or(base.size);
        let same_size = (size - c.size.unwrap_or(base.size)).abs() < 1e-3;
        m.size = (!same_size).then_some(size);
        let own = m.font.take().unwrap_or_else(|| base.name.as_str().into());
        let same = *own == *c.font.as_deref().unwrap_or(&base.name);
        m.font = (!same).then_some(own);
        m.underline =
            Some(m.underline.unwrap_or_default()).filter(|u| *u != c.underline.unwrap_or_default());
        m.strike = Some(m.strike == Some(true)).filter(|v| *v != (c.strike == Some(true)));
        m.script = m.script.filter(|x| Some(*x) != c.script);
        s.bold = Some(s.bold == Some(true)).filter(|v| *v != (cell.bold == Some(true)));
        s.italic = Some(s.italic == Some(true)).filter(|v| *v != (cell.italic == Some(true)));
        // 黒は自動の色とみなす
        let auto = |c: Option<Rgb>| c.filter(|c| *c != 0 && *c != NO_COLOR);
        let (own, base) = (auto(s.color), auto(cell.color));
        s.color = (own != base).then(|| own.unwrap_or(NO_COLOR));
        s
    };
    let runs = r
        .runs
        .iter()
        .map(|(at, s)| (*at, s.as_ref().map(fit).filter(|s| !s.is_empty())))
        .collect();
    match Rich::new(&r.text, runs) {
        Some(x) if x == *r => r,
        Some(x) => Arc::new(x),
        None => Arc::new(Rich::default()),
    }
}

/// スライサー・タイムラインの一覧の拡張か。
fn slicer_ext(uri: &str) -> bool {
    [
        "{A8765BA9-456A-4dab-B4F3-ACF838C121DE}",
        "{3A4CF648-6AED-40f4-86FF-DC5316D8AED3}",
        "{7E03D99C-DC04-49d9-9315-930204A7B6E9}",
    ]
    .iter()
    .any(|u| u.eq_ignore_ascii_case(uri))
}

pub(super) fn read(input: Input<'_>, r: EntryReader, meter: &mut Meter<'_>) -> io::Result<Output> {
    let Input {
        ctx,
        book,
        index,
        strings,
        xfs,
        used,
        lost,
        font,
        mut filtered,
    } = input;
    let sys = book.date_system;
    let mut sheet = Sheet::new(&book.sheets[index].name);
    let mut rd = Reader {
        cells: Cells {
            ctx,
            free: GridMap::new(),
            cols: None,
            header: None,
            limit: 0,
            empty: None,
            head_formula: false,
            rows: 0,
        },
        runs: Runs {
            ctx,
            book,
            index,
            open: HashMap::new(),
            cells: GridMap::new(),
            results: GridMap::new(),
            spills: BTreeMap::new(),
            shared: Vec::new(),
            kept: 0,
            stale: false,
        },
        arrays: Vec::new(),
        masters: HashMap::new(),
        strings,
        rubies: Rubies::new(),
        shown: HashMap::new(),
        rich: Riches::new(),
        xfs,
        font,
        tables: Vec::new(),
        bad_tables: 0,
    };
    let mut styles = StyleRuns {
        cols: Vec::new(),
        row_style: None,
        row: 0,
        cur: Vec::new(),
        open: Vec::new(),
        rows: Vec::new(),
        rects: Vec::new(),
        full: false,
    };
    let digit = digit_px(&font.name, font.size);
    let mut geom = Base {
        digit,
        col: Base::plain_col(digit),
        font: font.clone(),
        ..Base::default()
    };
    let pad = geom.pad();
    let mut drawing = None;
    let mut default_pt = 0f32;
    // 書かれていない行を隠す設定と、書かれていた行
    let mut away = false;
    let mut written = Ranges::default();
    let mut heights: BTreeMap<u64, f32> = BTreeMap::new();
    let mut next_row = 0u64;
    let mut next_col = 0u32;
    let mut started = false;
    let mut cell: Option<Cell> = None;
    let mut text = String::new();
    let mut take: Option<bool> = None; // Some(true): 式、Some(false): 値
    let mut count = 0u32;
    let mut style_of = |s: usize| -> u32 {
        if let Some(u) = used.get_mut(s) {
            *u = true;
        }
        xfs.get(s).map_or(0, |x| x.id)
    };
    let mut x = Xml::new(r);
    let mut root = false;
    let mut last = None::<(u64, u32)>;
    let mut inline = false;
    let mut hidden: Vec<u64> = Vec::new();
    let mut merges: Vec<Rect> = Vec::new();
    let mut conds = super::cond::Reader::default();
    let mut extra = extra::Reader::default();
    let mut linked = Linked::default();
    let parse = |t: &str| {
        Formula::from_expr(super::read::localize(
            yy_formula::parse_file(t),
            &book.links,
        ))
    };
    loop {
        if inline {
            // `<is>` の中身
            inline = false;
            let (runs, ruby) = rich_text(&mut x, &mut text, &xfs.colors)?;
            if let Some(c) = &mut cell {
                let plain = decode_x(&text);
                c.rich = Rich::new(&plain, runs).map(Arc::new);
                let ruby = ruby.and_then(|r| r.finish(&plain, &xfs.fonts));
                c.ruby = ruby.map(Arc::new);
                std::mem::swap(&mut c.value, &mut text);
                c.has_value = true;
            }
            continue;
        }
        match x.next()? {
            Event::Eof => break,
            Event::Text(t) => {
                if let (Some(f), Some(c)) = (take, &mut cell) {
                    let t = super::xml::unescape(t);
                    match (f, &mut c.formula) {
                        (true, Some(f)) => f.text.push_str(&t),
                        _ => c.value.push_str(&t),
                    }
                }
            }
            Event::Raw(t) => {
                if let (Some(f), Some(c)) = (take, &mut cell) {
                    match (f, &mut c.formula) {
                        (true, Some(f)) => f.text.push_str(t),
                        _ => c.value.push_str(t),
                    }
                }
            }
            Event::End(n) => match n {
                "v" | "f" => take = None,
                "c" => {
                    if let Some(c) = cell.take() {
                        rd.cell(c, sys)?;
                    }
                }
                "sheetData" => rd.close_arrays(u64::MAX),
                _ => {}
            },
            Event::Start(t) => match t.name {
                "c" => {
                    let pos = match t.raw("r") {
                        Some(r) => cell_ref(r).ok_or_else(|| {
                            invalid(format!("ファイルが壊れています（セルの位置「{r}」）"))
                        })?,
                        None => (next_row.saturating_sub(1), next_col),
                    };
                    // 列は順に並んでいるはず。戻っていたら壊れている
                    if pos.0 + 1 != next_row
                        || pos.1 >= MAX_COLS
                        || last.is_some_and(|l| l.0 == pos.0 && l.1 >= pos.1)
                    {
                        return Err(invalid("ファイルが壊れています（セルの並び）"));
                    }
                    last = Some(pos);
                    next_col = pos.1 + 1;
                    // `s` のないセルは番号 0 の書式
                    let style = t.num("s").unwrap_or(0);
                    let id = style_of(style);
                    styles.cell(pos.1, id);
                    cell = Some(Cell {
                        row: pos.0,
                        col: pos.1,
                        style,
                        show: t.flag("ph") == Some(true),
                        kind: match t.raw("t").unwrap_or("n") {
                            "s" => CellKind::Shared,
                            "str" => CellKind::Text,
                            "inlineStr" => CellKind::Inline,
                            "b" => CellKind::Bool,
                            "e" => CellKind::Error,
                            "d" => CellKind::Date,
                            _ => CellKind::Number,
                        },
                        ..Cell::default()
                    });
                }
                "v" => {
                    if let Some(c) = &mut cell {
                        c.has_value = true;
                        c.value.clear();
                        take = Some(false);
                    }
                }
                "is" if cell.is_some() => inline = true,
                "f" => {
                    if let Some(c) = &mut cell {
                        c.formula = Some(FormulaXml {
                            text: String::new(),
                            kind: match t.raw("t").unwrap_or("normal") {
                                "shared" => FormulaKind::Shared,
                                "array" => FormulaKind::Array,
                                "dataTable" => FormulaKind::DataTable,
                                _ => FormulaKind::Normal,
                            },
                            area: t.raw("ref").and_then(area_ref),
                            si: t.num("si"),
                            table: data_table(&t),
                        });
                        take = Some(true);
                    }
                }
                "row" => {
                    let r = match t.num::<u64>("r") {
                        Some(r) => r,
                        None => next_row + 1,
                    };
                    if r == 0 || r > MAX_ROWS || (started && r <= next_row) {
                        return Err(invalid("ファイルが壊れています（行の並び）"));
                    }
                    started = true;
                    next_row = r;
                    next_col = 0;
                    let row = r - 1;
                    rd.close_arrays(row);
                    if away {
                        written.add(row, row);
                    }
                    if row != styles.row {
                        styles.next_row(row);
                    }
                    if t.flag("customFormat") == Some(true) {
                        let id = style_of(t.num("s").unwrap_or(0));
                        styles.set_row(id);
                    }
                    if let Some(h) = t.num::<f32>("ht")
                        && heights.len() < HEIGHTS_MAX
                    {
                        heights.insert(row, h);
                    }
                    if t.flag("hidden") == Some(true) {
                        hidden.push(row);
                    }
                    if let Some(l) = t.num::<u8>("outlineLevel") {
                        extra.extra.row_levels.push(row, row, l);
                    }
                    count += 1;
                    if count % 1024 == 0 {
                        meter.at(x.inner().consumed())?;
                    }
                }
                "col" => {
                    let (a, b) = (
                        t.num::<u32>("min").unwrap_or(1).max(1) - 1,
                        t.num::<u32>("max").unwrap_or(1).clamp(1, MAX_COLS) - 1,
                    );
                    if a > b {
                        continue;
                    }
                    let away = t.flag("hidden") == Some(true);
                    if away {
                        sheet.hidden_cols.add(u64::from(a), u64::from(b));
                    }
                    if let Some(w) = t.num::<f32>("width")
                        && w.is_finite()
                        // 隠した列の元の幅は 0 と書かれることがある
                        && !(away && w <= pad)
                        // 右端まで続く指定は、既定の幅として書かれたもの
                        && (b - a < 1000 || t.flag("customWidth") == Some(true))
                    {
                        let map = Arc::make_mut(&mut sheet.col_widths);
                        for c in a..=b {
                            map.insert(c, (w - pad).clamp(0.1, 255.0));
                        }
                    }
                    if let Some(l) = t.num::<u8>("outlineLevel") {
                        extra.extra.col_levels.push(u64::from(a), u64::from(b), l);
                    }
                    if b - a >= 1000
                        && !away
                        && t.flag("customWidth") != Some(true)
                        && let Some(w) = t.num::<f32>("width").filter(|w| *w > pad && *w <= 256.0)
                    {
                        (geom.col, geom.col_set) = (w - pad, true);
                    }
                    let id = style_of(t.num("style").unwrap_or(0));
                    if styles.cols.last().is_none_or(|l| l.1 < a) {
                        styles.cols.push((a, b, id));
                    }
                }
                "sheetFormatPr" => {
                    default_pt = t.num("defaultRowHeight").unwrap_or(0.0);
                    away = t.flag("zeroHeight") == Some(true);
                    geom.row_set = t.flag("customHeight") == Some(true);
                    if let Some(w) = t
                        .num::<f32>("defaultColWidth")
                        .filter(|w| *w > pad && *w <= 256.0)
                    {
                        (geom.col, geom.col_set) = (w - pad, true);
                    } else if let Some(n) = t.num::<f32>("baseColWidth").filter(|n| *n != 8.0) {
                        let n = n.clamp(0.0, 255.0);
                        let px = ((n * geom.digit + 5.0) / 8.0).ceil() * 8.0;
                        (geom.col, geom.col_set) = ((px - 5.0) / geom.digit, true);
                    }
                }
                "pane" if t.raw("state").is_some_and(|s| s.starts_with("frozen")) => {
                    let n = |k| {
                        t.num::<f64>(k)
                            .map_or(0, |v| v.clamp(0.0, f64::from(FROZEN_MAX)) as u32)
                    };
                    sheet.frozen = (n("ySplit"), n("xSplit"));
                }
                "worksheet" | "chartsheet" => {
                    root = true;
                    let ns = t.attrs().filter_map(|(n, v)| {
                        let p = match n {
                            "xmlns" => "",
                            n => n.strip_prefix("xmlns:")?,
                        };
                        Some((p.to_owned(), super::xml::unescape(v).into_owned()))
                    });
                    linked.ns = ns.take(100).collect();
                }
                "mergeCell" => {
                    let r = t.raw("ref").and_then(super::cond::range);
                    match r.filter(|_| merges.len() < MERGES_MAX) {
                        Some(r) => merges.push(r),
                        None => lost.add("結合セルの一部"),
                    }
                }
                "conditionalFormatting" => {
                    let sqref = t.attr("sqref").map(|s| s.into_owned());
                    conds.read(&mut x, sqref, &xfs.colors, &xfs.dxfs, &parse)?;
                }
                "sheetView" => sheet.no_grid = t.flag("showGridLines") == Some(false),
                "tabColor" => sheet.tab = xfs.colors.get(&t).filter(|c| *c != NO_COLOR),
                n if extra::handles(n) => {
                    if n == "autoFilter"
                        && let Some(a) = t.raw("ref").and_then(area_ref)
                    {
                        filtered.push((a.r0, a.r1));
                    }
                    let head = Elem::of(&t);
                    let e = x.tree(head)?;
                    extra.add(&e, &xfs.colors, &xfs.dxfs, &parse);
                }
                "drawing" => drawing = t.rel("id").map(|s| s.into_owned()),
                "legacyDrawing" => linked.legacy = t.rel("id").map(|s| s.into_owned()),
                "legacyDrawingHF" => linked.legacy_head = t.rel("id").map(|s| s.into_owned()),
                "picture" => linked.picture = t.rel("id").map(|s| s.into_owned()),
                "oleObject" | "control" => {
                    let head = Elem::of(&t);
                    let e = x.tree(head)?;
                    let ole = e.name == "oleObject";
                    // 前の版向けの同じもの（`Fallback`）は読まない
                    let id = e.str("shapeId");
                    let same = |c: &(bool, Elem)| c.0 == ole && c.1.str("shapeId") == id;
                    if !linked.controls.iter().any(same) && linked.controls.len() < 65_536 {
                        linked.controls.push((ole, e));
                    }
                }
                "ext" if t.raw("uri").is_some_and(slicer_ext) => {
                    let head = Elem::of(&t);
                    linked.exts.push(x.tree(head)?);
                }
                _ => {}
            },
        }
    }
    if !root {
        return Err(invalid("ファイルが壊れています（シートではありません）"));
    }
    rd.runs.finish()?;
    extra.extra.tables = std::mem::take(&mut rd.tables);
    lost.add_n("データテーブルの一部（値は残ります）", rd.bad_tables);
    sheet.styles = styles.finish(xfs, lost);
    rd.cells.finish(&mut sheet)?;
    sheet.rubies = Arc::new(rd.rubies);
    sheet.rich = Arc::new(rd.rich);
    for r in hidden {
        let auto = filtered.iter().any(|f| r > f.0 && r <= f.1);
        let list = if auto {
            &mut sheet.filtered_rows
        } else {
            &mut sheet.hidden_rows
        };
        list.add(r, r);
    }
    if away {
        // 書かれていない行はすべて非表示
        let shown = written;
        let mut from = 0;
        for (a, b) in shown.iter() {
            if a > from {
                sheet.hidden_rows.add(from, a - 1);
            }
            from = b + 1;
        }
        sheet.hidden_rows.add(from, u64::MAX - 1);
    }
    let whole = merges.len();
    sheet.merges = Arc::new(apart(merges).into());
    if sheet.merges.len() < whole {
        lost.add("結合セルの一部");
    }
    if conds.lost {
        lost.add("条件付き書式の一部");
    }
    sheet.conds = Arc::new(conds.finish());
    for l in std::mem::take(&mut extra.lost) {
        lost.add(l);
    }
    linked.links = extra.link_rels;
    sheet.extra = Arc::new(extra.extra);
    let runs = rd.runs;
    // 見出しの行にかかる共有式はない（1 行目に式があれば見出しにしない）
    sheet.formulas.cells = Arc::new(runs.cells);
    sheet.formulas.results = Arc::new(runs.results);
    sheet.formulas.spills = Arc::new(runs.spills);
    sheet.formulas.shared = Arc::new(runs.shared.into());
    // 行の高さ: 既定の高さの何倍か
    let base = if default_pt.is_finite() && default_pt > 1.0 {
        default_pt
    } else {
        18.75
    };
    let map: BTreeMap<u64, f32> = heights
        .into_iter()
        .map(|(r, h)| (r, h / base))
        .filter(|(_, l)| l.is_finite() && (l - 1.0).abs() >= 0.001)
        .map(|(r, l)| (r, l.clamp(ROW_LINES_FILE, crate::sheet::ROW_LINES_MAX)))
        .collect();
    sheet.row_heights = Arc::new(map);
    geom.row_pt = base;
    sheet.base = Some(Arc::new(geom));
    Ok(Output {
        sheet,
        drawing,
        linked,
        kept: runs.kept,
        stale: runs.stale,
    })
}

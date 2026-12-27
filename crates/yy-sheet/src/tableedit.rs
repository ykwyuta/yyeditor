//! テーブルを作る・広げる・解く操作と、名前の定義。

use std::io;
use std::sync::Arc;

use yy_formula::{AreaKind, Edit, Expr, Ref, Table, TableRef, eq_text};

use crate::formula::{Formula, Name, Spot, each_formula};
use crate::paste::What;
use crate::style::{Rect, Style};
use crate::tables::{ColumnInfo, TableDef, TableStyle, find_table};
use crate::value::Value;
use crate::{Context, Sheet, Workbook};

/// テーブルの行・列の数の上限（Excel のシートの大きさ）。
const MAX_ROWS: u64 = 1_048_576;
/// 集計の種類（ファイルの名前・画面の名前・`SUBTOTAL` の番号）。
pub const TOTALS: [(&str, &str, u32); 8] = [
    ("average", "平均", 101),
    ("countNums", "数値の個数", 102),
    ("count", "個数", 103),
    ("max", "最大", 104),
    ("min", "最小", 105),
    ("stdDev", "標本標準偏差", 107),
    ("sum", "合計", 109),
    ("var", "標本分散", 110),
];

fn err<T>(text: &str) -> io::Result<T> {
    Err(io::Error::other(text))
}

fn area_of(t: &Table) -> Rect {
    Rect::new(t.r0, t.c0, t.r1, t.c1())
}

/// 参照の列の名前に使えない文字を `'` で守るのは、式の表示がする。
fn column_ref(table: &Arc<str>, column: &Arc<str>) -> Expr {
    Expr::Table(Arc::new(TableRef {
        cols: Some((column.clone(), None)),
        ..TableRef::data(table)
    }))
}

/// 名前に使える文字列か（セルの名前・関数の書き方と紛れない）。
pub fn valid_name(name: &str) -> Result<(), String> {
    let bad = |t: &str| Err(format!("「{name}」は名前に使えません。{t}"));
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err("名前を入れてください。".into());
    };
    let digit = first.is_ascii_digit() || ('０'..='９').contains(&first);
    if !(first == '\\' || first != '.' && !digit && yy_formula::is_name_char(first)) {
        return bad("文字か「_」で始めてください。");
    }
    if !chars.all(|c| yy_formula::is_name_char(c) || matches!(c, '\\' | '?')) {
        return bad("空白と記号は使えません（「_」と「.」は使えます）。");
    }
    if name.encode_utf16().count() > 255 {
        return bad("255 文字までにしてください。");
    }
    let upper = name.to_ascii_uppercase();
    let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    let r1c1 = upper.strip_prefix(['R', 'C']).is_some_and(|t| {
        digits(t)
            || upper.starts_with('R')
                && t.split_once('C')
                    .is_some_and(|(a, b)| digits(a) && digits(b))
    });
    match yy_formula::parse(&format!("={name}")) {
        Ok(Expr::Name(_)) if !r1c1 => Ok(()),
        _ => bad("セルの名前などと同じ形です。"),
    }
}

impl Sheet {
    /// 範囲に新しいテーブルを置けるか。
    pub(crate) fn table_fits(&self, area: &Rect, own: Option<usize>) -> io::Result<()> {
        let mut others = self.tables.iter().enumerate();
        if others.any(|(i, d)| Some(i) != own && area_of(&d.table).intersects(area)) {
            return err("ほかのテーブルと重なります");
        }
        if self.merges.iter().any(|m| m.intersects(area)) {
            return err("結合したセルがあります。結合を解いてから行ってください");
        }
        if self.extra.pivots.iter().any(|p| p.area.intersects(area)) {
            return err("ピボットテーブルと重なります");
        }
        let spills = self.formulas.spills.iter().any(|(&(r, c), &(h, w))| {
            Rect::new(r, c, r + h.max(1) - 1, c + w.max(1) - 1).intersects(area) && (h, w) != (1, 1)
        });
        if spills {
            return err("スピルする式と重なります");
        }
        if area.bottom >= MAX_ROWS || area.right > yy_formula::MAX_COL {
            return err("範囲が大きすぎます");
        }
        Ok(())
    }

    pub(crate) fn empty_cells(&self, ctx: &Context, r: &Rect) -> io::Result<bool> {
        for row in r.top..=r.bottom {
            for col in r.left..=r.right {
                if !self.get_source(ctx, row, col)?.is_empty()
                    || self.formula_source(row, col).is_some()
                {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

/// テーブルに使われていない名前（`テーブル1` など）。
pub fn free_table_name(book: &Workbook) -> String {
    let used = |n: &str| {
        find_table(book, n).is_some()
            || book.names.iter().any(|x| eq_text(&x.name, n))
            || book
                .sheets
                .iter()
                .flat_map(|s| s.names.iter())
                .any(|x| eq_text(&x.name, n))
    };
    (1..)
        .map(|k| format!("テーブル{k}"))
        .find(|n| !used(n))
        .unwrap_or_default()
}

/// 範囲をテーブルにする。`header` でなければ、上に見出しの行を足す。
pub fn create_table(
    book: &mut Workbook,
    ctx: &Context,
    sheet: usize,
    mut area: Rect,
    header: bool,
    style: Option<&str>,
) -> io::Result<()> {
    let s = &book.sheets[sheet];
    if s.view.rows.is_some() {
        return err("絞り込み・並べ替えの表示中は作れません。解除してから行ってください");
    }
    s.table_fits(&area, None)?;
    if s.extra
        .filter
        .as_ref()
        .is_some_and(|f| f.area.intersects(&area))
    {
        // シートのフィルターは、テーブルのものに変わる
        Arc::make_mut(&mut book.sheets[sheet].extra).filter = None;
        crate::autofilter::apply(book, ctx, sheet);
    }
    if !header {
        book.edit_rows_cols(ctx, sheet, Edit::InsertRows(area.top, 1))?;
        area.bottom += 1;
    }
    // 見出しだけなら、空のデータの行を含める
    area.bottom = area.bottom.max(area.top + 1);
    book.sheets[sheet].table_fits(&area, None)?;
    let name = free_table_name(book);
    let s = &mut book.sheets[sheet];
    let n = (area.right - area.left + 1) as usize;
    let table = Table {
        name: name.into(),
        r0: area.top,
        c0: area.left,
        r1: area.bottom,
        header: true,
        totals: false,
        columns: (1..=n).map(|i| format!("列{i}").into()).collect(),
    };
    // 見出しの式は、値にする（Excel と同じ）
    for c in area.left..=area.right {
        if s.formula_source(area.top, c).is_some() {
            let v = s.get_source(ctx, area.top, c)?;
            s.set_source(ctx, area.top, c, v)?;
        }
    }
    Arc::make_mut(&mut s.tables).push(TableDef {
        table,
        info: vec![ColumnInfo::default(); n],
        style: TableStyle {
            name: style.map(str::to_owned),
            row_stripes: true,
            ..TableStyle::default()
        },
        filter: true,
        tests: Vec::new(),
        sort: Vec::new(),
        id: 0,
        query: None,
    });
    touch(book);
    Ok(())
}

/// 名前・テーブルが変わったあと、すべての式を計算し直すようにする。
fn touch(book: &mut Workbook) {
    book.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
}

/// テーブルの大きさを変える（左上は同じ）。
pub fn resize_table(
    book: &mut Workbook,
    sheet: usize,
    index: usize,
    bottom: u64,
    right: u32,
) -> io::Result<()> {
    let s = &mut book.sheets[sheet];
    let t = &s.tables[index].table;
    let least = t.r0 + u64::from(t.header) + u64::from(t.totals);
    if bottom < least || right < t.c0 {
        return err("テーブルには、データの行と列が 1 つは要ります");
    }
    if t.totals && bottom != t.r1 {
        return err("集計行を外してから行ってください");
    }
    let area = Rect::new(t.r0, t.c0, bottom, right);
    s.table_fits(&area, Some(index))?;
    let d = &mut Arc::make_mut(&mut s.tables)[index];
    let n = (right - d.table.c0 + 1) as usize;
    d.info.resize(n, ColumnInfo::default());
    let mut k = 1;
    while d.table.columns.len() < n {
        let name: Arc<str> = format!("列{k}").into();
        if !d.table.columns.iter().any(|c| eq_text(c, &name)) {
            d.table.columns.push(name);
        }
        k += 1;
    }
    d.table.columns.truncate(n);
    d.table.r1 = bottom;
    d.tests.retain(|c| (c.col as usize) < n);
    d.sort.retain(|c| (c.0 as usize) < n);
    touch(book);
    Ok(())
}

/// 入力した範囲がテーブルのすぐ下・すぐ右に続くなら、テーブルを広げる。広げたら `true`。
pub fn grow(book: &mut Workbook, ctx: &Context, sheet: usize, typed: &Rect) -> io::Result<bool> {
    let s = &book.sheets[sheet];
    if s.tables.is_empty() || s.view.rows.is_some() {
        return Ok(false);
    }
    let hit = s.tables.iter().position(|d| {
        let a = area_of(&d.table);
        let below = !d.table.totals
            && typed.top == a.bottom + 1
            && typed.left <= a.right
            && typed.right >= a.left
            && typed.left >= a.left;
        let beside = typed.left == a.right + 1
            && typed.top <= a.bottom
            && typed.bottom >= a.top
            && typed.top >= a.top;
        below || beside
    });
    let Some(i) = hit else { return Ok(false) };
    let old = area_of(&s.tables[i].table);
    let below = typed.top == old.bottom + 1;
    // 広げる先に、入力したもの以外の値があれば広げない
    let (bottom, right) = if below {
        (typed.bottom, old.right.max(typed.right))
    } else {
        (old.bottom, typed.right)
    };
    if typed.bottom > bottom {
        return Ok(false);
    }
    let blank = |r: Rect| s.empty_cells(ctx, &r);
    if below {
        let left = typed.left == old.left || {
            blank(Rect::new(typed.top, old.left, typed.bottom, typed.left - 1))?
        };
        let side = typed.right >= old.right || {
            blank(Rect::new(
                typed.top,
                typed.right + 1,
                typed.bottom,
                old.right,
            ))?
        };
        if !left || !side || typed.right > old.right {
            return Ok(false);
        }
    }
    let new = Rect::new(old.top, old.left, bottom, right);
    if s.table_fits(&new, Some(i)).is_err() {
        return Ok(false);
    }
    resize_table(book, sheet, i, bottom, right)?;
    if below {
        fill_rows(book, ctx, sheet, i, old.bottom, typed)?;
    }
    Ok(true)
}

/// テーブルのデータの下に、空の行 `row` を足す（集計行は、すでに 1 つ下へずれている）。
pub fn add_row(
    book: &mut Workbook,
    ctx: &Context,
    sheet: usize,
    index: usize,
    row: u64,
) -> io::Result<()> {
    let t = &book.sheets[sheet].tables[index].table;
    let (from, left) = (row - 1, t.c0);
    if t.r1 < row {
        let right = t.c1();
        resize_table(book, sheet, index, row, right)?;
    }
    fill_rows(
        book,
        ctx,
        sheet,
        index,
        from,
        &Rect::new(row, left, row, left),
    )
}

/// 足した行に、上の行の書式と、列の式を入れる。
pub(crate) fn fill_rows(
    book: &mut Workbook,
    ctx: &Context,
    sheet: usize,
    index: usize,
    from: u64,
    typed: &Rect,
) -> io::Result<()> {
    let d = book.sheets[sheet].tables[index].clone();
    let t = &d.table;
    if from < t.data().0 {
        return Ok(());
    }
    let before = book.sheets[sheet].clone();
    for c in t.c0..=t.c1() {
        // 入力で付いた書式（日付など）は残す
        let own = (typed.left..=typed.right).contains(&c);
        if !own || before.styles.at(typed.top, c) == Style::default() {
            let (src, dst) = ((from, c, from, c), (typed.top, c, typed.bottom, c));
            book.paste(ctx, &before, src, sheet, dst, What::Formats)?;
        }
        if own && !before.empty_cells(ctx, &Rect::new(typed.top, c, typed.bottom, c))? {
            continue;
        }
        // 列の式か、上の 2 行に同じ形の式があるとき
        let own = d.info[(c - t.c0) as usize].formula.is_some();
        let above = before.formula_source(from, c);
        let same = above.is_some() && {
            let (a, _) = t.data();
            from == a || before.formula_source(from - 1, c).is_some()
        };
        if above.is_some() && (own || same) {
            let (src, dst) = ((from, c, from, c), (typed.top, c, typed.bottom, c));
            book.paste(ctx, &before, src, sheet, dst, What::Contents)?;
        }
    }
    Ok(())
}

/// 式を入れたテーブルの列のほかのデータのセルが空なら、列全体に入れる。入れたら `true`。
pub fn fill_column(
    book: &mut Workbook,
    ctx: &Context,
    sheet: usize,
    (row, col): (u64, u32),
) -> io::Result<bool> {
    let s = &book.sheets[sheet];
    let Some(i) = s.tables.iter().position(|d| {
        let (a, b) = d.table.data();
        d.table.contains(row, col) && (a..=b).contains(&row) && a < b
    }) else {
        return Ok(false);
    };
    if s.view.rows.is_some() || s.formula_source(row, col).is_none() {
        return Ok(false);
    }
    let (a, b) = s.tables[i].table.data();
    let empty = |x: u64, y: u64| {
        x > y
            || s.empty_cells(ctx, &Rect::new(x, col, y, col))
                .unwrap_or(false)
    };
    if row > a && !empty(a, row - 1) || !empty(row + 1, b) {
        return Ok(false);
    }
    let from = s.clone();
    let src = (row, col, row, col);
    if row > a {
        book.paste(
            ctx,
            &from,
            src,
            sheet,
            (a, col, row - 1, col),
            What::Contents,
        )?;
    }
    if row < b {
        book.paste(
            ctx,
            &from,
            src,
            sheet,
            (row + 1, col, b, col),
            What::Contents,
        )?;
    }
    let s = &mut book.sheets[sheet];
    let f = s.formula_source(a, col);
    let d = &mut Arc::make_mut(&mut s.tables)[i];
    let k = (col - d.table.c0) as usize;
    d.info[k].formula = f;
    Ok(true)
}

/// 集計行を付ける・外す。
pub fn set_totals(
    book: &mut Workbook,
    ctx: &Context,
    sheet: usize,
    index: usize,
    on: bool,
) -> io::Result<()> {
    let t = book.sheets[sheet].tables[index].table.clone();
    if t.totals == on {
        return Ok(());
    }
    if !on {
        let s = &mut book.sheets[sheet];
        for c in t.c0..=t.c1() {
            s.set_source(ctx, t.r1, c, Value::Empty)?;
        }
        let d = &mut Arc::make_mut(&mut s.tables)[index];
        d.table.totals = false;
        d.table.r1 -= 1;
        d.info.iter_mut().for_each(|c| c.total = None);
        touch(book);
        return Ok(());
    }
    let row = t.r1 + 1;
    let area = Rect::new(row, t.c0, row, t.c1());
    let s = &book.sheets[sheet];
    if !s.empty_cells(ctx, &area)? || s.table_fits(&area, Some(index)).is_err() {
        // 下に何かあれば、行を足す
        book.edit_rows_cols(ctx, sheet, Edit::InsertRows(row, 1))?;
    }
    let s = &mut book.sheets[sheet];
    let last = t.c1();
    let numeric = (t.data().0..=t.data().1)
        .take(1000)
        .any(|r| matches!(s.get_source(ctx, r, last), Ok(Value::Number(_))));
    let kind = if numeric { "sum" } else { "count" };
    let d = &mut Arc::make_mut(&mut s.tables)[index];
    d.table.totals = true;
    d.table.r1 = row;
    if t.c0 != last {
        s.set_source(ctx, row, t.c0, Value::text("集計"))?;
    }
    set_total(book, ctx, sheet, (row, last), Some(kind))?;
    touch(book);
    Ok(())
}

/// 集計行のセルの、集計の種類を決める（`None` なら空にする）。
pub fn set_total(
    book: &mut Workbook,
    ctx: &Context,
    sheet: usize,
    (row, col): (u64, u32),
    kind: Option<&str>,
) -> io::Result<()> {
    let s = &mut book.sheets[sheet];
    let Some(i) = s
        .tables
        .iter()
        .position(|d| d.table.totals && d.table.r1 == row && d.table.contains(row, col))
    else {
        return err("テーブルの集計行のセルを選んでください");
    };
    let t = s.tables[i].table.clone();
    let k = (col - t.c0) as usize;
    match TOTALS.iter().find(|x| Some(x.0) == kind) {
        Some(x) => {
            let args = vec![
                Expr::Num(f64::from(x.2)),
                column_ref(&t.name, &t.columns[k]),
            ];
            let e = yy_formula::parse("=SUBTOTAL(9,A1)").map_err(|e| io::Error::other(e.msg))?;
            let Expr::Call(f, _) = e else {
                return err("式を作れません");
            };
            let text = yy_formula::formula_text(&Expr::Call(f, args));
            s.set_formula_source(ctx, row, col, &text)
                .map_err(io::Error::other)?;
        }
        None => s.set_source(ctx, row, col, Value::Empty)?,
    }
    Arc::make_mut(&mut s.tables)[i].info[k].total = kind.map(Arc::from);
    Ok(())
}

/// テーブルの名前を変える（式の中の名前も）。
pub fn rename_table(book: &mut Workbook, sheet: usize, index: usize, name: &str) -> io::Result<()> {
    valid_name(name).map_err(io::Error::other)?;
    let old = book.sheets[sheet].tables[index].table.name.clone();
    let taken = |n: &Name| eq_text(&n.name, name);
    if find_table(book, name).is_some_and(|(s, d)| (s, &d.table.name) != (sheet, &old))
        || book.names.iter().any(taken)
    {
        return err("同じ名前がすでにあります");
    }
    let new: Arc<str> = name.into();
    let map = |e: &Expr| match e {
        Expr::Table(r) if r.table.as_ref().is_some_and(|t| eq_text(t, &old)) => {
            Some(Expr::Table(Arc::new(TableRef {
                table: Some(new.clone()),
                ..(**r).clone()
            })))
        }
        Expr::Name(n) if eq_text(n, &old) => Some(Expr::Name(new.clone())),
        _ => None,
    };
    each_formula(book, &|_, _, f| f.map(|e| yy_formula::map_tables(e, &map)));
    let s = &mut book.sheets[sheet];
    Arc::make_mut(&mut s.tables)[index].table.name = new;
    touch(book);
    Ok(())
}

/// テーブルをふつうの範囲に戻す。テーブルの参照は、セルの参照に変える。
pub fn drop_table(book: &mut Workbook, ctx: &Context, sheet: usize, index: usize) {
    let t = book.sheets[sheet].tables[index].table.clone();
    let home = book.sheets[sheet].name.clone();
    // `row` は、式のある行（1 行だけの参照に使う）
    let replace = |e: &Expr, from: Option<usize>, row: Option<u64>| {
        let sheet_name = (from != Some(sheet)).then(|| home.clone());
        yy_formula::map_tables(e, &|e| {
            let (r, own) = match e {
                Expr::Table(r) => (r.clone(), r.table.clone()),
                Expr::Name(n) => (Arc::new(TableRef::data(n)), Some(n.clone())),
                _ => return None,
            };
            if !own.is_some_and(|n| eq_text(&n, &t.name)) {
                return None;
            }
            Some(match t.area_of(&r, row) {
                Ok(mut a) => {
                    // その行のセルは、行を相対にする
                    if r.is_cell() && r.items == yy_formula::THIS_ROW {
                        a.abs = [false, true, false, true];
                    }
                    if a.r0 == a.r1 && a.c0 == a.c1 {
                        a.kind = AreaKind::Cell;
                    }
                    Expr::Ref(Ref {
                        sheet: sheet_name.clone(),
                        area: a,
                    })
                }
                Err(e) => Expr::Err(e),
            })
        })
    };
    for (i, s) in book.sheets.iter_mut().enumerate() {
        for (k, f) in Arc::make_mut(&mut s.formulas.cells).iter_mut() {
            f.map(|e| replace(e, Some(i), Some(k.0)));
        }
        for x in Arc::make_mut(&mut s.formulas.shared).iter_mut() {
            let row = x.r0;
            x.formula.map(|e| replace(e, Some(i), Some(row)));
        }
    }
    each_formula(book, &|from, spot, f| {
        if matches!(spot, Spot::One | Spot::Area) {
            f.map(|e| replace(e, from, None));
        }
    });
    let s = &mut book.sheets[sheet];
    Arc::make_mut(&mut s.tables).remove(index);
    crate::autofilter::apply(book, ctx, sheet);
    touch(book);
}

// ---- 名前の定義 --------------------------------------------------------------------------

/// 名前の一覧の 1 つ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameAt {
    /// シートだけの名前なら、その番号
    pub sheet: Option<usize>,
    pub index: usize,
}

impl Workbook {
    fn names_of(&mut self, sheet: Option<usize>) -> &mut Vec<Name> {
        Arc::make_mut(match sheet {
            Some(s) => &mut self.sheets[s].names,
            None => &mut self.names,
        })
    }

    pub fn name_at(&self, at: NameAt) -> Option<&Name> {
        match at.sheet {
            Some(s) => self.sheets.get(s)?.names.get(at.index),
            None => self.names.get(at.index),
        }
    }

    /// 見えている名前の一覧。
    pub fn name_list(&self) -> Vec<NameAt> {
        let own = self
            .sheets
            .iter()
            .enumerate()
            .map(|(i, s)| (Some(i), &s.names));
        let mut out: Vec<NameAt> = std::iter::once((None, &self.names))
            .chain(own)
            .flat_map(|(sheet, list)| {
                let shown = list.iter().enumerate().filter(|(_, n)| !n.hidden);
                shown.map(move |(index, _)| NameAt { sheet, index })
            })
            .collect();
        out.sort_by_key(|a| self.name_at(*a).map(|n| n.name.to_lowercase()));
        out
    }

    /// 名前を付ける。`old` があれば、それを変える（名前を変えれば、式の中の名前も変わる）。
    pub fn define_name(
        &mut self,
        old: Option<NameAt>,
        scope: Option<usize>,
        name: &str,
        mut formula: Formula,
        home: usize,
    ) -> io::Result<()> {
        valid_name(name).map_err(io::Error::other)?;
        let list = match scope {
            Some(s) => &self.sheets[s].names,
            None => &self.names,
        };
        let same = |(i, n): (usize, &Name)| {
            eq_text(&n.name, name)
                && old
                    != Some(NameAt {
                        sheet: scope,
                        index: i,
                    })
        };
        if list.iter().enumerate().any(same) || scope.is_none() && find_table(self, name).is_some()
        {
            return err("同じ名前がすでにあります");
        }
        // シートの名前のない参照は、今のシートの、動かない参照にする
        let own = self.sheets[home].name.clone();
        formula.map(|e| {
            yy_formula::map_refs(e, &|r| {
                r.sheet.is_none().then(|| {
                    let mut area = r.area;
                    area.abs = [true; 4];
                    Ref {
                        sheet: Some(own.clone()),
                        area,
                    }
                })
            })
        });
        if let Some(at) = old {
            let before = self.name_at(at).map(|n| n.name.clone()).unwrap_or_default();
            if !eq_text(&before, name) {
                let new: Arc<str> = name.into();
                let map = |e: &Expr| match e {
                    Expr::Name(n) if eq_text(n, &before) => Some(Expr::Name(new.clone())),
                    _ => None,
                };
                each_formula(self, &|i, _, f| {
                    if at.sheet.is_none() || i == at.sheet {
                        f.map(|e| yy_formula::map_tables(e, &map));
                    }
                });
            }
            self.names_of(at.sheet).remove(at.index);
        }
        self.names_of(scope).push(Name {
            name: name.into(),
            formula,
            hidden: false,
        });
        touch(self);
        Ok(())
    }

    pub fn remove_name(&mut self, at: NameAt) {
        self.names_of(at.sheet).remove(at.index);
        touch(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Arc<Context>, Workbook) {
        let ctx = Context::new(1 << 24, std::env::temp_dir());
        let mut b = Workbook::default();
        b.sheets.push(Sheet::new("別"));
        let s = &mut b.sheets[0];
        for (c, t) in ["品名", "", "数"].iter().enumerate() {
            s.set(&ctx, 0, c as u32, Value::text(t)).unwrap();
        }
        for r in 1..4 {
            s.set(&ctx, r, 0, Value::text("a")).unwrap();
            s.set(&ctx, r, 2, Value::Number(r as f64)).unwrap();
        }
        create_table(
            &mut b,
            &ctx,
            0,
            Rect::new(0, 0, 3, 2),
            true,
            Some("TableStyleMedium2"),
        )
        .unwrap();
        crate::tables::sync(&mut b, &ctx).unwrap();
        (ctx, b)
    }

    fn value(b: &mut Workbook, ctx: &Context, s: usize, r: u64, c: u32) -> String {
        crate::formula::recalc(b, ctx);
        b.sheets[s].get(ctx, r, c).unwrap().general_text()
    }

    #[test]
    fn makes_grows_and_drops_tables() {
        let (ctx, mut b) = setup();
        let c = &ctx;
        let names: Vec<_> = b.sheets[0].tables[0]
            .table
            .columns
            .iter()
            .map(|c| &**c)
            .collect();
        assert_eq!(names, ["品名", "列2", "数"]);
        assert_eq!(value(&mut b, c, 0, 0, 1), "列2");
        // 列の式は、列全体に入る
        b.sheets[0].set_formula(c, 2, 1, "=[@数]*2").unwrap();
        assert!(fill_column(&mut b, c, 0, (2, 1)).unwrap());
        assert_eq!(value(&mut b, c, 0, 3, 1), "6");
        b.sheets[1]
            .set_formula(c, 0, 0, "=SUM(テーブル1[数])")
            .unwrap();
        assert_eq!(value(&mut b, c, 1, 0, 0), "6");
        // すぐ下に入れると広がる
        b.sheets[0].set(c, 4, 2, Value::Number(10.0)).unwrap();
        assert!(grow(&mut b, c, 0, &Rect::new(4, 2, 4, 2)).unwrap());
        assert_eq!(value(&mut b, c, 1, 0, 0), "16");
        assert_eq!(value(&mut b, c, 0, 4, 1), "20");
        assert!(!grow(&mut b, c, 0, &Rect::new(6, 2, 6, 2)).unwrap());
        set_totals(&mut b, c, 0, 0, true).unwrap();
        assert_eq!(value(&mut b, c, 0, 5, 2), "16");
        assert_eq!(value(&mut b, c, 0, 5, 0), "集計");
        set_total(&mut b, c, 0, (5, 2), Some("max")).unwrap();
        assert_eq!(value(&mut b, c, 0, 5, 2), "10");
        rename_table(&mut b, 0, 0, "売上").unwrap();
        assert_eq!(
            &*b.sheets[1].formula_at(0, 0).unwrap().text,
            "=SUM(売上[数])"
        );
        drop_table(&mut b, c, 0, 0);
        assert_eq!(
            &*b.sheets[1].formula_at(0, 0).unwrap().text,
            "=SUM(Sheet1!$C$2:$C$5)"
        );
        assert_eq!(&*b.sheets[0].formula_at(3, 1).unwrap().text, "=$C4*2");
        assert_eq!(value(&mut b, c, 1, 0, 0), "16");
        assert_eq!(value(&mut b, c, 0, 5, 2), "10");
    }

    #[test]
    fn defines_and_renames_names() {
        let (ctx, mut b) = setup();
        let c = &ctx;
        let f = |t: &str| Formula::parse(t).unwrap();
        b.define_name(None, None, "率", f("=C2"), 0).unwrap();
        assert_eq!(&*b.names[0].formula.text, "=Sheet1!$C$2");
        b.sheets[1].set_formula(c, 0, 0, "=率*5").unwrap();
        assert_eq!(value(&mut b, c, 1, 0, 0), "5");
        let at = b.name_list()[0];
        b.define_name(Some(at), None, "倍率", f("=3"), 0).unwrap();
        assert_eq!(value(&mut b, c, 1, 0, 0), "15");
        assert!(b.define_name(None, None, "倍率", f("=3"), 0).is_err());
        assert!(b.define_name(None, Some(1), "倍率", f("=4"), 0).is_ok());
        assert_eq!(value(&mut b, c, 1, 0, 0), "20");
        for bad in ["A1", "R1C1", "1x", "a b", "", "C", "XFD9", "TRUE"] {
            assert!(valid_name(bad).is_err(), "{bad}");
        }
        for ok in ["売上", "_x", "a.b", "Rate2024x"] {
            assert!(valid_name(ok).is_ok(), "{ok}");
        }
        let at = b.name_list()[0];
        b.remove_name(at);
        assert_eq!(b.name_list().len(), 1);
    }
}

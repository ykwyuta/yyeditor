//! 表の集計の関数（`GROUPBY`・`PIVOTBY`）。
//!
//! 行の項目・列の項目の値ごとにデータの行をまとめ、それぞれの値の配列を関数に渡す。`GROUPBY` は列の項目の
//! ない `PIVOTBY` として計算する。

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use super::lookup::{sort_cmp, unique_key};
use super::{array, done, matrix, to_matrix};
use crate::eval::{Bound, Context, MAX_ARRAY, Raw, eval, num};
use crate::func::missing;
use crate::parse::Expr;
use crate::{Array, Error, Lambda, Val};

type R<T> = Result<T, Error>;

/// 合計の行・列の見出し（小計があるときは「総計」）。
const TOTAL: &str = "合計";
const GRAND: &str = "総計";

/// 渡す関数の並べ方。
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    /// 関数 1 つ
    One,
    /// 横に並べる（`HSTACK(SUM,COUNT)`）
    Across,
    /// 縦に並べる（`VSTACK(SUM,COUNT)`）
    Down,
}

/// 集計の内容。
struct Work<'a> {
    cx: &'a Context<'a>,
    /// 値の表と、使う行（見出しを除き、絞り込んだもの）
    values: Arc<Array>,
    functions: Vec<Arc<Lambda>>,
    shape: Shape,
    /// 計算する列: 値の列・関数
    columns: Vec<(usize, usize)>,
}

/// 割合などを求める関数に渡す「全体」。
#[derive(Clone, Copy, PartialEq)]
enum Whole {
    Column,
    Row,
    Grand,
    ParentColumn,
    ParentRow,
}

impl Work<'_> {
    fn pick(&self, column: usize, rows: &[usize]) -> Bound {
        let data = rows
            .iter()
            .map(|r| self.values.get(*r, column).clone())
            .collect();
        Bound::Raw(Raw::V(Val::Array(Arc::new(Array::new(
            rows.len(),
            1,
            data,
        )))))
    }

    /// `rows` の値を集計する。`whole` は 2 つ目の引数にする行。
    fn call(&self, column: usize, function: usize, rows: &[usize], whole: &[usize]) -> Val {
        let f = &self.functions[function];
        let mut args = vec![self.pick(column, rows)];
        if !f.accepts(1) {
            args.push(self.pick(column, whole));
        }
        match f.invoke(args, self.cx) {
            Raw::V(Val::Empty) => Val::Num(0.0),
            Raw::V(Val::Array(_) | Val::Lambda(_)) => Val::Err(Error::Value),
            Raw::V(v) => v,
            // 参照を返す関数は使えない
            _ => Val::Err(Error::Value),
        }
    }
}

/// 項目の並べ方。
struct Order {
    /// 項目ごとに、降順か
    desc: Vec<bool>,
    /// 並べる値の列と、降順か
    by: Option<(usize, bool)>,
    /// 並べる項目の順（表のまとめ方のとき）
    first: Vec<usize>,
}

/// まとめた行・列の 1 つ。
struct Entry {
    /// 項目ごとの、見出しにする値のある行（小計・合計は短い）
    keys: Vec<usize>,
    /// データの行（表の順）
    rows: Vec<usize>,
    /// 1 つ上のまとまりのデータの行
    parent: Vec<usize>,
    total: bool,
}

/// 項目の表。
struct Fields {
    keys: Arc<Array>,
    entries: Vec<Entry>,
    /// 合計の見出し
    label: &'static str,
}

fn compare(a: &Val, b: &Val, desc: bool) -> Ordering {
    match (a, b) {
        (Val::Err(a), Val::Err(b)) => {
            let o = a.code().cmp(&b.code());
            if desc { o.reverse() } else { o }
        }
        _ => sort_cmp(a, b, desc),
    }
}

/// 同じ値の行をまとめる（始めに出た順）。
fn split(keys: &Array, levels: std::ops::Range<usize>, rows: &[usize]) -> Vec<Vec<usize>> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<Vec<usize>> = Vec::new();
    for &r in rows {
        let mut k = String::new();
        levels
            .clone()
            .for_each(|c| unique_key(keys.get(r, c), &mut k));
        let at = *seen.entry(k).or_insert_with(|| {
            out.push(Vec::new());
            out.len() - 1
        });
        out[at].push(r);
    }
    out
}

struct Builder<'a> {
    work: &'a Work<'a>,
    keys: Arc<Array>,
    order: Order,
    /// 小計を出す深さ
    depth: usize,
    /// 合計・小計を先に出すか
    before: bool,
    all: Vec<usize>,
    /// 値で並べるのは最後の項目だけか（列の項目）
    last_only: bool,
    out: Vec<Entry>,
}

impl Builder<'_> {
    fn sort(
        &self,
        groups: Vec<Vec<usize>>,
        by_value: bool,
        cmp: &dyn Fn(usize, usize) -> Ordering,
    ) -> Vec<Vec<usize>> {
        let mut list: Vec<(Val, Vec<usize>)> = groups
            .into_iter()
            .map(|g| {
                let v = match self.order.by {
                    Some((c, _)) if by_value => {
                        let (column, function) = self.work.columns[c];
                        self.work.call(column, function, &g, &self.all)
                    }
                    _ => Val::Empty,
                };
                (v, g)
            })
            .collect();
        let desc = self.order.by.is_some_and(|b| b.1);
        list.sort_by(|(v, a), (w, b)| compare(v, w, desc).then_with(|| cmp(a[0], b[0])));
        list.into_iter().map(|x| x.1).collect()
    }

    fn level(&mut self, prefix: &[usize], rows: &[usize]) {
        let at = prefix.len();
        let last = at + 1 == self.keys.cols;
        let keys = self.keys.clone();
        let desc = self.order.desc[at];
        let groups = self.sort(
            split(&keys, at..at + 1, rows),
            last || !self.last_only,
            &|a, b| compare(keys.get(a, at), keys.get(b, at), desc),
        );
        for g in groups {
            let mut path = prefix.to_vec();
            path.push(g[0]);
            let entry = Entry {
                keys: path.clone(),
                rows: g.clone(),
                parent: rows.to_vec(),
                total: false,
            };
            if last {
                self.out.push(entry);
                continue;
            }
            let sub = at + 1 < self.depth;
            if sub && self.before {
                self.out.push(entry);
                self.level(&path, &g);
            } else {
                self.level(&path, &g);
                self.out.extend(sub.then_some(entry));
            }
        }
    }

    /// 項目の値の組をそのまま並べる（まとめ方が「表」のとき）。
    fn flat(&mut self) {
        let keys = self.keys.clone();
        let order = &self.order;
        let groups = self.sort(split(&keys, 0..keys.cols, &self.all), true, &|a, b| {
            order.first.iter().fold(Ordering::Equal, |o, &c| {
                o.then_with(|| compare(keys.get(a, c), keys.get(b, c), order.desc[c]))
            })
        });
        for g in groups {
            self.out.push(Entry {
                keys: vec![g[0]; keys.cols],
                parent: self.all.clone(),
                rows: g,
                total: false,
            });
        }
    }
}

/// 整数の引数（省けば `None`。整数でなければ `#VALUE!`）。
fn whole_number(args: &[Expr], i: usize, cx: &Context<'_>) -> R<Option<i64>> {
    if missing(args, i) {
        return Ok(None);
    }
    let v = eval(&args[i], cx);
    if matches!(v, Val::Text(_)) {
        return Err(Error::Value);
    }
    let x = num(&v, cx.sys)?;
    if x != x.trunc() || x.abs() > 1e6 {
        return Err(Error::Value);
    }
    Ok(Some(x as i64))
}

impl Fields {
    /// 項目ごとにまとめる。`at` は合計・並べ替えの引数の位置。
    fn new(
        keys: Option<Arc<Array>>,
        rows: &[usize],
        work: &Work<'_>,
        args: &[Expr],
        (total_at, sort_at): (usize, usize),
        flat: bool,
        last_only: bool,
    ) -> R<Fields> {
        let cx = work.cx;
        let total = whole_number(args, total_at, cx)?;
        let whole = |total| Entry {
            keys: Vec::new(),
            rows: rows.to_vec(),
            parent: rows.to_vec(),
            total,
        };
        let Some(keys) = keys else {
            return Ok(Fields {
                keys: Arc::new(Array::new(1, 1, vec![Val::Empty])),
                entries: vec![whole(false)],
                label: TOTAL,
            });
        };
        let count = keys.cols;
        let total = total.unwrap_or(1);
        let depth = total.unsigned_abs() as usize;
        if depth > count || flat && depth > 1 {
            return Err(Error::Value);
        }
        let mut order = Order {
            desc: vec![false; count],
            by: None,
            first: Vec::new(),
        };
        if !missing(args, sort_at) {
            let list = matrix(&args[sort_at], cx)?;
            for v in &list.data {
                let x = num(v, cx.sys)?;
                let k = x.abs() as usize;
                if x != x.trunc() || k == 0 || k > count + work.columns.len() {
                    return Err(Error::Value);
                }
                if k <= count {
                    order.desc[k - 1] = x < 0.0;
                    order.first.push(k - 1);
                } else if list.data.len() == 1 {
                    order.by = Some((k - count - 1, x < 0.0));
                } else {
                    return Err(Error::Value);
                }
            }
        }
        for c in 0..count {
            if !order.first.contains(&c) {
                order.first.push(c);
            }
        }
        let mut b = Builder {
            work,
            keys,
            order,
            depth,
            before: total < 0,
            all: rows.to_vec(),
            last_only,
            out: Vec::new(),
        };
        b.out.extend((total < 0).then(|| whole(true)));
        if flat {
            b.flat();
        } else {
            b.level(&[], rows);
        }
        b.out.extend((total > 0).then(|| whole(true)));
        Ok(Fields {
            keys: b.keys,
            entries: b.out,
            label: if depth > 1 { GRAND } else { TOTAL },
        })
    }

    /// 見出しの値（`level` 番目の項目）。
    fn head(&self, e: &Entry, level: usize) -> Val {
        match e.keys.get(level) {
            Some(r) => match self.keys.get(*r, level) {
                Val::Empty => Val::Num(0.0),
                v => v.clone(),
            },
            None if e.total && level == 0 => Val::text(self.label),
            None => Val::text(""),
        }
    }
}

/// 引数の位置。
struct Places {
    columns: Option<usize>,
    values: usize,
    headers: usize,
    /// 行・列の、合計と並べ替え
    row: (usize, usize),
    column: (usize, usize),
    filter: usize,
    relation: usize,
    whole: usize,
}

/// 関数の引数を読む。
fn functions(e: &Expr, cx: &Context<'_>) -> R<(Vec<Arc<Lambda>>, Shape)> {
    // 関数は配列に入らないので、`HSTACK(SUM,COUNT)` は引数を 1 つずつ調べる
    let mut e = e;
    while let Expr::Paren(inner) = e {
        e = inner;
    }
    if let Expr::Call(f, parts) = e
        && let (name @ ("HSTACK" | "VSTACK"), 2..) = (f.name(), parts.len())
    {
        let mut list = Vec::new();
        for p in parts {
            match functions(p, cx)? {
                (l, Shape::One) => list.extend(l),
                _ => return Err(Error::Value),
            }
        }
        let shape = if name == "HSTACK" {
            Shape::Across
        } else {
            Shape::Down
        };
        return Ok((list, shape));
    }
    let v = eval(e, cx);
    let (list, shape) = match &v {
        Val::Lambda(l) => (vec![l.clone()], Shape::One),
        Val::Err(e) => return Err(*e),
        Val::Array(a) => {
            let list = a
                .data
                .iter()
                .map(|v| match v {
                    Val::Lambda(l) => Ok(l.clone()),
                    Val::Err(e) => Err(*e),
                    _ => Err(Error::Value),
                })
                .collect::<R<Vec<_>>>()?;
            let shape = match (a.rows, a.cols) {
                (1, 1) => Shape::One,
                (1, _) => Shape::Across,
                (_, 1) => Shape::Down,
                _ => return Err(Error::Value),
            };
            (list, shape)
        }
        _ => return Err(Error::Value),
    };
    if list.iter().any(|l| !l.accepts(1) && !l.accepts(2)) {
        return Err(Error::Value);
    }
    Ok((list, shape))
}

/// 関数の名前（`LAMBDA` は「カスタム」。いくつもあれば番号を付ける）。
fn names(list: &[Arc<Lambda>]) -> Vec<Val> {
    let custom = list.iter().filter(|l| l.func_name().is_none()).count();
    let mut n = 0;
    list.iter()
        .map(|l| {
            Val::text(&match l.func_name() {
                Some(n) => n.to_owned(),
                None if custom == 1 => "カスタム".to_owned(),
                None => {
                    n += 1;
                    format!("カスタム{n}")
                }
            })
        })
        .collect()
}

fn pivot(args: &[Expr], cx: &Context<'_>, at: &Places) -> R<Val> {
    let fields = |i: usize| -> R<Option<Arc<Array>>> {
        if missing(args, i) {
            Ok(None)
        } else {
            matrix(&args[i], cx).map(Some)
        }
    };
    let row_keys = fields(0)?;
    let column_keys = at.columns.map_or(Ok(None), fields)?;
    let values = matrix(&args[at.values], cx)?;
    let height = values.rows;
    if [&row_keys, &column_keys]
        .into_iter()
        .flatten()
        .any(|k| k.rows != height)
    {
        return Err(Error::Value);
    }
    let (functions, shape) = functions(&args[at.values + 1], cx)?;
    let columns: Vec<(usize, usize)> = match (shape, values.cols, functions.len()) {
        (Shape::One, m, _) => (0..m).map(|c| (c, 0)).collect(),
        // 縦に並べた関数は、始めの値の列だけを集計する
        (Shape::Down, ..) => vec![(0, 0)],
        (Shape::Across, 1, f) => (0..f).map(|f| (0, f)).collect(),
        (Shape::Across, m, f) if m == f => (0..m).map(|i| (i, i)).collect(),
        _ => return Err(Error::Value),
    };
    // 見出し: 0 なし、1 あるが出さない、2 ないが作って出す、3 あって出す
    let headers = match whole_number(args, at.headers, cx)? {
        Some(h @ 0..=3) => h,
        Some(_) => return Err(Error::Value),
        None => {
            // 始めが文字列で、ほかに文字列がなければ見出し。文字列と混ざっていれば Excel は決められない
            let is_text = |r: usize| matches!(values.get(r, 0), Val::Text(_));
            let texts = (1..height).filter(|r| is_text(*r)).count();
            if !is_text(0) || texts + 1 == height {
                0
            } else if texts == 0 {
                1
            } else {
                return Err(Error::Value);
            }
        }
    };
    let skip = usize::from(headers % 2 == 1);
    let show = headers >= 2;
    let mut rows: Vec<usize> = (skip..height).collect();
    if !missing(args, at.filter) {
        let keep = to_matrix(eval(&args[at.filter], cx))?;
        let flag = |v: &Val| match v {
            Val::Err(e) => Err(*e),
            Val::Text(_) => Err(Error::Value),
            v => Ok(num(v, cx.sys)? != 0.0),
        };
        let flags = keep.data.iter().map(flag).collect::<R<Vec<_>>>();
        let flags = flags.map_err(|_| Error::Value)?;
        if flags.len() == height {
            rows.retain(|r| flags[*r]);
        } else if flags.len() == rows.len() {
            rows.retain(|r| flags[*r - skip]);
        } else if flags.len() != 1 {
            return Err(Error::Value);
        } else if !flags[0] {
            rows.clear();
        }
    }
    if rows.is_empty() {
        return Err(Error::Value);
    }
    let flat = match whole_number(args, at.relation, cx)? {
        None | Some(0) => false,
        Some(1) => true,
        _ => return Err(Error::Value),
    };
    let whole = match whole_number(args, at.whole, cx)? {
        None | Some(0) => Whole::Column,
        Some(1) => Whole::Row,
        Some(2) => Whole::Grand,
        Some(3) => Whole::ParentColumn,
        Some(4) => Whole::ParentRow,
        _ => return Err(Error::Value),
    };
    let work = Work {
        cx,
        values,
        functions,
        shape,
        columns,
    };
    let left = Fields::new(row_keys.clone(), &rows, &work, args, at.row, flat, false)?;
    let top = Fields::new(
        column_keys.clone(),
        &rows,
        &work,
        args,
        at.column,
        false,
        true,
    )?;
    build(
        &work,
        &left,
        &top,
        [row_keys, column_keys],
        show,
        headers == 3,
        whole,
    )
}

/// 結果の表を組み立てる。
fn build(
    work: &Work<'_>,
    left: &Fields,
    top: &Fields,
    [row_keys, column_keys]: [Option<Arc<Array>>; 2],
    show: bool,
    named: bool,
    whole: Whole,
) -> R<Val> {
    let blank = || Val::text("");
    let labels = names(&work.functions);
    let down = work.shape == Shape::Down;
    let key_columns = row_keys.as_ref().map_or(0, |k| k.cols);
    // 行の項目がなければ、見出しの列も合計の行もない
    let side = key_columns + usize::from(down);
    let width = side + top.entries.len() * work.columns.len();
    let lines = left.entries.len() * if down { labels.len() } else { 1 };
    if (width as u64).saturating_mul(lines as u64 + 8) > MAX_ARRAY {
        return Err(Error::Calc);
    }
    // 項目・値の名前（作るときは番号）
    let name = |a: &Array, c: usize, what: &str| {
        if named {
            match a.get(0, c) {
                Val::Empty => Val::Num(0.0),
                v => v.clone(),
            }
        } else {
            Val::text(&format!("{what} {}", c + 1))
        }
    };
    let mut out: Vec<Val> = Vec::new();
    if let Some(k) = &column_keys {
        if show {
            let mut t = String::new();
            for c in 0..k.cols {
                if c > 0 {
                    t.push_str(", ");
                }
                t.push_str(&crate::eval::text(name(k, c, "列フィールド").cell())?);
            }
            out.extend((0..side).map(|_| blank()));
            out.push(Val::text(&t));
            out.extend((side + 1..width).map(|_| blank()));
        }
        for level in 0..k.cols {
            out.extend((0..side).map(|_| blank()));
            for e in &top.entries {
                out.extend(work.columns.iter().map(|_| top.head(e, level)));
            }
        }
    }
    if work.shape == Shape::Across {
        out.extend((0..side).map(|_| blank()));
        for _ in &top.entries {
            out.extend(work.columns.iter().map(|c| labels[c.1].clone()));
        }
    }
    if show {
        if let Some(k) = &row_keys {
            out.extend((0..k.cols).map(|c| name(k, c, "行フィールド")));
        }
        out.extend(down.then(blank));
        for _ in &top.entries {
            out.extend(work.columns.iter().map(|c| name(&work.values, c.0, "値")));
        }
    }
    // 1 つの関数で値の列がいくつもあるときは、Excel は列の合計を空にする
    let hollow = work.shape == Shape::One && work.columns.len() > 1 && column_keys.is_some();
    let count = work.values.rows;
    let inside = |rows: &[usize]| {
        let mut f = vec![false; count];
        rows.iter().for_each(|r| f[*r] = true);
        f
    };
    let marks: Vec<(Vec<bool>, Vec<bool>)> = if column_keys.is_some() {
        if (count as u64).saturating_mul(top.entries.len() as u64) > 16 * MAX_ARRAY {
            return Err(Error::Calc);
        }
        top.entries
            .iter()
            .map(|e| (inside(&e.rows), inside(&e.parent)))
            .collect()
    } else {
        Vec::new()
    };
    let every = if whole == Whole::Grand {
        let mut all: Vec<usize> = left
            .entries
            .iter()
            .flat_map(|e| e.rows.iter().copied())
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    } else {
        Vec::new()
    };
    for e in &left.entries {
        for (f, label) in labels
            .iter()
            .enumerate()
            .take(if down { labels.len() } else { 1 })
        {
            out.extend((0..key_columns).map(|c| left.head(e, c)));
            out.extend(down.then(|| label.clone()));
            for (i, t) in top.entries.iter().enumerate() {
                let within = |rows: &[usize], parent: bool| -> Vec<usize> {
                    match marks.get(i) {
                        Some((own, up)) => {
                            let m = if parent { up } else { own };
                            rows.iter().copied().filter(|r| m[*r]).collect()
                        }
                        None => rows.to_vec(),
                    }
                };
                let rows = within(&e.rows, false);
                if rows.is_empty() || hollow && t.keys.len() < top.keys.cols {
                    out.extend(work.columns.iter().map(|_| blank()));
                    continue;
                }
                let part;
                let all: &[usize] = match whole {
                    Whole::Column => &t.rows,
                    Whole::Row => &e.rows,
                    Whole::Grand => &every,
                    Whole::ParentColumn => {
                        part = within(&e.rows, true);
                        &part
                    }
                    Whole::ParentRow => {
                        part = within(&e.parent, false);
                        &part
                    }
                };
                out.extend(
                    work.columns
                        .iter()
                        .map(|c| work.call(c.0, if down { f } else { c.1 }, &rows, all)),
                );
            }
        }
    }
    let height = out.len() / width.max(1);
    if height == 1 && width == 1 {
        return out.pop().ok_or(Error::Value);
    }
    Ok(array(height, width, out))
}

const NOWHERE: usize = usize::MAX;

/// `GROUPBY(行の項目, 値, 関数, [見出し], [合計], [並べ替え], [絞り込み], [項目の関係])`。
pub(super) fn groupby(args: &[Expr], cx: &Context<'_>) -> Val {
    done(pivot(
        args,
        cx,
        &Places {
            columns: None,
            values: 1,
            headers: 3,
            row: (4, 5),
            column: (NOWHERE, NOWHERE),
            filter: 6,
            relation: 7,
            whole: NOWHERE,
        },
    ))
}

/// `PIVOTBY(行の項目, 列の項目, 値, 関数, [見出し], [行の合計], [行の並べ替え], [列の合計], [列の並べ替え],
/// [絞り込み], [全体の取り方])`。
pub(super) fn pivotby(args: &[Expr], cx: &Context<'_>) -> Val {
    done(pivot(
        args,
        cx,
        &Places {
            columns: Some(1),
            values: 2,
            headers: 4,
            row: (5, 6),
            column: (7, 8),
            filter: 9,
            relation: NOWHERE,
            whole: 10,
        },
    ))
}

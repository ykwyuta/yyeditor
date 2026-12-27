//! ピボットテーブルの集計と、セルの並び。

use std::collections::HashMap;
use std::io;
use std::sync::Arc;

use yy_formula::wildcard_match;

use super::data::Data;
use super::err;
use super::formula::{ItemPlan, Plan};
use super::table::{Func, Item, Kind, Line, NEXT, PREV, SKIP, Show, Table, VALUES};
use crate::value::{CellError, Value};
use crate::xlsx::xml::Elem;

/// 組み合わせの数の上限。
const MAX_CELLS: usize = 4_000_000;
/// できあがりのセルの数の上限。
const MAX_OUT: u64 = 20_000_000;
const NONE: u32 = u32::MAX;

/// 途中の集計。
#[derive(Clone, Copy, Debug)]
struct Acc {
    /// 空でない値の数
    n: f64,
    nums: f64,
    sum: f64,
    mean: f64,
    m2: f64,
    min: f64,
    max: f64,
    prod: f64,
    err: Option<CellError>,
}

const ZERO: Acc = Acc {
    n: 0.0,
    nums: 0.0,
    sum: 0.0,
    mean: 0.0,
    m2: 0.0,
    min: f64::INFINITY,
    max: f64::NEG_INFINITY,
    prod: 1.0,
    err: None,
};

impl Acc {
    fn add(&mut self, k: &super::Key) {
        match k {
            super::Key::Blank => return,
            super::Key::Err(e) => {
                let known = CellError::ALL.iter().find(|c| c.text() == &**e);
                let e = *known.unwrap_or(&CellError::Value);
                self.err = self.err.or(Some(e));
            }
            _ => {}
        }
        self.n += 1.0;
        if let Some(x) = k.number() {
            self.nums += 1.0;
            self.sum += x;
            let d = x - self.mean;
            self.mean += d / self.nums;
            self.m2 += d * (x - self.mean);
            self.min = self.min.min(x);
            self.max = self.max.max(x);
            self.prod *= x;
        }
    }

    fn merge(&mut self, o: &Acc) {
        self.err = self.err.or(o.err);
        self.n += o.n;
        if o.nums == 0.0 {
            return;
        }
        let (a, b) = (self.nums, o.nums);
        let d = o.mean - self.mean;
        self.mean += d * b / (a + b);
        self.m2 += o.m2 + d * d * a * b / (a + b);
        self.nums += o.nums;
        self.sum += o.sum;
        self.min = self.min.min(o.min);
        self.max = self.max.max(o.max);
        self.prod *= o.prod;
    }

    /// 計算した値（どの集計方法でも、そのまま出る）。
    fn of(v: &Value, f: Func) -> Acc {
        let (x, err) = match v {
            Value::Number(x) => (*x, None),
            Value::Error(e) => (0.0, Some(*e)),
            _ => (0.0, Some(CellError::Value)),
        };
        let n = match f {
            Func::Count | Func::CountNums => x,
            _ => 1.0,
        };
        Acc {
            n,
            nums: n,
            sum: x,
            mean: x,
            m2: 0.0,
            min: x,
            max: x,
            prod: x,
            err,
        }
    }

    fn value(&self, f: Func) -> Value {
        if self.n == 0.0 && self.err.is_none() {
            return Value::Empty;
        }
        if let Some(e) = self
            .err
            .filter(|_| !matches!(f, Func::Count | Func::CountNums))
        {
            return Value::Error(e);
        }
        let n = self.nums;
        let per = |x: f64, d: f64| match d > 0.0 {
            true => Value::Number(x / d),
            false => Value::Error(CellError::Div0),
        };
        let root = |v: Value| match v {
            Value::Number(x) => Value::Number(x.sqrt()),
            v => v,
        };
        match f {
            Func::Sum => Value::Number(self.sum),
            Func::Count => Value::Number(self.n),
            Func::CountNums => Value::Number(n),
            Func::Average => per(self.sum, n),
            Func::Max | Func::Min | Func::Product if self.nums == 0.0 => Value::Number(0.0),
            Func::Max => Value::Number(self.max),
            Func::Min => Value::Number(self.min),
            Func::Product => Value::Number(self.prod),
            Func::Var => per(self.m2, n - 1.0),
            Func::VarP => per(self.m2, n),
            Func::StdDev => root(per(self.m2, n - 1.0)),
            Func::StdDevP => root(per(self.m2, n)),
        }
    }
}

struct Node {
    parent: u32,
    level: usize,
    item: u32,
    kids: Vec<u32>,
}

/// 行・列の項目の木（0 は全体）。
struct Tree {
    fields: Vec<usize>,
    nodes: Vec<Node>,
    at: HashMap<(u32, u32), u32>,
}

impl Tree {
    fn new(fields: Vec<usize>) -> Tree {
        Tree {
            fields,
            nodes: vec![Node {
                parent: NONE,
                level: 0,
                item: 0,
                kids: Vec::new(),
            }],
            at: HashMap::new(),
        }
    }

    fn down(&mut self, from: u32, item: u32) -> u32 {
        if let Some(&n) = self.at.get(&(from, item)) {
            return n;
        }
        let n = self.nodes.len() as u32;
        let level = self.nodes[from as usize].level + 1;
        self.nodes.push(Node {
            parent: from,
            level,
            item,
            kids: Vec::new(),
        });
        self.nodes[from as usize].kids.push(n);
        self.at.insert((from, item), n);
        n
    }

    fn up(&self, n: u32) -> impl Iterator<Item = u32> + '_ {
        std::iter::successors(Some(n), |&n| {
            let p = self.nodes[n as usize].parent;
            (p != NONE).then_some(p)
        })
    }

    /// `level` 番目の項目を変えたところ（なければ [`NONE`]）。
    fn swap(&self, n: u32, level: usize, item: u32) -> u32 {
        let mut path: Vec<u32> = self.up(n).map(|n| self.nodes[n as usize].item).collect();
        path.pop();
        path.reverse();
        if path.len() <= level {
            return NONE;
        }
        path[level] = item;
        path.iter()
            .try_fold(0, |a, &i| self.at.get(&(a, i)).copied())
            .unwrap_or(NONE)
    }
}

/// 集計の結果。
pub(super) struct Cube {
    rows: Tree,
    cols: Tree,
    cells: HashMap<(u32, u32), Vec<Acc>>,
    /// 計算フィールドの列（集計ごと。計算フィールドでなければ `None`）
    made: Vec<Option<usize>>,
    plan: Plan,
    sys: yy_numfmt::DateSystem,
}

/// 行・列（定義に書く形と、木の場所）。
pub(super) struct Placed {
    pub line: Line,
    pub node: u32,
    /// 値を出す
    pub shown: bool,
}

/// 絞り込みの条件（項目ごとに、残すか）。
fn caption_test(kind: &str, e: &Elem, text: &str) -> Option<bool> {
    let (a, b) = (e.str("stringValue1"), e.str("stringValue2"));
    let t = text.to_lowercase();
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let like = |p: String| wildcard_match(&p, &t);
    let cmp = |o: &str| crate::query::cmp_values(&Value::text(&t), &Value::text(o));
    Some(match kind {
        "captionEqual" => like(a),
        "captionNotEqual" => !like(a),
        "captionBeginsWith" => like(format!("{a}*")),
        "captionNotBeginsWith" => !like(format!("{a}*")),
        "captionEndsWith" => like(format!("*{a}")),
        "captionNotEndsWith" => !like(format!("*{a}")),
        "captionContains" => like(format!("*{a}*")),
        "captionNotContains" => !like(format!("*{a}*")),
        "captionGreaterThan" => cmp(&a).is_gt(),
        "captionGreaterThanOrEqual" => cmp(&a).is_ge(),
        "captionLessThan" => cmp(&a).is_lt(),
        "captionLessThanOrEqual" => cmp(&a).is_le(),
        "captionBetween" => cmp(&a).is_ge() && cmp(&b).is_le(),
        "captionNotBetween" => cmp(&a).is_lt() || cmp(&b).is_gt(),
        _ => return None,
    })
}

fn descend<'a>(e: &'a Elem, name: &str) -> Option<&'a Elem> {
    if e.name == name {
        return Some(e);
    }
    e.kids.iter().find_map(|k| descend(k, name))
}

/// 数の条件（`customFilters`）。
fn custom(e: &Elem) -> Option<impl Fn(f64) -> bool> {
    let c = descend(e, "customFilters")?;
    let and = c.on("and");
    let tests: Vec<(String, f64)> = c
        .kids
        .iter()
        .filter_map(|k| Some((k.str("operator"), k.str("val").parse().ok()?)))
        .collect();
    (!tests.is_empty()).then_some(move |x: f64| {
        let hit = |(op, v): &(String, f64)| match &**op {
            "greaterThan" => x > *v,
            "greaterThanOrEqual" => x >= *v,
            "lessThan" => x < *v,
            "lessThanOrEqual" => x <= *v,
            "notEqual" => x != *v,
            _ => x == *v,
        };
        match and {
            true => tests.iter().all(hit),
            false => tests.iter().any(hit),
        }
    })
}

type Columns = HashMap<usize, Vec<u32>>;
/// 集計の値での絞り込み（列・種類・定義）。
type Measured<'a> = Vec<(usize, String, &'a Elem)>;

/// 項目の絞り込みで残す行と、使う列の項目の番号。
pub(super) fn kept<'a>(t: &'a Table, d: &Data) -> io::Result<(Vec<bool>, Columns, Measured<'a>)> {
    let mut keep = vec![true; d.rows];
    let columns: HashMap<usize, Vec<u32>> = {
        let mut need: Vec<usize> = t
            .rows
            .iter()
            .chain(&t.cols)
            .filter_map(|&f| usize::try_from(f).ok())
            .collect();
        need.extend(t.pages.iter().map(|p| p.field));
        need.extend((0..t.fields.len()).filter(|&f| t.fields[f].items.iter().any(|i| i.hidden)));
        need.into_iter().map(|f| (f, d.column(f))).collect()
    };
    for (&f, col) in &columns {
        let fd = &t.fields[f];
        let page = t.pages.iter().find(|p| p.field == f);
        let mut on = vec![true; d.cols[f].keys().len().max(1)];
        for (i, x) in fd.items.iter().enumerate() {
            if let Some(o) = on.get_mut(x.x as usize) {
                *o = match page.and_then(|p| p.item) {
                    Some(p) => p as usize == i,
                    None => !x.hidden,
                };
            }
        }
        if on.iter().any(|o| !o) {
            for (k, &x) in keep.iter_mut().zip(col) {
                *k &= on.get(x as usize).copied().unwrap_or(true);
            }
        }
    }
    let mut measured = Vec::new();
    for e in &t.filters {
        let kind = e.str("type");
        let Some(f) = e
            .str("fld")
            .parse::<usize>()
            .ok()
            .filter(|f| *f < t.fields.len())
        else {
            continue;
        };
        if kind.starts_with("caption") {
            let on: Vec<Option<bool>> = (0..t.fields[f].items.len() as u32)
                .map(|i| caption_test(&kind, e, &t.item_name(d, f, i)))
                .collect();
            if on.contains(&None) {
                return err(&format!("絞り込みの条件（{kind}）には対応していません"));
            }
            let mut by = vec![true; d.cols[f].keys().len()];
            for (i, on) in t.fields[f].items.iter().zip(on) {
                if let Some(b) = by.get_mut(i.x as usize) {
                    *b = on == Some(true);
                }
            }
            for (k, x) in keep.iter_mut().zip(d.column(f)) {
                *k &= by.get(x as usize).copied().unwrap_or(true);
            }
        } else if kind.starts_with("value") || matches!(&*kind, "count" | "percent" | "sum") {
            measured.push((f, kind, e));
        } else {
            // 日付の範囲（決まった期間は、書かれている始まりと終わりで比べる）
            let range = descend(e, "dynamicFilter").and_then(|x| {
                let a: f64 = x.str("val").parse().ok()?;
                Some((a, x.str("maxVal").parse::<f64>().ok()?))
            });
            let test: Box<dyn Fn(f64) -> bool> = match (custom(e), range) {
                (Some(t), _) => Box::new(t),
                (_, Some((a, b))) => Box::new(move |x| x >= a && x < b),
                _ => return err(&format!("絞り込みの条件（{kind}）には対応していません")),
            };
            let base = d.cols[f].group.as_ref().map_or(f, |g| g.base);
            let whole = descend(e, "pivotFilter").is_some_and(|p| p.on("useWholeDay"));
            let c = &d.cols[base];
            for (r, k) in keep.iter_mut().enumerate() {
                let n = c.key(r).number();
                let n = if whole { n.map(f64::floor) } else { n };
                *k = *k && n.is_some_and(&test);
            }
        }
    }
    Ok((keep, columns, measured))
}

impl Cube {
    pub(super) fn new(t: &Table, d: &Data) -> io::Result<Cube> {
        let made: Vec<Option<usize>> = (t.values.iter())
            .map(|v| d.cols[v.field].formula.is_some().then_some(v.field))
            .collect();
        let plan = Plan::new(d, made.iter().copied().flatten());
        let (keep, columns, measured) = kept(t, d)?;
        // 項目の番号 → 並びの位置
        let real = |v: &[i32]| -> Vec<usize> {
            v.iter().filter_map(|&f| usize::try_from(f).ok()).collect()
        };
        let mut cube = Cube {
            rows: Tree::new(real(&t.rows)),
            cols: Tree::new(real(&t.cols)),
            cells: HashMap::new(),
            made,
            plan,
            sys: d.sys,
        };
        let place = |f: usize| -> Vec<u32> {
            let n = d.cols[f].keys().len();
            let mut p = vec![NONE; n];
            for (i, x) in t.fields[f].items.iter().enumerate() {
                if let Some(p) = p.get_mut(x.x as usize) {
                    *p = i as u32;
                }
            }
            p
        };
        let steps = |tree: &Tree| -> Vec<(Vec<u32>, usize)> {
            tree.fields.iter().map(|&f| (place(f), f)).collect()
        };
        let (rs, cs) = (steps(&cube.rows), steps(&cube.cols));
        let walk = |tree: &mut Tree, steps: &[(Vec<u32>, usize)], r: usize| {
            steps.iter().try_fold(0, |at, (place, f)| {
                let i = place.get(columns[f][r] as usize).copied().unwrap_or(NONE);
                (i != NONE).then(|| tree.down(at, i))
            })
        };
        // 計算フィールドの使う列の合計は、集計の後ろに続ける
        let more = cube.plan.sums.iter().map(|f| &d.cols[*f]);
        let own = t.values.iter().map(|v| &d.cols[v.field]);
        let values: Vec<&super::data::Col> = own.chain(more).collect();
        // まとめた列の集計は、もとの列の値で
        let values: Vec<&super::data::Col> = values
            .into_iter()
            .map(|c| c.group.as_ref().map_or(c, |g| &d.cols[g.base]))
            .collect();
        for r in (0..d.rows).filter(|&r| keep[r]) {
            let (Some(a), Some(b)) = (walk(&mut cube.rows, &rs, r), walk(&mut cube.cols, &cs, r))
            else {
                continue;
            };
            let cell = cube
                .cells
                .entry((a, b))
                .or_insert_with(|| vec![ZERO; values.len()]);
            for (c, acc) in values.iter().zip(cell) {
                acc.add(c.key(r));
            }
            if cube.cells.len() > MAX_CELLS {
                return err("項目の組み合わせが多すぎます。置く列を減らしてください");
            }
        }
        let leaves = std::mem::take(&mut cube.cells);
        // 足す順を決めておく（小数の端数が、実行のたびに変わらないように）
        let mut leaves: Vec<_> = leaves.into_iter().collect();
        leaves.sort_unstable_by_key(|l| l.0);
        cube.made_items(t, d, &mut leaves)?;
        cube.roll(&leaves)?;
        for (f, kind, e) in measured {
            let on_rows = cube.rows.fields.contains(&f);
            if !on_rows && !cube.cols.fields.contains(&f) {
                continue;
            }
            let off = cube.dropped(t, on_rows, f, &kind, e)?;
            leaves.retain(|((a, b), _)| {
                let tree = if on_rows { &cube.rows } else { &cube.cols };
                !tree
                    .up(if on_rows { *a } else { *b })
                    .any(|n| off.contains(&n))
            });
            cube.roll(&leaves)?;
        }
        Ok(cube)
    }

    /// 計算アイテムの行・列を足す（書いてある順に。後の式は、前の式の結果も使う）。
    fn made_items(
        &mut self,
        t: &Table,
        d: &Data,
        leaves: &mut Vec<((u32, u32), Vec<Acc>)>,
    ) -> io::Result<()> {
        for m in &d.made {
            let on_rows = self.rows.fields.contains(&m.field);
            let tree = if on_rows {
                &mut self.rows
            } else {
                &mut self.cols
            };
            let Some(level) = tree.fields.iter().position(|f| *f == m.field) else {
                continue;
            };
            let items = &t.fields[m.field].items;
            let place = |x: u32| items.iter().position(|i| i.x == x).map(|i| i as u32);
            let Some(own) = place(m.x).filter(|i| !items[*i as usize].hidden) else {
                continue;
            };
            let plan = ItemPlan::new(t, d, m);
            let used: Vec<u32> = plan
                .used
                .iter()
                .map(|x| place(*x).unwrap_or(NONE))
                .collect();
            let at: HashMap<(u32, u32), usize> =
                leaves.iter().enumerate().map(|(i, l)| (l.0, i)).collect();
            // ほかの列の項目の組み合わせごとに 1 つ
            let mut seen = std::collections::HashSet::new();
            let mut new: Vec<((u32, u32), Vec<Acc>)> = Vec::new();
            for ((a, b), v) in leaves.iter() {
                let (n, other) = if on_rows { (*a, *b) } else { (*b, *a) };
                let mut path: Vec<u32> = tree.up(n).map(|n| tree.nodes[n as usize].item).collect();
                path.pop();
                path.reverse();
                path[level] = own;
                let to = path.iter().fold(0, |at, i| tree.down(at, *i));
                let key = if on_rows { (to, other) } else { (other, to) };
                if !seen.insert(key) || at.contains_key(&key) {
                    continue;
                }
                let from: Vec<Option<usize>> = used
                    .iter()
                    .map(|i| {
                        let n = tree.swap(to, level, *i);
                        let key = if on_rows { (n, other) } else { (other, n) };
                        at.get(&key).copied()
                    })
                    .collect();
                let accs = (0..v.len()).map(|k| {
                    if self.made.get(k).is_some_and(Option::is_some) {
                        return ZERO;
                    }
                    let func = t.values.get(k).map_or(Func::Sum, |v| v.func);
                    let vals: Vec<Value> = from
                        .iter()
                        .map(|i| i.map_or(Value::Empty, |i| leaves[i].1[k].value(func)))
                        .collect();
                    Acc::of(&plan.value(&vals, self.sys), func)
                });
                new.push((key, accs.collect()));
                if leaves.len() + new.len() > MAX_CELLS {
                    return err("項目の組み合わせが多すぎます。置く列を減らしてください");
                }
            }
            leaves.extend(new);
        }
        Ok(())
    }

    /// 集計 `v` の値（表示方法は合わせない）。
    fn own(&self, cell: &[Acc], v: usize, func: Func) -> Value {
        match self.made.get(v).copied().flatten() {
            Some(f) => {
                let sums = &cell[self.made.len()..];
                let sums: Vec<Value> = sums.iter().map(|a| a.value(Func::Sum)).collect();
                self.plan.value(f, &sums, self.sys)
            }
            None => cell[v].value(func),
        }
    }

    fn roll(&mut self, leaves: &[((u32, u32), Vec<Acc>)]) -> io::Result<()> {
        self.cells.clear();
        for ((a, b), v) in leaves {
            for r in self.rows.up(*a) {
                for c in self.cols.up(*b) {
                    let cell = self
                        .cells
                        .entry((r, c))
                        .or_insert_with(|| vec![ZERO; v.len()]);
                    cell.iter_mut().zip(v).for_each(|(x, y)| x.merge(y));
                }
            }
            if self.cells.len() > MAX_CELLS * 2 {
                return err("項目の組み合わせが多すぎます。置く列を減らしてください");
            }
        }
        Ok(())
    }

    /// 値の条件で落ちる項目。
    fn dropped(
        &self,
        t: &Table,
        on_rows: bool,
        f: usize,
        kind: &str,
        e: &Elem,
    ) -> io::Result<std::collections::HashSet<u32>> {
        let tree = if on_rows { &self.rows } else { &self.cols };
        let level = tree.fields.iter().position(|x| *x == f).unwrap_or(0);
        let m = e.str("iMeasureFld").parse::<usize>().unwrap_or(0);
        if m >= t.values.len() {
            return err("絞り込みに使う集計がありません");
        }
        let func = t.values.get(m).map_or(Func::Sum, |v| v.func);
        let num = |n: u32| {
            let k = if on_rows { (n, 0) } else { (0, n) };
            match self.cells.get(&k).map(|c| self.own(c, m, func)) {
                Some(Value::Number(x)) => Some(x),
                _ => None,
            }
        };
        let live = |n: &u32| num(*n).is_some();
        let mut off = std::collections::HashSet::new();
        for p in tree.nodes.iter().filter(|n| n.level == level) {
            let kids: Vec<u32> = p.kids.clone();
            if kind.starts_with("value") {
                let Some(test) = custom(e) else {
                    return err(&format!("絞り込みの条件（{kind}）には対応していません"));
                };
                off.extend(kids.into_iter().filter(|&k| !num(k).is_some_and(&test)));
                continue;
            }
            let Some(top) = descend(e, "top10") else {
                return err("上位・下位の条件が読めません");
            };
            let n: f64 = top.str("val").parse().unwrap_or(10.0);
            let bottom = top.tag().flag("top") == Some(false);
            let mut list: Vec<(f64, u32)> = kids
                .iter()
                .filter(|k| live(k))
                .filter_map(|&k| Some((num(k)?, k)))
                .collect();
            list.sort_by(|a, b| match bottom {
                true => a.0.total_cmp(&b.0),
                false => b.0.total_cmp(&a.0),
            });
            let total: f64 = list.iter().map(|x| x.0).sum();
            let limit = match kind {
                "percent" => total * n / 100.0,
                _ => n,
            };
            let mut keep = 0;
            let mut sum = 0.0;
            while keep < list.len() {
                // 同じ値は、いっしょに残す
                let tie = keep > 0 && list[keep].0 == list[keep - 1].0;
                let more = match kind {
                    "count" => (keep as f64) < limit,
                    _ => sum < limit,
                };
                if !more && !tie {
                    break;
                }
                sum += list[keep].0;
                keep += 1;
            }
            let on: Vec<u32> = list[..keep].iter().map(|x| x.1).collect();
            off.extend(kids.into_iter().filter(|k| !on.contains(k)));
        }
        Ok(off)
    }

    /// 値の表示方法も合わせた値。
    pub(super) fn value(&self, t: &Table, r: u32, c: u32, v: usize, func: Option<Func>) -> Value {
        let vf = &t.values[v];
        let func = func.unwrap_or(vf.func);
        let get = |r: u32, c: u32| match self.cells.get(&(r, c)).map(|a| self.own(a, v, func)) {
            Some(v) => v,
            None => Value::Empty,
        };
        let now = get(r, c);
        let num = |v: Value| match v {
            Value::Number(n) => Some(n),
            _ => None,
        };
        let ratio = |whole: Value| match (&now, num(whole)) {
            (Value::Error(_), _) => now.clone(),
            (_, Some(w)) if w != 0.0 => Value::Number(num(now.clone()).unwrap_or(0.0) / w),
            (Value::Empty, _) => Value::Empty,
            _ => Value::Error(CellError::Div0),
        };
        let parent = |tree: &Tree, n: u32| match tree.nodes[n as usize].parent {
            NONE => n,
            p => p,
        };
        match vf.show {
            Show::Normal | Show::Other => now,
            Show::Total => ratio(get(0, 0)),
            Show::Row => ratio(get(r, 0)),
            Show::Col => ratio(get(0, c)),
            Show::ParentRow => ratio(get(parent(&self.rows, r), c)),
            Show::ParentCol => ratio(get(r, parent(&self.cols, c))),
            Show::Index => {
                let all = [get(0, 0), get(r, 0), get(0, c)].map(num);
                match (num(now), all) {
                    (Some(x), [Some(t), Some(a), Some(b)]) if a * b != 0.0 => {
                        Value::Number(x * t / (a * b))
                    }
                    (None, _) => Value::Empty,
                    _ => Value::Error(CellError::Div0),
                }
            }
            Show::RunTotal | Show::Difference | Show::PercentDiff | Show::Percent => {
                let on_rows = self.rows.fields.contains(&vf.base_field);
                let tree = if on_rows { &self.rows } else { &self.cols };
                let Some(level) = tree.fields.iter().position(|f| *f == vf.base_field) else {
                    return Value::Error(CellError::NA);
                };
                let n = if on_rows { r } else { c };
                let at = |item: u32| match (tree.swap(n, level, item), on_rows) {
                    (NONE, _) => Value::Empty,
                    (k, true) => get(k, c),
                    (k, false) => get(r, k),
                };
                let path: Vec<u32> = tree.up(n).collect();
                // 基準の列より上の小計・総計には出さない
                if path.len() < level + 2 {
                    return match vf.show {
                        Show::Percent => match num(now) {
                            Some(_) => Value::Number(1.0),
                            None => Value::Empty,
                        },
                        _ => Value::Empty,
                    };
                }
                let own = path[path.len() - level - 2];
                let item = tree.nodes[own as usize].item;
                let sibs = self.sorted(t, on_rows, tree.nodes[own as usize].parent);
                let items: Vec<u32> = sibs.iter().map(|s| tree.nodes[*s as usize].item).collect();
                let here = items.iter().position(|i| *i == item).unwrap_or(0);
                if vf.show == Show::RunTotal {
                    let all = items[..=here].iter().filter_map(|i| num(at(*i)));
                    return Value::Number(all.sum());
                }
                let base = match vf.base_item {
                    PREV => here.checked_sub(1).map(|i| items[i]),
                    NEXT => items.get(here + 1).copied(),
                    i => Some(i),
                };
                let Some(base) = base else {
                    return match vf.show {
                        Show::Percent => Value::Number(1.0),
                        _ => Value::Empty,
                    };
                };
                if base == item && vf.show != Show::Percent {
                    return Value::Empty;
                }
                let b = num(at(base));
                let x = num(now);
                match (vf.show, x, b) {
                    (_, None, None) => Value::Empty,
                    (Show::Difference, x, b) => Value::Number(x.unwrap_or(0.0) - b.unwrap_or(0.0)),
                    (_, _, None | Some(0.0)) => Value::Error(CellError::Null),
                    (Show::Percent, x, Some(b)) => Value::Number(x.unwrap_or(0.0) / b),
                    (_, x, Some(b)) => Value::Number((x.unwrap_or(0.0) - b) / b),
                }
            }
        }
    }

    /// 並べた子（値のあるもの）。
    fn sorted(&self, t: &Table, on_rows: bool, n: u32) -> Vec<u32> {
        let tree = if on_rows { &self.rows } else { &self.cols };
        let node = &tree.nodes[n as usize];
        let key = |n: u32| if on_rows { (n, 0) } else { (0, n) };
        let mut kids: Vec<u32> = node
            .kids
            .iter()
            .copied()
            .filter(|k| self.cells.contains_key(&key(*k)))
            .collect();
        kids.sort_by_key(|k| tree.nodes[*k as usize].item);
        let Some(f) = tree.fields.get(node.level).map(|f| &t.fields[*f]) else {
            return kids;
        };
        if let (Some(desc), Some(by)) = (f.sort, f.sort_by)
            && let Some(v) = t.values.get(by as usize)
        {
            let of = |k: &u32| {
                let (r, c) = key(*k);
                self.cells
                    .get(&(r, c))
                    .map_or(Value::Empty, |a| self.own(a, by as usize, v.func))
            };
            let mut list: Vec<(Value, u32)> = kids.iter().map(|k| (of(k), *k)).collect();
            list.sort_by(|a, b| {
                let o = crate::query::cmp_values(&a.0, &b.0);
                if desc { o.reverse() } else { o }
            });
            kids = list.into_iter().map(|x| x.1).collect();
        }
        kids
    }

    /// 行・列の並び。
    pub(super) fn lines(&self, t: &Table, on_rows: bool) -> Vec<Placed> {
        let axis = if on_rows { &t.rows } else { &t.cols };
        let real = axis.iter().filter(|f| **f != VALUES).count();
        let vals = axis.iter().position(|f| *f == VALUES);
        let mut w = Walk {
            cube: self,
            t,
            axis,
            on_rows,
            vals,
            last_real: axis.iter().rposition(|f| *f != VALUES),
            open: None,
            value: 0,
            out: Vec::new(),
        };
        if axis.is_empty() {
            return vec![w.placed(Kind::Data, 0, Vec::new(), 0, true)];
        }
        w.walk(0, 0);
        let grand = if on_rows { t.grand_row } else { t.grand_col };
        if grand && real > 0 && self.cells.contains_key(&(0, 0)) {
            let n = if vals.is_some() { t.values.len() } else { 1 };
            for i in 0..n {
                w.value = i as u32;
                let p = w.placed(Kind::Grand, 0, vec![0], 0, true);
                w.out.push(p);
            }
        }
        w.out
    }

    pub(super) fn check(&self, rows: usize, cols: usize) -> io::Result<()> {
        if rows as u64 * cols as u64 > MAX_OUT {
            return err("ピボットテーブルが大きくなりすぎます。置く列を減らしてください");
        }
        Ok(())
    }
}

struct Walk<'a> {
    cube: &'a Cube,
    t: &'a Table,
    axis: &'a [i32],
    on_rows: bool,
    vals: Option<usize>,
    last_real: Option<usize>,
    /// まだ書いていない項目（始まりの段と、番号）
    open: Option<(usize, Vec<u32>)>,
    value: u32,
    out: Vec<Placed>,
}

impl Walk<'_> {
    fn placed(&self, kind: Kind, same: usize, xs: Vec<u32>, node: u32, shown: bool) -> Placed {
        Placed {
            line: Line {
                kind,
                same: same as u32,
                value: self.value,
                xs,
            },
            node,
            shown,
        }
    }

    fn emit(&mut self, node: u32, shown: bool) {
        let (same, xs) = self.open.take().unwrap_or_default();
        let p = self.placed(Kind::Data, same, xs, node, shown);
        self.out.push(p);
    }

    fn push(&mut self, level: usize, x: u32) {
        match &mut self.open {
            Some(o) => o.1.push(x),
            None => self.open = Some((level, vec![x])),
        }
    }

    fn outline(&self, level: usize) -> bool {
        self.on_rows
            && match usize::try_from(self.axis[level]) {
                Ok(f) => self.t.fields[f].outline,
                Err(_) => self.t.outline && !self.t.compact,
            }
    }

    fn walk(&mut self, level: usize, node: u32) {
        let last = level + 1 == self.axis.len();
        let deeper = self.vals.is_some_and(|v| v > level);
        if self.vals == Some(level) {
            for i in 0..self.t.values.len() {
                self.value = i as u32;
                self.push(level, i as u32);
                if last {
                    self.emit(node, true);
                } else {
                    if self.outline(level) {
                        self.emit(node, false);
                    }
                    self.walk(level + 1, node);
                }
            }
            self.value = 0;
            return;
        }
        let f = &self.t.fields[self.axis[level] as usize];
        let tree = if self.on_rows {
            &self.cube.rows
        } else {
            &self.cube.cols
        };
        let end = self.last_real == Some(level);
        for k in self.cube.sorted(self.t, self.on_rows, node) {
            let x = tree.nodes[k as usize].item;
            let closed = !end && f.items.get(x as usize).is_some_and(|i: &Item| i.closed);
            self.push(level, x);
            if last || closed && !deeper {
                self.emit(k, true);
            } else if closed {
                // 中を飛ばして、「値」だけを並べる
                let v = self.vals.unwrap_or(level);
                if self.outline(level) {
                    self.emit(k, false);
                } else {
                    (level + 1..v).for_each(|l| self.push(l, SKIP));
                }
                for i in 0..self.t.values.len() {
                    self.value = i as u32;
                    self.push(v, i as u32);
                    self.emit(k, true);
                }
                self.value = 0;
            } else {
                let subs = f.subs();
                let mut on_top = false;
                if self.outline(level) {
                    on_top = f.sub_top && f.funcs.is_empty() && f.subtotal && !deeper && !end;
                    self.emit(k, on_top);
                }
                self.walk(level + 1, k);
                if !end && !on_top {
                    for s in subs {
                        let n = if deeper { self.t.values.len() } else { 1 };
                        let old = self.value;
                        for i in 0..n {
                            if deeper {
                                self.value = i as u32;
                            }
                            let p = self.placed(Kind::Sub(s), level, vec![x], k, true);
                            self.out.push(p);
                        }
                        self.value = old;
                    }
                }
            }
            if f.blank_line && !end && self.on_rows {
                let p = self.placed(Kind::Blank, level, vec![x], k, false);
                self.out.push(p);
            }
        }
    }
}

/// ラベルのセル。
pub(super) struct Label {
    /// 左上からの位置
    pub at: (u64, u32),
    pub value: Value,
    pub fmt: Option<Arc<str>>,
    /// 左にそろえる段
    pub indent: Option<u8>,
}

impl Table {
    /// 行のラベルの、段ごとの列とずらす幅。
    pub fn columns(&self) -> (Vec<(u32, u8)>, u32) {
        let mut out = Vec::new();
        let (mut col, mut indent) = (0, 0u8);
        for (i, &f) in self.rows.iter().enumerate() {
            out.push((col, indent));
            let joined =
                usize::try_from(f).is_ok_and(|f| self.fields[f].compact && self.fields[f].outline);
            if joined && i + 1 < self.rows.len() {
                indent = indent.saturating_add(1);
            } else {
                col += 1;
                indent = 0;
            }
        }
        (out, col)
    }

    /// セルに出すラベル。範囲の大きさ（見出しの行・ラベルの列）も入れ直す。
    pub(super) fn labels_of(&mut self, d: &Data) -> Vec<Label> {
        let (places, mut width) = self.columns();
        let many = self.values.len() > 1;
        let only = self.cols == [VALUES];
        self.head = match self.cols.is_empty() || only {
            true => 1,
            false => self.cols.len() as u64 + 1,
        };
        if self.rows.is_empty() && !many && !self.cols.is_empty() {
            width = 1;
        }
        self.labels = width;
        let t = &*self;
        let mut out: Vec<Label> = Vec::new();
        let text = |at: (u64, u32), v: Arc<str>| Label {
            at,
            value: Value::Text(v),
            fmt: None,
            indent: None,
        };
        let name = |i: u32| {
            t.values
                .get(i as usize)
                .map_or_else(|| "".into(), |v| v.name.clone())
        };
        // 見出し
        let heads = t.heads();
        for (i, &f) in t.rows.iter().enumerate() {
            let (c, indent) = places[i];
            if indent > 0 || !heads {
                continue;
            }
            let v = match i == 0 && t.compact {
                true => t.root_text("rowHeaderCaption", "行ラベル"),
                false => t.caption(f, d),
            };
            out.push(text((t.head - 1, c), v));
        }
        if t.cols.is_empty() {
            if !t.values.is_empty() && !many {
                out.push(text((0, width), name(0)));
            }
        } else if !only {
            if !many && !t.rows.is_empty() && !t.values.is_empty() {
                out.push(text((0, 0), name(0)));
            }
            if !heads {
            } else if t.compact {
                out.push(text(
                    (0, width),
                    t.root_text("colHeaderCaption", "列ラベル"),
                ));
            } else {
                for (i, &f) in t.cols.iter().enumerate() {
                    out.push(text((0, width + i as u32), t.caption(f, d)));
                }
            }
        }
        if t.rows.is_empty() && !many && !t.cols.is_empty() {
            out.push(text((t.head, 0), name(0)));
        }
        // 項目
        let item = |f: i32, x: u32| -> (Value, Option<Arc<str>>) {
            if x == SKIP {
                return (Value::Empty, None);
            }
            let Ok(f) = usize::try_from(f) else {
                return (Value::Text(name(x)), None);
            };
            let named = t.fields[f]
                .items
                .get(x as usize)
                .is_some_and(|i| i.name.is_some());
            let k = t.key(d, f, x);
            match k.number().filter(|_| !named) {
                Some(n) => {
                    let fmt = t.fields[f].fmt.clone().or_else(|| d.cols[f].fmt.clone());
                    (Value::Number(n), fmt)
                }
                None => (Value::Text(t.item_name(d, f, x)), None),
            }
        };
        let word = |f: i32, x: u32| -> Arc<str> {
            match usize::try_from(f) {
                Ok(f) => t.item_name(d, f, x),
                Err(_) => name(x),
            }
        };
        let other = |axis: &[i32], l: &Line| -> Value {
            let deep = |at: usize| {
                axis.iter()
                    .rposition(|f| *f == VALUES)
                    .is_some_and(|v| v >= at)
            };
            Value::Text(match l.kind {
                Kind::Grand if deep(0) => format!("全体の {}", name(l.value)).into(),
                Kind::Grand => t.root_text("grandTotalCaption", "総計"),
                Kind::Sub(s) => {
                    let level = l.same as usize;
                    let w = word(axis[level], l.xs.first().copied().unwrap_or(0));
                    match (s, deep(level)) {
                        (Some(s), _) => format!("{w} {}", s.name()).into(),
                        (None, true) => format!("{w} {}", name(l.value)).into(),
                        (None, false) => format!("{w} 集計").into(),
                    }
                }
                _ => "".into(),
            })
        };
        let paths = super::table::paths(&t.row_lines);
        for (r, (l, path)) in t.row_lines.iter().zip(&paths).enumerate() {
            let row = t.head + r as u64;
            let mut put = |level: usize, (value, fmt): (Value, Option<Arc<str>>)| {
                let Some(&(c, indent)) = places.get(level) else {
                    return;
                };
                let soft = match t.rows.get(level).map(|f| usize::try_from(*f)) {
                    Some(Ok(f)) => t.fields[f].compact,
                    _ => t.compact,
                };
                if !value.is_empty() {
                    out.push(Label {
                        at: (row, c),
                        value,
                        fmt,
                        indent: soft.then_some(indent),
                    });
                }
            };
            match l.kind {
                _ if t.rows.is_empty() => {}
                Kind::Blank => {}
                Kind::Data => {
                    let same = l.same as usize;
                    for (level, x) in path.iter().enumerate() {
                        let again = level < same
                            && usize::try_from(t.rows[level]).is_ok_and(|f| {
                                t.fields[f].fill_down
                                    && !(t.fields[f].compact && t.fields[f].outline)
                            });
                        if (level >= same || again) && level < t.rows.len() {
                            put(level, item(t.rows[level], *x));
                        }
                    }
                }
                Kind::Sub(_) => put(l.same as usize, (other(&t.rows, l), None)),
                Kind::Grand => put(0, (other(&t.rows, l), None)),
            }
        }
        if !t.cols.is_empty() {
            for (c, l) in t.col_lines.iter().enumerate() {
                let col = width + c as u32;
                let first = u64::from(!only);
                let mut put = |level: usize, (value, fmt): (Value, Option<Arc<str>>)| {
                    if !value.is_empty() {
                        out.push(Label {
                            at: (first + level as u64, col),
                            value,
                            fmt,
                            indent: None,
                        });
                    }
                };
                let same = l.same as usize;
                match l.kind {
                    Kind::Data => {
                        for (i, x) in l.xs.iter().enumerate() {
                            if let Some(&f) = t.cols.get(same + i) {
                                put(same + i, item(f, *x));
                            }
                        }
                    }
                    Kind::Grand => put(0, (other(&t.cols, l), None)),
                    _ => put(same, (other(&t.cols, l), None)),
                }
            }
        }
        out
    }
}

//! 条件付き書式の計算。

use std::collections::HashMap;
use std::sync::Arc;

use yy_formula::{Cell, Val, compare};

use super::{Axis, Bar, Direction, Icon, Icons, Kind, Limit, LimitKind, Op, Rule, shift_wrapped};
use crate::formula::{Evaluator, Formula};
use crate::style::{Rect, Rgb, Style};
use crate::{Context, Workbook};

/// 範囲の全体を見る規則で、読むセルの数の上限。
const MAX_CELLS: u64 = 20_000_000;

/// セルに付く条件付き書式。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Out {
    pub style: Style,
    pub bar: Option<BarOut>,
    pub icon: Option<Icon>,
    /// アイコンを使う規則がある（条件に合うアイコンがなくても、値を隠すことがある）
    pub hide_value: bool,
}

/// 描くデータバー（位置はセルの幅に対する割合）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarOut {
    pub from: f32,
    pub to: f32,
    pub color: Rgb,
    pub gradient: bool,
    pub border: Option<Rgb>,
    /// 軸の位置と色
    pub axis: Option<(f32, Rgb)>,
    /// 始まる側（色の濃い側）が右か
    pub from_right: bool,
}

/// 範囲の全体を見た結果。
#[derive(Clone, Debug)]
pub enum Stats {
    /// 使えない（数値がない・大きすぎる）
    None,
    /// この値以上（上位）・以下（下位）
    Cut(f64),
    /// 平均と標準偏差
    Mean(f64, f64),
    /// 値ごとの数
    Counts(Arc<HashMap<Key, u32>>),
    /// しきい値の数と、最小値・最大値
    Limits(Vec<Option<f64>>, f64, f64),
}

/// 重複を調べるときの値。文字列は大文字・小文字を区別せず、数値に見える文字列は数値と同じとみなす。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Num(u64),
    Text(Box<str>),
    Bool(bool),
    Err(u8),
}

impl Key {
    fn new(c: Cell<'_>) -> Key {
        match c {
            Cell::Num(n) => Key::num(n),
            Cell::Text(t) => match t.trim().parse::<f64>() {
                Ok(n) if n.is_finite() => Key::num(n),
                _ => Key::Text(t.to_lowercase().into()),
            },
            Cell::Bool(b) => Key::Bool(b),
            Cell::Err(e) => Key::Err(e.code()),
            Cell::Empty => Key::Text("".into()),
        }
    }

    fn num(n: f64) -> Key {
        // -0 と 0 は同じ
        Key::Num((n + 0.0).to_bits())
    }
}

/// 1 つのシートの条件付き書式。ブックが変わったら作り直す。
pub struct View {
    book: Workbook,
    sheet: usize,
    stats: HashMap<usize, Arc<Stats>>,
    cells: HashMap<(u64, u32), Arc<Out>>,
}

impl View {
    pub fn new(book: &Workbook, sheet: usize) -> View {
        View {
            book: book.clone(),
            sheet,
            stats: HashMap::new(),
            cells: HashMap::new(),
        }
    }

    pub fn sheet(&self) -> usize {
        self.sheet
    }

    fn rules(&self) -> &[Rule] {
        &self.book.sheets[self.sheet].conds
    }

    /// `area` のセルを計算するのに範囲の全体を読む必要があり、まだ読んでいない規則と、読むセルの数。
    pub fn missing(&self, area: &Rect) -> (Vec<usize>, u64) {
        let (rows, cols) = self.book.sheets[self.sheet].source_extent();
        let mut n = 0u64;
        let list: Vec<usize> = self
            .rules()
            .iter()
            .enumerate()
            .filter(|(i, r)| {
                !matches!(r.kind, Kind::Cell(..) | Kind::Formula(..))
                    && !self.stats.contains_key(i)
                    && r.ranges.iter().any(|x| x.intersects(area))
            })
            .map(|(i, r)| {
                n = n.saturating_add(size(r, rows, cols));
                i
            })
            .collect();
        (list, n)
    }

    /// 範囲の全体を読む規則を計算する（ほかのスレッドで呼べる）。
    pub fn read(&self, ctx: &Context, rules: &[usize]) -> Vec<(usize, Arc<Stats>)> {
        let e = Evaluator::new(&self.book, ctx);
        rules
            .iter()
            .filter_map(|&i| Some((i, Arc::new(stats(&e, self.sheet, self.rules().get(i)?)))))
            .collect()
    }

    /// [`View::read`] の結果を受け取る。
    pub fn put(&mut self, stats: Vec<(usize, Arc<Stats>)>) {
        self.stats.extend(stats);
        self.cells.clear();
    }

    /// 計算だけをほかのスレッドでするための写し。
    pub fn copy(&self) -> View {
        View::new(&self.book, self.sheet)
    }

    /// `cells`（`area` の中のセル。絞り込み・並べ替えをしないときの行）を計算する。
    pub fn fill(&mut self, ctx: &Context, area: &Rect, cells: impl Iterator<Item = (u64, u32)>) {
        const KEEP: usize = 200_000;
        if self.cells.len() > KEEP {
            self.cells.clear();
        }
        let e = Evaluator::new(&self.book, ctx);
        let live: Vec<(usize, &Rule)> = self.book.sheets[self.sheet]
            .conds
            .iter()
            .enumerate()
            .filter(|(_, r)| r.ranges.iter().any(|x| x.intersects(area)))
            .collect();
        for (row, col) in cells {
            if self.cells.contains_key(&(row, col)) {
                continue;
            }
            let mut out = Out::default();
            let mut value = None;
            for &(i, r) in &live {
                if !r.contains(row, col) {
                    continue;
                }
                let v = value.get_or_insert_with(|| e.get(self.sheet, row, col));
                let hit = apply(
                    &e,
                    self.sheet,
                    r,
                    self.stats.get(&i),
                    (row, col),
                    v,
                    &mut out,
                );
                if hit && r.stop {
                    break;
                }
            }
            self.cells.insert((row, col), Arc::new(out));
        }
    }

    pub fn get(&self, row: u64, col: u32) -> Option<&Arc<Out>> {
        self.cells.get(&(row, col))
    }
}

/// 使っている範囲の中の、規則の範囲。
fn clipped(r: &Rule, rows: u64, cols: u32) -> impl Iterator<Item = Rect> + '_ {
    r.ranges
        .iter()
        .filter(move |x| x.top < rows && x.left < cols)
        .map(move |x| Rect {
            bottom: x.bottom.min(rows - 1),
            right: x.right.min(cols - 1),
            ..*x
        })
}

fn size(r: &Rule, rows: u64, cols: u32) -> u64 {
    clipped(r, rows, cols)
        .map(|x| (x.bottom - x.top + 1).saturating_mul(u64::from(x.right - x.left) + 1))
        .fold(0, u64::saturating_add)
}

fn stats(e: &Evaluator<'_>, sheet: usize, r: &Rule) -> Stats {
    let (rows, cols) = e.used(sheet);
    if size(r, rows, cols) > MAX_CELLS {
        return Stats::None;
    }
    let each = |f: &mut dyn FnMut(Cell<'_>)| {
        for x in clipped(r, rows, cols) {
            for c in x.left..=x.right {
                e.scan(sheet, c, x.top..x.bottom + 1, &mut |_, v| f(v));
            }
        }
    };
    if matches!(r.kind, Kind::Duplicate | Kind::Unique) {
        let mut map: HashMap<Key, u32> = HashMap::new();
        each(&mut |c| *map.entry(Key::new(c)).or_default() += 1);
        // 使っている範囲の外の空のセルも、空の文字列と同じとみなされる
        let all = r
            .ranges
            .iter()
            .map(|x| {
                (x.bottom - x.top)
                    .saturating_add(1)
                    .saturating_mul(u64::from(x.right - x.left) + 1)
            })
            .fold(0, u64::saturating_add);
        if all > size(r, rows, cols) {
            *map.entry(Key::new(Cell::Empty)).or_default() += 1;
        }
        return Stats::Counts(Arc::new(map));
    }
    let mut nums: Vec<f64> = Vec::new();
    let mut error = false;
    each(&mut |c| match c {
        Cell::Num(n) => nums.push(n),
        Cell::Err(_) => error = true,
        _ => {}
    });
    // 標準偏差は、エラーが 1 つでもあると決まらない
    let undefined = error && matches!(r.kind, Kind::Average { std_dev, .. } if std_dev > 0);
    if nums.is_empty() || undefined {
        return Stats::None;
    }
    match &r.kind {
        Kind::Top {
            rank,
            percent,
            bottom,
        } => {
            let n = nums.len();
            let k = if *percent {
                (n as f64 * f64::from(*rank) / 100.0) as usize
            } else {
                *rank as usize
            };
            let k = k.clamp(1, n) - 1;
            let at = if *bottom { k } else { n - 1 - k };
            let (_, v, _) = nums.select_nth_unstable_by(at, f64::total_cmp);
            Stats::Cut(*v)
        }
        Kind::Average { std_dev, .. } => {
            let n = nums.len() as f64;
            let mean = nums.iter().sum::<f64>() / n;
            let sd = if *std_dev > 0 {
                (nums.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>() / n).sqrt()
            } else {
                0.0
            };
            Stats::Mean(mean, sd)
        }
        _ => {
            let limits: Vec<&Limit> = match &r.kind {
                Kind::Scale(l) => l.iter().map(|l| &l.0).collect(),
                Kind::Bar(b) => vec![&b.min, &b.max],
                Kind::Icons(i) => i.limits.iter().collect(),
                _ => Vec::new(),
            };
            let low = nums.iter().copied().fold(f64::INFINITY, f64::min);
            let high = nums.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            if limits.iter().any(|l| l.kind == LimitKind::Percentile) {
                nums.sort_unstable_by(f64::total_cmp);
            }
            let at = r.origin();
            let list = limits.iter().map(|l| {
                let own = || number(&e.eval(sheet, at, &l.value.as_ref()?.expr));
                match l.kind {
                    LimitKind::Min => Some(low),
                    LimitKind::Max => Some(high),
                    LimitKind::AutoMin => Some(low.min(0.0)),
                    LimitKind::AutoMax => Some(high.max(0.0)),
                    LimitKind::Num | LimitKind::Formula => own(),
                    LimitKind::Percent => own().map(|p| low + (high - low) * p / 100.0),
                    LimitKind::Percentile => own().map(|p| percentile(&nums, p / 100.0)),
                }
            });
            Stats::Limits(list.collect(), low, high)
        }
    }
}

/// 小さい順に並んだ数の、`k`（0〜1）の位置の値。
fn percentile(nums: &[f64], k: f64) -> f64 {
    let at = k.clamp(0.0, 1.0) * (nums.len() - 1) as f64;
    let i = at.floor() as usize;
    let next = nums[(i + 1).min(nums.len() - 1)];
    nums[i] + (next - nums[i]) * (at - i as f64)
}

fn number(v: &Val) -> Option<f64> {
    match v {
        Val::Num(n) if n.is_finite() => Some(*n),
        Val::Empty => Some(0.0),
        Val::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    }
}

fn truthy(v: &Val) -> bool {
    match v {
        Val::Num(n) => *n != 0.0,
        Val::Bool(b) => *b,
        Val::Text(t) => t.eq_ignore_ascii_case("TRUE"),
        _ => false,
    }
}

/// 規則を当てる。条件に合えば `true`。
fn apply(
    e: &Evaluator<'_>,
    sheet: usize,
    r: &Rule,
    stats: Option<&Arc<Stats>>,
    at: (u64, u32),
    v: &Val,
    out: &mut Out,
) -> bool {
    let origin = r.origin();
    let (dr, dc) = (
        at.0 as i64 - origin.0 as i64,
        i64::from(at.1) - i64::from(origin.1),
    );
    let eval = |f: &Formula| {
        if (dr, dc) == (0, 0) {
            e.eval(sheet, at, &f.expr)
        } else {
            e.eval(sheet, at, &shift_wrapped(&f.expr, dr, dc))
        }
    };
    let hit = match (&r.kind, stats.map(|s| &**s)) {
        (Kind::Cell(op, a, b), _) => {
            let a = eval(a);
            let b = b.as_ref().map(eval).unwrap_or_default();
            cell_is(*op, v, &a, &b)
        }
        (Kind::Formula(f, _), _) => truthy(&eval(f)),
        (Kind::Top { bottom, .. }, Some(Stats::Cut(cut))) => match v {
            Val::Num(n) if *bottom => n <= cut,
            Val::Num(n) => n >= cut,
            _ => false,
        },
        (
            Kind::Average {
                below,
                equal,
                std_dev,
            },
            Some(Stats::Mean(mean, sd)),
        ) => match v {
            Val::Num(n) => {
                let d = sd * f64::from(*std_dev);
                let edge = if *below { mean - d } else { mean + d };
                // 標準偏差を使うときは、境目も含む
                ((*equal || *std_dev > 0) && *n == edge)
                    || if *below { *n < edge } else { *n > edge }
            }
            _ => false,
        },
        (kind @ (Kind::Duplicate | Kind::Unique), Some(Stats::Counts(map))) => {
            !matches!(v, Val::Empty) && {
                let n = map.get(&Key::new(v.cell())).copied().unwrap_or(1);
                (n > 1) == matches!(kind, Kind::Duplicate)
            }
        }
        (Kind::Scale(stops), Some(Stats::Limits(limits, ..))) => {
            if let Val::Num(n) = v
                && let Some(c) = scale(*n, stops, limits)
                && out.style.fill.is_none()
            {
                out.style.fill = Some(c);
            }
            return false;
        }
        (Kind::Bar(b), Some(Stats::Limits(limits, ..))) => {
            if let Val::Num(n) = v
                && out.bar.is_none()
            {
                out.bar = bar(*n, b, limits);
                out.hide_value |= !b.show_value;
            }
            return false;
        }
        (Kind::Icons(i), Some(Stats::Limits(limits, ..))) => {
            if let Val::Num(n) = v
                && out.icon.is_none()
            {
                out.icon = icon(*n, i, limits);
                out.hide_value |= !i.show_value;
            }
            return false;
        }
        _ => false,
    };
    if hit {
        // 優先する規則の書式が上
        let mut s = r.style.clone();
        s.apply(&out.style);
        out.style = s;
    }
    hit
}

fn cell_is(op: Op, v: &Val, a: &Val, b: &Val) -> bool {
    use std::cmp::Ordering::{Greater, Less};
    let Ok(x) = compare(v.cell(), a.cell()) else {
        return false;
    };
    match op {
        Op::Equal => x.is_eq(),
        Op::NotEqual => x.is_ne(),
        Op::Greater => x == Greater,
        Op::Less => x == Less,
        Op::GreaterEqual => x != Less,
        Op::LessEqual => x != Greater,
        Op::Between | Op::NotBetween => {
            let (Ok(y), Ok(order)) = (compare(v.cell(), b.cell()), compare(a.cell(), b.cell()))
            else {
                return false;
            };
            // 大小が逆でも、間とみなす
            let inside = if order == Greater {
                x != Greater && y != Less
            } else {
                x != Less && y != Greater
            };
            inside == (op == Op::Between)
        }
    }
}

fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let part = |k: u32| {
        let (x, y) = (f64::from(a >> k & 0xFF), f64::from(b >> k & 0xFF));
        ((x + (y - x) * t).round() as u32).min(255) << k
    };
    part(16) | part(8) | part(0)
}

fn scale(v: f64, stops: &[(Limit, Rgb)], limits: &[Option<f64>]) -> Option<Rgb> {
    let at: Vec<f64> = limits.iter().copied().collect::<Option<_>>()?;
    let (first, last) = (stops.first()?.1, stops.last()?.1);
    if v <= at[0] {
        return Some(first);
    }
    for (w, c) in at.windows(2).zip(stops.windows(2)) {
        if v < w[1] || (v == w[1] && w[1] > w[0]) {
            let t = if w[1] > w[0] {
                (v - w[0]) / (w[1] - w[0])
            } else {
                1.0
            };
            return Some(mix(c[0].1, c[1].1, t));
        }
    }
    Some(last)
}

fn bar(v: f64, b: &Bar, limits: &[Option<f64>]) -> Option<BarOut> {
    let (lo, hi) = (limits.first().copied()??, limits.get(1).copied()??);
    let (lo, hi) = (lo.min(hi), hi.max(lo));
    let v = v.clamp(lo, hi);
    let span = hi - lo;
    let negative = b.modern && v < 0.0;
    let axis = (b.modern && lo < 0.0 && b.axis != Axis::None).then(|| match b.axis {
        Axis::Middle => 0.5,
        _ => (-lo / span).clamp(0.0, 1.0),
    });
    let (from, to) = match axis {
        Some(a) => {
            let len = match b.axis {
                Axis::Middle => v / lo.abs().max(hi.abs()) / 2.0,
                _ => v / span,
            };
            (a.min(a + len), a.max(a + len))
        }
        None => {
            let part = if span > 0.0 { (v - lo) / span } else { 1.0 };
            let (min, max) = (f64::from(b.length.0), f64::from(b.length.1));
            (0.0, (min + (max - min) * part) / 100.0)
        }
    };
    let flip = b.direction == Direction::RightToLeft;
    let turn = |x: f64| (if flip { 1.0 - x } else { x }).clamp(0.0, 1.0) as f32;
    let (x0, x1) = (turn(from), turn(to));
    Some(BarOut {
        from: x0.min(x1),
        to: x0.max(x1),
        color: if negative {
            b.negative.unwrap_or(b.color)
        } else {
            b.color
        },
        gradient: b.gradient,
        border: b.border.map(|c| {
            if negative {
                b.negative_border.unwrap_or(c)
            } else {
                c
            }
        }),
        axis: axis.map(|a| (turn(a), b.axis_color)),
        from_right: flip != (negative && axis.is_some()),
    })
}

fn icon(v: f64, i: &Icons, limits: &[Option<f64>]) -> Option<Icon> {
    let mut k = 0;
    for (j, (l, at)) in i.limits.iter().zip(limits).enumerate().skip(1) {
        let at = (*at)?;
        if v > at || (l.or_equal && v == at) {
            k = j;
        }
    }
    if let Some(c) = &i.custom {
        return c.get(k).copied().flatten();
    }
    let last = i.limits.len().checked_sub(1)?;
    Some((i.set, if i.reverse { last - k } else { k } as u8))
}

//! Excel のオートフィルターと並べ替え。
//!
//! 表の表示（[`crate::View`]）と違って、合わない行を隠し（[`Sheet::filtered_rows`]）、並べ替えは行を
//! 入れ替える。位置は、絞り込み・並べ替えをしないときの格子の行・列。

use std::collections::{BTreeMap, HashSet};
use std::io;
use std::sync::Arc;

use yy_formula::{Cell, eq_text, wildcard_match};
use yy_numfmt::{DateSystem, Parsed};

use crate::extra::{AutoFilter, DateGroup, FilterCol, FilterOp, FilterTest, SortMark};
use crate::formula::Evaluator;
use crate::paste::What;
use crate::ranges::Ranges;
use crate::style::{NO_COLOR, Rect};
use crate::value::Value;
use crate::{Context, Sheet, Workbook};

/// 並べ替えられるセルの数の上限。
pub const MAX_SORT: u64 = 2_000_000;

/// フィルターのある所。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Sheet,
    /// テーブルの番号
    Table(usize),
}

/// フィルターの範囲と条件。
#[derive(Clone, Debug)]
pub struct Filter {
    pub owner: Owner,
    /// 見出しを含み、集計行を含まない範囲
    pub area: Rect,
    pub cols: Vec<FilterCol>,
    pub sort: Vec<SortMark>,
}

impl Filter {
    pub fn test(&self, col: u32) -> &FilterTest {
        let c = self.cols.iter().find(|c| self.area.left + c.col == col);
        c.map_or(&FilterTest::None, |c| &c.test)
    }
}

impl Sheet {
    /// シートのすべてのフィルター。
    pub fn filters(&self) -> Vec<Filter> {
        let mut out = Vec::new();
        if let Some(f) = &self.extra.filter {
            out.push(Filter {
                owner: Owner::Sheet,
                area: f.area,
                cols: f.cols.clone(),
                sort: f.sort.clone(),
            });
        }
        for (i, d) in self.tables.iter().enumerate() {
            let t = &d.table;
            if d.filter && t.header {
                out.push(Filter {
                    owner: Owner::Table(i),
                    area: Rect::new(
                        t.r0,
                        t.c0,
                        t.r1 - u64::from(t.totals && t.r1 > t.r0),
                        t.c1(),
                    ),
                    cols: d.tests.clone(),
                    sort: d.sort.clone(),
                });
            }
        }
        out
    }

    /// セルに出すフィルターのボタン（条件があるか・並べ替えの向き）。
    pub fn filter_button(&self, row: u64, col: u32) -> Option<(bool, Option<bool>)> {
        let hit = |area: &Rect, cols: &[FilterCol], sort: &[SortMark]| {
            if row != area.top || !(area.left..=area.right).contains(&col) {
                return None;
            }
            let c = cols.iter().find(|c| area.left + c.col == col);
            if c.is_some_and(|c| c.no_button) {
                return None;
            }
            Some((
                c.is_some_and(|c| c.test != FilterTest::None),
                sort.iter().find(|s| area.left + s.0 == col).map(|s| s.1),
            ))
        };
        if let Some(f) = &self.extra.filter
            && let Some(b) = hit(&f.area, &f.cols, &f.sort)
        {
            return Some(b);
        }
        self.tables
            .iter()
            .filter(|d| d.filter && d.table.header)
            .find_map(|d| {
                let t = &d.table;
                hit(&Rect::new(t.r0, t.c0, t.r1, t.c1()), &d.tests, &d.sort)
            })
    }

    /// 条件を入れる。
    pub fn set_filter(&mut self, owner: Owner, cols: Vec<FilterCol>, sort: Vec<SortMark>) {
        match owner {
            Owner::Sheet => {
                if let Some(f) = &mut Arc::make_mut(&mut self.extra).filter {
                    f.cols = cols;
                    f.sort = sort;
                }
            }
            Owner::Table(i) => {
                if let Some(d) = Arc::make_mut(&mut self.tables).get_mut(i) {
                    d.tests = cols;
                    d.sort = sort;
                }
            }
        }
    }

    /// `(row, col)` を含む、値の続いている範囲（空の行・列で囲まれた所）。
    pub fn region(&self, ctx: &Context, row: u64, col: u32) -> Rect {
        let (rows, cols) = self.source_extent();
        let used = |r: u64, c: u32| {
            r < rows && c < cols && !self.get_source(ctx, r, c).unwrap_or_default().is_empty()
        };
        let mut a = Rect::new(row, col, row, col);
        // 広がらなくなるまで、まわりを見る（とても長い表は途中でやめる）
        for _ in 0..2_000_000 {
            let mut grown = false;
            let side = |r: &Rect| (r.left.saturating_sub(1), r.right + 1);
            let (l, r) = side(&a);
            if (l..=r).any(|c| used(a.bottom + 1, c)) {
                a.bottom += 1;
                grown = true;
            }
            if a.top > 0 && (l..=r).any(|c| used(a.top - 1, c)) {
                a.top -= 1;
                grown = true;
            }
            if !grown {
                // 列は、行が決まってから見る
                let near = a.top.saturating_sub(1)..=a.bottom + 1;
                if a.left > 0 && near.clone().any(|r| used(r, a.left - 1)) {
                    a.left -= 1;
                    grown = true;
                }
                if near.clone().any(|r| used(r, a.right + 1)) {
                    a.right += 1;
                    grown = true;
                }
            }
            if !grown {
                break;
            }
        }
        a
    }
}

/// 画面に出る文字（列の幅による「#」はなし）。
pub fn shown_text(v: &Value, fmt: Option<&str>, sys: DateSystem) -> String {
    use yy_numfmt::format::{FmtValue, parsed};
    match (v, fmt) {
        (Value::Number(n), Some(f)) => parsed(f).format(FmtValue::Number(*n), sys).text,
        (Value::Text(t), Some(f)) => parsed(f).format(FmtValue::Text(t), sys).text,
        _ => v.general_text(),
    }
}

/// 一覧に出す値。
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// 画面の文字（空なら空白のセル）
    pub text: String,
    /// 日付のセルなら、年・月・日（時刻まで）
    pub date: Option<DateGroup>,
    pub count: u64,
}

/// 日付のセルの、まとまりの値。
fn date_of(n: f64, fmt: Option<&str>, sys: DateSystem) -> Option<DateGroup> {
    if !yy_numfmt::format::parsed(fmt?).is_date() {
        return None;
    }
    let d = yy_numfmt::date::datetime_from_serial(sys, n)?;
    let part = |x: u32| x as u16;
    let mut g = vec![d.year as u16, part(d.month), part(d.day)];
    if n.fract() != 0.0 {
        g.extend([part(d.hour), part(d.minute), part(d.second)]);
    }
    Some(g)
}

/// 列の値の一覧（ほかの列の条件で残った行だけ。値の順）と、多すぎて切ったか。
pub fn entries(
    book: &Workbook,
    ctx: &Context,
    sheet: usize,
    f: &Filter,
    col: u32,
    limit: usize,
) -> (Vec<Entry>, bool) {
    let mut others = f.clone();
    others.cols.retain(|c| f.area.left + c.col != col);
    let hidden = hidden_rows(book, ctx, sheet, &others);
    let s = &book.sheets[sheet];
    let e = Evaluator::new(book, ctx);
    let mut map: BTreeMap<String, (Value, Option<DateGroup>, u64)> = BTreeMap::new();
    let (mut blanks, mut cut) = (0, false);
    let end = data_end(s, &f.area);
    let mut seen = f.area.top + 1;
    e.scan(sheet, col, f.area.top + 1..end + 1, &mut |r, c| {
        // 値のない行は渡されないことがある
        blanks += (seen..r).filter(|r| !hidden.contains(*r)).count() as u64;
        seen = r + 1;
        if hidden.contains(r) {
            return;
        }
        let v = crate::formula::from_val(&yy_formula::Val::of(c));
        let fmt = s.format_source(r, col);
        let text = shown_text(&v, fmt.as_deref(), book.date_system);
        if text.is_empty() {
            blanks += 1;
            return;
        }
        let key = text.to_lowercase();
        if map.len() >= limit && !map.contains_key(&key) {
            cut = true;
            return;
        }
        let date = match &v {
            Value::Number(n) => date_of(*n, fmt.as_deref(), book.date_system),
            _ => None,
        };
        let x = map.entry(key).or_insert((v, date, 0));
        x.2 += 1;
    });
    blanks += (seen..=end).filter(|r| !hidden.contains(*r)).count() as u64;
    let mut list: Vec<(Value, Entry)> = map
        .into_values()
        .map(|(v, date, count)| {
            // 文字の見た目は、最初に見つけたセルのもの
            let text = String::new();
            (v, Entry { text, date, count })
        })
        .collect();
    list.sort_by(|a, b| crate::query::cmp_values(&a.0, &b.0));
    let mut out: Vec<Entry> = Vec::new();
    for (v, mut x) in list {
        let fmt = first_format(s, col, f.area.top + 1, end, x.date.is_some());
        x.text = shown_text(&v, fmt.as_deref(), book.date_system);
        out.push(x);
    }
    if blanks > 0 {
        out.push(Entry {
            text: String::new(),
            date: None,
            count: blanks,
        });
    }
    (out, cut)
}

/// 列の最初のデータの行の表示形式（日付かどうかが合うもの）。
fn first_format(s: &Sheet, col: u32, a: u64, b: u64, date: bool) -> Option<Arc<str>> {
    (a..=b.min(a + 1000))
        .map(|r| s.format_source(r, col))
        .find(|f| {
            let d = f.as_deref();
            d.is_some_and(|f| yy_numfmt::format::parsed(f).is_date()) == date
        })
        .flatten()
}

/// データの最後の行（使っている範囲まで）。
fn data_end(s: &Sheet, area: &Rect) -> u64 {
    area.bottom
        .min(s.source_extent().0.saturating_sub(1))
        .max(area.top)
}

/// 条件に合わない行。
pub fn hidden_rows(book: &Workbook, ctx: &Context, sheet: usize, f: &Filter) -> Ranges {
    let s = &book.sheets[sheet];
    let (top, end) = (f.area.top + 1, data_end(s, &f.area));
    let mut out = Ranges::default();
    if end < top {
        return out;
    }
    for c in &f.cols {
        let col = f.area.left + c.col;
        if c.test == FilterTest::None || col > f.area.right {
            continue;
        }
        let judge = Judge::new(book, ctx, sheet, &c.test, col, (top, end));
        let mut seen = top;
        let mut start: Option<u64> = None;
        let mut put = |r: u64, ok: bool| match (ok, start) {
            (false, None) => start = Some(r),
            (true, Some(a)) => {
                out.add(a, r - 1);
                start = None;
            }
            _ => {}
        };
        let e = Evaluator::new(book, ctx);
        e.scan(sheet, col, top..end + 1, &mut |r, v| {
            for x in seen..r {
                put(x, judge.pass(x, Cell::Empty));
            }
            put(r, judge.pass(r, v));
            seen = r + 1;
        });
        for x in seen..=end {
            put(x, judge.pass(x, Cell::Empty));
        }
        put(end + 1, true);
    }
    out
}

/// すべてのフィルターを当て直して、隠す行を決める。
pub fn apply(book: &mut Workbook, ctx: &Context, sheet: usize) {
    // シートのフィルターは、下に足した行も含める
    let s = &book.sheets[sheet];
    if let Some(f) = &s.extra.filter {
        let mut a = f.area;
        let (rows, _) = s.source_extent();
        let used = |r: u64| {
            (a.left..=a.right).any(|c| !s.get_source(ctx, r, c).unwrap_or_default().is_empty())
        };
        let mut end = a.bottom;
        while end + 1 < rows && used(end + 1) && s.table_at(end + 1, a.left).is_none() {
            end += 1;
        }
        if end != a.bottom {
            a.bottom = end;
            if let Some(f) = &mut Arc::make_mut(&mut book.sheets[sheet].extra).filter {
                f.area = a;
            }
        }
    }
    let mut all = Ranges::default();
    for f in book.sheets[sheet].filters() {
        for (a, b) in hidden_rows(book, ctx, sheet, &f).iter() {
            all.add(a, b);
        }
    }
    let s = &mut book.sheets[sheet];
    let pins = s.pin_objects();
    s.filtered_rows = all;
    s.unpin_objects(&pins);
    s.formulas.touch_view();
}

/// 列の条件の判定。
struct Judge<'a> {
    s: &'a Sheet,
    col: u32,
    sys: DateSystem,
    test: &'a FilterTest,
    /// 一覧の値（小文字）
    values: HashSet<String>,
    /// 数の範囲（以上・未満か以下）
    range: Option<(f64, f64, bool)>,
    /// 上位・下位の境目
    cut: Option<f64>,
    /// 色・アイコンを見るための条件付き書式
    looks: Option<crate::cond::View>,
}

impl<'a> Judge<'a> {
    fn new(
        book: &'a Workbook,
        ctx: &Context,
        sheet: usize,
        test: &'a FilterTest,
        col: u32,
        (top, end): (u64, u64),
    ) -> Judge<'a> {
        let s = &book.sheets[sheet];
        let mut j = Judge {
            s,
            col,
            sys: book.date_system,
            test,
            values: HashSet::new(),
            range: None,
            cut: None,
            looks: None,
        };
        let numbers = || {
            let mut v = Vec::new();
            Evaluator::new(book, ctx).scan(sheet, col, top..end + 1, &mut |_, c| {
                if let Cell::Num(n) = c {
                    v.push(n);
                }
            });
            v
        };
        match test {
            FilterTest::Values { values, .. } => {
                j.values = values.iter().map(|v| v.to_lowercase()).collect();
            }
            FilterTest::Top {
                bottom, percent, n, ..
            } => {
                let mut v = numbers();
                if !v.is_empty() {
                    let k = if *percent {
                        v.len() as f64 * n / 100.0
                    } else {
                        *n
                    };
                    let k = (k as usize).clamp(1, v.len()) - 1;
                    let at = if *bottom { k } else { v.len() - 1 - k };
                    j.cut = Some(*v.select_nth_unstable_by(at, f64::total_cmp).1);
                }
            }
            FilterTest::Dynamic { kind, from, to } => match kind.as_str() {
                "aboveAverage" | "belowAverage" => {
                    let v = numbers();
                    if !v.is_empty() {
                        j.cut = Some(v.iter().sum::<f64>() / v.len() as f64);
                    }
                }
                k => {
                    j.range = ctx
                        .now()
                        .and_then(|now| dates(k, &now, book.date_system))
                        .or_else(|| Some(((*from)?, (*to)?)))
                        .map(|(a, b)| (a, b, false));
                }
            },
            FilterTest::Color { .. } | FilterTest::Icon { .. } => {
                let mut v = crate::cond::View::new(book, sheet);
                let area = Rect::new(top, col, end, col);
                let (rules, _) = v.missing(&area);
                let stats = v.read(ctx, &rules);
                v.put(stats);
                v.fill(ctx, &area, (top..=end).map(|r| (r, col)));
                j.looks = Some(v);
            }
            _ => {}
        }
        j
    }

    fn pass(&self, row: u64, v: Cell<'_>) -> bool {
        match self.test {
            FilterTest::None => true,
            FilterTest::Values { blank, dates, .. } => {
                let fmt = self.s.format_source(row, self.col);
                let value = crate::formula::from_val(&yy_formula::Val::of(v));
                let text = shown_text(&value, fmt.as_deref(), self.sys);
                if text.is_empty() {
                    return *blank;
                }
                if self.values.contains(&text.to_lowercase()) {
                    return true;
                }
                match v {
                    Cell::Num(n) if !dates.is_empty() => date_of(n, fmt.as_deref(), self.sys)
                        .is_some_and(|mut g| {
                            g.resize(6, 0);
                            dates.iter().any(|d| g.starts_with(d))
                        }),
                    _ => false,
                }
            }
            FilterTest::Custom { and, tests } => {
                let one = |t: &(FilterOp, String)| self.custom(row, v, t.0, &t.1);
                if *and {
                    tests.iter().all(one)
                } else {
                    tests.iter().any(one)
                }
            }
            FilterTest::Top { bottom, .. } => match (v, self.cut) {
                (Cell::Num(n), Some(c)) => {
                    if *bottom {
                        n <= c
                    } else {
                        n >= c
                    }
                }
                _ => false,
            },
            FilterTest::Dynamic { kind, .. } => match (v, self.cut, self.range) {
                (Cell::Num(n), Some(c), _) => {
                    if kind == "belowAverage" {
                        n < c
                    } else {
                        n > c
                    }
                }
                (Cell::Num(n), _, Some((a, b, _))) => n >= a && n < b,
                // 月・四半期だけの条件は、年を問わない
                (Cell::Num(n), None, None) => month_in(kind, n, self.sys),
                _ => false,
            },
            FilterTest::Color { cell, color } => {
                let mut st = self.s.styles.at(row, self.col);
                if let Some(o) = self.looks.as_ref().and_then(|l| l.get(row, self.col)) {
                    st.apply(&o.style);
                }
                let c = if *cell { st.fill } else { st.color };
                c.filter(|c| *c != NO_COLOR) == *color
            }
            FilterTest::Icon { set, id } => {
                let out = self.looks.as_ref().and_then(|l| l.get(row, self.col));
                match (out.and_then(|o| o.icon), id) {
                    (Some(i), Some(id)) => i.0.name() == set && u32::from(i.1) == *id,
                    (None, None) => true,
                    _ => false,
                }
            }
        }
    }

    /// ユーザー設定の条件 1 つ。
    fn custom(&self, row: u64, v: Cell<'_>, op: FilterOp, want: &str) -> bool {
        use FilterOp::{Equal, Greater, GreaterEqual, Less, LessEqual, NotEqual};
        // 空白のセル（`= ` と `<> `）
        if want.trim().is_empty() {
            let empty = matches!(v, Cell::Empty) || matches!(v, Cell::Text(t) if t.is_empty());
            return match op {
                Equal => empty,
                NotEqual => !empty,
                _ => false,
            };
        }
        let number = match yy_numfmt::parse_input(want, self.sys) {
            Parsed::Number(n, _) => Some(n),
            _ => None,
        };
        match op {
            Equal | NotEqual => {
                let same = match (v, number) {
                    (Cell::Num(a), Some(b)) => a == b,
                    (Cell::Empty, _) => false,
                    _ => {
                        let value = crate::formula::from_val(&yy_formula::Val::of(v));
                        let fmt = self.s.format_source(row, self.col);
                        let t = shown_text(&value, fmt.as_deref(), self.sys);
                        if want.contains(['*', '?', '~']) {
                            wildcard_match(want, &t)
                        } else {
                            eq_text(want, &t)
                        }
                    }
                };
                same == (op == Equal)
            }
            _ => {
                let o = match (v, number) {
                    (Cell::Num(a), Some(b)) => a.partial_cmp(&b),
                    (Cell::Text(a), None) => Some(yy_formula::cmp_text(a, want)),
                    _ => None,
                };
                o.is_some_and(|o| match op {
                    Greater => o.is_gt(),
                    GreaterEqual => o.is_ge(),
                    Less => o.is_lt(),
                    LessEqual => o.is_le(),
                    _ => false,
                })
            }
        }
    }
}

/// `M1`〜`M12`・`Q1`〜`Q4` に入る日付か。
fn month_in(kind: &str, n: f64, sys: DateSystem) -> bool {
    let Some(d) = yy_numfmt::date::datetime_from_serial(sys, n) else {
        return false;
    };
    match kind.split_at_checked(1) {
        Some(("M", k)) => k.parse() == Ok(d.month),
        Some(("Q", k)) => k.parse() == Ok(d.month.div_ceil(3)),
        _ => false,
    }
}

/// 今日を基準にした日付の範囲（始まりの日・終わりの次の日）。
fn dates(kind: &str, now: &yy_numfmt::DateTime, sys: DateSystem) -> Option<(f64, f64)> {
    let at = |y: i32, m: i32| {
        // 月は年をまたいでよい
        let m0 = m - 1;
        yy_numfmt::date::serial_from_date(
            sys,
            y + m0.div_euclid(12),
            (m0.rem_euclid(12) + 1) as u32,
            1,
        )
    };
    let (y, m) = (now.year, now.month as i32);
    let today = yy_numfmt::date::serial_from_date(sys, y, now.month, now.day)?;
    // 日曜から
    let week = today - f64::from(yy_numfmt::date::weekday(sys, today)?);
    let quarter = (m - 1) / 3 * 3 + 1;
    Some(match kind {
        "today" => (today, today + 1.0),
        "yesterday" => (today - 1.0, today),
        "tomorrow" => (today + 1.0, today + 2.0),
        "thisWeek" => (week, week + 7.0),
        "lastWeek" => (week - 7.0, week),
        "nextWeek" => (week + 7.0, week + 14.0),
        "thisMonth" => (at(y, m)?, at(y, m + 1)?),
        "lastMonth" => (at(y, m - 1)?, at(y, m)?),
        "nextMonth" => (at(y, m + 1)?, at(y, m + 2)?),
        "thisQuarter" => (at(y, quarter)?, at(y, quarter + 3)?),
        "lastQuarter" => (at(y, quarter - 3)?, at(y, quarter)?),
        "nextQuarter" => (at(y, quarter + 3)?, at(y, quarter + 6)?),
        "thisYear" => (at(y, 1)?, at(y + 1, 1)?),
        "lastYear" => (at(y - 1, 1)?, at(y, 1)?),
        "nextYear" => (at(y + 1, 1)?, at(y + 2, 1)?),
        "yearToDate" => (at(y, 1)?, today + 1.0),
        _ => return None,
    })
}

/// 新しいオートフィルター。
pub fn new_filter(area: Rect) -> AutoFilter {
    AutoFilter {
        area,
        cols: Vec::new(),
        sort: Vec::new(),
    }
}

/// `area` の行を、列 `keys`（列・降順）の順に入れ替える。隠れている行は動かさない。
pub fn sort_rows(
    book: &mut Workbook,
    ctx: &Context,
    sheet: usize,
    area: Rect,
    keys: &[(u32, bool)],
) -> io::Result<()> {
    let from = book.sheets[sheet].clone();
    let end = data_end(&from, &area);
    let width = u64::from(area.right - area.left) + 1;
    if (end - area.top + 1).saturating_mul(width) > MAX_SORT {
        return Err(io::Error::other(format!(
            "並べ替えるセルが多すぎます（{MAX_SORT} 個まで）"
        )));
    }
    let area = Rect {
        bottom: end,
        ..area
    };
    if from.merges.iter().any(|m| m.intersects(&area)) {
        return Err(io::Error::other(
            "結合したセルがあるので、並べ替えられません。結合を解いてから行ってください",
        ));
    }
    let rows: Vec<u64> = (area.top..=area.bottom)
        .filter(|r| !from.row_hidden(*r))
        .collect();
    let mut list: Vec<(Vec<Value>, u64)> = Vec::with_capacity(rows.len());
    for &r in &rows {
        let k = keys.iter().map(|k| from.get_source(ctx, r, k.0));
        list.push((k.collect::<io::Result<_>>()?, r));
    }
    list.sort_by(|a, b| {
        for ((x, y), k) in a.0.iter().zip(&b.0).zip(keys) {
            // 空のセルは、いつも最後
            let o = match (x.is_empty(), y.is_empty()) {
                (true, true) => continue,
                (x, y) if x != y => x.cmp(&y),
                _ if k.1 => crate::query::cmp_values(y, x),
                _ => crate::query::cmp_values(x, y),
            };
            if o.is_ne() {
                return o;
            }
        }
        a.1.cmp(&b.1)
    });
    // 書式が行ごとに同じなら、値だけを動かす
    let uniform = (area.left..=area.right).all(|c| {
        let first = from.styles.at(area.top, c);
        (area.top..=area.bottom).all(|r| from.styles.at(r, c) == first)
    });
    let (l, r) = (area.left, area.right);
    for (&to, (_, src)) in rows.iter().zip(&list) {
        if to == *src {
            continue;
        }
        let (src, dst) = ((*src, l, *src, r), (to, l, to, r));
        book.paste(ctx, &from, src, sheet, dst, What::Contents)?;
        if !uniform {
            book.paste(ctx, &from, src, sheet, dst, What::Formats)?;
        }
    }
    let s = &mut book.sheets[sheet];
    let moved = |k: &(u64, u32)| area.contains(k.0, k.1);
    if from.extra.notes.keys().any(moved) {
        let notes = &mut Arc::make_mut(&mut s.extra).notes;
        notes.retain(|k, _| !moved(k));
        let to: std::collections::HashMap<u64, u64> =
            list.iter().map(|x| x.1).zip(rows.iter().copied()).collect();
        for (k, n) in from.extra.notes.iter().filter(|(k, _)| moved(k)) {
            notes.insert((to.get(&k.0).copied().unwrap_or(k.0), k.1), n.clone());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book() -> (Arc<Context>, Workbook) {
        let ctx = Context::new(1 << 24, std::env::temp_dir());
        let mut b = Workbook::default();
        let s = &mut b.sheets[0];
        let rows: [(&str, f64); 6] = [
            ("りんご", 3.0),
            ("みかん", 1.0),
            ("りんご", 5.0),
            ("", 2.0),
            ("ぶどう", 4.0),
            ("apple", 6.0),
        ];
        s.set(&ctx, 0, 0, Value::text("品名")).unwrap();
        s.set(&ctx, 0, 1, Value::text("数")).unwrap();
        for (i, (t, n)) in rows.iter().enumerate() {
            let r = i as u64 + 1;
            if !t.is_empty() {
                s.set(&ctx, r, 0, Value::text(t)).unwrap();
            }
            s.set(&ctx, r, 1, Value::Number(*n)).unwrap();
            s.set_formula(&ctx, r, 2, &format!("=B{}*2", r + 1))
                .unwrap();
        }
        crate::formula::recalc(&mut b, &ctx);
        let x = Arc::make_mut(&mut b.sheets[0].extra);
        x.filter = Some(new_filter(Rect::new(0, 0, 6, 2)));
        (ctx, b)
    }

    fn shown(b: &mut Workbook, ctx: &Context, col: u32, test: FilterTest) -> Vec<u64> {
        let cols = vec![FilterCol {
            col,
            no_button: false,
            test,
        }];
        b.sheets[0].set_filter(Owner::Sheet, cols, Vec::new());
        apply(b, ctx, 0);
        (1..=6)
            .filter(|r| !b.sheets[0].filtered_rows.contains(*r))
            .collect()
    }

    #[test]
    fn filters_hide_rows() {
        let (ctx, mut b) = book();
        let values = |blank, v: &[&str]| FilterTest::Values {
            blank,
            values: v.iter().map(|x| x.to_string()).collect(),
            dates: Vec::new(),
        };
        let custom = |and, t: &[(FilterOp, &str)]| FilterTest::Custom {
            and,
            tests: t.iter().map(|x| (x.0, x.1.to_owned())).collect(),
        };
        let top = |bottom, percent, n| FilterTest::Top {
            bottom,
            percent,
            n,
            limit: None,
        };
        let c = &ctx;
        assert_eq!(shown(&mut b, c, 0, values(false, &["りんご"])), [1, 3]);
        assert_eq!(shown(&mut b, c, 0, values(true, &["APPLE"])), [4, 6]);
        assert_eq!(
            shown(&mut b, c, 0, custom(true, &[(FilterOp::Equal, "*ん*")])),
            [1, 2, 3]
        );
        assert_eq!(
            shown(&mut b, c, 0, custom(true, &[(FilterOp::NotEqual, " ")])),
            [1, 2, 3, 5, 6]
        );
        let two = [(FilterOp::GreaterEqual, "2"), (FilterOp::Less, "4")];
        assert_eq!(shown(&mut b, c, 1, custom(true, &two)), [1, 4]);
        assert_eq!(shown(&mut b, c, 1, top(false, false, 2.0)), [3, 6]);
        assert_eq!(shown(&mut b, c, 1, top(true, true, 50.0)), [1, 2, 4]);
        // 式の結果でも絞り込める
        assert_eq!(
            shown(&mut b, c, 2, custom(true, &[(FilterOp::Greater, "8")])),
            [3, 6]
        );
        let above = FilterTest::Dynamic {
            kind: "aboveAverage".into(),
            from: None,
            to: None,
        };
        assert_eq!(shown(&mut b, c, 1, above), [3, 5, 6]);
        assert_eq!(shown(&mut b, c, 1, FilterTest::None).len(), 6);
    }

    #[test]
    fn lists_values_left_by_other_columns() {
        let (ctx, mut b) = book();
        let test = FilterTest::Custom {
            and: true,
            tests: vec![(FilterOp::Less, "5".into())],
        };
        shown(&mut b, &ctx, 1, test);
        let f = b.sheets[0].filters().remove(0);
        let (list, cut) = entries(&b, &ctx, 0, &f, 0, 100);
        let list: Vec<_> = list.iter().map(|e| (e.text.as_str(), e.count)).collect();
        assert_eq!(list, [("ぶどう", 1), ("みかん", 1), ("りんご", 1), ("", 1)]);
        assert!(!cut);
        assert_eq!(entries(&b, &ctx, 0, &f, 1, 100).0.len(), 6);
        assert_eq!(b.sheets[0].region(&ctx, 2, 0), Rect::new(0, 0, 6, 2));
    }

    #[test]
    fn sorts_rows_with_formulas_and_notes() {
        let (ctx, mut b) = book();
        let note = Arc::new(crate::extra::Note::default());
        Arc::make_mut(&mut b.sheets[0].extra)
            .notes
            .insert((3, 0), note);
        sort_rows(&mut b, &ctx, 0, Rect::new(1, 0, 6, 2), &[(1, true)]).unwrap();
        crate::formula::recalc(&mut b, &ctx);
        let s = &b.sheets[0];
        let col = |c| -> Vec<String> {
            (1..=6)
                .map(|r| s.get(&ctx, r, c).unwrap().general_text())
                .collect()
        };
        assert_eq!(col(1), ["6", "5", "4", "3", "2", "1"]);
        assert_eq!(col(2), ["12", "10", "8", "6", "4", "2"]);
        assert_eq!(
            col(0),
            ["apple", "りんご", "ぶどう", "りんご", "", "みかん"]
        );
        assert!(s.extra.notes.contains_key(&(2, 0)));
        // 空のセルは、降順でも最後
        sort_rows(&mut b, &ctx, 0, Rect::new(1, 0, 6, 2), &[(0, true)]).unwrap();
        assert!(b.sheets[0].get(&ctx, 6, 0).unwrap().is_empty());
    }

    #[test]
    fn dates_around_today() {
        let now = yy_numfmt::DateTime {
            year: 2024,
            month: 1,
            day: 31,
            ..Default::default()
        };
        let s = DateSystem::D1900;
        let day = |y, m, d| yy_numfmt::date::serial_from_date(s, y, m, d).unwrap();
        assert_eq!(
            dates("lastMonth", &now, s),
            Some((day(2023, 12, 1), day(2024, 1, 1)))
        );
        assert_eq!(
            dates("thisWeek", &now, s),
            Some((day(2024, 1, 28), day(2024, 2, 4)))
        );
        assert_eq!(
            dates("lastQuarter", &now, s),
            Some((day(2023, 10, 1), day(2024, 1, 1)))
        );
        assert!(month_in("Q1", day(2020, 3, 1), s) && !month_in("M1", day(2020, 3, 1), s));
    }
}

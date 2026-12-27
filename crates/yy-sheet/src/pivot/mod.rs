//! ピボットテーブル。定義は `.xlsx` の XML のまま持ち、操作のときだけ読み解く。

mod calc;
pub mod data;
pub mod db;
pub mod formula;
pub mod look;
pub mod outside;
pub mod pick;
pub mod table;

use std::io;
use std::sync::Arc;

use crate::extra::Frag;
use crate::style::{HAlign, More, Rect, Style};
use crate::value::Value;
use crate::xlsx::xml::Elem;
use crate::{Context, Workbook};
use calc::Cube;
pub use data::{By, Data, Group, Key};
pub use table::{Axis, Func, Kind, Line, Show, Table, VALUES};

/// ピボットテーブル（定義は `.xlsx` の XML のまま持つ）。
#[derive(Clone, Debug)]
pub struct Pivot {
    pub name: Arc<str>,
    /// 置いた範囲（ページの項目を除く）
    pub area: Rect,
    /// もとのデータの番号（[`Cache::id`]）
    pub cache: u32,
    pub xml: Arc<str>,
}

/// もとのデータ（キャッシュ）。
#[derive(Clone, Debug)]
pub struct Cache {
    pub id: u32,
    /// 定義（`pivotCacheDefinition`）と、使う部品（レコード）
    pub def: Frag,
}

fn err<T>(text: &str) -> io::Result<T> {
    Err(io::Error::other(text))
}

/// 表示形式の属性（組み込みの番号か、`=` に続けた記号）を記号にする。
pub(crate) fn code_of(attr: &str) -> Option<Arc<str>> {
    if let Some(c) = attr.strip_prefix('=') {
        return Some(c.into());
    }
    crate::xlsx::styles::builtin(attr.parse().ok()?).map(Into::into)
}

/// 記号を属性にする。
pub(crate) fn code_attr(code: Option<&str>) -> String {
    match code {
        None | Some("General") => "0".to_owned(),
        Some(c) => {
            crate::xlsx::styles::builtin_id(c).map_or_else(|| format!("={c}"), |i| i.to_string())
        }
    }
}

/// 属性 `name` の値を付け替える（`f` が `None` ならそのまま）。
fn map_attr(xml: &str, name: &str, f: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let name = &format!(" {name}=\"");
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(i) = rest.find(name) {
        let (a, b) = rest.split_at(i + name.len());
        let end = b.find('"').unwrap_or(b.len());
        out.push_str(a);
        let old = crate::xlsx::xml::unescape(&b[..end]);
        match f(&old) {
            Some(n) => out.push_str(&crate::xlsx::xml::esc(&n)),
            None => out.push_str(&b[..end]),
        }
        rest = &b[end..];
    }
    out.push_str(rest);
    out
}

/// 書式の番号を、ブックによらない形（表示形式の記号・差分の書式の XML）にする。
pub(crate) fn free_styles(xml: &str, xfs: &crate::xlsx::styles::Xfs) -> String {
    let x = map_attr(xml, "numFmtId", &mut |id| {
        let code = xfs.codes.get(&id.parse().ok()?)?;
        Some(format!("={code}"))
    });
    map_attr(&x, "dxfId", &mut |id| {
        let d = xfs.dxfs.get(id.parse::<usize>().ok()?)?;
        Some(format!(
            "={}",
            crate::xlsx::styles::dxf_xml(&d.0, &d.1, "dxf")
        ))
    })
}

/// [`free_styles`] の逆（書き出すブックの番号にする）。
pub(crate) fn bind_styles(xml: &str, w: &mut crate::xlsx::styles::Writer) -> String {
    let x = map_attr(xml, "numFmtId", &mut |c| {
        Some(w.format(c.strip_prefix('=')?).to_string())
    });
    map_attr(&x, "dxfId", &mut |c| {
        Some(w.raw_dxf(c.strip_prefix('=')?).to_string())
    })
}

impl Pivot {
    /// `pivotTableDefinition` を読む。
    pub(crate) fn read(b: &[u8]) -> Option<Pivot> {
        let root = Elem::parse(b).ok()?;
        let at = root.kid("location")?.str("ref");
        Some(Pivot {
            name: root.str("name").into(),
            area: crate::xlsx::cond::range(&at)?,
            cache: root.str("cacheId").parse().ok()?,
            xml: std::str::from_utf8(b).ok()?.into(),
        })
    }

    /// ファイルに書く XML（置いた範囲と名前を今のものにする）。
    pub(crate) fn file_xml(&self) -> String {
        let at = crate::xlsx::cond::range_name(&self.area).unwrap_or_default();
        let find = || {
            let i = self
                .xml
                .find("<location ")
                .or_else(|| self.xml.find(":location "))?;
            let j = i + self.xml[i..].find(" ref=\"")? + 6;
            Some((j, j + self.xml[j..].find('"')?))
        };
        match find() {
            Some((a, b)) => format!("{}{at}{}", &self.xml[..a], &self.xml[b..]),
            None => self.xml.to_string(),
        }
    }

    /// 定義を読み解く。
    pub fn table(&self) -> Option<Table> {
        let mut t = Table::read(Elem::parse(self.xml.as_bytes()).ok()?)?;
        t.area = self.area;
        t.name = self.name.clone();
        t.cache = self.cache;
        Some(t)
    }
}

/// データの番号。
fn cache_at(book: &Workbook, id: u32) -> io::Result<usize> {
    let mut all = book.caches.iter();
    all.position(|c| c.id == id)
        .map_or_else(|| err("ピボットテーブルのもとのデータがありません"), Ok)
}

/// もとのデータを読む（行ごとの値も）。
pub fn data(book: &Workbook, id: u32, rows: bool) -> io::Result<Data> {
    let k = cache_at(book, id)?;
    Data::read(&book.caches[k], book.date_system, rows)
}

impl Table {
    /// 列の設定を、もとのデータの列の数に合わせる。
    fn grow(&mut self, d: &Data) {
        for c in d.cols.iter().skip(self.fields.len()) {
            self.fields.push(match c.formula.is_some() {
                true => table::Field::calculated(self),
                false => table::Field::new(self),
            });
        }
    }

    /// 項目の一覧を、もとのデータに合わせる。
    fn settle(&mut self, d: &mut Data) {
        self.grow(d);
        for f in 0..self.fields.len() {
            if self.fields[f].axis == Axis::None && self.fields[f].items.is_empty() {
                continue;
            }
            d.list(f);
            let keys = d.cols[f].keys();
            let old = std::mem::take(&mut self.fields[f].items);
            let known: std::collections::HashSet<u32> = old.iter().map(|i| i.x).collect();
            let mut new: Vec<u32> = (0..keys.len() as u32)
                .filter(|x| !known.contains(x))
                .collect();
            // まとめた列の組は、決まった順のまま
            if d.cols[f].group.is_none() {
                new.sort_by(|a, b| {
                    let made = d.is_made(f, *a).cmp(&d.is_made(f, *b));
                    made.then_with(|| keys[*a as usize].cmp(&keys[*b as usize]))
                });
            }
            // 1 つだけ選んでいる絞り込みでは、新しい項目は出さない
            let narrow = old.iter().any(|i| i.hidden)
                && self.fields[f].multi
                && old.iter().filter(|i| !i.hidden).count()
                    <= old.iter().filter(|i| i.hidden).count()
                && self.filtered_by_pick(f);
            let first = old.is_empty();
            let mut items: Vec<(usize, table::Item)> = old
                .into_iter()
                .enumerate()
                .filter(|(_, i)| (i.x as usize) < keys.len())
                .chain(new.into_iter().map(|x| {
                    let item = table::Item {
                        x,
                        hidden: narrow && !d.is_made(f, x),
                        ..table::Item::default()
                    };
                    (usize::MAX, item)
                }))
                .collect();
            if let Some(desc) = self.fields[f].sort {
                let sorted = |a: &table::Item, b: &table::Item| match d.cols[f].group.is_some() {
                    true => a.x.cmp(&b.x),
                    false => keys[a.x as usize].cmp(&keys[b.x as usize]),
                };
                items.sort_by(|a, b| {
                    // 計算アイテムは、いつも後ろ
                    let made = |i: &table::Item| d.is_made(f, i.x);
                    let by_made = made(&a.1).cmp(&made(&b.1));
                    if by_made.is_ne() {
                        return by_made;
                    }
                    let o = sorted(&a.1, &b.1);
                    // 集計の順に並べるときも、項目の一覧は昇順にしておく
                    if desc && self.fields[f].sort_by.is_none() {
                        o.reverse()
                    } else {
                        o
                    }
                });
            }
            let to = |i: u32| {
                items
                    .iter()
                    .position(|x| x.0 == i as usize)
                    .map(|i| i as u32)
            };
            if !first {
                for p in self.pages.iter_mut().filter(|p| p.field == f) {
                    p.item = p.item.and_then(to);
                }
                for v in self.values.iter_mut().filter(|v| v.base_field == f) {
                    if v.base_item < table::PREV {
                        v.base_item = to(v.base_item).unwrap_or(0);
                    }
                }
            }
            if !d.empty {
                let mut used = vec![false; keys.len()];
                for x in d.column(f) {
                    if let Some(u) = used.get_mut(x as usize) {
                        *u = true;
                    }
                }
                let group = d.cols[f].group.is_some();
                for i in &mut items {
                    i.1.missing = !group && !used[i.1.x as usize];
                }
            }
            for i in &mut items {
                i.1.made = d.is_made(f, i.1.x);
                i.1.missing &= !i.1.made;
            }
            self.fields[f].items = items.into_iter().map(|i| i.1).collect();
        }
    }

    fn filtered_by_pick(&self, f: usize) -> bool {
        self.fields[f].axis == Axis::Page
    }

    /// 上から順に計算し、行・列の並びと範囲を入れる。書くセルを返す。
    fn arrange(&mut self, d: &Data) -> io::Result<Vec<(u64, u32, calc::Label)>> {
        let mut out = Vec::new();
        if self.rows.is_empty() && self.cols.is_empty() && self.values.is_empty() {
            self.row_lines.clear();
            self.col_lines.clear();
            self.head = 1;
            self.labels = 0;
            let (t, l) = self.start();
            self.area = Rect::new(t, l, t + 17, l + 2);
            return Ok(out);
        }
        let cube = Cube::new(self, d)?;
        let rows = cube.lines(self, true);
        let cols = match self.cols.is_empty() && self.values.is_empty() {
            true => Vec::new(),
            false => cube.lines(self, false),
        };
        cube.check(rows.len(), cols.len())?;
        self.row_lines = rows.iter().map(|p| p.line.clone()).collect();
        self.col_lines = cols.iter().map(|p| p.line.clone()).collect();
        let labels = self.labels_of(d);
        let (top, left) = self.start();
        let height = self.head + rows.len() as u64;
        let width = (self.labels + cols.len() as u32).max(1);
        if top + height > 1_048_576 || left + width > 16_384 {
            return err("ピボットテーブルがシートに入りきりません");
        }
        self.area = Rect::new(top, left, top + height - 1, left + width - 1);
        out.extend(
            labels
                .into_iter()
                .filter(|l| l.at.1 < width)
                .map(|l| (top + l.at.0, left + l.at.1, l)),
        );
        if self.values.is_empty() {
            return Ok(out);
        }
        let on_rows = self.rows.contains(&VALUES);
        for (r, a) in rows.iter().enumerate().filter(|r| r.1.shown) {
            for (c, b) in cols.iter().enumerate().filter(|c| c.1.shown) {
                let func = match (a.line.kind, b.line.kind) {
                    (Kind::Sub(Some(f)), _) | (_, Kind::Sub(Some(f))) => Some(f),
                    _ => None,
                };
                let v = if on_rows { a.line.value } else { b.line.value } as usize;
                let value = cube.value(self, a.node, b.node, v, func);
                if !value.is_empty() {
                    let at = (self.head + r as u64, self.labels + c as u32);
                    let label = calc::Label {
                        at,
                        value,
                        fmt: None,
                        indent: None,
                    };
                    out.push((top + at.0, left + at.1, label));
                }
            }
        }
        Ok(out)
    }

    /// 左上（ページの項目を上に置けるところまで下げる）。
    fn start(&self) -> (u64, u32) {
        let n = self.pages.len() as u64;
        let least = if n > 0 { n + 1 } else { 0 };
        (self.area.top.max(least), self.area.left)
    }

    fn page_labels(&self, d: &Data) -> Vec<(u64, u32, Value)> {
        let mut out = Vec::new();
        let n = self.pages.len() as u64;
        for (i, p) in self.pages.iter().enumerate() {
            let row = self.area.top - n - 1 + i as u64;
            let f = &self.fields[p.field];
            let text = match p.item {
                Some(i) => self.item_name(d, p.field, i),
                None if f.items.iter().any(|i| i.hidden) => "(複数のアイテム)".into(),
                None => "(すべて)".into(),
            };
            let name = self.caption(p.field as i32, d);
            out.push((row, self.area.left, Value::Text(name)));
            out.push((row, self.area.left + 1, Value::Text(text)));
        }
        out
    }

    /// 集計の表示形式を取り出すセル（集計の番号ごと）。
    fn sample(&self, v: usize) -> Option<(u64, u32)> {
        let find = |lines: &[Line]| {
            let mut all = lines.iter();
            all.position(|l| l.value as usize == v && l.kind == Kind::Data)
        };
        let (r, c) = match self.rows.contains(&VALUES) {
            true => (find(&self.row_lines)?, 0),
            false => (0, find(&self.col_lines)?),
        };
        Some((
            self.area.top + self.head + r as u64,
            self.area.left + self.labels + c as u32,
        ))
    }
}

/// ほかのデータに重なるときの誤りか（上書きしてよいかを尋ねる）。
pub fn would_overwrite(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::AlreadyExists
}

/// 計算し直して、シートに書く。`old` は、前の置き方。
fn write(
    book: &mut Workbook,
    ctx: &Context,
    (sheet, k): (usize, usize),
    old: Option<&Table>,
    t: &mut Table,
    d: &Data,
    force: bool,
) -> io::Result<()> {
    let cells = t.arrange(d)?;
    let (new, was) = (t.whole(), old.map(Table::whole));
    let s = &book.sheets[sheet];
    if let Some(p) = s
        .extra
        .pivots
        .iter()
        .enumerate()
        .find(|(i, p)| *i != k && p.table().map_or(p.area, |t| t.whole()).intersects(&new))
    {
        return err(&format!("ピボットテーブル「{}」と重なります", p.1.name));
    }
    if s.tables.iter().any(|d| {
        let t = &d.table;
        Rect::new(t.r0, t.c0, t.r1, t.c1()).intersects(&new)
    }) {
        return err("テーブルと重なります");
    }
    if s.merges.iter().any(|m| m.intersects(&new)) {
        return err("結合したセルと重なります");
    }
    let inside = |r: u64, c: u32| {
        was.is_some_and(|w| (w.top..=w.bottom).contains(&r) && (w.left..=w.right).contains(&c))
    };
    if !force {
        for r in new.top..=new.bottom {
            for c in new.left..=new.right {
                if !inside(r, c)
                    && (!s.get_source(ctx, r, c)?.is_empty() || s.formula_source(r, c).is_some())
                {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "ピボットテーブルを置くところに、ほかのデータがあります",
                    ));
                }
            }
        }
    }
    let fmts: Vec<Option<Arc<str>>> = (0..t.values.len())
        .map(|v| {
            let own = t.values[v].fmt.clone();
            own.or_else(|| {
                let o = old?;
                let i = o.values.iter().position(|x| x.name == t.values[v].name)?;
                let (r, c) = o.sample(i)?;
                s.styles.at(r, c).num_fmt
            })
        })
        .collect();
    let same = old.is_some_and(|o| {
        let fmt = |t: &Table| t.values.iter().map(|v| v.fmt.clone()).collect::<Vec<_>>();
        o.area == t.area
            && o.row_lines == t.row_lines
            && o.col_lines == t.col_lines
            && o.rows == t.rows
            && o.cols == t.cols
            && o.pages.len() == t.pages.len()
            && fmt(o) == fmt(t)
    });
    let s = &mut book.sheets[sheet];
    let clear = |s: &mut crate::Sheet, r: Rect| -> io::Result<()> {
        s.clear_cells(ctx, (r.top, r.left, r.bottom, r.right))?;
        if !same {
            s.styles.clear(r);
        }
        Ok(())
    };
    if let Some(w) = was {
        // ページの項目と本体の間は、触らない
        let o = old.map_or(w, |o| o.area);
        clear(s, o)?;
        if o != w {
            clear(s, Rect::new(w.top, w.left, o.top - 2, w.left + 1))?;
        }
    }
    clear(s, t.area)?;
    let left = |indent: u8| Style {
        align: Some(HAlign::Left),
        more: More {
            indent: (indent > 0).then_some(indent),
            ..More::default()
        },
        ..Style::default()
    };
    // 同じ書式の続く行は、1 つの範囲にまとめる
    let mut runs: Vec<(Rect, Style)> = Vec::new();
    let mut order: Vec<usize> = (0..cells.len()).collect();
    order.sort_by_key(|&i| (cells[i].1, cells[i].0));
    for &i in &order {
        let (r, c, l) = &cells[i];
        let mut style = l.indent.map(left).unwrap_or_default();
        style.num_fmt.clone_from(&l.fmt);
        if style.is_empty() {
            continue;
        }
        match runs.last_mut() {
            Some((a, s)) if a.left == *c && a.bottom + 1 == *r && *s == style => a.bottom = *r,
            _ => runs.push((Rect::new(*r, *c, *r, *c), style)),
        }
    }
    for (r, c, l) in cells {
        s.set(ctx, r, c, l.value)?;
    }
    for (r, c, v) in t.page_labels(d) {
        s.set(ctx, r, c, v)?;
    }
    if !same {
        for (r, style) in runs {
            s.styles.set(r, style);
        }
        let (top, first) = (t.area.top + t.head, t.area.left + t.labels);
        let mut put = |r: Rect, v: usize| {
            if let Some(f) = fmts.get(v).cloned().flatten() {
                let style = Style {
                    num_fmt: Some(f),
                    ..Style::default()
                };
                s.styles.set(r, style);
            }
        };
        if t.rows.contains(&VALUES) {
            for (i, l) in t.row_lines.iter().enumerate() {
                let r = top + i as u64;
                put(Rect::new(r, first, r, t.area.right), l.value as usize);
            }
        } else if !t.values.is_empty() {
            for (i, l) in t.col_lines.iter().enumerate() {
                let c = first + i as u32;
                put(Rect::new(top, c, t.area.bottom, c), l.value as usize);
            }
        }
    }
    let p = Pivot {
        name: t.name.clone(),
        area: t.area,
        cache: t.cache,
        xml: t.text().into(),
    };
    let list = &mut Arc::make_mut(&mut s.extra).pivots;
    match list.get_mut(k) {
        Some(x) => *x = p,
        None => list.push(p),
    }
    Ok(())
}

/// 同じデータを使うピボットテーブル（シート・番号）。
pub(crate) fn users(book: &Workbook, id: u32) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (i, s) in book.sheets.iter().enumerate() {
        let all = s.extra.pivots.iter().enumerate();
        out.extend(all.filter(|p| p.1.cache == id).map(|p| (i, p.0)));
    }
    out
}

fn read_table(book: &Workbook, sheet: usize, k: usize) -> io::Result<Table> {
    let p = book.sheets.get(sheet).and_then(|s| s.extra.pivots.get(k));
    p.and_then(Pivot::table)
        .map_or_else(|| err("ピボットテーブルの定義が読めません"), Ok)
}

/// 項目の一覧の要る列か。
fn listed(tables: &[Table]) -> impl Fn(usize) -> bool + '_ {
    |f| {
        let mut all = tables.iter().filter_map(|t| t.fields.get(f));
        all.any(|f| f.axis != Axis::None || !f.items.is_empty())
    }
}

/// もとのデータを読み直し、使っているピボットテーブルをすべて計算し直す。
pub fn refresh(book: &mut Workbook, ctx: &Context, id: u32, force: bool) -> io::Result<()> {
    let k = cache_at(book, id)?;
    let mut d = Data::read(&book.caches[k], book.date_system, false)?;
    let list = users(book, id);
    let mut tables = Vec::new();
    for &(s, p) in &list {
        tables.push(read_table(book, s, p)?);
    }
    if d.is_model() {
        return err(outside::MODEL);
    }
    d.reload(book, ctx, &listed(&tables))?;
    commit(
        book,
        ctx,
        &mut d,
        k,
        list.into_iter().zip(tables).collect(),
        force,
    )
}

/// データと、使っているピボットテーブルを書く。
fn commit(
    book: &mut Workbook,
    ctx: &Context,
    d: &mut Data,
    k: usize,
    tables: Vec<((usize, usize), Table)>,
    force: bool,
) -> io::Result<()> {
    let mut list = Vec::new();
    for (at, old) in tables {
        let mut t = old.clone();
        if let Some(m) = &d.moved {
            t.remap(m, d.cols.len());
        }
        t.settle(d);
        list.push((at, old, t));
    }
    for ((s, p), old, mut t) in list {
        write(book, ctx, (s, p), Some(&old), &mut t, d, force)?;
    }
    if d.dirty {
        let id = book.caches[k].id;
        Arc::make_mut(&mut book.caches)[k] = d.cache(id);
    }
    let id = book.caches[k].id;
    book.sync_slicers(id, d);
    Ok(())
}

/// 置き方などを変えて、計算し直す。
pub fn edit(
    book: &mut Workbook,
    ctx: &Context,
    (sheet, k): (usize, usize),
    force: bool,
    f: &mut dyn FnMut(&mut Table, &mut Data) -> io::Result<()>,
) -> io::Result<()> {
    let old = read_table(book, sheet, k)?;
    let at = cache_at(book, old.cache)?;
    let mut d = Data::read(&book.caches[at], book.date_system, true)?;
    if d.is_model() {
        return err(outside::MODEL);
    }
    let mut others = Vec::new();
    for (s, p) in users(book, old.cache) {
        if (s, p) != (sheet, k) {
            others.push(((s, p), read_table(book, s, p)?));
        }
    }
    if d.empty {
        let mut fields = old
            .fields
            .iter()
            .chain(others.iter().flat_map(|o| &o.1.fields));
        let _ = fields.next();
        d.reload(book, ctx, &|f| {
            let all = std::iter::once(&old).chain(others.iter().map(|o| &o.1));
            all.filter_map(|t| t.fields.get(f))
                .any(|f| f.axis != Axis::None || !f.items.is_empty())
        })?;
    }
    let mut t = old.clone();
    if let Some(m) = d.moved.take() {
        t.remap(&m, d.cols.len());
        for o in &mut others {
            o.1.remap(&m, d.cols.len());
        }
    }
    t.grow(&d);
    f(&mut t, &mut d)?;
    let moved = d.moved.take();
    if let Some(m) = &moved {
        t.remap(m, d.cols.len());
    }
    t.tidy();
    t.settle(&mut d);
    let blend = |t: &Table| {
        use Func::{Average, StdDev, StdDevP, Var, VarP};
        let mut placed = t.rows.iter().chain(&t.cols);
        placed.any(|f| d.made.iter().any(|m| m.field as i32 == *f))
            && (t.values.iter()).any(|v| matches!(v.func, Average | StdDev | StdDevP | Var | VarP))
    };
    if blend(&t) {
        return err(
            "計算アイテムのある列を置いているときは、平均・標準偏差・分散では集計できません",
        );
    }
    let n = d.cols.len();
    write(book, ctx, (sheet, k), Some(&old), &mut t, &d, force)?;
    // ほかのピボットテーブルは、列の数が変わったときだけ書き直す
    others.retain(|o| d.recalc || moved.is_some() || o.1.fields.len() != n);
    for (at, old) in others {
        let mut t = old.clone();
        if let Some(m) = &moved {
            t.remap(m, n);
        }
        t.settle(&mut d);
        write(book, ctx, at, Some(&old), &mut t, &d, force)?;
    }
    if d.dirty {
        let id = book.caches[at].id;
        Arc::make_mut(&mut book.caches)[at] = d.cache(id);
    }
    book.sync_slicers(old.cache, &d);
    Ok(())
}

/// もとの表の書き方（テーブル・名前か、シートと範囲）。
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Name(Arc<str>),
    Area(Arc<str>, Rect),
}

fn source_elem(s: &Source) -> Elem {
    let mut w = Elem::named("worksheetSource");
    match s {
        Source::Name(n) => w.set("name", n),
        Source::Area(sheet, r) => {
            w.set("ref", &crate::xlsx::cond::range_name(r).unwrap_or_default());
            w.set("sheet", sheet);
        }
    }
    let mut e = Elem::with("cacheSource", "type", "worksheet");
    e.kids.push(w);
    e
}

/// もとの表の場所。
pub fn source(book: &Workbook, id: u32) -> io::Result<Source> {
    let d = data(book, id, false)?;
    let w = d.source().and_then(|s| s.kid("worksheetSource"));
    let name = w.map(|w| w.str("name")).unwrap_or_default();
    if !name.is_empty() {
        return Ok(Source::Name(name.into()));
    }
    let (s, r) = data::place(d.source(), book)?;
    Ok(Source::Area(book.sheets[s].name.as_ref().into(), r))
}

/// もとの表を変える。
pub fn set_source(
    book: &mut Workbook,
    ctx: &Context,
    id: u32,
    s: &Source,
    force: bool,
) -> io::Result<()> {
    let k = cache_at(book, id)?;
    let mut d = Data::read(&book.caches[k], book.date_system, false)?;
    let e = source_elem(s);
    data::place(Some(&e), book)?;
    d.set_source(e);
    Arc::make_mut(&mut book.caches)[k] = d.cache(id);
    refresh(book, ctx, id, force)
}

/// シートの名前と範囲から、新しい名前と範囲を決める（変えないなら `None`）。
type Move<'a> = &'a dyn Fn(&str, Rect) -> Option<(String, Rect)>;

/// もとの範囲の書き方（`ref`・`sheet`）を変える。
fn map_places(book: &mut Workbook, f: Move) {
    let mut new = Vec::new();
    for (k, c) in book.caches.iter().enumerate() {
        // 大きいデータの定義を読まずに済むよう、範囲で指すものだけを見る
        let Some(i) = c.def.xml.find("<worksheetSource ") else {
            continue;
        };
        let Some(n) = c.def.xml[i..].find('>') else {
            continue;
        };
        let end = i + n + 1;
        let old = &c.def.xml[i..end];
        let closed = old.ends_with("/>");
        let text = if closed {
            old.to_owned()
        } else {
            format!("{}/>", &old[..old.len() - 1])
        };
        let Ok(mut e) = Elem::parse(text.as_bytes()) else {
            continue;
        };
        let (sheet, area) = (e.str("sheet"), e.str("ref"));
        let Some(r) = crate::xlsx::cond::range(&area) else {
            continue;
        };
        if let Some((s, r)) = f(&sheet, r)
            && let Some(r) = crate::xlsx::cond::range_name(&r)
        {
            e.set("sheet", &s);
            e.set("ref", &r);
            let mut t = e.text();
            if !closed {
                t.truncate(t.len() - 2);
                t.push('>');
            }
            let xml = &c.def.xml;
            new.push((k, format!("{}{t}{}", &xml[..i], &xml[end..])));
        }
    }
    if !new.is_empty() {
        let list = Arc::make_mut(&mut book.caches);
        for (k, xml) in new {
            list[k].def.xml = xml.into();
        }
    }
}

pub(crate) fn sheet_renamed(book: &mut Workbook, old: &str, new: &str) {
    map_places(book, &|s, r| {
        yy_formula::eq_text(s, old).then(|| (new.to_owned(), r))
    });
}

/// 行・列の挿入と削除で、もとの範囲を動かす。
pub(crate) fn cells_moved(book: &mut Workbook, sheet: usize, edit: yy_formula::Edit) {
    if book.caches.is_empty() {
        return;
    }
    let name = book.sheets[sheet].name.clone();
    map_places(book, &|s, r| {
        let to = yy_formula::eq_text(s, &name)
            .then(|| r.shifted(edit))
            .flatten()?;
        Some((s.to_owned(), to))
    });
}

impl crate::Sheet {
    /// 行・列の挿入・削除が、ピボットテーブルを途中で切るか。
    pub(crate) fn pivot_cut(&self, edit: yy_formula::Edit) -> bool {
        use yy_formula::Edit;
        self.extra.pivots.iter().any(|p| {
            let w = p.whole();
            let (a, b) = match edit {
                Edit::InsertRows(..) | Edit::DeleteRows(..) => (w.top, w.bottom),
                _ => (u64::from(w.left), u64::from(w.right)),
            };
            match edit {
                Edit::InsertRows(at, _) => at > a && at <= b,
                Edit::InsertCols(at, _) => u64::from(at) > a && u64::from(at) <= b,
                Edit::DeleteRows(at, n) => cut(at, at + n - 1, a, b),
                Edit::DeleteCols(at, n) => cut(at.into(), u64::from(at) + u64::from(n) - 1, a, b),
            }
        })
    }
}

/// 消す `x..=y` が `a..=b` に、全部でなく掛かるか。
fn cut(x: u64, y: u64, a: u64, b: u64) -> bool {
    x <= b && y >= a && !(x <= a && y >= b)
}

/// ピボットテーブルを作る（列はまだ置かない）。シートの中の番号を返す。
pub fn create(
    book: &mut Workbook,
    ctx: &Context,
    s: &Source,
    sheet: usize,
    at: (u64, u32),
) -> io::Result<usize> {
    let e = source_elem(s);
    data::place(Some(&e), book)?;
    let text = e.text();
    let same = book.caches.iter().find(|c| {
        Data::read(c, book.date_system, false)
            .is_ok_and(|d| d.source().is_some_and(|s| s.text() == text))
    });
    let id = match same {
        Some(c) => c.id,
        None => {
            let id = book.caches.iter().map(|c| c.id).max().unwrap_or(0) + 1;
            let mut d = Data::blank(e, book.date_system);
            d.reload(book, ctx, &|_| false)?;
            d.set_wide_id(new_wide_id(book));
            Arc::make_mut(&mut book.caches).push(d.cache(id));
            id
        }
    };
    let mut d = data(book, id, true)?;
    let name = free_name(book);
    let mut t = Table::new(&name, id, Rect::new(at.0, at.1, at.0, at.1));
    t.settle(&mut d);
    let k = book.sheets[sheet].extra.pivots.len();
    write(book, ctx, (sheet, k), None, &mut t, &d, false)?;
    Ok(k)
}

/// 項目の絞り込みで残す行。
pub(crate) fn kept(t: &Table, d: &Data) -> io::Result<Vec<bool>> {
    Ok(calc::kept(t, d)?.0)
}

/// スライサーが指す番号（なければ付ける）。
pub(crate) fn ensure_wide_id(book: &mut Workbook, id: u32) -> io::Result<u32> {
    let k = cache_at(book, id)?;
    let mut d = Data::read(&book.caches[k], book.date_system, true)?;
    if let Some(w) = d.wide_id() {
        return Ok(w);
    }
    let w = new_wide_id(book);
    d.set_wide_id(w);
    Arc::make_mut(&mut book.caches)[k] = d.cache(id);
    Ok(w)
}

/// ほかと重ならない番号（スライサーが指す）。
fn new_wide_id(book: &Workbook) -> u32 {
    let used: Vec<u32> = book
        .caches
        .iter()
        .filter_map(|c| Data::read(c, book.date_system, false).ok()?.wide_id())
        .collect();
    let mut id = 1_000_000_007u32;
    while used.contains(&id) {
        id += 1;
    }
    id
}

fn free_name(book: &Workbook) -> String {
    let used = |n: &str| {
        let mut all = book.sheets.iter().flat_map(|s| &s.extra.pivots);
        all.any(|p| yy_formula::eq_text(&p.name, n))
    };
    (1..)
        .map(|k| format!("ピボットテーブル{k}"))
        .find(|n| !used(n))
        .unwrap_or_default()
}

/// 名前を変える（スライサーのつながりも）。
pub fn rename(book: &mut Workbook, (sheet, k): (usize, usize), name: &str) {
    let x = Arc::make_mut(&mut book.sheets[sheet].extra);
    let old = std::mem::replace(&mut x.pivots[k].name, name.into());
    let id = x.id;
    book.pivot_renamed(id, &old, name);
}

/// ピボットテーブルを消す（もとのデータは、ほかで使っていなければ消す）。
pub fn remove(book: &mut Workbook, ctx: &Context, sheet: usize, k: usize) -> io::Result<()> {
    let t = read_table(book, sheet, k)?;
    let s = &mut book.sheets[sheet];
    let mut areas = vec![t.area];
    if !t.pages.is_empty() {
        let w = t.whole();
        areas.push(Rect::new(w.top, w.left, t.area.top - 2, w.left + 1));
    }
    for r in areas {
        s.clear_cells(ctx, (r.top, r.left, r.bottom, r.right))?;
        s.styles.clear(r);
    }
    Arc::make_mut(&mut s.extra).pivots.remove(k);
    if users(book, t.cache).is_empty() {
        Arc::make_mut(&mut book.caches).retain(|c| c.id != t.cache);
    }
    Ok(())
}

/// 集計の列の名前（`合計 / 金額`。使われていれば番号を付ける）。
pub fn value_name(t: &Table, d: &Data, f: usize, func: Func) -> Arc<str> {
    let base = format!("{} / {}", func.name(), t.caption(f as i32, d));
    let used = |n: &str| {
        t.values.iter().any(|v| yy_formula::eq_text(&v.name, n))
            || d.cols.iter().any(|c| yy_formula::eq_text(&c.name, n))
    };
    if !used(&base) {
        return base.into();
    }
    (2..)
        .map(|k| format!("{base}{k}"))
        .find(|n| !used(n))
        .unwrap_or_default()
        .into()
}

/// 計算フィールドの名前・計算アイテムの名前として使えるか。
fn new_name(n: &str, mut used: impl Iterator<Item = String>) -> io::Result<&str> {
    let n = n.trim();
    if n.is_empty() {
        return err("名前を入れてください");
    }
    if n.chars().count() > 255 || n.contains(['[', ']']) {
        return err("その名前は使えません（[ ] を除く 255 文字まで）");
    }
    if used.any(|u| yy_formula::eq_text(&u, n)) {
        return err(&format!("「{n}」は、もう使われています"));
    }
    Ok(n)
}

/// 計算フィールドを作る・式を変える（`own` は変える列）。作ったものは集計に足す。
pub fn set_calc_field(
    t: &mut Table,
    d: &mut Data,
    own: Option<usize>,
    name: &str,
    text: &str,
) -> io::Result<()> {
    if own.is_none() {
        let cols = d.cols.iter().map(|c| c.name.to_string());
        new_name(
            name,
            cols.chain(t.values.iter().map(|v| v.name.to_string())),
        )?;
    }
    let file = formula::check_field(d, own, text)?;
    let f = d.set_formula(own, name.trim(), &file);
    if own.is_none() {
        t.grow(d);
        add_value(t, d, f, Some(Func::Sum));
    }
    Ok(())
}

/// 計算フィールドを消す。
pub fn drop_calc_field(d: &mut Data, f: usize) -> io::Result<()> {
    if let Some(u) = formula::field_user(d, f) {
        return err(&format!("「{u}」の式で使っているため、消せません"));
    }
    d.drop_formula(f);
    Ok(())
}

/// 計算アイテムを作る・式を変える（`own` は変える項目の番号）。
pub fn set_calc_item(
    t: &mut Table,
    d: &mut Data,
    f: usize,
    own: Option<u32>,
    name: &str,
    text: &str,
) -> io::Result<()> {
    let c = &d.cols[f];
    if d.cols.iter().any(|c| c.group.is_some()) {
        // Excel は、1 つのデータでグループと計算アイテムをいっしょに使えない
        return err(
            "グループにした列があるデータには、計算アイテムを作れません（同じデータのほかのピボットテーブルのグループも含みます）。先にグループを解除してください",
        );
    }
    let name = match own {
        Some(x) => (c.keys().get(x as usize))
            .map_or_else(String::new, |k| k.value().general_text().to_string()),
        None => {
            let live = t.fields[f].items.iter().filter(|i| !i.missing);
            let used = live.filter_map(|i| {
                Some(
                    c.keys()
                        .get(i.x as usize)?
                        .value()
                        .general_text()
                        .to_string(),
                )
            });
            new_name(name, used)?.to_owned()
        }
    };
    let file = formula::check_item(t, d, f, own, text)?;
    d.set_made(f, &name, &file);
    Ok(())
}

/// 計算アイテムを消す。
pub fn drop_calc_item(d: &mut Data, f: usize, x: u32) {
    d.drop_made(f, x);
}

/// 集計を足す（数だけの列は合計、それ以外は個数）。
pub fn add_value(t: &mut Table, d: &Data, f: usize, func: Option<Func>) {
    let c = &d.cols[f];
    let func = func.unwrap_or_else(|| {
        let numbers =
            c.group.is_none() && (0..d.rows).all(|r| matches!(c.key(r), Key::Num(_))) && d.rows > 0;
        if numbers || c.formula.is_some() {
            Func::Sum
        } else {
            Func::Count
        }
    });
    let name = value_name(t, d, f, func);
    t.values.push(table::Value::new(name, f, func));
}

/// ページの項目を足す。
pub fn add_page(t: &mut Table, f: usize) {
    t.pages.push(Table::page(f));
}

/// 日付・数の列をまとめる。日付は、細かい順に選んだ単位ごとの列を作る。
pub fn group(t: &mut Table, d: &mut Data, f: usize, by: &[By], step: f64) -> io::Result<()> {
    let base = d.cols[f].group.as_ref().map_or(f, |g| g.base);
    let make = |by: By| Group {
        base,
        by,
        start: 0.0,
        end: 0.0,
        step,
        auto: (true, true),
        items: Vec::new(),
        map: Vec::new(),
    };
    let axis = [&t.rows, &t.cols]
        .iter()
        .position(|a| a.contains(&(f as i32)));
    let at = axis.map(|a| {
        [&t.rows, &t.cols][a]
            .iter()
            .position(|x| *x == f as i32)
            .unwrap_or(0)
    });
    d.list(base);
    let kinds = |ok: &dyn Fn(&Key) -> bool| {
        let keys = d.cols[base].items.as_deref().unwrap_or_default();
        keys.iter().all(|k| *k == Key::Blank || ok(k)) && keys.iter().any(ok)
    };
    if by == [By::Range] {
        if !kinds(&|k| matches!(k, Key::Num(_))) {
            return err("数だけの列ではないため、まとめられません");
        }
    } else if !kinds(&|k| matches!(k, Key::Date(_))) {
        return err("日付だけの列ではないため、まとめられません");
    }
    if by.is_empty() {
        return err("まとめ方を選んでください");
    }
    if !d.made.is_empty() {
        return err(
            "計算アイテムのあるデータは、グループにできません。先に計算アイテムを消してください",
        );
    }
    // 細かい順に、始めの単位は列そのものに、残りは新しい列にする
    d.set_group(base, Some(make(by[0])));
    t.fields[base].items.clear();
    t.fields[base].fmt = None;
    for (i, b) in by.iter().enumerate().skip(1) {
        let tail = match b {
            By::Seconds => "秒",
            By::Minutes => "分",
            By::Hours => "時",
            By::Days => "日",
            By::Months => "月",
            By::Quarters => "四半期",
            _ => "年",
        };
        let name = format!("{tail} ({})", d.cols[base].name);
        let used = |n: &str| d.cols.iter().any(|c| yy_formula::eq_text(&c.name, n));
        let name = match used(&name) {
            true => (2..)
                .map(|k| format!("{name}{k}"))
                .find(|n| !used(n))
                .unwrap_or(name),
            false => name,
        };
        let new = d.add_group(&name, make(*b)) as i32;
        t.grow(d);
        if let (Some(a), Some(at)) = (axis, at) {
            let list = if a == 0 { &mut t.rows } else { &mut t.cols };
            // 粗い単位ほど外側
            list.insert(at.min(list.len()), new);
        }
        let _ = i;
    }
    Ok(())
}

/// まとめるのをやめる。
pub fn ungroup(t: &mut Table, d: &mut Data, f: usize) -> io::Result<()> {
    let Some(base) = d.cols[f].group.as_ref().map(|g| g.base) else {
        return err("まとめた列ではありません");
    };
    // どの組の列を選んでいても、もとの列を残す
    let has = |t: &Table, x: usize| t.rows.contains(&(x as i32)) || t.cols.contains(&(x as i32));
    if !has(t, base) {
        for a in [&mut t.rows, &mut t.cols] {
            if let Some(x) = a.iter_mut().find(|x| **x == f as i32) {
                *x = base as i32;
            }
        }
    }
    t.fields[base].items.clear();
    d.remove_groups(base);
    Ok(())
}

#[cfg(test)]
mod tests;

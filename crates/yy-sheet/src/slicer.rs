//! スライサーとタイムライン（表示・選択・作成）。
//!
//! 定義は Excel の部品のまま持つ（[`crate::Workbook::exts`] にもとの一覧、[`crate::extra::Extra::exts`] に
//! 画面の設定）。選んでいるものの正本は、ピボットテーブルの項目とテーブルの絞り込みで、部品はそれに合わせる。

use std::collections::HashMap;
use std::io;
use std::sync::Arc;

use crate::autofilter;
use crate::controls::{Box4, Draw};
use crate::extra::{FilterCol, FilterTest, Frag};
use crate::pivot::data::{from_iso, iso};
use crate::pivot::pick::Test;
use crate::pivot::{self, Data, Table};
use crate::shape::layout::Item;
use crate::shape::{Blob, Link, Look, Object, Sort, Target};
use crate::xlsx::styles::tint;
use crate::xlsx::xml::{Elem, esc, unescape};
use crate::{Context, Workbook};

/// 1 つのスライサーに出す項目の上限。
const MAX_ITEMS: usize = 10_000;
const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const X15: &str = "http://schemas.microsoft.com/office/spreadsheetml/2010/11/main";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const RELS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// 部品の一覧の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sort5 {
    /// シートのスライサー（ピボット・テーブル）とタイムライン
    Pivot,
    Table,
    Time,
    /// ブックの、もとの一覧
    PivotCache,
    TableCache,
    TimeCache,
}

use Sort5::*;

impl Sort5 {
    const ALL: [Sort5; 6] = [Pivot, Table, Time, PivotCache, TableCache, TimeCache];

    fn uri(self) -> &'static str {
        match self {
            Pivot => "{A8765BA9-456A-4dab-B4F3-ACF838C121DE}",
            Table => "{3A4CF648-6AED-40f4-86FF-DC5316D8AED3}",
            Time => "{7E03D99C-DC04-49d9-9315-930204A7B6E9}",
            PivotCache => "{BBE1A952-AA13-448e-AADC-164F8A28A991}",
            TableCache => "{46BE6895-7355-4a93-B00E-2C351335B9C9}",
            TimeCache => "{D0CA8CA8-9F24-4464-BF8E-62219DCF47F9}",
        }
    }

    fn of(f: &Frag) -> Option<Sort5> {
        let i = f.xml.find("uri=\"")? + 5;
        let uri = f.xml[i..].split('"').next()?;
        Sort5::ALL
            .into_iter()
            .find(|k| k.uri().eq_ignore_ascii_case(uri))
    }

    /// 囲む要素と、1 つの要素。
    fn tags(self) -> (&'static str, &'static str) {
        match self {
            Pivot | Table => ("x14:slicerList", "x14:slicer"),
            Time => ("x15:timelineRefs", "x15:timelineRef"),
            PivotCache => ("x14:slicerCaches", "x14:slicerCache"),
            TableCache => ("x15:slicerCaches", "x14:slicerCache"),
            TimeCache => ("x15:timelineCacheRefs", "x15:timelineCacheRef"),
        }
    }

    /// 関連の種類・部品の名前・内容の種類。
    fn part(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Pivot | Table => (
                "http://schemas.microsoft.com/office/2007/relationships/slicer",
                "slicers/slicer",
                "application/vnd.ms-excel.slicer+xml",
            ),
            Time => (
                "http://schemas.microsoft.com/office/2011/relationships/timeline",
                "timelines/timeline",
                "application/vnd.ms-excel.timeline+xml",
            ),
            PivotCache | TableCache => (
                "http://schemas.microsoft.com/office/2007/relationships/slicerCache",
                "slicerCaches/slicerCache",
                "application/vnd.ms-excel.slicerCache+xml",
            ),
            TimeCache => (
                "http://schemas.microsoft.com/office/2011/relationships/timelineCache",
                "timelineCaches/timelineCache",
                "application/vnd.ms-excel.timelineCache+xml",
            ),
        }
    }

    fn frag(self, links: Vec<Link>) -> Frag {
        let (list, one) = self.tags();
        let refs: String = (0..links.len())
            .map(|i| format!("<{one} r:id=\"{}{i}\"/>", crate::shape::REL))
            .collect();
        Frag {
            xml: format!(
                "<ext xmlns=\"{MAIN}\" xmlns:r=\"{RELS}\" xmlns:x14=\"{X14}\" xmlns:x15=\"{X15}\" uri=\"{}\"><{list}>{refs}</{list}></ext>",
                self.uri()
            )
            .into(),
            links,
        }
    }
}

/// 読める部品の木（種類ごと）。
struct Parts {
    list: Vec<(Sort5, Vec<(Link, Elem)>)>,
    /// そのまま残すもの
    rest: Vec<Frag>,
}

impl Parts {
    fn read(exts: &[Frag]) -> Parts {
        let mut out = Parts {
            list: Vec::new(),
            rest: Vec::new(),
        };
        for f in exts {
            let parts: Option<Vec<(Link, Elem)>> = f
                .links
                .iter()
                .map(|l| match &l.to {
                    Target::Part(b) => Some((l.clone(), Elem::parse(&b.bytes).ok()?)),
                    _ => None,
                })
                .collect();
            match (Sort5::of(f), parts) {
                (Some(k), Some(p)) => match out.list.iter_mut().find(|x| x.0 == k) {
                    Some(x) => x.1.extend(p),
                    None => out.list.push((k, p)),
                },
                _ => out.rest.push(f.clone()),
            }
        }
        out
    }

    fn write(self) -> Vec<Frag> {
        let mut out = Vec::new();
        for (k, parts) in self.list {
            let links: Vec<Link> = parts
                .into_iter()
                .filter(|(_, e)| k as usize >= PivotCache as usize || !e.kids.is_empty())
                .map(|(l, e)| Link {
                    kind: l.kind,
                    to: match l.to {
                        Target::Part(b) => Target::Part(Arc::new(Blob {
                            name: b.name.clone(),
                            ext: b.ext.clone(),
                            ctype: b.ctype.clone(),
                            bytes: file(&e),
                            links: b.links.clone(),
                        })),
                        t => t,
                    },
                })
                .collect();
            if !links.is_empty() {
                out.push(k.frag(links));
            }
        }
        out.extend(self.rest);
        out
    }

    fn of(&mut self, k: Sort5) -> &mut Vec<(Link, Elem)> {
        let i = match self.list.iter().position(|x| x.0 == k) {
            Some(i) => i,
            None => {
                self.list.push((k, Vec::new()));
                self.list.len() - 1
            }
        };
        &mut self.list[i].1
    }
}

fn file(e: &Elem) -> Vec<u8> {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n{}",
        e.text()
    )
    .into_bytes()
}

fn part(k: Sort5, xml: &str) -> Option<(Link, Elem)> {
    let e = Elem::parse(xml.as_bytes()).ok()?;
    let (kind, name, ctype) = k.part();
    let link = Link {
        kind: kind.into(),
        to: Target::Part(Arc::new(Blob {
            name: name.into(),
            ext: "xml".into(),
            ctype: ctype.into(),
            bytes: Vec::new(),
            links: Vec::new(),
        })),
    };
    Some((link, e))
}

fn find<'a>(e: &'a Elem, name: &str) -> Option<&'a Elem> {
    if e.name == name {
        return Some(e);
    }
    e.kids.iter().find_map(|k| find(k, name))
}

fn find_mut<'a>(e: &'a mut Elem, name: &str) -> Option<&'a mut Elem> {
    if e.name == name {
        return Some(e);
    }
    e.kids.iter_mut().find_map(|k| find_mut(k, name))
}

/// もとになるもの。
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// ピボットテーブル（シートの番号・名前）
    Pivots(Vec<(u32, String)>),
    /// テーブル（番号・列の番号）
    Table(u32, u32),
}

/// スライサー・タイムライン。
#[derive(Clone, Debug)]
pub struct Slicer {
    pub name: String,
    pub caption: String,
    pub show_caption: bool,
    pub cols: u32,
    /// 項目の高さ（EMU）
    pub row: f64,
    pub style: String,
    pub start: usize,
    /// もとの一覧の名前と、列の名前
    pub cache: String,
    pub field: String,
    pub source: Source,
    pub time: Option<Time>,
}

/// タイムラインの状態。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Time {
    /// 0: 年、1: 四半期、2: 月、3: 日
    pub level: u8,
    pub from: f64,
    /// 端の次の日
    pub to: f64,
    /// 選んでいる期間（終わりの日も含む）
    pub pick: Option<(f64, f64)>,
    pub scroll: Option<f64>,
}

/// 項目。
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub text: String,
    pub on: bool,
    /// ほかの絞り込みのあとも、データがある
    pub live: bool,
    /// ピボットテーブルの項目の番号・テーブルの一覧の番号
    pub key: usize,
}

/// 押した所。
#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    /// 見出し・余白（図として選ぶ）
    Frame,
    Item(usize),
    Clear,
    /// 一番上の行（タイムラインでは、左端の日）
    Scroll(f64),
    /// 単位を選ぶ
    Level,
    /// 期間
    Span(f64, f64),
}

/// 図の中の、スライサーの名前を変える。
fn rename(o: &mut Object, old: &str, new: &str, look: &Look) {
    let text = |n: &str| format!("name=\"{}\"", esc(n));
    o.xml = o.xml.replace(&text(old), &text(new)).into();
    o.view = Arc::new(crate::shape::view(&o.xml, &o.links, look));
    o.name = new.into();
}

/// `used` にない名前（元の名前に番号を足す）。
fn fresh(base: &str, gap: &str, used: &[String]) -> String {
    (1..)
        .map(|k| format!("{base}{gap}{k}"))
        .find(|n| !used.iter().any(|u| yy_formula::eq_text(u, n)))
        .unwrap_or_default()
}

/// 図の中の、スライサーの名前。
pub fn name_of(o: &Object) -> Option<String> {
    let tag = match o.sort() {
        Sort::Slicer => ":slicer ",
        Sort::Timeline => ":timeslicer ",
        _ => return None,
    };
    let i = o.xml.find(tag)?;
    let end = i + o.xml[i..].find('>')?;
    let mut all = crate::xlsx::xml::attrs_of(&o.xml[i + tag.len() - 1..end]);
    all.find(|a| a.0 == "name")
        .map(|a| unescape(a.1).into_owned())
}

fn sys_date(e: &Elem, name: &str, book: &Workbook) -> Option<f64> {
    from_iso(&e.str(name), book.date_system)
}

impl Workbook {
    /// 図が表すスライサー・タイムライン。
    pub fn slicer(&self, sheet: usize, o: &Object) -> Option<Slicer> {
        let name = name_of(o)?;
        let time = o.sort() == Sort::Timeline;
        let views = Parts::read(&self.sheets[sheet].extra.exts);
        let v = views
            .list
            .iter()
            .filter(|(k, _)| (*k == Time) == time)
            .flat_map(|(_, p)| p)
            .flat_map(|(_, e)| &e.kids)
            .find(|k| k.str("name") == name)?;
        let cache = v.str("cache");
        let caches = Parts::read(&self.exts);
        let c = caches
            .list
            .iter()
            .filter(|(k, _)| (*k == TimeCache) == time)
            .flat_map(|(_, p)| p)
            .map(|(_, e)| e)
            .find(|e| e.str("name") == cache)?;
        let num = |n: &str, d: f64| v.str(n).parse::<f64>().unwrap_or(d);
        let source = match find(c, "tableSlicerCache") {
            Some(t) => Source::Table(
                t.str("tableId").parse().ok()?,
                t.str("column").parse().ok()?,
            ),
            None => Source::Pivots(pivots_of(c)),
        };
        let time = match time {
            false => None,
            true => {
                let s = find(c, "state")?;
                let b = find(s, "bounds")?;
                let pick = find(s, "selection").and_then(|p| {
                    Some((
                        sys_date(p, "startDate", self)?.floor(),
                        sys_date(p, "endDate", self)?.floor(),
                    ))
                });
                Some(self::Time {
                    level: num("level", 2.0).clamp(0.0, 3.0) as u8,
                    from: sys_date(b, "startDate", self)?,
                    to: sys_date(b, "endDate", self)?,
                    pick,
                    scroll: sys_date(v, "scrollPosition", self),
                })
            }
        };
        let text = |n: &str| v.str(n);
        Some(Slicer {
            caption: Some(text("caption"))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| name.clone()),
            show_caption: !matches!(&*text("showCaption"), "0" | "false")
                && !matches!(&*text("showHeader"), "0" | "false"),
            cols: num("columnCount", 1.0).clamp(1.0, 100.0) as u32,
            row: num("rowHeight", 241_300.0).clamp(100_000.0, 10_000_000.0),
            style: text("style"),
            start: num("startItem", 0.0).max(0.0) as usize,
            field: c.str("sourceName"),
            name,
            cache,
            source,
            time,
        })
    }

    /// つながっているピボットテーブル（シートの並び・番号）。
    fn slicer_pivots(&self, s: &Slicer) -> Vec<(usize, usize)> {
        match &s.source {
            Source::Pivots(list) => list
                .iter()
                .filter_map(|(id, n)| {
                    let i = self.sheets.iter().position(|s| s.extra.id == *id)?;
                    let mut all = self.sheets[i].extra.pivots.iter();
                    Some((i, all.position(|p| *p.name == **n)?))
                })
                .collect(),
            Source::Table(..) => Vec::new(),
        }
    }

    /// もとのテーブル（シート・テーブルの並び・列の並び）。
    fn slicer_table(&self, s: &Slicer) -> Option<(usize, usize, usize)> {
        let Source::Table(id, col) = s.source else {
            return None;
        };
        self.sheets.iter().enumerate().find_map(|(i, s)| {
            let k = s.tables.iter().position(|t| t.id == id)?;
            let c = s.tables[k].info.iter().position(|c| c.id == col)?;
            Some((i, k, c))
        })
    }

    /// 項目の並び（データのないものは後ろ）。
    pub fn slicer_items(&self, ctx: &Context, s: &Slicer) -> Vec<Entry> {
        let mut out = Vec::new();
        if let Some((i, k, c)) = self.slicer_table(s) {
            let sheet = &self.sheets[i];
            let t = &sheet.tables[k];
            // 絞り込みのボタンがなくても、条件は使える
            let f = table_filter(t, k);
            let col = f.area.left + c as u32;
            let all = autofilter::Filter {
                cols: f
                    .cols
                    .iter()
                    .filter(|x| x.col == c as u32)
                    .cloned()
                    .collect(),
                ..f.clone()
            };
            let (list, _) = autofilter::entries(self, ctx, i, &all, col, MAX_ITEMS);
            let live: std::collections::HashSet<String> = if f.cols.len() > all.cols.len() {
                let (l, _) = autofilter::entries(self, ctx, i, &f, col, MAX_ITEMS);
                l.into_iter().map(|e| e.text.to_lowercase()).collect()
            } else {
                list.iter().map(|e| e.text.to_lowercase()).collect()
            };
            let on = |t: &str| match f.test(col) {
                FilterTest::None => true,
                FilterTest::Values { blank, values, .. } => match t.is_empty() {
                    true => *blank,
                    false => values.iter().any(|v| v.eq_ignore_ascii_case(t) || v == t),
                },
                _ => false,
            };
            for (key, e) in list.into_iter().enumerate() {
                out.push(Entry {
                    on: on(&e.text),
                    live: live.contains(&e.text.to_lowercase()),
                    text: if e.text.is_empty() {
                        "(空白)".into()
                    } else {
                        e.text
                    },
                    key,
                });
            }
        } else if let Some(&(i, k)) = self.slicer_pivots(s).first()
            && let Some(t) = self.sheets[i].extra.pivots[k].table()
            && let Ok(d) = pivot::data(self, t.cache, false)
            && let Some(f) = field(&d, &s.field)
            && f < t.fields.len()
        {
            let gone = self.empty_items(&s.cache);
            for (key, on) in t.chosen(f).into_iter().enumerate().take(MAX_ITEMS) {
                let x = t.fields[f].items[key].x;
                out.push(Entry {
                    text: t.item_name(&d, f, key as u32).to_string(),
                    on,
                    live: !gone.contains(&x),
                    key,
                });
            }
        }
        out.sort_by_key(|e| !e.live);
        out
    }

    /// もとの一覧で、データがないとされた項目。
    fn empty_items(&self, cache: &str) -> std::collections::HashSet<u32> {
        let p = Parts::read(&self.exts);
        let mut all = p.list.iter().flat_map(|(_, p)| p).map(|(_, e)| e);
        let c = all.find(|e| e.str("name") == cache);
        let items = c.and_then(|c| find(c, "items"));
        items
            .into_iter()
            .flat_map(|i| &i.kids)
            .filter(|i| i.on("nd"))
            .filter_map(|i| i.str("x").parse().ok())
            .collect()
    }

    /// 項目を選ぶ（`on` は [`Workbook::slicer_items`] の並び）。
    pub fn slicer_choose(
        &mut self,
        ctx: &Context,
        s: &Slicer,
        on: &[bool],
        force: bool,
    ) -> io::Result<()> {
        let items = self.slicer_items(ctx, s);
        let all = on.iter().all(|o| *o);
        if let Some((i, k, c)) = self.slicer_table(s) {
            let t = &mut Arc::make_mut(&mut self.sheets[i].tables)[k];
            t.tests.retain(|x| x.col != c as u32);
            if !all {
                let mut blank = false;
                let mut values = Vec::new();
                for (e, _) in items.iter().zip(on).filter(|x| *x.1) {
                    match &*e.text {
                        "(空白)" => blank = true,
                        t => values.push(t.to_owned()),
                    }
                }
                t.tests.push(FilterCol {
                    col: c as u32,
                    no_button: false,
                    test: FilterTest::Values {
                        blank,
                        values,
                        dates: Vec::new(),
                    },
                });
            }
            autofilter::apply(self, ctx, i);
            return Ok(());
        }
        for at in self.slicer_pivots(s) {
            pivot::edit(self, ctx, at, force, &mut |t, d| {
                let Some(f) = field(d, &s.field) else {
                    return Ok(());
                };
                let mut flags = vec![true; t.fields[f].items.len()];
                for (e, o) in items.iter().zip(on) {
                    if let Some(x) = flags.get_mut(e.key) {
                        *x = *o;
                    }
                }
                t.choose(f, &flags);
                Ok(())
            })?;
        }
        Ok(())
    }

    /// タイムラインの期間を選ぶ（終わりの日も含む。`None` なら外す）。
    pub fn timeline_choose(
        &mut self,
        ctx: &Context,
        s: &Slicer,
        pick: Option<(f64, f64)>,
        force: bool,
    ) -> io::Result<()> {
        for at in self.slicer_pivots(s) {
            pivot::edit(self, ctx, at, force, &mut |t, d| {
                let Some(f) = field(d, &s.field) else {
                    return Ok(());
                };
                t.set_test(f, pick.map(|(a, b)| Test::Date(3, a, b)).as_ref());
                if pick.is_some() {
                    t.whole_days(&s.field);
                }
                Ok(())
            })?;
        }
        let sys = self.date_system;
        self.each_cache(&mut |_, e| {
            if e.str("name") != s.cache {
                return;
            }
            let Some(st) = find_mut(e, "state") else {
                return;
            };
            let prefix = st.prefix.clone();
            st.kids.retain(|k| k.name != "selection");
            st.set(
                "filterType",
                if pick.is_some() {
                    "dateBetween"
                } else {
                    "unknown"
                },
            );
            if let Some((a, b)) = pick {
                let mut p = Elem::named("selection");
                p.prefix = prefix;
                p.set("startDate", &iso(a, sys).unwrap_or_default());
                p.set("endDate", &iso(b, sys).unwrap_or_default());
                st.kids.insert(0, p);
            }
        });
        Ok(())
    }

    /// もとの一覧の名前。
    pub(crate) fn slicer_caches(&self) -> Vec<String> {
        if self.exts.is_empty() {
            return Vec::new();
        }
        let p = Parts::read(&self.exts);
        let all = p.list.iter().flat_map(|(_, l)| l);
        all.map(|(_, e)| e.str("name"))
            .filter(|n| !n.is_empty())
            .collect()
    }

    fn each_cache(&mut self, f: &mut dyn FnMut(Sort5, &mut Elem)) {
        if self.exts.is_empty() {
            return;
        }
        let mut p = Parts::read(&self.exts);
        for (k, list) in &mut p.list {
            list.iter_mut().for_each(|(_, e)| f(*k, e));
        }
        self.exts = Arc::new(p.write());
    }

    pub(crate) fn pivot_renamed(&mut self, tab: u32, old: &str, new: &str) {
        self.each_cache(&mut |_, e| {
            let list = e.kids.iter_mut().filter(|k| k.name == "pivotTables");
            for p in list.flat_map(|k| &mut k.kids) {
                if p.str("tabId") == tab.to_string() && p.str("name") == old {
                    p.set("name", new);
                }
            }
        });
    }

    /// 画面の設定（見出し・列の数・見た目・単位など）を変える。
    pub fn slicer_set(&mut self, sheet: usize, name: &str, attrs: &[(&str, String)]) {
        let x = Arc::make_mut(&mut self.sheets[sheet].extra);
        let mut p = Parts::read(&x.exts);
        let views = p.list.iter_mut().flat_map(|(_, l)| l);
        for v in views.flat_map(|(_, e)| &mut e.kids) {
            if v.str("name") == name {
                for (k, t) in attrs {
                    if t.is_empty() {
                        v.unset(k);
                    } else {
                        v.set(k, t);
                    }
                }
            }
        }
        x.exts = p.write();
    }

    /// 項目の一覧を、ピボットテーブルに合わせる（`d` は、もとのデータの行も読んだもの）。
    pub(crate) fn sync_slicers(&mut self, id: u32, d: &Data) {
        if self.exts.is_empty() {
            return;
        }
        let mut found: HashMap<String, Vec<(u32, bool, bool)>> = HashMap::new();
        let mut bounds: HashMap<String, (f64, f64)> = HashMap::new();
        let p = Parts::read(&self.exts);
        for (k, e) in p
            .list
            .iter()
            .flat_map(|(k, l)| l.iter().map(move |x| (k, &x.1)))
        {
            if !matches!(k, PivotCache | TimeCache) {
                continue;
            }
            let hit = pivots_of(e).iter().find_map(|(tab, n)| {
                let s = self.sheets.iter().find(|s| s.extra.id == *tab)?;
                let p = s.extra.pivots.iter().find(|p| *p.name == **n)?;
                (p.cache == id).then(|| p.table()).flatten()
            });
            let (Some(mut t), Some(f)) = (hit, field(d, &e.str("sourceName"))) else {
                continue;
            };
            if f >= t.fields.len() {
                continue;
            }
            let name = e.str("name");
            if *k == TimeCache {
                if let Some(b) = year_span(d, f) {
                    bounds.insert(name, b);
                }
                continue;
            }
            let on = t.chosen(f);
            let xs: Vec<u32> = t.fields[f].items.iter().map(|i| i.x).collect();
            // この列の絞り込みを外したときに、残る項目
            let all = vec![true; on.len()];
            t.choose(f, &all);
            let live = live_items(&t, d, f);
            found.insert(
                name,
                xs.into_iter()
                    .zip(on)
                    .map(|(x, o)| (x, o, live.contains(&x)))
                    .collect(),
            );
        }
        let sys = self.date_system;
        self.each_cache(&mut |_, e| {
            let name = e.str("name");
            if let Some(list) = found.get(&name)
                && let Some(items) = find_mut(e, "items")
            {
                items.set("count", &list.len().to_string());
                items.kids = list
                    .iter()
                    .map(|(x, on, live)| {
                        let mut i = Elem::with("i", "x", x);
                        i.prefix.clone_from(&items.prefix);
                        if *on {
                            i.set("s", "1");
                        }
                        if !live {
                            i.set("nd", "1");
                        }
                        i
                    })
                    .collect();
            }
            if let Some((a, b)) = bounds.get(&name)
                && let Some(x) = find_mut(e, "bounds")
            {
                x.set("startDate", &iso(*a, sys).unwrap_or_default());
                x.set("endDate", &iso(*b, sys).unwrap_or_default());
            }
        });
    }

    /// シート・テーブルに番号を付ける（スライサーが指す）。
    fn number_all(&mut self) {
        let ids: Vec<u32> = self.sheets.iter().map(|s| s.extra.id).collect();
        let mut top = ids.iter().copied().max().unwrap_or(0);
        for (i, s) in self.sheets.iter_mut().enumerate() {
            if ids[i] == 0 || ids[..i].contains(&ids[i]) {
                top += 1;
                Arc::make_mut(&mut s.extra).id = top;
            }
        }
        let used = |b: &Workbook| -> Vec<u32> {
            let t = b.sheets.iter().flat_map(|s| s.tables.iter());
            t.map(|t| t.id).collect()
        };
        let all = used(self);
        let mut top = all.iter().copied().max().unwrap_or(0);
        let mut seen = Vec::new();
        for s in &mut self.sheets {
            if s.tables.is_empty() {
                continue;
            }
            for t in Arc::make_mut(&mut s.tables) {
                if t.id == 0 || seen.contains(&t.id) {
                    top += 1;
                    t.id = top;
                }
                seen.push(t.id);
                let mut next = t.info.iter().map(|c| c.id).max().unwrap_or(0);
                for c in &mut t.info {
                    if c.id == 0 {
                        next += 1;
                        c.id = next;
                    }
                }
            }
        }
    }

    /// シート `from` を `to` に写したとき、スライサーも写す。`from` のテーブル・ピボットテーブルを
    /// 絞り込むものは、写しのほうを絞り込む。
    pub(crate) fn copy_slicers(&mut self, from: usize, to: usize) {
        if !self.sheets[to].shapes.iter().any(|o| name_of(o).is_some()) {
            return;
        }
        self.number_all();
        let ids = |s: &crate::Sheet| -> Vec<u32> { s.tables.iter().map(|t| t.id).collect() };
        let tables: Vec<(u32, u32)> = ids(&self.sheets[from])
            .into_iter()
            .zip(ids(&self.sheets[to]))
            .collect();
        let tabs = [from, to].map(|i| self.sheets[i].extra.id.to_string());
        let mut names: Vec<String> = Vec::new();
        for s in &self.sheets {
            for (_, l) in Parts::read(&s.extra.exts).list {
                names.extend(l.iter().flat_map(|(_, e)| &e.kids).map(|v| v.str("name")));
            }
        }
        let mut caches = Parts::read(&self.exts);
        // 写しをつなぐ、新しいキャッシュ（元の名前・新しい名前）
        let mut made: Vec<(String, String)> = Vec::new();
        let mut taken: Vec<String> = (caches.list.iter().flat_map(|(_, l)| l))
            .map(|(_, e)| e.str("name"))
            .collect();
        for (_, list) in &mut caches.list {
            let mut new = Vec::new();
            for (l, e) in list.iter() {
                let mut e = e.clone();
                let own = if let Some(t) = find_mut(&mut e, "tableSlicerCache") {
                    let id = t.str("tableId").parse().unwrap_or(0);
                    let hit = tables.iter().find(|x| x.0 == id);
                    hit.map(|x| t.set("tableId", &x.1.to_string())).is_some()
                } else if let Some(p) = e.kids.iter_mut().find(|k| k.name == "pivotTables") {
                    p.kids.retain(|k| k.str("tabId") == tabs[0]);
                    p.kids.iter_mut().for_each(|k| k.set("tabId", &tabs[1]));
                    !p.kids.is_empty()
                } else {
                    false
                };
                if !own {
                    continue;
                }
                let old = e.str("name");
                let name = fresh(&old, "", &taken);
                e.set("name", &name);
                e.unset_uid();
                taken.push(name.clone());
                made.push((old, name));
                new.push((l.clone(), e));
            }
            list.extend(new);
        }
        let look = crate::shape::look(self);
        let mut views = Parts::read(&self.sheets[from].extra.exts);
        let shapes = Arc::make_mut(&mut self.sheets[to].shapes);
        for (_, l) in &mut views.list {
            for v in l.iter_mut().flat_map(|(_, e)| &mut e.kids) {
                let old = v.str("name");
                let name = fresh(&old, " ", &names);
                for o in shapes.iter_mut() {
                    if name_of(o).is_some_and(|n| n == old) {
                        rename(o, &old, &name, &look);
                    }
                }
                v.set("name", &name);
                v.unset_uid();
                if let Some((_, c)) = made.iter().find(|c| c.0 == v.str("cache")) {
                    v.set("cache", c);
                }
                names.push(name);
            }
        }
        // ほかの拡張は、写したときに外している
        views.rest.clear();
        Arc::make_mut(&mut self.sheets[to].extra).exts = views.write();
        self.exts = Arc::new(caches.write());
    }

    /// 図のないスライサー・もとのないスライサーを片付け、写しには別の名前を付ける。
    pub fn tidy_slicers(&mut self) {
        let shown = |s: &crate::Sheet| s.shapes.iter().any(|o| name_of(o).is_some());
        if self.exts.is_empty()
            && self.sheets.iter().all(|s| s.extra.exts.is_empty())
            && !self.sheets.iter().any(shown)
        {
            return;
        }
        // もとのあるもの
        let mut caches = Parts::read(&self.exts);
        let mut live: Vec<String> = Vec::new();
        for (k, list) in &mut caches.list {
            for (_, e) in list.iter_mut() {
                let ok = match k {
                    TableCache => find(e, "tableSlicerCache").is_some_and(|t| {
                        let n = |a: &str| t.str(a).parse::<u32>().unwrap_or(0);
                        self.sheets.iter().flat_map(|s| s.tables.iter()).any(|d| {
                            d.id == n("tableId") && d.info.iter().any(|c| c.id == n("column"))
                        })
                    }),
                    _ => {
                        if let Some(p) = e.kids.iter_mut().find(|k| k.name == "pivotTables") {
                            p.kids.retain(|k| {
                                self.sheets.iter().any(|s| {
                                    s.extra.id.to_string() == k.str("tabId")
                                        && s.extra.pivots.iter().any(|p| *p.name == *k.str("name"))
                                })
                            });
                            !p.kids.is_empty()
                        } else {
                            false
                        }
                    }
                };
                if ok {
                    live.push(e.str("name"));
                }
            }
        }
        let look = crate::shape::look(self);
        let mut names: Vec<String> = Vec::new();
        let mut used: Vec<String> = Vec::new();
        // ほかのシートに写した図のための、画面の設定
        let mut all: Vec<(Sort5, Elem)> = Vec::new();
        for s in &self.sheets {
            for (k, l) in Parts::read(&s.extra.exts).list {
                all.extend(l.into_iter().flat_map(|(_, e)| e.kids).map(|v| (k, v)));
            }
        }
        for i in 0..self.sheets.len() {
            let s = &self.sheets[i];
            if s.extra.exts.is_empty() && !shown(s) {
                continue;
            }
            let mut p = Parts::read(&s.extra.exts);
            let mut views: Vec<(Sort5, Elem)> = Vec::new();
            for (k, l) in &mut p.list {
                for (_, e) in l.iter_mut() {
                    views.extend(std::mem::take(&mut e.kids).into_iter().map(|v| (*k, v)));
                }
            }
            let mut keep: Vec<(Sort5, Elem)> = Vec::new();
            let shapes = Arc::make_mut(&mut self.sheets[i].shapes);
            shapes.retain_mut(|o| {
                let Some(n) = name_of(o) else { return true };
                let time = o.sort() == Sort::Timeline;
                let of = |l: &[(Sort5, Elem)]| {
                    let mut l = l.iter();
                    l.find(|(k, v)| v.str("name") == n && (*k == Time) == time)
                        .cloned()
                };
                let moved = || {
                    let mut x = of(&all)?;
                    x.1.unset_prefixed();
                    Some(x)
                };
                let Some((k, mut v)) = of(&views).or_else(moved) else {
                    return false;
                };
                if !live.contains(&v.str("cache")) {
                    return false;
                }
                if names.contains(&n) {
                    let new = (2..)
                        .map(|k| format!("{n} {k}"))
                        .find(|x| !names.contains(x) && !all.iter().any(|a| a.1.str("name") == *x))
                        .unwrap_or_default();
                    rename(o, &n, &new, &look);
                    v.set("name", &new);
                    v.unset_uid();
                    names.push(new);
                } else {
                    names.push(n);
                }
                used.push(v.str("cache"));
                keep.push((k, v));
                true
            });
            for (k, v) in keep {
                let list = p.of(k);
                if list.is_empty() {
                    let xml = views_xml(k);
                    list.extend(part(k, &xml));
                }
                if let Some((_, e)) = list.first_mut() {
                    e.kids.push(v);
                }
            }
            Arc::make_mut(&mut self.sheets[i].extra).exts = p.write();
        }
        for (_, l) in &mut caches.list {
            l.retain(|(_, e)| {
                let n = e.str("name");
                live.contains(&n) && used.contains(&n)
            });
        }
        self.exts = Arc::new(caches.write());
    }

    /// スライサー・タイムラインを作る。`at` は、もとのピボットテーブルかテーブル（シート・番号）。
    /// 置く図を返す（位置は入れていない）。
    pub fn add_slicer(
        &mut self,
        ctx: &Context,
        sheet: usize,
        at: On,
        field_name: &str,
        time: bool,
    ) -> io::Result<Object> {
        self.number_all();
        let bad = |t: &str| io::Error::new(io::ErrorKind::InvalidInput, t.to_owned());
        let mut names = Vec::new();
        for s in &self.sheets {
            for (_, l) in Parts::read(&s.extra.exts).list {
                names.extend(l.iter().flat_map(|(_, e)| &e.kids).map(|v| v.str("name")));
            }
        }
        let free = |base: &str, used: &[String]| -> String {
            let hit = |n: &String| used.iter().any(|u| yy_formula::eq_text(u, n));
            std::iter::once(base.to_owned())
                .chain((1..).map(|k| format!("{base} {k}")))
                .find(|n| !hit(n))
                .unwrap_or_default()
        };
        let name = free(field_name, &names);
        let mut caches = Parts::read(&self.exts);
        let old: Vec<String> = caches
            .list
            .iter()
            .flat_map(|(_, l)| l)
            .map(|(_, e)| e.str("name"))
            .collect();
        let plain: String = field_name
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '_' })
            .collect();
        let base = match time {
            true => format!("NativeTimeline_{plain}"),
            false => format!("スライサー_{plain}"),
        };
        let cache = free(&base, &old).replace(' ', "");
        let (head, src) = (esc(&cache), esc(field_name));
        let (kind, xml) = match at {
            On::Table(i, k) => {
                let t = &self.sheets[i].tables[k];
                let c = t
                    .table
                    .columns
                    .iter()
                    .position(|c| yy_formula::eq_text(c, field_name))
                    .ok_or_else(|| bad("列がありません"))?;
                let xml = format!(
                    "<slicerCacheDefinition xmlns=\"{X14}\" xmlns:x=\"{MAIN}\" name=\"{head}\" sourceName=\"{src}\"><extLst><x:ext uri=\"{{2F2917AC-EB37-4324-AD4E-5DD8C200BD13}}\" xmlns:x15=\"{X15}\"><x15:tableSlicerCache tableId=\"{}\" column=\"{}\"/></x:ext></extLst></slicerCacheDefinition>",
                    t.id, t.info[c].id
                );
                (Table, xml)
            }
            On::Pivot(i, k) => {
                let p = &self.sheets[i].extra.pivots[k];
                let (id, tab, pname) = (p.cache, self.sheets[i].extra.id, esc(&p.name));
                let wide = pivot::ensure_wide_id(self, id)?;
                // 項目の一覧を作っておく
                let mut span = None;
                pivot::edit(self, ctx, (i, k), false, &mut |t, d| {
                    let f = field(d, field_name).ok_or_else(|| bad("列がありません"))?;
                    if time {
                        span = year_span(d, f);
                    }
                    t.list_items(d, f);
                    Ok(())
                })?;
                let list = format!(
                    "<pivotTables><pivotTable tabId=\"{tab}\" name=\"{pname}\"/></pivotTables>"
                );
                if time {
                    let (a, b) = span.ok_or_else(|| bad("日付だけの列ではありません"))?;
                    let sys = self.date_system;
                    let xml = format!(
                        "<timelineCacheDefinition xmlns=\"{X15}\" xmlns:x15=\"{X15}\" name=\"{head}\" sourceName=\"{src}\">{list}<state minimalRefreshVersion=\"6\" lastRefreshVersion=\"6\" pivotCacheId=\"{wide}\" filterType=\"unknown\"><bounds startDate=\"{}\" endDate=\"{}\"/></state></timelineCacheDefinition>",
                        iso(a, sys).unwrap_or_default(),
                        iso(b, sys).unwrap_or_default()
                    );
                    (Time, xml)
                } else {
                    let xml = format!(
                        "<slicerCacheDefinition xmlns=\"{X14}\" xmlns:x=\"{MAIN}\" name=\"{head}\" sourceName=\"{src}\">{list}<data><tabular pivotCacheId=\"{wide}\"><items count=\"0\"/></tabular></data></slicerCacheDefinition>"
                    );
                    (Pivot, xml)
                }
            }
        };
        let ckind = match kind {
            Table => TableCache,
            Time => TimeCache,
            _ => PivotCache,
        };
        caches.of(ckind).extend(part(ckind, &xml));
        self.exts = Arc::new(caches.write());
        let caption = esc(field_name);
        let view = match time {
            true => format!(
                "<timeline name=\"{}\" cache=\"{head}\" caption=\"{caption}\" level=\"2\" selectionLevel=\"2\"/>",
                esc(&name)
            ),
            false => format!(
                "<slicer name=\"{}\" cache=\"{head}\" caption=\"{caption}\" rowHeight=\"241300\"/>",
                esc(&name)
            ),
        };
        let x = Arc::make_mut(&mut self.sheets[sheet].extra);
        let mut views = Parts::read(&x.exts);
        let list = views.of(kind);
        if list.is_empty() {
            list.extend(part(kind, &views_xml(kind)));
        }
        if let (Some((_, e)), Ok(v)) = (list.first_mut(), Elem::parse(view.as_bytes())) {
            e.kids.push(v);
        }
        x.exts = views.write();
        if let On::Pivot(i, k) = at {
            // 選んでいる項目を部品に書く
            let id = self.sheets[i].extra.pivots[k].cache;
            let d = pivot::data(self, id, true)?;
            self.sync_slicers(id, &d);
        }
        Ok(object(&name, kind, &crate::shape::look(self)))
    }

    /// つなげられるピボットテーブル（シート・番号・つながっているか）。
    pub fn slicer_links(&self, s: &Slicer) -> Vec<((usize, usize), bool)> {
        let on = self.slicer_pivots(s);
        let Some(&(i, k)) = on.first() else {
            return Vec::new();
        };
        let id = self.sheets[i].extra.pivots[k].cache;
        pivot::users(self, id)
            .into_iter()
            .map(|p| (p, on.contains(&p)))
            .collect()
    }

    /// スライサーがつながるピボットテーブルを変える。選んでいるものを、新しくつないだものにも入れる。
    pub fn slicer_connect(
        &mut self,
        ctx: &Context,
        s: &Slicer,
        to: &[(usize, usize)],
    ) -> io::Result<()> {
        self.number_all();
        let list: Vec<(u32, String)> = to
            .iter()
            .map(|&(i, k)| {
                let x = &self.sheets[i].extra;
                (x.id, x.pivots[k].name.to_string())
            })
            .collect();
        self.each_cache(&mut |_, e| {
            if e.str("name") == s.cache
                && let Some(p) = e.kids.iter_mut().find(|k| k.name == "pivotTables")
            {
                let prefix = p.prefix.clone();
                p.kids = list
                    .iter()
                    .map(|(id, n)| {
                        let mut t = Elem::with("pivotTable", "tabId", id);
                        t.prefix.clone_from(&prefix);
                        t.set("name", n);
                        t
                    })
                    .collect();
            }
        });
        let now = Slicer {
            source: Source::Pivots(list),
            ..s.clone()
        };
        if let Some(t) = &s.time {
            return self.timeline_choose(ctx, &now, t.pick, false);
        }
        let on: Vec<bool> = self.slicer_items(ctx, s).iter().map(|e| e.on).collect();
        self.slicer_choose(ctx, &now, &on, false)
    }
}

/// もとにするもの（シートの並び・番号）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    Pivot(usize, usize),
    Table(usize, usize),
}

fn views_xml(k: Sort5) -> String {
    match k {
        Time => format!("<timelines xmlns=\"{X15}\"/>"),
        _ => format!("<slicers xmlns=\"{X14}\"/>"),
    }
}

fn table_filter(t: &crate::tables::TableDef, k: usize) -> autofilter::Filter {
    let d = &t.table;
    autofilter::Filter {
        owner: autofilter::Owner::Table(k),
        area: crate::style::Rect::new(
            d.r0,
            d.c0,
            d.r1 - u64::from(d.totals && d.r1 > d.r0),
            d.c1(),
        ),
        cols: t.tests.clone(),
        sort: Vec::new(),
    }
}

fn pivots_of(c: &Elem) -> Vec<(u32, String)> {
    c.kids
        .iter()
        .find(|k| k.name == "pivotTables")
        .into_iter()
        .flat_map(|p| &p.kids)
        .filter_map(|p| Some((p.str("tabId").parse().ok()?, p.str("name"))))
        .collect()
}

fn field(d: &Data, name: &str) -> Option<usize> {
    d.cols
        .iter()
        .position(|c| yy_formula::eq_text(&c.name, name))
}

fn live_items(t: &Table, d: &Data, f: usize) -> std::collections::HashSet<u32> {
    let col = d.column(f);
    match pivot::kept(t, d) {
        Ok(keep) => keep.iter().zip(col).filter(|k| *k.0).map(|k| k.1).collect(),
        Err(_) => col.into_iter().collect(),
    }
}

/// 日付の列の、始めの年の 1 月 1 日から、終わりの年の次の 1 月 1 日まで。
fn year_span(d: &Data, f: usize) -> Option<(f64, f64)> {
    let f = d.cols[f].group.as_ref().map_or(f, |g| g.base);
    let c = &d.cols[f];
    let mut span: Option<(f64, f64)> = None;
    let mut add = |k: &pivot::Key| match k {
        pivot::Key::Date(n) => {
            let s = span.get_or_insert((*n, *n));
            *s = (s.0.min(*n), s.1.max(*n));
            true
        }
        pivot::Key::Blank => true,
        _ => false,
    };
    let ok = match &c.items {
        Some(v) => v.iter().all(&mut add),
        None => c.raw.iter().all(&mut add),
    };
    let (a, b) = span.filter(|_| ok)?;
    let (y0, y1) = (ymd(a, d.sys)?.0, ymd(b, d.sys)?.0);
    Some((date(y0, 1, 1, d.sys)?, date(y1 + 1, 1, 1, d.sys)?))
}

type Sys = yy_numfmt::DateSystem;

fn ymd(n: f64, sys: Sys) -> Option<(i32, u32, u32)> {
    let t = yy_numfmt::date::datetime_from_serial(sys, n.floor())?;
    Some((t.year, t.month, t.day))
}

fn date(y: i32, m: u32, d: u32, sys: Sys) -> Option<f64> {
    yy_numfmt::date::serial_from_date(sys, y, m, d)
}

fn object(name: &str, kind: Sort5, look: &Look) -> Object {
    const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
    const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let n = esc(name);
    let (need, uri, body, what) = match kind {
        Time => (
            "xmlns:tsle=\"http://schemas.microsoft.com/office/drawing/2012/timeslicer\" Requires=\"tsle\"",
            "http://schemas.microsoft.com/office/drawing/2012/timeslicer",
            format!(
                "<tsle:timeslicer xmlns:tsle=\"http://schemas.microsoft.com/office/drawing/2012/timeslicer\" name=\"{n}\"/>"
            ),
            "タイムライン",
        ),
        k => (
            if k == Table {
                "xmlns:sle15=\"http://schemas.microsoft.com/office/drawing/2012/slicer\" Requires=\"sle15\""
            } else {
                "xmlns:a14=\"http://schemas.microsoft.com/office/drawing/2010/main\" Requires=\"a14\""
            },
            "http://schemas.microsoft.com/office/drawing/2010/slicer",
            format!(
                "<sle:slicer xmlns:sle=\"http://schemas.microsoft.com/office/drawing/2010/slicer\" name=\"{n}\"/>"
            ),
            "スライサー",
        ),
    };
    let xml = format!(
        "<mc:AlternateContent xmlns:xdr=\"{XDR}\" xmlns:a=\"{A}\" xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"><mc:Choice {need}><xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"2\" name=\"{n}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></xdr:xfrm><a:graphic><a:graphicData uri=\"{uri}\">{body}</a:graphicData></a:graphic></xdr:graphicFrame></mc:Choice><mc:Fallback><xdr:sp macro=\"\" textlink=\"\"><xdr:nvSpPr><xdr:cNvPr id=\"0\" name=\"\"/><xdr:cNvSpPr><a:spLocks noTextEdit=\"1\"/></xdr:cNvSpPr></xdr:nvSpPr><xdr:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"1828800\" cy=\"1828800\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:solidFill><a:prstClr val=\"white\"/></a:solidFill></xdr:spPr><xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"ja-JP\" sz=\"1100\"/><a:t>{what}</a:t></a:r></a:p></xdr:txBody></xdr:sp></mc:Fallback></mc:AlternateContent>"
    );
    Object {
        place: crate::geom::Placement::OneCell,
        ..crate::shape::object(name, xml, Vec::new(), look)
    }
}

// ---- 表示 ------------------------------------------------------------------------------

/// 項目の色（塗り・枠・文字）。
type Paint = (u32, u32, u32);

struct Colors {
    edge: u32,
    line: u32,
    /// 選んでいる・いない × データがある・ない
    on: [Paint; 2],
    off: [Paint; 2],
}

fn colors(style: &str, look: &Look) -> Colors {
    let accent = |k: usize| look.theme.0[3 + k.clamp(1, 6)];
    let num = |t: &str| style.strip_prefix(t).and_then(|n| n.parse::<usize>().ok());
    let light = |a: u32| Colors {
        edge: a,
        line: a,
        on: [
            (tint(a, 0.6), 0x99_9999, 0),
            (tint(a, 0.8), 0xCC_CCCC, 0x82_8282),
        ],
        off: [(0xFF_FFFF, 0xCC_CCCC, 0), (0xFF_FFFF, 0xE0_E0E0, 0x82_8282)],
    };
    if let Some(k) = num("SlicerStyleDark") {
        let a = accent(k);
        let pale = tint(a, 0.6);
        return Colors {
            on: [(a, a, 0xFF_FFFF), (pale, pale, tint(a, -0.25))],
            off: [(0xC0_C0C0, 0xC0_C0C0, 0), (0xDF_DFDF, 0xDF_DFDF, 0x95_9595)],
            ..light(a)
        };
    }
    if style == "SlicerStyleOther1" {
        return Colors {
            edge: 0x80_8080,
            line: 0xA6_A6A6,
            on: [(0xBF_BFBF, 0x99_9999, 0), (0xD9_D9D9, 0xCC_CCCC, 0x82_8282)],
            ..light(0x80_8080)
        };
    }
    light(accent(num("SlicerStyleLight").unwrap_or(1)))
}

/// 余白・見出しの下の線・項目の始まり（ポイント）。
const PAD: f32 = 6.75;
const RULE: f32 = 20.5;
const TOP: f32 = 25.0;
const GAP: f32 = 2.3;
const BAR: f32 = 13.0;

struct Grid {
    top: f32,
    pitch: f32,
    height: f32,
    cols: usize,
    width: f32,
    /// 見えている行の数（端数も）・全部の行の数
    shown: f32,
    rows: usize,
    bar: bool,
}

fn grid(s: &Slicer, n: usize, (w, h): (f32, f32), z: f32) -> Grid {
    let top = if s.show_caption { TOP } else { PAD } * z;
    let row = (s.row / crate::geom::PT) as f32 + 0.9;
    let pitch = (row + GAP) * z;
    let cols = s.cols.max(1) as usize;
    let rows = n.div_ceil(cols);
    let room = (h - top - PAD * z).max(1.0);
    let shown = room / pitch;
    // 下の余白に少し入るだけなら、つまみは出さない
    let bar = rows as f32 * pitch - GAP * z > room + 3.0 * z;
    let side = if bar { (BAR + 3.75) * z } else { 0.0 };
    Grid {
        top,
        pitch,
        height: row * z,
        cols,
        width: (w - 2.0 * PAD * z - side).max(1.0),
        shown,
        rows,
        bar,
    }
}

impl Grid {
    /// 一番上に置ける行の、終わり。
    fn last(&self) -> usize {
        self.rows
            .saturating_sub((self.shown + 0.05).floor().max(1.0) as usize)
    }

    fn cell(&self, i: usize, top: usize, z: f32) -> Option<Box4> {
        let row = (i / self.cols).checked_sub(top)?;
        let y = self.top + row as f32 * self.pitch;
        let one = (self.width + GAP * z) / self.cols as f32;
        let x = PAD * z + (i % self.cols) as f32 * one;
        Some((x, y, x + one - GAP * z, y + self.height))
    }
}

/// 日付の区切り（始まり）と、上・下の見出し。
fn units(t: &Time, sys: Sys) -> Vec<(f64, f64)> {
    let Some((mut y, mut m, _)) = ymd(t.from, sys) else {
        return Vec::new();
    };
    if t.level == 3 {
        let n = (t.to - t.from).clamp(0.0, 40_000.0) as usize;
        return (0..n)
            .map(|i| (t.from + i as f64, t.from + i as f64 + 1.0))
            .collect();
    }
    let step = [12, 3, 1][t.level as usize];
    let mut out = Vec::new();
    m = 1 + (m - 1) / step * step;
    let mut at = date(y, m, 1, sys).unwrap_or(t.from);
    while at < t.to && out.len() < 10_000 {
        m += step;
        if m > 12 {
            m -= 12;
            y += 1;
        }
        let Some(next) = date(y, m, 1, sys) else {
            break;
        };
        out.push((at, next));
        at = next;
    }
    out
}

const UNIT: f32 = 24.4;
const LEVELS: [&str; 4] = ["年", "四半期", "月", "日"];

struct Band {
    units: Vec<(f64, f64)>,
    first: usize,
    n: usize,
    /// 1 つの幅
    one: f32,
    y: [f32; 5],
}

fn band(t: &Time, scroll: Option<f64>, show: bool, w: f32, z: f32, sys: Sys) -> Band {
    let units = units(t, sys);
    let n = (((w - 2.0 * PAD * z) / (UNIT * z)).floor().max(1.0) as usize).max(1);
    let want = scroll
        .or(t.pick.map(|p| p.0))
        .or(t.scroll)
        .unwrap_or(t.from);
    let at = units.partition_point(|u| u.1 <= want);
    // 選んでいる期間に合わせるときは、1 つ前から見せる
    let at = at.saturating_sub(usize::from(scroll.is_none() && t.pick.is_some()));
    let first = at.min(units.len().saturating_sub(n));
    let up = if show { 0.0 } else { RULE + 2.5 };
    Band {
        first,
        n: n.min(units.len()),
        one: UNIT * z,
        // 期間・上の見出し・下の見出し・帯・スクロール
        y: [35.0, 58.0, 77.0, 87.5, 105.0].map(|y| (y - up) * z),
        units,
    }
}

/// 期間の書き方。
fn span_text(t: &Time, sys: Sys) -> String {
    let Some((a, b)) = t.pick else {
        return "すべての期間".into();
    };
    let (Some(a), Some(b)) = (ymd(a, sys), ymd(b, sys)) else {
        return String::new();
    };
    let q = |m: u32| (m - 1) / 3 + 1;
    let one = |d: (i32, u32, u32), year: bool, month: bool| {
        let y = if year {
            format!("{} 年", d.0)
        } else {
            String::new()
        };
        let sep = if year { " " } else { "" };
        match t.level {
            0 => format!("{} 年", d.0),
            1 => format!("{y}{sep}第 {} 四半期", q(d.1)),
            2 => format!("{y}{sep}{} 月", d.1),
            _ if month => format!("{y}{sep}{} 月 {} 日", d.1, d.2),
            _ => format!("{} 日", d.2),
        }
    };
    let same = match t.level {
        0 => a.0 == b.0,
        1 => (a.0, q(a.1)) == (b.0, q(b.1)),
        2 => (a.0, a.1) == (b.0, b.1),
        _ => a == b,
    };
    if same {
        return one(a, true, true);
    }
    format!(
        "{} ～ {}",
        one(a, true, true),
        one(b, a.0 != b.0, (a.0, a.1) != (b.0, b.1))
    )
}

impl Workbook {
    /// スライサー・タイムラインを描く。`scroll` は、画面で動かした位置。
    pub fn slicer_draw(
        &self,
        ctx: &Context,
        s: &Slicer,
        (w, h): (f32, f32),
        z: f32,
        scroll: Option<f64>,
    ) -> Vec<Item> {
        let look = crate::shape::look(self);
        let c = colors(&s.style.replace("TimeSlicerStyle", "SlicerStyle"), &look);
        let mut d = Draw::new(z);
        d.panel((0.0, 0.0, w, h), 0xFF_FFFF, c.edge);
        let on_any = match &s.time {
            Some(t) => t.pick.is_some(),
            None => false,
        };
        let items = match s.time {
            Some(_) => Vec::new(),
            None => self.slicer_items(ctx, s),
        };
        let narrowed = on_any || items.iter().any(|e| !e.on);
        if s.show_caption {
            let end = w - (PAD + 18.0) * z;
            d.text(
                &s.caption,
                (PAD * z, 2.0 * z, end, RULE * z),
                (11.0, 0, true),
                0,
            );
            let y = RULE * z;
            d.line(vec![(PAD * z, y), (w - PAD * z, y)], 1.0 * z, c.line);
            clear_mark(&mut d, w, z, narrowed);
        }
        if let Some(t) = &s.time {
            timeline(&mut d, t, s.show_caption, scroll, (w, h), z, &c, self);
            return d.out;
        }
        let g = grid(s, items.len(), (w, h), z);
        let top = scroll
            .map_or(s.start / g.cols, |v| v.max(0.0) as usize)
            .min(g.last());
        let end = h - PAD * z;
        for (i, e) in items.iter().enumerate() {
            let Some(b) = g.cell(i, top, z) else { continue };
            if b.1 >= end {
                break;
            }
            let (fill, edge, ink) = match e.on {
                true => c.on[usize::from(!e.live)],
                false => c.off[usize::from(!e.live)],
            };
            let cut = (b.0, b.1, b.2, b.3.min(end));
            d.panel(cut, fill, edge);
            if b.3 <= end + 6.0 * z {
                d.text(
                    &e.text,
                    (b.0 + 3.75 * z, b.1, b.2, b.3),
                    (11.0, ink, false),
                    0,
                );
            }
        }
        if g.bar {
            let b = (w - (PAD + BAR) * z, g.top, w - PAD * z, end);
            let room = b.3 - b.1;
            let size = (room * (g.shown / g.rows as f32)).max(10.0 * z);
            let y = b.1 + (room - size) * top as f32 / g.last().max(1) as f32;
            d.fill(b, 0xF0_F0F0);
            d.fill((b.0 + 3.0 * z, y, b.2 - 3.0 * z, y + size), 0xA8_A8A8);
        }
        d.out
    }

    /// 押した所。
    pub fn slicer_hit(
        &self,
        ctx: &Context,
        s: &Slicer,
        (x, y): (f32, f32),
        (w, h): (f32, f32),
        z: f32,
        scroll: Option<f64>,
    ) -> Hit {
        if s.show_caption && y < RULE * z {
            return match x > w - (PAD + 16.0) * z {
                true => Hit::Clear,
                false => Hit::Frame,
            };
        }
        if let Some(t) = &s.time {
            let b = band(t, scroll, s.show_caption, w, z, self.date_system);
            if y > b.y[0] - 9.0 * z && y < b.y[0] + 9.0 * z && x > w - 50.0 * z {
                return Hit::Level;
            }
            let i = ((x - PAD * z) / b.one).floor();
            let on = i >= 0.0 && (i as usize) < b.n;
            if y >= b.y[2] - 9.0 * z && y < b.y[4] - 2.0 * z && on {
                return b
                    .units
                    .get(b.first + i as usize)
                    .map_or(Hit::Frame, |u| Hit::Span(u.0, u.1 - 1.0));
            }
            if y >= b.y[4] && y < b.y[4] + 14.0 * z && b.units.len() > b.n {
                let last = b.units.len() - b.n;
                let to = if x < (PAD + 12.0) * z {
                    b.first.saturating_sub(1)
                } else if x > w - (PAD + 12.0) * z {
                    (b.first + 1).min(last)
                } else {
                    let k = (x - (PAD + 12.0) * z) / (w - 2.0 * (PAD + 12.0) * z);
                    let at = (k * b.units.len() as f32) as usize;
                    at.saturating_sub(b.n / 2).min(last)
                };
                return Hit::Scroll(b.units[to].0);
            }
            return Hit::Frame;
        }
        let n = self.slicer_items(ctx, s).len();
        let g = grid(s, n, (w, h), z);
        let top = scroll
            .map_or(s.start / g.cols, |v| v.max(0.0) as usize)
            .min(g.last());
        if y > h - PAD * z {
            return Hit::Frame;
        }
        if g.bar && x > w - (PAD + BAR) * z {
            let k = (y - g.top) / (h - PAD * z - g.top).max(1.0);
            let now = top as f32 / g.rows.max(1) as f32;
            let page = g.shown.floor().max(1.0) as usize;
            // つまみより上なら前へ、下なら次へ 1 画面分
            let to = if k < now {
                top.saturating_sub(page)
            } else if k > now + g.shown / g.rows as f32 {
                (top + page).min(g.last())
            } else {
                top
            };
            return Hit::Scroll(to as f64);
        }
        (0..n)
            .find(|&i| {
                g.cell(i, top, z)
                    .is_some_and(|b| x >= b.0 && x < b.2 && y >= b.1 && y < b.3)
            })
            .map_or(Hit::Frame, Hit::Item)
    }

    /// ホイールで動かした位置（`by` は行・区切りの数）。
    pub fn slicer_wheel(
        &self,
        ctx: &Context,
        s: &Slicer,
        size: (f32, f32),
        z: f32,
        scroll: Option<f64>,
        by: i64,
    ) -> f64 {
        let go = |now: usize, last: usize| (now as i64 + by).clamp(0, last as i64) as usize;
        if let Some(t) = &s.time {
            let b = band(t, scroll, s.show_caption, size.0, z, self.date_system);
            let last = b.units.len().saturating_sub(b.n);
            return b.units.get(go(b.first, last)).map_or(t.from, |u| u.0);
        }
        let g = grid(s, self.slicer_items(ctx, s).len(), size, z);
        let top = scroll.map_or(s.start / g.cols, |v| v.max(0.0) as usize);
        go(top.min(g.last()), g.last()) as f64
    }
}

/// 絞り込みを外すしるし（じょうごと×）。
fn clear_mark(d: &mut Draw, w: f32, z: f32, on: bool) {
    let c = if on { 0x40_4040 } else { 0xC4_C4C4 };
    let (x, y) = (w - (PAD + 11.0) * z, 6.0 * z);
    let p = |a: f32, b: f32| (x + a * z, y + b * z);
    d.poly(
        vec![
            p(0.0, 0.0),
            p(8.0, 0.0),
            p(5.0, 4.0),
            p(5.0, 8.0),
            p(3.0, 9.0),
            p(3.0, 4.0),
        ],
        c,
    );
    let r = if on { 0xC0_2020 } else { 0xC4_C4C4 };
    d.line(vec![p(6.5, 5.5), p(10.0, 9.0)], 1.2 * z, r);
    d.line(vec![p(10.0, 5.5), p(6.5, 9.0)], 1.2 * z, r);
}

#[allow(clippy::too_many_arguments)]
fn timeline(
    d: &mut Draw,
    t: &Time,
    show: bool,
    scroll: Option<f64>,
    (w, h): (f32, f32),
    z: f32,
    c: &Colors,
    book: &Workbook,
) {
    let sys = book.date_system;
    let b = band(t, scroll, show, w, z, sys);
    let gray = 0x75_7575;
    let y = b.y;
    let fit = |b: f32| b < h - 2.0 * z;
    if fit(y[0]) {
        let row = |x0: f32, x1: f32| (x0, y[0] - 9.0 * z, x1, y[0] + 9.0 * z);
        d.text(
            &span_text(t, sys),
            row(PAD * z - 3.0 * z, w - 46.0 * z),
            (11.0, c.edge, false),
            0,
        );
        d.text(
            LEVELS[t.level as usize],
            row(w - 50.0 * z, w - 16.0 * z),
            (9.0, gray, false),
            2,
        );
        let x = w - 14.0 * z;
        d.poly(
            vec![
                (x, y[0] - 1.5 * z),
                (x + 5.5 * z, y[0] - 1.5 * z),
                (x + 2.75 * z, y[0] + 1.5 * z),
            ],
            gray,
        );
    }
    let shown = b.units.iter().enumerate().skip(b.first).take(b.n);
    let mut last = None;
    for (i, u) in shown {
        let Some((yy, m, day)) = ymd(u.0, sys) else {
            continue;
        };
        let x = PAD * z + (i - b.first) as f32 * b.one;
        let (up, low) = match t.level {
            0 => (String::new(), format!("{yy}")),
            1 => (format!("{yy}"), format!("Q{}", (m - 1) / 3 + 1)),
            2 => (format!("{yy}"), format!("{m}")),
            _ => (format!("{yy} 年 {m} 月"), format!("{day}")),
        };
        let small = (9.0, gray, false);
        if last.as_ref() != Some(&up) && fit(y[1]) {
            let wide = (x + b.one * 4.0).min(w - PAD * z);
            d.text(
                &up,
                (x - 2.0 * z, y[1] - 7.0 * z, wide, y[1] + 7.0 * z),
                small,
                0,
            );
            last = Some(up);
        }
        if fit(y[2]) {
            d.text(
                &low,
                (x - 2.0 * z, y[2] - 7.0 * z, x + b.one, y[2] + 7.0 * z),
                small,
                0,
            );
        }
        if fit(y[3] + 6.0 * z) {
            let on = t.pick.is_some_and(|p| u.0 <= p.1 && u.1 > p.0);
            let fill = if on { c.edge } else { 0xD9_D9D9 };
            d.fill((x, y[3], x + b.one - 1.5 * z, y[3] + 12.0 * z), fill);
        }
    }
    if fit(y[4] + 12.0 * z) && !b.units.is_empty() {
        let (l, r) = (PAD * z, w - PAD * z);
        let q = 12.0 * z;
        d.arrow((l, y[4], l + q, y[4] + q), 3);
        d.arrow((r - q, y[4], r, y[4] + q), 1);
        let long = (r - l - 2.0 * q).max(1.0);
        let n = b.units.len() as f32;
        let size = (long * b.n as f32 / n).max(10.0 * z).min(long);
        let span = (b.units.len() - b.n).max(1) as f32;
        let x = l + q + (long - size) * b.first as f32 / span;
        d.panel((x, y[4], x + size, y[4] + q), 0xFF_FFFF, 0xAB_ABAB);
    }
}

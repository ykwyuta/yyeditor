//! ピボットテーブルのもとのデータ（キャッシュ）の読み書きと、もとの表の読み直し。

use std::collections::HashMap;
use std::fmt::Write;
use std::io;
use std::sync::Arc;

use yy_numfmt::DateSystem;
use yy_numfmt::date::{
    DateTime, civil_from_days, datetime_from_serial, days_from_civil, serial_from_datetime,
};

use super::{Cache, err};
use crate::extra::Frag;
use crate::formula::Evaluator;
use crate::shape::{Blob, Link, Target};
use crate::style::Rect;
use crate::value::Value;
use crate::xlsx::xml::{Elem, Event, Xml, esc};
use crate::{Context, Workbook};

/// もとのデータのセルの数の上限。
const MAX_CELLS: u64 = 60_000_000;
/// ファイルに行ごとの値を書く行数の上限（これより多ければ、Excel が開くときに読み直す）。
const MAX_SAVED: usize = 300_000;
const MAX_FIELDS: usize = 16_384;
const RECORDS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheRecords";

/// 値。
#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    Blank,
    Num(f64),
    Date(f64),
    Text(Arc<str>),
    Bool(bool),
    Err(Arc<str>),
}

/// ほかのところ（データベースなど）から読んだ 1 列。日付は 1900 年からの番号。
#[derive(Clone, Debug, Default)]
pub struct Given {
    pub name: String,
    pub keys: Vec<Key>,
}

/// 日付の番号（1899 年 12 月 30 日が 0）を、Excel の番号にする。番号にできない昔の日付は `None`。
pub fn dated(n: f64) -> Option<Key> {
    // Excel の番号は、1900 年 2 月まで 1 日ずれている
    let n = if n < 61.0 { n - 1.0 } else { n };
    match n {
        n if n >= 0.0 => Some(Key::Date(n)),
        // 時刻だけの値は 1899 年 12 月 30 日になる
        n if n >= -1.0 => Some(Key::Date(n + 1.0)),
        _ => None,
    }
}

/// 読んだ列を、もとの表の列にする。空・同じ名前の見出しは、番号を付けて分ける。
pub(crate) fn of_given(list: Vec<Given>, sys: DateSystem) -> io::Result<Vec<Col>> {
    let rows = list.first().map_or(0, |c| c.keys.len());
    if rows == 0 {
        return err("読んだデータに行がありません");
    }
    if rows as u64 * list.len() as u64 > MAX_CELLS || list.len() > MAX_FIELDS {
        return err("読んだデータが大きすぎます");
    }
    let mut out: Vec<Col> = Vec::new();
    for (i, g) in list.into_iter().enumerate() {
        let base = match g.name.trim() {
            "" => format!("列{}", i + 1),
            n => n.to_owned(),
        };
        let free = |n: &str| !out.iter().any(|x| yy_formula::eq_text(&x.name, n));
        let name = if free(&base) {
            base
        } else {
            (2..)
                .map(|k| format!("{base}{k}"))
                .find(|n| free(n))
                .unwrap_or_default()
        };
        let mut col = Col::new(name.into());
        col.raw = g.keys;
        col.raw.resize(rows, Key::Blank);
        let (mut any, mut time) = (false, false);
        for k in &mut col.raw {
            let Key::Date(n) = k else { continue };
            if sys == DateSystem::D1904 {
                *n -= 1462.0;
            }
            if datetime_from_serial(sys, *n).is_none() {
                *k = Key::Num(*n);
                continue;
            }
            any = true;
            time |= n.fract() != 0.0;
        }
        if any {
            col.fmt = Some(if time { "yyyy/m/d h:mm" } else { "yyyy/m/d" }.into());
        }
        out.push(col);
    }
    Ok(out)
}

/// 同じ項目かを比べるための形。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Id {
    Blank,
    Num(u64),
    Text(String),
    Bool(bool),
    Err(String),
}

impl Key {
    pub(super) fn id(&self) -> Id {
        match self {
            Key::Blank => Id::Blank,
            Key::Num(n) | Key::Date(n) => Id::Num((n + 0.0).to_bits()),
            Key::Text(t) => Id::Text(t.to_lowercase()),
            Key::Bool(b) => Id::Bool(*b),
            Key::Err(e) => Id::Err(e.to_string()),
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Key::Num(n) | Key::Date(n) => Some(*n),
            _ => None,
        }
    }

    pub(crate) fn value(&self) -> Value {
        match self {
            Key::Blank => Value::Empty,
            Key::Num(n) | Key::Date(n) => Value::Number(*n),
            Key::Text(t) => Value::Text(t.clone()),
            Key::Bool(b) => Value::Bool(*b),
            Key::Err(e) => Value::Text(e.clone()),
        }
    }

    /// 並べるときの順。
    pub(super) fn cmp(&self, o: &Key) -> std::cmp::Ordering {
        crate::query::cmp_values(&self.value(), &o.value())
    }

    fn read(e: &str, v: &str, sys: DateSystem) -> Option<Key> {
        Some(match e {
            "m" => Key::Blank,
            "n" => Key::Num(v.parse().ok().filter(|n: &f64| n.is_finite())?),
            "d" => Key::Date(from_iso(v, sys)?),
            "s" => Key::Text(v.into()),
            "b" => Key::Bool(matches!(v, "1" | "true")),
            "e" => Key::Err(v.into()),
            _ => return None,
        })
    }

    fn write(&self, o: &mut String, sys: DateSystem) {
        let _ = match self {
            Key::Blank => write!(o, "<m/>"),
            Key::Num(n) => write!(o, "<n v=\"{n}\"/>"),
            Key::Date(n) => match iso(*n, sys) {
                Some(t) => write!(o, "<d v=\"{t}\"/>"),
                None => write!(o, "<n v=\"{n}\"/>"),
            },
            Key::Text(t) => write!(o, "<s v=\"{}\"/>", esc(t)),
            Key::Bool(b) => write!(o, "<b v=\"{}\"/>", u8::from(*b)),
            Key::Err(e) => write!(o, "<e v=\"{}\"/>", esc(e)),
        };
    }
}

/// `2024-01-19T00:00:00` の形にする。
pub(crate) fn iso(n: f64, sys: DateSystem) -> Option<String> {
    let d = datetime_from_serial(sys, n)?;
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        d.year, d.month, d.day, d.hour, d.minute, d.second
    ))
}

pub(crate) fn from_iso(s: &str, sys: DateSystem) -> Option<f64> {
    let (d, t) = s.split_once('T').unwrap_or((s, "0:0:0"));
    let mut d = d.splitn(3, '-').map(|x| x.parse::<u32>().ok());
    let mut t = t
        .trim_end_matches('Z')
        .splitn(3, ':')
        .map(|x| x.split('.').next().and_then(|x| x.parse::<u32>().ok()));
    let mut date = DateTime {
        year: d.next()?? as _,
        month: d.next()??,
        day: d.next()??,
        ..DateTime::default()
    };
    date.hour = t.next()??;
    date.minute = t.next()??;
    date.second = t.next()??;
    if !yy_numfmt::date::valid_date(date.year, date.month, date.day) {
        return None;
    }
    serial_from_datetime(sys, &date)
}

/// まとめ方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    /// 数の幅
    Range,
    Seconds,
    Minutes,
    Hours,
    Days,
    Months,
    Quarters,
    Years,
    /// 選んだ項目（項目ごとの組の番号）
    Picked,
}

const BYS: [(By, &str); 8] = [
    (By::Range, "range"),
    (By::Seconds, "seconds"),
    (By::Minutes, "minutes"),
    (By::Hours, "hours"),
    (By::Days, "days"),
    (By::Months, "months"),
    (By::Quarters, "quarters"),
    (By::Years, "years"),
];

/// ほかの列をまとめた列。
#[derive(Clone, Debug)]
pub struct Group {
    pub base: usize,
    pub by: By,
    pub start: f64,
    pub end: f64,
    pub step: f64,
    /// 始まり・終わりを、もとのデータから決める
    pub auto: (bool, bool),
    pub items: Vec<Key>,
    /// `Picked` のときの、もとの項目 → 組
    pub map: Vec<u32>,
}

/// 列。
#[derive(Clone, Debug)]
pub struct Col {
    pub name: Arc<str>,
    /// 項目の一覧（なければ、行ごとに `raw` の値を持つ）
    pub items: Option<Vec<Key>>,
    pub ix: Vec<u32>,
    pub raw: Vec<Key>,
    /// 表示形式（なければ標準）
    pub fmt: Option<Arc<str>>,
    pub group: Option<Group>,
    /// もとの表の列か（まとめた列・計算の列は違う）
    pub real: bool,
    /// 計算フィールドの式
    pub formula: Option<String>,
    elem: Elem,
}

/// もとのデータ。
#[derive(Clone, Debug)]
pub struct Data {
    pub cols: Vec<Col>,
    pub rows: usize,
    pub sys: DateSystem,
    /// 計算アイテム
    pub made: Vec<Made>,
    root: Elem,
    /// もとの場所の、ほかのブックへの関連（XML の順）
    outs: Vec<Link>,
    /// 行ごとの値をまだ読んでいない
    pub empty: bool,
    /// 保存し直す必要がある
    pub(super) dirty: bool,
    /// 列の番号の変わり方（古い番号 → 新しい番号）
    pub(super) moved: Option<Vec<Option<usize>>>,
    /// 式が変わった（同じデータのピボットテーブルを、すべて計算し直す）
    pub(super) recalc: bool,
}

/// 計算アイテム。
#[derive(Clone, Debug)]
pub struct Made {
    pub field: usize,
    /// 項目の番号
    pub x: u32,
    pub formula: String,
}

impl Made {
    fn read(e: &Elem) -> Option<Made> {
        let refs = e.kid("pivotArea")?.kid("references")?;
        let [r] = &refs.kids[..] else { return None };
        let [x] = &r.kids[..] else { return None };
        Some(Made {
            field: r.str("field").parse().ok()?,
            x: x.str("v").parse().ok()?,
            formula: e.str("formula"),
        })
    }

    fn elem(&self) -> Elem {
        let mut r = Elem::with("reference", "field", &self.field);
        r.set("count", "1");
        r.kids.push(Elem::with("x", "v", &self.x));
        let mut refs = Elem::with("references", "count", "1");
        refs.kids.push(r);
        let mut a = Elem::with("pivotArea", "cacheIndex", "1");
        a.set("outline", "0");
        a.set("fieldPosition", "0");
        a.kids.push(refs);
        let mut e = Elem::with("calculatedItem", "formula", &self.formula);
        e.kids.push(a);
        e
    }
}

impl Col {
    fn new(name: Arc<str>) -> Col {
        let mut elem = Elem::named("cacheField");
        elem.set("name", &name);
        elem.set("numFmtId", "0");
        Col {
            name,
            items: None,
            ix: Vec::new(),
            raw: Vec::new(),
            fmt: None,
            group: None,
            real: true,
            formula: None,
            elem,
        }
    }

    /// 項目の一覧（まとめた列なら組の名前）。
    pub fn keys(&self) -> &[Key] {
        match (&self.group, &self.items) {
            (Some(g), _) => &g.items,
            (None, Some(i)) => i,
            _ => &[],
        }
    }

    /// 値の一覧を作り、行ごとの値を番号にする。`old` の並びはそのまま残す。
    fn share(&mut self) {
        if self.raw.is_empty() && self.items.is_some() {
            return;
        }
        let mut items = self.items.take().unwrap_or_default();
        let mut at: HashMap<Id, u32> = HashMap::new();
        for (i, k) in items.iter().enumerate() {
            at.entry(k.id()).or_insert(i as u32);
        }
        self.ix = std::mem::take(&mut self.raw)
            .into_iter()
            .map(|k| {
                *at.entry(k.id()).or_insert_with(|| {
                    items.push(k);
                    items.len() as u32 - 1
                })
            })
            .collect();
        self.items = Some(items);
    }

    pub fn key(&self, row: usize) -> &Key {
        match &self.items {
            Some(i) if self.raw.is_empty() => self
                .ix
                .get(row)
                .and_then(|&x| i.get(x as usize))
                .unwrap_or(&Key::Blank),
            _ => self.raw.get(row).unwrap_or(&Key::Blank),
        }
    }
}

impl Group {
    fn read(e: &Elem, sys: DateSystem) -> Option<Group> {
        let base = e.str("base").parse().ok()?;
        let items: Vec<Key> = e
            .kid("groupItems")?
            .kids
            .iter()
            .filter_map(|k| Key::read(&k.name, &k.str("v"), sys))
            .collect();
        let mut g = Group {
            base,
            by: By::Picked,
            start: 0.0,
            end: 0.0,
            step: 1.0,
            auto: (true, true),
            items,
            map: Vec::new(),
        };
        if let Some(d) = e.kid("discretePr") {
            g.map = d
                .kids
                .iter()
                .map(|x| x.str("v").parse().unwrap_or(0))
                .collect();
            return Some(g);
        }
        let r = e.kid("rangePr")?;
        let by = r.str("groupBy");
        g.by = BYS.iter().find(|b| b.1 == by).map_or(By::Range, |b| b.0);
        g.auto = (
            r.tag().flag("autoStart").unwrap_or(true),
            r.tag().flag("autoEnd").unwrap_or(true),
        );
        let num = |n: &str, d: &str| {
            let t = r.str(d);
            match t.is_empty() {
                true => r.str(n).parse().ok(),
                false => from_iso(&t, sys),
            }
        };
        g.start = num("startNum", "startDate")?;
        g.end = num("endNum", "endDate")?;
        let step = r.str("groupInterval").parse::<f64>();
        g.step = step
            .ok()
            .filter(|s| *s > 0.0 && s.is_finite())
            .unwrap_or(1.0);
        Some(g)
    }

    fn elem(&self, old: Option<&Elem>, sys: DateSystem) -> Elem {
        let mut e = old.cloned().unwrap_or_else(|| Elem::named("fieldGroup"));
        e.set("base", &self.base.to_string());
        e.kids.clear();
        if self.by == By::Picked {
            let mut d = Elem::named("discretePr");
            d.set("count", &self.map.len().to_string());
            d.kids = self.map.iter().map(|x| Elem::with("x", "v", x)).collect();
            e.kids.push(d);
        } else {
            let mut r = Elem::named("rangePr");
            if !self.auto.0 {
                r.set("autoStart", "0");
            }
            if !self.auto.1 {
                r.set("autoEnd", "0");
            }
            if self.by == By::Range {
                r.set("startNum", &self.start.to_string());
                r.set("endNum", &self.end.to_string());
            } else {
                let name = BYS.iter().find(|b| b.0 == self.by).map_or("", |b| b.1);
                r.set("groupBy", name);
                r.set("startDate", &iso(self.start, sys).unwrap_or_default());
                r.set("endDate", &iso(self.end, sys).unwrap_or_default());
            }
            if self.step != 1.0 {
                r.set("groupInterval", &self.step.to_string());
            }
            e.kids.push(r);
        }
        let mut g = Elem::named("groupItems");
        g.set("count", &self.items.len().to_string());
        g.kids = self.items.iter().map(|k| key_elem(k, sys)).collect();
        e.kids.push(g);
        e
    }

    /// 値の入る組の番号。
    pub(super) fn of(&self, k: &Key, x: u32, sys: DateSystem) -> u32 {
        let last = (self.items.len() as u32).saturating_sub(1);
        if self.by == By::Picked {
            return self.map.get(x as usize).copied().unwrap_or(0).min(last);
        }
        let Some(n) = k.number() else {
            // 数でないものは、最後に足した項目（空白など）
            let id = k.id();
            let at = self.items.iter().position(|i| i.id() == id);
            return at.map_or(0, |i| i as u32);
        };
        // 範囲の外は、始めと終わりの組
        let out = self.outside();
        let i = if n < self.start {
            0
        } else if n >= self.end && self.by != By::Range || n > self.end {
            return out.1;
        } else {
            let date = || datetime_from_serial(sys, n);
            match self.by {
                By::Range => ((n - self.start) / self.step).floor() as u32 + 1,
                By::Days if self.step > 1.0 => ((n - self.start) / self.step).floor() as u32 + 1,
                By::Days => date().map_or(0, |d| {
                    // うるう年の並び
                    let a = days_from_civil(2000, d.month, d.day) - days_from_civil(2000, 1, 1);
                    a as u32 + 1
                }),
                By::Months => date().map_or(0, |d| d.month),
                By::Quarters => date().map_or(0, |d| d.month.div_ceil(3)),
                By::Years => {
                    let y = datetime_from_serial(sys, self.start).map_or(0, |d| d.year);
                    date().map_or(0, |d| (d.year - y) as u32 + 1)
                }
                By::Hours => date().map_or(0, |d| d.hour + 1),
                By::Minutes => date().map_or(0, |d| d.minute + 1),
                By::Seconds => date().map_or(0, |d| d.second + 1),
                By::Picked => 0,
            }
        };
        i.min(out.1)
    }

    /// 「始まりより前」「終わりより後」の組の番号。
    fn outside(&self) -> (u32, u32) {
        let extra = self
            .items
            .iter()
            .rev()
            .take_while(|k| !matches!(k, Key::Text(_)))
            .count();
        (0, (self.items.len() - extra).saturating_sub(1) as u32)
    }

    /// 組の名前を作り直す。
    pub(super) fn remake(&mut self, base: &Col, sys: DateSystem) {
        if self.by == By::Picked {
            let keys = base.items.as_deref().unwrap_or_default();
            for k in keys.iter().skip(self.map.len()) {
                self.map.push(self.items.len() as u32);
                self.items.push(k.clone());
            }
            return;
        }
        let nums = |f: fn(f64, f64) -> f64| {
            let all = 0..base.ix.len().max(base.raw.len());
            all.filter_map(|r| base.key(r).number()).reduce(f)
        };
        let (Some(lo), Some(hi)) = (nums(f64::min), nums(f64::max)) else {
            return;
        };
        let (old0, old1) = (self.start, self.end);
        if self.auto.0 {
            self.start = if self.by == By::Range { lo } else { lo.floor() };
        }
        if self.auto.1 {
            self.end = if self.by == By::Range {
                hi
            } else {
                hi.floor() + 1.0
            };
        }
        let whole = |r: usize| base.key(r).number().is_none_or(|n| n.fract() == 0.0);
        let mut odd: Vec<Key> = Vec::new();
        for r in 0..base.ix.len().max(base.raw.len()) {
            let k = base.key(r);
            if k.number().is_none() && !odd.iter().any(|o| o.id() == k.id()) {
                odd.push(k.clone());
            }
        }
        let text = |s: String| Key::Text(s.into());
        let same = (old0, old1) == (self.start, self.end) && !self.items.is_empty();
        let mut items = std::mem::take(&mut self.items);
        items.truncate(
            items
                .iter()
                .rposition(|k| matches!(k, Key::Text(_)))
                .map_or(0, |i| i + 1),
        );
        if !same {
            // 今の書き方（日本語か）を残す
            let ja = items.len() < 3
                || items
                    .iter()
                    .any(|k| matches!(k, Key::Text(t) if t.contains(['年','月','期'])));
            let day = |n: f64| {
                let Some(d) = datetime_from_serial(sys, n) else {
                    return String::new();
                };
                match ja {
                    true => format!("{}/{}/{}", d.year, d.month, d.day),
                    false => format!("{}/{}/{}", d.month, d.day, d.year),
                }
            };
            let named = |n: usize, f: &dyn Fn(usize) -> String| -> Vec<Key> {
                match items.len() == n + 2 {
                    true => items[1..=n].to_vec(),
                    false => (0..n).map(|i| text(f(i))).collect(),
                }
            };
            let body: Vec<Key> = match self.by {
                By::Range => {
                    let n = (((self.end - self.start) / self.step).floor() + 1.0)
                        .clamp(1.0, 10_000.0) as usize;
                    let all = 0..base.ix.len().max(base.raw.len());
                    let int = self.start.fract() == 0.0
                        && self.step.fract() == 0.0
                        && all.clone().all(whole);
                    let show = |n: f64| Value::Number((n * 1e9).round() / 1e9).general_text();
                    (0..n)
                        .map(|i| {
                            let a = self.start + self.step * i as f64;
                            let b = a + self.step - f64::from(u8::from(int));
                            text(match int && a == b {
                                true => show(a),
                                false => format!("{}-{}", show(a), show(b)),
                            })
                        })
                        .collect()
                }
                By::Years => {
                    let y = |n: f64| datetime_from_serial(sys, n).map_or(1900, |d| d.year);
                    let tail = if ja { "年" } else { "" };
                    (y(self.start)..=y(self.end - 1.0))
                        .map(|y| text(format!("{y}{tail}")))
                        .collect()
                }
                By::Quarters => named(4, &|i| format!("第{}四半期", i + 1)),
                By::Months => named(12, &|i| format!("{}月", i + 1)),
                By::Days if self.step > 1.0 => {
                    let n = ((self.end - self.start) / self.step)
                        .ceil()
                        .clamp(1.0, 10_000.0);
                    (0..n as usize)
                        .map(|i| {
                            let a = self.start + self.step * i as f64;
                            text(format!("{} - {}", day(a), day(a + self.step - 1.0)))
                        })
                        .collect()
                }
                By::Days => named(366, &|i| {
                    let (_, m, d) = civil_from_days(days_from_civil(2000, 1, 1) + i as i64);
                    format!("{m}月{d}日")
                }),
                By::Hours => named(24, &|i| format!("{i}時")),
                By::Minutes => named(60, &|i| format!(":{i:02}")),
                By::Seconds => named(60, &|i| format!(":{i:02}")),
                By::Picked => Vec::new(),
            };
            let show = |n: f64| Value::Number(n).general_text();
            let (a, b) = match self.by {
                By::Range => (
                    show(self.start),
                    show(self.start + self.step * body.len() as f64),
                ),
                _ => (day(self.start), day(self.end)),
            };
            items = body;
            items.insert(0, text(format!("<{a}")));
            items.push(text(format!(">{b}")));
        }
        items.extend(odd);
        self.items = items;
    }
}

fn key_elem(k: &Key, sys: DateSystem) -> Elem {
    match k {
        Key::Blank => Elem::named("m"),
        Key::Num(n) => Elem::with("n", "v", n),
        Key::Date(n) => match iso(*n, sys) {
            Some(t) => Elem::with("d", "v", &t),
            None => Elem::with("n", "v", n),
        },
        Key::Text(t) => Elem::with("s", "v", t),
        Key::Bool(b) => Elem::with("b", "v", &u8::from(*b)),
        Key::Err(e) => Elem::with("e", "v", e),
    }
}

/// 項目の一覧の要素（値の種類の属性を付ける）。
fn shared(c: &Col, sys: DateSystem, made: &[u32]) -> Elem {
    let mut e = Elem::named("sharedItems");
    let n = c.ix.len().max(c.raw.len());
    let used: Box<dyn Iterator<Item = &Key>> = match &c.items {
        Some(i) if c.raw.is_empty() => Box::new(i.iter()),
        _ => Box::new((0..n).map(|r| c.key(r))),
    };
    let (mut blank, mut text, mut num, mut date, mut int, mut long) =
        (false, false, false, false, true, false);
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for k in used {
        match k {
            Key::Blank => blank = true,
            Key::Num(x) => {
                num = true;
                int &= x.fract() == 0.0;
            }
            Key::Date(_) => date = true,
            Key::Text(t) => {
                text = true;
                long |= t.len() > 255 && t.encode_utf16().count() > 255;
            }
            Key::Bool(_) | Key::Err(_) => text = true,
        }
        if let Some(x) = k.number() {
            lo = lo.min(x);
            hi = hi.max(x);
        }
    }
    let mut on = |n: &str, v: bool| e.set(n, if v { "1" } else { "0" });
    if !text && !blank && (num || date) {
        on("containsSemiMixedTypes", false);
    }
    if date && !text && !num {
        on("containsNonDate", false);
    }
    if date {
        on("containsDate", true);
    }
    if !text && (num || date || blank) {
        on("containsString", false);
    }
    if blank {
        on("containsBlank", true);
    }
    if (num || date) && text || num && date {
        on("containsMixedTypes", true);
    }
    if num {
        on("containsNumber", true);
        if int {
            on("containsInteger", true);
        }
    }
    if date {
        // 終わりは、最後の日の次の日
        e.set("minDate", &iso(lo, sys).unwrap_or_default());
        let hi = if hi.fract() == 0.0 { hi + 1.0 } else { hi };
        e.set("maxDate", &iso(hi, sys).unwrap_or_default());
    } else if num {
        e.set("minValue", &lo.to_string());
        e.set("maxValue", &hi.to_string());
    }
    if let Some(i) = c.items.as_ref().filter(|_| c.raw.is_empty()) {
        e.set("count", &i.len().to_string());
        e.kids = i.iter().map(|k| key_elem(k, sys)).collect();
        for x in made {
            if let Some(k) = e.kids.get_mut(*x as usize) {
                k.set("f", "1");
            }
        }
    }
    if long {
        e.set("longText", "1");
    }
    e
}

fn fmt_of(e: &Elem) -> Option<Arc<str>> {
    super::code_of(&e.str("numFmtId"))
}

impl Data {
    /// 定義を読む（`rows` なら、行ごとの値も）。
    pub fn read(c: &Cache, sys: DateSystem, rows: bool) -> io::Result<Data> {
        let mut root = Elem::parse(c.def.xml.as_bytes())?;
        let list = root.kid("cacheFields").map_or(&[][..], |f| &f.kids);
        if list.len() > MAX_FIELDS {
            return err("ピボットテーブルの列が多すぎます");
        }
        let mut cols: Vec<Col> = Vec::new();
        for e in list {
            let items = e.kid("sharedItems").filter(|s| !s.kids.is_empty());
            let formula = e.str("formula");
            let g = e.kid("fieldGroup");
            cols.push(Col {
                name: e.str("name").into(),
                items: items.map(|s| {
                    let all = s.kids.iter();
                    all.map(|k| Key::read(&k.name, &k.str("v"), sys).unwrap_or(Key::Blank))
                        .collect()
                }),
                ix: Vec::new(),
                raw: Vec::new(),
                fmt: fmt_of(e),
                group: g.and_then(|g| Group::read(g, sys)),
                real: e.tag().flag("databaseField") != Some(false),
                formula: (!formula.is_empty()).then_some(formula),
                elem: {
                    let mut e = e.clone();
                    e.kids.retain(|k| k.name != "sharedItems");
                    e
                },
            });
        }
        let n = cols.len();
        for c in &mut cols {
            if c.group.as_ref().is_some_and(|g| g.base >= n) {
                return err("ピボットテーブルのデータが壊れています");
            }
        }
        let mut made: Vec<Made> = Vec::new();
        if let Some(l) = root.kid("calculatedItems") {
            made.extend(l.kids.iter().take(10_000).filter_map(Made::read));
        }
        made.retain(|m| {
            cols.get(m.field)
                .is_some_and(|c| c.group.is_none() && (m.x as usize) < c.keys().len())
        });
        let mut outs = Vec::new();
        for k in &mut root.kids {
            source_links(k, &mut |id| {
                let i: Option<usize> = id.strip_prefix(crate::shape::REL)?.parse().ok();
                outs.push(c.def.links.get(i?)?.clone());
                None
            });
        }
        let mut d = Data {
            cols,
            rows: 0,
            sys,
            made,
            recalc: false,
            outs,
            root,
            empty: true,
            dirty: false,
            moved: None,
        };
        if rows {
            d.records(c)?;
        }
        Ok(d)
    }

    fn records(&mut self, c: &Cache) -> io::Result<()> {
        let part = c.def.links.iter().find_map(|l| match &l.to {
            Target::Part(b) if l.kind == RECORDS => Some(b),
            _ => None,
        });
        let Some(b) = part else { return Ok(()) };
        let real: Vec<usize> = (0..self.cols.len())
            .filter(|&i| self.cols[i].real)
            .collect();
        let mut x = Xml::new(&b.bytes[..]);
        let (mut at, mut rows) = (0, 0usize);
        loop {
            match x.next()? {
                Event::Start(t) if t.name == "r" => {
                    at = 0;
                    rows += 1;
                    if rows as u64 * real.len() as u64 > MAX_CELLS {
                        return err("ピボットテーブルのデータが多すぎます");
                    }
                }
                Event::Start(t) if rows > 0 && t.name.len() == 1 => {
                    let Some(c) = real.get(at).map(|&i| &mut self.cols[i]) else {
                        continue;
                    };
                    at += 1;
                    let v = t.attr("v").unwrap_or_default();
                    if t.name == "x" {
                        let i: u32 = v.parse().unwrap_or(0);
                        match &c.items {
                            Some(list) if (i as usize) < list.len() => c.ix.push(i),
                            _ => return err("ピボットテーブルのデータが壊れています"),
                        }
                    } else if let Some(k) = Key::read(t.name, &v, self.sys) {
                        c.raw.push(k);
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        for &i in &real {
            let c = &mut self.cols[i];
            if !c.raw.is_empty() && !c.ix.is_empty() {
                return err("ピボットテーブルのデータが壊れています");
            }
            if c.raw.is_empty() {
                c.ix.resize(rows, 0);
            } else {
                c.raw.resize(rows, Key::Blank);
                c.items = None;
            }
        }
        self.rows = rows;
        self.empty = false;
        Ok(())
    }

    /// 新しいデータ。
    pub(super) fn blank(source: Elem, sys: DateSystem) -> Data {
        let mut root = Elem::named("pivotCacheDefinition");
        root.add_attrs(" xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"");
        for (n, v) in [
            ("refreshedDate", "45292"),
            ("createdVersion", "6"),
            ("refreshedVersion", "6"),
            ("minRefreshableVersion", "3"),
        ] {
            root.set(n, v);
        }
        root.kids.push(source);
        Data {
            cols: Vec::new(),
            rows: 0,
            sys,
            made: Vec::new(),
            recalc: false,
            outs: Vec::new(),
            root,
            empty: true,
            dirty: false,
            moved: None,
        }
    }

    pub(super) fn source(&self) -> Option<&Elem> {
        self.root.kid("cacheSource")
    }

    pub(super) fn set_source(&mut self, e: Elem) {
        self.outs.clear();
        match self.root.kids.iter_mut().find(|k| k.name == "cacheSource") {
            Some(s) => *s = e,
            None => self.root.kids.insert(0, e),
        }
    }

    /// `.xlsx` の拡張にある番号（スライサーが指す）。
    pub fn wide_id(&self) -> Option<u32> {
        let ext = self.root.kid("extLst")?;
        let mut all = ext.kids.iter().flat_map(|e| &e.kids);
        all.find(|k| k.name == "pivotCacheDefinition")?
            .str("pivotCacheId")
            .parse()
            .ok()
    }

    pub(super) fn set_wide_id(&mut self, id: u32) {
        let mut d = Elem::named("x14:pivotCacheDefinition");
        d.set("pivotCacheId", &id.to_string());
        let mut e = Elem::named("ext");
        e.set("uri", "{725AE2AE-9491-48be-B2B4-4EB974FC3084}");
        e.add_attrs(" xmlns:x14=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\"");
        e.kids.push(d);
        match self.root.kids.iter_mut().find(|k| k.name == "extLst") {
            Some(l) => l.kids.push(e),
            None => {
                let mut l = Elem::named("extLst");
                l.kids.push(e);
                self.root.kids.push(l);
            }
        }
    }

    /// 列を項目の一覧にする。
    pub(super) fn list(&mut self, f: usize) {
        let f = self.cols[f].group.as_ref().map_or(f, |g| g.base);
        self.dirty |= self.cols[f].items.is_none() || !self.cols[f].raw.is_empty();
        self.cols[f].share();
    }

    /// 行の項目の番号。
    pub fn item(&self, f: usize, row: usize) -> u32 {
        let c = &self.cols[f];
        match &c.group {
            Some(g) => {
                let b = &self.cols[g.base];
                g.of(b.key(row), b.ix.get(row).copied().unwrap_or(0), self.sys)
            }
            None => c.ix.get(row).copied().unwrap_or(0),
        }
    }

    /// 列のすべての行の項目の番号。
    pub(crate) fn column(&self, f: usize) -> Vec<u32> {
        let mut v = self.numbers(f);
        // 項目の一覧のない列（壊れたファイル）は、どの項目でもないものとする
        v.resize(self.rows, u32::MAX);
        v
    }

    fn numbers(&self, f: usize) -> Vec<u32> {
        let c = &self.cols[f];
        let Some(g) = &c.group else {
            return c.ix.clone();
        };
        let b = &self.cols[g.base];
        if let Some(keys) = b.items.as_ref().filter(|_| b.raw.is_empty()) {
            // 項目ごとに 1 回だけ調べる
            let of: Vec<u32> = keys
                .iter()
                .enumerate()
                .map(|(x, k)| g.of(k, x as u32, self.sys))
                .collect();
            return b
                .ix
                .iter()
                .map(|&x| of.get(x as usize).copied().unwrap_or(0))
                .collect();
        }
        b.raw.iter().map(|k| g.of(k, 0, self.sys)).collect()
    }

    /// 保存する形。
    pub(super) fn cache(&self, id: u32) -> Cache {
        let mut root = self.root.clone();
        let keep = self.rows <= MAX_SAVED && !self.empty;
        for (n, v) in [("saveData", !keep), ("refreshOnLoad", !keep)] {
            root.unset(n);
            if v {
                root.set(n, if n == "saveData" { "0" } else { "1" });
            }
        }
        root.unset("r:id");
        root.set("recordCount", &self.rows.to_string());
        if keep {
            root.add_attrs(&format!(" r:id=\"{}0\"", crate::shape::REL));
        } else {
            root.unset("recordCount");
        }
        let mut f = Elem::named("cacheFields");
        f.set("count", &self.cols.len().to_string());
        for (i, c) in self.cols.iter().enumerate() {
            let mut e = c.elem.clone();
            e.set("name", &c.name);
            e.set("numFmtId", &super::code_attr(c.fmt.as_deref()));
            let group = e.kids.iter().position(|k| k.name == "fieldGroup");
            if let Some(g) = &c.group {
                let new = g.elem(group.map(|i| &e.kids[i]), self.sys);
                match group {
                    Some(i) => e.kids[i] = new,
                    None => e.kids.insert(0, new),
                }
            }
            if c.real {
                let made = self.made.iter().filter(|m| m.field == i);
                let made: Vec<u32> = made.map(|m| m.x).collect();
                e.kids.insert(0, shared(c, self.sys, &made));
            }
            f.kids.push(e);
        }
        match root.kids.iter_mut().find(|k| k.name == "cacheFields") {
            Some(k) => *k = f,
            None => {
                let at = 1.min(root.kids.len());
                root.kids.insert(at, f);
            }
        }
        // 1 つの項目の式でないもの（読めないもの）は、そのまま残す
        let at = root.kids.iter().position(|k| k.name == "calculatedItems");
        let old = at.map(|i| root.kids.remove(i));
        let odd = old.into_iter().flat_map(|e| e.kids);
        let mut list = Elem::named("calculatedItems");
        list.kids = odd.filter(|e| Made::read(e).is_none()).collect();
        list.kids.extend(self.made.iter().map(Made::elem));
        if !list.kids.is_empty() {
            list.set("count", &list.kids.len().to_string());
            let after = [
                "cacheSource",
                "cacheFields",
                "cacheHierarchies",
                "kpis",
                "tupleCache",
            ];
            let at = root.kids.iter().rposition(|k| after.contains(&&*k.name));
            root.kids.insert(at.map_or(0, |i| i + 1), list);
        }
        let mut links = Vec::new();
        if keep {
            links.push(Link {
                kind: RECORDS.to_owned(),
                to: Target::Part(Arc::new(Blob {
                    name: "pivotCache/pivotCacheRecords".to_owned(),
                    ext: "xml".to_owned(),
                    ctype: "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheRecords+xml".to_owned(),
                    bytes: self.record_xml().into_bytes(),
                    links: Vec::new(),
                })),
            });
        }
        let mut outs = self.outs.iter();
        for k in &mut root.kids {
            source_links(k, &mut |_| {
                links.push(outs.next()?.clone());
                Some(format!("{}{}", crate::shape::REL, links.len() - 1))
            });
        }
        Cache {
            id,
            def: Frag {
                xml: root.text().into(),
                links,
            },
        }
    }

    fn record_xml(&self) -> String {
        let mut o = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<pivotCacheRecords xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"",
        );
        let _ = write!(o, " count=\"{}\">", self.rows);
        for r in 0..self.rows {
            o.push_str("<r>");
            for c in self.cols.iter().filter(|c| c.real) {
                match c.items.is_some() && c.raw.is_empty() {
                    true => {
                        let _ = write!(o, "<x v=\"{}\"/>", c.ix[r]);
                    }
                    false => c.key(r).write(&mut o, self.sys),
                }
            }
            o.push_str("</r>");
        }
        o.push_str("</pivotCacheRecords>");
        o
    }

    /// もとの表を読み直す。列の移った先は `moved` に入れる。
    pub fn reload(
        &mut self,
        book: &Workbook,
        ctx: &Context,
        listed: &dyn Fn(usize) -> bool,
    ) -> io::Result<()> {
        let sets = self.source().and_then(|s| s.kid("consolidation"));
        let fresh = match sets {
            Some(c) => consolidate(book, ctx, c, &self.cols, self.sys)?,
            None => {
                let (sheet, area) = place(self.source(), book)?;
                read_area(book, ctx, sheet, area, self.sys)?
            }
        };
        self.absorb(fresh, listed)
    }

    /// データ モデル・分析サービスのデータか。
    pub(super) fn is_model(&self) -> bool {
        self.root.kid("cacheHierarchies").is_some()
    }

    /// 読み直した列に入れ替える。
    pub(super) fn absorb(
        &mut self,
        fresh: Vec<Col>,
        listed: &dyn Fn(usize) -> bool,
    ) -> io::Result<()> {
        let rows = fresh.first().map_or(0, |c| c.raw.len());
        let old = std::mem::take(&mut self.cols);
        let mut map = vec![None; old.len()];
        for (i, o) in old.iter().enumerate().filter(|o| o.1.real) {
            map[i] = fresh
                .iter()
                .position(|c| c.name.to_lowercase() == o.name.to_lowercase());
        }
        let mut cols = fresh;
        for (i, o) in old.iter().enumerate() {
            let Some(c) = map[i].map(|k| &mut cols[k]) else {
                continue;
            };
            c.elem = o.elem.clone();
            c.items = o.items.clone();
            c.group = o.group.clone();
            if c.fmt.is_none() && o.fmt.is_some() {
                c.fmt = o.fmt.clone();
            }
        }
        // まとめた列は後ろに続ける
        for (i, o) in old.iter().enumerate().filter(|o| !o.1.real) {
            let live = match &o.group {
                Some(g) => map[g.base].is_some(),
                None => true,
            };
            if live {
                map[i] = Some(cols.len());
                cols.push(o.clone());
            }
        }
        let on: Vec<bool> = {
            let mut on = vec![false; cols.len()];
            for (i, to) in map.iter().enumerate() {
                if let Some(k) = to {
                    on[*k] |= listed(i);
                }
            }
            on
        };
        for (c, on) in cols.iter_mut().zip(on) {
            if !c.real {
                continue;
            }
            let plain = c
                .raw
                .iter()
                .all(|k| k.number().is_some() || *k == Key::Blank);
            if on || c.items.is_some() || !plain {
                c.share();
            }
        }
        for i in 0..cols.len() {
            if let Some(mut g) = cols[i].group.take() {
                g.base = map[g.base].unwrap_or(0);
                cols[g.base].share();
                g.remake(&cols[g.base], self.sys);
                cols[i].group = Some(g);
            }
            if let Some(e) = cols[i]
                .elem
                .kids
                .iter_mut()
                .find(|k| k.name == "fieldGroup")
                && let Ok(p) = e.str("par").parse::<usize>()
            {
                match map.get(p).copied().flatten() {
                    Some(p) => e.set("par", &p.to_string()),
                    None => e.unset("par"),
                }
            }
        }
        self.cols = cols;
        self.move_made(&map);
        self.rows = rows;
        self.empty = false;
        self.dirty = true;
        self.moved = Some(map);
        Ok(())
    }

    fn move_made(&mut self, map: &[Option<usize>]) {
        self.made
            .retain_mut(|m| match map.get(m.field).copied().flatten() {
                Some(f) => {
                    m.field = f;
                    true
                }
                None => false,
            });
    }

    /// 計算アイテムか。
    pub fn is_made(&self, f: usize, x: u32) -> bool {
        self.made.iter().any(|m| (m.field, m.x) == (f, x))
    }

    /// 計算フィールドを足す・式を変える。
    pub(super) fn set_formula(&mut self, own: Option<usize>, name: &str, formula: &str) -> usize {
        self.dirty = true;
        self.recalc = true;
        let i = own.unwrap_or_else(|| {
            let mut c = Col::new(name.into());
            c.real = false;
            c.elem.set("databaseField", "0");
            self.cols.push(c);
            self.cols.len() - 1
        });
        let c = &mut self.cols[i];
        c.elem.set("formula", formula);
        c.formula = Some(formula.to_owned());
        i
    }

    /// 計算フィールドを消す（後ろの列の番号は詰める）。
    pub(super) fn drop_formula(&mut self, f: usize) {
        self.dirty = true;
        self.recalc = true;
        let map: Vec<Option<usize>> = (0..self.cols.len())
            .map(|i| match i.cmp(&f) {
                std::cmp::Ordering::Less => Some(i),
                std::cmp::Ordering::Equal => None,
                std::cmp::Ordering::Greater => Some(i - 1),
            })
            .collect();
        self.cols.remove(f);
        self.renumber(&map);
        self.moved = Some(map);
    }

    /// 列の番号が変わった分、ほかの列を指す番号を直す。
    fn renumber(&mut self, map: &[Option<usize>]) {
        self.move_made(map);
        for c in &mut self.cols {
            if let Some(g) = &mut c.group {
                g.base = map[g.base].unwrap_or(0);
            }
            for e in c.elem.kids.iter_mut().filter(|k| k.name == "fieldGroup") {
                if let Ok(p) = e.str("par").parse::<usize>() {
                    match map.get(p).copied().flatten() {
                        Some(p) => e.set("par", &p.to_string()),
                        None => e.unset("par"),
                    }
                }
            }
        }
    }

    /// 計算アイテムを足す・式を変える。
    pub(super) fn set_made(&mut self, f: usize, name: &str, formula: &str) {
        self.list(f);
        self.dirty = true;
        self.recalc = true;
        let keys = self.cols[f].items.get_or_insert_with(Vec::new);
        // 前に消した同じ名前の項目があれば、それを使う
        let old = keys
            .iter()
            .position(|k| matches!(k, Key::Text(t) if yy_formula::eq_text(t, name)));
        let x = old.unwrap_or_else(|| {
            keys.push(Key::Text(name.into()));
            keys.len() - 1
        }) as u32;
        let formula = formula.to_owned();
        match self.made.iter_mut().find(|m| (m.field, m.x) == (f, x)) {
            Some(m) => m.formula = formula,
            None => self.made.push(Made {
                field: f,
                x,
                formula,
            }),
        }
    }

    pub(super) fn drop_made(&mut self, f: usize, x: u32) {
        self.dirty = true;
        self.recalc = true;
        self.made.retain(|m| (m.field, m.x) != (f, x));
    }

    /// まとめた列を足す（`base` が自分なら、その列をまとめたものに変える）。足した列の番号を返す。
    pub(super) fn add_group(&mut self, name: &str, g: Group) -> usize {
        let base = g.base;
        self.dirty = true;
        self.cols[base].share();
        let mut g = g;
        g.remake(&self.cols[base], self.sys);
        let mut c = Col::new(name.into());
        c.real = false;
        c.elem.set("databaseField", "0");
        c.group = Some(g);
        self.cols.push(c);
        let at = self.cols.len() - 1;
        let e = &mut self.cols[base].elem;
        if !e.kids.iter().any(|k| k.name == "fieldGroup") {
            e.kids.push(Elem::named("fieldGroup"));
        }
        for k in e.kids.iter_mut().filter(|k| k.name == "fieldGroup") {
            k.set("par", &at.to_string());
        }
        at
    }

    /// 列そのものをまとめる・戻す。
    pub(super) fn set_group(&mut self, f: usize, g: Option<Group>) {
        self.dirty = true;
        self.cols[f].share();
        let g = g.map(|mut g| {
            g.remake(&self.cols[f], self.sys);
            g
        });
        self.cols[f].elem.kids.retain(|k| k.name != "fieldGroup");
        self.cols[f].group = g;
    }

    /// まとめた列を消す（後ろの列の番号は詰める）。
    pub(super) fn remove_groups(&mut self, base: usize) {
        let gone = |c: &Col| !c.real && c.group.as_ref().is_some_and(|g| g.base == base);
        let mut next = 0;
        let map: Vec<Option<usize>> = self
            .cols
            .iter()
            .map(|c| {
                (!gone(c)).then(|| {
                    next += 1;
                    next - 1
                })
            })
            .collect();
        self.cols.retain(|c| !gone(c));
        self.renumber(&map);
        self.set_group(map[base].unwrap_or(0), None);
        self.moved = Some(map);
    }
}

/// もとの場所の中の関連の番号を、順に渡して付け替える。
fn source_links(e: &mut Elem, f: &mut dyn FnMut(&str) -> Option<String>) {
    if !matches!(
        &*e.name,
        "cacheSource" | "worksheetSource" | "consolidation" | "rangeSets" | "rangeSet"
    ) {
        return;
    }
    let id = e.tag().rel("id").map(|v| v.into_owned());
    if let Some(new) = id.and_then(|v| f(&v)) {
        e.unset("r:id");
        e.add_attrs(&format!(" r:id=\"{new}\""));
    }
    for k in &mut e.kids {
        source_links(k, f);
    }
}

fn source_ref(e: &Elem) -> Option<&Elem> {
    e.kid("worksheetSource")
}

/// もとの表の場所。
pub(super) fn place(source: Option<&Elem>, book: &Workbook) -> io::Result<(usize, Rect)> {
    const OUT: &str = "もとのデータがブックの外にあります。「更新」で、読むファイルを確かめてから読み直してください";
    let Some(w) = source.and_then(source_ref) else {
        return err(OUT);
    };
    if w.tag().rel("id").is_some() {
        return err(OUT);
    }
    let (name, sheet, at) = (w.str("name"), w.str("sheet"), w.str("ref"));
    let find = |n: &str| {
        let mut all = book.sheets.iter();
        all.position(|s| yy_formula::eq_text(&s.name, n))
    };
    if !name.is_empty() {
        if let Some((i, d)) = crate::tables::find_table(book, &name) {
            let t = &d.table;
            let end = t.r1 - u64::from(t.totals && t.r1 > t.r0);
            return Ok((i, Rect::new(t.r0, t.c0, end, t.c1())));
        }
        let own = find(&sheet).unwrap_or(0);
        if let Some(n) = crate::formula::find_name(book, own, &name)
            && let yy_formula::Expr::Ref(r) = &*n.formula.expr
        {
            let i = match &r.sheet {
                Some(s) => find(s),
                None => Some(own),
            };
            if let Some(i) = i {
                return Ok((i, Rect::new(r.area.r0, r.area.c0, r.area.r1, r.area.c1)));
            }
        }
        return err(&format!("もとの表「{name}」が見つかりません"));
    }
    match (find(&sheet), crate::xlsx::cond::range(&at)) {
        (Some(i), Some(r)) => Ok((i, r)),
        _ => err(&format!("もとの表のシート「{sheet}」が見つかりません")),
    }
}

/// ほかのブックの表を読む（日付の数え方を、このブックに合わせる）。
pub(super) fn read_other(
    from: &Workbook,
    ctx: &Context,
    sheet: usize,
    area: Rect,
    sys: DateSystem,
) -> io::Result<Vec<Col>> {
    let mut cols = read_area(from, ctx, sheet, area, from.date_system)?;
    if from.date_system != sys {
        let shift = match sys {
            DateSystem::D1900 => 1462.0,
            _ => -1462.0,
        };
        for c in &mut cols {
            for k in &mut c.raw {
                if let Key::Date(n) = k {
                    *n += shift;
                }
            }
        }
    }
    Ok(cols)
}

/// 複数の範囲（統合）を、行・列・値・ページの列にする。列の名前は `old` のものを使う。
fn consolidate(
    book: &Workbook,
    ctx: &Context,
    c: &Elem,
    old: &[Col],
    sys: DateSystem,
) -> io::Result<Vec<Col>> {
    let pages: Vec<Vec<String>> = (c.kid("pages").into_iter().flat_map(|p| &p.kids))
        .take(4)
        .map(|p| p.kids.iter().map(|i| i.str("name")).collect())
        .collect();
    let names = ["行", "列", "値", "ページ1", "ページ2", "ページ3", "ページ4"];
    let real: Vec<&Col> = old.iter().filter(|c| c.real).collect();
    let mut out: Vec<Col> = (0..3 + pages.len())
        .map(|i| {
            Col::new(
                real.get(i)
                    .map_or_else(|| names[i].into(), |c| c.name.clone()),
            )
        })
        .collect();
    let key = |v: Value| match v {
        Value::Empty => Key::Blank,
        Value::Text(t) if t.is_empty() => Key::Blank,
        Value::Text(t) => Key::Text(t),
        Value::Bool(b) => Key::Bool(b),
        Value::Error(_) => Key::Err(v.general_text().into()),
        Value::Number(n) => Key::Num(n),
    };
    let e = Evaluator::new(book, ctx);
    let mut total = 0u64;
    for r in c.kid("rangeSets").into_iter().flat_map(|r| &r.kids) {
        let mut w = r.clone();
        w.name = "worksheetSource".into();
        let mut src = Elem::named("cacheSource");
        src.kids.push(w);
        let (i, a) = place(Some(&src), book)?;
        let s = &book.sheets[i];
        let used = e.used(i);
        let bottom = a.bottom.min(used.0.max(1) - 1);
        let right = a.right.min(used.1.max(1) - 1);
        if bottom <= a.top || right <= a.left {
            continue;
        }
        total += (bottom - a.top) * u64::from(right - a.left);
        if total * out.len() as u64 > MAX_CELLS {
            return err("もとの表が大きすぎます");
        }
        let get = |r: u64, c: u32| -> io::Result<Key> {
            let k = key(s.get_source(ctx, r, c)?);
            let day = |f: &str| yy_numfmt::format::parsed(f).is_date();
            Ok(match (k, s.format_source(r, c)) {
                (Key::Num(n), Some(f)) if day(&f) && datetime_from_serial(sys, n).is_some() => {
                    Key::Date(n)
                }
                (k, _) => k,
            })
        };
        let heads: Vec<Key> = (a.left + 1..=right)
            .map(|c| get(a.top, c))
            .collect::<io::Result<_>>()?;
        let tags: Vec<Key> = (pages.iter().enumerate())
            .map(|(k, p)| {
                let at = r.str(&format!("i{}", k + 1)).parse::<usize>().ok();
                at.and_then(|i| p.get(i))
                    .map_or(Key::Blank, |t| Key::Text(t.as_str().into()))
            })
            .collect();
        for r in a.top + 1..=bottom {
            let label = get(r, a.left)?;
            for (c, h) in (a.left + 1..=right).zip(&heads) {
                out[0].raw.push(label.clone());
                out[1].raw.push(h.clone());
                out[2].raw.push(get(r, c)?);
                for (k, t) in tags.iter().enumerate() {
                    out[3 + k].raw.push(t.clone());
                }
            }
        }
    }
    if out[0].raw.is_empty() {
        return err("もとの表にデータがありません");
    }
    Ok(out)
}

fn read_area(
    book: &Workbook,
    ctx: &Context,
    sheet: usize,
    area: Rect,
    sys: DateSystem,
) -> io::Result<Vec<Col>> {
    let e = Evaluator::new(book, ctx);
    let used = e.used(sheet);
    let s = &book.sheets[sheet];
    let end = area.bottom.min(used.0.max(1) - 1).max(area.top);
    // 使っていない行まで選んであれば、Excel と同じく空白の項目を 1 つ持つ
    let more = usize::from(end < area.bottom);
    let right = area.right.min(used.1.max(1) - 1);
    if end <= area.top || right < area.left {
        return err("もとの表にデータがありません");
    }
    let (rows, cols) = (end - area.top, u64::from(right - area.left + 1));
    if rows.saturating_mul(cols) > MAX_CELLS || cols > MAX_FIELDS as u64 {
        return err("もとの表が大きすぎます");
    }
    let mut out: Vec<Col> = Vec::new();
    for c in area.left..=right {
        let head = s.get_source(ctx, area.top, c)?;
        let fmt = s.format_source(area.top, c);
        let name = crate::autofilter::shown_text(&head, fmt.as_deref(), sys);
        if name.trim().is_empty() {
            return err(&format!(
                "もとの表の見出し（{}{}）が空です。すべての列に見出しを入れてください",
                yy_formula::col_name(c),
                area.top + 1
            ));
        }
        let mut name: Arc<str> = name.into();
        let taken = |n: &str, out: &[Col]| out.iter().any(|x| yy_formula::eq_text(&x.name, n));
        if taken(&name, &out) {
            let base = name.clone();
            name = (2..)
                .map(|k| format!("{base}{k}"))
                .find(|n| !taken(n, &out))
                .unwrap_or_default()
                .into();
        }
        let mut col = Col::new(name);
        col.raw.reserve_exact(rows as usize);
        let first = area.top + 1;
        // 値のない行は渡されないことがある
        e.scan(sheet, c, first..end + 1, &mut |r, v| {
            col.raw.resize((r - first) as usize, Key::Blank);
            let v = crate::formula::from_val(&yy_formula::Val::of(v));
            col.raw.push(match v {
                Value::Empty => Key::Blank,
                Value::Text(t) if t.is_empty() => Key::Blank,
                Value::Text(t) => Key::Text(t),
                Value::Bool(b) => Key::Bool(b),
                Value::Error(_) => Key::Err(v.general_text().into()),
                Value::Number(n) => {
                    let f = s.format_source(r, c);
                    let day = f
                        .as_deref()
                        .filter(|f| yy_numfmt::format::parsed(f).is_date());
                    match day.filter(|_| datetime_from_serial(sys, n).is_some()) {
                        Some(f) => {
                            if col.fmt.is_none() {
                                col.fmt = Some(f.into());
                            }
                            Key::Date(n)
                        }
                        None => Key::Num(n),
                    }
                }
            });
        });
        col.raw.resize(rows as usize + more, Key::Blank);
        out.push(col);
    }
    Ok(out)
}

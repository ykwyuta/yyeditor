//! ピボットテーブルの定義（列の置き方・集計の方法・並びと絞り込み）。

use std::sync::Arc;

use super::data::{Data, Key};
use crate::style::Rect;
use crate::xlsx::cond::{range, range_name};
use crate::xlsx::xml::Elem;

/// 「値」（集計が 2 つ以上あるときの、集計の並び）を表す列の番号。
pub const VALUES: i32 = -2;
/// 閉じた項目の中を飛ばしたところの番号。
pub(super) const SKIP: u32 = 1_048_832;
/// 基準の項目が「前の項目」「次の項目」のとき。
pub const PREV: u32 = 1_048_828;
pub const NEXT: u32 = 1_048_829;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Axis {
    #[default]
    None,
    Row,
    Col,
    Page,
}

/// 集計の方法。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Func {
    #[default]
    Sum,
    Count,
    Average,
    Max,
    Min,
    Product,
    CountNums,
    StdDev,
    StdDevP,
    Var,
    VarP,
}

/// 集計の方法・`subtotal` の名前・小計の属性と行の種類・画面の名前・項目名の頭。
pub const FUNCS: [(Func, &str, &str, &str); 11] = [
    (Func::Sum, "sum", "sum", "合計"),
    (Func::Count, "count", "countA", "個数"),
    (Func::Average, "average", "avg", "平均"),
    (Func::Max, "max", "max", "最大"),
    (Func::Min, "min", "min", "最小"),
    (Func::Product, "product", "product", "積"),
    (Func::CountNums, "countNums", "count", "数値の個数"),
    (Func::StdDev, "stdDev", "stdDev", "標本標準偏差"),
    (Func::StdDevP, "stdDevp", "stdDevP", "標準偏差"),
    (Func::Var, "var", "var", "標本分散"),
    (Func::VarP, "varp", "varP", "分散"),
];

impl Func {
    pub fn name(self) -> &'static str {
        FUNCS.iter().find(|f| f.0 == self).map_or("", |f| f.3)
    }

    pub(super) fn line(self) -> &'static str {
        FUNCS.iter().find(|f| f.0 == self).map_or("", |f| f.2)
    }
}

/// 小計の属性の名前。
fn sub_attr(f: Func) -> String {
    format!("{}Subtotal", f.line())
}

/// 値の表示方法。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Show {
    #[default]
    Normal,
    Total,
    Row,
    Col,
    ParentRow,
    ParentCol,
    /// 基準の項目に対する比率
    Percent,
    Difference,
    PercentDiff,
    RunTotal,
    Index,
    /// 計算できないもの（XML に残っている）
    Other,
}

pub const SHOWS: [(Show, &str, &str); 11] = [
    (Show::Normal, "normal", "計算なし"),
    (Show::Total, "percentOfTotal", "総計に対する比率"),
    (Show::Col, "percentOfCol", "列集計に対する比率"),
    (Show::Row, "percentOfRow", "行集計に対する比率"),
    (
        Show::ParentRow,
        "percentOfParentRow",
        "親行集計に対する比率",
    ),
    (
        Show::ParentCol,
        "percentOfParentCol",
        "親列集計に対する比率",
    ),
    (Show::Percent, "percent", "基準の項目に対する比率"),
    (Show::Difference, "difference", "基準の項目との差分"),
    (
        Show::PercentDiff,
        "percentDiff",
        "基準の項目に対する比率の差",
    ),
    (Show::RunTotal, "runTotal", "累計"),
    (Show::Index, "index", "指数"),
];

/// 項目。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// もとのデータの項目の番号
    pub x: u32,
    pub hidden: bool,
    /// 中を閉じている
    pub closed: bool,
    /// 付けた名前
    pub name: Option<Arc<str>>,
    /// もとのデータにもうない
    pub missing: bool,
    /// 計算アイテム
    pub made: bool,
}

/// 列の設定。
#[derive(Clone, Debug)]
pub struct Field {
    pub axis: Axis,
    pub data: bool,
    pub items: Vec<Item>,
    pub name: Option<Arc<str>>,
    pub compact: bool,
    pub outline: bool,
    /// 小計をグループの先頭に出す
    pub sub_top: bool,
    pub subtotal: bool,
    pub funcs: Vec<Func>,
    pub blank_line: bool,
    pub fill_down: bool,
    /// 並べ替え（降順か）
    pub sort: Option<bool>,
    /// 並べ替えに使う集計の番号（なければ項目の順）
    pub sort_by: Option<u32>,
    /// ページの項目で 2 つ以上を選べる
    pub multi: bool,
    pub fmt: Option<Arc<str>>,
    elem: Elem,
}

#[derive(Clone, Debug)]
pub struct Page {
    pub field: usize,
    /// 選んだ項目（[`Field::items`] の番号。なければすべて）
    pub item: Option<u32>,
    elem: Elem,
}

/// 値の列。
#[derive(Clone, Debug)]
pub struct Value {
    pub name: Arc<str>,
    pub field: usize,
    pub func: Func,
    pub show: Show,
    pub base_field: usize,
    pub base_item: u32,
    pub fmt: Option<Arc<str>>,
    elem: Elem,
}

/// ピボットテーブルの定義。
#[derive(Clone, Debug)]
pub struct Table {
    pub name: Arc<str>,
    pub cache: u32,
    pub area: Rect,
    /// 見出しの行の数・ラベルの列の数（[`Table::area`] の中）
    pub head: u64,
    pub labels: u32,
    pub fields: Vec<Field>,
    pub rows: Vec<i32>,
    pub cols: Vec<i32>,
    pub pages: Vec<Page>,
    pub values: Vec<Value>,
    pub row_lines: Vec<Line>,
    pub col_lines: Vec<Line>,
    /// 行の総計（下）・列の総計（右）を出す
    pub grand_row: bool,
    pub grand_col: bool,
    pub compact: bool,
    pub outline: bool,
    pub(super) filters: Vec<Elem>,
    pub style: Option<Arc<str>>,
    /// 行の見出し・列の見出し・縞模様（行）・縞模様（列）
    pub style_on: [bool; 4],
    pub(super) root: Elem,
}

/// 行・列の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Data,
    /// 小計（方法を決めていれば、その方法）
    Sub(Option<Func>),
    Grand,
    Blank,
}

/// 行・列の 1 つ（定義の `rowItems`・`colItems`）。
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: Kind,
    /// 上の行と同じ項目の数
    pub same: u32,
    /// 集計の番号
    pub value: u32,
    /// `same` から先の項目（[`Field::items`] の番号。「値」の列では集計の番号）
    pub xs: Vec<u32>,
}

impl Line {
    fn read(e: &Elem) -> Line {
        let t = e.str("t");
        Line {
            kind: match &*t {
                "" | "data" => Kind::Data,
                "grand" => Kind::Grand,
                "blank" => Kind::Blank,
                t => Kind::Sub(FUNCS.iter().find(|f| f.2 == t).map(|f| f.0)),
            },
            same: e.str("r").parse().unwrap_or(0),
            value: e.str("i").parse().unwrap_or(0),
            xs: e
                .kids
                .iter()
                .map(|x| x.str("v").parse().unwrap_or(0))
                .collect(),
        }
    }

    fn elem(&self) -> Elem {
        let mut e = Elem::named("i");
        let t = match self.kind {
            Kind::Data => "",
            Kind::Sub(None) => "default",
            Kind::Sub(Some(f)) => f.line(),
            Kind::Grand => "grand",
            Kind::Blank => "blank",
        };
        if !t.is_empty() {
            e.set("t", t);
        }
        if self.same > 0 {
            e.set("r", &self.same.to_string());
        }
        if self.value > 0 {
            e.set("i", &self.value.to_string());
        }
        let x = |&v: &u32| match v {
            0 => Elem::named("x"),
            v => Elem::with("x", "v", &v),
        };
        e.kids = self.xs.iter().map(x).collect();
        e
    }
}

/// 続きの行の、上の行と同じ項目も入れた並び。
pub fn paths(lines: &[Line]) -> Vec<Vec<u32>> {
    let mut now: Vec<u32> = Vec::new();
    lines
        .iter()
        .map(|l| {
            now.truncate(l.same as usize);
            now.extend(&l.xs);
            now.clone()
        })
        .collect()
}

fn opt(s: String) -> Option<Arc<str>> {
    (!s.is_empty()).then(|| s.into())
}

fn put(e: &mut Elem, name: &str, v: bool, default: bool) {
    if v == default {
        e.unset(name);
    } else {
        e.set(name, if v { "1" } else { "0" });
    }
}

const X14_FIELD: &str = "{2946ED86-A175-432a-8AC1-64E0C546D7DE}";
const X14_DATA: &str = "{E15A36E0-9728-4e99-A89B-3F7291B0FE68}";

impl Field {
    pub(super) fn new(t: &Table) -> Field {
        Field {
            axis: Axis::None,
            data: false,
            items: Vec::new(),
            name: None,
            compact: t.compact,
            outline: t.compact || t.outline,
            sub_top: true,
            subtotal: true,
            funcs: Vec::new(),
            blank_line: false,
            fill_down: false,
            sort: None,
            sort_by: None,
            multi: false,
            fmt: None,
            elem: Elem::with("pivotField", "showAll", "0"),
        }
    }

    /// 計算フィールドの列（行・列・フィルターには置けない）。
    pub(super) fn calculated(t: &Table) -> Field {
        let mut f = Field::new(t);
        f.subtotal = false;
        for n in ["dragToRow", "dragToCol", "dragToPage"] {
            f.elem.set(n, "0");
        }
        f
    }

    fn read(e: &Elem) -> Field {
        let flag = |n: &str, d: bool| e.tag().flag(n).unwrap_or(d);
        let items = e.kid("items").map_or(&[][..], |i| &i.kids);
        let by = e
            .kid("autoSortScope")
            .and_then(|s| s.kid("pivotArea")?.kid("references")?.kid("reference"))
            .filter(|r| r.str("field") == "4294967294")
            .and_then(|r| r.kid("x")?.str("v").parse().ok());
        Field {
            axis: match &*e.str("axis") {
                "axisRow" => Axis::Row,
                "axisCol" => Axis::Col,
                "axisPage" => Axis::Page,
                _ => Axis::None,
            },
            data: flag("dataField", false),
            items: items
                .iter()
                .filter_map(|i| {
                    Some(Item {
                        x: i.str("x").parse().ok()?,
                        hidden: i.on("h"),
                        closed: i.tag().flag("sd") == Some(false),
                        name: opt(i.str("n")),
                        missing: i.on("m"),
                        made: i.on("f"),
                    })
                })
                .collect(),
            name: opt(e.str("name")),
            compact: flag("compact", true),
            outline: flag("outline", true),
            sub_top: flag("subtotalTop", true),
            subtotal: flag("defaultSubtotal", true),
            funcs: FUNCS
                .iter()
                .filter(|f| flag(&sub_attr(f.0), false))
                .map(|f| f.0)
                .collect(),
            blank_line: flag("insertBlankRow", false),
            fill_down: e.kid("extLst").is_some_and(|x| {
                let mut all = x.kids.iter().flat_map(|e| &e.kids);
                all.any(|k| k.on("fillDownLabels"))
            }),
            sort: match &*e.str("sortType") {
                "ascending" => Some(false),
                "descending" => Some(true),
                _ => None,
            },
            sort_by: by,
            multi: flag("multipleItemSelectionAllowed", false),
            fmt: super::code_of(&e.str("numFmtId")),
            elem: e.clone(),
        }
    }

    /// 小計の行の種類（なければ空）。
    pub(super) fn subs(&self) -> Vec<Option<Func>> {
        if !self.funcs.is_empty() {
            return self.funcs.iter().map(|f| Some(*f)).collect();
        }
        if self.subtotal {
            vec![None]
        } else {
            Vec::new()
        }
    }

    fn elem(&self) -> Elem {
        let mut e = self.elem.clone();
        for n in ["axis", "name", "sortType", "numFmtId"] {
            e.unset(n);
        }
        let axis = match self.axis {
            Axis::None => "",
            Axis::Row => "axisRow",
            Axis::Col => "axisCol",
            Axis::Page => "axisPage",
        };
        if !axis.is_empty() {
            e.set("axis", axis);
        }
        if let Some(n) = &self.name {
            e.set("name", n);
        }
        if let Some(d) = self.sort {
            e.set("sortType", if d { "descending" } else { "ascending" });
        }
        if self.fmt.is_some() {
            e.set("numFmtId", &super::code_attr(self.fmt.as_deref()));
        }
        put(&mut e, "dataField", self.data, false);
        put(&mut e, "compact", self.compact, true);
        put(&mut e, "outline", self.outline, true);
        put(&mut e, "subtotalTop", self.sub_top, true);
        put(&mut e, "defaultSubtotal", self.subtotal, true);
        for f in FUNCS {
            put(&mut e, &sub_attr(f.0), self.funcs.contains(&f.0), false);
        }
        put(&mut e, "insertBlankRow", self.blank_line, false);
        put(&mut e, "multipleItemSelectionAllowed", self.multi, false);
        e.kids
            .retain(|k| !matches!(&*k.name, "items" | "autoSortScope"));
        let mut at = 0;
        if !self.items.is_empty() {
            let mut i = Elem::named("items");
            i.kids = self
                .items
                .iter()
                .map(|x| {
                    let mut e = Elem::named("item");
                    if let Some(n) = &x.name {
                        e.set("n", n);
                    }
                    put(&mut e, "h", x.hidden, false);
                    put(&mut e, "sd", !x.closed, true);
                    put(&mut e, "m", x.missing, false);
                    put(&mut e, "f", x.made, false);
                    e.set("x", &x.x.to_string());
                    e
                })
                .collect();
            i.kids.extend(
                self.subs()
                    .into_iter()
                    .map(|f| Elem::with("item", "t", f.map_or("default", Func::line))),
            );
            i.set("count", &i.kids.len().to_string());
            e.kids.insert(0, i);
            at = 1;
        }
        if let (Some(_), Some(by)) = (self.sort, self.sort_by) {
            let mut r = Elem::with("reference", "field", "4294967294");
            r.set("count", "1");
            r.set("selected", "0");
            r.kids.push(Elem::with("x", "v", &by));
            let mut refs = Elem::with("references", "count", "1");
            refs.kids.push(r);
            let mut a = Elem::named("pivotArea");
            for n in ["dataOnly", "outline", "fieldPosition"] {
                a.set(n, "0");
            }
            a.kids.push(refs);
            let mut s = Elem::named("autoSortScope");
            s.kids.push(a);
            e.kids.insert(at, s);
        }
        ext(&mut e, X14_FIELD, "pivotField", &|x| {
            put(x, "fillDownLabels", self.fill_down, false);
        });
        e
    }
}

/// `x14` の拡張の要素を変える（中身の属性がなくなれば除く）。
fn ext(e: &mut Elem, uri: &str, name: &str, f: &dyn Fn(&mut Elem)) {
    let at = e.kids.iter().position(|k| k.name == "extLst");
    let mut list = at.map_or_else(|| Elem::named("extLst"), |i| e.kids.remove(i));
    let old = list.kids.iter().position(|k| k.str("uri") == uri);
    let mut x = old.map_or_else(
        || {
            let mut x = Elem::with("ext", "uri", uri);
            x.add_attrs(
                " xmlns:x14=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\"",
            );
            x.kids.push(Elem::named(&format!("x14:{name}")));
            x
        },
        |i| list.kids.remove(i),
    );
    if let Some(k) = x.kids.first_mut() {
        f(k);
        if !k.kids.is_empty() || k.tag().attrs().next().is_some() {
            list.kids.push(x);
        }
    }
    if !list.kids.is_empty() {
        e.kids.push(list);
    }
}

impl Value {
    pub(super) fn new(name: Arc<str>, field: usize, func: Func) -> Value {
        Value {
            name,
            field,
            func,
            show: Show::Normal,
            base_field: 0,
            base_item: 0,
            fmt: None,
            elem: Elem::named("dataField"),
        }
    }

    fn read(e: &Elem) -> Option<Value> {
        let func = e.str("subtotal");
        let mut show = e.str("showDataAs");
        if let Some(x) = e.kid("extLst") {
            let mut all = x.kids.iter().flat_map(|e| &e.kids);
            show = all
                .find_map(|k| opt(k.str("pivotShowAs")))
                .map_or(show, |s| s.to_string());
        }
        Some(Value {
            name: e.str("name").into(),
            field: e.str("fld").parse().ok()?,
            func: FUNCS
                .iter()
                .find(|f| f.1 == func)
                .map_or(Func::Sum, |f| f.0),
            show: match show.is_empty() {
                true => Show::Normal,
                false => SHOWS
                    .iter()
                    .find(|s| s.1 == show)
                    .map_or(Show::Other, |s| s.0),
            },
            base_field: e.str("baseField").parse().unwrap_or(0),
            base_item: e.str("baseItem").parse().unwrap_or(0),
            fmt: super::code_of(&e.str("numFmtId")),
            elem: e.clone(),
        })
    }

    fn elem(&self) -> Elem {
        let mut e = self.elem.clone();
        e.set("name", &self.name);
        e.set("fld", &self.field.to_string());
        for n in ["subtotal", "showDataAs", "numFmtId"] {
            e.unset(n);
        }
        if self.func != Func::Sum {
            let f = FUNCS
                .iter()
                .find(|f| f.0 == self.func)
                .map_or("sum", |f| f.1);
            e.set("subtotal", f);
        }
        let wide = matches!(self.show, Show::ParentRow | Show::ParentCol);
        let name = SHOWS.iter().find(|s| s.0 == self.show).map_or("", |s| s.1);
        if !wide && !matches!(self.show, Show::Normal | Show::Other) {
            e.set("showDataAs", name);
        }
        e.set("baseField", &self.base_field.to_string());
        e.set("baseItem", &self.base_item.to_string());
        if self.fmt.is_some() {
            e.set("numFmtId", &super::code_attr(self.fmt.as_deref()));
        }
        if self.show != Show::Other {
            ext(&mut e, X14_DATA, "dataField", &|x| {
                x.unset("pivotShowAs");
                if wide {
                    x.set("pivotShowAs", name);
                }
            });
        }
        e
    }
}

/// 定義の要素の並び。
const ORDER: [&str; 18] = [
    "location",
    "pivotFields",
    "rowFields",
    "rowItems",
    "colFields",
    "colItems",
    "pageFields",
    "dataFields",
    "formats",
    "conditionalFormats",
    "chartFormats",
    "pivotHierarchies",
    "pivotTableStyleInfo",
    "filters",
    "rowHierarchiesUsage",
    "colHierarchiesUsage",
    "extLst",
    "",
];

fn replace(root: &mut Elem, name: &str, kids: Vec<Elem>, count: bool) {
    root.kids.retain(|k| k.name != name);
    if kids.is_empty() {
        return;
    }
    let mut e = Elem::named(name);
    if count {
        e.set("count", &kids.len().to_string());
    }
    e.kids = kids;
    insert(root, e);
}

fn insert(root: &mut Elem, e: Elem) {
    let place = |n: &str| ORDER.iter().position(|o| *o == n).unwrap_or(ORDER.len());
    let at = place(&e.name);
    let i = root.kids.iter().position(|k| place(&k.name) > at);
    root.kids.insert(i.unwrap_or(root.kids.len()), e);
}

/// 値の列だけを並べるとき、「値」の行を出さない印（Excel が作る表には必ずあり、ないと見出しが 1 行増える）。
fn hide_values_row(root: &mut Elem) {
    const URI: &str = "{962EF5D1-5CA2-4c93-8EF4-DBF5C05439D2}";
    const EXT: &str = "<ext uri=\"{962EF5D1-5CA2-4c93-8EF4-DBF5C05439D2}\" xmlns:x14=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\"><x14:pivotTableDefinition hideValuesRow=\"1\"/></ext>";
    if !root.kids.iter().any(|k| k.name == "extLst") {
        root.kids.push(Elem::named("extLst"));
    }
    let list = root.kids.iter_mut().find(|k| k.name == "extLst");
    let Some(list) = list else { return };
    let old = list.kids.iter_mut().find(|k| k.str("uri") == URI);
    match old.and_then(|e| e.kids.first_mut()) {
        Some(e) => e.set("hideValuesRow", "1"),
        None => list.kids.extend(Elem::parse(EXT.as_bytes()).ok()),
    }
}

impl Table {
    pub(super) fn new(name: &str, cache: u32, at: Rect) -> Table {
        let mut root = Elem::named("pivotTableDefinition");
        root.add_attrs(" xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"");
        for (n, v) in [
            ("name", name),
            ("cacheId", &cache.to_string()),
            ("applyNumberFormats", "0"),
            ("applyBorderFormats", "0"),
            ("applyFontFormats", "0"),
            ("applyPatternFormats", "0"),
            ("applyAlignmentFormats", "0"),
            ("applyWidthHeightFormats", "1"),
            ("dataCaption", "値"),
            ("updatedVersion", "6"),
            ("minRefreshableVersion", "3"),
            ("useAutoFormatting", "1"),
            ("itemPrintTitles", "1"),
            ("createdVersion", "6"),
            ("indent", "0"),
            ("outline", "1"),
            ("outlineData", "1"),
            ("multipleFieldFilters", "0"),
        ] {
            root.set(n, v);
        }
        Table {
            name: name.into(),
            cache,
            area: at,
            head: 1,
            labels: 1,
            fields: Vec::new(),
            rows: Vec::new(),
            cols: Vec::new(),
            pages: Vec::new(),
            values: Vec::new(),
            row_lines: Vec::new(),
            col_lines: Vec::new(),
            grand_row: true,
            grand_col: true,
            compact: true,
            outline: true,
            filters: Vec::new(),
            style: Some("PivotStyleLight16".into()),
            style_on: [true, true, false, false],
            root,
        }
    }

    pub(super) fn read(root: Elem) -> Option<Table> {
        let flag = |n: &str, d: bool| root.tag().flag(n).unwrap_or(d);
        let list = |n: &str| root.kid(n).map_or(&[][..], |k| &k.kids);
        let axis = |n: &str| -> Vec<i32> {
            let all = list(n).iter();
            all.filter_map(|f| f.str("x").parse().ok()).collect()
        };
        let place = root.kid("location")?;
        let fields: Vec<Field> = list("pivotFields").iter().map(Field::read).collect();
        let n = fields.len();
        let ok = |v: &[i32]| {
            v.iter()
                .all(|&f| f == VALUES || (f >= 0 && (f as usize) < n))
        };
        let (rows, cols) = (axis("rowFields"), axis("colFields"));
        let values: Vec<Value> = list("dataFields").iter().filter_map(Value::read).collect();
        let pages: Vec<Page> = list("pageFields")
            .iter()
            .filter_map(|p| {
                Some(Page {
                    field: p.str("fld").parse().ok()?,
                    item: p.str("item").parse().ok(),
                    elem: p.clone(),
                })
            })
            .collect();
        if !ok(&rows) || !ok(&cols) {
            return None;
        }
        if values.iter().any(|v| v.field >= n) || pages.iter().any(|p| p.field >= n) {
            return None;
        }
        let look = root.kid("pivotTableStyleInfo");
        let on = |n: &str| look.is_some_and(|l| l.on(n));
        Some(Table {
            name: root.str("name").into(),
            cache: root.str("cacheId").parse().ok()?,
            area: range(&place.str("ref"))?,
            head: place.str("firstDataRow").parse().unwrap_or(1),
            labels: place.str("firstDataCol").parse().unwrap_or(1),
            fields,
            rows,
            cols,
            pages,
            values,
            row_lines: list("rowItems").iter().map(Line::read).collect(),
            col_lines: list("colItems").iter().map(Line::read).collect(),
            grand_row: flag("rowGrandTotals", true),
            grand_col: flag("colGrandTotals", true),
            compact: flag("compact", true),
            outline: flag("outline", false),
            filters: list("filters").to_vec(),
            style: look.and_then(|l| opt(l.str("name"))),
            style_on: [
                on("showRowHeaders"),
                on("showColHeaders"),
                on("showRowStripes"),
                on("showColStripes"),
            ],
            root,
        })
    }

    pub(super) fn text(&self) -> String {
        let mut r = self.root.clone();
        hide_values_row(&mut r);
        r.set("name", &self.name);
        r.set("cacheId", &self.cache.to_string());
        put(&mut r, "rowGrandTotals", self.grand_row, true);
        put(&mut r, "colGrandTotals", self.grand_col, true);
        put(&mut r, "compact", self.compact, true);
        put(&mut r, "compactData", self.compact, true);
        put(&mut r, "outline", self.outline, false);
        put(&mut r, "outlineData", self.outline, false);
        put(&mut r, "dataOnRows", self.rows.contains(&VALUES), false);
        // 「値」が最後でなければ、位置を書く
        r.unset("dataPosition");
        let axis = if self.rows.contains(&VALUES) {
            &self.rows
        } else {
            &self.cols
        };
        if let Some(p) = axis.iter().position(|f| *f == VALUES)
            && p + 1 < axis.len()
        {
            r.set("dataPosition", &p.to_string());
        }
        let mut l = Elem::with(
            "location",
            "ref",
            &range_name(&self.area).unwrap_or_default(),
        );
        let only = self.cols == [VALUES];
        l.set("firstHeaderRow", if only { "0" } else { "1" });
        l.set("firstDataRow", &self.head.to_string());
        l.set("firstDataCol", &self.labels.to_string());
        if !self.pages.is_empty() {
            l.set("rowPageCount", &self.pages.len().to_string());
            l.set("colPageCount", "1");
        }
        r.kids.retain(|k| k.name != "location");
        insert(&mut r, l);
        let fields = |v: &[i32]| v.iter().map(|f| Elem::with("field", "x", f)).collect();
        let lines = |v: &[Line]| v.iter().map(Line::elem).collect();
        let all = self.fields.iter().map(Field::elem).collect();
        replace(&mut r, "pivotFields", all, true);
        replace(&mut r, "rowFields", fields(&self.rows), true);
        replace(&mut r, "rowItems", lines(&self.row_lines), true);
        replace(&mut r, "colFields", fields(&self.cols), true);
        replace(&mut r, "colItems", lines(&self.col_lines), true);
        let pages = self
            .pages
            .iter()
            .map(|p| {
                let mut e = p.elem.clone();
                e.set("fld", &p.field.to_string());
                e.unset("item");
                if let Some(i) = p.item {
                    e.set("item", &i.to_string());
                }
                e.set("hier", "-1");
                e
            })
            .collect();
        replace(&mut r, "pageFields", pages, true);
        let values = self.values.iter().map(Value::elem).collect();
        replace(&mut r, "dataFields", values, true);
        replace(&mut r, "filters", self.filters.clone(), true);
        r.kids.retain(|k| k.name != "pivotTableStyleInfo");
        let mut s = Elem::named("pivotTableStyleInfo");
        if let Some(n) = &self.style {
            s.set("name", n);
        }
        for (n, v) in [
            "showRowHeaders",
            "showColHeaders",
            "showRowStripes",
            "showColStripes",
        ]
        .iter()
        .zip(self.style_on)
        {
            s.set(n, if v { "1" } else { "0" });
        }
        s.set("showLastColumn", "1");
        insert(&mut r, s);
        r.text()
    }

    /// 列の名前（付けた名前か、もとの見出し）。
    pub fn caption(&self, f: i32, d: &Data) -> Arc<str> {
        if f == VALUES {
            return self.root_text("dataCaption", "値");
        }
        let f = f as usize;
        match self.fields.get(f).and_then(|f| f.name.clone()) {
            Some(n) => n,
            None => d.cols.get(f).map_or_else(|| "".into(), |c| c.name.clone()),
        }
    }

    pub(super) fn root_text(&self, attr: &str, default: &str) -> Arc<str> {
        opt(self.root.str(attr)).unwrap_or_else(|| default.into())
    }

    pub(super) fn page(field: usize) -> Page {
        Page {
            field,
            item: None,
            elem: Elem::named("pageField"),
        }
    }

    /// 項目の値。
    pub fn key<'a>(&self, d: &'a Data, f: usize, item: u32) -> &'a Key {
        let x = self.fields.get(f).and_then(|f| f.items.get(item as usize));
        x.and_then(|x| d.cols.get(f)?.keys().get(x.x as usize))
            .unwrap_or(&Key::Blank)
    }

    /// 項目の名前。
    pub fn item_name(&self, d: &Data, f: usize, item: u32) -> Arc<str> {
        let x = self.fields.get(f).and_then(|f| f.items.get(item as usize));
        if let Some(n) = x.and_then(|x| x.name.clone()) {
            return n;
        }
        let k = self.key(d, f, item);
        let fmt = self.fields[f].fmt.as_deref();
        match k {
            Key::Blank => "(空白)".into(),
            Key::Date(n) => {
                let fmt = fmt.or(d.cols[f].fmt.as_deref()).unwrap_or("yyyy/m/d");
                yy_numfmt::format::format_number(fmt, *n, d.sys).into()
            }
            Key::Num(n) => match fmt {
                Some(f) => yy_numfmt::format::format_number(f, *n, d.sys).into(),
                None => k.value().general_text().into(),
            },
            _ => k.value().general_text().into(),
        }
    }

    /// 使っている範囲（ページの項目も）。
    pub fn whole(&self) -> Rect {
        let mut r = self.area;
        if !self.pages.is_empty() {
            r.top = r.top.saturating_sub(self.pages.len() as u64 + 1);
            r.right = r.right.max(r.left + 1);
        }
        r
    }

    /// 列の番号が変わったのに合わせる。
    pub(super) fn remap(&mut self, map: &[Option<usize>], n: usize) {
        let mut fields: Vec<Option<Field>> = (0..n).map(|_| None).collect();
        for (f, to) in std::mem::take(&mut self.fields).into_iter().zip(map) {
            if let Some(k) = to {
                fields[*k] = Some(f);
            }
        }
        let fields = fields
            .into_iter()
            .map(|f| f.unwrap_or_else(|| Field::new(self)))
            .collect();
        self.fields = fields;
        let same = map.iter().enumerate().all(|(i, m)| *m == Some(i));
        let to = |f: usize| map.get(f).copied().flatten();
        for axis in [&mut self.rows, &mut self.cols] {
            *axis = axis
                .iter()
                .filter_map(|&f| match f {
                    VALUES => Some(VALUES),
                    f => to(f as usize).map(|f| f as i32),
                })
                .collect();
        }
        self.pages.retain_mut(|p| match to(p.field) {
            Some(f) => {
                p.field = f;
                true
            }
            None => false,
        });
        self.values.retain_mut(|v| match to(v.field) {
            Some(f) => {
                v.field = f;
                v.base_field = to(v.base_field).unwrap_or(0);
                true
            }
            None => false,
        });
        self.filters
            .retain_mut(|e| match e.str("fld").parse().ok().and_then(to) {
                Some(f) => {
                    e.set("fld", &f.to_string());
                    true
                }
                None => false,
            });
        if !same {
            // 列の番号で書かれた書式は合わせられない
            self.root
                .kids
                .retain(|k| !matches!(&*k.name, "formats" | "conditionalFormats" | "chartFormats"));
        }
        self.tidy();
    }

    /// 置き方の決まり（「値」は集計が 2 つ以上のときだけ、など）に合わせる。
    pub fn tidy(&mut self) {
        let many = self.values.len() > 1;
        if !many {
            self.rows.retain(|f| *f != VALUES);
            self.cols.retain(|f| *f != VALUES);
        } else if !self.rows.contains(&VALUES) && !self.cols.contains(&VALUES) {
            self.cols.push(VALUES);
        }
        for (i, f) in self.fields.iter_mut().enumerate() {
            let has = |v: &[i32]| v.contains(&(i as i32));
            f.axis = if has(&self.rows) {
                Axis::Row
            } else if has(&self.cols) {
                Axis::Col
            } else if self.pages.iter().any(|p| p.field == i) {
                Axis::Page
            } else {
                Axis::None
            };
            f.data = self.values.iter().any(|v| v.field == i);
            if f.sort_by.is_some_and(|b| b as usize >= self.values.len()) {
                f.sort_by = None;
            }
        }
        let n = self.values.len();
        let measured = |e: &Elem| {
            let t = e.str("type");
            t.starts_with("value") || matches!(&*t, "count" | "percent" | "sum")
        };
        self.filters
            .retain(|e| !measured(e) || e.str("iMeasureFld").parse::<usize>().unwrap_or(0) < n);
    }
}

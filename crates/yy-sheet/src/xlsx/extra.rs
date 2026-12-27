//! シートの設定（[`crate::extra`]）の XML。`.xlsx` のシートの要素として読み書きし、`.yys` にも同じ
//! 形（`<extra>` の中に並べたもの）で置く。

use std::fmt::Write as _;
use std::io;

use yy_formula::Expr;

use super::cond::{Parse, Write, X14, range, range_name};
use super::styles::{self, Colors};
use super::write::cell_name;
use super::xml::{Elem, esc};
use super::{MAX_COLS, MAX_ROWS};
use crate::extra::{
    ALERTS, AutoFilter, BookProtect, CHECK_KINDS, CHECK_OPS, Check, CheckKind, Extra, FILTER_OPS,
    FilterCol, FilterTest, GUARDS, Hyper, Levels, OpenRange, Password, Print, Protect, SPARK_MARKS,
    SparkKind, SparkLimit, Sparks, State,
};
use crate::formula::Formula;
use crate::style::{NO_COLOR, Rect, Rgb, Style};
use crate::whatif::{MAX_SCENARIOS, Scenario};

/// 入力規則・リンク・スパークラインの数の上限。
const MAX_ITEMS: usize = 200_000;
/// 改ページの数の上限（Excel と同じ）。
const MAX_BREAKS: usize = 1026;

fn list_of<T: Copy, const N: usize>(
    all: &[(T, &'static str, &'static str); N],
    v: &str,
) -> Option<T> {
    all.iter().find(|x| x.1 == v).map(|x| x.0)
}

fn name_of<T: Copy + PartialEq, const N: usize>(
    all: &[(T, &'static str, &'static str); N],
    v: T,
) -> &'static str {
    all.iter().find(|x| x.0 == v).map_or("", |x| x.1)
}

fn ranges(s: &str) -> Vec<Rect> {
    s.split_ascii_whitespace().filter_map(range).collect()
}

fn ranges_text(r: &[Rect]) -> String {
    let r: Vec<String> = r.iter().filter_map(range_name).collect();
    r.join(" ")
}

/// 使える数だけを返す。
fn finite(v: Option<f64>) -> Option<f64> {
    v.filter(|v| v.is_finite())
}

/// 読むときに足していくもの。
#[derive(Default)]
pub(super) struct Reader {
    pub(super) extra: Extra,
    /// 関連の番号で書かれたリンク（番号・関連）
    pub(super) link_rels: Vec<(usize, String)>,
    /// 一部を読めなかったもの
    pub(super) lost: Vec<&'static str>,
}

/// この読み取り器が受け持つ要素か。
pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "outlinePr"
            | "pageSetUpPr"
            | "dataValidations"
            | "hyperlinks"
            | "autoFilter"
            | "sheetProtection"
            | "protectedRanges"
            | "scenarios"
            | "printOptions"
            | "pageMargins"
            | "pageSetup"
            | "headerFooter"
            | "rowBreaks"
            | "colBreaks"
            | "sparklineGroups"
    )
}

fn color(e: &Elem, colors: &Colors) -> Option<Rgb> {
    colors
        .get(&e.tag())
        .map(|c| if c == NO_COLOR { 0 } else { c })
}

impl Reader {
    pub(super) fn add(
        &mut self,
        e: &Elem,
        colors: &Colors,
        dxfs: &[styles::Dxf],
        parse: Parse<'_>,
    ) {
        let t = e.tag();
        match e.name.as_str() {
            "outlinePr" => {
                self.extra.sum_above = t.flag("summaryBelow") == Some(false);
                self.extra.sum_left = t.flag("summaryRight") == Some(false);
            }
            "pageSetUpPr" if e.on("fitToPage") => {
                self.extra.print.fit.get_or_insert((1, 1));
            }
            "dataValidations" => {
                for v in e.all("dataValidation") {
                    self.check(v, parse);
                }
            }
            "hyperlinks" => {
                for h in e.all("hyperlink") {
                    self.link(h);
                }
            }
            "autoFilter" => {
                if let Some(a) = t.raw("ref").and_then(range).filter(|a| a.bottom < MAX_ROWS) {
                    let (cols, sort) = filter(e, &a, colors, dxfs);
                    self.extra.filter = Some(AutoFilter {
                        area: a,
                        cols,
                        sort,
                    });
                }
            }
            "sheetProtection" => {
                let mut denied = GUARDS.map(|g| g.2);
                for (d, g) in denied.iter_mut().zip(GUARDS) {
                    if let Some(v) = t.flag(g.0) {
                        *d = v;
                    }
                }
                let p = Protect {
                    on: e.on("sheet"),
                    denied,
                    password: password(e, ""),
                };
                self.extra.protect = Some(p);
            }
            "protectedRanges" => {
                let list = e.all("protectedRange").take(10_000).map(|r| OpenRange {
                    name: r.str("name"),
                    ranges: ranges(&r.str("sqref")),
                    password: password(r, ""),
                });
                let list = list.filter(|r| !r.ranges.is_empty());
                self.extra.open_ranges.extend(list);
            }
            "scenarios" => {
                let at = |c: &Elem| {
                    let r =
                        range(&c.str("r")).filter(|r| r.top == r.bottom && r.left == r.right)?;
                    let ok = r.top < MAX_ROWS && r.left < MAX_COLS && !c.on("deleted");
                    ok.then(|| ((r.top, r.left), c.str("val")))
                };
                let list = e.all("scenario").take(MAX_SCENARIOS).map(|s| Scenario {
                    name: s.str("name"),
                    cells: (s.all("inputCells").filter_map(at))
                        .take(Scenario::MAX_CELLS)
                        .collect(),
                    comment: s.str("comment"),
                    user: s.str("user"),
                    locked: s.on("locked"),
                    hidden: s.on("hidden"),
                });
                let list = list.filter(|s| !s.name.is_empty() && !s.cells.is_empty());
                self.extra.scenarios.extend(list);
            }
            "rowBreaks" | "colBreaks" => {
                let ids: Vec<u64> = e
                    .all("brk")
                    .filter(|b| b.tag().flag("man") != Some(false))
                    .filter_map(|b| b.tag().num("id"))
                    .filter(|n| *n > 0)
                    .take(MAX_BREAKS)
                    .collect();
                let p = &mut self.extra.print;
                if e.name == "rowBreaks" {
                    p.row_breaks = ids.into_iter().filter(|r| *r < MAX_ROWS).collect();
                } else {
                    let cols = ids.into_iter().filter(|c| *c < u64::from(MAX_COLS));
                    p.col_breaks = cols.map(|c| c as u32).collect();
                }
            }
            "sparklineGroups" => {
                for g in e.all("sparklineGroup") {
                    self.sparks(g, colors, parse);
                }
            }
            _ => self.print(e),
        }
    }

    fn print(&mut self, e: &Elem) {
        let t = e.tag();
        let p = &mut self.extra.print;
        match e.name.as_str() {
            "printOptions" => {
                p.center = (e.on("horizontalCentered"), e.on("verticalCentered"));
                p.headings = e.on("headings");
                p.grid = e.on("gridLines");
            }
            "pageMargins" => {
                let n = |k| finite(t.num(k)).filter(|v| (0.0..=100.0).contains(v));
                let all = ["left", "right", "top", "bottom", "header", "footer"].map(n);
                if all.iter().all(Option::is_some) {
                    p.margins = Some(all.map(Option::unwrap_or_default));
                }
            }
            "pageSetup" => {
                p.paper = t.num("paperSize").unwrap_or(0);
                p.landscape = t.raw("orientation") == Some("landscape");
                p.scale = t
                    .num("scale")
                    .filter(|s| (10..=400).contains(s))
                    .unwrap_or(0);
                let n = |k| t.num::<u32>(k).unwrap_or(1).min(32_767);
                let size = (n("fitToWidth"), n("fitToHeight"));
                if let Some(f) = &mut p.fit {
                    *f = size;
                }
                if e.on("useFirstPageNumber") {
                    p.first_page = t.num("firstPageNumber");
                }
                p.over = t.raw("pageOrder") == Some("overThenDown");
                p.mono = e.on("blackAndWhite");
                p.draft = e.on("draft");
                p.copies = t.num("copies").unwrap_or(0);
                let word =
                    |k| Some(e.str(k)).filter(|v| v.bytes().all(|b| b.is_ascii_alphabetic()));
                p.notes = word("cellComments").unwrap_or_default();
                p.errors = word("errors").unwrap_or_default();
            }
            "headerFooter" => {
                p.odd_even = e.on("differentOddEven");
                p.first = e.on("differentFirst");
                p.no_scale = t.flag("scaleWithDoc") == Some(false);
                p.no_align = t.flag("alignWithMargins") == Some(false);
                let text = |k: &str| e.kid(k).map_or(String::new(), |x| x.text.clone());
                p.heads = [
                    (text("oddHeader"), text("oddFooter")),
                    (text("evenHeader"), text("evenFooter")),
                    (text("firstHeader"), text("firstFooter")),
                ];
            }
            _ => {}
        }
    }

    fn check(&mut self, v: &Elem, parse: Parse<'_>) {
        let t = v.tag();
        let kind = t.raw("type").unwrap_or("none");
        let at = v
            .kid("sqref")
            .map_or_else(|| v.str("sqref"), |s| s.text.clone());
        let ranges = ranges(&at);
        let Some(kind) = list_of(&CHECK_KINDS, kind) else {
            return;
        };
        if ranges.is_empty() || self.extra.checks.len() >= MAX_ITEMS {
            self.lost.push("入力規則の一部");
            return;
        }
        let f = |k: &str| {
            let e = v.kid(k)?;
            let s = e.kid("f").map_or(&e.text, |f| &f.text).trim();
            (!s.is_empty()).then(|| parse(s))
        };
        let word = |k: &str| super::xml::decode_x(&v.str(k)).into_owned();
        self.extra.checks.push(Check {
            ranges,
            kind,
            op: t
                .raw("operator")
                .and_then(|o| list_of(&CHECK_OPS, o))
                .unwrap_or_default(),
            a: f("formula1"),
            b: f("formula2"),
            blank: v.on("allowBlank"),
            // 名前と違い、付いていればボタンを出さない
            dropdown: !v.on("showDropDown"),
            show_input: v.on("showInputMessage"),
            show_error: v.on("showErrorMessage"),
            alert: t
                .raw("errorStyle")
                .and_then(|a| list_of(&ALERTS, a))
                .unwrap_or_default(),
            prompt: (word("promptTitle"), word("prompt")),
            error: (word("errorTitle"), word("error")),
            ime: t
                .raw("imeMode")
                .filter(|m| m.bytes().all(|b| b.is_ascii_alphabetic()))
                .map(str::to_owned),
        });
    }

    fn link(&mut self, h: &Elem) {
        let t = h.tag();
        let Some(r) = t.raw("ref").and_then(range) else {
            return;
        };
        if self.extra.links.len() >= MAX_ITEMS {
            self.lost.push("ハイパーリンクの一部");
            return;
        }
        if let Some(id) = t.rel("id") {
            self.link_rels
                .push((self.extra.links.len(), id.into_owned()));
        }
        self.extra.links.push(Hyper {
            range: Some(r),
            target: h.str("target"),
            location: h.str("location"),
            tip: h.str("tooltip"),
            display: h.str("display"),
        });
    }

    fn sparks(&mut self, g: &Elem, colors: &Colors, parse: Parse<'_>) {
        let t = g.tag();
        let limit = |k: &str| match t.raw(&format!("{k}AxisType")) {
            Some("group") => SparkLimit::Group,
            Some("custom") => finite(t.num(if k == "min" { "manualMin" } else { "manualMax" }))
                .map_or(SparkLimit::Each, SparkLimit::Value),
            _ => SparkLimit::Each,
        };
        let c = |k: &str| g.kid(k).and_then(|e| color(e, colors));
        let base = Sparks::default();
        let f = |e: &Elem| {
            let s = e.kid("f")?.text.trim().to_owned();
            (!s.is_empty()).then(|| parse(&s))
        };
        let list = g
            .kid("sparklines")
            .into_iter()
            .flat_map(|l| l.all("sparkline"));
        let list = list.take(MAX_ITEMS).filter_map(|s| {
            let at = range(s.kid("sqref")?.text.trim())?;
            Some((f(s), (at.top, at.left)))
        });
        let list: Vec<_> = list.collect();
        if list.is_empty() {
            return;
        }
        self.extra.sparks.push(Sparks {
            kind: match t.raw("type") {
                Some("column") => SparkKind::Column,
                Some("stacked") => SparkKind::WinLoss,
                _ => SparkKind::Line,
            },
            color: c("colorSeries").unwrap_or(base.color),
            marks: SPARK_MARKS.map(|m| (g.on(m.0), c(m.1).unwrap_or(0xD0_0000))),
            axis: g.on("displayXAxis").then(|| c("colorAxis").unwrap_or(0)),
            weight: t
                .num::<f32>("lineWeight")
                .filter(|w| (0.0..=1584.0).contains(w))
                .unwrap_or(0.75),
            min: limit("min"),
            max: limit("max"),
            empty: match t.raw("displayEmptyCellsAs") {
                Some(v @ ("gap" | "span")) => v.into(),
                _ => "zero".into(),
            },
            hidden: g.on("displayHidden"),
            rtl: g.on("rightToLeft"),
            dates: f(g).filter(|_| g.on("dateAxis")),
            list,
        });
    }
}

/// 列の条件と並べ替え（`autoFilter` の中身。`a` は範囲）。
pub(super) fn filter(
    e: &Elem,
    a: &Rect,
    colors: &Colors,
    dxfs: &[styles::Dxf],
) -> (Vec<FilterCol>, Vec<(u32, bool)>) {
    let mut cols = Vec::new();
    for c in e.all("filterColumn") {
        let t = c.tag();
        let Some(col) = t.num::<u32>("colId").filter(|c| *c <= a.right - a.left) else {
            continue;
        };
        // 新しい Excel は、日付のまとまりを拡張の側に書くことがある
        let more = c.all("extLst").flat_map(|e| e.all("ext"));
        let more = more.flat_map(|e| e.all("filterColumn"));
        let test = c
            .kids
            .iter()
            .chain(more.flat_map(|c| &c.kids))
            .find_map(|k| test(k, colors, dxfs))
            .unwrap_or_default();
        cols.push(FilterCol {
            col,
            no_button: c.on("hiddenButton") || t.flag("showButton") == Some(false),
            test,
        });
    }
    let sort = e
        .kid("sortState")
        .into_iter()
        .flat_map(|s| s.all("sortCondition"));
    let sort = sort
        .filter(|s| s.tag().raw("sortBy").is_none_or(|b| b == "value"))
        .filter_map(|s| {
            let r = range(&s.str("ref"))?;
            let col = r
                .left
                .checked_sub(a.left)
                .filter(|c| *c <= a.right - a.left)?;
            Some((col, s.on("descending")))
        });
    (cols, sort.take(64).collect())
}

fn test(k: &Elem, colors: &Colors, dxfs: &[styles::Dxf]) -> Option<FilterTest> {
    let t = k.tag();
    Some(match k.name.as_str() {
        "filters" => FilterTest::Values {
            blank: k.on("blank"),
            values: k.all("filter").map(|f| f.str("val")).collect(),
            dates: k
                .all("dateGroupItem")
                .map(|d| {
                    ["year", "month", "day", "hour", "minute", "second"]
                        .iter()
                        .map_while(|n| d.tag().num(n))
                        .collect()
                })
                .collect(),
        },
        "customFilters" => FilterTest::Custom {
            and: k.on("and"),
            tests: k
                .all("customFilter")
                .take(2)
                .map(|f| {
                    let op = f.tag().raw("operator").unwrap_or("equal").to_owned();
                    let op = FILTER_OPS
                        .iter()
                        .find(|o| o.1 == op)
                        .map_or_else(Default::default, |o| o.0);
                    (op, f.str("val"))
                })
                .collect(),
        },
        "top10" => FilterTest::Top {
            bottom: t.flag("top") == Some(false),
            percent: k.on("percent"),
            n: finite(t.num("val")).unwrap_or(10.0),
            limit: finite(t.num("filterVal")),
        },
        "dynamicFilter" => FilterTest::Dynamic {
            kind: Some(k.str("type")).filter(|s| s.bytes().all(|b| b.is_ascii_alphanumeric()))?,
            from: finite(t.num("val")),
            to: finite(t.num("maxVal")),
        },
        "colorFilter" => {
            let style = match k.kid("dxf") {
                Some(d) => dxf_of(d, colors),
                None => dxfs.get(t.num::<usize>("dxfId")?)?.0.clone(),
            };
            let cell = t.flag("cellColor") != Some(false);
            FilterTest::Color {
                cell,
                color: if cell {
                    style.fill_rgb()
                } else {
                    style.color_rgb()
                },
            }
        }
        "iconFilter" => FilterTest::Icon {
            set: Some(k.str("iconSet")).filter(|s| s.bytes().all(|b| b.is_ascii_alphanumeric()))?,
            id: t.num("iconId"),
        },
        _ => return None,
    })
}

/// `.yys` に置いた色の条件。
fn dxf_of(d: &Elem, colors: &Colors) -> Style {
    let c = color(d, colors);
    Style {
        fill: c,
        color: c,
        ..Style::default()
    }
}

fn password(e: &Elem, prefix: &str) -> Password {
    let get = |k: &str| {
        let k = if prefix.is_empty() {
            k.to_owned()
        } else {
            format!("{prefix}{}{}", k[..1].to_uppercase(), &k[1..])
        };
        e.str(&k)
    };
    Password {
        legacy: get("password"),
        algorithm: get("algorithmName"),
        hash: get("hashValue"),
        salt: get("saltValue"),
        spin: get("spinCount").parse().unwrap_or(0),
    }
}

fn password_xml(p: &Password, prefix: &str, o: &mut String) {
    let mut put = |k: &str, v: &str| {
        if v.is_empty() {
            return;
        }
        let k = if prefix.is_empty() {
            k.to_owned()
        } else {
            format!("{prefix}{}{}", k[..1].to_uppercase(), &k[1..])
        };
        let _ = write!(o, " {k}=\"{}\"", esc(v));
    };
    put("password", &p.legacy);
    put("algorithmName", &p.algorithm);
    put("hashValue", &p.hash);
    put("saltValue", &p.salt);
    if !p.hash.is_empty() {
        put("spinCount", &p.spin.to_string());
    }
}

/// ブックの保護。
pub(super) fn book_protect(e: &Elem) -> BookProtect {
    BookProtect {
        structure: e.on("lockStructure"),
        windows: e.on("lockWindows"),
        password: password(e, "workbook"),
    }
}

pub(super) fn book_protect_xml(p: &BookProtect) -> String {
    let mut o = String::from("<workbookProtection");
    password_xml(&p.password, "workbook", &mut o);
    flag(p.structure, "lockStructure", &mut o);
    flag(p.windows, "lockWindows", &mut o);
    o.push_str("/>");
    o
}

fn flag(on: bool, name: &str, o: &mut String) {
    if on {
        let _ = write!(o, " {name}=\"1\"");
    }
}

/// シートの XML の、決まった所に入れるもの。
#[derive(Default)]
pub(super) struct Pieces {
    /// `<sheetPr>` の中（グループの集計の位置・ページに合わせる）
    pub(super) props: String,
    /// `sheetData` のすぐ後（保護・オートフィルター）
    pub(super) guard: String,
    /// 条件付き書式の後（入力規則・リンク・印刷）
    pub(super) after: String,
    /// `<ext>`（スパークライン）
    pub(super) ext: String,
    pub(super) lost: Vec<&'static str>,
}

/// 書く。`text` は式をファイルの書き方にする。`rel` は外のリンクの関連の番号を返す（`.yys` では `None`
/// を返し、場所をそのまま書く）。`dxf` は色の条件の書式の番号（`.yys` では `None`）。
pub(super) fn write(
    x: &Extra,
    text: Write<'_>,
    rel: &mut dyn FnMut(&str) -> Option<String>,
    dxf: &mut dyn FnMut(&Style) -> Option<usize>,
) -> Pieces {
    let mut out = Pieces::default();
    if x.sum_above || x.sum_left {
        out.props.push_str("<outlinePr");
        if x.sum_above {
            out.props.push_str(" summaryBelow=\"0\"");
        }
        if x.sum_left {
            out.props.push_str(" summaryRight=\"0\"");
        }
        out.props.push_str("/>");
    }
    if x.print.fit.is_some() {
        out.props.push_str("<pageSetUpPr fitToPage=\"1\"/>");
    }
    if let Some(p) = &x.protect {
        let o = &mut out.guard;
        o.push_str("<sheetProtection");
        password_xml(&p.password, "", o);
        flag(p.on, "sheet", o);
        for (g, d) in GUARDS.iter().zip(p.denied) {
            if d != g.2 {
                let _ = write!(o, " {}=\"{}\"", g.0, u8::from(d));
            }
        }
        o.push_str("/>");
    }
    if !x.open_ranges.is_empty() {
        out.guard.push_str("<protectedRanges>");
        for r in &x.open_ranges {
            out.guard.push_str("<protectedRange");
            password_xml(&r.password, "", &mut out.guard);
            let at = ranges_text(&r.ranges);
            let _ = write!(out.guard, " sqref=\"{at}\" name=\"{}\"/>", esc(&r.name));
        }
        out.guard.push_str("</protectedRanges>");
    }
    if !x.scenarios.is_empty() {
        let o = &mut out.guard;
        o.push_str("<scenarios current=\"0\">");
        for s in &x.scenarios {
            let _ = write!(o, "<scenario name=\"{}\"", esc(&s.name));
            for (on, n) in [(s.locked, "locked"), (s.hidden, "hidden")] {
                if on {
                    let _ = write!(o, " {n}=\"1\"");
                }
            }
            let _ = write!(o, " count=\"{}\"", s.cells.len());
            for (v, n) in [(&s.user, "user"), (&s.comment, "comment")] {
                if !v.is_empty() {
                    let _ = write!(o, " {n}=\"{}\"", esc(v));
                }
            }
            o.push('>');
            for ((r, c), v) in &s.cells {
                let at = cell_name(*r, *c);
                let _ = write!(o, "<inputCells r=\"{at}\" val=\"{}\"/>", esc(v));
            }
            o.push_str("</scenario>");
        }
        o.push_str("</scenarios>");
    }
    if let Some(f) = &x.filter
        && let Some(at) = range_name(&f.area)
    {
        out.guard
            .push_str(&filter_xml(&f.area, &at, &f.cols, &f.sort, "", dxf));
    }
    let checks: Vec<String> = x.checks.iter().filter_map(|c| check_xml(c, text)).collect();
    if checks.len() < x.checks.len() {
        out.lost.push("入力規則の一部");
    }
    if !checks.is_empty() {
        let _ = write!(
            out.after,
            "<dataValidations count=\"{}\">{}</dataValidations>",
            checks.len(),
            checks.concat()
        );
    }
    if !x.links.is_empty() {
        out.after.push_str("<hyperlinks>");
        for l in &x.links {
            let Some(at) = l.range.as_ref().and_then(range_name) else {
                continue;
            };
            let _ = write!(out.after, "<hyperlink ref=\"{at}\"");
            if !l.target.is_empty() {
                let _ = match rel(&l.target) {
                    Some(id) => write!(out.after, " r:id=\"{id}\""),
                    None => write!(out.after, " target=\"{}\"", esc(&l.target)),
                };
            }
            for (k, v) in [
                ("location", &l.location),
                ("tooltip", &l.tip),
                ("display", &l.display),
            ] {
                if !v.is_empty() {
                    let _ = write!(out.after, " {k}=\"{}\"", esc(v));
                }
            }
            out.after.push_str("/>");
        }
        out.after.push_str("</hyperlinks>");
    }
    print_xml(&x.print, &mut out.after);
    if !x.sparks.is_empty() {
        let groups: String = x.sparks.iter().map(|s| sparks_xml(s, text)).collect();
        let _ = write!(
            out.ext,
            "<ext xmlns:x14=\"{X14}\" uri=\"{{05C60535-1F16-4fd2-B633-F4F36F0B64E0}}\"><x14:sparklineGroups xmlns:xm=\"http://schemas.microsoft.com/office/excel/2006/main\">{groups}</x14:sparklineGroups></ext>"
        );
    }
    out
}

/// `<autoFilter>`。`attrs` は足す属性。
pub(crate) fn filter_xml(
    a: &Rect,
    at: &str,
    cols: &[FilterCol],
    sort: &[(u32, bool)],
    attrs: &str,
    dxf: &mut dyn FnMut(&Style) -> Option<usize>,
) -> String {
    let mut o = format!("<autoFilter ref=\"{at}\"{attrs}");
    if cols.is_empty() && sort.is_empty() {
        o.push_str("/>");
        return o;
    }
    o.push('>');
    for c in cols {
        let _ = write!(o, "<filterColumn colId=\"{}\"", c.col);
        flag(c.no_button, "hiddenButton", &mut o);
        o.push('>');
        test_xml(&c.test, dxf, &mut o);
        o.push_str("</filterColumn>");
    }
    if !sort.is_empty() && a.bottom > a.top {
        let body = Rect {
            top: a.top + 1,
            ..*a
        };
        let _ = write!(
            o,
            "<sortState ref=\"{}\">",
            range_name(&body).unwrap_or_default()
        );
        for (c, down) in sort {
            let col = Rect {
                left: a.left + c,
                right: a.left + c,
                ..body
            };
            o.push_str("<sortCondition");
            flag(*down, "descending", &mut o);
            let _ = write!(o, " ref=\"{}\"/>", range_name(&col).unwrap_or_default());
        }
        o.push_str("</sortState>");
    }
    o.push_str("</autoFilter>");
    o
}

fn test_xml(t: &FilterTest, dxf: &mut dyn FnMut(&Style) -> Option<usize>, o: &mut String) {
    let num = |k: &str, v: Option<f64>, o: &mut String| {
        if let Some(v) = v {
            let _ = write!(o, " {k}=\"{v}\"");
        }
    };
    match t {
        FilterTest::None => {}
        FilterTest::Values {
            blank,
            values,
            dates,
        } => {
            o.push_str("<filters");
            flag(*blank, "blank", o);
            o.push('>');
            for v in values {
                let _ = write!(o, "<filter val=\"{}\"/>", esc(v));
            }
            for d in dates.iter().filter(|d| !d.is_empty()) {
                let names = ["year", "month", "day", "hour", "minute", "second"];
                o.push_str("<dateGroupItem");
                for (n, v) in names.iter().zip(d) {
                    let _ = write!(o, " {n}=\"{v}\"");
                }
                let _ = write!(o, " dateTimeGrouping=\"{}\"/>", names[d.len().min(6) - 1]);
            }
            o.push_str("</filters>");
        }
        FilterTest::Custom { and, tests } => {
            o.push_str("<customFilters");
            flag(*and, "and", o);
            o.push('>');
            for (op, v) in tests {
                o.push_str("<customFilter");
                if let Some(n) = FILTER_OPS.iter().skip(1).find(|x| x.0 == *op) {
                    let _ = write!(o, " operator=\"{}\"", n.1);
                }
                let _ = write!(o, " val=\"{}\"/>", esc(v));
            }
            o.push_str("</customFilters>");
        }
        FilterTest::Top {
            bottom,
            percent,
            n,
            limit,
        } => {
            o.push_str("<top10");
            if *bottom {
                o.push_str(" top=\"0\"");
            }
            flag(*percent, "percent", o);
            num("val", Some(*n), o);
            num("filterVal", *limit, o);
            o.push_str("/>");
        }
        FilterTest::Dynamic { kind, from, to } => {
            let _ = write!(o, "<dynamicFilter type=\"{}\"", esc(kind));
            num("val", *from, o);
            num("maxVal", *to, o);
            o.push_str("/>");
        }
        FilterTest::Color { cell, color } => {
            // 塗りつぶしの条件は、模様の色として書く
            let style = Style {
                fill: color.filter(|_| *cell),
                color: color.filter(|_| !*cell),
                ..Style::default()
            };
            match dxf(&style) {
                Some(id) => {
                    let _ = write!(o, "<colorFilter dxfId=\"{id}\"");
                    if !cell {
                        o.push_str(" cellColor=\"0\"");
                    }
                    o.push_str("/>");
                }
                None => {
                    let _ = write!(o, "<colorFilter cellColor=\"{}\">", u8::from(*cell));
                    match color {
                        Some(c) => {
                            let _ = write!(o, "<dxf rgb=\"FF{c:06X}\"/>");
                        }
                        None => o.push_str("<dxf/>"),
                    }
                    o.push_str("</colorFilter>");
                }
            }
        }
        FilterTest::Icon { set, id } => {
            let _ = write!(o, "<iconFilter iconSet=\"{}\"", esc(set));
            if let Some(i) = id {
                let _ = write!(o, " iconId=\"{i}\"");
            }
            o.push_str("/>");
        }
    }
}

fn check_xml(c: &Check, text: Write<'_>) -> Option<String> {
    let at = ranges_text(&c.ranges);
    if at.is_empty() {
        return None;
    }
    let mut o = String::from("<dataValidation");
    if c.kind != CheckKind::Any {
        let _ = write!(o, " type=\"{}\"", name_of(&CHECK_KINDS, c.kind));
    }
    if c.alert != Default::default() {
        let _ = write!(o, " errorStyle=\"{}\"", name_of(&ALERTS, c.alert));
    }
    if let Some(m) = &c.ime {
        let _ = write!(o, " imeMode=\"{m}\"");
    }
    if c.op != Default::default() {
        let _ = write!(o, " operator=\"{}\"", name_of(&CHECK_OPS, c.op));
    }
    flag(c.blank, "allowBlank", &mut o);
    flag(!c.dropdown, "showDropDown", &mut o);
    flag(c.show_input, "showInputMessage", &mut o);
    flag(c.show_error, "showErrorMessage", &mut o);
    for (k, v) in [
        ("errorTitle", &c.error.0),
        ("error", &c.error.1),
        ("promptTitle", &c.prompt.0),
        ("prompt", &c.prompt.1),
    ] {
        if !v.is_empty() {
            let _ = write!(o, " {k}=\"{}\"", esc(v));
        }
    }
    let _ = write!(o, " sqref=\"{at}\">");
    for (k, f) in [("formula1", &c.a), ("formula2", &c.b)] {
        if let Some(f) = f {
            let _ = write!(o, "<{k}>{}</{k}>", esc(&text(f)?));
        }
    }
    o.push_str("</dataValidation>");
    Some(o)
}

fn print_xml(p: &Print, o: &mut String) {
    if p.center.0 || p.center.1 || p.headings || p.grid {
        o.push_str("<printOptions");
        flag(p.center.0, "horizontalCentered", o);
        flag(p.center.1, "verticalCentered", o);
        flag(p.headings, "headings", o);
        flag(p.grid, "gridLines", o);
        o.push_str("/>");
    }
    let m = p.margins.unwrap_or(MARGINS);
    let _ = write!(
        o,
        "<pageMargins left=\"{}\" right=\"{}\" top=\"{}\" bottom=\"{}\" header=\"{}\" footer=\"{}\"/>",
        m[0], m[1], m[2], m[3], m[4], m[5]
    );
    let mut s = String::new();
    if p.paper > 0 {
        let _ = write!(s, " paperSize=\"{}\"", p.paper);
    }
    if p.scale > 0 {
        let _ = write!(s, " scale=\"{}\"", p.scale);
    }
    if let Some(n) = p.first_page {
        let _ = write!(s, " firstPageNumber=\"{n}\"");
    }
    if let Some((w, h)) = p.fit
        && (w, h) != (1, 1)
    {
        let _ = write!(s, " fitToWidth=\"{w}\" fitToHeight=\"{h}\"");
    }
    if p.over {
        s.push_str(" pageOrder=\"overThenDown\"");
    }
    if p.landscape {
        s.push_str(" orientation=\"landscape\"");
    }
    flag(p.mono, "blackAndWhite", &mut s);
    flag(p.draft, "draft", &mut s);
    if !p.notes.is_empty() {
        let _ = write!(s, " cellComments=\"{}\"", p.notes);
    }
    flag(p.first_page.is_some(), "useFirstPageNumber", &mut s);
    if !p.errors.is_empty() {
        let _ = write!(s, " errors=\"{}\"", p.errors);
    }
    if p.copies > 1 {
        let _ = write!(s, " copies=\"{}\"", p.copies);
    }
    if !s.is_empty() {
        if !p.landscape {
            s.push_str(" orientation=\"portrait\"");
        }
        let _ = write!(o, "<pageSetup{s}/>");
    }
    o.push_str(&heads_xml(p));
    let breaks = |name: &str, max: u64, list: Vec<u64>, o: &mut String| {
        if list.is_empty() {
            return;
        }
        let n = list.len();
        let _ = write!(o, "<{name} count=\"{n}\" manualBreakCount=\"{n}\">");
        for id in list {
            let _ = write!(o, "<brk id=\"{id}\" max=\"{max}\" man=\"1\"/>");
        }
        let _ = write!(o, "</{name}>");
    };
    breaks(
        "rowBreaks",
        u64::from(MAX_COLS) - 1,
        p.row_breaks.clone(),
        o,
    );
    let cols = p.col_breaks.iter().map(|c| u64::from(*c)).collect();
    breaks("colBreaks", MAX_ROWS - 1, cols, o);
}

/// ヘッダーとフッター。
pub(super) fn heads_xml(p: &Print) -> String {
    let mut o = String::new();
    if p.heads.iter().any(|h| !h.0.is_empty() || !h.1.is_empty()) {
        o.push_str("<headerFooter");
        flag(p.odd_even, "differentOddEven", &mut o);
        flag(p.first, "differentFirst", &mut o);
        if p.no_scale {
            o.push_str(" scaleWithDoc=\"0\"");
        }
        if p.no_align {
            o.push_str(" alignWithMargins=\"0\"");
        }
        o.push('>');
        for (n, h) in ["odd", "even", "first"].iter().zip(&p.heads) {
            for (k, v) in [("Header", &h.0), ("Footer", &h.1)] {
                if !v.is_empty() {
                    let _ = write!(o, "<{n}{k} xml:space=\"preserve\">{}</{n}{k}>", esc(v));
                }
            }
        }
        o.push_str("</headerFooter>");
    }
    o
}

/// 日本語版 Excel の標準の余白（インチ）。
pub(crate) const MARGINS: [f64; 6] = [0.7, 0.7, 0.75, 0.75, 0.3, 0.3];

fn sparks_xml(s: &Sparks, text: Write<'_>) -> String {
    let mut o = String::from("<x14:sparklineGroup");
    if let SparkLimit::Value(v) = s.max {
        let _ = write!(o, " manualMax=\"{v}\"");
    }
    if let SparkLimit::Value(v) = s.min {
        let _ = write!(o, " manualMin=\"{v}\"");
    }
    if s.weight != 0.75 {
        let _ = write!(o, " lineWeight=\"{}\"", s.weight);
    }
    match s.kind {
        SparkKind::Line => {}
        SparkKind::Column => o.push_str(" type=\"column\""),
        SparkKind::WinLoss => o.push_str(" type=\"stacked\""),
    }
    flag(s.dates.is_some(), "dateAxis", &mut o);
    if s.empty != "zero" {
        let _ = write!(o, " displayEmptyCellsAs=\"{}\"", s.empty);
    }
    for i in [5, 0, 1, 3, 4, 2] {
        flag(s.marks[i].0, SPARK_MARKS[i].0, &mut o);
    }
    flag(s.axis.is_some(), "displayXAxis", &mut o);
    flag(s.hidden, "displayHidden", &mut o);
    for (k, l) in [("min", s.min), ("max", s.max)] {
        match l {
            SparkLimit::Each => {}
            SparkLimit::Group => {
                let _ = write!(o, " {k}AxisType=\"group\"");
            }
            SparkLimit::Value(_) => {
                let _ = write!(o, " {k}AxisType=\"custom\"");
            }
        }
    }
    flag(s.rtl, "rightToLeft", &mut o);
    o.push('>');
    let mut color = |n: &str, c: Rgb| {
        let _ = write!(o, "<x14:{n} rgb=\"FF{c:06X}\"/>");
    };
    color("colorSeries", s.color);
    color("colorNegative", s.marks[2].1);
    color("colorAxis", s.axis.unwrap_or(0));
    for i in [5, 3, 4, 0, 1] {
        color(SPARK_MARKS[i].1, s.marks[i].1);
    }
    if let Some(d) = s.dates.as_ref().and_then(text) {
        let _ = write!(o, "<xm:f>{}</xm:f>", esc(&d));
    }
    o.push_str("<x14:sparklines>");
    for (f, (r, c)) in &s.list {
        o.push_str("<x14:sparkline>");
        if let Some(f) = f.as_ref().and_then(text) {
            let _ = write!(o, "<xm:f>{}</xm:f>", esc(&f));
        }
        let _ = write!(
            o,
            "<xm:sqref>{}</xm:sqref></x14:sparkline>",
            cell_name(*r, *c)
        );
    }
    o.push_str("</x14:sparklines></x14:sparklineGroup>");
    o
}

/// 印刷範囲・印刷タイトルの名前の式（`Sheet1!$A$1:$B$2,…`）を範囲にする。読めなければ `None`。
pub(super) fn areas(f: &str) -> Option<Vec<yy_formula::Area>> {
    let mut parts = vec![String::new()];
    let mut quote = false;
    for c in f.trim().chars() {
        quote ^= c == '\'';
        if c == ',' && !quote {
            parts.push(String::new());
        } else {
            parts.last_mut()?.push(c);
        }
    }
    let one = |p: &String| match yy_formula::parse_file(p) {
        Expr::Ref(r) => Some(r.area),
        _ => None,
    };
    parts.iter().map(one).collect()
}

/// 印刷範囲・印刷タイトルの、名前の式。`sheet` はファイルに書くシートの名前。
pub(super) fn print_names(p: &Print, sheet: &str) -> [Option<String>; 2] {
    let sheet = format!("'{}'", sheet.replace('\'', "''"));
    let dollar = |r: u64, c: u32| {
        let n = cell_name(r, c);
        let i = n.find(|c: char| c.is_ascii_digit()).unwrap_or(n.len());
        (format!("${}", &n[..i]), format!("${}", &n[i..]))
    };
    let area: Vec<String> = p
        .area
        .iter()
        .filter(|r| r.top < MAX_ROWS && r.left < MAX_COLS)
        .map(|r| {
            let a = dollar(r.top, r.left);
            let b = dollar(r.bottom.min(MAX_ROWS - 1), r.right.min(MAX_COLS - 1));
            format!("{sheet}!{}{}:{}{}", a.0, a.1, b.0, b.1)
        })
        .collect();
    let mut titles = Vec::new();
    if let Some((a, b)) = p.title_cols.filter(|t| t.0 < MAX_COLS) {
        let (a, b) = (dollar(0, a).0, dollar(0, b.min(MAX_COLS - 1)).0);
        titles.push(format!("{sheet}!{a}:{b}"));
    }
    if let Some((a, b)) = p.title_rows.filter(|t| t.0 < MAX_ROWS) {
        titles.push(format!("{sheet}!${}:${}", a + 1, b.min(MAX_ROWS - 1) + 1));
    }
    [area, titles].map(|l| (!l.is_empty()).then(|| l.join(",")))
}

/// 印刷範囲・印刷タイトルの名前を読む。読めなければ `false`。
pub(super) fn print_name(p: &mut Print, kind: &str, f: &str) -> bool {
    if f.contains("#REF!") {
        return true;
    }
    let Some(list) = areas(f) else { return false };
    for a in list {
        let whole_rows = a.c0 == 0 && a.c1 >= MAX_COLS - 1;
        let whole_cols = a.r0 == 0 && a.r1 >= MAX_ROWS - 1;
        if kind == "Print_Titles" {
            if whole_cols {
                p.title_cols = Some((a.c0, a.c1.min(MAX_COLS - 1)));
            } else {
                p.title_rows = Some((a.r0, a.r1.min(MAX_ROWS - 1)));
            }
        } else {
            let bottom = if whole_cols { u64::MAX } else { a.r1 };
            let right = if whole_rows { u32::MAX } else { a.c1 };
            p.area.push(Rect::new(a.r0, a.c0, bottom, right));
        }
    }
    true
}

// ---- `.yys` に置く形 -------------------------------------------------------------------

fn levels_text(l: &Levels) -> String {
    let l: Vec<String> =
        l.0.iter()
            .map(|r| format!("{}-{}:{}", r.0, r.1, r.2))
            .collect();
    l.join(" ")
}

fn levels_from(s: &str) -> Levels {
    let mut l = Levels::default();
    for p in s.split_ascii_whitespace() {
        let one = || {
            let (r, n) = p.split_once(':')?;
            let (a, b) = r.split_once('-')?;
            Some((a.parse().ok()?, b.parse().ok()?, n.parse().ok()?))
        };
        if let Some((a, b, n)) = one().filter(|x: &(u64, u64, u8)| x.0 <= x.1 && x.1 < u64::MAX) {
            l.push(a, b, n);
        }
    }
    l
}

/// 設定を文字列にする（メモのほか）。
pub(crate) fn to_text(x: &Extra) -> String {
    let p = write(x, &|f| Some(f.text.to_string()), &mut |_| None, &mut |_| {
        None
    });
    let state = match x.state {
        State::Shown => "",
        State::Hidden => "hidden",
        State::VeryHidden => "veryHidden",
    };
    let names = print_names(&x.print, "S");
    let mut o = format!(
        "<extra state=\"{state}\" rows=\"{}\" cols=\"{}\"",
        levels_text(&x.row_levels),
        levels_text(&x.col_levels)
    );
    for (k, v) in ["area", "titles"].iter().zip(names) {
        if let Some(v) = v {
            let _ = write!(o, " {k}=\"{}\"", esc(&v));
        }
    }
    if x.chart_sheet {
        o.push_str(" chart=\"1\"");
    }
    let _ = write!(o, ">{}{}{}{}</extra>", p.props, p.guard, p.after, p.ext);
    o
}

/// [`to_text`] の逆。
pub(crate) fn from_text(s: &str) -> io::Result<Extra> {
    let root = Elem::parse(s.as_bytes())?;
    let mut r = Reader::default();
    let colors = Colors::default();
    let parse = |t: &str| Formula::parse_kept(&format!("={}", t.trim_start_matches('=')));
    for k in &root.kids {
        let k = if k.name == "ext" {
            k.kids.first()
        } else {
            Some(k)
        };
        if let Some(k) = k {
            r.add(k, &colors, &[], &parse);
        }
    }
    let mut x = r.extra;
    x.state = match root.str("state").as_str() {
        "hidden" => State::Hidden,
        "veryHidden" => State::VeryHidden,
        _ => State::Shown,
    };
    x.chart_sheet = root.on("chart");
    x.row_levels = levels_from(&root.str("rows"));
    x.col_levels = levels_from(&root.str("cols"));
    for (k, n) in [("area", "Print_Area"), ("titles", "Print_Titles")] {
        let v = root.str(k);
        if !v.is_empty() {
            print_name(&mut x.print, n, &v);
        }
    }
    Ok(x)
}

/// `.yys` に置いた `<autoFilter>` の条件と並べ替え。
pub(crate) fn filter_text(s: &str, a: &Rect) -> (Vec<FilterCol>, Vec<(u32, bool)>) {
    match Elem::parse(s.as_bytes()) {
        Ok(e) => filter(&e, a, &Colors::default(), &[]),
        Err(_) => Default::default(),
    }
}

/// ブックの保護を文字列にする・戻す（`.yys`）。
pub(crate) fn protect_text(p: &BookProtect) -> String {
    book_protect_xml(p)
}

pub(crate) fn protect_from(s: &str) -> io::Result<BookProtect> {
    Ok(book_protect(&Elem::parse(s.as_bytes())?))
}

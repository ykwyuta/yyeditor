//! 条件付き書式の XML（シートの `conditionalFormatting` と、Excel 2010 からの拡張の `x14`）。

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io;
use std::sync::Arc;

use yy_formula::Expr;

use super::sheet::area_ref;
use super::styles::{self, Colors};
use super::write::cell_name;
use super::xml::{Event, Xml, esc};
use super::{MAX_COLS, MAX_ROWS};
use crate::cond::{
    Axis, Bar, Direction, Icon, Icons, Kind, LIMITS, Label, Limit, LimitKind, MAX_RANGES,
    MAX_RULES, OPS, Rule, icons, label_formula,
};
use crate::formula::Formula;
use crate::style::{NO_COLOR, Rect, Rgb, Style};

/// ファイルの式を読む・式をファイルの書き方にする（書けなければ `None`）。
pub(crate) type Parse<'a> = &'a dyn Fn(&str) -> Formula;
pub(crate) type Write<'a> = &'a dyn Fn(&Formula) -> Option<String>;

/// 1 つの規則（読んだまま）。
#[derive(Default)]
struct Raw {
    kind: String,
    operator: Option<String>,
    text: Option<String>,
    period: Option<String>,
    priority: Option<i64>,
    id: Option<String>,
    dxf: Option<usize>,
    style: Option<Style>,
    stop: bool,
    rank: u32,
    percent: bool,
    bottom: bool,
    below: bool,
    equal: bool,
    std_dev: u32,
    formulas: Vec<String>,
    limits: Vec<(LimitKind, Option<String>, bool)>,
    colors: Vec<Rgb>,
    set: Option<String>,
    reverse: bool,
    hide_value: bool,
    custom: bool,
    icons: Vec<Option<Icon>>,
    length: (Option<u32>, Option<u32>),
    solid: bool,
    border: bool,
    border_color: Option<Rgb>,
    same: Option<bool>,
    same_border: Option<bool>,
    negative: Option<Rgb>,
    negative_border: Option<Rgb>,
    axis: Option<String>,
    axis_color: Option<Rgb>,
    direction: Option<String>,
}

/// 読んだ規則を集める。
#[derive(Default)]
pub(crate) struct Reader {
    /// （優先順, 規則）
    list: Vec<(i64, Rule)>,
    /// 拡張の側の設定が続く規則
    ids: HashMap<String, usize>,
    ranges: usize,
    /// 読めなかった規則がある
    pub(crate) lost: bool,
}

impl Reader {
    /// `<conditionalFormatting>` の中身を読む（`sqref` は属性。拡張の側では要素）。
    pub(crate) fn read<R: io::Read>(
        &mut self,
        x: &mut Xml<R>,
        mut sqref: Option<String>,
        colors: &Colors,
        dxfs: &[styles::Dxf],
        parse: Parse<'_>,
    ) -> io::Result<()> {
        let modern = sqref.is_none();
        let mut raws: Vec<Raw> = Vec::new();
        let mut open = 1usize;
        let mut in_limit = false;
        while open > 0 {
            enum Next {
                None,
                Formula,
                Value,
                Ranges,
                Id,
                Dxf,
            }
            let next = match x.next()? {
                Event::Eof => break,
                Event::End(n) => {
                    in_limit &= n != "cfvo";
                    open -= 1;
                    continue;
                }
                Event::Text(_) | Event::Raw(_) => continue,
                Event::Start(t) => match (t.name, raws.last_mut()) {
                    ("sqref", _) => Next::Ranges,
                    ("cfRule", _) => {
                        open += 1;
                        if raws.len() + self.list.len() >= MAX_RULES {
                            self.lost = true;
                            x.skip()?;
                            open -= 1;
                            continue;
                        }
                        let own = |n: &str| t.attr(n).map(|v| v.into_owned());
                        let on = |n: &str| t.flag(n) == Some(true);
                        raws.push(Raw {
                            kind: own("type").unwrap_or_default(),
                            operator: own("operator"),
                            text: own("text"),
                            period: own("timePeriod"),
                            priority: t.num("priority"),
                            id: own("id"),
                            dxf: t.num("dxfId"),
                            stop: on("stopIfTrue"),
                            rank: t.num("rank").unwrap_or(10),
                            percent: on("percent"),
                            bottom: on("bottom"),
                            below: t.flag("aboveAverage") == Some(false),
                            equal: on("equalAverage"),
                            std_dev: t.num("stdDev").unwrap_or(0),
                            ..Raw::default()
                        });
                        Next::None
                    }
                    (_, None) => {
                        open += 1;
                        Next::None
                    }
                    ("formula", _) => Next::Formula,
                    ("f", _) if in_limit => Next::Value,
                    ("f", _) => Next::Formula,
                    ("id", _) => Next::Id,
                    ("dxf", _) => Next::Dxf,
                    (n, Some(r)) => {
                        open += 1;
                        let color = colors.get(&t).map(|c| if c == NO_COLOR { 0 } else { c });
                        match n {
                            "cfvo" => {
                                in_limit = true;
                                let kind = t.raw("type").unwrap_or("num");
                                let kind = LIMITS
                                    .iter()
                                    .find(|l| l.1 == kind)
                                    .map_or(LimitKind::Num, |l| l.0);
                                if r.limits.len() < 8 {
                                    r.limits.push((
                                        kind,
                                        t.attr("val").map(|v| v.into_owned()),
                                        t.flag("gte") != Some(false),
                                    ));
                                }
                            }
                            "color" | "fillColor" if r.colors.len() < 8 => {
                                r.colors.push(color.unwrap_or(0));
                            }
                            "borderColor" => r.border_color = color,
                            "negativeFillColor" => r.negative = color,
                            "negativeBorderColor" => r.negative_border = color,
                            "axisColor" => r.axis_color = color,
                            "dataBar" => {
                                r.hide_value = t.flag("showValue") == Some(false);
                                r.length = (t.num("minLength"), t.num("maxLength"));
                                r.solid = t.flag("gradient") == Some(false);
                                r.border = t.flag("border") == Some(true);
                                r.same = t.flag("negativeBarColorSameAsPositive");
                                r.same_border = t.flag("negativeBarBorderColorSameAsPositive");
                                r.axis = t.raw("axisPosition").map(str::to_owned);
                                r.direction = t.raw("direction").map(str::to_owned);
                            }
                            "iconSet" => {
                                r.set = t.raw("iconSet").map(str::to_owned);
                                r.hide_value = t.flag("showValue") == Some(false);
                                r.reverse = t.flag("reverse") == Some(true);
                                r.custom = t.flag("custom") == Some(true);
                            }
                            "cfIcon" if r.icons.len() < 8 => {
                                let set = t.raw("iconSet").and_then(icons::Set::from_name);
                                let n: u8 = t.num("iconId").unwrap_or(0);
                                r.icons.push(set.filter(|s| n < s.count()).map(|s| (s, n)));
                            }
                            _ => {}
                        }
                        Next::None
                    }
                },
            };
            match next {
                Next::None => {}
                Next::Ranges => sqref = Some(x.text()?),
                Next::Dxf => {
                    let s = styles::dxf(x, colors)?.0;
                    if let Some(r) = raws.last_mut() {
                        r.style = Some(s);
                    }
                }
                Next::Formula | Next::Value | Next::Id => {
                    let s = x.text()?;
                    let Some(r) = raws.last_mut() else { continue };
                    match next {
                        Next::Value => {
                            if let Some(l) = r.limits.last_mut() {
                                l.1 = Some(s);
                            }
                        }
                        Next::Id => r.id = Some(s),
                        _ if r.formulas.len() < 3 => r.formulas.push(s),
                        _ => {}
                    }
                }
            }
        }
        let ranges: Vec<Rect> = sqref
            .unwrap_or_default()
            .split_ascii_whitespace()
            .filter_map(range)
            .collect();
        self.ranges = self.ranges.saturating_add(ranges.len() * raws.len());
        if ranges.is_empty() || self.ranges > MAX_RANGES {
            self.lost |= !raws.is_empty();
            return Ok(());
        }
        for r in raws {
            self.add(r, &ranges, modern, dxfs, parse);
        }
        Ok(())
    }

    fn add(
        &mut self,
        mut r: Raw,
        ranges: &[Rect],
        modern: bool,
        dxfs: &[styles::Dxf],
        parse: Parse<'_>,
    ) {
        // 前に読んだ規則の、拡張の側の設定
        let known =
            r.id.as_ref()
                .filter(|_| modern)
                .and_then(|i| self.ids.get(i))
                .copied();
        let mut color = None;
        if let Some(k) = known
            && let Kind::Bar(b) = &self.list[k].1.kind
        {
            color = Some(b.color);
            // 値を隠す設定は、拡張の側にないことがある
            r.hide_value |= !b.show_value;
        }
        let style = r
            .style
            .take()
            .or_else(|| Some(dxfs.get(r.dxf?)?.0.clone()))
            .unwrap_or_default();
        let (id, stop) = (r.id.take(), r.stop);
        let priority = r.priority;
        let top = ranges.iter().map(|x| x.top).min().unwrap_or(0);
        let left = ranges.iter().map(|x| x.left).min().unwrap_or(0);
        let Some(kind) = build(r, modern, color, &cell_name(top, left), parse) else {
            self.lost = true;
            return;
        };
        if let Some(k) = known {
            self.list[k].1.kind = kind;
            return;
        }
        if let Some(i) = id.filter(|_| !modern) {
            self.ids.insert(i, self.list.len());
        }
        let rule = Rule {
            ranges: ranges.to_vec(),
            stop,
            style,
            kind,
        };
        self.list.push((priority.unwrap_or(i64::MAX), rule));
    }

    /// 優先順に並べた規則。
    pub(crate) fn finish(mut self) -> Vec<Rule> {
        self.list.sort_by_key(|r| r.0);
        self.list.into_iter().map(|r| r.1).collect()
    }
}

/// `A1:B3`・`A1` の範囲（シートの端までなら、列全体・行全体）。
pub(crate) fn range(s: &str) -> Option<Rect> {
    let a = area_ref(&s.replace('$', ""))?;
    let mut r = Rect::new(a.r0, a.c0, a.r1, a.c1);
    if r.bottom == MAX_ROWS - 1 && r.top == 0 {
        r.bottom = u64::MAX;
    }
    if r.right == MAX_COLS - 1 && r.left == 0 {
        r.right = u32::MAX;
    }
    Some(r)
}

/// 範囲を `A1:B3` にする（シートの外なら `None`）。
pub(crate) fn range_name(r: &Rect) -> Option<String> {
    if r.top >= MAX_ROWS || r.left >= MAX_COLS {
        return None;
    }
    let a = cell_name(r.top, r.left);
    let (bottom, right) = (r.bottom.min(MAX_ROWS - 1), r.right.min(MAX_COLS - 1));
    if (r.top, r.left) == (bottom, right) {
        return Some(a);
    }
    Some(format!("{a}:{}", cell_name(bottom, right)))
}

fn build(r: Raw, modern: bool, color: Option<Rgb>, cell: &str, parse: Parse<'_>) -> Option<Kind> {
    let formula = |s: &str| match s.trim().parse::<f64>() {
        Ok(n) if n.is_finite() => Formula::from_expr(Expr::Num(n)),
        _ => parse(s.trim().trim_start_matches('=')),
    };
    let limits: Vec<Limit> = r
        .limits
        .iter()
        .map(|(kind, v, or_equal)| Limit {
            kind: *kind,
            value: v.as_deref().map(formula),
            or_equal: *or_equal,
        })
        .collect();
    let mut formulas = r.formulas.iter().map(|f| formula(f));
    Some(match r.kind.as_str() {
        "cellIs" => {
            let op = r.operator.as_deref()?;
            let op = OPS.iter().find(|o| o.1 == op)?.0;
            Kind::Cell(op, formulas.next()?, formulas.next())
        }
        "expression" => Kind::Formula(formulas.next()?, None),
        "containsText" | "notContainsText" | "beginsWith" | "endsWith" | "containsBlanks"
        | "notContainsBlanks" | "containsErrors" | "notContainsErrors" | "timePeriod" => {
            let l = Label {
                kind: r.kind.as_str().into(),
                operator: r.operator.as_deref().map(Arc::from),
                text: r.text.as_deref().map(Arc::from),
                period: r.period.as_deref().map(Arc::from),
            };
            let f = match formulas.next() {
                Some(f) => f,
                None => formula(&label_formula(&l, cell)?),
            };
            Kind::Formula(f, Some(l))
        }
        "top10" => Kind::Top {
            rank: r.rank.max(1),
            percent: r.percent,
            bottom: r.bottom,
        },
        "aboveAverage" => Kind::Average {
            below: r.below,
            equal: r.equal,
            std_dev: r.std_dev,
        },
        "duplicateValues" => Kind::Duplicate,
        "uniqueValues" => Kind::Unique,
        "colorScale" => {
            if !(2..=3).contains(&limits.len()) || r.colors.len() < limits.len() {
                return None;
            }
            Kind::Scale(limits.into_iter().zip(r.colors).collect())
        }
        "dataBar" => {
            let mut limits = limits.into_iter();
            let same = r.same.unwrap_or(false);
            let same_border = r.same_border.unwrap_or(true);
            Kind::Bar(Box::new(Bar {
                min: limits.next()?,
                max: limits.next()?,
                color: r.colors.first().copied().or(color).unwrap_or(0x638EC6),
                show_value: !r.hide_value,
                length: (
                    r.length.0.unwrap_or(10).min(100),
                    r.length.1.unwrap_or(90).min(100),
                ),
                gradient: !r.solid,
                border: r.border.then(|| r.border_color.unwrap_or(0)),
                negative: r.negative.filter(|_| !same),
                negative_border: r.negative_border.filter(|_| !same_border),
                axis: match r.axis.as_deref() {
                    Some("middle") => Axis::Middle,
                    Some("none") => Axis::None,
                    _ => Axis::Auto,
                },
                axis_color: r.axis_color.unwrap_or(0),
                direction: match r.direction.as_deref() {
                    Some("leftToRight") => Direction::LeftToRight,
                    Some("rightToLeft") => Direction::RightToLeft,
                    _ => Direction::Context,
                },
                modern,
            }))
        }
        "iconSet" => {
            let set = match &r.set {
                Some(n) => icons::Set::from_name(n)?,
                None => icons::Set::LIGHTS,
            };
            if limits.len() < 3 || (!r.custom && limits.len() != usize::from(set.count())) {
                return None;
            }
            Kind::Icons(Box::new(Icons {
                set,
                limits,
                reverse: r.reverse,
                show_value: !r.hide_value,
                custom: r.custom.then_some(r.icons),
            }))
        }
        _ => return None,
    })
}

/// 書いた XML（`conditionalFormatting` の並びと、拡張の側の並び）。
#[derive(Default)]
pub(crate) struct Written {
    pub main: String,
    pub modern: String,
    pub lost: bool,
}

/// 拡張の側の識別子。
fn guid(sheet: usize, k: usize) -> String {
    format!("{{5959C0DE-{:04X}-4000-8000-{k:012X}}}", sheet & 0xFFFF)
}

/// 規則を書く。`dxf` は差分の書式を足して番号を返す。
pub(crate) fn write(
    rules: &[Rule],
    sheet: usize,
    text: Write<'_>,
    dxf: &mut dyn FnMut(&Style) -> usize,
) -> Written {
    let mut out = Written::default();
    for (k, r) in rules.iter().enumerate() {
        if one(r, k, sheet, text, dxf, &mut out).is_none() {
            out.lost = true;
        }
    }
    out
}

fn one(
    r: &Rule,
    k: usize,
    sheet: usize,
    text: Write<'_>,
    dxf: &mut dyn FnMut(&Style) -> usize,
    out: &mut Written,
) -> Option<()> {
    let names: Vec<String> = r.ranges.iter().filter_map(range_name).collect();
    if names.is_empty() {
        return None;
    }
    let sqref = names.join(" ");
    let outside = |f: &Formula| super::write::has_sheet(&f.expr);
    let limits: Vec<&Limit> = match &r.kind {
        Kind::Scale(l) => l.iter().map(|l| &l.0).collect(),
        Kind::Bar(b) => vec![&b.min, &b.max],
        Kind::Icons(i) => i.limits.iter().collect(),
        _ => Vec::new(),
    };
    let far = limits.iter().any(|l| l.value.as_ref().is_some_and(outside));
    // 拡張の側にだけ書くもの: ほかのシートの参照・新しいアイコン
    let modern = match &r.kind {
        Kind::Cell(_, a, b) => outside(a) || b.as_ref().is_some_and(outside),
        Kind::Formula(f, _) => outside(f),
        Kind::Icons(i) => far || i.set.modern() || i.custom.is_some(),
        _ => far,
    };
    let mut attrs = String::new();
    let mut body = String::new();
    let formula = |f: &Formula, o: &mut String| -> Option<()> {
        let t = text(f)?;
        let n = if modern { "xm:f" } else { "formula" };
        let _ = write!(o, "<{n}>{}</{n}>", esc(&t));
        Some(())
    };
    let limit = |l: &Limit, x14: bool, o: &mut String| -> Option<()> {
        let p = if x14 { "x14:" } else { "" };
        let mut kind = l.kind;
        if !x14 {
            kind = match kind {
                LimitKind::AutoMin => LimitKind::Min,
                LimitKind::AutoMax => LimitKind::Max,
                k => k,
            };
        }
        let name = LIMITS.iter().find(|x| x.0 == kind)?.1;
        let _ = write!(o, "<{p}cfvo type=\"{name}\"");
        if !l.or_equal {
            o.push_str(" gte=\"0\"");
        }
        let value = l.value.as_ref().filter(|_| {
            !matches!(
                kind,
                LimitKind::Min | LimitKind::Max | LimitKind::AutoMin | LimitKind::AutoMax
            )
        });
        match value {
            Some(f) if x14 => {
                let _ = write!(o, "><xm:f>{}</xm:f></x14:cfvo>", esc(&text(f)?));
            }
            Some(f) => {
                let _ = write!(o, " val=\"{}\"/>", esc(&text(f)?));
            }
            None => o.push_str("/>"),
        }
        Some(())
    };
    let kind = match &r.kind {
        Kind::Cell(op, a, b) => {
            let op = OPS.iter().find(|o| o.0 == *op)?.1;
            let _ = write!(attrs, " operator=\"{op}\"");
            formula(a, &mut body)?;
            if let Some(b) = b {
                formula(b, &mut body)?;
            }
            "cellIs"
        }
        Kind::Formula(f, l) => {
            formula(f, &mut body)?;
            match l {
                Some(l) => {
                    for (n, v) in [
                        ("operator", &l.operator),
                        ("text", &l.text),
                        ("timePeriod", &l.period),
                    ] {
                        if let Some(v) = v {
                            let _ = write!(attrs, " {n}=\"{}\"", esc(v));
                        }
                    }
                    &*l.kind
                }
                None => "expression",
            }
        }
        Kind::Top {
            rank,
            percent,
            bottom,
        } => {
            for (on, n) in [(*percent, "percent"), (*bottom, "bottom")] {
                if on {
                    let _ = write!(attrs, " {n}=\"1\"");
                }
            }
            let _ = write!(attrs, " rank=\"{rank}\"");
            "top10"
        }
        Kind::Average {
            below,
            equal,
            std_dev,
        } => {
            if *below {
                attrs.push_str(" aboveAverage=\"0\"");
            }
            if *equal {
                attrs.push_str(" equalAverage=\"1\"");
            }
            if *std_dev > 0 {
                let _ = write!(attrs, " stdDev=\"{std_dev}\"");
            }
            "aboveAverage"
        }
        Kind::Duplicate => "duplicateValues",
        Kind::Unique => "uniqueValues",
        Kind::Scale(list) => {
            let p = if modern { "x14:" } else { "" };
            let _ = write!(body, "<{p}colorScale>");
            for l in &limits {
                limit(l, modern, &mut body)?;
            }
            for (_, c) in list {
                let _ = write!(body, "<{p}color rgb=\"FF{c:06X}\"/>");
            }
            let _ = write!(body, "</{p}colorScale>");
            "colorScale"
        }
        Kind::Bar(b) => {
            if !modern {
                body.push_str("<dataBar");
                if !b.modern && b.length != (10, 90) {
                    let (lo, hi) = b.length;
                    let _ = write!(body, " minLength=\"{lo}\" maxLength=\"{hi}\"");
                }
                if !b.show_value {
                    body.push_str(" showValue=\"0\"");
                }
                body.push('>');
                for l in &limits {
                    limit(l, false, &mut body)?;
                }
                let _ = write!(body, "<color rgb=\"FF{:06X}\"/></dataBar>", b.color);
            }
            "dataBar"
        }
        Kind::Icons(i) => {
            let p = if modern { "x14:" } else { "" };
            let _ = write!(body, "<{p}iconSet iconSet=\"{}\"", i.set.name());
            if !i.show_value {
                body.push_str(" showValue=\"0\"");
            }
            if i.reverse {
                body.push_str(" reverse=\"1\"");
            }
            if i.custom.is_some() {
                body.push_str(" custom=\"1\"");
            }
            body.push('>');
            for l in &limits {
                limit(l, modern, &mut body)?;
            }
            for c in i.custom.iter().flatten() {
                let (n, id) = c.map_or(("NoIcons", 0), |(s, n)| (s.name(), n));
                let _ = write!(body, "<x14:cfIcon iconSet=\"{n}\" iconId=\"{id}\"/>");
            }
            let _ = write!(body, "</{p}iconSet>");
            "iconSet"
        }
    };
    let bar = match &r.kind {
        Kind::Bar(b) if b.modern || modern => {
            let mut o = String::from("<x14:dataBar");
            let _ = write!(
                o,
                " minLength=\"{}\" maxLength=\"{}\"",
                b.length.0, b.length.1
            );
            let flag = |on: bool, n: &str, v: &str, o: &mut String| {
                if on {
                    let _ = write!(o, " {n}=\"{v}\"");
                }
            };
            flag(!b.show_value, "showValue", "0", &mut o);
            flag(b.border.is_some(), "border", "1", &mut o);
            flag(!b.gradient, "gradient", "0", &mut o);
            match b.direction {
                Direction::Context => {}
                Direction::LeftToRight => o.push_str(" direction=\"leftToRight\""),
                Direction::RightToLeft => o.push_str(" direction=\"rightToLeft\""),
            }
            let same = b.negative.is_none();
            flag(same, "negativeBarColorSameAsPositive", "1", &mut o);
            let own = b.negative_border.is_some();
            flag(own, "negativeBarBorderColorSameAsPositive", "0", &mut o);
            match b.axis {
                Axis::Auto => {}
                Axis::Middle => o.push_str(" axisPosition=\"middle\""),
                Axis::None => o.push_str(" axisPosition=\"none\""),
            }
            o.push('>');
            for l in &limits {
                limit(l, true, &mut o)?;
            }
            for (n, c) in [
                ("fillColor", modern.then_some(b.color)),
                ("borderColor", b.border),
                ("negativeFillColor", b.negative),
                ("negativeBorderColor", b.negative_border),
                ("axisColor", (b.axis != Axis::None).then_some(b.axis_color)),
            ] {
                if let Some(c) = c {
                    let _ = write!(o, "<x14:{n} rgb=\"FF{c:06X}\"/>");
                }
            }
            Some(o + "</x14:dataBar>")
        }
        _ => None,
    };
    let own_style = !matches!(r.kind, Kind::Scale(_) | Kind::Bar(_) | Kind::Icons(_));
    let id = guid(sheet, k);
    let stop = if r.stop { " stopIfTrue=\"1\"" } else { "" };
    if !modern {
        let _ = write!(
            out.main,
            "<conditionalFormatting sqref=\"{sqref}\"><cfRule type=\"{kind}\""
        );
        if own_style {
            let _ = write!(out.main, " dxfId=\"{}\"", dxf(&r.style));
        }
        let _ = write!(out.main, " priority=\"{}\"{stop}{attrs}>{body}", k + 1);
        if bar.is_some() {
            let _ = write!(
                out.main,
                "<extLst><ext xmlns:x14=\"{X14}\" uri=\"{{B025F937-C7B1-47D3-B67F-A62EFF666E3E}}\"><x14:id>{id}</x14:id></ext></extLst>"
            );
        }
        out.main.push_str("</cfRule></conditionalFormatting>");
    }
    if modern || bar.is_some() {
        let _ = write!(
            out.modern,
            "<x14:conditionalFormatting xmlns:xm=\"http://schemas.microsoft.com/office/excel/2006/main\"><x14:cfRule type=\"{kind}\""
        );
        if modern {
            let _ = write!(out.modern, " priority=\"{}\"{stop}{attrs}", k + 1);
        }
        let _ = write!(out.modern, " id=\"{id}\">{}", bar.as_ref().unwrap_or(&body));
        if modern && own_style {
            let s = styles::dxf_xml(&r.style, &[None; 2], "x14:dxf");
            out.modern.push_str(&s);
        }
        let _ = write!(
            out.modern,
            "</x14:cfRule><xm:sqref>{sqref}</xm:sqref></x14:conditionalFormatting>"
        );
    }
    Some(())
}

pub(crate) const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";

/// `.yys` に置く形にする（差分の書式も中に書く）。
pub(crate) fn to_text(rules: &[Rule]) -> String {
    let mut dxfs = String::new();
    let mut n = 0;
    let w = write(rules, 0, &|f| Some(f.text.to_string()), &mut |s| {
        dxfs.push_str(&styles::dxf_xml(s, &[None; 2], "dxf"));
        n += 1;
        n - 1
    });
    format!("<conds>{dxfs}{}{}</conds>", w.main, w.modern)
}

/// `.yys` に置いた形から。
pub(crate) fn from_text(s: &str) -> io::Result<Vec<Rule>> {
    let colors = Colors::default();
    let mut x = Xml::new(s.as_bytes());
    let mut dxfs = Vec::new();
    let mut r = Reader::default();
    loop {
        let sqref = match x.next()? {
            Event::Start(t) if t.name == "conditionalFormatting" => {
                Some(t.attr("sqref").map(|s| s.into_owned()))
            }
            Event::Start(t) if t.name == "dxf" => None,
            Event::Eof => break,
            _ => continue,
        };
        match sqref {
            None => dxfs.push(styles::dxf(&mut x, &colors)?),
            Some(s) => r.read(&mut x, s, &colors, &dxfs, &|t| {
                Formula::parse_kept(&format!("={}", t.trim_start_matches('=')))
            })?,
        }
    }
    Ok(r.finish())
}

//! 条件付き書式の規則の管理（一覧・順番・編集）。

use yy_sheet::cond::icons::Set;
use yy_sheet::cond::{
    Axis, Direction, Icons, Kind, Label, Limit, LimitKind, Op, Rule, label_formula,
};
use yy_sheet::formula::Formula;
use yy_sheet::style::{Line, LineStyle, More, NO_COLOR, Rect, Rgb, Style, Underline};

use super::condui::{bar, red, value_formula};
use super::form::{Answers, Form};
use super::*;

pub(super) const ID_RULES: u16 = 764;
pub(super) const ID_RULE_NEW: u16 = 765;

type Outcome<T> = std::result::Result<T, String>;

const OPS: [(Op, &str); 8] = [
    (Op::Between, "次の値の間"),
    (Op::NotBetween, "次の値の間以外"),
    (Op::Equal, "次の値に等しい"),
    (Op::NotEqual, "次の値に等しくない"),
    (Op::Greater, "次の値より大きい"),
    (Op::Less, "次の値より小さい"),
    (Op::GreaterEqual, "次の値以上"),
    (Op::LessEqual, "次の値以下"),
];

/// 文字列などの規則（種類・演算子・画面の名前）。
const LABELS: [(&str, Option<&str>, &str); 8] = [
    ("containsText", Some("containsText"), "次の文字列を含む"),
    (
        "notContainsText",
        Some("notContains"),
        "次の文字列を含まない",
    ),
    ("beginsWith", Some("beginsWith"), "次の文字列で始まる"),
    ("endsWith", Some("endsWith"), "次の文字列で終わる"),
    ("containsBlanks", None, "空白"),
    ("notContainsBlanks", None, "空白でない"),
    ("containsErrors", None, "エラー"),
    ("notContainsErrors", None, "エラーでない"),
];

const PERIODS: [(&str, &str); 10] = [
    ("yesterday", "昨日"),
    ("today", "今日"),
    ("tomorrow", "明日"),
    ("last7Days", "過去 7 日間"),
    ("lastWeek", "先週"),
    ("thisWeek", "今週"),
    ("nextWeek", "来週"),
    ("lastMonth", "先月"),
    ("thisMonth", "今月"),
    ("nextMonth", "来月"),
];

const LIMITS: [(LimitKind, &str); 8] = [
    (LimitKind::Min, "最小値"),
    (LimitKind::Max, "最大値"),
    (LimitKind::AutoMin, "自動（最小）"),
    (LimitKind::AutoMax, "自動（最大）"),
    (LimitKind::Num, "数値"),
    (LimitKind::Percent, "パーセント"),
    (LimitKind::Percentile, "百分位"),
    (LimitKind::Formula, "数式"),
];

/// 作れる規則の種類。
const KINDS: [&str; 10] = [
    "セルの値",
    "文字列・空白・エラー",
    "日付",
    "上位・下位",
    "平均との比較",
    "重複・一意の値",
    "数式",
    "カラースケール",
    "データバー",
    "アイコンセット",
];

fn cell_name(r: u64, c: u32) -> String {
    format!("{}{}", yy_sheet::col_name(c), r.saturating_add(1))
}

pub(super) fn ranges_text(ranges: &[Rect]) -> String {
    let one = |r: &Rect| {
        if r.whole_cols() {
            return format!(
                "{}:{}",
                yy_sheet::col_name(r.left),
                yy_sheet::col_name(r.right)
            );
        }
        if r.right == u32::MAX {
            return format!("{}:{}", r.top + 1, r.bottom.saturating_add(1));
        }
        let a = cell_name(r.top, r.left);
        if (r.top, r.left) == (r.bottom, r.right) {
            a
        } else {
            format!("{a}:{}", cell_name(r.bottom, r.right))
        }
    };
    ranges.iter().map(one).collect::<Vec<_>>().join(", ")
}

pub(super) fn parse_ranges(text: &str) -> Outcome<Vec<Rect>> {
    let mut out = Vec::new();
    for t in text.split([',', '、']).map(str::trim) {
        let t = t.trim_start_matches('=');
        if t.is_empty() {
            continue;
        }
        let Ok(yy_formula::Expr::Ref(r)) = yy_formula::parse(&format!("={t}")) else {
            return Err(format!(
                "「{t}」は範囲ではありません。A1:C9 のように書き、いくつもあればカンマで区切ります。"
            ));
        };
        if r.sheet.is_some() {
            return Err("このシートの範囲だけを書いてください。".into());
        }
        let a = r.area;
        out.push(match a.kind {
            yy_formula::AreaKind::Cols => Rect::new(0, a.c0, u64::MAX, a.c1),
            yy_formula::AreaKind::Rows => Rect::new(a.r0, 0, a.r1, u32::MAX),
            _ => Rect::new(a.r0, a.c0, a.r1, a.c1),
        });
        if out.len() > 1000 {
            return Err("範囲が多すぎます。".into());
        }
    }
    if out.is_empty() {
        return Err("範囲を入れてください。".into());
    }
    Ok(out)
}

/// 規則の説明。
fn describe(k: &Kind) -> String {
    let t = |f: &Formula| f.text.trim_start_matches('=').to_owned();
    match k {
        Kind::Cell(op, a, b) => {
            let name = OPS.iter().find(|o| o.0 == *op).map_or("", |o| o.1);
            match b {
                Some(b) => format!("値が{name} {}〜{}", t(a), t(b)),
                None => format!("値が{name} {}", t(a)),
            }
        }
        Kind::Formula(f, None) => format!("数式 {}", f.text),
        Kind::Formula(f, Some(l)) => {
            if let Some(p) = &l.period {
                let p = PERIODS.iter().find(|x| x.0 == &**p);
                return format!("日付が{}", p.map_or("", |p| p.1));
            }
            match LABELS.iter().find(|x| x.0 == &*l.kind) {
                Some(x) => format!("{} {}", x.2, l.text.as_deref().unwrap_or("")),
                None => format!("数式 {}", f.text),
            }
        }
        Kind::Top {
            rank,
            percent,
            bottom,
        } => format!(
            "{} {rank}{}",
            if *bottom { "下位" } else { "上位" },
            if *percent { "%" } else { " 項目" }
        ),
        Kind::Average { below, equal, .. } => format!(
            "平均{}{}",
            if *equal { "以" } else { "より" },
            if *below { "下" } else { "上" }
        ),
        Kind::Duplicate => "重複する値".into(),
        Kind::Unique => "一意の値".into(),
        Kind::Scale(l) => format!("{} 色のカラースケール", l.len()),
        Kind::Bar(_) => "データバー".into(),
        Kind::Icons(i) => format!("アイコンセット（{}）", i.set.label()),
    }
}

fn kind_number(k: &Kind) -> usize {
    match k {
        Kind::Cell(..) => 0,
        Kind::Formula(_, Some(l)) if l.period.is_some() => 2,
        Kind::Formula(_, Some(l)) if LABELS.iter().any(|x| x.0 == &*l.kind) => 1,
        Kind::Formula(..) => 6,
        Kind::Top { .. } => 3,
        Kind::Average { .. } => 4,
        Kind::Duplicate | Kind::Unique => 5,
        Kind::Scale(_) => 7,
        Kind::Bar(_) => 8,
        Kind::Icons(_) => 9,
    }
}

/// 新しい規則の始めの形。
fn fresh(n: usize) -> Kind {
    let num = |v: f64| Formula::from_expr(yy_formula::Expr::Num(v));
    let label = |kind: &str, op: Option<&str>, period: Option<&str>| {
        let l = Label {
            kind: kind.into(),
            operator: op.map(Into::into),
            text: op.map(|_| "".into()),
            period: period.map(Into::into),
        };
        Kind::Formula(num(1.0), Some(l))
    };
    match n {
        0 => Kind::Cell(Op::Greater, num(0.0), None),
        1 => label("containsText", Some("containsText"), None),
        2 => label("timePeriod", None, Some("today")),
        3 => Kind::Top {
            rank: 10,
            percent: false,
            bottom: false,
        },
        4 => Kind::Average {
            below: false,
            equal: false,
            std_dev: 0,
        },
        5 => Kind::Duplicate,
        6 => Kind::Formula(num(1.0), None),
        7 => Kind::Scale(vec![
            (Limit::new(LimitKind::Min, None), 0xF8_696B),
            (Limit::new(LimitKind::Percentile, Some(50.0)), 0xFF_EB84),
            (Limit::new(LimitKind::Max, None), 0x63_BE7B),
        ]),
        8 => Kind::Bar(Box::new(bar(0x63_8EC6))),
        _ => Kind::Icons(Box::new(icons_of(Set::ARROWS))),
    }
}

fn icons_of(set: Set) -> Icons {
    let n = set.count();
    let step = |i: u8| (f64::from(i) * 100.0 / f64::from(n)).round();
    Icons {
        set,
        limits: (0..n)
            .map(|i| Limit::new(LimitKind::Percent, Some(step(i))))
            .collect(),
        reverse: false,
        show_value: true,
        custom: None,
    }
}

/// しきい値の欄（種類・値）。
#[derive(Clone, Copy)]
struct LimitAt(usize, usize);

fn put_limit(f: &mut Form, name: &str, l: &Limit) -> LimitAt {
    let at = LIMITS.iter().position(|x| x.0 == l.kind).unwrap_or(0);
    let kind = f.choice(name, &LIMITS.map(|x| x.1), at);
    let text = l.value.as_ref().map(limit_text).unwrap_or_default();
    LimitAt(kind, f.text("　値:", &text))
}

fn limit_text(f: &Formula) -> String {
    match &*f.expr {
        yy_formula::Expr::Num(_) | yy_formula::Expr::Neg(_) => {
            f.text.trim_start_matches('=').to_owned()
        }
        _ => f.text.to_string(),
    }
}

fn get_limit(a: &Answers, at: LimitAt, or_equal: bool, sys: DateSystem) -> Outcome<Limit> {
    let kind = LIMITS[a.pick(at.0)].0;
    let bare = matches!(
        kind,
        LimitKind::Min | LimitKind::Max | LimitKind::AutoMin | LimitKind::AutoMax
    );
    let t = a.text(at.1).trim();
    let value = if bare {
        None
    } else if t.is_empty() {
        return Err("しきい値を入れてください。".into());
    } else {
        let f = value_formula(t, sys)?;
        if matches!(&*f.expr, yy_formula::Expr::Text(_)) {
            return Err(format!("「{t}」は数・式ではありません。"));
        }
        Some(f)
    };
    Ok(Limit {
        kind,
        value,
        or_equal,
    })
}

/// 書式の欄。
struct Look {
    fill: usize,
    color: usize,
    bold: usize,
    italic: usize,
    line: usize,
    edge: usize,
    edge_color: usize,
    fmt: usize,
}

const UNDER: [&str; 5] = [
    "変えない",
    "下線",
    "二重下線",
    "取り消し線",
    "下線と取り消し線",
];

fn put_look(f: &mut Form, s: &Style) -> Look {
    let strike = s.more.strike == Some(true);
    let under = match (s.more.underline, strike) {
        (Some(Underline::Double | Underline::DoubleLow), _) => 2,
        (Some(Underline::Single | Underline::SingleLow), true) => 4,
        (Some(Underline::Single | Underline::SingleLow), false) => 1,
        (_, true) => 3,
        _ => 0,
    };
    let line = s.border.iter().flatten().next();
    Look {
        fill: f.color("塗りつぶし:", s.fill, Some("変えない")),
        color: f.color("文字の色:", s.color_rgb(), Some("変えない")),
        bold: f.check("太字", s.bold == Some(true)),
        italic: f.check("斜体", s.italic == Some(true)),
        line: f.choice("下線など:", &UNDER, under),
        edge: f.check("枠の線を付ける", line.is_some()),
        edge_color: f.color(
            "枠の色:",
            line.map(|l| l.color).filter(|c| *c != 0),
            Some("自動"),
        ),
        fmt: f.text("表示形式:", s.num_fmt.as_deref().unwrap_or("")),
    }
}

/// 欄にない項目は、元の書式のまま残す。
fn get_look(a: &Answers, l: &Look, old: &Style) -> Style {
    let n = a.pick(l.line);
    let had = old.border.iter().flatten().next().copied();
    let edge = a.color(l.edge_color).unwrap_or(0);
    let border = if !a.on(l.edge) {
        [None; 4]
    } else if had.is_some_and(|h| h.color == edge) {
        old.border
    } else {
        [Some(Line {
            style: LineStyle::Thin,
            color: edge as Rgb,
        }); 4]
    };
    let fmt = a.text(l.fmt).trim();
    let more = More {
        underline: match n {
            1 | 4 => Some(Underline::Single),
            2 => Some(Underline::Double),
            _ => None,
        },
        strike: (n >= 3).then_some(true),
        // 塗りつぶしを変えなければ、網かけを残す
        pattern: old
            .more
            .pattern
            .clone()
            .filter(|_| a.color(l.fill) == old.fill),
        ..old.more.clone()
    };
    Style {
        fill: a.color(l.fill),
        color: a.color(l.color).or(old.color.filter(|c| *c == NO_COLOR)),
        bold: a.on(l.bold).then_some(true),
        italic: a.on(l.italic).then_some(true),
        border,
        num_fmt: (!fmt.is_empty()).then(|| fmt.into()),
        more,
        ..old.clone()
    }
}

fn whole(a: &Answers, i: usize, name: &str, most: f64) -> Outcome<u32> {
    match a.number(i, name)? {
        Some(v) if v >= 0.0 && v <= most && v.fract() == 0.0 => Ok(v as u32),
        _ => Err(format!("{name}は 0〜{most} の整数で入れてください。")),
    }
}

type Make = Box<dyn Fn(&Answers, (u64, u32)) -> Outcome<Kind>>;

/// 種類ごとの欄を足し、入れた値から規則を作る関数を返す。
fn put_kind(f: &mut Form, k: &Kind, sys: DateSystem) -> Make {
    let text = |f: &Formula| match &*f.expr {
        yy_formula::Expr::Text(t) => t.to_string(),
        _ => limit_text(f),
    };
    match k {
        Kind::Cell(op, a, b) => {
            let at = OPS.iter().position(|o| o.0 == *op).unwrap_or(0);
            let op = f.choice("セルの値が:", &OPS.map(|o| o.1), at);
            let x = f.text("値:", &text(a));
            let y = f.text("もう 1 つの値:", &b.as_ref().map(text).unwrap_or_default());
            Box::new(move |a, _| {
                let op = OPS[a.pick(op)].0;
                let get = |i: usize| match a.text(i).trim() {
                    "" => Err("値を入れてください。".to_owned()),
                    t => value_formula(t, sys),
                };
                let two = matches!(op, Op::Between | Op::NotBetween);
                Ok(Kind::Cell(
                    op,
                    get(x)?,
                    if two { Some(get(y)?) } else { None },
                ))
            })
        }
        Kind::Formula(_, Some(l)) if l.period.is_some() => {
            let now = l.period.as_deref();
            let at = PERIODS.iter().position(|p| Some(p.0) == now).unwrap_or(0);
            let p = f.choice("日付が:", &PERIODS.map(|p| p.1), at);
            Box::new(move |a, (r, c)| {
                labeled(
                    Label {
                        kind: "timePeriod".into(),
                        operator: None,
                        text: None,
                        period: Some(PERIODS[a.pick(p)].0.into()),
                    },
                    &cell_name(r, c),
                )
            })
        }
        Kind::Formula(_, Some(l)) if LABELS.iter().any(|x| x.0 == &*l.kind) => {
            let at = LABELS.iter().position(|x| x.0 == &*l.kind).unwrap_or(0);
            let k = f.choice("セルが:", &LABELS.map(|l| l.2), at);
            let t = f.text("文字列:", l.text.as_deref().unwrap_or(""));
            Box::new(move |a, (r, c)| {
                let x = LABELS[a.pick(k)];
                let t = a.text(t);
                if x.1.is_some() && t.is_empty() {
                    return Err("文字列を入れてください。".into());
                }
                labeled(
                    Label {
                        kind: x.0.into(),
                        operator: x.1.map(Into::into),
                        text: x.1.map(|_| t.into()),
                        period: None,
                    },
                    &cell_name(r, c),
                )
            })
        }
        Kind::Formula(x, _) => {
            let t = f.text("式:", &x.text);
            f.note(
                "式は、範囲の左上のセルから見た形で書きます（例: =$B2>100）。",
                2,
            );
            Box::new(move |a, _| {
                let t = a.text(t).trim();
                if t.is_empty() {
                    return Err("式を入れてください。".into());
                }
                let t = if t.starts_with('=') {
                    t.to_owned()
                } else {
                    format!("={t}")
                };
                Ok(Kind::Formula(Formula::parse(&t)?, None))
            })
        }
        Kind::Top {
            rank,
            percent,
            bottom,
        } => {
            let way = f.choice("どちら:", &["上位", "下位"], usize::from(*bottom));
            let n = f.text("いくつ:", &rank.to_string());
            let p = f.check("全体に対する割合（%）", *percent);
            Box::new(move |a, _| {
                Ok(Kind::Top {
                    rank: whole(a, n, "数", 1000.0)?.max(1),
                    percent: a.on(p),
                    bottom: a.pick(way) == 1,
                })
            })
        }
        Kind::Average {
            below,
            equal,
            std_dev,
        } => {
            let way = f.choice("平均より:", &["上", "下"], usize::from(*below));
            let eq = f.check("平均と等しいものを含む", *equal);
            let sd = f.choice(
                "離れている幅:",
                &[
                    "平均そのもの",
                    "標準偏差 1 つ分",
                    "標準偏差 2 つ分",
                    "標準偏差 3 つ分",
                ],
                (*std_dev as usize).min(3),
            );
            Box::new(move |a, _| {
                Ok(Kind::Average {
                    below: a.pick(way) == 1,
                    equal: a.on(eq),
                    std_dev: a.pick(sd) as u32,
                })
            })
        }
        Kind::Duplicate | Kind::Unique => {
            let one = matches!(k, Kind::Unique);
            let k = f.choice("値が:", &["重複", "一意"], usize::from(one));
            Box::new(move |a, _| {
                Ok(if a.pick(k) == 1 {
                    Kind::Unique
                } else {
                    Kind::Duplicate
                })
            })
        }
        Kind::Scale(list) => {
            let three = list.len() > 2;
            let middle = (
                Limit::new(LimitKind::Percentile, Some(50.0)),
                0xFF_EB84 as Rgb,
            );
            let last = list.last().unwrap_or(&middle).clone();
            let mid = if three { list[1].clone() } else { middle };
            let first = list.first().unwrap_or(&mid).clone();
            let row = |f: &mut Form, n: &str, x: &(Limit, Rgb)| {
                (put_limit(f, n, &x.0), f.color("　色:", Some(x.1), None))
            };
            let a = row(f, "最小:", &first);
            let use_mid = f.check("中間点を使う", three);
            let b = row(f, "中間:", &mid);
            let c = row(f, "最大:", &last);
            Box::new(move |ans, _| {
                let get = |x: (LimitAt, usize)| {
                    Ok::<_, String>((
                        get_limit(ans, x.0, true, sys)?,
                        ans.color(x.1).unwrap_or(0xFF_FFFF),
                    ))
                };
                let mut v = vec![get(a)?];
                if ans.on(use_mid) {
                    v.push(get(b)?);
                }
                v.push(get(c)?);
                Ok(Kind::Scale(v))
            })
        }
        Kind::Bar(b) => {
            let old = (**b).clone();
            let lo = put_limit(f, "最小:", &b.min);
            let hi = put_limit(f, "最大:", &b.max);
            let color = f.color("バーの色:", Some(b.color), None);
            let grad = f.check("グラデーションにする", b.gradient);
            let edge = f.color("枠の色:", b.border, Some("枠なし"));
            let minus = f.color("負の値の色:", b.negative, Some("正の値と同じ"));
            let minus_edge = f.color("負の値の枠:", b.negative_border, Some("正の値と同じ"));
            let ways = [
                (Direction::Context, "自動"),
                (Direction::LeftToRight, "左から右"),
                (Direction::RightToLeft, "右から左"),
            ];
            let at = ways.iter().position(|w| w.0 == b.direction).unwrap_or(0);
            let way = f.choice("向き:", &ways.map(|w| w.1), at);
            let axes = [
                (Axis::Auto, "自動"),
                (Axis::Middle, "セルの中央"),
                (Axis::None, "なし"),
            ];
            let at = axes.iter().position(|w| w.0 == b.axis).unwrap_or(0);
            let axis = f.choice("軸の位置:", &axes.map(|w| w.1), at);
            let only = f.check("棒だけを出す（値を隠す）", !b.show_value);
            Box::new(move |a, _| {
                Ok(Kind::Bar(Box::new(yy_sheet::cond::Bar {
                    min: get_limit(a, lo, true, sys)?,
                    max: get_limit(a, hi, true, sys)?,
                    color: a.color(color).unwrap_or(old.color),
                    gradient: a.on(grad),
                    border: a.color(edge),
                    negative: a.color(minus),
                    negative_border: a.color(minus_edge),
                    direction: ways[a.pick(way)].0,
                    axis: axes[a.pick(axis)].0,
                    show_value: !a.on(only),
                    modern: true,
                    ..old.clone()
                })))
            })
        }
        Kind::Icons(i) => {
            let old = (**i).clone();
            let sets: Vec<Set> = Set::all().collect();
            let names: Vec<&str> = sets.iter().map(|s| s.label()).collect();
            let at = sets.iter().position(|s| *s == i.set).unwrap_or(0);
            let set = f.choice("アイコン:", &names, at);
            let rev = f.check("順序を逆にする", i.reverse);
            let only = f.check("アイコンだけを出す（値を隠す）", !i.show_value);
            f.note(
                "しきい値（小さいほうから 2 つ目以降。種類を変えて数が変わったら、等分に戻ります）",
                2,
            );
            let rows: Vec<(LimitAt, usize)> = i
                .limits
                .iter()
                .enumerate()
                .skip(1)
                .map(|(n, l)| {
                    let at = put_limit(f, &format!("{} つ目:", n + 1), l);
                    (at, f.check("　この値と等しいものを含む", l.or_equal))
                })
                .collect();
            Box::new(move |a, _| {
                let set = sets[a.pick(set)];
                let mut out = if set.count() == old.set.count() {
                    let mut limits = old.limits.clone();
                    for (n, (at, eq)) in rows.iter().enumerate() {
                        limits[n + 1] = get_limit(a, *at, a.on(*eq), sys)?;
                    }
                    Icons {
                        set,
                        limits,
                        custom: old.custom.clone().filter(|_| set == old.set),
                        ..old.clone()
                    }
                } else {
                    icons_of(set)
                };
                out.reverse = a.on(rev);
                out.show_value = !a.on(only);
                Ok(Kind::Icons(Box::new(out)))
            })
        }
    }
}

fn labeled(l: Label, cell: &str) -> Outcome<Kind> {
    let f = label_formula(&l, cell).ok_or("規則を作れませんでした。")?;
    Ok(Kind::Formula(Formula::parse(&format!("={f}"))?, Some(l)))
}

/// 規則を編集する画面。
fn edit_rule(frame: HWND, title: &str, r: &Rule, sys: DateSystem) -> Option<Rule> {
    let mut f = Form::new(title);
    let ranges = f.text("範囲:", &ranges_text(&r.ranges));
    let make = put_kind(&mut f, &r.kind, sys);
    let pictures = matches!(r.kind, Kind::Scale(_) | Kind::Bar(_) | Kind::Icons(_));
    let look = (!pictures).then(|| put_look(&mut f, &r.style));
    let stop = f.check("合ったら、後の規則を見ない", r.stop);
    let done = |a: &Answers| -> Outcome<Rule> {
        let ranges = parse_ranges(a.text(ranges))?;
        let top = ranges.iter().map(|r| r.top).min().unwrap_or(0);
        let left = ranges.iter().map(|r| r.left).min().unwrap_or(0);
        Ok(Rule {
            kind: make(a, (top, left))?,
            ranges,
            stop: a.on(stop),
            style: look
                .as_ref()
                .map_or(Style::default(), |l| get_look(a, l, &r.style)),
        })
    };
    let a = f.show(frame, &|a| done(a).map(|_| ()))?;
    done(&a).ok()
}

fn put(rules: Vec<Rule>) {
    with(|a| {
        let sheet = a.sheet;
        let _ = a.doc.edit(|b, _| {
            b.sheets[sheet].conds = Arc::new(rules);
            Ok(())
        });
        a.after_edit();
    });
}

/// 種類を選んで、新しい規則を作る。
fn new_rule() -> Option<Rule> {
    let (frame, ranges, sys) = with(|a| {
        a.end_edit(true);
        (a.frame, format::selection_rects(a), a.sys())
    })?;
    let ranges = match ranges {
        Ok(r) => r,
        Err(e) => {
            info_box(frame, &e);
            return None;
        }
    };
    let mut f = Form::new("新しい規則");
    let k = f.list("規則の種類:", &KINDS, 0, 11);
    f.ok("次へ");
    let a = f.show(frame, &|_| Ok(()))?;
    let n = a.pick(k);
    let r = Rule {
        ranges,
        stop: false,
        style: if n < 7 { red() } else { Style::default() },
        kind: fresh(n),
    };
    edit_rule(frame, &format!("新しい規則 - {}", KINDS[n]), &r, sys)
}

/// 規則の一覧。閉じるまで続けて編集できる。
fn manager() {
    let mut at = 0;
    loop {
        let Some((frame, rules, sys)) = with(|a| {
            a.end_edit(true);
            (a.frame, (*a.sheet().conds).clone(), a.sys())
        }) else {
            return;
        };
        let rows: Vec<String> = rules
            .iter()
            .enumerate()
            .map(|(i, r)| {
                format!(
                    "{}. {}　[{}]{}",
                    i + 1,
                    describe(&r.kind),
                    ranges_text(&r.ranges),
                    if r.stop {
                        "　（後を見ない）"
                    } else {
                        ""
                    }
                )
            })
            .collect();
        let mut f = Form::new("条件付き書式の規則の管理");
        f.note("上にある規則ほど優先します。", 1);
        let list = f.list("", &rows, at.min(rows.len().saturating_sub(1)), 14);
        let new = f.button("新しい規則");
        let edit = f.button("編集");
        let gone = f.button("削除");
        let up = f.button("上へ");
        let down = f.button("下へ");
        let copy = f.button("複製");
        f.only_close();
        let Some(a) = f.show(frame, &|_| Ok(())) else {
            return;
        };
        let Some(b) = a.button else { return };
        at = a.pick(list);
        let mut rules = rules;
        if b == new {
            let Some(r) = new_rule() else { continue };
            rules.insert(0, r);
            at = 0;
        } else if at >= rules.len() {
            continue;
        } else if b == edit {
            match edit_rule(
                frame,
                &format!("規則の編集 - {}", KINDS[kind_number(&rules[at].kind)]),
                &rules[at],
                sys,
            ) {
                Some(r) => rules[at] = r,
                None => continue,
            }
        } else if b == gone {
            rules.remove(at);
        } else if b == up && at > 0 {
            rules.swap(at, at - 1);
            at -= 1;
        } else if b == down && at + 1 < rules.len() {
            rules.swap(at, at + 1);
            at += 1;
        } else if b == copy {
            rules.insert(at + 1, rules[at].clone());
            at += 1;
        } else {
            continue;
        }
        put(rules);
    }
}

pub(super) fn command(id: u16) -> bool {
    match id {
        ID_RULES => manager(),
        ID_RULE_NEW => {
            if let Some(r) = new_rule() {
                let old = with(|a| (*a.sheet().conds).clone()).unwrap_or_default();
                put(std::iter::once(r).chain(old).collect());
            }
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_go_both_ways() {
        for t in ["A1", "A1:C3, E5", "B:C", "2:4"] {
            assert_eq!(ranges_text(&parse_ranges(t).unwrap()), t);
        }
        assert!(parse_ranges("").is_err() && parse_ranges("x y").is_err());
        assert!(parse_ranges("Sheet1!A1").is_err());
    }

    #[test]
    fn every_kind_has_a_name() {
        for (n, name) in KINDS.iter().enumerate() {
            assert_eq!(kind_number(&fresh(n)), n, "{name}");
            assert!(!describe(&fresh(n)).is_empty());
        }
    }
}

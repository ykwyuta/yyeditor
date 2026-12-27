//! 条件付き書式の操作（書式 > 条件付き書式）。
//!
//! よく使う規則をメニューから付ける（書式は Excel の既定と同じ「濃い赤の文字、明るい赤の背景」）。
//! ファイルから読んだ、ここで作れない規則もそのまま残る。

use yy_sheet::cond::icons::Set;
use yy_sheet::cond::{
    Axis, Bar, Direction, Icons, Kind, Label, Limit, LimitKind, Op, Rule, label_formula,
};
use yy_sheet::formula::Formula;
use yy_sheet::style::{Rgb, Style};

use super::*;

pub(super) const BASE: u16 = 420;
const ID_CLEAR: u16 = BASE + 40;
const ID_CLEAR_ALL: u16 = BASE + 41;
pub(super) const ID_LAST: u16 = ID_CLEAR_ALL;

const VALUE_RULES: [&str; 10] = [
    "指定の値より大きい...",
    "指定の値より小さい...",
    "指定の範囲内...",
    "指定の値に等しい...",
    "文字列を含む...",
    "重複する値",
    "空白のセル",
    "エラーのセル",
    "今日の日付",
    "数式で決める...",
];
const RANK_RULES: [&str; 6] = [
    "上位 10 項目",
    "上位 10%",
    "下位 10 項目",
    "下位 10%",
    "平均より上",
    "平均より下",
];
const RANK: u16 = BASE + 12;
const BAR: u16 = BASE + 20;
const SCALE: u16 = BASE + 26;
const ICON: u16 = BASE + 30;

const BARS: [(&str, Rgb); 6] = [
    ("青", 0x638EC6),
    ("緑", 0x63C384),
    ("赤", 0xFF555A),
    ("オレンジ", 0xFFB628),
    ("水色", 0x008AEF),
    ("紫", 0xD6007B),
];
/// 小さい値から
const SCALES: [(&str, &[Rgb]); 4] = [
    ("緑・黄・赤", &[0xF8696B, 0xFFEB84, 0x63BE7B]),
    ("赤・黄・緑", &[0x63BE7B, 0xFFEB84, 0xF8696B]),
    ("赤・白", &[0xFFFFFF, 0xF8696B]),
    ("緑・白", &[0xFFFFFF, 0x63BE7B]),
];
const ICONS: [&str; 6] = [
    "3Arrows",
    "3TrafficLights1",
    "3Symbols",
    "3Flags",
    "4Rating",
    "5Arrows",
];

/// 「条件付き書式」のメニュー。
pub(super) fn menu() -> Result<HMENU> {
    unsafe {
        let top = CreatePopupMenu()?;
        let add = |m: HMENU, id: u16, text: &str| {
            let _ = AppendMenuW(m, MF_STRING, id as usize, &HSTRING::from(text));
        };
        let sub = |text: &str, items: Vec<(u16, &str)>| -> Result<()> {
            let m = CreatePopupMenu()?;
            for (id, t) in items {
                add(m, id, t);
            }
            AppendMenuW(top, MF_POPUP, m.0 as usize, &HSTRING::from(text))
        };
        fn from<'a>(base: u16, l: impl Iterator<Item = &'a str>) -> Vec<(u16, &'a str)> {
            l.enumerate().map(|(i, t)| (base + i as u16, t)).collect()
        }
        sub("セルの強調表示(&H)", from(BASE, VALUE_RULES.into_iter()))?;
        sub("上位・下位(&T)", from(RANK, RANK_RULES.into_iter()))?;
        sub("データバー(&D)", from(BAR, BARS.iter().map(|b| b.0)))?;
        sub(
            "カラースケール(&S)",
            from(SCALE, SCALES.iter().map(|b| b.0)),
        )?;
        let icons = ICONS
            .iter()
            .filter_map(|n| Set::from_name(n))
            .map(Set::label);
        sub("アイコンセット(&I)", from(ICON, icons))?;
        let _ = AppendMenuW(top, MF_SEPARATOR, 0, None);
        add(top, ruleui::ID_RULE_NEW, "新しい規則(&N)...");
        add(top, ruleui::ID_RULES, "規則の管理・編集(&R)...");
        let _ = AppendMenuW(top, MF_SEPARATOR, 0, None);
        add(top, ID_CLEAR, "選択範囲の規則を消す(&C)");
        add(top, ID_CLEAR_ALL, "シートの規則をすべて消す(&A)");
        Ok(top)
    }
}

/// Excel の既定の書式（濃い赤の文字、明るい赤の背景）。
pub(super) fn red() -> Style {
    Style {
        fill: Some(0xFFC7CE),
        color: Some(0x9C0006),
        ..Style::default()
    }
}

pub(super) fn command(id: u16) -> bool {
    if !(BASE..=ID_LAST).contains(&id) {
        return false;
    }
    match id {
        ID_CLEAR => clear(false),
        ID_CLEAR_ALL => clear(true),
        _ => match kind(id) {
            Some(Ok(k)) => add_rule(k),
            Some(Err(e)) => {
                if let Some(f) = with(|a| a.frame) {
                    error_box(f, &e);
                }
            }
            None => {}
        },
    }
    true
}

/// 尋ねた値の式。数値・日付でなければ文字列とみなす。
pub(super) fn value_formula(text: &str, sys: DateSystem) -> std::result::Result<Formula, String> {
    if is_formula(text) {
        return Formula::parse(text);
    }
    Ok(Formula::from_expr(match parse_entry(text, sys) {
        Value::Number(n) if n < 0.0 => yy_formula::Expr::Neg(Box::new(yy_formula::Expr::Num(-n))),
        Value::Number(n) => yy_formula::Expr::Num(n),
        _ => {
            return Formula::parse(&format!("=\"{}\"", text.replace('"', "\"\"")));
        }
    }))
}

/// メニューの項目の規則（取り消したら `None`）。
fn kind(id: u16) -> Option<std::result::Result<Kind, String>> {
    let (frame, sys, origin) = with(|a| {
        let r = a.selection();
        (a.frame, a.sys(), (a.sheet().source_row(r.0), r.1))
    })?;
    let ask = |prompt: &str| {
        crate::goto::prompt_text(frame, "条件付き書式", prompt, "")
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
    };
    let cell = format!("{}{}", yy_sheet::col_name(origin.1), origin.0 + 1);
    let one = |op, prompt| {
        let t = ask(prompt)?;
        Some(value_formula(&t, sys).map(|f| Kind::Cell(op, f, None)))
    };
    let label = |kind: &str, operator: Option<&str>, text: Option<&str>, period: Option<&str>| {
        let l = Label {
            kind: kind.into(),
            operator: operator.map(Into::into),
            text: text.map(Into::into),
            period: period.map(Into::into),
        };
        let f = label_formula(&l, &cell).ok_or("規則を作れませんでした")?;
        Ok(Kind::Formula(Formula::parse(&format!("={f}"))?, Some(l)))
    };
    let average = |below| Kind::Average {
        below,
        equal: false,
        std_dev: 0,
    };
    let top = |percent, bottom| Kind::Top {
        rank: 10,
        percent,
        bottom,
    };
    Some(match id {
        _ if id == BASE => one(Op::Greater, "この値より大きいセルに色を付けます:")?,
        _ if id == BASE + 1 => one(Op::Less, "この値より小さいセルに色を付けます:")?,
        _ if id == BASE + 2 => {
            let a = ask("範囲の小さいほうの値:")?;
            let b = ask("範囲の大きいほうの値:")?;
            value_formula(&a, sys)
                .and_then(|a| Ok(Kind::Cell(Op::Between, a, Some(value_formula(&b, sys)?))))
        }
        _ if id == BASE + 3 => one(Op::Equal, "この値に等しいセルに色を付けます:")?,
        _ if id == BASE + 4 => {
            let t = ask("この文字列を含むセルに色を付けます:")?;
            label("containsText", Some("containsText"), Some(&t), None)
        }
        _ if id == BASE + 5 => Ok(Kind::Duplicate),
        _ if id == BASE + 6 => label("containsBlanks", None, None, None),
        _ if id == BASE + 7 => label("containsErrors", None, None, None),
        _ if id == BASE + 8 => label("timePeriod", None, None, Some("today")),
        _ if id == BASE + 9 => {
            let t = ask(&format!(
                "式が TRUE のセルに色を付けます（{cell} から見た式。例: ={cell}>10）:"
            ))?;
            let t = if t.starts_with('=') {
                t
            } else {
                format!("={t}")
            };
            Formula::parse(&t).map(|f| Kind::Formula(f, None))
        }
        _ if id == RANK => Ok(top(false, false)),
        _ if id == RANK + 1 => Ok(top(true, false)),
        _ if id == RANK + 2 => Ok(top(false, true)),
        _ if id == RANK + 3 => Ok(top(true, true)),
        _ if id == RANK + 4 => Ok(average(false)),
        _ if id == RANK + 5 => Ok(average(true)),
        BAR..SCALE => Ok(Kind::Bar(Box::new(bar(BARS.get((id - BAR) as usize)?.1)))),
        SCALE..ICON => {
            let colors = SCALES.get((id - SCALE) as usize)?.1;
            let last = colors.len() - 1;
            Ok(Kind::Scale(
                colors
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let l = match i {
                            0 => Limit::new(LimitKind::Min, None),
                            i if i == last => Limit::new(LimitKind::Max, None),
                            _ => Limit::new(LimitKind::Percentile, Some(50.0)),
                        };
                        (l, *c)
                    })
                    .collect(),
            ))
        }
        _ => {
            let set = Set::from_name(ICONS.get((id.checked_sub(ICON)?) as usize)?)?;
            let n = set.count();
            let step = |i: u8| (f64::from(i) * 100.0 / f64::from(n)).round();
            Ok(Kind::Icons(Box::new(Icons {
                set,
                limits: (0..n)
                    .map(|i| Limit::new(LimitKind::Percent, Some(step(i))))
                    .collect(),
                reverse: false,
                show_value: true,
                custom: None,
            })))
        }
    })
}

/// Excel の既定のデータバー（グラデーションと枠）。
pub(super) fn bar(color: Rgb) -> Bar {
    Bar {
        min: Limit::new(LimitKind::AutoMin, None),
        max: Limit::new(LimitKind::AutoMax, None),
        color,
        show_value: true,
        length: (0, 100),
        gradient: true,
        border: Some(color),
        negative: Some(0xFF0000),
        negative_border: Some(0xFF0000),
        axis: Axis::Auto,
        axis_color: 0,
        direction: Direction::Context,
        modern: true,
    }
}

/// 選択範囲に規則を付ける（新しいものほど優先）。
fn add_rule(kind: Kind) {
    with(|a| {
        a.end_edit(true);
        let ranges = match format::selection_rects(a) {
            Ok(r) => r,
            Err(e) => return info_box(a.frame, &e),
        };
        let style = match kind {
            Kind::Scale(_) | Kind::Bar(_) | Kind::Icons(_) => Style::default(),
            _ => red(),
        };
        let sheet = a.sheet;
        let _ = a.doc.edit(|b, _| {
            let rule = Rule {
                ranges,
                stop: false,
                style,
                kind,
            };
            Arc::make_mut(&mut b.sheets[sheet].conds).insert(0, rule);
            Ok(())
        });
        a.after_edit();
    });
}

/// 規則を消す（`all` ならシート全体）。
fn clear(all: bool) {
    with(|a| {
        a.end_edit(true);
        if a.sheet().conds.is_empty() {
            return;
        }
        let cut = match format::selection_rects(a) {
            Ok(r) => r,
            Err(e) => return info_box(a.frame, &e),
        };
        let sheet = a.sheet;
        let _ = a.doc.edit(|b, _| {
            let list = Arc::make_mut(&mut b.sheets[sheet].conds);
            if all {
                list.clear();
            } else {
                list.retain_mut(|r| cut.iter().all(|c| r.cut(c)));
            }
            Ok(())
        });
        a.after_edit();
    });
}

//! スパークラインの挿入・編集・削除。

use yy_sheet::extra::{SPARK_MARKS, SparkKind, SparkLimit, Sparks};
use yy_sheet::formula::Formula;
use yy_sheet::spark;
use yy_sheet::style::Rect;

use super::form::Form;
use super::ruleui::{parse_ranges, ranges_text};
use super::*;

pub(super) const ID_SPARK: u16 = 790;
pub(super) const ID_SPARK_EDIT: u16 = 791;
pub(super) const ID_SPARK_CLEAR: u16 = 792;
pub(super) const ID_SPARK_CLEAR_GROUP: u16 = 793;

pub(super) const MENU: [(u16, &str); 5] = [
    (ID_SPARK, "スパークラインを挿入(&S)..."),
    (ID_SPARK_EDIT, "種類・色・軸の編集(&E)..."),
    (0, ""),
    (ID_SPARK_CLEAR, "選んだセルのスパークラインを消す(&D)"),
    (ID_SPARK_CLEAR_GROUP, "グループごと消す(&G)"),
];

type Outcome<T> = std::result::Result<T, String>;

const KINDS: [(SparkKind, &str); 3] = [
    (SparkKind::Line, "折れ線"),
    (SparkKind::Column, "縦棒"),
    (SparkKind::WinLoss, "勝敗"),
];
const EMPTIES: [(&str, &str); 3] = [
    ("gap", "空ける"),
    ("zero", "0 とする"),
    ("span", "線でつなぐ"),
];
const LIMITS: [&str; 3] = ["自動（1 つずつ）", "グループで同じ", "値を決める"];

/// 位置をデータの範囲（ほかのシートでもよい）にする。
fn parse_data(a: &App, text: &str) -> Outcome<(usize, Rect)> {
    let t = text.trim().trim_start_matches('=');
    let wrong = || format!("「{text}」は範囲ではありません。B2:F9 のように書きます。");
    let f = Formula::parse(t).map_err(|_| wrong())?;
    let (si, r) = spark::area_of(&a.doc.book, a.sheet, &f).ok_or_else(wrong)?;
    if r.r1 - r.r0 > 1_048_575 || r.c1 - r.c0 > 16_383 {
        return Err("行全体・列全体ではなく、データのある範囲を書いてください。".into());
    }
    Ok((si, Rect::new(r.r0, r.c0, r.r1, r.c1)))
}

fn reference(sheet: &Arc<str>, r: &Rect) -> Formula {
    let single = (r.top, r.left) == (r.bottom, r.right);
    Formula::reference(
        sheet,
        yy_formula::Area {
            r0: r.top,
            c0: r.left,
            r1: r.bottom,
            c1: r.right,
            abs: [false; 4],
            kind: if single {
                yy_formula::AreaKind::Cell
            } else {
                yy_formula::AreaKind::Range
            },
        },
    )
}

/// 見た目を尋ねる欄を足し、答えを当てる関数を返す。
fn look_fields(
    f: &mut Form,
    g: &Sparks,
) -> impl Fn(&super::form::Answers, &mut Sparks) -> Outcome<()> + use<> {
    let kinds = KINDS.map(|k| k.1);
    let at = KINDS.iter().position(|k| k.0 == g.kind).unwrap_or(0);
    let kind = f.choice("種類", &kinds, at);
    let color = f.color("色", Some(g.color), None);
    let weight = f.text("線の太さ（ポイント）", &format!("{}", g.weight));
    let marks = SPARK_MARKS.map(|m| m.2);
    let marks: Vec<(usize, usize)> = marks
        .iter()
        .zip(&g.marks)
        .map(|(name, m)| {
            (
                f.check(&format!("{name}に色を付ける"), m.0),
                f.color("　その色", Some(m.1), None),
            )
        })
        .collect();
    let axis = f.color("横軸（0 の線）", g.axis, Some("なし"));
    let limit = |l: SparkLimit| match l {
        SparkLimit::Each => (0, String::new()),
        SparkLimit::Group => (1, String::new()),
        SparkLimit::Value(v) => (2, v.to_string()),
    };
    let ask = |f: &mut Form, name: &str, l| {
        let (k, v) = limit(l);
        (
            f.choice(&format!("縦軸の{name}"), &LIMITS, k),
            f.text(&format!("　{name}の値"), &v),
        )
    };
    let low = ask(f, "最小", g.min);
    let high = ask(f, "最大", g.max);
    let names = EMPTIES.map(|e| e.1);
    let e = EMPTIES.iter().position(|e| e.0 == g.empty).unwrap_or(1);
    let empty = f.choice("空のセル", &names, e);
    let hidden = f.check("非表示の行・列のデータも描く", g.hidden);
    let rtl = f.check("右から左へ描く", g.rtl);
    move |a, g| {
        g.kind = KINDS[a.pick(kind)].0;
        g.color = a.color(color).unwrap_or(g.color);
        g.weight = match a.number(weight, "線の太さ")? {
            Some(w) if (0.0..=1584.0).contains(&w) => w as f32,
            _ => return Err("線の太さは 0〜1584 で入れてください。".into()),
        };
        for (m, (on, c)) in g.marks.iter_mut().zip(&marks) {
            *m = (a.on(*on), a.color(*c).unwrap_or(m.1));
        }
        g.axis = a.color(axis);
        let limit = |(k, v): (usize, usize), name: &str| -> Outcome<SparkLimit> {
            Ok(match a.pick(k) {
                0 => SparkLimit::Each,
                1 => SparkLimit::Group,
                _ => SparkLimit::Value(
                    a.number(v, name)?
                        .ok_or_else(|| format!("{name}を入れてください。"))?,
                ),
            })
        };
        g.min = limit(low, "最小の値")?;
        g.max = limit(high, "最大の値")?;
        if let (SparkLimit::Value(a), SparkLimit::Value(b)) = (g.min, g.max)
            && a >= b
        {
            return Err("最大の値は、最小の値より大きくしてください。".into());
        }
        g.empty = EMPTIES[a.pick(empty)].0.into();
        g.hidden = a.on(hidden);
        g.rtl = a.on(rtl);
        Ok(())
    }
}

fn insert() {
    // 選んだ範囲をデータとし、その右の列を置く場所の候補にする
    let Some(Some((frame, data, place))) = with(|a| {
        if a.denied("objects") || a.sheet().view.rows.is_some() {
            info_box(
                a.frame,
                "シートの保護中や、絞り込み・並べ替えの表示中は使えません。",
            );
            return None;
        }
        let (t, l, b, r) = a.selection();
        let (mut data, mut place) = (String::new(), ranges_text(&[Rect::new(t, l, b, r)]));
        if !a.one_cell() && r + 1 < 16_384 && b < 1_048_576 {
            data = place;
            place = ranges_text(&[Rect::new(t, r + 1, b, r + 1)]);
        }
        Some((a.frame, data, place))
    }) else {
        return;
    };
    let mut f = Form::new("スパークラインの挿入");
    let d = f.text("データの範囲", &data);
    let p = f.text("置く場所（1 行か 1 列）", &place);
    let set = look_fields(&mut f, &Sparks::default());
    if data.is_empty() {
        f.focus(d);
    }
    let made = std::cell::Cell::new(None);
    let done = f.show(frame, &mut |a| {
        let mut g = Sparks::default();
        set(a, &mut g)?;
        let at = match parse_ranges(a.text(p))?[..] {
            [one] => one,
            _ => return Err("置く場所は 1 つの範囲にしてください。".into()),
        };
        let (name, data) = with(|app| {
            let (si, r) = parse_data(app, a.text(d))?;
            let name: Arc<str> = app.doc.book.sheets[si].name.clone();
            Outcome::Ok((name, r))
        })
        .unwrap_or_else(|| Err("今は使えません。".into()))?;
        g.list = spark::split(data, at)?
            .into_iter()
            .map(|(r, cell)| (Some(reference(&name, &r)), cell))
            .collect();
        made.set(Some((g, at)));
        Ok(())
    });
    if done.is_none() {
        return;
    }
    if let Some((g, at)) = made.take() {
        with(|a| {
            a.extra_edit(|x| {
                spark::remove(&mut x.sparks, at, false);
                x.sparks.push(g);
            })
        });
    }
}

fn edit() {
    let Some(Some((frame, i, g))) = with(|a| {
        let at = a.cur_source();
        let i = a
            .sheet()
            .extra
            .sparks
            .iter()
            .position(|g| g.list.iter().any(|x| x.1 == at));
        if i.is_none() {
            info_box(a.frame, "スパークラインのあるセルを選んでください。");
        }
        let i = i.filter(|_| !a.denied("objects"))?;
        Some((a.frame, i, a.sheet().extra.sparks[i].clone()))
    }) else {
        return;
    };
    let mut f = Form::new("スパークラインの編集");
    f.note("同じグループのスパークラインを、まとめて変えます。", 1);
    let set = look_fields(&mut f, &g);
    let new = std::cell::RefCell::new(g.clone());
    if f.show(frame, &mut |a| set(a, &mut new.borrow_mut()))
        .is_some()
    {
        with(|a| {
            a.extra_edit(|x| {
                if let Some(g) = x.sparks.get_mut(i) {
                    *g = new.into_inner();
                }
            })
        });
    }
}

fn clear(whole: bool) {
    with(|a| {
        let (t, l, b, r) = a.selection();
        let at = Rect::new(t, l, b, r);
        let hit = |g: &Sparks| g.list.iter().any(|x| at.contains(x.1.0, x.1.1));
        if a.denied("objects") {
            return;
        }
        if !a.sheet().extra.sparks.iter().any(hit) {
            info_box(a.frame, "選んだ範囲にスパークラインはありません。");
            return;
        }
        a.extra_edit(|x| {
            spark::remove(&mut x.sparks, at, whole);
        });
    });
}

pub(super) fn command(id: u16) -> bool {
    match id {
        ID_SPARK => insert(),
        ID_SPARK_EDIT => edit(),
        ID_SPARK_CLEAR => clear(false),
        ID_SPARK_CLEAR_GROUP => clear(true),
        _ => return false,
    }
    true
}

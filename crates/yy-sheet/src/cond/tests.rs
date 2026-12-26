use super::*;
use crate::formula::Formula;
use crate::xlsx::cond::{from_text, to_text};
use crate::{Context, Document, Value, Workbook};

const RED: Rgb = 0xFF0000;

fn red() -> Style {
    Style {
        fill: Some(RED),
        ..Style::default()
    }
}

fn formula(s: &str) -> Formula {
    Formula::parse(&format!("={s}")).unwrap()
}

/// 1 列目に値を縦に置いたブック。
fn book(ctx: &Context, values: &[Value]) -> Workbook {
    let mut b = Workbook::default();
    for (r, v) in values.iter().enumerate() {
        b.sheets[0].set(ctx, r as u64, 0, v.clone()).unwrap();
    }
    b
}

fn rule(kind: Kind, rows: u64) -> Rule {
    Rule {
        ranges: vec![Rect::new(0, 0, rows - 1, 0)],
        stop: false,
        style: red(),
        kind,
    }
}

fn eval(ctx: &Context, b: &Workbook, rows: u64) -> Vec<Arc<Out>> {
    let area = Rect::new(0, 0, rows - 1, 0);
    let mut v = View::new(b, 0);
    let (list, _) = v.missing(&area);
    let s = v.read(ctx, &list);
    v.put(s);
    v.fill(ctx, &area, (0..rows).map(|r| (r, 0)));
    (0..rows).map(|r| v.get(r, 0).unwrap().clone()).collect()
}

/// 規則が当たる行。
fn hits(values: &[Value], kind: Kind) -> Vec<u64> {
    let ctx = Context::for_tests();
    let mut b = book(&ctx, values);
    let n = values.len() as u64;
    b.sheets[0].conds = Arc::new(vec![rule(kind, n)]);
    let out = eval(&ctx, &b, n);
    (0..n)
        .filter(|r| out[*r as usize].style.fill == Some(RED))
        .collect()
}

fn nums(v: &[f64]) -> Vec<Value> {
    v.iter().map(|n| Value::Number(*n)).collect()
}

#[test]
fn compares_values_like_formulas() {
    let v = [
        Value::Number(1.0),
        Value::Number(5.0),
        Value::Empty,
        Value::text("a"),
        Value::Error(crate::CellError::Div0),
        Value::Bool(true),
    ];
    let f = |n: &str| formula(n);
    // 空のセルは 0。文字列・真偽値は数値より大きい。エラーは当たらない
    assert_eq!(hits(&v, Kind::Cell(Op::Less, f("3"), None)), [0, 2]);
    assert_eq!(hits(&v, Kind::Cell(Op::Greater, f("3"), None)), [1, 3, 5]);
    // 大小が逆でも間とみなす
    let between = Kind::Cell(Op::Between, f("5"), Some(f("1")));
    assert_eq!(hits(&v, between), [0, 1]);
    assert_eq!(hits(&v, Kind::Cell(Op::Equal, f("\"A\""), None)), [3]);
    // 相対参照は、左上のセルから見たもの
    let n = nums(&[1.0, 3.0, 2.0, 4.0]);
    let up = Kind::Formula(f("A2>A1"), None);
    assert_eq!(hits(&n, up), [0, 2]);
}

#[test]
fn ranks_and_averages() {
    let v = nums(&[1.0, 2.0, 3.0, 4.0, 4.0, 10.0]);
    let top = |rank, percent, bottom| Kind::Top {
        rank,
        percent,
        bottom,
    };
    // 同じ値はすべて含む
    assert_eq!(hits(&v, top(2, false, false)), [3, 4, 5]);
    assert_eq!(hits(&v, top(1, false, true)), [0]);
    // % は切り捨て（少なくとも 1 つ）
    assert_eq!(hits(&v, top(10, true, false)), [5]);
    let average = |below, std_dev| Kind::Average {
        below,
        equal: false,
        std_dev,
    };
    assert_eq!(hits(&v, average(false, 0)), [5]);
    assert_eq!(hits(&v, average(true, 0)), [0, 1, 2]);
    assert_eq!(hits(&v, average(false, 2)), [5]);
    // 標準偏差は境目を含み、エラーがあると当たらない
    let mut v = nums(&[0.0, 0.0, 10.0, 10.0]);
    assert_eq!(hits(&v, average(false, 1)), [2, 3]);
    v.push(Value::Error(crate::CellError::Div0));
    assert_eq!(hits(&v, average(false, 1)), [0u64; 0]);
}

#[test]
fn finds_duplicates() {
    let v = [
        Value::text("abc"),
        Value::text("ABC"),
        Value::Number(5.0),
        Value::text("5"),
        Value::Empty,
        Value::Empty,
        Value::Number(7.0),
    ];
    assert_eq!(hits(&v, Kind::Duplicate), [0, 1, 2, 3]);
    assert_eq!(hits(&v, Kind::Unique), [6]);
}

#[test]
fn scales_bars_and_icons() {
    let ctx = Context::for_tests();
    let mut b = book(&ctx, &nums(&[0.0, 50.0, 100.0]));
    let min = || Limit::new(LimitKind::Min, None);
    let max = || Limit::new(LimitKind::Max, None);
    let bar = Bar {
        min: min(),
        max: max(),
        color: 0x638EC6,
        show_value: false,
        length: (0, 100),
        gradient: true,
        border: None,
        negative: Some(RED),
        negative_border: None,
        axis: Axis::Auto,
        axis_color: 0,
        direction: Direction::Context,
        modern: true,
    };
    let percent = |v| Limit::new(LimitKind::Percent, Some(v));
    let icons = Icons {
        set: icons::Set::ARROWS,
        limits: vec![percent(0.0), percent(33.0), percent(67.0)],
        reverse: false,
        show_value: true,
        custom: None,
    };
    b.sheets[0].conds = Arc::new(vec![
        rule(Kind::Scale(vec![(min(), 0), (max(), 0xFFFFFF)]), 3),
        rule(Kind::Bar(Box::new(bar.clone())), 3),
        rule(Kind::Icons(Box::new(icons)), 3),
    ]);
    let out = eval(&ctx, &b, 3);
    let fills: Vec<_> = out.iter().map(|o| o.style.fill).collect();
    assert_eq!(fills, [Some(0), Some(0x808080), Some(0xFFFFFF)]);
    let ends: Vec<f32> = out.iter().map(|o| o.bar.unwrap().to).collect();
    assert_eq!(ends, [0.0, 0.5, 1.0]);
    assert!(out[0].hide_value);
    let n: Vec<u8> = out.iter().map(|o| o.icon.unwrap().1).collect();
    assert_eq!(n, [0, 1, 2]);
    // 負の値があると、途中に軸が付く
    let mut b = book(&ctx, &nums(&[-50.0, 0.0, 150.0]));
    b.sheets[0].conds = Arc::new(vec![rule(Kind::Bar(Box::new(bar)), 3)]);
    let out = eval(&ctx, &b, 3);
    let first = out[0].bar.unwrap();
    assert_eq!((first.from, first.to, first.color), (0.0, 0.25, RED));
    assert!(first.from_right);
    let last = out[2].bar.unwrap();
    assert_eq!((last.from, last.to), (0.25, 1.0));
    assert_eq!(last.axis, Some((0.25, 0)));
}

#[test]
fn earlier_rules_win_and_can_stop() {
    let ctx = Context::for_tests();
    let mut b = book(&ctx, &nums(&[1.0]));
    let always = || Kind::Formula(formula("TRUE"), None);
    let mut first = rule(always(), 1);
    let mut second = rule(always(), 1);
    second.style = Style {
        fill: Some(1),
        bold: Some(true),
        ..Style::default()
    };
    b.sheets[0].conds = Arc::new(vec![first.clone(), second.clone()]);
    let s = &eval(&ctx, &b, 1)[0].style;
    assert_eq!((s.fill, s.bold), (Some(RED), Some(true)));
    first.stop = true;
    b.sheets[0].conds = Arc::new(vec![first, second]);
    let s = &eval(&ctx, &b, 1)[0].style;
    assert_eq!((s.fill, s.bold), (Some(RED), None));
}

#[test]
fn follows_rows_and_columns() {
    let ctx = Context::for_tests();
    let mut d = Document::with_book(ctx.clone(), book(&ctx, &nums(&[1.0, 2.0, 3.0, 4.0])));
    let r = Rule {
        ranges: vec![Rect::new(1, 0, 3, 0)],
        ..rule(Kind::Formula(formula("A2>=$A$4"), None), 1)
    };
    Arc::make_mut(&mut d.book.sheets[0].conds).push(r);
    let text = |d: &Document| match &d.book.sheets[0].conds[0].kind {
        Kind::Formula(f, _) => f.text.to_string(),
        _ => panic!(),
    };
    let edit = |d: &mut Document, e| d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, e)).unwrap();
    edit(&mut d, Edit::InsertRows(0, 2));
    assert_eq!(d.book.sheets[0].conds[0].ranges, [Rect::new(3, 0, 5, 0)]);
    assert_eq!(text(&d), "=A4>=$A$6");
    // 左上の行を消すと、基準は次の行に移る
    edit(&mut d, Edit::DeleteRows(3, 1));
    assert_eq!(d.book.sheets[0].conds[0].ranges, [Rect::new(3, 0, 4, 0)]);
    assert_eq!(text(&d), "=A4>=$A$5");
    edit(&mut d, Edit::DeleteCols(0, 1));
    assert!(d.book.sheets[0].conds.is_empty());
}

#[test]
fn cuts_a_range_out() {
    let mut r = rule(Kind::Formula(formula("A1>1"), None), 10);
    r.ranges = vec![Rect::new(0, 0, 9, 3)];
    assert!(r.cut(&Rect::new(0, 0, 4, 9)));
    assert_eq!(r.ranges, [Rect::new(5, 0, 9, 3)]);
    let Kind::Formula(f, _) = &r.kind else {
        panic!()
    };
    assert_eq!(&*f.text, "=A6>1");
    assert!(!r.cut(&Rect::new(0, 0, 90, 9)));
}

#[test]
fn relative_references_wrap_around_the_sheet() {
    let f = shift_wrapped(&formula("A1").expr, -1, -1);
    assert_eq!(yy_formula::formula_text(&f), "=XFD1048576");
    let f = shift_wrapped(&f, 1, 1);
    assert_eq!(yy_formula::formula_text(&f), "=A1");
}

#[test]
fn text_form_keeps_every_kind() {
    let label = Label {
        kind: "containsText".into(),
        operator: Some("containsText".into()),
        text: Some("a<b".into()),
        period: None,
    };
    let limit = |k, v| Limit::new(k, v);
    let kinds = vec![
        Kind::Cell(Op::Between, formula("1"), Some(formula("Sheet2!B2"))),
        Kind::Formula(formula("A1>1"), None),
        Kind::Formula(
            formula(&label_formula(&label, "A1").unwrap()),
            Some(label.clone()),
        ),
        Kind::Top {
            rank: 3,
            percent: true,
            bottom: true,
        },
        Kind::Average {
            below: true,
            equal: true,
            std_dev: 2,
        },
        Kind::Duplicate,
        Kind::Unique,
        Kind::Scale(vec![
            (limit(LimitKind::Min, None), 1),
            (limit(LimitKind::Percentile, Some(50.0)), 2),
            (limit(LimitKind::Max, None), 3),
        ]),
        Kind::Bar(Box::new(Bar {
            min: limit(LimitKind::AutoMin, None),
            max: limit(LimitKind::Num, Some(9.0)),
            color: 0x123456,
            show_value: false,
            length: (5, 95),
            gradient: false,
            border: Some(1),
            negative: Some(2),
            negative_border: Some(3),
            axis: Axis::Middle,
            axis_color: 4,
            direction: Direction::RightToLeft,
            modern: true,
        })),
        Kind::Icons(Box::new(Icons {
            set: icons::Set::ARROWS,
            limits: vec![
                limit(LimitKind::Percent, Some(0.0)),
                limit(LimitKind::Num, Some(3.0)),
                Limit {
                    or_equal: false,
                    ..limit(LimitKind::Num, Some(7.0))
                },
            ],
            reverse: true,
            show_value: false,
            custom: Some(vec![None, Some((icons::Set::LIGHTS, 1)), None]),
        })),
    ];
    let rules: Vec<Rule> = kinds
        .into_iter()
        .map(|k| {
            let plain = matches!(k, Kind::Scale(_) | Kind::Bar(_) | Kind::Icons(_));
            Rule {
                ranges: vec![Rect::new(0, 0, u64::MAX, 0), Rect::new(2, 2, 3, 4)],
                stop: !plain,
                style: if plain { Style::default() } else { red() },
                kind: k,
            }
        })
        .collect();
    let again = from_text(&to_text(&rules)).unwrap();
    assert_eq!(format!("{again:#?}"), format!("{rules:#?}"));
    assert!(from_text("<conds><conditionalFormatting>").is_err());
}

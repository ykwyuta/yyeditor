use super::*;
use crate::xlsx;

/// Excel が作ったブック（`YY_PIVOTS` に `;` で並べる）を計算し直し、Excel が書いたセルと比べる。
#[test]
fn same_as_excel() {
    let Ok(list) = std::env::var("YY_PIVOTS") else {
        return;
    };
    let mut bad = 0;
    for path in list.split(';') {
        let ctx = Context::new(1 << 30, std::env::temp_dir());
        let book = xlsx::open(&ctx, std::path::Path::new(path), &mut |_, _| true)
            .unwrap()
            .book;
        for (i, s) in book.sheets.iter().enumerate() {
            for (k, p) in s.extra.pivots.iter().enumerate() {
                let old = p.table().unwrap();
                let mut now = book.clone();
                let head = format!("{path} {} {}", s.name, p.name);
                if let Err(e) = refresh(&mut now, &ctx, p.cache, false) {
                    println!("{head}: {e}");
                    bad += 1;
                    continue;
                }
                let t = now.sheets[i].extra.pivots[k].table().unwrap();
                let mut diff = Vec::new();
                if (t.area, t.head, t.labels) != (old.area, old.head, old.labels) {
                    diff.push(format!(
                        "範囲 {:?} {} {} → {:?} {} {}",
                        old.area, old.head, old.labels, t.area, t.head, t.labels
                    ));
                }
                for (n, a, b) in [
                    ("行", &old.row_lines, &t.row_lines),
                    ("列", &old.col_lines, &t.col_lines),
                ] {
                    if let Some(j) = (0..a.len().max(b.len())).find(|&j| a.get(j) != b.get(j)) {
                        diff.push(format!("{n} {j}: {:?} → {:?}", a.get(j), b.get(j)));
                    }
                }
                let w = old.whole();
                let n = &now.sheets[i];
                for r in w.top..=w.bottom.max(t.area.bottom) {
                    for c in w.left..=w.right.max(t.area.right) {
                        let (a, b) = (s.get(&ctx, r, c).unwrap(), n.get(&ctx, r, c).unwrap());
                        let same = match (&a, &b) {
                            (Value::Number(x), Value::Number(y)) => {
                                (x - y).abs() <= 1e-9 * x.abs().max(1.0)
                            }
                            _ => a == b,
                        };
                        let (x, y) = (s.styles.at(r, c), n.styles.at(r, c));
                        let look = |s: &Style| (s.num_fmt.clone(), s.align, s.more.indent);
                        let cell = format!("{}{}", yy_formula::col_name(c), r + 1);
                        if !same {
                            diff.push(format!("{cell}: {a:?} → {b:?}"));
                        } else if look(&x) != look(&y) {
                            diff.push(format!("{cell}: {:?} → {:?}", look(&x), look(&y)));
                        }
                    }
                }
                if !diff.is_empty() {
                    bad += 1;
                    println!("{head}: {} 件", diff.len());
                    diff.iter().take(5).for_each(|d| println!("   {d}"));
                }
            }
        }
    }
    assert_eq!(bad, 0);
}

fn sample() -> (std::sync::Arc<Context>, Workbook) {
    let ctx = Context::new(1 << 30, std::env::temp_dir());
    let mut book = Workbook::default();
    book.sheets.clear();
    let mut s = crate::Sheet {
        name: "表".into(),
        ..crate::Sheet::default()
    };
    let rows: [(&str, &str, f64, f64); 6] = [
        ("東", "りんご", 45300.0, 100.0),
        ("西", "みかん", 45330.0, 200.0),
        ("東", "みかん", 45400.0, 50.0),
        ("西", "りんご", 45700.0, 30.0),
        ("東", "りんご", 45720.0, 20.0),
        ("南", "なし", 45731.0, 5.0),
    ];
    for (i, h) in ["地域", "商品", "日付", "金額"].iter().enumerate() {
        s.set(&ctx, 0, i as u32, Value::text(h)).unwrap();
    }
    for (i, r) in rows.iter().enumerate() {
        let i = i as u64 + 1;
        s.set(&ctx, i, 0, Value::text(r.0)).unwrap();
        s.set(&ctx, i, 1, Value::text(r.1)).unwrap();
        s.set(&ctx, i, 2, Value::Number(r.2)).unwrap();
        s.set(&ctx, i, 3, Value::Number(r.3)).unwrap();
    }
    let day = Style {
        num_fmt: Some("yyyy/m/d".into()),
        ..Style::default()
    };
    s.styles.set(Rect::new(1, 2, 6, 2), day);
    book.sheets.push(s);
    book.sheets.push(crate::Sheet {
        name: "集計".into(),
        ..crate::Sheet::default()
    });
    (ctx, book)
}

fn show(book: &Workbook, ctx: &Context) -> Vec<String> {
    let t = book.sheets[1].extra.pivots[0].table().unwrap();
    let w = t.whole();
    (w.top..=w.bottom)
        .map(|r| {
            let cells =
                (w.left..=w.right).map(|c| book.sheets[1].get(ctx, r, c).unwrap().general_text());
            cells.collect::<Vec<_>>().join("|")
        })
        .collect()
}

#[test]
fn makes_and_changes() {
    let (ctx, mut book) = sample();
    let from = Source::Area("表".into(), Rect::new(0, 0, 6, 3));
    let k = create(&mut book, &ctx, &from, 1, (2, 0)).unwrap();
    let at = (1, k);
    edit(&mut book, &ctx, at, false, &mut |t, d| {
        t.rows.push(0);
        t.cols.push(1);
        add_value(t, d, 3, None);
        Ok(())
    })
    .unwrap();
    assert_eq!(
        show(&book, &ctx),
        [
            "合計 / 金額|列ラベル|||",
            "行ラベル|なし|みかん|りんご|総計",
            "西||200|30|230",
            "東||50|120|170",
            "南|5|||5",
            "総計|5|250|150|405",
        ]
    );
    // もとの表を変えて、読み直す（新しい項目は後ろに付く）
    book.sheets[0].set(&ctx, 1, 0, Value::text("北")).unwrap();
    refresh(&mut book, &ctx, 1, false).unwrap();
    assert_eq!(show(&book, &ctx)[5], "北|||100|100");
    // 日付を月と年でまとめ、列に置いていたものをページに移して絞り込む
    edit(&mut book, &ctx, at, false, &mut |t, d| {
        t.rows = vec![2];
        t.cols.clear();
        add_page(t, 0);
        t.tidy();
        group(t, d, 2, &[By::Months, By::Years], 1.0)
    })
    .unwrap();
    assert_eq!(
        show(&book, &ctx),
        [
            "地域|(すべて)",
            "|",
            "行ラベル|合計 / 金額",
            "2024年|350",
            "1月|100",
            "2月|200",
            "4月|50",
            "2025年|55",
            "2月|30",
            "3月|25",
            "総計|405",
        ]
    );
    edit(&mut book, &ctx, at, false, &mut |t, _| {
        let i = t.fields[0].items.iter().position(|i| i.x == 1);
        t.pages[0].item = i.map(|i| i as u32);
        t.fields[4].items.iter_mut().for_each(|i| i.closed = true);
        t.values[0].show = Show::Total;
        Ok(())
    })
    .unwrap();
    assert_eq!(show(&book, &ctx)[0], "地域|西");
    assert!(show(&book, &ctx)[4].starts_with("2025年|0.1304347826"));
    edit(&mut book, &ctx, at, false, &mut |t, d| ungroup(t, d, 4)).unwrap();
    assert_eq!(show(&book, &ctx).len(), 6);
    assert!(show(&book, &ctx)[3].ends_with("|0.869565217391304"));
    // ほかのデータの上には、確かめてから置く
    book.sheets[1].set(&ctx, 2, 2, Value::text("x")).unwrap();
    let mut wide = |t: &mut Table, _: &mut Data| {
        t.cols.push(1);
        Ok(())
    };
    let e = edit(&mut book, &ctx, at, false, &mut wide).unwrap_err();
    assert!(would_overwrite(&e));
    edit(&mut book, &ctx, at, true, &mut wide).unwrap();
    remove(&mut book, &ctx, 1, k).unwrap();
    assert!(book.caches.is_empty());
    assert!(book.sheets[1].get(&ctx, 2, 0).unwrap().is_empty());
}

/// Excel で開いて確かめるためのブックを作る（`YY_PIVOT_OUT` に書く）。
#[test]
fn writes_for_excel() {
    let Ok(out) = std::env::var("YY_PIVOT_OUT") else {
        return;
    };
    let (ctx, mut book) = sample();
    let from = Source::Area("表".into(), Rect::new(0, 0, 6, 3));
    type Make = fn(&mut Table, &mut Data) -> io::Result<()>;
    let makes: [Make; 11] = [
        |_, _| Ok(()),
        |t, d| {
            t.rows = vec![0, 1];
            add_value(t, d, 3, None);
            Ok(())
        },
        |t, _| {
            t.rows = vec![0];
            Ok(())
        },
        |t, _| {
            t.rows = vec![0];
            t.cols = vec![1];
            Ok(())
        },
        |t, d| {
            t.rows = vec![2];
            t.cols = vec![0];
            add_value(t, d, 3, None);
            group(t, d, 2, &[By::Months, By::Quarters, By::Years], 1.0)
        },
        |t, d| {
            t.rows = vec![0];
            add_value(t, d, 3, Some(Func::Average));
            add_value(t, d, 3, Some(Func::Max));
            t.values[0].fmt = Some("#,##0.000\"円\"".into());
            t.values[1].show = Show::ParentRow;
            add_page(t, 1);
            Ok(())
        },
        |t, d| {
            t.rows = vec![0, VALUES, 1];
            add_value(t, d, 3, None);
            add_value(t, d, 2, None);
            t.fields
                .iter_mut()
                .for_each(|f| (f.compact, f.outline) = (false, false));
            (t.compact, t.outline) = (false, false);
            t.fields[0].fill_down = true;
            t.fields[0].blank_line = true;
            Ok(())
        },
        |t, d| {
            t.rows = vec![1, 0];
            add_value(t, d, 3, None);
            t.fields[1].sort = Some(true);
            t.fields[1].sort_by = Some(0);
            t.fields[1].funcs = vec![Func::Sum, Func::Count];
            Ok(())
        },
        |t, _| {
            t.cols = vec![0, 1];
            Ok(())
        },
        |t, d| {
            t.rows = vec![0, 1];
            add_value(t, d, 3, None);
            set_calc_field(t, d, None, "税 込", "=金額*1.1")?;
            set_calc_field(t, d, None, "差", "'税 込'-金額")
        },
        |t, d| {
            t.rows = vec![0];
            t.cols = vec![1];
            add_value(t, d, 3, None);
            set_calc_item(t, d, 0, None, "東 西", "=東+西")
        },
    ];
    for (i, m) in makes.iter().enumerate() {
        if i > 0 {
            book.sheets.push(crate::Sheet {
                name: format!("P{i}").into(),
                ..crate::Sheet::default()
            });
        }
        // グループのあるデータには計算アイテムを作れないので、別のデータにする
        let from = match i {
            10 => Source::Area("表".into(), Rect::new(0, 0, 5, 3)),
            _ => from.clone(),
        };
        let k = create(&mut book, &ctx, &from, i + 1, (3, 1)).unwrap();
        edit(&mut book, &ctx, (i + 1, k), false, &mut |t, d| m(t, d)).unwrap();
    }
    xlsx::save(&ctx, &book, 0, std::path::Path::new(&out), &mut |_, _| true).unwrap();
}

/// Excel のスライサー・タイムラインを読み、選び直して書く（`YY_SLICERS` のブック、`YY_SLICERS_OUT` へ）。
#[test]
fn slicers_of_excel() {
    let (Ok(path), Ok(out)) = (std::env::var("YY_SLICERS"), std::env::var("YY_SLICERS_OUT")) else {
        return;
    };
    let ctx = Context::new(1 << 30, std::env::temp_dir());
    let mut book = xlsx::open(&ctx, std::path::Path::new(&path), &mut |_, _| true)
        .unwrap()
        .book;
    let mut n = 0;
    for i in 0..book.sheets.len() {
        for o in book.sheets[i].shapes.clone().iter() {
            let Some(s) = book.slicer(i, o) else { continue };
            n += 1;
            let items = book.slicer_items(&ctx, &s);
            println!("{} {:?} {:?}", s.name, s.source, s.time);
            println!("   {} 個", items.len());
            if let Some(t) = &s.time {
                let a = t.from;
                book.timeline_choose(&ctx, &s, Some((a, a + 90.0)), true)
                    .unwrap();
            } else {
                let on: Vec<bool> = (0..items.len()).map(|i| i % 2 == 0).collect();
                book.slicer_choose(&ctx, &s, &on, true).unwrap();
                let now = book.slicer_items(&ctx, &s);
                let mut texts: Vec<_> = now.iter().filter(|e| e.on).map(|e| &e.text).collect();
                let mut want: Vec<_> = items.iter().step_by(2).map(|e| &e.text).collect();
                texts.sort();
                want.sort();
                assert_eq!(texts, want);
            }
        }
    }
    assert!(n > 0);
    book.tidy_slicers();
    xlsx::save(&ctx, &book, 0, std::path::Path::new(&out), &mut |_, _| true).unwrap();
}

#[test]
fn makes_slicers() {
    use crate::slicer::On;
    let (ctx, mut book) = sample();
    let from = Source::Area("表".into(), Rect::new(0, 0, 6, 3));
    let k = create(&mut book, &ctx, &from, 1, (2, 0)).unwrap();
    edit(&mut book, &ctx, (1, k), false, &mut |t, d| {
        t.rows.push(0);
        add_value(t, d, 3, None);
        Ok(())
    })
    .unwrap();
    crate::tableedit::create_table(&mut book, &ctx, 0, Rect::new(0, 0, 6, 3), true, None).unwrap();
    crate::tables::sync(&mut book, &ctx).unwrap();
    for (i, (at, sheet, f, time)) in [
        (On::Pivot(1, k), 1, "商品", false),
        (On::Pivot(1, k), 1, "日付", true),
        (On::Table(0, 0), 0, "地域", false),
    ]
    .into_iter()
    .enumerate()
    {
        let mut o = book
            .add_slicer(&ctx, sheet, at, f, time)
            .unwrap_or_else(|e| panic!("{f}: {e}"));
        o.from.col = 6;
        o.from.row = 1 + 10 * (i as u64 % 2);
        o.to.col = 9;
        o.to.row = o.from.row + 8;
        std::sync::Arc::make_mut(&mut book.sheets[sheet].shapes).push(o);
    }
    let get =
        |b: &Workbook, sheet: usize, i: usize| b.slicer(sheet, &b.sheets[sheet].shapes[i]).unwrap();
    let s = get(&book, 1, 0);
    let items = book.slicer_items(&ctx, &s);
    let names: Vec<&str> = items.iter().map(|e| &*e.text).collect();
    assert_eq!(names, ["なし", "みかん", "りんご"]);
    assert!(items.iter().all(|e| e.on && e.live));
    book.slicer_choose(&ctx, &s, &[false, false, true], false)
        .unwrap();
    assert_eq!(
        show(&book, &ctx),
        ["行ラベル|合計 / 金額", "西|30", "東|120", "総計|150"]
    );
    // 2025 年だけ
    let t = get(&book, 1, 1);
    let time = t.time.unwrap();
    assert_eq!((time.from, time.to), (45292.0, 46023.0));
    book.timeline_choose(&ctx, &t, Some((45658.0, 46022.0)), false)
        .unwrap();
    assert_eq!(show(&book, &ctx)[3], "総計|50");
    let items = book.slicer_items(&ctx, &get(&book, 1, 0));
    assert_eq!(items[2].text, "みかん");
    assert!(!items[2].live && !items[2].on);
    // テーブルの行を隠す
    let s = get(&book, 0, 0);
    let items = book.slicer_items(&ctx, &s);
    let on: Vec<bool> = items.iter().map(|e| e.text == "南").collect();
    book.slicer_choose(&ctx, &s, &on, false).unwrap();
    assert!(book.sheets[0].row_hidden(1) && !book.sheets[0].row_hidden(6));
    // シートを写すと、写しの中のものを絞り込むスライサーになる
    let mut twice = book.clone();
    for i in [1, 0] {
        let old = get(&twice, i, 0);
        twice.copy_sheet(i);
        let new = get(&twice, i + 1, 0);
        assert!(new.name != old.name && new.cache != old.cache);
        assert_ne!(new.source, old.source);
        let items = twice.slicer_items(&ctx, &new);
        let on = vec![true; items.len()];
        twice.slicer_choose(&ctx, &new, &on, false).unwrap();
        assert_eq!(get(&twice, i, 0).source, old.source);
        assert!(twice.slicer_items(&ctx, &old).iter().any(|e| !e.on));
    }
    if let Ok(out) = std::env::var("YY_PIVOT_OUT") {
        let out = out.replace(".xlsx", "_s.xlsx");
        xlsx::save(&ctx, &book, 0, std::path::Path::new(&out), &mut |_, _| true).unwrap();
    }
    // 図を写すと別の名前になり、もとを消すと消える
    let copy = book.sheets[1].shapes[0].clone();
    std::sync::Arc::make_mut(&mut book.sheets[1].shapes).push(copy);
    book.tidy_slicers();
    assert_eq!(get(&book, 1, 2).name, "商品 2");
    remove(&mut book, &ctx, 1, k).unwrap();
    book.tidy_slicers();
    assert!(book.sheets[1].shapes.is_empty() && book.sheets[1].extra.exts.is_empty());
    assert_eq!(book.exts.len(), 1);
}

/// 行に使う列に項目の一覧がないファイルでも、パニックしない。
#[test]
fn missing_item_lists_do_not_panic() {
    let (ctx, mut book) = sample();
    let from = Source::Area("表".into(), Rect::new(0, 0, 6, 3));
    let k = create(&mut book, &ctx, &from, 1, (2, 0)).unwrap();
    edit(&mut book, &ctx, (1, k), false, &mut |t, d| {
        t.rows.push(0);
        add_value(t, d, 3, None);
        Ok(())
    })
    .unwrap();
    let t = book.sheets[1].extra.pivots[k].table().unwrap();
    let mut d = data(&book, book.caches[0].id, true).unwrap();
    assert_eq!(kept(&t, &d).unwrap().len(), 6);
    for c in &mut d.cols {
        (c.items, c.ix, c.raw) = (None, Vec::new(), vec![Key::Blank; d.rows]);
    }
    assert!(calc::Cube::new(&t, &d).is_ok());
}

/// 計算フィールドは合計から、計算アイテムはほかの項目から計算する（値は Excel と確かめたもの）。
#[test]
fn formulas_in_pivots() {
    let (ctx, mut book) = sample();
    let from = Source::Area("表".into(), Rect::new(0, 0, 6, 3));
    let k = create(&mut book, &ctx, &from, 1, (2, 0)).unwrap();
    let at = (1, k);
    edit(&mut book, &ctx, at, false, &mut |t, d| {
        t.rows.push(0);
        add_value(t, d, 3, None);
        set_calc_field(t, d, None, "税", "=金額*0.1")?;
        set_calc_field(t, d, None, "判定", "=IF(税>10,1/0,税+金額)")
    })
    .unwrap();
    let was = [
        "行ラベル|合計 / 金額|合計 / 税|合計 / 判定",
        "西|230|23|#DIV/0!",
        "東|170|17|#DIV/0!",
        "南|5|0.5|5.5",
        "総計|405|40.5|#DIV/0!",
    ];
    assert_eq!(show(&book, &ctx), was);
    // 保存して読み直し、計算し直しても同じ
    let dir = tempfile::tempdir().unwrap();
    let again = |b: &Workbook| {
        let p = dir.path().join("a.xlsx");
        xlsx::save(&ctx, b, 0, &p, &mut |_, _| true).unwrap();
        let mut b = xlsx::open(&ctx, &p, &mut |_, _| true).unwrap().book;
        let id = b.sheets[1].extra.pivots[0].cache;
        refresh(&mut b, &ctx, id, false).unwrap();
        b
    };
    let mut book = again(&book);
    assert_eq!(show(&book, &ctx), was);
    let bad = |book: &mut Workbook, f: &mut dyn FnMut(&mut Table, &mut Data) -> io::Result<()>| {
        edit(book, &ctx, at, false, f).unwrap_err().to_string()
    };
    let e = bad(&mut book, &mut |t, d| {
        set_calc_field(t, d, Some(4), "", "判定+1")
    });
    assert!(e.contains("自分自身"), "{e}");
    let e = bad(&mut book, &mut |t, d| {
        set_calc_field(t, d, None, "x", "単価*2")
    });
    assert!(e.contains("単価"), "{e}");
    let e = bad(&mut book, &mut |_, d| drop_calc_field(d, 4));
    assert!(e.contains("判定"), "{e}");
    edit(&mut book, &ctx, at, false, &mut |_, d| {
        drop_calc_field(d, 5)
    })
    .unwrap();
    edit(&mut book, &ctx, at, false, &mut |_, d| {
        drop_calc_field(d, 4)
    })
    .unwrap();
    edit(&mut book, &ctx, at, false, &mut |t, d| {
        t.cols.push(1);
        set_calc_item(t, d, 0, None, "東 西", "=東+西*2")?;
        t.settle(d);
        set_calc_item(t, d, 0, None, "差", "地域[1]-'東 西'")
    })
    .unwrap();
    let was = [
        "合計 / 金額|列ラベル|||",
        "行ラベル|なし|みかん|りんご|総計",
        "西||200|30|230",
        "東||50|120|170",
        "南|5|||5",
        "東 西|0|450|180|630",
        "差|0|-250|-150|-400",
        "総計|5|450|180|635",
    ];
    assert_eq!(show(&book, &ctx), was);
    let mut book = again(&book);
    assert_eq!(show(&book, &ctx), was);
    let e = bad(&mut book, &mut |t, _| {
        t.values[0].func = Func::Average;
        Ok(())
    });
    assert!(e.contains("平均"), "{e}");
    edit(&mut book, &ctx, at, false, &mut |t, d| {
        let x = t.fields[0].items.iter().find(|i| i.made).unwrap().x;
        drop_calc_item(d, 0, x);
        Ok(())
    })
    .unwrap();
    assert!(
        show(&book, &ctx)[5].starts_with("差|#NAME?") || show(&book, &ctx)[5].starts_with("差|")
    );
}

/// Excel が作った、外のデータをもとにしたブック（`YY_PIVOT_EXT`）を保存し、もとのファイルから計算し直す。
#[test]
fn outside_data() {
    use crate::pivot::outside::{Origin, find, origin, refresh_from};
    let Ok(dir) = std::env::var("YY_PIVOT_EXT") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    let ctx = Context::new(1 << 30, std::env::temp_dir());
    let read = |n: &str| {
        xlsx::open(&ctx, &dir.join(n), &mut |_, _| true)
            .unwrap()
            .book
    };
    let mut from = read("src.xlsx");
    from.sheets[0].set(&ctx, 5, 0, Value::text("East")).unwrap();
    from.sheets[0]
        .set(&ctx, 5, 2, Value::Number(1000.0))
        .unwrap();
    let mut book = read("ext.xlsx");
    let ids: Vec<u32> = book.caches.iter().map(|c| c.id).collect();
    let mut files = 0;
    for id in ids {
        match origin(&book, id).unwrap() {
            Origin::File { target, place } => {
                assert!(
                    target.ends_with("src.xlsx") && place.sheet == "Data",
                    "{target}"
                );
                let at = find(&book, id, &from, &ctx, &place).unwrap();
                refresh_from(&mut book, &ctx, id, &from, at, false).unwrap();
                files += 1;
            }
            o => {
                assert_eq!(o, Origin::Inside);
                refresh(&mut book, &ctx, id, false).unwrap();
            }
        }
    }
    assert_eq!(files, 2);
    let east = |name: &str| {
        let s = book.sheets.iter().find(|s| *s.name == *name).unwrap();
        s.get(&ctx, 3, 1).unwrap()
    };
    assert_eq!(east("Book"), Value::Number(1070.0));
    assert_eq!(east("Ole"), Value::Number(1070.0));
    let save = |b: &Workbook, n: &str| {
        xlsx::save(&ctx, b, 0, &dir.join(n), &mut |_, _| true).unwrap();
    };
    save(&book, "one1.xlsx");
    let model = read("model.xlsx");
    let id = model.caches[0].id;
    assert_eq!(origin(&model, id).unwrap(), Origin::Model);
    save(&model, "one2.xlsx");
}

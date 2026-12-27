//! シートの設定・部品・ピボットテーブルなどが、`.xlsx` と `.yys` の往復で変わらないこと。

use super::*;

/// 比べるもの（名前と中身）。`.xlsx` の部品の番号のような、保存のたびに変わるものは入れない。
fn facets(b: &Workbook, all: bool) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    out.push(("名前の定義".into(), format!("{:#?}", b.names)));
    out.push(("ブックの保護".into(), format!("{:#?}", b.protect)));
    for (i, s) in b.sheets.iter().enumerate() {
        let x = &*s.extra;
        // 並びは重なりの順で比べる
        let mut by_z: Vec<_> = s.shapes.iter().collect();
        by_z.sort_by_key(|o| o.z);
        let mut put = |what: &str, v: String| out.push((format!("シート {} の{what}", i + 1), v));
        put("状態", format!("{:?} {:?}", x.state, x.chart_sheet));
        put("枠の固定", format!("{:?}", s.frozen));
        put(
            "グループ",
            format!(
                "{:?}{:?}{:?}",
                x.row_levels,
                x.col_levels,
                (x.sum_above, x.sum_left)
            ),
        );
        put("入力規則", format!("{:#?}", x.checks));
        put("メモ", format!("{:#?}", x.notes));
        put("リンク", format!("{:#?}", x.links));
        put("オートフィルター", format!("{:#?}", x.filter));
        put("保護", format!("{:#?}{:#?}", x.protect, x.open_ranges));
        put("印刷", format!("{:#?}", x.print));
        put("スパークライン", format!("{:#?}", x.sparks));
        put(
            "ピボット",
            x.pivots
                .iter()
                .map(|p| format!("{} {:?} {:#?}\n", p.name, p.area, p.table()))
                .collect(),
        );
        put("テーブル", format!("{:#?}", s.tables));
        put("条件付き書式", format!("{:#?}", s.conds));
        if all {
            put("部品", format!("{:#?}", x.controls));
        }
        put(
            "図形",
            by_z.iter()
                .map(|o| {
                    format!(
                        "{} {:?} {:?} {:?}\n",
                        o.name,
                        o.from,
                        o.to,
                        o.view.parts.len()
                    )
                })
                .collect(),
        );
        put(
            "グラフ",
            format!(
                "{:#?}",
                s.charts
                    .iter()
                    .map(|c| (&c.kind, &c.title))
                    .collect::<Vec<_>>()
            ),
        );
    }
    out
}

fn same(a: &Workbook, b: &Workbook, what: &str, all: bool) {
    let (a, b) = (facets(a, all), facets(b, all));
    assert_eq!(a.len(), b.len(), "{what}: シートの数");
    for (x, y) in a.iter().zip(&b) {
        if x.1 != y.1 {
            let (p, q) =
                x.1.lines()
                    .zip(y.1.lines())
                    .find(|(p, q)| p != q)
                    .unwrap_or(("（長さが違う）", ""));
            panic!("{what}: {} が変わった\n  前: {p}\n  後: {q}", x.0);
        }
    }
}

fn check(ctx: &Arc<Context>, first: &Workbook) {
    let (l, lost) = round(ctx, first);
    assert!(lost.is_empty(), "{lost:?}");
    same(first, &l.book, "xlsx", false);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("r.yys");
    let mut d = crate::Document::with_book(ctx.clone(), first.clone());
    crate::yys::save(&mut d, &path, &mut |_, _| true).unwrap();
    drop(d);
    let d = crate::yys::open(ctx.clone(), &path).unwrap();
    same(first, &d.book, "yys", true);
    // `.yys` を通したものも、`.xlsx` に書ける
    let (l, lost) = round(ctx, &d.book);
    assert!(lost.is_empty(), "{lost:?}");
    same(first, &l.book, "yys から xlsx", false);
}

#[test]
fn what_if_survives() {
    let mut b = Book::new(
        "<row r=\"1\"><c r=\"B1\"><v>2</v></c><c r=\"E1\"><f>B1*10</f><v>20</v></c></row>\
         <row r=\"2\"><c r=\"D2\"><v>3</v></c><c r=\"E2\"><f t=\"dataTable\" ref=\"E2:E3\" dt2D=\"0\" dtr=\"0\" r1=\"B1\"/><v>30</v></c></row>\
         <row r=\"3\"><c r=\"D3\"><v>4</v></c><c r=\"E3\"><v>40</v></c></row>\
         <row r=\"5\"><c r=\"A5\"><f>A5+1</f><v>7</v></c></row>",
    );
    b.after =
        "<calcPr calcId=\"191029\" iterate=\"1\" iterateCount=\"3\" iterateDelta=\"0.5\"/>".into();
    b.sheet(
        "二",
        "<sheetData/><scenarios current=\"0\"><scenario name=\"良&amp;い\" locked=\"1\" count=\"2\" user=\"u\" comment=\"こ\"><inputCells r=\"B1\" val=\"0.1\"/><inputCells r=\"B2\" val=\"あ\"/></scenario>\
         <scenario name=\"空\" hidden=\"1\" count=\"1\"><inputCells r=\"B1\" deleted=\"1\" val=\"0.1\"/></scenario></scenarios>",
    );
    let (ctx, l) = b.open();
    assert!(l.lost.is_empty(), "{:?}", l.lost);
    let i = l.book.iterate.unwrap();
    assert_eq!((i.on, i.count, i.change), (true, 3, 0.5));
    let t = &l.book.sheets[0].extra.tables;
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].text(), "{=TABLE(,B1)}");
    let s = &l.book.sheets[1].extra.scenarios;
    assert_eq!((s.len(), &*s[0].name, s[0].cells.len()), (1, "良&い", 2));
    let at = |b: &Workbook, r, c| b.sheets[0].get(&ctx, r, c).unwrap();
    assert_eq!(at(&l.book, 4, 0), 7.0.into());
    let (l, lost) = round(&ctx, &l.book);
    assert!(lost.is_empty(), "{lost:?}");
    assert_eq!(
        (l.book.iterate, l.book.sheets[0].extra.tables.len()),
        (Some(i), 1)
    );
    assert_eq!(l.book.sheets[1].extra.scenarios.len(), 1);
    // 開くと計算し直す印のあるファイルは、Excel と同じく、開いたときにも続きから進む
    assert_eq!(at(&l.book, 4, 0), 10.0.into());
    let mut d = crate::Document::with_book(ctx.clone(), l.book);
    let set = |b: &mut Workbook, ctx: &Context| b.sheets[0].set(ctx, 1, 3, 5.0.into());
    d.edit(set).unwrap();
    assert_eq!(at(&d.book, 4, 0), 13.0.into());
    assert_eq!(at(&d.book, 1, 4), 50.0.into());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("r.yys");
    crate::yys::save(&mut d, &path, &mut |_, _| true).unwrap();
    let e = crate::yys::open(ctx.clone(), &path).unwrap();
    assert_eq!(e.book.iterate, Some(i));
    assert_eq!(at(&e.book, 1, 4), 50.0.into());
    assert_eq!(at(&e.book, 4, 0), 16.0.into());
    assert_eq!(e.book.sheets[0].extra.tables, d.book.sheets[0].extra.tables);
    assert_eq!(
        e.book.sheets[1].extra.scenarios,
        d.book.sheets[1].extra.scenarios
    );
}

#[test]
fn sheet_settings_survive() {
    let mut b = Book::new("<row r=\"1\"><c r=\"A1\"><v>1</v></c><c r=\"B1\"><v>2</v></c></row>");
    b.sheet(
        "設定",
        "<sheetPr><outlinePr summaryBelow=\"0\"/><pageSetUpPr fitToPage=\"1\"/></sheetPr>\
         <sheetViews><sheetView><pane xSplit=\"1\" ySplit=\"2\" topLeftCell=\"B3\" state=\"frozen\"/></sheetView></sheetViews>\
         <cols><col min=\"2\" max=\"3\" width=\"9\" outlineLevel=\"1\"/></cols>\
         <sheetData><row r=\"1\"><c r=\"A1\"><v>5</v></c></row><row r=\"2\" outlineLevel=\"1\"/><row r=\"3\" outlineLevel=\"2\"/></sheetData>\
         <sheetProtection sheet=\"1\" objects=\"1\" sort=\"0\" password=\"CC1A\"/>\
         <protectedRanges><protectedRange name=\"入力\" sqref=\"C1:C3 E1\"/></protectedRanges>\
         <autoFilter ref=\"A5:C9\"><filterColumn colId=\"1\"><customFilters and=\"1\"><customFilter operator=\"greaterThan\" val=\"3\"/><customFilter operator=\"lessThan\" val=\"9\"/></customFilters></filterColumn></autoFilter>\
         <dataValidations count=\"2\"><dataValidation type=\"list\" allowBlank=\"1\" showInputMessage=\"1\" showErrorMessage=\"1\" promptTitle=\"題\" prompt=\"説明\" sqref=\"A1:A3\"><formula1>\"はい,いいえ\"</formula1></dataValidation>\
         <dataValidation type=\"whole\" operator=\"between\" errorStyle=\"warning\" sqref=\"B1 D2:D3\"><formula1>1</formula1><formula2>$A$1</formula2></dataValidation></dataValidations>\
         <hyperlinks><hyperlink ref=\"A2\" location=\"Sheet1!A1\" tooltip=\"先頭\" display=\"移る\"/></hyperlinks>\
         <printOptions horizontalCentered=\"1\" headings=\"1\" gridLines=\"1\"/>\
         <pageMargins left=\"0.5\" right=\"0.5\" top=\"1\" bottom=\"1\" header=\"0.2\" footer=\"0.2\"/>\
         <pageSetup paperSize=\"8\" orientation=\"landscape\" fitToWidth=\"1\" fitToHeight=\"0\" pageOrder=\"overThenDown\"/>\
         <headerFooter><oddHeader>&amp;C&amp;A</oddHeader><oddFooter>&amp;P / &amp;N</oddFooter></headerFooter>\
         <rowBreaks count=\"1\" manualBreakCount=\"1\"><brk id=\"4\" max=\"16383\" man=\"1\"/></rowBreaks>\
         <colBreaks count=\"1\" manualBreakCount=\"1\"><brk id=\"2\" max=\"1048575\" man=\"1\"/></colBreaks>\
         <extLst><ext uri=\"{05C60535-1F16-4fd2-B633-F4F36F0B64E0}\" xmlns:x14=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\"><x14:sparklineGroups xmlns:xm=\"http://schemas.microsoft.com/office/excel/2006/main\"><x14:sparklineGroup type=\"column\" negative=\"1\"><x14:colorSeries rgb=\"FF376092\"/><x14:colorNegative rgb=\"FFD00000\"/><x14:sparklines><x14:sparkline><xm:f>Sheet1!A1:B1</xm:f><xm:sqref>F1</xm:sqref></x14:sparkline></x14:sparklines></x14:sparklineGroup></x14:sparklineGroups></ext></extLst>",
    );
    b.after = "<definedNames><definedName name=\"_xlnm.Print_Area\" localSheetId=\"1\">設定!$A$1:$C$9</definedName>\
         <definedName name=\"_xlnm.Print_Titles\" localSheetId=\"1\">設定!$A:$A,設定!$1:$2</definedName>\
         <definedName name=\"率\" comment=\"税\">0.1</definedName></definedNames>"
        .into();
    let (ctx, mut l) = b.open();
    assert!(l.lost.is_empty(), "{:?}", l.lost);
    {
        let x = Arc::make_mut(&mut l.book.sheets[1].extra);
        assert_eq!((x.checks.len(), x.links.len(), x.sparks.len()), (2, 1, 1));
        assert_eq!((x.row_levels.max(), x.col_levels.max()), (2, 1));
        assert!(x.filter.is_some() && x.protect.is_some() && x.sum_above);
        assert_eq!(x.print.area.len(), 1);
        assert_eq!(
            (x.print.title_rows, x.print.title_cols),
            (Some((0, 1)), Some((0, 0)))
        );
        assert_eq!(
            (&*x.print.row_breaks, &*x.print.col_breaks),
            (&[4][..], &[2][..])
        );
        x.notes.insert(
            (0, 0),
            Arc::new(crate::extra::Note {
                author: "作".into(),
                text: "メモ\n2 行目".into(),
                shown: true,
                ..Default::default()
            }),
        );
    }
    // 置き場所は書いたときに決まるので、一度通したものと比べる
    let (l, lost) = round(&ctx, &l.book);
    assert!(lost.is_empty(), "{lost:?}");
    assert_eq!(&*l.book.sheets[1].extra.notes[&(0, 0)].text, "メモ\n2 行目");
    check(&ctx, &l.book);
}

/// Excel が作ったブック（`YY_ROUND` に `;` で並べる）で確かめる。
#[test]
fn real_books_survive() {
    let Ok(list) = std::env::var("YY_ROUND") else {
        return;
    };
    let ctx = Context::for_tests();
    for p in list.split(';') {
        println!("{p}");
        let l = open(&ctx, Path::new(p), &mut |_, _| true).unwrap();
        println!("  読まないもの: {:?}", l.lost);
        // 番号や既定の置き場所は、書いたときに決まる
        let (l, lost) = round(&ctx, &l.book);
        println!("  書かないもの: {lost:?}");
        check(&ctx, &l.book);
    }
}

/// 本物のブック（`YY_DAMAGE` に `;` で並べる）の部品を壊しても、パニックしない。回数は `YY_DAMAGE_N`。
#[test]
fn damaged_real_books_do_not_panic() {
    let Ok(list) = std::env::var("YY_DAMAGE") else {
        return;
    };
    let times: u64 = std::env::var("YY_DAMAGE_N").map_or(200, |n| n.parse().unwrap());
    let ctx = Context::for_tests();
    let mut bad = Vec::new();
    for p in list.split(';') {
        let z = Zip::open(File::open(p).unwrap()).unwrap();
        let parts: Vec<(String, Vec<u8>)> = z
            .names()
            .into_iter()
            .map(|n| {
                let body = z.read(&n, 1 << 28).unwrap().unwrap();
                (n, body)
            })
            .collect();
        // 部品の多さによらず、種類ごとに同じくらい壊す
        let targets: Vec<usize> = (0..parts.len())
            .filter(|i| !parts[*i].0.starts_with("docProps") && parts[*i].1.len() < 400_000)
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let mut ok = 0;
        for round in 0..times {
            let i = targets[round as usize % targets.len()];
            let mut seed = (round + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut next = |n: usize| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 16) as usize % n.max(1)
            };
            let mut b = parts[i].1.clone();
            for _ in 0..1 + round % 4 {
                let at = next(b.len());
                // 数を極端な値に替えるのを多めに
                let digit = (at..b.len()).find(|k| b[*k].is_ascii_digit());
                match (next(6), digit) {
                    (0..3, Some(k)) => {
                        let end = (k..b.len())
                            .find(|j| !b[*j].is_ascii_digit())
                            .unwrap_or(b.len());
                        let odd = [
                            "-1",
                            "0",
                            "4294967295",
                            "99999999999999999999",
                            "1048576",
                            "7",
                        ];
                        b.splice(k..end, odd[next(odd.len())].bytes());
                    }
                    (3, _) => b.truncate(at.max(1)),
                    (4, _) => {
                        // 要素を 1 つ抜く
                        if let Some(s) = (at..b.len()).find(|j| b[*j] == b'<')
                            && let Some(e) = (s..b.len()).find(|j| b[*j] == b'>')
                        {
                            b.drain(s..=e);
                        }
                    }
                    _ => b[at] = b"0123456789<>/\"&;= A"[next(19)],
                }
                if b.is_empty() {
                    break;
                }
            }
            let path = dir.path().join("d.xlsx");
            let mut w = ZipWriter::new(File::create(&path).unwrap());
            for (k, (n, body)) in parts.iter().enumerate() {
                w.add(n, if k == i { &b } else { body }).unwrap();
            }
            w.finish().unwrap();
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let Ok(l) = open(&ctx, &path, &mut |_, _| true) else {
                    return false;
                };
                let mut book = l.book;
                exercise(&ctx, &mut book);
                true
            }));
            match run {
                Ok(o) => ok += u32::from(o),
                Err(_) => bad.push(format!("{p} {} 回目 {}", round, parts[i].0)),
            }
        }
        println!("{p}: {times} 回のうち {ok} 回は開けた");
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// 描く・計算する・選ぶ・書く。
fn exercise(ctx: &Arc<Context>, book: &mut Workbook) {
    for i in 0..book.sheets.len() {
        let (shapes, charts) = (book.sheets[i].shapes.clone(), book.sheets[i].charts.clone());
        for c in charts.iter() {
            for x in &c.series {
                points(book, ctx, i, x);
            }
        }
        for o in shapes.iter() {
            crate::shape::layout(o, (300.0, 200.0), 1.0);
            let Some(s) = book.slicer(i, o) else { continue };
            let items = book.slicer_items(ctx, &s);
            if let Some(t) = &s.time {
                let _ = book.timeline_choose(ctx, &s, Some((t.from, t.from + 40.0)), true);
            } else {
                let on: Vec<bool> = (0..items.len()).map(|k| k % 2 == 0).collect();
                let _ = book.slicer_choose(ctx, &s, &on, true);
            }
        }
    }
    let ids: Vec<u32> = book.caches.iter().map(|c| c.id).collect();
    for id in ids {
        let _ = crate::pivot::refresh(book, ctx, id, true);
    }
    book.copy_sheet(0);
    book.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
    crate::formula::recalc(book, ctx);
    let dir = tempfile::tempdir().unwrap();
    let _ = save(ctx, book, 0, &dir.path().join("o.xlsx"), &mut |_, _| true);
    let path = dir.path().join("o.yys");
    let mut d = crate::Document::with_book(ctx.clone(), book.clone());
    if crate::yys::save(&mut d, &path, &mut |_, _| true).is_ok() {
        drop(d);
        let _ = crate::yys::open(ctx.clone(), &path);
    }
}

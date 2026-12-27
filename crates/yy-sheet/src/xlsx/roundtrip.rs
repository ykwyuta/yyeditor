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

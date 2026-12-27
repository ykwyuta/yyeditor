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
        put("ふりがな", format!("{:#?}", s.rubies));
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
fn huge_numbers_are_written_short() {
    let (ctx, mut l) = Book::new("<row r=\"1\"><c r=\"A1\"><v>1.5E+293</v></c></row>").open();
    for (r, v) in [(1, -1e-300), (2, 123_456_789_012_345.0), (3, 0.1)] {
        l.book.sheets[0].set(&ctx, r, 0, v.into()).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("n.xlsx");
    save(&ctx, &l.book, 0, &p, &mut |_, _| true).unwrap();
    let x = part(&p, "xl/worksheets/sheet1.xml");
    for v in ["1.5E293", "-1E-300", "123456789012345", "0.1"] {
        assert!(x.contains(&format!("<v>{v}</v>")), "{x}");
    }
    let b = open(&ctx, &p, &mut |_, _| true).unwrap().book;
    assert_eq!(b.sheets[0].get(&ctx, 0, 0).unwrap(), 1.5e293.into());
    assert_eq!(b.sheets[0].get(&ctx, 1, 0).unwrap(), (-1e-300).into());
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
pub(super) fn exercise(ctx: &Arc<Context>, book: &mut Workbook) {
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

fn given(name: &str, keys: Vec<crate::pivot::Key>) -> crate::pivot::data::Given {
    crate::pivot::data::Given {
        name: name.into(),
        keys,
    }
}

/// データベースから読んだ表の設定が残り、読んだ行で置き換えられる。
#[test]
fn database_tables_survive_and_refill() {
    use crate::pivot::Key::{Date, Num, Text};
    use crate::qtable::{self, At};
    let mut b = Book::new(
        "<row r=\"1\"><c r=\"A1\" t=\"str\"><v>店</v></c><c r=\"B1\" t=\"str\"><v>額</v></c><c r=\"C1\" t=\"str\"><v>倍</v></c><c r=\"F1\" t=\"str\"><v>数</v></c><c r=\"G1\" t=\"str\"><v>日</v></c></row>\
         <row r=\"2\"><c r=\"A2\" t=\"str\"><v>x</v></c><c r=\"B2\"><v>1</v></c><c r=\"C2\"><f>B2*2</f><v>2</v></c><c r=\"F2\"><v>1</v></c><c r=\"G2\"><v>1</v></c></row>\
         <row r=\"3\"><c r=\"A3\" t=\"str\"><v>y</v></c><c r=\"B3\"><v>2</v></c><c r=\"C3\"><f>B3*2</f><v>4</v></c></row>\
         <row r=\"4\"><c r=\"A4\" t=\"str\"><v>集計</v></c><c r=\"B4\"><f>SUBTOTAL(109,表1[額])</f><v>3</v></c></row>\
         <row r=\"6\"><c r=\"A6\" t=\"str\"><v>下</v></c></row>",
    );
    b.parts[0].1 = b.parts[0].1.replace(
        "</worksheet>",
        "<tableParts count=\"1\"><tablePart r:id=\"rId1\"/></tableParts></worksheet>",
    );
    let link = |id: &str, kind: &str, to: &str| {
        format!(
            "<Relationship Id=\"{id}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}\" Target=\"{to}\"/>"
        )
    };
    let rels = |s: String| {
        format!(
            "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{s}</Relationships>"
        )
    };
    b.part(
        "xl/worksheets/_rels/sheet1.xml.rels",
        &rels(
            link("rId1", "table", "../tables/table1.xml")
                + &link("rId2", "queryTable", "../queryTables/queryTable2.xml"),
        ),
    );
    b.part(
        "xl/tables/_rels/table1.xml.rels",
        &rels(link("rId1", "queryTable", "../queryTables/queryTable1.xml")),
    );
    b.part(
        "xl/tables/table1.xml",
        &format!("<table {NS} id=\"1\" name=\"表1\" displayName=\"表1\" ref=\"A1:C4\" tableType=\"queryTable\" totalsRowCount=\"1\"><tableColumns count=\"3\"><tableColumn id=\"4\" uniqueName=\"4\" name=\"店\" queryTableFieldId=\"1\" totalsRowLabel=\"集計\"/><tableColumn id=\"5\" uniqueName=\"5\" name=\"額\" queryTableFieldId=\"2\" totalsRowFunction=\"sum\"/><tableColumn id=\"6\" uniqueName=\"6\" name=\"倍\" queryTableFieldId=\"3\"><calculatedColumnFormula>B2*2</calculatedColumnFormula></tableColumn></tableColumns></table>"),
    );
    b.part(
        "xl/queryTables/queryTable1.xml",
        &format!("<queryTable {NS} name=\"ExternalData_1\" connectionId=\"1\"><queryTableRefresh nextId=\"9\"><queryTableFields count=\"4\"><queryTableField id=\"1\" name=\"店\" tableColumnId=\"4\"/><queryTableField id=\"2\" name=\"額\" tableColumnId=\"5\"/><queryTableField id=\"3\" dataBound=\"0\" tableColumnId=\"6\"/><queryTableField id=\"4\" name=\"消\" tableColumnId=\"7\"/></queryTableFields></queryTableRefresh></queryTable>"),
    );
    b.part(
        "xl/queryTables/queryTable2.xml",
        &format!("<queryTable {NS} name=\"範囲 Q\" connectionId=\"1\"><queryTableRefresh nextId=\"3\"><queryTableFields count=\"2\"><queryTableField id=\"1\" name=\"数\"/><queryTableField id=\"2\" name=\"日\"/></queryTableFields></queryTableRefresh></queryTable>"),
    );
    b.after = "<definedNames><definedName name=\"範囲_Q\" localSheetId=\"0\">Sheet1!$F$1:$G$2</definedName></definedNames>".into();
    b.linked(
        "connections",
        "connections.xml",
        &format!("<connections {NS}><connection id=\"1\" name=\"接\" type=\"5\"><dbPr connection=\"Provider=Microsoft.ACE.OLEDB.12.0;Data Source=C:\\a.accdb\" command=\"SELECT 1\"/></connection></connections>"),
    );
    let (ctx, l) = b.open();
    assert!(l.lost.is_empty(), "{:?}", l.lost);
    let all = vec![At::Table(0, 0), At::Range(0, 0)];
    assert_eq!(qtable::all(&l.book), all);
    let (l, lost) = round(&ctx, &l.book);
    assert!(lost.is_empty(), "{lost:?}");
    assert_eq!(qtable::all(&l.book), all);
    let q = l.book.sheets[0].tables[0].query.clone().unwrap();
    assert!(
        q.contains("deletedField name=\"消\"") && !q.contains("tableColumnId=\"7\""),
        "{q}"
    );
    assert!(matches!(
        qtable::origin(&l.book, all[0]),
        crate::pivot::outside::Origin::Db(_)
    ));
    let mut book = l.book;
    let t = |s: &str| Text(s.into());
    let rows = |n: usize| {
        vec![
            given("額", (0..n).map(|i| Num(i as f64 + 10.0)).collect()),
            given("店", (0..n).map(|i| t(&format!("店{i}"))).collect()),
        ]
    };
    let at = |b: &Workbook, r, c| b.sheets[0].get(&ctx, r, c).unwrap();
    // 伸ばすと、下のセルは行ごとずれる
    qtable::fill(&mut book, &ctx, all[0], &rows(5)).unwrap();
    crate::formula::recalc(&mut book, &ctx);
    assert_eq!(at(&book, 5, 0), Value::text("店4"));
    assert_eq!(at(&book, 5, 2), 28.0.into());
    assert_eq!(at(&book, 6, 0), Value::text("集計"));
    assert_eq!(at(&book, 6, 1), 60.0.into());
    assert_eq!(at(&book, 6, 2), Value::Empty);
    let below = (7..20).find(|r| at(&book, *r, 0) == Value::text("下"));
    assert!(below.is_some());
    // 縮める
    qtable::fill(&mut book, &ctx, all[0], &rows(1)).unwrap();
    crate::formula::recalc(&mut book, &ctx);
    let d = &book.sheets[0].tables[0];
    assert_eq!((d.table.r1, d.info[1].total.as_deref()), (2, Some("sum")));
    assert_eq!(at(&book, 2, 1), 10.0.into());
    assert_eq!(at(&book, 3, 0), Value::Empty);
    let two = [
        given("数", vec![Num(7.0), Num(8.0), Num(9.0)]),
        given("日", vec![Date(45000.0); 3]),
    ];
    qtable::fill(&mut book, &ctx, all[1], &two).unwrap();
    assert_eq!(qtable::place(&book, all[1]).unwrap().2.bottom, 3);
    assert_eq!(at(&book, 3, 5), 9.0.into());
    let look = book.sheets[0].styles.at(3, 6).num_fmt;
    assert_eq!(look.as_deref(), Some("yyyy/m/d"));
    // 列が足りなければ、何も変えない
    let before = at(&book, 1, 1);
    assert!(qtable::fill(&mut book, &ctx, all[0], &two).is_err());
    assert_eq!(at(&book, 1, 1), before);
    let (l, lost) = round(&ctx, &book);
    assert!(lost.is_empty(), "{lost:?}");
    assert_eq!(qtable::all(&l.book), all);
    let n = &l.book.sheets[0].names;
    let n = n.iter().find(|n| &*n.name == "ExternalData_1").unwrap();
    assert_eq!(&*n.formula.text, "=Sheet1!$A$1:$B$2");
}

/// ほかのアプリへのリンク（DDE・OLE）は、つながずに前の値と設定を残す。
#[test]
fn application_links_survive() {
    let mut b = Book::new(
        "<row r=\"1\"><c r=\"A1\"><f>[1]!'R1C1'</f><v>5</v></c><c r=\"B1\"><f>SUM([1]!many)</f><v>6</v></c><c r=\"C1\" t=\"str\"><f>[2]!'!S!R1'</f><v>え</v></c></row>",
    );
    b.linked(
        "externalLink",
        "externalLinks/externalLink1.xml",
        &format!("<externalLink {NS}><ddeLink ddeService=\"Excel\" ddeTopic=\"[b.xlsx]Q\"><ddeItems><ddeItem name=\"R1C1\" advise=\"1\"><values><value><val>5</val></value></values></ddeItem><ddeItem name=\"many\"><values rows=\"2\" cols=\"2\"><value><val>1</val></value><value><val>2</val></value><value><val>3</val></value><value t=\"nil\"><val/></value></values></ddeItem></ddeItems></ddeLink></externalLink>"),
    );
    b.linked(
        "externalLink",
        "externalLinks/externalLink2.xml",
        &format!("<externalLink {NS} xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" xmlns:x14=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\"><oleLink r:id=\"rId1\" progId=\"Word.Document.12\"><oleItems><mc:AlternateContent><mc:Choice Requires=\"x14\"><x14:oleItem name=\"!S!R1\"/></mc:Choice><mc:Fallback><oleItem name=\"!S!R1\"><values><value t=\"str\"><val>え</val></value></values></oleItem></mc:Fallback></mc:AlternateContent></oleItems></oleLink></externalLink>"),
    );
    b.part(
        "xl/externalLinks/_rels/externalLink2.xml.rels",
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject\" Target=\"file:///C:\\a\\d.docx\" TargetMode=\"External\"/></Relationships>",
    );
    b.after = "<externalReferences><externalReference r:id=\"rId2\"/><externalReference r:id=\"rId3\"/></externalReferences>".into();
    let (ctx, l) = b.open();
    assert!(l.lost.is_empty(), "{:?}", l.lost);
    let look = |mut b: Workbook| {
        b.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
        crate::formula::recalc(&mut b, &ctx);
        let at = |c| b.sheets[0].get(&ctx, 0, c).unwrap();
        assert_eq!(
            (at(0), at(1), at(2)),
            (5.0.into(), 6.0.into(), Value::text("え"))
        );
        assert_eq!(&*b.links[1].target, "file:///C:\\a\\d.docx");
        assert_eq!(
            &*b.sheets[0].formulas.cells[&(0, 0)].text,
            "='[Excel|_b.xlsx_Q]'!'R1C1'"
        );
        b
    };
    let (l, lost) = round(&ctx, &look(l.book));
    assert!(lost.is_empty(), "{lost:?}");
    assert!(l.lost.is_empty(), "{:?}", l.lost);
    let b = look(l.book);
    assert!(b.links[1].raw.as_ref().unwrap().contains("x14:oleItem"));
}

/// テーマの色は、テーマの色として書き戻す。直に書かれた色とは混ぜない。
#[test]
fn theme_colors_survive() {
    let mut b = Book::new(
        "<row r=\"1\"><c r=\"A1\" s=\"1\" t=\"str\"><v> rgb=\"FF4472C4\"</v></c><c r=\"B1\" s=\"2\"><v>1</v></c></row>",
    );
    b.linked(
        "styles",
        "styles.xml",
        &format!("<styleSheet {NS}><fonts count=\"3\"><font><sz val=\"11\"/><name val=\"A\"/></font><font><color theme=\"4\"/><sz val=\"11\"/><name val=\"A\"/></font><font><color rgb=\"FFED7D31\"/><sz val=\"11\"/><name val=\"A\"/></font></fonts><fills count=\"4\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill><fill><patternFill patternType=\"solid\"><fgColor theme=\"4\" tint=\"0.79998168889431442\"/></patternFill></fill><fill><patternFill patternType=\"solid\"><fgColor theme=\"5\"/></patternFill></fill></fills><borders count=\"1\"><border/></borders><cellStyleXfs count=\"1\"><xf/></cellStyleXfs><cellXfs count=\"3\"><xf/><xf fontId=\"1\" fillId=\"2\" applyFont=\"1\" applyFill=\"1\"/><xf fontId=\"2\" fillId=\"3\" applyFont=\"1\" applyFill=\"1\"/></cellXfs></styleSheet>"),
    );
    let (ctx, l) = b.open();
    let map = l.book.theme_colors.clone();
    // 直に書かれた色と同じになるもの（アクセント 2）は、つながない
    assert_eq!(map.len(), 2, "{map:?}");
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("t.xlsx");
    save(&ctx, &l.book, 0, &p, &mut |_, _| true).unwrap();
    let x = part(&p, "xl/styles.xml");
    assert!(x.contains("<color theme=\"4\"/>"), "{x}");
    assert!(x.contains("theme=\"4\" tint=\"0.799981688894314"), "{x}");
    assert!(x.contains("rgb=\"FFED7D31\""), "{x}");
    let (l, _) = round(&ctx, &l.book);
    // 標準の文字の色（テーマの 1）は、書くと必ず入る
    assert!(
        map.iter()
            .all(|(c, t)| l.book.theme_colors.get(c) == Some(t))
    );
    let text = l.book.sheets[0].get(&ctx, 0, 0).unwrap();
    assert_eq!(text, Value::text(" rgb=\"FF4472C4\""));
}

/// 同じブックを別の形式で保存したもの（`YY_SAME` に `基準=比べる側` を `;` で並べる）が、同じに読めること。
/// 違うところをすべて書き出す。
#[test]
fn other_formats_read_the_same() {
    let Ok(list) = std::env::var("YY_SAME") else {
        return;
    };
    let ctx = Context::for_tests();
    let mut bad = 0;
    for (a, b) in list.split(';').filter_map(|p| p.split_once('=')) {
        println!("## {b}");
        let read = |p: &str| open(&ctx, Path::new(p), &mut |_, _| true).unwrap();
        let (a, b) = (read(a), read(b));
        println!("  読まないもの: {:?} / {:?}", a.lost, b.lost);
        if let Ok(dir) = std::env::var("YY_SAME_OUT") {
            let n = std::fs::read_dir(&dir).unwrap().count();
            let to = Path::new(&dir).join(format!("{n:02}.xlsx"));
            save(&ctx, &b.book, 0, &to, &mut |_, _| true).unwrap();
        }
        let all = |b: &Workbook| {
            let mut out = facets(b, false);
            out.push((
                "計算の設定".into(),
                format!("{:?}{:?}", b.iterate, b.date_system),
            ));
            out.push(("ほかのブック".into(), format!("{:#?}", b.links)));
            for (i, s) in b.sheets.iter().enumerate() {
                let mut cells = String::new();
                let (rows, cols) = s.extent();
                for r in 0..rows.min(3000) {
                    for c in 0..cols.min(300) {
                        use std::fmt::Write as _;
                        let v = s.get(&ctx, r, c).unwrap();
                        let f = s.formula_at(r, c).map(|f| f.text.to_string());
                        let look = s.style_at(r, c);
                        writeln!(
                            cells,
                            "{r},{c}: {v:?} {f:?} {look:?} {:?}",
                            s.rich.get(&(r, c))
                        )
                        .unwrap();
                    }
                }
                out.push((format!("シート {} {} のセル", i + 1, s.name), cells));
                let x = &s.extra;
                out.push((
                    format!("シート {} の What-If", i + 1),
                    format!("{:#?}{:#?}", x.tables, x.scenarios),
                ));
                out.push((
                    format!("シート {} の部品", i + 1),
                    format!("{:#?}", x.vml.iter().map(|v| v.0).collect::<Vec<_>>()),
                ));
                out.push((
                    format!("シート {} の大きさ", i + 1),
                    format!(
                        "{:#?}{:#?}{:#?}{:#?}{:?}{:?}",
                        s.col_widths,
                        s.row_heights,
                        (&s.hidden_cols, &s.hidden_rows, &s.filtered_rows),
                        s.merges,
                        s.tab,
                        s.no_grid
                    ),
                ));
            }
            out
        };
        for (x, y) in all(&a.book).iter().zip(&all(&b.book)) {
            let diff = x.1.lines().zip(y.1.lines()).filter(|(p, q)| p != q);
            for (p, q) in diff.take(6) {
                bad += 1;
                println!("  {}\n    前: {p}\n    後: {q}", x.0);
            }
            if x.1.lines().count() != y.1.lines().count() {
                bad += 1;
                println!("  {} の長さが違う", x.0);
            }
        }
    }
    assert_eq!(bad, 0);
}

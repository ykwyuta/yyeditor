//! 本物の Excel（日本語版・Microsoft 365）の答えとの突き合わせと、テーブル・3 次元の参照。
//!
//! `excel.tsv` は、前半がセルの値、空行のあとが式と Excel の答え。

use super::*;

fn e(x: Error) -> Val {
    Val::Err(x)
}

fn data() -> (Mem, Vec<(&'static str, &'static str)>) {
    let (cells, list) = include_str!("excel.tsv").split_once("\n\n").unwrap();
    let mut g = Mem::new();
    for l in cells.lines() {
        let (a, v) = l.split_once('\t').unwrap();
        g.set(0, a, v.parse().map_or_else(|_| t(v), n));
    }
    (
        g,
        list.lines().map(|l| l.split_once('\t').unwrap()).collect(),
    )
}

fn ask(g: &dyn Grid, sheet: usize, row: u64, col: u32, f: &str) -> Val {
    let e = parse(f).unwrap_or_else(|e| panic!("{f}: {e}"));
    eval(
        &e,
        &Context {
            grid: g,
            sheet,
            sys: DateSystem::D1900,
            cache: None,
            offset: 0,
            row,
            col,
            now: None,
            scope: None,
            depth: 0,
        },
    )
}

fn same(got: &Val, want: &str) -> bool {
    match (got, want.parse::<f64>()) {
        (Val::Num(x), Ok(w)) => (x - w).abs() <= 1e-9 * w.abs().max(1e-300),
        (Val::Empty, Ok(w)) => w == 0.0,
        (Val::Text(s), _) => **s == *want,
        (Val::Bool(b), _) => want == if *b { "TRUE" } else { "FALSE" },
        (Val::Err(e), _) => e.text() == want,
        _ => false,
    }
}

#[test]
fn functions_match_excel() {
    let (g, list) = data();
    assert!(list.len() > 300);
    let mut bad = Vec::new();
    for (f, want) in list {
        let got = ask(&g, 0, 30, 30, f);
        // 配列は `行数x列数~値|値|…`
        let ok = match &got {
            Val::Array(a) => want
                .strip_prefix(&format!("{}x{}~", a.rows, a.cols))
                .is_some_and(|w| {
                    let w: Vec<&str> = w.split('|').collect();
                    w.len() == a.data.len() && a.data.iter().zip(w).all(|(v, w)| same(v, w))
                }),
            v => same(v, want),
        };
        if !ok {
            bad.push(format!("{f}: {got:?} / Excel {want}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// 表1 は Sheet1 の B3:E7（見出し・集計の行を含む）。
struct Tables(Mem, Table);

impl Grid for Tables {
    fn sheet(&self, name: &str) -> Option<usize> {
        self.0.sheet(name)
    }
    fn get(&self, sheet: usize, row: u64, col: u32) -> Val {
        self.0.get(sheet, row, col)
    }
    fn used(&self, sheet: usize) -> (u64, u32) {
        self.0.used(sheet)
    }
    fn table(&self, name: &str) -> Option<(usize, &Table)> {
        eq_text(name, &self.1.name).then_some((0, &self.1))
    }
    fn table_at(&self, sheet: usize, row: u64, col: u32) -> Option<&Table> {
        (sheet == 0 && self.1.contains(row, col)).then_some(&self.1)
    }
}

fn tables() -> Tables {
    let mut g = Mem::new();
    for (r, row) in [
        ["品名", "単価", "数量", "a'b [#1]"],
        ["りんご", "100", "3", "x"],
        ["みかん", "50", "10", "y"],
        ["もも", "300", "2", "z"],
        ["集計", "", "15", "3"],
    ]
    .iter()
    .enumerate()
    {
        for (c, v) in row.iter().enumerate() {
            if !v.is_empty() {
                let at = format!("{}{}", ["B", "C", "D", "E"][c], r + 3);
                g.set(0, &at, v.parse().map_or_else(|_| t(v), n));
            }
        }
    }
    Tables(
        g,
        Table {
            name: "表1".into(),
            r0: 2,
            c0: 1,
            r1: 6,
            header: true,
            totals: true,
            columns: ["品名", "単価", "数量", "a'b [#1]"].map(Arc::from).to_vec(),
        },
    )
}

#[test]
fn table_references() {
    let g = tables();
    let at = |f: &str, row: u64| ask(&g, 0, row, 8, f);
    for (f, want) in [
        ("=SUM(表1[数量])", n(15.0)),
        ("=SUM(表1)", n(465.0)),
        ("=表1[[#見出し],[単価]]", t("単価")),
        ("=表1[[#Totals],[数量]]", n(15.0)),
        ("=COUNTA(表1[[#All],[品名]:[単価]])", n(9.0)),
        ("=ROWS(表1[[#Headers],[#Data],[品名]])", n(4.0)),
        ("=ROWS(表1[[#Data],[#Totals]])", n(4.0)),
        (
            "=表1[a''b '['#1']]",
            arr(3, 1, vec![t("x"), t("y"), t("z")]),
        ),
        ("=SUM(INDIRECT(\"表1[単価]\"))", n(450.0)),
        ("=SUM(表1[単価]:表1[数量])", n(465.0)),
        ("=表1[ない列]", e(Error::Ref)),
        ("=表2[単価]", e(Error::Ref)),
    ] {
        assert_eq!(at(f, 20), want, "{f}");
    }
    assert_eq!(at("=表1[@単価]*表1[@数量]", 4), n(500.0));
    assert_eq!(at("=表1[@単価]", 2), e(Error::Value));
    assert_eq!(ask(&g, 1, 4, 1, "=表1[@単価]"), e(Error::Value));
    // テーブルの中では名前を省ける
    assert_eq!(ask(&g, 0, 3, 4, "=[@単価]+1"), n(101.0));
    assert_eq!(at("=[@単価]", 3), e(Error::Value));
    // 書き方: 画面と `.xlsx`
    for (s, ui, file) in [
        (
            "=表1[[#This Row],[単価]]",
            "=表1[@単価]",
            "表1[[#This Row],[単価]]",
        ),
        (
            "=表1[@[単 価]:[数量]]",
            "=表1[@[単 価]:[数量]]",
            "表1[[#This Row],[単 価]:[数量]]",
        ),
        ("=表1[]", "=表1", "表1[]"),
        ("=表1[@]", "=表1[@]", "表1[#This Row]"),
        ("=表1[ [単価] ]", "=表1[単価]", "表1[単価]"),
    ] {
        let e = parse(s).unwrap();
        assert_eq!(formula_text(&e), ui, "{s}");
        assert_eq!(for_file(&e, true, &|_| false).unwrap(), file, "{s}");
    }
    for s in [
        "=表1[",
        "=表1[]]",
        "=表1[#Foo]",
        "=表1[[#All],[#Data]]",
        "=表1[a[b]]",
        "=表1['",
    ] {
        assert!(parse(s).is_err(), "{s}");
    }
    // まとめて計算しても同じ
    let ex = parse("=表1[@単価]*表1[@数量]+表1[[#Totals],[数量]]").unwrap();
    let cx = Context {
        grid: &g,
        sheet: 0,
        sys: DateSystem::D1900,
        cache: None,
        offset: 0,
        row: 3,
        col: 8,
        now: None,
        scope: None,
        depth: 0,
    };
    let mut out = Vec::new();
    eval_rows(&ex, &cx, 4, &mut |_, v| out.push(v));
    assert_eq!(out, [n(315.0), n(515.0), n(615.0), e(Error::Value)]);
    out.clear();
    eval_rows(&ex, &cx, 3, &mut |_, v| out.push(v));
    assert_eq!(out, [n(315.0), n(515.0), n(615.0)]);
}

#[test]
fn references_over_sheets() {
    let mut g = Mem::new();
    g.sheets = ["Sheet1", "S 2", "Sheet3"]
        .map(|s| (s.to_string(), Default::default()))
        .to_vec();
    for s in 0..3 {
        for r in 0..2 {
            g.set(s, &format!("A{}", r + 1), n(((s + 1) * 10 + r + 1) as f64));
        }
    }
    let at = |f: &str| ask(&g, 0, 9, 9, f);
    let r = "Sheet1:Sheet3!A1:A2";
    for (f, want) in [
        ("SUM(#)", n(129.0)),
        ("SUM(#,1)", n(130.0)),
        ("AVERAGE(#)", n(21.5)),
        ("LARGE(#,2)", n(31.0)),
        ("RANK(12,#)", n(5.0)),
        ("TEXTJOIN(\",\",TRUE,#)", t("11,12,21,22,31,32")),
        ("LET(x,#,SUM(x))", n(129.0)),
        ("SUM('Sheet3:Sheet1'!A1)", n(63.0)),
        ("SUM('Sheet1:S 2'!A1)", n(32.0)),
        ("SUM(Sheet1:Sheet1!A1)", n(11.0)),
        ("SUM(Sheet1:Sheet9!A1)", e(Error::Ref)),
        ("#", e(Error::Ref)),
        ("#+1", e(Error::Ref)),
        ("ABS(#)", e(Error::Ref)),
        ("COUNTIF(#,12)", e(Error::Value)),
        ("ROWS(#)", e(Error::Value)),
        ("INDEX(#,1)", e(Error::Value)),
        ("IFERROR(#,5)", n(5.0)),
        (
            "HSTACK(#)",
            arr(2, 3, [11, 21, 31, 12, 22, 32].map(|x| n(x.into())).to_vec()),
        ),
    ] {
        let f = format!("={}", f.replace('#', r));
        assert_eq!(at(&f), want, "{f}");
    }
    let e = parse("=SUM(Sheet1:Sheet3!A1,'S 2:Sheet3'!B2)").unwrap();
    assert_eq!(formula_text(&e), "=SUM(Sheet1:Sheet3!A1,'S 2:Sheet3'!B2)");
    // その名前のシートがなければ、両端の名前を付け替える
    let map = |n: &str| match n {
        "S 2" => Some(Arc::from("二")),
        n => (!n.contains(':')).then(|| Arc::from(n)),
    };
    assert_eq!(
        formula_text(&rename_sheets(&e, &map)),
        "=SUM(Sheet1:Sheet3!A1,二:Sheet3!B2)"
    );
    // ほかのブック
    for s in [
        "=[Book2.xlsx]Sheet1!A1+1",
        "='[Book 2.xlsx]売上 1'!$A$1:$B$2",
        "='[Book 2.xlsx]'!率*2",
        "=[1]Sheet1!A1",
        "=SUM('[1]a:b'!A1)",
    ] {
        let e = parse(s).unwrap();
        assert_eq!(formula_text(&e), s);
        assert!(!evaluable(&e, &|_| false), "{s}");
        assert!(evaluable(&e, &|n| n.starts_with('[')), "{s}");
    }
    let e = parse("='C:\\x\\[Book2.xlsx]Sheet1'!A1").unwrap();
    assert_eq!(formula_text(&e), "=[Book2.xlsx]Sheet1!A1");
}

#[test]
fn reference_marks_skip_table_columns() {
    let marks = |f: &str| -> Vec<(Option<String>, String)> {
        refs_in(f)
            .into_iter()
            .map(|r| (r.sheet, area_text(&r.area)))
            .collect()
    };
    let one = |s: &str| (Some(s.to_owned()), "A1".to_owned());
    assert_eq!(
        marks("=表1[A1]+[@B2]+表1[[#This Row],[C3]]+D4"),
        [(None, "D4".into())]
    );
    assert_eq!(
        marks("=売上!A1+Sheet1:Sheet3!A1"),
        [one("売上"), one("Sheet1:Sheet3")]
    );
    assert_eq!(marks("=[Book2.xlsx]Sheet1!A1"), [one("[Book2.xlsx]Sheet1")]);
    assert_eq!(marks("='[B 2.xlsx]'!率+[1]!AB12"), []);
    assert!(!typing("=表1[S", 5).can_ref && typing("=表1[S", 5).word.is_none());
    assert_eq!(typing("=SUM(表1[a,b],", 13).call, Some(("SUM".into(), 1)));
}

#[test]
fn reference_operators_and_file_forms() {
    let mut g = Mem::new();
    for r in 0..3 {
        for (c, name) in ["A", "B", "C"].iter().enumerate() {
            g.set(0, &format!("{name}{}", r + 1), n((r * 3 + c) as f64));
        }
    }
    for (f, want) in [
        ("=SUM((A1:A2,C1:C2))", n(10.0)),
        ("=AREAS((A1:B2,C3))", n(2.0)),
        ("=SUM(A1:B2 B1:C3)", n(5.0)),
        ("=A1:A2 C1:C2", e(Error::Null)),
        ("=ROWS(A:.A)", n(3.0)),
        ("=EUROCONVERT(100,\"DEM\",\"EUR\")", n(51.13)),
        ("=EUROCONVERT(1,\"eur\",\"ITL\")", n(1936.0)),
        ("=EUROCONVERT(1,\"USD\",\"EUR\")", e(Error::Value)),
        ("=CONVERT(A:A,\"m\",\"cm\")", e(Error::Value)),
        // 外部への接続が要る関数は計算しない
        (
            "=IFERROR(WEBSERVICE(\"http://example.invalid/\"),1)",
            n(1.0),
        ),
        ("=CUBEVALUE(\"x\",\"y\")", e(Error::NA)),
    ] {
        assert_eq!(ask(&g, 0, 9, 9, f), want, "{f}");
    }
    for (s, file) in [
        ("=SUM((A1:A2,C1:C2))", "SUM((A1:A2,C1:C2))"),
        ("=SUM(A1:B2 B1:C3)", "SUM(A1:B2 B1:C3)"),
        (
            "=GROUPBY(A1:A3,B1:B3,SUM)",
            "_xlfn.GROUPBY(A1:A3,B1:B3,_xleta.SUM)",
        ),
        (
            "=FORECAST.ETS(4,A1:A3,B1:B3)",
            "_xlfn.FORECAST.ETS(4,A1:A3,B1:B3)",
        ),
        ("=WEBSERVICE(A1)", "_xlfn.WEBSERVICE(A1)"),
        ("=CUBEVALUE(A1,B1)", "CUBEVALUE(A1,B1)"),
        ("=ISO.CEILING(A1)", "ISO.CEILING(A1)"),
    ] {
        let e = parse(s).unwrap();
        assert_eq!(formula_text(&e), s);
        assert_eq!(for_file(&e, true, &|_| false).unwrap(), file, "{s}");
        assert_eq!(formula_text(&parse_file(file)), s, "{s}");
    }
    for s in ["=WEBSERVICE(A1)&\"x\"", "=RTD(A1,B1,C1)", "=IMAGE(A1)"] {
        assert!(!evaluable(&parse(s).unwrap(), &|_| true), "{s}");
    }
}

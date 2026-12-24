use std::collections::BTreeMap;

use yy_numfmt::DateSystem;

use super::*;

/// シートの名前と、（行, 列）→ 値。
type MemSheet = (String, BTreeMap<(u64, u32), Val>);

/// メモリ上の格子。
struct Mem {
    sheets: Vec<MemSheet>,
    cache: Cache,
}

impl Mem {
    fn new() -> Mem {
        Mem {
            sheets: vec![("Sheet1".into(), BTreeMap::new())],
            cache: Cache::default(),
        }
    }

    /// `A1` の形で値を入れる。
    fn set(&mut self, sheet: usize, cell: &str, v: Val) {
        let Ok(Expr::Ref(r)) = parse(cell) else {
            panic!("{cell}");
        };
        self.sheets[sheet].1.insert((r.area.r0, r.area.c0), v);
    }

    fn eval(&self, f: &str) -> Val {
        let e = parse(f).unwrap_or_else(|e| panic!("{f}: {e}"));
        eval(
            &e,
            &Context {
                grid: self,
                sheet: 0,
                sys: DateSystem::D1900,
                cache: Some(&self.cache),
                offset: 0,
                row: 0,
                col: 0,
                now: None,
                scope: None,
                depth: 0,
            },
        )
    }
}

impl Grid for Mem {
    fn sheet(&self, name: &str) -> Option<usize> {
        self.sheets.iter().position(|s| eq_text(&s.0, name))
    }

    fn get(&self, sheet: usize, row: u64, col: u32) -> Val {
        self.sheets[sheet]
            .1
            .get(&(row, col))
            .cloned()
            .unwrap_or_default()
    }

    fn used(&self, sheet: usize) -> (u64, u32) {
        let m = &self.sheets[sheet].1;
        (
            m.keys().map(|k| k.0 + 1).max().unwrap_or(0),
            m.keys().map(|k| k.1 + 1).max().unwrap_or(0),
        )
    }
}

fn n(x: f64) -> Val {
    Val::Num(x)
}
fn t(s: &str) -> Val {
    Val::text(s)
}
fn arr(rows: usize, cols: usize, v: Vec<Val>) -> Val {
    Val::Array(Arc::new(Array::new(rows, cols, v)))
}

mod excel;
mod ext;
mod refs;

#[test]
fn parses_and_prints() {
    for (src, want) in [
        ("=1+2*3", "=1+2*3"),
        ("=-2^2", "=-2^2"),
        (
            "=SUMIFS($C:$C,A:A,\"東京\",B2:B10,\">=\"&D1)",
            "=SUMIFS($C:$C,A:A,\"東京\",B2:B10,\">=\"&D1)",
        ),
        (
            "=xlookup(A1,Sheet2!A:A,'売上 2026'!B:C,,1)",
            "=XLOOKUP(A1,Sheet2!A:A,'売上 2026'!B:C,,1)",
        ),
        ("= ( 1 + 2 ) % ", "=(1+2)%"),
        ("={1,2;3,4}", "={1,2;3,4}"),
        ("=\"a\"\"b\"&TRUE", "=\"a\"\"b\"&TRUE"),
        ("=1:3", "=1:3"),
        ("=B3:A1", "=A1:B3"),
        ("=#N/A", "=#N/A"),
    ] {
        let e = parse(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        assert_eq!(print::formula_text(&e), want, "{src}");
    }
    assert!(parse("=1+").is_err());
    assert!(parse("=(1").is_err());
    assert!(parse("=SUM(1,2").is_err());
    assert!(matches!(
        parse("=FOO(1)"),
        Ok(Expr::Call(Func::Unknown(_), _))
    ));
}

#[test]
fn arithmetic_like_excel() {
    let mut g = Mem::new();
    g.set(0, "A1", n(2.0));
    g.set(0, "A2", t("3"));
    g.set(0, "A3", t("abc"));
    g.set(0, "A4", Val::Bool(true));
    assert_eq!(g.eval("=-2^2"), n(4.0));
    assert_eq!(g.eval("=2^3^2"), n(64.0));
    assert_eq!(g.eval("=1+2*3-4/2"), n(5.0));
    assert_eq!(g.eval("=A1+A2"), n(5.0));
    assert_eq!(g.eval("=A1*A4"), n(2.0));
    assert_eq!(g.eval("=A1+A3"), Val::Err(Error::Value));
    assert_eq!(g.eval("=A1/0"), Val::Err(Error::Div0));
    assert_eq!(g.eval("=A9+1"), n(1.0));
    assert_eq!(g.eval("=50%"), n(0.5));
    assert_eq!(g.eval("=0.1+0.2=0.3"), Val::Bool(true));
    assert_eq!(g.eval("=\"b\">\"A\""), Val::Bool(true));
    assert_eq!(g.eval("=\"abc\"=\"ABC\""), Val::Bool(true));
    assert_eq!(g.eval("=1<\"a\""), Val::Bool(true));
    assert_eq!(g.eval("=A1&\"-\"&A4&1.5"), t("2-TRUE1.5"));
    assert_eq!(g.eval("=\"2026/10/7\"+1"), n(46303.0));
    assert_eq!(g.eval("=FOO(1)"), Val::Err(Error::Name));
    assert_eq!(g.eval("=Nope!A1"), Val::Err(Error::Ref));
    // 範囲どうしは要素ごと
    g.set(0, "B1", n(10.0));
    g.set(0, "B2", n(20.0));
    assert_eq!(g.eval("=A1:A2*B1:B2"), arr(2, 1, vec![n(20.0), n(60.0)]));
    assert_eq!(
        g.eval("={1,2}+{10;20}"),
        arr(2, 2, vec![n(11.0), n(12.0), n(21.0), n(22.0)])
    );
    assert_eq!(
        g.eval("=ABS({-1,2,-3})"),
        arr(1, 3, vec![n(1.0), n(2.0), n(3.0)])
    );
}

#[test]
fn product_and_abs() {
    let mut g = Mem::new();
    g.set(0, "A1", n(2.0));
    g.set(0, "A2", t("3"));
    g.set(0, "A3", n(4.0));
    g.set(0, "A4", Val::Bool(true));
    assert_eq!(g.eval("=PRODUCT(A1:A4)"), n(8.0));
    assert_eq!(g.eval("=PRODUCT(A1:A4,\"3\",TRUE)"), n(24.0));
    assert_eq!(g.eval("=PRODUCT(A2)"), n(0.0));
    assert_eq!(g.eval("=PRODUCT(\"x\")"), Val::Err(Error::Value));
    assert_eq!(g.eval("=ABS(-A3)"), n(4.0));
    assert_eq!(g.eval("=ABS(\"-5\")"), n(5.0));
}

#[test]
fn sum_and_count() {
    let mut g = Mem::new();
    g.set(0, "A1", n(2.0));
    g.set(0, "A2", t("3"));
    g.set(0, "A3", n(4.0));
    g.set(0, "A4", Val::Bool(true));
    g.set(0, "B1", n(10.0));
    g.set(0, "B3", n(0.5));
    // 範囲の中の文字列・真偽値・空は無視
    assert_eq!(g.eval("=SUM(A1:A4)"), n(6.0));
    assert_eq!(g.eval("=SUM(A1:B4)"), n(16.5));
    assert_eq!(g.eval("=SUM(A:A)"), n(6.0));
    assert_eq!(g.eval("=SUM(A2)"), n(0.0));
    // 直接書いた値は数値に変える
    assert_eq!(g.eval("=SUM(A1,\"3\",TRUE,1.5)"), n(7.5));
    assert_eq!(g.eval("=SUM(\"x\")"), Val::Err(Error::Value));
    assert_eq!(g.eval("=SUM({1,2;3,4})"), n(10.0));
    // 演算では文字列の数値も数値になる（"3"*2 = 6）
    assert_eq!(g.eval("=SUM(A1:A3*2)"), n(18.0));
    assert_eq!(g.eval("=SUM()"), Val::Err(Error::Value));
    // エラーは伝える
    g.set(0, "C1", Val::Err(Error::Div0));
    assert_eq!(g.eval("=SUM(C1:C2)"), Val::Err(Error::Div0));
    // COUNT: 範囲の中は数値だけ、直接書いた値は数値・真偽値・数値の文字列
    assert_eq!(g.eval("=COUNT(A1:A4)"), n(2.0));
    assert_eq!(g.eval("=COUNT(A1:C4)"), n(4.0));
    assert_eq!(g.eval("=COUNT(A:A,B:B)"), n(4.0));
    assert_eq!(g.eval("=COUNT(1,\"2\",\"x\",TRUE)"), n(3.0));
    assert_eq!(g.eval("=COUNT(C1)"), n(0.0));
    assert_eq!(g.eval("=COUNT(D1:D9)"), n(0.0));
    // 式の中で
    assert_eq!(g.eval("=SUM(A1:A4)/COUNT(A1:A4)"), n(3.0));
    assert_eq!(g.eval("=sum(a1,a3)"), n(6.0));
}

fn sales() -> Mem {
    let mut g = Mem::new();
    let rows = [
        ("地域", "店", "売上"),
        ("東京", "新宿店", "100"),
        ("大阪", "梅田店", "200"),
        ("tokyo", "渋谷", "300"),
        ("東京", "銀座店", "x"),
        ("名古屋", "栄店", "50"),
        ("", "空店", "7"),
    ];
    for (i, (a, b, c)) in rows.iter().enumerate() {
        let r = i + 1;
        if !a.is_empty() {
            g.set(0, &format!("A{r}"), t(a));
        }
        g.set(0, &format!("B{r}"), t(b));
        let v = c.parse::<f64>().map(n).unwrap_or_else(|_| t(c));
        g.set(0, &format!("C{r}"), v);
    }
    g
}

#[test]
fn sumifs_countifs() {
    let g = sales();
    assert_eq!(g.eval("=SUMIFS(C:C,A:A,\"東京\")"), n(100.0));
    assert_eq!(g.eval("=SUMIFS(C:C,A:A,\"Tokyo\")"), n(300.0));
    assert_eq!(g.eval("=SUMIFS(C2:C7,C2:C7,\">=100\")"), n(600.0));
    assert_eq!(g.eval("=SUMIFS(C:C,B:B,\"*店\",C:C,\"<>50\")"), n(307.0));
    assert_eq!(g.eval("=COUNTIFS(B:B,\"??店\")"), n(3.0));
    assert_eq!(g.eval("=COUNTIFS(A2:A7,\"\")"), n(1.0));
    assert_eq!(g.eval("=COUNTIFS(A2:A7,\"<>\")"), n(5.0));
    assert_eq!(g.eval("=COUNTIFS(C2:C7,100)"), n(1.0));
    assert_eq!(g.eval("=COUNTIFS(A:A,\"東京\",C:C,\">\"&99)"), n(1.0));
    assert_eq!(
        g.eval("=SUMIFS(C2:C7,A2:A6,\"東京\")"),
        Val::Err(Error::Value)
    );
    // 条件が配列ならスピル
    assert_eq!(
        g.eval("=COUNTIFS(A:A,{\"東京\",\"大阪\"})"),
        arr(1, 2, vec![n(2.0), n(1.0)])
    );
    // 文字列の数値も等しいに合う
    let mut h = Mem::new();
    h.set(0, "A1", t("100"));
    h.set(0, "A2", n(100.0));
    h.set(0, "A3", t("2026/10/1"));
    assert_eq!(h.eval("=COUNTIFS(A1:A3,\"100\")"), n(2.0));
    assert_eq!(h.eval("=COUNTIFS(A1:A3,\">50\")"), n(1.0));
}

#[test]
fn xlookup_modes() {
    let mut g = sales();
    assert_eq!(g.eval("=XLOOKUP(\"大阪\",A:A,B:B)"), t("梅田店"));
    assert_eq!(g.eval("=XLOOKUP(\"東京\",A:A,B:B,,0,-1)"), t("銀座店"));
    assert_eq!(g.eval("=XLOOKUP(\"札幌\",A:A,B:B)"), Val::Err(Error::NA));
    assert_eq!(g.eval("=XLOOKUP(\"札幌\",A:A,B:B,\"なし\")"), t("なし"));
    assert_eq!(g.eval("=XLOOKUP(\"名*\",A:A,C:C,,2)"), n(50.0));
    assert_eq!(
        g.eval("=XLOOKUP(\"大阪\",A:A,B:C)"),
        arr(1, 2, vec![t("梅田店"), n(200.0)])
    );
    assert_eq!(
        g.eval("=XLOOKUP(\"大阪\",A:A,B1:B3)"),
        Val::Err(Error::Value)
    );
    // 近似一致・二分探索
    for (i, v) in [10.0, 20.0, 30.0, 40.0].iter().enumerate() {
        g.set(0, &format!("E{}", i + 1), n(*v));
        g.set(0, &format!("F{}", i + 1), t(&format!("r{}", i + 1)));
    }
    assert_eq!(g.eval("=XLOOKUP(25,E1:E4,F1:F4,,-1)"), t("r2"));
    assert_eq!(g.eval("=XLOOKUP(25,E1:E4,F1:F4,,1)"), t("r3"));
    assert_eq!(g.eval("=XLOOKUP(25,E1:E4,F1:F4)"), Val::Err(Error::NA));
    assert_eq!(g.eval("=XLOOKUP(30,E1:E4,F1:F4,,0,2)"), t("r3"));
    assert_eq!(g.eval("=XLOOKUP(25,E1:E4,F1:F4,,-1,2)"), t("r2"));
    assert_eq!(g.eval("=XLOOKUP(25,E1:E4,F1:F4,,1,2)"), t("r3"));
    assert_eq!(g.eval("=XLOOKUP(5,E1:E4,F1:F4,,-1,2)"), Val::Err(Error::NA));
    // 横
    assert_eq!(g.eval("=XLOOKUP(\"売上\",A1:C1,A2:C2)"), n(100.0));
    // 検索値が配列
    assert_eq!(
        g.eval("=XLOOKUP({20;40},E1:E4,F1:F4)"),
        arr(2, 1, vec![t("r2"), t("r4")])
    );
}

#[test]
fn text_functions() {
    let mut g = Mem::new();
    g.set(0, "A1", t("a"));
    g.set(0, "A2", n(1.5));
    g.set(0, "B1", Val::Bool(false));
    assert_eq!(g.eval("=CONCAT(A1:B2,\"!\")"), t("aFALSE1.5!"));
    assert_eq!(g.eval("=CONCATENATE(\"x\",A2)"), t("x1.5"));
    assert_eq!(g.eval("=TEXTJOIN(\",\",TRUE,A1:B2)"), t("a,FALSE,1.5"));
    assert_eq!(g.eval("=TEXTJOIN(\",\",FALSE,A1:B2)"), t("a,FALSE,1.5,"));
    assert_eq!(g.eval("=TEXTJOIN({\"-\",\"+\"},TRUE,1,2,3)"), t("1-2+3"));
    assert_eq!(
        g.eval("=TEXTSPLIT(\"a,b,,c\",\",\")"),
        arr(1, 4, vec![t("a"), t("b"), t(""), t("c")])
    );
    assert_eq!(
        g.eval("=TEXTSPLIT(\"a,b,,c\",\",\",,TRUE)"),
        arr(1, 3, vec![t("a"), t("b"), t("c")])
    );
    assert_eq!(
        g.eval("=TEXTSPLIT(\"a=1;b=2;c\",\"=\",\";\")"),
        arr(
            3,
            2,
            vec![t("a"), t("1"), t("b"), t("2"), t("c"), Val::Err(Error::NA)]
        )
    );
    assert_eq!(
        g.eval("=TEXTSPLIT(\"1x2X3\",\"x\",,,1,\"-\")"),
        arr(1, 3, vec![t("1"), t("2"), t("3")])
    );
    assert_eq!(
        g.eval("=TEXTSPLIT(\"a b-c\",{\" \",\"-\"})"),
        arr(1, 3, vec![t("a"), t("b"), t("c")])
    );
    assert_eq!(
        g.eval("=TEXTSPLIT(\"abc\",\",\")"),
        arr(1, 1, vec![t("abc")])
    );
    assert_eq!(g.eval("=\"a\"&#N/A"), Val::Err(Error::NA));
}

#[test]
fn wildcards() {
    assert!(wildcard_match("東*", "東京"));
    assert!(wildcard_match("??店", "新宿店"));
    assert!(!wildcard_match("??店", "新宿駅店"));
    assert!(wildcard_match("*~**", "a*b"));
    assert!(!wildcard_match("*~**", "ab"));
    assert!(wildcard_match("A*C", "abbbc"));
}

/// 索引・まとめた計算を使う格子（中身は `Mem` と同じ）。
struct Fast<'a>(&'a Mem);

impl Grid for Fast<'_> {
    fn sheet(&self, name: &str) -> Option<usize> {
        self.0.sheet(name)
    }
    fn get(&self, sheet: usize, row: u64, col: u32) -> Val {
        self.0.get(sheet, row, col)
    }
    fn used(&self, sheet: usize) -> (u64, u32) {
        self.0.used(sheet)
    }
    fn exact_index(
        &self,
        sheet: usize,
        col: u32,
        rows: std::ops::Range<u64>,
    ) -> Option<Arc<ExactIndex>> {
        Some(Arc::new(ExactIndex::build(self, sheet, col, rows)))
    }
    fn stable(&self, _: usize, _: &Area) -> bool {
        true
    }
}

#[test]
fn indexes_and_batches_match_plain_evaluation() {
    let mut g = Mem::new();
    let mut x: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = move |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % n
    };
    let cities = ["東京", "大阪", "TOKYO", "tokyo", "名古屋", "", "100"];
    for r in 1..=400 {
        let c = cities[next(cities.len() as u64) as usize];
        if !c.is_empty() {
            g.set(0, &format!("A{r}"), t(c));
        }
        g.set(0, &format!("B{r}"), n(next(5) as f64));
        if next(10) == 0 {
            g.set(0, &format!("C{r}"), t("x"));
        } else {
            g.set(0, &format!("C{r}"), n(next(1000) as f64));
        }
        g.set(0, &format!("D{r}"), n(r as f64 * 3.0));
    }
    let fast = Fast(&g);
    let cache = Cache::default();
    let mut formulas = Vec::new();
    for c in ["東京", "tokyo", "大阪", "名古屋", "", "100", "札幌"] {
        for b in 0..5 {
            formulas.push(format!("=SUMIFS(C:C,A:A,\"{c}\",B:B,{b})"));
            formulas.push(format!("=COUNTIFS(A1:A400,\"{c}\",B1:B400,\"{b}\")"));
        }
        formulas.push(format!("=XLOOKUP(\"{c}\",A:A,D:D,\"なし\")"));
        formulas.push(format!("=XLOOKUP(\"{c}\",A:A,D:D,,0,-1)"));
    }
    for k in [3.0, 30.0, 1200.0, 1201.0] {
        formulas.push(format!("=XLOOKUP({k},D:D,B:B)"));
    }
    for f in &formulas {
        let e = parse(f).unwrap();
        let plain = eval(
            &e,
            &Context {
                grid: &g,
                sheet: 0,
                sys: DateSystem::D1900,
                cache: None,
                offset: 0,
                row: 0,
                col: 0,
                now: None,
                scope: None,
                depth: 0,
            },
        );
        // まとめた計算は 2 回目から使われるので 2 回ずつ
        for _ in 0..2 {
            let quick = eval(
                &e,
                &Context {
                    grid: &fast,
                    sheet: 0,
                    sys: DateSystem::D1900,
                    cache: Some(&cache),
                    offset: 0,
                    row: 0,
                    col: 0,
                    now: None,
                    scope: None,
                    depth: 0,
                },
            );
            assert_eq!(quick, plain, "{f}");
        }
    }
}

#[test]
fn shared_rows_match_per_row_evaluation() {
    let mut g = Mem::new();
    for r in 1..=300 {
        g.set(0, &format!("A{r}"), n(r as f64 - 150.0));
        if r % 7 != 0 {
            g.set(0, &format!("B{r}"), t(&format!("x{r}")));
        }
        g.set(0, &format!("C{r}"), n((r % 5) as f64));
    }
    g.set(0, "E1", n(10.0));
    for f in [
        "=A2*C2+$E$1",
        "=ABS(A2)&\"-\"&B2",
        "=CONCAT(B2,\":\",C2)",
        "=A2/C2",
        "=A1+A3-50%",
        "=SUMIFS(A:A,C:C,C2)",
        "=XLOOKUP(C2,C1:C5,A1:A5)",
        "=A2>0",
    ] {
        let e = parse(f).unwrap();
        let cx = Context {
            grid: &g,
            sheet: 0,
            sys: DateSystem::D1900,
            cache: None,
            offset: 0,
            row: 0,
            col: 0,
            now: None,
            scope: None,
            depth: 0,
        };
        let mut got = Vec::new();
        eval_rows(&e, &cx, 250, &mut |i, v| {
            assert_eq!(i as usize, got.len());
            got.push(v);
        });
        for (i, v) in got.iter().enumerate() {
            // 1 行ずつ、ずらした式を評価したものと同じ
            let want = eval(&shift(&e, i as i64), &cx);
            let want = match want {
                Val::Array(a) => a.data[0].clone(),
                v => v,
            };
            assert_eq!(*v, want, "{f} row {i}");
        }
    }
    assert_eq!(
        formula_text(&shift(
            &parse("=A2+$B$1+B$2+SUMIFS(C:C,D2:D9,1)").unwrap(),
            3
        )),
        "=A5+$B$1+B$2+SUMIFS(C:C,D5:D12,1)"
    );
    assert_eq!(formula_text(&shift(&parse("=A2").unwrap(), -5)), "=#REF!");
    let Expr::Ref(r) = parse("=B2:B4").unwrap() else {
        panic!()
    };
    let s = spread(&r.area, 10);
    assert_eq!((s.r0, s.r1), (1, 12));
}

#[test]
fn shared_lookup_rows_use_the_index() {
    let mut g = Mem::new();
    for r in 1..=200 {
        g.set(0, &format!("A{r}"), n(r as f64 * 10.0));
        g.set(0, &format!("B{r}"), t(&format!("k{}", r % 37)));
        g.set(0, &format!("C{r}"), n((r % 9) as f64));
    }
    let fast = Fast(&g);
    for f in [
        "=XLOOKUP(C2,$C$1:$C$50,$A$1:$A$50)",
        "=XLOOKUP(B2,B:B,A:A,\"なし\",0,-1)",
        "=XLOOKUP(C2+100,C:C,A:A,-1)",
        "=XLOOKUP(\"K\"&C2,B:B,A:A)",
    ] {
        let e = parse(f).unwrap();
        let cx = Context {
            grid: &fast,
            sheet: 0,
            sys: DateSystem::D1900,
            cache: None,
            offset: 0,
            row: 0,
            col: 0,
            now: None,
            scope: None,
            depth: 0,
        };
        let mut got = Vec::new();
        eval_rows(&e, &cx, 150, &mut |_, v| got.push(v));
        for (i, v) in got.iter().enumerate() {
            let want = eval(&shift(&e, i as i64), &Context { grid: &g, ..cx });
            assert_eq!(*v, want, "{f} row {i}");
        }
    }
}

#[test]
fn cobol_figurative_constants() {
    let mut g = Mem::new();
    for f in ["=CBL.LOW-VALUE()", "=cbl.low-values()", "=Cbl.Low-Value( )"] {
        assert_eq!(g.eval(f), t(LOW_VALUE), "{f}");
    }
    assert_eq!(g.eval("=CBL.HIGH-VALUE()"), t(HIGH_VALUE));
    assert_eq!(g.eval("=CBL.HIGH-VALUES()"), t(HIGH_VALUE));
    assert_eq!(figurative(LOW_VALUE), Some(0x00));
    assert_eq!(figurative(HIGH_VALUE), Some(0xFF));
    assert_eq!(figurative("LOW-VALUE"), None);
    assert_eq!(g.eval("=CBL.LOW-VALUE(1)"), Val::Err(Error::Value));
    // 比べる（COBOL の IF X = LOW-VALUE）
    g.set(0, "A1", t(LOW_VALUE));
    assert_eq!(g.eval("=A1=CBL.LOW-VALUE()"), Val::Bool(true));
    assert_eq!(g.eval("=A1=CBL.HIGH-VALUE()"), Val::Bool(false));
    // 名前のあとにかっこがなければ、今までどおり引き算・名前
    g.set(0, "B1", n(5.0));
    assert_eq!(g.eval("=B1-1"), n(4.0));
    assert_eq!(g.eval("=CBL.LOW-VALUE"), Val::Err(Error::Name));
    // 前の名前（接頭辞なし）は使えない
    assert_eq!(g.eval("=LOW-VALUE()"), Val::Err(Error::Name));
    // 式の文字列に戻す
    let e = parse("=cbl.low-values()").unwrap();
    assert_eq!(formula_text(&e), "=CBL.LOW-VALUE()");
    assert!(refs_in("=CBL.LOW-VALUE()").is_empty());
    assert!(refs_in("=CBL.HIGH-VALUE()").is_empty());
    // 入力の補助
    let w = |s: &str| typing(s, s.chars().count()).word.map(|w| w.1);
    assert_eq!(w("=CBL.LOW-V"), Some("CBL.LOW-V".into()));
    assert_eq!(w("=cbl.high-"), Some("cbl.high-".into()));
    assert_eq!(w("=A1-V"), Some("V".into()));
    assert_eq!(
        FuncInfo::complete("CBL.LOW-")
            .iter()
            .map(|f| f.name)
            .collect::<Vec<_>>(),
        ["CBL.LOW-VALUE"]
    );
    let c = typing("=CBL.LOW-VALUE(", 15).call;
    assert_eq!(c.map(|c| c.0), Some("CBL.LOW-VALUE".into()));
    assert_eq!(
        FuncInfo::complete("CBL.")
            .iter()
            .map(|f| f.name)
            .collect::<Vec<_>>(),
        ["CBL.HIGH-VALUE", "CBL.LOW-VALUE", "CBL.MOVE"]
    );
}

#[test]
fn statistics_and_rounding() {
    let mut g = Mem::new();
    g.set(0, "A1", n(2.0));
    g.set(0, "A2", t("3"));
    g.set(0, "A3", n(4.0));
    g.set(0, "A4", Val::Bool(true));
    g.set(0, "B1", t("x"));
    // MAX・MIN: 範囲の中の文字列・真偽値・空は無視、直接書いた値は数値に変える
    assert_eq!(g.eval("=MAX(A1:A4)"), n(4.0));
    assert_eq!(g.eval("=MIN(A1:A4)"), n(2.0));
    assert_eq!(g.eval("=MAX(A:A,\"9\")"), n(9.0));
    assert_eq!(g.eval("=MIN(A1:A4,TRUE)"), n(1.0));
    assert_eq!(g.eval("=MAX(-1,-5)"), n(-1.0));
    assert_eq!(g.eval("=MAX(B1:B3)"), n(0.0));
    assert_eq!(g.eval("=MIN(\"x\")"), Val::Err(Error::Value));
    assert_eq!(g.eval("=MAX({1,5;3,2})"), n(5.0));
    // AVERAGE
    assert_eq!(g.eval("=AVERAGE(A1:A4)"), n(3.0));
    assert_eq!(g.eval("=AVERAGE(1,\"2\",TRUE)"), n(4.0 / 3.0));
    assert_eq!(g.eval("=AVERAGE(B1:B3)"), Val::Err(Error::Div0));
    // MEDIAN
    assert_eq!(g.eval("=MEDIAN(1,2,3,4)"), n(2.5));
    assert_eq!(g.eval("=MEDIAN(3,1,2)"), n(2.0));
    assert_eq!(g.eval("=MEDIAN(A1:A4)"), n(3.0));
    assert_eq!(g.eval("=MEDIAN(B1:B3)"), Val::Err(Error::Num));
    // PERCENTILE（Excel の値）
    assert_eq!(g.eval("=PERCENTILE({1,2,3,4},0.3)"), n(1.9));
    assert_eq!(g.eval("=PERCENTILE.INC({1,2,3,4},1)"), n(4.0));
    assert_eq!(g.eval("=PERCENTILE.INC({1,2,3,4},0)"), n(1.0));
    assert_eq!(g.eval("=PERCENTILE.EXC({1,2,3,4},0.3)"), n(1.5));
    assert_eq!(
        g.eval("=PERCENTILE.EXC({1,2,3,4},0.1)"),
        Val::Err(Error::Num)
    );
    assert_eq!(g.eval("=PERCENTILE({1,2,3,4},1.1)"), Val::Err(Error::Num));
    assert_eq!(g.eval("=PERCENTILE(B1:B3,0.5)"), Val::Err(Error::Num));
    assert_eq!(g.eval("=PERCENTILE(A1:A4,0.5)"), n(3.0));
    // 誤差: 0.9 パーセンタイル
    match g.eval("=PERCENTILE({10,20,30,40,50},0.9)") {
        Val::Num(x) => assert!((x - 46.0).abs() < 1e-9, "{x}"),
        v => panic!("{v:?}"),
    }
    // ROUNDUP・ROUNDDOWN（Excel の例）
    assert_eq!(g.eval("=ROUNDUP(3.2,0)"), n(4.0));
    assert_eq!(g.eval("=ROUNDUP(76.9,0)"), n(77.0));
    assert_eq!(g.eval("=ROUNDUP(5.43219,3)"), n(5.433));
    assert_eq!(g.eval("=ROUNDUP(-3.14159,1)"), n(-3.2));
    assert_eq!(g.eval("=ROUNDUP(31415.92654,-2)"), n(31500.0));
    assert_eq!(g.eval("=ROUNDDOWN(3.2,0)"), n(3.0));
    assert_eq!(g.eval("=ROUNDDOWN(76.9,0)"), n(76.0));
    assert_eq!(g.eval("=ROUNDDOWN(5.43289,3)"), n(5.432));
    assert_eq!(g.eval("=ROUNDDOWN(-3.14159,1)"), n(-3.1));
    assert_eq!(g.eval("=ROUNDDOWN(31415.92654,-2)"), n(31400.0));
    // 計算の誤差で 1 つずれない
    assert_eq!(g.eval("=ROUNDUP(0.1*3,1)"), n(0.3));
    assert_eq!(g.eval("=ROUNDDOWN(0.7*3,1)"), n(2.1));
    assert_eq!(g.eval("=ROUNDUP(1.005,2)"), n(1.01));
    assert_eq!(g.eval("=ROUNDDOWN(2.5,0.9)"), n(2.0));
    assert_eq!(g.eval("=ROUNDUP(-0.1,0)"), n(-1.0));
    assert_eq!(g.eval("=ROUNDDOWN(-0.1,0)"), n(0.0));
    assert_eq!(g.eval("=ROUNDUP(\"x\",0)"), Val::Err(Error::Value));
    assert_eq!(g.eval("=ROUNDUP(1)"), Val::Err(Error::Value));
    // 配列にも
    match g.eval("=ROUNDUP({1.1,2.2},0)") {
        Val::Array(a) => assert_eq!(a.data, vec![n(2.0), n(3.0)]),
        v => panic!("{v:?}"),
    }
    // 書いた名前のまま戻す
    for (src, out) in [
        ("=percentile(A1:A4,0.5)", "=PERCENTILE(A1:A4,0.5)"),
        ("=Percentile.Inc(A1:A4,0.5)", "=PERCENTILE.INC(A1:A4,0.5)"),
        (
            "=_xlfn.PERCENTILE.EXC(A1:A4,0.5)",
            "=PERCENTILE.EXC(A1:A4,0.5)",
        ),
        ("=roundup(A1,2)", "=ROUNDUP(A1,2)"),
    ] {
        assert_eq!(formula_text(&parse(src).unwrap()), out);
    }
    assert!(FuncInfo::find("percentile.exc").is_some());
}

#[test]
fn round_and_if() {
    let mut g = Mem::new();
    // ROUND（Excel の例。5 は 0 から遠い方へ）
    assert_eq!(g.eval("=ROUND(2.15,1)"), n(2.2));
    assert_eq!(g.eval("=ROUND(2.149,1)"), n(2.1));
    assert_eq!(g.eval("=ROUND(-1.475,2)"), n(-1.48));
    assert_eq!(g.eval("=ROUND(21.5,-1)"), n(20.0));
    assert_eq!(g.eval("=ROUND(626.3,-3)"), n(1000.0));
    assert_eq!(g.eval("=ROUND(1.98,-1)"), n(0.0));
    assert_eq!(g.eval("=ROUND(-50.55,-2)"), n(-100.0));
    assert_eq!(g.eval("=ROUND(2.5,0)"), n(3.0));
    assert_eq!(g.eval("=ROUND(-2.5,0)"), n(-3.0));
    // 浮動小数点の表現で 1 つ下にならない（2.675 は 2.67499999… と持つ）
    assert_eq!(g.eval("=ROUND(2.675,2)"), n(2.68));
    assert_eq!(g.eval("=ROUND(1.005,2)"), n(1.01));
    assert_eq!(g.eval("=ROUND(\"x\",0)"), Val::Err(Error::Value));
    assert_eq!(
        formula_text(&parse("=round(A1,0)").unwrap()),
        "=ROUND(A1,0)"
    );
    // IF
    g.set(0, "A1", n(5.0));
    g.set(0, "A2", t("東京"));
    g.set(0, "A3", Val::Err(Error::Div0));
    assert_eq!(g.eval("=IF(A1>3,\"大\",\"小\")"), t("大"));
    assert_eq!(g.eval("=IF(A1>9,\"大\",\"小\")"), t("小"));
    assert_eq!(g.eval("=IF(A1>9,\"大\")"), Val::Bool(false));
    assert_eq!(g.eval("=IF(A1>9,\"大\",)"), n(0.0));
    assert_eq!(g.eval("=IF(A1,,1)"), n(0.0));
    assert_eq!(g.eval("=IF(A2=\"東京\",1,2)"), n(1.0));
    assert_eq!(g.eval("=IF(0,1,2)"), n(2.0));
    assert_eq!(g.eval("=IF(B9,1,2)"), n(2.0));
    assert_eq!(g.eval("=IF(\"true\",1,2)"), n(1.0));
    assert_eq!(g.eval("=IF(\"x\",1,2)"), Val::Err(Error::Value));
    assert_eq!(g.eval("=IF(A3,1,2)"), Val::Err(Error::Div0));
    // 選ばなかった方は計算しない（エラーにならない）
    assert_eq!(g.eval("=IF(TRUE,1,A3)"), n(1.0));
    assert_eq!(g.eval("=IF(FALSE,1/0,7)"), n(7.0));
    // 入れ子・ほかの関数と
    assert_eq!(g.eval("=IF(A1>=5,IF(A1>=8,\"A\",\"B\"),\"C\")"), t("B"));
    assert_eq!(g.eval("=SUM(IF({1,0,1},{10,20,30},0))"), n(40.0));
    assert_eq!(g.eval("=IF(1)"), Val::Err(Error::Value));
    // 配列の条件は要素ごと
    match g.eval("=IF({1,0;0,1},\"y\",\"n\")") {
        Val::Array(a) => {
            assert_eq!((a.rows, a.cols), (2, 2));
            assert_eq!(a.data, vec![t("y"), t("n"), t("n"), t("y")]);
        }
        v => panic!("{v:?}"),
    }
    assert_eq!(FuncInfo::find("if").map(|f| f.name), Some("IF"));
}

#[test]
fn pi_logical_and_mod() {
    let mut g = Mem::new();
    assert_eq!(g.eval("=PI()"), n(std::f64::consts::PI));
    assert_eq!(g.eval("=PI()*2"), n(std::f64::consts::PI * 2.0));
    assert_eq!(g.eval("=PI(1)"), Val::Err(Error::Value));
    assert_eq!(g.eval("=TRUE()"), Val::Bool(true));
    assert_eq!(g.eval("=FALSE()"), Val::Bool(false));
    assert_eq!(g.eval("=TRUE"), Val::Bool(true));
    assert_eq!(g.eval("=IF(FALSE(),1,2)"), n(2.0));
    assert_eq!(g.eval("=TRUE()+1"), n(2.0));
    assert_eq!(formula_text(&parse("=true()").unwrap()), "=TRUE()");
    assert_eq!(formula_text(&parse("=pi()").unwrap()), "=PI()");
    // MOD（Excel の例。符号は除数と同じ）
    assert_eq!(g.eval("=MOD(3,2)"), n(1.0));
    assert_eq!(g.eval("=MOD(-3,2)"), n(1.0));
    assert_eq!(g.eval("=MOD(3,-2)"), n(-1.0));
    assert_eq!(g.eval("=MOD(-3,-2)"), n(-1.0));
    assert_eq!(g.eval("=MOD(10,5)"), n(0.0));
    assert_eq!(g.eval("=MOD(5.5,2)"), n(1.5));
    assert_eq!(g.eval("=MOD(0.3,0.1)"), n(0.0));
    assert_eq!(g.eval("=MOD(7,0)"), Val::Err(Error::Div0));
    assert_eq!(g.eval("=MOD(\"x\",2)"), Val::Err(Error::Value));
    g.set(0, "A1", n(17.0));
    assert_eq!(g.eval("=MOD(A1,5)"), n(2.0));
    assert_eq!(g.eval("=IF(MOD(A1,2)=1,\"奇数\",\"偶数\")"), t("奇数"));
    match g.eval("=MOD({5,6,7},3)") {
        Val::Array(a) => assert_eq!(a.data, vec![n(2.0), n(0.0), n(1.0)]),
        v => panic!("{v:?}"),
    }
}

#[test]
fn iferror() {
    let mut g = Mem::new();
    g.set(0, "A1", n(10.0));
    g.set(0, "A2", n(0.0));
    assert_eq!(g.eval("=IFERROR(A1/A2,\"-\")"), t("-"));
    assert_eq!(g.eval("=IFERROR(A1/2,\"-\")"), n(5.0));
    assert_eq!(g.eval("=IFERROR(XLOOKUP(99,A1:A2,A1:A2),0)"), n(0.0));
    assert_eq!(g.eval("=IFERROR(\"x\"+1,)"), n(0.0));
    assert_eq!(g.eval("=IFERROR(#N/A,#VALUE!)"), Val::Err(Error::Value));
    // エラーでなければ 2 つ目は計算しない
    assert_eq!(g.eval("=IFERROR(1,1/0)"), n(1.0));
    assert_eq!(g.eval("=IFERROR(1)"), Val::Err(Error::Value));
    match g.eval("=IFERROR({1,2}/{1,0},-1)") {
        Val::Array(a) => assert_eq!(a.data, vec![n(1.0), n(-1.0)]),
        v => panic!("{v:?}"),
    }
    assert_eq!(
        formula_text(&parse("=iferror(A1,0)").unwrap()),
        "=IFERROR(A1,0)"
    );
}

#[test]
fn cbl_move_arguments() {
    let g = Mem::new();
    // 送り方はシートが決める（メモリの格子は COBOL の型を知らないので #VALUE!）
    assert_eq!(g.eval("=CBL.MOVE(A1:A2,B1:B2)"), Val::Err(Error::Value));
    assert_eq!(g.eval("=CBL.MOVE(A1:A3,B1:B2)"), Val::Err(Error::Value));
    assert_eq!(g.eval("=CBL.MOVE(1,B1)"), Val::Err(Error::Value));
    assert_eq!(g.eval("=CBL.MOVE(A1)"), Val::Err(Error::Value));
    assert_eq!(
        formula_text(&parse("=cbl.move(A1:B3,D1:D3)").unwrap()),
        "=CBL.MOVE(A1:B3,D1:D3)"
    );
    assert!(
        FuncInfo::complete("CBL.")
            .iter()
            .any(|f| f.name == "CBL.MOVE")
    );
}

#[test]
fn and_or_ifs_and_row() {
    let mut g = Mem::new();
    g.set(0, "A1", n(1.0));
    g.set(0, "A2", n(0.0));
    g.set(0, "A3", t("文字"));
    g.set(0, "B1", Val::Bool(true));
    g.set(0, "C1", Val::Err(Error::Div0));
    g.set(0, "D1", n(85.0));
    g.set(0, "D2", n(70.0));
    g.set(0, "D3", n(40.0));
    // AND・OR
    assert_eq!(g.eval("=AND(TRUE,1,\"true\")"), Val::Bool(true));
    assert_eq!(g.eval("=AND(TRUE,0)"), Val::Bool(false));
    assert_eq!(g.eval("=OR(FALSE,0,A1)"), Val::Bool(true));
    assert_eq!(g.eval("=OR(A2,FALSE)"), Val::Bool(false));
    // 範囲の中の文字列・空は無視（A1:A3 は 1・0・文字）
    assert_eq!(g.eval("=AND(A1:A3)"), Val::Bool(false));
    assert_eq!(g.eval("=OR(A1:A3,B1)"), Val::Bool(true));
    assert_eq!(g.eval("=AND(A3)"), Val::Err(Error::Value));
    assert_eq!(g.eval("=OR(E1:E5)"), Val::Err(Error::Value));
    assert_eq!(g.eval("=AND(\"x\")"), Val::Err(Error::Value));
    assert_eq!(g.eval("=AND(A1,C1)"), Val::Err(Error::Div0));
    assert_eq!(g.eval("=OR(TRUE,1/0)"), Val::Err(Error::Div0));
    assert_eq!(g.eval("=AND()"), Val::Err(Error::Value));
    assert_eq!(g.eval("=AND({1,1,0})"), Val::Bool(false));
    assert_eq!(g.eval("=OR(D1:D3>80)"), Val::Bool(true));
    assert_eq!(
        g.eval("=IF(AND(D1>=60,D2>=60),\"合格\",\"不合格\")"),
        t("合格")
    );
    // IFS
    let grade = |cell: &str| {
        g.eval(&format!(
            "=IFS({cell}>=80,\"A\",{cell}>=60,\"B\",TRUE,\"C\")"
        ))
    };
    assert_eq!(grade("D1"), t("A"));
    assert_eq!(grade("D2"), t("B"));
    assert_eq!(grade("D3"), t("C"));
    assert_eq!(g.eval("=IFS(D3>50,1,D3>45,2)"), Val::Err(Error::NA));
    assert_eq!(g.eval("=IFS(D1>50,1,D1>45)"), Val::Err(Error::Value));
    assert_eq!(g.eval("=IFS(C1,1,TRUE,2)"), Val::Err(Error::Div0));
    assert_eq!(g.eval("=IFS(A3,1)"), Val::Err(Error::Value));
    // 真になった後ろは計算しない（エラーにならない）
    assert_eq!(g.eval("=IFS(TRUE,1,1/0,2)"), n(1.0));
    // 配列の条件は要素ごと
    assert_eq!(
        g.eval("=IFS(D1:D3>=80,\"A\",D1:D3>=60,\"B\",TRUE,\"C\")"),
        arr(3, 1, vec![t("A"), t("B"), t("C")])
    );
    assert_eq!(
        g.eval("=IFS({1,0},\"x\",{0,0},\"y\")"),
        arr(1, 2, vec![t("x"), Val::Err(Error::NA)])
    );
    assert_eq!(
        g.eval("=IFS(FALSE,1,{1,0},\"y\")"),
        arr(1, 2, vec![t("y"), Val::Err(Error::NA)])
    );
    // ROW
    assert_eq!(g.eval("=ROW(C5)"), n(5.0));
    assert_eq!(g.eval("=ROW($B$7:D7)"), n(7.0));
    assert_eq!(
        g.eval("=ROW(A2:B4)"),
        arr(3, 1, vec![n(2.0), n(3.0), n(4.0)])
    );
    assert_eq!(g.eval("=ROW(A:A)"), arr(3, 1, vec![n(1.0), n(2.0), n(3.0)]));
    assert_eq!(g.eval("=ROW(Sheet9!A1)"), Val::Err(Error::Ref));
    assert_eq!(g.eval("=ROW(1)"), Val::Err(Error::Value));
    assert_eq!(g.eval("=ROW(1/0)"), Val::Err(Error::Div0));
    assert_eq!(g.eval("=ROW(A1,A2)"), Val::Err(Error::Value));
    // 引数なしは式のあるセルの行（共有式は各行）
    let e = parse("=ROW()*10+ROW(A2)").unwrap();
    let cx = Context {
        grid: &g,
        sheet: 0,
        sys: DateSystem::D1900,
        cache: None,
        offset: 0,
        row: 9,
        col: 0,
        now: None,
        scope: None,
        depth: 0,
    };
    assert_eq!(eval(&e, &cx), n(102.0));
    assert_eq!(eval(&parse("=ROW()").unwrap(), &cx), n(10.0));
    let mut got = Vec::new();
    eval_rows(&e, &cx, 3, &mut |_, v| got.push(v));
    assert_eq!(got, vec![n(102.0), n(113.0), n(124.0)]);
    for name in ["AND", "OR", "IFS", "ROW"] {
        assert_eq!(
            formula_text(&parse(&format!("={}(1)", name.to_lowercase())).unwrap()),
            format!("={name}(1)")
        );
    }
}

#[test]
fn power_function() {
    let mut g = Mem::new();
    g.set(0, "A1", n(2.0));
    g.set(0, "A2", n(3.0));
    g.set(0, "A3", t("x"));
    assert_eq!(g.eval("=POWER(2,10)"), n(1024.0));
    assert_eq!(g.eval("=POWER(A1,A2)"), n(8.0));
    assert_eq!(g.eval("=POWER(9,0.5)"), n(3.0));
    assert_eq!(g.eval("=POWER(2,-1)"), n(0.5));
    assert_eq!(g.eval("=POWER(\"3\",2)"), n(9.0));
    assert_eq!(g.eval("=POWER(-2,3)"), n(-8.0));
    assert_eq!(g.eval("=POWER(-8,1/3)"), Val::Err(Error::Num));
    assert_eq!(g.eval("=POWER(0,0)"), Val::Err(Error::Num));
    assert_eq!(g.eval("=POWER(0,-1)"), Val::Err(Error::Div0));
    assert_eq!(g.eval("=POWER(10,400)"), Val::Err(Error::Num));
    assert_eq!(g.eval("=POWER(A3,2)"), Val::Err(Error::Value));
    assert_eq!(g.eval("=POWER(1/0,2)"), Val::Err(Error::Div0));
    assert_eq!(g.eval("=POWER(2)"), Val::Err(Error::Value));
    assert_eq!(g.eval("=POWER(2,)"), Val::Err(Error::Value));
    assert_eq!(g.eval("=POWER(A1:A2,2)"), arr(2, 1, vec![n(4.0), n(9.0)]));
    assert_eq!(
        g.eval("=POWER(2,{1,2,3})"),
        arr(1, 3, vec![n(2.0), n(4.0), n(8.0)])
    );
    assert_eq!(g.eval("=POWER(2,3)"), g.eval("=2^3"));
    assert_eq!(formula_text(&parse("=power(2,3)").unwrap()), "=POWER(2,3)");
}

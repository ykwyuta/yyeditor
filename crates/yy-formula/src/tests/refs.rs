//! 参照を返す関数・`LET`・`LAMBDA`・`AGGREGATE`・`CHAR` の試験。期待値は Excel 16（日本語版）で同じ式を
//! 計算した結果。

use super::*;

/// Excel で確かめたときと同じ表（`Sheet1`）と名前。
struct Book(Mem);

impl Grid for Book {
    fn sheet(&self, name: &str) -> Option<usize> {
        self.0.sheet(name)
    }
    fn get(&self, sheet: usize, row: u64, col: u32) -> Val {
        self.0.get(sheet, row, col)
    }
    fn used(&self, sheet: usize) -> (u64, u32) {
        self.0.used(sheet)
    }
    fn spill(&self, _: usize, row: u64, col: u32) -> Option<(u64, u32)> {
        ((row, col) == (1, 2)).then_some((3, 1))
    }
    fn name(&self, _: usize, name: &str) -> Option<Arc<Expr>> {
        let f = match name.to_lowercase().as_str() {
            "rng" => "=Sheet1!$A$1:$A$3",
            "dbl" => "=LAMBDA(x,x*2)",
            "fact_" => "=LAMBDA(n,IF(n<2,1,n*fact_(n-1)))",
            "deep" => "=LAMBDA(n,IF(n<1,0,1+deep(n-1)))",
            "nn" => "=SUM(rng)*2",
            "loop_" => "=loop_+1",
            "fib" => "=LAMBDA(n,fib(n-1)+fib(n-1))",
            _ => return None,
        };
        Some(Arc::new(parse(f).unwrap()))
    }
}

fn book() -> Book {
    let mut g = Mem::new();
    for (c, v) in [
        ("A1", n(1.0)),
        ("A2", n(2.0)),
        ("A3", n(3.0)),
        ("A4", t("x")),
        ("A5", Val::Err(Error::Div0)),
        ("B1", n(10.0)),
        ("B2", n(20.0)),
        ("B3", n(30.0)),
        ("C1", t("A2")),
        ("C2", n(1.0)),
        ("C3", n(2.0)),
        ("C4", n(3.0)),
    ] {
        g.set(0, c, v);
    }
    Book(g)
}

fn run(g: &Book, f: &str) -> Val {
    eval(
        &parse(f).unwrap_or_else(|e| panic!("{f}: {e}")),
        &Context {
            grid: g,
            sheet: 0,
            sys: DateSystem::D1900,
            cache: Some(&g.0.cache),
            offset: 0,
            row: 9,
            col: 4,
            now: None,
            scope: None,
            depth: 0,
        },
    )
}

/// 値を Excel の表示の形（`1 | 2;3 | 4` ではなく、行優先で `|` で区切る）にする。
fn show(v: &Val) -> String {
    match v {
        Val::Array(a) => a.data.iter().map(show).collect::<Vec<_>>().join(" | "),
        Val::Lambda(_) => "#CALC!".into(),
        v => crate::eval::text(v.cell()).unwrap_or_else(|e| e.text().into()),
    }
}

fn check(cases: &[(&str, &str)]) {
    let g = book();
    for (f, want) in cases {
        let got = show(&run(&g, f));
        assert_eq!(&got, want, "{f}");
        // 書いて読み直しても同じ式
        let x = parse(f).unwrap();
        assert_eq!(parse(&formula_text(&x)).unwrap(), x, "{f}");
        let file = for_file(&x, true, &|n| g.name(0, n).is_some()).unwrap();
        assert_eq!(parse_file(&file), x, "{f}: {file}");
    }
}

/// 深い再帰には大きなスタックがいる（ブックの計算は専用のスレッドで行う）。
fn deep(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn offset_and_indirect() {
    check(&[
        ("=OFFSET(A1,1,0)", "2"),
        ("=OFFSET(A1,0,0,3,2)", "1 | 10 | 2 | 20 | 3 | 30"),
        ("=SUM(OFFSET(A1,0,0,3,1))", "6"),
        ("=OFFSET(A1,-1,0)", "#REF!"),
        ("=OFFSET(A3,0,0,-2,1)", "2 | 3"),
        ("=OFFSET(A1:B2,1,0)", "2 | 20 | 3 | 30"),
        ("=OFFSET(A1,0,0,0,1)", "#REF!"),
        ("=OFFSET(A1,\"x\",0)", "#VALUE!"),
        ("=OFFSET(A1,1.9,0)", "2"),
        ("=OFFSET(A1,{0;1;2},0)", "#VALUE! | #VALUE! | #VALUE!"),
        ("=SUM(OFFSET(A1,{0;1;2},0))", "6"),
        ("=SUBTOTAL(9,OFFSET(A1,{0;1;2},0))", "1 | 2 | 3"),
        ("=N(OFFSET(A1,{0;1;2},0))", "1 | 2 | 3"),
        ("=T(OFFSET(A4,{0;0},0))", "x | x"),
        ("=SUMPRODUCT(SUBTOTAL(9,OFFSET(A1,ROW(A1:A3)-1,0)))", "6"),
        ("=OFFSET(A1,,1)", "10"),
        ("=SUM(OFFSET(A1,@{0;1;2},0))", "1"),
        ("=OFFSET(A1,1,0,,2)", "2 | 20"),
        ("=SUM(OFFSET(A:A,0,1))", "60"),
        ("=ROWS(OFFSET(A1,0,0,5))", "5"),
        ("=INDIRECT(\"Sheet1!A2\")", "2"),
        ("=INDIRECT(\"Sheet1!A1:A3\")", "1 | 2 | 3"),
        ("=INDIRECT(\"rng\")", "1 | 2 | 3"),
        ("=INDIRECT(\"Sheet1!R2C1\",FALSE)", "2"),
        ("=INDIRECT(\"R[-9]C[-4]\",FALSE)", "1"),
        ("=INDIRECT(\"R1C1:R3C1\",FALSE)", "1 | 2 | 3"),
        ("=INDIRECT(\"nope\")", "#REF!"),
        ("=INDIRECT(\"\")", "#REF!"),
        ("=INDIRECT(\"Sheet9!A1\")", "#REF!"),
        ("=INDIRECT(C1)", "2"),
        ("=INDIRECT(\"Sheet1!\"&C1)", "2"),
        ("=ROWS(INDIRECT(\"1:5\"))", "5"),
        ("=ROW(INDIRECT(\"1:3\"))", "1 | 2 | 3"),
        (
            "=INDIRECT({\"Sheet1!A1\",\"Sheet1!A2\"})",
            "#VALUE! | #VALUE!",
        ),
        ("=INDIRECT(\"Sheet1!A1+1\")", "#REF!"),
        ("=INDIRECT(\" Sheet1!A1\")", "#REF!"),
        ("=INDIRECT(\"'Sheet1'!$A$3\")", "3"),
        ("=INDIRECT(\"nn\")", "#REF!"),
        ("=INDIRECT(\"rng\",FALSE)", "1 | 2 | 3"),
        ("=IFERROR(INDIRECT(\"nope\"),\"z\")", "z"),
        ("=AVERAGE(INDIRECT(\"Sheet1!A1:A3\"))", "2"),
        ("=COUNTIF(INDIRECT(\"Sheet1!A1:A3\"),\">1\")", "2"),
        ("=C2#", "1 | 2 | 3"),
        ("=SUM(C2#)", "6"),
        ("=C3#", "#REF!"),
        ("=SUM(A1:INDEX(A1:A3,2))", "3"),
        ("=SUM(A1:OFFSET(A1,2,0))", "6"),
        ("=SUM(INDEX(A1:A3,1):INDEX(B1:B3,2))", "33"),
        ("=A1:INDEX(A1:A3,2)", "1 | 2"),
        ("=SUM(A1:IF(TRUE,A3,A2))", "6"),
        ("=SUM(CHOOSE(1,A1:A3,B1:B3))", "6"),
        ("=ROWS(IF(TRUE,A1:A3,B1:B3))", "3"),
        ("=ROW(IF(TRUE,A2:A3))", "2 | 3"),
        ("=ROW(CHOOSE(2,A1,B2))", "2"),
        ("=nn", "12"),
        ("=SUMIF(nope,\">1\",A1:A3)", "#NAME?"),
        ("=SUM(SEQUENCE(1,16385))", "134242305"),
        ("=SEQUENCE(9999,9999)", "#SPILL!"),
    ]);
    let g = book();
    // 閉じない名前は止まる
    deep(move || assert_eq!(run(&g, "=loop_"), Val::Err(Error::Num)));
}

#[test]
fn let_and_lambda() {
    check(&[
        ("=LET(x,5,x*2)", "10"),
        ("=LET(x,5,y,x+1,x*y)", "30"),
        ("=LET(r,A1:A3,SUM(r)*ROWS(r))", "18"),
        ("=LET(r,A1:A3,SUMIF(r,\">1\"))", "5"),
        ("=LET(r,A1:A3,OFFSET(r,1,0,1))", "2"),
        ("=LET(x,1/0,5)", "5"),
        ("=LET(x,,x)", ""),
        ("=LET(x,1,LET(x,2,x)+x)", "3"),
        ("=LET(x,1,)", ""),
        ("=LET(f,LAMBDA(a,a+1),f(2))", "3"),
        ("=LAMBDA(x,x+1)", "#CALC!"),
        ("=LAMBDA(x,x+1)(3)", "4"),
        ("=LAMBDA(x,x+1)(3,4)", "#VALUE!"),
        ("=LAMBDA(x,x+1)()", "#VALUE!"),
        ("=LAMBDA(x,[y],IF(ISOMITTED(y),x,x+y))(3)", "3"),
        ("=LAMBDA(x,[y],IF(ISOMITTED(y),x,x+y))(3,4)", "7"),
        ("=LAMBDA(x,[y],x+y)(3)", "3"),
        ("=LAMBDA(x,[y],ISOMITTED(y))(3,)", "TRUE"),
        ("=LAMBDA(1)()", "1"),
        ("=LAMBDA(x,LAMBDA(y,x+y))(3)(4)", "7"),
        ("=dbl(4)", "8"),
        ("=dbl(A1:A3)", "2 | 4 | 6"),
        ("=dbl", "#CALC!"),
        ("=fact_(5)", "120"),
        ("=MAP(A1:A3,LAMBDA(x,x*2))", "2 | 4 | 6"),
        ("=MAP(A1:A3,B1:B3,LAMBDA(x,y,x+y))", "11 | 22 | 33"),
        ("=MAP(A1:A3,B1:B2,LAMBDA(x,y,x+y))", "11 | 22 | #N/A"),
        ("=MAP(A1:A3,LAMBDA(x,SEQUENCE(2)))", "#CALC!"),
        ("=MAP(A1:A3,LAMBDA(x,y,x))", "#VALUE!"),
        ("=MAP(A1:A3,5)", "#VALUE!"),
        ("=MAP(A1:A3,dbl)", "2 | 4 | 6"),
        ("=MAP(A1:A3,ABS)", "1 | 2 | 3"),
        ("=MAP(A1:A5,LAMBDA(x,x*2))", "2 | 4 | 6 | #VALUE! | #DIV/0!"),
        ("=MAP(A1:A3,LAMBDA(x,ROW(x)))", "1 | 2 | 3"),
        ("=REDUCE(0,A1:A3,LAMBDA(a,b,a+b))", "6"),
        ("=REDUCE(,A1:A3,LAMBDA(a,b,a+b))", "6"),
        ("=REDUCE(0,A1:A3,SUM)", "6"),
        (
            "=REDUCE(\"\",A1:A3,LAMBDA(a,b,VSTACK(a,b)))",
            " | 1 | 2 | 3",
        ),
        ("=SCAN(0,A1:A3,LAMBDA(a,b,a+b))", "1 | 3 | 6"),
        ("=SCAN(,A1:A3,LAMBDA(a,b,a+b))", "1 | 3 | 6"),
        ("=SCAN(0,A1:B2,LAMBDA(a,b,a+b))", "1 | 11 | 13 | 33"),
        ("=SCAN(0,A1:A3,LAMBDA(a,b,VSTACK(a,b)))", "#CALC!"),
        ("=BYROW(A1:B3,LAMBDA(r,SUM(r)))", "11 | 22 | 33"),
        ("=BYROW(A1:B3,SUM)", "11 | 22 | 33"),
        ("=BYROW(A1:B3,LAMBDA(r,r))", "#CALC!"),
        ("=BYROW(A1:A3,LAMBDA(r,r))", "1 | 2 | 3"),
        ("=BYROW(A1:B3,LAMBDA(r,SUBTOTAL(9,r)))", "11 | 22 | 33"),
        ("=BYCOL(A1:B3,LAMBDA(r,MAX(r)))", "3 | 30"),
        (
            "=MAKEARRAY(2,3,LAMBDA(r,c,r*10+c))",
            "11 | 12 | 13 | 21 | 22 | 23",
        ),
        ("=MAKEARRAY(0,3,LAMBDA(r,c,1))", "#VALUE!"),
        ("=MAKEARRAY(2,2,LAMBDA(r,c,{1,2}))", "#CALC!"),
        ("=ISOMITTED(1)", "FALSE"),
        ("=SUM(LAMBDA(x,x))", "#VALUE!"),
        ("=ABS(LAMBDA(x,x))", "#VALUE!"),
        ("=ISERROR(LAMBDA(x,x))", "FALSE"),
        ("=TYPE(LAMBDA(x,x))", "128"),
        ("=IFERROR(LAMBDA(x,x),1)", "#CALC!"),
        ("=IF(TRUE,LAMBDA(x,x*3),1)(4)", "12"),
        ("=LET(s,SUM,s(1,2))", "3"),
        ("=ROW(LET(r,A2,r))", "2"),
        ("=SUM", "#CALC!"),
        ("=x", "#NAME?"),
        ("=foo(1)", "#NAME?"),
        ("=LET(x,1,y,2,foo(x))", "#NAME?"),
        ("=LET(x,{1,2,3},x*x)", "1 | 4 | 9"),
        ("=LET(sum,1,sum+1)", "2"),
        ("=LAMBDA(x,x)(A1:A3)", "1 | 2 | 3"),
        ("=MAP({1,2},LAMBDA(x,LAMBDA(x)))", "#CALC! | #CALC!"),
        ("=REDUCE(0,{1,2;3,4},LAMBDA(a,b,a*10+b))", "1234"),
        ("=LET(a,1,b,LAMBDA(a+1),b())", "2"),
    ]);
    // Excel が受け付けない書き方
    for f in [
        "=LET(x,1)",
        "=LET(x,1,2,3,4)",
        "=LET(x.y,1,x.y)",
        "=LET(x,1,X,2,x)",
        "=LET(,1,2)",
        "=LET((x),1,x)",
        "=LET(r2,1,r2)",
        "=LAMBDA(1,2)",
        "=LAMBDA(,2)",
        "=LAMBDA(x,)",
        "=LAMBDA(x,x,x)(1,2)",
        "=LAMBDA([x],y,y)(1,2)",
        "=LAMBDA([x,1)",
    ] {
        assert!(parse(f).is_err(), "{f}");
        let _ = parse_file(&f[1..]);
    }
}

#[test]
fn recursion_is_bounded() {
    deep(|| {
        let g = book();
        assert_eq!(run(&g, "=deep(3000)"), n(3000.0));
        assert_eq!(run(&g, "=deep(20000)"), Val::Err(Error::Num));
        // 関数を包み続けても、つながりの深さで止まる
        let v = run(
            &g,
            "=REDUCE(LAMBDA(x,x),SEQUENCE(100000),LAMBDA(f,i,LAMBDA(x,f(x)+1)))(1)",
        );
        assert_eq!(v, Val::Err(Error::Num));
    });
}

#[test]
fn aggregate() {
    check(&[
        ("=AGGREGATE(9,6,A1:A5)", "6"),
        ("=AGGREGATE(9,4,A1:A5)", "#DIV/0!"),
        ("=AGGREGATE(14,6,A1:A3/(A1:A3>1),1)", "3"),
        ("=AGGREGATE(14,6,A1:A5,2)", "2"),
        ("=AGGREGATE(15,6,A1:A5,{1,2})", "1 | 2"),
        ("=AGGREGATE(9,6,{1,2,3})", "#VALUE!"),
        ("=AGGREGATE(20,6,A1:A5)", "#VALUE!"),
        ("=AGGREGATE(14,6,A1:A5)", "#VALUE!"),
        ("=AGGREGATE(9,8,A1:A5)", "#VALUE!"),
        ("=AGGREGATE(12,6,A1:A5)", "2"),
        ("=AGGREGATE(13,6,A1:A5)", "#N/A"),
        ("=AGGREGATE(16,6,A1:A5,0.5)", "2"),
        ("=AGGREGATE(17,6,A1:A5,2)", "2"),
        ("=AGGREGATE(18,6,A1:A5,0.5)", "2"),
        ("=AGGREGATE(19,6,A1:A5,2)", "2"),
        ("=AGGREGATE(3,6,A1:A6)", "4"),
        ("=AGGREGATE(2,6,A1:A6)", "3"),
        ("=AGGREGATE(1,,A1:A3)", "2"),
        ("=AGGREGATE(9,6,A1:A3,B1:B3)", "66"),
        ("=AGGREGATE(14,6,A1:A3,9)", "#NUM!"),
    ]);
}

#[test]
fn char_and_code_use_jis() {
    let g = book();
    for (x, c) in [
        (9250.0, "あ"),
        (12321.0, "亜"),
        (11553.0, "①"),
        (8481.0, "　"),
        (29000.0, "馮"),
        (200.0, "ﾈ"),
        (255.0, "ÿ"),
        (65.0, "A"),
        (29735.0, "・"),
        (11300.0, "・"),
    ] {
        assert_eq!(run(&g, &format!("=CHAR({x})")), t(c), "{x}");
    }
    for x in [0, 256, 300, 8480, 33440, 31007, 65535, 65536] {
        assert_eq!(
            run(&g, &format!("=CHAR({x})")),
            Val::Err(Error::Value),
            "{x}"
        );
    }
    for (c, x) in [
        ("あ", 9250.0),
        ("髙", 38526.0),
        ("纊", 37693.0),
        ("ｱ", 177.0),
        ("é", 63.0),
        ("😀", 63.0),
        ("¥", 63.0),
        ("鷗", 63.0),
        ("　", 8481.0),
    ] {
        assert_eq!(run(&g, &format!("=CODE(\"{c}\")")), n(x), "{c}");
    }
}

#[test]
fn writes_like_excel() {
    let names = |n: &str| n == "dbl" || n == "RATE";
    for (f, want) in [
        ("=LET(x,1,x+1)", "_xlfn.LET(_xlpm.x,1,_xlpm.x+1)"),
        (
            "=LET(f,LAMBDA(a,a+1),f(2))",
            "_xlfn.LET(_xlpm.f,_xlfn.LAMBDA(_xlpm.a,_xlpm.a+1),_xlpm.f(2))",
        ),
        (
            "=LAMBDA(x,[y],IF(ISOMITTED(y),x,y))(3)",
            "_xlfn.LAMBDA(_xlpm.x,_xlop.y,IF(_xlfn.ISOMITTED(_xlpm.y),_xlpm.x,_xlpm.y))(3)",
        ),
        ("=BYROW(A1:A2,SUM)", "_xlfn.BYROW(A1:A2,_xleta.SUM)"),
        ("=LET(r,RATE,r)", "_xlfn.LET(_xlpm.r,RATE,_xlpm.r)"),
        ("=AGGREGATE(9,6,A1:A2)", "_xlfn.AGGREGATE(9,6,A1:A2)"),
        ("=SUM(J4#)", "SUM(_xlfn.ANCHORARRAY(J4))"),
        ("=dbl(3)", "dbl(3)"),
    ] {
        let x = parse(f).unwrap();
        assert_eq!(for_file(&x, true, &names).unwrap(), want);
        assert_eq!(formula_text(&parse_file(want)), f);
    }
    // 古い形式の式への `@`（Excel が付けるのと同じ所）
    for (f, want) in [
        ("=OFFSET(A1,1,0)", "=OFFSET(A1,1,0)"),
        ("=INDEX(A1:A2,2)", "=INDEX(A1:A2,2)"),
        ("=INDIRECT(\"A1\")", "=@INDIRECT(\"A1\")"),
        ("=SUM(OFFSET(A1,1,0))", "=SUM(OFFSET(A1,1,0))"),
        ("=INDEX(A1:B2,2,1)", "=INDEX(A1:B2,2,1)"),
        ("=INDEX(A1:B2,0,1)", "=@INDEX(A1:B2,0,1)"),
        ("=SUM(OFFSET(A1,{0;1},0))", "=SUM(OFFSET(A1,@{0;1},0))"),
        ("=A1:INDEX(A1:A2,2)", "=@A1:INDEX(A1:A2,2)"),
    ] {
        let x = from_legacy(parse(f).unwrap(), &|_| false);
        assert_eq!(formula_text(&x), want);
        assert_eq!(formula_text(&parse(want).unwrap()), want);
    }
    // 入れた名前は、行の挿入・共有式の展開で変わらない
    let x = parse("=LET(a1x,A1,a1x+OFFSET(B2,1,0))").unwrap();
    assert_eq!(
        formula_text(&shift(&x, 1)),
        "=LET(a1x,A2,a1x+OFFSET(B3,1,0))"
    );
}

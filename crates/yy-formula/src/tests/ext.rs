//! Excel と互換の関数（`ext`）・保持する式・深さの上限の試験。期待値は Microsoft の説明にある例と、
//! 定義から計算した値。

use super::*;

/// 共通の表。
fn grid() -> Mem {
    let mut g = Mem::new();
    for (c, v) in [
        ("A1", n(3.0)),
        ("A2", n(1.0)),
        ("A3", n(4.0)),
        ("A4", n(1.0)),
        ("A5", n(5.0)),
        ("B1", t("りんご")),
        ("B2", t("みかん")),
        ("B3", t("ぶどう")),
        ("B4", t("みかん")),
        ("B5", t("apple")),
        ("C1", n(10.0)),
        ("C2", n(20.0)),
        ("C3", n(30.0)),
        ("C4", n(40.0)),
        ("C5", n(50.0)),
        ("D1", t("x")),
        ("D2", Val::Bool(true)),
        ("D3", Val::Err(Error::Div0)),
        ("D5", t("")),
        // 昇順の表
        ("F1", n(0.0)),
        ("F2", n(10.0)),
        ("F3", n(20.0)),
        ("F4", n(30.0)),
        ("G1", t("d")),
        ("G2", t("c")),
        ("G3", t("b")),
        ("G4", t("a")),
    ] {
        g.set(0, c, v);
    }
    g
}

#[track_caller]
fn check(g: &Mem, cases: &[(&str, Val)]) {
    for (f, want) in cases {
        let got = g.eval(f);
        let same = match (&got, want) {
            (Val::Num(a), Val::Num(b)) => (a - b).abs() <= b.abs().max(1.0) * 1e-9,
            (a, b) => a == b,
        };
        assert!(same, "{f}: {got:?}（期待 {want:?}）");
    }
}

fn e(x: Error) -> Val {
    Val::Err(x)
}
fn b(x: bool) -> Val {
    Val::Bool(x)
}
fn col(v: &[f64]) -> Val {
    arr(v.len(), 1, v.iter().map(|x| n(*x)).collect())
}
fn line(v: &[f64]) -> Val {
    arr(1, v.len(), v.iter().map(|x| n(*x)).collect())
}

#[test]
fn table_is_sorted_and_described() {
    let all = functions();
    assert!(all.windows(2).all(|w| w[0].name < w[1].name));
    for f in all {
        assert!(!f.desc.is_empty(), "{}", f.name);
        // 式に書ける: 名前で引けて、引数が足りないとエラーになる
        assert!(FuncInfo::find(f.name).is_some());
        if matches!(f.name, "LET" | "LAMBDA") {
            continue;
        }
        let e = parse(&format!("={}()", f.name)).unwrap();
        assert!(!matches!(e, Expr::Call(Func::Unknown(_), _)), "{}", f.name);
    }
    let ext: Vec<_> = crate::ext::infos().collect();
    assert!(ext.windows(2).all(|w| w[0].name < w[1].name));
}

#[test]
fn math_functions() {
    check(
        &grid(),
        &[
            ("=INT(-1.5)", n(-2.0)),
            ("=INT(0.1*3*10)", n(3.0)),
            ("=TRUNC(-1.59,1)", n(-1.5)),
            ("=TRUNC(1234.5,-2)", n(1200.0)),
            ("=SQRT(16)", n(4.0)),
            ("=SQRT(-1)", e(Error::Num)),
            ("=EXP(1)", n(std::f64::consts::E)),
            ("=LN(0)", e(Error::Num)),
            ("=LOG(100)", n(2.0)),
            ("=LOG(8,2)", n(3.0)),
            ("=LOG10(1000)", n(3.0)),
            ("=SIGN(-3)", n(-1.0)),
            ("=CEILING(2.5,1)", n(3.0)),
            ("=CEILING(-2.5,-2)", n(-4.0)),
            ("=CEILING(-2.5,2)", n(-2.0)),
            ("=CEILING(1.5,0.1)", n(1.5)),
            ("=CEILING(2.5,-2)", e(Error::Num)),
            ("=CEILING.MATH(24.3,5)", n(25.0)),
            ("=CEILING.MATH(-8.1,2)", n(-8.0)),
            ("=CEILING.MATH(-5.5,2,-1)", n(-6.0)),
            ("=FLOOR(3.7,2)", n(2.0)),
            ("=FLOOR(-2.5,-2)", n(-2.0)),
            ("=FLOOR(1.58,0.1)", n(1.5)),
            ("=FLOOR(1,0)", e(Error::Div0)),
            ("=FLOOR.MATH(-8.1,2)", n(-10.0)),
            ("=FLOOR.MATH(-5.5,2,-1)", n(-4.0)),
            ("=MROUND(10,3)", n(9.0)),
            ("=MROUND(1.3,0.2)", n(1.4)),
            ("=MROUND(5,-2)", e(Error::Num)),
            ("=EVEN(1.5)", n(2.0)),
            ("=EVEN(-1)", n(-2.0)),
            ("=ODD(1.5)", n(3.0)),
            ("=ODD(-2)", n(-3.0)),
            ("=ODD(0)", n(1.0)),
            ("=QUOTIENT(-10,3)", n(-3.0)),
            ("=QUOTIENT(1,0)", e(Error::Div0)),
            ("=GCD(24,36,60)", n(12.0)),
            ("=LCM(4,6)", n(12.0)),
            ("=FACT(5)", n(120.0)),
            ("=FACT(171)", e(Error::Num)),
            ("=COMBIN(8,2)", n(28.0)),
            ("=PERMUT(100,3)", n(970_200.0)),
            ("=SIN(PI()/2)", n(1.0)),
            ("=ATAN2(1,1)", n(std::f64::consts::FRAC_PI_4)),
            ("=ASIN(2)", e(Error::Num)),
            ("=DEGREES(PI())", n(180.0)),
            ("=RADIANS(180)", n(std::f64::consts::PI)),
            ("=SUMPRODUCT(A1:A5,C1:C5)", n(460.0)),
            ("=SUMPRODUCT((B1:B5=\"みかん\")*C1:C5)", n(60.0)),
            ("=SUMPRODUCT(--(A1:A5>2))", n(3.0)),
            ("=SUMPRODUCT(A1:A5,C1:C4)", e(Error::Value)),
            ("=SUMSQ(3,4)", n(25.0)),
            ("=BASE(255,16,4)", t("00FF")),
            ("=DECIMAL(\"FF\",16)", n(255.0)),
            ("=SUBTOTAL(9,A1:A5)", n(14.0)),
            ("=SUBTOTAL(101,A1:A5)", n(2.8)),
            ("=SUBTOTAL(2,A1:D5)", n(10.0)),
            ("=SUBTOTAL(3,B1:B9)", n(5.0)),
            ("=SUBTOTAL(9,D1:D3)", e(Error::Div0)),
            ("=SUBTOTAL(12,A1:A5)", e(Error::Value)),
            (
                "=MMULT({1,3;7,2},{2,0;0,2})",
                arr(2, 2, vec![n(2.0), n(6.0), n(14.0), n(4.0)]),
            ),
            // 配列は要素ごと、引数の誤りは #VALUE!
            ("=INT({1.5;-1.5})", col(&[1.0, -2.0])),
            ("=INT(\"abc\")", e(Error::Value)),
            ("=INT(D3)", e(Error::Div0)),
            ("=INT()", e(Error::Value)),
            ("=INT(1,2)", e(Error::Value)),
        ],
    );
    let g = grid();
    for _ in 0..100 {
        assert!(matches!(g.eval("=RAND()"), Val::Num(x) if (0.0..1.0).contains(&x)));
        assert!(
            matches!(g.eval("=RANDBETWEEN(1,6)"), Val::Num(x) if (1.0..=6.0).contains(&x) && x.fract() == 0.0)
        );
    }
}

#[test]
fn statistical_functions() {
    let mut g = grid();
    for (i, x) in [
        1345.0, 1301.0, 1368.0, 1322.0, 1310.0, 1370.0, 1318.0, 1350.0, 1303.0, 1299.0,
    ]
    .iter()
    .enumerate()
    {
        g.set(0, &format!("J{}", i + 1), n(*x));
    }
    check(
        &g,
        &[
            ("=COUNTA(D1:D6)", n(4.0)),
            ("=COUNTBLANK(D1:D6)", n(3.0)),
            ("=COUNTBLANK(Z1:Z1000)", n(1000.0)),
            ("=COUNTIF(B1:B5,\"みかん\")", n(2.0)),
            ("=COUNTIF(B1:B5,\"み*\")", n(2.0)),
            ("=COUNTIF(A:A,\">=3\")", n(3.0)),
            ("=SUMIF(B1:B5,\"みかん\",C1:C5)", n(60.0)),
            ("=SUMIF(B1:B5,\"みかん\",C1)", n(60.0)),
            ("=SUMIF(A1:A5,\">1\")", n(12.0)),
            ("=SUMIF(B:B,\"みかん\",C:C)", n(60.0)),
            ("=AVERAGEIF(B1:B5,\"みかん\",C1:C5)", n(30.0)),
            ("=AVERAGEIF(B1:B5,\"なし\",C1:C5)", e(Error::Div0)),
            ("=AVERAGEIFS(C1:C5,A1:A5,\">1\",C1:C5,\"<50\")", n(20.0)),
            ("=MAXIFS(C1:C5,B1:B5,\"みかん\")", n(40.0)),
            ("=MINIFS(C1:C5,B1:B5,\"みかん\")", n(20.0)),
            ("=MINIFS(C1:C5,B1:B5,\"なし\")", n(0.0)),
            ("=AVERAGEA(D1:D2)", n(0.5)),
            ("=MAXA(D1:D2)", n(1.0)),
            ("=MINA(A1:A5,D2)", n(1.0)),
            ("=LARGE(A1:A5,2)", n(4.0)),
            ("=SMALL(A1:A5,2)", n(1.0)),
            ("=SMALL(A1:A5,6)", e(Error::Num)),
            ("=LARGE(A1:A5,{1,2})", line(&[5.0, 4.0])),
            ("=RANK(A1,A1:A5)", n(3.0)),
            ("=RANK(A2,A1:A5,1)", n(1.0)),
            ("=RANK.AVG(A2,A1:A5)", n(4.5)),
            ("=RANK(99,A1:A5)", e(Error::NA)),
            ("=STDEV(J1:J10)", n(27.463_915_719_842_4)),
            ("=STDEV.P(J1:J10)", n(26.054_558_142_482_5)),
            ("=VAR(J1:J10)", n(754.266_666_666_667)),
            ("=VAR.P(J1:J10)", n(678.84)),
            ("=STDEV(1)", e(Error::Div0)),
            ("=MODE(A1:A5)", n(1.0)),
            ("=MODE(C1:C5)", e(Error::NA)),
            ("=QUARTILE({1,2,4,7,8,9,10,12},1)", n(3.5)),
            ("=QUARTILE.EXC({6,7,15,36,39,40,41,42,43,47,49},1)", n(15.0)),
            (
                "=CORREL({3,2,4,5,6},{9,7,12,15,17})",
                n(0.997_054_485_501_581),
            ),
            (
                "=SLOPE({2,3,9,1,8,7,5},{6,5,11,7,5,4,4})",
                n(0.305_555_555_555_556),
            ),
            (
                "=INTERCEPT({2,3,9,1,8},{6,5,11,7,5})",
                n(0.048_387_096_774_193_6),
            ),
            (
                "=RSQ({2,3,9,1,8,7,5},{6,5,11,7,5,4,4})",
                n(0.057_950_191_570_881_2),
            ),
            (
                "=FORECAST(30,{6,7,9,15,21},{20,28,31,38,40})",
                n(10.607_253_086_419_8),
            ),
            ("=COVARIANCE.P({3,2,4,5,6},{9,7,12,15,17})", n(5.2)),
            ("=COVARIANCE.S({2,4,8},{5,11,12})", n(9.666_666_666_666_67)),
            ("=GEOMEAN(4,5,8,7,11,4,3)", n(5.476_986_969_656_96)),
            ("=HARMEAN(4,5,8,7,11,4,3)", n(5.028_375_962_061_73)),
            ("=DEVSQ(4,5,8,7,11,4,3)", n(48.0)),
            ("=AVEDEV(4,5,6,7,5,4,3)", n(1.020_408_163_265_31)),
            (
                "=FREQUENCY({79,85,78,85,50,81,95,88,97},{70,79,89})",
                col(&[1.0, 2.0, 4.0, 2.0]),
            ),
        ],
    );
}

#[test]
fn logical_and_information_functions() {
    check(
        &grid(),
        &[
            ("=NOT(A1=3)", b(false)),
            ("=NOT(\"abc\")", e(Error::Value)),
            ("=XOR(TRUE,TRUE,TRUE)", b(true)),
            ("=XOR(TRUE,TRUE)", b(false)),
            ("=IFNA(NA(),1)", n(1.0)),
            ("=IFNA(1/0,1)", e(Error::Div0)),
            ("=SWITCH(2,1,\"a\",2,\"b\",\"他\")", t("b")),
            ("=SWITCH(9,1,\"a\",2,\"b\",\"他\")", t("他")),
            ("=SWITCH(9,1,\"a\",2,\"b\")", e(Error::NA)),
            ("=SWITCH({1;3},1,10,20)", col(&[10.0, 20.0])),
            ("=ISBLANK(E1)", b(true)),
            ("=ISBLANK(D5)", b(false)),
            ("=ISNUMBER(A1)", b(true)),
            ("=ISNUMBER(\"1\")", b(false)),
            ("=ISTEXT(B1)", b(true)),
            ("=ISNONTEXT(E1)", b(true)),
            ("=ISLOGICAL(D2)", b(true)),
            ("=ISERROR(D3)", b(true)),
            ("=ISERR(NA())", b(false)),
            ("=ISNA(NA())", b(true)),
            ("=ISEVEN(-2.9)", b(true)),
            ("=ISODD(3)", b(true)),
            ("=N(\"7\")", n(0.0)),
            ("=N(D2)", n(1.0)),
            ("=T(1)", t("")),
            ("=T(B5)", t("apple")),
            ("=TYPE(A1:A2)", n(64.0)),
            ("=TYPE(D3)", n(16.0)),
            ("=ERROR.TYPE(D3)", n(2.0)),
            ("=ERROR.TYPE(1)", e(Error::NA)),
        ],
    );
}

#[test]
fn text_functions() {
    check(
        &grid(),
        &[
            ("=LEN(\"りんご🍎\")", n(5.0)),
            ("=LENB(\"りんごｱa\")", n(8.0)),
            ("=LEFT(\"りんご\",2)", t("りん")),
            ("=LEFT(\"abc\")", t("a")),
            ("=LEFT(\"abc\",-1)", e(Error::Value)),
            ("=RIGHT(\"abc\",5)", t("abc")),
            ("=MID(\"abcdef\",2,3)", t("bcd")),
            ("=MID(\"abc\",9,3)", t("")),
            ("=MID(\"abc\",0,3)", e(Error::Value)),
            ("=LEFTB(\"りんご\",3)", t("り ")),
            ("=RIGHTB(\"りんご\",2)", t("ご")),
            ("=MIDB(\"りんご\",3,2)", t("ん")),
            ("=FIND(\"M\",\"Miriam McGovern\")", n(1.0)),
            ("=FIND(\"M\",\"Miriam McGovern\",3)", n(8.0)),
            ("=FIND(\"z\",\"abc\")", e(Error::Value)),
            ("=FIND(\"\",\"abc\")", n(1.0)),
            ("=SEARCH(\"B\",\"abc\")", n(2.0)),
            ("=SEARCH(\"b?d\",\"abcd\")", n(2.0)),
            ("=SEARCH(\"~?\",\"ab?d\")", n(3.0)),
            ("=REPLACE(\"abcdefghijk\",6,5,\"*\")", t("abcde*k")),
            ("=SUBSTITUTE(\"a-b-c\",\"-\",\"+\")", t("a+b+c")),
            ("=SUBSTITUTE(\"a-b-c\",\"-\",\"+\",2)", t("a-b+c")),
            ("=SUBSTITUTE(\"aA\",\"A\",\"x\")", t("ax")),
            ("=TRIM(\"  a   b　 \")", t("a b")),
            ("=CLEAN(\"a\"&CHAR(10)&\"b\")", t("ab")),
            ("=UPPER(\"abc\")&LOWER(\"ABC\")", t("ABCabc")),
            ("=PROPER(\"2-way street o'neil\")", t("2-Way Street O'Neil")),
            ("=REPT(\"ab\",3)", t("ababab")),
            ("=REPT(\"ab\",20000)", e(Error::Value)),
            ("=EXACT(\"a\",\"A\")", b(false)),
            ("=TEXT(1234.567,\"#,##0.00\")", t("1,234.57")),
            ("=TEXT(46302,\"yyyy/mm/dd\")", t("2026/10/07")),
            ("=TEXT(\"12\",\"0.0\")", t("12.0")),
            ("=TEXT(\"abc\",\"0\")", t("abc")),
            ("=TEXT(0.285,\"0.0%\")", t("28.5%")),
            ("=VALUE(\"1,000\")", n(1000.0)),
            ("=VALUE(\"abc\")", e(Error::Value)),
            ("=VALUE(\"\")", e(Error::Value)),
            ("=NUMBERVALUE(\"2.500,27\",\",\",\".\")", n(2500.27)),
            ("=NUMBERVALUE(\"3.5%\")", n(0.035)),
            ("=CHAR(65)&CODE(\"A\")", t("A65")),
            ("=CHAR(177)", t("ｱ")),
            ("=UNICHAR(12354)", t("あ")),
            ("=UNICODE(\"あ\")", n(12354.0)),
            ("=FIXED(1234.567,1)", t("1,234.6")),
            ("=FIXED(-1234.567,-1,TRUE)", t("-1230")),
            ("=DOLLAR(-1234.567,2)", t("($1,234.57)")),
            ("=YEN(1234.567)", t("¥1,235")),
            ("=ASC(\"ＡＢＣ　ガギパ「ー」\")", t("ABC ｶﾞｷﾞﾊﾟ｢ｰ｣")),
            ("=JIS(\"ABC ｶﾞｷﾞﾊﾟ｢ｰ｣ｱﾞ\")", t("ＡＢＣ　ガギパ「ー」ア゛")),
            ("=DBCS(\"a\")", t("ａ")),
            ("=TEXTBEFORE(\"a-b-c\",\"-\")", t("a")),
            ("=TEXTBEFORE(\"a-b-c\",\"-\",-1)", t("a-b")),
            ("=TEXTAFTER(\"a-b-c\",\"-\")", t("b-c")),
            ("=TEXTAFTER(\"a-b-c\",\"-\",2)", t("c")),
            ("=TEXTAFTER(\"abc\",\"-\")", e(Error::NA)),
            ("=TEXTAFTER(\"abc\",\"-\",1,0,0,\"なし\")", t("なし")),
            ("=TEXTAFTER(\"aXbxc\",\"x\",2,1)", t("c")),
            ("=TEXTBEFORE(\"a,b;c\",{\";\",\",\"})", t("a")),
            ("=LEN(B1:B2)", col(&[3.0, 3.0])),
        ],
    );
}

#[test]
fn date_functions() {
    let d = |y, m, d| n(yy_numfmt::date::serial_from_date(DateSystem::D1900, y, m, d).unwrap());
    check(
        &grid(),
        &[
            ("=DATE(2026,10,7)", n(46302.0)),
            ("=DATE(2026,13,1)", d(2027, 1, 1)),
            ("=DATE(2026,3,0)", d(2026, 2, 28)),
            ("=DATE(2026,1,-15)", d(2025, 12, 16)),
            ("=DATE(108,1,2)", d(2008, 1, 2)),
            ("=DATE(1900,1,1)", n(1.0)),
            ("=DATE(1900,3,1)", n(61.0)),
            ("=DATE(1900,1,-1)", e(Error::Num)),
            ("=DATE(10000,1,1)", e(Error::Num)),
            ("=TIME(12,0,0)", n(0.5)),
            ("=TIME(27,0,0)", n(0.125)),
            ("=DATEVALUE(\"2026/10/7\")", n(46302.0)),
            ("=DATEVALUE(\"100\")", e(Error::Value)),
            ("=TIMEVALUE(\"6:00\")", n(0.25)),
            (
                "=YEAR(46302)*10000+MONTH(46302)*100+DAY(46302)",
                n(20_261_007.0),
            ),
            ("=YEAR(\"2026/10/7\")", n(2026.0)),
            ("=YEAR(-1)", e(Error::Num)),
            ("=HOUR(0.75)", n(18.0)),
            ("=MINUTE(TIME(16,48,10))", n(48.0)),
            ("=SECOND(TIME(16,48,10))", n(10.0)),
            // 2008/2/14 は木曜
            ("=WEEKDAY(DATE(2008,2,14))", n(5.0)),
            ("=WEEKDAY(DATE(2008,2,14),2)", n(4.0)),
            ("=WEEKDAY(DATE(2008,2,14),3)", n(3.0)),
            ("=WEEKDAY(DATE(2008,2,14),14)", n(1.0)),
            ("=WEEKDAY(DATE(2008,2,14),5)", e(Error::Num)),
            ("=WEEKNUM(DATE(2012,3,9))", n(10.0)),
            ("=WEEKNUM(DATE(2012,3,9),2)", n(11.0)),
            ("=WEEKNUM(DATE(2012,3,9),21)", n(10.0)),
            ("=ISOWEEKNUM(DATE(2021,1,3))", n(53.0)),
            ("=EDATE(DATE(2011,1,31),1)", d(2011, 2, 28)),
            ("=EDATE(DATE(2011,1,15),-2)", d(2010, 11, 15)),
            ("=EOMONTH(DATE(2011,1,1),1)", d(2011, 2, 28)),
            ("=DATEDIF(DATE(2001,1,1),DATE(2003,1,1),\"Y\")", n(2.0)),
            ("=DATEDIF(DATE(2001,6,1),DATE(2002,8,15),\"D\")", n(440.0)),
            ("=DATEDIF(DATE(2001,6,1),DATE(2002,8,15),\"YD\")", n(75.0)),
            ("=DATEDIF(DATE(2001,6,20),DATE(2002,8,15),\"YM\")", n(1.0)),
            ("=DATEDIF(DATE(2001,6,20),DATE(2002,8,15),\"MD\")", n(26.0)),
            ("=DATEDIF(2,1,\"D\")", e(Error::Num)),
            ("=DAYS(DATE(2021,3,15),DATE(2021,2,1))", n(42.0)),
            ("=DAYS360(DATE(2011,1,1),DATE(2011,12,31))", n(360.0)),
            ("=DAYS360(DATE(2011,1,30),DATE(2011,2,1))", n(1.0)),
            (
                "=YEARFRAC(DATE(2012,1,1),DATE(2012,7,30))",
                n(0.580_555_555_555_556),
            ),
            (
                "=YEARFRAC(DATE(2012,1,1),DATE(2012,7,30),1)",
                n(0.576_502_732_240_437),
            ),
            (
                "=YEARFRAC(DATE(2012,1,1),DATE(2012,7,30),3)",
                n(0.578_082_191_780_822),
            ),
            ("=NETWORKDAYS(DATE(2012,10,1),DATE(2013,3,1))", n(110.0)),
            (
                "=NETWORKDAYS(DATE(2012,10,1),DATE(2013,3,1),DATE(2012,11,22))",
                n(109.0),
            ),
            ("=NETWORKDAYS.INTL(DATE(2006,1,1),DATE(2006,1,31))", n(22.0)),
            (
                "=NETWORKDAYS.INTL(DATE(2006,1,1),DATE(2006,2,1),7,{\"2006/1/2\",\"2006/1/16\"})",
                n(22.0),
            ),
            (
                "=NETWORKDAYS.INTL(DATE(2006,1,1),DATE(2006,2,1),\"0010001\",{\"2006/1/2\",\"2006/1/16\"})",
                n(20.0),
            ),
            ("=WORKDAY(DATE(2008,10,1),151)", d(2009, 4, 30)),
            ("=WORKDAY(DATE(2012,1,1),-1)", d(2011, 12, 30)),
            ("=WORKDAY.INTL(DATE(2012,1,1),90,11)", d(2012, 4, 14)),
            ("=DATESTRING(DATE(2026,10,7))", t("令和08年10月07日")),
            // 時計がなければ #VALUE!
            ("=TODAY()", e(Error::Value)),
        ],
    );
}

#[test]
fn lookup_functions() {
    check(
        &grid(),
        &[
            ("=VLOOKUP(15,F1:G4,2)", t("c")),
            ("=VLOOKUP(15,F1:G4,2,FALSE)", e(Error::NA)),
            ("=VLOOKUP(20,F1:G4,2,FALSE)", t("b")),
            ("=VLOOKUP(-1,F1:G4,2)", e(Error::NA)),
            ("=VLOOKUP(20,F1:G4,3)", e(Error::Ref)),
            ("=VLOOKUP(20,F1:G4,0)", e(Error::Value)),
            ("=VLOOKUP(\"み*\",B1:C5,2,0)", n(20.0)),
            ("=VLOOKUP(99,F:G,2)", t("a")),
            (
                "=VLOOKUP({10;30},F1:G4,2,FALSE)",
                arr(2, 1, vec![t("c"), t("a")]),
            ),
            ("=HLOOKUP(2,{1,2,3;\"a\",\"b\",\"c\"},2)", t("b")),
            ("=LOOKUP(25,F1:F4,G1:G4)", t("b")),
            ("=LOOKUP(25,F1:G4)", t("b")),
            ("=LOOKUP(2,1/(A1:A5=1),C1:C5)", n(40.0)),
            ("=MATCH(4,A1:A5,0)", n(3.0)),
            ("=MATCH(25,F1:F4)", n(3.0)),
            ("=MATCH(35,{50,40,30},-1)", n(2.0)),
            ("=MATCH(9,A1:A5,0)", e(Error::NA)),
            ("=MATCH(1,(B1:B5=\"みかん\")*(C1:C5=40),0)", n(4.0)),
            ("=XMATCH(25,F1:F4,1)", n(4.0)),
            ("=XMATCH(1,A1:A5,0,-1)", n(4.0)),
            ("=INDEX(A1:C5,2,3)", n(20.0)),
            ("=INDEX(A1:A5,3)", n(4.0)),
            ("=INDEX(F1:G1,2)", t("d")),
            ("=INDEX(A1:C5,9,1)", e(Error::Ref)),
            ("=SUM(INDEX(A1:C5,0,3))", n(150.0)),
            ("=INDEX({1,2;3,4},2)", line(&[3.0, 4.0])),
            ("=INDEX(C:C,MATCH(\"ぶどう\",B:B,0))", n(30.0)),
            ("=CHOOSE(2,\"a\",\"b\",\"c\")", t("b")),
            ("=CHOOSE(4,1,2,3)", e(Error::Value)),
            ("=SUM(CHOOSE(2,A1:A5,C1:C5))", n(150.0)),
            ("=COLUMN()", n(1.0)),
            ("=COLUMN(C5)", n(3.0)),
            ("=COLUMN(B1:D1)", line(&[2.0, 3.0, 4.0])),
            ("=ROWS(A1:C5)*COLUMNS(A1:C5)", n(15.0)),
            ("=ROWS(A:A)", n(1_048_576.0)),
            ("=ADDRESS(2,3)", t("$C$2")),
            ("=ADDRESS(2,3,2)", t("C$2")),
            ("=ADDRESS(2,3,2,FALSE)", t("R2C[3]")),
            ("=ADDRESS(2,3,1,TRUE,\"売上 1\")", t("'売上 1'!$C$2")),
            ("=HYPERLINK(\"http://example.com/\",\"例\")", t("例")),
        ],
    );
}

#[test]
fn array_functions() {
    let m = |r, c, v: &[f64]| arr(r, c, v.iter().map(|x| n(*x)).collect());
    check(
        &grid(),
        &[
            ("=TRANSPOSE({1,2;3,4})", m(2, 2, &[1.0, 3.0, 2.0, 4.0])),
            ("=FILTER(C1:C5,B1:B5=\"みかん\")", col(&[20.0, 40.0])),
            ("=FILTER(C1:C5,B1:B5=\"なし\")", e(Error::Calc)),
            ("=FILTER(C1:C5,B1:B5=\"なし\",0)", n(0.0)),
            ("=SORT(A1:A5)", col(&[1.0, 1.0, 3.0, 4.0, 5.0])),
            ("=SORT({1,9;2,8},2)", m(2, 2, &[2.0, 8.0, 1.0, 9.0])),
            ("=SORT({3,1,2},1,-1,TRUE)", line(&[3.0, 2.0, 1.0])),
            (
                "=SORTBY(C1:C5,A1:A5,-1)",
                col(&[50.0, 30.0, 10.0, 20.0, 40.0]),
            ),
            ("=UNIQUE(A1:A5)", col(&[3.0, 1.0, 4.0, 5.0])),
            ("=UNIQUE(A1:A5,FALSE,TRUE)", col(&[3.0, 4.0, 5.0])),
            (
                "=SEQUENCE(2,3,10,5)",
                m(2, 3, &[10.0, 15.0, 20.0, 25.0, 30.0, 35.0]),
            ),
            ("=SEQUENCE(9999,9999)", e(Error::Spill)),
            ("=TAKE(A1:A5,-2)", col(&[1.0, 5.0])),
            ("=DROP(A1:A5,3)", col(&[1.0, 5.0])),
            ("=DROP(A1:A5,5)", e(Error::Calc)),
            ("=CHOOSECOLS({1,2,3},3,-3)", line(&[3.0, 1.0])),
            ("=CHOOSEROWS(A1:A5,1,5)", col(&[3.0, 5.0])),
            ("=VSTACK(A1:A2,9)", col(&[3.0, 1.0, 9.0])),
            (
                "=HSTACK({1;2},9)",
                arr(2, 2, vec![n(1.0), n(9.0), n(2.0), e(Error::NA)]),
            ),
            ("=TOCOL({1,2;3,4})", col(&[1.0, 2.0, 3.0, 4.0])),
            ("=TOROW({1,2;3,4},0,TRUE)", line(&[1.0, 3.0, 2.0, 4.0])),
            ("=WRAPROWS({1,2,3},2,0)", m(2, 2, &[1.0, 2.0, 3.0, 0.0])),
            ("=WRAPCOLS({1,2,3},2,0)", m(2, 2, &[1.0, 3.0, 2.0, 0.0])),
            ("=EXPAND({1},1,2,0)", line(&[1.0, 0.0])),
        ],
    );
}

#[test]
fn financial_functions() {
    check(
        &grid(),
        &[
            ("=PMT(0.08/12,10,10000)", n(-1_037.032_089_359_15)),
            ("=PMT(0.08/12,10,10000,0,1)", n(-1_030.164_327_177_97)),
            ("=PMT(0,10,1000)", n(-100.0)),
            ("=PV(0.08/12,240,500)", n(-59_777.145_851_187_8)),
            ("=FV(0.06/12,10,-200,-500,1)", n(2_581.403_374_060_12)),
            ("=NPER(0.01,-100,-1000,10000,1)", n(59.673_865_674_294_6)),
            ("=NPV(0.1,-10000,3000,4200,6800)", n(1_188.443_412_335_22)),
            (
                "=IRR({-70000,12000,15000,18000,21000,26000})",
                n(0.086_630_948_036_531_2),
            ),
            ("=RATE(48,-200,8000)", n(0.007_701_472_488_202_72)),
            ("=IPMT(0.1/12,1,36,8000)", n(-66.666_666_666_666_7)),
            ("=PPMT(0.1/12,1,24,2000)", n(-75.623_186_008_366_3)),
            ("=SLN(30000,7500,10)", n(2250.0)),
        ],
    );
}

/// 名前と時計のある格子。
struct Named(Mem);

impl Grid for Named {
    fn sheet(&self, name: &str) -> Option<usize> {
        self.0.sheet(name)
    }
    fn get(&self, sheet: usize, row: u64, col: u32) -> Val {
        self.0.get(sheet, row, col)
    }
    fn used(&self, sheet: usize) -> (u64, u32) {
        self.0.used(sheet)
    }
    fn name(&self, _: usize, name: &str) -> Option<Arc<Expr>> {
        let f = match name {
            "税率" => "=0.1",
            "数量" => "=$A$1:$A$5",
            "入れ子" => "=税率*2",
            _ => return None,
        };
        Some(Arc::new(parse(f).unwrap()))
    }
}

#[test]
fn names_clock_and_implicit_intersection() {
    let g = Named(grid());
    let at = |f: &str, row, col| {
        eval(
            &parse(f).unwrap(),
            &Context {
                grid: &g,
                sheet: 0,
                sys: DateSystem::D1900,
                cache: None,
                offset: 0,
                row,
                col,
                now: Some(yy_numfmt::DateTime {
                    year: 2026,
                    month: 10,
                    day: 7,
                    hour: 6,
                    ..Default::default()
                }),
                scope: None,
                depth: 0,
            },
        )
    };
    assert_eq!(at("=100*税率", 0, 0), n(10.0));
    assert_eq!(at("=SUM(数量)", 0, 0), n(14.0));
    assert_eq!(at("=SUMIF(数量,\">1\",$C$1:$C$5)", 0, 0), n(90.0));
    assert_eq!(at("=@数量", 2, 7), n(4.0));
    assert_eq!(at("=入れ子", 0, 0), n(0.2));
    assert_eq!(at("=知らない名前+1", 0, 0), e(Error::Name));
    assert_eq!(at("=TODAY()", 0, 0), n(46302.0));
    assert_eq!(at("=NOW()", 0, 0), n(46302.25));
    // @: 縦の範囲は同じ行、横の範囲は同じ列
    assert_eq!(at("=@A1:A5*2", 2, 7), n(8.0));
    assert_eq!(at("=@A1:C1", 9, 2), n(10.0));
    assert_eq!(at("=@A1:A5", 9, 7), e(Error::Value));
}

#[test]
fn keeps_what_it_cannot_read() {
    for s in [
        "=表1[[#This Row],[金額]]*2",
        "=[1]Sheet1!$A$1+1",
        "=SUM(Sheet1:Sheet3!A1)",
        "=LET(x,1,x+y)",
        "=FOO(A1,1,0)",
        "=売上高*2",
    ] {
        let e = parse_kept(s);
        assert_eq!(formula_text(&e), s);
        assert!(!evaluable(&e, &|_| false), "{s}");
    }
    assert!(evaluable(&parse("=SUM(A1:A3)*税率").unwrap(), &|n| n == "税率"));
    assert!(is_volatile(&parse("=IF(A1,TODAY(),0)").unwrap()));
    assert!(!is_volatile(&parse("=DATE(1,2,3)").unwrap()));
    // 共有式の展開・行の挿入で、解釈できない部分の参照も動く
    let e = parse_kept("=SUM(A1#)");
    assert_eq!(formula_text(&shift_by(&e, 2, 1)), "=SUM(B3#)");
}

#[test]
fn deep_formulas_do_not_overflow_the_stack() {
    let run = || {
        let g = grid();
        for s in [
            format!("={}1{}", "(".repeat(100_000), ")".repeat(100_000)),
            format!("={}1", "-".repeat(100_000)),
            format!("={}1", "@".repeat(100_000)),
            format!("={}1{}", "ABS(".repeat(50_000), ")".repeat(50_000)),
            format!("={}1{}", "INT(".repeat(120), ")".repeat(120)),
            format!("=1{}", "+1".repeat(3000)),
            format!("=1{}", "%".repeat(100_000)),
            format!("={}", "[".repeat(100_000)),
        ] {
            let Ok(e) = parse(&s) else { continue };
            let _ = eval(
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
            let _ = formula_text(&e);
            let _ = for_file(&from_legacy(shift(&e, 1), &|_| false), true, &|_| false);
            let _ = needs_array(&e, &|_| false);
        }
    };
    std::thread::Builder::new()
        // 計算は作業用のスレッド（2 MB）でする。試験のビルドはスタックを多く使う
        .stack_size(if cfg!(debug_assertions) {
            2 << 20
        } else {
            1 << 20
        })
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

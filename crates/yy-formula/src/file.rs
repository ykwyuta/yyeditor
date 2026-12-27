//! `.xlsx` に書く・`.xlsx` から読んだ式の変換。
//!
//! Excel のファイルの式には 2 種類ある。ふつうの式は、1 つの値を期待する場所に範囲を書くと「暗黙の共通
//! 部分」（式と同じ行・列の値）になり、配列の式（`t="array"`）は要素ごとに計算する。yysheet の式は
//! いつも要素ごとに計算するので、読むときに `@` を補い（[`from_legacy`]）、書くときに配列の式にするかを
//! 決める（[`needs_array`]）。

use std::sync::Arc;

use crate::ext::Since;
use crate::parse::{Area, AreaKind, Expr, Func, Ref, split_sheet};
use crate::{Error, FuncInfo, MAX_COL};

/// Excel の行の数。
const EXCEL_ROWS: u64 = 1_048_576;

/// Excel のファイルに式として書けない理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileError {
    /// `CBL.` の関数
    Cobol,
    /// Excel の行・列の範囲の外の参照
    OutOfGrid,
    /// 引数の数・式の長さ・入れ子など、Excel が受け付けない形
    Limit,
    /// ファイルにないもの（ほかのブックへのリンクなど）を参照する
    Missing,
}

/// 引数・式の場所。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// 1 つの値を期待する
    Scalar,
    /// 範囲を受け取る
    Range,
    /// 要素ごとに計算する（`SUMPRODUCT` の中など）
    Array,
}

/// 関数の `i` 番目の引数の場所（`outer` は関数のある場所）。
fn place_of(f: &Func, i: usize, outer: Place) -> Place {
    if outer == Place::Array {
        return Place::Array;
    }
    match f {
        Func::Abs
        | Func::Round(_)
        | Func::Mod
        | Func::Power
        | Func::Pi
        | Func::Logical(_)
        | Func::Textsplit => Place::Scalar,
        Func::If if i == 0 => Place::Scalar,
        Func::Ifs if i % 2 == 0 => Place::Scalar,
        Func::If | Func::Ifs | Func::Iferror => outer,
        Func::Sumifs if i > 0 && i % 2 == 0 => Place::Scalar,
        Func::Countifs if i % 2 == 1 => Place::Scalar,
        Func::Xlookup => match i {
            1 | 2 => Place::Array,
            _ => Place::Scalar,
        },
        Func::Textjoin if i < 2 => Place::Scalar,
        Func::Percentile { .. } if i == 1 => Place::Scalar,
        Func::Lib(l) => match l.arg_place(i) {
            crate::ext::ArgPlace::Scalar => Place::Scalar,
            crate::ext::ArgPlace::Range => Place::Range,
            crate::ext::ArgPlace::Array => Place::Array,
            crate::ext::ArgPlace::Outer => outer,
        },
        _ => Place::Range,
    }
}

fn multi(a: &Area) -> bool {
    a.r0 != a.r1 || a.c0 != a.c1
}

/// 1 つのセルの参照か。
fn one_cell(e: &Expr) -> bool {
    match e {
        Expr::Ref(r) => !multi(&r.area),
        Expr::Table(t) => t.is_cell(),
        _ => false,
    }
}

/// 定義された名前の中身を引く関数（引数の名前など、定義されていなければ `None`）。
pub type NameOf<'a> = &'a dyn Fn(&str) -> Option<std::sync::Arc<Expr>>;

/// 1 つの値に決まらない名前か。Excel は、1 つのセルと定数のほかの名前（計算する式も）をそう扱う。
fn spreads(name: &str, of: NameOf<'_>) -> bool {
    of(name).is_some_and(|e| {
        let mut e = &*e;
        while let Expr::Neg(x) | Expr::Plus(x) = e {
            e = x;
        }
        match e {
            Expr::Num(_) | Expr::Text(_) | Expr::Bool(_) | Expr::Err(_) => false,
            e => !one_cell(e) || has_sheets(e),
        }
    })
}

/// `Sheet1:Sheet3!A1` か。
fn has_sheets(e: &Expr) -> bool {
    matches!(e, Expr::Ref(r) if r.sheet.as_deref().is_some_and(|s| split_sheet(s).2.is_some()))
}

/// 複数のセルの参照を返すことがある式（Excel が古い形式の式に `@` を付けるもの）か。
fn may_spread(e: &Expr, of: NameOf<'_>) -> bool {
    let nonzero = |a: Option<&Expr>| matches!(a, Some(Expr::Num(n)) if n.trunc() != 0.0);
    match e {
        Expr::Call(Func::Range | Func::Trim(..) | Func::Cross, _) => true,
        Expr::Call(Func::Lib(l), args) => match l.name() {
            "INDIRECT" | "TRIMRANGE" => true,
            "OFFSET" => {
                args.len() > 3
                    || !args.first().is_some_and(|a| match a {
                        Expr::Name(n) => !spreads(n, of),
                        a => one_cell(a),
                    })
            }
            "INDEX" => {
                let line = matches!(args.first(), Some(Expr::Ref(r)) if r.area.r0 == r.area.r1 || r.area.c0 == r.area.c1);
                let rest = nonzero(args.get(1)) && nonzero(args.get(2));
                if let Some(Expr::Name(n)) = args.first() {
                    // 範囲の名前なら、Excel は 1 つのセルとみなす
                    let area = of(n).is_none_or(|e| matches!(*e, Expr::Ref(_)));
                    return !(rest || area || !spreads(n, of));
                }
                !(nonzero(args.get(1)) && (nonzero(args.get(2)) || (args.len() < 3 && line)))
            }
            _ => false,
        },
        _ => false,
    }
}

/// 子の式を場所とともに渡す。
fn children(e: &Expr, place: Place, f: &mut dyn FnMut(&Expr, Place)) {
    let inner = if place == Place::Array {
        Place::Array
    } else {
        Place::Scalar
    };
    match e {
        Expr::Neg(x) | Expr::Plus(x) | Expr::Percent(x) => f(x, inner),
        Expr::Paren(x) => f(x, place),
        Expr::Bin(_, l, r) => {
            f(l, inner);
            f(r, inner);
        }
        Expr::Call(func, args) => {
            for (i, a) in args.iter().enumerate() {
                f(a, place_of(func, i, place));
            }
        }
        // `@` の中の範囲は 1 つの値になる
        Expr::At(x) if !matches!(**x, Expr::Ref(_) | Expr::Name(_) | Expr::Table(_)) => {
            f(x, Place::Range)
        }
        _ => {}
    }
}

/// 配列の式として書かないと Excel で結果が変わる（要素ごとの計算を含む）か。`of` は定義された
/// 名前の中身。
pub fn needs_array(e: &Expr, of: NameOf<'_>) -> bool {
    fn go(e: &Expr, place: Place, of: NameOf<'_>) -> bool {
        match e {
            Expr::Ref(r) => {
                let sheets = r
                    .sheet
                    .as_deref()
                    .is_some_and(|s| split_sheet(s).2.is_some());
                return place == Place::Scalar && (sheets || multi(&r.area));
            }
            Expr::Name(n) => return place == Place::Scalar && spreads(n, of),
            Expr::Table(t) => return place == Place::Scalar && !t.is_cell(),
            e if place == Place::Scalar && may_spread(e, of) => return true,
            Expr::Call(Func::Spilled, _) => return place == Place::Scalar,
            // ふつうの式では、Excel が `OFFSET(A1,@{0;1},0)` のように `@` を付ける
            Expr::Array(_) => return place == Place::Scalar,
            Expr::Call(Func::Invoke | Func::Unknown(_), _) => return true,
            Expr::Call(Func::Row, args)
                if args.iter().any(|a| match a {
                    Expr::Ref(r) => r.area.r0 != r.area.r1,
                    Expr::Name(n) => spreads(n, of),
                    Expr::Table(t) => !t.is_cell(),
                    _ => false,
                }) =>
            {
                return true;
            }
            // `IFS`・`SWITCH` は、配列の式にしないと Excel が `@` を付ける
            Expr::Call(Func::Textsplit | Func::Ifs, _) => return true,
            Expr::Call(Func::Lib(l), args)
                if (l.returns_array() && !matches!(l.name(), "INDIRECT" | "OFFSET"))
                    || l.name() == "SWITCH"
                    || (matches!(l.name(), "COLUMN")
                        && args.iter().any(|a| match a {
                            Expr::Ref(r) => r.area.c0 != r.area.c1,
                            Expr::Name(n) => spreads(n, of),
                            Expr::Table(t) => !t.is_cell(),
                            _ => false,
                        })) =>
            {
                return true;
            }
            _ => {}
        }
        let mut any = false;
        children(e, place, &mut |x, p| any = any || go(x, p, of));
        any
    }
    go(e, Place::Scalar, of)
}

/// Excel のファイルのふつうの式（配列の式でないもの）を yysheet の式にする: 1 つの値を期待する場所の
/// 範囲に `@` を付ける。
pub fn from_legacy(e: Expr, of: NameOf<'_>) -> Expr {
    fn go(e: Expr, place: Place, of: NameOf<'_>) -> Expr {
        let inner = if place == Place::Array {
            Place::Array
        } else {
            Place::Scalar
        };
        let sub = |x: Box<Expr>, p: Place| Box::new(go(*x, p, of));
        match e {
            Expr::Ref(r) if place == Place::Scalar && multi(&r.area) => {
                Expr::At(Box::new(Expr::Ref(r)))
            }
            Expr::Table(t) if place == Place::Scalar && !t.is_cell() => {
                Expr::At(Box::new(Expr::Table(t)))
            }
            Expr::Name(n) if place == Place::Scalar && spreads(&n, of) => {
                Expr::At(Box::new(Expr::Name(n)))
            }
            e if place == Place::Scalar && may_spread(&e, of) => {
                Expr::At(Box::new(go(e, Place::Range, of)))
            }
            Expr::Neg(x) => Expr::Neg(sub(x, inner)),
            Expr::Plus(x) => Expr::Plus(sub(x, inner)),
            Expr::Percent(x) => Expr::Percent(sub(x, inner)),
            Expr::Paren(x) => Expr::Paren(sub(x, place)),
            Expr::Bin(op, l, r) => Expr::Bin(op, sub(l, inner), sub(r, inner)),
            Expr::Call(f, args) => {
                let args = args
                    .into_iter()
                    .enumerate()
                    .map(|(i, a)| match (&f, place_of(&f, i, place)) {
                        (Func::Lib(l), Place::Scalar)
                            if l.name() == "OFFSET" && matches!(a, Expr::Array(_)) =>
                        {
                            Expr::At(Box::new(a))
                        }
                        (_, p) => go(a, p, of),
                    })
                    .collect();
                Expr::Call(f, args)
            }
            e => e,
        }
    }
    go(e, Place::Scalar, of)
}

fn any(e: &Expr, f: &dyn Fn(&Expr) -> bool) -> bool {
    if f(e) {
        return true;
    }
    match e {
        Expr::Neg(x) | Expr::Plus(x) | Expr::Percent(x) | Expr::Paren(x) | Expr::At(x) => any(x, f),
        Expr::Bin(_, l, r) => any(l, f) || any(r, f),
        Expr::Call(_, args) => args.iter().any(|a| any(a, f)),
        _ => false,
    }
}

/// 式を読む。解釈できない式（構造化参照・外部参照など）は、文字列のまま [`Expr::Opaque`] にする。
pub fn parse_kept(s: &str) -> Expr {
    crate::parse(s).unwrap_or_else(|_| {
        let t = s.trim_start();
        Expr::Opaque(t.strip_prefix('=').unwrap_or(t).into())
    })
}

/// 接頭辞（大文字・小文字を区別しない）を外した名前。
fn strip<'a>(n: &'a str, prefix: &str) -> Option<&'a str> {
    n.get(..prefix.len())
        .filter(|p| p.eq_ignore_ascii_case(prefix))
        .map(|_| &n[prefix.len()..])
        .filter(|x| !x.is_empty())
}

/// `LET`・`LAMBDA` の名前（`_xlpm.x`）・関数の値（`_xleta.SUM`）の、画面での名前。
fn local(n: &str) -> Option<Arc<str>> {
    strip(n, "_xlpm.")
        .or_else(|| strip(n, "_xleta."))
        .map(Arc::from)
}

/// Excel のファイルの式を読む（`=` なし）。日本語版の Excel で名前の違う関数（ファイルの中の `DOLLAR` は
/// 日本語版の `YEN`、`USDOLLAR` は `DOLLAR`）を、画面での名前にする。
pub fn parse_file(s: &str) -> Expr {
    fn go(e: Expr) -> Expr {
        let sub = |x: Box<Expr>| Box::new(go(*x));
        match e {
            Expr::Neg(x) => Expr::Neg(sub(x)),
            Expr::Plus(x) => Expr::Plus(sub(x)),
            Expr::Percent(x) => Expr::Percent(sub(x)),
            Expr::Paren(x) => Expr::Paren(sub(x)),
            Expr::At(x) => Expr::At(sub(x)),
            Expr::Bin(op, l, r) => Expr::Bin(op, sub(l), sub(r)),
            Expr::Call(f, args) => {
                let f = match f.name() {
                    "DOLLAR" => Func::from_name("YEN"),
                    n if n.eq_ignore_ascii_case("USDOLLAR") => Func::from_name("DOLLAR"),
                    _ => f,
                };
                let f = match f {
                    Func::Unknown(n) => Func::Unknown(local(&n).unwrap_or(n)),
                    f => f,
                };
                Expr::Call(f, args.into_iter().map(go).collect())
            }
            Expr::Name(n) => Expr::Name(match strip(&n, "_xlop.") {
                Some(x) => format!("[{x}]").into(),
                None => local(&n).unwrap_or(n),
            }),
            e => e,
        }
    }
    go(parse_kept(&format!("={}", s.trim())))
}

/// 式の部分を、そこで見える `LET`・`LAMBDA` の名前とともに渡す（名前を付ける所は渡さない）。
fn walk(e: &Expr, locals: &mut Vec<Arc<str>>, f: &mut dyn FnMut(&Expr, &[Arc<str>])) {
    f(e, locals);
    match e {
        Expr::Neg(x) | Expr::Plus(x) | Expr::Percent(x) | Expr::Paren(x) | Expr::At(x) => {
            walk(x, locals, f)
        }
        Expr::Bin(_, l, r) => {
            walk(l, locals, f);
            walk(r, locals, f);
        }
        Expr::Call(func, args) => {
            let depth = locals.len();
            for (i, a) in args.iter().enumerate() {
                match declared(func, args, i) {
                    // `LET` の値からは、その名前はまだ見えない
                    Some(Declared::Let(n)) => {
                        if let Some(v) = args.get(i + 1) {
                            walk(v, locals, f);
                        }
                        locals.push(n);
                    }
                    Some(Declared::Param(n, _)) => locals.push(n),
                    None if i > 0
                        && matches!(declared(func, args, i - 1), Some(Declared::Let(_))) => {}
                    None => walk(a, locals, f),
                }
            }
            locals.truncate(depth);
        }
        _ => {}
    }
}

/// 名前を付ける引数。
enum Declared {
    Let(Arc<str>),
    /// `LAMBDA` の引数（省略できるか）
    Param(Arc<str>, bool),
}

/// `i` 番目の引数が `LET`・`LAMBDA` の名前を付ける所なら、その名前。
fn declared(f: &Func, args: &[Expr], i: usize) -> Option<Declared> {
    let (Func::Lib(l), Some(Expr::Name(n))) = (f, args.get(i)) else {
        return None;
    };
    if i + 1 >= args.len() {
        return None;
    }
    match l.name() {
        "LET" if i % 2 == 0 => Some(Declared::Let(n.clone())),
        "LAMBDA" => Some(
            match n.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
                Some(x) => Declared::Param(x.into(), true),
                None => Declared::Param(n.clone(), false),
            },
        ),
        _ => None,
    }
}

fn is_local(locals: &[Arc<str>], n: &str) -> bool {
    locals.iter().any(|l| crate::eq_text(l, n))
}

/// 名前が組み込みの関数か（`BYROW(A1:B3,SUM)` の `SUM`）。
fn is_function(n: &str) -> bool {
    !matches!(Func::from_name(n), Func::Unknown(_))
}

/// 計算できる式か（未対応の関数・解釈できない部分・`known` でない名前を含まない）。
pub fn evaluable(e: &Expr, known: &dyn Fn(&str) -> bool) -> bool {
    let mut ok = true;
    walk(e, &mut Vec::new(), &mut |x, locals| {
        ok &= match x {
            Expr::Call(Func::Unknown(n), _) => is_local(locals, n) || known(n),
            Expr::Call(Func::Lib(f), _) => !f.is_outside(),
            Expr::Name(n) => is_local(locals, n) || known(n) || is_function(n),
            Expr::Opaque(_) => false,
            Expr::Table(t) => t.table.as_deref().is_none_or(known),
            // ほかのブックは、保存されている値があるときだけ計算できる
            Expr::Ref(r) => r.sheet.as_deref().is_none_or(|s| {
                let (book, a, b) = split_sheet(s);
                book.is_empty()
                    || known(&format!("{book}{a}"))
                        && b.is_none_or(|b| known(&format!("{book}{b}")))
            }),
            _ => true,
        }
    });
    ok
}

/// 式の中の名前（定義された名前かもしれないもの）を渡す。
pub fn names_in(e: &Expr, f: &mut dyn FnMut(&str)) {
    walk(e, &mut Vec::new(), &mut |x, locals| {
        if let Expr::Name(n) | Expr::Call(Func::Unknown(n), _) = x
            && !is_local(locals, n)
        {
            f(n);
        }
    });
}

/// 参照先が計算するまで分からない式（`OFFSET`・`INDIRECT`・`A1:INDEX(…)`・`A1#`）を含むか。
pub fn is_dynamic(e: &Expr) -> bool {
    any(e, &|x| match x {
        Expr::Call(Func::Range | Func::Spilled, _) => true,
        Expr::Call(Func::Lib(l), _) => matches!(l.name(), "INDIRECT" | "OFFSET"),
        _ => false,
    })
}

/// `LAMBDA` を含むか（再帰が深くなり得る）。
pub fn has_lambda(e: &Expr) -> bool {
    any(
        e,
        &|x| matches!(x, Expr::Call(Func::Lib(l), _) if l.name() == "LAMBDA"),
    )
}

/// 計算のたびに値が変わる式（`TODAY`・`NOW`・`RAND`・`OFFSET`・`INDIRECT` などを含む）か。
pub fn is_volatile(e: &Expr) -> bool {
    any(
        e,
        &|x| matches!(x, Expr::Call(Func::Lib(l), _) if l.is_volatile()),
    )
}

/// 式が `SUBTOTAL`・`AGGREGATE` を含むか。
pub fn has_subtotal(e: &Expr) -> bool {
    any(
        e,
        &|x| matches!(x, Expr::Call(Func::Lib(l), _) if matches!(l.name(), "SUBTOTAL" | "AGGREGATE")),
    )
}

/// 3 次元の参照は両端を付け替える。
fn map_sheet(s: &str, map: &dyn Fn(&str) -> Option<Arc<str>>) -> Option<Arc<str>> {
    let (book, a, b) = split_sheet(s);
    let Some(b) = b else {
        return map(s);
    };
    if let Some(n) = map(s) {
        return Some(n);
    }
    let a = map(&format!("{book}{a}"))?;
    let b = map(&format!("{book}{b}"))?;
    Some(format!("{a}:{}", split_sheet(&b).1).into())
}

/// 式の中のテーブルの参照を渡す。
pub fn tables_in(e: &Expr, f: &mut dyn FnMut(&crate::TableRef)) {
    walk(e, &mut Vec::new(), &mut |x, _| {
        if let Expr::Table(t) = x {
            f(t);
        }
    });
}

/// 式の中のテーブルの参照と、ほかの名前（テーブルの名前だけの参照も）を `f` で置き換える。
pub fn map_tables(e: &Expr, f: &dyn Fn(&Expr) -> Option<Expr>) -> Expr {
    let sub = |x: &Expr| Box::new(map_tables(x, f));
    match e {
        Expr::Table(_) | Expr::Name(_) => f(e).unwrap_or_else(|| e.clone()),
        Expr::Neg(x) => Expr::Neg(sub(x)),
        Expr::Plus(x) => Expr::Plus(sub(x)),
        Expr::Percent(x) => Expr::Percent(sub(x)),
        Expr::Paren(x) => Expr::Paren(sub(x)),
        Expr::At(x) => Expr::At(sub(x)),
        Expr::Bin(op, l, r) => Expr::Bin(*op, sub(l), sub(r)),
        Expr::Call(c, args) => {
            Expr::Call(c.clone(), args.iter().map(|a| map_tables(a, f)).collect())
        }
        e => e.clone(),
    }
}

/// 参照のシート名を付け替える（`map` が `None` を返したシートへの参照は `#REF!`）。
pub fn rename_sheets(e: &Expr, map: &dyn Fn(&str) -> Option<Arc<str>>) -> Expr {
    let sub = |x: &Expr| Box::new(rename_sheets(x, map));
    match e {
        Expr::Ref(r) => match &r.sheet {
            Some(s) => match map_sheet(s, map) {
                Some(n) => Expr::Ref(Ref {
                    sheet: Some(n),
                    area: r.area,
                }),
                None => Expr::Err(Error::Ref),
            },
            None => e.clone(),
        },
        Expr::Neg(x) => Expr::Neg(sub(x)),
        Expr::Plus(x) => Expr::Plus(sub(x)),
        Expr::Percent(x) => Expr::Percent(sub(x)),
        Expr::Paren(x) => Expr::Paren(sub(x)),
        Expr::At(x) => Expr::At(sub(x)),
        Expr::Bin(op, l, r) => Expr::Bin(*op, sub(l), sub(r)),
        Expr::Call(f, args) => Expr::Call(
            f.clone(),
            args.iter().map(|a| rename_sheets(a, map)).collect(),
        ),
        Expr::Opaque(t) => {
            Expr::Opaque(crate::opaque::map_sheets(t, &|s| map_sheet(s, map)).into())
        }
        e => e.clone(),
    }
}

/// 式の中の参照を `f` で置き換える（`None` ならそのまま。計算できない式の中は変えない）。
pub fn map_refs(e: &Expr, f: &dyn Fn(&Ref) -> Option<Ref>) -> Expr {
    let sub = |x: &Expr| Box::new(map_refs(x, f));
    match e {
        Expr::Ref(r) => f(r).map_or_else(|| e.clone(), Expr::Ref),
        Expr::Neg(x) => Expr::Neg(sub(x)),
        Expr::Plus(x) => Expr::Plus(sub(x)),
        Expr::Percent(x) => Expr::Percent(sub(x)),
        Expr::Paren(x) => Expr::Paren(sub(x)),
        Expr::At(x) => Expr::At(sub(x)),
        Expr::Bin(op, l, r) => Expr::Bin(*op, sub(l), sub(r)),
        Expr::Call(n, args) => Expr::Call(n.clone(), args.iter().map(|a| map_refs(a, f)).collect()),
        e => e.clone(),
    }
}

/// ファイルでの関数の名前（新しい関数には `_xlfn.` が付く）。
fn file_name(f: &Func) -> String {
    let prefix = match f {
        Func::Xlookup
        | Func::Concat
        | Func::Textjoin
        | Func::Textsplit
        | Func::Ifs
        | Func::Percentile {
            name: "PERCENTILE.INC" | "PERCENTILE.EXC",
            ..
        } => "_xlfn.",
        Func::Lib(l) => match l.since() {
            Since::Old => "",
            Since::Xlfn => "_xlfn.",
            Since::Xlws => "_xlfn._xlws.",
        },
        _ => "",
    };
    let name = match f.name() {
        "YEN" => "DOLLAR",
        "DOLLAR" => "USDOLLAR",
        "JIS" => "DBCS",
        n => n,
    };
    format!("{prefix}{name}")
}

/// Excel のファイルに書く式の文字列（`=` なし）。`array` は配列の式として書くか、`known` は定義された名前か。
pub fn for_file(e: &Expr, array: bool, known: &dyn Fn(&str) -> bool) -> Result<String, FileError> {
    fn go(
        e: &Expr,
        array: bool,
        depth: usize,
        locals: &mut Vec<Arc<str>>,
        known: &dyn Fn(&str) -> bool,
    ) -> Result<Expr, FileError> {
        let mut sub = |x: &Expr| go(x, array, depth, locals, known).map(Box::new);
        Ok(match e {
            Expr::Ref(r) => {
                let a = &r.area;
                let rows_ok = a.r0 < EXCEL_ROWS && (a.r1 < EXCEL_ROWS || a.kind == AreaKind::Cols);
                let cols_ok = a.c0 <= MAX_COL && (a.c1 <= MAX_COL || a.kind == AreaKind::Rows);
                if !rows_ok || !cols_ok {
                    return Err(FileError::OutOfGrid);
                }
                e.clone()
            }
            Expr::Table(t) => Expr::Table(Arc::new(crate::TableRef {
                file: true,
                ..(**t).clone()
            })),
            Expr::Text(s) if s.encode_utf16().count() > 255 => return Err(FileError::Limit),
            Expr::Neg(x) => Expr::Neg(sub(x)?),
            Expr::Plus(x) => Expr::Plus(sub(x)?),
            Expr::Percent(x) => Expr::Percent(sub(x)?),
            Expr::Paren(x) => Expr::Paren(sub(x)?),
            Expr::Bin(op, l, r) => Expr::Bin(*op, sub(l)?, sub(r)?),
            Expr::At(x) if array => {
                Expr::Call(Func::Unknown("_xlfn.SINGLE".into()), vec![*sub(x)?])
            }
            Expr::At(x) => *sub(x)?,
            Expr::Name(n) if is_local(locals, n) => Expr::Name(format!("_xlpm.{n}").into()),
            Expr::Name(n) if is_function(n) && !known(n) => {
                Expr::Name(format!("_xleta.{}", n.to_ascii_uppercase()).into())
            }
            Expr::Call(f, args) => {
                if matches!(f, Func::LowValue | Func::HighValue | Func::CblMove) {
                    return Err(FileError::Cobol);
                }
                if depth >= 64
                    || args.len() > 255
                    || FuncInfo::find(f.name()).is_some_and(|i| !i.accepts(args.len()))
                {
                    return Err(FileError::Limit);
                }
                let outer = locals.len();
                let mut out = Vec::with_capacity(args.len());
                let mut pending = None;
                for (i, a) in args.iter().enumerate() {
                    out.push(match declared(f, args, i) {
                        Some(Declared::Let(n)) => {
                            let x = Expr::Name(format!("_xlpm.{n}").into());
                            pending = Some(n);
                            x
                        }
                        Some(Declared::Param(n, optional)) => {
                            let p = if optional { "_xlop" } else { "_xlpm" };
                            let x = Expr::Name(format!("{p}.{n}").into());
                            locals.push(n);
                            x
                        }
                        None => {
                            let x = go(a, array, depth + 1, locals, known)?;
                            locals.extend(pending.take());
                            x
                        }
                    });
                }
                locals.truncate(outer);
                let args = out;
                let f = match f {
                    Func::Unknown(n) if is_local(locals, n) => {
                        Func::Unknown(format!("_xlpm.{n}").into())
                    }
                    Func::Spilled => Func::Unknown("_xlfn.ANCHORARRAY".into()),
                    // `A1:.B20` は、関数の形で書く
                    Func::Trim(..) => Func::Unknown(f.name().into()),
                    Func::Unknown(_) | Func::Range | Func::Invoke | Func::Union | Func::Cross => {
                        f.clone()
                    }
                    f => Func::Unknown(file_name(f).into()),
                };
                Expr::Call(f, args)
            }
            e => e.clone(),
        })
    }
    let s = go(e, array, 0, &mut Vec::new(), known)?.to_string();
    if s.encode_utf16().count() > 8192 {
        return Err(FileError::Limit);
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{formula_text, parse};

    fn legacy(s: &str) -> String {
        formula_text(&from_legacy(parse(s).unwrap(), &|n| {
            (n == "列").then(|| std::sync::Arc::new(parse("=A1:A9").unwrap()))
        }))
    }

    #[test]
    fn legacy_formulas_get_implicit_intersection() {
        assert_eq!(legacy("=A1:A3*2"), "=@A1:A3*2");
        assert_eq!(legacy("=SUM(A1:A3)"), "=SUM(A1:A3)");
        assert_eq!(legacy("=SUM(A1:A3*2)"), "=SUM(@A1:A3*2)");
        assert_eq!(
            legacy("=SUMPRODUCT((A1:A3>1)*B1:B3)"),
            "=SUMPRODUCT((A1:A3>1)*B1:B3)"
        );
        assert_eq!(
            legacy("=VLOOKUP(A:A,C:D,2,FALSE)"),
            "=VLOOKUP(@A:A,C:D,2,FALSE)"
        );
        assert_eq!(legacy("=IF(A1:A3>0,B1:B3,0)"), "=IF(@A1:A3>0,@B1:B3,0)");
        assert_eq!(legacy("=列*2+他"), "=@列*2+他");
        assert_eq!(
            legacy("=MATCH(1,INDEX((A1:A3=1)*(B1:B3=2),0),0)"),
            "=MATCH(1,INDEX((A1:A3=1)*(B1:B3=2),0),0)"
        );
    }

    #[test]
    fn detects_array_formulas() {
        let no = |_: &str| None;
        for s in [
            "=A1:A3*2",
            "=SUM(A1:A3*2)",
            "=UNIQUE(A1:A3)",
            "=SUM(ROW(1:3))",
        ] {
            assert!(needs_array(&parse(s).unwrap(), &no), "{s}");
        }
        for s in [
            "=A1*2",
            "=SUM(A1:A3)",
            "=@A1:A3*2",
            "=SUMPRODUCT(A1:A3*2)",
            "=ROW()",
            "=XLOOKUP(A1,B:B,C:C)",
        ] {
            assert!(!needs_array(&parse(s).unwrap(), &no), "{s}");
        }
    }

    /// 名前を使う式を、本物の Excel が配列の式として保存するかどうか。
    #[test]
    fn names_make_array_formulas_like_excel() {
        let of = |n: &str| {
            let f = match n {
                "one" => "=Sheet1!$A$1",
                "con" => "=-0.1",
                "rng" => "=Sheet1!$A$1:$C$1",
                "fml" => "=Sheet1!$A$1*2",
                "nest" => "=con",
                _ => return None,
            };
            Some(std::sync::Arc::new(parse(f).unwrap()))
        };
        for (f, want) in [
            ("=one", false),
            ("=con+1", false),
            ("=INDEX(one,1)", false),
            ("=rng", true),
            ("=SUM(rng)", false),
            ("=INDEX(rng,1)", false),
            ("=ROW(rng)", true),
            ("=OFFSET(rng,0,0)", true),
            ("=OFFSET(one,0,0)", false),
            ("=fml", true),
            ("=IF(1,fml)", true),
            ("=INDEX(fml,1)", true),
            ("=INDEX(fml,1,1)", false),
            ("=nest+1", true),
        ] {
            assert_eq!(needs_array(&parse(f).unwrap(), &of), want, "{f}");
        }
    }

    #[test]
    fn writes_file_names() {
        let f = |s: &str, a| for_file(&parse(s).unwrap(), a, &|_| false);
        assert_eq!(
            f("=XLOOKUP(A1,B:B,C:C)+SUM(1)", false).unwrap(),
            "_xlfn.XLOOKUP(A1,B:B,C:C)+SUM(1)"
        );
        assert_eq!(
            f("=FILTER(A1:A3,B1:B3)", true).unwrap(),
            "_xlfn._xlws.FILTER(A1:A3,B1:B3)"
        );
        assert_eq!(f("=@A1:A3*2", false).unwrap(), "A1:A3*2");
        assert_eq!(
            f("=YEN(DOLLAR(1))&JIS(A1)", false).unwrap(),
            "DOLLAR(USDOLLAR(1))&DBCS(A1)"
        );
        assert_eq!(
            formula_text(&parse_file("DOLLAR(USDOLLAR(1))&DBCS(A1)")),
            "=YEN(DOLLAR(1))&JIS(A1)"
        );
        assert_eq!(f("=@A1:A3*2", true).unwrap(), "_xlfn.SINGLE(A1:A3)*2");
        assert_eq!(f("=CBL.LOW-VALUE()", false), Err(FileError::Cobol));
        assert_eq!(f("=A2000000", false), Err(FileError::OutOfGrid));
        assert_eq!(f("=ABS()", false), Err(FileError::Limit));
        // 読み直すと同じ式
        for s in ["=@A1:A3*2", "=@(A1:A3+1)", "=UNIQUE(A1:A3)", "=FOO.BAR(1)"] {
            let e = parse(s).unwrap();
            assert_eq!(
                parse(&for_file(&e, true, &|_| false).unwrap()).unwrap(),
                e,
                "{s}"
            );
        }
    }
}

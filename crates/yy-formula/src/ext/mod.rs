//! 表で持つ関数（Excel の関数のうち、[`crate::parse::Func`] の項目にないもの）。
//!
//! 関数は [`TABLE`] に名前の順に並べる。1 つの値を受け取って 1 つの値を返す関数（[`Kind::Each`]）は、引数の
//! 評価・エラーの伝播・配列の要素ごとの計算をここでまとめて行う。範囲を受け取る関数（[`Kind::Raw`]）は
//! 引数の式をそのまま受け取る。

mod bond;
mod complex;
mod date;
mod db;
mod dist;
mod eng;
mod ets;
mod finance;
mod group;
mod info;
mod lambda;
mod lookup;
mod math;
mod probe;
mod refs;
mod regex;
mod regress;
mod spell;
mod stat;
mod table;
mod text;
mod trig;
mod xml;

use std::sync::Arc;

use crate::eval::{Context, MAX_ARRAY, Raw as RawVal, eval, num, resolve};
use crate::parse::Expr;
use crate::{Array, Error, FuncInfo, Val};

pub(crate) type EachFn = fn(&[Val], &Context<'_>) -> Result<Val, Error>;
pub(crate) type RawFn = fn(&[Expr], &Context<'_>) -> Val;
pub(crate) type RefFn = fn(&[Expr], &Context<'_>) -> RawVal;

/// 引数の場所（`.xlsx` の式の変換で使う）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArgPlace {
    /// 1 つの値
    Scalar,
    /// 範囲
    Range,
    /// 要素ごとに計算する
    Array,
    /// 関数のある場所と同じ（`CHOOSE` の値など）
    Outer,
}

pub(crate) enum Kind {
    /// 要素ごと（引数のエラーは伝える）
    Each(EachFn),
    /// 要素ごと（エラーも受け取る）
    EachErr(EachFn),
    /// 引数の式を受け取る（引数の場所。足りない分は最後のもの）
    Raw(RawFn, &'static [ArgPlace]),
    /// 引数の式を受け取り、参照も返せる（`OFFSET`・`INDEX`・`LET` など）
    Ref(RefFn, &'static [ArgPlace]),
    /// 計算しない（外部への接続や、ほかのプログラムの実行が要る）。式は残し、入力したときはこのエラーになる
    Outside(Error),
}

/// 関数が入った時期（ファイルでの接頭辞）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Since {
    Old,
    /// `_xlfn.`
    Xlfn,
    /// `_xlfn._xlws.`
    Xlws,
}

pub(crate) struct Def {
    pub info: FuncInfo,
    pub kind: Kind,
    pub since: Since,
}

/// 表の関数（番号）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LibFn(u16);

impl LibFn {
    pub(crate) fn find(up: &str) -> Option<LibFn> {
        let up = if up == "DBCS" { "JIS" } else { up };
        table::TABLE
            .binary_search_by(|d| d.info.name.cmp(up))
            .ok()
            .map(|i| LibFn(i as u16))
    }

    fn def(self) -> &'static Def {
        &table::TABLE[self.0 as usize]
    }

    pub fn name(self) -> &'static str {
        self.def().info.name
    }

    pub(crate) fn since(self) -> Since {
        self.def().since
    }

    pub(crate) fn arg_place(self, i: usize) -> ArgPlace {
        let d = self.def();
        match &d.kind {
            Kind::Each(_) | Kind::EachErr(_) => ArgPlace::Scalar,
            Kind::Outside(_) => ArgPlace::Range,
            Kind::Raw(_, places) | Kind::Ref(_, places) => {
                let i = d.info.param_index(i).unwrap_or(i);
                *places.get(i).or(places.last()).unwrap_or(&ArgPlace::Range)
            }
        }
    }

    /// 計算しない関数か（外部への接続や、ほかのプログラムの実行が要る）。
    pub fn is_outside(self) -> bool {
        matches!(self.def().kind, Kind::Outside(_))
    }

    /// 引数の参照を、値を読まずに使う関数か（位置・形・式だけを見る）。
    pub fn looks_only(self, args: &[Expr]) -> bool {
        match self.name() {
            "AREAS" | "COLUMN" | "COLUMNS" | "FORMULATEXT" | "ISFORMULA" | "ISREF" | "ROW"
            | "ROWS" | "SHEET" | "SHEETS" => true,
            "CELL" => matches!(args.first(), Some(Expr::Text(t))
                if !["contents", "type", "prefix"].iter().any(|k| t.eq_ignore_ascii_case(k))),
            _ => false,
        }
    }

    pub(crate) fn is_volatile(self) -> bool {
        matches!(
            self.name(),
            "CELL"
                | "FORMULATEXT"
                | "INDIRECT"
                | "INFO"
                | "ISFORMULA"
                | "NOW"
                | "OFFSET"
                | "RAND"
                | "PIVOTBY"
                | "RANDARRAY"
                | "RANDBETWEEN"
                | "SHEET"
                | "SHEETS"
                | "TODAY"
        )
    }

    /// 配列を返す（スピルする）関数か。
    pub(crate) fn returns_array(self) -> bool {
        matches!(
            self.name(),
            "BYCOL"
                | "BYROW"
                | "CELL"
                | "CHOOSECOLS"
                | "CHOOSEROWS"
                | "DROP"
                | "EXPAND"
                | "FILTER"
                | "FILTERXML"
                | "FREQUENCY"
                | "GROUPBY"
                | "GROWTH"
                | "HSTACK"
                | "INDIRECT"
                | "LAMBDA"
                | "LET"
                | "LINEST"
                | "LOGEST"
                | "MAKEARRAY"
                | "MAP"
                | "MINVERSE"
                | "MMULT"
                | "MODE.MULT"
                | "MUNIT"
                | "OFFSET"
                | "RANDARRAY"
                | "REDUCE"
                | "REGEXEXTRACT"
                | "SCAN"
                | "SEQUENCE"
                | "SORT"
                | "SORTBY"
                | "TAKE"
                | "TOCOL"
                | "TOROW"
                | "TRANSPOSE"
                | "TREND"
                | "TRIMRANGE"
                | "UNIQUE"
                | "VSTACK"
                | "WRAPCOLS"
                | "WRAPROWS"
        )
    }

    /// 2 セル以上の範囲を渡すと、スピルせずに `#VALUE!` になる関数か（もと「分析ツール」の関数。配列は使える）。
    fn single_cells(self) -> bool {
        let name = self.name();
        name.starts_with("IM")
            || matches!(
                name,
                "ACCRINT"
                    | "ACCRINTM"
                    | "AMORDEGRC"
                    | "AMORLINC"
                    | "BESSELI"
                    | "BESSELJ"
                    | "BESSELK"
                    | "BESSELY"
                    | "BIN2DEC"
                    | "BIN2HEX"
                    | "BIN2OCT"
                    | "COMPLEX"
                    | "CONVERT"
                    | "COUPDAYBS"
                    | "COUPDAYS"
                    | "COUPDAYSNC"
                    | "COUPNCD"
                    | "COUPNUM"
                    | "COUPPCD"
                    | "CUMIPMT"
                    | "CUMPRINC"
                    | "DEC2BIN"
                    | "DEC2HEX"
                    | "DEC2OCT"
                    | "DELTA"
                    | "DISC"
                    | "DOLLARDE"
                    | "DOLLARFR"
                    | "DURATION"
                    | "EDATE"
                    | "EFFECT"
                    | "EOMONTH"
                    | "ERF"
                    | "ERF.PRECISE"
                    | "ERFC"
                    | "ERFC.PRECISE"
                    | "FACTDOUBLE"
                    | "GESTEP"
                    | "HEX2BIN"
                    | "HEX2DEC"
                    | "HEX2OCT"
                    | "INTRATE"
                    | "ISEVEN"
                    | "ISODD"
                    | "MDURATION"
                    | "MROUND"
                    | "NOMINAL"
                    | "OCT2BIN"
                    | "OCT2DEC"
                    | "OCT2HEX"
                    | "ODDFPRICE"
                    | "ODDFYIELD"
                    | "ODDLPRICE"
                    | "ODDLYIELD"
                    | "PRICE"
                    | "PRICEDISC"
                    | "PRICEMAT"
                    | "QUOTIENT"
                    | "RANDBETWEEN"
                    | "RECEIVED"
                    | "SQRTPI"
                    | "TBILLEQ"
                    | "TBILLPRICE"
                    | "TBILLYIELD"
                    | "WEEKNUM"
                    | "YEARFRAC"
                    | "YIELD"
                    | "YIELDDISC"
                    | "YIELDMAT"
            )
    }

    /// 共有式でまとめて計算できるか（要素ごとの関数で、引数の数が正しい）。
    pub(crate) fn vectorizable(self, args: usize) -> bool {
        !self.is_volatile()
            && matches!(self.def().kind, Kind::Each(_) | Kind::EachErr(_))
            && self.info().accepts(args)
    }

    pub(crate) fn info(self) -> &'static FuncInfo {
        &self.def().info
    }

    /// 1 つの値どうしで計算する。
    pub(crate) fn call_each(self, v: &[Val], cx: &Context<'_>) -> Val {
        let (f, errors) = match self.def().kind {
            Kind::Each(f) => (f, false),
            Kind::EachErr(f) => (f, true),
            Kind::Outside(e) => return Val::Err(e),
            Kind::Raw(..) | Kind::Ref(..) => return Val::Err(Error::Value),
        };
        if !errors && let Some(Val::Err(e)) = v.iter().find(|x| matches!(x, Val::Err(_))) {
            return Val::Err(*e);
        }
        match f(v, cx) {
            Ok(Val::Num(n)) => crate::eval::finite(n),
            Ok(v) => v,
            Err(e) => Val::Err(e),
        }
    }

    /// 計算する（参照を返せる関数は参照のまま）。
    pub(crate) fn resolve(self, args: &[Expr], cx: &Context<'_>) -> RawVal {
        if !self.info().accepts(args.len()) {
            return RawVal::err(Error::Value);
        }
        match self.def().kind {
            Kind::Ref(f, _) => f(args, cx),
            _ => RawVal::V(self.call(args, cx)),
        }
    }

    pub(crate) fn call(self, args: &[Expr], cx: &Context<'_>) -> Val {
        if !self.info().accepts(args.len()) {
            return Val::Err(Error::Value);
        }
        if let Kind::Outside(e) = self.def().kind {
            return Val::Err(e);
        }
        if let Kind::Raw(f, _) = self.def().kind {
            return match f(args, cx) {
                Val::Num(n) => crate::eval::finite(n),
                v => v,
            };
        }
        if matches!(self.def().kind, Kind::Ref(..)) {
            return self.resolve(args, cx).val(cx);
        }
        // `N`・`T` は範囲の始めのセルだけを読む（参照の配列 `OFFSET(A1,{0;1;2},0)` も 1 つずつ）
        let vals: Vec<Val> = if self.single_cells() {
            args.iter()
                .map(|a| match resolve(a, cx) {
                    RawVal::R(_, r) if r.rows() > 1 || r.cols() > 1 => Val::Err(Error::Value),
                    r => r.val(cx),
                })
                .collect()
        } else if matches!(self.name(), "N" | "T") {
            args.iter()
                .map(|a| match resolve(a, cx) {
                    RawVal::R(s, r) => cx.grid.get(s, r.r0, r.c0),
                    r => r.firsts(cx).val(cx),
                })
                .collect()
        } else {
            args.iter().map(|a| eval(a, cx)).collect()
        };
        lift(&vals, &|v| self.call_each(v, cx))
    }
}

/// 表の関数の説明。
pub(crate) fn infos() -> impl Iterator<Item = &'static FuncInfo> {
    table::TABLE.iter().map(|d| &d.info)
}

pub(crate) use probe::trimmed;

/// 配列の引数があれば要素ごとに `f` を呼ぶ（1 行・1 列は広げ、はみ出た部分は `#N/A`）。
pub(crate) fn lift(vals: &[Val], f: &dyn Fn(&[Val]) -> Val) -> Val {
    let mut dims = None;
    for v in vals {
        if let Val::Array(a) = v {
            let (r, c) = dims.unwrap_or((1, 1));
            dims = Some((a.rows.max(r), a.cols.max(c)));
        }
    }
    let Some((rows, cols)) = dims else {
        return f(vals);
    };
    if rows as u64 * cols as u64 > MAX_ARRAY {
        return Val::Err(Error::Num);
    }
    let mut data = Vec::with_capacity(rows * cols);
    let mut one = vec![Val::Empty; vals.len()];
    for r in 0..rows {
        for c in 0..cols {
            for (o, v) in one.iter_mut().zip(vals) {
                *o = match v {
                    Val::Array(a) => {
                        let rr = if a.rows == 1 { 0 } else { r };
                        let cc = if a.cols == 1 { 0 } else { c };
                        if rr < a.rows && cc < a.cols {
                            a.get(rr, cc).clone()
                        } else {
                            Val::Err(Error::NA)
                        }
                    }
                    v => v.clone(),
                };
            }
            data.push(match f(&one) {
                Val::Array(a) => a.data.first().cloned().unwrap_or_default(),
                v => v,
            });
        }
    }
    Val::Array(Arc::new(Array::new(rows, cols, data)))
}

/// 引数のエラーをそのまま返す。2 セル以上の範囲を渡した印（[`FuncId::single_cells`]）の `#VALUE!` だけは、
/// 先に調べるほかの引数の誤りがあれば、そちらのエラーにするので残す。
fn own_errors(v: &[Val]) -> Result<(), Error> {
    match v
        .iter()
        .find(|x| matches!(x, Val::Err(e) if *e != Error::Value))
    {
        Some(Val::Err(e)) => Err(*e),
        _ => Ok(()),
    }
}

/// `i` 番目の引数の数値。
fn n(v: &[Val], i: usize, cx: &Context<'_>) -> Result<f64, Error> {
    num(v.get(i).unwrap_or(&Val::Empty), cx.sys)
}

/// `i` 番目の引数の数値（なければ `default`。`F(1,)` のように空なら 0）。
fn n_or(v: &[Val], i: usize, default: f64, cx: &Context<'_>) -> Result<f64, Error> {
    if i < v.len() {
        n(v, i, cx)
    } else {
        Ok(default)
    }
}

/// `i` 番目の引数の文字列。
fn s(v: &[Val], i: usize) -> Result<String, Error> {
    crate::eval::text(v.get(i).unwrap_or(&Val::Empty).cell())
}

/// 配列の結果。1 行 1 列でも配列のまま返す（`TYPE` が 64 になるなど、1 つの値とは扱いが違う）。
fn array(rows: usize, cols: usize, data: Vec<Val>) -> Val {
    if rows == 0 || cols == 0 {
        return Val::Err(Error::Calc);
    }
    Val::Array(Arc::new(Array::new(rows, cols, data)))
}

/// 引数を配列として読む（1 つの値は 1×1）。
fn matrix(e: &Expr, cx: &Context<'_>) -> Result<Arc<Array>, Error> {
    to_matrix(eval(e, cx))
}

fn to_matrix(v: Val) -> Result<Arc<Array>, Error> {
    match v {
        Val::Array(a) => Ok(a),
        Val::Err(e) => Err(e),
        v => Ok(Arc::new(Array::new(1, 1, vec![v]))),
    }
}

/// `ok` でなければ `#NUM!`。
fn need(ok: bool) -> Result<(), Error> {
    if ok { Ok(()) } else { Err(Error::Num) }
}

/// `Result` を値に。
fn done(r: Result<Val, Error>) -> Val {
    r.unwrap_or_else(Val::Err)
}

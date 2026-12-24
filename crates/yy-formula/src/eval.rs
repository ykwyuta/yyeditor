//! 式の評価（15 章 7.2）。
//!
//! 型の変換は Excel に合わせる: 四則演算では数値に見える文字列を数値にし（`="3"+1` は 4）、空は 0、
//! 真偽値は 1・0。比較は 数値 < 文字列 < 真偽値、文字列は大文字・小文字を区別しない。配列（範囲）
//! どうしの演算は要素ごとで、結果はスピルする。

use std::cmp::Ordering;
use std::sync::Arc;

use yy_numfmt::{DateSystem, Parsed};

use crate::parse::{Area, AreaKind, BinOp, Expr, Func};
use crate::{Array, Cell, Error, Grid, Val, cmp_text, func};

/// 1 つの配列（スピル）の大きさの上限（セルの数）。
pub(crate) const MAX_ARRAY: u64 = 5_000_000;

/// 評価の環境。
#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub grid: &'a dyn Grid,
    /// 式のあるシート
    pub sheet: usize,
    pub sys: DateSystem,
    /// 1 回の再計算の間の覚え書き（同じ範囲の `SUMIFS` をまとめる。なければまとめない）
    pub cache: Option<&'a crate::Cache>,
    /// 相対参照の行をずらす数（共有式の各行。ふつうは 0）
    pub offset: i64,
    /// 式のあるセルの行（0 始まり。共有式は 1 行目で、各行は `offset` を足す。`ROW()` 用）
    pub row: u64,
    /// 式のあるセルの列（0 始まり。`COLUMN()`・`@` 用）
    pub col: u32,
    /// 今の日時（1 回の再計算の間は同じ。`TODAY`・`NOW` 用。なければ `#VALUE!`）
    pub now: Option<yy_numfmt::DateTime>,
    /// `LET`・`LAMBDA` の名前
    pub scope: Option<&'a Arc<Scope>>,
    /// 名前・`LAMBDA` を通した深さ（式の高さの合計。[`MAX_DEPTH`] まで）
    pub depth: u32,
}

/// 名前・`LAMBDA` の呼び出しの深さ（通した式の高さの合計）の上限。
pub(crate) const MAX_DEPTH: u32 = 40_000;

/// 参照も含む値（`OFFSET`・`INDEX` などの結果。範囲は使っている範囲に縮める前）。
/// 参照の並び（作れなかったものはエラー）。
pub(crate) type Areas = Vec<Result<(usize, Area), Error>>;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Raw {
    V(Val),
    R(usize, Area),
    /// 参照の配列（`OFFSET(A1,{0;1;2},0)`。行・列の数）
    Many(usize, usize, Areas),
    /// 3 次元の参照（始めと終わりのシート。集計の関数だけが受け取れる）
    Span(usize, usize, Area),
    /// 参照の和（`(A1,B2)`。集計の関数などだけが受け取れる）
    Areas(Vec<(usize, Area)>),
}

impl Raw {
    pub(crate) fn err(e: Error) -> Raw {
        Raw::V(Val::Err(e))
    }

    pub(crate) fn arg(self, cx: &Context<'_>) -> Arg {
        match self {
            Raw::V(v) => Arg::V(v),
            Raw::R(s, a) => Arg::R(s, clamp(cx, s, &a)),
            Raw::Span(..) => Arg::V(Val::Err(Error::Ref)),
            Raw::Areas(_) => Arg::V(Val::Err(Error::Value)),
            // 1 つずつの範囲として受け取る関数（`SUBTOTAL`・`N` など）のほかでは使えない
            Raw::Many(r, c, list) => {
                let data = list
                    .into_iter()
                    .map(|x| Val::Err(x.err().unwrap_or(Error::Value)))
                    .collect();
                Arg::V(Val::Array(Arc::new(Array::new(r, c, data))))
            }
        }
    }

    pub(crate) fn val(self, cx: &Context<'_>) -> Val {
        value(self.arg(cx), cx)
    }

    /// 参照の配列なら、それぞれの左上のセルの値の配列にする（`N`・`T`・`SUM`）。
    pub(crate) fn firsts(self, cx: &Context<'_>) -> Raw {
        match self {
            Raw::Many(r, c, list) => {
                let data = list
                    .into_iter()
                    .map(|x| match x {
                        Ok((s, a)) => cx.grid.get(s, a.r0, a.c0),
                        Err(e) => Val::Err(e),
                    })
                    .collect();
                Raw::V(Val::Array(Arc::new(Array::new(r, c, data))))
            }
            x => x,
        }
    }
}

/// `LET`・`LAMBDA` の名前（内側から外側へつながる）。
#[derive(Debug, PartialEq)]
pub struct Scope {
    pub(crate) name: Arc<str>,
    pub(crate) val: Bound,
    next: Option<Arc<Scope>>,
    /// つながりと、値が持つ `LAMBDA` の入れ子の深さ（解放の再帰を抑える）
    nest: u32,
}

/// 名前の値。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Bound {
    Raw(Raw),
    /// 省略した引数（`ISOMITTED`）
    Omitted,
}

/// `LAMBDA` の値。
#[derive(Debug, PartialEq)]
pub struct Lambda {
    pub(crate) params: Vec<Param>,
    pub(crate) body: Body,
    scope: Option<Arc<Scope>>,
    offset: i64,
    height: u32,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Param {
    pub(crate) name: Arc<str>,
    pub(crate) optional: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Body {
    Expr(Expr),
    /// 組み込みの関数（`BYROW(A1:B3,SUM)`）
    Func(crate::Func),
}

impl Scope {
    /// 名前を足す（つながりが深すぎれば `None`）。
    pub(crate) fn push(
        next: Option<&Arc<Scope>>,
        name: Arc<str>,
        val: Bound,
    ) -> Option<Arc<Scope>> {
        let inner = match &val {
            Bound::Raw(Raw::V(Val::Lambda(l))) => l.scope.as_ref().map_or(0, |s| s.nest),
            _ => 0,
        };
        let nest = inner.max(next.map_or(0, |s| s.nest)) + 1;
        (nest <= 2000).then(|| {
            Arc::new(Scope {
                name,
                val,
                next: next.cloned(),
                nest,
            })
        })
    }

    pub(crate) fn find<'s>(mut at: Option<&'s Arc<Scope>>, name: &str) -> Option<&'s Bound> {
        while let Some(s) = at {
            if crate::eq_text(&s.name, name) {
                return Some(&s.val);
            }
            at = s.next.as_ref();
        }
        None
    }
}

impl Lambda {
    pub(crate) fn new(params: Vec<Param>, body: Expr, cx: &Context<'_>) -> Lambda {
        let height = height(&body);
        Lambda {
            params,
            body: Body::Expr(body),
            scope: cx.scope.cloned(),
            offset: cx.offset,
            height,
        }
    }

    fn builtin(f: crate::Func) -> Lambda {
        Lambda {
            params: Vec::new(),
            body: Body::Func(f),
            scope: None,
            offset: 0,
            height: 2,
        }
    }

    /// 組み込みの関数なら、その名前。
    pub(crate) fn func_name(&self) -> Option<&str> {
        match &self.body {
            Body::Func(f) => Some(f.name()),
            Body::Expr(_) => None,
        }
    }

    /// 引数の数が合うか。
    pub(crate) fn accepts(&self, n: usize) -> bool {
        match &self.body {
            Body::Func(f) => crate::FuncInfo::find(f.name()).is_none_or(|i| i.accepts(n)),
            Body::Expr(_) => {
                n <= self.params.len() && self.params.iter().skip(n).all(|p| p.optional)
            }
        }
    }

    pub(crate) fn invoke(&self, args: Vec<Bound>, cx: &Context<'_>) -> Raw {
        let depth = cx.depth + self.height + 2;
        if depth > MAX_DEPTH || cx.cache.is_some_and(|c| !c.tick()) {
            return Raw::err(Error::Num);
        }
        let mut scope = self.scope.clone();
        let mut push = |name: Arc<str>, v: Bound| match Scope::push(scope.as_ref(), name, v) {
            Some(s) => {
                scope = Some(s);
                true
            }
            None => false,
        };
        let call;
        let body = match &self.body {
            Body::Expr(e) => {
                if args.len() > self.params.len() {
                    return Raw::err(Error::Value);
                }
                let mut args = args.into_iter();
                for p in &self.params {
                    let v = match args.next() {
                        Some(Bound::Omitted) if !p.optional => Bound::Raw(Raw::V(Val::Empty)),
                        Some(v) => v,
                        None if p.optional => Bound::Omitted,
                        None => return Raw::err(Error::Value),
                    };
                    if !push(p.name.clone(), v) {
                        return Raw::err(Error::Num);
                    }
                }
                e
            }
            Body::Func(f) => {
                if crate::FuncInfo::find(f.name()).is_some_and(|i| !i.accepts(args.len())) {
                    return Raw::err(Error::Value);
                }
                let names: Vec<Arc<str>> = (0..args.len())
                    .map(|i| Arc::from(format!("\u{1}{i}")))
                    .collect();
                for (n, v) in names.iter().zip(args) {
                    if !push(n.clone(), v) {
                        return Raw::err(Error::Num);
                    }
                }
                call = Expr::Call(f.clone(), names.into_iter().map(Expr::Name).collect());
                &call
            }
        };
        resolve(
            body,
            &Context {
                scope: scope.as_ref(),
                depth,
                offset: self.offset,
                ..*cx
            },
        )
    }
}

/// 式の木の高さ。
fn height(e: &Expr) -> u32 {
    1 + match e {
        Expr::Neg(x) | Expr::Plus(x) | Expr::Percent(x) | Expr::Paren(x) | Expr::At(x) => height(x),
        Expr::Bin(_, l, r) => height(l).max(height(r)),
        Expr::Call(_, args) => args.iter().map(height).max().unwrap_or(0),
        _ => 0,
    }
}

/// 引数（参照は値にせずに渡す。`SUMIFS` などは列を直接読む）。
pub(crate) enum Arg {
    V(Val),
    /// シート・範囲（使っている範囲に縮めたもの。空なら `None`）
    R(usize, Option<Area>),
}

/// 式を評価する。結果が配列ならスピルする。
pub fn eval(e: &Expr, cx: &Context<'_>) -> Val {
    value(arg(e, cx), cx)
}

/// 範囲を使っている範囲に縮める（列全体・行全体の参照）。
pub(crate) fn clamp(cx: &Context<'_>, sheet: usize, a: &Area) -> Option<Area> {
    let (rows, cols) = cx.grid.used(sheet);
    let mut a = *a;
    if a.r1 == u64::MAX {
        if rows == 0 || a.r0 >= rows {
            return None;
        }
        a.r1 = rows - 1;
    }
    if a.c1 == u32::MAX {
        if cols == 0 || a.c0 >= cols {
            return None;
        }
        a.c1 = cols - 1;
    }
    Some(a)
}

pub(crate) fn arg(e: &Expr, cx: &Context<'_>) -> Arg {
    resolve(e, cx).arg(cx)
}

/// 式を評価する（参照は参照のまま）。
pub(crate) fn resolve(e: &Expr, cx: &Context<'_>) -> Raw {
    let at = |r: Result<(usize, Area), Error>| match r {
        Ok((s, a)) => Raw::R(s, a),
        Err(e) => Raw::err(e),
    };
    match e {
        Expr::Ref(r) => match r.sheet.as_deref().map(crate::parse::split_sheet) {
            Some((book, a, Some(b))) if is_span(e, cx) => {
                span(book, a, b, r, cx).unwrap_or_else(Raw::err)
            }
            _ => at(sheet_area(r, cx)),
        },
        Expr::Table(t) => at(crate::table::locate(t, cx)),
        Expr::Paren(x) => resolve(x, cx),
        Expr::Name(n) => name_value(n, cx),
        Expr::Call(f, args) if args.iter().any(|a| is_span(a, cx)) => {
            crate::func::over_sheets(f, args, cx)
        }
        Expr::Call(f @ Func::Lib(l), args) => match func::with_references(f, args, cx) {
            Some(v) => v,
            None => l.resolve(args, cx),
        },
        Expr::Call(Func::If, args) if (2..=3).contains(&args.len()) => func::if_(args, cx),
        Expr::Call(Func::Ifs, args) => func::ifs_(args, cx),
        Expr::At(x) => intersect(x, cx),
        Expr::Call(Func::Xlookup, args) => func::xlookup(args, cx),
        Expr::Call(Func::Range, args) => at(joined(args, cx)),
        Expr::Call(Func::Spilled, args) => at(spilled(args, cx)),
        Expr::Call(Func::Cross, args) => at(crossed(args, cx)),
        Expr::Call(Func::Union, args) => {
            let mut list = Vec::new();
            for a in args {
                match resolve(a, cx) {
                    Raw::R(s, a) => list.push((s, a)),
                    Raw::Areas(l) => list.extend(l),
                    Raw::V(Val::Err(e)) => return Raw::err(e),
                    _ => return Raw::err(Error::Value),
                }
            }
            Raw::Areas(list)
        }
        Expr::Call(Func::Trim(lead, tail), args) => match &args[..] {
            [x] => {
                let how = u8::from(*lead) + 2 * u8::from(*tail);
                crate::ext::trimmed(resolve(x, cx), how, how, cx)
            }
            _ => Raw::err(Error::Value),
        },
        Expr::Call(Func::Invoke, args) => match args.split_first() {
            Some((f, args)) => call_value(resolve(f, cx), args, cx),
            None => Raw::err(Error::Value),
        },
        Expr::Call(Func::Unknown(n), args) => match name_value(n, cx) {
            Raw::V(Val::Err(Error::Name)) => Raw::err(Error::Name),
            f => call_value(f, args, cx),
        },
        e => Raw::V(eval_expr(e, cx)),
    }
}

/// 名前の値（`LET`・`LAMBDA` の名前、定義された名前、組み込みの関数の順に探す）。
fn name_value(n: &str, cx: &Context<'_>) -> Raw {
    if let Some(b) = Scope::find(cx.scope, n) {
        return match b {
            Bound::Raw(r) => r.clone(),
            Bound::Omitted => Raw::V(Val::Empty),
        };
    }
    if let Some((x, c)) = cx.named(n) {
        return if c.depth > MAX_DEPTH {
            Raw::err(Error::Num)
        } else {
            resolve(&x, &c)
        };
    }
    // テーブルの名前だけなら、データの行
    if let Some((s, t)) = cx.grid.table(n) {
        let (r0, r1) = t.data();
        return Raw::R(
            s,
            Area {
                r1,
                c1: t.c1(),
                abs: [true; 4],
                kind: AreaKind::Range,
                ..Area::cell(r0, t.c0)
            },
        );
    }
    match Func::from_name(n) {
        Func::Unknown(_) => Raw::err(Error::Name),
        f => Raw::V(Val::Lambda(Arc::new(Lambda::builtin(f)))),
    }
}

/// 引数を、名前に付ける値にする。
pub(crate) fn bound(e: &Expr, cx: &Context<'_>) -> Bound {
    match e {
        Expr::Missing => Bound::Omitted,
        e => Bound::Raw(resolve(e, cx)),
    }
}

/// 値（`LAMBDA`）を呼ぶ。
fn call_value(f: Raw, args: &[Expr], cx: &Context<'_>) -> Raw {
    match f.val(cx) {
        Val::Lambda(l) => l.invoke(args.iter().map(|a| bound(a, cx)).collect(), cx),
        Val::Err(e) => Raw::err(e),
        _ => Raw::err(Error::Ref),
    }
}

/// `A1:INDEX(…)`: 両端の範囲を囲む範囲。
fn joined(args: &[Expr], cx: &Context<'_>) -> Result<(usize, Area), Error> {
    let end = |e: &Expr| match resolve(e, cx) {
        Raw::R(s, a) => Ok((s, a)),
        Raw::V(Val::Err(e)) => Err(e),
        _ => Err(Error::Value),
    };
    let [l, r] = args else {
        return Err(Error::Value);
    };
    let (s, a) = end(l)?;
    let (mut t, b) = end(r)?;
    // `Sheet1!A1:B2` のように、シートの名前を省いた右の端は左と同じシート
    if matches!(r, Expr::Ref(x) if x.sheet.is_none()) {
        t = s;
    }
    if s != t {
        return Err(Error::Value);
    }
    let area = Area {
        r0: a.r0.min(b.r0),
        c0: a.c0.min(b.c0),
        r1: a.r1.max(b.r1),
        c1: a.c1.max(b.c1),
        abs: [true; 4],
        kind: AreaKind::Range,
    };
    cx.grid.reads(s, &area);
    Ok((s, area))
}

/// `A1:B5 B2:C3`: 共通部分（なければ `#NULL!`）。
fn crossed(args: &[Expr], cx: &Context<'_>) -> Result<(usize, Area), Error> {
    let mut out: Option<(usize, Area)> = None;
    for e in args {
        let (s, b) = match resolve(e, cx) {
            Raw::R(s, a) => (s, a),
            Raw::V(Val::Err(e)) => return Err(e),
            _ => return Err(Error::Value),
        };
        out = Some(match out {
            None => (s, b),
            Some((t, _)) if t != s => return Err(Error::Value),
            Some((_, a)) if !a.intersects(&b) => return Err(Error::Null),
            Some((_, a)) => (
                s,
                Area {
                    r0: a.r0.max(b.r0),
                    c0: a.c0.max(b.c0),
                    r1: a.r1.min(b.r1),
                    c1: a.c1.min(b.c1),
                    abs: [true; 4],
                    // 列全体どうしなら列全体のまま
                    kind: if a.kind == b.kind {
                        a.kind
                    } else {
                        AreaKind::Range
                    },
                },
            ),
        });
    }
    out.ok_or(Error::Value)
}

/// `A1#`: スピルした範囲。
fn spilled(args: &[Expr], cx: &Context<'_>) -> Result<(usize, Area), Error> {
    let [e] = args else {
        return Err(Error::Value);
    };
    match resolve(e, cx) {
        Raw::R(s, a) if a.r0 == a.r1 && a.c0 == a.c1 => {
            let (h, w) = cx.grid.spill(s, a.r0, a.c0).ok_or(Error::Ref)?;
            Ok((
                s,
                Area {
                    r1: a.r0 + h - 1,
                    c1: a.c0 + w - 1,
                    abs: [true; 4],
                    kind: AreaKind::Range,
                    ..a
                },
            ))
        }
        Raw::V(Val::Err(e)) => Err(e),
        _ => Err(Error::Ref),
    }
}

/// 3 次元の参照。
fn span(book: &str, a: &str, b: &str, r: &crate::Ref, cx: &Context<'_>) -> Result<Raw, Error> {
    let find = |n: &str| cx.grid.sheet(&format!("{book}{n}")).ok_or(Error::Ref);
    let (a, b) = (find(a)?, find(b)?);
    let area = crate::offset_area(&r.area, cx.offset).ok_or(Error::Ref)?;
    Ok(if a == b {
        Raw::R(a, area)
    } else {
        Raw::Span(a.min(b), a.max(b), area)
    })
}

/// 引数が 3 次元の参照・参照の和（それを指す名前も）か。
pub(crate) fn is_span(e: &Expr, cx: &Context<'_>) -> bool {
    match e {
        Expr::Ref(r) => r.sheet.as_deref().is_some_and(|s| {
            crate::parse::split_sheet(s).2.is_some() && cx.grid.sheet(s).is_none()
        }),
        Expr::Paren(x) => is_span(x, cx),
        Expr::Call(Func::Union, _) => true,
        Expr::Name(n) => match Scope::find(cx.scope, n) {
            Some(b) => matches!(b, Bound::Raw(Raw::Span(..) | Raw::Areas(_))),
            None => cx.grid.name(cx.sheet, n).is_some_and(|x| {
                // 名前が別の名前を指すときは追わない（循環することがある）
                let mut x = &*x;
                while let Expr::Paren(y) = x {
                    x = y;
                }
                matches!(x, Expr::Ref(_) | Expr::Call(Func::Union, _)) && is_span(x, cx)
            }),
        },
        _ => false,
    }
}

/// 参照のシートの番号と範囲。
fn sheet_area(r: &crate::Ref, cx: &Context<'_>) -> Result<(usize, Area), Error> {
    let sheet = match &r.sheet {
        None => cx.sheet,
        Some(name) => cx.grid.sheet(name).ok_or(Error::Ref)?,
    };
    let area = crate::offset_area(&r.area, cx.offset).ok_or(Error::Ref)?;
    Ok((sheet, area))
}

impl<'a> Context<'a> {
    /// 定義された名前の中身と、それを評価する環境（名前の中の参照は動かない）。
    pub(crate) fn named(&self, name: &str) -> Option<(Arc<Expr>, Context<'a>)> {
        let e = self.grid.name(self.sheet, name)?;
        Some((
            e,
            Context {
                scope: None,
                depth: self.depth + 8,
                offset: 0,
                ..*self
            },
        ))
    }
}

/// 式が参照（`OFFSET` などの結果も）なら、シートと範囲（使っている範囲に縮める前）。
pub(crate) fn reference(e: &Expr, cx: &Context<'_>) -> Option<Result<(usize, Area), Error>> {
    match resolve(e, cx) {
        Raw::R(s, a) => Some(Ok((s, a))),
        Raw::V(Val::Err(e)) => Some(Err(e)),
        _ => None,
    }
}

/// 暗黙の共通部分（`@`）: 1 列の範囲なら式と同じ行、1 行の範囲なら同じ列の値。配列は左上。
fn intersect(e: &Expr, cx: &Context<'_>) -> Raw {
    match resolve(e, cx) {
        Raw::R(sheet, a) => {
            let row = (cx.row as i64 + cx.offset).max(0) as u64;
            let (r, c) = match (a.r0 == a.r1, a.c0 == a.c1) {
                (true, true) => (a.r0, a.c0),
                (false, true) if (a.r0..=a.r1).contains(&row) => (row, a.c0),
                (true, false) if (a.c0..=a.c1).contains(&cx.col) => (a.r0, cx.col),
                (false, false) if a.contains(row, cx.col) => (row, cx.col),
                _ => return Raw::err(Error::Value),
            };
            Raw::R(
                sheet,
                Area {
                    abs: a.abs,
                    ..Area::cell(r, c)
                },
            )
        }
        r => Raw::V(match r.val(cx) {
            Val::Array(a) => a.data.first().cloned().unwrap_or_default(),
            v => v,
        }),
    }
}

/// 引数を値にする（範囲は 1 セルなら値、そうでなければ配列）。
pub(crate) fn value(a: Arg, cx: &Context<'_>) -> Val {
    match a {
        Arg::V(v) => v,
        Arg::R(_, None) => Val::Empty,
        Arg::R(sheet, Some(area)) => {
            if area.rows() == 1 && area.cols() == 1 {
                return cx.grid.get(sheet, area.r0, area.c0);
            }
            let n = area.rows().saturating_mul(area.cols() as u64);
            if n > MAX_ARRAY {
                return Val::Err(Error::Calc);
            }
            let (rows, cols) = (area.rows() as usize, area.cols() as usize);
            let mut data = vec![Val::Empty; rows * cols];
            for (ci, c) in (area.c0..=area.c1).enumerate() {
                cx.grid.scan(sheet, c, area.r0..area.r1 + 1, &mut |r, v| {
                    data[(r - area.r0) as usize * cols + ci] = Val::of(v);
                });
            }
            Val::Array(Arc::new(Array::new(rows, cols, data)))
        }
    }
}

fn eval_expr(e: &Expr, cx: &Context<'_>) -> Val {
    match e {
        Expr::Num(n) => Val::Num(*n),
        Expr::Text(s) => Val::Text(s.clone()),
        Expr::Bool(b) => Val::Bool(*b),
        Expr::Err(x) => Val::Err(*x),
        Expr::Ref(_) | Expr::Paren(_) | Expr::Name(_) | Expr::Table(_) => value(arg(e, cx), cx),
        Expr::At(x) => intersect(x, cx).val(cx),
        Expr::Opaque(_) => Val::Err(Error::Name),
        Expr::Array(rows) => {
            let cols = rows[0].len();
            let data = rows
                .iter()
                .flat_map(|r| r.iter().map(|x| eval_expr(x, cx)))
                .collect();
            Val::Array(Arc::new(Array::new(rows.len(), cols, data)))
        }
        Expr::Neg(x) => map(&eval(x, cx), &|v| match num(v, cx.sys) {
            Ok(n) => Val::Num(-n),
            Err(e) => Val::Err(e),
        }),
        Expr::Plus(x) => eval(x, cx),
        Expr::Percent(x) => map(&eval(x, cx), &|v| match num(v, cx.sys) {
            Ok(n) => Val::Num(n / 100.0),
            Err(e) => Val::Err(e),
        }),
        Expr::Bin(op, l, r) => {
            let a = eval(l, cx);
            let b = eval(r, cx);
            zip(&a, &b, &|x, y| binary(*op, x, y, cx.sys))
        }
        Expr::Call(f, args) => match func::with_references(f, args, cx) {
            Some(v) => v.val(cx),
            None => func::call(f, args, cx),
        },
        Expr::Missing => Val::Empty,
    }
}

/// 要素ごとに当てる（配列でなければそのまま）。
pub(crate) fn map(v: &Val, f: &dyn Fn(&Val) -> Val) -> Val {
    match v {
        Val::Array(a) => Val::Array(Arc::new(Array::new(
            a.rows,
            a.cols,
            a.data.iter().map(f).collect(),
        ))),
        v => f(v),
    }
}

/// 2 つの値を要素ごとに合わせる（大きさが違えば広げ、はみ出た部分は `#N/A`）。
pub(crate) fn zip(a: &Val, b: &Val, f: &dyn Fn(&Val, &Val) -> Val) -> Val {
    let dims = |v: &Val| match v {
        Val::Array(x) => (x.rows, x.cols),
        _ => (1, 1),
    };
    if !matches!(a, Val::Array(_)) && !matches!(b, Val::Array(_)) {
        return f(a, b);
    }
    let (ar, ac) = dims(a);
    let (br, bc) = dims(b);
    let (rows, cols) = (ar.max(br), ac.max(bc));
    // 1 行・1 列の配列は広げる（Excel と同じ）
    let at = |v: &Val, r: usize, c: usize, vr: usize, vc: usize| -> Option<Val> {
        let r = if vr == 1 { 0 } else { r };
        let c = if vc == 1 { 0 } else { c };
        if r >= vr || c >= vc {
            return None;
        }
        Some(match v {
            Val::Array(x) => x.get(r, c).clone(),
            v => v.clone(),
        })
    };
    let mut data = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            data.push(match (at(a, r, c, ar, ac), at(b, r, c, br, bc)) {
                (Some(x), Some(y)) => f(&x, &y),
                _ => Val::Err(Error::NA),
            });
        }
    }
    Val::Array(Arc::new(Array::new(rows, cols, data)))
}

/// 数値にする（四則演算の規則）。
pub(crate) fn num(v: &Val, sys: DateSystem) -> Result<f64, Error> {
    match v.cell() {
        Cell::Empty => Ok(0.0),
        Cell::Num(n) => Ok(n),
        Cell::Bool(b) => Ok(b as u8 as f64),
        Cell::Err(e) => Err(e),
        Cell::Text(s) => match yy_numfmt::parse_input(s, sys) {
            Parsed::Number(n, _) => Ok(n),
            _ => loose_number(s, sys).ok_or(Error::Value),
        },
    }
}

/// セルの入力としては文字列のままでも、計算の中では数値と読むもの
/// （全角・`+3`・`007`・`(3)`・`\\3`・`1 1/2`）。
fn loose_number(s: &str, sys: DateSystem) -> Option<f64> {
    let first = s.trim_start().chars().next()?;
    if !(first.is_ascii_digit()
        || matches!(
            first,
            '+' | '-' | '.' | '(' | '$' | '¥' | '\\' | '\u{ff01}'..='\u{ff5e}'
        ))
    {
        return None;
    }
    let half: String = s
        .trim()
        .chars()
        .map(|c| match c {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            '\u{3000}' => ' ',
            c => c,
        })
        .collect();
    let read = |t: &str| match yy_numfmt::parse_input(t, sys) {
        Parsed::Number(n, _) => Some(n),
        _ => None,
    };
    // 括弧は負の数（`(3)`・`($3)`・`$(3)`）
    let (mark, t) = match half.strip_prefix(['$', '¥', '\\']) {
        Some(t) => ("$", t),
        None => ("", half.as_str()),
    };
    if let Some(t) = t.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        let t = t.trim();
        let digit = t.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '$' | '¥'));
        return if digit {
            read(&format!("{mark}{t}")).map(|n| -n)
        } else {
            None
        };
    }
    let (minus, t) = match half.strip_prefix(['+', '-']) {
        Some(t) => (half.starts_with('-'), t),
        None => (false, half.as_str()),
    };
    let t = t.trim_start();
    if t.starts_with(['+', '-']) {
        return None;
    }
    let sign = |n: f64| if minus { -n } else { n };
    if let Some(t) = t.strip_prefix('\\') {
        return read(t).map(sign);
    }
    // 帯分数
    if let Some((whole, part)) = t.split_once(' ')
        && let Some((a, b)) = part.trim_start().split_once('/')
        && [whole, a, b]
            .iter()
            .all(|x| (1..=5).contains(&x.len()) && x.bytes().all(|c| c.is_ascii_digit()))
    {
        let [w, a, b] = [whole, a, b].map(|x| x.parse::<f64>().unwrap_or(0.0));
        return (b > 0.0).then(|| sign(w + a / b));
    }
    // 先頭の 0
    let zeros = t.trim_start_matches('0');
    let t = if zeros.len() < t.len() && zeros.starts_with(|c: char| c.is_ascii_digit()) {
        zeros
    } else {
        t
    };
    read(t).map(sign)
}

/// 数値を文字列にするときの書き方（Excel と同じ）。セルの「標準」の表示より広く小数で書き（整数部は `width`
/// けた、小数部は `width - 2` けたまで）、それを超えると指数で書く。連結は 20、複素数の関数は 21。
pub(crate) fn number_text(x: f64, width: i32) -> String {
    if x == 0.0 {
        return "0".to_owned();
    }
    // この範囲は「標準」と同じ（速い）
    if (1e-4..1e15).contains(&x.abs()) || !x.is_finite() {
        return yy_numfmt::general(x);
    }
    let s = format!("{:.14e}", x.abs());
    let (digits, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits = digits.replace('.', "");
    let digits = digits.trim_end_matches('0');
    let count = digits.len() as i32;
    let sign = if x < 0.0 { "-" } else { "" };
    if exp >= width || count - 1 - exp > width - 2 {
        let point = if count > 1 { "." } else { "" };
        let e = if exp < 0 { '-' } else { '+' };
        return format!(
            "{sign}{}{point}{}E{e}{:02}",
            &digits[..1],
            &digits[1..],
            exp.abs()
        );
    }
    if exp < 0 {
        return format!("{sign}0.{}{digits}", "0".repeat((-exp - 1) as usize));
    }
    let whole = exp as usize + 1;
    if digits.len() <= whole {
        return format!("{sign}{digits}{}", "0".repeat(whole - digits.len()));
    }
    format!("{sign}{}.{}", &digits[..whole], &digits[whole..])
}

/// 文字列にする（連結の規則）。
pub(crate) fn text(v: Cell<'_>) -> Result<String, Error> {
    Ok(match v {
        Cell::Empty => String::new(),
        Cell::Num(n) => number_text(n, 20),
        Cell::Text(s) => s.to_owned(),
        Cell::Bool(b) => (if b { "TRUE" } else { "FALSE" }).into(),
        Cell::Err(e) => return Err(e),
    })
}

/// 計算の結果の数値（無限大・NaN は `#NUM!`）。
pub(crate) fn finite(n: f64) -> Val {
    if n.is_finite() {
        Val::Num(n)
    } else {
        Val::Err(Error::Num)
    }
}

pub(crate) fn binary(op: BinOp, a: &Val, b: &Val, sys: DateSystem) -> Val {
    use BinOp::*;
    match op {
        Add | Sub | Mul | Div | Pow => {
            let x = match num(a, sys) {
                Ok(x) => x,
                Err(e) => return Val::Err(e),
            };
            let y = match num(b, sys) {
                Ok(y) => y,
                Err(e) => return Val::Err(e),
            };
            match op {
                Add => finite(x + y),
                Sub => finite(x - y),
                Mul => finite(x * y),
                Div if y == 0.0 => Val::Err(Error::Div0),
                Div => finite(x / y),
                _ if x == 0.0 && y == 0.0 => Val::Err(Error::Num),
                _ if x == 0.0 && y < 0.0 => Val::Err(Error::Div0),
                _ => finite(x.powf(y)),
            }
        }
        Concat => match (text(a.cell()), text(b.cell())) {
            (Ok(x), Ok(y)) => {
                let s = x + &y;
                if s.chars().count() > 32_767 {
                    Val::Err(Error::Value)
                } else {
                    Val::text(&s)
                }
            }
            (Err(e), _) | (_, Err(e)) => Val::Err(e),
        },
        Eq | Ne | Lt | Le | Gt | Ge => {
            let o = match compare(a.cell(), b.cell()) {
                Ok(o) => o,
                Err(e) => return Val::Err(e),
            };
            Val::Bool(match op {
                Eq => o == Ordering::Equal,
                Ne => o != Ordering::Equal,
                Lt => o == Ordering::Less,
                Le => o != Ordering::Greater,
                Gt => o == Ordering::Greater,
                _ => o != Ordering::Less,
            })
        }
    }
}

/// 比べる（数値 < 文字列 < 真偽値。空は相手の型の 0・""・FALSE）。
pub(crate) fn compare(a: Cell<'_>, b: Cell<'_>) -> Result<Ordering, Error> {
    fn class(c: &Cell<'_>) -> u8 {
        match c {
            Cell::Num(_) => 0,
            Cell::Text(_) => 1,
            Cell::Bool(_) => 2,
            _ => 3,
        }
    }
    let fill = |c: Cell<'static>, other: &Cell<'_>| -> Cell<'static> {
        match (c, other) {
            (Cell::Empty, Cell::Num(_)) => Cell::Num(0.0),
            (Cell::Empty, Cell::Text(_)) => Cell::Text(""),
            (Cell::Empty, Cell::Bool(_)) => Cell::Bool(false),
            (Cell::Empty, Cell::Empty) => Cell::Num(0.0),
            (c, _) => c,
        }
    };
    if let Cell::Err(e) = a {
        return Err(e);
    }
    if let Cell::Err(e) = b {
        return Err(e);
    }
    let (a, b) = match (a, b) {
        (Cell::Empty, b) => (fill(Cell::Empty, &b), b),
        (a, Cell::Empty) => {
            let f = fill(Cell::Empty, &a);
            (a, f)
        }
        x => x,
    };
    Ok(match (a, b) {
        (Cell::Num(x), Cell::Num(y)) => num_cmp(x, y),
        (Cell::Text(x), Cell::Text(y)) => cmp_text(x, y),
        (Cell::Bool(x), Cell::Bool(y)) => x.cmp(&y),
        (a, b) => class(&a).cmp(&class(&b)),
    })
}

/// 数値を比べる（有効数字 15 桁で等しければ等しい。Excel と同じ）。
pub(crate) fn num_cmp(x: f64, y: f64) -> Ordering {
    if x == y {
        return Ordering::Equal;
    }
    let scale = x.abs().max(y.abs());
    if (x - y).abs() <= scale * 1e-15 {
        Ordering::Equal
    } else {
        x.partial_cmp(&y).unwrap_or(Ordering::Equal)
    }
}

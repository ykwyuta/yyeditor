//! 数式（15 章 7）: Excel と同じ文法の解析・評価と関数（一覧は [`functions`]）。よく使う関数は
//! `Func` の項目として、そのほかは `ext` の表で持つ。
//!
//! セルの保管には依存しない: 評価はセルの読み方（[`Grid`]）を受け取って行う。列をまとめて読む
//! [`Grid::scan`] を使うので、5000 万行の列に対する `SUMIFS` も列を 1 回読むだけで済む。

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

mod adjust;
mod assist;
mod collate;
mod criteria;
mod eval;
mod ext;
mod file;
mod func;
mod index;
mod opaque;
mod parse;
mod print;
mod rows;
mod table;
#[cfg(test)]
mod tests;

pub use adjust::{Edit, adjust};
pub use assist::is_name_char;
pub use assist::{
    FuncInfo, RefSpan, Typing, area_text, functions, refs_in, sheet_prefix, toggle_abs, typing,
};
pub use collate::{Kana, cmp_text, kana, sort_text};
pub use eval::{Context, Lambda, Scope, compare, eval};
pub use file::{
    FileError, NameOf, evaluable, for_file, from_legacy, has_lambda, has_subtotal, is_dynamic,
    is_volatile, map_refs, map_tables, names_in, needs_array, parse_file, parse_kept,
    rename_sheets, tables_in,
};
pub use index::{Cache, ExactIndex};
pub use parse::{Area, AreaKind, BinOp, Expr, Func, ParseError, Ref, Rounding, parse};
pub use print::formula_text;
pub use rows::{eval_rows, shift, shift_by, spread};
pub use table::{ALL, DATA, HEADERS, THIS_ROW, TOTALS, Table, TableRef};

/// `CBL.LOW-VALUE()` の値（印の文字列。固定長の項目の列では項目をすべて X'00' にし、そのほかの列では
/// `#VALUE!` にする。比べると `CBL.LOW-VALUE()` どうしは等しい）。
pub const LOW_VALUE: &str = "\u{F8F0}LOW-VALUE";
/// `CBL.HIGH-VALUE()` の値（項目をすべて X'FF' にする）。
pub const HIGH_VALUE: &str = "\u{F8F0}HIGH-VALUE";

/// 表意定数（`LOW-VALUE`・`HIGH-VALUE`）の印の文字列なら、項目を埋めるバイト。
pub fn figurative(s: &str) -> Option<u8> {
    match s {
        LOW_VALUE => Some(0x00),
        HIGH_VALUE => Some(0xFF),
        _ => None,
    }
}

/// エラー値（Excel と同じ。並びは `yy_sheet::CellError` と同じ）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Error {
    Null,
    Div0,
    Value,
    Ref,
    Name,
    Num,
    NA,
    Spill,
    Calc,
}

impl Error {
    pub const ALL: [Error; 9] = [
        Error::Null,
        Error::Div0,
        Error::Value,
        Error::Ref,
        Error::Name,
        Error::Num,
        Error::NA,
        Error::Spill,
        Error::Calc,
    ];

    pub fn text(self) -> &'static str {
        match self {
            Error::Null => "#NULL!",
            Error::Div0 => "#DIV/0!",
            Error::Value => "#VALUE!",
            Error::Ref => "#REF!",
            Error::Name => "#NAME?",
            Error::Num => "#NUM!",
            Error::NA => "#N/A",
            Error::Spill => "#SPILL!",
            Error::Calc => "#CALC!",
        }
    }

    pub fn parse(s: &str) -> Option<Error> {
        Error::ALL
            .into_iter()
            .find(|e| e.text().eq_ignore_ascii_case(s.trim()))
    }

    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(c: u8) -> Option<Error> {
        Error::ALL.get(c as usize).copied()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.text())
    }
}

/// 値。
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Val {
    #[default]
    Empty,
    Num(f64),
    Text(Arc<str>),
    Bool(bool),
    Err(Error),
    /// 複数の値（スピルする）
    Array(Arc<Array>),
    /// `LAMBDA`（セルの値としては `#CALC!`）
    Lambda(Arc<Lambda>),
}

impl Val {
    pub fn text(s: &str) -> Val {
        Val::Text(Arc::from(s))
    }

    pub fn of(c: Cell<'_>) -> Val {
        match c {
            Cell::Empty => Val::Empty,
            Cell::Num(n) => Val::Num(n),
            Cell::Text(s) => Val::text(s),
            Cell::Bool(b) => Val::Bool(b),
            Cell::Err(e) => Val::Err(e),
        }
    }

    /// 1 つの値として見る（配列なら左上）。
    pub fn cell(&self) -> Cell<'_> {
        match self {
            Val::Empty => Cell::Empty,
            Val::Num(n) => Cell::Num(*n),
            Val::Text(s) => Cell::Text(s),
            Val::Bool(b) => Cell::Bool(*b),
            Val::Err(e) => Cell::Err(*e),
            Val::Array(a) => a.data.first().map_or(Cell::Empty, |v| v.cell()),
            Val::Lambda(_) => Cell::Err(Error::Value),
        }
    }
}

/// 配列（行優先）。
#[derive(Clone, Debug, PartialEq)]
pub struct Array {
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<Val>,
}

impl Array {
    /// 配列を作る（`LAMBDA` は配列に入らないので `#CALC!` にする）。
    pub fn new(rows: usize, cols: usize, mut data: Vec<Val>) -> Array {
        for v in &mut data {
            if matches!(v, Val::Lambda(_)) {
                *v = Val::Err(Error::Calc);
            }
        }
        debug_assert_eq!(rows * cols, data.len());
        Array { rows, cols, data }
    }

    pub fn get(&self, r: usize, c: usize) -> &Val {
        &self.data[r * self.cols + c]
    }
}

/// セルの値（借りた形。列をまとめて読むとき）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cell<'a> {
    Empty,
    Num(f64),
    Text(&'a str),
    Bool(bool),
    Err(Error),
}

/// セルの見た目のうち、`CELL` が返すもの。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    /// 表示形式（Excel の書式記号。なければ標準）
    pub format: Option<Arc<str>>,
    /// 文字の配置
    pub align: Align,
    /// 列幅（文字数。既定なら `None`）
    pub width: Option<f64>,
}

/// 文字の配置（`CELL("prefix")` 用）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// セルの読み方。行・列は 0 始まりの格子の位置。
pub trait Grid {
    /// シートの名前 → 番号（大文字・小文字を区別しない。`[Book2.xlsx]Sheet1` はほかのブックのシート）。
    fn sheet(&self, name: &str) -> Option<usize>;

    /// セルの値（式なら計算の結果）。
    fn get(&self, sheet: usize, row: u64, col: u32) -> Val;

    /// 使っている範囲（行数・列数）。列全体・行全体の参照はここまでに縮める。
    fn used(&self, sheet: usize) -> (u64, u32);

    /// 1 列の `rows` の値を行の順に渡す（既定は 1 つずつ [`Grid::get`]）。
    fn scan(&self, sheet: usize, col: u32, rows: Range<u64>, f: &mut dyn FnMut(u64, Cell<'_>)) {
        for r in rows {
            let v = self.get(sheet, r, col);
            f(r, v.cell());
        }
    }

    /// 1 列の `rows` の完全一致の索引（列が変わるまで覚えておける側が作る。既定は作らない）。
    fn exact_index(&self, _sheet: usize, _col: u32, _rows: Range<u64>) -> Option<Arc<ExactIndex>> {
        None
    }

    /// 範囲の値が、1 回の再計算の間に変わらないか（式・式の結果を含まない）。`true` なら同じ範囲の
    /// `SUMIFS` をまとめて計算する。
    fn stable(&self, _sheet: usize, _area: &Area) -> bool {
        false
    }

    /// `text` のセルのふりがな（なければ `None`）。
    fn phonetic(&self, _sheet: usize, _row: u64, _col: u32, _text: &str) -> Option<String> {
        None
    }

    /// 定義された名前の中身（`sheet` は式のあるシート）。
    fn name(&self, _sheet: usize, _name: &str) -> Option<Arc<Expr>> {
        None
    }

    /// テーブル（シートの番号も）。
    fn table(&self, _name: &str) -> Option<(usize, &Table)> {
        None
    }

    /// セルを含むテーブル。
    fn table_at(&self, _sheet: usize, _row: u64, _col: u32) -> Option<&Table> {
        None
    }

    /// セルの式（データベース関数の式の条件を、行ごとに計算する）。
    fn formula(&self, _sheet: usize, _row: u64, _col: u32) -> Option<Arc<Expr>> {
        None
    }

    /// `OFFSET`・`INDIRECT` などで、計算して初めて分かった範囲を読むことを知らせる（計算の順を決める側が
    /// 使う）。
    fn reads(&self, _sheet: usize, _area: &Area) {}

    /// 式のセルのスピルした大きさ（`A1#` 用。スピルしていなければ `None`）。
    fn spill(&self, _sheet: usize, _row: u64, _col: u32) -> Option<(u64, u32)> {
        None
    }

    /// 絞り込みで隠れた行か（`SUBTOTAL`・`AGGREGATE` 用）。
    fn is_hidden(&self, _sheet: usize, _row: u64) -> bool {
        false
    }

    /// 利用者が非表示にした行か（`SUBTOTAL` の 101〜111・`AGGREGATE` 用）。
    fn is_put_away(&self, _sheet: usize, _row: u64) -> bool {
        false
    }

    /// セルの式が `SUBTOTAL`・`AGGREGATE` か（その範囲の中のこれらの式は数えない）。
    fn is_subtotal(&self, _sheet: usize, _row: u64, _col: u32) -> bool {
        false
    }

    /// シートの数（ほかのブックのシートは数えない）。
    fn sheet_count(&self) -> usize {
        1
    }

    /// シートの名前。
    fn sheet_name(&self, _sheet: usize) -> Option<Arc<str>> {
        None
    }

    /// ブックのファイル（保存していなければ `None`）。
    fn book_path(&self) -> Option<Arc<str>> {
        None
    }

    /// セルの見た目（`CELL` 用）。
    fn look(&self, _sheet: usize, _row: u64, _col: u32) -> Look {
        Look::default()
    }

    /// `CBL.MOVE`: 送り出しの範囲（シート・範囲）を受け取りの範囲へ COBOL の MOVE で送った値（受け取りの
    /// 範囲の大きさの配列）。行数は呼ぶ側が揃えてある。COBOL の型を知る側が作る（既定は `#VALUE!`）。
    fn cobol_move(&self, _src: (usize, Area), _dst: (usize, Area)) -> Val {
        Val::Err(Error::Value)
    }
}

/// 範囲の相対参照の行を `dr` 行ずらす（列全体の参照は動かない）。行が負になれば `None`。
pub fn offset_area(a: &Area, dr: i64) -> Option<Area> {
    if dr == 0 || a.kind == AreaKind::Cols {
        return Some(*a);
    }
    let mv = |r: u64, abs: bool| -> Option<u64> {
        if abs {
            Some(r)
        } else {
            u64::try_from(r as i64 + dr).ok()
        }
    };
    let mut out = *a;
    out.r0 = mv(a.r0, a.abs[0])?;
    out.r1 = mv(a.r1, a.abs[2])?;
    if out.r0 > out.r1 {
        std::mem::swap(&mut out.r0, &mut out.r1);
        out.abs.swap(0, 2);
    }
    Some(out)
}

/// 範囲の相対参照を `dr` 行・`dc` 列ずらす（列全体の参照は行が、行全体の参照は列が動かない）。
/// 行・列が範囲の外に出れば `None`。
pub fn offset_area2(a: &Area, dr: i64, dc: i64) -> Option<Area> {
    let mut out = offset_area(a, dr)?;
    if dc == 0 || a.kind == AreaKind::Rows {
        return Some(out);
    }
    let mv = |c: u32, abs: bool| -> Option<u32> {
        if abs {
            Some(c)
        } else {
            u32::try_from(c as i64 + dc).ok().filter(|&c| c <= MAX_COL)
        }
    };
    out.c0 = mv(a.c0, a.abs[1])?;
    out.c1 = mv(a.c1, a.abs[3])?;
    if out.c0 > out.c1 {
        std::mem::swap(&mut out.c0, &mut out.c1);
        out.abs.swap(1, 3);
    }
    Some(out)
}

/// 最後の列（`XFD`）。
pub const MAX_COL: u32 = 16_383;

/// 列番号 → 列の名前（0 → `A`）。
pub fn col_name(mut c: u32) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (c % 26) as u8);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).expect("ascii")
}

/// 大文字・小文字を区別せずに等しいか。
pub fn eq_text(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.eq_ignore_ascii_case(b) || cmp_text(a, b).is_eq()
}

/// ワイルドカード（`*`・`?`、`~` で打ち消し）で合うか（大文字・小文字を区別しない）。
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    #[derive(Clone, Copy, PartialEq)]
    enum T {
        Any,
        One,
        Ch(char),
    }
    let mut pat = Vec::new();
    let mut it = pattern.chars().flat_map(char::to_lowercase);
    while let Some(c) = it.next() {
        pat.push(match c {
            '*' => T::Any,
            '?' => T::One,
            '~' => match it.next() {
                Some(n) => T::Ch(n),
                None => T::Ch('~'),
            },
            c => T::Ch(c),
        });
    }
    let txt: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    // 貪欲法と戻り
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < txt.len() {
        match pat.get(p) {
            Some(T::Any) => {
                star = Some((p, t));
                p += 1;
            }
            Some(T::One) => {
                p += 1;
                t += 1;
            }
            Some(T::Ch(c)) if *c == txt[t] => {
                p += 1;
                t += 1;
            }
            _ => match star {
                Some((sp, st)) => {
                    p = sp + 1;
                    t = st + 1;
                    star = Some((sp, st + 1));
                }
                None => return false,
            },
        }
    }
    pat[p..].iter().all(|x| *x == T::Any)
}

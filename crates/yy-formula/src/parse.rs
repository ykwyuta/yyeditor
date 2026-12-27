//! 数式の解析（15 章 7.1）。
//!
//! 優先順位（Excel と同じ。上ほど先に結び付く）: 参照の `:`、単項の `-`・`+`、`%`、`^`、`*`・`/`、
//! `+`・`-`、`&`、比較。`-2^2` は `4`。

use std::fmt;
use std::sync::Arc;

use crate::Error;
use crate::assist::is_name_char;

/// 範囲（両端を含む）。列全体は行が `0..=u64::MAX`、行全体は列が `0..=u32::MAX`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub r0: u64,
    pub c0: u32,
    pub r1: u64,
    pub c1: u32,
    /// `$` の付いた部分（行の始め・列の始め・行の終わり・列の終わり）
    pub abs: [bool; 4],
    /// 書き方
    pub kind: AreaKind,
}

/// 範囲の書き方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AreaKind {
    Cell,
    Range,
    /// `A:C`
    Cols,
    /// `1:3`
    Rows,
}

impl Area {
    pub fn cell(r: u64, c: u32) -> Area {
        Area {
            r0: r,
            c0: c,
            r1: r,
            c1: c,
            abs: [false; 4],
            kind: AreaKind::Cell,
        }
    }

    /// 行数（列全体の参照は `u64::MAX`）。
    pub fn rows(&self) -> u64 {
        (self.r1 - self.r0).saturating_add(1)
    }

    pub fn cols(&self) -> u32 {
        (self.c1 - self.c0).saturating_add(1)
    }

    pub fn contains(&self, r: u64, c: u32) -> bool {
        (self.r0..=self.r1).contains(&r) && (self.c0..=self.c1).contains(&c)
    }

    pub fn intersects(&self, o: &Area) -> bool {
        self.r0 <= o.r1 && o.r0 <= self.r1 && self.c0 <= o.c1 && o.c0 <= self.c1
    }
}

/// 参照。
#[derive(Clone, Debug, PartialEq)]
pub struct Ref {
    /// シートの名前（`None` は式のあるシート）。`Sheet1:Sheet3` は 3 次元の参照、`[Book2.xlsx]Sheet1` は
    /// ほかのブックのシート（同じ名前のシートが
    /// あれば、そのシート）
    pub sheet: Option<Arc<str>>,
    pub area: Area,
}

/// 二項演算子。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// 丸め方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    /// 四捨五入（`ROUND`。5 は 0 から遠い方へ）
    HalfUp,
    /// 切り上げ（`ROUNDUP`。0 から遠い方へ）
    Up,
    /// 切り捨て（`ROUNDDOWN`。0 に近い方へ）
    Down,
}

/// 関数。
#[derive(Clone, Debug, PartialEq)]
pub enum Func {
    Abs,
    Product,
    Sum,
    Count,
    Sumifs,
    Countifs,
    Xlookup,
    Concat,
    Textjoin,
    Textsplit,
    Max,
    Min,
    Average,
    Median,
    /// `PERCENTILE`・`PERCENTILE.INC`（`inc`）と `PERCENTILE.EXC`。`name` は書いたときの名前
    Percentile {
        inc: bool,
        name: &'static str,
    },
    /// `ROUND`・`ROUNDUP`・`ROUNDDOWN`
    Round(Rounding),
    If,
    /// `IFS(条件1, 値1, …)`
    Ifs,
    Iferror,
    /// `AND`（`true`）・`OR`
    AndOr(bool),
    /// `ROW([参照])`
    Row,
    Mod,
    /// `POWER(数値, 指数)`
    Power,
    Pi,
    /// `TRUE()`（`true`）・`FALSE()`
    Logical(bool),
    /// `CBL.LOW-VALUE()`（COBOL の LOW-VALUE。項目をすべて X'00' にする）
    LowValue,
    /// `CBL.MOVE(送り出し範囲, 受け取り範囲)`（COBOL の MOVE）
    CblMove,
    /// `CBL.HIGH-VALUE()`（COBOL の HIGH-VALUE。項目をすべて X'FF' にする）
    HighValue,
    /// 参照どうしの `:`（`A1:INDEX(…)`。引数は両端）
    Range,
    /// スピルした範囲（`A1#`。引数はセル）
    Spilled,
    /// 範囲の端の空のセルを除く（`A1.:.B20`。引数は範囲。始め・終わりの側を除くか）
    Trim(bool, bool),
    /// 参照の和（`(A1,B2:B3)`。かっこの中だけに書ける）
    Union,
    /// 参照の共通部分（`A1:B5 B2:C3`）
    Cross,
    /// 値を関数として呼ぶ（`LAMBDA(x,x+1)(3)`。始めの引数が関数）
    Invoke,
    /// 表で持つ関数（[`crate::ext`]）
    Lib(crate::ext::LibFn),
    /// 未登録（`#NAME?`）
    Unknown(Arc<str>),
}

impl Func {
    pub(crate) fn from_name(name: &str) -> Func {
        let up = name.to_ascii_uppercase();
        let up = plain_name(&up);
        match up {
            "ABS" => Func::Abs,
            "PRODUCT" => Func::Product,
            "SUM" => Func::Sum,
            "COUNT" => Func::Count,
            "SUMIFS" => Func::Sumifs,
            "COUNTIFS" => Func::Countifs,
            "XLOOKUP" => Func::Xlookup,
            "CONCAT" | "CONCATENATE" => Func::Concat,
            "TEXTJOIN" => Func::Textjoin,
            "TEXTSPLIT" => Func::Textsplit,
            "MAX" => Func::Max,
            "MIN" => Func::Min,
            "AVERAGE" => Func::Average,
            "MEDIAN" => Func::Median,
            "PERCENTILE" => Func::Percentile {
                inc: true,
                name: "PERCENTILE",
            },
            "PERCENTILE.INC" => Func::Percentile {
                inc: true,
                name: "PERCENTILE.INC",
            },
            "PERCENTILE.EXC" => Func::Percentile {
                inc: false,
                name: "PERCENTILE.EXC",
            },
            "ROUND" => Func::Round(Rounding::HalfUp),
            "ROUNDUP" => Func::Round(Rounding::Up),
            "ROUNDDOWN" => Func::Round(Rounding::Down),
            "IF" => Func::If,
            "IFS" => Func::Ifs,
            "AND" => Func::AndOr(true),
            "OR" => Func::AndOr(false),
            "ROW" => Func::Row,
            "MOD" => Func::Mod,
            "POWER" => Func::Power,
            "PI" => Func::Pi,
            "TRUE" => Func::Logical(true),
            "FALSE" => Func::Logical(false),
            "CBL.LOW-VALUE" | "CBL.LOW-VALUES" => Func::LowValue,
            "CBL.HIGH-VALUE" | "CBL.HIGH-VALUES" => Func::HighValue,
            "IFERROR" => Func::Iferror,
            "CBL.MOVE" => Func::CblMove,
            // `.xlsx` の中での `A1.:.B20` の書き方
            "_TRO_ALL" => Func::Trim(true, true),
            "_TRO_LEADING" => Func::Trim(true, false),
            "_TRO_TRAILING" => Func::Trim(false, true),
            _ => match crate::ext::LibFn::find(up) {
                Some(f) => Func::Lib(f),
                None => Func::Unknown(Arc::from(name)),
            },
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Func::Abs => "ABS",
            Func::Product => "PRODUCT",
            Func::Sum => "SUM",
            Func::Count => "COUNT",
            Func::Sumifs => "SUMIFS",
            Func::Countifs => "COUNTIFS",
            Func::Xlookup => "XLOOKUP",
            Func::Concat => "CONCAT",
            Func::Textjoin => "TEXTJOIN",
            Func::Textsplit => "TEXTSPLIT",
            Func::Max => "MAX",
            Func::Min => "MIN",
            Func::Average => "AVERAGE",
            Func::Median => "MEDIAN",
            Func::Percentile { name, .. } => name,
            Func::Round(Rounding::HalfUp) => "ROUND",
            Func::Round(Rounding::Up) => "ROUNDUP",
            Func::Round(Rounding::Down) => "ROUNDDOWN",
            Func::If => "IF",
            Func::Ifs => "IFS",
            Func::AndOr(true) => "AND",
            Func::AndOr(false) => "OR",
            Func::Row => "ROW",
            Func::Mod => "MOD",
            Func::Power => "POWER",
            Func::Pi => "PI",
            Func::Logical(true) => "TRUE",
            Func::Logical(false) => "FALSE",
            Func::LowValue => "CBL.LOW-VALUE",
            Func::HighValue => "CBL.HIGH-VALUE",
            Func::Iferror => "IFERROR",
            Func::CblMove => "CBL.MOVE",
            Func::Range => ":",
            Func::Spilled => "#",
            Func::Trim(true, true) => "_xlfn._TRO_ALL",
            Func::Trim(true, false) => "_xlfn._TRO_LEADING",
            Func::Trim(..) => "_xlfn._TRO_TRAILING",
            Func::Union => ",",
            Func::Cross => " ",
            Func::Invoke => "()",
            Func::Lib(f) => f.name(),
            Func::Unknown(n) => n,
        }
    }
}

/// `LET`・`LAMBDA` の名前の付け方の誤り（Excel が受け付けず、書くとファイルを開けなくなるもの）。
fn name_error(f: &str, args: &[Expr]) -> Option<&'static str> {
    let step = match f {
        "LET" => 2,
        "LAMBDA" => 1,
        _ => return None,
    };
    if step == 2 && (args.len() < 3 || args.len() % 2 == 0) {
        return Some("LET は、名前と値の組の後に計算を 1 つ書きます");
    }
    let (last, names) = args.split_last()?;
    if step == 1 && matches!(last, Expr::Missing) {
        return Some("LAMBDA の最後には計算を書きます");
    }
    let mut seen: Vec<&str> = Vec::new();
    let mut optional = false;
    for a in names.iter().step_by(step) {
        let Expr::Name(n) = a else {
            return Some("引数の名前の書き方が正しくありません");
        };
        // `.xlsx` の中での書き方
        let head = n.get(..6).unwrap_or("");
        let opt = n.starts_with('[') || head.eq_ignore_ascii_case("_xlop.");
        let plain = match n.get(6..) {
            Some(x) if opt && !n.starts_with('[') || head.eq_ignore_ascii_case("_xlpm.") => x,
            _ => n.trim_matches(['[', ']']),
        };
        if plain.is_empty() || plain.contains('.') {
            return Some("引数の名前に「.」は使えません");
        }
        if seen.iter().any(|x| crate::eq_text(x, plain)) {
            return Some("引数の名前が重なっています");
        }
        if optional && !opt {
            return Some("省略できる引数は最後に書きます");
        }
        optional |= opt;
        seen.push(plain);
    }
    None
}

/// `_XLFN.`・`_XLFN._XLWS.`（`.xlsx` の中で新しい関数に付く接頭辞）を外した名前。
pub(crate) fn plain_name(up: &str) -> &str {
    let s = up.strip_prefix("_XLFN.").unwrap_or(up);
    s.strip_prefix("_XLWS.").unwrap_or(s)
}

/// セル・列・行の参照に見える文字列か。
fn looks_like_ref(s: &str) -> bool {
    let letters = s.chars().take_while(char::is_ascii_alphabetic).count();
    let (l, d) = s.split_at(letters);
    d.chars().all(|c| c.is_ascii_digit()) && (l.is_empty() || parse_col(l).is_some())
}

/// 3 次元の参照・ほかのブックの参照のシート名を分ける: ブック（`[Book2.xlsx]` か空）・始めのシート・
/// 終わりのシート。
pub(crate) fn split_sheet(name: &str) -> (&str, &str, Option<&str>) {
    let k = match name.strip_prefix('[') {
        Some(_) => name.find(']').map_or(0, |k| k + 1),
        None => 0,
    };
    let (book, rest) = name.split_at(k);
    match rest.split_once(':') {
        Some((a, b)) => (book, a, Some(b)),
        None => (book, rest, None),
    }
}

/// 式。
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Num(f64),
    Text(Arc<str>),
    Bool(bool),
    Err(Error),
    Ref(Ref),
    /// 配列定数（行ごと）
    Array(Vec<Vec<Expr>>),
    Neg(Box<Expr>),
    /// 単項の `+`（値は変えない）
    Plus(Box<Expr>),
    Percent(Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Call(Func, Vec<Expr>),
    /// かっこ（書き戻すときのため）
    Paren(Box<Expr>),
    /// 省略した引数（`XLOOKUP(a,b,c,,1)` の 4 つ目）
    Missing,
    /// 暗黙の共通部分（`@A1:A10`。式のあるセルと同じ行・列の 1 つの値）
    At(Box<Expr>),
    /// 定義された名前（なければ `#NAME?`）
    Name(Arc<str>),
    /// テーブルの参照（`表1[金額]`）
    Table(Arc<crate::TableRef>),
    /// 解釈できない式（`.xlsx` の読めない書き方。`=` を除いた書いたままの文字列）
    Opaque(Arc<str>),
}

/// 解析の誤り。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub pos: usize,
    pub msg: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}（{} 文字目）", self.msg, self.pos + 1)
    }
}

impl std::error::Error for ParseError {}

/// 数式を解析する（先頭の `=` はあってもなくてもよい）。
pub fn parse(src: &str) -> Result<Expr, ParseError> {
    let s: Vec<char> = src.chars().collect();
    let mut p = Parser {
        s: &s,
        i: 0,
        nest: 0,
        height: 0,
        locals: Vec::new(),
        trim: (false, false),
        tight: false,
    };
    p.skip_ws();
    if p.peek() == Some('=') {
        p.i += 1;
    }
    let e = p.expr()?;
    p.skip_ws();
    if p.i < s.len() {
        return Err(p.err("式の終わりに余分な文字があります"));
    }
    Ok(e)
}

/// 参照だけの文字列を読む（`INDIRECT` 用。前後の空白・`=` も認めない）。
pub(crate) fn parse_ref(src: &str) -> Option<Ref> {
    let s: Vec<char> = src.chars().collect();
    let mut p = Parser {
        s: &s,
        i: 0,
        nest: 0,
        height: 0,
        locals: Vec::new(),
        trim: (false, false),
        tight: false,
    };
    let r = p.reference().ok()??;
    (p.i == s.len() && p.trim == (false, false)).then_some(r)
}

/// 入れ子（かっこ・関数・単項の演算子）の深さの上限（Excel の関数の入れ子は 64 まで）。
const MAX_NEST: usize = 128;
/// 式の木の高さの上限（`1+1+1+…` の長い連なりも、再帰で処理できる深さに抑える）。
const MAX_HEIGHT: usize = 600;

struct Parser<'a> {
    s: &'a [char],
    i: usize,
    nest: usize,
    /// 最後に読んだ部分の木の高さ
    height: usize,
    /// `LET`・`LAMBDA` の名前（呼び出しの大文字・小文字を、書いた名前に合わせる）
    locals: Vec<Arc<str>>,
    /// 最後に読んだ参照の `:` に `.` が付いていたか（`A1.:.B20` の始め・終わりの側）
    trim: (bool, bool),
    /// 空白を共通部分として読まない（`A1:INDEX(…) B2` の `:` の右）
    tight: bool,
}

/// 参照になる式（和・共通部分に使えるもの）か。
fn refers(e: &Expr) -> bool {
    match e {
        Expr::Ref(_) | Expr::Name(_) | Expr::Table(_) | Expr::Err(Error::Ref) => true,
        Expr::Call(Func::Lib(l), _) => matches!(
            l.name(),
            "CHOOSE" | "INDEX" | "INDIRECT" | "OFFSET" | "SWITCH" | "TRIMRANGE"
        ),
        Expr::Call(f, _) => matches!(
            f,
            Func::Range
                | Func::Spilled
                | Func::Trim(..)
                | Func::Union
                | Func::Cross
                | Func::If
                | Func::Ifs
                | Func::Xlookup
                | Func::Invoke
                | Func::Unknown(_)
        ),
        Expr::Paren(x) => refers(x),
        _ => false,
    }
}

/// 数値の 16 けた目からを 0 にする（Excel は式の中の数値を 15 けたで切り捨てる）。
fn first_15(t: &str) -> std::borrow::Cow<'_, str> {
    let mut count = 0;
    let mut mantissa = true;
    if t.len() <= 15 {
        return t.into();
    }
    t.chars()
        .map(|c| {
            mantissa &= !matches!(c, 'e' | 'E');
            if !mantissa || !c.is_ascii_digit() || (count == 0 && c == '0') {
                return c;
            }
            count += 1;
            if count > 15 { '0' } else { c }
        })
        .collect::<String>()
        .into()
}

impl Parser<'_> {
    fn err(&self, msg: &str) -> ParseError {
        ParseError {
            pos: self.i,
            msg: msg.to_owned(),
        }
    }

    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn peek_at(&self, k: usize) -> Option<char> {
        self.s.get(self.i + k).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(c) if c.is_whitespace()) {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: char) -> bool {
        self.skip_ws();
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expr(&mut self) -> Result<Expr, ParseError> {
        self.nested(Self::comparison)
    }

    /// 入れ子を 1 段深くして読む。
    fn nested(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<Expr, ParseError>,
    ) -> Result<Expr, ParseError> {
        if self.nest >= MAX_NEST {
            return Err(self.err("式の入れ子が深すぎます"));
        }
        self.nest += 1;
        let r = f(self);
        self.nest -= 1;
        r
    }

    /// 高さ `a` の部分と最後に読んだ部分を子に持つ節の高さを記録する。
    fn grow(&mut self, a: usize) -> Result<(), ParseError> {
        self.height = self.height.max(a) + 1;
        if self.height > MAX_HEIGHT {
            return Err(self.err("式が長すぎます"));
        }
        Ok(())
    }

    fn comparison(&mut self) -> Result<Expr, ParseError> {
        let mut l = self.concat()?;
        loop {
            self.skip_ws();
            let op = match (self.peek(), self.peek_at(1)) {
                (Some('<'), Some('>')) => (BinOp::Ne, 2),
                (Some('<'), Some('=')) => (BinOp::Le, 2),
                (Some('>'), Some('=')) => (BinOp::Ge, 2),
                (Some('<'), _) => (BinOp::Lt, 1),
                (Some('>'), _) => (BinOp::Gt, 1),
                (Some('='), _) => (BinOp::Eq, 1),
                _ => return Ok(l),
            };
            self.i += op.1;
            let h = self.height;
            let r = self.concat()?;
            self.grow(h)?;
            l = Expr::Bin(op.0, Box::new(l), Box::new(r));
        }
    }

    fn concat(&mut self) -> Result<Expr, ParseError> {
        let mut l = self.additive()?;
        while self.eat('&') {
            let h = self.height;
            let r = self.additive()?;
            self.grow(h)?;
            l = Expr::Bin(BinOp::Concat, Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn additive(&mut self) -> Result<Expr, ParseError> {
        let mut l = self.multiplicative()?;
        loop {
            let op = if self.eat('+') {
                BinOp::Add
            } else if self.eat('-') {
                BinOp::Sub
            } else {
                return Ok(l);
            };
            let h = self.height;
            let r = self.multiplicative()?;
            self.grow(h)?;
            l = Expr::Bin(op, Box::new(l), Box::new(r));
        }
    }

    fn multiplicative(&mut self) -> Result<Expr, ParseError> {
        let mut l = self.power()?;
        loop {
            let op = if self.eat('*') {
                BinOp::Mul
            } else if self.eat('/') {
                BinOp::Div
            } else {
                return Ok(l);
            };
            let h = self.height;
            let r = self.power()?;
            self.grow(h)?;
            l = Expr::Bin(op, Box::new(l), Box::new(r));
        }
    }

    fn power(&mut self) -> Result<Expr, ParseError> {
        let mut l = self.percent()?;
        while self.eat('^') {
            let h = self.height;
            let r = self.percent()?;
            self.grow(h)?;
            l = Expr::Bin(BinOp::Pow, Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn percent(&mut self) -> Result<Expr, ParseError> {
        let mut e = self.unary()?;
        while self.eat('%') {
            self.grow(0)?;
            e = Expr::Percent(Box::new(e));
        }
        Ok(e)
    }

    fn unary(&mut self) -> Result<Expr, ParseError> {
        if self.eat('-') {
            let e = self.nested(Self::unary)?;
            self.grow(0)?;
            return Ok(Expr::Neg(Box::new(e)));
        }
        if self.eat('+') {
            let e = self.nested(Self::unary)?;
            self.grow(0)?;
            return Ok(Expr::Plus(Box::new(e)));
        }
        if self.eat('@') {
            let e = self.nested(Self::unary)?;
            self.grow(0)?;
            return Ok(Expr::At(Box::new(e)));
        }
        self.height = 1;
        let e = self.primary()?;
        self.postfix(e)
    }

    /// 値の後ろに続く `(…)`（関数の呼び出し）・`#`・`:`。
    fn postfix(&mut self, mut e: Expr) -> Result<Expr, ParseError> {
        loop {
            match (self.peek(), &e) {
                (Some('('), Expr::Call(..) | Expr::Paren(_)) => {
                    self.i += 1;
                    let h = self.height;
                    let mut args = vec![e];
                    args.extend(self.args(false)?);
                    self.grow(h)?;
                    e = Expr::Call(Func::Invoke, args);
                }
                (Some('#'), Expr::Ref(r))
                    if r.area.kind == AreaKind::Cell
                        && !matches!(self.peek_at(1), Some(c) if c.is_alphanumeric()) =>
                {
                    self.i += 1;
                    self.grow(0)?;
                    e = Expr::Call(Func::Spilled, vec![e]);
                }
                (
                    Some(':'),
                    Expr::Ref(_) | Expr::Call(..) | Expr::Name(_) | Expr::Paren(_) | Expr::Table(_),
                ) => {
                    self.i += 1;
                    let h = self.height;
                    self.height = 1;
                    let mut r = self.nested(Self::primary)?;
                    // 右の端の `(…)`・`#` は先に結び付く
                    if self.peek() != Some(':') {
                        let tight = std::mem::replace(&mut self.tight, true);
                        r = self.nested(|p| p.postfix(r))?;
                        self.tight = tight;
                    }
                    let ok = match (&e, &r) {
                        // シートの名前がセルに見える 3 次元の参照（`S1:S3!A1`）は、引用符がないと読めない
                        (Expr::Name(_), Expr::Ref(x)) => x.sheet.is_none(),
                        (
                            _,
                            Expr::Ref(_)
                            | Expr::Call(..)
                            | Expr::Name(_)
                            | Expr::Paren(_)
                            | Expr::Table(_),
                        ) => true,
                        _ => false,
                    };
                    if !ok {
                        return Err(self.err("参照の書き方が正しくありません"));
                    }
                    self.grow(h)?;
                    e = Expr::Call(Func::Range, vec![e, r]);
                }
                // 空白: 参照が続けば共通部分
                (Some(c), _) if c.is_whitespace() && !self.tight && refers(&e) => {
                    let (start, h) = (self.i, self.height);
                    self.skip_ws();
                    let next = match self.peek() {
                        Some('(') => !matches!(e, Expr::Name(_)),
                        Some(c) => c.is_alphanumeric() || matches!(c, '$' | '_' | '\'' | '['),
                        None => false,
                    };
                    self.height = 1;
                    let right = next
                        .then(|| {
                            self.nested(|p| {
                                let r = p.primary()?;
                                p.postfix(r)
                            })
                        })
                        .and_then(Result::ok)
                        .filter(refers);
                    let Some(r) = right else {
                        (self.i, self.height) = (start, h);
                        return Ok(e);
                    };
                    self.grow(h)?;
                    e = Expr::Call(Func::Cross, vec![e, r]);
                }
                _ => return Ok(e),
            }
        }
    }

    /// 関数の引数（`(` の次から `)` まで）。`params` なら `LAMBDA` の省略できる引数の `[y]` も読む。
    fn args(&mut self, params: bool) -> Result<Vec<Expr>, ParseError> {
        let mut args = Vec::new();
        let mut tallest = 1;
        let tight = std::mem::replace(&mut self.tight, false);
        if !self.eat(')') {
            loop {
                self.skip_ws();
                if matches!(self.peek(), Some(',') | Some(')')) {
                    args.push(Expr::Missing);
                } else if params && self.optional_param() {
                    let start = self.i;
                    self.i += 1;
                    while matches!(self.peek(), Some(c) if c.is_alphanumeric() || matches!(c, '_' | '.'))
                    {
                        self.i += 1;
                    }
                    self.i += 1;
                    let t: String = self.s[start..self.i].iter().collect();
                    args.push(Expr::Name(Arc::from(t)));
                } else {
                    let e = self.expr()?;
                    if let Expr::Name(n) = &e {
                        self.locals.push(n.clone());
                    }
                    args.push(e);
                    tallest = tallest.max(self.height);
                }
                if self.eat(',') {
                    continue;
                }
                if self.eat(')') {
                    break;
                }
                return Err(self.err("関数のかっこが閉じていません"));
            }
        }
        self.tight = tight;
        self.height = 0;
        self.grow(tallest)?;
        Ok(args)
    }

    /// `LAMBDA` の省略できる引数（`[y],`）か。
    fn optional_param(&self) -> bool {
        let mut rest = self.s[self.i..].iter().copied();
        if rest.next() != Some('[') {
            return false;
        }
        let mut n = 0;
        for c in rest.by_ref() {
            match c {
                ']' => break,
                c if c.is_alphanumeric() || matches!(c, '_' | '.') => n += 1,
                _ => return false,
            }
        }
        n > 0 && rest.find(|c| !c.is_whitespace()) == Some(',')
    }

    fn primary(&mut self) -> Result<Expr, ParseError> {
        self.skip_ws();
        let Some(c) = self.peek() else {
            return Err(self.err("式が途中で終わっています"));
        };
        match c {
            '(' => {
                self.i += 1;
                let tight = std::mem::replace(&mut self.tight, false);
                let mut e = self.expr()?;
                self.skip_ws();
                if self.peek() == Some(',') && refers(&e) {
                    // `(A1,B2:B3)`: 参照の和
                    let mut list = vec![e];
                    let mut tallest = self.height;
                    while self.eat(',') {
                        let x = self.expr()?;
                        if !refers(&x) {
                            return Err(self.err("参照の書き方が正しくありません"));
                        }
                        tallest = tallest.max(self.height);
                        list.push(x);
                    }
                    self.grow(tallest)?;
                    e = Expr::Call(Func::Union, list);
                }
                self.tight = tight;
                if !self.eat(')') {
                    return Err(self.err("かっこが閉じていません"));
                }
                self.grow(0)?;
                Ok(Expr::Paren(Box::new(e)))
            }
            '"' => self.string().map(Expr::Text),
            '{' => self.array(),
            '#' => {
                let start = self.i;
                while let Some(c) = self.peek() {
                    if c.is_alphanumeric() || matches!(c, '#' | '/' | '!' | '?') {
                        self.i += 1;
                        if matches!(c, '!' | '?') {
                            break;
                        }
                        // #N/A は A で終わる
                        let t: String = self.s[start..self.i].iter().collect();
                        if t.eq_ignore_ascii_case("#N/A") {
                            break;
                        }
                    } else {
                        break;
                    }
                }
                let t: String = self.s[start..self.i].iter().collect();
                Error::parse(&t)
                    .map(Expr::Err)
                    .ok_or_else(|| self.err("エラー値の書き方が正しくありません"))
            }
            _ => {
                if let Some(n) = self.external_name() {
                    return Ok(Expr::Name(n));
                }
                if let Some(r) = self.reference()? {
                    let e = Expr::Ref(r);
                    return Ok(match self.trim {
                        (false, false) => e,
                        (a, b) => {
                            self.grow(0)?;
                            Expr::Call(Func::Trim(a, b), vec![e])
                        }
                    });
                }
                if c == '[' {
                    return self.table_spec(None);
                }
                if c.is_ascii_digit() || c == '.' {
                    return self.number();
                }
                self.ident()
            }
        }
    }

    fn string(&mut self) -> Result<Arc<str>, ParseError> {
        self.i += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return Err(self.err("文字列が閉じていません")),
                Some('"') if self.peek_at(1) == Some('"') => {
                    out.push('"');
                    self.i += 2;
                }
                Some('"') => {
                    self.i += 1;
                    return Ok(Arc::from(out));
                }
                Some(c) => {
                    out.push(c);
                    self.i += 1;
                }
            }
        }
    }

    fn number(&mut self) -> Result<Expr, ParseError> {
        let start = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit() || c == '.') {
            self.i += 1;
        }
        if matches!(self.peek(), Some('e' | 'E'))
            && matches!(self.peek_at(1), Some(c) if c.is_ascii_digit() || c == '+' || c == '-')
        {
            self.i += 2;
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.i += 1;
            }
        }
        let t: String = self.s[start..self.i].iter().collect();
        first_15(&t)
            .parse::<f64>()
            .map(Expr::Num)
            .map_err(|_| ParseError {
                pos: start,
                msg: format!("数値「{t}」が正しくありません"),
            })
    }

    fn array(&mut self) -> Result<Expr, ParseError> {
        self.i += 1;
        let mut rows = vec![Vec::new()];
        loop {
            let e = self.unary()?;
            if !matches!(
                e,
                Expr::Num(_) | Expr::Text(_) | Expr::Bool(_) | Expr::Err(_) | Expr::Neg(_)
            ) {
                return Err(self.err("配列定数には定数だけを書けます"));
            }
            rows.last_mut().expect("row").push(e);
            if self.eat(',') {
                continue;
            }
            if self.eat(';') {
                rows.push(Vec::new());
                continue;
            }
            if self.eat('}') {
                break;
            }
            return Err(self.err("配列定数が閉じていません"));
        }
        let w = rows[0].len();
        if rows.iter().any(|r| r.len() != w) {
            return Err(self.err("配列定数の各行の数が揃っていません"));
        }
        Ok(Expr::Array(rows))
    }

    fn ident(&mut self) -> Result<Expr, ParseError> {
        let start = self.i;
        while matches!(self.peek(), Some(c) if is_name_char(c)) {
            self.i += 1;
        }
        if self.i == start {
            return Err(self.err("式の書き方が正しくありません"));
        }
        let mut name: String = self.s[start..self.i].iter().collect();
        // COBOL の表意定数の関数（`CBL.LOW-VALUE(`・`CBL.HIGH-VALUES(`）は名前に `-` を含む
        if matches!(name.to_ascii_uppercase().as_str(), "CBL.LOW" | "CBL.HIGH") {
            for tail in ["-VALUES", "-VALUE"] {
                let n = tail.chars().count();
                let next: String = self.s[self.i..(self.i + n).min(self.s.len())]
                    .iter()
                    .collect();
                if next.eq_ignore_ascii_case(tail) && self.peek_at(n) == Some('(') {
                    name.push_str(&next);
                    self.i += n;
                    break;
                }
            }
        }
        if self.peek() == Some('[') {
            return self.table_spec(Some(Arc::from(name)));
        }
        if self.eat('(') {
            let up = name.to_ascii_uppercase();
            let mut args = self.args(plain_name(&up) == "LAMBDA")?;
            if let Some(m) = name_error(plain_name(&up), &args) {
                return Err(self.err(m));
            }
            // `.xlsx` の中での `A1#` の書き方
            if up == "_XLFN.ANCHORARRAY" && args.len() == 1 {
                return Ok(Expr::Call(Func::Spilled, args));
            }
            // `.xlsx` の中での `@x` の書き方
            if name.eq_ignore_ascii_case("_xlfn.SINGLE") && args.len() == 1 {
                let x = args.remove(0);
                return Ok(Expr::At(Box::new(match x {
                    Expr::Bin(..) | Expr::Neg(_) | Expr::Plus(_) | Expr::Percent(_) => {
                        Expr::Paren(Box::new(x))
                    }
                    x => x,
                })));
            }
            let f = match Func::from_name(&name) {
                Func::Unknown(n) => Func::Unknown(
                    self.locals
                        .iter()
                        .find(|l| crate::eq_text(l, &n))
                        .cloned()
                        .unwrap_or(n),
                ),
                f => f,
            };
            return Ok(Expr::Call(f, args));
        }
        match name.to_ascii_uppercase().as_str() {
            "TRUE" => Ok(Expr::Bool(true)),
            "FALSE" => Ok(Expr::Bool(false)),
            _ => Ok(Expr::Name(Arc::from(name))),
        }
    }

    /// 参照を読む（参照でなければ位置を戻して `None`）。
    fn reference(&mut self) -> Result<Option<Ref>, ParseError> {
        let start = self.i;
        self.trim = (false, false);
        let sheet = self.sheet_prefix()?;
        let Some(first) = self.part() else {
            self.i = start;
            if sheet.is_some() {
                return Err(self.err("シート名のあとに参照がありません"));
            }
            return Ok(None);
        };
        // 関数名（`LOG10(` など）なら参照ではない
        if sheet.is_none() && self.peek() == Some('(') {
            self.i = start;
            return Ok(None);
        }
        let save = self.i;
        let lead = self.peek() == Some('.') && self.peek_at(1) == Some(':');
        let second = if lead || self.peek() == Some(':') {
            self.i += 1 + usize::from(lead);
            let tail = self.eat_dot();
            self.trim = (lead, tail);
            match self.part() {
                // `A1:IF(…)`・`A1:INDEX(…)`・`A1:名前` の右は参照ではない（`:` は後で読む）
                Some(p)
                    if !matches!(self.peek(), Some(c) if is_name_char(c) || matches!(c, '(' | '!'))
                        && (matches!(p, Part::Cell(..)) || !matches!(first, Part::Cell(..))) =>
                {
                    Some(p)
                }
                _ => {
                    self.i = save;
                    self.trim = (false, false);
                    None
                }
            }
        } else {
            None
        };
        let area = match (first, second) {
            (Part::Cell(r, c, ar, ac), None) => Area {
                r0: r,
                c0: c,
                r1: r,
                c1: c,
                abs: [ar, ac, ar, ac],
                kind: AreaKind::Cell,
            },
            (Part::Cell(r0, c0, ar0, ac0), Some(Part::Cell(r1, c1, ar1, ac1))) => {
                let (r0, ar0, r1, ar1) = if r0 <= r1 {
                    (r0, ar0, r1, ar1)
                } else {
                    (r1, ar1, r0, ar0)
                };
                let (c0, ac0, c1, ac1) = if c0 <= c1 {
                    (c0, ac0, c1, ac1)
                } else {
                    (c1, ac1, c0, ac0)
                };
                Area {
                    r0,
                    c0,
                    r1,
                    c1,
                    abs: [ar0, ac0, ar1, ac1],
                    kind: AreaKind::Range,
                }
            }
            (Part::Col(c0, a0), Some(Part::Col(c1, a1))) => Area {
                r0: 0,
                c0: c0.min(c1),
                r1: u64::MAX,
                c1: c0.max(c1),
                abs: [false, a0, false, a1],
                kind: AreaKind::Cols,
            },
            (Part::Row(r0, a0), Some(Part::Row(r1, a1))) => Area {
                r0: r0.min(r1),
                c0: 0,
                r1: r0.max(r1),
                c1: u32::MAX,
                abs: [a0, false, a1, false],
                kind: AreaKind::Rows,
            },
            _ => {
                self.i = start;
                if sheet.is_some() {
                    return Err(self.err("参照の書き方が正しくありません"));
                }
                return Ok(None);
            }
        };
        // 名前の続き（`A1B`）なら参照ではない
        if matches!(self.peek(), Some(c) if c != '.' && is_name_char(c)) {
            self.i = start;
            return Ok(None);
        }
        Ok(Some(Ref { sheet, area }))
    }

    /// ほかのブックの名前（`[Book2.xlsx]!名前`・`'[Book 2.xlsx]'!名前`）。
    fn external_name(&mut self) -> Option<Arc<str>> {
        let start = self.i;
        let quoted = self.peek() == Some('\'');
        let from = start + usize::from(quoted);
        if self.s.get(from) != Some(&'[') {
            return None;
        }
        let end = from + self.s[from..].iter().position(|c| *c == ']')? + 1;
        let mut j = end;
        if quoted {
            if self.s.get(j) != Some(&'\'') {
                return None;
            }
            j += 1;
        }
        if self.s.get(j) != Some(&'!') {
            return None;
        }
        let name = j + 1;
        j = name;
        // ほかのアプリの項目（`'R1C1:R2C2'`）は囲んである
        if self.s.get(j) == Some(&'\'') {
            let mut out: String = self.s[from..end].iter().collect();
            out.push('!');
            let empty = out.len();
            loop {
                j += 1;
                match self.s.get(j)? {
                    '\'' if self.s.get(j + 1) == Some(&'\'') => {
                        out.push('\'');
                        j += 1;
                    }
                    '\'' => break,
                    c => out.push(*c),
                }
            }
            if out.len() == empty {
                return None;
            }
            self.i = j + 1;
            return Some(Arc::from(out));
        }
        while matches!(self.s.get(j), Some(c) if is_name_char(*c) || *c == '\\') {
            j += 1;
        }
        if j == name || matches!(self.s.get(j), Some('(' | '!' | '[')) {
            return None;
        }
        self.i = j;
        let mut out: String = self.s[from..end].iter().collect();
        out.push('!');
        out.extend(&self.s[name..j]);
        Some(Arc::from(out))
    }

    /// テーブルの参照の `[…]`。
    fn table_spec(&mut self, table: Option<Arc<str>>) -> Result<Expr, ParseError> {
        use crate::table::{THIS_ROW, item, valid_items};
        let bad = "テーブルの参照の書き方が正しくありません";
        let mut items = 0;
        let mut cols = None;
        self.i += 1;
        self.skip_ws();
        match self.peek() {
            Some(']') => {}
            Some('@') => {
                self.i += 1;
                items = THIS_ROW;
                self.skip_ws();
                match self.peek() {
                    Some(']') => {}
                    Some('[') => cols = Some(self.table_columns()?),
                    _ => cols = Some((self.table_word()?, None)),
                }
            }
            Some('#') => {
                let w = self.table_word()?;
                items = item(&w).ok_or_else(|| self.err(bad))?;
            }
            Some('[') => loop {
                if self.peek() != Some('[') || cols.is_some() {
                    return Err(self.err(bad));
                }
                if self.peek_at(1) == Some('#') {
                    self.i += 1;
                    let w = self.table_word()?;
                    self.i += 1;
                    items |= item(&w).ok_or_else(|| self.err(bad))?;
                } else {
                    cols = Some(self.table_columns()?);
                }
                if !self.eat(',') {
                    break;
                }
                self.skip_ws();
            },
            _ => cols = Some((self.table_word()?, None)),
        }
        if !self.eat(']') || !valid_items(items) {
            return Err(self.err(bad));
        }
        Ok(Expr::Table(Arc::new(crate::TableRef {
            table,
            items,
            cols,
            file: false,
        })))
    }

    /// `[列]`・`[列1]:[列2]`。
    fn table_columns(&mut self) -> Result<crate::table::Columns, ParseError> {
        self.i += 1;
        let a = self.table_word()?;
        self.i += 1;
        if !self.eat(':') {
            return Ok((a, None));
        }
        if !self.eat('[') {
            return Err(self.err("テーブルの参照の書き方が正しくありません"));
        }
        let b = self.table_word()?;
        self.i += 1;
        Ok((a, Some(b)))
    }

    /// `]` の前までの名前（`'` は次の文字を打ち消す）。
    fn table_word(&mut self) -> Result<Arc<str>, ParseError> {
        let mut out = String::new();
        loop {
            match self.peek() {
                Some('\'') => {
                    let c = self
                        .peek_at(1)
                        .ok_or_else(|| self.err("テーブルの参照が閉じていません"))?;
                    out.push(c);
                    self.i += 2;
                }
                Some(']') if !out.is_empty() => return Ok(Arc::from(out)),
                None | Some('[' | ']') => {
                    return Err(self.err("テーブルの参照の書き方が正しくありません"));
                }
                Some(c) => {
                    out.push(c);
                    self.i += 1;
                }
            }
        }
    }

    /// `Sheet1!`・`'売上 2026'!`・`[Book2.xlsx]Sheet1!`・`Sheet1:Sheet3!`。
    fn sheet_prefix(&mut self) -> Result<Option<Arc<str>>, ParseError> {
        let start = self.i;
        if self.peek() == Some('\'') {
            self.i += 1;
            let mut name = String::new();
            loop {
                match self.peek() {
                    None => return Err(self.err("シート名の ' が閉じていません")),
                    Some('\'') if self.peek_at(1) == Some('\'') => {
                        name.push('\'');
                        self.i += 2;
                    }
                    Some('\'') => {
                        self.i += 1;
                        break;
                    }
                    Some(c) => {
                        name.push(c);
                        self.i += 1;
                    }
                }
            }
            if self.peek() != Some('!') {
                return Err(self.err("シート名のあとに ! がありません"));
            }
            self.i += 1;
            // `'C:\\フォルダー\\[Book2.xlsx]Sheet1'!` のフォルダーは持たない
            let name = match name.find('[') {
                Some(k) if name[k..].contains(']') && name[..k].ends_with(['\\', '/']) => {
                    name[k..].to_owned()
                }
                _ => name,
            };
            return Ok(Some(Arc::from(name)));
        }
        let word = |mut j: usize| {
            while matches!(self.s.get(j), Some(c) if is_name_char(*c)) {
                j += 1;
            }
            j
        };
        let mut from = self.i;
        if self.peek() == Some('[') {
            // `[Book2.xlsx]Sheet1!`
            match self.s[from..].iter().position(|c| *c == ']') {
                Some(k) if !self.s[from + 1..from + k].contains(&'[') => from += k + 1,
                _ => return Ok(None),
            }
        }
        let mut j = word(from);
        // `Sheet1:Sheet3!`（始めがセルや列に見えれば範囲。`S1:S3!A1` は Excel も読まない）
        if j > from && self.s.get(j) == Some(&':') {
            let first: String = self.s[from..j].iter().collect();
            let k = word(j + 1);
            if k > j + 1
                && self.s.get(k) == Some(&'!')
                && (from > self.i || !looks_like_ref(&first))
            {
                j = k;
            }
        }
        if j > from && self.s.get(j) == Some(&'!') {
            let name: String = self.s[self.i..j].iter().collect();
            self.i = j + 1;
            return Ok(Some(Arc::from(name)));
        }
        self.i = start;
        Ok(None)
    }

    fn eat_dot(&mut self) -> bool {
        let dot = self.peek() == Some('.');
        self.i += usize::from(dot);
        dot
    }

    /// 参照の片側（`$A$1`・`A`・`1`）。
    fn part(&mut self) -> Option<Part> {
        let start = self.i;
        let abs_c = self.peek() == Some('$');
        if abs_c {
            self.i += 1;
        }
        let cs = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphabetic()) {
            self.i += 1;
        }
        let letters: String = self.s[cs..self.i].iter().collect();
        let abs_r = self.peek() == Some('$');
        if abs_r {
            self.i += 1;
        }
        let rs = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.i += 1;
        }
        let digits: String = self.s[rs..self.i].iter().collect();
        let col = (!letters.is_empty() && letters.len() <= 3)
            .then(|| parse_col(&letters))
            .flatten();
        let row = digits
            .parse::<u64>()
            .ok()
            .filter(|r| *r >= 1)
            .map(|r| r - 1);
        let part = match (letters.is_empty(), digits.is_empty()) {
            (false, false) => col.zip(row).map(|(c, r)| Part::Cell(r, c, abs_r, abs_c)),
            (false, true) if !abs_r => col.map(|c| Part::Col(c, abs_c)),
            // 行だけ（`$1` の `$` は列の位置で読んでいる）
            (true, false) if !abs_r => row.map(|r| Part::Row(r, abs_c)),
            _ => None,
        };
        if part.is_none() {
            self.i = start;
        }
        part
    }
}

enum Part {
    /// 行・列・行が絶対・列が絶対
    Cell(u64, u32, bool, bool),
    Col(u32, bool),
    Row(u64, bool),
}

/// 列の名前 → 番号（`A` → 0。`XFD` まで）。
fn parse_col(s: &str) -> Option<u32> {
    let mut n: u32 = 0;
    for b in s.bytes() {
        n = n * 26 + (b.to_ascii_uppercase() - b'A' + 1) as u32;
    }
    (1..=16_384).contains(&n).then(|| n - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_unquoted_names_with_marks() {
        for (s, sheet) in [
            ("=売上・原価!A1", "売上・原価"),
            ("=※1!$B$2", "※1"),
            ("=①②!A1", "①②"),
            ("=[1]売上･原価!A1", "[1]売上･原価"),
        ] {
            match parse(s).unwrap() {
                Expr::Ref(r) => assert_eq!(r.sheet.as_deref(), Some(sheet), "{s}"),
                e => panic!("{s}: {e:?}"),
            }
        }
        assert!(matches!(parse("=売上・原価+1").unwrap(), Expr::Bin(..)));
        assert!(parse("=A1＋B1").is_err());
        assert!(parse("=“a”").is_err());
    }
}

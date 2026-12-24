//! `FILTERXML`: XML の文字列から XPath で値を取り出す。
//!
//! セルの文字列（32,767 字まで）だけを扱う。DTD は読まず（Excel と同じくエラー）、外部の実体・ファイルは
//! 参照しない。入れ子の深さと、XPath の計算の手数に上限を付ける。

use super::{array, s};
use crate::eval::Context;
use crate::{Error, Val};

type R = Result<Val, Error>;

/// 読めない XML・XPath、または上限の超過（`#VALUE!`）。
#[derive(Debug)]
struct Bad;

type P<T> = Result<T, Bad>;

const MAX_DEPTH: usize = 128;
const MAX_STEPS: usize = 5_000_000;

// ---- 文書 ------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Root,
    Element,
    Attribute,
    Text,
    Comment,
    Instruction,
}

#[derive(Debug)]
struct Node {
    kind: Kind,
    /// 書いてあるままの名前（接頭辞も含む）
    name: String,
    /// 属性の値・文字列
    value: String,
    parent: usize,
    children: Vec<usize>,
    attributes: Vec<usize>,
}

/// 文書（節は文書の順。始めが文書そのもの）。
struct Doc {
    nodes: Vec<Node>,
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn name_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn name_char(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(c, '_' | '-' | '.' | '\u{B7}')
        || ('\u{300}'..='\u{36F}').contains(&c)
}

struct Reader<'a> {
    s: &'a str,
}

impl<'a> Reader<'a> {
    fn eat(&mut self, t: &str) -> bool {
        match self.s.strip_prefix(t) {
            Some(rest) => {
                self.s = rest;
                true
            }
            None => false,
        }
    }

    fn need(&mut self, t: &str) -> P<()> {
        if self.eat(t) { Ok(()) } else { Err(Bad) }
    }

    fn space(&mut self) -> bool {
        let rest = self.s.trim_start_matches(is_space);
        let any = rest.len() < self.s.len();
        self.s = rest;
        any
    }

    fn until(&mut self, end: &str) -> P<&'a str> {
        let (a, b) = self.s.split_once(end).ok_or(Bad)?;
        self.s = b;
        Ok(a)
    }

    /// 名前（`:` は 1 つまで）。
    fn name(&mut self) -> P<&'a str> {
        let end = self
            .s
            .find(|c| !name_char(c) && c != ':')
            .unwrap_or(self.s.len());
        let (n, rest) = self.s.split_at(end);
        let mut parts = 0;
        for p in n.split(':') {
            parts += 1;
            if !p.starts_with(name_start) {
                return Err(Bad);
            }
        }
        if parts > 2 {
            return Err(Bad);
        }
        self.s = rest;
        Ok(n)
    }
}

/// `&amp;`・`&#65;` などを字にする。
fn decode(t: &str, out: &mut String) -> P<()> {
    let mut rest = t;
    while let Some((a, b)) = rest.split_once('&') {
        out.push_str(a);
        let (name, after) = b.split_once(';').ok_or(Bad)?;
        out.push(match name {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let n = name.strip_prefix('#').ok_or(Bad)?;
                let code = match n.strip_prefix('x') {
                    Some(h) => u32::from_str_radix(h, 16),
                    None => n.parse(),
                };
                char::from_u32(code.map_err(|_| Bad)?)
                    .filter(|c| *c >= ' ' || is_space(*c))
                    .ok_or(Bad)?
            }
        });
        rest = after;
    }
    out.push_str(rest);
    Ok(())
}

impl Doc {
    fn add(&mut self, kind: Kind, name: &str, value: String, parent: usize) -> usize {
        let at = self.nodes.len();
        self.nodes.push(Node {
            kind,
            name: name.to_owned(),
            value,
            parent,
            children: Vec::new(),
            attributes: Vec::new(),
        });
        if at > 0 {
            let p = &mut self.nodes[parent];
            if kind == Kind::Attribute {
                p.attributes.push(at);
            } else {
                p.children.push(at);
            }
        }
        at
    }

    fn parse(text: &str) -> P<Doc> {
        let text = text.replace("\r\n", "\n");
        let mut r = Reader { s: &text };
        let mut doc = Doc { nodes: Vec::new() };
        doc.add(Kind::Root, "", String::new(), 0);
        if r.s.starts_with("<?xml") && r.s[5..].starts_with(is_space) {
            r.until("?>")?;
        }
        // 開いている要素と、その中で宣言した接頭辞の数
        let mut open: Vec<(usize, usize)> = Vec::new();
        let mut prefixes: Vec<String> = vec!["xml".into()];
        let mut run = String::new();
        let mut done = false;
        loop {
            let end = r.s.find('<').unwrap_or(r.s.len());
            let (t, rest) = r.s.split_at(end);
            if t.contains("]]>") {
                return Err(Bad);
            }
            r.s = rest;
            if open.is_empty() {
                if !t.trim_matches(is_space).is_empty() {
                    return Err(Bad);
                }
            } else {
                decode(t, &mut run)?;
            }
            let here = open.last().map_or(0, |o| o.0);
            if r.eat("<![CDATA[") {
                if open.is_empty() {
                    return Err(Bad);
                }
                run.push_str(r.until("]]>")?);
                continue;
            }
            // 空白だけの文字列は節にしない
            if !run.trim_matches(is_space).is_empty() {
                let v = std::mem::take(&mut run);
                doc.add(Kind::Text, "", v, here);
            }
            run.clear();
            if r.s.is_empty() {
                break;
            }
            if r.eat("<!--") {
                let t = r.until("--")?;
                r.need(">")?;
                doc.add(Kind::Comment, "", t.to_owned(), here);
            } else if r.eat("<?") {
                let name = r.name()?;
                if name.eq_ignore_ascii_case("xml") {
                    return Err(Bad);
                }
                let t = r.until("?>")?.trim_start_matches(is_space).to_owned();
                doc.add(Kind::Instruction, name, t, here);
            } else if r.eat("</") {
                let (at, count) = open.pop().ok_or(Bad)?;
                if r.name()? != doc.nodes[at].name {
                    return Err(Bad);
                }
                r.space();
                r.need(">")?;
                prefixes.truncate(count);
                done = open.is_empty();
            } else {
                // `<!DOCTYPE` もここで名前が読めずエラーになる
                r.need("<")?;
                if done || open.len() >= MAX_DEPTH {
                    return Err(Bad);
                }
                let name = r.name()?;
                let at = doc.add(Kind::Element, name, String::new(), here);
                let count = prefixes.len();
                let mut names: Vec<&str> = Vec::new();
                loop {
                    let gap = r.space();
                    if r.eat("/>") {
                        done = open.is_empty();
                        doc.check(at, &prefixes)?;
                        prefixes.truncate(count);
                        break;
                    }
                    if r.eat(">") {
                        doc.check(at, &prefixes)?;
                        open.push((at, count));
                        break;
                    }
                    let n = r.name()?;
                    if !gap || names.contains(&n) {
                        return Err(Bad);
                    }
                    names.push(n);
                    r.space();
                    r.need("=")?;
                    r.space();
                    let quote = if r.eat("\"") {
                        "\""
                    } else {
                        r.need("'")?;
                        "'"
                    };
                    let raw = r.until(quote)?;
                    if raw.contains('<') {
                        return Err(Bad);
                    }
                    let mut v = String::new();
                    decode(&raw.replace(['\n', '\t'], " "), &mut v)?;
                    if let Some(p) = n.strip_prefix("xmlns:") {
                        prefixes.push(p.to_owned());
                    } else if n != "xmlns" {
                        doc.add(Kind::Attribute, n, v, at);
                    }
                }
            }
        }
        if !done || !open.is_empty() {
            return Err(Bad);
        }
        Ok(doc)
    }

    /// 要素・属性の接頭辞が宣言されているか。
    fn check(&self, at: usize, prefixes: &[String]) -> P<()> {
        let e = &self.nodes[at];
        let ok = |n: &str| {
            n.split_once(':')
                .is_none_or(|(p, _)| prefixes.iter().any(|x| x == p))
        };
        let all = ok(&e.name) && e.attributes.iter().all(|a| ok(&self.nodes[*a].name));
        if all { Ok(()) } else { Err(Bad) }
    }

    /// 節の文字列（要素は中の文字列すべて）。
    fn string(&self, at: usize) -> String {
        let n = &self.nodes[at];
        if !matches!(n.kind, Kind::Root | Kind::Element) {
            return n.value.clone();
        }
        let mut out = String::new();
        let mut next = vec![at];
        while let Some(i) = next.pop() {
            let n = &self.nodes[i];
            if n.kind == Kind::Text {
                out.push_str(&n.value);
            }
            next.extend(n.children.iter().rev());
        }
        out
    }

    /// Excel の値: 要素の直下の文字列か、属性の値。
    fn value(&self, at: usize, cx: &Context<'_>) -> Val {
        let n = &self.nodes[at];
        let t = match n.kind {
            Kind::Attribute => n.value.clone(),
            Kind::Element => n
                .children
                .iter()
                .map(|c| &self.nodes[*c])
                .filter(|c| c.kind == Kind::Text)
                .map(|c| &*c.value)
                .collect(),
            _ => String::new(),
        };
        let t = t.trim_matches(is_space);
        if t.is_empty() {
            return Val::Err(Error::Value);
        }
        if let Some(e) = Error::parse(t) {
            return Val::Err(e);
        }
        match t.to_ascii_uppercase().as_str() {
            "TRUE" => return Val::Bool(true),
            "FALSE" => return Val::Bool(false),
            _ => {}
        }
        match super::text::value(&[Val::text(t)], cx) {
            Ok(v) => v,
            Err(_) => Val::text(t),
        }
    }
}

// ---- XPath -----------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Number(f64),
    Text(String),
    Name(String),
    /// 記号（`//`・`<=` など）
    Sign(&'static str),
}

fn tokens(s: &str) -> P<Vec<Token>> {
    const SIGNS: [&str; 22] = [
        "::", "//", "..", "!=", "<=", ">=", "(", ")", "[", "]", ".", "@", ",", "/", "|", "+", "-",
        "=", "<", ">", "*", "$",
    ];
    let mut out: Vec<Token> = Vec::new();
    let mut s = s.trim_start_matches(is_space);
    while let Some(c) = s.chars().next() {
        let digit = |t: &str| t.starts_with(|c: char| c.is_ascii_digit());
        let len = if c == '"' || c == '\'' {
            let end = s[1..].find(c).ok_or(Bad)?;
            out.push(Token::Text(s[1..=end].to_owned()));
            end + 2
        } else if digit(s) || c == '.' && digit(&s[1..]) {
            let end = s
                .find(|c: char| !c.is_ascii_digit() && c != '.')
                .unwrap_or(s.len());
            out.push(Token::Number(s[..end].parse().map_err(|_| Bad)?));
            end
        } else if name_start(c) {
            let mut end = s.find(|c| !name_char(c)).unwrap_or(s.len());
            // 接頭辞（`::` は軸）
            if let Some(rest) = s[end..].strip_prefix(':')
                && !rest.starts_with(':')
            {
                end += 1 + if rest.starts_with('*') {
                    1
                } else if rest.starts_with(name_start) {
                    rest.find(|c| !name_char(c)).unwrap_or(rest.len())
                } else {
                    return Err(Bad);
                };
            }
            out.push(Token::Name(s[..end].to_owned()));
            end
        } else {
            let sign = SIGNS.iter().find(|t| s.starts_with(**t)).ok_or(Bad)?;
            out.push(Token::Sign(sign));
            sign.len()
        };
        s = s[len..].trim_start_matches(is_space);
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Axis {
    Child,
    Descendant,
    DescendantOrSelf,
    Parent,
    Ancestor,
    AncestorOrSelf,
    Following,
    FollowingSibling,
    Preceding,
    PrecedingSibling,
    Attribute,
    Itself,
    Namespace,
}

#[derive(Clone, Debug)]
enum Test {
    Any,
    Name(String),
    /// `p:*`
    Prefix(String),
    Node,
    Text,
    Comment,
    Instruction(Option<String>),
}

#[derive(Clone, Debug)]
struct Step {
    axis: Axis,
    test: Test,
    filters: Vec<Path>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Union,
}

#[derive(Clone, Debug)]
enum Path {
    Number(f64),
    Text(String),
    Call(String, Vec<Path>),
    Neg(Box<Path>),
    Bin(Op, Box<Path>, Box<Path>),
    /// 始め（なければ、`true` は文書・`false` は今の節）・絞り込み・その先
    Steps {
        from: Option<Box<Path>>,
        absolute: bool,
        filters: Vec<Path>,
        steps: Vec<Step>,
    },
}

struct Parser {
    t: Vec<Token>,
    i: usize,
    /// 読んでいる式の入れ子
    depth: usize,
    /// 今の式で、ここまでに読んだ部分の木の高さ
    height: usize,
}

const ANY: Step = Step {
    axis: Axis::DescendantOrSelf,
    test: Test::Node,
    filters: Vec::new(),
};

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.t.get(self.i)
    }

    fn sign(&self, k: usize) -> &str {
        match self.t.get(self.i + k) {
            Some(Token::Sign(s)) => s,
            _ => "",
        }
    }

    fn eat(&mut self, s: &str) -> bool {
        let ok = self.sign(0) == s;
        self.i += usize::from(ok);
        ok
    }

    fn need(&mut self, s: &str) -> P<()> {
        if self.eat(s) { Ok(()) } else { Err(Bad) }
    }

    /// 演算子の強さの順（弱いものから）。
    fn operator(&self) -> Option<(Op, usize)> {
        let name = match self.peek()? {
            Token::Name(n) => n.as_str(),
            Token::Sign(s) => s,
            _ => return None,
        };
        Some(match name {
            "or" => (Op::Or, 0),
            "and" => (Op::And, 1),
            "=" => (Op::Eq, 2),
            "!=" => (Op::Ne, 2),
            "<" => (Op::Lt, 3),
            "<=" => (Op::Le, 3),
            ">" => (Op::Gt, 3),
            ">=" => (Op::Ge, 3),
            "+" => (Op::Add, 4),
            "-" => (Op::Sub, 4),
            "*" => (Op::Mul, 5),
            "div" => (Op::Div, 5),
            "mod" => (Op::Mod, 5),
            "|" => (Op::Union, 7),
            _ => return None,
        })
    }

    /// 強さが `level` 以上の演算子でつながる式。
    ///
    /// 入れ子 1 つにつき 1 段だけ呼び出し、計算と破棄で再帰する木の高さも抑える
    /// （どちらもスタックを使い切らないため）。
    fn expr(&mut self, level: usize) -> P<Path> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Bad);
        }
        let outer = std::mem::take(&mut self.height);
        // 単項の `-` は `|` より弱い
        let mut l = if level <= 6 && self.eat("-") {
            Path::Neg(Box::new(self.expr(6)?))
        } else {
            self.path()?
        };
        while let Some((op, at)) = self.operator()
            && at >= level
        {
            self.i += 1;
            let left = std::mem::take(&mut self.height);
            let r = self.expr(at + 1)?;
            self.height = left.max(self.height) + 1;
            if self.height > 2 * MAX_DEPTH {
                return Err(Bad);
            }
            l = Path::Bin(op, Box::new(l), Box::new(r));
        }
        self.height = outer.max(self.height + 1);
        self.depth -= 1;
        Ok(l)
    }

    fn filters(&mut self) -> P<Vec<Path>> {
        let mut out = Vec::new();
        while self.eat("[") {
            out.push(self.expr(0)?);
            self.need("]")?;
        }
        Ok(out)
    }

    fn path(&mut self) -> P<Path> {
        let is_type = |n: &str| matches!(n, "node" | "text" | "comment" | "processing-instruction");
        // 値・関数・かっこから始まるもの
        let first = match self.peek() {
            Some(Token::Number(n)) => Some(Path::Number(*n)),
            Some(Token::Text(t)) => Some(Path::Text(t.clone())),
            _ => None,
        };
        let first = if first.is_some() {
            self.i += 1;
            first
        } else if self.eat("(") {
            let e = self.expr(0)?;
            self.need(")")?;
            Some(e)
        } else if let Some(Token::Name(n)) = self.peek()
            && !is_type(n)
            && self.sign(1) == "("
        {
            let n = n.clone();
            self.i += 2;
            let mut args = Vec::new();
            if !self.eat(")") {
                loop {
                    args.push(self.expr(0)?);
                    if self.eat(")") {
                        break;
                    }
                    self.need(",")?;
                }
            }
            Some(Path::Call(n, args))
        } else {
            None
        };
        let mut steps = Vec::new();
        let mut absolute = false;
        let mut filters = Vec::new();
        if first.is_some() {
            filters = self.filters()?;
            if self.eat("//") {
                steps.push(ANY);
            } else if !self.eat("/") {
                return Ok(match first {
                    Some(e) if filters.is_empty() => e,
                    e => Path::Steps {
                        from: e.map(Box::new),
                        absolute,
                        filters,
                        steps,
                    },
                });
            }
        } else if self.eat("//") {
            absolute = true;
            steps.push(ANY);
        } else if self.eat("/") {
            absolute = true;
            if !self.starts_step() {
                return Ok(Path::Steps {
                    from: None,
                    absolute,
                    filters,
                    steps,
                });
            }
        }
        loop {
            steps.push(self.step()?);
            if self.eat("//") {
                steps.push(ANY);
            } else if !self.eat("/") {
                break;
            }
        }
        Ok(Path::Steps {
            from: first.map(Box::new),
            absolute,
            filters,
            steps,
        })
    }

    fn starts_step(&self) -> bool {
        matches!(self.peek(), Some(Token::Name(_)))
            || matches!(self.sign(0), "." | ".." | "@" | "*")
    }

    fn step(&mut self) -> P<Step> {
        let itself = |axis| Step {
            axis,
            test: Test::Node,
            filters: Vec::new(),
        };
        if self.eat("..") {
            return Ok(itself(Axis::Parent));
        }
        if self.eat(".") {
            return Ok(itself(Axis::Itself));
        }
        let mut axis = Axis::Child;
        if self.eat("@") {
            axis = Axis::Attribute;
        } else if let Some(Token::Name(n)) = self.peek()
            && self.sign(1) == "::"
        {
            axis = match &**n {
                "child" => Axis::Child,
                "descendant" => Axis::Descendant,
                "descendant-or-self" => Axis::DescendantOrSelf,
                "parent" => Axis::Parent,
                "ancestor" => Axis::Ancestor,
                "ancestor-or-self" => Axis::AncestorOrSelf,
                "following" => Axis::Following,
                "following-sibling" => Axis::FollowingSibling,
                "preceding" => Axis::Preceding,
                "preceding-sibling" => Axis::PrecedingSibling,
                "attribute" => Axis::Attribute,
                "self" => Axis::Itself,
                "namespace" => Axis::Namespace,
                _ => return Err(Bad),
            };
            self.i += 2;
        }
        let test = if self.eat("*") {
            Test::Any
        } else {
            let Some(Token::Name(n)) = self.peek().cloned() else {
                return Err(Bad);
            };
            self.i += 1;
            if self.eat("(") {
                let test = match &*n {
                    "node" => Test::Node,
                    "text" => Test::Text,
                    "comment" => Test::Comment,
                    "processing-instruction" => {
                        let name = match self.peek() {
                            Some(Token::Text(t)) => Some(t.clone()),
                            _ => None,
                        };
                        self.i += usize::from(name.is_some());
                        Test::Instruction(name)
                    }
                    _ => return Err(Bad),
                };
                self.need(")")?;
                test
            } else if let Some(p) = n.strip_suffix(":*") {
                Test::Prefix(p.to_owned())
            } else {
                Test::Name(n)
            }
        };
        Ok(Step {
            axis,
            test,
            filters: self.filters()?,
        })
    }
}

#[derive(Clone, Debug)]
enum Value {
    Set(Vec<usize>),
    Number(f64),
    Text(String),
    Bool(bool),
}

/// 式を計算する場所。
#[derive(Clone, Copy)]
struct Place {
    node: usize,
    position: usize,
    size: usize,
}

struct Runner<'a> {
    doc: &'a Doc,
    steps: usize,
}

fn to_number(t: &str) -> f64 {
    let t = t.trim_matches(is_space);
    let plain = t.strip_prefix('-').unwrap_or(t);
    if plain.is_empty() || !plain.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return f64::NAN;
    }
    t.parse().unwrap_or(f64::NAN)
}

fn number_text(n: f64) -> String {
    if n.is_nan() {
        "NaN".into()
    } else if n.is_infinite() {
        if n > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else if n == 0.0 {
        "0".into()
    } else {
        n.to_string()
    }
}

fn round(n: f64) -> f64 {
    (n + 0.5).floor()
}

fn compare(op: Op, a: f64, b: f64) -> bool {
    match op {
        Op::Eq => a == b,
        Op::Ne => a != b,
        Op::Lt => a < b,
        Op::Le => a <= b,
        Op::Gt => a > b,
        _ => a >= b,
    }
}

impl Runner<'_> {
    fn spend(&mut self, n: usize) -> P<()> {
        self.steps += n + 1;
        if self.steps > MAX_STEPS {
            Err(Bad)
        } else {
            Ok(())
        }
    }

    fn text(&self, v: &Value) -> String {
        match v {
            Value::Set(s) => s.first().map_or_else(String::new, |n| self.doc.string(*n)),
            Value::Number(n) => number_text(*n),
            Value::Text(t) => t.clone(),
            Value::Bool(b) => b.to_string(),
        }
    }

    fn number(&self, v: &Value) -> f64 {
        match v {
            Value::Number(n) => *n,
            Value::Bool(b) => f64::from(u8::from(*b)),
            v => to_number(&self.text(v)),
        }
    }

    fn truth(&self, v: &Value) -> bool {
        match v {
            Value::Set(s) => !s.is_empty(),
            Value::Number(n) => *n != 0.0 && !n.is_nan(),
            Value::Text(t) => !t.is_empty(),
            Value::Bool(b) => *b,
        }
    }

    /// 軸の節（軸の向きの順）。
    fn axis(&mut self, at: usize, axis: Axis) -> P<Vec<usize>> {
        let nodes = &self.doc.nodes;
        let mut out = Vec::new();
        let below = |from: usize, out: &mut Vec<usize>| {
            let mut next: Vec<usize> = nodes[from].children.iter().rev().copied().collect();
            while let Some(i) = next.pop() {
                out.push(i);
                next.extend(nodes[i].children.iter().rev());
            }
        };
        let up = |out: &mut Vec<usize>| {
            let mut i = at;
            while i != 0 {
                i = nodes[i].parent;
                out.push(i);
            }
        };
        let siblings: &[usize] = if at == 0 || nodes[at].kind == Kind::Attribute {
            &[]
        } else {
            &nodes[nodes[at].parent].children
        };
        let place = siblings.iter().position(|i| *i == at).unwrap_or(0);
        match axis {
            Axis::Child => out.extend(&nodes[at].children),
            Axis::Attribute => out.extend(&nodes[at].attributes),
            Axis::Itself => out.push(at),
            Axis::Parent => out.extend((at != 0).then(|| nodes[at].parent)),
            Axis::Descendant => below(at, &mut out),
            Axis::DescendantOrSelf => {
                out.push(at);
                below(at, &mut out);
            }
            Axis::Ancestor => up(&mut out),
            Axis::AncestorOrSelf => {
                out.push(at);
                up(&mut out);
            }
            Axis::FollowingSibling => out.extend(siblings.iter().skip(place + 1)),
            Axis::PrecedingSibling => out.extend(siblings[..place].iter().rev()),
            Axis::Following => {
                let mut inside = vec![at];
                below(at, &mut inside);
                let last = inside.into_iter().max().unwrap_or(at);
                out.extend((last + 1..nodes.len()).filter(|i| nodes[*i].kind != Kind::Attribute));
            }
            Axis::Preceding => {
                let mut above = Vec::new();
                up(&mut above);
                out.extend(
                    (0..at)
                        .rev()
                        .filter(|i| nodes[*i].kind != Kind::Attribute && !above.contains(i)),
                );
            }
            Axis::Namespace => {}
        }
        self.spend(out.len())?;
        Ok(out)
    }

    fn step(&mut self, from: &[usize], step: &Step) -> P<Vec<usize>> {
        let main = if step.axis == Axis::Attribute {
            Kind::Attribute
        } else {
            Kind::Element
        };
        let mut out = Vec::new();
        for &at in from {
            let mut list = self.axis(at, step.axis)?;
            list.retain(|i| {
                let n = &self.doc.nodes[*i];
                match &step.test {
                    Test::Any => n.kind == main,
                    Test::Name(t) => n.kind == main && n.name == *t,
                    Test::Prefix(p) => {
                        n.kind == main && n.name.split_once(':').is_some_and(|x| x.0 == p)
                    }
                    Test::Node => true,
                    Test::Text => n.kind == Kind::Text,
                    Test::Comment => n.kind == Kind::Comment,
                    Test::Instruction(t) => {
                        n.kind == Kind::Instruction && t.as_ref().is_none_or(|t| n.name == *t)
                    }
                }
            });
            out.extend(self.filter(list, &step.filters)?);
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    fn filter(&mut self, mut list: Vec<usize>, filters: &[Path]) -> P<Vec<usize>> {
        for f in filters {
            let size = list.len();
            let mut kept = Vec::new();
            for (i, node) in list.into_iter().enumerate() {
                let place = Place {
                    node,
                    position: i + 1,
                    size,
                };
                let ok = match self.eval(f, place)? {
                    Value::Number(n) => n == place.position as f64,
                    v => self.truth(&v),
                };
                if ok {
                    kept.push(node);
                }
            }
            list = kept;
        }
        Ok(list)
    }

    fn eval(&mut self, e: &Path, at: Place) -> P<Value> {
        self.spend(0)?;
        Ok(match e {
            Path::Number(n) => Value::Number(*n),
            Path::Text(t) => Value::Text(t.clone()),
            Path::Neg(x) => {
                let v = self.eval(x, at)?;
                Value::Number(-self.number(&v))
            }
            Path::Call(n, args) => self.call(n, args, at)?,
            Path::Steps {
                from,
                absolute,
                filters,
                steps,
            } => {
                let mut set = match from {
                    Some(x) => match self.eval(x, at)? {
                        Value::Set(s) => s,
                        _ => return Err(Bad),
                    },
                    None => vec![if *absolute { 0 } else { at.node }],
                };
                set = self.filter(set, filters)?;
                for s in steps {
                    set = self.step(&set, s)?;
                }
                Value::Set(set)
            }
            Path::Bin(op, l, r) => {
                let a = self.eval(l, at)?;
                match op {
                    Op::Or if self.truth(&a) => return Ok(Value::Bool(true)),
                    Op::And if !self.truth(&a) => return Ok(Value::Bool(false)),
                    _ => {}
                }
                let b = self.eval(r, at)?;
                let (x, y) = (|| self.number(&a), || self.number(&b));
                match op {
                    Op::Or | Op::And => Value::Bool(self.truth(&b)),
                    Op::Add => Value::Number(x() + y()),
                    Op::Sub => Value::Number(x() - y()),
                    Op::Mul => Value::Number(x() * y()),
                    Op::Div => Value::Number(x() / y()),
                    Op::Mod => Value::Number(x() % y()),
                    Op::Union => match (a, b) {
                        (Value::Set(mut a), Value::Set(b)) => {
                            a.extend(b);
                            a.sort_unstable();
                            a.dedup();
                            Value::Set(a)
                        }
                        _ => return Err(Bad),
                    },
                    op => Value::Bool(self.compare(*op, &a, &b)?),
                }
            }
        })
    }

    fn compare(&mut self, op: Op, a: &Value, b: &Value) -> P<bool> {
        let equal = matches!(op, Op::Eq | Op::Ne);
        if equal && (matches!(a, Value::Bool(_)) || matches!(b, Value::Bool(_))) {
            return Ok((self.truth(a) == self.truth(b)) == (op == Op::Eq));
        }
        // 節の集まりは、どれか 1 つが合えばよい
        let split = |v: &Value| match v {
            Value::Set(s) => s.iter().map(|n| Value::Text(self.doc.string(*n))).collect(),
            v => vec![v.clone()],
        };
        let (l, r) = (split(a), split(b));
        self.spend(l.len().saturating_mul(r.len()))?;
        Ok(l.iter().any(|x| {
            r.iter().any(|y| match (x, y) {
                (Value::Text(x), Value::Text(y)) if equal => (x == y) == (op == Op::Eq),
                (x, y) => compare(op, self.number(x), self.number(y)),
            })
        }))
    }

    fn call(&mut self, name: &str, args: &[Path], at: Place) -> P<Value> {
        let mut v = Vec::with_capacity(args.len());
        for a in args {
            v.push(self.eval(a, at)?);
        }
        let count = v.len();
        let here = Value::Set(vec![at.node]);
        let text = |i: usize| self.text(v.get(i).unwrap_or(&here));
        let number = |i: usize| self.number(v.get(i).unwrap_or(&here));
        let node = || match v.first() {
            None => Ok(Some(at.node)),
            Some(Value::Set(s)) => Ok(s.first().copied()),
            _ => Err(Bad),
        };
        let allowed = match name {
            "last" | "position" | "true" | "false" => 0..=0,
            "count" | "sum" | "not" | "boolean" | "floor" | "ceiling" | "round" | "id" | "lang" => {
                1..=1
            }
            "string" | "number" | "name" | "local-name" | "namespace-uri" | "string-length"
            | "normalize-space" => 0..=1,
            "starts-with" | "contains" | "substring-before" | "substring-after" => 2..=2,
            "substring" => 2..=3,
            "translate" => 3..=3,
            "concat" => 2..=255,
            _ => return Err(Bad),
        };
        if !allowed.contains(&count) {
            return Err(Bad);
        }
        Ok(match name {
            "last" => Value::Number(at.size as f64),
            "position" => Value::Number(at.position as f64),
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "not" => Value::Bool(!self.truth(&v[0])),
            "boolean" => Value::Bool(self.truth(&v[0])),
            "id" => Value::Set(Vec::new()),
            "lang" => {
                let want = text(0).to_lowercase();
                let mut i = at.node;
                let found = loop {
                    let n = &self.doc.nodes[i];
                    let lang = n.attributes.iter().map(|a| &self.doc.nodes[*a]);
                    if let Some(a) = lang.into_iter().find(|a| a.name == "xml:lang") {
                        break a.value.to_lowercase();
                    }
                    if i == 0 {
                        break String::new();
                    }
                    i = n.parent;
                };
                Value::Bool(
                    found == want
                        || found
                            .strip_prefix(&want)
                            .is_some_and(|r| r.starts_with('-')),
                )
            }
            "count" => match &v[0] {
                Value::Set(s) => Value::Number(s.len() as f64),
                _ => return Err(Bad),
            },
            "sum" => match &v[0] {
                Value::Set(s) => {
                    Value::Number(s.iter().map(|n| to_number(&self.doc.string(*n))).sum())
                }
                _ => return Err(Bad),
            },
            "floor" => Value::Number(number(0).floor()),
            "ceiling" => Value::Number(number(0).ceil()),
            "round" => Value::Number(round(number(0))),
            "number" => Value::Number(number(0)),
            "string" => Value::Text(text(0)),
            "name" | "local-name" => {
                let n = node()?.map_or("", |i| &*self.doc.nodes[i].name);
                Value::Text(match n.split_once(':') {
                    Some((_, l)) if name == "local-name" => l.to_owned(),
                    _ => n.to_owned(),
                })
            }
            // 名前空間の名前は持っていない
            "namespace-uri" => return Err(Bad),
            "string-length" => Value::Number(text(0).chars().count() as f64),
            "normalize-space" => Value::Text(
                text(0)
                    .split(is_space)
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            "starts-with" => Value::Bool(text(0).starts_with(&text(1))),
            "contains" => Value::Bool(text(0).contains(&text(1))),
            "substring-before" => Value::Text(
                text(0)
                    .split_once(&text(1))
                    .map_or_else(String::new, |x| x.0.to_owned()),
            ),
            "substring-after" => Value::Text(
                text(0)
                    .split_once(&text(1))
                    .map_or_else(String::new, |x| x.1.to_owned()),
            ),
            "substring" => {
                let from = round(number(1));
                let to = if count > 2 {
                    from + round(number(2))
                } else {
                    f64::INFINITY
                };
                Value::Text(
                    text(0)
                        .chars()
                        .enumerate()
                        .filter(|(i, _)| {
                            let p = (i + 1) as f64;
                            p >= from && p < to
                        })
                        .map(|x| x.1)
                        .collect(),
                )
            }
            "translate" => {
                let (from, to): (Vec<char>, Vec<char>) =
                    (text(1).chars().collect(), text(2).chars().collect());
                Value::Text(
                    text(0)
                        .chars()
                        .filter_map(|c| match from.iter().position(|f| *f == c) {
                            Some(i) => to.get(i).copied(),
                            None => Some(c),
                        })
                        .collect(),
                )
            }
            _ => {
                let t: String = (0..count).map(text).collect();
                self.spend(t.len())?;
                Value::Text(t)
            }
        })
    }
}

fn select(xml: &str, path: &str) -> P<(Doc, Vec<usize>)> {
    let mut p = Parser {
        t: tokens(path)?,
        i: 0,
        depth: 0,
        height: 0,
    };
    let e = p.expr(0)?;
    if p.i < p.t.len() {
        return Err(Bad);
    }
    let doc = Doc::parse(xml)?;
    let mut run = Runner {
        doc: &doc,
        steps: 0,
    };
    let at = Place {
        node: 0,
        position: 1,
        size: 1,
    };
    match run.eval(&e, at)? {
        Value::Set(s) if !s.is_empty() => Ok((doc, s)),
        _ => Err(Bad),
    }
}

/// `FILTERXML(xml, xpath)`: 合った節の値を縦に並べる。
pub(super) fn filterxml(v: &[Val], cx: &Context<'_>) -> R {
    let (doc, set) = select(&s(v, 0)?, &s(v, 1)?).map_err(|_| Error::Value)?;
    let out: Vec<Val> = set.iter().map(|n| doc.value(*n, cx)).collect();
    if let [one] = &out[..] {
        return Ok(one.clone());
    }
    Ok(array(out.len(), 1, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_input_is_an_error() {
        for x in [
            "",
            "<",
            "<a",
            "<a b>",
            "<a b=>",
            "<a b='1>",
            "<a></b>",
            "<a/><b/>",
            "<a>&x;</a>",
            "<a>&#x110000;</a>",
            "<a>&#0;</a>",
            "<a><!--</a>",
            "<x:a/>",
            "<a>あ",
            "<!DOCTYPE a [<!ENTITY x SYSTEM 'file:///c:/x'>]><a>&x;</a>",
        ] {
            assert!(select(x, "//*").is_err(), "{x}");
        }
        for p in [
            "", "/", "//", "a[", "a]", "a[]", "@", "1 +", "a::b", "'x", "f()", "..[1]", "$x", "あ:",
        ] {
            let r = select("<a>1</a>", p);
            assert!(r.is_err() || p == "/", "{p}");
        }
        assert!(select(&"<a>".repeat(10_000), "//a").is_err());
        assert!(select("<a>1</a>", &"(".repeat(30_000)).is_err());
        assert!(select("<a>1</a>", &"-".repeat(30_000)).is_err());
        assert!(select("<a>1</a>", &"a[".repeat(30_000)).is_err());
        assert!(select("<a>1</a>", &format!("1{}", "+1".repeat(30_000))).is_err());
        // 長い連結を、かっこで重ねたもの
        let tall = |n: usize, m: usize| {
            let chain = format!("{})", "+1".repeat(m));
            format!("//a[{}1{}>0]", "(".repeat(n), chain.repeat(n))
        };
        assert!(select("<a>1</a>", &tall(100, 200)).is_err());
        assert!(select("<a>1</a>", &tall(100, 1)).is_ok());
        assert!(select("<a>1</a>", &tall(1, 240)).is_ok());
        let deep = format!("<a>{}</a>", "<b/>".repeat(5_000));
        assert!(select(&deep, "//*[//*[//*[//*]]]").is_err());
    }

    #[test]
    fn operators_bind_like_xpath() {
        let doc = "<a><b>2</b><c>3</c></a>";
        for p in [
            "1+2*3=7",
            "(1+2)*3=9",
            "10-3-2=5",
            "-1+2=1",
            "2*-3=-6",
            "--2=2",
            "-b|c=-2",
            "1=1 or 1=1 and 1=2",
            "1<2=true()",
            "7 mod 4 div 2=1.5",
        ] {
            assert!(select(doc, &format!("/a[{p}]")).is_ok(), "{p}");
            assert!(select(doc, &format!("/a[not({p})]")).is_err(), "{p}");
        }
        assert!(select(doc, "/a[b|-c]").is_err());
    }
}

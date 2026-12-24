//! 正規表現（`REGEXTEST`・`REGEXEXTRACT`・`REGEXREPLACE`）。
//!
//! Excel と同じく PCRE2 の書き方（後方参照・先読み・後読み・名前付きの組・所有的な量指定子・再帰など）を
//! 使えるように、命令の列に直して後戻りしながら調べる。後戻りは自前のスタックで持ち、手数に上限を付ける
//! （長い文字列でもスタックあふれや終わらない計算を起こさない）。

use std::cell::RefCell;
use std::rc::Rc;

use super::{array, n_or, s};
use crate::eval::Context;
use crate::{Error, Val};

type R = Result<Val, Error>;

/// 命令の数・入れ子の深さ・1 回の計算の手数の上限。
const MAX_CODE: usize = 60_000;
const MAX_DEPTH: u32 = 200;
const MAX_STEPS: u64 = 10_000_000;
/// 後読みの長さの上限（PCRE2 と同じ）。
const MAX_BEHIND: usize = 255;

/// 正規表現の誤り、または手数の超過（`#VALUE!`）。
#[derive(Debug)]
struct Bad;

type P<T> = Result<T, Bad>;

// ---- 文字の種類 ------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Class {
    Digit,
    Word,
    Space,
    Horizontal,
    Vertical,
    Newline,
    Any,
    Letter,
    Upper,
    Lower,
    OtherLetter,
    Number,
    Punct,
    Symbol,
    Separator,
    Control,
    Mark,
    Alnum,
    Graph,
    Print,
    Hex,
    Ascii,
    /// `[:punct:]`（ASCII の記号も含む）
    PosixPunct,
    Script(&'static [(u32, u32)]),
}

const HAN: &[(u32, u32)] = &[
    (0x2E80, 0x2FD5),
    (0x3005, 0x3005),
    (0x3007, 0x3007),
    (0x3021, 0x3029),
    (0x3038, 0x303B),
    (0x3400, 0x4DBF),
    (0x4E00, 0x9FFF),
    (0xF900, 0xFAD9),
    (0x20000, 0x3FFFF),
];
const HIRAGANA: &[(u32, u32)] = &[
    (0x3041, 0x3096),
    (0x309D, 0x309F),
    (0x1B001, 0x1B11F),
    (0x1F200, 0x1F200),
];
const KATAKANA: &[(u32, u32)] = &[
    (0x30A1, 0x30FA),
    (0x30FD, 0x30FF),
    (0x31F0, 0x31FF),
    (0x32D0, 0x32FE),
    (0x3300, 0x3357),
    (0xFF66, 0xFF6F),
    (0xFF71, 0xFF9D),
];
const LATIN: &[(u32, u32)] = &[
    (0x41, 0x5A),
    (0x61, 0x7A),
    (0xAA, 0xAA),
    (0xBA, 0xBA),
    (0xC0, 0xD6),
    (0xD8, 0xF6),
    (0xF8, 0x2B8),
    (0x1E00, 0x1EFF),
    (0x2C60, 0x2C7F),
    (0xA722, 0xA787),
    (0xFB00, 0xFB06),
    (0xFF21, 0xFF3A),
    (0xFF41, 0xFF5A),
];
const GREEK: &[(u32, u32)] = &[(0x370, 0x3E1), (0x3F0, 0x3FF), (0x1F00, 0x1FFE)];
const CYRILLIC: &[(u32, u32)] = &[(0x400, 0x52F), (0x1C80, 0x1C88), (0x2DE0, 0x2DFF)];
const HANGUL: &[(u32, u32)] = &[(0x1100, 0x11FF), (0x3131, 0x318E), (0xAC00, 0xD7A3)];
const ARABIC: &[(u32, u32)] = &[(0x600, 0x6FF), (0x750, 0x77F), (0xFB50, 0xFDFF)];
const HEBREW: &[(u32, u32)] = &[(0x591, 0x5F4), (0xFB1D, 0xFB4F)];
const THAI: &[(u32, u32)] = &[(0xE01, 0xE3A), (0xE40, 0xE5B)];
/// 10 進の数字の並び（それぞれ 0〜9 の 10 字）。
const DIGITS: &[u32] = &[
    0x30, 0x660, 0x6F0, 0x7C0, 0x966, 0x9E6, 0xA66, 0xAE6, 0xB66, 0xBE6, 0xC66, 0xCE6, 0xD66,
    0xDE6, 0xE50, 0xED0, 0xF20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90,
    0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10,
];
/// 前の字に付く記号（濁点・異体字の選択など）。
const MARKS: &[(u32, u32)] = &[
    (0x300, 0x36F),
    (0x483, 0x489),
    (0x591, 0x5BD),
    (0x610, 0x61A),
    (0x64B, 0x65F),
    (0x900, 0x903),
    (0x93A, 0x93C),
    (0x93E, 0x94F),
    (0xE31, 0xE31),
    (0xE34, 0xE3A),
    (0xE47, 0xE4E),
    (0x1AB0, 0x1AFF),
    (0x1DC0, 0x1DFF),
    (0x20D0, 0x20F0),
    (0x302A, 0x302F),
    (0x3099, 0x309A),
    (0xFE00, 0xFE0F),
    (0xFE20, 0xFE2F),
    (0xE0100, 0xE01EF),
];
/// 記号のうち、句読点（P）に入るもの。
const PUNCT: &[(u32, u32)] = &[
    (0xA1, 0xA1),
    (0xA7, 0xA7),
    (0xAB, 0xAB),
    (0xB6, 0xB7),
    (0xBB, 0xBB),
    (0xBF, 0xBF),
    (0x2010, 0x2027),
    (0x2030, 0x2043),
    (0x2045, 0x2051),
    (0x2053, 0x205E),
    (0x3001, 0x3003),
    (0x3008, 0x3011),
    (0x3014, 0x301F),
    (0x3030, 0x3030),
    (0x303D, 0x303D),
    (0x30A0, 0x30A0),
    (0x30FB, 0x30FB),
    (0xFE30, 0xFE52),
    (0xFF01, 0xFF03),
    (0xFF05, 0xFF0A),
    (0xFF0C, 0xFF0F),
    (0xFF1A, 0xFF1B),
    (0xFF1F, 0xFF20),
    (0xFF3B, 0xFF3D),
    (0xFF3F, 0xFF3F),
    (0xFF5B, 0xFF5B),
    (0xFF5D, 0xFF5D),
    (0xFF5F, 0xFF65),
];

fn within(c: char, table: &[(u32, u32)]) -> bool {
    table.iter().any(|(a, b)| (*a..=*b).contains(&u32::from(c)))
}

impl Class {
    fn has(self, c: char) -> bool {
        match self {
            Class::Any => true,
            Class::Digit => DIGITS.iter().any(|d| (*d..d + 10).contains(&u32::from(c))),
            Class::Word => c == '_' || c.is_alphanumeric() || within(c, MARKS),
            Class::Space => c.is_whitespace(),
            Class::Horizontal => c.is_whitespace() && !Class::Vertical.has(c) || c == '\u{180E}',
            Class::Vertical => matches!(
                c,
                '\n' | '\u{B}' | '\u{C}' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}'
            ),
            Class::Newline => c == '\n',
            Class::Letter => c.is_alphabetic(),
            Class::Upper => c.is_uppercase(),
            Class::Lower => c.is_lowercase(),
            Class::OtherLetter => c.is_alphabetic() && !c.is_uppercase() && !c.is_lowercase(),
            Class::Number => c.is_numeric(),
            Class::Punct => {
                c.is_ascii_punctuation() && !"$+<=>^`|~".contains(c) || within(c, PUNCT)
            }
            Class::Symbol => {
                !c.is_alphanumeric()
                    && !c.is_whitespace()
                    && !c.is_control()
                    && !Class::Punct.has(c)
                    && !within(c, MARKS)
            }
            Class::Separator => c.is_whitespace() && !c.is_control(),
            Class::Control => c.is_control(),
            Class::Mark => within(c, MARKS),
            Class::Alnum => c.is_alphanumeric(),
            Class::Graph => !c.is_whitespace() && !c.is_control(),
            Class::Print => !c.is_control() && !Class::Vertical.has(c),
            Class::Hex => c.is_ascii_hexdigit(),
            Class::Ascii => c.is_ascii(),
            Class::PosixPunct => c.is_ascii_punctuation() || Class::Punct.has(c),
            Class::Script(t) => within(c, t),
        }
    }

    /// `\p{…}` の名前。
    fn property(name: &str) -> Option<Class> {
        let key: String = name
            .chars()
            .filter(|c| !matches!(c, ' ' | '_' | '-'))
            .collect::<String>()
            .to_lowercase();
        let key = key
            .strip_prefix("script=")
            .or(key.strip_prefix("sc:"))
            .or(key.strip_prefix("script:"))
            .unwrap_or(&key);
        Some(match key {
            "any" => Class::Any,
            "l" => Class::Letter,
            "lu" | "lt" => Class::Upper,
            "ll" => Class::Lower,
            "lo" | "lm" => Class::OtherLetter,
            "n" | "no" | "nl" => Class::Number,
            "nd" => Class::Digit,
            "p" | "pc" | "pd" | "ps" | "pe" | "pi" | "pf" | "po" => Class::Punct,
            "s" | "sm" | "sc" | "sk" | "so" => Class::Symbol,
            "z" | "zs" | "zl" | "zp" => Class::Separator,
            "c" | "cc" | "cf" => Class::Control,
            "m" | "mn" | "mc" | "me" => Class::Mark,
            "xan" => Class::Alnum,
            "xwd" => Class::Word,
            "xsp" | "xps" => Class::Space,
            "han" | "hani" => Class::Script(HAN),
            "hiragana" | "hira" => Class::Script(HIRAGANA),
            "katakana" | "kana" => Class::Script(KATAKANA),
            "latin" | "latn" => Class::Script(LATIN),
            "greek" | "grek" => Class::Script(GREEK),
            "cyrillic" | "cyrl" => Class::Script(CYRILLIC),
            "hangul" | "hang" => Class::Script(HANGUL),
            "arabic" | "arab" => Class::Script(ARABIC),
            "hebrew" | "hebr" => Class::Script(HEBREW),
            "thai" => Class::Script(THAI),
            _ => return None,
        })
    }

    /// `[:…:]` の名前。
    fn posix(name: &str) -> Option<Class> {
        Some(match name {
            "alpha" => Class::Letter,
            "alnum" => Class::Alnum,
            "digit" => Class::Digit,
            "lower" => Class::Lower,
            "upper" => Class::Upper,
            "space" => Class::Space,
            "blank" => Class::Horizontal,
            "punct" => Class::PosixPunct,
            "word" => Class::Word,
            "cntrl" => Class::Control,
            "graph" => Class::Graph,
            "print" => Class::Print,
            "xdigit" => Class::Hex,
            "ascii" => Class::Ascii,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
enum Item {
    Range(char, char),
    Class(Class, bool),
}

/// 1 字に合う集まり。
#[derive(Clone, Debug)]
struct Set {
    items: Vec<Item>,
    negated: bool,
    fold: bool,
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn upper(c: char) -> char {
    c.to_uppercase().next().unwrap_or(c)
}

fn same(a: char, b: char, fold: bool) -> bool {
    a == b || fold && (lower(a) == lower(b) || upper(a) == upper(b))
}

impl Set {
    fn has(&self, c: char) -> bool {
        let one = |c: char| {
            self.items.iter().any(|i| match i {
                Item::Range(a, b) => (*a..=*b).contains(&c),
                Item::Class(k, neg) => k.has(c) != *neg,
            })
        };
        (one(c) || self.fold && (one(lower(c)) || one(upper(c)))) != self.negated
    }
}

// ---- 構文 ------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    /// 文字列の始め（`\A`）
    Start,
    /// 行の始め
    LineStart,
    /// 文字列の終わり（`\z`）
    End,
    /// 文字列の終わり、または最後の改行の前（`$`・`\Z`）
    EndOrNewline,
    /// 行の終わり
    LineEnd,
    /// 調べ始めた位置（`\G`）
    From,
    Word,
    NotWord,
}

#[derive(Clone, Debug)]
enum Node {
    Empty,
    Char(char, bool),
    Set(Set),
    At(At),
    /// `\R`
    Break,
    /// `\X`
    Cluster,
    /// `\K`
    Keep,
    Cat(Vec<Node>),
    Alt(Vec<Node>),
    Group(usize, Box<Node>),
    Repeat {
        node: Box<Node>,
        min: usize,
        max: Option<usize>,
        greedy: bool,
        atomic: bool,
    },
    Atomic(Box<Node>),
    Look {
        node: Box<Node>,
        behind: bool,
        negated: bool,
    },
    Back(Target, bool),
    Call(Target),
    If(Box<Cond>, Box<Node>, Box<Node>),
}

#[derive(Clone, Debug)]
enum Cond {
    Group(Target),
    Look(Node),
}

/// 組の指し方。
#[derive(Clone, Debug)]
enum Target {
    Number(usize),
    Name(String),
}

#[derive(Clone, Copy)]
struct Flags {
    fold: bool,
    lines: bool,
    dot_all: bool,
    spaced: bool,
    lazy: bool,
    no_capture: bool,
}

struct Parser {
    p: Vec<char>,
    i: usize,
    flags: Flags,
    groups: usize,
    names: Vec<(String, usize)>,
    depth: u32,
    /// `\Q` の中
    quoted: bool,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.p.get(self.i).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        let ok = self.peek() == Some(c);
        self.i += usize::from(ok);
        ok
    }

    fn eat_str(&mut self, t: &str) -> bool {
        let n = t.chars().count();
        let ok = self.p[self.i..].iter().take(n).copied().eq(t.chars());
        if ok {
            self.i += n;
        }
        ok
    }

    fn next(&mut self) -> P<char> {
        let c = self.peek().ok_or(Bad)?;
        self.i += 1;
        Ok(c)
    }

    /// `end` までの文字列。
    fn until(&mut self, end: char) -> P<String> {
        let from = self.i;
        while self.next()? != end {}
        Ok(self.p[from..self.i - 1].iter().collect())
    }

    fn number(&mut self) -> Option<usize> {
        let from = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        let t: String = self.p[from..self.i].iter().collect();
        t.parse().ok()
    }

    /// `|` で区切った並び（`)` か終わりまで）。`reset` は組の番号を枝ごとに戻す（`(?|…)`）。
    fn alternatives(&mut self, reset: bool) -> P<Node> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Bad);
        }
        let first = self.groups;
        let mut most = first;
        let mut out = vec![self.sequence()?];
        while self.eat('|') {
            if reset {
                most = most.max(self.groups);
                self.groups = first;
            }
            out.push(self.sequence()?);
        }
        self.groups = self.groups.max(most);
        self.depth -= 1;
        Ok(if out.len() == 1 {
            out.remove(0)
        } else {
            Node::Alt(out)
        })
    }

    /// `x` の指定での空白・注釈を飛ばす。
    fn skip_space(&mut self) {
        while self.flags.spaced {
            match self.peek() {
                Some(c) if c.is_whitespace() => self.i += 1,
                Some('#') => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.i += 1;
                    }
                }
                _ => return,
            }
        }
    }

    fn sequence(&mut self) -> P<Node> {
        let mut out: Vec<Node> = Vec::new();
        loop {
            if self.quoted {
                if self.eat_str("\\E") {
                    self.quoted = false;
                    continue;
                }
                let Some(c) = self.peek() else { break };
                self.i += 1;
                out.push(Node::Char(c, self.flags.fold));
            } else {
                self.skip_space();
                match self.peek() {
                    None | Some('|' | ')') => break,
                    _ => {}
                }
                let Some(node) = self.atom()? else { continue };
                out.push(node);
            }
            self.skip_space();
            if self.quoted && !self.p[self.i..].starts_with(&['\\', 'E']) {
                continue;
            }
            if self.quoted {
                self.i += 2;
                self.quoted = false;
            }
            if let Some((min, max)) = self.quantifier()? {
                let node = out.pop().ok_or(Bad)?;
                if matches!(node, Node::At(_) | Node::Keep) {
                    return Err(Bad);
                }
                let (mut greedy, mut atomic) = (!self.flags.lazy, false);
                if self.eat('?') {
                    greedy = !greedy;
                } else if self.eat('+') {
                    atomic = true;
                }
                out.push(Node::Repeat {
                    node: Box::new(node),
                    min,
                    max,
                    greedy,
                    atomic,
                });
                self.skip_space();
                if matches!(self.peek(), Some('*' | '+' | '?')) {
                    return Err(Bad);
                }
            }
        }
        Ok(match out.len() {
            0 => Node::Empty,
            1 => out.remove(0),
            _ => Node::Cat(out),
        })
    }

    fn quantifier(&mut self) -> P<Option<(usize, Option<usize>)>> {
        Ok(Some(match self.peek() {
            Some('*') => {
                self.i += 1;
                (0, None)
            }
            Some('+') => {
                self.i += 1;
                (1, None)
            }
            Some('?') => {
                self.i += 1;
                (0, Some(1))
            }
            Some('{') => {
                let from = self.i;
                let found = self.braces();
                let Some((min, max)) = found else {
                    self.i = from;
                    return Ok(None);
                };
                if min > 65_535 || max.is_some_and(|m| m > 65_535 || m < min) {
                    return Err(Bad);
                }
                (min, max)
            }
            _ => return Ok(None),
        }))
    }

    /// `{2}`・`{2,}`・`{,3}`・`{2,3}`（それ以外の `{` はそのままの文字）。
    fn braces(&mut self) -> Option<(usize, Option<usize>)> {
        let space = |p: &mut Parser| while p.eat(' ') {};
        self.i += 1;
        space(self);
        let min = self.number();
        space(self);
        if self.eat('}') {
            return min.map(|m| (m, Some(m)));
        }
        if !self.eat(',') {
            return None;
        }
        space(self);
        let max = self.number();
        space(self);
        if !self.eat('}') || min.is_none() && max.is_none() {
            return None;
        }
        Some((min.unwrap_or(0), max))
    }

    fn set(&self, class: Class, negated: bool) -> Node {
        Node::Set(Set {
            items: vec![Item::Class(class, negated)],
            negated: false,
            fold: false,
        })
    }

    /// 1 つの要素（`(?i)` のような指定だけなら `None`）。
    fn atom(&mut self) -> P<Option<Node>> {
        let c = self.next()?;
        Ok(Some(match c {
            '.' => {
                if self.flags.dot_all {
                    self.set(Class::Any, false)
                } else {
                    self.set(Class::Newline, true)
                }
            }
            '^' => Node::At(if self.flags.lines {
                At::LineStart
            } else {
                At::Start
            }),
            '$' => Node::At(if self.flags.lines {
                At::LineEnd
            } else {
                At::EndOrNewline
            }),
            '[' => self.bracket()?,
            '(' => return self.group(),
            '*' | '+' | '?' => return Err(Bad),
            '\\' => return self.escape(),
            c => Node::Char(c, self.flags.fold),
        }))
    }

    /// `\` の後の、1 字を表す書き方。
    fn escaped_char(&mut self, c: char, in_set: bool) -> P<Option<char>> {
        Ok(Some(match c {
            'a' => '\u{7}',
            'e' => '\u{1B}',
            'f' => '\u{C}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'b' if in_set => '\u{8}',
            'c' => {
                let c = self.next()?;
                if !c.is_ascii() || c.is_ascii_control() {
                    return Err(Bad);
                }
                char::from(c.to_ascii_uppercase() as u8 ^ 0x40)
            }
            'x' => {
                let code = if self.eat('{') {
                    u32::from_str_radix(self.until('}')?.trim(), 16).map_err(|_| Bad)?
                } else {
                    let mut v = 0;
                    for _ in 0..2 {
                        let Some(d) = self.peek().and_then(|c| c.to_digit(16)) else {
                            break;
                        };
                        self.i += 1;
                        v = v * 16 + d;
                    }
                    v
                };
                char::from_u32(code).ok_or(Bad)?
            }
            'o' => {
                if !self.eat('{') {
                    return Err(Bad);
                }
                let v = u32::from_str_radix(self.until('}')?.trim(), 8).map_err(|_| Bad)?;
                char::from_u32(v).ok_or(Bad)?
            }
            '0'..='7' if in_set || c == '0' => {
                let mut v = c as u32 - 48;
                for _ in 0..2 {
                    let Some(d) = self.peek().and_then(|c| c.to_digit(8)) else {
                        break;
                    };
                    self.i += 1;
                    v = v * 8 + d;
                }
                char::from_u32(v).ok_or(Bad)?
            }
            c if !c.is_ascii_alphanumeric() => c,
            _ => return Ok(None),
        }))
    }

    /// `\d` など、文字の種類。
    fn escaped_class(&mut self, c: char) -> P<Option<Item>> {
        let class = match c.to_ascii_lowercase() {
            'd' => Class::Digit,
            'w' => Class::Word,
            's' => Class::Space,
            'h' => Class::Horizontal,
            'v' => Class::Vertical,
            'p' => {
                let mut name = match self.next()? {
                    '{' => self.until('}')?,
                    c => c.to_string(),
                };
                let mut negated = c == 'P';
                if let Some(rest) = name.trim().strip_prefix('^') {
                    negated = !negated;
                    name = rest.to_owned();
                }
                // 大文字・小文字の両方（`\p{L&}`）
                if name.trim() == "L&" {
                    return Ok(Some(Item::Class(Class::Letter, negated)));
                }
                return Ok(Some(Item::Class(
                    Class::property(&name).ok_or(Bad)?,
                    negated,
                )));
            }
            _ => return Ok(None),
        };
        Ok(Some(Item::Class(class, c.is_ascii_uppercase())))
    }

    fn escape(&mut self) -> P<Option<Node>> {
        let c = self.next()?;
        if let Some(i) = self.escaped_class(c)? {
            return Ok(Some(Node::Set(Set {
                items: vec![i],
                negated: false,
                fold: false,
            })));
        }
        Ok(Some(match c {
            'A' => Node::At(At::Start),
            'z' => Node::At(At::End),
            'Z' => Node::At(At::EndOrNewline),
            'G' => Node::At(At::From),
            'b' => Node::At(At::Word),
            'B' => Node::At(At::NotWord),
            'K' => Node::Keep,
            'N' => self.set(Class::Newline, true),
            'R' => Node::Break,
            'X' => Node::Cluster,
            'E' => return Ok(None),
            'Q' => {
                self.quoted = true;
                return Ok(None);
            }
            'k' => {
                let end = match self.next()? {
                    '<' => '>',
                    '\'' => '\'',
                    '{' => '}',
                    _ => return Err(Bad),
                };
                Node::Back(Target::Name(self.until(end)?), self.flags.fold)
            }
            'g' => {
                if self.eat('<') {
                    return self.call('>').map(Some);
                }
                if self.eat('\'') {
                    return self.call('\'').map(Some);
                }
                let t = if self.eat('{') {
                    self.until('}')?
                } else {
                    let minus = self.eat('-');
                    let n = self.number().ok_or(Bad)?;
                    format!("{}{n}", if minus { "-" } else { "" })
                };
                Node::Back(self.target(&t)?, self.flags.fold)
            }
            '1'..='9' => {
                self.i -= 1;
                let n = self.number().ok_or(Bad)?;
                Node::Back(Target::Number(n), self.flags.fold)
            }
            c => match self.escaped_char(c, false)? {
                Some(c) => Node::Char(c, self.flags.fold),
                None => return Err(Bad),
            },
        }))
    }

    /// 番号（`-1`・`+1` は今の位置から）か名前。
    fn target(&self, t: &str) -> P<Target> {
        let relative = |n: &str| n.parse::<usize>().map_err(|_| Bad);
        if let Some(n) = t.strip_prefix('-') {
            let n = relative(n)?;
            if n == 0 || n > self.groups {
                return Err(Bad);
            }
            return Ok(Target::Number(self.groups + 1 - n));
        }
        if let Some(n) = t.strip_prefix('+') {
            return Ok(Target::Number(self.groups + relative(n)?));
        }
        if t.starts_with(|c: char| c.is_ascii_digit()) {
            return Ok(Target::Number(relative(t)?));
        }
        if t.is_empty() {
            return Err(Bad);
        }
        Ok(Target::Name(t.to_owned()))
    }

    fn call(&mut self, end: char) -> P<Node> {
        let t = self.until(end)?;
        Ok(Node::Call(self.target(&t)?))
    }

    fn bracket(&mut self) -> P<Node> {
        let negated = self.eat('^');
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let c = self.next()?;
            if c == ']' && !first {
                break;
            }
            first = false;
            let lo = match c {
                '[' if matches!(self.peek(), Some(':' | '.' | '=')) => {
                    // `[:alpha:]`（終わりの `:]` がなければ、そのままの文字）
                    let mark = self.next()?;
                    let rest: String = self.p[self.i..].iter().collect();
                    match rest.split_once(&format!("{mark}]")) {
                        Some((name, _)) if !name.contains(']') => {
                            if mark != ':' {
                                return Err(Bad);
                            }
                            self.i += name.chars().count() + 2;
                            let (name, neg) = match name.strip_prefix('^') {
                                Some(n) => (n, true),
                                None => (name, false),
                            };
                            items.push(Item::Class(Class::posix(name).ok_or(Bad)?, neg));
                            continue;
                        }
                        _ => {
                            self.i -= 1;
                            '['
                        }
                    }
                }
                '\\' => {
                    let e = self.next()?;
                    if e == 'E' {
                        continue;
                    }
                    if e == 'Q' {
                        while !self.eat_str("\\E") {
                            let c = self.next()?;
                            items.push(Item::Range(c, c));
                        }
                        continue;
                    }
                    if let Some(i) = self.escaped_class(e)? {
                        items.push(i);
                        continue;
                    }
                    self.escaped_char(e, true)?.ok_or(Bad)?
                }
                c => c,
            };
            if self.peek() == Some('-') && self.p.get(self.i + 1).is_some_and(|c| *c != ']') {
                let back = self.i;
                self.i += 1;
                let hi = match self.next()? {
                    '\\' => {
                        let e = self.next()?;
                        if self.escaped_class(e)?.is_some() {
                            // `a-\d` の `-` はそのままの文字
                            self.i = back;
                            None
                        } else {
                            Some(self.escaped_char(e, true)?.ok_or(Bad)?)
                        }
                    }
                    c => Some(c),
                };
                if let Some(hi) = hi {
                    if hi < lo {
                        return Err(Bad);
                    }
                    items.push(Item::Range(lo, hi));
                    continue;
                }
                items.push(Item::Range(lo, lo));
                items.push(Item::Range('-', '-'));
                self.i += 1;
                continue;
            }
            items.push(Item::Range(lo, lo));
        }
        Ok(Node::Set(Set {
            items,
            negated,
            fold: self.flags.fold,
        }))
    }

    /// 組の中身と閉じかっこ（中での指定は外に残さない）。
    fn body(&mut self, reset: bool) -> P<Node> {
        let flags = self.flags;
        let n = self.alternatives(reset)?;
        self.flags = flags;
        if self.eat(')') { Ok(n) } else { Err(Bad) }
    }

    fn capture(&mut self, name: Option<String>) -> P<Node> {
        self.groups += 1;
        let at = self.groups;
        if let Some(n) = name {
            let ok = n.starts_with(|c: char| c == '_' || c.is_alphabetic())
                && n.chars().all(|c| c == '_' || c.is_alphanumeric())
                && n.chars().count() <= 128
                && !self.names.iter().any(|(m, i)| *m == n && *i != at);
            if !ok {
                return Err(Bad);
            }
            self.names.push((n, at));
        }
        Ok(Node::Group(at, Box::new(self.body(false)?)))
    }

    fn look(&mut self, behind: bool, negated: bool) -> P<Node> {
        Ok(Node::Look {
            node: Box::new(self.body(false)?),
            behind,
            negated,
        })
    }

    fn group(&mut self) -> P<Option<Node>> {
        if self.eat_str("*") {
            return Err(Bad);
        }
        if !self.eat('?') {
            return Ok(Some(if self.flags.no_capture {
                self.body(false)?
            } else {
                self.capture(None)?
            }));
        }
        let c = self.next()?;
        Ok(Some(match c {
            ':' => self.body(false)?,
            '|' => self.body(true)?,
            '>' => Node::Atomic(Box::new(self.body(false)?)),
            '=' => self.look(false, false)?,
            '!' => self.look(false, true)?,
            '#' => {
                self.until(')')?;
                return Ok(None);
            }
            '<' if self.eat('=') => self.look(true, false)?,
            '<' if self.eat('!') => self.look(true, true)?,
            '<' => {
                let n = self.until('>')?;
                self.capture(Some(n))?
            }
            '\'' => {
                let n = self.until('\'')?;
                self.capture(Some(n))?
            }
            'P' => match self.next()? {
                '<' => {
                    let n = self.until('>')?;
                    self.capture(Some(n))?
                }
                '=' => Node::Back(Target::Name(self.until(')')?), self.flags.fold),
                '>' => Node::Call(Target::Name(self.until(')')?)),
                _ => return Err(Bad),
            },
            '&' => Node::Call(Target::Name(self.until(')')?)),
            'R' if self.eat(')') => Node::Call(Target::Number(0)),
            '0'..='9' | '+' => {
                self.i -= 1;
                self.call(')')?
            }
            '-' if self.peek().is_some_and(|c| c.is_ascii_digit()) => {
                self.i -= 1;
                self.call(')')?
            }
            '(' => self.condition()?,
            _ => {
                self.i -= 1;
                return self.options();
            }
        }))
    }

    /// `(?(1)…|…)`・`(?(<名前>)…|…)`・`(?(?=…)…|…)`。
    fn condition(&mut self) -> P<Node> {
        let cond = if self.eat('?') {
            let (behind, negated) = match self.next()? {
                '=' => (false, false),
                '!' => (false, true),
                '<' => match self.next()? {
                    '=' => (true, false),
                    '!' => (true, true),
                    _ => return Err(Bad),
                },
                _ => return Err(Bad),
            };
            Cond::Look(self.look(behind, negated)?)
        } else {
            let t = self.until(')')?;
            let name = t
                .strip_prefix('<')
                .and_then(|t| t.strip_suffix('>'))
                .or(t.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))
                .unwrap_or(&t);
            Cond::Group(self.target(name)?)
        };
        let (yes, no) = match self.body(false)? {
            Node::Alt(mut v) if v.len() == 2 => {
                let no = v.pop().ok_or(Bad)?;
                (v.pop().ok_or(Bad)?, no)
            }
            Node::Alt(_) => return Err(Bad),
            n => (n, Node::Empty),
        };
        Ok(Node::If(Box::new(cond), Box::new(yes), Box::new(no)))
    }

    /// `(?i)`・`(?s-m:…)`。
    fn options(&mut self) -> P<Option<Node>> {
        let before = self.flags;
        let mut on = true;
        if self.eat('^') {
            self.flags = Flags {
                lazy: before.lazy,
                ..PLAIN
            };
        }
        loop {
            match self.next()? {
                '-' if on => on = false,
                'i' => self.flags.fold = on,
                'm' => self.flags.lines = on,
                's' => self.flags.dot_all = on,
                'x' => self.flags.spaced = on,
                'n' => self.flags.no_capture = on,
                'U' => self.flags.lazy = on,
                ')' => return Ok(None),
                ':' => {
                    let n = self.body(false)?;
                    self.flags = before;
                    return Ok(Some(n));
                }
                _ => return Err(Bad),
            }
        }
    }
}

const PLAIN: Flags = Flags {
    fold: false,
    lines: false,
    dot_all: false,
    spaced: false,
    lazy: false,
    no_capture: false,
};

// ---- 命令の列 --------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Op {
    Char(char, bool),
    Set(usize),
    At(At),
    Break,
    Cluster,
    /// 前から順に試す
    Split(usize, usize),
    Jump(usize),
    /// 位置を覚える（組の始め・終わり、繰り返しの始め）
    Save(usize),
    /// 繰り返しの中身が空に合ったら、`.1` へ抜ける
    Progress(usize, usize),
    /// 組 `.0` の範囲を、`.1` に覚えた始めの位置から今の位置までにする（閉じるまでは前の範囲が使える）
    Close(usize, usize),
    /// 組の終わり（呼び出しから戻る）
    Return(usize),
    Call(usize),
    Back(usize, bool),
    /// 中身（次の命令から `end` まで）を別に調べる
    Look {
        end: usize,
        behind: Option<(usize, usize)>,
        negated: bool,
    },
    Atomic(usize),
    /// 組が合っていなければ `.1` へ
    IfGroup(usize, usize),
    Done,
}

struct Regex {
    code: Vec<Op>,
    sets: Vec<Set>,
    /// 組の始めの命令（0 は全体）
    entry: Vec<usize>,
    groups: usize,
    slots: usize,
    names: Vec<(String, usize)>,
}

struct Compiler {
    re: Regex,
    depth: u32,
}

/// 合う長さの範囲（決まらなければ `None`）。
fn width(n: &Node) -> Option<(usize, usize)> {
    Some(match n {
        Node::Empty | Node::At(_) | Node::Keep | Node::Look { .. } => (0, 0),
        Node::Char(..) | Node::Set(_) => (1, 1),
        Node::Break => (1, 2),
        Node::Cluster | Node::Back(..) | Node::Call(_) => return None,
        Node::Cat(v) => {
            let mut t = (0, 0);
            for n in v {
                let w = width(n)?;
                t = (t.0 + w.0, t.1 + w.1);
            }
            t
        }
        Node::Alt(v) => {
            let mut t = (usize::MAX, 0);
            for n in v {
                let w = width(n)?;
                t = (t.0.min(w.0), t.1.max(w.1));
            }
            t
        }
        Node::Group(_, n) | Node::Atomic(n) => width(n)?,
        Node::Repeat { node, min, max, .. } => {
            let w = width(node)?;
            (w.0.saturating_mul(*min), w.1.saturating_mul((*max)?))
        }
        Node::If(_, a, b) => {
            let (a, b) = (width(a)?, width(b)?);
            (a.0.min(b.0), a.1.max(b.1))
        }
    })
}

impl Compiler {
    fn push(&mut self, op: Op) -> P<usize> {
        if self.re.code.len() >= MAX_CODE {
            return Err(Bad);
        }
        self.re.code.push(op);
        Ok(self.re.code.len() - 1)
    }

    fn here(&self) -> usize {
        self.re.code.len()
    }

    fn resolve(&self, t: &Target) -> P<usize> {
        match t {
            Target::Number(n) if *n <= self.re.groups => Ok(*n),
            Target::Number(_) => Err(Bad),
            Target::Name(n) => self
                .re
                .names
                .iter()
                .find(|(m, _)| m == n)
                .map(|(_, i)| *i)
                .ok_or(Bad),
        }
    }

    fn node(&mut self, n: &Node) -> P<()> {
        self.depth += 1;
        if self.depth > 4 * MAX_DEPTH {
            return Err(Bad);
        }
        self.emit(n)?;
        self.depth -= 1;
        Ok(())
    }

    fn emit(&mut self, n: &Node) -> P<()> {
        match n {
            Node::Empty => {}
            Node::Char(c, f) => {
                self.push(Op::Char(*c, *f))?;
            }
            Node::Set(s) => {
                self.re.sets.push(s.clone());
                self.push(Op::Set(self.re.sets.len() - 1))?;
            }
            Node::At(a) => {
                self.push(Op::At(*a))?;
            }
            Node::Break => {
                self.push(Op::Break)?;
            }
            Node::Cluster => {
                self.push(Op::Cluster)?;
            }
            Node::Keep => {
                self.push(Op::Save(0))?;
            }
            Node::Cat(v) => v.iter().try_for_each(|n| self.node(n))?,
            Node::Alt(v) => {
                let mut ends = Vec::new();
                for (i, n) in v.iter().enumerate() {
                    if i + 1 == v.len() {
                        self.node(n)?;
                        break;
                    }
                    let split = self.push(Op::Split(0, 0))?;
                    self.node(n)?;
                    ends.push(self.push(Op::Jump(0))?);
                    self.re.code[split] = Op::Split(split + 1, self.here());
                }
                let end = self.here();
                for e in ends {
                    self.re.code[e] = Op::Jump(end);
                }
            }
            Node::Group(g, n) => {
                // 同じ組が繰り返しで複数回現れたら、呼び出しは最初のものへ
                let start = 2 * self.re.groups + 1 + g;
                let at = self.push(Op::Save(start))?;
                if self.re.entry[*g] == usize::MAX {
                    self.re.entry[*g] = at;
                }
                self.node(n)?;
                self.push(Op::Close(*g, start))?;
                self.push(Op::Return(*g))?;
            }
            Node::Atomic(n) => {
                let at = self.push(Op::Atomic(0))?;
                self.node(n)?;
                self.push(Op::Done)?;
                self.re.code[at] = Op::Atomic(self.here());
            }
            Node::Look {
                node,
                behind,
                negated,
            } => {
                let behind = if *behind {
                    let w = width(node).ok_or(Bad)?;
                    if w.1 > MAX_BEHIND {
                        return Err(Bad);
                    }
                    Some(w)
                } else {
                    None
                };
                let at = self.push(Op::Done)?;
                self.node(node)?;
                self.push(Op::Done)?;
                self.re.code[at] = Op::Look {
                    end: self.here(),
                    behind,
                    negated: *negated,
                };
            }
            Node::Back(t, f) => {
                let g = self.resolve(t)?;
                if g == 0 {
                    return Err(Bad);
                }
                self.push(Op::Back(g, *f))?;
            }
            Node::Call(t) => {
                let g = self.resolve(t)?;
                self.push(Op::Call(g))?;
            }
            Node::If(cond, yes, no) => {
                let at = match &**cond {
                    Cond::Group(t) => {
                        let g = self.resolve(t)?;
                        Some((self.push(Op::Done)?, g))
                    }
                    Cond::Look(n) => {
                        // 合えば yes、合わなければ no（後戻りで no に行かないように、逆の条件を付ける）
                        let split = self.push(Op::Split(0, 0))?;
                        self.node(n)?;
                        self.node(yes)?;
                        let end = self.push(Op::Jump(0))?;
                        self.re.code[split] = Op::Split(split + 1, self.here());
                        if let Node::Look {
                            node,
                            behind,
                            negated,
                        } = n
                        {
                            self.node(&Node::Look {
                                node: node.clone(),
                                behind: *behind,
                                negated: !negated,
                            })?;
                        }
                        self.node(no)?;
                        self.re.code[end] = Op::Jump(self.here());
                        None
                    }
                };
                if let Some((at, g)) = at {
                    self.node(yes)?;
                    let end = self.push(Op::Jump(0))?;
                    self.re.code[at] = Op::IfGroup(g, self.here());
                    self.node(no)?;
                    self.re.code[end] = Op::Jump(self.here());
                }
            }
            Node::Repeat {
                node,
                min,
                max,
                greedy,
                atomic,
            } => {
                let start = if *atomic {
                    Some(self.push(Op::Atomic(0))?)
                } else {
                    None
                };
                self.repeat(node, *min, *max, *greedy)?;
                if let Some(at) = start {
                    self.push(Op::Done)?;
                    self.re.code[at] = Op::Atomic(self.here());
                }
            }
        }
        Ok(())
    }

    fn repeat(&mut self, n: &Node, min: usize, max: Option<usize>, greedy: bool) -> P<()> {
        let split = |a: usize, b: usize| {
            if greedy {
                Op::Split(a, b)
            } else {
                Op::Split(b, a)
            }
        };
        for _ in 0..min {
            self.node(n)?;
            if width(n) == Some((0, 0)) {
                break;
            }
        }
        match max {
            Some(max) => {
                let mut exits = Vec::new();
                for _ in min..max {
                    exits.push(self.push(Op::Done)?);
                    self.node(n)?;
                }
                let end = self.here();
                for e in exits {
                    self.re.code[e] = split(e + 1, end);
                }
            }
            None => {
                let slot = self.re.slots;
                self.re.slots += 1;
                let top = self.push(Op::Done)?;
                self.push(Op::Save(slot))?;
                self.node(n)?;
                let check = self.push(Op::Done)?;
                self.push(Op::Jump(top))?;
                let end = self.here();
                self.re.code[top] = split(top + 1, end);
                self.re.code[check] = Op::Progress(slot, end);
            }
        }
        Ok(())
    }
}

/// 覚えていない位置。
const NONE: usize = usize::MAX;

/// 呼び出し（`(?1)`）の戻り先。
#[derive(Clone, Debug)]
struct Frame {
    group: usize,
    back: usize,
    slots: Rc<Vec<usize>>,
}

/// 後戻りするときにすること。
enum Undo {
    /// この命令・位置からやり直す
    Try(usize, usize),
    Slot(usize, usize),
    Slots(Rc<Vec<usize>>),
    Pop,
    Push(Frame),
}

struct Machine<'a> {
    re: &'a Regex,
    text: &'a [char],
    from: usize,
    steps: &'a mut u64,
    /// 始めの位置で空に合うのを認めない
    not_empty: bool,
    depth: u32,
}

impl Machine<'_> {
    fn at(&self, a: At, p: usize) -> bool {
        let t = self.text;
        let word = |i: Option<usize>| {
            i.and_then(|i| t.get(i))
                .is_some_and(|c| Class::Word.has(*c))
        };
        match a {
            At::Start => p == 0,
            At::LineStart => p == 0 || t[p - 1] == '\n' && p < t.len(),
            At::End => p == t.len(),
            At::EndOrNewline => p == t.len() || p + 1 == t.len() && t[p] == '\n',
            At::LineEnd => p == t.len() || t[p] == '\n',
            At::From => p == self.from,
            At::Word => word(p.checked_sub(1)) != word(Some(p)),
            At::NotWord => word(p.checked_sub(1)) == word(Some(p)),
        }
    }

    /// `pc`・`pos` から `Done` まで（`end` があれば、そこで終わるものだけ）。合えば終わりの位置。
    fn run(
        &mut self,
        pc: usize,
        pos: usize,
        slots: &mut Vec<usize>,
        end: Option<usize>,
    ) -> P<Option<usize>> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Bad);
        }
        let mut undo: Vec<Undo> = Vec::new();
        let mut frames: Vec<Frame> = Vec::new();
        let (mut pc, mut p) = (pc, pos);
        let text = self.text;
        let found = 'outer: loop {
            *self.steps += 1;
            if *self.steps > MAX_STEPS {
                return Err(Bad);
            }
            let ok = match &self.re.code[pc] {
                Op::Char(c, f) => match text.get(p) {
                    Some(t) if same(*t, *c, *f) => {
                        p += 1;
                        pc += 1;
                        true
                    }
                    _ => false,
                },
                Op::Set(i) => match text.get(p) {
                    Some(t) if self.re.sets[*i].has(*t) => {
                        p += 1;
                        pc += 1;
                        true
                    }
                    _ => false,
                },
                Op::At(a) => {
                    let ok = self.at(*a, p);
                    pc += 1;
                    ok
                }
                Op::Break => match text.get(p) {
                    Some('\r') if text.get(p + 1) == Some(&'\n') => {
                        p += 2;
                        pc += 1;
                        true
                    }
                    Some(c) if Class::Vertical.has(*c) => {
                        p += 1;
                        pc += 1;
                        true
                    }
                    _ => false,
                },
                Op::Cluster => {
                    if p < text.len() {
                        p = cluster_end(text, p);
                        pc += 1;
                        true
                    } else {
                        false
                    }
                }
                Op::Split(a, b) => {
                    undo.push(Undo::Try(*b, p));
                    pc = *a;
                    true
                }
                Op::Jump(a) => {
                    pc = *a;
                    true
                }
                Op::Save(i) => {
                    undo.push(Undo::Slot(*i, slots[*i]));
                    slots[*i] = p;
                    pc += 1;
                    true
                }
                Op::Close(g, start) => {
                    undo.push(Undo::Slot(2 * g, slots[2 * g]));
                    undo.push(Undo::Slot(2 * g + 1, slots[2 * g + 1]));
                    slots[2 * g] = slots[*start];
                    slots[2 * g + 1] = p;
                    pc += 1;
                    true
                }
                Op::Progress(i, out) => {
                    pc = if slots[*i] == p { *out } else { pc + 1 };
                    true
                }
                Op::Return(g) => {
                    if frames.last().is_some_and(|f| f.group == *g) {
                        let f = frames.pop().ok_or(Bad)?;
                        // 呼び出しの中で覚えた組は、戻ると元に戻る
                        undo.push(Undo::Slots(Rc::new(slots.clone())));
                        slots.clone_from(&f.slots);
                        pc = f.back;
                        undo.push(Undo::Push(f));
                    } else {
                        pc += 1;
                    }
                    true
                }
                Op::Call(g) => {
                    if frames.len() > 1000 {
                        return Err(Bad);
                    }
                    frames.push(Frame {
                        group: *g,
                        back: pc + 1,
                        slots: Rc::new(slots.clone()),
                    });
                    undo.push(Undo::Pop);
                    pc = self.re.entry[*g];
                    true
                }
                Op::Back(g, f) => {
                    let (a, b) = (slots[2 * g], slots[2 * g + 1]);
                    if a == NONE || b == NONE || b < a || p + (b - a) > text.len() {
                        false
                    } else {
                        let ok = (0..b - a).all(|i| same(text[a + i], text[p + i], *f));
                        p += b - a;
                        pc += 1;
                        *self.steps += (b - a) as u64;
                        ok
                    }
                }
                Op::Look {
                    end: out,
                    behind,
                    negated,
                } => {
                    let (out, behind, negated) = (*out, *behind, *negated);
                    let old = slots.clone();
                    let mut hit = false;
                    match behind {
                        None => hit = self.inner(pc + 1, p, slots, None)?.is_some(),
                        Some((lo, hi)) => {
                            for k in lo..=hi.min(p) {
                                if self.inner(pc + 1, p - k, slots, Some(p))?.is_some() {
                                    hit = true;
                                    break;
                                }
                            }
                        }
                    }
                    if negated || !hit {
                        *slots = old;
                    } else if *slots != old {
                        undo.push(Undo::Slots(Rc::new(old)));
                    }
                    pc = out;
                    hit != negated
                }
                Op::Atomic(out) => {
                    let out = *out;
                    let old = slots.clone();
                    match self.inner(pc + 1, p, slots, None)? {
                        Some(q) => {
                            if *slots != old {
                                undo.push(Undo::Slots(Rc::new(old)));
                            }
                            p = q;
                            pc = out;
                            true
                        }
                        None => {
                            *slots = old;
                            false
                        }
                    }
                }
                Op::IfGroup(g, no) => {
                    pc = if slots[2 * g + 1] == NONE {
                        *no
                    } else {
                        pc + 1
                    };
                    true
                }
                Op::Done => {
                    // 全体の終わりまで呼び出し（`(?R)`）で来たら、戻る
                    if let Some(f) = frames.pop() {
                        undo.push(Undo::Slots(Rc::new(slots.clone())));
                        slots.clone_from(&f.slots);
                        pc = f.back;
                        undo.push(Undo::Push(f));
                        true
                    } else if end.is_some_and(|e| e != p)
                        || self.not_empty && self.depth == 1 && p == self.from
                    {
                        false
                    } else {
                        break 'outer Some(p);
                    }
                }
            };
            if ok {
                continue;
            }
            loop {
                match undo.pop() {
                    None => break 'outer None,
                    Some(Undo::Try(a, q)) => {
                        (pc, p) = (a, q);
                        break;
                    }
                    Some(Undo::Slot(i, v)) => slots[i] = v,
                    Some(Undo::Slots(v)) => slots.clone_from(&v),
                    Some(Undo::Pop) => {
                        frames.pop();
                    }
                    Some(Undo::Push(f)) => frames.push(f),
                }
            }
        };
        self.depth -= 1;
        Ok(found)
    }

    fn inner(
        &mut self,
        pc: usize,
        p: usize,
        slots: &mut Vec<usize>,
        end: Option<usize>,
    ) -> P<Option<usize>> {
        self.run(pc, p, slots, end)
    }
}

/// 書記素（見た目の 1 字）の終わり。
fn cluster_end(t: &[char], p: usize) -> usize {
    if t[p] == '\r' && t.get(p + 1) == Some(&'\n') {
        return p + 2;
    }
    let mut e = p + 1;
    let flag = |c: &char| ('\u{1F1E6}'..='\u{1F1FF}').contains(c);
    if flag(&t[p]) && t.get(e).is_some_and(flag) {
        e += 1;
    }
    while let Some(c) = t.get(e) {
        if *c == '\u{200D}' && e + 1 < t.len() {
            e += 2;
        } else if within(*c, MARKS)
            || ('\u{1F3FB}'..='\u{1F3FF}').contains(c)
            || matches!(c, '\u{200D}' | 'ﾞ' | 'ﾟ')
        {
            e += 1;
        } else {
            break;
        }
    }
    e
}

/// 合った部分（組ごとの範囲）。
struct Found {
    spans: Vec<Option<(usize, usize)>>,
}

impl Found {
    fn span(&self) -> (usize, usize) {
        self.spans[0].unwrap_or((0, 0))
    }
}

impl Regex {
    fn new(pattern: &str, fold: bool) -> P<Regex> {
        let mut p = Parser {
            p: pattern.chars().collect(),
            i: 0,
            flags: Flags { fold, ..PLAIN },
            groups: 0,
            names: Vec::new(),
            depth: 0,
            quoted: false,
        };
        let node = p.alternatives(false)?;
        if p.i < p.p.len() {
            return Err(Bad);
        }
        let mut c = Compiler {
            re: Regex {
                code: Vec::new(),
                sets: Vec::new(),
                entry: vec![usize::MAX; p.groups + 1],
                groups: p.groups,
                // 組の範囲と、組の始めの位置
                slots: 3 * p.groups + 2,
                names: p.names,
            },
            depth: 0,
        };
        c.re.entry[0] = 0;
        c.node(&node)?;
        c.push(Op::Done)?;
        Ok(c.re)
    }

    /// `from` から後ろで、最初に合う部分。
    fn find(
        &self,
        text: &[char],
        from: usize,
        only_here: bool,
        steps: &mut u64,
    ) -> P<Option<Found>> {
        let last = if only_here { from } else { text.len() };
        for start in from..=last {
            let mut slots = vec![NONE; self.slots];
            slots[0] = start;
            let mut m = Machine {
                re: self,
                text,
                from,
                steps,
                not_empty: only_here,
                depth: 0,
            };
            if let Some(end) = m.run(0, start, &mut slots, None)? {
                let mut spans: Vec<_> = slots[..2 * (self.groups + 1)]
                    .chunks(2)
                    .map(|s| (s[0] != NONE && s[1] != NONE).then_some((s[0], s[1])))
                    .collect();
                spans[0] = Some((slots[0].min(end), end));
                return Ok(Some(Found { spans }));
            }
        }
        Ok(None)
    }

    /// 重ならない部分を順に。
    fn find_all(&self, text: &[char], steps: &mut u64) -> P<Vec<Found>> {
        let mut out: Vec<Found> = Vec::new();
        let mut from = 0;
        let mut after_empty = false;
        while from <= text.len() {
            // 空に合った位置では、もう 1 度、空でないものを探してから進む
            match self.find(text, from, after_empty, steps)? {
                Some(f) => {
                    let (a, b) = f.span();
                    after_empty = a == b;
                    from = b;
                    out.push(f);
                }
                None if after_empty => {
                    from += 1;
                    after_empty = false;
                }
                None => break,
            }
        }
        Ok(out)
    }
}

// ---- 関数 ------------------------------------------------------------------------------

thread_local! {
    /// 最後に使った正規表現（列に並べた式で毎回作り直さない）。
    static LAST: RefCell<Option<(String, bool, Rc<Regex>)>> = const { RefCell::new(None) };
}

fn compiled(pattern: &str, fold: bool) -> Result<Rc<Regex>, Error> {
    LAST.with(|l| {
        let mut l = l.borrow_mut();
        if let Some((p, f, r)) = &*l
            && p == pattern
            && *f == fold
        {
            return Ok(r.clone());
        }
        let r = Rc::new(Regex::new(pattern, fold).map_err(|_| Error::Value)?);
        *l = Some((pattern.to_owned(), fold, r.clone()));
        Ok(r)
    })
}

/// 大文字・小文字の指定（0 は区別する、1 は区別しない）。
fn fold(v: &[Val], i: usize, cx: &Context<'_>) -> Result<bool, Error> {
    match n_or(v, i, 0.0, cx)?.trunc() {
        0.0 => Ok(false),
        1.0 => Ok(true),
        _ => Err(Error::Value),
    }
}

fn chars(v: &[Val]) -> Result<Vec<char>, Error> {
    Ok(s(v, 0)?.chars().collect())
}

pub(super) fn regextest(v: &[Val], cx: &Context<'_>) -> R {
    let re = compiled(&s(v, 1)?, fold(v, 2, cx)?)?;
    let hit = re
        .find(&chars(v)?, 0, false, &mut 0)
        .map_err(|_| Error::Value)?;
    Ok(Val::Bool(hit.is_some()))
}

/// `REGEXEXTRACT(文字列, パターン, [返すもの], [大文字小文字])`: 0 は最初、1 はすべて、2 は最初の組。
pub(super) fn regexextract(v: &[Val], cx: &Context<'_>) -> R {
    let re = compiled(&s(v, 1)?, fold(v, 3, cx)?)?;
    let t = chars(v)?;
    let mode = n_or(v, 2, 0.0, cx)?.trunc();
    if !(0.0..=2.0).contains(&mode) || mode == 2.0 && re.groups == 0 {
        return Err(Error::Value);
    }
    let part = |(a, b): (usize, usize)| Val::text(&t[a..b].iter().collect::<String>());
    let mut steps = 0;
    if mode == 1.0 {
        let all = re.find_all(&t, &mut steps).map_err(|_| Error::Value)?;
        if all.is_empty() {
            return Err(Error::NA);
        }
        let all: Vec<Val> = all.iter().map(|f| part(f.span())).collect();
        return Ok(array(1, all.len(), all));
    }
    let f = re
        .find(&t, 0, false, &mut steps)
        .map_err(|_| Error::Value)?
        .ok_or(Error::NA)?;
    if mode == 0.0 {
        return Ok(part(f.span()));
    }
    let groups: Vec<Val> = f.spans[1..]
        .iter()
        .map(|s| s.map_or(Val::Err(Error::NA), part))
        .collect();
    Ok(array(1, groups.len(), groups))
}

/// 置き換えでの大文字・小文字の変え方。
#[derive(Clone, Copy, PartialEq)]
enum Case {
    Keep,
    Upper,
    Lower,
}

/// 置き換える文字列を組み立てる。
fn expand(re: &Regex, new: &[char], t: &[char], f: &Found, out: &mut String) -> P<()> {
    let (mut all, mut one) = (Case::Keep, Case::Keep);
    let mut add = |c: char, all: Case, one: &mut Case| {
        let how = if *one == Case::Keep { all } else { *one };
        *one = Case::Keep;
        match how {
            Case::Keep => out.push(c),
            Case::Upper => out.extend(c.to_uppercase()),
            Case::Lower => out.extend(c.to_lowercase()),
        }
    };
    let group = |g: usize| -> P<&[char]> {
        let s = f.spans.get(g).ok_or(Bad)?;
        Ok(s.map_or(&[][..], |(a, b)| &t[a..b]))
    };
    let named = |n: &str| -> P<&[char]> {
        match n.parse() {
            Ok(g) => group(g),
            Err(_) => {
                let g = re.names.iter().find(|(m, _)| m == n).ok_or(Bad)?.1;
                group(g)
            }
        }
    };
    let (start, end) = f.span();
    let mut i = 0;
    while i < new.len() {
        let c = new[i];
        i += 1;
        let next = new.get(i).copied();
        let mut word = |ok: fn(char) -> bool| -> String {
            let from = i;
            while new.get(i).is_some_and(|c| ok(*c)) {
                i += 1;
            }
            new[from..i].iter().collect()
        };
        let piece: Vec<char> = match (c, next) {
            ('$', Some('$')) => {
                i += 1;
                vec!['$']
            }
            ('$', Some('&')) => {
                i += 1;
                group(0)?.to_vec()
            }
            ('$', Some('`')) => {
                i += 1;
                t[..start].to_vec()
            }
            ('$', Some('\'')) => {
                i += 1;
                t[end..].to_vec()
            }
            ('$', Some('{')) => {
                let len = new[i..].iter().position(|c| *c == '}').ok_or(Bad)?;
                let name: String = new[i + 1..i + len].iter().collect();
                i += len + 1;
                named(&name)?.to_vec()
            }
            ('$', Some('0'..='9')) => named(&word(|c| c.is_ascii_digit()))?.to_vec(),
            ('$', Some(c)) if c == '_' || c.is_alphabetic() => {
                named(&word(|c| c == '_' || c.is_alphanumeric()))?.to_vec()
            }
            ('$', _) => return Err(Bad),
            ('\\', Some('1'..='9')) => named(&word(|c| c.is_ascii_digit()))?.to_vec(),
            ('\\', Some(e)) => {
                i += 1;
                let c = match e {
                    'l' => {
                        one = Case::Lower;
                        continue;
                    }
                    'u' => {
                        one = Case::Upper;
                        continue;
                    }
                    'L' => {
                        all = Case::Lower;
                        continue;
                    }
                    'U' => {
                        all = Case::Upper;
                        continue;
                    }
                    'E' => {
                        all = Case::Keep;
                        continue;
                    }
                    '0' => return Err(Bad),
                    e => {
                        let mut p = Parser {
                            p: new.to_vec(),
                            i,
                            flags: PLAIN,
                            groups: 0,
                            names: Vec::new(),
                            depth: 0,
                            quoted: false,
                        };
                        let c = p.escaped_char(e, false)?.ok_or(Bad)?;
                        i = p.i;
                        c
                    }
                };
                vec![c]
            }
            ('\\', None) => return Err(Bad),
            (c, _) => vec![c],
        };
        for c in piece {
            add(c, all, &mut one);
        }
    }
    Ok(())
}

/// `REGEXREPLACE(文字列, パターン, 置換, [何番目], [大文字小文字])`: 0 はすべて、負の数は後ろから。
pub(super) fn regexreplace(v: &[Val], cx: &Context<'_>) -> R {
    let re = compiled(&s(v, 1)?, fold(v, 4, cx)?)?;
    let t = chars(v)?;
    let new: Vec<char> = s(v, 2)?.chars().collect();
    let nth = n_or(v, 3, 0.0, cx)?.trunc();
    let mut steps = 0;
    let all = re.find_all(&t, &mut steps).map_err(|_| Error::Value)?;
    let count = all.len() as f64;
    let only = if nth < 0.0 { count + nth } else { nth - 1.0 };
    let mut out = String::new();
    let mut at = 0;
    for (i, f) in all.iter().enumerate() {
        if nth != 0.0 && i as f64 != only {
            continue;
        }
        let (a, b) = f.span();
        out.extend(&t[at.min(a)..a]);
        expand(&re, &new, &t, f, &mut out).map_err(|_| Error::Value)?;
        if out.len() > 4 * crate::func::MAX_TEXT {
            return Err(Error::Value);
        }
        at = b;
    }
    out.extend(&t[at..]);
    super::text::checked(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(p: &str, t: &str) -> Option<String> {
        let t: Vec<char> = t.chars().collect();
        let f = Regex::new(p, false)
            .ok()?
            .find(&t, 0, false, &mut 0)
            .ok()??;
        let (a, b) = f.span();
        Some(t[a..b].iter().collect())
    }

    #[test]
    fn matches_like_pcre() {
        for (p, t, want) in [
            (r"(\((?:[^()]|(?1))*\))", "x(a(b)c)y", "(a(b)c)"),
            (r"^(?:(.)(?=.*(\1(?(2)\2))$))+.?\2$", "abcba", "abcba"),
            (r"(?<!\d)\d{2}(?!\d)", "123 45 6", "45"),
            (r"(a|ab)(c|bcd)(d*)", "abcd", "abcd"),
            (r"(?:a*)*b", "aaab", "aaab"),
            (r"(?:a|b)*?c", "abac", "abac"),
            (r"(?i:straße)x", "STRAßEx", "STRAßEx"),
            (r"(?x) a # c", "ba", "a"),
            (r"\x{1F600}.", "a😀b", "😀b"),
            (r"(?=(\w+))\1:", "ab:", "ab:"),
            (r"\Qa+b\E+", "a+bb", "a+bb"),
            (r"(?<n>a)\k<n>\g{-1}\g1", "aaaa", "aaaa"),
            (r"[^\W\d_]+", "12ab_", "ab"),
            (r"(?(?=a)ab|c)", "xc", "c"),
            (r"\X", "e\u{301}x", "e\u{301}"),
        ] {
            assert_eq!(first(p, t).as_deref(), Some(want), "{p}");
        }
        for p in [
            "(",
            "a)",
            "[",
            "*a",
            "a**",
            "a{3,1}",
            r"\2",
            r"(?<=a+)b",
            "(?<1>a)",
            r"\u0041",
            "[b-a]",
            "(?z)",
            r"\p{Foo}",
            "(?R)",
        ] {
            assert!(first(p, "aaa").is_none(), "{p}");
        }
    }

    #[test]
    fn heavy_patterns_stop() {
        let t = "a".repeat(30_000);
        assert!(first("(a+)+$x", &t).is_none());
        assert_eq!(first(".*", &t).map(|s| s.len()), Some(30_000));
        assert_eq!(first("(?:a|b)*", &t).map(|s| s.len()), Some(30_000));
        assert!(Regex::new(&"(".repeat(100_000), false).is_err());
        assert!(Regex::new("(?:(?:a{1000}){1000}){1000}", false).is_err());
    }
}

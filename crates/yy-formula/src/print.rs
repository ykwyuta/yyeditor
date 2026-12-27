//! 式を文字列に戻す（行・列の挿入と削除で参照を付け替えたあとに見せる）。

use std::fmt::{self, Write};

use crate::col_name;
use crate::parse::{Area, AreaKind, BinOp, Expr, Ref};

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Expr::Num(n) => f.write_str(&yy_numfmt::general(*n)),
            Expr::Text(s) => {
                f.write_char('"')?;
                f.write_str(&s.replace('"', "\"\""))?;
                f.write_char('"')
            }
            Expr::Bool(b) => f.write_str(if *b { "TRUE" } else { "FALSE" }),
            Expr::Err(e) => f.write_str(e.text()),
            Expr::Ref(r) => write!(f, "{r}"),
            Expr::Array(rows) => {
                f.write_char('{')?;
                for (i, row) in rows.iter().enumerate() {
                    if i > 0 {
                        f.write_char(';')?;
                    }
                    for (j, e) in row.iter().enumerate() {
                        if j > 0 {
                            f.write_char(',')?;
                        }
                        write!(f, "{e}")?;
                    }
                }
                f.write_char('}')
            }
            Expr::Neg(e) => write!(f, "-{e}"),
            Expr::Plus(e) => write!(f, "+{e}"),
            Expr::Percent(e) => write!(f, "{e}%"),
            Expr::Bin(op, l, r) => {
                let o = match op {
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    BinOp::Div => "/",
                    BinOp::Pow => "^",
                    BinOp::Concat => "&",
                    BinOp::Eq => "=",
                    BinOp::Ne => "<>",
                    BinOp::Lt => "<",
                    BinOp::Le => "<=",
                    BinOp::Gt => ">",
                    BinOp::Ge => ">=",
                };
                write!(f, "{l}{o}{r}")
            }
            Expr::Call(crate::Func::Range, args) if args.len() == 2 => {
                write!(f, "{}:{}", args[0], args[1])
            }
            Expr::Call(crate::Func::Spilled, args) if args.len() == 1 => write!(f, "{}#", args[0]),
            Expr::Call(crate::Func::Cross, args) if args.len() == 2 => {
                write!(f, "{} {}", args[0], args[1])
            }
            Expr::Call(crate::Func::Union, args) => {
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        f.write_char(',')?;
                    }
                    write!(f, "{a}")?;
                }
                Ok(())
            }
            Expr::Call(crate::Func::Trim(lead, tail), args) if matches!(&args[..], [Expr::Ref(r)] if r.area.kind != AreaKind::Cell) =>
            {
                // 最後の `:` に `.` を付ける（シートの名前にも `:` があり得る）
                let t = args[0].to_string();
                let (a, b) = t.rsplit_once(':').unwrap_or((&t, ""));
                let dot = |on: bool| if on { "." } else { "" };
                write!(f, "{a}{}:{}{b}", dot(*lead), dot(*tail))
            }
            Expr::Call(func, args) => {
                let (func, args) = match (func, args.split_first()) {
                    (crate::Func::Invoke, Some((x, rest))) => {
                        write!(f, "{x}")?;
                        ("", rest)
                    }
                    _ => (func.name(), &args[..]),
                };
                f.write_str(func)?;
                f.write_char('(')?;
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        f.write_char(',')?;
                    }
                    write!(f, "{a}")?;
                }
                f.write_char(')')
            }
            Expr::Paren(e) => write!(f, "({e})"),
            Expr::Missing => Ok(()),
            Expr::At(e) => write!(f, "@{e}"),
            Expr::Name(n) => match n.strip_prefix('[').and_then(|x| x.split_once("]!")) {
                Some((book, name)) => {
                    f.write_str(&crate::sheet_prefix(&format!("[{book}]")))?;
                    if plain_item(name) {
                        f.write_str(name)
                    } else {
                        write!(f, "'{}'", name.replace('\'', "''"))
                    }
                }
                None => f.write_str(n),
            },
            Expr::Table(t) => write!(f, "{t}"),
            Expr::Opaque(t) => f.write_str(t),
        }
    }
}

/// ほかのブックの名前のうち、囲まずに書けるもの（セルの番地に見えるもの・記号を含むものは囲む）。
fn plain_item(name: &str) -> bool {
    let rest = name.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    let head = name.len() - rest.len();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let a1 = (1..=3).contains(&head) && digits(rest);
    let r1c1 = name.strip_prefix(['R', 'r']).is_some_and(|r| {
        r.split_once(['C', 'c']).is_some_and(|(a, b)| {
            let n = |s: &str| s.is_empty() || digits(s);
            n(a) && n(b)
        })
    });
    !a1 && !r1c1 && name.chars().all(|c| crate::is_name_char(c) || c == '\\')
}

impl fmt::Display for Ref {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(s) = &self.sheet {
            f.write_str(&crate::sheet_prefix(s))?;
        }
        write!(f, "{}", self.area)
    }
}

impl fmt::Display for Area {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let d = |abs: bool| if abs { "$" } else { "" };
        let cell = |r: u64, c: u32, ar: bool, ac: bool| {
            format!("{}{}{}{}", d(ac), col_name(c), d(ar), r + 1)
        };
        match self.kind {
            AreaKind::Cell => f.write_str(&cell(self.r0, self.c0, self.abs[0], self.abs[1])),
            AreaKind::Range => write!(
                f,
                "{}:{}",
                cell(self.r0, self.c0, self.abs[0], self.abs[1]),
                cell(self.r1, self.c1, self.abs[2], self.abs[3])
            ),
            AreaKind::Cols => write!(
                f,
                "{}{}:{}{}",
                d(self.abs[1]),
                col_name(self.c0),
                d(self.abs[3]),
                col_name(self.c1)
            ),
            AreaKind::Rows => write!(
                f,
                "{}{}:{}{}",
                d(self.abs[0]),
                self.r0 + 1,
                d(self.abs[2]),
                self.r1 + 1
            ),
        }
    }
}

/// 数式の文字列（先頭の `=` 付き）。
pub fn formula_text(e: &Expr) -> String {
    format!("={e}")
}

//! ピボットテーブルの計算フィールド・計算アイテムの式。
//!
//! 計算フィールドは、集計ごとに、使う列の合計から計算する。計算アイテムは、同じ列のほかの項目の集計
//! から計算する。式の中の列・項目の名前は、読むときに番号の名前へ置き換える。

use std::collections::HashMap;
use std::io;
use std::sync::Arc;

use yy_formula::{Expr, Val};
use yy_numfmt::DateSystem;

use super::data::{Data, Key, Made};
use super::err;
use super::table::Table;
use crate::formula::{from_val, to_val};
use crate::value::Value;

/// 式の長さの上限。
const MAX_TEXT: usize = 8_192;

/// 式の中の名前。
enum Word<'a> {
    /// 列か項目の名前
    Name(&'a str),
    /// `列[項目]`
    Item(&'a str, Pick<'a>),
}

enum Pick<'a> {
    Name(&'a str),
    /// 上からの番号（1 から）
    At(usize),
    /// この項目からの番号
    By(i64),
}

/// `'` で囲んだ名前を読む。
fn quoted(s: &[char], i: &mut usize) -> Result<String, String> {
    *i += 1;
    let mut t = String::new();
    while let Some(&c) = s.get(*i) {
        *i += 1;
        if c == '\'' {
            if s.get(*i) != Some(&'\'') {
                return Ok(t);
            }
            *i += 1;
        }
        t.push(c);
    }
    Err("名前を囲む ' が閉じていません".into())
}

/// 名前が、囲まずに書けるか。
fn plain(n: &str) -> bool {
    let mut c = n.chars();
    c.next()
        .is_some_and(|c| c.is_alphabetic() || c == '_' || !c.is_ascii())
        && n.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
}

/// 式に書く名前。
pub fn name_text(n: &str) -> String {
    match plain(n) {
        true => n.to_owned(),
        false => format!("'{}'", n.replace('\'', "''")),
    }
}

/// 名前を、番号と書き方に直す。
type Look<'a> = &'a mut dyn FnMut(Word<'_>) -> Result<(usize, String), String>;

/// 名前を `look` の返す番号に置き換えて解析する。ファイルに書く形も返す。
fn translate(text: &str, look: Look<'_>) -> Result<(Expr, String), String> {
    let s: Vec<char> = text.trim().trim_start_matches('=').chars().collect();
    if s.is_empty() {
        return Err("式を入れてください".into());
    }
    if s.len() > MAX_TEXT {
        return Err("式が長すぎます".into());
    }
    let (mut out, mut file) = (String::new(), String::new());
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '?' | '\\');
    let mut i = 0;
    while let Some(&c) = s.get(i) {
        if c == '"' || c == '#' {
            // 文字・エラー値は、そのまま
            let from = i;
            i += 1;
            if c == '"' {
                while i < s.len() && s[i] != '"' {
                    i += 1;
                }
                i += 1;
            } else {
                while s
                    .get(i)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '!' | '?'))
                {
                    i += 1;
                }
            }
            let t: String = s[from..i.min(s.len())].iter().collect();
            out.push_str(&t);
            file.push_str(&t);
            continue;
        }
        let from = i;
        let mut name = None;
        if c == '\'' {
            name = Some(quoted(&s, &mut i)?);
        } else if word(c) {
            while s.get(i).is_some_and(|c| word(*c)) {
                i += 1;
            }
            let mut t: String = s[from..i].iter().collect();
            if t.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
                // 指数の符号
                let digits = t[..t.len() - 1]
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '.');
                if digits
                    && t.len() > 1
                    && t.ends_with(['e', 'E'])
                    && s.get(i).is_some_and(|c| matches!(c, '+' | '-'))
                {
                    i += 1;
                    while s.get(i).is_some_and(char::is_ascii_digit) {
                        i += 1;
                    }
                    t = s[from..i].iter().collect();
                }
            }
            let next = s[i..].iter().find(|c| !c.is_whitespace());
            let logic = t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("false");
            if t.parse::<f64>().is_err() && next != Some(&'(') || t.contains('$') {
                name = Some(t);
            } else {
                out.push_str(&t);
                file.push_str(&t);
            }
            if logic && let Some(t) = name.take_if(|t| look(Word::Name(t)).is_err()) {
                out.push_str(&t);
                file.push_str(&t);
            }
        } else {
            i += 1;
            out.push(c);
            file.push(c);
        }
        let Some(name) = name else { continue };
        let (n, t) = if s.get(i) == Some(&'[') {
            i += 1;
            let item = if s.get(i) == Some(&'\'') {
                let t = quoted(&s, &mut i)?;
                if s.get(i) != Some(&']') {
                    return Err("項目を囲む ] がありません".into());
                }
                i += 1;
                (t, true)
            } else {
                let from = i;
                while s.get(i).is_some_and(|c| *c != ']') {
                    i += 1;
                }
                if i >= s.len() {
                    return Err("項目を囲む ] がありません".into());
                }
                i += 1;
                (s[from..i - 1].iter().collect::<String>(), false)
            };
            let t = item.0.trim();
            let by = t.starts_with(['+', '-']);
            let pick = match (item.1, t.parse::<i64>()) {
                (false, Ok(n)) if by => Pick::By(n),
                (false, Ok(n)) if n > 0 => Pick::At(n as usize),
                _ => Pick::Name(t),
            };
            look(Word::Item(&name, pick))?
        } else {
            look(Word::Name(&name))?
        };
        // 名前どうしが続いても、つながらないように
        out.push_str(&format!(" yy_{n}_ "));
        file.push_str(&t);
    }
    let e = yy_formula::parse(&out).map_err(|e| format!("式が正しくありません（{}）", e.msg))?;
    Ok((e, file))
}

/// 名前（`yy_番号_`）だけを持つ、式の計算の場。
struct Host<'a>(&'a HashMap<usize, Arc<Expr>>);

impl yy_formula::Grid for Host<'_> {
    fn sheet(&self, _: &str) -> Option<usize> {
        None
    }

    fn get(&self, _: usize, _: u64, _: u32) -> Val {
        Val::Err(yy_formula::Error::Ref)
    }

    fn used(&self, _: usize) -> (u64, u32) {
        (0, 0)
    }

    fn name(&self, _: usize, name: &str) -> Option<Arc<Expr>> {
        let n = name.strip_prefix("yy_")?.strip_suffix('_')?;
        self.0.get(&n.parse().ok()?).cloned()
    }
}

fn expr_of(v: &Value) -> Arc<Expr> {
    Arc::new(match to_val(v) {
        Val::Num(n) => Expr::Num(n),
        Val::Text(t) => Expr::Text(t),
        Val::Bool(b) => Expr::Bool(b),
        Val::Err(e) => Expr::Err(e),
        _ => Expr::Num(0.0),
    })
}

fn eval(e: &Expr, vals: &HashMap<usize, Arc<Expr>>, sys: DateSystem) -> Value {
    let v = yy_formula::eval(
        e,
        &yy_formula::Context {
            grid: &Host(vals),
            sheet: 0,
            sys,
            cache: None,
            offset: 0,
            row: 0,
            col: 0,
            now: None,
            scope: None,
            depth: 0,
        },
    );
    match from_val(&v) {
        Value::Empty => Value::Number(0.0),
        Value::Bool(b) => Value::Number(f64::from(u8::from(b))),
        v => v,
    }
}

// ---- 計算フィールド ----------------------------------------------------------------------

/// 列の式を、列の番号の名前にする。
fn field_expr(d: &Data, text: &str) -> Result<(Expr, String, Vec<usize>), String> {
    let mut used = Vec::new();
    let (e, file) = translate(text, &mut |w| match w {
        Word::Item(f, _) => Err(format!("「{f}[…]」は、計算フィールドでは使えません")),
        Word::Name(n) => {
            let mut all = d.cols.iter();
            let i = all
                .position(|c| yy_formula::eq_text(&c.name, n))
                .ok_or_else(|| format!("「{n}」という列はありません"))?;
            used.push(i);
            Ok((i, name_text(&d.cols[i].name)))
        }
    })?;
    Ok((e, file, used))
}

/// 計算フィールドの計算の順序と、合計の要る列。
#[derive(Default)]
pub(super) struct Plan {
    /// 計算する列（使うものが先）
    steps: Vec<(usize, Expr)>,
    /// 合計を使う列
    pub sums: Vec<usize>,
}

impl Plan {
    pub(super) fn new(d: &Data, want: impl Iterator<Item = usize>) -> Plan {
        let mut p = Plan::default();
        let mut open = Vec::new();
        for f in want {
            p.add(d, f, &mut open);
        }
        p
    }

    /// `open` は、計算の途中の列（自分に戻る式を見つける）。
    fn add(&mut self, d: &Data, f: usize, open: &mut Vec<usize>) -> bool {
        let Some(text) = &d.cols[f].formula else {
            if !self.sums.contains(&f) {
                self.sums.push(f);
            }
            return true;
        };
        if self.steps.iter().any(|s| s.0 == f) {
            return true;
        }
        if open.contains(&f) || open.len() > 200 {
            return false;
        }
        open.push(f);
        let bad = |e| Expr::Err(e);
        let e = match field_expr(d, text) {
            Ok((e, _, used)) => match used.iter().all(|&u| self.add(d, u, open)) {
                true => e,
                false => bad(yy_formula::Error::Ref),
            },
            Err(_) => bad(yy_formula::Error::Name),
        };
        open.pop();
        self.steps.push((f, e));
        true
    }

    /// 列 `f` の値（`sums` の順の合計から）。
    pub(super) fn value(&self, f: usize, sums: &[Value], sys: DateSystem) -> Value {
        let mut vals: HashMap<usize, Arc<Expr>> = HashMap::new();
        for (&f, v) in self.sums.iter().zip(sums) {
            vals.insert(f, expr_of(v));
        }
        for (k, e) in &self.steps {
            let v = eval(e, &vals, sys);
            if *k == f {
                return v;
            }
            vals.insert(*k, expr_of(&v));
        }
        Value::Error(crate::value::CellError::Ref)
    }
}

/// 計算フィールドの式を確かめて、ファイルに書く形にする。`own` は、変える列。
pub fn check_field(d: &Data, own: Option<usize>, text: &str) -> io::Result<String> {
    let (_, file, used) = field_expr(d, text).map_err(io::Error::other)?;
    let mut open = used;
    let mut seen = vec![false; d.cols.len()];
    while let Some(f) = open.pop() {
        if Some(f) == own {
            return err("式が自分自身を使っています");
        }
        if !std::mem::replace(&mut seen[f], true)
            && let Some(t) = &d.cols[f].formula
        {
            open.extend(field_expr(d, t).map(|x| x.2).unwrap_or_default());
        }
    }
    Ok(file)
}

/// 式で列 `f` を使っている計算フィールド。
pub(super) fn field_user(d: &Data, f: usize) -> Option<&str> {
    let uses = |t: &String| field_expr(d, t).is_ok_and(|x| x.2.contains(&f));
    let mut all = d.cols.iter();
    all.find(|c| c.formula.as_ref().is_some_and(uses))
        .map(|c| &*c.name)
}

// ---- 計算アイテム ------------------------------------------------------------------------

/// 項目の名前（式に書くもの）。
fn key_text(k: &Key) -> String {
    match k {
        Key::Blank => "(空白)".to_owned(),
        k => k.value().general_text().to_string(),
    }
}

/// 項目の式を、もとのデータの項目の番号の名前にする。`own` は式を持つ項目。
fn item_expr(
    t: &Table,
    d: &Data,
    f: usize,
    own: Option<u32>,
    text: &str,
) -> Result<(Expr, String, Vec<u32>), String> {
    let keys = d.cols[f].keys();
    let head = name_text(&d.cols[f].name);
    let mut used = Vec::new();
    let by_name = |n: &str| -> Result<u32, String> {
        let shown = |i: usize| {
            let mut all = t.fields[f].items.iter();
            all.position(|x| x.x as usize == i)
                .map(|p| t.item_name(d, f, p as u32))
        };
        (0..keys.len())
            .find(|&i| yy_formula::eq_text(&key_text(&keys[i]), n))
            .or_else(|| {
                (0..keys.len()).find(|&i| shown(i).is_some_and(|s| yy_formula::eq_text(&s, n)))
            })
            .map(|i| i as u32)
            .ok_or_else(|| format!("「{n}」という項目は、「{}」にありません", d.cols[f].name))
    };
    // 上からの番号は、並んでいる順に数える
    let list: Vec<u32> = (t.fields[f].items.iter())
        .filter(|i| !i.hidden && !i.missing)
        .map(|i| i.x)
        .collect();
    let (e, file) = translate(text, &mut |w| {
        let (x, tail) = match w {
            Word::Name(n) => (by_name(n)?, None),
            Word::Item(c, p) => {
                if !yy_formula::eq_text(&d.cols[f].name, c)
                    && !yy_formula::eq_text(&t.caption(f as i32, d), c)
                {
                    return Err(format!(
                        "「{c}」の項目は使えません（「{}」の項目だけ使えます）",
                        d.cols[f].name
                    ));
                }
                match p {
                    Pick::Name(n) => (by_name(n)?, None),
                    Pick::At(n) => {
                        let x = list.get(n - 1).ok_or("その番号の項目はありません")?;
                        (*x, Some(n.to_string()))
                    }
                    Pick::By(n) => {
                        let x = own
                            .and_then(|o| list.iter().position(|x| *x == o))
                            .and_then(|p| usize::try_from(p as i64 + n).ok())
                            .and_then(|p| list.get(p))
                            .ok_or("その番号の項目はありません")?;
                        (*x, Some(format!("{n:+}")))
                    }
                }
            }
        };
        if Some(x) == own {
            return Err("式が自分自身を使っています".into());
        }
        used.push(x);
        let tail = tail.unwrap_or_else(|| name_text(&key_text(&keys[x as usize])));
        Ok((x as usize, format!("{head}[{tail}]")))
    })?;
    Ok((e, file, used))
}

/// 計算アイテムの式（使えなければ、エラー値になる式）。
pub(super) struct ItemPlan {
    expr: Expr,
    pub used: Vec<u32>,
}

impl ItemPlan {
    pub(super) fn new(t: &Table, d: &Data, m: &Made) -> ItemPlan {
        match item_expr(t, d, m.field, Some(m.x), &m.formula) {
            Ok((expr, _, mut used)) => {
                used.sort_unstable();
                used.dedup();
                ItemPlan { expr, used }
            }
            Err(_) => ItemPlan {
                expr: Expr::Err(yy_formula::Error::Name),
                used: Vec::new(),
            },
        }
    }

    /// `vals` は、`used` の順の値。
    pub(super) fn value(&self, vals: &[Value], sys: DateSystem) -> Value {
        let all = self.used.iter().zip(vals);
        eval(
            &self.expr,
            &all.map(|(&x, v)| (x as usize, expr_of(v))).collect(),
            sys,
        )
    }
}

/// 計算アイテムの式を確かめて、ファイルに書く形にする。
pub fn check_item(
    t: &Table,
    d: &Data,
    f: usize,
    own: Option<u32>,
    text: &str,
) -> io::Result<String> {
    item_expr(t, d, f, own, text)
        .map(|x| x.1)
        .map_err(io::Error::other)
}

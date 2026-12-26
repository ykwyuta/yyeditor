//! 入力規則の判定。

use yy_formula::{Expr, Val, eq_text};

use crate::cond::shift_wrapped;
use crate::extra::{Check, CheckKind, CheckOp};
use crate::formula::{Evaluator, Formula, from_val};
use crate::{Context, Workbook};

/// 一覧に出す値の数の上限。
const MAX_LIST: usize = 32_768;

/// 規則の式を、セルから見たもので計算する。
fn eval(e: &Evaluator<'_>, sheet: usize, c: &Check, f: &Formula, at: (u64, u32)) -> Val {
    let from = c.origin();
    let (dr, dc) = (
        at.0 as i64 - from.0 as i64,
        i64::from(at.1) - i64::from(from.1),
    );
    e.eval_all(sheet, at, &shift_wrapped(&f.expr, dr, dc))
}

fn number(v: &Val) -> Option<f64> {
    match v {
        Val::Num(n) => Some(*n),
        Val::Empty => Some(0.0),
        Val::Bool(b) => Some(f64::from(u8::from(*b))),
        Val::Array(a) => number(a.data.first()?),
        _ => None,
    }
}

impl Workbook {
    /// セルに入れられる値の一覧（リストの規則がなければ `None`）。
    pub fn check_list(&self, ctx: &Context, sheet: usize, at: (u64, u32)) -> Option<Vec<String>> {
        let s = &self.sheets[sheet];
        let c = s.extra.check_at(at.0, at.1)?;
        if c.kind != CheckKind::List {
            return None;
        }
        let f = c.a.as_ref()?;
        if let Expr::Text(t) = &*f.expr {
            return Some(t.split(',').map(|x| x.trim().to_owned()).collect());
        }
        let e = Evaluator::new(self, ctx);
        let fmt = |v: &Val| from_val(v).general_text();
        // 日付などは、元のセルの見た目で出す
        let shown = |r: u64, k: u32, i: usize, v: &Val| {
            let s = &self.sheets[i];
            let f = s.format_source(r, k);
            crate::autofilter::shown_text(&from_val(v), f.as_deref(), self.date_system)
        };
        let from = c.origin();
        let (dr, dc) = (
            at.0 as i64 - from.0 as i64,
            i64::from(at.1) - i64::from(from.1),
        );
        let expr = shift_wrapped(&f.expr, dr, dc);
        let source = match &expr {
            Expr::Ref(r) => match &r.sheet {
                None => Some((sheet, r.area)),
                Some(n) => self
                    .sheets
                    .iter()
                    .position(|s| eq_text(&s.name, n))
                    .map(|i| (i, r.area)),
            },
            _ => None,
        };
        Some(match e.eval_all(sheet, at, &expr) {
            Val::Array(a) => {
                let cols = a.cols.max(1);
                a.data
                    .iter()
                    .take(MAX_LIST)
                    .enumerate()
                    .map(|(i, v)| match source {
                        Some((s, r)) => {
                            shown(r.r0 + (i / cols) as u64, r.c0 + (i % cols) as u32, s, v)
                        }
                        None => fmt(v),
                    })
                    .filter(|t| !t.is_empty())
                    .collect()
            }
            Val::Err(_) => Vec::new(),
            v => vec![fmt(&v)],
        })
    }

    /// セルの値（入れたあとのブックで調べる）が、合わない規則。
    pub fn check_failed(&self, ctx: &Context, sheet: usize, at: (u64, u32)) -> Option<&Check> {
        let c = self.sheets[sheet].extra.check_at(at.0, at.1)?;
        let e = Evaluator::new(self, ctx);
        let v = e.get(sheet, at.0, at.1);
        if matches!(v, Val::Empty) {
            return None;
        }
        let limit = |f: &Option<Formula>| {
            let v = eval(&e, sheet, c, f.as_ref()?, at);
            number(&v)
        };
        // 端の値を計算できないときは、通す
        let compare = |n: f64| {
            let (Some(a), b) = (limit(&c.a), limit(&c.b)) else {
                return true;
            };
            match c.op {
                CheckOp::Between => b.is_none_or(|b| n >= a.min(b) && n <= a.max(b)),
                CheckOp::NotBetween => b.is_none_or(|b| n < a.min(b) || n > a.max(b)),
                CheckOp::Equal => n == a,
                CheckOp::NotEqual => n != a,
                CheckOp::Greater => n > a,
                CheckOp::Less => n < a,
                CheckOp::GreaterEqual => n >= a,
                CheckOp::LessEqual => n <= a,
            }
        };
        let num = match &v {
            Val::Num(n) => Some(*n),
            _ => None,
        };
        let ok = match c.kind {
            CheckKind::Any => true,
            CheckKind::Whole => num.is_some_and(|n| n.fract() == 0.0 && compare(n)),
            CheckKind::Decimal | CheckKind::Date | CheckKind::Time => num.is_some_and(compare),
            CheckKind::Length => compare(from_val(&v).general_text().encode_utf16().count() as f64),
            CheckKind::List => {
                let text = from_val(&v).general_text();
                let f = c.a.as_ref()?;
                match &*f.expr {
                    // 直に書いた一覧は、大文字と小文字も区別する
                    Expr::Text(t) => t.split(',').any(|x| {
                        x.trim() == text
                            || matches!(yy_numfmt::parse_input(x.trim(), self.date_system),
                                yy_numfmt::Parsed::Number(n, _) if num == Some(n))
                    }),
                    _ => match eval(&e, sheet, c, f, at) {
                        Val::Array(a) => a
                            .data
                            .iter()
                            .any(|x| !matches!(x, Val::Empty) && same(x, &v)),
                        Val::Err(_) => true,
                        x => same(&x, &v),
                    },
                }
            }
            CheckKind::Custom => match eval(&e, sheet, c, c.a.as_ref()?, at) {
                Val::Bool(b) => b,
                x => number(&x).is_some_and(|n| n != 0.0),
            },
        };
        (!ok).then_some(c)
    }
}

fn same(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Num(a), Val::Num(b)) => a == b,
        (a, b) => eq_text(&from_val(a).general_text(), &from_val(b).general_text()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;
    use crate::style::Rect;
    use std::sync::Arc;

    #[test]
    fn checks_values() {
        let ctx = Context::new(1 << 24, std::env::temp_dir());
        let mut b = Workbook::default();
        for (r, t) in ["赤", "青", ""].iter().enumerate() {
            let s = &mut b.sheets[0];
            s.set(&ctx, r as u64, 4, Value::text(t)).unwrap();
        }
        let f = |t: &str| Some(Formula::parse(t).unwrap());
        let rule = |kind, op, a: &str, b: &str| Check {
            ranges: vec![Rect::new(0, 0, 9, 0)],
            kind,
            op,
            a: f(a),
            b: (!b.is_empty()).then(|| f(b).unwrap()),
            ..Check::default()
        };
        let mut ok = |c: Check, v: Value| {
            let s = &mut b.sheets[0];
            Arc::make_mut(&mut s.extra).checks = vec![c];
            s.set(&ctx, 2, 0, v).unwrap();
            b.check_failed(&ctx, 0, (2, 0)).is_none()
        };
        let n = Value::Number;
        let whole = rule(CheckKind::Whole, CheckOp::Between, "=1", "=10");
        assert!(ok(whole.clone(), n(10.0)) && ok(whole.clone(), Value::Empty));
        assert!(!ok(whole.clone(), n(1.5)) && !ok(whole.clone(), n(11.0)));
        assert!(!ok(whole, Value::text("5")));
        let list = rule(CheckKind::List, CheckOp::Between, "=$E$1:$E$3", "");
        assert!(ok(list.clone(), Value::text("青")) && !ok(list.clone(), Value::text("黄")));
        let lit = rule(CheckKind::List, CheckOp::Between, "=\"a, 5,b\"", "");
        assert!(ok(lit.clone(), n(5.0)) && !ok(lit, Value::text("B")));
        // 式は、範囲の左上から見たもの
        let own = rule(CheckKind::Custom, CheckOp::Between, "=LEN(A1)<=2", "");
        assert!(ok(own.clone(), Value::text("ab")) && !ok(own, Value::text("abc")));
        let len = rule(CheckKind::Length, CheckOp::LessEqual, "=3", "");
        assert!(ok(len.clone(), n(123.0)) && !ok(len, n(1234.0)));
        let x = Arc::make_mut(&mut b.sheets[0].extra);
        x.checks = vec![list];
        assert_eq!(b.check_list(&ctx, 0, (2, 0)).unwrap(), ["赤", "青"]);
    }
}

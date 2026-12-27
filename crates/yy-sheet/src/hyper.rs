//! セルのリンク（ハイパーリンクと `HYPERLINK` 関数）。

use yy_formula::{Expr, Val};

use crate::extra::Hyper;
use crate::formula::{Evaluator, from_val};
use crate::{Context, Workbook};

impl Workbook {
    /// セル（絞り込みをしないときの位置）のリンク。
    pub fn link_of(&self, ctx: &Context, sheet: usize, at: (u64, u32)) -> Option<Hyper> {
        let s = &self.sheets[sheet];
        if let Some(l) = s.extra.link_at(at.0, at.1) {
            return Some(l.clone());
        }
        let f = s.formula_source(at.0, at.1)?;
        let Expr::Call(name, args) = &*f.expr else {
            return None;
        };
        if name.name() != "HYPERLINK" {
            return None;
        }
        let to = match Evaluator::new(self, ctx).eval(sheet, at, args.first()?) {
            Val::Err(_) | Val::Empty => return None,
            v => from_val(&v).general_text(),
        };
        // `#Sheet1!A1` は、このブックの中
        let (target, location) = match to.split_once('#') {
            Some((a, b)) => (a.to_owned(), b.to_owned()),
            None => (to, String::new()),
        };
        Some(Hyper {
            target,
            location,
            ..Hyper::default()
        })
    }
}

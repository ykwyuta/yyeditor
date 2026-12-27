//! シートの名前の変更・削除・移動・複製（ブックのすべての式の参照を合わせる）。

use crate::formula::each_formula;
use crate::sheet::Workbook;
use std::sync::Arc;
use yy_formula::{Expr, TableRef, eq_text};

/// シートの名前の長さの上限（Excel と同じ。UTF-16）。
const NAME_MAX: usize = 31;

impl Workbook {
    /// シートの名前に使えなければ、その理由（`but` は名前を変えるシート）。
    pub fn sheet_name_error(&self, name: &str, but: Option<usize>) -> Option<String> {
        if name.trim().is_empty() {
            return Some("シートの名前を入力してください。".into());
        }
        if name.encode_utf16().count() > NAME_MAX {
            return Some(format!("シートの名前は {NAME_MAX} 文字までです。"));
        }
        if let Some(c) = name.chars().find(|c| ":\\/?*[]".contains(*c)) {
            return Some(format!("シートの名前に「{c}」は使えません。"));
        }
        if name.starts_with('\'') || name.ends_with('\'') {
            return Some("シートの名前の始めと終わりに「'」は使えません。".into());
        }
        let mut others = self.sheets.iter().enumerate();
        others
            .any(|(i, s)| Some(i) != but && eq_text(&s.name, name))
            .then(|| format!("「{name}」という名前のシートがすでにあります。"))
    }

    /// `base`・`base (2)`・`base (3)` … のうち、使っていない名前。
    fn free_name(&self, base: &str) -> String {
        (2..)
            .map(|k| {
                let tail = format!(" ({k})");
                let mut s = String::new();
                let mut left = NAME_MAX - tail.len();
                for c in base.chars() {
                    let Some(n) = left.checked_sub(c.len_utf16()) else {
                        break;
                    };
                    left = n;
                    s.push(c);
                }
                s + &tail
            })
            .find(|n| self.sheet_name_error(n, None).is_none())
            .unwrap_or_default()
    }

    /// シート `i` の名前を変え、参照を付け替える。
    pub fn rename_sheet(&mut self, i: usize, name: &str) {
        let old = std::mem::replace(&mut self.sheets[i].name, name.into());
        crate::pivot::sheet_renamed(self, &old, name);
        self.map_sheets(&|s| {
            if eq_text(s, &old) {
                Some(name.into())
            } else {
                (!s.contains(':')).then(|| s.into())
            }
        });
    }

    /// シート `i` を消す（そのシートへの参照は `#REF!` になる）。
    pub fn remove_sheet(&mut self, i: usize) {
        let names: Vec<Arc<str>> = self.sheets.iter().map(|s| s.name.clone()).collect();
        let gone = self.sheets.remove(i);
        // 消したシートの CBL.MOVE がほかのシートに置いた値
        for (t, a) in gone.formulas.moves.values() {
            if let Some(s) = t.checked_sub(usize::from(*t > i)).filter(|_| *t != i) {
                let results = Arc::make_mut(&mut self.sheets[s].formulas.results);
                results.retain(|&(c, r), _| {
                    !((a.c0..=a.c1).contains(&c) && (a.r0..=a.r1).contains(&r))
                });
            }
        }
        self.renumber(&|t| (t != i).then(|| t - usize::from(t > i)));
        self.map_sheets(&|s| {
            if eq_text(s, &names[i]) {
                return None;
            }
            // `Sheet1:Sheet3` の端を消したら、残った端にする
            let Some((a, b)) = s.split_once(':') else {
                return Some(s.into());
            };
            let at = |n: &str| names.iter().position(|x| eq_text(x, n));
            let (Some(a), Some(b)) = (at(a), at(b)) else {
                return None;
            };
            let (a, b) = (a.min(b), a.max(b));
            let a = if a == i { a + 1 } else { a };
            let b = if b == i { b.checked_sub(1)? } else { b };
            (a <= b).then(|| {
                if a == b {
                    names[a].clone()
                } else {
                    format!("{}:{}", names[a], names[b]).into()
                }
            })
        });
    }

    /// シート `from` を `to` 番目へ移す。
    pub fn move_sheet(&mut self, from: usize, to: usize) {
        let s = self.sheets.remove(from);
        self.sheets.insert(to, s);
        self.renumber(&|t| {
            Some(if t == from {
                to
            } else {
                let t = t - usize::from(t > from);
                t + usize::from(t >= to)
            })
        });
        self.touch_all();
    }

    /// シート `i` の写しを、その次に入れる。
    pub fn copy_sheet(&mut self, i: usize) {
        let mut s = self.sheets[i].clone();
        let (old, new) = (s.name.clone(), Arc::<str>::from(self.free_name(&s.name)));
        s.name = new.clone();
        s.formulas.moves = Arc::default();
        Arc::make_mut(&mut s.extra).copied();
        // テーブルの名前はブックで 1 つなので、写しに新しい名前を付ける
        let mut tables: Vec<(Arc<str>, Arc<str>)> = Vec::new();
        for t in Arc::make_mut(&mut s.tables) {
            let taken = |n: &str| {
                crate::tables::find_table(self, n).is_some()
                    || crate::formula::find_name(self, i, n).is_some()
                    || tables.iter().any(|(_, b)| eq_text(b, n))
            };
            let name: Arc<str> = (2..)
                .map(|k| format!("{}_{k}", t.table.name))
                .find(|n| !taken(n))
                .unwrap_or_default()
                .into();
            tables.push((std::mem::replace(&mut t.table.name, name.clone()), name));
        }
        self.renumber(&|t| Some(t + usize::from(t > i)));
        self.sheets.insert(i + 1, s);
        // 写しの中の、自分のシート・テーブルへの参照は写しを指す
        each_formula(self, &|at, _, f| {
            if at != Some(i + 1) {
                return;
            }
            f.map(|e| {
                let e = yy_formula::rename_sheets(e, &|n| {
                    if eq_text(n, &old) {
                        Some(new.clone())
                    } else {
                        (!n.contains(':')).then(|| n.into())
                    }
                });
                let to = |n: &str| {
                    let hit = tables.iter().find(|(a, _)| eq_text(a, n));
                    hit.map(|(_, b)| b.clone())
                };
                yy_formula::map_tables(&e, &|e| match e {
                    Expr::Table(t) => Some(Expr::Table(Arc::new(TableRef {
                        table: Some(to(t.table.as_deref()?)?),
                        ..(**t).clone()
                    }))),
                    Expr::Name(n) => to(n).map(Expr::Name),
                    _ => None,
                })
            });
        });
        self.copy_slicers(i, i + 1);
        self.touch_all();
    }

    fn map_sheets(&mut self, map: &(dyn Fn(&str) -> Option<Arc<str>> + Sync)) {
        each_formula(self, &|_, _, f| {
            f.map(|e| {
                yy_formula::rename_sheets(e, &|s| {
                    // ほかのブックのシート
                    if s.starts_with('[') {
                        return Some(s.into());
                    }
                    map(s)
                })
            });
        });
        self.touch_all();
    }

    /// シートの番号を付け替える。
    fn renumber(&mut self, map: &dyn Fn(usize) -> Option<usize>) {
        for s in &mut self.sheets {
            if s.formulas.moves.is_empty() {
                continue;
            }
            let moves = Arc::make_mut(&mut s.formulas.moves);
            moves.retain(|_, (t, _)| match map(*t) {
                Some(n) => {
                    *t = n;
                    true
                }
                None => false,
            });
        }
    }

    fn touch_all(&mut self) {
        self.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
    }
}

#[cfg(test)]
mod tests {
    use crate::Context;
    use crate::sheet::{Document, Sheet, Workbook};
    use crate::value::Value;
    use std::sync::Arc;

    fn doc(ctx: &Arc<Context>, cells: &[(&str, u64, u32, &str)]) -> Document {
        let mut b = Workbook {
            sheets: ["一", "二", "三"].map(Sheet::new).into(),
            ..Workbook::default()
        };
        for &(s, r, c, t) in cells {
            let s = b.sheets.iter_mut().find(|x| &*x.name == s).unwrap();
            if t.starts_with('=') {
                s.set_formula(ctx, r, c, t).unwrap();
            } else {
                s.set(ctx, r, c, Value::Number(t.parse().unwrap())).unwrap();
            }
        }
        crate::formula::recalc(&mut b, ctx);
        Document::with_book(ctx.clone(), b)
    }

    fn text(d: &Document, s: usize, r: u64, c: u32) -> String {
        d.book.sheets[s].formula_at(r, c).unwrap().text.to_string()
    }

    fn value(d: &Document, s: usize, r: u64, c: u32) -> String {
        let v = d.book.sheets[s].get(&d.ctx, r, c).unwrap();
        v.general_text()
    }

    #[test]
    fn renames_and_removes_sheets_with_their_references() {
        let ctx = Context::new(1 << 24, std::env::temp_dir());
        let mut d = doc(
            &ctx,
            &[
                ("一", 0, 0, "1"),
                ("二", 0, 0, "2"),
                ("三", 0, 0, "3"),
                ("一", 0, 1, "=二!A1*10"),
                ("一", 1, 1, "=SUM(一:三!A1)"),
                ("三", 0, 1, "=一!A1+A1"),
            ],
        );
        d.edit(|b, _| {
            b.rename_sheet(1, "売 上");
            Ok(())
        })
        .unwrap();
        assert_eq!(text(&d, 0, 0, 1), "='売 上'!A1*10");
        assert_eq!(value(&d, 0, 0, 1), "20");
        d.edit(|b, _| {
            b.rename_sheet(0, "先頭");
            Ok(())
        })
        .unwrap();
        assert_eq!(text(&d, 0, 1, 1), "=SUM(先頭:三!A1)");
        d.edit(|b, _| {
            b.remove_sheet(0);
            Ok(())
        })
        .unwrap();
        assert_eq!(text(&d, 1, 0, 1), "=#REF!+A1");
        assert_eq!(value(&d, 1, 0, 1), "#REF!");
        d.undo();
        d.edit(|b, _| {
            b.remove_sheet(2);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            text(&d, 0, 1, 1),
            "=SUM(先頭:売 上!A1)".replace("先頭:売 上", "'先頭:売 上'")
        );
        assert_eq!(value(&d, 0, 1, 1), "3");
    }

    #[test]
    fn moves_and_copies_sheets() {
        let ctx = Context::new(1 << 24, std::env::temp_dir());
        let mut d = doc(
            &ctx,
            &[
                ("一", 0, 0, "1"),
                ("二", 0, 0, "2"),
                ("一", 0, 1, "=一!A1+二!A1"),
            ],
        );
        d.edit(|b, _| {
            b.move_sheet(0, 2);
            b.copy_sheet(2);
            Ok(())
        })
        .unwrap();
        let names: Vec<_> = d.book.sheets.iter().map(|s| s.name.to_string()).collect();
        assert_eq!(names, ["二", "三", "一", "一 (2)"]);
        assert_eq!(text(&d, 3, 0, 1), "='一 (2)'!A1+二!A1");
        d.edit(|b, ctx| b.sheets[3].set(ctx, 0, 0, Value::Number(5.0)))
            .unwrap();
        assert_eq!(
            (value(&d, 2, 0, 1), value(&d, 3, 0, 1)),
            ("3".into(), "7".into())
        );
        // 名前の決まり
        assert!(d.book.sheet_name_error("三", Some(1)).is_none());
        for bad in ["", " ", "a/b", "[x]", "'a", "二", &"あ".repeat(32)] {
            assert!(d.book.sheet_name_error(bad, None).is_some(), "{bad}");
        }
        let long = "あ".repeat(31);
        d.book.sheets[0].name = long.as_str().into();
        d.book.copy_sheet(0);
        assert_eq!(&*d.book.sheets[1].name, format!("{} (2)", "あ".repeat(27)));
    }
}

//! セルの範囲の写しと移動（コピー・切り取りと貼り付け）。

use crate::Context;
use crate::autofill::Range4;
use crate::extra::{Check, Extra, Hyper, Sparks};
use crate::formula::{Formula, Spot, each_formula};
use crate::sheet::{Sheet, Workbook};
use crate::style::{Rect, Style};
use crate::value::Value;
use std::collections::HashSet;
use std::io;
use std::sync::Arc;
use yy_formula::{Area, AreaKind, Expr, Ref, eq_text};

/// 貼り付けるもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// 値・式・書式・結合
    All,
    /// 値だけ（式は計算した値にする）
    Values,
    /// 書式・結合だけ
    Formats,
    /// 値と式
    Contents,
}

/// 写す元と先。
struct Job<'a> {
    from: &'a Sheet,
    src: Range4,
    to: usize,
    dst: Range4,
    what: What,
}

/// これより行の多い、1 行だけの元の写しは、共有式も使って下へ広げる。
const DOWN_MIN: u64 = 16;

impl Sheet {
    /// `src` の中の、式からあふれた値のセル（その式のセルも `src` の中にあるもの）。
    fn spilled_in(&self, src: &Range4) -> HashSet<(u64, u32)> {
        let mut out = HashSet::new();
        for (&(r, c), &(h, w)) in self.formulas.spills.range((src.0, 0)..=(src.2, u32::MAX)) {
            if (src.1..=src.3).contains(&c) {
                for row in r..=(r + h - 1).min(src.2) {
                    out.extend((c..=(c + w - 1).min(src.3)).map(|c| (row, c)));
                }
                out.remove(&(r, c));
            }
        }
        out
    }
}

impl Sheet {
    /// 範囲のメモ・入力規則・リンク・スパークラインを消す。
    fn drop_extra(&mut self, area: &Rect) {
        if !self.extra.has_cells() {
            return;
        }
        let x = Arc::make_mut(&mut self.extra);
        x.clear_cells(area, true);
        for s in &mut x.sparks {
            s.list.retain(|l| !area.contains(l.1.0, l.1.1));
        }
        x.sparks.retain(|s| !s.list.is_empty());
    }

    /// `from` の `src` のメモ・入力規則・リンク・スパークラインを、`dst` にくり返して写す。
    fn put_extra(&mut self, from: &Sheet, src: Range4, dst: Range4) {
        let area = Rect::new(src.0, src.1, src.2, src.3);
        let to = Rect::new(dst.0, dst.1, dst.2, dst.3);
        let f = &from.extra;
        let any = |x: &Extra, a: &Rect| {
            x.notes.keys().any(|k| a.contains(k.0, k.1))
                || x.links
                    .iter()
                    .filter_map(|l| l.range)
                    .any(|r| r.intersects(a))
                || x.checks
                    .iter()
                    .flat_map(|c| &c.ranges)
                    .any(|r| r.intersects(a))
                || x.sparks
                    .iter()
                    .flat_map(|s| &s.list)
                    .any(|l| a.contains(l.1.0, l.1.1))
        };
        if !any(f, &area) && !any(&self.extra, &to) {
            return;
        }
        self.drop_extra(&to);
        let x = Arc::make_mut(&mut self.extra);
        let (h, w) = (src.2 - src.0 + 1, src.3 - src.1 + 1);
        // 1 行・1 列だけの元は、写す先まで伸ばす（同じ規則を数えきれないほど作らない）
        let stretch = |r: Rect| -> Option<Rect> {
            let a = Rect {
                top: r.top.max(area.top),
                left: r.left.max(area.left),
                bottom: r.bottom.min(area.bottom),
                right: r.right.min(area.right),
            };
            (a.top <= a.bottom && a.left <= a.right).then_some(a)
        };
        let tiles = |r: Rect| -> Vec<Rect> {
            let full = (
                r.top == src.0 && r.bottom == src.2,
                r.left == src.1 && r.right == src.3,
            );
            let rows: Vec<(u64, u64)> = if full.0 {
                vec![(dst.0, dst.2)]
            } else {
                (dst.0..=dst.2)
                    .step_by(h as usize)
                    .take(MAX_TILES)
                    .map(|t| (t + r.top - src.0, (t + r.bottom - src.0).min(dst.2)))
                    .filter(|x| x.0 <= dst.2)
                    .collect()
            };
            let cols: Vec<(u32, u32)> = if full.1 {
                vec![(dst.1, dst.3)]
            } else {
                (dst.1..=dst.3)
                    .step_by(w as usize)
                    .map(|t| (t + r.left - src.1, (t + r.right - src.1).min(dst.3)))
                    .filter(|x| x.0 <= dst.3)
                    .collect()
            };
            rows.iter()
                .flat_map(|r| cols.iter().map(|c| Rect::new(r.0, c.0, r.1, c.1)))
                .take(MAX_TILES)
                .collect()
        };
        for l in &f.links {
            for r in l.range.and_then(stretch).map(tiles).unwrap_or_default() {
                x.links.push(Hyper {
                    range: Some(r),
                    ..l.clone()
                });
            }
        }
        for c in &f.checks {
            let ranges: Vec<Rect> = c.ranges.iter().filter_map(|r| stretch(*r)).collect();
            let ranges: Vec<Rect> = ranges.into_iter().flat_map(tiles).collect();
            if ranges.is_empty() {
                continue;
            }
            // 規則の式は、写した先の左上から見たものにする
            let (a, b) = (c.origin(), crate::cond::origin_of(&ranges));
            let own = (a.0.max(area.top), a.1.max(area.left));
            let (dr, dc) = (b.0 as i64 - own.0 as i64, i64::from(b.1) - i64::from(own.1));
            let moved = |f: &Option<Formula>| {
                f.as_ref().map(|f| {
                    let e = crate::cond::shift_wrapped(
                        &f.expr,
                        own.0 as i64 - a.0 as i64 + dr,
                        i64::from(own.1) - i64::from(a.1) + dc,
                    );
                    Formula::from_expr(e)
                })
            };
            x.checks.push(Check {
                ranges,
                a: moved(&c.a),
                b: moved(&c.b),
                ..c.clone()
            });
        }
        let cells = |k: (u64, u32)| tiles_of(k, src, dst, (h, w));
        for (k, n) in &f.notes {
            if area.contains(k.0, k.1) {
                for at in cells(*k) {
                    x.notes.insert(at, n.clone());
                }
            }
        }
        for s in &f.sparks {
            let mut list = Vec::new();
            for (data, k) in s.list.iter().filter(|l| area.contains(l.1.0, l.1.1)) {
                for at in cells(*k) {
                    let data = data.as_ref().map(|f| {
                        let (dr, dc) = (at.0 as i64 - k.0 as i64, i64::from(at.1) - i64::from(k.1));
                        Formula::from_expr(yy_formula::shift_by(&f.expr, dr, dc))
                    });
                    list.push((data, at));
                }
            }
            if !list.is_empty() {
                x.sparks.push(Sparks { list, ..s.clone() });
            }
        }
    }
}

/// 写して増やすメモ・規則の範囲の数の上限。
const MAX_TILES: usize = 10_000;

/// `src` の中のセル `k` を、`dst` にくり返した位置。
fn tiles_of(k: (u64, u32), src: Range4, dst: Range4, (h, w): (u64, u32)) -> Vec<(u64, u32)> {
    let mut out = Vec::new();
    for t in (dst.0..=dst.2).step_by(h as usize) {
        for l in (dst.1..=dst.3).step_by(w as usize) {
            let at = (t + k.0 - src.0, l + k.1 - src.1);
            if at.0 <= dst.2 && at.1 <= dst.3 && out.len() < MAX_TILES {
                out.push(at);
            }
        }
    }
    out
}

impl Workbook {
    /// `from`（コピーしたときのシート）の `src` を、シート `to` の `dst` に貼り付ける（`dst` が大きければ
    /// 繰り返す）。
    pub fn paste(
        &mut self,
        ctx: &Context,
        from: &Sheet,
        src: Range4,
        to: usize,
        dst: Range4,
        what: What,
    ) -> io::Result<()> {
        let job = Job {
            from,
            src,
            to,
            dst,
            what,
        };
        self.put(ctx, job, &|e, dr, dc| yy_formula::shift_by(e, dr, dc))
    }

    fn put(
        &mut self,
        ctx: &Context,
        job: Job<'_>,
        expr: &dyn Fn(&Expr, i64, i64) -> Expr,
    ) -> io::Result<()> {
        let Job {
            from,
            src,
            to,
            dst,
            what,
        } = job;
        let (h, w) = (src.2 - src.0 + 1, src.3 - src.1 + 1);
        let s = &mut self.sheets[to];
        let origin = |r: u64, c: u32| (src.0 + (r - dst.0) % h, src.1 + (c - dst.1) % w);
        let all = matches!(what, What::All | What::Formats);
        if all && s.view.rows.is_none() {
            // 結合したセル 1 つに入れるときは、結合を残す（範囲の端で切れる結合は、呼ぶ側が断る）
            let inside = |m: &Rect| {
                m.top >= dst.0 && m.bottom <= dst.2 && m.left >= dst.1 && m.right <= dst.3
            };
            if s.merges.iter().any(inside) {
                Arc::make_mut(&mut s.merges).retain(|m| !inside(m));
            }
        }
        if what != What::Formats {
            s.cut_shared(dst);
            let spilled = from.spilled_in(&src);
            let down = h == 1 && dst.2 - dst.0 >= DOWN_MIN && s.view.rows.is_none();
            let bottom = if down { dst.0 } else { dst.2 };
            for r in dst.0..=bottom {
                for c in dst.1..=dst.3 {
                    let (sr, sc) = origin(r, c);
                    if what != What::Values {
                        if let Some(f) = from.formula_at(sr, sc) {
                            let e =
                                expr(&f.expr, r as i64 - sr as i64, i64::from(c) - i64::from(sc));
                            let text = yy_formula::formula_text(&e);
                            if s.set_formula(ctx, r, c, &text).is_ok() {
                                continue;
                            }
                        } else if spilled.contains(&(from.source_row(sr), sc)) {
                            s.set(ctx, r, c, Value::Empty)?;
                            continue;
                        }
                    }
                    s.set(ctx, r, c, from.get(ctx, sr, sc)?)?;
                    // 文字ごとの書式とふりがな
                    let (a, b) = ((from.source_row(sr), sc), (s.source_row(r), c));
                    if what != What::Values
                        && let Some(x) = from.rich.get(&a)
                    {
                        Arc::make_mut(&mut s.rich).insert(b, x.clone());
                    }
                    if let Some(x) = from.rubies.get(&a) {
                        Arc::make_mut(&mut s.rubies).insert(b, x.clone());
                    }
                }
            }
            if down {
                s.fill_down(ctx, dst.0, dst.2, dst.1, dst.3)
                    .map_err(io::Error::other)?;
            }
        }
        if !all {
            return Ok(());
        }
        if what == What::All && s.view.rows.is_none() && from.view.rows.is_none() {
            s.put_extra(from, src, dst);
        }
        // 書式: 列ごとに同じ書式の続きをまとめ、同じ並びの列もまとめる
        type Runs = Vec<(u64, u64, Style)>;
        let mut cols: Vec<(u32, u32, Runs)> = Vec::new();
        for c in dst.1..=dst.3 {
            let mut runs: Runs = Vec::new();
            for r in dst.0..=dst.2 {
                let (sr, sc) = origin(r, c);
                let (style, r) = (from.style_at(sr, sc), s.source_row(r));
                match runs.last_mut() {
                    Some(l) if l.1 + 1 == r && l.2 == style => l.1 = r,
                    _ => runs.push((r, r, style)),
                }
            }
            match cols.last_mut() {
                Some(l) if l.2 == runs => l.1 = c,
                _ => cols.push((c, c, runs)),
            }
        }
        for (a, b) in s.source_runs(dst.0, dst.2) {
            s.styles.clear(Rect::new(a, dst.1, b, dst.3));
        }
        for (l, r, runs) in cols {
            for (a, b, style) in runs {
                s.styles.set(Rect::new(a, l, b, r), style);
            }
        }
        // 結合
        if s.view.rows.is_some() || from.view.rows.is_some() {
            return Ok(());
        }
        let inside =
            |m: &&Rect| m.top >= src.0 && m.bottom <= src.2 && m.left >= src.1 && m.right <= src.3;
        let merges: Vec<Rect> = from.merges.iter().filter(inside).copied().collect();
        if merges.is_empty() {
            return Ok(());
        }
        let list = Arc::make_mut(&mut s.merges);
        for top in (dst.0..=dst.2).step_by(h as usize) {
            for left in (dst.1..=dst.3).step_by(w as usize) {
                for m in &merges {
                    let (r, c) = (top + m.top - src.0, left + m.left - src.1);
                    let m = Rect::new(r, c, r + m.bottom - m.top, c + m.right - m.left);
                    if m.bottom <= dst.2 && m.right <= dst.3 {
                        list.push(m);
                    }
                }
            }
        }
        Ok(())
    }

    /// シート `from` の `src` を、シート `to` の `at` を左上とする所へ移す。移したセルへの参照も付け替える。
    /// `whole` は列全体・行全体か。
    pub fn move_cells(
        &mut self,
        ctx: &Context,
        from: usize,
        src: Range4,
        whole: (bool, bool),
        to: usize,
        at: (u64, u32),
    ) -> io::Result<()> {
        let old = self.sheets[from].clone();
        let s = &mut self.sheets[from];
        s.clear_cells(ctx, src)?;
        for (a, b) in s.source_runs(src.0, src.2) {
            s.styles.clear(Rect::new(a, src.1, b, src.3));
        }
        let area = Rect::new(src.0, src.1, src.2, src.3);
        s.unmerge(&area);
        s.drop_extra(&area);
        let (dr, dc) = (
            at.0 as i64 - src.0 as i64,
            i64::from(at.1) - i64::from(src.1),
        );
        let (names, same) = ((old.name.clone(), self.sheets[to].name.clone()), from == to);
        let (r0, r1) = if whole.0 {
            (0, u64::MAX)
        } else {
            (src.0, src.2)
        };
        let (c0, c1) = if whole.1 {
            (0, u32::MAX)
        } else {
            (src.1, src.3)
        };
        // 移した範囲の中への参照の、移した先（`home` は式のあるシート）
        let moved = |home: Option<usize>, r: &Ref| -> Option<Ref> {
            let hit = match &r.sheet {
                None => home == Some(from),
                Some(n) => eq_text(n, &names.0),
            };
            let a = r.area;
            if !hit || a.r0 < r0 || a.r1 > r1 || a.c0 < c0 || a.c1 > c1 {
                return None;
            }
            let row = |r: u64| {
                if a.kind == AreaKind::Cols {
                    r
                } else {
                    r.saturating_add_signed(dr)
                }
            };
            let col = |c: u32| {
                if a.kind == AreaKind::Rows {
                    c
                } else {
                    c.saturating_add_signed(dc as i32)
                }
            };
            Some(Ref {
                sheet: if same {
                    r.sheet.clone()
                } else if home == Some(to) {
                    None
                } else {
                    Some(names.1.clone())
                },
                area: Area {
                    r0: row(a.r0),
                    r1: row(a.r1),
                    c0: col(a.c0),
                    c1: col(a.c1),
                    ..a
                },
            })
        };
        each_formula(self, &|home, spot, f| {
            f.map(|e| {
                yy_formula::map_refs(e, &|r| {
                    let a = &r.area;
                    let rows = a.kind == AreaKind::Cols || a.abs[0] && a.abs[2];
                    let cols = a.kind == AreaKind::Rows || a.abs[1] && a.abs[3];
                    // 行ごと・セルごとに指す先が変わる参照は、付け替えられない
                    let fixed = match spot {
                        Spot::One => true,
                        Spot::Column => rows,
                        Spot::Area => rows && cols,
                    };
                    if fixed { moved(home, r) } else { None }
                })
            });
        });
        self.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
        let dst = (at.0, at.1, at.0 + (src.2 - src.0), at.1 + (src.3 - src.1));
        let job = Job {
            from: &old,
            src,
            to,
            dst,
            what: What::All,
        };
        self.put(ctx, job, &|e, _, _| {
            yy_formula::map_refs(e, &|r| {
                moved(Some(from), r)
                    .map(|mut x| {
                        if x.sheet.as_ref().is_some_and(|n| eq_text(n, &names.1)) && !same {
                            x.sheet = None;
                        }
                        x
                    })
                    .or_else(|| {
                        // 元のシートに残るセルへの参照
                        (!same && r.sheet.is_none()).then(|| Ref {
                            sheet: Some(names.0.clone()),
                            area: r.area,
                        })
                    })
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::Document;

    fn setup() -> (Arc<Context>, Document) {
        let ctx = Context::new(1 << 24, std::env::temp_dir());
        let mut b = Workbook::default();
        b.sheets.push(Sheet::new("Sheet2"));
        let s = &mut b.sheets[0];
        for (r, v) in [(0, 1.0), (1, 2.0), (2, 3.0)] {
            s.set(&ctx, r, 0, Value::Number(v)).unwrap();
        }
        s.set_formula(&ctx, 0, 1, "=A1*$A$2").unwrap();
        s.set_formula(&ctx, 0, 3, "=SUM(A1:B1)").unwrap();
        s.styles.set(Rect::new(0, 1, 0, 1), bold());
        crate::formula::recalc(&mut b, &ctx);
        (ctx.clone(), Document::with_book(ctx, b))
    }

    fn bold() -> Style {
        Style {
            bold: Some(true),
            ..Style::default()
        }
    }

    fn text(d: &Document, s: usize, r: u64, c: u32) -> String {
        let s = &d.book.sheets[s];
        s.formula_at(r, c)
            .map(|f| f.text.to_string())
            .unwrap_or_else(|| s.get(&d.ctx, r, c).unwrap().general_text())
    }

    #[test]
    fn pastes_formulas_values_and_formats() {
        let (_, mut d) = setup();
        let from = d.book.sheets[0].clone();
        let b1 = (0, 1, 0, 1);
        d.edit(|b, c| b.paste(c, &from, b1, 0, (1, 1, 2, 1), What::All))
            .unwrap();
        assert_eq!(text(&d, 0, 1, 1), "=A2*$A$2");
        assert_eq!(text(&d, 0, 2, 1), "=A3*$A$2");
        assert_eq!(d.book.sheets[0].style_at(2, 1), bold());
        d.edit(|b, c| b.paste(c, &from, b1, 1, (0, 0, 0, 0), What::Values))
            .unwrap();
        assert_eq!(text(&d, 1, 0, 0), "2");
        assert!(d.book.sheets[1].style_at(0, 0).is_empty());
        d.edit(|b, c| b.paste(c, &from, b1, 1, (4, 4, 5, 5), What::Formats))
            .unwrap();
        assert_eq!(d.book.sheets[1].style_at(5, 5), bold());
        assert_eq!(d.book.sheets[1].styles.layers().len(), 1);
        // 1 行を多くの行へ
        d.edit(|b, c| b.paste(c, &from, b1, 0, (0, 1, 999, 1), What::All))
            .unwrap();
        assert_eq!(text(&d, 0, 999, 1), "=A1000*$A$2");
        assert_eq!(d.book.sheets[0].formulas.shared.len(), 1);
    }

    #[test]
    fn moving_cells_keeps_formulas_and_updates_references() {
        let (_, mut d) = setup();
        // 同じシートの中（重なる範囲）
        d.edit(|b, c| b.move_cells(c, 0, (0, 0, 0, 1), (false, false), 0, (0, 1)))
            .unwrap();
        assert_eq!(text(&d, 0, 0, 1), "1");
        assert_eq!(text(&d, 0, 0, 2), "=B1*$A$2");
        assert_eq!(text(&d, 0, 0, 3), "=SUM(B1:C1)");
        assert_eq!(text(&d, 0, 0, 0), "");
        assert_eq!(d.book.sheets[0].style_at(0, 2), bold());
        assert!(d.book.sheets[0].style_at(0, 1).is_empty());
        d.undo();
        // ほかのシートへ
        d.edit(|b, c| b.move_cells(c, 0, (0, 0, 0, 1), (false, false), 1, (4, 0)))
            .unwrap();
        assert_eq!(text(&d, 1, 4, 1), "=A5*Sheet1!$A$2");
        assert_eq!(text(&d, 0, 0, 3), "=SUM(Sheet2!A5:B5)");
        let v = d.book.sheets[0].get(&d.ctx, 0, 3).unwrap();
        assert_eq!(v, Value::Number(3.0));
    }

    #[test]
    fn notes_checks_and_links_follow_the_cells() {
        let (_, mut d) = setup();
        d.edit(|b, _| {
            let x = Arc::make_mut(&mut b.sheets[0].extra);
            x.notes.insert((1, 0), Arc::default());
            x.checks.push(Check {
                ranges: vec![Rect::new(0, 0, 9, 0)],
                a: Some(Formula::parse("=B1").unwrap()),
                ..Check::default()
            });
            x.links.push(Hyper {
                range: Some(Rect::new(1, 0, 1, 0)),
                target: "https://example.com/".into(),
                ..Hyper::default()
            });
            Ok(())
        })
        .unwrap();
        let from = d.book.sheets[0].clone();
        d.edit(|b, c| b.paste(c, &from, (1, 0, 2, 0), 0, (4, 3, 7, 3), What::All))
            .unwrap();
        let x = &d.book.sheets[0].extra;
        assert!(x.notes.contains_key(&(4, 3)) && x.notes.contains_key(&(6, 3)));
        assert_eq!(x.notes.len(), 3);
        assert!(x.link_at(6, 3).is_some() && x.link_at(5, 3).is_none());
        let c = x.check_at(7, 3).unwrap();
        assert_eq!(c.ranges, [Rect::new(4, 3, 7, 3)]);
        assert_eq!(&*c.a.as_ref().unwrap().text, "=E5");
        d.edit(|b, c| b.move_cells(c, 0, (1, 0, 1, 0), (false, false), 1, (0, 0)))
            .unwrap();
        let x = &d.book.sheets[0].extra;
        assert!(x.check_at(1, 0).is_none() && x.check_at(2, 0).is_some());
        assert!(!x.notes.contains_key(&(1, 0)) && x.link_at(1, 0).is_none());
        let y = &d.book.sheets[1].extra;
        assert!(y.notes.contains_key(&(0, 0)) && y.link_at(0, 0).is_some());
    }

    #[test]
    fn copies_merges_and_skips_spilled_values() {
        let (_, mut d) = setup();
        d.edit(|b, c| {
            b.sheets[1].set_formula(c, 0, 0, "=SEQUENCE(2)").unwrap();
            b.sheets[1].merge(c, Rect::new(0, 2, 1, 3))
        })
        .unwrap();
        let from = d.book.sheets[1].clone();
        d.edit(|b, c| b.paste(c, &from, (0, 0, 1, 3), 1, (4, 0, 7, 3), What::All))
            .unwrap();
        let s = &d.book.sheets[1];
        assert_eq!(s.merges.len(), 3);
        assert_eq!(s.get(&d.ctx, 5, 0).unwrap(), Value::Number(2.0));
        assert!(s.formula_at(6, 0).is_some());
    }
}

//! ピボットテーブルの見た目（見出し・小計・総計の色と罫線）。
//!
//! Excel に組み込みの 84 種類は `styles.txt` に持つ（Excel の `TableStyleElements` から取り出したもの。
//! 書き方は `table_styles.txt` と同じ）。セルに付けた書式は、この見た目の上に重ねる。

use std::sync::Arc;

use super::Pivot;
use super::table::{Kind, Table, VALUES};
use crate::style::{Rect, Style};
use crate::table_look::Part;
use crate::xlsx::Theme;

/// 部分の番号は Excel の `XlTableStyleElementType`。
const PARTS: usize = 28;

/// 行・列の役割。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    Item,
    /// 小計（段）
    Sub(usize),
    /// 中を持つ項目（段）
    Head(usize),
    Grand,
    Blank,
}

/// 1 つのピボットテーブルの見た目。
#[derive(Clone, Debug)]
pub struct PivotLook {
    pub area: Rect,
    /// ページの項目（名前と値の 2 列）
    pub pages: Option<Rect>,
    head: u64,
    labels: u32,
    rows: Vec<Role>,
    cols: Vec<Role>,
    on: [bool; 4],
    parts: Arc<Vec<Option<Part>>>,
}

/// 組み込みの見た目。
fn builtin(name: &str, theme: &Theme) -> Option<Vec<Option<Part>>> {
    let key = name.strip_prefix("PivotStyle")?;
    let mut out: Vec<Option<Part>> = vec![None; PARTS];
    let mut found = false;
    for l in include_str!("styles.txt").lines() {
        let mut f = l.split('|');
        if f.next() != Some(key) {
            continue;
        }
        found = true;
        let i = f.next().and_then(|i| i.parse::<usize>().ok());
        if let Some(p) = i.and_then(|i| out.get_mut(i)) {
            *p = Part::parse(f, theme);
        }
    }
    found.then_some(out)
}

impl PivotLook {
    pub fn new(p: &Pivot, theme: &Theme) -> Option<PivotLook> {
        let t = p.table()?;
        let parts = t.style.as_deref().and_then(|n| builtin(n, theme))?;
        Some(PivotLook::of(&t, parts))
    }

    fn of(t: &Table, parts: Vec<Option<Part>>) -> PivotLook {
        let last = t.rows.iter().rposition(|f| *f != VALUES);
        let soft = |level: usize| match t.rows.get(level).map(|f| usize::try_from(*f)) {
            Some(Ok(f)) => t.fields[f].outline,
            _ => false,
        };
        let role = |l: &super::Line, rows: bool| match l.kind {
            Kind::Grand => Role::Grand,
            Kind::Blank => Role::Blank,
            Kind::Sub(_) => Role::Sub(l.same as usize),
            Kind::Data => {
                let level = (l.same as usize + l.xs.len()).saturating_sub(1);
                // 中のない項目は、ふつうの行と同じ
                match rows && l.xs.len() == 1 && soft(level) && last.is_some_and(|e| level < e) {
                    true => Role::Head(level),
                    false => Role::Item,
                }
            }
        };
        let mut head = t.head;
        if t.rows.is_empty() && t.cols.is_empty() && t.values.is_empty() {
            head = 0;
        }
        PivotLook {
            area: t.area,
            pages: (!t.pages.is_empty()).then(|| {
                let w = t.whole();
                Rect::new(w.top, w.left, t.area.top.saturating_sub(2), w.left + 1)
            }),
            head,
            labels: t.labels,
            rows: t.row_lines.iter().map(|l| role(l, true)).collect(),
            cols: t.col_lines.iter().map(|l| role(l, false)).collect(),
            on: t.style_on,
            parts: Arc::new(parts),
        }
    }

    /// セルの書式（範囲の外なら `None`）。
    pub fn at(&self, row: u64, col: u32) -> Option<Style> {
        let mut out = Style::default();
        let cell = (row, col);
        let has = |r: &Rect| (r.top..=r.bottom).contains(&row) && (r.left..=r.right).contains(&col);
        if let Some(p) = self.pages.filter(has) {
            let part = if col == p.left { 26 } else { 27 };
            self.add(&mut out, part, (p.top, col, p.bottom, col), cell);
            return Some(out);
        }
        if !has(&self.area) || self.head == 0 {
            return None;
        }
        let a = &self.area;
        let [row_heads, col_heads, row_stripes, col_stripes] = self.on;
        self.add(&mut out, 0, (a.top, a.left, a.bottom, a.right), cell);
        let body = a.top + self.head;
        let first = a.left + self.labels;
        let r = row
            .checked_sub(body)
            .and_then(|r| self.rows.get(r as usize));
        let c = col
            .checked_sub(first)
            .and_then(|c| self.cols.get(c as usize));
        let size = |p: usize| self.parts[p].as_ref().map_or(1, |p| p.size.max(1));
        if row >= body && r != Some(&Role::Grand) {
            if col_stripes && col >= first {
                let (x, y) = (size(7), size(8));
                let k = (col - first) % (x + y);
                let at = col - k;
                let (part, l, n) = if k < x { (7, at, x) } else { (8, at + x, y) };
                let right = (l + n - 1).min(a.right);
                self.add(&mut out, part, (body, l, a.bottom, right), cell);
            }
            if row_stripes {
                let (x, y) = (u64::from(size(5)), u64::from(size(6)));
                let k = (row - body) % (x + y);
                let at = row - k;
                let (part, t, n) = if k < x { (5, at, x) } else { (6, at + x, y) };
                let end = (t + n - 1).min(a.bottom);
                self.add(&mut out, part, (t, a.left, end, a.right), cell);
            }
        }
        if row_heads && col < first {
            self.add(&mut out, 3, (a.top, a.left, a.bottom, first - 1), cell);
        }
        if col_heads && row < body {
            self.add(&mut out, 1, (a.top, a.left, body - 1, a.right), cell);
        }
        let step = |p: usize, level: usize| p + level.min(2);
        if col_heads && let Some(Role::Sub(l)) = c {
            self.add(&mut out, step(13, *l), (a.top, col, a.bottom, col), cell);
        }
        match r {
            Some(Role::Blank) => self.add(&mut out, 19, (row, a.left, row, a.right), cell),
            Some(Role::Sub(l)) if row_heads => {
                self.add(&mut out, step(16, *l), (row, a.left, row, a.right), cell);
            }
            Some(Role::Head(l)) if row_heads => {
                self.add(&mut out, step(23, *l), (row, a.left, row, a.right), cell);
            }
            _ => {}
        }
        if col_heads && c == Some(&Role::Grand) {
            self.add(&mut out, 4, (a.top, col, a.bottom, col), cell);
        }
        if row_heads && r == Some(&Role::Grand) {
            self.add(&mut out, 2, (row, a.left, row, a.right), cell);
        }
        Some(out)
    }

    fn add(&self, out: &mut Style, part: usize, r: (u64, u32, u64, u32), cell: (u64, u32)) {
        if let Some(p) = &self.parts[part] {
            p.put(out, r, cell);
        }
    }
}

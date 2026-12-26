//! テーブルの見た目（見出し・縞・集計行の色と罫線）。
//!
//! Excel に組み込みの 60 種類は、色をテーマの番号と明るさで持つ（`table_styles.txt`。Excel の
//! `TableStyleElements` から取り出したもの）。セルに付けた書式は、この見た目の上に重ねる。

use std::sync::Arc;

use crate::style::{BOTTOM, LEFT, Line, LineStyle, RIGHT, Rgb, Style, TOP};
use crate::tables::TableDef;
use crate::xlsx::Theme;

/// テーブルの部分（後のものほど優先する順）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TablePart {
    Whole,
    ColStripe1,
    ColStripe2,
    RowStripe1,
    RowStripe2,
    LastCol,
    FirstCol,
    Header,
    Total,
    FirstHeaderCell,
    LastHeaderCell,
    FirstTotalCell,
    LastTotalCell,
}

const PARTS: [(TablePart, &str); 13] = [
    (TablePart::Whole, "wholeTable"),
    (TablePart::ColStripe1, "firstColumnStripe"),
    (TablePart::ColStripe2, "secondColumnStripe"),
    (TablePart::RowStripe1, "firstRowStripe"),
    (TablePart::RowStripe2, "secondRowStripe"),
    (TablePart::LastCol, "lastColumn"),
    (TablePart::FirstCol, "firstColumn"),
    (TablePart::Header, "headerRow"),
    (TablePart::Total, "totalRow"),
    (TablePart::FirstHeaderCell, "firstHeaderCell"),
    (TablePart::LastHeaderCell, "lastHeaderCell"),
    (TablePart::FirstTotalCell, "firstTotalCell"),
    (TablePart::LastTotalCell, "lastTotalCell"),
];

impl TablePart {
    pub(crate) fn from_name(n: &str) -> Option<TablePart> {
        PARTS.iter().find(|p| p.1 == n).map(|p| p.0)
    }

    pub(crate) fn name(self) -> &'static str {
        PARTS[self as usize].1
    }
}

/// 部分の書式。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    /// 罫線は、部分の外側の辺
    pub style: Style,
    /// 部分の中の罫線（横・縦）
    pub inner: [Option<Line>; 2],
    /// 縞の幅（行・列の数）
    pub size: u32,
}

/// テーブルの見た目。
#[derive(Clone, Debug, PartialEq)]
pub struct TableLook {
    pub name: Arc<str>,
    parts: [Option<Part>; 13],
}

/// 部分の範囲（上・左・下・右。両端を含む）。
type Region = (u64, u32, u64, u32);

impl TableLook {
    pub(crate) fn new(name: &str) -> TableLook {
        TableLook {
            name: name.into(),
            parts: Default::default(),
        }
    }

    pub(crate) fn set(
        &mut self,
        part: TablePart,
        style: Style,
        inner: [Option<Line>; 2],
        size: u32,
    ) {
        self.parts[part as usize] = Some(Part { style, inner, size });
    }

    pub(crate) fn parts(&self) -> impl Iterator<Item = (TablePart, &Part)> {
        PARTS
            .iter()
            .zip(&self.parts)
            .filter_map(|(p, x)| Some((p.0, x.as_ref()?)))
    }

    /// 組み込みの見た目（`TableStyleMedium2` など）。
    pub fn builtin(name: &str, theme: &Theme) -> Option<TableLook> {
        let key = name.strip_prefix("TableStyle")?;
        let mut out = TableLook::new(name);
        let mut found = false;
        for l in include_str!("table_styles.txt").lines() {
            let mut f = l.split('|');
            if f.next() != Some(key) {
                continue;
            }
            found = true;
            out.element(f, theme);
        }
        found.then_some(out)
    }

    fn element<'a>(&mut self, mut f: impl Iterator<Item = &'a str>, theme: &Theme) -> Option<()> {
        // 番号は Excel の XlTableStyleElementType
        let part = match f.next()? {
            "0" => TablePart::Whole,
            "1" => TablePart::Header,
            "2" => TablePart::Total,
            "3" => TablePart::FirstCol,
            "4" => TablePart::LastCol,
            "5" => TablePart::RowStripe1,
            "6" => TablePart::RowStripe2,
            "7" => TablePart::ColStripe1,
            "8" => TablePart::ColStripe2,
            "9" => TablePart::FirstHeaderCell,
            "10" => TablePart::LastHeaderCell,
            "11" => TablePart::FirstTotalCell,
            "12" => TablePart::LastTotalCell,
            _ => return None,
        };
        let p = Part::parse(f, theme)?;
        self.set(part, p.style, p.inner, p.size);
        Some(())
    }

    /// テーブルの中のセルの書式（`row`・`col` はテーブルの範囲の中）。
    pub fn at(&self, d: &TableDef, row: u64, col: u32) -> Style {
        let t = &d.table;
        let (c0, c1) = (t.c0, t.c1());
        let top = t.r0 + u64::from(t.header);
        let end = t.r1 - u64::from(t.totals && t.r1 > t.r0);
        let mut out = Style::default();
        let mut add = |p: TablePart, r: Region| {
            if let Some(x) = &self.parts[p as usize] {
                x.put(&mut out, r, (row, col));
            }
        };
        let (header, total) = (t.header && row == t.r0, t.totals && row == t.r1);
        add(TablePart::Whole, (t.r0, c0, t.r1, c1));
        let sizes = |a: TablePart, b: TablePart| {
            [a, b].map(|p| self.parts[p as usize].as_ref().map_or(1, |x| x.size.max(1)))
        };
        if !header && !total {
            if d.style.col_stripes {
                let s = sizes(TablePart::ColStripe1, TablePart::ColStripe2);
                let k = (col - c0) % (s[0] + s[1]);
                let start = col - k;
                if k < s[0] {
                    let r = (top, start, end, (start + s[0] - 1).min(c1));
                    add(TablePart::ColStripe1, r);
                } else {
                    let r = (top, start + s[0], end, (start + s[0] + s[1] - 1).min(c1));
                    add(TablePart::ColStripe2, r);
                }
            }
            if d.style.row_stripes {
                let s = sizes(TablePart::RowStripe1, TablePart::RowStripe2).map(u64::from);
                let k = (row - top) % (s[0] + s[1]);
                let start = row - k;
                if k < s[0] {
                    let r = (start, c0, (start + s[0] - 1).min(end), c1);
                    add(TablePart::RowStripe1, r);
                } else {
                    let r = (start + s[0], c0, (start + s[0] + s[1] - 1).min(end), c1);
                    add(TablePart::RowStripe2, r);
                }
            }
        }
        if d.style.last_col && col == c1 {
            add(TablePart::LastCol, (t.r0, c1, t.r1, c1));
        }
        if d.style.first_col && col == c0 {
            add(TablePart::FirstCol, (t.r0, c0, t.r1, c0));
        }
        let cell = (row, col, row, col);
        if header {
            add(TablePart::Header, (row, c0, row, c1));
            if d.style.first_col && col == c0 {
                add(TablePart::FirstHeaderCell, cell);
            }
            if d.style.last_col && col == c1 {
                add(TablePart::LastHeaderCell, cell);
            }
        }
        if total {
            add(TablePart::Total, (row, c0, row, c1));
            if d.style.first_col && col == c0 {
                add(TablePart::FirstTotalCell, cell);
            }
            if d.style.last_col && col == c1 {
                add(TablePart::LastTotalCell, cell);
            }
        }
        out
    }
}

impl Part {
    /// 組み込みの見た目の 1 行（部分の番号のあと）を読む。
    pub(crate) fn parse<'a>(mut f: impl Iterator<Item = &'a str>, theme: &Theme) -> Option<Part> {
        let color = |s: &str| -> Option<Rgb> {
            let (n, tint) = s.split_at(s.find(['+', '-']).unwrap_or(s.len()));
            theme.cell(n.parse().ok()?, tint.parse().unwrap_or(0.0))
        };
        let mut style = Style {
            fill: color(f.next()?),
            bold: (f.next()? == "b").then_some(true),
            color: color(f.next()?),
            ..Style::default()
        };
        let mut lines = [None; 6];
        for (l, s) in lines.iter_mut().zip(f.next()?.split(',')) {
            let kind = match s.get(..1) {
                Some("t") => LineStyle::Thin,
                Some("m") => LineStyle::Medium,
                Some("k") => LineStyle::Thick,
                Some("d") => LineStyle::Double,
                Some("h") => LineStyle::Hair,
                _ => continue,
            };
            *l = color(&s[1..]).map(|color| Line { style: kind, color });
        }
        style.border = [lines[0], lines[1], lines[2], lines[3]];
        Some(Part {
            style,
            inner: [lines[4], lines[5]],
            size: f.next()?.parse().unwrap_or(1),
        })
    }

    pub(crate) fn put(&self, out: &mut Style, (t, l, b, r): Region, (row, col): (u64, u32)) {
        let [h, v] = self.inner;
        let mut s = self.style.clone();
        for (side, edge, inner) in [
            (TOP, row == t, h),
            (BOTTOM, row == b, h),
            (LEFT, col == l, v),
            (RIGHT, col == r, v),
        ] {
            if !edge {
                s.border[side] = inner;
            }
        }
        out.apply(&s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_builtin_look() {
        let theme = Theme::default();
        let mut n = 0;
        for (kind, max) in [("Light", 21), ("Medium", 28), ("Dark", 11)] {
            for i in 1..=max {
                let l = TableLook::builtin(&format!("TableStyle{kind}{i}"), &theme).unwrap();
                assert!(l.parts().count() >= 4, "{}", l.name);
                n += 1;
            }
        }
        assert_eq!(n, 60);
        assert!(TableLook::builtin("TableStyleMedium29", &theme).is_none());
        assert!(TableLook::builtin("自分の", &theme).is_none());
        let l = TableLook::builtin("TableStyleMedium2", &theme).unwrap();
        let head = l.parts[TablePart::Header as usize].as_ref().unwrap();
        assert_eq!(head.style.fill, Some(0x4472C4));
        assert_eq!(
            (head.style.color, head.style.bold),
            (Some(0xFFFFFF), Some(true))
        );
        let stripe = l.parts[TablePart::RowStripe1 as usize].as_ref().unwrap();
        assert_eq!(stripe.style.fill, Some(0xD9E1F2));
    }
}

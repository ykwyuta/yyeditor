//! テーブルの参照（構造化参照。`表1[金額]`・`[@金額]`・`表1[[#見出し],[品名]:[金額]]`）。
//!
//! 画面では `表1[@金額]`、`.xlsx` の中では `表1[[#This Row],[金額]]` と書く。列の名前の中の `[`・`]`・`#`・
//! `'`・`@` は `'` で打ち消す。

use std::fmt;
use std::sync::Arc;

use crate::eval::Context;
use crate::parse::{Area, AreaKind};
use crate::{Error, eq_text};

/// `[#すべて]`
pub const ALL: u8 = 1;
/// `[#データ]`
pub const DATA: u8 = 2;
/// `[#見出し]`
pub const HEADERS: u8 = 4;
/// `[#集計]`
pub const TOTALS: u8 = 8;
/// `[#この行]`・`@`
pub const THIS_ROW: u8 = 16;

/// 部分の指定（ファイルでの名前・日本語の名前）。
const ITEMS: [(u8, &str, &str); 5] = [
    (ALL, "#All", "#すべて"),
    (HEADERS, "#Headers", "#見出し"),
    (DATA, "#Data", "#データ"),
    (TOTALS, "#Totals", "#集計"),
    (THIS_ROW, "#This Row", "#この行"),
];

/// 部分の名前（`#` から）。
pub(crate) fn item(name: &str) -> Option<u8> {
    ITEMS
        .iter()
        .find(|(_, en, ja)| en.eq_ignore_ascii_case(name.trim()) || *ja == name.trim())
        .map(|x| x.0)
}

/// 指定の組み合わせが正しいか。
pub(crate) fn valid_items(items: u8) -> bool {
    items.count_ones() <= 1 || items == HEADERS | DATA || items == DATA | TOTALS
}

/// 列（終わりの列は `[a]:[b]` のとき）。
pub type Columns = (Arc<str>, Option<Arc<str>>);

/// テーブルの参照。
#[derive(Clone, Debug, PartialEq)]
pub struct TableRef {
    /// テーブルの名前（`None` は式のあるテーブル）
    pub table: Option<Arc<str>>,
    /// 部分（[`ALL`] などの和。0 はデータの行）
    pub items: u8,
    /// 列（終わりの列は `[a]:[b]` のとき）
    pub cols: Option<Columns>,
    /// `.xlsx` の中の書き方で書く
    pub file: bool,
}

impl TableRef {
    /// テーブルのデータの行すべて（`表1`）。
    pub fn data(table: &Arc<str>) -> TableRef {
        TableRef {
            table: Some(table.clone()),
            items: 0,
            cols: None,
            file: false,
        }
    }

    /// 1 つのセルを指すか。
    pub fn is_cell(&self) -> bool {
        matches!(self.items, HEADERS | TOTALS | THIS_ROW) && matches!(self.cols, Some((_, None)))
    }
}

/// テーブル（位置は絞り込みをしないときのもの。見出し・集計の行を含む）。
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub name: Arc<str>,
    pub r0: u64,
    pub c0: u32,
    pub r1: u64,
    pub header: bool,
    pub totals: bool,
    pub columns: Vec<Arc<str>>,
}

impl Table {
    pub fn c1(&self) -> u32 {
        self.c0 + (self.columns.len() as u32).max(1) - 1
    }

    /// データの行（両端を含む）。
    pub fn data(&self) -> (u64, u64) {
        let r0 = self.r0 + u64::from(self.header);
        (r0, self.r1.saturating_sub(u64::from(self.totals)).max(r0))
    }

    pub fn contains(&self, row: u64, col: u32) -> bool {
        (self.r0..=self.r1).contains(&row) && (self.c0..=self.c1()).contains(&col)
    }

    pub fn column(&self, name: &str) -> Option<u32> {
        self.columns
            .iter()
            .position(|c| eq_text(c, name))
            .map(|i| self.c0 + i as u32)
    }

    /// 参照の指す範囲。`row` は式のある行（`None` なら `[#この行]` はデータの行すべて）。
    pub fn area_of(&self, r: &TableRef, row: Option<u64>) -> Result<Area, Error> {
        let (d0, d1) = self.data();
        let (r0, r1) = match r.items {
            ALL => (self.r0, self.r1),
            HEADERS if self.header => (self.r0, self.r0),
            TOTALS if self.totals => (self.r1, self.r1),
            HEADERS | TOTALS => return Err(Error::Ref),
            THIS_ROW => match row {
                None => (d0, d1),
                Some(x) if (d0..=d1).contains(&x) => (x, x),
                Some(_) => return Err(Error::Value),
            },
            x if x == HEADERS | DATA => (self.r0, d1),
            x if x == DATA | TOTALS => (d0, self.r1),
            _ => (d0, d1),
        };
        let (c0, c1) = match &r.cols {
            None => (self.c0, self.c1()),
            Some((a, b)) => {
                let a = self.column(a).ok_or(Error::Ref)?;
                let b = match b {
                    Some(b) => self.column(b).ok_or(Error::Ref)?,
                    None => a,
                };
                (a.min(b), a.max(b))
            }
        };
        Ok(Area {
            r0,
            c0,
            r1,
            c1,
            abs: [true; 4],
            kind: if r0 == r1 && c0 == c1 {
                AreaKind::Cell
            } else {
                AreaKind::Range
            },
        })
    }
}

/// 参照の指すシートと範囲。
pub(crate) fn locate(r: &TableRef, cx: &Context<'_>) -> Result<(usize, Area), Error> {
    let row = (cx.row as i64 + cx.offset).max(0) as u64;
    let (sheet, table) = match &r.table {
        Some(n) => cx.grid.table(n).ok_or(Error::Ref)?,
        None => (
            cx.sheet,
            cx.grid
                .table_at(cx.sheet, row, cx.col)
                .ok_or(Error::Value)?,
        ),
    };
    if r.items == THIS_ROW && sheet != cx.sheet {
        return Err(Error::Value);
    }
    Ok((sheet, table.area_of(r, Some(row))?))
}

/// 列の名前の特別な文字を打ち消す。
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '[' | ']' | '#' | '\'' | '@') {
            out.push('\'');
        }
        out.push(c);
    }
    out
}

impl fmt::Display for TableRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(t) = &self.table {
            f.write_str(t)?;
        }
        let range = |a: &str, b: &Option<Arc<str>>| match b {
            Some(b) => format!("[{}]:[{}]", escape(a), escape(b)),
            None => format!("[{}]", escape(a)),
        };
        let mut items = ITEMS.iter().filter(|x| self.items & x.0 != 0).map(|x| x.1);
        if self.items == THIS_ROW && !self.file {
            return match &self.cols {
                None => f.write_str("[@]"),
                Some((a, None)) if a.chars().all(|c| c.is_alphanumeric() || c == '_') => {
                    write!(f, "[@{a}]")
                }
                Some((a, b)) => write!(f, "[@{}]", range(a, b)),
            };
        }
        match (&self.cols, self.items) {
            // 画面では名前だけにする
            (None, 0) if self.table.is_some() && !self.file => Ok(()),
            (None, 0) => f.write_str("[]"),
            (None, x) if x.count_ones() == 1 => write!(f, "[{}]", items.next().unwrap_or("")),
            // 前後に空白のある名前は、かっこをもう 1 つ付ける
            (Some((a, None)), 0) if a.trim() == &**a => write!(f, "[{}]", escape(a)),
            (cols, _) => {
                let mut parts: Vec<String> = items.map(|x| format!("[{x}]")).collect();
                if let Some((a, b)) = cols {
                    parts.push(range(a, b));
                }
                write!(f, "[{}]", parts.join(","))
            }
        }
    }
}

//! 式の中間の形（後置の記号の並び）を、ファイルの式の書き方に戻す。

use super::ftab::FUNCS;
use super::{Rd, error};
use crate::xlsx::xml::Num;

/// 1 つの式の大きさの上限。
const MAX_CODE: usize = 65_536;
/// 戻した文字列の長さの上限。
const MAX_TEXT: usize = 1 << 20;
/// 名前で呼ぶ関数の番号。
const USER: u16 = 255;

/// テーブルの名前と、列の名前。
pub(super) type TableNames = (String, Vec<String>);

/// 式の中の番号の指すもの。
pub(super) struct Codes<'a> {
    /// `.xlsb`（行・列の番号が大きい）
    pub wide: bool,
    /// 定義された名前（1 から数える）
    pub names: &'a [String],
    /// シートの組の番号 → `'Sheet1'!`（消えていれば `None`）
    pub sheet: &'a dyn Fn(u16) -> Option<String>,
    /// ほかのブック・アドインの名前
    pub outer: &'a dyn Fn(u16, u32) -> Option<String>,
    pub table: &'a dyn Fn(u32) -> Option<&'a TableNames>,
}

/// 共有式・配列数式の本体のある所を指す式なら、その行（`.xls` は列も）。
pub(super) fn points_to(wide: bool, code: &[u8], extra: &[u8]) -> Option<(u32, u32)> {
    let mut r = Rd(code);
    if r.u8()? != 1 {
        return None;
    }
    if wide {
        return Some((r.u32()?, Rd(extra).u32()?));
    }
    Some((r.u16()?.into(), r.u16()?.into()))
}

impl Codes<'_> {
    /// 式の文字列。`base` は、相対の参照の元になるセル。読めない記号があれば `None`。
    pub(super) fn text(&self, code: &[u8], extra: &[u8], base: (u32, u32)) -> Option<String> {
        if code.is_empty() || code.len() > MAX_CODE {
            return None;
        }
        let mut r = Rd(code);
        let mut x = Rd(extra);
        let mut st: Vec<String> = Vec::new();
        let mut size = 0usize;
        while !r.0.is_empty() {
            let t = r.u8()?;
            // 値の種類の印（参照・値・配列）は、文字列には関わらない
            let t = if t >= 0x40 { t & 0x1F | 0x20 } else { t };
            let new = match t {
                0x03..=0x11 => {
                    let b = st.pop()?;
                    let a = st.pop()?;
                    let op = [
                        "+", "-", "*", "/", "^", "&", "<", "<=", "=", ">=", ">", "<>", " ", ",",
                        ":",
                    ][usize::from(t - 3)];
                    format!("{a}{op}{b}")
                }
                0x12 => format!("+{}", st.pop()?),
                0x13 => format!("-{}", st.pop()?),
                0x14 => format!("{}%", st.pop()?),
                0x15 => format!("({})", st.pop()?),
                0x16 => String::new(),
                0x17 => {
                    let s = if self.wide {
                        let n = r.u16()?;
                        r.wide(n.into())?
                    } else {
                        let n = r.u8()?;
                        r.narrow(n.into())?
                    };
                    format!("\"{}\"", s.replace('"', "\"\""))
                }
                0x18 if self.wide => {
                    if r.u8()? != 0x19 {
                        return None;
                    }
                    self.table_ref(&mut r)?
                }
                0x19 => {
                    let (kind, n) = (r.u8()?, r.u16()?);
                    if kind & 0x04 != 0 {
                        // 選ぶ先の表
                        r.take((usize::from(n) + 1) * 2)?;
                    }
                    if kind & 0x10 == 0 {
                        continue;
                    }
                    format!("SUM({})", st.pop()?)
                }
                0x1C => error(r.u8()?).to_owned(),
                0x1D => (if r.u8()? == 0 { "FALSE" } else { "TRUE" }).to_owned(),
                0x1E => r.u16()?.to_string(),
                0x1F => Num(r.f64()?).to_string(),
                0x20 => {
                    r.take(if self.wide { 14 } else { 7 })?;
                    self.array(&mut x)?
                }
                0x21 => {
                    let f = func(r.u16()?)?;
                    call(&mut st, f.1, f.2.try_into().ok()?)?
                }
                0x22 => {
                    let (n, f) = (usize::from(r.u8()?), r.u16()?);
                    if f == USER {
                        let at = st.len().checked_sub(n)?;
                        let name = st.get(at)?.clone();
                        let t = call(&mut st, &name, n.checked_sub(1)?)?;
                        st.pop();
                        t
                    } else {
                        call(&mut st, func(f)?.1, n)?
                    }
                }
                0x23 => {
                    let i = r.u32()? as usize & if self.wide { usize::MAX } else { 0xFFFF };
                    self.names.get(i.checked_sub(1)?)?.clone()
                }
                0x24 | 0x2C => self.point(&mut r, t == 0x2C, base)?,
                0x25 | 0x2D => self.area(&mut r, t == 0x2D, base)?,
                // 計算の途中の範囲の覚え書き（式は後に続く）
                0x26 => {
                    r.take(6)?;
                    let n = if self.wide { x.u32()? } else { x.u16()?.into() } as usize;
                    x.take(n.checked_mul(if self.wide { 16 } else { 8 })?)?;
                    continue;
                }
                0x27 | 0x28 => {
                    r.take(6)?;
                    continue;
                }
                0x29 => {
                    r.take(2)?;
                    continue;
                }
                0x2A => {
                    r.take(if self.wide { 6 } else { 4 })?;
                    "#REF!".to_owned()
                }
                0x2B => {
                    r.take(if self.wide { 12 } else { 8 })?;
                    "#REF!".to_owned()
                }
                0x39 => {
                    let i = r.u16()?;
                    let n = if self.wide {
                        r.u32()?
                    } else {
                        let n = r.u16()?;
                        r.take(2)?;
                        n.into()
                    };
                    (self.outer)(i, n)?
                }
                0x3A..=0x3D => {
                    let sheet = (self.sheet)(r.u16()?);
                    let t = match t {
                        0x3A => self.point(&mut r, false, base)?,
                        0x3B => self.area(&mut r, false, base)?,
                        0x3C => {
                            r.take(if self.wide { 6 } else { 4 })?;
                            "#REF!".to_owned()
                        }
                        _ => {
                            r.take(if self.wide { 12 } else { 8 })?;
                            "#REF!".to_owned()
                        }
                    };
                    match sheet {
                        Some(s) if t != "#REF!" => s + &t,
                        _ => "#REF!".to_owned(),
                    }
                }
                _ => return None,
            };
            size += new.len();
            if size > MAX_TEXT {
                return None;
            }
            st.push(new);
        }
        let out = st.pop()?;
        st.is_empty().then_some(out)
    }

    /// 行・列。`near` は、相対の値が `base` からの差のとき。
    fn spot(&self, row: u32, col: u16, near: bool, base: (u32, u32)) -> (u32, bool, u32, bool) {
        let (rel_c, rel_r) = (col & 0x4000 != 0, col & 0x8000 != 0);
        let mut c = u32::from(col & 0x3FFF);
        let mut r = row;
        if near {
            let (rows, cols) = if self.wide {
                (1_048_576, 16_384)
            } else {
                (65_536, 256)
            };
            if rel_r {
                r = base.0.wrapping_add(row) % rows;
            }
            if rel_c {
                c = base.1.wrapping_add(c) % cols;
            }
        }
        (r, rel_r, c, rel_c)
    }

    fn row(&self, r: &mut Rd<'_>) -> Option<u32> {
        if self.wide {
            r.u32()
        } else {
            r.u16().map(u32::from)
        }
    }

    fn point(&self, r: &mut Rd<'_>, near: bool, base: (u32, u32)) -> Option<String> {
        let row = self.row(r)?;
        let (row, rr, col, rc) = self.spot(row, r.u16()?, near, base);
        Some(format!("{}{}", side_c(col, rc)?, side_r(row, rr)?))
    }

    fn area(&self, r: &mut Rd<'_>, near: bool, base: (u32, u32)) -> Option<String> {
        let (r0, r1) = (self.row(r)?, self.row(r)?);
        let (c0, c1) = (r.u16()?, r.u16()?);
        let (r0, ar, c0, ac) = self.spot(r0, c0, near, base);
        let (r1, br, c1, bc) = self.spot(r1, c1, near, base);
        let (last_r, last_c) = if self.wide {
            (1_048_575, 16_383)
        } else {
            (65_535, 255)
        };
        if r0 == 0 && r1 == last_r {
            return Some(format!("{}:{}", side_c(c0, ac)?, side_c(c1, bc)?));
        }
        if c0 == 0 && c1 == last_c {
            return Some(format!("{}:{}", side_r(r0, ar)?, side_r(r1, br)?));
        }
        Some(format!(
            "{}{}:{}{}",
            side_c(c0, ac)?,
            side_r(r0, ar)?,
            side_c(c1, bc)?,
            side_r(r1, br)?
        ))
    }

    fn array(&self, x: &mut Rd<'_>) -> Option<String> {
        let (rows, cols) = if self.wide {
            let (r, c) = (x.u32()?, x.u32()?);
            (r as usize, c as usize)
        } else {
            let c = usize::from(x.u8()?) + 1;
            (usize::from(x.u16()?) + 1, c)
        };
        if rows == 0 || cols == 0 || rows.checked_mul(cols)? > MAX_CODE {
            return None;
        }
        let mut o = String::from("{");
        for i in 0..rows * cols {
            if i > 0 {
                o.push(if i % cols == 0 { ';' } else { ',' });
            }
            o.push_str(&self.item(x)?);
        }
        o.push('}');
        Some(o)
    }

    fn item(&self, x: &mut Rd<'_>) -> Option<String> {
        let quoted = |s: String| format!("\"{}\"", s.replace('"', "\"\""));
        let truth = |b: u8| (if b == 0 { "FALSE" } else { "TRUE" }).to_owned();
        Some(if self.wide {
            match x.u8()? {
                0 => Num(x.f64()?).to_string(),
                1 => {
                    let n = x.u16()?;
                    quoted(x.wide(n.into())?)
                }
                2 => truth(x.u8()?),
                4 => {
                    let b = x.u8()?;
                    x.take(3)?;
                    error(b).to_owned()
                }
                _ => return None,
            }
        } else {
            match x.u8()? {
                0 => {
                    x.take(8)?;
                    "\"\"".to_owned()
                }
                1 => Num(x.f64()?).to_string(),
                2 => {
                    let n = x.u16()?;
                    quoted(x.narrow(n.into())?)
                }
                k @ (4 | 0x10) => {
                    let b = x.take(8)?[0];
                    if k == 4 {
                        truth(b)
                    } else {
                        error(b).to_owned()
                    }
                }
                _ => return None,
            }
        })
    }

    fn table_ref(&self, r: &mut Rd<'_>) -> Option<String> {
        r.take(2)?;
        let flags = r.u16()?;
        let id = r.u32()?;
        let (a, b) = (r.u16()?, r.u16()?);
        let (name, cols) = (self.table)(id)?;
        let word = |i: u16| {
            let mut o = String::new();
            for c in cols.get(usize::from(i))?.chars() {
                if matches!(c, '[' | ']' | '#' | '\'' | '@') {
                    o.push('\'');
                }
                o.push(c);
            }
            Some(format!("[{o}]"))
        };
        let items: &[&str] = match flags >> 2 & 0x1F {
            0x01 => &["[#All]"],
            0x02 => &["[#Headers]"],
            0x06 => &["[#Headers]", "[#Data]"],
            0x08 => &["[#Totals]"],
            0x0C => &["[#Data]", "[#Totals]"],
            0x10 => &["[#This Row]"],
            0x00 | 0x04 => &[],
            _ => return None,
        };
        let cols = match flags & 3 {
            0 => None,
            1 => Some(word(a)?),
            _ => Some(format!("{}:{}", word(a)?, word(b)?)),
        };
        let one = cols.as_ref().is_some_and(|c| !c.contains("]:["));
        Some(match (items, cols) {
            ([], None) => format!("{name}[]"),
            ([], Some(c)) if one => format!("{name}{c}"),
            ([i], None) => format!("{name}{i}"),
            (_, c) => {
                let mut all: Vec<&str> = items.to_vec();
                all.extend(c.as_deref());
                format!("{name}[{}]", all.join(","))
            }
        })
    }
}

fn side_c(c: u32, rel: bool) -> Option<String> {
    (c < 16_384).then(|| format!("{}{}", if rel { "" } else { "$" }, super::col(c)))
}

fn side_r(r: u32, rel: bool) -> Option<String> {
    (r < 1_048_576).then(|| format!("{}{}", if rel { "" } else { "$" }, r + 1))
}

fn func(id: u16) -> Option<&'static (u16, &'static str, i8)> {
    let k = FUNCS.binary_search_by_key(&id, |f| f.0).ok()?;
    Some(&FUNCS[k])
}

fn call(st: &mut Vec<String>, name: &str, n: usize) -> Option<String> {
    let at = st.len().checked_sub(n)?;
    let args = st.split_off(at);
    Some(format!("{name}({})", args.join(",")))
}

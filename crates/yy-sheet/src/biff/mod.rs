//! 古い形式（`.xls`）とバイナリ形式（`.xlsb`）を開く。
//!
//! 中身を `.xlsx` の部品の XML に直しながら、`.xlsx` を読むところに渡す。値・式・書式・名前の扱いは
//! そちらと同じになる。書き込みはしない。

mod ftab;
mod ptg;

pub(crate) mod xls;
pub(crate) mod xlsb;
mod xlschart;
mod xlsdraw;
mod xlslook;
mod xlsset;

use std::fmt::Write as _;

use crate::xlsx::xml::esc;

/// ふりがなの設定（フォントの番号と、字の種類・配置）。
fn phonetic(font: u32, flags: u16) -> String {
    let kind = pick(
        &[
            "halfwidthKatakana",
            "fullwidthKatakana",
            "Hiragana",
            "noConversion",
        ],
        (flags & 3).into(),
    );
    let align = pick(
        &["noControl", "left", "center", "distributed"],
        (flags >> 2 & 3).into(),
    );
    format!("<phoneticPr fontId=\"{font}\" type=\"{kind}\" alignment=\"{align}\"/>")
}

/// 端を確かめながら読む。
#[derive(Clone, Copy)]
struct Rd<'a>(&'a [u8]);

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    /// `n` 字の UTF-16。
    fn wide(&mut self, n: usize) -> Option<String> {
        let b = self.take(n.checked_mul(2)?)?;
        let w: Vec<u16> = b
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        Some(String::from_utf16_lossy(&w))
    }

    /// 字の数（4 バイト）の付いた文字列（`.xlsb`）。
    fn string(&mut self) -> Option<String> {
        let n = self.u32()?;
        if n == u32::MAX {
            return Some(String::new());
        }
        self.wide(n as usize)
    }

    /// `n` 字の文字列（`.xls`。初めの 1 バイトが、1 字の大きさ）。
    fn narrow(&mut self, n: usize) -> Option<String> {
        if self.u8()? & 1 == 1 {
            return self.wide(n);
        }
        // 上の 1 バイトを省いた UTF-16
        Some(self.take(n)?.iter().map(|b| char::from(*b)).collect())
    }
}

/// 縮めた数。
fn rk(v: u32) -> f64 {
    let n = if v & 2 != 0 {
        f64::from(v as i32 >> 2)
    } else {
        f64::from_bits(u64::from(v & !3) << 32)
    };
    if v & 1 != 0 { n / 100.0 } else { n }
}

/// エラーの番号。
fn error(b: u8) -> &'static str {
    match b {
        0x00 => "#NULL!",
        0x07 => "#DIV/0!",
        0x0F => "#VALUE!",
        0x17 => "#REF!",
        0x1D => "#NAME?",
        0x24 => "#NUM!",
        0x2A => "#N/A",
        0x2B => "#GETTING_DATA",
        _ => "#VALUE!",
    }
}

/// 列の名前。
fn col(c: u32) -> String {
    crate::col_name(c)
}

fn cell(r: u32, c: u32) -> String {
    format!("{}{}", col(c), u64::from(r) + 1)
}

/// 範囲（上・下・左・右）。
fn area(a: [u32; 4]) -> String {
    if (a[0], a[2]) == (a[1], a[3]) {
        return cell(a[0], a[2]);
    }
    format!("{}:{}", cell(a[0], a[2]), cell(a[1], a[3]))
}

fn sound(a: [u32; 4]) -> bool {
    a[0] <= a[1] && a[2] <= a[3] && a[1] < 1_048_576 && a[3] < 16_384
}

/// 文字列（制御文字は `_x000D_` の形にする）。
fn text(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for (i, c) in s.char_indices() {
        // `_x000D_` に見える文字は、そのままだと別の文字になる
        let looks = c == '_' && s[i..].starts_with("_x") && s[i..].chars().nth(6) == Some('_');
        if looks || (c as u32) < 32 && !matches!(c, '\n' | '\t') {
            let _ = write!(o, "_x{:04X}_", c as u32);
        } else if matches!(c, '\u{FFFE}' | '\u{FFFF}') {
            o.push('\u{FFFD}');
        } else {
            o.push(c);
        }
    }
    esc(&o)
}

/// シートの名前を、式の中の書き方にする（`'It''s'!`）。
fn sheet_prefix(book: &str, first: &str, last: &str) -> String {
    let mut n = format!("{book}{first}");
    if first != last {
        let _ = write!(n, ":{last}");
    }
    format!("'{}'!", n.replace('\'', "''"))
}

/// ほかのブック・アプリの名前（記号があれば引用符で囲む）。
fn item(name: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '\\' | '?');
    if name.chars().all(plain) {
        name.to_owned()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

const RELS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

const PATTERNS: [&str; 19] = [
    "none",
    "solid",
    "mediumGray",
    "darkGray",
    "lightGray",
    "darkHorizontal",
    "darkVertical",
    "darkDown",
    "darkUp",
    "darkGrid",
    "darkTrellis",
    "lightHorizontal",
    "lightVertical",
    "lightDown",
    "lightUp",
    "lightGrid",
    "lightTrellis",
    "gray125",
    "gray0625",
];

const LINES: [&str; 14] = [
    "none",
    "thin",
    "medium",
    "dashed",
    "dotted",
    "thick",
    "double",
    "hair",
    "mediumDashed",
    "dashDot",
    "mediumDashDot",
    "dashDotDot",
    "mediumDashDotDot",
    "slantDashDot",
];

const HALIGN: [&str; 8] = [
    "general",
    "left",
    "center",
    "right",
    "fill",
    "justify",
    "centerContinuous",
    "distributed",
];

const VALIGN: [&str; 5] = ["top", "center", "bottom", "justify", "distributed"];

fn pick(list: &[&'static str], i: u32) -> &'static str {
    list.get(i as usize).copied().unwrap_or(list[0])
}

/// 書式の配置と保護（`<xf>` の中身）。
struct Align {
    h: u32,
    v: u32,
    wrap: bool,
    shrink: bool,
    turn: u8,
    indent: u32,
    locked: bool,
    hidden: bool,
}

impl Align {
    fn xml(&self, o: &mut String) {
        let _ = write!(
            o,
            "<alignment horizontal=\"{}\" vertical=\"{}\" textRotation=\"{}\" wrapText=\"{}\" indent=\"{}\" shrinkToFit=\"{}\"/><protection locked=\"{}\" hidden=\"{}\"/>",
            pick(&HALIGN, self.h),
            pick(&VALIGN, self.v),
            self.turn,
            u8::from(self.wrap),
            self.indent,
            u8::from(self.shrink),
            u8::from(self.locked),
            u8::from(self.hidden)
        );
    }
}

/// フォント。
struct Font {
    size: f64,
    bold: bool,
    italic: bool,
    strike: bool,
    script: u16,
    underline: u8,
    family: u8,
    charset: u8,
    scheme: u8,
    name: String,
    /// `<color …/>`
    color: String,
}

impl Font {
    /// `<font>`・`<rPr>` の中身（`name` は、名前の要素の名前）。
    fn xml(&self, name: &str) -> String {
        let mut o = String::new();
        for (on, n) in [
            (self.bold, "b"),
            (self.italic, "i"),
            (self.strike, "strike"),
        ] {
            if on {
                let _ = write!(o, "<{n}/>");
            }
        }
        match self.underline {
            0 => {}
            2 => o.push_str("<u val=\"double\"/>"),
            0x21 => o.push_str("<u val=\"singleAccounting\"/>"),
            0x22 => o.push_str("<u val=\"doubleAccounting\"/>"),
            _ => o.push_str("<u/>"),
        }
        match self.script {
            1 => o.push_str("<vertAlign val=\"superscript\"/>"),
            2 => o.push_str("<vertAlign val=\"subscript\"/>"),
            _ => {}
        }
        let _ = write!(
            o,
            "<sz val=\"{}\"/>{}<{name} val=\"{}\"/><family val=\"{}\"/><charset val=\"{}\"/>",
            self.size,
            self.color,
            esc(&self.name),
            self.family,
            self.charset
        );
        match self.scheme {
            1 => o.push_str("<scheme val=\"major\"/>"),
            2 => o.push_str("<scheme val=\"minor\"/>"),
            _ => {}
        }
        o
    }
}

/// 文字ごとの書式のある文字列（`<si>`・`<is>`・`<text>` の中身）。`runs` は（UTF-16 の位置・フォント）。
fn rich(s: &str, runs: &[(u16, u16)], fonts: &[Font], o: &mut String) {
    let part = |t: &str, o: &mut String| {
        let _ = write!(o, "<t xml:space=\"preserve\">{}</t>", text(t));
    };
    if runs.is_empty() {
        return part(s, o);
    }
    // UTF-16 の位置 → 文字列の位置
    let at = |n: u16| {
        let mut k = 0usize;
        for (i, c) in s.char_indices() {
            if k >= usize::from(n) {
                return i;
            }
            k += c.len_utf16();
        }
        s.len()
    };
    let mut from = 0;
    let mut font = None;
    let ends = runs.iter().map(|r| (at(r.0), Some(r.1)));
    for (end, next) in ends.chain([(s.len(), None)]) {
        if end > from {
            o.push_str("<r>");
            if let Some(f) = font.and_then(|i: u16| fonts.get(usize::from(i))) {
                let _ = write!(o, "<rPr>{}</rPr>", f.xml("rFont"));
            }
            part(&s[from..end], o);
            o.push_str("</r>");
            from = end;
        }
        font = next;
    }
}

/// 入力規則の設定（どちらの形式も同じ番号）。
struct Check {
    flags: u32,
    /// エラーの題・エラー・説明の題・説明
    words: [String; 4],
    formulas: [Option<String>; 2],
    areas: String,
}

impl Check {
    fn xml(&self, o: &mut String) {
        const KINDS: [&str; 8] = [
            "none",
            "whole",
            "decimal",
            "list",
            "date",
            "time",
            "textLength",
            "custom",
        ];
        const OPS: [&str; 8] = [
            "between",
            "notBetween",
            "equal",
            "notEqual",
            "greaterThan",
            "lessThan",
            "greaterThanOrEqual",
            "lessThanOrEqual",
        ];
        let f = self.flags;
        let on = |b: u32| u8::from(f >> b & 1 == 1);
        let _ = write!(
            o,
            "<dataValidation type=\"{}\" errorStyle=\"{}\" operator=\"{}\" allowBlank=\"{}\" showDropDown=\"{}\" showInputMessage=\"{}\" showErrorMessage=\"{}\"",
            pick(&KINDS, f & 15),
            pick(&["stop", "warning", "information"], f >> 4 & 7),
            pick(&OPS, f >> 20 & 15),
            on(8),
            on(9),
            on(18),
            on(19)
        );
        let names = ["errorTitle", "error", "promptTitle", "prompt"];
        for (n, w) in names.iter().zip(&self.words) {
            // 前の版の `.xls` は、ないことを空の 1 字で表す
            if !w.is_empty() && w != "\0" {
                let _ = write!(o, " {n}=\"{}\"", text(w).replace('\n', "_x000a_"));
            }
        }
        let _ = write!(o, " sqref=\"{}\">", self.areas);
        for (i, t) in self.formulas.iter().enumerate() {
            if let Some(t) = t {
                // 一覧の区切りは、`.xls` では 0 の字
                let t = t.replace('\0', ",");
                let _ = write!(o, "<formula{0}>{1}</formula{0}>", i + 1, esc(&t));
            }
        }
        o.push_str("</dataValidation>");
    }
}

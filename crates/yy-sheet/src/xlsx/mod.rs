//! Excel のファイル（`.xlsx`・`.xlsm`）の読み書き。
//!
//! 外のライブラリには頼らず、ZIP（[`zip`]）と XML（[`xml`]）を小さく持つ。シートの XML は順に読んで、
//! セルの少ないシートは自由なセルに、多いシートは列（チャンク）に入れる。式は保存されていた値を
//! そのまま結果にし、計算できない式（未対応の関数など）も式と値を残す（[`crate::formula::Kept`]）。
//!
//! yysheet にないもの（結合セル・条件付き書式・画像など）は読まない。何を読まなかったかは
//! [`Loaded::lost`] で返すので、上書きの前に利用者に知らせる。

mod draw;
mod parts;
mod read;
mod sheet;
mod styles;
mod write;
mod xml;
mod zip;

#[cfg(test)]
mod tests;

pub use read::open;
pub use write::{Report, save};

/// Excel の行・列の数。
pub const MAX_ROWS: u64 = 1_048_576;
pub const MAX_COLS: u32 = 16_384;

/// 進みを知らせる（済んだ量, 全体）。`false` を返したら中止する。
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64) -> bool;

/// 読んだもの。
#[derive(Debug)]
pub struct Loaded {
    pub book: crate::Workbook,
    /// 読まなかったもの（保存すると失われるもの。「結合セル」など）
    pub lost: Vec<String>,
    /// 計算できず、保存されていた値のままにした式の数
    pub kept: u64,
    /// マクロを含むファイル（`.xlsm`）
    pub macros: bool,
}

fn cancelled() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Interrupted, "中止しました")
}

/// 失われるものの一覧（名前と数。現れた順）。
#[derive(Debug, Default)]
struct Lost(Vec<(&'static str, u64)>);

impl Lost {
    fn add(&mut self, what: &'static str) {
        self.add_n(what, 1);
    }

    fn add_n(&mut self, what: &'static str, n: u64) {
        if n == 0 {
            return;
        }
        match self.0.iter_mut().find(|(w, _)| *w == what) {
            Some(x) => x.1 += n,
            None => self.0.push((what, n)),
        }
    }

    fn texts(self) -> Vec<String> {
        self.0
            .into_iter()
            .map(|(w, n)| {
                if n > 1 {
                    format!("{w}（{n} か所）")
                } else {
                    w.to_owned()
                }
            })
            .collect()
    }
}

/// 図の位置の換算（EMU。1 ピクセル = 9525）。Excel の標準の文字（最大の数字の幅 8 ピクセル）で数える。
const PX: f64 = 9525.0;
/// 既定の列の幅（文字数）・行の高さ（ポイント）。
const COL_CHARS: f32 = 8.38;
const ROW_PT: f32 = 18.75;

fn col_emu(s: &crate::Sheet, c: u32) -> f64 {
    let w = s.col_widths.get(&c).copied().unwrap_or(COL_CHARS);
    (f64::from(w) * 8.0 + 5.0).round() * PX
}

fn row_emu(s: &crate::Sheet, r: u64) -> f64 {
    f64::from(s.row_lines(r) * ROW_PT) * 12_700.0
}

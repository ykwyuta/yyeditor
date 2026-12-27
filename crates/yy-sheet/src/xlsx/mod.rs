//! Excel のファイル（`.xlsx`・`.xlsm`）の読み書き。
//!
//! 外のライブラリには頼らず、ZIP（[`zip`]）と XML（[`xml`]）を小さく持つ。シートの XML は順に読んで、
//! セルの少ないシートは自由なセルに、多いシートは列（チャンク）に入れる。式は保存されていた値を
//! そのまま結果にし、計算できない式（未対応の関数など）も式と値を残す（[`crate::formula::Kept`]）。
//!
//! yysheet にないもの（結合セル・条件付き書式・マクロなど）は読まない。何を読まなかったかは
//! [`Loaded::lost`] で返すので、上書きの前に利用者に知らせる。

mod chartex;
mod chartlook;
pub(crate) mod cond;
pub(crate) mod draw;
pub(crate) mod extra;
pub mod headpic;
mod kept;
mod notes;
pub(crate) mod objects;
mod parts;
pub(crate) mod read;
mod sheet;
pub(crate) mod styles;
mod write;
pub(crate) mod xml;
pub(crate) mod zip;

#[cfg(test)]
mod tests;

pub(crate) use chartlook::reread;
pub use chartlook::{change as change_chart, takes_trend};
pub(crate) use notes::place as note_place;
pub(crate) use objects::chart_frame;
pub(crate) use parts::MAX_LINK_CELLS;
pub use read::{open, open_with, wants_password};
pub use styles::Theme;
pub(crate) use write::control_id;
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

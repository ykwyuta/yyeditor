//! ふりがな（`.xlsx` の `rPh`）。`PHONETIC` が返し、保存するときにそのまま書く。
//!
//! 元の文字列と一緒に持ち、セルの文字列が変わったら使わない（古いふりがなを返さないため）。

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// セルの位置（絞り込み・並べ替えをしないときの格子の行・列）→ ふりがな。
pub type Rubies = BTreeMap<(u64, u32), Arc<Ruby>>;

/// 1 つのシートに持つふりがなの数の上限。
pub const MAX_CELLS: usize = 2_000_000;

/// ふりがなの字の種類。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    /// 全角カタカナ
    #[default]
    Katakana,
    /// 半角カタカナ
    Half,
    Hiragana,
    /// 変換しない
    Plain,
}

/// ふりがなの置き方。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Align {
    /// 語ごとに左に揃える
    #[default]
    Left,
    /// 語に合わせず、続けて左から並べる
    Free,
    Center,
    /// 語の幅に広げる
    Spread,
}

/// ふりがなの文字。
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Face {
    /// 名前（空ならブックの標準）
    pub name: Arc<str>,
    /// 大きさ（1/100 ポイント）
    pub size: u32,
    pub bold: bool,
    pub italic: bool,
    pub color: Option<u32>,
}

/// ふりがなの見え方。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Look {
    /// セルに出す
    pub show: bool,
    pub align: Align,
    /// 文字（なければ 6 ポイント）
    pub face: Option<Face>,
}

/// 1 つの文字列のふりがな。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Ruby {
    pub text: Arc<str>,
    /// 振る範囲（始めと終わりの次。UTF-16 の数）と読み。重ならず、順に並ぶ
    pub runs: Vec<(u32, u32, String)>,
    pub kind: Kind,
    /// 見え方（`.yys` では別の記録に置く）
    #[serde(skip)]
    pub look: Look,
}

impl Ruby {
    /// 読んだままの範囲から作る。文字列に合わない範囲は捨て、残らなければ `None`。
    pub fn new(text: &str, runs: Vec<(u32, u32, String)>, kind: Kind) -> Option<Ruby> {
        let mut bounds = vec![0u32];
        for c in text.chars() {
            bounds.push(bounds[bounds.len() - 1] + c.len_utf16() as u32);
        }
        let mut end = 0;
        let runs: Vec<_> = runs
            .into_iter()
            .filter(|(a, b, _)| {
                let ok = *a >= end
                    && a < b
                    && bounds.binary_search(a).is_ok()
                    && bounds.binary_search(b).is_ok();
                if ok {
                    end = *b;
                }
                ok
            })
            .collect();
        (!runs.is_empty()).then(|| Ruby {
            text: text.into(),
            runs,
            kind,
            look: Look::default(),
        })
    }

    /// 決めた種類の字にする。
    pub fn convert(&self, s: &str) -> String {
        match self.kind {
            Kind::Katakana => yy_formula::kana(s, yy_formula::Kana::Katakana),
            Kind::Half => yy_formula::kana(s, yy_formula::Kana::Half),
            Kind::Hiragana => yy_formula::kana(s, yy_formula::Kana::Hiragana),
            Kind::Plain => s.to_owned(),
        }
    }

    /// 読み（ふりがなのない字はそのまま）。
    pub fn reading(&self) -> String {
        let mut out = String::new();
        let mut runs = self.runs.iter().peekable();
        let (mut at, mut skip) = (0u32, 0u32);
        for c in self.text.chars() {
            if let Some((_, end, read)) = runs.next_if(|r| r.0 == at) {
                out.push_str(read);
                skip = *end;
            }
            if at >= skip {
                out.push(c);
            }
            at += c.len_utf16() as u32;
        }
        self.convert(&out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_is_the_same_as_excel() {
        let ruby = |text: &str, runs: &[(u32, u32, &str)], kind| {
            let runs = runs.iter().map(|r| (r.0, r.1, r.2.to_owned())).collect();
            Ruby::new(text, runs, kind).map(|r| r.reading())
        };
        let read = |text: &str, runs: &[(u32, u32, &str)], kind| ruby(text, runs, kind).unwrap();
        assert_eq!(read("漢字", &[(0, 2, "カンジ")], Kind::Katakana), "カンジ");
        assert_eq!(
            read("x漢あ字", &[(1, 2, "アイ"), (3, 4, "ウ")], Kind::Katakana),
            "xアイアウ"
        );
        assert_eq!(read("漢字", &[(0, 1, "あ")], Kind::Hiragana), "あ字");
        assert_eq!(read("漢字", &[(0, 2, "ｱ")], Kind::Half), "ｱ");
        // 範囲外・重なり・サロゲートの途中は捨てる
        assert_eq!(ruby("漢字", &[(0, 3, "ア")], Kind::Katakana), None);
        assert_eq!(ruby("𠮷", &[(0, 1, "ヨ")], Kind::Katakana), None);
        assert_eq!(
            read("𠮷野", &[(0, 2, "ヨシ"), (1, 3, "ノ")], Kind::Katakana),
            "ヨシ野"
        );
    }
}

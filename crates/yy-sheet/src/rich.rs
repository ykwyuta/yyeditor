//! セルの中の一部の文字の書式（`.xlsx` の `r`）。
//!
//! ふりがなと同じく元の文字列と一緒に持ち、セルの文字列が変わったら使わない。

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::style::{More, Style};

/// セルの位置（絞り込み・並べ替えをしないときの格子の行・列）→ 文字ごとの書式。
pub type Riches = BTreeMap<(u64, u32), Arc<Rich>>;

/// 文字の書式の区切りの数の上限（1 つの文字列）。
pub const MAX_RUNS: usize = 4096;

/// 1 つの文字列の、文字ごとの書式。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rich {
    pub text: Arc<str>,
    /// （始まる位置（UTF-16 の数）, 書式）。書式が `None` ならセルの書式のまま
    pub runs: Vec<(u32, Option<Style>)>,
}

/// `.yys` に置く形。
#[derive(Serialize, Deserialize)]
pub(crate) struct RichDir {
    text: String,
    runs: Vec<(u32, Option<(Style, More)>)>,
}

impl Rich {
    /// 書式の付いた区切りがなければ `None`。
    pub fn new(text: &str, mut runs: Vec<(u32, Option<Style>)>) -> Option<Rich> {
        runs.dedup_by(|b, a| {
            // 空の区切りは、後のものを残す
            if a.0 == b.0 {
                a.1 = b.1.take();
                return true;
            }
            a.1 == b.1
        });
        runs.iter().any(|r| r.1.is_some()).then(|| Rich {
            text: text.into(),
            runs,
        })
    }

    pub(crate) fn dir(&self) -> RichDir {
        RichDir {
            text: self.text.to_string(),
            runs: self
                .runs
                .iter()
                .map(|(at, s)| (*at, s.as_ref().map(|s| (s.clone(), s.more.clone()))))
                .collect(),
        }
    }
}

impl RichDir {
    pub(crate) fn rich(self) -> Rich {
        Rich {
            text: self.text.into(),
            runs: self
                .runs
                .into_iter()
                .map(|(at, s)| (at, s.map(|(s, more)| Style { more, ..s })))
                .collect(),
        }
    }
}

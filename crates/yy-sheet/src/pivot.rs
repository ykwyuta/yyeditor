//! ピボットテーブル。

use std::sync::Arc;

use crate::extra::Frag;
use crate::style::Rect;
use crate::xlsx::xml::Elem;

/// ピボットテーブル（定義は `.xlsx` の XML のまま持つ）。
#[derive(Clone, Debug)]
pub struct Pivot {
    pub name: Arc<str>,
    /// 置いた範囲（ページの項目を除く）
    pub area: Rect,
    /// もとのデータの番号（[`Cache::id`]）
    pub cache: u32,
    pub xml: Arc<str>,
}

/// もとのデータ（キャッシュ）。
#[derive(Clone, Debug)]
pub struct Cache {
    pub id: u32,
    /// 定義（`pivotCacheDefinition`）と、使う部品（レコード）
    pub def: Frag,
}

impl Pivot {
    /// `pivotTableDefinition` を読む。
    pub(crate) fn read(b: &[u8]) -> Option<Pivot> {
        let root = Elem::parse(b).ok()?;
        let at = root.kid("location")?.str("ref");
        Some(Pivot {
            name: root.str("name").into(),
            area: crate::xlsx::cond::range(&at)?,
            cache: root.str("cacheId").parse().ok()?,
            xml: std::str::from_utf8(b).ok()?.into(),
        })
    }

    /// ファイルに書く XML（置いた範囲を今のものにする）。
    pub(crate) fn file_xml(&self) -> String {
        let at = crate::xlsx::cond::range_name(&self.area).unwrap_or_default();
        let find = || {
            let i = self
                .xml
                .find("<location ")
                .or_else(|| self.xml.find(":location "))?;
            let j = i + self.xml[i..].find(" ref=\"")? + 6;
            Some((j, j + self.xml[j..].find('"')?))
        };
        match find() {
            Some((a, b)) => format!("{}{at}{}", &self.xml[..a], &self.xml[b..]),
            None => self.xml.to_string(),
        }
    }
}

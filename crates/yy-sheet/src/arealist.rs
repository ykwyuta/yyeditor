//! 範囲を持つもの（共有式・結合）の並びと、セルから引く索引。
//!
//! 使う側は `Vec` と同じに扱える。変えようとしたとき（可変で借りたとき）に索引を捨て、次に引くときに
//! 作り直す。

use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::sync::OnceLock;

use crate::shared::Shared;
use crate::style::{Rect, RowIndex};

/// 索引を作れるもの。
pub trait Indexed: Sized {
    type Index;
    fn index(list: &[Self]) -> Self::Index;
}

impl Indexed for Rect {
    type Index = RowIndex;
    fn index(list: &[Self]) -> RowIndex {
        RowIndex::new(list.iter())
    }
}

/// 列 → 重ならない範囲（上の行・下の行・番号）を行の順に。
pub struct ColIndex(BTreeMap<u32, Vec<(u64, u64, usize)>>);

impl Indexed for Shared {
    type Index = ColIndex;
    fn index(list: &[Self]) -> ColIndex {
        let mut cols: BTreeMap<u32, Vec<_>> = BTreeMap::new();
        for (i, s) in list.iter().enumerate() {
            cols.entry(s.col).or_default().push((s.r0, s.r1, i));
        }
        cols.values_mut().for_each(|v| v.sort_unstable());
        ColIndex(cols)
    }
}

pub struct AreaList<T: Indexed> {
    list: Vec<T>,
    index: OnceLock<T::Index>,
}

impl<T: Indexed> AreaList<T> {
    fn get_index(&self) -> &T::Index {
        self.index.get_or_init(|| T::index(&self.list))
    }
}

impl AreaList<Rect> {
    /// セルを含む範囲（重なっていれば前のもの）。
    pub fn at(&self, row: u64, col: u32) -> Option<Rect> {
        if self.list.is_empty() {
            return None;
        }
        let mut hit = None;
        self.get_index().each(row, |i| {
            if hit.is_none() && self.list[i].contains(row, col) {
                hit = Some(self.list[i]);
            }
        });
        hit
    }
}

impl AreaList<Shared> {
    /// セルを含む共有式の番号。
    pub fn at(&self, row: u64, col: u32) -> Option<usize> {
        if self.list.is_empty() {
            return None;
        }
        self.in_col(col, row, row).next()
    }

    /// 1 列の `r0..=r1` 行にかかる共有式の番号（行の順）。
    pub fn in_col(&self, col: u32, r0: u64, r1: u64) -> impl Iterator<Item = usize> + '_ {
        let v = self.get_index().0.get(&col).map_or(&[][..], |v| v);
        let from = v.partition_point(|x| x.1 < r0);
        v[from..].iter().take_while(move |x| x.0 <= r1).map(|x| x.2)
    }

    /// 範囲にかかる共有式の番号。
    pub fn touching(&self, a: &yy_formula::Area) -> impl Iterator<Item = usize> + '_ {
        let (r0, r1, c0, c1) = (a.r0, a.r1, a.c0, a.c1);
        let cols: Vec<u32> = if self.list.is_empty() {
            Vec::new()
        } else if ((c1 - c0) as usize) < self.get_index().0.len() {
            (c0..=c1).collect()
        } else {
            let all = self.get_index().0.range(c0..=c1);
            all.map(|x| *x.0).collect()
        };
        cols.into_iter().flat_map(move |c| self.in_col(c, r0, r1))
    }
}

impl<T: Indexed> From<Vec<T>> for AreaList<T> {
    fn from(list: Vec<T>) -> Self {
        AreaList {
            list,
            index: OnceLock::new(),
        }
    }
}

impl<T: Indexed> FromIterator<T> for AreaList<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Vec::from_iter(iter).into()
    }
}

impl<T: Indexed> Default for AreaList<T> {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl<T: Indexed + Clone> Clone for AreaList<T> {
    fn clone(&self) -> Self {
        self.list.clone().into()
    }
}

impl<T: Indexed + std::fmt::Debug> std::fmt::Debug for AreaList<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.list.fmt(f)
    }
}

impl<T: Indexed + PartialEq> PartialEq for AreaList<T> {
    fn eq(&self, o: &Self) -> bool {
        self.list == o.list
    }
}

impl<T: Indexed> Deref for AreaList<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Vec<T> {
        &self.list
    }
}

impl<T: Indexed> DerefMut for AreaList<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        self.index = OnceLock::new();
        &mut self.list
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formula::Formula;

    #[test]
    fn finds_areas_and_follows_changes() {
        let mut m: AreaList<Rect> = (0..500)
            .map(|i| Rect::new(i * 3, (i % 5) as u32, i * 3 + 1, (i % 5) as u32 + 2))
            .chain([Rect::new(0, 20, 9999, 21)])
            .collect();
        for (r, c) in [(0, 0), (300, 1), (301, 2), (302, 0), (1498, 6), (77, 20)] {
            let slow = m.iter().find(|x| x.contains(r, c)).copied();
            assert_eq!(m.at(r, c), slow, "{r},{c}");
        }
        m.retain(|x| x.left != 20);
        assert_eq!(m.at(77, 20), None);

        let share = |col, r0, r1| Shared {
            col,
            r0,
            r1,
            formula: Formula::parse("=A1").unwrap(),
            results: None,
        };
        let mut s: AreaList<Shared> =
            vec![share(2, 50, 90), share(2, 0, 20), share(5, 7, 7)].into();
        assert_eq!(
            (s.at(20, 2), s.at(21, 2), s.at(50, 2)),
            (Some(1), None, Some(0))
        );
        assert_eq!(s.in_col(2, 10, 60).collect::<Vec<_>>(), [1, 0]);
        let all = yy_formula::Area {
            r1: u64::MAX,
            c1: u32::MAX,
            ..yy_formula::Area::cell(0, 0)
        };
        assert_eq!(s.touching(&all).count(), 3);
        s.remove(0);
        assert_eq!((s.at(50, 2), s.at(3, 2)), (None, Some(0)));
    }
}

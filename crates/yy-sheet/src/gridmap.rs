//! 格子のセルから値を引く、行のまとまり（区画）ごとに共有する順序付きの表。
//!
//! 編集のたびに Undo のための写しを残すので、`BTreeMap` を丸ごと写すと、1 セルの変更にシート全体の
//! 大きさに比例した時間とメモリーがかかる。区画ごとに `Arc` で持ち、変えた区画だけを写す。

use std::collections::BTreeMap;
use std::ops::{Bound, Index, RangeBounds};
use std::sync::{Arc, OnceLock};

use rayon::prelude::*;

/// 位置（並びの順は型ごと。区画の順は位置の順と同じ）。
pub trait Pos: Ord + Copy {
    /// 入っている区画。
    fn block(self) -> (u32, u64);
    /// 行と列。
    fn cell(self) -> (u64, u32);
}

/// （行, 列）の順。32 行ごとに分ける。
impl Pos for (u64, u32) {
    fn block(self) -> (u32, u64) {
        (0, self.0 >> 5)
    }
    fn cell(self) -> (u64, u32) {
        self
    }
}

/// （列, 行）の順。列の 128 行ごとに分ける。
impl Pos for (u32, u64) {
    fn block(self) -> (u32, u64) {
        (self.0, self.1 >> 7)
    }
    fn cell(self) -> (u64, u32) {
        (self.1, self.0)
    }
}

#[derive(Clone, Debug)]
struct Block<K, V> {
    map: BTreeMap<K, V>,
    /// 使っている行数・列数（調べたとき。変えたら調べ直す）
    extent: OnceLock<(u64, u32)>,
}

impl<K, V> Default for Block<K, V> {
    fn default() -> Self {
        Block {
            map: BTreeMap::new(),
            extent: OnceLock::new(),
        }
    }
}

/// 位置 → 値。写しは区画を共有する。
#[derive(Clone, Debug)]
pub struct GridMap<K, V> {
    blocks: BTreeMap<(u32, u64), Arc<Block<K, V>>>,
    len: usize,
}

impl<K, V> Default for GridMap<K, V> {
    fn default() -> Self {
        GridMap {
            blocks: BTreeMap::new(),
            len: 0,
        }
    }
}

impl<K: Pos, V: PartialEq> PartialEq for GridMap<K, V> {
    fn eq(&self, o: &Self) -> bool {
        self.len == o.len && self.iter().eq(o.iter())
    }
}

impl<K: Pos, V> GridMap<K, V> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn get(&self, k: &K) -> Option<&V> {
        self.blocks.get(&k.block())?.map.get(k)
    }

    pub fn contains_key(&self, k: &K) -> bool {
        self.get(k).is_some()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&K, &V)> {
        self.blocks.values().flat_map(|b| b.map.iter())
    }

    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &K> {
        self.iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl DoubleEndedIterator<Item = &V> {
        self.iter().map(|(_, v)| v)
    }

    pub fn range<R>(&self, r: R) -> impl DoubleEndedIterator<Item = (&K, &V)> + use<'_, K, V, R>
    where
        R: RangeBounds<K>,
    {
        let at = |b: Bound<&K>| match b {
            Bound::Included(k) | Bound::Excluded(k) => Bound::Included(k.block()),
            Bound::Unbounded => Bound::Unbounded,
        };
        let ends = (r.start_bound().cloned(), r.end_bound().cloned());
        self.blocks
            .range((at(r.start_bound()), at(r.end_bound())))
            .flat_map(move |(_, b)| b.map.range(ends))
    }

    /// 使っている範囲（行数・列数）。
    pub fn extent(&self) -> (u64, u32) {
        self.blocks.values().fold((0, 0), |(rows, cols), b| {
            let (r, c) = *b.extent.get_or_init(|| {
                b.map.keys().fold((0, 0), |(rows, cols), k| {
                    let (r, c) = k.cell();
                    (rows.max(r + 1), cols.max(c + 1))
                })
            });
            (rows.max(r), cols.max(c))
        })
    }
}

impl<K: Pos, V: Clone> GridMap<K, V> {
    pub fn insert(&mut self, k: K, v: V) -> Option<V> {
        let b = Arc::make_mut(self.blocks.entry(k.block()).or_default());
        let old = b.map.insert(k, v);
        if old.is_none() {
            b.extent = OnceLock::new();
            self.len += 1;
        }
        old
    }

    pub fn remove(&mut self, k: &K) -> Option<V> {
        let b = self.blocks.get_mut(&k.block())?;
        if !b.map.contains_key(k) {
            return None;
        }
        let b = Arc::make_mut(b);
        let old = b.map.remove(k);
        b.extent = OnceLock::new();
        self.len -= 1;
        if b.map.is_empty() {
            self.blocks.remove(&k.block());
        }
        old
    }

    pub fn get_mut(&mut self, k: &K) -> Option<&mut V> {
        let b = self.blocks.get_mut(&k.block())?;
        if !b.map.contains_key(k) {
            return None;
        }
        Arc::make_mut(b).map.get_mut(k)
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) {
        let gone: Vec<K> = self
            .iter()
            .filter(|(k, v)| !keep(k, v))
            .map(|(k, _)| *k)
            .collect();
        for k in gone {
            self.remove(&k);
        }
    }

    /// すべての値を `f` で変える（並列に）。`same` でない値になった区画だけを写す。
    pub fn update(&mut self, f: impl Fn(&mut V) + Sync, same: impl Fn(&V, &V) -> bool + Sync)
    where
        K: Send + Sync,
        V: Send + Sync,
    {
        let blocks: Vec<_> = self.blocks.values_mut().collect();
        blocks.into_par_iter().with_min_len(4).for_each(|b| {
            let mut changed = Vec::new();
            for (k, v) in &b.map {
                let mut new = v.clone();
                f(&mut new);
                if !same(v, &new) {
                    changed.push((*k, new));
                }
            }
            if !changed.is_empty() {
                Arc::make_mut(b).map.extend(changed);
            }
        });
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&K, &mut V)> {
        self.blocks
            .values_mut()
            .flat_map(|b| Arc::make_mut(b).map.iter_mut())
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.blocks
            .values_mut()
            .flat_map(|b| Arc::make_mut(b).map.values_mut())
    }
}

impl<K: Pos, V: Clone> Extend<(K, V)> for GridMap<K, V> {
    fn extend<T: IntoIterator<Item = (K, V)>>(&mut self, iter: T) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

impl<K: Pos, V: Clone> FromIterator<(K, V)> for GridMap<K, V> {
    fn from_iter<T: IntoIterator<Item = (K, V)>>(iter: T) -> Self {
        let mut m = GridMap::default();
        m.extend(iter);
        m
    }
}

impl<K: Pos + 'static, V: Clone + 'static> IntoIterator for GridMap<K, V> {
    type Item = (K, V);
    type IntoIter = Box<dyn Iterator<Item = (K, V)>>;

    fn into_iter(self) -> Self::IntoIter {
        Box::new(
            self.blocks
                .into_values()
                .flat_map(|b| Arc::unwrap_or_clone(b).map),
        )
    }
}

impl<K: Pos, V> Index<&K> for GridMap<K, V> {
    type Output = V;
    fn index(&self, k: &K) -> &V {
        self.get(k).expect("no entry found for key")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn behaves_like_a_btreemap() {
        let mut m: GridMap<(u64, u32), u64> = GridMap::new();
        let mut b: BTreeMap<(u64, u32), u64> = BTreeMap::new();
        let mut x = 88172645463325252u64;
        for i in 0..4000u64 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let k = (x % 300, (x >> 20) as u32 % 7);
            if x >> 40 & 3 == 0 {
                assert_eq!(m.remove(&k), b.remove(&k));
            } else {
                assert_eq!(m.insert(k, i), b.insert(k, i));
            }
        }
        assert_eq!(m.len(), b.len());
        assert!(m.iter().eq(b.iter()));
        assert!(m.iter().rev().eq(b.iter().rev()));
        for (lo, hi) in [(0, 300), (31, 32), (32, 33), (40, 41), (5, 200), (299, 999)] {
            assert!(m.range((lo, 2)..(hi, 1)).eq(b.range((lo, 2)..(hi, 1))));
            assert!(m.range((lo, 2)..=(hi, 5)).eq(b.range((lo, 2)..=(hi, 5))));
        }
        let rows = b.keys().map(|k| k.0 + 1).max().unwrap();
        assert_eq!(m.extent(), (rows, 7));
        assert!(m.clone().into_iter().eq(b.clone()));
        let t: GridMap<(u32, u64), u64> = b.iter().map(|(&(r, c), &v)| ((c, r), v)).collect();
        let tb: BTreeMap<(u32, u64), u64> = b.iter().map(|(&(r, c), &v)| ((c, r), v)).collect();
        assert!(
            t.range((3, 100)..=(3, 250))
                .eq(tb.range((3, 100)..=(3, 250)))
        );
        assert_eq!(t.extent(), m.extent());
    }

    #[test]
    fn copies_share_untouched_blocks() {
        let mut m: GridMap<(u64, u32), u64> = (0..1000).map(|r| ((r, 0), r)).collect();
        let old = m.clone();
        m.insert((500, 1), 7);
        m.remove(&(999, 0));
        assert_eq!((old.extent(), m.extent()), ((1000, 1), (999, 2)));
        assert_eq!(old.get(&(500, 1)), None);
        let same = (m.blocks.iter())
            .filter(|(k, b)| Arc::ptr_eq(b, &old.blocks[*k]))
            .count();
        assert_eq!(same, m.blocks.len() - 2);
        // 変わらない区画は写さない
        let at = m.clone();
        m.update(|v| *v += u64::from(*v == 3), |a, b| a == b);
        assert_eq!((at.get(&(3, 0)), m.get(&(3, 0))), (Some(&3), Some(&4)));
        let same = (m.blocks.iter())
            .filter(|(k, b)| Arc::ptr_eq(b, &at.blocks[*k]))
            .count();
        assert_eq!(same, m.blocks.len() - 1);
        // 何もない所の削除では写さない
        let at = m.clone();
        m.remove(&(3, 3));
        assert!(m.blocks.iter().all(|(k, b)| Arc::ptr_eq(b, &at.blocks[k])));
    }
}

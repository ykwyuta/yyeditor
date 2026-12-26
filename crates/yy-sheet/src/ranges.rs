//! 番号の範囲の集まり（非表示の行・列）。

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// 重ならず、小さい順に並んだ範囲（両端を含む）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ranges(Arc<Vec<(u64, u64)>>);

impl Ranges {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.0.iter().copied()
    }

    /// `n` を含む範囲。
    pub fn find(&self, n: u64) -> Option<(u64, u64)> {
        let i = self.0.partition_point(|r| r.1 < n);
        self.0.get(i).copied().filter(|r| r.0 <= n)
    }

    /// `n` 以上で始まる最初の範囲の始め。
    pub fn next(&self, n: u64) -> Option<u64> {
        let i = self.0.partition_point(|r| r.0 < n);
        self.0.get(i).map(|r| r.0)
    }

    pub fn contains(&self, n: u64) -> bool {
        self.find(n).is_some()
    }

    /// `a` 以上 `b` 未満に入る数。
    pub fn count(&self, a: u64, b: u64) -> u64 {
        let i = self.0.partition_point(|r| r.1 < a);
        self.0[i..]
            .iter()
            .take_while(|r| r.0 < b)
            .map(|r| r.1.saturating_add(1).min(b).saturating_sub(r.0.max(a)))
            .sum()
    }

    /// 足す（重なり・隣り合いはまとめる）。
    pub fn add(&mut self, a: u64, b: u64) {
        if a > b {
            return;
        }
        let list = Arc::make_mut(&mut self.0);
        let i = list.partition_point(|r| r.1.saturating_add(1) < a);
        let j = list.partition_point(|r| r.0 <= b.saturating_add(1));
        let (mut lo, mut hi) = (a, b);
        if i < j {
            lo = lo.min(list[i].0);
            hi = hi.max(list[j - 1].1);
        }
        list.splice(i..j, [(lo, hi)]);
    }

    pub fn remove(&mut self, a: u64, b: u64) {
        if a > b || self.0.iter().all(|r| r.1 < a || r.0 > b) {
            return;
        }
        let list = std::mem::take(Arc::make_mut(&mut self.0));
        let cut = |r: (u64, u64)| {
            let left = (r.0 < a).then(|| (r.0, r.1.min(a.wrapping_sub(1))));
            let right = (r.1 > b).then(|| (r.0.max(b.wrapping_add(1)), r.1));
            [left, right].into_iter().flatten()
        };
        self.0 = Arc::new(list.into_iter().flat_map(cut).collect());
    }

    /// `at` の前に `n` 個入れる（範囲の途中なら、入れたものも含める）。
    pub fn insert(&mut self, at: u64, n: u64) {
        if self.is_empty() {
            return;
        }
        for r in Arc::make_mut(&mut self.0) {
            if r.0 >= at {
                r.0 = r.0.saturating_add(n);
            }
            if r.1 >= at {
                r.1 = r.1.saturating_add(n);
            }
        }
    }

    /// `at` から `n` 個消す。
    pub fn delete(&mut self, at: u64, n: u64) {
        if self.is_empty() || n == 0 {
            return;
        }
        self.remove(at, at + n - 1);
        let old = std::mem::take(&mut self.0);
        for &(a, b) in old.iter() {
            let d = if a >= at { n } else { 0 };
            self.add(a - d, b - d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(r: &Ranges) -> Vec<(u64, u64)> {
        r.iter().collect()
    }

    #[test]
    fn adds_removes_and_shifts() {
        let mut r = Ranges::default();
        r.add(5, 7);
        r.add(1, 2);
        r.add(10, 12);
        assert_eq!(list(&r), [(1, 2), (5, 7), (10, 12)]);
        r.add(3, 3);
        assert_eq!(list(&r), [(1, 3), (5, 7), (10, 12)]);
        r.add(4, 10);
        assert_eq!(list(&r), [(1, 12)]);
        r.remove(3, 4);
        r.remove(12, 20);
        assert_eq!(list(&r), [(1, 2), (5, 11)]);
        assert!(r.contains(5) && !r.contains(4) && !r.contains(12));
        assert_eq!((r.count(0, 100), r.count(2, 6)), (9, 2));
        r.insert(6, 2);
        assert_eq!(list(&r), [(1, 2), (5, 13)]);
        r.delete(2, 4);
        assert_eq!(list(&r), [(1, 9)]);
        r.delete(0, 100);
        assert!(r.is_empty());
        r.add(0, 0);
        r.remove(0, 0);
        assert!(r.is_empty());
    }
}

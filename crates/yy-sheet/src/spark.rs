//! スパークライン（セルの中の小さなグラフ）の値と形。

use std::collections::HashMap;
use std::sync::Arc;

use yy_formula::Area;

use crate::chart::layout::Shape;
use crate::extra::{SparkKind, SparkLimit, Sparks};
use crate::formula::Formula;
use crate::style::{Rect, Rgb};
use crate::value::Value;
use crate::{Context, Workbook};

/// 1 つのスパークラインで読む値の数の上限。これより先は描かない。
const MAX_VALUES: usize = 4096;
/// 縦軸をグループで揃えるために読む、スパークラインの数の上限。
const MAX_GROUP: usize = 5000;
/// 一度に作れる数。
const MAX_NEW: u64 = 10_000;

/// 1 つのセルに描くもの。
#[derive(Clone, Debug)]
pub struct Spark {
    /// 種類・色（置くセルの一覧は空）
    pub look: Arc<Sparks>,
    /// 値（空のセルは `None`）と、日付の軸の位置（0〜1）
    pub values: Vec<Option<f64>>,
    pub places: Vec<f32>,
    /// 縦軸の端
    pub low: f64,
    pub high: f64,
}

/// 式が指す範囲（はじめの 1 つ）。
pub fn area_of(book: &Workbook, here: usize, f: &Formula) -> Option<(usize, Area)> {
    let mut out = Vec::new();
    crate::formula::refs(&f.expr, here, None, book, &mut out);
    out.into_iter().next()
}

fn read(
    book: &Workbook,
    ctx: &Context,
    here: usize,
    f: &Formula,
    hidden: bool,
) -> Vec<Option<f64>> {
    let mut out = Vec::new();
    let Some((si, a)) = area_of(book, here, f) else {
        return out;
    };
    let s = &book.sheets[si];
    for r in a.r0..=a.r1 {
        if !hidden && s.row_hidden(r) {
            // 行が多くても、読まない行で長くかけない
            if r - a.r0 > 100_000 {
                break;
            }
            continue;
        }
        for c in a.c0..=a.c1.min(16_383) {
            if !hidden && s.col_hidden(c) {
                continue;
            }
            if out.len() >= MAX_VALUES {
                return out;
            }
            out.push(match s.get_source(ctx, r, c).unwrap_or_default() {
                Value::Empty | Value::Error(_) => None,
                Value::Number(n) => Some(n).filter(|n| n.is_finite()),
                Value::Bool(b) => Some(f64::from(u8::from(b))),
                _ => Some(0.0),
            });
        }
    }
    out
}

fn ends(values: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
    values.fold(None, |e, v| match e {
        None => Some((v, v)),
        Some((a, b)) => Some((a.min(v), b.max(v))),
    })
}

/// シートのスパークラインの控え。セルを描くときに 1 つずつ読む。
#[derive(Default)]
pub struct Cache {
    at: HashMap<(u64, u32), (usize, usize)>,
    looks: Vec<Arc<Sparks>>,
    groups: HashMap<usize, Option<(f64, f64)>>,
    made: HashMap<(u64, u32), Arc<Spark>>,
}

impl Cache {
    pub fn new(list: &[Sparks]) -> Cache {
        let mut c = Cache::default();
        for (g, s) in list.iter().enumerate() {
            c.looks.push(Arc::new(Sparks {
                list: Vec::new(),
                ..s.clone()
            }));
            for (i, x) in s.list.iter().enumerate() {
                c.at.insert(x.1, (g, i));
            }
        }
        c
    }

    /// 読み終わったもの。
    pub fn get(&self, at: (u64, u32)) -> Option<&Arc<Spark>> {
        self.made.get(&at)
    }

    /// セルのスパークラインを読んでおく。
    pub fn load(&mut self, book: &Workbook, ctx: &Context, sheet: usize, at: (u64, u32)) {
        let Some(&(g, i)) = self.at.get(&at) else {
            return;
        };
        if self.made.contains_key(&at) {
            return;
        }
        let group = &book.sheets[sheet].extra.sparks[g];
        let Some(f) = &group.list[i].0 else { return };
        let mut values = read(book, ctx, sheet, f, group.hidden);
        if group.empty == "zero" {
            values.iter_mut().for_each(|v| *v = v.or(Some(0.0)));
        }
        let own = ends(values.iter().flatten().copied());
        let same = [group.min, group.max].contains(&SparkLimit::Group);
        let all = if same {
            *self.groups.entry(g).or_insert_with(|| {
                let each = group.list.iter().take(MAX_GROUP).filter_map(|x| {
                    let v = read(book, ctx, sheet, x.0.as_ref()?, group.hidden);
                    ends(v.into_iter().flatten())
                });
                ends(each.flat_map(|(a, b)| [a, b]))
            })
        } else {
            None
        };
        let Some(own) = own else { return };
        let end = |l: SparkLimit, pick: fn((f64, f64)) -> f64| match l {
            SparkLimit::Each => pick(own),
            SparkLimit::Group => pick(all.unwrap_or(own)),
            SparkLimit::Value(v) => v,
        };
        let (low, high) = (end(group.min, |e| e.0), end(group.max, |e| e.1));
        let places = group
            .dates
            .as_ref()
            .map(|d| read(book, ctx, sheet, d, group.hidden))
            .and_then(|d| places(&d, values.len()))
            .unwrap_or_default();
        let made = Spark {
            look: self.looks[g].clone(),
            values,
            places,
            low,
            high,
        };
        self.made.insert(at, Arc::new(made));
    }
}

/// 日付を 0〜1 の位置にする。
fn places(dates: &[Option<f64>], n: usize) -> Option<Vec<f32>> {
    let (a, b) = ends(dates.iter().take(n).flatten().copied())?;
    if b <= a || dates.len() < n {
        return None;
    }
    let at = |d: &Option<f64>| d.map_or(f32::NAN, |d| ((d - a) / (b - a)) as f32);
    Some(dates.iter().take(n).map(at).collect())
}

impl Spark {
    /// 点の色（印を付けない点は `None`）。後の印ほど優先する。
    fn mark(&self, i: usize, v: f64, ends: (f64, f64), last: usize) -> Option<Rgb> {
        let [high, low, negative, first, end, markers] = self.look.marks;
        let mut c = markers.0.then_some(markers.1);
        for (on, hit, color) in [
            (negative.0, v < 0.0, negative.1),
            (first.0, i == 0, first.1),
            (end.0, i == last, end.1),
            (low.0, v == ends.0, low.1),
            (high.0, v == ends.1, high.1),
        ] {
            if on && hit {
                c = Some(color);
            }
        }
        c
    }

    /// `w` × `h` のセルに描く形（`u` は 100% のときの 1 ピクセルの長さ、`point` は 1 ポイントの長さ）。
    pub fn shapes(&self, w: f32, h: f32, u: f32, point: f32) -> Vec<Shape> {
        let mut out = Vec::new();
        let n = self.values.len();
        let Some(ends) = ends(self.values.iter().flatten().copied()) else {
            return out;
        };
        let g = &*self.look;
        let pad = (3.0 * u).min(w / 6.0).min(h / 6.0);
        let (iw, ih) = (w - pad * 2.0, h - pad * 2.0);
        if n == 0 || iw <= 0.0 || ih <= 0.0 {
            return out;
        }
        let flip = |x: f32| if g.rtl { w - x } else { x };
        let dated = self.places.len() == n;
        let (mut low, mut high) = match g.kind {
            SparkKind::WinLoss => (-1.0, 1.0),
            _ => (self.low, self.high),
        };
        if g.kind == SparkKind::Column {
            // 棒は 0 から伸ばす。負の数があれば 0 を中に入れる
            if high < 0.0 {
                high = 0.0;
            }
            if low > 0.0 && matches!(g.min, SparkLimit::Each | SparkLimit::Group) && low == high {
                low = 0.0;
            }
        }
        let flat = high <= low;
        let y = |v: f64| {
            let k = if flat {
                0.5
            } else {
                ((v - low) / (high - low)).clamp(0.0, 1.0)
            };
            pad + ih * (1.0 - k as f32)
        };
        let last = n - 1;
        let axis = |out: &mut Vec<Shape>, crossing: bool| {
            if let Some(c) = g.axis.filter(|_| crossing) {
                let at = y(0.0);
                out.push(Shape::Line(vec![(pad, at), (w - pad, at)], u, c));
            }
        };
        match g.kind {
            SparkKind::Line => {
                let step = |i: usize| match (dated, n) {
                    (true, _) => self.places[i],
                    (_, 1) => 0.5,
                    _ => i as f32 / last as f32,
                };
                let at = |i: usize, v: f64| (flip(pad + iw * step(i)), y(v));
                let ok = |i: usize| !dated || self.places[i].is_finite();
                axis(&mut out, low < 0.0 && high > 0.0);
                let width = (g.weight * point).max(u * 0.5);
                let mut run = Vec::new();
                let flush = |run: &mut Vec<(f32, f32)>, out: &mut Vec<Shape>| {
                    match run.len() {
                        0 => {}
                        1 => out.push(Shape::Dot(run[0].0, run[0].1, width, g.color)),
                        _ => out.push(Shape::Line(run.clone(), width, g.color)),
                    }
                    run.clear();
                };
                let mut order: Vec<usize> = (0..n).filter(|i| ok(*i)).collect();
                if dated {
                    order.sort_by(|a, b| self.places[*a].total_cmp(&self.places[*b]));
                }
                for &i in &order {
                    match self.values[i] {
                        Some(v) => run.push(at(i, v)),
                        None if g.empty == "span" => {}
                        None => flush(&mut run, &mut out),
                    }
                }
                flush(&mut run, &mut out);
                let r = (width * 1.6).max(1.5 * u).min(ih / 4.0 + u);
                for &i in &order {
                    if let Some(v) = self.values[i]
                        && let Some(c) = self.mark(i, v, ends, last)
                    {
                        let p = at(i, v);
                        out.push(Shape::Dot(p.0, p.1, r, c));
                    }
                }
            }
            SparkKind::Column | SparkKind::WinLoss => {
                let win = g.kind == SparkKind::WinLoss;
                // 日付の軸は、いちばん近い日付の間隔を 1 本分とする
                let slots = if dated {
                    let mut p: Vec<f32> = self
                        .places
                        .iter()
                        .copied()
                        .filter(|p| p.is_finite())
                        .collect();
                    p.sort_by(f32::total_cmp);
                    let near = p
                        .windows(2)
                        .map(|w| w[1] - w[0])
                        .filter(|d| *d > 0.0)
                        .fold(1.0, f32::min);
                    1.0 / near + 1.0
                } else {
                    n as f32
                };
                let slot = iw / slots;
                let bar = (slot * 0.8).max(slot.min(u * 0.5));
                let zero = if win { pad + ih / 2.0 } else { y(0.0) };
                for (i, v) in self.values.iter().enumerate() {
                    let Some(v) = *v else { continue };
                    let k = if dated {
                        self.places[i] * (slots - 1.0)
                    } else {
                        i as f32
                    };
                    if !k.is_finite() || (win && v == 0.0) {
                        continue;
                    }
                    let x = pad + slot * k + (slot - bar) / 2.0;
                    let (l, r) = if g.rtl {
                        (w - x - bar, w - x)
                    } else {
                        (x, x + bar)
                    };
                    let (t, b) = if win {
                        if v > 0.0 {
                            (pad, zero)
                        } else {
                            (zero, h - pad)
                        }
                    } else if flat {
                        (pad, h - pad)
                    } else {
                        let to = y(v);
                        // いちばん小さい棒も見えるようにする
                        if v < 0.0 {
                            (zero, to.max(zero + u))
                        } else {
                            (to.min(zero - u), zero)
                        }
                    };
                    let c = self.mark(i, v, ends, last).unwrap_or(g.color);
                    out.push(Shape::Rect((l, t, r, b), c));
                }
                axis(&mut out, win || (low < 0.0 && high >= 0.0));
            }
        }
        out
    }
}

/// データの範囲と、置くセル（行・列）。
pub type Part = (Rect, (u64, u32));

/// データの範囲を、置くセルごとに分ける。
pub fn split(data: Rect, at: Rect) -> Result<Vec<Part>, String> {
    let (rows, cols) = (
        data.bottom - data.top + 1,
        u64::from(data.right - data.left) + 1,
    );
    let n = (at.bottom - at.top + 1).saturating_mul(u64::from(at.right - at.left) + 1);
    if at.top != at.bottom && at.left != at.right {
        return Err("置く場所は、1 行か 1 列の範囲にしてください。".into());
    }
    if n > MAX_NEW {
        return Err(format!("一度に作れるのは {MAX_NEW} 個までです。"));
    }
    let cell = |i: u64| {
        if at.left == at.right {
            (at.top + i, at.left)
        } else {
            (at.top, at.left + i as u32)
        }
    };
    if n == 1 {
        if rows > 1 && cols > 1 {
            return Err("1 つのセルに置くときは、データを 1 行か 1 列にしてください。".into());
        }
        return Ok(vec![(data, cell(0))]);
    }
    // 縦に置くなら行ごと、横に置くなら列ごとを先に試す
    let by_row = if at.left == at.right {
        rows == n
    } else {
        rows == n && cols != n
    };
    if !by_row && cols != n {
        return Err(format!(
            "置くセル（{n} 個）と、データの行の数（{rows}）か列の数（{cols}）を同じにしてください。"
        ));
    }
    Ok((0..n)
        .map(|i| {
            let d = if by_row {
                Rect {
                    top: data.top + i,
                    bottom: data.top + i,
                    ..data
                }
            } else {
                Rect {
                    left: data.left + i as u32,
                    right: data.left + i as u32,
                    ..data
                }
            };
            (d, cell(i))
        })
        .collect())
}

/// 選んだセルのスパークラインを外す（`whole` ならグループごと）。外した数を返す。
pub fn remove(list: &mut Vec<Sparks>, at: Rect, whole: bool) -> usize {
    let mut n = 0;
    let hit = |x: &(Option<Formula>, (u64, u32))| at.contains(x.1.0, x.1.1);
    for g in list.iter_mut() {
        let before = g.list.len();
        if whole && g.list.iter().any(hit) {
            g.list.clear();
        } else {
            g.list.retain(|x| !hit(x));
        }
        n += before - g.list.len();
    }
    list.retain(|g| !g.list.is_empty());
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spark(kind: SparkKind, values: &[Option<f64>]) -> Spark {
        let e = ends(values.iter().flatten().copied()).unwrap();
        Spark {
            look: Arc::new(Sparks {
                kind,
                axis: Some(0),
                marks: [
                    (true, 1),
                    (true, 2),
                    (true, 3),
                    (false, 0),
                    (false, 0),
                    (false, 0),
                ],
                ..Sparks::default()
            }),
            values: values.to_vec(),
            places: Vec::new(),
            low: e.0,
            high: e.1,
        }
    }

    #[test]
    fn lines_break_at_gaps_and_bars_grow_from_zero() {
        let v = [Some(1.0), Some(5.0), None, Some(-2.0), Some(3.0)];
        let s = spark(SparkKind::Line, &v).shapes(60.0, 20.0, 1.0, 1.3);
        let lines = s
            .iter()
            .filter(|s| matches!(s, Shape::Line(p, _, 0x37_6092) if p.len() == 2))
            .count();
        assert_eq!(lines, 2);
        // 軸と、最大・最小の点
        assert!(s.iter().any(|s| matches!(s, Shape::Line(_, _, 0))));
        assert_eq!(s.iter().filter(|s| matches!(s, Shape::Dot(..))).count(), 2);

        let s = spark(SparkKind::Column, &v).shapes(60.0, 20.0, 1.0, 1.3);
        let bars: Vec<_> = s
            .iter()
            .filter_map(|s| match s {
                Shape::Rect(b, c) => Some((*b, *c)),
                _ => None,
            })
            .collect();
        assert_eq!(
            bars.iter().map(|b| b.1).collect::<Vec<_>>(),
            [0x37_6092, 1, 2, 0x37_6092]
        );
        assert_eq!(bars[0].0.3, bars[2].0.1, "0 の高さから上下に伸びる");
        assert_eq!(bars[1].0.1, 3.0);

        let s = spark(SparkKind::WinLoss, &[Some(4.0), Some(0.0), Some(-1.0)]);
        let n = s.shapes(60.0, 20.0, 1.0, 1.3);
        assert_eq!(n.iter().filter(|s| matches!(s, Shape::Rect(..))).count(), 2);
    }

    #[test]
    fn data_is_split_by_the_place() {
        let d = Rect::new(1, 1, 3, 6);
        let v = split(d, Rect::new(1, 8, 3, 8)).unwrap();
        assert_eq!(v[1], (Rect::new(2, 1, 2, 6), (2, 8)));
        let v = split(d, Rect::new(5, 1, 5, 6)).unwrap();
        assert_eq!(v[5], (Rect::new(1, 6, 3, 6), (5, 6)));
        assert!(split(d, Rect::new(1, 8, 2, 8)).is_err());
        assert!(split(d, Rect::new(1, 8, 1, 8)).is_err());
    }
}

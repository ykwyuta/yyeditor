//! 回帰と順位の関数（`LINEST`・`LOGEST`・`TREND`・`GROWTH`・`PERCENTRANK`・`TRIMMEAN`・`MODE.MULT` など）。

use super::stat::{mean, variance};
use super::{Array, array, done, lift, matrix};
use crate::eval::{Arg, Context, arg, eval, num};
use crate::func::{each_cell, missing, numbers, opt_bool, opt_num, snap15, sort_numbers};
use crate::parse::Expr;
use crate::{Cell, Error, Val};

type R = Result<Val, Error>;

/// 数値だけの行列。
fn reals(m: &Array) -> Result<Vec<f64>, Error> {
    m.data
        .iter()
        .map(|v| match v {
            Val::Num(x) => Ok(*x),
            Val::Err(e) => Err(*e),
            _ => Err(Error::Value),
        })
        .collect()
}

/// 説明変数の並び方。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// 変数は 1 つ（形は問わない）
    One,
    /// 変数ごとに 1 列
    Cols,
    /// 変数ごとに 1 行
    Rows,
}

/// 変数ごとの値に分ける。
fn variables(m: &Array, v: &[f64], layout: Layout) -> Vec<Vec<f64>> {
    match layout {
        Layout::One => vec![v.to_vec()],
        Layout::Cols => (0..m.cols)
            .map(|c| (0..m.rows).map(|r| v[r * m.cols + c]).collect())
            .collect(),
        Layout::Rows => v.chunks(m.cols).map(<[f64]>::to_vec).collect(),
    }
}

/// 最小二乗法の答え。
struct Fit {
    /// 変数ごとの係数と、その標準誤差（ほかの変数で表せる変数は 0）
    coef: Vec<(f64, f64)>,
    /// 切片と、その標準誤差（切片なしなら 0）
    base: (f64, f64),
    /// 残差の平方和
    sse: f64,
    /// 全体の平方和
    sst: f64,
    /// 使った変数の数
    rank: usize,
    /// 残差の自由度
    df: f64,
}

/// 最小二乗法。大きい変数から順に直交化し、残りがなくなった変数は使わない。
fn fit(mut xs: Vec<Vec<f64>>, mut y: Vec<f64>, with_base: bool) -> Fit {
    let (n, k) = (y.len(), xs.len());
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    let center = |v: &mut Vec<f64>| {
        if !with_base {
            return 0.0;
        }
        let m = v.iter().sum::<f64>() / n as f64;
        v.iter_mut().for_each(|x| *x -= m);
        m
    };
    let my = center(&mut y);
    let mx: Vec<f64> = xs.iter_mut().map(center).collect();
    let sst = dot(&y, &y);
    let whole: Vec<f64> = xs.iter().map(|x| dot(x, x)).collect();
    // `ratio[a][b]`: 変数 b から引いた変数 a の倍率
    let mut ratio = vec![vec![0.0; k]; k];
    let mut left: Vec<usize> = (0..k).collect();
    let mut used: Vec<(usize, f64, f64)> = Vec::new();
    while let Some(at) = (0..left.len()).reduce(|a, b| {
        let size = |i: usize| dot(&xs[left[i]], &xs[left[i]]);
        if size(b) > size(a) { b } else { a }
    }) {
        let p = left.remove(at);
        let d = dot(&xs[p], &xs[p]);
        if d <= whole[p] * 1e-26 || d == 0.0 || used.len() + usize::from(with_base) >= n {
            continue;
        }
        let axis = xs[p].clone();
        // 誤差を残さないように 2 回引く
        let remove = |v: &mut [f64]| {
            let mut t = 0.0;
            for _ in 0..2 {
                let f = dot(&axis, v) / d;
                v.iter_mut().zip(&axis).for_each(|(v, a)| *v -= f * a);
                t += f;
            }
            t
        };
        for &b in &left {
            ratio[p][b] = remove(&mut xs[b]);
        }
        let b = remove(&mut y);
        used.push((p, d, b));
    }
    let rank = used.len();
    let df = n as f64 - rank as f64 - f64::from(u8::from(with_base));
    // 自由度がなければ、ぴったり合っている
    let sse = if df > 0.0 { dot(&y, &y) } else { 0.0 };
    let var = if df > 0.0 { sse / df } else { 0.0 };
    // 後ろから解く。`inv[i][j]` は直交化した軸 j の、変数 i への効き方
    let mut coef = vec![(0.0, 0.0); k];
    let mut inv = vec![vec![0.0; rank]; k];
    for i in (0..rank).rev() {
        let (p, _, b) = used[i];
        coef[p].0 = b;
        inv[p][i] = 1.0;
        for &(q, ..) in &used[i + 1..] {
            let f = ratio[p][q];
            coef[p].0 -= f * coef[q].0;
            let from = inv[q].clone();
            inv[p].iter_mut().zip(from).for_each(|(a, b)| *a -= f * b);
        }
    }
    let spread = |w: &dyn Fn(usize) -> f64| -> f64 {
        used.iter()
            .enumerate()
            .map(|(j, (_, d, _))| w(j) * w(j) / d)
            .fold(0.0, |a, b| a + b)
    };
    for (c, row) in coef.iter_mut().zip(&inv) {
        c.1 = (var * spread(&|j| row[j])).sqrt();
    }
    let base = if with_base {
        let b = my - coef.iter().zip(&mx).map(|(c, m)| c.0 * m).sum::<f64>();
        let s = spread(&|j| inv.iter().zip(&mx).map(|(r, m)| r[j] * m).sum());
        (b, (var * (1.0 / n as f64 + s)).sqrt())
    } else {
        (0.0, 0.0)
    };
    Fit {
        coef,
        base,
        sse,
        sst,
        rank,
        df,
    }
}

/// 引数を読んで当てはめる。
struct Model {
    fit: Fit,
    layout: Layout,
    vars: usize,
    /// 既知の x（省けば 1・2・3…）
    x: (std::sync::Arc<Array>, Vec<f64>),
}

fn model(args: &[Expr], cx: &Context<'_>, base_at: usize, log: bool) -> Result<Model, Error> {
    let ym = matrix(&args[0], cx)?;
    let mut y = reals(&ym)?;
    let xm = if missing(args, 1) {
        let data = (1..=y.len()).map(|i| Val::Num(i as f64)).collect();
        std::sync::Arc::new(Array::new(ym.rows, ym.cols, data))
    } else {
        matrix(&args[1], cx)?
    };
    let x = reals(&xm)?;
    let layout = if (xm.rows, xm.cols) == (ym.rows, ym.cols) {
        Layout::One
    } else if ym.cols == 1 && xm.rows == ym.rows {
        Layout::Cols
    } else if ym.rows == 1 && xm.cols == ym.cols {
        Layout::Rows
    } else {
        return Err(Error::Ref);
    };
    let with_base = opt_bool(args, base_at, true, cx)?;
    if log {
        if y.iter().any(|y| *y <= 0.0) {
            return Err(Error::Num);
        }
        y.iter_mut().for_each(|y| *y = y.ln());
    }
    let xs = variables(&xm, &x, layout);
    // 計算の量（変数の数の 2 乗 × 行の数）
    if xs.len() > 1000 || (xs.len() * xs.len()).saturating_mul(y.len()) > 2_000_000_000 {
        return Err(Error::Num);
    }
    Ok(Model {
        vars: xs.len(),
        fit: fit(xs, y, with_base),
        layout,
        x: (xm, x),
    })
}

/// `LINEST(既知の y, [既知の x], [切片], [補正])`・`LOGEST`。
fn coefficients(args: &[Expr], cx: &Context<'_>, log: bool) -> Val {
    let go = || -> R {
        let with_base = opt_bool(args, 2, true, cx)?;
        let stats = opt_bool(args, 3, false, cx)?;
        let m = model(args, cx, 2, log)?;
        let f = &m.fit;
        let value = |x: f64| Val::Num(if log { x.exp() } else { x });
        let cols = m.vars + 1;
        let mut out: Vec<Val> = f.coef.iter().rev().map(|c| value(c.0)).collect();
        out.push(value(f.base.0));
        if !stats {
            return Ok(array(1, cols, out));
        }
        let na = Val::Err(Error::NA);
        out.extend(f.coef.iter().rev().map(|c| Val::Num(c.1)));
        out.push(if with_base {
            Val::Num(f.base.1)
        } else {
            na.clone()
        });
        let reg = (f.sst - f.sse).max(0.0);
        let r2 = if f.sst == 0.0 { 1.0 } else { reg / f.sst };
        let ratio = (reg / f.rank as f64) / (f.sse / f.df);
        let ratio = if ratio.is_finite() {
            Val::Num(ratio)
        } else {
            Val::Err(Error::Num)
        };
        let se = if f.df > 0.0 {
            (f.sse / f.df).sqrt()
        } else {
            0.0
        };
        for pair in [
            [Val::Num(r2), Val::Num(se)],
            [ratio, Val::Num(f.df)],
            [Val::Num(reg), Val::Num(f.sse)],
        ] {
            out.extend(pair);
            out.extend(std::iter::repeat_n(na.clone(), cols - 2));
        }
        Ok(array(5, cols, out))
    };
    done(go())
}

pub(super) fn linest(args: &[Expr], cx: &Context<'_>) -> Val {
    coefficients(args, cx, false)
}

pub(super) fn logest(args: &[Expr], cx: &Context<'_>) -> Val {
    coefficients(args, cx, true)
}

/// `TREND(既知の y, [既知の x], [新しい x], [切片])`・`GROWTH`。
fn predict(args: &[Expr], cx: &Context<'_>, log: bool) -> Val {
    let go = || -> R {
        let m = model(args, cx, 3, log)?;
        let (xm, x) = if missing(args, 2) {
            m.x
        } else {
            let xm = matrix(&args[2], cx)?;
            let x = reals(&xm)?;
            (xm, x)
        };
        let (rows, cols) = match m.layout {
            Layout::One => (xm.rows, xm.cols),
            Layout::Cols if xm.cols == m.vars => (xm.rows, 1),
            Layout::Rows if xm.rows == m.vars => (1, xm.cols),
            _ => return Err(Error::Ref),
        };
        let xs = variables(&xm, &x, m.layout);
        let data = (0..rows * cols).map(|i| {
            let t = m
                .fit
                .coef
                .iter()
                .zip(&xs)
                .fold(m.fit.base.0, |t, (c, x)| t + c.0 * x[i]);
            crate::eval::finite(if log { t.exp() } else { t })
        });
        Ok(array(rows, cols, data.collect()))
    };
    done(go())
}

pub(super) fn trend(args: &[Expr], cx: &Context<'_>) -> Val {
    predict(args, cx, false)
}

pub(super) fn growth(args: &[Expr], cx: &Context<'_>) -> Val {
    predict(args, cx, true)
}

/// `PERCENTRANK(配列, x, [有効桁数])`。
fn percent_rank(args: &[Expr], cx: &Context<'_>, inc: bool) -> Val {
    let go = || -> R {
        let mut v = numbers(&args[..1], cx)?;
        sort_numbers(&mut v);
        let digits = opt_num(args, 2, 3.0, cx)?.trunc();
        if digits < 1.0 {
            return Err(Error::Num);
        }
        Ok(lift(&[eval(&args[1], cx)], &|x| {
            done(num(&x[0], cx.sys).and_then(|x| rank_of(&v, x, digits, inc)))
        }))
    };
    done(go())
}

/// 並べた値の中での `x` の位置（割合。`digits` けたに切り捨てる）。
fn rank_of(v: &[f64], x: f64, digits: f64, inc: bool) -> R {
    let (Some(lo), Some(hi)) = (v.first(), v.last()) else {
        return Err(Error::NA);
    };
    if x < *lo || x > *hi {
        return Err(Error::NA);
    }
    if v.len() == 1 {
        return Ok(Val::Num(1.0));
    }
    let below = v.partition_point(|y| *y < x);
    // `x` そのものがなければ、前後の値から比例で
    let at = if v[below] == x {
        below as f64
    } else {
        let (a, b) = (v[below - 1], v[below]);
        (below - 1) as f64 + (x - a) / (b - a)
    };
    let r = if inc {
        at / (v.len() - 1) as f64
    } else {
        (at + 1.0) / (v.len() + 1) as f64
    };
    if digits >= 15.0 {
        return Ok(Val::Num(r));
    }
    let k = 10f64.powi(digits as i32);
    Ok(Val::Num(snap15(r * k).floor() / k))
}

pub(super) fn percentrank_inc(args: &[Expr], cx: &Context<'_>) -> Val {
    percent_rank(args, cx, true)
}

pub(super) fn percentrank_exc(args: &[Expr], cx: &Context<'_>) -> Val {
    percent_rank(args, cx, false)
}

/// `TRIMMEAN(配列, 割合)`: 上下から割合だけ除いた平均。
pub(super) fn trimmean(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let mut v = numbers(&args[..1], cx)?;
        sort_numbers(&mut v);
        Ok(lift(&[eval(&args[1], cx)], &|p| {
            done(num(&p[0], cx.sys).and_then(|p| {
                if !(0.0..1.0).contains(&p) || v.is_empty() {
                    return Err(Error::Num);
                }
                let cut = (v.len() as f64 * p / 2.0).floor() as usize;
                mean(&v[cut..v.len() - cut]).map(Val::Num)
            }))
        }))
    };
    done(go())
}

/// `MODE.MULT`: 最も多く現れる値を、先に出た順に縦に並べる。
pub(super) fn mode_mult(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let mut v = Vec::new();
        for a in args {
            // 直接書いた、数値でない文字列は数えない
            match numbers(std::slice::from_ref(a), cx) {
                Err(Error::Value) if matches!(a, Expr::Text(_)) => {}
                x => v.extend(x?),
            }
        }
        let mut seen: std::collections::HashMap<u64, usize> = Default::default();
        let mut count: Vec<(f64, u64)> = Vec::new();
        for x in v {
            let x = if x == 0.0 { 0.0 } else { x };
            let at = *seen.entry(x.to_bits()).or_insert_with(|| {
                count.push((x, 0));
                count.len() - 1
            });
            count[at].1 += 1;
        }
        let most = count.iter().map(|c| c.1).max().unwrap_or(0);
        if most < 2 {
            return Err(Error::NA);
        }
        let out: Vec<Val> = count
            .into_iter()
            .filter(|c| c.1 == most)
            .map(|c| Val::Num(c.0))
            .collect();
        Ok(array(out.len(), 1, out))
    };
    done(go())
}

/// `STDEVA`・`VARA` などの数値（範囲の中の文字列は 0、真偽値は 1・0。配列の中は数値だけ）。
fn values_a(args: &[Expr], cx: &Context<'_>) -> Result<Vec<f64>, Error> {
    let mut out = Vec::new();
    for e in args {
        let a = arg(e, cx);
        let in_cells = match &a {
            Arg::V(Val::Array(_)) => false,
            Arg::V(Val::Empty) => continue,
            Arg::V(v) => {
                out.push(num(v, cx.sys)?);
                continue;
            }
            _ => true,
        };
        let mut err = None;
        each_cell(&a, cx, &mut |c| match c {
            Cell::Num(x) => out.push(x),
            Cell::Bool(b) if in_cells => out.push(f64::from(u8::from(b))),
            Cell::Text(_) if in_cells => out.push(0.0),
            Cell::Err(e) => {
                err.get_or_insert(e);
            }
            _ => {}
        });
        if let Some(e) = err {
            return Err(e);
        }
    }
    Ok(out)
}

fn spread_a(args: &[Expr], cx: &Context<'_>, sample: bool, root: bool) -> Val {
    done(values_a(args, cx).and_then(|v| {
        let x = variance(&v, sample)?;
        Ok(Val::Num(if root { x.sqrt() } else { x }))
    }))
}

pub(super) fn stdeva(args: &[Expr], cx: &Context<'_>) -> Val {
    spread_a(args, cx, true, true)
}

pub(super) fn stdevpa(args: &[Expr], cx: &Context<'_>) -> Val {
    spread_a(args, cx, false, true)
}

pub(super) fn vara(args: &[Expr], cx: &Context<'_>) -> Val {
    spread_a(args, cx, true, false)
}

pub(super) fn varpa(args: &[Expr], cx: &Context<'_>) -> Val {
    spread_a(args, cx, false, false)
}

//! 近似曲線の当てはめ。

use super::{Trend, TrendKind};

/// 当てはめた曲線。
pub(super) struct Fit {
    kind: TrendKind,
    /// 係数（多項式は低い次数から。ほかは a・b）
    c: Vec<f64>,
    pub(super) r2: f64,
}

/// 1 次式の当てはめ（傾き・切片・決定係数）。
fn line(p: &[(f64, f64)]) -> Option<(f64, f64, f64)> {
    let n = p.len() as f64;
    if p.len() < 2 {
        return None;
    }
    let (mx, my) = (
        p.iter().map(|v| v.0 / n).sum::<f64>(),
        p.iter().map(|v| v.1 / n).sum::<f64>(),
    );
    let sxx: f64 = p.iter().map(|v| (v.0 - mx).powi(2)).sum();
    let sxy: f64 = p.iter().map(|v| (v.0 - mx) * (v.1 - my)).sum();
    let syy: f64 = p.iter().map(|v| (v.1 - my).powi(2)).sum();
    if !(sxx > 0.0 && sxx.is_finite() && syy.is_finite()) {
        return None;
    }
    let a = sxy / sxx;
    let r2 = if syy > 0.0 {
        sxy * sxy / sxx / syy
    } else {
        1.0
    };
    Some((a, my - a * mx, r2))
}

/// 多項式の当てはめ。x を -1〜1 に縮めて解いてから戻す。
fn polynomial(p: &[(f64, f64)], degree: usize) -> Option<(Vec<f64>, f64)> {
    let n = degree + 1;
    if p.len() < n {
        return None;
    }
    let (lo, hi) = p
        .iter()
        .fold((f64::MAX, f64::MIN), |a, v| (a.0.min(v.0), a.1.max(v.0)));
    let (mid, half) = (lo / 2.0 + hi / 2.0, hi / 2.0 - lo / 2.0);
    if !(half > 0.0 && half.is_finite()) {
        return None;
    }
    let mut m = vec![vec![0.0; n + 1]; n];
    for &(x, y) in p {
        let t = (x - mid) / half;
        for (i, row) in m.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate().take(n) {
                *v += t.powi((i + j) as i32);
            }
            row[n] += y * t.powi(i as i32);
        }
    }
    for i in 0..n {
        let k = (i..n).max_by(|a, b| m[*a][i].abs().total_cmp(&m[*b][i].abs()))?;
        m.swap(i, k);
        let d = m[i][i];
        if d.is_nan() || d.abs() <= 1e-12 {
            return None;
        }
        let row = m[i].clone();
        for (j, r) in m.iter_mut().enumerate() {
            if j != i {
                let f = r[i] / d;
                r.iter_mut().zip(&row).for_each(|(a, b)| *a -= f * b);
            }
        }
    }
    let scaled: Vec<f64> = (0..n).map(|i| m[i][n] / m[i][i]).collect();
    // ((x - mid) / half)^i を展開する
    let mut c = vec![0.0; n];
    let mut base = vec![1.0];
    for s in &scaled {
        for (a, b) in c.iter_mut().zip(&base) {
            *a += s * b;
        }
        let mut next = vec![0.0; base.len() + 1];
        for (i, b) in base.iter().enumerate() {
            next[i] -= b * mid / half;
            next[i + 1] += b / half;
        }
        base = next;
    }
    let my = p.iter().map(|v| v.1).sum::<f64>() / p.len() as f64;
    let at = |x: f64| c.iter().rev().fold(0.0, |s, k| s * x + k);
    let sse: f64 = p.iter().map(|v| (v.1 - at(v.0)).powi(2)).sum();
    let sst: f64 = p.iter().map(|v| (v.1 - my).powi(2)).sum();
    let r2 = if sst > 0.0 { 1.0 - sse / sst } else { 1.0 };
    c.iter().all(|v| v.is_finite()).then_some((c, r2))
}

impl Fit {
    /// 当てはめる。できない値（対数の取れない値など）なら `None`。
    pub(super) fn new(kind: TrendKind, p: &[(f64, f64)]) -> Option<Fit> {
        let of = |a: f64, b: f64, r2: f64| Fit {
            kind,
            c: vec![a, b],
            r2,
        };
        let mapped = |fx: fn(f64) -> f64, fy: fn(f64) -> f64| -> Option<Vec<(f64, f64)>> {
            let v: Vec<_> = p.iter().map(|v| (fx(v.0), fy(v.1))).collect();
            v.iter()
                .all(|v| v.0.is_finite() && v.1.is_finite())
                .then_some(v)
        };
        let same: fn(f64) -> f64 = |v| v;
        match kind {
            TrendKind::Linear => line(p).map(|l| of(l.0, l.1, l.2)),
            TrendKind::Exponential => {
                line(&mapped(same, f64::ln)?).map(|l| of(l.0, l.1.exp(), l.2))
            }
            TrendKind::Logarithmic => line(&mapped(f64::ln, same)?).map(|l| of(l.0, l.1, l.2)),
            TrendKind::Power => line(&mapped(f64::ln, f64::ln)?).map(|l| of(l.0, l.1.exp(), l.2)),
            TrendKind::Polynomial(n) => {
                let (c, r2) = polynomial(p, usize::from(n.clamp(2, 6)))?;
                Some(Fit { kind, c, r2 })
            }
            TrendKind::Average(_) => None,
        }
    }

    pub(super) fn at(&self, x: f64) -> f64 {
        let c = &self.c;
        match self.kind {
            TrendKind::Linear => c[0] * x + c[1],
            TrendKind::Exponential => c[1] * (c[0] * x).exp(),
            TrendKind::Logarithmic => c[0] * x.ln() + c[1],
            TrendKind::Power => c[1] * x.powf(c[0]),
            _ => c.iter().rev().fold(0.0, |s, k| s * x + k),
        }
    }

    pub(super) fn equation(&self) -> String {
        let c = &self.c;
        let tail = |v: f64| {
            if v == 0.0 {
                String::new()
            } else {
                let sign = if v < 0.0 { '-' } else { '+' };
                format!(" {sign} {}", short(v.abs()))
            }
        };
        match self.kind {
            TrendKind::Linear => format!("y = {}x{}", short(c[0]), tail(c[1])),
            TrendKind::Exponential => format!("y = {}e^({}x)", short(c[1]), short(c[0])),
            TrendKind::Logarithmic => format!("y = {}ln(x){}", short(c[0]), tail(c[1])),
            TrendKind::Power => format!("y = {}x^{}", short(c[1]), short(c[0])),
            _ => {
                let mut o = String::from("y =");
                for (i, v) in c.iter().enumerate().rev() {
                    let head = i + 1 == c.len();
                    let t = if head {
                        format!(" {}", short(*v))
                    } else {
                        tail(*v)
                    };
                    if t.is_empty() {
                        continue;
                    }
                    o.push_str(&t);
                    match i {
                        0 => {}
                        1 => o.push('x'),
                        _ => {
                            o.push('x');
                            o.push(['²', '³', '⁴', '⁵', '⁶'][(i - 2).min(4)]);
                        }
                    }
                }
                o
            }
        }
    }
}

/// 5 桁ほどの短い数。
pub(super) fn short(v: f64) -> String {
    let a = v.abs();
    if a != 0.0 && !(1e-4..1e6).contains(&a) {
        return format!("{v:.4e}").replace('e', "E");
    }
    let digits = if a >= 1.0 {
        4 - (a.log10().floor() as i32).clamp(0, 4)
    } else {
        4
    };
    let s = format!("{v:.*}", digits.max(0) as usize);
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        s
    }
}

/// 曲線の点（x・y）。`p` は x の順に並べる。
pub(super) fn curve(t: &Trend, p: &[(f64, f64)]) -> (Vec<(f64, f64)>, Option<Fit>) {
    if let TrendKind::Average(n) = t.kind {
        let n = usize::from(n.max(2));
        let avg = p
            .windows(n)
            .map(|w| (w[n - 1].0, w.iter().map(|v| v.1 / n as f64).sum()));
        return (avg.collect(), None);
    }
    let Some(f) = Fit::new(t.kind, p) else {
        return (Vec::new(), None);
    };
    let (Some(a), Some(b)) = (p.first(), p.last()) else {
        return (Vec::new(), None);
    };
    let far = |v: f64| {
        if v.is_finite() {
            v.clamp(0.0, 1e6)
        } else {
            0.0
        }
    };
    let (mut lo, hi) = (a.0 - far(t.back), b.0 + far(t.ahead));
    if matches!(t.kind, TrendKind::Logarithmic | TrendKind::Power) && lo <= 0.0 {
        lo = a.0;
    }
    let n = if t.kind == TrendKind::Linear { 1 } else { 60 };
    let list = (0..=n).map(|i| {
        let x = lo + (hi - lo) * f64::from(i) / f64::from(n);
        (x, f.at(x))
    });
    (list.filter(|v| v.1.is_finite()).collect(), Some(f))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_known_curves() {
        let xs = || (1..=6).map(f64::from);
        let fit = |k, f: fn(f64) -> f64| {
            let p: Vec<_> = xs().map(|x| (x, f(x))).collect();
            Fit::new(k, &p).unwrap()
        };
        type Case = (TrendKind, fn(f64) -> f64, &'static str);
        let cases: [Case; 5] = [
            (TrendKind::Linear, |x| 2.5 * x - 1.0, "y = 2.5x - 1"),
            (
                TrendKind::Exponential,
                |x| 3.0 * (0.5 * x).exp(),
                "y = 3e^(0.5x)",
            ),
            (
                TrendKind::Logarithmic,
                |x| 2.0 * x.ln() + 1.0,
                "y = 2ln(x) + 1",
            ),
            (TrendKind::Power, |x| 2.0 * x.powf(1.5), "y = 2x^1.5"),
            (
                TrendKind::Polynomial(2),
                |x| x * x - 2.0 * x + 3.0,
                "y = 1x² - 2x + 3",
            ),
        ];
        for (k, f, text) in cases {
            let got = fit(k, f);
            assert!((got.r2 - 1.0).abs() < 1e-9, "{k:?}");
            assert!((got.at(4.5) - f(4.5)).abs() < 1e-6, "{k:?}");
            assert_eq!(got.equation(), text);
        }
        // できないものは描かない
        assert!(Fit::new(TrendKind::Power, &[(1.0, -1.0), (2.0, 3.0)]).is_none());
        assert!(Fit::new(TrendKind::Linear, &[(1.0, 1.0), (1.0, 2.0)]).is_none());
        let t = Trend {
            kind: TrendKind::Average(3),
            ..Trend::default()
        };
        let p: Vec<_> = xs().map(|x| (x, x)).collect();
        assert_eq!(curve(&t, &p).0[0], (3.0, 2.0));
    }
}

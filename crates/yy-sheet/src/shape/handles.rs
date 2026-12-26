//! 組み込みの形の、調整のつまみ（Excel の黄色いつまみ）。
//!
//! つまみの位置を調整値の式で表し、動かした先に一番近くなる調整値を求める。

use super::geometry::point_on;

type P = (f64, f64);

/// つまみが変える調整値。
#[derive(Clone, Copy, Debug)]
struct Adj {
    /// `adj1` の番号
    i: usize,
    default: f64,
    lo: f64,
    hi: f64,
    /// 角度（60000 分の 1 度）
    angle: bool,
}

struct Handle {
    adj: Vec<Adj>,
    at: P,
}

/// 調整値の名前。1 つだけの形は番号のない名前になる。
fn key(name: &str, i: usize) -> String {
    let single = matches!(
        name,
        "roundRect"
            | "round1Rect"
            | "snip1Rect"
            | "triangle"
            | "parallelogram"
            | "trapezoid"
            | "hexagon"
            | "octagon"
            | "homePlate"
            | "chevron"
            | "plus"
            | "frame"
            | "diagStripe"
            | "donut"
            | "noSmoking"
            | "can"
            | "cube"
            | "bevel"
            | "foldedCorner"
            | "plaque"
            | "leftBracket"
            | "rightBracket"
            | "bracketPair"
            | "bracePair"
            | "teardrop"
            | "moon"
            | "sun"
            | "smileyFace"
    ) || name.starts_with("star");
    if single {
        "adj".into()
    } else {
        format!("adj{i}")
    }
}

fn find(adj: &[(String, f64)], i: usize) -> Option<&(String, f64)> {
    let name = format!("adj{i}");
    adj.iter()
        .find(|(k, _)| *k == name || (i == 1 && k == "adj"))
}

fn handles(name: &str, adj: &[(String, f64)], w: f64, h: f64) -> Vec<Handle> {
    let mut out: Vec<Handle> = Vec::new();
    let ss = w.min(h).max(1e-6);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let (mx, my) = (100_000.0 * w / ss, 100_000.0 * h / ss);
    let get = |i: usize, default: f64| find(adj, i).map_or(default, |x| x.1);
    let mut add = |list: &[(usize, f64, f64, f64)], at: &dyn Fn(&[f64]) -> P| {
        let adj: Vec<Adj> = list
            .iter()
            .map(|&(i, default, lo, hi)| Adj {
                i,
                default,
                lo,
                hi: hi.max(lo),
                angle: false,
            })
            .collect();
        let v: Vec<f64> = adj
            .iter()
            .map(|a| get(a.i, a.default).clamp(a.lo, a.hi) / 100_000.0)
            .collect();
        out.push(Handle { at: at(&v), adj });
    };
    const FREE: f64 = 21_600_000.0;
    let half = 50_000.0;
    let full = 100_000.0;
    match name {
        "bentConnector3" | "curvedConnector3" => {
            add(&[(1, half, -FREE, FREE)], &|v| (w * v[0], cy));
        }
        "bentConnector4" | "curvedConnector4" => {
            let (x, y) = (w * get(1, half) / full, h * get(2, half) / full);
            add(&[(1, half, -FREE, FREE)], &|v| (w * v[0], y / 2.0));
            add(&[(2, half, -FREE, FREE)], &|v| ((x + w) / 2.0, h * v[0]));
        }
        "bentConnector5" | "curvedConnector5" => {
            let (x, y, z) = (
                w * get(1, half) / full,
                h * get(2, half) / full,
                w * get(3, half) / full,
            );
            add(&[(1, half, -FREE, FREE)], &|v| (w * v[0], y / 2.0));
            add(&[(2, half, -FREE, FREE)], &|v| ((x + z) / 2.0, h * v[0]));
            add(&[(3, half, -FREE, FREE)], &|v| (w * v[0], (y + h) / 2.0));
        }
        "roundRect" | "plaque" => {
            add(&[(1, 16_667.0, 0.0, half)], &|v| (ss * v[0], 0.0));
        }
        "round1Rect" | "snip1Rect" => {
            add(&[(1, 16_667.0, 0.0, half)], &|v| (w - ss * v[0], 0.0));
        }
        "round2SameRect" | "snip2SameRect" => {
            add(&[(1, 16_667.0, 0.0, half)], &|v| (w - ss * v[0], 0.0));
            add(&[(2, 0.0, 0.0, half)], &|v| (ss * v[0], h));
        }
        "round2DiagRect" => {
            add(&[(1, 16_667.0, 0.0, half)], &|v| (ss * v[0], 0.0));
            add(&[(2, 0.0, 0.0, half)], &|v| (w - ss * v[0], 0.0));
        }
        "snip2DiagRect" => {
            add(&[(1, 0.0, 0.0, half)], &|v| (ss * v[0], 0.0));
            add(&[(2, 16_667.0, 0.0, half)], &|v| (w - ss * v[0], 0.0));
        }
        "triangle" => add(&[(1, half, 0.0, full)], &|v| (w * v[0], 0.0)),
        "parallelogram" => add(&[(1, 25_000.0, 0.0, mx)], &|v| (ss * v[0], 0.0)),
        "trapezoid" => add(&[(1, 25_000.0, 0.0, mx / 2.0)], &|v| (ss * v[0], 0.0)),
        "nonIsoscelesTrapezoid" => {
            add(&[(1, 25_000.0, 0.0, mx / 2.0)], &|v| (ss * v[0], 0.0));
            add(&[(2, 25_000.0, 0.0, mx / 2.0)], &|v| (w - ss * v[0], 0.0));
        }
        "hexagon" => add(&[(1, 25_000.0, 0.0, mx / 2.0)], &|v| (ss * v[0], 0.0)),
        "octagon" => add(&[(1, 29_289.0, 0.0, half)], &|v| (ss * v[0], 0.0)),
        n if n.starts_with("star") => {
            let (default, vf) = match n {
                "star4" => (12_500.0, 1.0),
                "star5" => (19_098.0, 1.10557),
                "star6" => (28_868.0, 1.0),
                "star7" => (34_601.0, 1.0521),
                "star10" => (42_533.0, 1.0),
                _ => (37_500.0, 1.0),
            };
            add(&[(1, default, 0.0, half)], &|v| {
                (cx, cy * vf * (1.0 - 2.0 * v[0]))
            });
        }
        "rightArrow" | "leftArrow" | "notchedRightArrow" => {
            let back = name == "leftArrow";
            let x = move |x: f64| if back { w - x } else { x };
            add(&[(1, half, 0.0, full)], &|v| (x(0.0), cy - cy * v[0]));
            add(&[(2, half, 0.0, mx)], &|v| (x(w - ss * v[0]), 0.0));
        }
        "downArrow" | "upArrow" => {
            let back = name == "upArrow";
            let y = move |y: f64| if back { h - y } else { y };
            add(&[(1, half, 0.0, full)], &|v| (cx - cx * v[0], y(0.0)));
            add(&[(2, half, 0.0, my)], &|v| (0.0, y(h - ss * v[0])));
        }
        "leftRightArrow" => {
            let l = (ss * get(2, half) / full).clamp(0.0, cx);
            add(&[(1, half, 0.0, full)], &|v| (w - l, cy - cy * v[0]));
            add(&[(2, half, 0.0, mx / 2.0)], &|v| (ss * v[0], 0.0));
        }
        "upDownArrow" => {
            let l = (ss * get(2, half) / full).clamp(0.0, cy);
            add(&[(1, half, 0.0, full)], &|v| (cx - cx * v[0], h - l));
            add(&[(2, half, 0.0, my / 2.0)], &|v| (0.0, ss * v[0]));
        }
        "homePlate" | "chevron" => add(&[(1, half, 0.0, mx)], &|v| (w - ss * v[0], 0.0)),
        "bentUpArrow" => {
            let q = ss * get(2, 25_000.0).clamp(0.0, half) / full;
            let t = ss * get(1, 25_000.0).clamp(0.0, full) / full;
            add(&[(1, 25_000.0, 0.0, full)], &|v| (0.0, h - ss * v[0]));
            add(&[(2, 25_000.0, 0.0, half)], &|v| (w - 2.0 * ss * v[0], 0.0));
            add(&[(3, 25_000.0, 0.0, half)], &|v| {
                (w - q - t / 2.0, ss * v[0])
            });
        }
        "plus" => add(&[(1, 25_000.0, 0.0, half)], &|v| (ss * v[0], 0.0)),
        "mathPlus" => add(&[(1, 23_520.0, 0.0, 73_490.0)], &|v| {
            (cx - w * 0.734_9 / 2.0, cy - ss * v[0] / 2.0)
        }),
        "mathMinus" => add(&[(1, 23_520.0, 0.0, full)], &|v| {
            (cx - w * 0.734_9 / 2.0, cy - h * v[0] / 2.0)
        }),
        "mathEqual" => {
            let gap = h * get(2, 11_760.0) / full / 2.0;
            let t = h * get(1, 23_520.0) / full;
            let x = cx - w * 0.734_9 / 2.0;
            add(&[(1, 23_520.0, 0.0, 36_745.0)], &|v| {
                (x, cy - gap - h * v[0])
            });
            add(
                &[(
                    2,
                    11_760.0,
                    0.0,
                    (full - 2.0 * t / h.max(1e-6) * full).max(0.0),
                )],
                &|v| (cx, cy + h * v[0] / 2.0),
            );
        }
        "frame" | "bevel" => add(&[(1, 12_500.0, 0.0, half)], &|v| (ss * v[0], 0.0)),
        "halfFrame" => {
            add(&[(1, 33_333.0, 0.0, my)], &|v| (0.0, ss * v[0]));
            add(&[(2, 33_333.0, 0.0, mx)], &|v| (ss * v[0], 0.0));
        }
        "corner" => {
            add(&[(1, half, 0.0, my)], &|v| (0.0, h - ss * v[0]));
            add(&[(2, half, 0.0, mx)], &|v| (ss * v[0], 0.0));
        }
        "diagStripe" => add(&[(1, half, 0.0, full)], &|v| (0.0, h * v[0])),
        "donut" | "noSmoking" => {
            let d = if name == "donut" { 25_000.0 } else { 18_750.0 };
            add(&[(1, d, 0.0, half)], &|v| (ss * v[0], cy));
        }
        "can" => add(&[(1, 25_000.0, 0.0, my.min(FREE))], &|v| (cx, ss * v[0])),
        "cube" => add(&[(1, 25_000.0, 0.0, full)], &|v| (0.0, ss * v[0])),
        "foldedCorner" => add(&[(1, 16_667.0, 0.0, half)], &|v| (w - ss * v[0], h)),
        "leftBrace" | "rightBrace" => {
            let k = get(2, half).clamp(0.0, full);
            let end = if name == "leftBrace" { 0.0 } else { w };
            add(
                &[(1, 8_333.0, 0.0, my * k.min(full - k) / full / 2.0)],
                &|v| (cx, ss * v[0]),
            );
            add(&[(2, half, 0.0, full)], &|v| (end, h * v[0]));
        }
        "leftBracket" | "rightBracket" => {
            let x = if name == "leftBracket" { 0.0 } else { w };
            add(&[(1, 8_333.0, 0.0, my / 2.0)], &|v| (x, ss * v[0]));
        }
        "bracketPair" => add(&[(1, 16_667.0, 0.0, half)], &|v| (0.0, ss * v[0])),
        "bracePair" => add(&[(1, 8_333.0, 0.0, 25_000.0)], &|v| (0.0, ss * v[0])),
        "wedgeRectCallout" | "wedgeRoundRectCallout" | "wedgeEllipseCallout" | "cloudCallout" => {
            add(
                &[(1, -20_833.0, -FREE, FREE), (2, 62_500.0, -FREE, FREE)],
                &|v| (cx + w * v[0], cy + h * v[1]),
            );
        }
        n if n.to_lowercase().contains("callout") => {
            let points: &[P] = match n.as_bytes().last() {
                Some(b'1') => &[(18_750.0, -8_333.0), (112_500.0, -38_333.0)],
                Some(b'2') => &[
                    (18_750.0, -8_333.0),
                    (18_750.0, -16_667.0),
                    (112_500.0, -46_667.0),
                ],
                Some(b'3') => &[
                    (18_750.0, -8_333.0),
                    (18_750.0, -16_667.0),
                    (100_000.0, -16_667.0),
                    (112_963.0, -8_333.0),
                ],
                _ => &[],
            };
            for (i, &(y, x)) in points.iter().enumerate() {
                add(
                    &[(i * 2 + 1, y, -FREE, FREE), (i * 2 + 2, x, -FREE, FREE)],
                    &|v| (w * v[1], h * v[0]),
                );
            }
        }
        "teardrop" => add(&[(1, full, 0.0, 2.0 * full)], &|v| (cx + cx * v[0], 0.0)),
        "moon" => add(&[(1, half, 0.0, 87_500.0)], &|v| (w * v[0], cy)),
        "sun" => add(&[(1, 25_000.0, 12_500.0, 46_875.0)], &|v| (w * v[0], cy)),
        "smileyFace" => add(&[(1, 4_653.0, -4_653.0, 4_653.0)], &|v| {
            (cx, h * (0.763_9 + v[0]))
        }),
        "wave" => add(&[(1, 12_500.0, 0.0, 20_000.0)], &|v| (0.0, h * v[0])),
        "blockArc" | "pie" | "chord" | "arc" => {
            let (a, b) = match name {
                "blockArc" => (10_800_000.0, 0.0),
                "pie" => (0.0, 16_200_000.0),
                "chord" => (2_700_000.0, 16_200_000.0),
                _ => (16_200_000.0, 0.0),
            };
            let turn = |i, default| Adj {
                i,
                default,
                lo: 0.0,
                hi: 21_599_999.0,
                angle: true,
            };
            let at = |v: f64, d: f64| point_on((cx, cy), (cx - d, cy - d), v / 60_000.0);
            let mut end = Handle {
                adj: vec![turn(2, b)],
                at: at(get(2, b), 0.0),
            };
            if name == "blockArc" {
                let v = get(3, 25_000.0).clamp(0.0, half);
                end.at = at(get(2, b), ss * v / full);
                end.adj.push(Adj {
                    i: 3,
                    default: 25_000.0,
                    lo: 0.0,
                    hi: half,
                    angle: false,
                });
            }
            out.push(Handle {
                adj: vec![turn(1, a)],
                at: at(get(1, a), 0.0),
            });
            out.push(end);
        }
        _ => {}
    }
    out
}

/// つまみの位置（形の左上から。ポイント）。
pub(super) fn points(name: &str, adj: &[(String, f64)], w: f64, h: f64) -> Vec<P> {
    handles(name, adj, w, h).into_iter().map(|h| h.at).collect()
}

/// `n` 番目のつまみを `to` へ動かしたときの調整値（すべての分）。
pub(super) fn drag(
    name: &str,
    adj: &[(String, f64)],
    (w, h): P,
    n: usize,
    to: P,
) -> Option<Vec<(String, f64)>> {
    let all = handles(name, adj, w, h);
    // 変えない調整値も、既定のものを書いておく（Excel と同じ）
    let mut out = adj.to_vec();
    for a in all.iter().flat_map(|h| &h.adj) {
        if find(&out, a.i).is_none() {
            out.push((key(name, a.i), a.default));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    let set = |list: &mut Vec<(String, f64)>, i: usize, v: f64| {
        let k = find(list, i).map(|x| x.0.clone());
        if let Some(x) = list.iter_mut().find(|x| Some(&x.0) == k.as_ref()) {
            x.1 = v;
        }
    };
    let pos = |list: &[(String, f64)]| handles(name, list, w, h).get(n).map(|h| h.at);
    let list = all.get(n)?.adj.clone();
    for _ in 0..6 {
        for a in &list {
            if a.angle {
                let v = (to.1 - h / 2.0).atan2(to.0 - w / 2.0).to_degrees();
                set(&mut out, a.i, (v.rem_euclid(360.0) * 60_000.0).round());
                continue;
            }
            // 位置は調整値にほぼ比例するので、傾きから求める
            let now = find(&out, a.i)?.1.clamp(a.lo, a.hi);
            let step = if now + 100.0 <= a.hi { 100.0 } else { -100.0 };
            set(&mut out, a.i, now);
            let p = pos(&out)?;
            set(&mut out, a.i, now + step);
            let q = pos(&out)?;
            let d = ((q.0 - p.0) / step, (q.1 - p.1) / step);
            let len = d.0 * d.0 + d.1 * d.1;
            let v = if len > 1e-18 {
                now + ((to.0 - p.0) * d.0 + (to.1 - p.1) * d.1) / len
            } else {
                now
            };
            set(&mut out, a.i, v.clamp(a.lo, a.hi));
        }
    }
    for x in &mut out {
        if !x.1.is_finite() {
            return None;
        }
        x.1 = x.1.round();
    }
    Some(out)
}

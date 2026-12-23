//! draw.io の標準図形のうち yydraw にないものの輪郭。
//!
//! 図形の大きさに合わせたステンシルの XML を作り、読み込みでは輪郭の画像にする。
use crate::drawio_import::Style;
use std::fmt::Write;

/// ステンシルの XML を組み立てる。経路は SVG の `M L Q C A Z` と、楕円 `E x y w h`。
struct Outline(String);
impl Outline {
    fn new(w: f64, h: f64) -> Self {
        Self(format!("<shape w='{w}' h='{h}'><foreground>"))
    }
    fn draw(mut self, paint: &str, path: &str) -> Self {
        let mut tokens = path.split_whitespace();
        let mut open = false;
        while let Some(command) = tokens.next() {
            let (name, keys): (_, &[&str]) = match command {
                "M" => ("move", &["x", "y"]),
                "L" => ("line", &["x", "y"]),
                "Q" => ("quad", &["x1", "y1", "x2", "y2"]),
                "C" => ("curve", &["x1", "y1", "x2", "y2", "x3", "y3"]),
                "A" => (
                    "arc",
                    &["rx", "ry", "large-arc-flag", "sweep-flag", "x", "y"],
                ),
                "E" => ("ellipse", &["x", "y", "w", "h"]),
                _ => ("close", &[]),
            };
            if name != "ellipse" && !open {
                self.0.push_str("<path>");
                open = true;
            }
            let _ = write!(self.0, "<{name}");
            for key in keys {
                let _ = write!(self.0, " {key}='{}'", tokens.next().unwrap_or("0"));
            }
            self.0.push_str("/>");
        }
        if open {
            self.0.push_str("</path>");
        }
        let _ = write!(self.0, "<{paint}/>");
        self
    }
    fn fill(self, path: &str) -> Self {
        self.draw("fillstroke", path)
    }
    fn line(self, path: &str) -> Self {
        self.draw("stroke", path)
    }
    /// 決まった色で塗る（線の色・線の太さには従わない）。
    fn tint(mut self, color: &str, path: &str) -> Self {
        let _ = write!(self.0, "<save/><fillcolor color='{color}'/>");
        self = self.draw("fill", path);
        self.0.push_str("<restore/>");
        self
    }
    /// 決まった色・太さの線。
    fn hairline(mut self, color: &str, width: f64, path: &str) -> Self {
        let _ = write!(
            self.0,
            "<save/><strokecolor color='{color}'/><strokewidth width='{width}'/>"
        );
        self = self.draw("stroke", path);
        self.0.push_str("<restore/>");
        self
    }
    fn end(self) -> String {
        self.0 + "</foreground></shape>"
    }
}
fn rect(x: f64, y: f64, w: f64, h: f64) -> String {
    let (r, b) = (x + w, y + h);
    format!("M {x} {y} L {r} {y} L {r} {b} L {x} {b} Z")
}

/// 上・右・下・左のうち、指定した辺だけに線のある矩形。
pub(crate) fn sides(w: f64, h: f64, on: [bool; 4]) -> String {
    let (w, h) = (w.max(1.), h.max(1.));
    let mut path = String::new();
    let lines = [
        (0., 0., w, 0.),
        (w, 0., w, h),
        (0., h, w, h),
        (0., 0., 0., h),
    ];
    for (_, (a, b, c, d)) in on.iter().zip(lines).filter(|(on, _)| **on) {
        let _ = write!(path, "M {a} {b} L {c} {d} ");
    }
    Outline::new(w, h)
        .draw("fill", &rect(0., 0., w, h))
        .line(&path)
        .end()
}

/// 矢印の図形（`mxgraph.arrows2`）。`dy` は種類によって高さの半分に対する割合か、軸の半分の太さ。
fn arrows(name: &str, s: &Style, w: f64, h: f64) -> Option<String> {
    let (cx, cy) = (w / 2., h / 2.);
    let get = |key: &str, default: f64| s.num(key).unwrap_or(default);
    let across = |key: &str, default: f64| get(key, default).clamp(0., w);
    let down = |key: &str, default: f64| get(key, default).clamp(0., h);
    let part = |key: &str, default: f64| get(key, default).clamp(0., 1.) * cy;
    let new = || Outline::new(w, h);
    // 上下が対称な形: 上半分の点から全体を作る
    let mirror = |top: &[(f64, f64)]| {
        let mut points = top.to_vec();
        points.extend(
            top.iter()
                .rev()
                .filter(|p| p.1 != cy)
                .map(|(x, y)| (*x, h - y)),
        );
        polygon(&points, false)
    };
    let notch = across("notch", 0.);
    let out = match name {
        "arrow" => {
            let (y, x) = (part("dy", 0.6), w - across("dx", 40.));
            new().fill(&mirror(&[(notch, cy), (0., y), (x, y), (x, 0.), (w, cy)]))
        }
        "twoWayArrow" => {
            let (y, d) = (part("dy", 0.6), get("dx", 35.).clamp(0., cx));
            let top = [(0., cy), (d, 0.), (d, y), (w - d, y), (w - d, 0.), (w, cy)];
            new().fill(&mirror(&top))
        }
        "stylisedArrow" => {
            let (y, x) = (part("dy", 0.6), w - across("dx", 40.));
            let top = [
                (notch, cy),
                (0., part("feather", 0.4)),
                (x, y),
                ((x - 10.).max(0.), 0.),
                (w, cy),
            ];
            new().fill(&mirror(&top))
        }
        "sharpArrow" | "sharpArrow2" => {
            let (y, x, tip) = (
                part("dy1", 0.67),
                w - across("dx1", 18.),
                w - across("dx2", 18.),
            );
            let back = if name == "sharpArrow2" {
                (w - across("dx3", 27.), part("dy3", 0.15))
            } else {
                // 頭の後ろの辺は、先の辺と平行
                ((x - (w - tip) * y / cy).max(0.), 0.)
            };
            new().fill(&mirror(&[
                (notch, cy),
                (0., y),
                (x, y),
                back,
                (tip, 0.),
                (w, cy),
            ]))
        }
        "calloutArrow" => {
            let (d, x, head) = (
                down("dy", 10.),
                w - across("dx", 20.),
                down("arrowHead", 10.),
            );
            let n = across("notch", 60.);
            let top = [
                (0., 0.),
                (n, 0.),
                (n, cy - d),
                (x, cy - d),
                (x, cy - d - head),
                (w, cy),
            ];
            new().fill(&mirror(&top))
        }
        "tailedArrow" | "tailedNotchedArrow" => {
            let (d, x) = (get("dy1", 10.).clamp(0., cy), w - across("dx1", 20.));
            let (head, tail) = (get("arrowHead", 20.), get("dy2", 30.).clamp(0., cy));
            let x2 = across("dx2", 25.);
            // 軸に入る斜めの辺は、切れ込みがあれば切れ込みと平行
            let slope = if name == "tailedNotchedArrow" && tail > 0. {
                notch * (tail - d) / tail
            } else {
                tail - d
            };
            let top = [
                (notch, cy),
                (0., cy - tail),
                (x2, cy - tail),
                (x2 + slope.max(0.), cy - d),
                (x, cy - d),
                (x, (cy - d - head).max(0.)),
                (w, cy),
            ];
            new().fill(&mirror(&top))
        }
        "stripedArrow" => {
            let (y, x, n) = (part("dy", 0.6), w - across("dx", 40.), across("notch", 25.));
            let bar = |a: f64, b: f64| rect(n * a, y, n * (b - a), h - 2. * y);
            let body = mirror(&[(n, y), (x, y), (x, 0.), (w, cy)]);
            new().fill(&format!("{body} {} {}", bar(0., 0.16), bar(0.32, 0.8)))
        }
        "bendArrow" | "bendDoubleArrow" | "jumpInArrow" => {
            let (d, x) = (down("dy", 15.), w - across("dx", 38.));
            let head = down("arrowHead", 55.);
            let (m, a, b) = (head / 2., head / 2. - d, head / 2. + d);
            let tip = format!("M {x} 0 L {w} {m} L {x} {head} L {x} {b}");
            if name == "jumpInArrow" {
                return Some(
                    new()
                        .fill(&format!(
                            "{tip} A {x} {} 0 0 0 {h} A {x} {} 0 1 {x} {a} Z",
                            (h - b).max(1.),
                            (h - a).max(1.)
                        ))
                        .end(),
                );
            }
            let double = name == "bendDoubleArrow";
            let (l, r) = if double { (a, b) } else { (0., 2. * d) };
            let foot = if double {
                let y = h - across("dx", 38.);
                format!("L {r} {y} L {head} {y} L {m} {h} L 0 {y} L {l} {y}")
            } else {
                format!("L {r} {h} L {d} {} L 0 {h}", h - down("notch", 0.))
            };
            if s.on("rounded") {
                let k = 2. * d;
                new().fill(&format!(
                    "{tip} L {} {b} A 2 2 0 0 {r} {} {foot} L {l} {} A {k} {k} 0 1 {} {a} L {x} {a} Z",
                    r + 2.,
                    b + 2.,
                    a + k,
                    l + k
                ))
            } else {
                new().fill(&format!("{tip} L {r} {b} {foot} L {l} {a} L {x} {a} Z"))
            }
        }
        "uTurnArrow" => {
            let (d, head) = (down("dy", 11.), down("arrowHead", 43.));
            let (a, b) = (head / 2. - d, head / 2. + d);
            let r = ((h - a) / 2.).max(1.);
            let inner = ((h - 2. * d - b) / 2.).max(0.5);
            let x = r.min(w);
            new().fill(&format!(
                "M {x} 0 L {} {} L {x} {head} L {x} {b} A {inner} {inner} 0 0 {x} {y} L {w} {y} L {w} {h} L {x} {h} A {r} {r} 0 1 {x} {a} Z",
                (x + across("dx2", 25.)).min(w),
                head / 2.,
                y = b + 2. * inner
            ))
        }
        "quadArrow" | "calloutQuadArrow" | "triadArrow" | "calloutDoubleArrow" => {
            let (d, x) = (down("dy", 10.), across("dx", 20.));
            let head = d + down("arrowHead", 10.);
            let n = get("notch", 24.);
            // 右向きの腕。中心からの位置
            let arm = |reach: f64, box_x: f64, box_y: f64| {
                let base = reach - x;
                let mut v = vec![];
                if box_x > d {
                    v.push((box_x, -box_y));
                    v.push((box_x, -d));
                } else {
                    v.push((d, -d));
                }
                v.extend([
                    (base, -d),
                    (base, -head),
                    (reach, 0.),
                    (base, head),
                    (base, d),
                ]);
                if box_x > d {
                    v.push((box_x, d));
                }
                v
            };
            let points: Vec<(f64, f64)> = match name {
                "calloutDoubleArrow" => {
                    let right = arm(cx, n.max(d + 0.01), cy);
                    let left = right.iter().map(|(a, b)| (-a, -b));
                    let corner = [(n, cy), (-n, cy)];
                    (right.iter().copied())
                        .chain([corner[0], corner[1]])
                        .chain(left)
                        .chain([(-n, -cy)])
                        .map(|(a, b)| (cx + a, cy + b))
                        .collect()
                }
                "triadArrow" => {
                    // 下辺に沿った左右の腕と、上向きの腕。`arrowHead` は頭の幅
                    let half = down("arrowHead", 40.) / 2.;
                    let y = h - half;
                    vec![
                        (cx + d, y - d),
                        (w - x, y - d),
                        (w - x, y - half),
                        (w, y),
                        (w - x, h),
                        (w - x, y + d),
                        (x, y + d),
                        (x, h),
                        (0., y),
                        (x, y - half),
                        (x, y - d),
                        (cx - d, y - d),
                        (cx - d, x),
                        (cx - half, x),
                        (cx, 0.),
                        (cx + half, x),
                        (cx + d, x),
                    ]
                }
                _ => {
                    let n = if name == "quadArrow" { 0. } else { n };
                    let turn = |k: u32, (a, b): (f64, f64)| match k {
                        0 => (cx + a, cy + b),
                        1 => (cx - b, cy + a),
                        2 => (cx - a, cy - b),
                        _ => (cx + b, cy - a),
                    };
                    (0..4)
                        .flat_map(|k| {
                            let reach = if k % 2 == 0 { cx } else { cy };
                            arm(reach, n, n).into_iter().map(move |p| turn(k, p))
                        })
                        .collect()
                }
            };
            new().fill(&polygon(&points, false))
        }
        "calloutDouble90Arrow" => {
            let (d, t) = (down("dy1", 10.), across("dx1", 20.));
            let (x, y) = (across("dx2", 70.), down("dy2", 70.));
            let head = d + down("arrowHead", 10.);
            let (mx, my) = (x / 2., y / 2.);
            new().fill(&polygon(
                &[
                    (0., 0.),
                    (x, 0.),
                    (x, my - d),
                    (w - t, my - d),
                    (w - t, my - head),
                    (w, my),
                    (w - t, my + head),
                    (w - t, my + d),
                    (x, my + d),
                    (x, y),
                    (mx + d, y),
                    (mx + d, h - t),
                    (mx + head, h - t),
                    (mx, h),
                    (mx - head, h - t),
                    (mx - d, h - t),
                    (mx - d, y),
                    (0., y),
                ],
                false,
            ))
        }
        _ => return None,
    };
    Some(out.end())
}
/// UML の境界・実体・制御の記号。
fn robustness(new: Outline, name: &str, w: f64, h: f64) -> Outline {
    match name {
        "umlBoundary" => {
            let x = w / 6.;
            new.fill(&format!("E {x} 0 {} {h}", w - x)).line(&format!(
                "M 0 {} L 0 {} M 0 {cy} L {x} {cy}",
                h / 4.,
                h * 0.75,
                cy = h / 2.
            ))
        }
        "umlEntity" => new.fill(&format!("E 0 0 {w} {h}")).line(&format!(
            "M {} {h} L {} {h}",
            w / 8.,
            w * 7. / 8.
        )),
        _ => {
            let (a, b, y) = (w * 3. / 8., w * 5. / 8., h / 8.);
            new.fill(&format!("E 0 {y} {w} {}", h - y))
                .line(&format!("M {b} 0 L {a} {y} L {b} {}", h / 4.))
        }
    }
}

/// 図形の名前に対応する輪郭。`quarter` は時計回りの 90° 単位の向き。
pub(crate) fn outline(name: &str, s: &Style, w: f64, h: f64, quarter: u8) -> Option<String> {
    let (w, h) = (w.max(1.), h.max(1.));
    let (cx, cy) = (w / 2., h / 2.);
    let size = |key: &str, default: f64, limit: f64| s.num(key).unwrap_or(default).clamp(0., limit);
    let new = || Outline::new(w, h);
    let whole = rect(0., 0., w, h);
    let round = format!("E 0 0 {w} {h}");
    if let Some(name) = name.strip_prefix("mxgraph.basic.") {
        return (quarter == 0).then(|| basic(name, s, w, h))?;
    }
    if let Some(name) = name.strip_prefix("mxgraph.arrows2.") {
        return (quarter == 0).then(|| arrows(name, s, w, h))?;
    }
    let plain = !name.starts_with("mxgraph.");
    let name = name.strip_prefix("mxgraph.flowchart.").unwrap_or(name);
    // 向きを変えても描けるもの
    match (name, quarter) {
        ("crossbar", 0 | 2) => {
            return Some(
                new()
                    .line(&format!(
                        "M 0 {cy} L {w} {cy} M 0 0 L 0 {h} M {w} 0 L {w} {h}"
                    ))
                    .end(),
            );
        }
        ("crossbar", _) => {
            return Some(
                new()
                    .line(&format!(
                        "M {cx} 0 L {cx} {h} M 0 0 L {w} 0 M 0 {h} L {w} {h}"
                    ))
                    .end(),
            );
        }
        ("cube", 1) => {
            let d = size("size", 20., w.min(h));
            let (x, y) = (w - d, h - d);
            return Some(
                new()
                    .fill(&format!(
                        "M {d} 0 L {w} 0 L {w} {y} L {x} {h} L 0 {h} L 0 {d} Z"
                    ))
                    .line(&format!("M 0 {d} L {x} {d} L {x} {h} M {x} {d} L {w} 0"))
                    .end(),
            );
        }
        _ if quarter != 0 => return None,
        _ => {}
    }
    let out = match name {
        // 名前だけの or・xor は論理回路の図形
        "or" if plain => new().fill(&format!("M 0 0 Q {w} 0 {w} {cy} Q {w} {h} 0 {h} Z")),
        "xor" => new().fill(&format!(
            "M 0 0 Q {w} 0 {w} {cy} Q {w} {h} 0 {h} Q {cx} {cy} 0 0 Z"
        )),
        "switch" => new().fill(&format!(
            "M 0 0 Q {cx} {cy} {w} 0 Q {cx} {cy} {w} {h} Q {cx} {cy} 0 {h} Q {cx} {cy} 0 0 Z"
        )),
        "isoRectangle" => {
            let d = (w * 0.5774 / 2.).min(cy);
            let (a, b) = (cy - d, cy + d);
            new().fill(&format!("M {cx} {a} L {w} {cy} L {cx} {b} L 0 {cy} Z"))
        }
        "isoCube" | "isoCube2" => iso_cube(w, h),
        "lollipop" => {
            let d = size("size", 10., w.min(h));
            new()
                .fill(&format!("E {} 0 {d} {d}", cx - d / 2.))
                .line(&format!("M {cx} {d} L {cx} {h}"))
        }
        "requires" => {
            let d = size("size", 10., w.min(h));
            new().line(&format!(
                "M {} 0 A {} {} 0 0 {} 0 M {cx} {} L {cx} {h}",
                cx - d / 2.,
                d / 2.,
                d / 2.,
                cx + d / 2.,
                d / 2.
            ))
        }
        "requiredInterface" => new().line(&format!("M 0 0 Q {w} 0 {w} {cy} Q {w} {h} 0 {h}")),
        "providedRequiredInterface" => {
            let d = 2. + size("inset", 2., w / 4.);
            let (a, b) = (w - 2. * d, h - 2. * d);
            new()
                .fill(&format!("E 0 {d} {a} {b}"))
                .line(&format!("M {cx} 0 Q {w} 0 {w} {cy} Q {w} {h} {cx} {h}"))
        }
        "note" | "note2" => {
            let d = size("size", 30., w.min(h));
            let x = w - d;
            new()
                .fill(&format!("M 0 0 L {x} 0 L {w} {d} L {w} {h} L 0 {h} Z"))
                .line(&format!("M {x} 0 L {x} {d} L {w} {d}"))
        }
        "card" => {
            let d = size("size", 30., w.min(h));
            new().fill(&format!("M {d} 0 L {w} 0 L {w} {h} L 0 {h} L 0 {d} Z"))
        }
        "cube" => {
            let d = size("size", 20., w.min(h));
            let (x, y) = (w - d, h - d);
            new()
                .fill(&format!(
                    "M 0 0 L {x} 0 L {w} {d} L {w} {h} L {d} {h} L 0 {y} Z"
                ))
                .line(&format!("M {d} {h} L {d} {d} L 0 0 M {d} {d} L {w} {d}"))
        }
        "folder" => {
            let (tw, th) = (size("tabWidth", 60., w), size("tabHeight", 20., h));
            let (a, b) = if s.get("tabPosition") == Some("left") {
                (0., tw)
            } else {
                (w - tw, w)
            };
            new()
                .fill(&rect(a, 0., b - a, th))
                .fill(&rect(0., th, w, h - th))
        }
        "component" | "module" => {
            let (jw, jh) = if name == "module" {
                (20., 10.)
            } else {
                (32., 12.)
            };
            let (dx, dy) = (size("jettyWidth", jw, w), size("jettyHeight", jh, h / 2.));
            let y0 = dy.min(h - dy);
            let y1 = (y0 + 2. * dy).min(h - dy);
            new()
                .fill(&rect(dx / 2., 0., w - dx / 2., h))
                .fill(&rect(0., y0, dx, dy))
                .fill(&rect(0., y1, dx, dy))
        }
        "umlFrame" => {
            let (tw, th) = (size("width", 60., w), size("height", 30., h));
            let (x, y) = ((tw - 10.).max(0.), (th - 15.).max(0.));
            new()
                .fill(&format!("M 0 0 L {tw} 0 L {tw} {y} L {x} {th} L 0 {th} Z"))
                .line(&format!("M {tw} 0 L {w} 0 L {w} {h} L 0 {h} L 0 {th}"))
        }
        "umlLifeline" => {
            let d = size("size", 40., h);
            let head = match s.get("participant") {
                None => new().fill(&rect(0., 0., w, d)),
                Some("umlActor") => {
                    let (neck, arm, hip) = (d / 4., d / 3., d * 2. / 3.);
                    new()
                        .fill(&format!("E {} 0 {} {neck}", w / 4., cx))
                        .line(&format!("M {cx} {neck} L {cx} {hip} M 0 {arm} L {w} {arm}"))
                        .line(&format!("M 0 {d} L {cx} {hip} L {w} {d}"))
                }
                Some(kind @ ("umlBoundary" | "umlEntity" | "umlControl")) => {
                    robustness(new(), kind, w, d)
                }
                Some(_) => new().fill(&format!("E 0 0 {w} {d}")),
            };
            if s.get("lifelineDashed") == Some("0") || h - d < 1. {
                head.line(&format!("M {cx} {d} L {cx} {h}"))
            } else {
                // 図形の線の設定と別に、縦の線だけを破線にする
                let step = ((h - d) / 1000.).max(6.);
                let mut path = String::new();
                let mut y = d;
                while y < h {
                    let _ = write!(path, "M {cx} {y} L {cx} {} ", (y + step / 2.).min(h));
                    y += step;
                }
                head.line(&path)
            }
        }
        "umlBoundary" | "umlEntity" | "umlControl" => robustness(new(), name, w, h),
        "startState" => new().fill(&format!(
            "E {} {} {} {}",
            w.min(8.) / 2.,
            h.min(8.) / 2.,
            (w - 8.).max(1.),
            (h - 8.).max(1.)
        )),
        "actor" => new().fill(&format!(
            "M 0 {h} C 0 {a} 0 {b} {cx} {b} C {l} {b} {l} 0 {cx} 0 C {r} 0 {r} {b} {cx} {b} C {w} {b} {w} {a} {w} {h} Z",
            a = h * 0.6,
            b = h * 0.4,
            l = w / 6.,
            r = w * 5. / 6.
        )),
        "datastore" => {
            let d = (h / 8.).min(cy);
            let arc = |y: f64, k: f64| format!("C 0 {a} {w} {a} {w} {y}", a = y + k * d * 4. / 3.);
            let mut out = new().fill(&format!(
                "M 0 {d} {} L {w} {y} C {w} {b} 0 {b} 0 {y} Z",
                arc(d, -1.),
                y = h - d,
                b = h + d / 3.
            ));
            for y in [d, d * 1.5, d * 2.] {
                out = out.line(&format!("M 0 {y} {}", arc(y, 1.)));
            }
            out
        }
        "cylinder3" if s.get("lid") == Some("0") => {
            let d = size("size", 15., cy);
            new().fill(&format!(
                "M 0 0 A {cx} {d} 0 0 {w} 0 L {w} {y} A {cx} {d} 0 1 0 {y} Z",
                y = h - d
            ))
        }
        "ext" if s.on("double") && s.on("rounded") => {
            let d = (w.min(h) * 0.15).min(60.);
            new()
                .fill(&corners(0., 0., w, h, [(d, true); 4]))
                .fill(&corners(2., 2., (w - 4.).max(1.), (h - 4.).max(1.), [(d, true); 4]))
        }
        "gitTag" => {
            let d = size("tabSize", 8., w.min(cy));
            let (x, r) = (size("tabInset", 4., w), size("holeSize", 1., cy));
            new()
                .fill(&polygon(
                    &[(0., d), (0., h - d), (d, h), (w, h), (w, 0.), (d, 0.)],
                    false,
                ))
                .tint("stroke", &format!("E {} {} {} {}", x - r, cy - r, r * 2., r * 2.))
        }
        "mermaidPerson" => {
            let d = (w * 0.46).min(h * 0.767);
            let top = d * 0.865;
            let body = (h - top).max(1.);
            let r = (body * 0.3).min(cx);
            new()
                .fill(&corners(0., h - body, w, body, [(r, true); 4]))
                .fill(&format!("E {} 0 {d} {d}", cx - d / 2.))
        }
        "mermaidUsecaseActor" => {
            // 大きさは一定で、図形の中央に描く
            let k = (w / 56.).min(h / 72.);
            let (ox, oy) = (cx - 28. * k, cy - 36. * k);
            let at = |points: &[(f64, f64)]| -> Vec<(f64, f64)> {
                points.iter().map(|(x, y)| (ox + x * k, oy + y * k)).collect()
            };
            let head = |y: f64, r: f64| {
                format!("E {} {} {} {}", cx - r * k, oy + y * k, 2. * r * k, 2. * r * k)
            };
            match s.get("actorType") {
                Some("hollow") => new().fill(&head(4., 9.)).fill(&polygon(
                    &at(&[
                        (6., 26.),
                        (50., 26.),
                        (50., 36.),
                        (34., 36.),
                        (50., 53.),
                        (41., 64.),
                        (28., 49.),
                        (15., 64.),
                        (6., 53.),
                        (22., 36.),
                        (6., 36.),
                    ]),
                    false,
                )),
                Some("awesome") => {
                    let p = at(&[(4., 66.), (4., 33.), (28., 33.), (52., 33.), (52., 66.)]);
                    new().fill(&head(2., 13.)).fill(&format!(
                        "M {} {} Q {} {} {} {} Q {} {} {} {} Z",
                        p[0].0, p[0].1, p[1].0, p[1].1, p[2].0, p[2].1, p[3].0, p[3].1, p[4].0, p[4].1
                    ))
                }
                _ => {
                    let line = |a: (f64, f64), b: (f64, f64)| {
                        let p = at(&[a, b]);
                        format!("M {} {} L {} {} ", p[0].0, p[0].1, p[1].0, p[1].1)
                    };
                    new().fill(&head(0., 12.)).line(
                        &[
                            line((28., 24.), (28., 44.)),
                            line((11., 31.), (45., 31.)),
                            line((28., 44.), (13., 64.)),
                            line((28., 44.), (43., 64.)),
                        ]
                        .concat(),
                    )
                }
            }
        }
        "smileyFace" => {
            let (ex, ey, r) = (w / 3., h / 3., w.min(h) / 20.);
            let eye = |x: f64| format!("E {} {} {} {}", x - r, ey - r, r * 2., r * 2.);
            let (a, b) = (w / 4., w * 0.75);
            let mouth = match s.get("smileyType") {
                Some("neutral") => format!("M {ex} {y} L {} {y}", w - ex, y = h * 0.733),
                Some("sad") => {
                    format!("M {a} {y} A {a} {} 0 1 {b} {y}", h / 4., y = h * 0.733)
                }
                _ => format!("M {a} {y} A {a} {} 0 0 {b} {y}", h / 4., y = h * 0.567),
            };
            new()
                .fill(&round)
                .tint("#666666", &eye(ex))
                .tint("#666666", &eye(w - ex))
                .hairline("#666666", 1., &mouth)
        }
        "mindmapBang" => {
            // 外へふくらんだ弧をつないだ輪郭（弧の端は枠の内側の楕円の上）
            let n = 16;
            let at = |i: u32| {
                let (y, x) = (f64::from(i) * std::f64::consts::TAU / f64::from(n)).sin_cos();
                let k = (x.abs().powi(4) + y.abs().powi(4)).powf(-0.25);
                (cx * (1. + x * k), cy * (1. + y * k))
            };
            let start = at(0);
            let mut path = format!("M {} {}", start.0, start.1);
            for i in 1..=n {
                let (p, q) = (at(i - 1), at(i));
                let m = ((p.0 + q.0) / 2., (p.1 + q.1) / 2.);
                let c = (m.0 + (cx - m.0) * 0.25, m.1 + (cy - m.1) * 0.25);
                let _ = write!(path, " Q {} {} {} {}", c.0, c.1, q.0, q.1);
            }
            new().fill(&format!("{path} Z"))
        }
        "zigzag" if plain => {
            // 1 往復が高さと同じ長さの折れ線。端は中ほどの高さ
            let n = (w / h).round().clamp(1., 500.);
            let step = w / n;
            let mut path = format!("M 0 {cy}");
            for i in 0..n as u32 {
                let x = f64::from(i) * step;
                let _ = write!(path, " L {} 0 L {} {h}", x + step / 4., x + step * 0.75);
            }
            new().line(&format!("{path} L {w} {cy}"))
        }
        "umlDestroy" => new().line(&format!("M 0 0 L {w} {h} M {w} 0 L 0 {h}")),
        "endState" => {
            let d = 4f64.min(w / 4.).min(h / 4.);
            new()
                .line(&round)
                .fill(&format!("E {d} {d} {} {}", w - 2. * d, h - 2. * d))
        }
        "ext" if s.on("double") && !s.on("rounded") => {
            let d = 2. + size("margin", 0., w.min(h) / 4.);
            new().fill(&whole).line(&rect(d, d, w - 2. * d, h - 2. * d))
        }
        "doubleEllipse" => {
            let d = size("margin", 4., w.min(h) / 5.);
            new()
                .fill(&round)
                .line(&format!("E {d} {d} {} {}", w - 2. * d, h - 2. * d))
        }
        "rhombus" if s.on("double") => {
            let d = 4f64.min(w / 5.).min(h / 5.);
            let (r, b) = (w - d, h - d);
            new()
                .fill(&format!("M {cx} 0 L {w} {cy} L {cx} {h} L 0 {cy} Z"))
                .line(&format!("M {cx} {d} L {r} {cy} L {cx} {b} L {d} {cy} Z"))
        }
        "associativeEntity" => new()
            .fill(&whole)
            .line(&format!("M {cx} 0 L {w} {cy} L {cx} {h} L 0 {cy} Z")),
        "orEllipse" | "or" | "or_2" => new()
            .fill(&round)
            .line(&format!("M 0 {cy} L {w} {cy} M {cx} 0 L {cx} {h}")),
        "sumEllipse" | "summing_function" | "summing_junction" => {
            let (a, b) = (0.146 * w, 0.146 * h);
            let (c, d) = (w - a, h - b);
            new()
                .fill(&round)
                .line(&format!("M {a} {b} L {c} {d} M {c} {b} L {a} {d}"))
        }
        "lineEllipse" => new()
            .fill(&round)
            .line(&if s.get("line") == Some("vertical") {
                format!("M {cx} 0 L {cx} {h}")
            } else {
                format!("M 0 {cy} L {w} {cy}")
            }),
        "tapeData" | "sequential_data" => new().fill(&round).line(&format!("M {cx} {h} L {w} {h}")),
        "sortShape" | "sort" => new()
            .fill(&format!("M {cx} 0 L {w} {cy} L {cx} {h} L 0 {cy} Z"))
            .line(&format!("M 0 {cy} L {w} {cy}")),
        "collate" => new().fill(&format!("M 0 0 L {w} 0 L 0 {h} L {w} {h} Z")),
        "loopLimit" | "loop_limit" => {
            let d = size("size", 20., cx.min(h));
            let (x, y) = (w - d, d * 0.8);
            new().fill(&format!(
                "M {d} 0 L {x} 0 L {w} {y} L {w} {h} L 0 {h} L 0 {y} Z"
            ))
        }
        "display" => {
            let (a, r) = (w / 4., (w / 4.).min(cy));
            let x = w - r;
            new().fill(&format!(
                "M 0 {cy} L {a} 0 L {x} 0 A {r} {cy} 0 1 {x} {h} L {a} {h} Z"
            ))
        }
        "dataStorage" | "stored_data" => {
            let d = w / 10.;
            new().fill(&format!(
                "M {d} 0 L {w} 0 Q {} {cy} {w} {h} L {d} {h} Q -{d} {cy} {d} 0 Z",
                w - 2. * d
            ))
        }
        "direct_data" => {
            let d = w / 10.;
            let x = w - d;
            new()
                .fill(&format!(
                    "M {d} 0 L {x} 0 A {d} {cy} 0 1 {x} {h} L {d} {h} A {d} {cy} 0 1 {d} 0 Z"
                ))
                .line(&format!("M {x} 0 A {d} {cy} 0 0 {x} {h}"))
        }
        "internalStorage" => {
            let (x, y) = (size("dx", 20., w), size("dy", 20., h));
            new()
                .fill(&whole)
                .line(&format!("M 0 {y} L {w} {y} M {x} 0 L {x} {h}"))
        }
        "tape" => {
            let d = size("size", 0.4, 1.) * h / 2.;
            let (a, b, y) = (w / 4., w * 0.75, h - d);
            new().fill(&format!(
                "M 0 {d} Q {a} {} {cx} {d} Q {b} 0 {w} {d} L {w} {y} Q {b} {} {cx} {y} Q {a} {h} 0 {y} Z",
                2. * d,
                h - 2. * d
            ))
        }
        "corner" => {
            let (x, y) = (size("dx", 20., w), size("dy", 20., h));
            new().fill(&format!(
                "M 0 0 L {w} 0 L {w} {y} L {x} {y} L {x} {h} L 0 {h} Z"
            ))
        }
        "tee" => {
            let (d, y) = (size("dx", 20., w) / 2., size("dy", 20., h));
            let (a, b) = (cx - d, cx + d);
            new().fill(&format!(
                "M 0 0 L {w} 0 L {w} {y} L {b} {y} L {b} {h} L {a} {h} L {a} {y} L 0 {y} Z"
            ))
        }
        "message" => new()
            .fill(&whole)
            .line(&format!("M 0 0 L {cx} {cy} L {w} 0")),
        "curlyBracket" => {
            let s_x = w * s.num("size").unwrap_or(0.5).clamp(0., 1.);
            let arc = s.num("arcSize").unwrap_or(20.) / 2.;
            let r = if s.on("rounded") { arc } else { 0. };
            let (a, b) = (r.min((w - s_x) / 2.), r.min(h / 4.));
            let c = r.min(s_x / 2.);
            new().line(&format!(
                "M {w} 0 L {} 0 Q {s_x} 0 {s_x} {b} L {s_x} {} Q {s_x} {cy} {} {cy} L 0 {cy} M {} {cy} Q {s_x} {cy} {s_x} {} L {s_x} {} Q {s_x} {h} {} {h} L {w} {h}",
                s_x + a, cy - b, s_x - c, s_x - c, cy + b, h - b, s_x + a
            ))
        }
        "annotation_1" => new().line(&format!("M {w} 0 L 0 0 L 0 {h} L {w} {h}")),
        "annotation_2" => new().line(&format!(
            "M {w} 0 L {cx} 0 L {cx} {h} L {w} {h} M 0 {cy} L {cx} {cy}"
        )),
        _ => return None,
    };
    Some(out.end())
}

/// 斜め上から見た立方体。
fn iso_cube(w: f64, h: f64) -> Outline {
    let (cx, d) = (w / 2., (w * 0.5774 / 2.).min(h / 2.));
    let (t, b) = (2. * d, h - d);
    Outline::new(w, h)
        .fill(&format!(
            "M {cx} 0 L {w} {d} L {w} {b} L {cx} {h} L 0 {b} L 0 {d} Z"
        ))
        .line(&format!(
            "M 0 {d} L {cx} {t} L {w} {d} M {cx} {t} L {cx} {h}"
        ))
}
/// 多角形の経路。`flip` は逆回り（中を抜く穴）。
fn polygon(points: &[(f64, f64)], flip: bool) -> String {
    let mut points = points.to_vec();
    if flip {
        points.reverse();
    }
    let points: Vec<_> = points.iter().map(|(x, y)| format!("{x} {y}")).collect();
    format!("M {} Z", points.join(" L "))
}
/// `n` 本の角がある星。`inner` は谷の深さ（中心から外側までの割合）。
fn star(n: u32, inner: f64, w: f64, h: f64) -> String {
    let points: Vec<_> = (0..n * 2)
        .map(|i| {
            let k = if i % 2 == 0 { 1. } else { inner };
            let (s, c) = (f64::from(i) * std::f64::consts::PI / f64::from(n)).sin_cos();
            (w / 2. * (1. + k * s), h / 2. * (1. - k * c))
        })
        .collect();
    polygon(&points, false)
}
/// 角ごとの形を変えた矩形。角は左上から時計回りで、切り取りの大きさ（負なら内へ丸める）と
/// 丸めるかどうか。
fn corners(x: f64, y: f64, w: f64, h: f64, cuts: [(f64, bool); 4]) -> String {
    let (r, b) = (x + w, y + h);
    let limit = w.min(h) / 2.;
    let at = [(x, y), (r, y), (r, b), (x, b)];
    // 各角へ入る向きと出る向き
    let ways = [
        ((0., 1.), (1., 0.)),
        ((-1., 0.), (0., 1.)),
        ((0., -1.), (-1., 0.)),
        ((1., 0.), (0., -1.)),
    ];
    let mut out = String::new();
    for (i, ((cut, round), ((cx, cy), (a, c)))) in cuts.iter().zip(at.iter().zip(ways)).enumerate()
    {
        let d = cut.abs().min(limit);
        let command = if i == 0 { "M" } else { "L" };
        let (x1, y1) = (cx + a.0 * d, cy + a.1 * d);
        let (x2, y2) = (cx + c.0 * d, cy + c.1 * d);
        let _ = write!(out, "{command} {x1} {y1} ");
        if *round && d > 0. {
            let sweep = u8::from(*cut > 0.);
            let _ = write!(out, "A {d} {d} 0 {sweep} {x2} {y2} ");
        } else if d > 0. {
            let _ = write!(out, "L {x2} {y2} ");
        }
    }
    out + "Z"
}
/// 「基本」（`mxgraph.basic`）の図形のうち、yydraw の図形に割り当てないもの。
fn basic(name: &str, s: &Style, w: f64, h: f64) -> Option<String> {
    let (cx, cy) = (w / 2., h / 2.);
    let limit = w.min(h) / 2.;
    let get = |key: &str, default: f64| s.num(key).unwrap_or(default);
    let inset = |default: f64| get("dx", default).clamp(0., limit);
    let new = || Outline::new(w, h);
    // 上から時計回りの割合の、楕円の上の点。`k` は中心からの距離の割合
    let round = |t: f64, k: f64| {
        let (sin, cos) = (t * std::f64::consts::TAU).sin_cos();
        (cx * (1. + k * sin), cy * (1. - k * cos))
    };
    let angles = |a: f64, b: f64| {
        let (a, b) = (get("startAngle", a), get("endAngle", b));
        let large = u8::from((b - a).rem_euclid(1.) >= 0.5);
        (a, b, large)
    };
    let out = match name {
        "10_point_star" => new().fill(&star(10, 0.75, w, h)),
        "12_point_star" => new().fill(&star(12, 0.75, w, h)),
        "acute_triangle" if s.num("dx").is_some_and(|v| v != 0.5) => {
            let x = get("dx", 0.5).clamp(0., 1.) * w;
            new().fill(&polygon(&[(0., h), (x, 0.), (w, h)], false))
        }
        "obtuse_triangle" => {
            let x = get("dx", 0.25).clamp(0., 1.) * w;
            new().fill(&polygon(&[(x, h), (0., 0.), (w, h)], false))
        }
        "arc" => {
            let (a, b, large) = angles(0.3, 0.1);
            let (p, q) = (round(a, 1.), round(b, 1.));
            new().line(&format!(
                "M {} {} A {cx} {cy} {large} 1 {} {}",
                p.0, p.1, q.0, q.1
            ))
        }
        "pie" => {
            let (a, b, large) = angles(0.2, 0.9);
            let (p, q) = (round(a, 1.), round(b, 1.));
            new().fill(&format!(
                "M {cx} {cy} L {} {} A {cx} {cy} {large} 1 {} {} Z",
                p.0, p.1, q.0, q.1
            ))
        }
        "chord" => {
            let (a, b, large) = angles(0.25, 0.75);
            let (p, q) = (round(a, 1.), round(b, 1.));
            new().fill(&format!(
                "M {} {} A {cx} {cy} {large} 1 {} {} Z",
                p.0, p.1, q.0, q.1
            ))
        }
        "partConcEllipse" => {
            let (a, b, large) = angles(0.25, 0.5);
            let k = 1. - get("arcWidth", 0.5).clamp(0., 1.);
            let (p, q) = (round(a, 1.), round(b, 1.));
            let (r, t) = (round(b, k), round(a, k));
            let (rx, ry) = (cx * k, cy * k);
            new().fill(&format!(
                "M {} {} A {cx} {cy} {large} 1 {} {} L {} {} A {rx} {ry} {large} 0 {} {} Z",
                p.0, p.1, q.0, q.1, r.0, r.1, t.0, t.1
            ))
        }
        "half_circle" => new().fill(&format!("M 0 0 A {cx} {h} 0 0 {w} 0 Z")),
        "cone" => {
            let y = h * 0.9;
            new().fill(&format!(
                "M 0 {y} L {cx} 0 L {w} {y} A {cx} {} 0 1 0 {y} Z",
                h - y
            ))
        }
        "cone2" => {
            let x = get("dx", 0.5).clamp(0., 1.) * w;
            let y = get("dy", 0.9).clamp(0., 1.) * h;
            new().fill(&format!(
                "M 0 {y} L {x} 0 L {w} {y} A {cx} {} 0 1 0 {y} Z",
                h - y
            ))
        }
        "drop" => {
            let r = cx.min(h * 0.65);
            let y = h - r;
            new().fill(&format!(
                "M {cx} 0 L {} {} A {cx} {r} 1 1 {} {} Z",
                cx + cx * 0.9,
                y - r * 0.436,
                cx - cx * 0.9,
                y - r * 0.436
            ))
        }
        "frame" | "rounded_frame" => {
            let d = inset(10.);
            let (iw, ih) = (w - 2. * d, h - 2. * d);
            if name == "frame" {
                let hole = [(d, d), (w - d, d), (w - d, h - d), (d, h - d)];
                new().fill(&(rect(0., 0., w, h) + " " + &polygon(&hole, true)))
            } else {
                // 穴も外側と同じ向きに描くため、輪は外周・内周の 2 回に分けて描く
                let (r, q) = (d * 2., d);
                let ring = format!(
                    "{} M {} {d} L {} {d} Q {d} {d} {d} {} L {d} {} Q {d} {} {} {} L {} {} Q {} {} {} {} L {} {} Q {} {d} {} {d} Z",
                    corners(0., 0., w, h, [(r, true); 4]),
                    d + iw - q,
                    d + q,
                    d + q,
                    d + ih - q,
                    d + ih,
                    d + q,
                    d + ih,
                    d + iw - q,
                    d + ih,
                    d + iw,
                    d + ih,
                    d + iw,
                    d + ih - q,
                    d + iw,
                    d + q,
                    d + iw,
                    d + iw - q
                );
                new().fill(&ring)
            }
        }
        "frame_corner" => {
            let d = inset(10.);
            new().fill(&polygon(
                &[(0., 0.), (w, 0.), (w - d, d), (d, d), (d, h - d), (0., h)],
                false,
            ))
        }
        "plaque" => new().fill(&corners(
            0.,
            0.,
            w,
            h,
            [(-(get("dx", 6.) * 2.).clamp(0., limit), true); 4],
        )),
        "plaque_frame" => {
            let d = inset(10.);
            let cut = [(-d, true); 4];
            new().fill(&corners(0., 0., w, h, cut)).line(&corners(
                d / 2.,
                d / 2.,
                w - d,
                h - d,
                cut,
            ))
        }
        "corner_round_rect" | "three_corner_round_rect" | "diag_round_rect" | "diag_snip_rect" => {
            let round = name != "diag_snip_rect";
            let d = (get("dx", 6.) * 2.).clamp(0., limit);
            let cuts = match name {
                "corner_round_rect" => [d, 0., 0., 0.],
                "three_corner_round_rect" => [d, d, 0., d],
                _ => [d, 0., d, 0.],
            };
            new().fill(&corners(0., 0., w, h, cuts.map(|d| (d, round))))
        }
        "diag_stripe" => {
            let d = get("dx", 10.).clamp(0., w);
            let y = get("dy", d * h / w).clamp(0., h);
            new().fill(&polygon(
                &[(w - d, 0.), (w, 0.), (0., h), (0., h - y)],
                false,
            ))
        }
        "button" => {
            let d = inset(10.);
            let (r, b) = (w - d, h - d);
            new().fill(&rect(0., 0., w, h)).line(&format!(
                "{} M 0 0 L {d} {d} M {w} 0 L {r} {d} M {w} {h} L {r} {b} M 0 {h} L {d} {b}",
                rect(d, d, w - 2. * d, h - 2. * d)
            ))
        }
        "layered_rect" => {
            let d = inset(10.);
            let (a, b) = (w - d, h - d);
            new()
                .fill(&rect(d, d, a, b))
                .fill(&rect(d / 2., d / 2., a, b))
                .fill(&rect(0., 0., a, b))
        }
        "isocube" => iso_cube(w, h),
        "pyramid" => {
            let k = |key: &str, default: f64| get(key, default).clamp(0., 1.);
            let (x1, x2) = (k("dx1", 0.4) * w, k("dx2", 0.6) * w);
            let (y1, y2) = (k("dy1", 0.9) * h, k("dy2", 0.8) * h);
            new()
                .fill(&polygon(&[(x1, 0.), (w, y2), (x2, h), (0., y1)], false))
                .line(&format!("M {x1} 0 L {x2} {h}"))
        }
        "pointed_oval" => new().fill(&format!(
            "M {cx} 0 C 0 {a} 0 {b} {cx} {h} C {w} {b} {w} {a} {cx} 0 Z",
            a = h * 0.285,
            b = h * 0.715
        )),
        "x" => {
            let (a, b, m, n) = (w * 0.29, w * 0.71, h * 0.296, h * 0.704);
            new().fill(&polygon(
                &[
                    (0., 0.),
                    (a, 0.),
                    (cx, m),
                    (b, 0.),
                    (w, 0.),
                    (w * 0.655, cy),
                    (w, h),
                    (b, h),
                    (cx, n),
                    (a, h),
                    (0., h),
                    (w * 0.345, cy),
                ],
                false,
            ))
        }
        "octagon2" => {
            let d = (get("dx", 15.) * 2.).clamp(0., limit);
            new().fill(&corners(0., 0., w, h, [(d, false); 4]))
        }
        "6_point_star" => {
            let (a, b, m, n) = (w * 0.24, w * 0.76, h * 0.342, h * 0.658);
            new().fill(&polygon(
                &[
                    (a, 0.),
                    (cx, h * 0.17),
                    (b, 0.),
                    (b, m),
                    (w, cy),
                    (b, n),
                    (b, h),
                    (cx, h * 0.83),
                    (a, h),
                    (a, n),
                    (0., cy),
                    (a, m),
                ],
                false,
            ))
        }
        "8_point_star" => {
            // 角が辺の 7/24 の所に並ぶ
            let k = 7. / 24.;
            let (a, b, m, n) = (w * k, w * (1. - k), h * k, h * (1. - k));
            let (x, y) = (w * 5. / 24., h * 5. / 24.);
            new().fill(&polygon(
                &[
                    (a, 0.),
                    (cx, y),
                    (b, 0.),
                    (b, m),
                    (w, m),
                    (w - x, cy),
                    (w, n),
                    (b, n),
                    (b, h),
                    (cx, h - y),
                    (a, h),
                    (a, n),
                    (0., n),
                    (x, cy),
                    (0., m),
                    (a, m),
                ],
                false,
            ))
        }
        "document" => {
            let (x, y) = (w * 0.85, h * 0.145);
            new()
                .fill(&polygon(
                    &[(0., 0.), (x, 0.), (w, y), (w, h), (0., h)],
                    false,
                ))
                .line(&format!(
                    "M {x} 0 Q {} {} {} {} L {w} {y}",
                    w * 0.87,
                    y / 2.,
                    w * 0.8,
                    y * 0.64
                ))
        }
        "cloud_rect" => {
            // 辺に沿って小さな弧を並べる
            let d = (w.min(h) / 45.).max(0.5);
            let mut path = format!("M {d} {d}");
            let sides = [
                ((d, d), (w - d, d), (0., -1.)),
                ((w - d, d), (w - d, h - d), (1., 0.)),
                ((w - d, h - d), (d, h - d), (0., 1.)),
                ((d, h - d), (d, d), (-1., 0.)),
            ];
            for (p, q, out) in sides {
                let length = (q.0 - p.0).abs() + (q.1 - p.1).abs();
                let n = (length / (d * 3.4)).round().clamp(1., 200.) as u32;
                for i in 1..=n {
                    let at = |t: f64| (p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t);
                    let m = at((f64::from(i) - 0.5) / f64::from(n));
                    let e = at(f64::from(i) / f64::from(n));
                    let _ = write!(
                        path,
                        " Q {} {} {} {}",
                        m.0 + out.0 * d * 2.,
                        m.1 + out.1 * d * 2.,
                        e.0,
                        e.1
                    );
                }
            }
            new().fill(&format!("{path} Z"))
        }
        "patternFillRect" => {
            let step = get("step", 5.).max(w.max(h) / 400.).max(0.5);
            let kind = s.get("fillStyle").unwrap_or("none");
            let mut path = String::new();
            let span = |from: f64, step: f64, to: f64| {
                let n = ((to - from) / step).floor().max(0.) as u32;
                (0..=n).map(move |i| from + f64::from(i) * step)
            };
            if matches!(kind, "vert" | "grid") {
                for x in span(0., step, w) {
                    let _ = write!(path, "M {x} 0 L {x} {h} ");
                }
            }
            if matches!(kind, "hor" | "grid") {
                for y in span(0., step, h) {
                    let _ = write!(path, "M 0 {y} L {w} {y} ");
                }
            }
            for (on, flip) in [
                (matches!(kind, "diag" | "diagGrid"), false),
                (matches!(kind, "diagRev" | "diagGrid"), true),
            ] {
                // x + y = v の線を枠で切る
                for v in span(0., step * 1.41, w + h).filter(|_| on) {
                    let (a, b) = ((v - h).max(0.), v.min(w));
                    let x = |x: f64| if flip { w - x } else { x };
                    let _ = write!(path, "M {} {} L {} {} ", x(a), v - a, x(b), v - b);
                }
            }
            let color = s
                .get("fillStrokeColor")
                .filter(|c| c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()))
                .unwrap_or("#cccccc");
            let width = get("fillStrokeWidth", 1.).clamp(0.1, 100.);
            new()
                .draw("fill", &rect(0., 0., w, h))
                .hairline(color, width, &path)
                .line(&rect(0., 0., w, h))
        }
        "shaded_button" => {
            let d = inset(10.);
            let (r, b) = (w - d, h - d);
            let base = s.color("fillColor").flatten().unwrap_or(0xe6e6e6);
            // 白・黒を混ぜた 4 辺の色
            let mix = |to: f64, k: f64| {
                let c = |shift: u32| {
                    let v = f64::from(base >> shift & 255);
                    (v + (to - v) * k).round() as u32
                };
                format!("#{:02x}{:02x}{:02x}", c(16), c(8), c(0))
            };
            let side = |p: [(f64, f64); 4]| polygon(&p, false);
            new()
                .draw("fill", &rect(0., 0., w, h))
                .tint(&mix(255., 0.2), &side([(0., h), (0., 0.), (d, d), (d, b)]))
                .tint(&mix(255., 0.5), &side([(0., 0.), (w, 0.), (r, d), (d, d)]))
                .tint(&mix(0., 0.25), &side([(w, 0.), (w, h), (r, b), (r, d)]))
                .tint(&mix(0., 0.5), &side([(0., h), (d, b), (r, b), (w, h)]))
        }
        "wave" | "wave2" => {
            let d = get("dy", 0.3).clamp(0., 1.) * h / 2.;
            let (a, b, y) = (w / 4., w * 0.75, h - d);
            new().fill(&format!(
                "M 0 {d} Q {a} {} {cx} {d} Q {b} {} {w} {d} L {w} {y} Q {b} {} {cx} {y} Q {a} {} 0 {y} Z",
                -d,
                3. * d,
                h + d,
                h - 3. * d
            ))
        }
        "banner" => {
            let (d, y) = (w / 5., h / 5.);
            let (a, b) = (w - d, h - y);
            new()
                .fill(&polygon(
                    &[
                        (0., y),
                        (d * 1.5, y),
                        (d * 1.5, h),
                        (0., h),
                        (d / 2., (y + h) / 2.),
                    ],
                    false,
                ))
                .fill(&polygon(
                    &[
                        (w, y),
                        (a - d / 2., y),
                        (a - d / 2., h),
                        (w, h),
                        (w - d / 2., (y + h) / 2.),
                    ],
                    false,
                ))
                .fill(&rect(d, 0., w - 2. * d, b))
        }
        "no_symbol" => {
            let (x, y) = (w * 0.15, h * 0.15);
            let ring = format!(
                "M 0 {cy} A {cx} {cy} 1 1 {w} {cy} A {cx} {cy} 1 1 0 {cy} Z M {x} {cy} A {0} {1} 1 0 {2} {cy} A {0} {1} 1 0 {x} {cy} Z",
                cx - x,
                cy - y,
                w - x
            );
            let (a, b) = (round(0.875, 0.7), round(0.375, 0.7));
            let (dx, dy) = (x * 0.35, y * 0.35);
            new().fill(&ring).fill(&polygon(
                &[
                    (a.0 + dx, a.1 - dy),
                    (b.0 + dx, b.1 - dy),
                    (b.0 - dx, b.1 + dy),
                    (a.0 - dx, a.1 + dy),
                ],
                false,
            ))
        }
        "smiley" => {
            let (ew, eh) = (w * 0.061, h * 0.163);
            new()
                .fill(&format!("E 0 0 {w} {h}"))
                .tint(
                    "stroke",
                    &format!("E {} {} {ew} {eh}", w * 0.245, h * 0.275),
                )
                .tint(
                    "stroke",
                    &format!("E {} {} {ew} {eh}", w * 0.694, h * 0.275),
                )
                .line(&format!(
                    "M {a} {y} C {a} {m} {b} {m} {b} {y}",
                    a = w * 0.112,
                    b = w * 0.888,
                    y = h * 0.551,
                    m = h * 0.93
                ))
                .line(&format!(
                    "M {} {y} L {} {z} M {} {y} L {} {z}",
                    w * 0.163,
                    w * 0.061,
                    w * 0.837,
                    w * 0.939,
                    y = h * 0.52,
                    z = h * 0.582
                ))
        }
        "tick" => new().fill(&polygon(
            &[
                (0., h * 0.6),
                (w * 0.15, h * 0.45),
                (w * 0.35, h * 0.68),
                (w * 0.85, 0.),
                (w, h * 0.12),
                (w * 0.37, h),
            ],
            false,
        )),
        "loud_callout" => new().fill(&star(14, 0.7, w, h)),
        "cross2" => {
            let d = get("dx", 15.).clamp(0., w.min(h)) / 2.;
            let (l, r, t, b) = (cx - d, cx + d, cy - d, cy + d);
            new().fill(&polygon(
                &[
                    (l, 0.),
                    (r, 0.),
                    (r, t),
                    (w, t),
                    (w, b),
                    (r, b),
                    (r, h),
                    (l, h),
                    (l, b),
                    (0., b),
                    (0., t),
                    (l, t),
                ],
                false,
            ))
        }
        "zigzag" | "zig_zag" => {
            let n = (w / 20.).round().clamp(2., 200.) as u32 * 2;
            let points: Vec<_> = (0..=n)
                .map(|i| {
                    let x = w * f64::from(i) / f64::from(n);
                    format!("{x} {}", if i % 2 == 0 { h } else { 0. })
                })
                .collect();
            new().line(&format!("M {}", points.join(" L ")))
        }
        "polygon" => {
            // `polyCoords=[[x,y],…]` は大きさに対する割合
            let v: Vec<f64> = s
                .get("polyCoords")?
                .split(['[', ']', ',', ' '])
                .filter_map(|v| v.parse().ok())
                .filter(|v: &f64| v.is_finite() && v.abs() <= 100.)
                .take(2000)
                .collect();
            let points: Vec<_> = v.chunks_exact(2).map(|p| (p[0] * w, p[1] * h)).collect();
            if points.len() < 2 {
                return None;
            }
            let path = polygon(&points, false);
            if s.on("polyline") {
                new().line(path.trim_end_matches(" Z"))
            } else {
                new().fill(&path)
            }
        }
        _ => return None,
    };
    Some(out.end())
}

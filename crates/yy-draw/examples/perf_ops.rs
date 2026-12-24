//! マウスの移動・ドラッグ・画面 1 枚の描画の処理を、図の種類ごとに測る。
//! `cargo run --release -p yy-draw --example perf_ops [図の種類…]`
//! 値は繰り返しの中央値（ミリ秒）。
use std::{hint::black_box, time::Instant};
use yy_draw::{
    render::{Export, Renderer},
    *,
};

fn median(n: usize, mut f: impl FnMut(usize)) -> f64 {
    let mut times: Vec<f64> = (0..n)
        .map(|i| {
            let t = Instant::now();
            f(i);
            t.elapsed().as_secs_f64() * 1000.
        })
        .collect();
    times.sort_by(f64::total_cmp);
    times[n / 2]
}
/// `SCALE=倍率` で図形と線の数を増やす。
fn size() -> usize {
    let scale = std::env::var("SCALE").ok().and_then(|v| v.parse().ok());
    600 * scale.unwrap_or(1)
}
/// 図形 600・直交線など 575 本の図。
fn base() -> (Document, Vec<Id>) {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    let shapes = [Shape::Rectangle, Shape::Ellipse, Shape::Cylinder];
    let mut ids = vec![];
    for i in 0..size() {
        let p = Point::new((i % 30) as f64 * 160., (i / 30) as f64 * 160.);
        ids.push(d.add_node(shapes[i % 3], p, None));
        d.nodes.last_mut().unwrap().label = format!("処理 {i}");
    }
    for i in 0..size() - 20 {
        let b = if i % 2 == 0 { i + 1 } else { i + 30 };
        if b < ids.len() {
            let end = |node, side| Endpoint::Attached { node, side };
            d.connect(end(ids[i], 1), end(ids[b], 3), true);
        }
    }
    (d, ids)
}
// NEW
/// 図形を含む容器 30 個（`folded` 個を折りたたむ）。
fn contain(d: &mut Document, folded: usize) {
    let inner: Vec<(Id, Rect)> = d.nodes.iter().map(|n| (n.id, n.rect)).collect();
    for i in 0..30 {
        let (x, y) = ((i % 10) * 3, (i / 10) * 6);
        let r = Rect {
            x: x as f64 * 160. - 20.,
            y: y as f64 * 160. - 40.,
            w: 470.,
            h: 5.5 * 160.,
        };
        let head = d.add_node(Shape::Rectangle, Point::new(r.x, r.y), None);
        d.nodes.last_mut().unwrap().rect = r;
        let mut all = vec![head];
        all.extend(
            (inner.iter())
                .filter(|(_, n)| r.contains(n.center()))
                .map(|(id, _)| id),
        );
        let group = d.make_container(&all, None).unwrap();
        if i < folded {
            d.toggle_fold(group);
        }
    }
}
/// draw.io の輪郭の図形を並べた図。
fn imported(kinds: &[&str], extra: &str) -> Document {
    let mut xml = String::from("<mxGraphModel><root><mxCell id='0'/><mxCell id='1' parent='0'/>");
    for i in 0..600 {
        xml += &format!(
            "<mxCell id='n{i}' value='処理 {i}' style='{};{extra}' vertex='1' parent='1'><mxGeometry x='{}' y='{}' width='120' height='80' as='geometry'/></mxCell>",
            kinds[i % kinds.len()],
            (i % 30) * 160,
            (i / 30) * 160
        );
    }
    for i in 0..580 {
        let b = if i % 2 == 0 { i + 1 } else { i + 30 };
        if b < 600 {
            xml += &format!(
                "<mxCell id='e{i}' style='edgeStyle=orthogonalEdgeStyle;{extra}' edge='1' parent='1' source='n{i}' target='n{b}'><mxGeometry relative='1' as='geometry'/></mxCell>"
            );
        }
    }
    xml += "</root></mxGraphModel>";
    let renderer = Renderer::new(None);
    let t = Instant::now();
    let d = drawio_import::import(xml.as_bytes(), &renderer, &jobs::Control::default()).unwrap();
    println!("  import_ms={:.1}", t.elapsed().as_secs_f64() * 1000.);
    d
}
// END
fn scene(kind: &str) -> Option<Document> {
    #[allow(unused_mut)]
    let (mut d, _) = base();
    match kind {
        "plain" => {}
        // NEW
        "container" => contain(&mut d, 0),
        "folded" => contain(&mut d, 5),
        "online" => {
            // 60 本の線の途中から、別の図形へ
            let lines: Vec<Id> = d.connectors.iter().map(|c| c.id).collect();
            for i in 0..60 {
                let node = d.nodes[i * 9].id;
                let line = lines[i * 9 + 4];
                d.connect(
                    Endpoint::OnLine { line, at: 0.5 },
                    Endpoint::Attached { node, side: 2 },
                    true,
                );
            }
        }
        "styled" | "shadow" | "gradient" | "rotated" | "opacity" => {
            let on = |k: &str| kind == k || kind == "styled";
            for (i, n) in d.nodes.iter_mut().enumerate() {
                n.style.shadow = on("shadow");
                n.style.gradient = on("gradient").then_some((0xffcc00, (i % 5) as u8));
                n.style.rotation = if on("rotated") && i % 4 == 0 { 30. } else { 0. };
                n.style.opacity = if kind == "opacity" { 50 } else { 100 };
            }
        }
        "outline" => {
            d = imported(
                &[
                    "shape=mxgraph.arrows2.arrow",
                    "shape=mxgraph.basic.star",
                    "shape=zigzag",
                ],
                "",
            )
        }
        "drawio" => {
            d = imported(
                &[
                    "rounded=1;whiteSpace=wrap;html=1",
                    "ellipse;html=1",
                    "shape=step;html=1",
                ],
                "shadow=1",
            )
        }
        // END
        _ => return None,
    }
    d.validate().unwrap();
    Some(d)
}
fn main() {
    let mut kinds: Vec<String> = std::env::args().skip(1).collect();
    if kinds.is_empty() {
        kinds = [
            "plain",
            "container",
            "folded",
            "online",
            "styled",
            "outline",
            "drawio",
        ]
        .map(String::from)
        .to_vec();
    }
    for kind in kinds {
        println!("[{kind}]");
        if let Some(d) = scene(&kind) {
            measure(d);
        }
    }
}
fn measure(mut d: Document) {
    let row = |name: &str, v: f64| println!("  {name:<16}{v:9.3}");
    let near = Point::new(2321.5, 1611.);
    // マウスの移動ごと
    row(
        "nearest_port",
        median(41, |_| {
            black_box(d.nearest_port(near, 6.));
        }),
    );
    row(
        "attach_near",
        median(41, |_| {
            black_box(d.attach_near(near, 10.));
        }),
    );
    row(
        "hit_miss",
        median(21, |_| {
            black_box(geometry::hit_where(&d, near, 6., |_| true));
        }),
    );
    // 画面の更新ごと（移動中）
    let picked: Vec<Id> = d.nodes.iter().skip(33).take(3).map(|n| n.id).collect();
    let mut cache = router::Cache::default();
    let mut moving = d.clone();
    row(
        "preview_move",
        median(21, |i| {
            moving.nodes[33].rect.x += i as f64;
            cache.prepare(&moving);
            for c in moving.connectors.iter().take(8) {
                black_box(cache.route(c));
            }
        }),
    );
    row("preview_still", median(41, |_| cache.prepare(&moving)));
    // NEW
    row(
        "touched",
        median(21, |_| {
            black_box(d.touched(&picked));
        }),
    );
    row(
        "shown",
        median(21, |_| {
            black_box(d.shown());
        }),
    );
    let lines = d.line_targets(None, |_| true);
    row(
        "attach_again",
        median(21, |_| {
            black_box(lines.attach(near, 6.));
        }),
    );
    row(
        "attach_line",
        median(21, |_| {
            black_box(d.attach_line(near, 6., None, |_| true));
        }),
    );
    // END
    // 文書の操作
    row(
        "clone",
        median(21, |_| {
            black_box(d.clone());
        }),
    );
    row("translate", median(21, |_| d.translate(&picked, 1., 0.)));
    row(
        "expand",
        median(21, |_| {
            black_box(d.expanded_selection(&picked));
        }),
    );
    let all: Vec<Id> = d.nodes.iter().map(|n| n.id).collect();
    row(
        "expand_all",
        median(5, |_| {
            black_box(d.expanded_selection(&all));
        }),
    );
    row(
        "units_all",
        median(5, |_| {
            black_box(d.layout_units(&all));
        }),
    );
    // NEW
    row(
        "contents_all",
        median(5, |_| {
            black_box(d.without_contents(&all));
        }),
    );
    row("settle_all", median(3, |_| d.clone().settle(&all, None)));
    // END
    row(
        "bounds",
        median(9, |_| {
            black_box(d.bounds());
        }),
    );
    row("validate", median(9, |_| d.validate().unwrap()));
    let bytes = format::encode(&d).unwrap();
    row(
        "encode",
        median(5, |_| {
            black_box(format::encode(&d).unwrap());
        }),
    );
    row(
        "decode",
        median(5, |_| {
            black_box(format::decode(&bytes).unwrap());
        }),
    );
    row(
        "drawio_export",
        median(3, |_| {
            black_box(drawio::export(&d, None).unwrap());
        }),
    );
    // 画面 1 枚
    let renderer = Renderer::new(Some(include_bytes!(
        "../../yy-win/fonts/UDEVGothic-Regular.ttf"
    )));
    let view = Export {
        bounds: Rect {
            x: -60.,
            y: -60.,
            w: 1700.,
            h: 1000.,
        },
        background: None,
        grid: false,
        text: false,
        selected: vec![],
    };
    row(
        "cold_frame",
        median(1, |_| {
            renderer.raster(&d, &view, 1.).unwrap();
        }),
    );
    row(
        "same_frame",
        median(11, |_| {
            renderer.raster(&d, &view, 1.).unwrap();
        }),
    );
    let w = d.nodes[33].rect.w;
    row(
        "resize_frame",
        median(15, |i| {
            d.nodes[33].rect.w = w + i as f64 * 2.;
            renderer.raster(&d, &view, 1.).unwrap();
        }),
    );
    row(
        "drag_frame",
        median(15, |_| {
            d.translate(&picked, 3., 0.);
            renderer.raster(&d, &view, 1.).unwrap();
        }),
    );
    let mut pan = view.clone();
    row(
        "pan_frame",
        median(15, |i| {
            pan.bounds.x = -60. + i as f64 * 7.;
            renderer.raster(&d, &pan, 1.).unwrap();
        }),
    );
    let mut sel = view.clone();
    sel.selected = (d.nodes.iter().take(40).map(|n| n.id))
        .chain(d.connectors.iter().rev().take(40).map(|c| c.id))
        .collect();
    row(
        "selected_frame",
        median(9, |_| {
            renderer.raster(&d, &sel, 1.).unwrap();
        }),
    );
    sel.selected = all.clone();
    row(
        "selected_all",
        median(5, |_| {
            renderer.raster(&d, &sel, 1.).unwrap();
        }),
    );
    row(
        "zoom_frame",
        median(5, |i| {
            renderer.raster(&d, &view, 1.1 + i as f64 * 0.1).unwrap();
        }),
    );
}

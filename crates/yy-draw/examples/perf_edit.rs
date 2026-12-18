//! 編集1回ごとの再描画（サイズ変更のドラッグ1回分など）の時間。
//! 画面（白地・方眼は GPU 側）と書き出し（白地・方眼つき）の両方を測る。
use std::time::Instant;
use yy_draw::{
    render::{Export, Renderer},
    *,
};
fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.
}
fn main() {
    let mut d = Document::default();
    let mut ids = vec![];
    for i in 0..150 {
        let p = Point::new((i % 15) as f64 * 160., (i / 15) as f64 * 160.);
        let id = if i % 3 == 0 {
            let index = (i * 7) % catalog::all().len();
            let asset = catalog::place(&mut d, index).unwrap();
            d.add_node(Shape::Icon, p, Some(asset))
        } else {
            let shape = [Shape::Rectangle, Shape::CalloutRect, Shape::Cylinder][i % 3];
            let id = d.add_node(shape, p, None);
            d.nodes.last_mut().unwrap().label = format!("処理 {i}\n説明");
            id
        };
        ids.push(id);
    }
    for i in 0..140 {
        let b = if i % 2 == 0 { i + 1 } else { i + 15 };
        if b < ids.len() {
            d.connect(
                Endpoint::Attached {
                    node: ids[i],
                    side: 1,
                },
                Endpoint::Attached {
                    node: ids[b],
                    side: 3,
                },
                true,
            );
        }
    }
    let bounds = Rect {
        x: -100.,
        y: -100.,
        w: 2120.,
        h: 1280.,
    };
    let screen = Export {
        bounds,
        background: None,
        grid: false,
        text: false,
        selected: vec![ids[16]],
    };
    let export = Export {
        background: Some(0xffffff),
        grid: true,
        ..screen.clone()
    };
    let frames = 10;
    let mut results = vec![];
    for (name, options) in [("screen", &screen), ("export", &export)] {
        let renderer = Renderer::new(None);
        let t = Instant::now();
        renderer.raster(&d, options, 1.).unwrap();
        let cold = ms(t);
        let t = Instant::now();
        for i in 0..frames {
            d.nodes[16].rect.w = 120. + i as f64 * 4.;
            renderer.raster(&d, options, 1.).unwrap();
        }
        results.push(format!(
            "{name}: cold_ms={cold:.1} edit_frame_ms={:.1}",
            ms(t) / frames as f64
        ));
    }
    let t = Instant::now();
    let _ = router::Router::new(&d).all();
    println!(
        "nodes={} connectors={} {} route_ms={:.1}",
        d.nodes.len(),
        d.connectors.len(),
        results.join(" "),
        ms(t),
    );
}

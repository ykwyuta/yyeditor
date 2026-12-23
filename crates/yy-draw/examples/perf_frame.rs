//! 画面 1 枚の描画（UI の draw_frame と同じ流れ）を段階ごとに測る。
//! アイコン（色の変更を含む）・Markdown の文字・曲線・複数のレイヤー・グループを含む図。
//! `cargo run --release -p yy-draw --example perf_frame`
//! `SYMBOLS=1` で、同梱の字体にない記号を文字に足す。
use std::time::Instant;
use yy_draw::{
    render::{Export, Renderer},
    *,
};
fn ms(t: Instant, n: usize) -> f64 {
    t.elapsed().as_secs_f64() * 1000. / n as f64
}
fn main() {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    let top = d.add_layer("手前".into()).unwrap();
    d.active_layer = 0;
    let mut ids = vec![];
    for i in 0..600 {
        if i == 300 {
            d.active_layer = top;
        }
        let p = Point::new((i % 30) as f64 * 160., (i / 30) as f64 * 160.);
        let id = if i % 3 == 0 && std::env::var_os("NO_ICON").is_none() {
            let index = (i * 7) % catalog::all().len();
            let asset = catalog::place(&mut d, index).unwrap();
            let id = d.add_node(Shape::Icon, p, Some(asset));
            if i % 2 == 0 {
                d.nodes.last_mut().unwrap().icon_color = Some(0x3366cc);
            }
            id
        } else {
            let shape = [Shape::Rectangle, Shape::CalloutRect, Shape::Cylinder][i % 3];
            let id = d.add_node(shape, p, None);
            let n = d.nodes.last_mut().unwrap();
            if std::env::var_os("NO_LABEL").is_none() {
                n.label = format!("**処理 {i}**\n- 説明 *{i}*");
                // 同梱の字体にない記号（システムの字体で描く）
                if std::env::var_os("SYMBOLS").is_some() {
                    n.label.push_str(" ✅ ⭐");
                }
            }
            n.text.markdown = true;
            id
        };
        ids.push(id);
    }
    for i in 0..580 {
        let b = if i % 2 == 0 { i + 1 } else { i + 30 };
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
            let c = d.connectors.last_mut().unwrap();
            c.curved = i % 3 == 0 && std::env::var_os("NO_CURVE").is_none();
            c.label = if i % 5 == 0 {
                format!("線 {i}")
            } else {
                String::new()
            };
        }
    }
    for g in 0..50 {
        let _ = d.group_objects(&[ids[g * 6], ids[g * 6 + 1]]);
    }
    let bytes = format::encode(&d).unwrap();
    // `SAVE=ファイル名` で測る図を保存する（アプリで開いて確かめるため）
    if let Some(path) = std::env::var_os("SAVE") {
        std::fs::write(path, &bytes).unwrap();
    }
    println!(
        "nodes={} connectors={} assets={} yyd_kb={}",
        d.nodes.len(),
        d.connectors.len(),
        d.assets.len(),
        bytes.len() / 1024
    );
    let n: usize = std::env::var("N")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    // 描画だけを測るとき（命令数の比較）は前段の計測を 1 回にする
    let only = [
        "PERF_COLD_ONLY",
        "PERF_EDIT_ONLY",
        "PERF_PAN_ONLY",
        "PERF_DROP_ONLY",
    ]
    .iter()
    .any(|v| std::env::var_os(v).is_some());
    let pre = if only { 1 } else { n };
    let t = Instant::now();
    for _ in 0..pre {
        std::hint::black_box(d.clone());
    }
    println!("clone_ms={:.3}", ms(t, pre));
    let t = Instant::now();
    for _ in 0..pre {
        std::hint::black_box(router::Router::new(&d).all());
    }
    println!("route_all_ms={:.3}", ms(t, pre));
    let viewport = Export {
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
    let t = Instant::now();
    for _ in 0..pre {
        std::hint::black_box(render::scene(&d, &viewport));
    }
    println!("scene_string_ms={:.3}", ms(t, pre));
    if std::env::var_os("PERF_SCENE_ONLY").is_some() {
        return;
    }
    let t = Instant::now();
    for _ in 0..pre {
        std::hint::black_box(d.node_order());
        std::hint::black_box(d.connector_order());
    }
    println!("order_ms={:.3}", ms(t, pre));
    let t = Instant::now();
    for i in 0..pre {
        std::hint::black_box(geometry::hit_where(
            &d,
            Point::new(4000. + i as f64, 3000.),
            6.,
            |_| true,
        ));
    }
    println!("hit_miss_ms={:.3}", ms(t, pre));
    let renderer = Renderer::new(Some(include_bytes!(
        "../../yy-win/fonts/UDEVGothic-Regular.ttf"
    )));
    let t = Instant::now();
    renderer.raster(&d, &viewport, 1.).unwrap();
    println!("cold_frame_ms={:.1}", ms(t, 1));
    if std::env::var_os("PERF_COLD_ONLY").is_some() {
        return;
    }
    let t = Instant::now();
    renderer.raster(&d, &viewport, 1.).unwrap();
    println!("same_frame_ms={:.1}", ms(t, 1));
    let k = ids[std::env::var("EDIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(33)];
    let idx = d.nodes.iter().position(|x| x.id == k).unwrap();
    let skip = ["PERF_PAN_ONLY", "PERF_DROP_ONLY", "PERF_ZOOM_ONLY"]
        .iter()
        .any(|v| std::env::var_os(v).is_some());
    let edits = if skip { 0 } else { n };
    let t = Instant::now();
    for i in 0..edits {
        d.nodes[idx].rect.w = 120. + i as f64 * 2.;
        renderer.raster(&d, &viewport, 1.).unwrap();
    }
    println!("edit_frame_ms={:.1}", ms(t, edits.max(1)));
    if std::env::var_os("PERF_EDIT_ONLY").is_some() {
        return;
    }
    let mut pan = viewport.clone();
    let pans = if std::env::var_os("PERF_DROP_ONLY").is_some()
        || std::env::var_os("PERF_ZOOM_ONLY").is_some()
    {
        0
    } else {
        n
    };
    let t = Instant::now();
    for i in 0..pans {
        pan.bounds.x = -60. + i as f64 * 7.;
        renderer.raster(&d, &pan, 1.).unwrap();
    }
    println!("pan_frame_ms={:.1}", ms(t, pans.max(1)));
    if std::env::var_os("PERF_PAN_ONLY").is_some() {
        return;
    }
    let mut sel = viewport.clone();
    sel.selected = ids[..40].to_vec();
    let t = Instant::now();
    for _ in 0..pans {
        renderer.raster(&d, &sel, 1.).unwrap();
    }
    println!("selected40_frame_ms={:.1}", ms(t, pans.max(1)));
    let moved: Vec<_> = ids[60..100].to_vec();
    let t = Instant::now();
    let drops = if std::env::var_os("PERF_ZOOM_ONLY").is_some() {
        0
    } else {
        5
    };
    for i in 0..drops {
        d.translate(&moved, 3. + i as f64, 0.);
        renderer.raster(&d, &viewport, 1.).unwrap();
    }
    println!("drop40_frame_ms={:.1}", ms(t, 5));
    // 拡大・縮小（倍率が毎回変わるので、断片ごとの画像は使えない）
    let t = Instant::now();
    for i in 0..5 {
        renderer
            .raster(&d, &viewport, 1. + (i + 1) as f64 * 0.1)
            .unwrap();
    }
    println!("zoom_frame_ms={:.1}", ms(t, 5));
    let group = d.nodes[0].group.unwrap();
    let t = Instant::now();
    for _ in 0..n {
        std::hint::black_box(d.isolate(group));
    }
    println!("isolate_ms={:.3}", ms(t, n));
}

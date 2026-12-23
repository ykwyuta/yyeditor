//! 画面の描画は、変わった図形・線だけを解析・描画し直す。何度編集しても、
//! 毎回すべてを描いたときと同じ画像になることを確かめる。
use yy_draw::{
    render::{Export, Renderer},
    *,
};
fn sample() -> (Document, Vec<Id>) {
    let mut d = Document::default();
    let mut ids = vec![];
    for i in 0..12 {
        let p = Point::new((i % 4) as f64 * 150. + 20., (i / 4) as f64 * 140. + 20.);
        let id = if i % 4 == 0 {
            let asset = catalog::place(&mut d, i * 11).unwrap();
            d.add_node(Shape::Icon, p, Some(asset))
        } else {
            let shape = [Shape::Rectangle, Shape::CalloutOval, Shape::Cylinder][i % 3];
            let id = d.add_node(shape, p, None);
            d.nodes.last_mut().unwrap().label = format!("項目 {i}");
            id
        };
        ids.push(id);
    }
    for i in 0..8 {
        d.connect(
            Endpoint::Attached {
                node: ids[i],
                side: 1,
            },
            Endpoint::Attached {
                node: ids[i + 4],
                side: 3,
            },
            i % 2 == 0,
        );
    }
    (d, ids)
}
fn screen(selected: Vec<Id>) -> Export {
    Export {
        bounds: Rect {
            x: -10.,
            y: -10.,
            w: 640.,
            h: 460.,
        },
        background: None,
        grid: false,
        text: false,
        selected,
    }
}
#[test]
fn incremental_redraw_matches_a_full_redraw_after_each_edit() {
    let (mut d, ids) = sample();
    let renderer = Renderer::new(None);
    let check = |d: &Document, renderer: &Renderer, step: &str, selected: Vec<Id>| {
        let options = screen(selected);
        let incremental = renderer.raster(d, &options, 1.25).unwrap();
        let full = Renderer::new(None).raster(d, &options, 1.25).unwrap();
        let differing = incremental
            .data()
            .iter()
            .zip(full.data())
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(differing, 0, "{step}: incremental image differs");
    };
    check(&d, &renderer, "first", vec![ids[1]]);
    // サイズ変更のドラッグ（数フレーム）
    for w in [90., 130., 70.] {
        d.nodes[1].rect.w = w;
        check(&d, &renderer, "resize", vec![ids[1]]);
    }
    // 移動・文字の変更・反転・吹き出しの尻尾
    d.nodes[2].rect.x += 37.;
    check(&d, &renderer, "move", vec![]);
    d.nodes[3].label = "変更後\n2行".into();
    check(&d, &renderer, "label", vec![ids[3]]);
    d.flip(&[ids[5]], true);
    check(&d, &renderer, "flip", vec![ids[5]]);
    let tail = Point::new(d.nodes[2].rect.x - 40., d.nodes[2].rect.y + 160.);
    shapes::move_tail(&mut d.nodes[2], tail);
    check(&d, &renderer, "tail", vec![ids[2]]);
    // 重なり順の変更と削除
    let front = d.nodes.remove(6);
    d.nodes.push(front);
    check(&d, &renderer, "z-order", vec![]);
    d.nodes.retain(|n| n.id != ids[7]);
    d.connectors.retain(|c| {
        !matches!(c.start, Endpoint::Attached { node, .. } if node == ids[7])
            && !matches!(c.end, Endpoint::Attached { node, .. } if node == ids[7])
    });
    check(&d, &renderer, "delete", vec![]);
    // 同じ文書でも表示範囲が変われば全体を描き直す
    let mut panned = screen(vec![]);
    panned.bounds.x += 33.;
    let a = renderer.raster(&d, &panned, 1.25).unwrap();
    let b = Renderer::new(None).raster(&d, &panned, 1.25).unwrap();
    assert_eq!(a.data(), b.data(), "pan");
}
#[test]
fn layered_rendering_matches_the_whole_scene_svg() {
    // 比べる側は字体を読み込まないため、文字のない図で比べる
    let (mut d, _) = sample();
    for n in &mut d.nodes {
        n.label.clear();
    }
    let options = Export {
        background: Some(0xffffff),
        ..screen(vec![])
    };
    let layered = Renderer::new(None).raster(&d, &options, 1.).unwrap();
    let tree = resvg::usvg::Tree::from_str(
        &render::scene(&d, &options),
        &resvg::usvg::Options::default(),
    )
    .unwrap();
    let mut whole = resvg::tiny_skia::Pixmap::new(layered.width(), layered.height()).unwrap();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut whole.as_mut(),
    );
    let differing = layered
        .data()
        .chunks_exact(4)
        .zip(whole.data().chunks_exact(4))
        .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 8))
        .count();
    let total = (layered.width() * layered.height()) as usize;
    assert!(
        differing * 100 < total,
        "{differing} of {total} pixels differ from the whole-scene render"
    );
}
/// 図形・線の SVG と解析結果の使い回し（図形は左上を原点に書き、線の文字は別の断片）でも、
/// 移動・曲線・交差のアーチ・線の文字の変更のたびに、毎回すべてを描いたときと同じ画像になる。
#[test]
fn reused_fragments_match_a_fresh_render_after_moves_curves_and_jumps() {
    let (mut d, ids) = sample();
    d.jumps = true;
    for (i, c) in d.connectors.iter_mut().enumerate() {
        c.curved = i % 3 == 0;
        c.label = format!("線 {i}");
        c.arrow_end = true;
    }
    // 交差する線（アーチが付いたり消えたりする）
    d.connect(
        Endpoint::Attached {
            node: ids[0],
            side: 2,
        },
        Endpoint::Attached {
            node: ids[11],
            side: 0,
        },
        false,
    );
    let renderer = Renderer::new(None);
    let check = |d: &Document, step: &str| {
        let options = screen(vec![]);
        let reused = renderer.raster(d, &options, 1.25).unwrap();
        let fresh = Renderer::new(None).raster(d, &options, 1.25).unwrap();
        assert!(
            reused.data() == fresh.data(),
            "{step}: reused image differs"
        );
    };
    check(&d, "first");
    // 文字のある図形を動かす（解析し直さずに位置だけ変わる）
    for dx in [13.5, 27., -40.25] {
        d.translate(&[ids[1], ids[2]], dx, 7.);
        check(&d, "move");
    }
    // 同じ図形を元の位置へ戻しても、前回の解析結果で正しく描く
    d.translate(&[ids[1], ids[2]], -0.25, -21.);
    check(&d, "move back");
    // 曲線の向きが変わる（端の図形を動かす）、曲線と折れ線の切り替え、アーチの変化
    d.translate(&[ids[4]], 0., 60.);
    check(&d, "curve end moved");
    d.connectors[1].curved = true;
    check(&d, "made curved");
    d.connectors[0].waypoints = vec![Point::new(200., 300.)];
    check(&d, "curve bend");
    d.jumps = false;
    check(&d, "jumps off");
    d.jumps = true;
    d.connectors[2].label = "変えた文字".into();
    d.connectors[2].text.color = 0xc02020;
    check(&d, "line label");
    // 線・図形の削除（使わなくなった SVG を捨てる）
    d.connectors.remove(3);
    d.nodes.retain(|n| n.id != ids[9]);
    d.connectors.retain(|c| {
        !matches!(c.start, Endpoint::Attached { node, .. } if node == ids[9])
            && !matches!(c.end, Endpoint::Attached { node, .. } if node == ids[9])
    });
    check(&d, "delete");
    // 書き出しの SVG は、ずらした断片を変換で正しい位置に置く
    let svg = render::scene(&d, &Export::document(&d));
    assert!(svg.contains("<g transform='translate("));
    assert!(svg.contains(" C "), "curves are written as Bezier paths");
}
fn large() -> Document {
    let mut d = Document::default();
    let mut ids = vec![];
    for i in 0..80 {
        let p = Point::new((i % 10) as f64 * 130. + 10., (i / 10) as f64 * 110. + 10.);
        let id = if i % 5 == 0 {
            let asset = catalog::place(&mut d, i * 7).unwrap();
            d.add_node(Shape::Icon, p, Some(asset))
        } else {
            let id = d.add_node([Shape::Rectangle, Shape::Ellipse][i % 2], p, None);
            d.nodes.last_mut().unwrap().label = format!("**{i}** 項目");
            id
        };
        ids.push(id);
    }
    for i in 0..70 {
        d.connect(
            Endpoint::Attached {
                node: ids[i],
                side: 1,
            },
            Endpoint::Attached {
                node: ids[i + 10],
                side: 3,
            },
            i % 2 == 0,
        );
        d.connectors.last_mut().unwrap().curved = i % 3 == 0;
    }
    d
}
fn large_screen(x: f64, y: f64) -> Export {
    Export {
        bounds: Rect {
            x,
            y,
            w: 1100.,
            h: 800.,
        },
        ..screen(vec![])
    }
}
/// 表示範囲を画素単位でずらしたときは前回の画像をずらして新しく見えた帯だけを描く。
/// 毎回すべてを描いた画像とほぼ同じ（線の縁のぼかしがわずかに違うだけ）になる。
#[test]
fn panned_frames_reuse_the_previous_image() {
    let mut d = large();
    let renderer = Renderer::new(None);
    let scale = 1.25;
    let mut x = -5.;
    let mut y = -5.;
    renderer.raster(&d, &large_screen(x, y), scale).unwrap();
    for (step, (px, py)) in [(40, 0), (0, -25), (-13, 31), (0, 0), (7, 7)]
        .into_iter()
        .enumerate()
    {
        x += px as f64 / scale;
        y += py as f64 / scale;
        if step == 3 {
            // ずらさずに図形を動かす（変わった範囲だけ）
            d.translate(&[d.nodes[11].id, d.nodes[47].id], 30., 10.);
        }
        let options = large_screen(x, y);
        let reused = renderer.raster(&d, &options, scale).unwrap();
        let fresh = Renderer::new(None).raster(&d, &options, scale).unwrap();
        // 画像の端から 32 画素以内は、端で切った塗りの違いが出る（UI では画面外の余白）
        let (w, h) = (reused.width() as usize, reused.height() as usize);
        let inner = |i: &usize| {
            let (x, y) = (i % w, i / w);
            x >= 32 && y >= 32 && x + 32 < w && y + 32 < h
        };
        let pairs: Vec<_> = reused
            .data()
            .chunks_exact(4)
            .zip(fresh.data().chunks_exact(4))
            .enumerate()
            .filter(|(i, _)| inner(i))
            .map(|(_, p)| p)
            .collect();
        let worst = pairs
            .iter()
            .flat_map(|(a, b)| a.iter().zip(b.iter()).map(|(x, y)| x.abs_diff(*y)))
            .max()
            .unwrap();
        let differing = pairs.iter().filter(|(a, b)| a != b).count();
        assert!(
            worst <= 8 && differing * 1000 < pairs.len(),
            "step {step}: {differing} of {} pixels differ (max {worst})",
            pairs.len()
        );
    }
}
/// 同じ位置でアイコンを別のものに替えても、変わった範囲を描き直す（画像の範囲を小さく見積もらない）。
#[test]
fn swapped_icons_are_redrawn_in_place() {
    let renderer = Renderer::new(None);
    let options = large_screen(-20., -20.);
    for index in [3, 40, 117, 260] {
        let mut d = Document::default();
        for i in 0..6 {
            let asset = catalog::place(&mut d, index + i * 13).unwrap();
            d.add_node(Shape::Icon, Point::new(i as f64 * 90., 30.), Some(asset));
            let n = d.nodes.last_mut().unwrap();
            n.label.clear();
            // 縦長の枠（画像は縦横比を保って縮める）
            n.rect.w = 48.;
            n.rect.h = 64.;
        }
        let reused = renderer.raster(&d, &options, 1.).unwrap();
        let fresh = Renderer::new(None).raster(&d, &options, 1.).unwrap();
        assert!(reused.data() == fresh.data(), "icons {index}: stale pixels");
    }
}

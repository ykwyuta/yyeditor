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

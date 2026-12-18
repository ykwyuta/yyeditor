use yy_draw::{editing::Handle, render::Renderer, *};

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

/// 図形は場所を変えずに向きだけ、グループはメンバーの配置も入れ替える。文字は反転しない。
#[test]
fn flips_objects_in_place_and_groups_as_a_whole_without_mirroring_text() {
    let mut d = Document::default();
    let arrow = d.add_node(Shape::ArrowRight, p(0., 0.), None);
    d.nodes[0].label = "右へ".into();
    let before = d.nodes[0].rect;
    d.flip(&[arrow], true);
    let n = d.node(arrow).unwrap();
    assert_eq!(n.rect, before);
    assert!(n.flip_h && !n.flip_v);
    let svg = render::scene(&d, &render::Export::document(&d));
    assert!(svg.contains("右へ"));
    // 拡張図形は輪郭そのものを反転し、文字には変換を掛けない
    assert!(!svg.contains("scale(-1"));
    // 旧来の図形（三角形）は図形だけを変換で反転し、文字はその外に書く
    d.nodes[0].shape = Shape::Triangle;
    let svg = render::scene(&d, &render::Export::document(&d));
    let group = svg.find("scale(-1 1)").unwrap();
    let close = group + svg[group..].find("</g>").unwrap();
    assert!(svg.find("右へ").unwrap() > close);
    assert!(
        Renderer::new(None)
            .png(&d, &render::Export::document(&d), 1.)
            .is_ok()
    );
    d.nodes[0].shape = Shape::ArrowRight;
    d.flip(&[arrow], true);
    assert!(!d.node(arrow).unwrap().flip_h);

    // グループ: 左のメンバーが右へ、右のメンバーが左へ。各メンバーも反転する
    let mut d = Document::default();
    let a = d.add_node(Shape::Triangle, p(0., 0.), None);
    let b = d.add_node(Shape::Rectangle, p(200., 40.), None);
    let line = d.connect(
        Endpoint::Attached { node: a, side: 1 },
        Endpoint::Attached { node: b, side: 3 },
        true,
    );
    for n in &mut d.nodes {
        n.group = Some(99);
    }
    d.next_id = 100;
    let start = d.endpoint(d.connectors[0].start);
    let end = d.endpoint(d.connectors[0].end);
    let bounds = d.nodes[0].rect.union(d.nodes[1].rect);
    d.flip(&[a], true);
    let (ra, rb) = (d.node(a).unwrap().rect, d.node(b).unwrap().rect);
    assert_eq!(ra.x + ra.w, bounds.x + bounds.w);
    assert_eq!(rb.x, bounds.x);
    assert!(d.node(a).unwrap().flip_h && d.node(b).unwrap().flip_h);
    assert_eq!(ra.y, 0.);
    // 線は図形の同じ場所（鏡に映した位置）につながったまま
    let mirror = |q: Point| p(2. * bounds.center().x - q.x, q.y);
    let c = d.connectors.iter().find(|c| c.id == line).unwrap();
    assert!(d.endpoint(c.start).distance(mirror(start)) < 1e-6);
    assert!(d.endpoint(c.end).distance(mirror(end)) < 1e-6);
    // 上下も同じ考え方
    d.flip(&[a], false);
    assert!(d.node(a).unwrap().flip_v);
    assert_eq!(d.node(b).unwrap().rect.y, bounds.y);
    assert_eq!(
        d.node(a).unwrap().rect.y + d.node(a).unwrap().rect.h,
        bounds.y + bounds.h
    );
    let restored = format::decode(&format::encode(&d).unwrap()).unwrap();
    assert_eq!(restored, d);
}

#[test]
fn callout_tails_move_without_changing_the_body_and_survive_saving() {
    let mut d = Document::default();
    let id = d.add_node(Shape::CalloutRounded, p(100., 100.), None);
    let n = d.node(id).unwrap().clone();
    let tip = shapes::tail_point(&n).unwrap();
    assert!((tip.y - (n.rect.y + n.rect.h)).abs() < 1e-9);
    // 最初に動かすと本体を枠いっぱいにする（本体の高さは見た目のまま）
    let target = p(40., 300.);
    let n = &mut d.nodes[0];
    shapes::move_tail(n, target);
    assert!((n.rect.h - 112. * 0.73).abs() < 1e-9);
    assert!(shapes::tail_point(n).unwrap().distance(target) < 1e-9);
    assert!(shapes::visual_rect(n).contains(target));
    // しっぽの先も選べる
    assert_eq!(geometry::hit(&d, p(41., 296.), 6.), Some(id));
    // 反転するとしっぽも映る
    d.flip(&[id], true);
    let n = d.node(id).unwrap();
    let c = n.rect.center();
    assert!(
        shapes::tail_point(n)
            .unwrap()
            .distance(p(2. * c.x - target.x, target.y))
            < 1e-9
    );
    let bytes = format::encode(&d).unwrap();
    assert_eq!(&bytes[10..12], &6u16.to_le_bytes());
    assert_eq!(format::decode(&bytes).unwrap(), d);
    for shape in [
        Shape::CalloutRect,
        Shape::CalloutOval,
        Shape::CalloutCloud,
        Shape::CalloutThought,
    ] {
        let mut d = Document::default();
        d.add_node(shape, p(0., 0.), None);
        for target in [p(-80., 40.), p(300., -50.), p(70., 400.), p(70., -200.)] {
            shapes::move_tail(&mut d.nodes[0], target);
            let n = &d.nodes[0];
            let g = shapes::node_geometry(n).unwrap();
            let local = Point::new(
                (target.x - n.rect.x) / n.rect.w * 100.,
                (target.y - n.rect.y) / n.rect.h * 100.,
            );
            // 輪郭はしっぽの先を通る（思考の吹き出しは最後の小さな円の中心）
            assert!(
                g.outline
                    .contours()
                    .iter()
                    .flatten()
                    .any(|q| q.distance(local) < 4.),
                "{shape:?} {target:?}"
            );
            let text = g.text_rect(n.rect);
            assert!(n.rect.contains(text.center()));
        }
    }
}

#[test]
fn eight_handles_resize_from_the_opposite_side() {
    let r = Rect {
        x: 100.,
        y: 100.,
        w: 200.,
        h: 100.,
    };
    for h in Handle::ALL {
        assert_eq!(Handle::hit(r, h.point(r), 2.), Some(h));
    }
    let left = Handle::Left.resize(r, p(60., 500.), false, 16.);
    assert_eq!((left.x, left.y, left.w, left.h), (60., 100., 240., 100.));
    let top = Handle::TopLeft.resize(r, p(150., 150.), false, 16.);
    assert_eq!((top.x, top.y, top.w, top.h), (150., 150., 150., 50.));
    // 反対側を越えても最小の大きさで止まる
    let min = Handle::Right.resize(r, p(0., 0.), false, 16.);
    assert_eq!((min.x, min.w), (100., 16.));
    // 縦横比を保つ: 辺は中央を保ち、角は反対の角を保つ
    let kept = Handle::Bottom.resize(r, p(0., 300.), true, 16.);
    assert_eq!((kept.w, kept.h, kept.x), (400., 200., 0.));
    let corner = Handle::TopLeft.resize(r, p(0., 0.), true, 16.);
    assert_eq!(
        (
            corner.x + corner.w,
            corner.y + corner.h,
            corner.w / corner.h
        ),
        (300., 200., 2.)
    );
}

use yy_draw::{
    render::{Export, Renderer},
    *,
};

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}
fn doc() -> Document {
    Document {
        snap: false,
        jumps: false,
        ..Default::default()
    }
}
fn pixel(d: &Document, x: u32, y: u32) -> (u8, u8, u8) {
    let options = Export {
        bounds: Rect {
            x: 0.,
            y: 0.,
            w: 300.,
            h: 200.,
        },
        background: Some(0xffffff),
        grid: false,
        text: false,
        selected: vec![],
    };
    let image = Renderer::new(None).raster(d, &options, 1.).unwrap();
    let px = image.pixel(x, y).unwrap();
    (px.red(), px.green(), px.blue())
}

#[test]
fn layers_order_drawing_and_hide_shapes() {
    let mut d = doc();
    let back = d.add_node(Shape::Rectangle, p(20., 20.), None);
    d.nodes[0].fill = 0xff0000;
    let top = d.add_layer("前".into()).unwrap();
    assert_eq!(d.active_layer, top);
    let front = d.add_node(Shape::Rectangle, p(40., 40.), None);
    d.nodes[1].fill = 0x0000ff;
    assert_eq!(d.node(front).unwrap().layer, top);
    // 手前のレイヤーの図形が上に描かれる。配列の順（同じレイヤー内の順）より優先する
    d.nodes.swap(0, 1);
    assert_eq!(pixel(&d, 70, 60), (0, 0, 255));
    assert_eq!(geometry::hit(&d, p(70., 60.), 1.), Some(front));
    // レイヤーを入れ替えると重なりも入れ替わる
    assert!(d.move_layer(top, false));
    assert_eq!(pixel(&d, 70, 60), (255, 0, 0));
    assert_eq!(geometry::hit(&d, p(70., 60.), 1.), Some(back));
    // 非表示のレイヤーは描かず、選べない
    d.set_layer_visible(0, false);
    assert_eq!(pixel(&d, 70, 60), (0, 0, 255));
    assert_eq!(geometry::hit(&d, p(30., 30.), 1.), None);
    assert!(!d.is_visible(back));
    d.validate().unwrap();
    // 保存して読み直しても同じ
    let bytes = format::encode(&d).unwrap();
    assert_eq!(u16::from_le_bytes([bytes[10], bytes[11]]), 9);
    assert_eq!(format::decode(&bytes).unwrap(), d);
    // draw.io でもレイヤーにする
    let xml = drawio::export(&d, None).unwrap();
    // 奥のレイヤーが draw.io の既定のレイヤー "1"
    assert!(xml.contains("id=\"1\" value=\"前\" parent=\"0\"/>"));
    assert!(xml.contains("id=\"layer0\" value=\"レイヤー 1\" parent=\"0\" visible=\"0\""));
    assert!(xml.find("value=\"前\"") < xml.find("value=\"レイヤー 1\""));
    // レイヤーを消すと中身は一つ奥へ
    d.set_layer_visible(0, true);
    d.delete_layer(top).unwrap();
    assert!(d.nodes.iter().all(|n| n.layer == 0));
    assert!(d.delete_layer(0).is_err());
    // 旧形式の文書はレイヤー 1 だけ
    let plain = doc();
    let bytes = format::encode(&plain).unwrap();
    assert_eq!(u16::from_le_bytes([bytes[10], bytes[11]]), 1);
    assert_eq!(format::decode(&bytes).unwrap().layers, vec![Layer::base()]);
}

#[test]
fn moving_selection_to_a_layer_keeps_groups_together() {
    let mut d = doc();
    let a = d.add_node(Shape::Rectangle, p(0., 0.), None);
    let b = d.add_node(Shape::Rectangle, p(200., 0.), None);
    d.group_objects(&[a, b]).unwrap();
    let layer = d.add_layer("上".into()).unwrap();
    d.move_to_layer(&[a], layer);
    assert!(d.nodes.iter().all(|n| n.layer == layer));
}

#[test]
fn editing_a_group_updates_linked_copies() {
    let mut d = doc();
    let a = d.add_node(Shape::Rectangle, p(0., 0.), None);
    let b = d.add_node(Shape::Ellipse, p(200., 0.), None);
    d.connect(
        Endpoint::Attached { node: a, side: 1 },
        Endpoint::Attached { node: b, side: 3 },
        true,
    );
    d.group_objects(&[a, b]).unwrap();
    let group = d.group_of(a).unwrap();
    let copy = d.duplicate(&d.group_members(group));
    let copy_group = d.group_of(copy[0]).unwrap();
    d.translate(&copy, 0., 300.);
    // 外からコピーへつないだ線
    let outside = d.add_node(Shape::Rectangle, p(500., 300.), None);
    let copy_a = copy[0];
    d.connect(
        Endpoint::Attached {
            node: copy_a,
            side: 2,
        },
        Endpoint::Attached {
            node: outside,
            side: 3,
        },
        false,
    );
    // 関係のないグループ（リンクなし）
    let x = d.add_node(Shape::Rectangle, p(0., 600.), None);
    let y = d.add_node(Shape::Rectangle, p(200., 600.), None);
    d.group_objects(&[x, y]).unwrap();
    assert_eq!(d.linked_copies(group), 1);

    // グループの編集: 表示はそのグループだけ
    let start = d.clone();
    let view = d.isolate(group);
    assert_eq!(view.nodes.len(), 2);
    assert_eq!(view.connectors.len(), 1);
    // 中身を変える: 色、大きさ、図形を足す
    d.nodes.iter_mut().find(|n| n.id == a).unwrap().fill = 0x00ff00;
    d.nodes.iter_mut().find(|n| n.id == b).unwrap().rect.w = 200.;
    let extra = d.add_node(Shape::Diamond, p(100., 100.), None);
    d.nodes.last_mut().unwrap().group = Some(group);
    assert_eq!(d.sync_group(&start, group), 1);
    d.validate().unwrap();

    let members = d.group_members(copy_group);
    let copies: Vec<&Node> = d
        .nodes
        .iter()
        .filter(|n| n.group == Some(copy_group))
        .collect();
    assert_eq!(copies.len(), 3);
    assert_eq!(copies[0].id, copy_a, "図形の ID を保つ");
    assert_eq!(copies[0].fill, 0x00ff00);
    assert_eq!(copies[1].rect.w, 200.);
    assert_eq!(copies[2].shape, Shape::Diamond);
    assert_eq!((copies[2].rect.x, copies[2].rect.y), (116., 416.));
    assert_ne!(copies[2].id, extra);
    // コピーの中の線は、コピーの図形どうしをつなぐ
    assert!(members.len() == 4);
    let inner = d
        .connectors
        .iter()
        .find(|c| members.contains(&c.id))
        .unwrap();
    assert!(matches!(inner.start, Endpoint::Attached { node, .. } if node == copy_a));
    // 外からの線はつながったまま
    assert!(d.connectors.iter().any(
        |c| matches!(c.end, Endpoint::Attached { node, .. } if node == outside)
            && matches!(c.start, Endpoint::Attached { node, .. } if node == copy_a)
    ));
    // リンクのないグループは変わらない
    assert_eq!(
        d.nodes.iter().filter(|n| n.group == d.group_of(x)).count(),
        2
    );
    // リンクを解除すると反映しない
    d.unlink_group(copy_group);
    let start = d.clone();
    d.nodes.iter_mut().find(|n| n.id == a).unwrap().fill = 0x123456;
    assert_eq!(d.sync_group(&start, group), 0);
    assert_eq!(d.node(copy_a).unwrap().fill, 0x00ff00);
}

#[test]
fn pasted_groups_link_only_to_matching_groups() {
    let mut d = doc();
    let a = d.add_node(Shape::Rectangle, p(0., 0.), None);
    let b = d.add_node(Shape::Ellipse, p(200., 0.), None);
    d.group_objects(&[a, b]).unwrap();
    let group = d.group_of(a).unwrap();
    let fragment = d.fragment(&d.group_members(group));
    let pasted = d.paste(&fragment, p(0., 200.));
    assert_eq!(d.link_of(d.group_of(pasted[0]).unwrap()), d.link_of(group));
    // 構成の違う別の文書へ貼るとリンクしない
    let mut other = doc();
    let x = other.add_node(Shape::Diamond, p(0., 0.), None);
    let y = other.add_node(Shape::Diamond, p(100., 0.), None);
    other.next_id = group;
    other.next_id += 10;
    other.group_objects(&[x, y]).unwrap();
    let pasted = other.paste(&fragment, p(0., 200.));
    let new = other.group_of(pasted[0]).unwrap();
    assert_eq!(other.link_of(new), new);
}

#[test]
fn curved_connectors_leave_ports_perpendicular_and_round_trip() {
    let mut d = doc();
    let a = d.add_node(Shape::Rectangle, p(0., 0.), None);
    let b = d.add_node(Shape::Rectangle, p(300., 200.), None);
    let id = d.connect(
        Endpoint::Attached { node: a, side: 1 },
        Endpoint::Attached { node: b, side: 3 },
        false,
    );
    d.connectors[0].curved = true;
    let route = router::Router::new(&d).route(&d.connectors[0]).points;
    assert!(route.len() > 8, "曲線は細かい折れ線で近似する");
    let (s, e) = (
        d.endpoint(d.connectors[0].start),
        d.endpoint(d.connectors[0].end),
    );
    assert_eq!(route[0], s);
    assert_eq!(*route.last().unwrap(), e);
    // 右の辺から水平に出て、左の辺へ水平に入る
    assert!((route[1].y - s.y).abs() < (route[1].x - s.x).abs());
    let n = route.len();
    assert!((route[n - 2].y - e.y).abs() < (e.x - route[n - 2].x).abs());
    // 途中点を通る
    let mid = p(250., 20.);
    d.connectors[0].waypoints = vec![mid];
    let route = router::Router::new(&d).route(&d.connectors[0]).points;
    assert!(route.iter().any(|q| q.distance(mid) < 1e-6));
    // 区間のハンドルで途中点を足せる
    let handles = editing::segment_handles(&d, &d.connectors[0]);
    assert_eq!(handles.len(), 2);
    let moved = editing::drag_segment(&d, id, 0, p(100., 100.)).unwrap();
    assert_eq!(moved, vec![p(100., 100.), mid]);
    assert_eq!(geometry::hit(&d, route[route.len() / 3], 2.), Some(id));
    let bytes = format::encode(&d).unwrap();
    assert_eq!(format::decode(&bytes).unwrap(), d);
}

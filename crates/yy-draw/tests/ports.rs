use yy_draw::*;

#[test]
fn ports_are_distinct_selectable_and_keep_legacy_midpoints() {
    for shape in [
        Shape::Rectangle,
        Shape::Rounded,
        Shape::Ellipse,
        Shape::Diamond,
        Shape::Triangle,
        Shape::Cylinder,
        Shape::Icon,
        Shape::Cloud,
        Shape::Text,
    ] {
        let mut d = Document::default();
        let id = d.add_node(shape, Point::new(40., 80.), None);
        let n = &d.nodes[0];
        let r = n.rect;
        let expected = [
            Point::new(r.x + r.w / 2., r.y),
            Point::new(r.x + r.w, r.y + r.h / 2.),
            Point::new(r.x + r.w / 2., r.y + r.h),
            Point::new(r.x, r.y + r.h / 2.),
        ];
        for (side, p) in expected.iter().enumerate() {
            assert_eq!(ports::point(n, side as u8), *p);
        }
        // 以前の接続点（ファイルに残っているもの）も、重ならずに求められる
        let points: Vec<_> = (0..ports::COUNT).map(|s| ports::point(n, s)).collect();
        for (side, p) in points.iter().enumerate() {
            assert!(
                points[..side]
                    .iter()
                    .all(|other| p.distance(*other) > 0.001),
                "duplicate {shape:?} {side}"
            );
            let exit = ports::exit(n, side as u8);
            assert!(!r.expand(8.).contains(exit));
            assert!((exit.x - p.x).abs() < 0.001 || (exit.y - p.y).abs() < 0.001);
        }
        // 新しくつなぐ接続点は、どれも選べて重ならない
        let offered = ports::ids(n);
        let offered_points: Vec<_> = offered.iter().map(|s| ports::point(n, *s)).collect();
        for (i, (side, p)) in offered.iter().zip(&offered_points).enumerate() {
            assert!(
                offered_points[..i]
                    .iter()
                    .all(|other| p.distance(*other) > 0.001),
                "duplicate {shape:?} {side}"
            );
            assert_eq!(
                d.nearest_port(*p, 0.01),
                Some(Endpoint::Attached {
                    node: id,
                    side: *side
                })
            );
            let exit = ports::exit(n, *side);
            assert!(!r.expand(8.).contains(exit));
            assert!((exit.x - p.x).abs() < 0.001 || (exit.y - p.y).abs() < 0.001);
        }
        let pick = offered[3];
        let top = d.add_node(shape, Point::new(40., 80.), None);
        assert_eq!(
            d.nearest_port(offered_points[3], 0.01),
            Some(Endpoint::Attached {
                node: top,
                side: pick
            })
        );
    }
}

#[test]
fn extended_connections_route_follow_edits_and_roundtrip_in_inactive_pages() {
    let mut d = Document::default();
    let a = d.add_node(Shape::Ellipse, Point::new(0., 0.), None);
    let b = d.add_node(Shape::Triangle, Point::new(320., 120.), None);
    let start = Endpoint::Attached { node: a, side: 8 };
    let end = Endpoint::Attached { node: b, side: 19 };
    d.connect(start, end, true);
    let check = |d: &Document| {
        let c = &d.connectors[0];
        let route = router::Router::new(d).route(c);
        assert!(route.resolved);
        assert_eq!(route.points.first(), Some(&d.endpoint(c.start)));
        assert_eq!(route.points.last(), Some(&d.endpoint(c.end)));
        assert!(
            route
                .points
                .windows(2)
                .all(|s| (s[0].x - s[1].x).abs() < 0.001 || (s[0].y - s[1].y).abs() < 0.001)
        );
    };
    check(&d);
    let old = d.endpoint(start);
    d.translate(&[a], 32., 16.);
    assert_eq!(d.endpoint(start), Point::new(old.x + 32., old.y + 16.));
    d.nodes[0].rect.w *= 2.;
    d.nodes[0].rect.h *= 1.5;
    assert_ne!(d.endpoint(start), old);
    check(&d);
    let copied = d.duplicate(&[a, b]);
    assert_eq!(copied.len(), 3);
    assert!(matches!(d.connectors[1].start,Endpoint::Attached{node,side:8} if node!=a));
    assert!(matches!(d.connectors[1].end,Endpoint::Attached{node,side:19} if node!=b));
    d.translate(&copied, 0., 400.);
    d.add_page("Other".into()).unwrap();
    assert!(d.connectors.is_empty());
    let bytes = format::encode(&d).unwrap();
    assert_eq!(&bytes[10..12], &2u16.to_le_bytes());
    let mut restored = format::decode(&bytes).unwrap();
    assert_eq!(restored, d);
    restored.switch_page(0).unwrap();
    assert_eq!(restored.connectors[0].start, start);
    check(&restored);
    restored.connectors.clear();
    let bytes = format::encode(&restored).unwrap();
    assert_eq!(&bytes[10..12], &1u16.to_le_bytes());
}

/// 接続点は大きさにかかわらず同じ間隔で、格子にそろうので、大きさの違う図形の間も
/// まっすぐつなげる。
#[test]
fn ports_are_equally_spaced_and_line_up_between_objects_of_any_size() {
    let mut d = Document::default();
    let small = d.add_node(Shape::Rectangle, Point::new(0., 0.), None);
    let big = d.add_node(Shape::Rounded, Point::new(320., 24.), None);
    d.nodes[1].rect.h = 200.;
    let right: Vec<f64> = ports::ids(&d.nodes[0])
        .into_iter()
        .filter(|s| ports::edge(*s) == 1)
        .map(|s| ports::point(&d.nodes[0], s).y)
        .collect();
    let left: Vec<f64> = ports::ids(&d.nodes[1])
        .into_iter()
        .filter(|s| ports::edge(*s) == 3)
        .map(|s| ports::point(&d.nodes[1], s).y)
        .collect();
    assert!(right.len() >= 4 && left.len() > right.len());
    for list in [&right, &left] {
        assert!(
            list.windows(2)
                .all(|w| (w[1] - w[0] - ports::SPACING).abs() < 1e-9),
            "{list:?}"
        );
    }
    // 小さい図形の右の接続点は、すべて大きい図形の左の接続点と同じ高さにある
    for y in &right {
        if *y >= 24. && *y <= 224. {
            assert!(left.iter().any(|l| (l - y).abs() < 1e-9), "{y} {left:?}");
        }
    }
    // 形が四角でなくても、接続点は輪郭の上にあり、間隔は辺に沿ってそろう
    let e = d.add_node(Shape::Ellipse, Point::new(0., 200.), None);
    let n = d.node(e).unwrap();
    let tops: Vec<f64> = ports::ids(n)
        .into_iter()
        .filter(|s| ports::edge(*s) == 0)
        .map(|s| ports::point(n, s).x)
        .collect();
    assert!(
        tops.windows(2)
            .all(|w| (w[1] - w[0] - ports::SPACING).abs() < 1e-9)
    );
    let _ = (small, big);
}

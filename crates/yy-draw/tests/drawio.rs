use std::io::Read;
use yy_draw::*;

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}
fn style(cell: roxmltree::Node) -> std::collections::HashMap<String, String> {
    cell.attribute("style")
        .unwrap_or("")
        .split(';')
        .filter(|s| !s.is_empty())
        .map(|s| match s.split_once('=') {
            Some((k, v)) => (k.to_owned(), v.to_owned()),
            None => (s.to_owned(), String::new()),
        })
        .collect()
}
/// draw.io の `Graph.decompress` と同じ手順で戻す。
fn decompress(data: &str) -> String {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .unwrap();
    let mut text = String::new();
    flate2::read::DeflateDecoder::new(&bytes[..])
        .read_to_string(&mut text)
        .unwrap();
    let mut out = vec![];
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let h: String = [bytes.next().unwrap(), bytes.next().unwrap()]
                .iter()
                .map(|b| *b as char)
                .collect();
            out.push(u8::from_str_radix(&h, 16).unwrap());
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).unwrap()
}
fn cell<'a>(xml: &'a roxmltree::Document, id: &str) -> roxmltree::Node<'a, 'a> {
    xml.descendants()
        .find(|n| n.has_tag_name("mxCell") && n.attribute("id") == Some(id))
        .unwrap_or_else(|| panic!("cell {id}"))
}

#[test]
fn exports_pages_shapes_connections_and_labels() {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    let a = d.add_node(Shape::Rectangle, p(40., 40.), None);
    let b = d.add_node(Shape::Hexagon, p(400., 40.), None);
    d.nodes[0].label = "Web & \"API\"\n<二行目>".into();
    d.nodes[1].flip_h = true;
    d.nodes[1].locked = true;
    let c = d.connect(
        Endpoint::Attached { node: a, side: 1 },
        Endpoint::Attached { node: b, side: 3 },
        true,
    );
    d.connectors[0].label = "HTTPS".into();
    d.connectors[0].dashed = true;
    d.connectors[0].arrow_start = true;
    d.connectors[0].corner_radius = 6.;
    let free = d.connect(
        Endpoint::Free(p(10., 300.)),
        Endpoint::Free(p(200., 300.)),
        false,
    );
    d.connectors[1].arrow_end = false;
    d.add_page("二枚目".into()).unwrap();
    d.add_node(Shape::Cylinder, p(80., 80.), None);
    d.switch_page(0).unwrap();

    let text = drawio::export(&d, Some(0xffffff)).unwrap();
    let xml = roxmltree::Document::parse(&text).unwrap();
    let root = xml.root_element();
    assert_eq!(root.tag_name().name(), "mxfile");
    let diagrams: Vec<_> = root.children().filter(|n| n.is_element()).collect();
    assert_eq!(diagrams.len(), 2);
    assert_eq!(diagrams[0].attribute("name"), Some("ページ 1"));
    assert_eq!(diagrams[1].attribute("name"), Some("二枚目"));
    let model = diagrams[0].first_element_child().unwrap();
    assert_eq!(model.attribute("pageWidth"), Some("1122"));
    assert_eq!(model.attribute("background"), Some("#ffffff"));
    // 他のページの図形も書き出す
    assert!(
        diagrams[1]
            .descendants()
            .any(|n| n.attribute("vertex") == Some("1"))
    );

    let rect = cell(&xml, &format!("n{a}"));
    assert_eq!(rect.attribute("value"), Some("Web & \"API\"\n<二行目>"));
    let s = style(rect);
    assert_eq!(s["fillColor"], "#f0f6ff");
    assert_eq!(s["strokeColor"], "#345782");
    assert_eq!(s["fontFamily"], "UDEV Gothic");
    let g = rect.first_element_child().unwrap();
    assert_eq!(g.attribute("x"), Some("40"));
    assert_eq!(g.attribute("width"), Some("144"));

    let hex = cell(&xml, &format!("n{b}"));
    let s = style(hex);
    assert_eq!(s["locked"], "1");
    let shape = &s["shape"];
    assert!(shape.starts_with("stencil(") && shape.ends_with(')'));
    let stencil = decompress(&shape["stencil(".len()..shape.len() - 1]);
    let stencil = roxmltree::Document::parse(&stencil).unwrap();
    let shape = stencil.root_element();
    assert_eq!(shape.attribute("w"), Some("80"));
    assert_eq!(shape.attribute("aspect"), Some("variable"));
    assert!(shape.descendants().any(|n| n.has_tag_name("fillstroke")));
    // 反転はステンシルに焼き込み、draw.io 側では反転させない
    assert!(!s.contains_key("flipH"));
    let expected = shapes::node_geometry(&d.nodes[1])
        .unwrap()
        .outline
        .contours()[0][0];
    assert!(shape.descendants().any(|n| {
        let get = |k| n.attribute(k).and_then(|v: &str| v.parse::<f64>().ok());
        (n.has_tag_name("move") || n.has_tag_name("line"))
            && get("x").is_some_and(|x| (x - expected.x * 80. / 100.).abs() < 1e-3)
            && get("y").is_some_and(|y| (y - expected.y * 80. / 100.).abs() < 1e-3)
    }));

    let edge = cell(&xml, &format!("e{c}"));
    assert_eq!(edge.attribute("source"), Some(format!("n{a}").as_str()));
    assert_eq!(edge.attribute("target"), Some(format!("n{b}").as_str()));
    assert_eq!(edge.attribute("value"), Some("HTTPS"));
    let s = style(edge);
    assert_eq!(s["endArrow"], "block");
    assert_eq!(s["startArrow"], "block");
    assert_eq!(s["dashed"], "1");
    assert_eq!(s["arcSize"], "12");
    assert_eq!(s["exitX"], "1");
    assert_eq!(s["exitY"], "0.5");
    // yydraw の経路をそのまま中間点にし、端は接続先の図形の中の位置で固定する
    let route = router::Router::new(&d).route(&d.connectors[0]).points;
    let hex_rect = d.node(b).unwrap().rect;
    let end = route.last().unwrap();
    let entry_x: f64 = s["entryX"].parse().unwrap();
    assert!((hex_rect.x + entry_x * hex_rect.w - end.x).abs() < 1e-3);
    assert_eq!(s["entryY"], "0.5");
    assert_eq!(s["entryPerimeter"], "0");
    let points: Vec<_> = edge
        .descendants()
        .find(|n| n.attribute("as") == Some("points"))
        .map(|a| a.children().filter(|n| n.is_element()).collect())
        .unwrap_or_default();
    assert_eq!(points.len(), route.len() - 2);
    assert!(
        edge.descendants()
            .any(|n| n.attribute("as") == Some("offset"))
    );

    let line = cell(&xml, &format!("e{free}"));
    assert!(line.attribute("source").is_none());
    assert_eq!(style(line)["endArrow"], "none");
    let source = line
        .descendants()
        .find(|n| n.attribute("as") == Some("sourcePoint"))
        .unwrap();
    assert_eq!(source.attribute("x"), Some("10"));
    assert_eq!(source.attribute("y"), Some("300"));
    // 接続線は図形より後（上）に置く（背面の図形に矢印が隠れない）
    let order: Vec<_> = model
        .descendants()
        .filter_map(|n| n.attribute("id"))
        .collect();
    let edge_index = order.iter().position(|i| *i == format!("e{c}")).unwrap();
    let node_index = order.iter().position(|i| *i == format!("n{a}")).unwrap();
    assert!(edge_index > node_index);
}

#[test]
fn groups_become_draw_io_groups_with_relative_children() {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    let a = d.add_node(Shape::Ellipse, p(100., 200.), None);
    let b = d.add_node(Shape::Rectangle, p(300., 260.), None);
    let group = d.id();
    for n in &mut d.nodes {
        n.group = Some(group);
    }
    let text = drawio::export(&d, None).unwrap();
    let xml = roxmltree::Document::parse(&text).unwrap();
    let g = cell(&xml, &format!("g{group}"));
    assert_eq!(style(g).get("group").map(String::as_str), Some(""));
    let geometry = g.first_element_child().unwrap();
    assert_eq!(geometry.attribute("x"), Some("100"));
    assert_eq!(geometry.attribute("y"), Some("200"));
    assert_eq!(geometry.attribute("width"), Some("344"));
    for (id, x, y) in [(a, "0", "0"), (b, "200", "60")] {
        let n = cell(&xml, &format!("n{id}"));
        assert_eq!(n.attribute("parent"), Some(format!("g{group}").as_str()));
        let geometry = n.first_element_child().unwrap();
        assert_eq!(geometry.attribute("x"), Some(x));
        assert_eq!(geometry.attribute("y"), Some(y));
    }
    let ids: Vec<_> = xml
        .descendants()
        .filter_map(|n| n.attribute("id"))
        .collect();
    assert_eq!(ids.iter().filter(|i| **i == format!("g{group}")).count(), 1);
    assert!(
        ids.iter().position(|i| *i == format!("g{group}"))
            < ids.iter().position(|i| *i == format!("n{a}"))
    );
}

#[test]
fn every_shape_exports_a_valid_stencil_and_holes_stay_holes() {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    for (i, (shape, _)) in SHAPES.iter().enumerate() {
        d.add_node(
            *shape,
            p((i % 10) as f64 * 200., (i / 10) as f64 * 200.),
            None,
        );
    }
    let callout = d.add_node(Shape::CalloutRounded, p(0., 2000.), None);
    let n = d.nodes.iter_mut().find(|n| n.id == callout).unwrap();
    let tip = Point::new(n.rect.x + 300., n.rect.y + 200.);
    shapes::move_tail(n, tip);
    let text = drawio::export(&d, None).unwrap();
    let xml = roxmltree::Document::parse(&text).unwrap();
    let mut stencils = 0;
    for c in xml
        .descendants()
        .filter(|n| n.attribute("vertex") == Some("1"))
    {
        let s = style(c);
        if let Some(shape) = s.get("shape").filter(|v| v.starts_with("stencil(")) {
            let body = decompress(&shape["stencil(".len()..shape.len() - 1]);
            roxmltree::Document::parse(&body).unwrap();
            stencils += 1;
        }
    }
    // 矩形・角丸・楕円・ひし形・テキスト・領域枠・接続点以外はステンシル
    assert_eq!(stencils, SHAPES.len() - 7 + 1);
    // しっぽはステンシルの枠の外まで描く
    let c = cell(&xml, &format!("n{callout}"));
    let shape = &style(c)["shape"];
    let body = decompress(&shape["stencil(".len()..shape.len() - 1]);
    let w: f64 = d.node(callout).unwrap().rect.w;
    let stencil = roxmltree::Document::parse(&body).unwrap();
    assert!(stencil.descendants().any(|n| {
        n.attribute("x")
            .and_then(|v| v.parse::<f64>().ok())
            .is_some_and(|x| x > w + 100.)
    }));

    // ドーナツの内側の輪郭は外側と逆向き（非ゼロ規則でも穴になる）
    let donut = d.nodes.iter().find(|n| n.shape == Shape::Donut).unwrap();
    let body = drawio::stencil_xml(donut);
    let stencil = roxmltree::Document::parse(&body).unwrap();
    let path = stencil
        .descendants()
        .find(|n| n.has_tag_name("path"))
        .unwrap();
    let mut contours: Vec<Vec<Point>> = vec![];
    for e in path.children().filter(|n| n.is_element()) {
        let get = |k: &str| e.attribute(k).unwrap().parse::<f64>().unwrap();
        match e.tag_name().name() {
            "move" => contours.push(vec![p(get("x"), get("y"))]),
            "curve" => contours.last_mut().unwrap().push(p(get("x3"), get("y3"))),
            "line" => contours.last_mut().unwrap().push(p(get("x"), get("y"))),
            _ => {}
        }
    }
    assert_eq!(contours.len(), 2);
    let area = |c: &[Point]| -> f64 {
        c.iter()
            .zip(c.iter().cycle().skip(1))
            .map(|(a, b)| a.x * b.y - b.x * a.y)
            .sum()
    };
    assert!(area(&contours[0]) * area(&contours[1]) < 0.);
}

#[test]
fn icons_embed_their_svg_and_exported_fragments_keep_free_ends() {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    d.assets.push(Asset {
        id: 1,
        name: "box".into(),
        source: String::new(),
        svg: "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><rect width='10' height='10' fill='red'/></svg>".into(),
    });
    d.next_id = 2;
    let icon = d.add_node(Shape::Icon, p(10., 10.), Some(1));
    let other = d.add_node(Shape::Rectangle, p(300., 10.), None);
    d.connect(
        Endpoint::Attached {
            node: icon,
            side: 1,
        },
        Endpoint::Attached {
            node: other,
            side: 3,
        },
        false,
    );
    let text = drawio::export(&d.fragment(&[icon]), None).unwrap();
    let xml = roxmltree::Document::parse(&text).unwrap();
    let c = cell(&xml, &format!("n{icon}"));
    assert_eq!(c.attribute("value"), Some("box"));
    let s = style(c);
    assert_eq!(s["shape"], "image");
    let data = s["image"].strip_prefix("data:image/svg+xml,").unwrap();
    use base64::Engine;
    let svg = String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap(),
    )
    .unwrap();
    roxmltree::Document::parse(&svg).unwrap();
    assert!(svg.contains("height=\"72\""), "{svg}");
    assert_eq!(s["spacingTop"], "72");
    // 選択外の図形への接続線は含めない（fragment の規則のまま）
    assert!(!text.contains("edge=\"1\""));
}

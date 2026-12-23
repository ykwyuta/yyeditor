//! draw.io 形式の読み込み。
use base64::{Engine, engine::general_purpose::STANDARD};
use std::sync::OnceLock;
use yy_draw::{
    render::{Export, Renderer},
    *,
};

fn renderer() -> &'static Renderer {
    static R: OnceLock<Renderer> = OnceLock::new();
    R.get_or_init(|| Renderer::new(None))
}
fn import(s: &str) -> Result<Document> {
    drawio_import::import(s.as_bytes(), renderer(), &jobs::Control::default())
}
fn model(cells: &str) -> String {
    format!(
        "<mxGraphModel gridSize=\"10\" pageWidth=\"827\" pageHeight=\"1169\"><root><mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/>{cells}</root></mxGraphModel>"
    )
}
fn load(cells: &str) -> Document {
    let doc = import(&model(cells)).unwrap();
    // 読み込んだ文書はそのまま保存できる
    assert_eq!(format::decode(&format::encode(&doc).unwrap()).unwrap(), doc);
    doc
}
fn vertex(id: &str, style: &str, value: &str, r: [f64; 4]) -> String {
    child(id, "1", style, value, r)
}
fn child(id: &str, parent: &str, style: &str, value: &str, r: [f64; 4]) -> String {
    format!(
        "<mxCell id=\"{id}\" value=\"{value}\" style=\"{style}\" vertex=\"1\" parent=\"{parent}\"><mxGeometry x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" as=\"geometry\"/></mxCell>",
        r[0], r[1], r[2], r[3]
    )
}
fn edge(id: &str, style: &str, ends: &str, geometry: &str) -> String {
    format!(
        "<mxCell id=\"{id}\" style=\"{style}\" edge=\"1\" parent=\"1\" {ends}><mxGeometry relative=\"1\" as=\"geometry\">{geometry}</mxGeometry></mxCell>"
    )
}
fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}
fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { x, y, w, h }
}
fn node<'a>(d: &'a Document, label: &str) -> &'a Node {
    d.nodes
        .iter()
        .find(|n| n.label == label)
        .unwrap_or_else(|| panic!("{label}: {:?}", d.nodes))
}
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-3
}
fn pixels(doc: &Document) -> Vec<u8> {
    let mut view = doc.clone();
    view.font_family = "x".into();
    renderer()
        .raster(
            &view,
            &Export {
                bounds: rect(-50., -50., 2100., 2500.),
                background: Some(0xffffff),
                grid: false,
                text: false,
                selected: vec![],
            },
            0.5,
        )
        .unwrap()
        .take()
}
/// 座標の丸めによる縁の濃さのわずかな差だけを許す。
fn assert_looks_same(a: &Document, b: &Document) {
    let (a, b) = (pixels(a), pixels(b));
    assert_eq!(a.len(), b.len());
    let worst = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(worst <= Some(8), "{worst:?}");
    assert!(a.iter().any(|v| *v < 200));
}

/// 図形と線（ID・グループの番号以外）を比べる。
fn assert_same(a: &Document, b: &Document) {
    assert_eq!(a.nodes.len(), b.nodes.len());
    assert_eq!(a.connectors.len(), b.connectors.len());
    let find = |d: &Document, id: Id| d.nodes.iter().position(|n| n.id == id);
    for (x, y) in a.nodes.iter().zip(&b.nodes) {
        // 反転した左かっこは、同じ形の右かっこに戻る
        if !x.flip_h && !x.flip_v {
            assert_eq!(x.shape, y.shape, "{x:?}\n{y:?}");
        }
        assert!(
            close(x.rect.x, y.rect.x)
                && close(x.rect.y, y.rect.y)
                && close(x.rect.w, y.rect.w)
                && close(x.rect.h, y.rect.h),
            "{x:?}\n{y:?}"
        );
        assert_eq!(x.label, y.label);
        assert_eq!(x.text.color, y.text.color);
        assert_eq!(label::position(x), label::position(y), "{x:?}\n{y:?}");
        let (l, r) = (label::node_label_rect(x), label::node_label_rect(y));
        assert!(
            (l.x - r.x).abs() < 0.01 && (l.y - r.y).abs() < 0.01,
            "{x:?} {l:?}\n{y:?} {r:?}"
        );
        assert_eq!(x.locked, y.locked);
        assert_eq!(x.group.is_some(), y.group.is_some());
        assert_eq!(a.layer_rank(x.layer), b.layer_rank(y.layer));
        assert!(close(x.font_size, y.font_size) && close(x.line_width, y.line_width));
        if !matches!(
            x.shape,
            Shape::Text | Shape::Frame | Shape::Icon | Shape::Junction
        ) {
            assert_eq!((x.fill, x.stroke), (y.fill, y.stroke));
        }
        if let (Some(t), Some(u)) = (shapes::tail_point(x), shapes::tail_point(y)) {
            assert!(t.distance(u) < 0.1, "{x:?}\n{y:?}");
        }
    }
    let routes = |d: &Document| router::Router::new(d).all();
    for ((x, y), (r, s)) in a
        .connectors
        .iter()
        .zip(&b.connectors)
        .zip(routes(a).iter().zip(&routes(b)))
    {
        assert_eq!((x.orthogonal, x.curved), (y.orthogonal, y.curved), "{y:?}");
        assert_eq!(
            (x.arrow_start, x.arrow_end, x.dashed, x.color, &x.label),
            (y.arrow_start, y.arrow_end, y.dashed, y.color, &y.label)
        );
        assert!(close(x.width, y.width) && close(x.corner_radius, y.corner_radius));
        assert_eq!(x.waypoints.len(), y.waypoints.len());
        assert_eq!(a.layer_rank(x.layer), b.layer_rank(y.layer));
        for (e, f) in [(x.start, y.start), (x.end, y.end)] {
            match (e, f) {
                (Endpoint::Attached { node: m, .. }, Endpoint::Attached { node: n, .. }) => {
                    assert_eq!(find(a, m), find(b, n));
                }
                (Endpoint::Free(m), Endpoint::Free(n)) => assert!(m.distance(n) < 1e-3),
                _ => panic!("{e:?} {f:?}"),
            }
        }
        assert_eq!(r.points.len(), s.points.len());
        for (m, n) in r.points.iter().zip(&s.points) {
            assert!(m.distance(*n) < 0.02, "{:?}\n{:?}", r.points, s.points);
        }
    }
}
fn round_trip(d: &Document) -> Document {
    let back = import(&drawio::export(d, None).unwrap()).unwrap();
    back.validate().unwrap();
    back
}

#[test]
fn every_shape_and_flip_survives_a_round_trip() {
    for (flip_h, flip_v) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut d = Document {
            snap: false,
            ..Default::default()
        };
        for (i, (shape, name)) in SHAPES.iter().enumerate() {
            let at = p((i % 8) as f64 * 240.5, (i / 8) as f64 * 200.25);
            d.add_node(*shape, at, None);
            let n = d.nodes.last_mut().unwrap();
            if *shape != Shape::Junction {
                n.label = (*name).into();
                n.rect.w += 13.37;
                n.rect.h += 7.1;
                n.flip_h = flip_h;
                n.flip_v = flip_v;
                n.fill = 0x123456 + i as u32;
            }
        }
        let back = round_trip(&d);
        assert_same(&d, &back);
        assert!(back.assets.is_empty());
        assert_looks_same(&d, &back);
    }
}

#[test]
fn callout_tails_survive_a_round_trip() {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    let mut i = 0;
    for shape in [
        Shape::CalloutRect,
        Shape::CalloutRounded,
        Shape::CalloutOval,
        Shape::CalloutCloud,
        Shape::CalloutThought,
    ] {
        for (dx, dy) in [(300., 40.), (-90., 30.), (60., 260.), (70., -120.)] {
            for flip in [false, true] {
                let at = p((i % 6) as f64 * 500., (i / 6) as f64 * 500.);
                d.add_node(shape, at, None);
                let n = d.nodes.last_mut().unwrap();
                n.flip_h = flip;
                shapes::move_tail(n, p(at.x + dx, at.y + dy));
                i += 1;
            }
        }
    }
    let back = round_trip(&d);
    assert_same(&d, &back);
    assert!(back.assets.is_empty());
}

#[test]
fn text_connections_groups_layers_and_pages_survive_a_round_trip() {
    let mut d = Document {
        snap: false,
        font_family: "BIZ UDGothic".into(),
        grid: 20.,
        jump_radius: 7.,
        ..Default::default()
    };
    let positions = LABEL_POSITIONS.iter().map(|p| p.0);
    for (i, (position, anchor)) in positions
        .flat_map(|p| ANCHORS.iter().map(move |a| (p, a.0)))
        .enumerate()
    {
        d.add_node(
            Shape::Rounded,
            p((i % 9) as f64 * 220., (i / 9) as f64 * 160.),
            None,
        );
        let n = d.nodes.last_mut().unwrap();
        n.label = "# 名前\n**太字** と `code`\n- 項目".into();
        n.text.position = position;
        n.text.anchor = anchor;
        n.text.color = 0xaa0011;
    }
    let ids: Vec<_> = d.nodes.iter().map(|n| n.id).collect();
    // すべての接続点と線の種類
    let sides = ports::ids(&d.nodes[0]);
    for (i, side) in sides.iter().enumerate() {
        d.connect(
            Endpoint::Attached {
                node: ids[0],
                side: *side,
            },
            Endpoint::Attached {
                node: ids[10 + i % 30],
                side: 3,
            },
            i % 3 != 0,
        );
        let c = d.connectors.last_mut().unwrap();
        c.curved = i % 3 == 2;
        c.orthogonal &= !c.curved;
        c.dashed = i % 2 == 0;
        c.arrow_start = i % 5 == 0;
        c.corner_radius = (i % 4) as f64 * 3.;
        c.label = format!("線 {i}");
        if i % 4 == 1 {
            c.waypoints = vec![p(500. + i as f64, 700.), p(900., 1200.)];
        }
    }
    d.connect(Endpoint::Free(p(1., 2.)), Endpoint::Free(p(300., 2.)), true);
    let group = d.id();
    d.nodes[3].group = Some(group);
    d.nodes[4].group = Some(group);
    d.nodes[5].locked = true;
    let hidden = d.add_layer("隠し".into()).unwrap();
    d.move_to_layer(&ids[50..], hidden);
    d.set_layer_visible(hidden, false);
    d.add_page("二枚目".into()).unwrap();
    d.pages[1].width = 500.;
    d.add_node(Shape::Cylinder, p(80., 80.), None);
    d.switch_page(0).unwrap();
    // 書き出しは同じレイヤーの図形をまとめるため、元の並びもレイヤー順になっている
    let mut back = round_trip(&d);
    assert_same(&d, &back);
    assert_eq!(back.nodes[3].group, back.nodes[4].group);
    assert_eq!(back.pages.len(), 2);
    assert_eq!(back.pages[1].name, "二枚目");
    assert_eq!(back.pages[1].width, 500.);
    assert_eq!(back.font_family, "BIZ UDGothic");
    assert_eq!((back.grid, back.jumps, back.jump_radius), (20., true, 7.));
    let layers = |d: &Document| -> Vec<_> {
        d.layers
            .iter()
            .map(|l| (l.name.clone(), l.visible))
            .collect()
    };
    assert_eq!(layers(&d), layers(&back));
    back.switch_page(1).unwrap();
    assert_eq!(back.nodes[0].shape, Shape::Cylinder);
}

#[test]
fn icons_survive_a_round_trip() {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='20' height='10'><path d='M0 0H20L5 10Z' fill='#cc2200'/></svg>";
    let id = d.id();
    let asset = renderer()
        .normalize_asset(svg, "a".into(), String::new(), id)
        .unwrap();
    d.assets.push(asset);
    for (i, (position, _)) in LABEL_POSITIONS.iter().enumerate() {
        d.add_node(Shape::Icon, p(100. + 300. * i as f64, 60.), Some(id));
        let n = d.nodes.last_mut().unwrap();
        n.label = "名前".into();
        n.text.position = *position;
        n.flip_h = i % 2 == 1;
        n.flip_v = i % 3 == 1;
    }
    let back = round_trip(&d);
    assert_same(&d, &back);
    assert_eq!(back.assets.len(), 1);
    assert_looks_same(&d, &back);
    // 色を変えたアイコンは、その色の素材になる
    d.nodes[0].icon_color = Some(0x0044cc);
    let back = round_trip(&d);
    assert_eq!(back.assets.len(), 2);
    assert_looks_same(&d, &back);
}

#[test]
fn moved_lines_keep_the_path_drawn_in_draw_io() {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    let a = d.add_node(Shape::Rectangle, p(0., 0.), None);
    let b = d.add_node(Shape::Rectangle, p(400., 300.), None);
    d.connect(
        Endpoint::Attached { node: a, side: 1 },
        Endpoint::Attached { node: b, side: 3 },
        true,
    );
    let text = drawio::export(&d, None).unwrap();
    // 古い版の出力（線の種類の値がない）でも直交線に戻る
    let old = text.replace("yyRoute=orthogonal;", "");
    assert_ne!(old, text);
    let c = &import(&old).unwrap().connectors[0];
    assert!(c.orthogonal && c.waypoints.is_empty());
    // draw.io で途中点を動かした線は、動かした位置のまま折れ線にする
    let xml = roxmltree::Document::parse(&text).unwrap();
    let points = xml
        .descendants()
        .find(|n| n.attribute("as") == Some("points"))
        .unwrap();
    let first = points.first_element_child().unwrap();
    let mut moved = text.clone();
    moved.replace_range(first.range(), "<mxPoint x=\"250\" y=\"77\"/>");
    let c = &import(&moved).unwrap().connectors[0];
    assert!(!c.orthogonal);
    assert_eq!(c.waypoints[0], p(250., 77.));
}

#[test]
fn standard_drawing_with_nested_coordinates() {
    let d = load(
        &[
            vertex("a", "rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;fontColor=#333333;fontSize=14;", "Web", [40., 40., 120., 60.]),
            vertex("lane", "swimlane;startSize=30;html=1;", "基盤", [300., 100., 400., 300.]),
            child("g", "lane", "group", "", [20., 50., 200., 100.]),
            child("db", "g", "shape=cylinder3;whiteSpace=wrap;html=1;boundedLbl=1;size=15;", "DB", [10., 5., 60., 80.]),
            child("rel", "db", "text;html=1;align=center;", "角", [0., 0., 30., 20.])
                .replace("x=\"0\" y=\"0\"", "x=\"1\" y=\"1\" relative=\"1\"")
                .replace(" as=\"geometry\"/>", " as=\"geometry\"><mxPoint x=\"-15\" y=\"-10\" as=\"offset\"/></mxGeometry>"),
            edge("e", "edgeStyle=orthogonalEdgeStyle;rounded=0;html=1;exitX=1;exitY=0.5;exitDx=0;exitDy=0;entryX=0;entryY=0.5;strokeWidth=3;dashed=1;startArrow=classic;endArrow=none;strokeColor=#FF0000;", "source=\"a\" target=\"db\"", "<Array as=\"points\"><mxPoint x=\"240\" y=\"70\"/></Array>"),
            "<mxCell id=\"l\" value=\"HTTPS\" style=\"edgeLabel;html=1;\" vertex=\"1\" connectable=\"0\" parent=\"e\"><mxGeometry x=\"0.1\" y=\"2\" relative=\"1\" as=\"geometry\"><mxPoint as=\"offset\"/></mxGeometry></mxCell>".into(),
            "<mxCell id=\"l2\" value=\"1\" style=\"edgeLabel;html=1;\" vertex=\"1\" connectable=\"0\" parent=\"e\"><mxGeometry x=\"-1\" relative=\"1\" as=\"geometry\"/></mxCell>".into(),
        ]
        .concat(),
    );
    assert_eq!((d.grid, d.pages[0].width), (10., 827.));
    let a = node(&d, "Web");
    assert_eq!(a.shape, Shape::Rounded);
    assert_eq!(
        (a.fill, a.stroke, a.text.color, a.font_size),
        (0xdae8fc, 0x6c8ebf, 0x333333, 14.)
    );
    // スイムレーンは枠と見出し
    let head = node(&d, "**基盤**");
    assert_eq!(head.rect, rect(300., 100., 400., 30.));
    let body = d.nodes.iter().find(|n| n.shape == Shape::Frame).unwrap();
    assert_eq!(body.rect, rect(300., 100., 400., 300.));
    assert_eq!(body.group, head.group);
    let db = node(&d, "DB");
    assert_eq!(
        (db.shape, db.rect),
        (Shape::Cylinder, rect(330., 155., 60., 80.))
    );
    assert!(db.group.is_some() && db.group != body.group);
    let rel = node(&d, "角");
    assert_eq!(rel.rect, rect(375., 225., 30., 20.));
    assert_eq!(rel.shape, Shape::Text);
    let c = &d.connectors[0];
    assert_eq!(
        c.start,
        Endpoint::Attached {
            node: a.id,
            side: 1
        }
    );
    assert!(matches!(c.end, Endpoint::Attached { node, .. } if node == db.id));
    // 途中点から DB の高さまで縦に進んで入る（draw.io と同じ折れ点）
    assert_eq!(c.waypoints, [p(240., 70.), p(240., 195.)]);
    assert!(c.orthogonal && c.dashed && c.arrow_start && !c.arrow_end);
    assert_eq!(
        (c.width, c.color, c.label.as_str(), c.corner_radius),
        (3., 0xff0000, "HTTPS", 0.)
    );
    // 2 つ目からの文字も、線に付いたまま位置を保つ
    assert_eq!(
        c.style.label_place.map(|p| (p.at, p.shift)),
        Some((0.1, 2.))
    );
    let one = &c.style.labels[0];
    assert_eq!((one.text.as_str(), one.place.at, one.size), ("1", -1., 11.));
    assert!(!d.jumps);
}

#[test]
fn known_and_unknown_shapes_keep_their_text() {
    let styles = [
        ("ellipse;", Shape::Ellipse),
        ("rhombus;", Shape::Diamond),
        ("triangle;direction=north;", Shape::Triangle),
        ("ellipse;shape=cloud;", Shape::Cloud),
        (
            "shape=hexagon;perimeter=hexagonPerimeter2;",
            Shape::FlowPreparation,
        ),
        ("shape=hexagon;direction=south;", Shape::Hexagon),
        ("shape=cylinder;", Shape::Cylinder),
        ("shape=process;", Shape::FlowProcessDouble),
        ("shape=document;", Shape::FlowDocument),
        ("shape=parallelogram;", Shape::Parallelogram),
        ("shape=step;", Shape::Chevron),
        ("shape=singleArrow;direction=west;", Shape::ArrowLeft),
        ("shape=singleArrow;rotation=90;", Shape::ArrowRight),
        ("shape=callout;", Shape::CalloutRect),
        ("shape=mxgraph.flowchart.terminator;", Shape::FlowTerminator),
        ("shape=mxgraph.basic.star;", Shape::Star5),
        (
            "shape=mxgraph.aws4.resourceIcon;resIcon=mxgraph.aws4.lambda;",
            Shape::Icon,
        ),
        ("shape=mxgraph.nosuch.cloud;", Shape::Rectangle),
        ("shape=stencil(壊れている);", Shape::Rectangle),
        ("shape=image;image=https://example.com/a.png;", Shape::Frame),
        (
            "shape=image;image=data:image/svg+xml,PHN2Zz48c2NyaXB0Lz48L3N2Zz4=;",
            Shape::Frame,
        ),
        ("fillColor=none;", Shape::Frame),
        ("fillColor=none;strokeColor=none;", Shape::Text),
        ("shape=umlActor;", Shape::Icon),
        ("triangle;", Shape::Icon),
    ];
    let cells: String = styles
        .iter()
        .enumerate()
        .map(|(i, (s, _))| {
            vertex(
                &format!("v{i}"),
                s,
                &format!("名前{i}"),
                [i as f64 * 200., 0., 100., 60.],
            )
        })
        .collect();
    let d = load(&cells);
    assert_eq!(d.nodes.len(), styles.len());
    for (i, (style, shape)) in styles.iter().enumerate() {
        assert_eq!(node(&d, &format!("名前{i}")).shape, *shape, "{style}");
    }
    // 回転は図形の設定になる
    let turned = node(&d, "名前12");
    assert_eq!(turned.rect, rect(2400., 0., 100., 60.));
    assert_eq!(turned.style.rotation, 90.);
    // 吹き出しは本体としっぽに分かれる
    let callout = node(&d, "名前13");
    assert_eq!(callout.rect.h, 30.);
    assert!(shapes::tail_point(callout).unwrap().distance(p(2650., 60.)) < 1e-6);
    pixels(&d);
}

#[test]
fn custom_stencils_become_pictures_of_their_outline() {
    let xml = "<shape w=\"10\" h=\"10\" aspect=\"variable\"><background><path><move x=\"0\" y=\"0\"/><line x=\"10\" y=\"0\"/><arc rx=\"5\" ry=\"5\" x-axis-rotation=\"0\" large-arc-flag=\"0\" sweep-flag=\"1\" x=\"0\" y=\"10\"/><close/></path></background><foreground><fillstroke/><rect x=\"2\" y=\"2\" w=\"2\" h=\"2\"/><fillcolor color=\"#00ff00\"/><fill/></foreground></shape>";
    let style = format!(
        "shape=stencil({});fillColor=#ff0000;",
        drawio::compress(xml)
    );
    let d = load(&vertex("a", &style, "独自", [0., 0., 100., 50.]));
    assert_eq!(d.nodes[0].shape, Shape::Icon);
    assert_eq!(label::position(&d.nodes[0]), LabelPosition::Center);
    // 塗りの色は図形の設定で変えられ、決まった色はそのまま残る
    let mut n = d.nodes[0].clone();
    let svg = tint::outline(&n, &d.assets[0]).0;
    assert!(svg.contains("#ff0000") && svg.contains("#00ff00"), "{svg}");
    n.fill = 0x123456;
    n.line_width = 7.;
    let svg = tint::outline(&n, &d.assets[0]).0;
    assert!(svg.contains("#123456") && !svg.contains("#ff0000"), "{svg}");
    // 線の太さも図形の設定に従い、図形を伸ばしても太さは変わらない
    assert!(svg.contains("stroke-width='7'"), "{svg}");
    n.rect.w = 300.;
    let svg = tint::outline(&n, &d.assets[0]).0;
    assert!(
        svg.contains("L 300 0") && svg.contains("stroke-width='7'"),
        "{svg}"
    );
}

#[test]
fn pictures_are_embedded_and_drawn() {
    let mut pixels = resvg::tiny_skia::Pixmap::new(4, 4).unwrap();
    pixels.fill(resvg::tiny_skia::Color::from_rgba8(255, 0, 0, 255));
    let png_data = STANDARD.encode(pixels.encode_png().unwrap());
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"><rect width=\"4\" height=\"4\" fill=\"#ff0000\"/></svg>";
    let mut escaped = String::new();
    for b in svg.bytes() {
        escaped.push_str(&format!("%{b:02X}"));
    }
    for uri in [
        format!("data:image/png,{png_data}"),
        format!("data:image/png;base64,{png_data}"),
        format!("data:image/svg+xml,{}", STANDARD.encode(svg)),
        format!("data:image/svg+xml,{escaped}"),
    ] {
        let style = format!("shape=image;aspect=fixed;image={uri};fontSize=12;");
        let d = load(&vertex("a", &style, "", [10., 10., 40., 40.]));
        assert_eq!(d.nodes[0].shape, Shape::Icon, "{uri}");
        let image = renderer()
            .raster(
                &d,
                &Export {
                    bounds: rect(0., 0., 60., 60.),
                    background: Some(0xffffff),
                    grid: false,
                    text: false,
                    selected: vec![],
                },
                1.,
            )
            .unwrap();
        for (x, y, red) in [(30, 30, true), (12, 47, true), (55, 55, false)] {
            let c = image.pixel(x, y).unwrap();
            assert_eq!(c.green() < 10, red, "{uri} {x} {y}");
        }
        // 名前があっても画像の大きさは変わらない
        let d = load(&vertex("a", &style, "名前", [10., 10., 40., 40.]));
        assert_eq!(
            label::icon_image_rect(&d.nodes[0]),
            rect(10., 10., 40., 40.)
        );
        assert!(label::node_label_rect(&d.nodes[0]).y >= 50.);
    }
}

#[test]
fn labels_follow_the_html_flag() {
    let d = load(
        &[
            vertex("a", "html=1;", "&lt;b&gt;API&lt;/b&gt;&lt;div&gt;v2 &amp;amp; v3&lt;/div&gt;", [0., 0., 100., 50.]),
            vertex("b", "", "**a** &lt;b&gt;", [0., 100., 100., 50.]),
            vertex("c", "whiteSpace=wrap;html=1;", "aaaa bbbb cccc dddd eeee", [0., 200., 60., 50.]),
            vertex("d", "verticalLabelPosition=bottom;verticalAlign=top;align=left;", "下", [0., 300., 60., 50.]),
            "<UserObject id=\"o\" label=\"%env% 100%\" env=\"本番\" placeholders=\"1\" link=\"https://example.com\"><mxCell style=\"rounded=0;\" vertex=\"1\" parent=\"1\"><mxGeometry width=\"80\" height=\"30\" as=\"geometry\"/></mxCell></UserObject>".into(),
            edge("e", "", "source=\"o\" target=\"a\"", ""),
        ]
        .concat(),
    );
    let a = node(&d, "**API**\nv2 & v3");
    assert!(a.text.markdown);
    let b = node(&d, "**a** <b>");
    assert!(!b.text.markdown);
    // 自動の折り返しは改行を入れず、図形の幅に合わせる
    let c = node(&d, "aaaa bbbb cccc dddd eeee");
    assert!(c.style.wrap);
    assert_eq!(label::placement(c).block.lines.len(), 3);
    let below = node(&d, "下");
    assert_eq!(below.text.position, LabelPosition::Bottom);
    assert_eq!(below.text.anchor, Anchor::Left);
    let o = node(&d, "本番 100%");
    assert!(matches!(d.connectors[0].start, Endpoint::Attached { node, .. } if node == o.id));
    assert_eq!(o.style.meta.link, "https://example.com");
    assert_eq!(o.style.meta.attributes, [("env".into(), "本番".into())]);
}

#[test]
fn compressed_pages_keep_their_own_layers() {
    let page = |layers: &str, cells: &str| {
        format!("<mxGraphModel><root><mxCell id=\"0\"/>{layers}{cells}</root></mxGraphModel>")
    };
    let one = page(
        "<mxCell id=\"1\" value=\"背景\" parent=\"0\"/><mxCell id=\"2\" value=\"注記\" parent=\"0\" visible=\"0\"/><mxCell id=\"3\" value=\"固定\" style=\"locked=1;\" parent=\"0\"/>",
        &[
            child("a", "1", "", "日本語 100%", [0., 0., 50., 50.]),
            child("b", "2", "", "メモ", [0., 0., 50., 50.]),
            child("c", "3", "", "動かない", [0., 0., 50., 50.]),
        ]
        .concat(),
    );
    let two = page(
        "<mxCell id=\"1\" value=\"背景\" parent=\"0\"/><mxCell id=\"9\" value=\"注記\" parent=\"0\"/>",
        &child("a", "9", "", "二枚目", [0., 0., 50., 50.]),
    );
    let source = format!(
        "<mxfile><diagram name=\"一\" id=\"x\">{}</diagram><diagram id=\"y\">{two}</diagram><diagram name=\"空\"/></mxfile>",
        drawio::compress(&one)
    );
    let mut d = import(&source).unwrap();
    let names: Vec<_> = d.pages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["一", "ページ 2", "空"]);
    // レイヤーの違うページは、自分だけのレイヤーを持つ
    let layers = |d: &Document, page: usize| -> Vec<_> {
        let list = d.page_layers(page).0.iter();
        list.map(|l| (l.name.clone(), l.visible)).collect()
    };
    let own = |list: &[(&str, bool)]| -> Vec<_> {
        list.iter().map(|(n, v)| (n.to_string(), *v)).collect()
    };
    let first = own(&[("背景", true), ("注記", false), ("固定", true)]);
    let second = own(&[("背景", true), ("注記", true)]);
    assert_eq!(layers(&d, 0), first);
    assert_eq!(layers(&d, 1), second);
    assert_eq!(layers(&d, 2), first);
    let layer = |n: &Node| d.layer_rank(n.layer);
    assert_eq!(layer(node(&d, "日本語 100%")), 0);
    assert_eq!(layer(node(&d, "メモ")), 1);
    assert!(node(&d, "動かない").locked && !node(&d, "メモ").locked);
    // 編集中のページを替えても、書き出しても同じ
    for page in [1, 0, 2, 1] {
        d.switch_page(page).unwrap();
        d.validate().unwrap();
        assert_eq!(layers(&d, 0), first);
        assert_eq!(layers(&d, 1), second);
        assert_eq!(format::decode(&format::encode(&d).unwrap()).unwrap(), d);
        let back = import(&drawio::export(&d, None).unwrap()).unwrap();
        assert_eq!(layers(&back, 0), first);
        assert_eq!(layers(&back, 1), second);
    }
    assert!(d.own_layers());
    assert_eq!(d.layer_rank(node(&d, "二枚目").layer), 1);
}

#[test]
fn collapsed_containers_hide_their_children() {
    let d = load(
        &[
            vertex("s", "swimlane;fontStyle=0;", "S", [0., 0., 100., 30.])
                .replace("vertex=", "collapsed=\"1\" vertex=")
                .replace(
                    " as=\"geometry\"/>",
                    " as=\"geometry\"><mxRectangle width=\"200\" height=\"120\" as=\"alternateBounds\"/></mxGeometry>",
                ),
            child("in", "s", "", "中", [10., 40., 50., 50.]),
            vertex("out", "", "外", [300., 0., 50., 50.]),
            edge("e", "", "source=\"in\" target=\"out\"", ""),
        ]
        .concat(),
    );
    let inner = node(&d, "中").id;
    assert!(!d.is_visible(inner));
    // 中の図形につながる線は、折りたたんだ容器から出て見える
    assert_eq!(d.connectors[0].start.target(), Some(inner));
    let shown = d.shown();
    assert!(shown.node(inner).is_none());
    let head = shown.connectors[0].start.target().unwrap();
    assert_eq!(d.node(head).unwrap().rect, rect(0., 0., 100., 30.));
    let group = d.container_of(head).unwrap();
    let mut open = d.clone();
    assert!(open.toggle_fold(group));
    open.validate().unwrap();
    assert!(open.is_visible(inner));
    assert_eq!(open.node(head).unwrap().rect, rect(0., 0., 200., 120.));
    assert_eq!(node(&open, "S").rect, rect(0., 0., 200., 23.));
    for doc in [&d, &open] {
        let back = round_trip(doc);
        assert_same(doc, &back);
        let folds = |d: &Document| -> Vec<bool> { d.groups.values().map(|g| g.folded).collect() };
        assert_eq!(folds(doc), folds(&back));
    }
    open.toggle_fold(group);
    assert_eq!(open, d);
}

#[test]
fn groups_and_containers_keep_their_nesting() {
    let d = load(
        &[
            vertex("g", "group;", "", [10., 10., 300., 200.]),
            child("a", "g", "", "甲", [0., 0., 40., 40.]),
            child("h", "g", "group;", "", [100., 0., 100., 40.]),
            child("b", "h", "", "乙", [0., 0., 40., 40.]),
            child("c", "h", "", "丙", [60., 0., 40., 40.]),
            vertex("box", "container=1;", "箱", [400., 0., 200., 200.]),
            child("d", "box", "", "丁", [20., 20., 40., 40.]),
            child(
                "lane",
                "box",
                "swimlane;fontStyle=0;",
                "帯",
                [80., 60., 100., 100.],
            ),
            child("e", "lane", "", "戊", [10., 40., 40., 40.]),
        ]
        .concat(),
    );
    let id = |l: &str| node(&d, l).id;
    let names = |ids: Vec<Id>| -> String {
        let mut out: Vec<_> = ids
            .iter()
            .map(|i| d.node(*i).unwrap().label.as_str())
            .collect();
        out.sort();
        out.concat()
    };
    // グループは外側からまとめて選び、容器の中身は一つずつ選ぶ
    assert_eq!(
        names(d.expanded_selection(&[id("乙")])),
        names(vec![id("甲"), id("乙"), id("丙")])
    );
    let outer = d.unit_of(id("乙"), None);
    assert_eq!(
        names(d.expanded_in(&[id("乙")], outer)),
        names(vec![id("乙"), id("丙")])
    );
    assert_eq!(names(d.expanded_selection(&[id("丁")])), "丁");
    assert_eq!(names(d.expanded_selection(&[id("戊")])), "戊");
    assert_eq!(node(&d, "戊").rect, rect(490., 100., 40., 40.));
    assert_eq!(d.with_contents(&[id("箱")]).len(), 5);
    let back = round_trip(&d);
    assert_same(&d, &back);
    let depth = |d: &Document, l: &str| d.tree().chain(node(d, l).group).count();
    for l in ["甲", "乙", "丙", "箱", "丁", "帯", "戊"] {
        assert_eq!(depth(&d, l), depth(&back, l), "{l}");
    }
}

#[test]
fn lines_can_end_on_other_lines() {
    let d = load(
        &[
            vertex("a", "", "甲", [0., 0., 40., 40.]),
            vertex("b", "", "乙", [300., 0., 40., 40.]),
            vertex("c", "", "丙", [150., 200., 40., 40.]),
            // 相手の線より先に書かれていてもつながる
            edge("f", "", "source=\"c\" target=\"e\"", ""),
            edge("e", "", "source=\"a\" target=\"b\"", ""),
            edge("g", "", "source=\"f\" target=\"b\"", ""),
            // 互いにつながる線は、つながりのない端に戻す
            edge("x", "", "source=\"a\" target=\"y\"", ""),
            edge("y", "", "source=\"b\" target=\"x\"", ""),
        ]
        .concat(),
    );
    let on = |d: &Document, i: usize, end: bool| {
        let c = &d.connectors[i];
        match if end { c.end } else { c.start } {
            Endpoint::OnLine { line, at } => {
                Some((d.connectors.iter().position(|c| c.id == line).unwrap(), at))
            }
            _ => None,
        }
    };
    assert_eq!(on(&d, 0, true), Some((1, 0.5)));
    assert_eq!(on(&d, 2, false), Some((0, 0.5)));
    assert!(d.connectors.len() < 5 || on(&d, 3, true).is_none() || on(&d, 4, true).is_none());
    let end = d.line_end(&d.connectors[0], true);
    assert!(end.distance(p(170., 20.)) < 0.1, "{end:?}");
    // 図形を動かすと付いていく。途中のほかの位置にもつなげる
    let mut d = d;
    d.translate(&[node(&d, "乙").id], 100., 0.);
    let end = d.line_end(&d.connectors[0], true);
    assert!(end.distance(p(220., 20.)) < 0.1, "{end:?}");
    let line = d.connectors[1].id;
    d.connectors[0].end = Endpoint::OnLine { line, at: 0.25 };
    let back = round_trip(&d);
    let (target, at) = on(&back, 0, true).unwrap();
    assert!(target == 1 && close(at, 0.25));
    assert_eq!(on(&back, 2, false), Some((0, 0.5)));
    // 相手の線を消すと、その位置に残る
    let end = d.line_end(&d.connectors[0], true);
    d.delete(&[line]);
    d.validate().unwrap();
    assert_eq!(d.connectors[0].end, Endpoint::Free(end));
}

#[test]
fn hostile_and_broken_files_are_errors() {
    let cell = |id: &str, parent: &str| {
        format!(
            "<mxCell id=\"{id}\" parent=\"{parent}\" vertex=\"1\"><mxGeometry width=\"9\" height=\"9\" as=\"geometry\"/></mxCell>"
        )
    };
    let deep: String = (0..1100)
        .map(|i| {
            let parent = if i == 0 {
                "1".into()
            } else {
                format!("d{}", i - 1)
            };
            cell(&format!("d{i}"), &parent)
        })
        .collect();
    let many = cell("m", "1").repeat(drawio_import::MAX_CELLS);
    let bomb = drawio::compress(&" ".repeat(30 * 1024 * 1024));
    let page = format!("<diagram>{bomb}</diagram>").repeat(3);
    let mut points = String::from("<Array as=\"points\">");
    points.push_str(&"<mxPoint x=\"1\" y=\"1\"/>".repeat(1001));
    points.push_str("</Array>");
    for (name, source) in [
        ("empty", String::new()),
        ("not xml", "abc".into()),
        ("unclosed", "<mxfile><diagram>".into()),
        ("other root", "<svg/>".into()),
        ("library", "<mxlibrary>[]</mxlibrary>".into()),
        ("no pages", "<mxfile/>".into()),
        ("base64", "<mxfile><diagram>!!!</diagram></mxfile>".into()),
        ("deflate", "<mxfile><diagram>AAAA</diagram></mxfile>".into()),
        (
            "inner xml",
            format!(
                "<mxfile><diagram>{}</diagram></mxfile>",
                drawio::compress("<a>")
            ),
        ),
        (
            "inner root",
            format!(
                "<mxfile><diagram>{}</diagram></mxfile>",
                drawio::compress("<a/>")
            ),
        ),
        ("bomb", format!("<mxfile>{page}</mxfile>")),
        (
            "entities",
            "<!DOCTYPE a [<!ENTITY b \"c\">]><mxGraphModel>&b;</mxGraphModel>".into(),
        ),
        ("self parent", model(&cell("a", "a"))),
        ("cycle", model(&(cell("a", "b") + &cell("b", "a")))),
        ("deep", model(&deep)),
        ("many", model(&many)),
        ("points", model(&edge("e", "", "", &points))),
        ("huge", model(&vertex("a", "", "", [1e300, 0., 1., 1.]))),
        (
            "infinite",
            model(&vertex("a", "", "", [f64::INFINITY, 0., 1., 1.])),
        ),
        (
            "pages",
            format!("<mxfile>{}</mxfile>", "<diagram/>".repeat(1001)),
        ),
    ] {
        assert!(import(&source).is_err(), "{name}");
    }
    // 壊れた参照・値は、読めるところだけを読む
    for cells in [
        edge("e", "", "source=\"zz\" target=\"e\"", ""),
        edge(
            "e",
            "exitX=nan;arcSize=;curved=1;",
            "source=\"v\" target=\"v\"",
            "",
        ) + &cell("v", "zz"),
        edge(
            "e",
            "edgeStyle=orthogonalEdgeStyle;",
            "source=\"v\" target=\"v\"",
            "",
        ) + &cell("v", "1"),
        edge("e", "", "source=\"f\" target=\"f\"", "")
            + &edge("f", "", "source=\"e\" target=\"e\"", ""),
        "<mxCell/><foo/><object/><mxCell vertex=\"1\"/><mxCell edge=\"1\"/>".into(),
        vertex(
            "a",
            ";;=;=x;shape=;fillColor=#あ;fontSize=x;image=data:;strokeWidth=-1",
            "&#1;",
            [0., 0., -5., 0.],
        ),
        vertex(
            "a",
            "shape=image;image=data:image/png,AAAA",
            "",
            [0., 0., 5., 5.],
        ),
        vertex(
            "a",
            "shape=image;image=data:image/jpeg,/9j/",
            "",
            [0., 0., 5., 5.],
        ),
    ] {
        import(&model(&cells))
            .map(|d| pixels(&d))
            .unwrap_or_else(|e| {
                // XML に使えない文字だけはエラーになる
                assert!(cells.contains("&#1;"), "{cells}: {e}");
                vec![]
            });
    }
    assert!(import("<mxGraphModel/>").unwrap().nodes.is_empty());
    // 取り消せる
    let control = jobs::Control::default();
    control.cancel();
    let source = model(&cell("a", "1"));
    assert!(drawio_import::import(source.as_bytes(), renderer(), &control).is_err());
}

#[test]
fn files_are_recognized_by_content() {
    let dir = tempfile::tempdir().unwrap();
    let control = jobs::Control::default();
    let native = dir.path().join("native.drawio");
    format::save(&native, &Document::default()).unwrap();
    let (_, foreign) = drawio_import::open(&native, renderer(), &control).unwrap();
    assert!(!foreign);
    let source = model(&vertex("a", "", "図", [0., 0., 50., 50.]));
    let mut utf16 = vec![0xff, 0xfe];
    utf16.extend(source.encode_utf16().flat_map(u16::to_le_bytes));
    for bytes in [format!("\u{feff}\n{source}").into_bytes(), utf16] {
        let path = dir.path().join("図.yyd");
        std::fs::write(&path, bytes).unwrap();
        let (d, foreign) = drawio_import::open(&path, renderer(), &control).unwrap();
        assert!(foreign);
        assert_eq!(d.nodes[0].label, "図");
    }
}

/// draw.io 33.0.8 が書き出した圧縮形式（2 ページ、非表示のレイヤー）。
#[test]
fn compressed_file_saved_by_draw_io_opens() {
    let d = import(include_str!("data/drawio-compressed.drawio")).unwrap();
    assert_eq!(
        d.pages.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["ページ-1", "ページ-2"]
    );
    let a = node(&d, "受付 **A**");
    assert_eq!((a.shape, a.fill), (Shape::Rounded, 0xdae8fc));
    let b = node(&d, "100% & <処理>");
    let c = &d.connectors[0];
    assert_eq!(c.label, "次へ");
    assert!(matches!(c.start, Endpoint::Attached { node, .. } if node == a.id));
    assert!(matches!(c.end, Endpoint::Attached { node, .. } if node == b.id));
    let layer = d.layers.iter().find(|l| l.name == "隠しレイヤー").unwrap();
    assert!(!layer.visible);
    assert_eq!(node(&d, "memo").layer, layer.id);
    assert_eq!(d.pages[1].nodes[0].label, "二枚目");
}

#[test]
fn text_on_lines_has_no_frame_and_stays_near_the_end() {
    let points = "<mxPoint x=\"0\" y=\"100\" as=\"sourcePoint\"/><mxPoint x=\"200\" y=\"100\" as=\"targetPoint\"/>";
    let d = load(
        &[
            edge("e", "shape=link;html=1;", "", points),
            // 名前のスタイルがない線上の文字
            "<mxCell id=\"n\" value=\"N\" style=\"resizable=0;html=1;align=right;verticalAlign=bottom;\" vertex=\"1\" parent=\"e\"><mxGeometry x=\"1\" relative=\"1\" as=\"geometry\"/></mxCell>".into(),
            edge("f", "endArrow=open;html=1;align=left;verticalAlign=bottom;", "", points)
                .replace("id=\"f\"", "id=\"f\" value=\"多\"")
                .replace("relative=\"1\"", "relative=\"1\" x=\"-1\""),
        ]
        .concat(),
    );
    assert!(d.nodes.is_empty());
    let rect_of = |c: &Connector| label::placed_rects(c, &[p(0., 100.), p(200., 100.)])[0];
    let (n, many) = (&d.connectors[0], &d.connectors[1]);
    let r = rect_of(n);
    assert_eq!(n.label, "N");
    assert!(close(r.x + r.w, 200.) && close(r.y + r.h, 100.));
    let r = rect_of(many);
    assert_eq!(many.label, "多");
    assert!(close(r.x, 0.) && close(r.y + r.h, 100.));
    // 二重線に矢じりは付かない
    assert!(n.style.double && !n.arrow_end && many.arrow_end);
    assert_eq!(many.style.end.kind, HeadKind::Open);
}

#[test]
fn table_lines_follow_the_table() {
    let table = |style: &str, cell: &str| {
        load(
            &[
                vertex("t", &format!("shape=table;startSize=0;{style}"), "", [0., 0., 200., 40.]),
                child("r", "t", "shape=tableRow;fillColor=none;strokeColor=inherit;top=0;left=0;right=0;bottom=0;", "", [0., 0., 200., 40.]),
                child("c", "r", &format!("shape=partialRectangle;html=1;{cell}"), "値", [0., 0., 100., 40.]),
            ]
            .concat(),
        )
    };
    let d = table(
        "strokeColor=#00ff00;",
        "fillColor=inherit;strokeColor=inherit;",
    );
    let cell = node(&d, "値");
    assert_eq!((cell.shape, cell.stroke), (Shape::Frame, 0x00ff00));
    // 線のない表のセルは文字だけ、縦線だけの表のセルは辺だけの輪郭になる
    let d = table("strokeColor=none;", "fillColor=none;strokeColor=inherit;");
    assert_eq!(node(&d, "値").shape, Shape::Text);
    let d = table("rowLines=0;", "fillColor=none;");
    assert_eq!(node(&d, "値").shape, Shape::Icon);
    let d = table("rowLines=0;columnLines=0;", "fillColor=none;");
    assert_eq!(node(&d, "値").shape, Shape::Text);
}

#[test]
fn draw_io_only_shapes_are_drawn_as_outlines() {
    let styles = [
        "shape=note;size=15;",
        "shape=card;",
        "shape=cube;",
        "shape=cube;direction=south;",
        "shape=folder;tabPosition=left;",
        "shape=component;",
        "shape=module;",
        "shape=umlFrame;",
        "shape=umlLifeline;",
        "shape=umlLifeline;participant=umlActor;",
        "shape=umlLifeline;participant=umlEntity;",
        "shape=umlBoundary;",
        "shape=umlEntity;",
        "shape=umlControl;",
        "shape=umlDestroy;",
        "ellipse;shape=endState;",
        "shape=ext;double=1;",
        "ellipse;shape=doubleEllipse;",
        "shape=rhombus;double=1;",
        "shape=associativeEntity;",
        "shape=orEllipse;",
        "shape=sumEllipse;",
        "shape=lineEllipse;",
        "shape=tapeData;",
        "shape=sortShape;",
        "shape=collate;",
        "shape=loopLimit;",
        "shape=display;",
        "shape=dataStorage;",
        "shape=mxgraph.flowchart.direct_data;",
        "shape=internalStorage;",
        "shape=tape;",
        "shape=corner;",
        "shape=tee;",
        "shape=message;",
        "shape=crossbar;",
        "shape=crossbar;direction=south;",
        "shape=mxgraph.flowchart.annotation_1;",
        "shape=mxgraph.flowchart.annotation_2;",
        "shape=partialRectangle;top=0;",
        "shape=curlyBracket;rounded=1;",
        "shape=note;direction=south;",
    ];
    for size in [[0., 0., 100., 60.], [0., 0., 3., 2.]] {
        for style in styles {
            let d = load(&vertex("a", style, "", size));
            assert_eq!(d.nodes[0].shape, Shape::Icon, "{style}");
            assert_eq!(d.assets.len(), 1, "{style}");
            pixels(&d);
        }
    }
    // 塗りに線の色を使う丸
    let d = load(&vertex(
        "a",
        "ellipse;shape=startState;fillColor=strokeColor;strokeColor=#112233;",
        "",
        [0., 0., 20., 20.],
    ));
    assert_eq!((d.nodes[0].shape, d.nodes[0].fill), (Shape::Icon, 0x112233));
}

#[test]
fn container_without_a_size_surrounds_its_children() {
    let d = load(
        &[
            "<mxCell id=\"k\" value=\"枠\" style=\"swimlane;startSize=20;transparentBounds=1;groupPadding=20;\" vertex=\"1\" parent=\"1\"><mxGeometry as=\"geometry\"/></mxCell>".into(),
            child("a", "k", "html=1;", "親", [100., 100., 100., 40.]),
            child("b", "k", "html=1;", "子", [100., 200., 100., 40.]),
            // 途中点が図形のすぐ手前にある線
            edge("e", "edgeStyle=orthogonalEdgeStyle;exitX=0.5;exitY=1;entryX=0.5;entryY=0;", "source=\"a\" target=\"b\"", "<Array as=\"points\"><mxPoint x=\"150\" y=\"170\"/><mxPoint x=\"150\" y=\"198.68\"/></Array>").replace("parent=\"1\"", "parent=\"k\""),
        ]
        .concat(),
    );
    let frame = d.nodes.iter().find(|n| n.shape == Shape::Frame).unwrap();
    assert_eq!(frame.rect, rect(80., 60., 140., 200.));
    assert_eq!(node(&d, "子").rect, rect(100., 200., 100., 40.));
    let c = &d.connectors[0];
    assert_eq!(c.waypoints, [p(150., 170.)]);
    assert!(router::Index::new(&d).route(c).resolved);
}

#[test]
fn wide_arrows_pulled_curves_and_paints_match_draw_io() {
    let ends = "<mxPoint x=\"0\" y=\"0\" as=\"sourcePoint\"/><mxPoint x=\"200\" y=\"0\" as=\"targetPoint\"/><Array as=\"points\"><mxPoint x=\"100\" y=\"100\"/></Array>";
    let d = load(&[
        vertex("a", "gradientColor=#0000ff;gradientDirection=radial;fillColor=#ff0000;opacity=90;fillOpacity=50;strokeOpacity=20;", "A", [300., 0., 80., 40.]),
        edge("wide", "shape=flexArrow;width=12;endSize=8;endWidth=30;startArrow=none;fillColor=#ffcc00;strokeWidth=2;", "", ends),
        edge("curve", "curved=1;endArrow=none;", "", ends),
        edge("pipe", "shape=pipe;strokeWidth=9;fillColor=#00ff00;", "", ends),
    ].concat());
    let s = &d.nodes[0].style;
    assert_eq!(s.gradient, Some((0x0000ff, 4)));
    assert_eq!((s.opacity, s.fill_opacity, s.stroke_opacity), (90, 50, 20));
    let wide = d.connectors[0].style.wide.as_ref().unwrap();
    assert_eq!((wide.width, wide.heads[1]), (12., (24., 30.)));
    assert_eq!(wide.fill, Some(0xffcc00));
    assert!(!d.connectors[0].arrow_start && d.connectors[0].arrow_end);
    // 頭の先は線の太さの半分だけ手前、縁の線は頭のいちばん広い所まで届く
    let route = router::Router::new(&d).route(&d.connectors[0]).points;
    let outline = wide.outline(&route, [false, true], 2.);
    let k = 1. / 2f64.sqrt();
    assert!(outline.iter().any(|q| q.distance(p(200. - k, k)) < 1e-6));
    assert_eq!(wide.reach(2.), 22.5);
    // 曲線は途中点を通らず、間の点へ引かれる（中央は (100, 50)）
    let route = router::Router::new(&d).route(&d.connectors[1]).points;
    let middle = route
        .iter()
        .min_by(|a, b| (a.x - 100.).abs().total_cmp(&(b.x - 100.).abs()));
    assert!(middle.unwrap().distance(p(100., 50.)) < 1., "{middle:?}");
    let pipe = &d.connectors[2];
    assert!(!pipe.arrow_end && pipe.style.wide.as_ref().unwrap().width == 8.);
    pixels(&d);
    let back = round_trip(&d);
    for (a, b) in d.connectors.iter().zip(&back.connectors) {
        assert_eq!(a.style.pull, b.style.pull);
        assert_eq!(a.waypoints, b.waypoints);
        assert_eq!(
            a.style.wide.as_ref().map(|w| (w.width, w.fill)),
            b.style.wide.as_ref().map(|w| (w.width, w.fill))
        );
    }
    assert_eq!(back.nodes[0].style, d.nodes[0].style);
    // 直交の経路を丸めた曲線は、図形を動かすと一緒に動く
    let d = load(
        &[
            vertex("a", "", "A", [0., 0., 80., 40.]),
            vertex("b", "", "B", [300., 200., 80., 40.]),
            edge(
                "e",
                "edgeStyle=orthogonalEdgeStyle;curved=1;",
                "source=\"a\" target=\"b\"",
                "",
            ),
        ]
        .concat(),
    );
    let c = &d.connectors[0];
    assert!(c.curved && c.orthogonal && c.style.pull);
    let back = round_trip(&d);
    assert!(back.connectors[0].orthogonal && back.connectors[0].waypoints.is_empty());
}

#[test]
fn pictures_that_are_not_embedded_leave_a_mark() {
    // 1×1 の GIF と WebP（可逆）
    for uri in [
        "data:image/gif,R0lGODlhAQABAIAAAP8AAP///yH5BAAAAAAALAAAAAABAAEAAAICRAEAOw==",
        "data:image/webp,UklGRhoAAABXRUJQVlA4TA0AAAAvAAAAEAcQERGIiP4HAA==",
    ] {
        let d = load(&vertex(
            "a",
            &format!("shape=image;image={uri};"),
            "",
            [0., 0., 40., 40.],
        ));
        assert_eq!(d.nodes[0].shape, Shape::Icon, "{uri}");
        assert!(d.assets[0].svg.contains("data:image/png;base64,"));
    }
    // 壊れた画像は枠になる
    let d = load(&vertex(
        "a",
        "shape=image;image=data:image/gif,R0lGODlhAQAB;",
        "",
        [0., 0., 40., 40.],
    ));
    assert!(d.assets.is_empty());
    // 外部の画像は取得せず、場所を書き出しまで保つ
    let url = "https://example.com/a.png?x=1&y=2";
    let d = load(
        &[
            vertex(
                "a",
                &format!("shape=image;image={};", url.replace('&', "&amp;")),
                "絵",
                [0., 0., 40., 40.],
            ),
            vertex(
                "b",
                &format!("shape=label;image={};", url.replace('&', "&amp;")),
                "札",
                [100., 0., 90., 40.],
            ),
        ]
        .concat(),
    );
    assert!(d.assets.is_empty());
    assert_eq!(node(&d, "絵").style.picture, url);
    assert_eq!(d.nodes.iter().filter(|n| n.style.picture == url).count(), 2);
    assert_ne!(pixels(&d), {
        let mut d = d.clone();
        d.nodes.iter_mut().for_each(|n| n.style.picture.clear());
        pixels(&d)
    });
    let xml = drawio::export(&d, None).unwrap();
    assert_eq!(
        xml.matches("image=https://example.com/a.png?x=1&amp;y=2;")
            .count(),
        2
    );
    assert_eq!(node(&import(&xml).unwrap(), "絵").style.picture, url);
    // 同梱のアイコンにないアイコンは、略称の札になる
    let d = load(&[
        vertex("a", "shape=mxgraph.aws4.resourceIcon;resIcon=mxgraph.aws4.no_such_thing;fillColor=#ED7100;", "x", [0., 0., 48., 48.]),
        vertex("b", "shape=mxgraph.cisco19.nosuch;", "y", [60., 0., 48., 48.]),
        vertex("c", "shape=image;image=img/lib/azure2/x/No_Such_Thing.svg;", "z", [120., 0., 48., 48.]),
    ].concat());
    assert!(d.nodes.iter().all(|n| n.shape == Shape::Icon));
    assert!(d.assets[0].svg.contains("#ed7100"), "{}", d.assets[0].svg);
}

#[test]
fn basic_palette_shapes_are_drawn_as_outlines() {
    let names = [
        "mxgraph.basic.10_point_star",
        "mxgraph.basic.12_point_star",
        "mxgraph.basic.obtuse_triangle",
        "mxgraph.basic.arc",
        "mxgraph.basic.pie",
        "mxgraph.basic.chord",
        "mxgraph.basic.partConcEllipse",
        "mxgraph.basic.half_circle",
        "mxgraph.basic.cone",
        "mxgraph.basic.cone2",
        "mxgraph.basic.drop",
        "mxgraph.basic.frame",
        "mxgraph.basic.rounded_frame",
        "mxgraph.basic.frame_corner",
        "mxgraph.basic.plaque",
        "mxgraph.basic.plaque_frame",
        "mxgraph.basic.corner_round_rect",
        "mxgraph.basic.three_corner_round_rect",
        "mxgraph.basic.diag_round_rect",
        "mxgraph.basic.diag_snip_rect",
        "mxgraph.basic.diag_stripe",
        "mxgraph.basic.button",
        "mxgraph.basic.layered_rect",
        "mxgraph.basic.isocube",
        "mxgraph.basic.pyramid",
        "mxgraph.basic.pointed_oval",
        "mxgraph.basic.wave2",
        "mxgraph.basic.banner",
        "mxgraph.basic.no_symbol",
        "mxgraph.basic.smiley",
        "mxgraph.basic.tick",
        "mxgraph.basic.loud_callout",
        "mxgraph.basic.cross2",
        "mxgraph.basic.zigzag",
        "mxgraph.basic.x",
        "mxgraph.basic.octagon2",
        "mxgraph.basic.6_point_star",
        "mxgraph.basic.8_point_star",
        "mxgraph.basic.document",
        "mxgraph.basic.cloud_rect",
        "mxgraph.basic.patternFillRect",
        "mxgraph.basic.shaded_button",
        "mxgraph.arrows2.arrow",
        "mxgraph.arrows2.twoWayArrow",
        "mxgraph.arrows2.stylisedArrow",
        "mxgraph.arrows2.sharpArrow",
        "mxgraph.arrows2.sharpArrow2",
        "mxgraph.arrows2.calloutArrow",
        "mxgraph.arrows2.bendArrow",
        "mxgraph.arrows2.bendDoubleArrow",
        "mxgraph.arrows2.calloutDoubleArrow",
        "mxgraph.arrows2.calloutQuadArrow",
        "mxgraph.arrows2.calloutDouble90Arrow",
        "mxgraph.arrows2.quadArrow",
        "mxgraph.arrows2.triadArrow",
        "mxgraph.arrows2.tailedArrow",
        "mxgraph.arrows2.tailedNotchedArrow",
        "mxgraph.arrows2.stripedArrow",
        "mxgraph.arrows2.jumpInArrow",
        "mxgraph.arrows2.uTurnArrow",
        "actor",
        "datastore",
        "gitTag",
        "mermaidPerson",
        "mermaidUsecaseActor",
        "smileyFace",
        "mindmapBang",
        "startState",
        "umlLifeline",
        "or",
        "xor",
        "switch",
        "isoRectangle",
        "isoCube",
        "lollipop",
        "requires",
        "requiredInterface",
        "providedRequiredInterface",
    ];
    let mut cells: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let (x, y) = ((i % 8) as f64 * 100., (i / 8) as f64 * 80.);
            vertex(
                &format!("n{i}"),
                &format!("shape={name};"),
                &format!("名前{i}"),
                [x, y, 80., 60.],
            )
        })
        .collect();
    cells.push(vertex(
        "p",
        "shape=mxgraph.basic.polygon;polyCoords=[[0,0],[1,0.5],[0,1]];",
        "多角形",
        [0., 500., 60., 40.],
    ));
    let d = load(&cells.concat());
    for (n, name) in d.nodes.iter().zip(names) {
        assert!(n.style.outline, "{name}");
        let asset = d.assets.iter().find(|a| Some(a.id) == n.asset).unwrap();
        let (_, _, parts) = tint::parts(asset).unwrap();
        assert!(!parts.is_empty(), "{name}");
        // 輪郭は図形の枠から大きくはみ出さない
        for v in parts.iter().flat_map(|p| &p.path).flat_map(|c| &c.1) {
            assert!((-20.0..=100.).contains(v), "{name} {v}");
        }
    }
    assert!(node(&d, "多角形").style.outline);
    assert_looks_same(&d, &round_trip(&d));
}

#[test]
fn orthogonal_lines_run_as_in_draw_io() {
    let orth = "edgeStyle=orthogonalEdgeStyle;";
    let d = load(
        &[
            vertex("a", "", "甲", [0., 0., 60., 40.]),
            vertex("b", "", "乙", [200., 100., 60., 40.]),
            vertex("c", "", "丙", [200., 0., 60., 40.]),
            vertex("d", "", "丁", [0., 300., 60., 40.]),
            // 斜めの相手には横に出て縦に入る
            edge("1", orth, "source=\"a\" target=\"b\"", ""),
            // 横に並ぶ相手・縦に並ぶ相手
            edge("2", orth, "source=\"a\" target=\"c\"", ""),
            edge("3", orth, "source=\"a\" target=\"d\"", ""),
            // 途中点は縦横の区間の位置を決める
            edge(
                "4",
                orth,
                "source=\"a\" target=\"c\"",
                "<Array as=\"points\"><mxPoint x=\"130\" y=\"80\"/></Array>",
            ),
            // 横に出て真ん中で折る
            edge(
                "5",
                "edgeStyle=elbowEdgeStyle;",
                "source=\"a\" target=\"b\"",
                "",
            ),
        ]
        .concat(),
    );
    let paths: Vec<Vec<Point>> = (router::Router::new(&d).all().into_iter())
        .map(|r| r.points)
        .collect();
    assert_eq!(paths[0], [p(60., 20.), p(230., 20.), p(230., 100.)]);
    assert_eq!(paths[1], [p(60., 20.), p(200., 20.)]);
    assert_eq!(paths[2], [p(30., 40.), p(30., 300.)]);
    assert_eq!(
        paths[3],
        [
            p(30., 40.),
            p(30., 80.),
            p(130., 80.),
            p(130., 20.),
            p(200., 20.)
        ]
    );
    assert_eq!(
        paths[4],
        [p(60., 20.), p(130., 20.), p(130., 120.), p(200., 120.)]
    );
    // 図形を動かすと、折れ方を保って付いていく
    let mut moved = d.clone();
    moved.translate(&[node(&d, "乙").id], 40., 40.);
    let route = router::Router::new(&moved).route(&moved.connectors[0]);
    assert_eq!(route.points, [p(60., 20.), p(270., 20.), p(270., 140.)]);
    let back = round_trip(&d);
    assert_same(&d, &back);
    assert!(back.connectors.iter().all(|c| c.style.pull));
}

#[test]
fn outside_text_does_not_stretch_outlines() {
    let d = load(
        &[
            vertex(
                "a",
                "shape=umlActor;verticalLabelPosition=bottom;verticalAlign=top;",
                "人",
                [0., 0., 30., 60.],
            ),
            vertex("z", "shape=zigzag;fillColor=none;", "", [0., 200., 160., 20.]),
            vertex(
                "l",
                "shape=umlLifeline;size=40;participant=umlEntity;",
                "列",
                [200., 0., 40., 300.],
            ),
            vertex("w", "shape=waypoint;size=6;", "", [300., 0., 20., 20.]),
            edge(
                "i",
                "edgeStyle=isometricEdgeStyle;",
                "",
                "<mxPoint x=\"0\" y=\"400\" as=\"sourcePoint\"/><mxPoint x=\"50\" y=\"300\" as=\"targetPoint\"/>",
            ),
        ]
        .concat(),
    );
    let [actor, zigzag, lifeline, dot] = [0, 1, 2, 3].map(|i| &d.nodes[i]);
    assert_eq!(actor.rect, rect(0., 0., 30., 60.));
    assert!(label::node_label_rect(actor).y >= 60.);
    for n in [actor, zigzag, lifeline] {
        assert!(n.shape == Shape::Icon && n.style.outline);
    }
    let text = label::node_label_rect(lifeline).center();
    assert!((text.y - 20.).abs() < 1.);
    assert_eq!(dot.rect, rect(307., 7., 6., 6.));
    // 等角の線は、どの区間も水平から 30°
    let route = router::Router::new(&d).route(&d.connectors[0]);
    assert_eq!(route.points.len(), 4);
    for w in route.points.windows(2) {
        let slope = ((w[1].y - w[0].y) / (w[1].x - w[0].x)).abs();
        assert!((slope - 30_f64.to_radians().tan()).abs() < 1e-6);
    }
    assert_same(&d, &round_trip(&d));
}

#[test]
fn lines_into_a_folded_container_end_at_its_border() {
    let mut d = Document::default();
    let head = d.add_node(Shape::Rectangle, p(0., 0.), None);
    let inner = d.add_node(Shape::Rectangle, p(40., 40.), None);
    let far = d.add_node(Shape::Rectangle, p(600., 300.), None);
    d.nodes[0].rect = rect(0., 0., 400., 300.);
    let port = |node, side| Endpoint::Attached { node, side };
    d.connect(port(inner, 1), port(far, 3), true);
    let group = d.make_container(&[head, inner], None).unwrap();
    d.toggle_fold(group);
    let xml = drawio::export(&d, None).unwrap();
    let ends = xml.split("<Array as=\"points\">").nth(1).unwrap_or("");
    let value = |key: &str| -> f64 {
        let v = ends.split(key).nth(1).and_then(|v| v.split('"').next());
        v.unwrap().parse().unwrap()
    };
    let first = p(value("x=\""), value("y=\""));
    let head = d.shown().node(head).unwrap().rect;
    // 最初の折れ点は、折りたたんだ見出しの縁
    assert!(
        head.expand(0.01).contains(first) && !head.expand(-0.01).contains(first),
        "{head:?} {first:?}"
    );
    let back = round_trip(&d);
    assert_same(&d, &back);
}

#[test]
fn eyes_take_the_line_color_and_ports_can_be_limited() {
    let d = load(
        &[
            vertex(
                "s",
                "shape=mxgraph.basic.smiley;fillColor=#ffee88;strokeColor=#123456;",
                "",
                [0., 0., 100., 100.],
            ),
            vertex("t", "", "先", [300., 200., 60., 40.]),
            edge(
                "e",
                "edgeStyle=orthogonalEdgeStyle;sourcePortConstraint=northsouth;targetPortConstraint=eastwest;",
                "target=\"t\"",
                "<mxPoint x=\"200\" y=\"0\" as=\"sourcePoint\"/>",
            ),
            edge(
                "r",
                "edgeStyle=entityRelationEdgeStyle;",
                "source=\"s\" target=\"t\"",
                "",
            ),
        ]
        .concat(),
    );
    for d in [d.clone(), round_trip(&d)] {
        let mut n = d.nodes[0].clone();
        assert!(tint::outline(&n, &d.assets[0]).0.contains("fill='#123456'"));
        n.stroke = 0x654321;
        assert!(tint::outline(&n, &d.assets[0]).0.contains("fill='#654321'"));
        let routes = router::Router::new(&d).all();
        // 縦に出て横から入る
        assert_eq!(
            routes[0].points,
            [p(200., 0.), p(200., 220.), p(300., 220.)]
        );
        // 横に短く出て、間は斜め
        assert_eq!(
            routes[1].points,
            [p(100., 50.), p(130., 50.), p(270., 220.), p(300., 220.)]
        );
    }
}

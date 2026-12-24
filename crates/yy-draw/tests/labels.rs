use yy_draw::{
    label::{self, Kind},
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

#[test]
fn markdown_lines_and_inline_styles() {
    let lines = label::parse(
        "# 見出し\n**太字**と*斜体*と`code`\n- 項目\n  1. 番号\n> 引用\n---\n[リンク](https://example.com) ~~消~~\nsnake_case と 2 * 3",
        true,
    );
    assert_eq!(lines[0].kind, Kind::Heading(1));
    assert!(lines[0].spans.iter().all(|s| s.bold));
    let spans = &lines[1].spans;
    assert_eq!(spans[0].text, "太字");
    assert!(spans[0].bold && !spans[0].italic);
    assert_eq!(spans[2].text, "斜体");
    assert!(spans[2].italic);
    assert_eq!(spans[4].text, "code");
    assert!(spans[4].code);
    assert_eq!(lines[2].spans[0].text, "• ");
    assert_eq!(lines[2].spans[1].text, "項目");
    assert_eq!(lines[3].spans[0].text, "1. ");
    assert!(lines[3].indent > 0.);
    assert_eq!(lines[4].kind, Kind::Quote);
    assert_eq!(lines[5].kind, Kind::Rule);
    assert!(lines[6].spans[0].link);
    assert_eq!(lines[6].spans[0].text, "リンク");
    assert!(lines[6].spans.iter().any(|s| s.strike && s.text == "消"));
    // 単語中の _ と、空白に挟まれた * は文字のまま
    let last = &lines[7].spans;
    assert_eq!(last.len(), 1);
    assert_eq!(last[0].text, "snake_case と 2 * 3");
    // Markdown を切ると記号もそのまま
    let raw = label::parse("**a**", false);
    assert_eq!(raw[0].spans[0].text, "**a**");
}

#[test]
fn markdown_renders_converted_text_not_marks() {
    let mut d = doc();
    let id = d.add_node(Shape::Rectangle, p(0., 0.), None);
    d.nodes[0].label = "# 題\n**強調**".into();
    let svg = render::scene(&d, &Export::document(&d));
    assert!(svg.contains(">題<"), "{svg}");
    assert!(svg.contains(">強調<"));
    assert!(!svg.contains("**"));
    assert!(!svg.contains("# 題"));
    // 太字は輪郭で太らせる（同梱フォントは標準の太さだけ）
    assert!(svg.contains("stroke-linejoin='round'"));
    d.nodes[0].text.markdown = false;
    let svg = render::scene(&d, &Export::document(&d));
    assert!(svg.contains("**強調**"));
    let _ = id;
}

#[test]
fn text_color_anchor_and_outside_positions() {
    let mut d = doc();
    let id = d.add_node(Shape::Text, p(100., 100.), None);
    let n = d.nodes.iter_mut().find(|n| n.id == id).unwrap();
    n.label = "左上".into();
    n.text.anchor = Anchor::TopLeft;
    n.text.color = 0xc02020;
    let r = label::node_label_rect(n);
    assert!((r.x - (n.rect.x + 4.)).abs() < 1e-9);
    assert!((r.y - (n.rect.y + 4.)).abs() < 1e-9);
    // 文字が増えても基準（左上）は動かない
    n.label = "左上\nもう一行で長くなった".into();
    let r2 = label::node_label_rect(n);
    assert_eq!((r.x, r.y), (r2.x, r2.y));
    assert!(r2.h > r.h && r2.w > r.w);
    let svg = render::scene(&d, &Export::document(&d));
    assert!(svg.contains("fill='#c02020'"));
    assert!(svg.contains("text-anchor='start'"));
    for (anchor, text_anchor) in [(Anchor::Right, "end"), (Anchor::Center, "middle")] {
        d.nodes[0].text.anchor = anchor;
        let svg = render::scene(&d, &Export::document(&d));
        assert!(svg.contains(&format!("text-anchor='{text_anchor}'")));
    }

    // 図形の外の文字は、長くなっても図形と一定の間隔を空ける
    let rect = d.add_node(Shape::Rectangle, p(300., 300.), None);
    let n = d.nodes.iter_mut().find(|n| n.id == rect).unwrap();
    for (position, check) in [
        (LabelPosition::Bottom, 0),
        (LabelPosition::Top, 1),
        (LabelPosition::Left, 2),
        (LabelPosition::Right, 3),
    ] {
        n.text.position = position;
        for text in ["短い", "長い文字\n二行目\n三行目\n四行目"] {
            n.label = text.into();
            let l = label::node_label_rect(n);
            let s = n.rect;
            let gap = match check {
                0 => l.y - (s.y + s.h),
                1 => s.y - (l.y + l.h),
                2 => s.x - (l.x + l.w),
                _ => l.x - (s.x + s.w),
            };
            assert!((gap - label::GAP).abs() < 1e-9, "{position:?} {text}");
        }
    }
    // 外の文字も当たり判定・図の範囲に入る
    n.text.position = LabelPosition::Bottom;
    let l = label::node_label_rect(n);
    let center = l.center();
    assert_eq!(geometry::hit(&d, center, 1.), Some(rect));
    assert!(d.bounds().contains(Point::new(l.x + l.w, l.y + l.h)));
}

#[test]
fn icon_names_never_overlap_the_image() {
    let mut d = doc();
    d.assets.push(Asset {
        id: 1,
        name: "box".into(),
        source: String::new(),
        svg: "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><rect width='10' height='10' fill='red'/></svg>".into(),
    });
    d.next_id = 2;
    let id = d.add_node(Shape::Icon, p(0., 0.), Some(1));
    let n = d.nodes.iter_mut().find(|n| n.id == id).unwrap();
    // 1 行なら従来どおり下 24 DIP
    let image = label::icon_image_rect(n);
    assert_eq!(image.h, n.rect.h - 24.);
    for position in [
        LabelPosition::Auto,
        LabelPosition::Top,
        LabelPosition::Left,
        LabelPosition::Right,
    ] {
        n.text.position = position;
        for text in ["名前", "とても長い名前\n二行目\n三行目"] {
            n.label = text.into();
            let image = label::icon_image_rect(n);
            let l = label::node_label_rect(n);
            let overlap = image.x < l.x + l.w
                && l.x < image.x + image.w
                && image.y < l.y + l.h
                && l.y < image.y + image.h;
            assert!(!overlap, "{position:?} {text}: {image:?} {l:?}");
        }
    }
}

#[test]
fn connectors_are_drawn_above_shapes_sent_to_back() {
    let mut d = doc();
    let back = d.add_node(Shape::Rectangle, p(0., 0.), None);
    d.nodes[0].rect.w = 400.;
    d.nodes[0].rect.h = 200.;
    d.nodes[0].fill = 0x00ff00;
    d.connect(
        Endpoint::Free(p(40., 100.)),
        Endpoint::Free(p(360., 100.)),
        false,
    );
    d.connectors[0].color = 0xff0000;
    d.connectors[0].width = 6.;
    let _ = back;
    let renderer = Renderer::new(None);
    let options = Export {
        bounds: Rect {
            x: 0.,
            y: 0.,
            w: 400.,
            h: 200.,
        },
        background: Some(0xffffff),
        grid: false,
        text: false,
        selected: vec![],
    };
    let image = renderer.raster(&d, &options, 1.).unwrap();
    let px = image.pixel(200, 100).unwrap();
    assert_eq!((px.red(), px.green()), (255, 0), "line must be on top");
}

#[test]
fn text_styles_round_trip_and_keep_old_versions_for_plain_documents() {
    let mut d = doc();
    let a = d.add_node(Shape::Rectangle, p(0., 0.), None);
    d.add_node(Shape::Rectangle, p(300., 0.), None);
    // 既定の書式だけなら従来の版で保存する
    let bytes = format::encode(&d).unwrap();
    assert_eq!(&bytes[10..12], &1u16.to_le_bytes());
    let c = d.connect(
        Endpoint::Attached { node: a, side: 1 },
        Endpoint::Free(p(500., 300.)),
        false,
    );
    d.nodes[0].text = TextStyle {
        position: LabelPosition::Right,
        anchor: Anchor::BottomRight,
        color: 0x112233,
        markdown: false,
    };
    d.connectors[0].text.color = 0x445566;
    let bytes = format::encode(&d).unwrap();
    assert_eq!(&bytes[10..12], &7u16.to_le_bytes());
    let back = format::decode(&bytes).unwrap();
    assert_eq!(back, d);
    assert_eq!(back.connectors[0].id, c);
    d.nodes[0].text.color = 0x1000000;
    assert!(format::encode(&d).is_err());
}

#[test]
fn segment_drag_moves_orthogonal_bends_and_adds_straight_bends() {
    let mut d = doc();
    let a = d.add_node(Shape::Rectangle, p(0., 0.), None);
    let b = d.add_node(Shape::Rectangle, p(400., 200.), None);
    let id = d.connect(
        Endpoint::Attached { node: a, side: 1 },
        Endpoint::Attached { node: b, side: 3 },
        true,
    );
    let route = router::Router::new(&d).route(&d.connectors[0]).points;
    let handles = editing::segment_handles(&d, &d.connectors[0]);
    assert!(!handles.is_empty());
    // 縦の区間を見つけて左へ動かす
    let (segment, mid) = handles
        .iter()
        .copied()
        .find(|(i, _)| (route[*i].x - route[i + 1].x).abs() < 1e-6)
        .expect("vertical segment");
    let to = p(mid.x - 60., mid.y);
    let waypoints = editing::drag_segment(&d, id, segment, to).unwrap();
    d.connectors[0].waypoints = waypoints;
    let moved = router::Router::new(&d).route(&d.connectors[0]);
    assert!(moved.resolved);
    assert!(
        moved
            .points
            .windows(2)
            .any(|s| (s[0].x - to.x).abs() < 1e-6 && (s[1].x - to.x).abs() < 1e-6),
        "{:?}",
        moved.points
    );
    // 直交線のまま（斜めの区間がない）
    assert!(
        moved
            .points
            .windows(2)
            .all(|s| (s[0].x - s[1].x).abs() < 1e-6 || (s[0].y - s[1].y).abs() < 1e-6)
    );

    // 直線（斜め）は区間の上に折れ点を足す
    let s = d.connect(
        Endpoint::Free(p(0., 400.)),
        Endpoint::Free(p(300., 600.)),
        false,
    );
    let c = d.connectors.iter().find(|c| c.id == s).unwrap().clone();
    let route = router::Router::new(&d).route(&c).points;
    assert_eq!(route.len(), 2, "diagonal straight line");
    let waypoints = editing::drag_segment(&d, s, 0, p(250., 420.)).unwrap();
    assert_eq!(waypoints, vec![p(250., 420.)]);
}

/// 折れない線の文字は終点ではなく中点の上に置き、draw.io にも同じ位置で書き出す。
#[test]
fn label_of_a_straight_line_is_centered() {
    let mut d = doc();
    d.connect(
        Endpoint::Free(p(0., 100.)),
        Endpoint::Free(p(400., 100.)),
        false,
    );
    let renderer = Renderer::new(Some(include_bytes!(
        "../../yy-win/fonts/UDEVGothic-Regular.ttf"
    )));
    let draw = |d: &Document| {
        let mut o = Export::document(d);
        o.background = Some(0xffffff);
        o.bounds = Rect {
            x: 0.,
            y: 0.,
            w: 500.,
            h: 200.,
        };
        let png = renderer.png(d, &o, 1.).unwrap();
        resvg::tiny_skia::Pixmap::decode_png(&png).unwrap()
    };
    let plain = draw(&d);
    d.connectors[0].label = "中央".into();
    let labeled = draw(&d);
    let width = plain.width() as usize;
    let xs: Vec<usize> = plain
        .pixels()
        .iter()
        .zip(labeled.pixels())
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| i % width)
        .collect();
    let min = xs.iter().min().expect("the Japanese label must be visible");
    let max = xs.iter().max().unwrap();
    let center = (min + max) as f64 / 2. * 500. / width as f64;
    assert!((center - 200.).abs() < 3., "{center}");
    let xml = drawio::export(&d, None).unwrap();
    assert!(xml.contains("x=\"0\" y=\"-18\" as=\"offset\""), "{xml}");
    // 折れる線は、これまでどおり中ほどの頂点に置く
    let bend = [p(0., 0.), p(50., 0.), p(50., 90.)];
    assert_eq!(label::connector_anchor(&bend), p(50., 0.));
}

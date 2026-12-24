//! 図形・線の追加の書式（回転・透明度・矢じり・線の文字など）。
use std::sync::OnceLock;
use yy_draw::{
    render::{Export, Renderer},
    style::{HEADS, LINE_DASH},
    *,
};

const FONT: &[u8] = include_bytes!("../../yy-win/fonts/UDEVGothic-Regular.ttf");

fn renderer() -> &'static Renderer {
    static R: OnceLock<Renderer> = OnceLock::new();
    R.get_or_init(|| Renderer::new(Some(FONT)))
}
fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}
fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { x, y, w, h }
}
fn image(d: &Document) -> resvg::tiny_skia::Pixmap {
    renderer()
        .raster(
            d,
            &Export {
                bounds: rect(0., 0., 400., 300.),
                background: Some(0xffffff),
                grid: false,
                text: false,
                selected: vec![],
            },
            1.,
        )
        .unwrap()
}
fn pixel(d: &Document, x: u32, y: u32) -> u32 {
    let c = image(d).pixel(x, y).unwrap();
    u32::from(c.red()) << 16 | u32::from(c.green()) << 8 | u32::from(c.blue())
}
/// 塗りの色が付いた図形 1 つと、それにつながる線 1 本。
fn sample() -> Document {
    let mut d = Document::default();
    let a = d.add_node(Shape::Rectangle, p(0., 0.), None);
    let b = d.add_node(Shape::Ellipse, p(0., 0.), None);
    d.nodes[0].rect = rect(100., 100., 100., 40.);
    d.nodes[1].rect = rect(300., 100., 60., 40.);
    d.nodes[0].fill = 0x0000ff;
    d.nodes[0].label = "名前".into();
    d.connect(
        Endpoint::Attached { node: a, side: 1 },
        Endpoint::Attached { node: b, side: 3 },
        false,
    );
    d
}
fn meta() -> Meta {
    Meta {
        link: "https://example.com/?a=1&b=\"2\"".into(),
        tooltip: "1行目\n2行目".into(),
        attributes: vec![("env".into(), "本番".into()), ("担当".into(), "A".into())],
    }
}
fn decorated() -> Document {
    let mut d = sample();
    *d.nodes[0].style = NodeStyle {
        rotation: 30.,
        opacity: 50,
        fill_opacity: 40,
        stroke_opacity: 30,
        picture: "https://example.com/a.png".into(),
        gradient: Some((0x00ff00, 1)),
        shadow: true,
        dash: vec![4., 2.],
        underline: true,
        wrap: true,
        padding: [1., 2., 3., 4.],
        label_background: Some(0xffff00),
        font: "別のフォント".into(),
        meta: meta(),
        ..Default::default()
    };
    *d.nodes[1].style = NodeStyle {
        no_fill: true,
        vertical: true,
        gradient: Some((0x00ff00, 4)),
        ..Default::default()
    };
    d.nodes[1].label = "縦".into();
    let c = &mut d.connectors[0];
    c.arrow_start = true;
    c.dashed = true;
    c.label = "主".into();
    *c.style = LineStyle {
        start: Head {
            kind: HeadKind::ErMany,
            filled: false,
            size: 10.,
        },
        end: Head {
            kind: HeadKind::Diamond,
            filled: false,
            size: 12.,
        },
        dash: vec![1., 3.],
        wide: Some(Wide {
            fill: Some(0xffee00),
            ..Default::default()
        }),
        pull: true,
        opacity: 80,
        shadow: true,
        pins: [Some((1, p(1., 0.7))), None],
        label_size: 20.,
        label_background: Some(0xffffff),
        label_place: Some(Place {
            at: 0.25,
            shift: 6.,
            offset: p(1., 2.),
        }),
        labels: vec![
            LineLabel::at_end("1".into(), false, 0xff0000),
            LineLabel::at_end("*".into(), true, 0),
        ],
        underline: true,
        font: "別のフォント".into(),
        meta: meta(),
        ..Default::default()
    };
    d.connectors[0].style.labels[1].text = "**a**".into();
    d.connectors[0].style.labels[1].markdown = false;
    d.pages[0].background = Some(0xfff8e0);
    d
}

#[test]
fn styles_survive_saving_and_plain_documents_keep_the_old_format() {
    let version = |d: &Document| {
        let bytes = format::encode(d).unwrap();
        assert_eq!(&format::decode(&bytes).unwrap(), d);
        bytes
    };
    let plain = version(&sample());
    let styled = version(&decorated());
    let has = |bytes: &[u8], kind: &[u8]| bytes.windows(4).any(|w| w == kind);
    for kind in [b"NSTX", b"LSTX", b"PGBG"] {
        assert!(!has(&plain, kind) && has(&styled, kind));
    }
    // 途中で切れた・壊れたファイルはエラーになる
    for i in (0..styled.len()).step_by(37) {
        let mut broken = styled.clone();
        broken[i] ^= 0x55;
        assert!(format::decode(&broken).is_err() || i < 53, "{i}");
        assert!(format::decode(&styled[..i]).is_err());
    }
}

#[test]
fn invalid_styles_are_rejected() {
    let edits: [fn(&mut Document); 11] = [
        |d| d.nodes[0].style.rotation = 200.,
        |d| d.nodes[0].style.rotation = f64::NAN,
        |d| d.nodes[0].style.opacity = 101,
        |d| d.nodes[0].style.gradient = Some((0, 5)),
        |d| d.nodes[0].style.fill_opacity = 101,
        |d| d.nodes[0].style.stroke_opacity = 255,
        |d| d.connectors[0].style.wide.as_mut().unwrap().width = -1.,
        |d| d.nodes[0].style.dash = vec![0.],
        |d| d.connectors[0].style.label_size = 0.,
        |d| d.connectors[0].style.end.size = -1.,
        |d| d.connectors[0].style.labels[0].place.at = 2.,
    ];
    for (i, edit) in edits.iter().enumerate() {
        let mut d = decorated();
        d.validate().unwrap();
        edit(&mut d);
        assert!(d.validate().is_err(), "{i}");
    }
}

#[test]
fn every_style_changes_the_picture() {
    let base = sample();
    let before = image(&base);
    type Edit = (&'static str, fn(&mut Document));
    let edits: [Edit; 17] = [
        ("rotation", |d| d.nodes[0].style.rotation = 30.),
        ("opacity", |d| d.nodes[0].style.opacity = 50),
        ("gradient", |d| {
            d.nodes[0].style.gradient = Some((0xff0000, 0))
        }),
        ("shadow", |d| d.nodes[0].style.shadow = true),
        ("dash", |d| d.nodes[0].style.dash = vec![6., 4.]),
        ("no_fill", |d| d.nodes[0].style.no_fill = true),
        ("no_stroke", |d| d.nodes[0].style.no_stroke = true),
        ("underline", |d| d.nodes[0].style.underline = true),
        ("vertical", |d| d.nodes[0].style.vertical = true),
        ("padding", |d| d.nodes[0].style.padding = [30., 0., 0., 0.]),
        ("background", |d| {
            d.nodes[0].style.label_background = Some(0xffff00)
        }),
        ("double", |d| d.connectors[0].style.double = true),
        ("line opacity", |d| d.connectors[0].style.opacity = 30),
        ("line shadow", |d| d.connectors[0].style.shadow = true),
        ("labels", |d| {
            d.connectors[0]
                .style
                .labels
                .push(LineLabel::at_end("1".into(), true, 0))
        }),
        ("pin", |d| {
            d.connectors[0].style.pins[0] = Some((1, p(1., 0.9)))
        }),
        ("head size", |d| d.connectors[0].style.end.size = 20.),
    ];
    for (name, edit) in edits {
        let mut d = base.clone();
        edit(&mut d);
        assert!(image(&d).data() != before.data(), "{name}");
        // 画面の描画（変わった範囲だけを描き直す）も、全体を描いた画像と同じ
        let again = Renderer::new(Some(FONT));
        let view = Export {
            bounds: rect(0., 0., 400., 300.),
            background: None,
            grid: false,
            text: false,
            selected: vec![d.nodes[0].id, d.connectors[0].id],
        };
        let whole = again.raster(&d, &view, 1.).unwrap();
        renderer().raster(&base, &view, 1.).unwrap();
        let part = renderer().raster(&d, &view, 1.).unwrap();
        let worst = whole.data().iter().zip(part.data());
        let worst = worst.map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 2, "{name}: {worst}");
    }
    let mut looks = vec![];
    for &(kind, filled, name) in HEADS {
        let mut d = base.clone();
        d.connectors[0].style.end = Head {
            kind,
            filled,
            size: 12.,
        };
        let data = image(&d).take();
        assert!(!looks.contains(&data), "{name}");
        looks.push(data);
    }
}

#[test]
fn rotated_shapes_keep_ports_hits_and_bounds_on_the_picture() {
    let mut d = sample();
    d.nodes[0].label.clear();
    d.nodes[0].style.rotation = 90.;
    // 中心 (150, 120) を軸に、横 100・縦 40 が縦長になる
    assert_eq!(pixel(&d, 150, 80), 0x0000ff);
    assert_eq!(pixel(&d, 110, 120), 0xffffff);
    assert_eq!(geometry::hit(&d, p(150., 80.), 2.), Some(d.nodes[0].id));
    assert_eq!(geometry::hit(&d, p(110., 120.), 2.), None);
    assert!(d.nodes[0].frame().distance_to(rect(130., 70., 40., 100.)) < 1e-9);
    // 右の接続点は下へ回り、直交線は下へ出る
    let start = d.line_end(&d.connectors[0], false);
    assert!(start.distance(p(150., 170.)) < 1e-9);
    d.connectors[0].orthogonal = true;
    let route = router::Router::new(&d).all().remove(0);
    assert!(route.resolved);
    assert!(route.points[1].y > 171. && (route.points[1].x - 150.).abs() < 1e-9);
    // 大きさを変えても、動かしていない側は動かない
    let n = &mut d.nodes[0];
    n.style.rotation = 30.;
    let corner = n.turned(p(100., 100.));
    n.reframe(rect(100., 100., 160., 90.));
    assert!(n.turned(p(n.rect.x, n.rect.y)).distance(corner) < 1e-9);
    // つまみの真上は 0°
    let c = n.rect.center();
    assert_eq!(editing::rotation_to(n, p(c.x, c.y - 50.), None), 0.);
    assert_eq!(
        editing::rotation_to(n, p(c.x + 50., c.y + 3.), Some(15.)),
        90.
    );
}
trait Distance {
    fn distance_to(self, other: Rect) -> f64;
}
impl Distance for Rect {
    fn distance_to(self, o: Rect) -> f64 {
        (self.x - o.x).abs() + (self.y - o.y).abs() + (self.w - o.w).abs() + (self.h - o.h).abs()
    }
}

#[test]
fn flipping_mirrors_rotation_and_pinned_ends() {
    let mut d = sample();
    d.nodes[0].style.rotation = 30.;
    d.connectors[0].style.pins[0] = Some((1, p(1., 0.7)));
    let id = d.nodes[0].id;
    let before = d.line_end(&d.connectors[0], false);
    d.flip(&[id], true);
    assert_eq!(d.nodes[0].style.rotation, -30.);
    let after = d.line_end(&d.connectors[0], false);
    assert!(after.distance(p(300. - before.x, before.y)) < 1e-6);
    // 付け替えると、固定した位置は消える
    d.connectors[0].attach(false, Endpoint::Attached { node: id, side: 0 });
    assert_eq!(d.connectors[0].style.pins[0], None);
}

#[test]
fn wrapped_text_follows_the_width() {
    let mut d = sample();
    let n = &mut d.nodes[0];
    n.label = "aaaa bbbb **cccc**".into();
    let lines = |n: &Node| label::placement(n).block.lines.len();
    assert_eq!(lines(n), 1);
    n.style.wrap = true;
    n.rect.w = 60.;
    let text = |n: &Node| -> Vec<String> {
        let block = label::placement(n).block;
        let line = |l: &label::Laid| l.line.spans.iter().map(|s| s.text.as_str()).collect();
        block.lines.iter().map(line).collect()
    };
    n.font_size = 10.;
    assert_eq!(text(n), ["aaaa bbbb", "cccc"]);
    n.label = "あいうえお、か".into();
    assert_eq!(text(n), ["あいうえ", "お、か"]);
    n.rect.w = 200.;
    assert_eq!(lines(n), 1);
}

#[test]
fn styles_survive_draw_io() {
    let mut d = decorated();
    // 太い矢印の頭の大きさは、矢じりの大きさの代わりに書き出される
    let wide = d.connectors[0].style.wide.take();
    let xml = drawio::export(&d, None).unwrap();
    let back =
        drawio_import::import(xml.as_bytes(), renderer(), &jobs::Control::default()).unwrap();
    assert_eq!(back.pages[0].background, Some(0xfff8e0));
    assert_eq!(back.nodes[0].rect, d.nodes[0].rect);
    let mut style = back.nodes[0].style.clone();
    // 文書のフォントは最も多く使われているものになる
    style.font = d.nodes[0].style.font.clone();
    assert_eq!(style, d.nodes[0].style);
    assert!(back.nodes[1].style.no_fill);
    assert!(back.nodes[1].style.vertical);
    let (a, b) = (&d.connectors[0], &back.connectors[0]);
    assert_eq!((a.style.start, a.style.end), (b.style.start, b.style.end));
    assert_eq!(a.style.dash, b.style.dash);
    assert_eq!(a.style.labels, b.style.labels);
    assert_eq!(a.style.label_place, b.style.label_place);
    assert_eq!(a.style.label_size, b.style.label_size);
    assert_eq!(a.style.label_background, b.style.label_background);
    assert_eq!(a.style.meta, b.style.meta);
    assert!(b.style.underline && b.style.shadow && b.style.opacity == 80);
    let mut thick = d.clone();
    thick.connectors[0].style.wide.clone_from(&wide);
    let xml = drawio::export(&thick, None).unwrap();
    let thick =
        drawio_import::import(xml.as_bytes(), renderer(), &jobs::Control::default()).unwrap();
    assert_eq!(thick.connectors[0].style.wide, wide);
    let ends = |d: &Document| d.line_end(&d.connectors[0], false);
    assert!(ends(&d).distance(ends(&back)) < 1e-3);
    // 既定の破線は、既定の型のまま
    let mut d = sample();
    d.connectors[0].dashed = true;
    d.connectors[0].label = "線".into();
    let xml = drawio::export(&d, None).unwrap();
    let dash: Vec<_> = LINE_DASH.iter().map(f64::to_string).collect();
    assert!(xml.contains(&format!("dashPattern={};", dash.join(" "))));
    let back =
        drawio_import::import(xml.as_bytes(), renderer(), &jobs::Control::default()).unwrap();
    assert_eq!(*back.connectors[0].style, LineStyle::default());
}
/// 影・半透明の重ね合わせは自前の計算なので、Resvg だけで描いた画像と同じ見た目か確かめる。
#[test]
fn faded_shapes_look_the_same_as_plain_resvg() {
    let mut d = Document::default();
    for (i, shape) in [
        Shape::Rectangle,
        Shape::Ellipse,
        Shape::Cylinder,
        Shape::Cloud,
    ]
    .into_iter()
    .enumerate()
    {
        // 隣と重ね、端は画像の外へ出す
        d.add_node(
            shape,
            Point::new(i as f64 * 90. - 30., i as f64 * 25. - 10.),
            None,
        );
        let n = d.nodes.last_mut().unwrap();
        n.fill = 0x40a0e0;
        n.style.shadow = true;
        n.style.opacity = if i % 2 == 0 { 100 } else { 45 };
        n.style.rotation = i as f64 * 20.;
    }
    assert_same_as_plain_resvg(&d, rect(0., 0., 330., 170.));
}
/// グラデーションの色は表から引くので、Resvg だけで描いた画像と同じ見た目か確かめる。
#[test]
fn gradients_look_the_same_as_plain_resvg() {
    let mut d = Document::default();
    for i in 0..10 {
        let shape = [Shape::Rectangle, Shape::Cylinder, Shape::Cloud][i % 3];
        d.add_node(
            shape,
            p((i % 5) as f64 * 140. - 20., (i / 5) as f64 * 110. - 10.),
            None,
        );
        let n = d.nodes.last_mut().unwrap();
        n.fill = 0x2040c0;
        n.style.gradient = Some((0xffcc00, (i % 5) as u8));
        n.style.rotation = if i % 2 == 0 { 0. } else { 35. };
        n.style.fill_opacity = if i < 5 { 100 } else { 60 };
    }
    // 画面より大きく、升目に分けて描く図形
    d.add_node(Shape::Ellipse, p(-50., 230.), None);
    let n = d.nodes.last_mut().unwrap();
    (n.rect.w, n.rect.h) = (900., 400.);
    n.style.gradient = Some((0x00ff80, 4));
    assert_same_as_plain_resvg(&d, rect(0., 0., 700., 560.));
}
/// 書き出しと画面用のどちらの描き方でも、Resvg だけで描いた画像とほぼ同じことを確かめる。
fn assert_same_as_plain_resvg(d: &Document, bounds: Rect) {
    let scale = 1.3;
    for background in [Some(0xffffff), None] {
        let options = Export {
            bounds,
            background,
            grid: false,
            text: false,
            selected: vec![],
        };
        let ours = Renderer::new(None).raster(d, &options, scale).unwrap();
        let tree = resvg::usvg::Tree::from_str(&render::scene(d, &options), &Default::default());
        let mut plain = resvg::tiny_skia::Pixmap::new(ours.width(), ours.height()).unwrap();
        resvg::render(
            &tree.unwrap(),
            resvg::tiny_skia::Transform::from_scale(scale as f32, scale as f32),
            &mut plain.as_mut(),
        );
        let differences = (ours.data().iter().zip(plain.data())).map(|(a, b)| a.abs_diff(*b));
        // 書き出しは色の丸めの違いだけ。画面用は断片ごとに位置の端数をそろえるため、縁の画素が
        // tiny-skia の縁の刻み（1/4 画素）1 つ分まで違い得る
        let far = differences.clone().filter(|d| *d > 3).count();
        let most = differences.max().unwrap();
        let (allowed, limit) = if background.is_some() {
            (0, 3)
        } else {
            (3, 64)
        };
        assert!(
            far * 1000 <= ours.data().len() * allowed && most <= limit,
            "{background:?}: {far} of {} values differ, up to {most}",
            ours.data().len(),
        );
    }
}
/// 既定に戻した書式は、触っていない書式と等しく、保存もされない。
#[test]
fn styles_set_back_to_the_default_equal_untouched_ones() {
    let mut d = Document::default();
    d.add_node(Shape::Rectangle, Point::new(0., 0.), None);
    let before = d.clone();
    d.nodes[0].style.shadow = true;
    assert_ne!(d, before);
    d.nodes[0].style.shadow = false;
    assert_eq!(d, before);
    assert_eq!(
        format::encode(&d).unwrap(),
        format::encode(&before).unwrap()
    );
}

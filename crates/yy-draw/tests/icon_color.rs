use yy_draw::{
    render::{Export, Renderer},
    *,
};

const ICON: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='40' height='40'>\
<rect width='40' height='40' fill='#ff9900'/>\
<rect x='10' y='10' width='20' height='20' fill='#ffffff'/>\
<rect x='0' y='36' width='40' height='4' fill='#cc7a00'/></svg>";

fn icon_doc(color: Option<u32>) -> (Document, Id) {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    d.assets.push(Asset {
        id: 1,
        name: "icon".into(),
        source: String::new(),
        svg: ICON.into(),
    });
    d.next_id = 2;
    let id = d.add_node(Shape::Icon, Point::new(0., 0.), Some(1));
    let n = d.nodes.last_mut().unwrap();
    n.label.clear();
    n.rect.w = 80.;
    n.rect.h = 104.;
    n.icon_color = color;
    (d, id)
}

#[test]
fn main_color_becomes_the_chosen_color_and_white_stays() {
    let svg = tint::recolor(ICON, 0x1d5fbf);
    assert!(svg.contains("#1d5fbf"), "{svg}");
    assert!(svg.contains("#ffffff"));
    assert!(!svg.contains("#ff9900") && !svg.contains("#cc7a00"));
    // 濃い色は選んだ色より暗いまま残る（濃淡を保つ）
    let shade = svg
        .match_indices("fill='#")
        .map(|(i, _)| &svg[i + 7..i + 13])
        .find(|h| !matches!(*h, "1d5fbf" | "ffffff"))
        .unwrap();
    let v = u32::from_str_radix(shade, 16).unwrap();
    let luminance = |c: u32| (c >> 16 & 255) + (c >> 8 & 255) + (c & 255);
    assert!(luminance(v) < luminance(0x1d5fbf), "{shade}");
    assert!((v & 255) > (v >> 16 & 255), "青系になる: {shade}");
}

#[test]
fn line_icons_and_images_without_color_values_are_recolored() {
    let line = "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><path d='M0 0L10 10' stroke='#000000' fill='#ffffff'/></svg>";
    let out = tint::recolor(line, 0xc02020);
    assert!(out.contains("stroke='#c02020'") && out.contains("fill='#ffffff'"));
    // 色の値がない画像は明るさで塗り直す（黒が選んだ色になる）
    let named = "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><rect width='10' height='10' fill='black'/></svg>";
    let out = tint::recolor(named, 0x2a9d4a);
    let pixmap = Renderer::new(None).thumbnail(&out, 10).unwrap();
    let px = pixmap.pixel(5, 5).unwrap();
    assert_eq!((px.red(), px.green(), px.blue()), (0x2a, 0x9d, 0x4a));
}

#[test]
fn colored_icons_render_in_both_paths_and_round_trip() {
    let renderer = Renderer::new(None);
    let options = Export {
        bounds: Rect {
            x: 0.,
            y: 0.,
            w: 80.,
            h: 104.,
        },
        background: Some(0xffffff),
        grid: false,
        text: false,
        selected: vec![],
    };
    let probe = |d: &Document, fast: bool| {
        let image = if fast {
            renderer.raster_flat_icons(d, &options, 1.).unwrap()
        } else {
            renderer.raster(d, &options, 1.).unwrap()
        };
        let r = label::icon_image_rect(&d.nodes[0]);
        let px = image
            .pixel((r.x + 4.) as u32, (r.y + r.h / 2.) as u32)
            .unwrap();
        (px.red(), px.green(), px.blue())
    };
    let (plain, _) = icon_doc(None);
    let (colored, id) = icon_doc(Some(0x1d5fbf));
    assert_eq!(probe(&plain, false), (0xff, 0x99, 0x00));
    assert_eq!(probe(&colored, false), (0x1d, 0x5f, 0xbf));
    // 移動中の高速描画も色ごとに別の画像を使う
    assert_eq!(probe(&plain, true), (0xff, 0x99, 0x00));
    assert_eq!(probe(&colored, true), (0x1d, 0x5f, 0xbf));
    assert_eq!(probe(&plain, true), (0xff, 0x99, 0x00));

    let bytes = format::encode(&colored).unwrap();
    assert_eq!(u16::from_le_bytes([bytes[10], bytes[11]]), 8);
    let back = format::decode(&bytes).unwrap();
    assert_eq!(back.node(id).unwrap().icon_color, Some(0x1d5fbf));
    assert_eq!(back, colored);
    // 色を変えていない文書は従来の版のまま
    let plain_bytes = format::encode(&plain).unwrap();
    assert!(u16::from_le_bytes([plain_bytes[10], plain_bytes[11]]) < 8);

    let mut bad = colored.clone();
    bad.nodes[0].icon_color = Some(0x1000000);
    assert!(bad.validate().is_err());

    let xml = drawio::export(&colored, None).unwrap();
    assert!(!xml.is_empty());
    let encoded = xml
        .split("image=data:image/svg+xml,")
        .nth(1)
        .and_then(|s| s.split(';').next())
        .unwrap();
    use base64::Engine;
    let outer = String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap(),
    )
    .unwrap();
    let inner = outer
        .split("base64,")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap();
    let inner = String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(inner)
            .unwrap(),
    )
    .unwrap();
    assert!(inner.contains("#1d5fbf") && !inner.contains("#ff9900"));
}

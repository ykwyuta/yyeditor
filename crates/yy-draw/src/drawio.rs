//! draw.io（diagrams.net）形式への書き出し。
//!
//! 全ページを非圧縮の `<mxfile>` にする。図形の見た目を保つため、draw.io の標準図形で
//! 同じ形になるもの（矩形・角丸・楕円・ひし形・テキスト・領域枠・接続点）は標準図形にし、
//! それ以外は輪郭をそのまま写したステンシル（`shape=stencil(...)`）にする。反転や吹き出しの
//! しっぽはステンシルに焼き込む。接続線は yydraw の経路をそのまま中間点として書き出し、
//! 接続先の図形と接続位置を保つ。
use crate::{shapes::Command, *};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::HashMap;
use std::fmt::Write;
use std::io::Write as _;

/// 接続線の文字の大きさ（`render` と同じ）。
const CONNECTOR_FONT_SIZE: f64 = 14.;

/// 文書の全ページを draw.io 形式（`.drawio`）の XML にする。`background` は各ページの背景色。
pub fn export(doc: &Document, background: Option<u32>) -> Result<String> {
    doc.validate()?;
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<mxfile host=\"yydraw\" agent=\"yydraw\" type=\"device\">\n",
    );
    for (index, page) in doc.pages.iter().enumerate() {
        let view = if index == doc.active_page {
            None
        } else {
            Some(page_view(doc, page))
        };
        let view = view.as_ref().unwrap_or(doc);
        let _ = write!(
            out,
            "  <diagram id=\"page-{}\" name=\"{}\">\n    <mxGraphModel dx=\"0\" dy=\"0\" grid=\"{}\" gridSize=\"{}\" guides=\"1\" tooltips=\"1\" connect=\"1\" arrows=\"1\" fold=\"1\" page=\"1\" pageScale=\"1\" pageWidth=\"{}\" pageHeight=\"{}\"{} math=\"0\" shadow=\"0\">\n      <root>\n        <mxCell id=\"0\"/>\n",
            index + 1,
            attr(&page.name),
            u8::from(doc.show_grid),
            num(doc.grid),
            num(page.width),
            num(page.height),
            background
                .map(|c| format!(" background=\"{}\"", color(c)))
                .unwrap_or_default(),
        );
        write_cells(&mut out, view);
        out.push_str("      </root>\n    </mxGraphModel>\n  </diagram>\n");
    }
    out.push_str("</mxfile>\n");
    Ok(out)
}

/// 編集中でないページを、経路を求められる文書にする。
fn page_view(doc: &Document, page: &Page) -> Document {
    Document {
        nodes: page.nodes.clone(),
        connectors: page.connectors.clone(),
        assets: doc.assets.clone(),
        font_family: doc.font_family.clone(),
        font_size: doc.font_size,
        grid: doc.grid,
        show_grid: doc.show_grid,
        snap: doc.snap,
        jumps: doc.jumps,
        jump_radius: doc.jump_radius,
        next_id: doc.next_id,
        layers: doc.layers.clone(),
        active_layer: doc.active_layer,
        ..Default::default()
    }
}
/// レイヤーのセルの ID（最初のレイヤーは draw.io の既定の "1"）。
fn layer_cell(doc: &Document, layer: Id) -> String {
    if doc.layer_rank(layer) == 0 {
        "1".into()
    } else {
        format!("layer{layer}")
    }
}

fn write_cells(out: &mut String, doc: &Document) {
    let routes = router::Router::new(doc).all();
    // グループは draw.io のグループ（子の座標はグループの左上から）にする
    let mut groups: HashMap<Id, Rect> = HashMap::new();
    let mut extend = |group: Option<Id>, r: Rect| {
        if let Some(g) = group {
            groups.entry(g).and_modify(|b| *b = b.union(r)).or_insert(r);
        }
    };
    for (c, route) in doc.connectors.iter().zip(&routes) {
        for p in &route.points {
            extend(
                c.group,
                Rect {
                    x: p.x,
                    y: p.y,
                    w: 0.,
                    h: 0.,
                },
            );
        }
    }
    for n in &doc.nodes {
        extend(n.group, n.rect);
    }
    // レイヤーは draw.io のレイヤー（奥から順、非表示は visible="0"）にする
    let layers = if doc.layers.is_empty() {
        vec![Layer::base()]
    } else {
        doc.layers.clone()
    };
    for l in &layers {
        let _ = writeln!(
            out,
            "        <mxCell id=\"{}\" value=\"{}\" parent=\"0\"{}/>",
            layer_cell(doc, l.id),
            attr(&l.name),
            if l.visible { "" } else { " visible=\"0\"" }
        );
    }
    let mut emitted = std::collections::HashSet::new();
    let mut parent = |out: &mut String, group: Option<Id>, layer: Id| -> (String, Point) {
        let Some(g) = group else {
            return (layer_cell(doc, layer), Point::default());
        };
        let r = groups[&g];
        if emitted.insert(g) {
            let _ = writeln!(
                out,
                "        <mxCell id=\"g{g}\" value=\"\" style=\"group;\" vertex=\"1\" connectable=\"0\" parent=\"{}\">\n          <mxGeometry x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" as=\"geometry\"/>\n        </mxCell>",
                layer_cell(doc, layer),
                num(r.x),
                num(r.y),
                num(r.w.max(1.)),
                num(r.h.max(1.)),
            );
        }
        (format!("g{g}"), Point::new(r.x, r.y))
    };
    // yydraw は同じレイヤーの中では接続線を図形の上に描く
    for l in &layers {
        for n in doc.nodes.iter().filter(|n| n.layer == l.id) {
            let (parent, origin) = parent(out, n.group, n.layer);
            write_node(out, doc, n, &parent, origin);
        }
        for (c, route) in doc.connectors.iter().zip(&routes) {
            if c.layer == l.id {
                let (parent, origin) = parent(out, c.group, c.layer);
                write_connector(out, doc, c, &route.points, &parent, origin);
            }
        }
    }
}

fn write_node(out: &mut String, doc: &Document, n: &Node, parent: &str, origin: Point) {
    let r = n.rect;
    let mut style = String::new();
    let mut fill = Some(n.fill);
    let mut stroke = Some(n.stroke);
    match n.shape {
        Shape::Rectangle => style.push_str("rounded=0;"),
        Shape::Rounded => style.push_str("rounded=1;absoluteArcSize=1;arcSize=24;"),
        Shape::Frame => {
            style.push_str("rounded=0;");
            fill = None;
        }
        Shape::Ellipse => style.push_str("ellipse;"),
        Shape::Diamond => style.push_str("rhombus;"),
        Shape::Text => {
            style.push_str("text;");
            fill = None;
            stroke = None;
        }
        Shape::Junction => {
            style.push_str("ellipse;aspect=fixed;");
            fill = Some(TEXT_COLOR);
            stroke = None;
        }
        Shape::Icon => {
            fill = None;
            stroke = None;
            if let Some(a) = doc.assets.iter().find(|a| Some(a.id) == n.asset) {
                let _ = write!(
                    style,
                    "shape=image;imageAspect=0;image=data:image/svg+xml,{};",
                    STANDARD.encode(icon_svg(n, a).as_bytes())
                );
            }
        }
        _ => {
            let _ = write!(style, "shape=stencil({});", stencil(n));
        }
    }
    let _ = write!(
        style,
        "fillColor={};strokeColor={};strokeWidth={};",
        fill.map_or("none".into(), color),
        stroke.map_or("none".into(), color),
        num(n.line_width),
    );
    // 文字は yydraw と同じ範囲・基準に置く（外側の文字は負の余白で図形の外へ出す）
    let placement = label::placement(n);
    let (text, anchor, pad) = (placement.area, placement.anchor, placement.pad);
    let side = |aligned: bool| if aligned { pad } else { 0. };
    let (value, html) = label_value(&n.label, n.text.markdown);
    let _ = write!(
        style,
        "html={html};whiteSpace=nowrap;align={};verticalAlign={};fontFamily={};fontSize={};fontColor={};spacing=0;spacingLeft={};spacingTop={};spacingRight={};spacingBottom={};",
        ["left", "center", "right"][(anchor.horizontal() + 1) as usize],
        ["top", "middle", "bottom"][(anchor.vertical() + 1) as usize],
        style_value(&doc.font_family),
        num(n.font_size),
        color(n.text.color),
        num(text.x - r.x + side(anchor.horizontal() < 0)),
        num(text.y - r.y + side(anchor.vertical() < 0)),
        num(r.x + r.w - text.x - text.w + side(anchor.horizontal() > 0)),
        num(r.y + r.h - text.y - text.h + side(anchor.vertical() > 0)),
    );
    if n.locked {
        style.push_str("locked=1;");
    }
    let _ = writeln!(
        out,
        "        <mxCell id=\"n{}\" value=\"{}\" style=\"{}\" vertex=\"1\" parent=\"{parent}\">\n          <mxGeometry x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" as=\"geometry\"/>\n        </mxCell>",
        n.id,
        attr(&value),
        attr(&style),
        num(r.x - origin.x),
        num(r.y - origin.y),
        num(r.w),
        num(r.h),
    );
}

fn write_connector(
    out: &mut String,
    doc: &Document,
    c: &Connector,
    points: &[Point],
    parent: &str,
    origin: Point,
) {
    let mut style = String::from("edgeStyle=none;");
    let _ = write!(
        style,
        "endArrow={};startArrow={};endFill=1;startFill=1;endSize=8;startSize=8;",
        if c.arrow_end { "block" } else { "none" },
        if c.arrow_start { "block" } else { "none" },
    );
    let _ = write!(
        style,
        "strokeColor={};strokeWidth={};",
        color(c.color),
        num(c.width)
    );
    if c.dashed {
        style.push_str("dashed=1;dashPattern=6 4;fixDash=1;");
    }
    if c.corner_radius > 0. {
        let _ = write!(style, "rounded=1;arcSize={};", num(c.corner_radius * 2.));
    } else {
        style.push_str("rounded=0;");
    }
    if doc.jumps && c.jump != Jump::Never {
        let _ = write!(
            style,
            "jumpStyle=arc;jumpSize={};",
            num(doc.jump_radius * 2.)
        );
    }
    let (value, html) = label_value(&c.label, c.text.markdown);
    let _ = write!(
        style,
        "html={html};fontFamily={};fontSize={};fontColor={};labelBackgroundColor=none;",
        style_value(&doc.font_family),
        num(CONNECTOR_FONT_SIZE),
        color(c.text.color),
    );
    let mut ends = String::new();
    for (end, prefix, key, point) in [
        (c.start, "exit", "source", points.first()),
        (c.end, "entry", "target", points.last()),
    ] {
        if let Endpoint::Attached { node, .. } = end
            && let (Some(n), Some(p)) = (doc.node(node), point)
        {
            // 経路の端を、接続先の図形の中の位置として固定する
            let _ = write!(
                style,
                "{prefix}X={};{prefix}Y={};{prefix}Dx=0;{prefix}Dy=0;{prefix}Perimeter=0;",
                ratio((p.x - n.rect.x) / n.rect.w),
                ratio((p.y - n.rect.y) / n.rect.h),
            );
            let _ = write!(ends, " {key}=\"n{node}\"");
        }
    }
    let local = |p: Point| Point::new(p.x - origin.x, p.y - origin.y);
    let mut geometry = String::new();
    let start = points.first().copied().unwrap_or(doc.endpoint(c.start));
    let end = points.last().copied().unwrap_or(doc.endpoint(c.end));
    for (p, name) in [(start, "sourcePoint"), (end, "targetPoint")] {
        let p = local(p);
        let _ = write!(
            geometry,
            "\n            <mxPoint x=\"{}\" y=\"{}\" as=\"{name}\"/>",
            num(p.x),
            num(p.y)
        );
    }
    if points.len() > 2 {
        geometry.push_str("\n            <Array as=\"points\">");
        for p in &points[1..points.len() - 1] {
            let p = local(*p);
            let _ = write!(
                geometry,
                "\n              <mxPoint x=\"{}\" y=\"{}\"/>",
                num(p.x),
                num(p.y)
            );
        }
        geometry.push_str("\n            </Array>");
    }
    if !c.label.is_empty() && points.len() > 1 {
        // yydraw は経路の中ほどの点の少し上に文字を置く。draw.io は経路の長さの中点に
        // 置くため、その差をずらし量にする。
        let anchor = points[points.len() / 2];
        let middle = midpoint(points);
        let _ = write!(
            geometry,
            "\n            <mxPoint x=\"{}\" y=\"{}\" as=\"offset\"/>",
            num(anchor.x - middle.x),
            num(anchor.y - 18. - middle.y)
        );
    }
    let _ = writeln!(
        out,
        "        <mxCell id=\"e{}\" value=\"{}\" style=\"{}\" edge=\"1\" parent=\"{parent}\"{ends}>\n          <mxGeometry relative=\"1\" as=\"geometry\">{geometry}\n          </mxGeometry>\n        </mxCell>",
        c.id,
        attr(&value),
        attr(&style),
    );
}

/// 折れ線の長さの中点。
fn midpoint(points: &[Point]) -> Point {
    let total: f64 = points.windows(2).map(|w| w[0].distance(w[1])).sum();
    let mut rest = total / 2.;
    for w in points.windows(2) {
        let l = w[0].distance(w[1]);
        if l >= rest && l > 0. {
            let t = rest / l;
            return Point::new(
                w[0].x + (w[1].x - w[0].x) * t,
                w[0].y + (w[1].y - w[0].y) * t,
            );
        }
        rest -= l;
    }
    points.last().copied().unwrap_or_default()
}

/// 表示する文字と、HTML として解釈させるか。書式のない文字はそのまま渡す。
fn label_value(text: &str, markdown: bool) -> (String, u8) {
    let plain = label::parse(text, markdown).iter().all(|l| {
        l.kind == label::Kind::Text
            && l.indent == 0.
            && l.spans.iter().all(|s| {
                *s == label::Span {
                    text: s.text.clone(),
                    ..Default::default()
                }
            })
    });
    if plain {
        (text.to_owned(), 0)
    } else {
        (label::html(text, markdown), 1)
    }
}

/// アイコンを、名前の欄を空けた位置に置いた SVG（反転も含める）。
fn icon_svg(n: &Node, a: &Asset) -> String {
    let (w, h) = (n.rect.w, n.rect.h);
    let image = label::icon_image_rect(n);
    let encoded = STANDARD.encode(crate::tint::icon_svg(n, a).as_bytes());
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" preserveAspectRatio=\"none\"><g transform=\"translate({} {}) scale({} {}) translate({} {})\"><image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"xMidYMid meet\" href=\"data:image/svg+xml;base64,{encoded}\" xlink:href=\"data:image/svg+xml;base64,{encoded}\"/></g></svg>",
        w / 2.,
        h / 2.,
        if n.flip_h { -1 } else { 1 },
        if n.flip_v { -1 } else { 1 },
        -w / 2.,
        -h / 2.,
        image.x - n.rect.x,
        image.y - n.rect.y,
        image.w,
        image.h,
    )
}

#[derive(Clone, Copy)]
enum Segment {
    Line(Point),
    Quad(Point, Point),
    Cubic(Point, Point, Point),
}
impl Segment {
    fn end(self) -> Point {
        match self {
            Self::Line(p) | Self::Quad(_, p) | Self::Cubic(_, _, p) => p,
        }
    }
}
#[derive(Clone)]
struct Subpath {
    start: Point,
    segments: Vec<Segment>,
    closed: bool,
}
impl Subpath {
    fn new(start: Point) -> Self {
        Self {
            start,
            segments: vec![],
            closed: false,
        }
    }
    /// 曲線を細かい線分にした点列。
    fn flatten(&self) -> Vec<Point> {
        let mut out = vec![self.start];
        let mut a = self.start;
        for s in &self.segments {
            match *s {
                Segment::Line(p) => out.push(p),
                Segment::Quad(b, c) => out.extend((1..=16).map(|i| {
                    let t = f64::from(i) / 16.;
                    let s = 1. - t;
                    Point::new(
                        s * s * a.x + 2. * s * t * b.x + t * t * c.x,
                        s * s * a.y + 2. * s * t * b.y + t * t * c.y,
                    )
                })),
                Segment::Cubic(b, c, d) => out.extend((1..=16).map(|i| {
                    let t = f64::from(i) / 16.;
                    let s = 1. - t;
                    Point::new(
                        s * s * s * a.x
                            + 3. * s * s * t * b.x
                            + 3. * s * t * t * c.x
                            + t * t * t * d.x,
                        s * s * s * a.y
                            + 3. * s * s * t * b.y
                            + 3. * s * t * t * c.y
                            + t * t * t * d.y,
                    )
                })),
            }
            a = s.end();
        }
        out
    }
    fn reverse(&self) -> Self {
        let mut points = vec![self.start];
        points.extend(self.segments.iter().map(|s| s.end()));
        let mut out = Self::new(*points.last().unwrap());
        out.closed = self.closed;
        for (i, s) in self.segments.iter().enumerate().rev() {
            let to = points[i];
            out.segments.push(match *s {
                Segment::Line(_) => Segment::Line(to),
                Segment::Quad(b, _) => Segment::Quad(b, to),
                Segment::Cubic(b, c, _) => Segment::Cubic(c, b, to),
            });
        }
        out
    }
}
fn signed_area(points: &[Point]) -> f64 {
    points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| a.x * b.y - b.x * a.y)
        .sum::<f64>()
        / 2.
}
fn inside(points: &[Point], p: Point) -> bool {
    let mut inside = false;
    for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
    }
    inside
}
/// draw.io のステンシルは非ゼロ規則で塗るため、yydraw の偶奇規則と同じ穴になるよう、
/// 入れ子の深さが奇数の輪郭を逆向きにする。
fn even_odd(paths: Vec<Subpath>) -> Vec<Subpath> {
    let flat: Vec<_> = paths.iter().map(Subpath::flatten).collect();
    paths
        .iter()
        .enumerate()
        .map(|(i, p)| {
            if !p.closed || flat[i].len() < 3 {
                return p.clone();
            }
            let depth = flat
                .iter()
                .enumerate()
                .filter(|(j, f)| *j != i && paths[*j].closed && inside(f, flat[i][0]))
                .count();
            let positive = signed_area(&flat[i]) > 0.;
            if positive == (depth % 2 == 0) {
                p.clone()
            } else {
                p.reverse()
            }
        })
        .collect()
}

/// `shapes::Path` を、図形の左上を原点にした座標の部分経路にする。
fn from_path(path: &shapes::Path, w: f64, h: f64) -> Vec<Subpath> {
    let map = |p: Point| Point::new(p.x * w / 100., p.y * h / 100.);
    let mut out: Vec<Subpath> = vec![];
    let mut current: Option<Subpath> = None;
    let push = |current: &mut Option<Subpath>, out: &mut Vec<Subpath>, s: Segment| {
        let sub = current.get_or_insert_with(|| {
            Subpath::new(out.last().map_or(Point::default(), |p: &Subpath| p.start))
        });
        sub.segments.push(s);
    };
    for command in path.commands() {
        match *command {
            Command::Move(p) => {
                out.extend(current.take());
                current = Some(Subpath::new(map(p)));
            }
            Command::Line(p) => push(&mut current, &mut out, Segment::Line(map(p))),
            Command::Quad(a, b) => push(&mut current, &mut out, Segment::Quad(map(a), map(b))),
            Command::Cubic(a, b, c) => push(
                &mut current,
                &mut out,
                Segment::Cubic(map(a), map(b), map(c)),
            ),
            Command::Close => {
                if let Some(mut sub) = current.take() {
                    sub.closed = true;
                    out.push(sub);
                }
            }
        }
    }
    out.extend(current);
    out
}

fn ellipse(cx: f64, cy: f64, rx: f64, ry: f64) -> Subpath {
    let k = 0.5522847498307936;
    let p = Point::new;
    let mut s = Subpath::new(p(cx + rx, cy));
    s.segments = vec![
        Segment::Cubic(
            p(cx + rx, cy + ry * k),
            p(cx + rx * k, cy + ry),
            p(cx, cy + ry),
        ),
        Segment::Cubic(
            p(cx - rx * k, cy + ry),
            p(cx - rx, cy + ry * k),
            p(cx - rx, cy),
        ),
        Segment::Cubic(
            p(cx - rx, cy - ry * k),
            p(cx - rx * k, cy - ry),
            p(cx, cy - ry),
        ),
        Segment::Cubic(
            p(cx + rx * k, cy - ry),
            p(cx + rx, cy - ry * k),
            p(cx + rx, cy),
        ),
    ];
    s.closed = true;
    s
}

/// 塗りと線を描く部分、または線だけを描く部分。
struct Part {
    paths: Vec<Subpath>,
    fill: bool,
}

/// yydraw の標準図形のうち draw.io に同じ形がないもの、と拡張図形の輪郭（反転済み）。
fn parts(n: &Node) -> Vec<Part> {
    let (w, h) = (n.rect.w, n.rect.h);
    let p = Point::new;
    let closed = |start: Point, segments: Vec<Segment>| Subpath {
        start,
        segments,
        closed: true,
    };
    let mut parts = match n.shape {
        Shape::Triangle => vec![Part {
            paths: vec![closed(
                p(w / 2., 0.),
                vec![Segment::Line(p(w, h)), Segment::Line(p(0., h))],
            )],
            fill: true,
        }],
        Shape::Cloud => {
            // render と同じ雲（100×80 の座標）
            let s = |x: f64, y: f64| p(x * w / 100., y * h / 80.);
            vec![Part {
                paths: vec![closed(
                    s(18., 65.),
                    vec![
                        Segment::Cubic(s(-5., 65.), s(-5., 30.), s(18., 30.)),
                        Segment::Cubic(s(12., 0.), s(55., -8.), s(62., 15.)),
                        Segment::Cubic(s(88., 0.), s(105., 25.), s(90., 38.)),
                        Segment::Cubic(s(115., 55.), s(96., 80.), s(78., 70.)),
                        Segment::Line(s(20., 70.)),
                    ],
                )],
                fill: true,
            }]
        }
        Shape::Cylinder => {
            let ry = (h / 6.).min(w / 4.);
            let k = 0.5522847498307936;
            let rx = w / 2.;
            vec![
                Part {
                    paths: vec![closed(
                        p(0., ry),
                        vec![
                            Segment::Line(p(0., h - ry)),
                            Segment::Cubic(p(0., h - ry + ry * k), p(rx - rx * k, h), p(rx, h)),
                            Segment::Cubic(p(rx + rx * k, h), p(w, h - ry + ry * k), p(w, h - ry)),
                            Segment::Line(p(w, ry)),
                        ],
                    )],
                    fill: true,
                },
                Part {
                    paths: vec![ellipse(rx, ry, rx, ry)],
                    fill: true,
                },
            ]
        }
        _ => {
            // 拡張図形は反転・しっぽを反映済みの輪郭を使う
            let g = shapes::node_geometry(n).expect("extended shape geometry");
            return vec![
                Part {
                    paths: even_odd(from_path(&g.outline, w, h)),
                    fill: true,
                },
                Part {
                    paths: from_path(&g.detail, w, h),
                    fill: false,
                },
            ];
        }
    };
    if n.flip_h || n.flip_v {
        let f = |q: Point| {
            p(
                if n.flip_h { w - q.x } else { q.x },
                if n.flip_v { h - q.y } else { q.y },
            )
        };
        for part in &mut parts {
            for path in &mut part.paths {
                path.start = f(path.start);
                for s in &mut path.segments {
                    *s = match *s {
                        Segment::Line(a) => Segment::Line(f(a)),
                        Segment::Quad(a, b) => Segment::Quad(f(a), f(b)),
                        Segment::Cubic(a, b, c) => Segment::Cubic(f(a), f(b), f(c)),
                    };
                }
            }
        }
    }
    parts
}

fn stencil_path(out: &mut String, paths: &[Subpath]) {
    out.push_str("<path>");
    for path in paths {
        let _ = write!(
            out,
            "<move x=\"{}\" y=\"{}\"/>",
            num(path.start.x),
            num(path.start.y)
        );
        for s in &path.segments {
            let _ = match *s {
                Segment::Line(a) => write!(out, "<line x=\"{}\" y=\"{}\"/>", num(a.x), num(a.y)),
                Segment::Quad(a, b) => write!(
                    out,
                    "<quad x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"/>",
                    num(a.x),
                    num(a.y),
                    num(b.x),
                    num(b.y)
                ),
                Segment::Cubic(a, b, c) => write!(
                    out,
                    "<curve x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" x3=\"{}\" y3=\"{}\"/>",
                    num(a.x),
                    num(a.y),
                    num(b.x),
                    num(b.y),
                    num(c.x),
                    num(c.y)
                ),
            };
        }
        if path.closed {
            out.push_str("<close/>");
        }
    }
    out.push_str("</path>");
}

/// 図形のステンシル XML（圧縮前）。座標は図形の大きさそのもので、draw.io で拡大縮小できる。
pub fn stencil_xml(n: &Node) -> String {
    let parts: Vec<_> = parts(n)
        .into_iter()
        .filter(|p| !p.paths.is_empty())
        .collect();
    let mut out = format!(
        "<shape w=\"{}\" h=\"{}\" aspect=\"variable\" strokewidth=\"inherit\">",
        num(n.rect.w),
        num(n.rect.h)
    );
    let mut rest = parts.iter();
    if let Some(first) = parts.first().filter(|p| p.fill) {
        rest.next();
        out.push_str("<background>");
        stencil_path(&mut out, &first.paths);
        out.push_str("</background><foreground><fillstroke/>");
    } else {
        out.push_str("<foreground>");
    }
    for part in rest {
        stencil_path(&mut out, &part.paths);
        out.push_str(if part.fill {
            "<fillstroke/>"
        } else {
            "<stroke/>"
        });
    }
    out.push_str("</foreground></shape>");
    out
}

/// draw.io の `Graph.compress` と同じ形（URI 符号化 → raw deflate → Base64）。
fn stencil(n: &Node) -> String {
    compress(&stencil_xml(n))
}
pub fn compress(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            encoded.push(b as char);
        } else {
            let _ = write!(encoded, "%{b:02X}");
        }
    }
    let mut deflate =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    deflate
        .write_all(encoded.as_bytes())
        .expect("deflate into memory");
    STANDARD.encode(deflate.finish().expect("deflate into memory"))
}

/// 座標（1/10000 単位まで）。
fn num(v: f64) -> String {
    rounded(v, 1e4)
}
/// 図形の中の位置の比率（大きな図形でも位置がずれないよう細かくする）。
fn ratio(v: f64) -> String {
    rounded(v, 1e8)
}
fn rounded(v: f64, scale: f64) -> String {
    let r = (v * scale).round() / scale;
    if r == 0. { "0".into() } else { format!("{r}") }
}
fn color(c: u32) -> String {
    format!("#{:06x}", c & 0xffffff)
}
/// スタイルの値に使えない区切り文字を除く。
fn style_value(s: &str) -> String {
    s.chars().filter(|c| !matches!(c, ';' | '=')).collect()
}
/// XML の属性値。改行・タブは文字参照にして保つ。
fn attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#xa;"),
            '\t' => out.push_str("&#x9;"),
            '\r' => {}
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

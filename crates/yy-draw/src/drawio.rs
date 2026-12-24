//! draw.io（diagrams.net）形式への書き出し。
//!
//! 全ページを非圧縮の `<mxfile>` にする。図形の見た目を保つため、draw.io の標準図形で
//! 同じ形になるもの（矩形・角丸・楕円・ひし形・テキスト・領域枠・接続点）は標準図形にし、
//! それ以外は輪郭をそのまま写したステンシル（`shape=stencil(...)`）にする。反転や吹き出しの
//! しっぽはステンシルに焼き込む。接続線は yydraw の経路をそのまま中間点として書き出し、
//! 接続先の図形と接続位置を保つ。直交・曲線の線は、読み戻すときのために元の線の種類と
//! 途中点を `yyRoute`・`yyPoints`（draw.io は使わない値）にも書く。グループ・容器は入れ子の
//! 親子のセルにする。読み込みは `drawio_import`。
use crate::{shapes::Command, *};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::io::{Read, Write as _};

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
            Some(page_view(doc, index))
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
            page.background
                .or(background)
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
fn page_view(doc: &Document, index: usize) -> Document {
    let page = &doc.pages[index];
    let (layers, active_layer) = doc.page_layers(index);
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
        layers: layers.to_vec(),
        active_layer,
        groups: doc.groups.clone(),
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

/// 書き出し中のページのセル。
struct Cells<'a> {
    doc: &'a Document,
    tree: nesting::Tree,
    nodes: HashMap<Id, &'a Node>,
    /// ふつうのグループの範囲（中の容器の中身は含まない）。
    bounds: HashMap<Id, Rect>,
    /// 1 つのセルにまとめる、見出しのある枠の帯。
    bands: HashMap<Id, &'a Node>,
    /// `bands` の帯。
    hidden: HashSet<Id>,
    /// `bands` の枠と帯のグループ。
    merged: HashSet<Id>,
    emitted: HashSet<Id>,
}
impl<'a> Cells<'a> {
    fn new(doc: &'a Document, routes: &[router::Route]) -> Self {
        let tree = doc.tree();
        let mut bounds: HashMap<Id, Rect> = HashMap::new();
        let mut members: HashMap<Id, Vec<Id>> = HashMap::new();
        let points = |r: &router::Route| {
            let point = |p: &Point| Rect {
                x: p.x,
                y: p.y,
                w: 0.,
                h: 0.,
            };
            r.points.iter().map(point).reduce(Rect::union)
        };
        let lines = (doc.connectors.iter().zip(routes))
            .filter_map(|(c, route)| Some((c.id, c.group, points(route)?)));
        for (id, group, r) in (doc.nodes.iter().map(|n| (n.id, n.group, n.rect))).chain(lines) {
            if let Some(g) = group {
                members.entry(g).or_default().push(id);
            }
            for g in tree.chain(group) {
                if doc.groups.get(&g).is_some_and(|i| i.head.is_some()) {
                    break;
                }
                bounds.entry(g).and_modify(|b| *b = b.union(r)).or_insert(r);
            }
        }
        let nodes: HashMap<Id, &Node> = doc.nodes.iter().map(|n| (n.id, n)).collect();
        let targets: HashSet<Id> = (doc.connectors.iter())
            .flat_map(|c| [c.start, c.end])
            .filter_map(Endpoint::target)
            .collect();
        let parents: HashSet<Id> = doc.groups.values().filter_map(|i| i.parent).collect();
        let (mut bands, mut merged) = (HashMap::new(), HashSet::new());
        for head in doc.groups.values().filter_map(|i| nodes.get(&i.head?)) {
            let Some(g) = head.group.filter(|g| !parents.contains(g)) else {
                continue;
            };
            if let [a, b] = members[&g].as_slice()
                && let Some(band) = nodes.get(if *a == head.id { b } else { a })
                && !targets.contains(&band.id)
                && doc.groups.get(&g).is_none_or(|i| i.head.is_none())
                && tree.container(band.id).is_none()
                && is_swimlane(head, band)
            {
                bands.insert(head.id, *band);
                merged.insert(g);
            }
        }
        Self {
            doc,
            tree,
            nodes,
            bounds,
            hidden: bands.values().map(|b| b.id).collect(),
            bands,
            merged,
            emitted: HashSet::new(),
        }
    }
    /// グループのセル（なければ書く）と、子の座標の原点。
    fn parent(&mut self, out: &mut String, group: Option<Id>, layer: Id) -> (String, Point) {
        let Some(g) = group else {
            return (layer_cell(self.doc, layer), Point::default());
        };
        let head = self.doc.groups.get(&g).and_then(|i| i.head);
        if let Some(head) = head.and_then(|h| self.nodes.get(&h).copied()) {
            self.node(out, head);
            return (
                format!("n{}", head.id),
                Point::new(head.rect.x, head.rect.y),
            );
        }
        let outer = self.tree.chain(group).nth(1);
        if self.merged.contains(&g) {
            return self.parent(out, outer, layer);
        }
        let r = self.bounds[&g];
        if self.emitted.insert(g) {
            let (parent, origin) = self.parent(out, outer, layer);
            let _ = writeln!(
                out,
                "        <mxCell id=\"g{g}\" value=\"\" style=\"group;\" vertex=\"1\" connectable=\"0\" parent=\"{parent}\">\n          <mxGeometry x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" as=\"geometry\"/>\n        </mxCell>",
                num(r.x - origin.x),
                num(r.y - origin.y),
                num(r.w.max(1.)),
                num(r.h.max(1.)),
            );
        }
        (format!("g{g}"), Point::new(r.x, r.y))
    }
    fn node(&mut self, out: &mut String, n: &Node) {
        if self.hidden.contains(&n.id) || !self.emitted.insert(n.id) {
            return;
        }
        let (parent, origin) = self.parent(out, n.group, n.layer);
        let container = (self.tree.container(n.id)).and_then(|g| self.doc.groups.get(&g));
        let band = self.bands.get(&n.id).copied();
        write_node(out, self.doc, n, (&parent, origin), container, band);
    }
}
/// 枠と帯が、draw.io の見出しのある枠（swimlane）と同じ形か。
fn is_swimlane(frame: &Node, band: &Node) -> bool {
    let (r, b) = (frame.rect, band.rect);
    let same = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let plain = NodeStyle {
        rotation: 0.,
        opacity: band.style.opacity,
        fill_opacity: band.style.fill_opacity,
        stroke_opacity: band.style.stroke_opacity,
        no_stroke: band.style.no_stroke,
        dash: band.style.dash.clone(),
        ..Default::default()
    };
    let own = NodeStyle {
        meta: Meta::default(),
        shadow: false,
        font: String::new(),
        underline: false,
        wrap: false,
        vertical: false,
        padding: [0.; 4],
        ..(*frame.style).clone()
    };
    matches!(frame.shape, Shape::Rectangle | Shape::Frame)
        && matches!(band.shape, Shape::Rectangle | Shape::Frame)
        && frame.label.is_empty()
        && own == plain
        && band.style.rotation == 0.
        && band.style.meta == Meta::default()
        && !band.style.shadow
        && !band.style.no_fill
        && (frame.stroke, frame.line_width, frame.locked, frame.layer)
            == (band.stroke, band.line_width, band.locked, band.layer)
        && same(r.x, b.x)
        && same(r.y, b.y)
        && if band.style.vertical {
            same(r.h, b.h) && b.w <= r.w
        } else {
            same(r.w, b.w) && b.h <= r.h
        }
}

fn write_cells(out: &mut String, doc: &Document) {
    let routes = router::Router::new(doc).all();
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
    // グループと容器は draw.io の親子（子の座標は親の左上から）にする
    let mut cells = Cells::new(doc, &routes);
    // 折りたたんだ容器の中につないだ線は、見えているとおりの経路を渡す
    let shown = doc.shown();
    let outer: HashMap<Id, Vec<Point>> = if shown.connectors.len() == doc.connectors.len()
        && doc.groups.values().all(|g| !g.folded)
    {
        HashMap::new()
    } else {
        let own: HashMap<Id, &Connector> = doc.connectors.iter().map(|c| (c.id, c)).collect();
        let router = router::Router::new(&shown);
        let first: HashMap<Id, &router::Route> =
            (doc.connectors.iter().map(|c| c.id).zip(&routes)).collect();
        (shown.connectors.iter())
            .filter(|c| c.curved || c.orthogonal)
            .filter_map(|c| {
                let o = own.get(&c.id)?;
                if (o.start, o.end) == (c.start, c.end) {
                    return None;
                }
                // draw.io は、中の図形での割合の位置を容器の縁に当てはめる
                let mut c = c.clone();
                c.style.pins = o.style.pins;
                for (end, inner) in [(&mut c.start, o.start), (&mut c.end, o.end)] {
                    if let (Endpoint::Attached { side, .. }, Endpoint::Attached { side: own, .. }) =
                        (end, inner)
                    {
                        *side = own;
                    }
                }
                Some(c)
            })
            .map(|c| {
                let route = router.route(&c);
                let points = if c.curved && c.style.pull && !route.curve.is_empty() {
                    geometry::pulled_controls(&route.curve)
                } else {
                    route.points
                };
                // 端の位置は、開いたときにつながる図形のもの
                let mut points = points;
                let own = &first[&c.id].points;
                if let (Some(a), Some(b)) = (own.first(), own.last()) {
                    points.insert(0, *a);
                    points.push(*b);
                }
                (c.id, points)
            })
            .collect()
    };
    // yydraw は同じレイヤーの中では接続線を図形の上に描く
    for l in &layers {
        for n in doc.nodes.iter().filter(|n| n.layer == l.id) {
            cells.node(out, n);
        }
        for (c, route) in doc.connectors.iter().zip(&routes) {
            if c.layer == l.id {
                let (parent, origin) = cells.parent(out, c.group, c.layer);
                // 引かれて曲がる線は、曲線でなく曲がりを決める点を渡す
                let controls;
                let folded = outer.get(&c.id);
                let points = if let Some(points) = folded {
                    points
                } else if c.curved && c.style.pull && !route.curve.is_empty() {
                    controls = geometry::pulled_controls(&route.curve);
                    &controls
                } else {
                    &route.points
                };
                write_connector(out, doc, c, points, folded.is_some(), &parent, origin);
            }
        }
    }
}

fn write_node(
    out: &mut String,
    doc: &Document,
    n: &Node,
    (parent, origin): (&str, Point),
    container: Option<&GroupInfo>,
    band: Option<&Node>,
) {
    // 見出しのある枠は、帯の色・文字に枠の範囲を付けて 1 つの図形にする
    let frame = n;
    let n = band.unwrap_or(n);
    let r = n.rect;
    let mut style = String::new();
    let mut fill = Some(n.fill);
    let mut stroke = Some(n.stroke);
    match n.shape {
        _ if !n.style.picture.is_empty() && !n.style.picture.contains(';') => {
            let _ = write!(
                style,
                "shape=image;imageAspect=0;image={};",
                n.style.picture
            );
            if matches!(n.shape, Shape::Text | Shape::Frame) {
                fill = None;
            }
        }
        Shape::Rectangle | Shape::Frame if band.is_some() => {
            let size = if n.style.vertical { r.w } else { r.h };
            let _ = write!(style, "swimlane;startSize={};", num(size));
            if frame.shape == Shape::Rectangle {
                let _ = write!(style, "swimlaneFillColor={};", color(frame.fill));
            }
            if n.shape == Shape::Frame {
                fill = None;
            }
            if !n.style.underline {
                style.push_str("fontStyle=0;");
            }
        }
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
            let asset = doc.assets.iter().find(|a| Some(a.id) == n.asset);
            let outline = asset.filter(|_| n.style.outline).and_then(asset_stencil);
            if let Some(stencil) = outline {
                // 図形の輪郭は、draw.io でも色を変えられるステンシルにする
                let _ = write!(
                    style,
                    "shape=stencil({});flipH={};flipV={};",
                    compress(&stencil),
                    u8::from(n.flip_h),
                    u8::from(n.flip_v)
                );
            } else if let Some(a) = asset {
                fill = None;
                stroke = None;
                let _ = write!(
                    style,
                    "shape=image;imageAspect=0;image=data:image/svg+xml,{};",
                    STANDARD.encode(icon_svg(n, a).as_bytes())
                );
            } else {
                fill = None;
                stroke = None;
            }
        }
        _ => {
            let _ = write!(style, "shape=stencil({});", stencil(n));
        }
    }
    fill = fill.filter(|_| !n.style.no_fill);
    stroke = stroke.filter(|_| !n.style.no_stroke);
    let _ = write!(
        style,
        "fillColor={};strokeColor={};strokeWidth={};",
        fill.map_or("none".into(), color),
        stroke.map_or("none".into(), color),
        num(n.line_width),
    );
    // 文字は yydraw と同じ範囲・基準に置く（外側の文字は負の余白で図形の外へ出す）
    let placement = label::placement(n);
    // 縦向きの文字の余白は、文字と一緒に回した枠から測る
    let r = if placement.vertical {
        let c = r.center();
        Rect {
            x: c.x - r.h / 2.,
            y: c.y - r.w / 2.,
            w: r.h,
            h: r.w,
        }
    } else {
        r
    };
    let (text, anchor, pad) = (placement.area, placement.anchor, placement.pad);
    let side = |aligned: bool| if aligned { pad } else { 0. };
    let (value, html) = label_value(&n.label, n.text.markdown, n.style.wrap);
    let _ = write!(
        style,
        "html={html};whiteSpace={};align={};verticalAlign={};fontFamily={};fontSize={};fontColor={};spacing=0;spacingLeft={};spacingTop={};spacingRight={};spacingBottom={};",
        if n.style.wrap { "wrap" } else { "nowrap" },
        ["left", "center", "right"][(anchor.horizontal() + 1) as usize],
        ["top", "middle", "bottom"][(anchor.vertical() + 1) as usize],
        font_value(&n.style.font, doc),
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
    node_style(&mut style, n);
    if band.is_some() && frame.style.shadow {
        style.push_str("shadow=1;");
    }
    let mut folded = "";
    let mut bounds = String::from("/>");
    if let Some(info) = container {
        if band.is_none() {
            style.push_str("container=1;collapsible=1;recursiveResize=0;");
        }
        if info.folded {
            folded = " collapsed=\"1\"";
        }
        if let Some((_, r)) = info.other.iter().find(|(id, _)| *id == frame.id) {
            bounds = format!(
                ">\n            <mxRectangle width=\"{}\" height=\"{}\" as=\"alternateBounds\"/>\n          </mxGeometry>",
                num(r.w),
                num(r.h)
            );
        }
    }
    let r = frame.rect;
    let (open, close) = cell(&format!("n{}", frame.id), &value, &frame.style.meta);
    let _ = writeln!(
        out,
        "        {open} style=\"{}\" vertex=\"1\"{folded} parent=\"{parent}\">\n          <mxGeometry x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" as=\"geometry\"{bounds}\n        </mxCell>{close}",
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
    folded: bool,
    parent: &str,
    origin: Point,
) {
    let mut style = String::from("edgeStyle=none;");
    if folded {
        style.push_str("yyFolded=1;");
    }
    let look = &c.style;
    if let Some(w) = &look.wide {
        let _ = write!(
            style,
            "shape=flexArrow;width={};startWidth={};endWidth={};fillColor={};",
            num(w.width),
            num(w.heads[0].1),
            num(w.heads[1].1),
            w.fill.map_or("none".into(), color),
        );
    } else if look.double {
        style.push_str("shape=link;");
    }
    let name = |on: bool, h: Head| if on { arrow_name(h.kind) } else { "none" };
    // 太い矢印の頭の長さは、draw.io では大きさの 3 倍
    let size = |i: usize, h: Head| look.wide.as_ref().map_or(h.size, |w| w.heads[i].0 / 3.);
    let _ = write!(
        style,
        "endArrow={};startArrow={};endFill={};startFill={};endSize={};startSize={};",
        name(c.arrow_end, look.end),
        name(c.arrow_start, look.start),
        u8::from(look.end.filled),
        u8::from(look.start.filled),
        num(size(1, look.end)),
        num(size(0, look.start)),
    );
    if look.opacity < 100 {
        let _ = write!(style, "opacity={};", look.opacity);
    }
    if look.shadow {
        style.push_str("shadow=1;");
    }
    let _ = write!(
        style,
        "strokeColor={};strokeWidth={};",
        color(c.color),
        num(c.width)
    );
    if c.dashed {
        let dash = if look.dash.is_empty() {
            style::LINE_DASH
        } else {
            &look.dash
        };
        push_dash(&mut style, dash);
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
        if c.jump == Jump::Always {
            style.push_str("yyJump=1;");
        }
    }
    let (value, html) = label_value(&c.label, c.text.markdown, false);
    let _ = write!(
        style,
        "html={html};fontFamily={};fontSize={};fontColor={};labelBackgroundColor={};",
        font_value(&look.font, doc),
        num(look.label_size),
        color(c.text.color),
        look.label_background.map_or("none".into(), color),
    );
    if look.underline {
        style.push_str("fontStyle=4;");
    }
    if c.curved && look.pull {
        style.push_str("curved=1;");
    }
    if c.curved && !look.pull || c.orthogonal {
        let kind = if c.curved && !look.pull {
            "curved"
        } else {
            "orthogonal"
        };
        let _ = write!(style, "yyRoute={kind};");
        if look.pull && !c.curved {
            style.push_str("yyPull=1;");
        }
        if !c.waypoints.is_empty() {
            let points: Vec<_> = c
                .waypoints
                .iter()
                .map(|p| format!("{} {}", num(p.x - origin.x), num(p.y - origin.y)))
                .collect();
            let _ = write!(style, "yyPoints={};", points.join(" "));
        }
    }
    let mut ends = String::new();
    for (end, prefix, key, point) in [
        (c.start, "exit", "source", points.first()),
        (c.end, "entry", "target", points.last()),
    ] {
        if let Endpoint::Attached { node, .. } = end
            && let (Some(n), Some(p)) = (doc.node(node), point)
        {
            // 経路の端を、接続先の図形の中の位置として固定する
            let p = n.unturned(*p);
            let _ = write!(
                style,
                "{prefix}X={};{prefix}Y={};{prefix}Dx=0;{prefix}Dy=0;{prefix}Perimeter=0;",
                ratio((p.x - n.rect.x) / n.rect.w),
                ratio((p.y - n.rect.y) / n.rect.h),
            );
            let _ = write!(ends, " {key}=\"n{node}\"");
        } else if let Endpoint::OnLine { line, at } = end {
            // draw.io は線の中ほどにだけつなげるため、ほかの位置は控えに書く
            if at == 0.5 {
                let _ = write!(ends, " {key}=\"e{line}\"");
            } else {
                let name = if key == "source" { "Start" } else { "End" };
                let _ = write!(style, "yyOn{name}=e{line} {at};");
            }
        }
    }
    let local = |p: Point| Point::new(p.x - origin.x, p.y - origin.y);
    let mut geometry = String::new();
    let start = points
        .first()
        .copied()
        .unwrap_or_else(|| doc.line_end(c, false));
    let end = points
        .last()
        .copied()
        .unwrap_or_else(|| doc.line_end(c, true));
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
    let mut along = String::new();
    if let Some(place) = look.label_place.filter(|_| !c.label.is_empty()) {
        let _ = write!(along, "x=\"{}\" y=\"{}\" ", num(place.at), num(place.shift));
        push_offset(&mut geometry, place.offset);
    } else if !c.label.is_empty() && points.len() > 1 {
        // yydraw は経路の中ほどの点の少し上に文字を置く。draw.io は経路の長さの中点に
        // 置くため、その差をずらし量にする。
        let anchor = label::connector_anchor(points);
        let middle = midpoint(points);
        push_offset(
            &mut geometry,
            Point::new(anchor.x - middle.x, anchor.y - 18. - middle.y),
        );
    }
    let (open, close) = cell(&format!("e{}", c.id), &value, &look.meta);
    let _ = writeln!(
        out,
        "        {open} style=\"{}\" edge=\"1\" parent=\"{parent}\"{ends}>\n          <mxGeometry {along}relative=\"1\" as=\"geometry\">{geometry}\n          </mxGeometry>\n        </mxCell>{close}",
        attr(&style),
    );
    for (i, l) in look.labels.iter().enumerate() {
        let (value, html) = label_value(&l.text, l.markdown, false);
        let mut offset = String::new();
        push_offset(&mut offset, l.place.offset);
        let _ = writeln!(
            out,
            "        <mxCell id=\"e{}-{i}\" value=\"{}\" style=\"edgeLabel;html={html};align=center;verticalAlign=middle;resizable=0;points=[];fontFamily={};fontSize={};fontColor={};labelBackgroundColor={};\" vertex=\"1\" connectable=\"0\" parent=\"e{}\">\n          <mxGeometry x=\"{}\" y=\"{}\" relative=\"1\" as=\"geometry\">{offset}\n          </mxGeometry>\n        </mxCell>",
            c.id,
            attr(&value),
            font_value(&look.font, doc),
            num(l.size),
            color(l.color),
            l.background.map_or("none".into(), color),
            c.id,
            num(l.place.at),
            num(l.place.shift),
        );
    }
}
fn push_offset(geometry: &mut String, p: Point) {
    let _ = write!(
        geometry,
        "\n            <mxPoint x=\"{}\" y=\"{}\" as=\"offset\"/>",
        num(p.x),
        num(p.y)
    );
}
fn push_dash(style: &mut String, dash: &[f64]) {
    let dash: Vec<_> = dash.iter().map(|v| num(*v)).collect();
    let _ = write!(style, "dashed=1;dashPattern={};fixDash=1;", dash.join(" "));
}
fn font_value(own: &str, doc: &Document) -> String {
    style_value(if own.is_empty() {
        &doc.font_family
    } else {
        own
    })
}
/// 図形の追加の書式（既定のものは書かない）。
fn node_style(out: &mut String, n: &Node) {
    let s = &n.style;
    if s.rotation != 0. {
        let _ = write!(out, "rotation={};", num(s.rotation));
    }
    if s.opacity < 100 {
        let _ = write!(out, "opacity={};", s.opacity);
    }
    for (key, v) in [("fill", s.fill_opacity), ("stroke", s.stroke_opacity)] {
        if v < 100 {
            let _ = write!(out, "{key}Opacity={v};");
        }
    }
    if let Some((c, direction)) = s.gradient {
        let direction = ["south", "east", "north", "west", "radial"][usize::from(direction % 5)];
        let _ = write!(
            out,
            "gradientColor={};gradientDirection={direction};",
            color(c)
        );
    }
    if s.shadow {
        out.push_str("shadow=1;");
    }
    if !s.dash.is_empty() {
        push_dash(out, &s.dash);
    }
    if s.underline {
        out.push_str("fontStyle=4;");
    }
    if s.vertical {
        out.push_str("horizontal=0;");
    }
    if s.padding != [0.; 4] {
        let _ = write!(out, "yyPad={};", s.padding.map(num).join(" "));
    }
    if let Some(c) = s.label_background {
        let _ = write!(out, "labelBackgroundColor={};", color(c));
    }
}
fn arrow_name(kind: HeadKind) -> &'static str {
    use HeadKind::*;
    match kind {
        Block => "block",
        BlockThin => "blockThin",
        Classic => "classic",
        ClassicThin => "classicThin",
        Open => "open",
        OpenThin => "openThin",
        Diamond => "diamond",
        DiamondThin => "diamondThin",
        Oval => "oval",
        Box => "box",
        HalfOpen => "openAsync",
        HalfBlock => "async",
        DoubleBlock => "doubleBlock",
        Cross => "cross",
        Dash => "dash",
        Bar => "baseDash",
        ErOne => "ERone",
        ErMandatoryOne => "ERmandOne",
        ErMany => "ERmany",
        ErOneToMany => "ERoneToMany",
        ErZeroToOne => "ERzeroToOne",
        ErZeroToMany => "ERzeroToMany",
        Circle => "circle",
        CirclePlus => "circlePlus",
        HalfCircle => "halfCircle",
    }
}
/// `<mxCell` の開始（属性の途中まで）と、終了の後に書くもの。リンクや独自の属性があれば
/// `<object>` で包む。
fn cell(id: &str, value: &str, meta: &Meta) -> (String, &'static str) {
    if *meta == Meta::default() {
        return (format!("<mxCell id=\"{id}\" value=\"{}\"", attr(value)), "");
    }
    let mut out = format!("<object label=\"{}\"", attr(value));
    let mut push = |key: &str, value: &str| {
        let _ = write!(out, " {key}=\"{}\"", attr(value));
    };
    for (key, value) in [("link", &meta.link), ("tooltip", &meta.tooltip)] {
        if !value.is_empty() {
            push(key, value);
        }
    }
    let mut used: Vec<String> = [
        "id",
        "label",
        "link",
        "tooltip",
        "placeholders",
        "placeholder",
    ]
    .map(str::to_owned)
    .to_vec();
    for (key, value) in &meta.attributes {
        // XML の属性の名前に使えない文字は置き換える
        let mut key: String = key
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || "-_.".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if !key.starts_with(|c: char| c.is_alphabetic() || c == '_')
            || key.to_ascii_lowercase().starts_with("xml")
        {
            key.insert(0, '_');
        }
        while used.contains(&key) {
            key.push('_');
        }
        push(&key, value);
        used.push(key);
    }
    let _ = write!(out, " id=\"{id}\">\n          <mxCell");
    (out, "\n        </object>")
}
/// 輪郭の素材（`NodeStyle::outline`）を、塗り・線の色を持たないステンシルにする。
fn asset_stencil(a: &Asset) -> Option<String> {
    use tint::Paint;
    let (w, h, parts) = tint::parts(a)?;
    let mut out = format!(
        "<shape w=\"{}\" h=\"{}\" aspect=\"variable\" strokewidth=\"inherit\"><foreground>",
        num(w),
        num(h)
    );
    for p in parts {
        out.push_str("<save/>");
        for (c, key, other) in [
            (p.fill, "fillcolor", "strokeColor"),
            (p.stroke, "strokecolor", "fillColor"),
        ] {
            let _ = match c {
                Paint::Color(c) => write!(out, "<{key} color=\"{}\"/>", color(c)),
                Paint::Other => write!(out, "<{key} color=\"{other}\"/>"),
                _ => Ok(()),
            };
        }
        if let Some(width) = p.width {
            let _ = write!(out, "<strokewidth width=\"{}\"/>", num(width));
        }
        out.push_str("<path>");
        for (command, values) in &p.path {
            let (name, keys): (_, &[&str]) = match command {
                'M' => ("move", &["x", "y"]),
                'L' => ("line", &["x", "y"]),
                'Q' => ("quad", &["x1", "y1", "x2", "y2"]),
                'C' => ("curve", &["x1", "y1", "x2", "y2", "x3", "y3"]),
                _ => ("close", &[]),
            };
            let _ = write!(out, "<{name}");
            for (key, v) in keys.iter().zip(values) {
                let _ = write!(out, " {key}=\"{}\"", num(*v));
            }
            out.push_str("/>");
        }
        out.push_str("</path>");
        out.push_str(match (p.fill, p.stroke) {
            (Paint::None, _) => "<stroke/>",
            (_, Paint::None) => "<fill/>",
            _ => "<fillstroke/>",
        });
        out.push_str("<restore/>");
    }
    out.push_str("</foreground></shape>");
    Some(out)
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
/// draw.io の折り返しは HTML の文字だけに効くので、`wrap` のときは HTML にする。
fn label_value(text: &str, markdown: bool, wrap: bool) -> (String, u8) {
    let plain = (!wrap || text.is_empty())
        && label::parse(text, markdown).iter().all(|l| {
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

/// `compress` の逆。展開後の大きさが `limit` バイトを超えるものはエラーにする。
pub fn decompress(data: &str, limit: usize) -> Result<String> {
    let bytes = decode_base64(data).ok_or("圧縮された図の Base64 が不正です")?;
    let mut text = vec![];
    flate2::read::DeflateDecoder::new(&bytes[..])
        .take(limit as u64 + 1)
        .read_to_end(&mut text)
        .map_err(|_| "圧縮された図を展開できません")?;
    if text.len() > limit {
        return Err("展開後の図が大きすぎます".into());
    }
    let text = String::from_utf8(percent_decode(&text));
    text.map_err(|_| "圧縮された図の文字コードが不正です".into())
}
/// 空白・末尾の `=` の有無を問わない Base64 の復号。
pub(crate) fn decode_base64(data: &str) -> Option<Vec<u8>> {
    let data: Vec<u8> = data
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
        .collect();
    base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(data)
        .ok()
}
pub(crate) fn percent_decode(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: Option<&u8>| b.and_then(|b| char::from(*b).to_digit(16));
        if bytes[i] == b'%'
            && let (Some(a), Some(b)) = (hex(bytes.get(i + 1)), hex(bytes.get(i + 2)))
        {
            out.push((a * 16 + b) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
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

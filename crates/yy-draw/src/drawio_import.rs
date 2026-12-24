//! draw.io（diagrams.net）形式の読み込み。
//!
//! `<mxfile>`（圧縮・非圧縮、複数ページ）と `<mxGraphModel>` 単体を読む。入力は信頼できないものとして
//! 大きさ・要素数・親子の深さを制限し、外部の画像は取得しない。yydraw が書き出したステンシルと
//! 経路は元の図形・線の種類へ戻し、yydraw にない図形は近い図形か輪郭の画像で代える。
use crate::style::HEADS;
use crate::{drawio_icons as icons, drawio_shapes as outlines, drawio_text as text, *};
use std::collections::HashMap;
use std::fmt::Write;
use std::sync::OnceLock;

/// ファイルと、展開後の図の合計の大きさの上限。
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
/// 全ページのセル（図形・線・グループ・レイヤー）の数の上限。
pub const MAX_CELLS: usize = 50_000;
/// 親子の深さの上限。
pub const MAX_DEPTH: usize = 1000;
const MAX_XML_NODES: u32 = 2_000_000;
const MAX_ASSETS: usize = 2000;
/// 保存できる大きさ（64 MiB）に収まるよう、画像の合計を抑える。
const MAX_ASSET_BYTES: usize = 40 * 1024 * 1024;
/// 線が図形を避けるときの余白（`router` の障害物の広さ）。
const NODE_MARGIN: f64 = 8.;
const HIDDEN_LAYER: &str = "非表示の要素";

/// 内容が XML（draw.io 形式の候補）か。拡張子には頼らない。
pub fn is_xml(bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        return true;
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<')
}
/// ファイルを読む。2 つ目の値は draw.io 形式だったか（`.yyd` なら偽）。
pub fn open(
    path: &std::path::Path,
    renderer: &render::Renderer,
    control: &jobs::Control,
) -> Result<(Document, bool)> {
    use std::io::Read;
    let mut bytes = vec![];
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_BYTES as u64 + 53)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if is_xml(&bytes) {
        Ok((import(&bytes, renderer, control)?, true))
    } else {
        Ok((format::decode(&bytes)?, false))
    }
}

/// draw.io 形式のファイルの内容を文書にする。
pub fn import(
    bytes: &[u8],
    renderer: &render::Renderer,
    control: &jobs::Control,
) -> Result<Document> {
    if bytes.len() > MAX_BYTES {
        return Err("draw.io 形式のファイルは 64 MiB までです".into());
    }
    let source = decode_text(bytes)?;
    let xml = parse_xml(&source)?;
    let root = xml.root_element();
    let mut importer = Importer {
        doc: Document {
            layers: vec![],
            ..Default::default()
        },
        renderer,
        control,
        cells: 0,
        images: HashMap::new(),
        asset_bytes: 0,
        shapes: HashMap::new(),
        hidden: None,
        jumps: None,
        edges: false,
        fonts: vec![],
    };
    let mut pages = vec![];
    match root.tag_name().name() {
        "mxGraphModel" => pages.push(importer.page(root, None, 0)?),
        "mxfile" => {
            let diagrams: Vec<_> = root
                .children()
                .filter(|n| n.has_tag_name("diagram"))
                .collect();
            if diagrams.len() > 1000 {
                return Err("ページは 1000 枚までです".into());
            }
            let mut budget = MAX_BYTES;
            for (i, d) in diagrams.iter().enumerate() {
                control.checkpoint(
                    5 + (i * 80 / diagrams.len()) as u32,
                    "draw.io の図を読み込み中",
                )?;
                let name = d.attribute("name");
                if let Some(model) = d.children().find(|n| n.has_tag_name("mxGraphModel")) {
                    pages.push(importer.page(model, name, i)?);
                    continue;
                }
                let data = d.text().unwrap_or("").trim();
                let inner = if data.starts_with('<') {
                    data.to_owned()
                } else if data.starts_with('%') {
                    String::from_utf8(drawio::percent_decode(data.as_bytes()))
                        .map_err(|_| "図の文字コードが不正です")?
                } else if data.is_empty() {
                    "<mxGraphModel/>".to_owned()
                } else {
                    drawio::decompress(data, budget)?
                };
                budget = budget
                    .checked_sub(inner.len())
                    .ok_or("展開後の図が大きすぎます")?;
                let xml = parse_xml(&inner)?;
                let model = xml.root_element();
                if !model.has_tag_name("mxGraphModel") {
                    return Err("draw.io の図の内容が不正です".into());
                }
                pages.push(importer.page(model, name, i)?);
            }
        }
        "mxlibrary" => return Err("draw.io の図形ライブラリは読み込めません".into()),
        _ => return Err("draw.io 形式のファイルではありません".into()),
    }
    if pages.is_empty() {
        return Err("draw.io のファイルにページがありません".into());
    }
    control.checkpoint(88, "文書を検証中")?;
    importer.finish(pages)
}

fn decode_text(bytes: &[u8]) -> Result<String> {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<_> = rest.chunks_exact(2).map(|c| unit([c[0], c[1]])).collect();
        String::from_utf16(&units).map_err(|_| "ファイルの文字コードが不正です".to_owned())
    };
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return utf16(rest, u16::from_be_bytes);
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    String::from_utf8(bytes.to_vec()).map_err(|_| "ファイルの文字コードが不正です".into())
}
fn parse_xml(source: &str) -> Result<roxmltree::Document<'_>> {
    roxmltree::Document::parse_with_options(
        source,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_XML_NODES,
        },
    )
    .map_err(|e| format!("draw.io の XML を読めません: {e}"))
}
fn truncate(s: &str, limit: usize) -> String {
    let mut end = s.len().min(limit);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}
/// 属性の数値（読めないものは `None`、範囲外はエラー）。
fn number(n: roxmltree::Node, key: &str) -> Result<Option<f64>> {
    match n.attribute(key).and_then(|v| v.trim().parse::<f64>().ok()) {
        Some(v) if !v.is_finite() || v.abs() > 1e7 => {
            Err("draw.io の図の座標・寸法が範囲外です".into())
        }
        v => Ok(v),
    }
}

/// `key=value;name;...` のスタイル。
#[derive(Default)]
pub(crate) struct Style {
    names: Vec<String>,
    values: HashMap<String, String>,
}
impl Style {
    fn parse(s: &str) -> Self {
        let mut out = Self::default();
        let mut last = String::new();
        for part in s.split(';') {
            // `image=data:image/png;base64,...` は区切り文字で分かれてしまうため、つなぎ直す
            if part.starts_with("base64,") && last == "image" {
                if let Some(v) = out.values.get_mut("image") {
                    v.push(';');
                    v.push_str(part);
                }
                continue;
            }
            match part.split_once('=') {
                Some((k, v)) => {
                    last = k.trim().to_owned();
                    out.values.insert(last.clone(), v.trim().to_owned());
                }
                None if !part.trim().is_empty() => out.names.push(part.trim().to_owned()),
                None => {}
            }
        }
        out
    }
    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }
    pub(crate) fn num(&self, key: &str) -> Option<f64> {
        self.get(key)?
            .parse()
            .ok()
            .filter(|v: &f64| v.is_finite() && v.abs() <= 1e7)
    }
    pub(crate) fn on(&self, key: &str) -> bool {
        self.get(key) == Some("1")
    }
    fn named(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name)
    }
    /// 図形の名前（`shape=` か、スタイルの名前）。
    fn shape(&self) -> &str {
        self.get("shape")
            .or_else(|| self.names.iter().map(String::as_str).find(|n| *n != "html"))
            .unwrap_or("")
    }
    /// 色。`Some(None)` は「なし」、`None` は指定がない・既定。
    pub(crate) fn color(&self, key: &str) -> Option<Option<u32>> {
        color(self.get(key)?)
    }
    fn font_style(&self, default: u32) -> u32 {
        self.get("fontStyle")
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    }
}
pub(crate) fn color(s: &str) -> Option<Option<u32>> {
    let s = s.trim().to_ascii_lowercase();
    if s == "none" || s == "transparent" {
        return Some(None);
    }
    if let Some(rest) = s.strip_prefix("light-dark(") {
        // rgb(...) の中のコンマで切らない
        let mut depth = 0;
        let end = rest.find(|c| {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            depth < 0 || depth == 0 && c == ','
        });
        return color(&rest[..end.unwrap_or(rest.len())]);
    }
    if let Some(hex) = s.strip_prefix('#') {
        if !hex.is_ascii() {
            return None;
        }
        let value = u32::from_str_radix(hex, 16).ok()?;
        return match hex.len() {
            3 => {
                Some(Some([8, 4, 0].iter().fold(0, |v, shift| {
                    (v << 8) | (((value >> shift) & 15) * 17)
                })))
            }
            6 => Some(Some(value)),
            8 => Some(Some(value >> 8)),
            _ => None,
        };
    }
    if let Some(rest) = s.strip_prefix("rgb(").or_else(|| s.strip_prefix("rgba(")) {
        let v: Vec<u32> = rest
            .trim_end_matches(')')
            .split([',', ' '])
            .filter_map(|v| v.trim().parse::<f64>().ok())
            .take(3)
            .map(|v| v.clamp(0., 255.) as u32)
            .collect();
        return (v.len() == 3).then(|| Some(v[0] << 16 | v[1] << 8 | v[2]));
    }
    Some(Some(match s.as_str() {
        "black" => 0,
        "white" => 0xffffff,
        "red" => 0xff0000,
        "green" => 0x008000,
        "lime" => 0x00ff00,
        "blue" => 0x0000ff,
        "yellow" => 0xffff00,
        "orange" => 0xffa500,
        "purple" => 0x800080,
        "gray" | "grey" => 0x808080,
        "silver" => 0xc0c0c0,
        "navy" => 0x000080,
        "teal" => 0x008080,
        "cyan" | "aqua" => 0x00ffff,
        "magenta" | "fuchsia" => 0xff00ff,
        "maroon" => 0x800000,
        "olive" => 0x808000,
        "pink" => 0xffc0cb,
        "brown" => 0xa52a2a,
        _ => return None,
    }))
}

#[derive(Default)]
struct Geometry {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    relative: bool,
    source: Option<Point>,
    target: Option<Point>,
    offset: Point,
    points: Vec<Point>,
    /// 折りたたみを切り替えたときの大きさ。
    alternate: Option<Point>,
}
struct Cell {
    parent: Option<usize>,
    children: Vec<usize>,
    value: String,
    style: Style,
    meta: Meta,
    vertex: bool,
    edge: bool,
    visible: bool,
    collapsed: bool,
    source: Option<usize>,
    target: Option<usize>,
    /// 端をつなぐ線の途中（始点側・終点側）。
    on: [Option<(usize, f64)>; 2],
    /// 子の右下の端。
    extent: Point,
    geometry: Geometry,
}
/// 親から受け継ぐもの。
#[derive(Clone, Copy, Default)]
struct Context {
    /// 親の左上（子の座標の原点）。
    origin: Point,
    /// 親の大きさ（`relative=1` の図形の位置に使う）。
    size: Point,
    layer: Id,
    group: Option<Id>,
    /// グループの深さ。
    depth: usize,
    locked: bool,
    hidden: bool,
    /// 線に付いた文字（draw.io は塗りも枠も描かない）。
    on_edge: bool,
    /// 親の色（`fillColor=inherit` などで使う）。
    fill: Option<u32>,
    stroke: Option<u32>,
    /// 表の行・セルのとき、表が引く横線と縦線。
    table: Option<(bool, bool)>,
}
/// 図形にしたセル。
#[derive(Clone, Copy)]
struct Placed {
    /// 接続先にする図形（`None` はグループなど図形にしなかったもの）。
    node: Option<Id>,
    /// セルの範囲（文字の欄を足したアイコンでは図形より小さい）。回転する前のもの。
    rect: Rect,
    rotation: f64,
    hidden: bool,
}

impl Placed {
    fn turned(&self, p: Point) -> Point {
        style::rotate(p, self.rect.center(), self.rotation)
    }
    fn unturned(&self, p: Point) -> Point {
        style::rotate(p, self.rect.center(), -self.rotation)
    }
}

/// 読み込み中のページの線。
#[derive(Default)]
struct Lines {
    /// ほかの線がつながる線。
    carriers: HashSet<usize>,
    /// 線のセルの、文書での ID。
    ids: HashMap<usize, Id>,
    /// `carriers` の経路。
    paths: HashMap<usize, Vec<Point>>,
    /// 線につながる線の、両端の位置。
    points: HashMap<Id, [Point; 2]>,
}
/// 図形を置き終えたページ。
#[derive(Clone, Copy)]
struct Scene<'a> {
    cells: &'a [Cell],
    contexts: &'a [Context],
    placed: &'a [Option<Placed>],
}
/// 線を読むときに使う、図形を置き終えたページの情報。
#[derive(Clone, Copy)]
struct Wiring<'a> {
    scene: Scene<'a>,
    /// 文書の図形の、`Document::nodes` での位置。
    nodes: &'a HashMap<Id, usize>,
    index: &'a router::Index,
    background: u32,
}

struct Importer<'a> {
    doc: Document,
    renderer: &'a render::Renderer,
    control: &'a jobs::Control,
    cells: usize,
    /// 画像・輪郭（元の文字列）ごとの素材。`None` は使えないもの。
    images: HashMap<String, Option<Id>>,
    asset_bytes: usize,
    /// ステンシルの文字列ごとの、見つかった元の図形。
    shapes: HashMap<String, Option<Known>>,
    hidden: Option<Id>,
    /// 最初に見つかった交差のアーチの半径。
    jumps: Option<f64>,
    edges: bool,
    fonts: Vec<(String, usize)>,
}
/// ステンシルから見つけた yydraw の図形。
#[derive(Clone, Copy, Debug)]
struct Known {
    shape: Shape,
    flip_h: bool,
    flip_v: bool,
    tail: Option<Point>,
}
enum Look {
    Shape(Shape),
    /// 輪郭の XML（圧縮前）を画像にする。
    Outline(String),
    Image,
    /// 同梱のアイコンにないアイコンの代わりの、略称の札。
    Tile(String),
    /// 同梱のアイコン（カタログの番号）。
    Catalog(usize),
    /// yydraw が書き出したアイコン（画像の範囲と反転を持つ SVG）。
    Icon(ExportedIcon),
}

impl Importer<'_> {
    fn page(&mut self, model: roxmltree::Node, name: Option<&str>, index: usize) -> Result<Page> {
        if index == 0 {
            self.doc.grid = number(model, "gridSize")?.unwrap_or(10.).clamp(1., 1000.);
            self.doc.show_grid = model.attribute("grid") != Some("0");
        }
        let size = |v: Option<f64>, default: f64| v.filter(|v| *v >= 16.).unwrap_or(default);
        let page = Page {
            name: name
                .filter(|n| !n.trim().is_empty())
                .map_or_else(|| format!("ページ {}", index + 1), |n| truncate(n, 1024)),
            width: size(number(model, "pageWidth")?, 850.),
            height: size(number(model, "pageHeight")?, 1100.),
            nodes: vec![],
            connectors: vec![],
            background: model
                .attribute("background")
                .and_then(color)
                .flatten()
                .filter(|c| *c != 0xffffff),
            layers: None,
        };
        // 「なし」の塗り・線を後から付けるときの色と、線の文字の既定の背景に使う
        let background = page.background.unwrap_or(0xffffff);
        let cells = self.read_cells(model)?;
        let order = depth_first(&cells)?;
        let layers = self.layers(&cells);
        self.convert(&cells, &order, &layers, background)?;
        self.base_layer();
        if let Some(id) = self.hidden.take() {
            self.doc.layers.push(Layer {
                id,
                name: HIDDEN_LAYER.into(),
                visible: false,
            });
        }
        if self.doc.layers.len() > 1000 {
            return Err("レイヤーは 1000 枚までです".into());
        }
        let list = std::mem::take(&mut self.doc.layers);
        let active = list.iter().find(|l| l.visible).unwrap_or(&list[0]).id;
        Ok(Page {
            nodes: std::mem::take(&mut self.doc.nodes),
            connectors: std::mem::take(&mut self.doc.connectors),
            layers: Some(PageLayers {
                layers: list,
                active,
            }),
            ..page
        })
    }
    fn read_cells(&mut self, model: roxmltree::Node) -> Result<Vec<Cell>> {
        let mut cells: Vec<Cell> = vec![];
        let mut ids: HashMap<&str, usize> = HashMap::new();
        let mut links = vec![];
        let Some(root) = model.children().find(|n| n.has_tag_name("root")) else {
            return Ok(cells);
        };
        for n in root.children().filter(|n| n.is_element()) {
            // リンク・独自の属性を持つセルは <object>・<UserObject> に包まれている
            let (outer, cell) = if n.has_tag_name("mxCell") {
                (None, n)
            } else if let Some(c) = n.children().find(|c| c.has_tag_name("mxCell")) {
                (Some(n), c)
            } else {
                continue;
            };
            self.cells += 1;
            if self.cells > MAX_CELLS {
                return Err(format!("draw.io の図の要素は {MAX_CELLS} 個までです"));
            }
            if let Some(id) = outer
                .and_then(|o| o.attribute("id"))
                .or_else(|| cell.attribute("id"))
            {
                ids.entry(id).or_insert(cells.len());
            }
            let mut value = outer
                .and_then(|o| o.attribute("label"))
                .or_else(|| cell.attribute("value"))
                .unwrap_or("")
                .to_owned();
            if let Some(o) = outer.filter(|o| o.attribute("placeholders") == Some("1")) {
                value = placeholders(&value, o);
            }
            if value.len() > 1024 * 1024 {
                return Err("draw.io の図の文字が長すぎます".into());
            }
            let flag = |key| cell.attribute(key) == Some("1");
            links.push((
                cell.attribute("parent"),
                cell.attribute("source"),
                cell.attribute("target"),
            ));
            cells.push(Cell {
                parent: None,
                children: vec![],
                value,
                style: Style::parse(cell.attribute("style").unwrap_or("")),
                meta: outer.map(meta).unwrap_or_default(),
                vertex: flag("vertex"),
                edge: flag("edge"),
                visible: cell.attribute("visible") != Some("0"),
                collapsed: flag("collapsed"),
                source: None,
                target: None,
                on: [None; 2],
                extent: Point::default(),
                geometry: geometry(cell)?,
            });
        }
        // 親のない最初のセルが根。親が見つからない図形・線は最初のレイヤーに置く
        let root = cells
            .iter()
            .zip(&links)
            .position(|(c, l)| !c.vertex && !c.edge && l.0.is_none_or(|p| !ids.contains_key(p)));
        let base = links
            .iter()
            .enumerate()
            .position(|(i, l)| {
                Some(i) != root
                    && !cells[i].vertex
                    && !cells[i].edge
                    && l.0.and_then(|p| ids.get(p).copied()) == root
            })
            .filter(|_| root.is_some());
        for (i, (parent, source, target)) in links.iter().enumerate() {
            let find = |id: &Option<&str>| id.and_then(|id| ids.get(id).copied());
            let drawn = cells[i].vertex || cells[i].edge;
            let mut parent = find(parent);
            if parent.is_none() || drawn && parent == root {
                parent = if drawn { base.or(root) } else { root };
            }
            cells[i].parent = parent.filter(|p| *p != i || Some(i) != root);
            cells[i].source = find(source);
            cells[i].target = find(target);
            for (k, key) in ["yyOnStart", "yyOnEnd"].into_iter().enumerate() {
                cells[i].on[k] = cells[i].style.get(key).and_then(|v| {
                    let (id, at) = v.rsplit_once(' ')?;
                    let at = at.parse().ok().filter(|at| (0.0..=1.).contains(at))?;
                    Some((*ids.get(id)?, at))
                });
            }
            if let Some(p) = cells[i].parent {
                cells[p].children.push(i);
                let g = &cells[i].geometry;
                if cells[i].vertex && !g.relative {
                    let far = Point::new(g.x + g.w, g.y + g.h);
                    let extent = &mut cells[p].extent;
                    *extent = Point::new(extent.x.max(far.x), extent.y.max(far.y));
                }
            }
        }
        Ok(cells)
    }

    /// レイヤーのセルを、このページのレイヤーに対応付ける。
    fn layers(&mut self, cells: &[Cell]) -> HashMap<usize, Id> {
        let mut out = HashMap::new();
        let is_layer = |c: &Cell| {
            !c.vertex
                && !c.edge
                && c.parent
                    .is_some_and(|p| cells[p].parent.is_none() && !cells[p].vertex)
        };
        for (n, (i, c)) in cells
            .iter()
            .enumerate()
            .filter(|(_, c)| is_layer(c))
            .enumerate()
        {
            let name = if c.value.trim().is_empty() {
                format!("レイヤー {}", n + 1)
            } else {
                truncate(&c.value, 1024)
            };
            let id = if n == 0 { 0 } else { self.doc.id() };
            self.doc.layers.push(Layer {
                id,
                name,
                visible: c.visible,
            });
            out.insert(i, id);
        }
        out
    }
    /// レイヤーに属さない図形を置くレイヤー。
    fn base_layer(&mut self) -> Id {
        if self.doc.layers.is_empty() {
            self.doc.layers.push(Layer::base());
        }
        self.doc.layers[0].id
    }
    fn hidden_layer(&mut self) -> Id {
        if let Some(id) = self.hidden {
            return id;
        }
        let id = self.doc.id();
        self.hidden = Some(id);
        id
    }

    fn convert(
        &mut self,
        cells: &[Cell],
        order: &[usize],
        layers: &HashMap<usize, Id>,
        background: u32,
    ) -> Result<()> {
        let mut connected = vec![false; cells.len()];
        for c in cells.iter().filter(|c| c.edge) {
            for i in [c.source, c.target].into_iter().flatten() {
                connected[i] = true;
            }
        }
        let mut contexts = vec![Context::default(); cells.len()];
        let mut placed: Vec<Option<Placed>> = vec![None; cells.len()];
        // 線に付いた文字・図形とその子の位置は、線の端の図形が決まった後に求める
        let mut deferred = vec![false; cells.len()];
        for (step, &i) in order.iter().enumerate() {
            if step % 256 == 0 {
                self.control.checkpoint(20, "draw.io の図形を読み込み中")?;
            }
            deferred[i] = cells[i]
                .parent
                .is_some_and(|p| deferred[p] || cells[p].edge);
            if deferred[i] {
                continue;
            }
            let c = &cells[i];
            let mut cx = c.parent.map_or(Context::default(), |p| contexts[p]);
            if let Some(layer) = layers.get(&i) {
                cx.layer = *layer;
                cx.locked = c.style.on("locked");
                contexts[i] = cx;
                continue;
            }
            if !c.vertex && !c.edge {
                contexts[i] = cx;
                continue;
            }
            if c.parent.is_none_or(|p| !cells[p].vertex && !cells[p].edge)
                && c.parent.is_none_or(|p| !layers.contains_key(&p))
            {
                cx.layer = self.base_layer();
            }
            cx.hidden |= !c.visible;
            cx.locked |= c.style.on("locked");
            if c.edge {
                contexts[i] = cx;
                continue;
            }
            let g = &c.geometry;
            let mut rect = cell_rect(g, &cx);
            let origin = Point::new(rect.x, rect.y);
            if c.style.on("transparentBounds") && (g.w < 1. || g.h < 1.) {
                rect = around_children(cells, c, origin).unwrap_or(rect);
            }
            placed[i] = Some(self.vertex(c, rect, &mut cx, connected[i], background)?);
            contexts[i] = inside(rect, cx);
            contexts[i].origin = origin;
        }
        let mut labels: HashMap<usize, Vec<usize>> = HashMap::new();
        for &i in order.iter().filter(|i| deferred[**i]) {
            let c = &cells[i];
            let Some(parent) = c.parent else { continue };
            let mut cx = contexts[parent];
            cx.hidden |= !c.visible;
            cx.locked |= c.style.on("locked");
            contexts[i] = cx;
            if !c.vertex {
                continue;
            }
            let g = &c.geometry;
            let mut rect = cell_rect(g, &cx);
            if cells[parent].edge {
                let is_label = c.children.is_empty() && !connected[i] && (g.w < 1. || g.h < 1.);
                if is_label && c.visible {
                    let labels = labels.entry(parent).or_default();
                    if labels.len() < 99 {
                        labels.push(i);
                        continue;
                    }
                }
                let points = edge_points(
                    Scene {
                        cells,
                        contexts: &contexts,
                        placed: &placed,
                    },
                    parent,
                    0,
                );
                let at = geometry::along(&points, (g.x + 1.) / 2., g.y);
                (rect.x, rect.y) = (at.x + g.offset.x, at.y + g.offset.y);
                if is_label {
                    (rect.w, rect.h) = (0., 0.);
                    cx.on_edge = true;
                }
            }
            placed[i] = Some(self.vertex(c, rect, &mut cx, connected[i], background)?);
            contexts[i] = inside(rect, cx);
        }
        let index = router::Index::new(&self.doc);
        let nodes: HashMap<Id, usize> = self
            .doc
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id, i))
            .collect();
        let wiring = Wiring {
            scene: Scene {
                cells,
                contexts: &contexts,
                placed: &placed,
            },
            nodes: &nodes,
            index: &index,
            background,
        };
        // 線につながる線は、相手の線の経路が決まってから読む
        let edges: Vec<usize> = (order.iter().copied()).filter(|i| cells[*i].edge).collect();
        let carriers = |i: usize| {
            let c = &cells[i];
            [(c.on[0], c.source), (c.on[1], c.target)]
                .into_iter()
                .filter_map(|(on, t)| on.map(|o| o.0).or(t))
                .filter(|t| cells[*t].edge)
        };
        let mut lines = Lines {
            carriers: edges.iter().flat_map(|i| carriers(*i)).collect(),
            ..Default::default()
        };
        let mut queue = vec![];
        let mut seen = vec![false; cells.len()];
        for &i in &edges {
            let mut stack = vec![i];
            while let Some(&at) = stack.last() {
                let next = carriers(at).find(|t| !seen[*t] && !stack.contains(t));
                match next.filter(|_| stack.len() <= router::MAX_CHAIN) {
                    Some(t) if !seen[at] => stack.push(t),
                    _ => {
                        if !std::mem::replace(&mut seen[at], true) {
                            queue.push(at);
                        }
                        stack.pop();
                    }
                }
            }
        }
        for &i in &edges {
            lines.ids.insert(i, self.doc.id());
        }
        for (step, &i) in queue.iter().enumerate() {
            if step % 64 == 0 {
                self.control.checkpoint(50, "draw.io の線を読み込み中")?;
            }
            let labels = labels.get(&i).map_or(&[][..], Vec::as_slice);
            self.edge(wiring, i, labels, &mut lines);
        }
        let rank: HashMap<Id, usize> = (edges.iter().enumerate())
            .map(|(rank, i)| (lines.ids[i], rank))
            .collect();
        self.doc.connectors.sort_by_key(|c| rank[&c.id]);
        self.settle_lines(&lines);
        Ok(())
    }
    /// 線の途中につないだ端のうち、相手がないもの・循環するもの・相手から離れたものを、
    /// その位置の自由な端に戻す。
    fn settle_lines(&mut self, lines: &Lines) {
        let present: HashSet<Id> = (self.doc.connectors.iter().map(|c| c.id))
            .chain(self.doc.nodes.iter().map(|n| n.id))
            .collect();
        for c in &mut self.doc.connectors {
            let points = lines.points.get(&c.id).copied().unwrap_or_default();
            c.detach(points, |id| present.contains(&id));
        }
        let loose: HashSet<Id> = self.doc.unsettled_lines().into_iter().collect();
        let ends = self.doc.line_ends();
        for (c, ends) in self.doc.connectors.iter_mut().zip(ends) {
            let Some(points) = lines.points.get(&c.id) else {
                continue;
            };
            for (k, e) in [&mut c.start, &mut c.end].into_iter().enumerate() {
                if matches!(e, Endpoint::OnLine { .. })
                    && (loose.contains(&c.id) || ends[k].distance(points[k]) > 1.)
                {
                    *e = Endpoint::Free(points[k]);
                }
            }
        }
    }

    fn text(&self, c: &Cell, font_style: u32) -> (String, bool) {
        if c.value.trim().is_empty() {
            return (String::new(), true);
        }
        let html = c.style.on("html");
        if !html && font_style & 11 == 0 {
            // 書式のない文字は 1 字も変えない
            return (c.value.clone(), text::is_literal(&c.value));
        }
        text::finish(&if html {
            text::html(&c.value, font_style)
        } else {
            text::plain(&c.value, font_style)
        })
    }
    /// 文字のあるセルのフォント名。`finish` が文書のフォントを選べるよう数える。
    fn font(&mut self, c: &Cell) -> String {
        if c.value.trim().is_empty() {
            return String::new();
        }
        if let Some(f) = c.style.get("fontFamily").filter(|f| !f.is_empty()) {
            if let Some((_, count)) = self.fonts.iter_mut().find(|(name, _)| name == f) {
                *count += 1;
            } else if self.fonts.len() < 100 && f.len() <= 1024 {
                self.fonts.push((f.to_owned(), 1));
            }
            return font_name(f);
        }
        String::new()
    }

    fn vertex(
        &mut self,
        c: &Cell,
        mut rect: Rect,
        cx: &mut Context,
        connected: bool,
        background: u32,
    ) -> Result<Placed> {
        let s = &c.style;
        let cell_rect = rect;
        let shape_name = s.shape().to_owned();
        let hidden = cx.hidden;
        let none = |node| Placed {
            node,
            rect: cell_rect,
            rotation: 0.,
            hidden,
        };
        let is_group = s.named("group") || shape_name == "group";
        let has_children = !c.children.is_empty();
        // 表は、行とセルをまとめたグループにする。ほかの子を持つ図形は容器にする
        let table = matches!(shape_name.as_str(), "table" | "tableRow");
        let folds = c.collapsed && has_children;
        let contains = has_children && (folds || !is_group && !table)
            || !is_group && !table && (s.on("container") || shape_name == "swimlane");
        if (is_group || table) && has_children && !folds {
            cx.group = self.subgroup(cx);
        }
        if is_group && !folds {
            let visible = |key| matches!(s.color(key), Some(Some(_)));
            if c.value.trim().is_empty()
                && !connected
                && !visible("fillColor")
                && !visible("strokeColor")
            {
                return Ok(none(None));
            }
        }
        let rotation = style::normalize_angle(s.num("rotation").unwrap_or(0.));
        // `direction` の向き。1 は時計回りに 90°
        let mut quarter = match s.get("direction") {
            Some("south") => 1,
            Some("west") => 2,
            Some("north") => 3,
            _ => 0,
        };
        // 横向きの輪郭しかない図形は、文字がなければ図形ごと回す
        let mut turn = 0.;
        if quarter != 0
            && c.value.trim().is_empty()
            && !s.on("flipH")
            && !s.on("flipV")
            && outlines::outline(&shape_name, s, rect.w, rect.h, quarter).is_none()
            && outlines::outline(&shape_name, s, rect.w, rect.h, 0).is_some()
        {
            if quarter % 2 == 1 {
                let p = rect.center();
                rect = Rect {
                    x: p.x - rect.h / 2.,
                    y: p.y - rect.w / 2.,
                    w: rect.h,
                    h: rect.w,
                };
            }
            turn = f64::from(quarter) * 90.;
            quarter = 0;
        }

        if shape_name == "waypoint" {
            // 点は図形の大きさでなく `size` で描かれる
            let (p, size) = (rect.center(), s.num("size").unwrap_or(6.).clamp(1., 100.));
            rect = Rect {
                x: p.x - size / 2.,
                y: p.y - size / 2.,
                w: size,
                h: size,
            };
        }
        let named_text = s.named("text") || shape_name == "text";
        let label_only = named_text || is_group || s.named("edgeLabel") || cx.on_edge;
        let default = |key: &str, value: u32, inherited: Option<u32>| {
            if s.get(key) == Some("inherit") {
                return inherited;
            }
            s.color(key)
                .unwrap_or(if label_only { None } else { Some(value) })
        };
        let mut fill = default("fillColor", 0xffffff, cx.fill);
        let mut stroke = default("strokeColor", 0, cx.stroke);
        // 塗りと線は、互いの色を名前で指せる
        if s.get("fillColor") == Some("strokeColor") {
            fill = stroke;
        } else if s.get("strokeColor") == Some("fillColor") {
            stroke = fill;
        }
        (cx.fill, cx.stroke) = (fill, stroke);
        // 表の線は表が引く。行・セルは、線のある辺だけを描く
        let parent_table = cx.table;
        cx.table = match shape_name.as_str() {
            "table" => Some((
                stroke.is_some() && s.get("rowLines") != Some("0"),
                stroke.is_some() && s.get("columnLines") != Some("0"),
            )),
            "tableRow" => parent_table,
            _ => None,
        };
        let side = |key: &str| s.get(key) != Some("0");
        let sides = match (shape_name.as_str(), parent_table) {
            ("tableRow", Some((rows, columns))) => {
                let own = |key: &str| rows || s.get(key) == Some("1");
                [own("top"), rows && columns, own("bottom"), rows && columns]
            }
            ("table", _) => [true; 4],
            (_, Some((rows, columns))) => {
                [rows && columns, rows && columns, rows && columns, columns]
            }
            ("tableRow" | "partialRectangle", None) => {
                [side("top"), side("right"), side("bottom"), side("left")]
            }
            _ => [true; 4],
        };
        if sides == [false; 4] {
            stroke = None;
        }
        let header = matches!(shape_name.as_str(), "swimlane" | "table")
            .then(|| {
                s.num("startSize")
                    .unwrap_or(if shape_name == "table" { 0. } else { 23. })
            })
            .filter(|v| *v >= 1.);
        let bold = u32::from(shape_name == "swimlane");
        let size = s
            .num("fontSize")
            .unwrap_or(if s.named("edgeLabel") { 11. } else { 12. })
            .clamp(4., 512.);

        let mut flip_h = s.on("flipH");
        let mut flip_v = s.on("flipV");
        let mut tail = None;
        let mut look = if stroke.is_some() && sides != [true; 4] {
            Look::Outline(outlines::sides(rect.w, rect.h, sides))
        } else if let Some(i) = icons::shape(&shape_name, s) {
            Look::Catalog(i)
        } else if let Some(xml) = outlines::outline(&shape_name, s, rect.w, rect.h, quarter) {
            Look::Outline(xml)
        } else if let Some(text) =
            icons::tile(&shape_name, s).filter(|_| s.get("image").and_then(icons::image).is_none())
        {
            Look::Tile(text)
        } else {
            self.look(s, &shape_name, quarter)
        };
        // yydraw の図形・別の向きの図形への割り当て
        if let Some(stencil) = shape_name
            .strip_prefix("stencil(")
            .and_then(|v| v.strip_suffix(')'))
        {
            let found = match self.shapes.get(stencil) {
                Some(found) => *found,
                None => {
                    let found = drawio::decompress(stencil, 4 * 1024 * 1024)
                        .ok()
                        .and_then(|xml| recognize(&xml));
                    self.shapes.insert(stencil.to_owned(), found);
                    found
                }
            };
            if let Some(k) = found {
                look = Look::Shape(k.shape);
                flip_h ^= k.flip_h;
                flip_v ^= k.flip_v;
                tail = k.tail;
            }
        }
        let mut outline = None;
        let mut asset = None;
        let mut icon_label = None;
        let mut icon_color = None;
        let mut picture = String::new();
        let mut shape = match &look {
            Look::Shape(shape) => *shape,
            Look::Outline(xml) => {
                outline = Some(xml.clone());
                Shape::Icon
            }
            Look::Catalog(i) => {
                asset = self.catalog(*i);
                if asset.is_some() {
                    Shape::Icon
                } else {
                    Shape::Rectangle
                }
            }
            Look::Tile(text) => {
                asset = self.tile(text, fill.unwrap_or(0x607080));
                if asset.is_some() {
                    Shape::Icon
                } else {
                    Shape::Rectangle
                }
            }
            Look::Image => {
                asset = s.get("image").and_then(|uri| self.image(uri));
                if asset.is_some() {
                    Shape::Icon
                } else {
                    // 取り込めない画像は、位置と文字が分かるよう枠にし、場所を残す
                    picture = s.get("image").unwrap_or("").to_owned();
                    if picture.len() > 65536 || picture.starts_with("data:") {
                        picture.clear();
                    }
                    if s.get("fillColor").is_none() {
                        fill = None;
                    }
                    stroke = stroke.or(Some(0x808080));
                    Shape::Rectangle
                }
            }
            Look::Icon(icon) => {
                asset = self.image(&icon.href);
                flip_h ^= icon.flip_h;
                flip_v ^= icon.flip_v;
                icon_label = Some(icon.label);
                if asset.is_some() {
                    icon_color = icon.color;
                    Shape::Icon
                } else {
                    Shape::Rectangle
                }
            }
        };
        match shape_name.as_str() {
            "line" => {
                // 図形として置いた線は、線の太さの細い矩形にする
                // 既定の太さは、名前の `line` のスタイルだけが 4
                let default = if s.named("line") { 4. } else { 1. };
                let t = s.num("strokeWidth").unwrap_or(default).clamp(1., 100.);
                let p = rect.center();
                if quarter % 2 == 1 {
                    (rect.x, rect.w) = (p.x - t / 2., t);
                } else {
                    (rect.y, rect.h) = (p.y - t / 2., t);
                }
                fill = stroke;
                stroke = None;
            }
            "callout" => {
                // 下の `size` がしっぽの高さ、`position2` が先の位置
                let t = s.num("size").unwrap_or(30.).clamp(0., rect.h * 0.9);
                let x = s.num("position2").unwrap_or(0.5);
                if quarter == 0 && rect.h - t >= 1. {
                    tail = Some(Point::new(
                        (x * 100.).clamp(-10000., 10000.),
                        (rect.h / (rect.h - t) * 100.).min(10000.),
                    ));
                    rect.h -= t;
                    if flip_v {
                        rect.y += t;
                    }
                }
            }
            _ => {}
        }
        if quarter == 2
            && !matches!(
                shape,
                Shape::Rectangle
                    | Shape::Rounded
                    | Shape::Ellipse
                    | Shape::Diamond
                    | Shape::Text
                    | Shape::Triangle
                    | Shape::ArrowLeft
                    | Shape::ArrowBoth
            )
            && !matches!(look, Look::Outline(_))
        {
            flip_h = !flip_h;
            flip_v = !flip_v;
        }
        if shape == Shape::Triangle && quarter == 1 && outline.is_none() {
            flip_v = !flip_v;
        }
        if shape == Shape::Ellipse
            && s.get("aspect") == Some("fixed")
            && stroke.is_none()
            && fill == Some(TEXT_COLOR)
            && c.value.is_empty()
            && rect.w.max(rect.h) <= 64.
        {
            shape = Shape::Junction;
        }
        shape = match (shape, fill, stroke) {
            (Shape::Rectangle | Shape::Rounded, None, None) => Shape::Text,
            (Shape::Rectangle, None, Some(_)) => Shape::Frame,
            _ => shape,
        };

        let mut look_style = node_style(s, s.num("strokeWidth").unwrap_or(1.), fill, stroke);
        look_style.rotation = style::normalize_angle(rotation + turn);
        look_style.meta = c.meta.clone();
        look_style.picture = picture;
        look_style.font = self.font(c);
        look_style.underline = s.font_style(bold) & 4 != 0 && !c.value.trim().is_empty();
        look_style.wrap = s.get("whiteSpace") == Some("wrap")
            && s.get("overflow") != Some("width")
            && rect.w >= 1.;
        if matches!(shape, Shape::Text | Shape::Frame | Shape::Junction) {
            (look_style.no_fill, look_style.no_stroke) = (false, false);
        }
        let (label, markdown) = self.text(c, s.font_style(bold));
        if rect.w < 1. || rect.h < 1. {
            // 大きさのない文字は、文字の大きさの図形にする
            let block = label::layout(&label, markdown, size);
            if !label.is_empty() {
                let (w, h) = ((block.width + 8.).max(1.), (block.height + 4.).max(1.));
                if rect.w < 1. {
                    rect.x -= match s.get("align") {
                        Some("left") => 0.,
                        Some("right") => w,
                        _ => w / 2.,
                    };
                    rect.w = w;
                }
                if rect.h < 1. {
                    rect.y -= match s.get("verticalAlign") {
                        Some("top") => 0.,
                        Some("bottom") => h,
                        _ => h / 2.,
                    };
                    rect.h = h;
                }
            }
            rect.w = rect.w.max(1.);
            rect.h = rect.h.max(1.);
        }
        let width = if shape_name == "line" {
            0.1 // 矩形の塗りが線の太さになる
        } else {
            s.num("strokeWidth").unwrap_or(1.).clamp(0.1, 100.)
        };
        if let Some(xml) = &outline {
            asset = self.outline(xml, rect);
            look_style.outline = asset.is_some();
            if asset.is_none() {
                shape = Shape::Rectangle;
            }
        } else if shape == Shape::Icon {
            (look_style.no_fill, look_style.no_stroke) = (false, false);
            look_style.gradient = None;
            look_style.dash.clear();
        }
        let layer = if hidden {
            self.hidden_layer()
        } else {
            cx.layer
        };
        let mut node = Node {
            id: 0,
            shape,
            rect,
            label,
            fill: fill.unwrap_or(background),
            stroke: stroke.or(fill).unwrap_or(background),
            line_width: width,
            font_size: size,
            asset,
            group: cx.group,
            locked: cx.locked,
            flip_h,
            flip_v,
            tail,
            text: TextStyle {
                color: s.color("fontColor").flatten().unwrap_or(0),
                markdown,
                ..Default::default()
            },
            icon_color,
            layer,
            style: look_style.into(),
        };
        place_label(
            &mut node,
            s,
            named_text || s.named("group"),
            icon_label,
            header.is_some(),
        );
        match shape_name.as_str() {
            "tableRow" => {
                // 行の見出しは左端の欄にある
                node.text.anchor = if node.style.vertical {
                    Anchor::Top
                } else {
                    Anchor::Left
                };
            }
            "umlLifeline" => {
                // 文字は先頭の枠の中央
                let head = s.num("size").unwrap_or(40.).clamp(0., node.rect.h);
                node.style.padding[3] += node.rect.h - head;
            }
            "umlFrame" => node.text.anchor = Anchor::TopLeft,
            _ => {}
        }
        if let Some(h) = header {
            // 見出しのある枠は、枠と見出しの帯の 2 つの図形にする
            let horizontal = s.get("horizontal") != Some("0");
            let body_fill = s.color("swimlaneFillColor").flatten();
            if !(table && has_children && !folds) {
                node.group = self.subgroup(cx);
            }
            let mut band = node.clone();
            node.shape = if body_fill.is_some() {
                Shape::Rectangle
            } else {
                Shape::Frame
            };
            node.fill = body_fill.unwrap_or(background);
            // 影・リンクは枠だけに付ける
            band.style.meta = Meta::default();
            band.style.shadow = false;
            node.style.no_fill = false;
            band.style.no_fill = false;
            node.style.gradient = None;
            node.label.clear();
            let whole = node.rect;
            if fill.is_none() {
                band.shape = Shape::Frame;
            } else {
                band.shape = Shape::Rectangle;
            }
            if horizontal {
                band.rect.h = h.min(node.rect.h);
            } else {
                band.rect.w = h.min(node.rect.w);
                band.style.vertical = true;
            }
            band.text.anchor =
                Anchor::from_index((node.text.anchor.horizontal() + 4) as u8).unwrap_or_default();
            around(&mut band, whole);
            node.id = self.doc.id();
            band.id = self.doc.id();
            let id = node.id;
            if contains {
                self.container(c, &node, Some((&band, horizontal)), folds, cx);
            }
            self.doc.nodes.push(node);
            self.doc.nodes.push(band);
            return Ok(Placed {
                node: Some(id),
                rect: cell_rect,
                rotation,
                hidden,
            });
        }
        node.id = self.doc.id();
        let id = node.id;
        if let Some((asset, picture, r)) = self.badge(s, &shape_name, node.rect) {
            node.group = self.subgroup(cx);
            let mut icon = Node {
                id: self.doc.id(),
                shape: if asset.is_some() {
                    Shape::Icon
                } else {
                    Shape::Text
                },
                rect: r,
                label: String::new(),
                asset,
                tail: None,
                style: NodeStyle {
                    rotation: node.style.rotation,
                    opacity: node.style.opacity,
                    picture,
                    ..Default::default()
                }
                .into(),
                ..node.clone()
            };
            icon.text.position = LabelPosition::Center;
            around(&mut icon, node.rect);
            self.doc.nodes.push(node);
            self.doc.nodes.push(icon);
        } else {
            self.doc.nodes.push(node);
        }
        if contains && let Some(node) = self.doc.node(id).cloned() {
            self.container(c, &node, None, folds, cx);
        }
        Ok(Placed {
            node: Some(id),
            rect: cell_rect,
            rotation,
            hidden,
        })
    }

    /// 今のグループの中に作るグループ。深すぎるときは今のグループのままにする。
    fn subgroup(&mut self, cx: &mut Context) -> Option<Id> {
        if cx.depth + 4 > nesting::MAX_DEPTH {
            return cx.group;
        }
        cx.depth += 1;
        let id = self.doc.id();
        if cx.group.is_some() {
            self.doc.groups.entry(id).or_default().parent = cx.group;
        }
        Some(id)
    }
    /// 図形 `head` を、子を入れる容器にする。`band` は見出しの帯と、帯が上にあるか。
    fn container(
        &mut self,
        c: &Cell,
        head: &Node,
        band: Option<(&Node, bool)>,
        folded: bool,
        cx: &mut Context,
    ) {
        if cx.depth + 4 > nesting::MAX_DEPTH {
            return;
        }
        cx.depth += 1;
        let r = head.rect;
        let mut size = c.geometry.alternate;
        if folded && size.is_none() {
            // 開いたときの大きさがなければ、子が収まる大きさにする
            size = Some(Point::new(
                r.w.max(c.extent.x + 10.),
                r.h.max(c.extent.y + 10.),
            ));
        }
        let mut other = vec![];
        if let Some(size) = size {
            let whole = Rect {
                x: 0.,
                y: 0.,
                w: size.x.max(1.),
                h: size.y.max(1.),
            };
            other.push((head.id, whole));
            if let Some((band, horizontal)) = band {
                let header = (c.style.num("startSize").unwrap_or(23.)).max(1.);
                let mut r = whole;
                if horizontal {
                    r.h = header.min(whole.h);
                } else {
                    r.w = header.min(whole.w);
                }
                other.push((band.id, r));
            }
        }
        let group = self.doc.id();
        self.doc.groups.insert(
            group,
            GroupInfo {
                parent: None,
                head: Some(head.id),
                folded,
                other,
            },
        );
        cx.group = Some(group);
    }

    /// 図形の中に置く小さな画像（`shape=label` の画像と、AWS のグループのアイコン）と、その範囲。
    fn badge(&mut self, s: &Style, name: &str, r: Rect) -> Option<(Option<Id>, String, Rect)> {
        if name == "mxgraph.aws4.group" {
            let asset = self.catalog(icons::group(s)?)?;
            let side = 25f64.min(r.w).min(r.h);
            return Some((
                Some(asset),
                String::new(),
                Rect {
                    w: side,
                    h: side,
                    ..r
                },
            ));
        }
        if name != "label" {
            return None;
        }
        let uri = s.get("image")?;
        let asset = self.image(uri);
        let mut picture = String::new();
        if asset.is_none() {
            if uri.starts_with("data:") || uri.len() > 65536 {
                return None;
            }
            picture = uri.to_owned();
        }
        let w = s.num("imageWidth").unwrap_or(24.).clamp(1., 10000.);
        let h = s.num("imageHeight").unwrap_or(24.).clamp(1., 10000.);
        let gap = s.num("spacing").unwrap_or(2.) + 5.;
        let x = match s.get("imageAlign") {
            Some("center") => (r.w - w) / 2.,
            Some("right") => r.w - w - gap,
            _ => gap,
        };
        let y = match s.get("imageVerticalAlign") {
            Some("top") => gap,
            Some("bottom") => r.h - h - gap,
            _ => (r.h - h) / 2.,
        };
        let (x, y) = (r.x + x, r.y + y);
        Some((asset, picture, Rect { x, y, w, h }))
    }
    /// 略称を書いた角丸の札。
    fn tile(&mut self, text: &str, fill: u32) -> Option<Id> {
        let size = if text.chars().count() > 3 { 17. } else { 21. };
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='64' height='64'><rect width='64' height='64' rx='6' fill='#{fill:06x}'/><text x='32' y='{}' font-size='{size}' font-weight='bold' text-anchor='middle' fill='#ffffff' font-family='Segoe UI, Arial, sans-serif'>{}</text></svg>",
            32. + size * 0.36,
            render::escape(text)
        );
        self.add_asset(svg.as_bytes())
    }
    fn catalog(&mut self, index: usize) -> Option<Id> {
        let entry = catalog::all().get(index)?;
        if let Some(a) = self.doc.assets.iter().find(|a| a.svg == entry.svg) {
            return Some(a.id);
        }
        if self.doc.assets.len() >= MAX_ASSETS
            || self.asset_bytes + entry.svg.len() > MAX_ASSET_BYTES
        {
            return None;
        }
        self.asset_bytes += entry.svg.len();
        catalog::place(&mut self.doc, index).ok()
    }
    /// 図形の名前を yydraw の図形に対応付ける。
    fn look(&self, s: &Style, name: &str, quarter: u8) -> Look {
        use Shape::*;
        if name == "image" || name == "icon" || s.named("image") {
            if let Some(icon) = s.get("image").and_then(exported_icon) {
                return Look::Icon(icon);
            }
            return Look::Image;
        }
        if let Some(stencil) = name
            .strip_prefix("stencil(")
            .and_then(|v| v.strip_suffix(')'))
        {
            return match drawio::decompress(stencil, 4 * 1024 * 1024) {
                Ok(xml) => Look::Outline(xml),
                Err(_) => Look::Shape(Rectangle),
            };
        }
        let rectangle = if s.on("rounded") { Rounded } else { Rectangle };
        // 向きのある図形: 右・下・左・上
        let turn = |shapes: [Shape; 4]| shapes[usize::from(quarter)];
        // クラウドの図形の名前が標準図形と偶然一致しないよう、分類ごとに見る
        let short = ["flowchart.", "basic.", "arrows2.", "arrows.", "general."]
            .iter()
            .find_map(|p| {
                name.strip_prefix("mxgraph.")
                    .and_then(|n| n.strip_prefix(p))
            });
        let shape = match short.unwrap_or(name) {
            "" | "rectangle" | "rect" | "label" | "swimlane" | "table" | "tableRow"
            | "partialRectangle" => rectangle,
            "ellipse" | "doubleEllipse" | "circle" | "oval" | "start_1" | "start_2"
            | "on-page_reference" | "or" | "summing_function" => Ellipse,
            "rhombus" | "decision" | "sortShape" | "sort" => Diamond,
            "text" | "group" | "edgeLabel" => Text,
            "triangle" | "acute_triangle" | "merge_or_storage" | "extract_or_measurement" => {
                match (short, quarter) {
                    (Some("merge_or_storage"), _) => return Look::Outline(MERGE.into()),
                    (Some(_), _) | (None, 1 | 3) => Triangle,
                    (None, 0) => return Look::Outline(TRIANGLE_RIGHT.into()),
                    _ => return Look::Outline(TRIANGLE_LEFT.into()),
                }
            }
            "orthogonal_triangle" => RightTriangle,
            "cylinder" | "cylinder2" | "cylinder3" | "datastore" | "database" | "direct_data" => {
                Cylinder
            }
            "cloud" => Cloud,
            // draw.io の六角形は左右が頂点（yydraw の「六角形」は上下が頂点）
            "hexagon" | "preparation" => {
                if quarter % 2 == 1 {
                    Hexagon
                } else {
                    FlowPreparation
                }
            }
            "octagon" | "octagon2" => Octagon,
            "pentagon" => Pentagon,
            "parallelogram" | "data" => Parallelogram,
            "trapezoid" | "manual_operation" => Trapezoid,
            "process" | "predefined_process" => FlowProcessDouble,
            "document" | "document2" | "tape" => FlowDocument,
            "multi-document" => FlowMultiDocument,
            "terminator" => FlowTerminator,
            "manualInput" | "manual_input" => FlowManualInput,
            "offPageConnector" | "off-page_reference" => FlowOffpage,
            "delay" => FlowDelay,
            "step" | "chevron" | "chevronArrow" => Chevron,
            "singleArrow" | "arrow" => turn([ArrowRight, ArrowDown, ArrowLeft, ArrowUp]),
            "doubleArrow" | "twoWayArrow" => turn([ArrowBoth, ArrowUpDown, ArrowBoth, ArrowUpDown]),
            "quadArrow" => ArrowFourWay,
            "bendArrow" | "bentArrow" => ArrowBent,
            "uTurnArrow" | "uturnArrow" => ArrowUTurn,
            "callout" | "rectCallout" | "rectangular_callout" => CalloutRect,
            "roundRectCallout" => CalloutRounded,
            "ovalCallout" | "oval_callout" => CalloutOval,
            "cloudCallout" | "cloud_callout" => CalloutCloud,
            "cross" => Plus,
            "x" => Multiply,
            "4_point_star" | "4_point_star_2" => Star4,
            "star" | "5_point_star" => Star5,
            "6_point_star" => Star6,
            "8_point_star" => Star8,
            "heart" => Heart,
            "moon" => Moon,
            "sun" => Sun,
            "flash" => Lightning,
            "donut" => Donut,
            "curlyBracket" => LeftBrace,
            "waypoint" => Junction,
            "umlActor" | "actor" | "user" => return Look::Outline(ACTOR.into()),
            _ => match s.get("perimeter") {
                Some("ellipsePerimeter") => Ellipse,
                Some("rhombusPerimeter") => Diamond,
                Some("parallelogramPerimeter") => Parallelogram,
                Some("trapezoidPerimeter") => Trapezoid,
                Some("hexagonPerimeter" | "hexagonPerimeter2") => FlowPreparation,
                _ if s.named("ellipse") => Ellipse,
                _ if s.named("rhombus") => Diamond,
                _ => rectangle,
            },
        };
        Look::Shape(shape)
    }

    /// データ URI の画像を素材にする。外部の URL・使えない形式は `None`。
    fn image(&mut self, uri: &str) -> Option<Id> {
        if let Some(found) = self.images.get(uri) {
            return *found;
        }
        let asset = data_uri(uri).and_then(|bytes| self.add_asset(&bytes));
        let asset = asset.or_else(|| self.catalog(icons::image(uri)?));
        self.images.insert(uri.to_owned(), asset);
        asset
    }
    fn add_asset(&mut self, bytes: &[u8]) -> Option<Id> {
        if self.doc.assets.len() >= MAX_ASSETS || self.asset_bytes + bytes.len() > MAX_ASSET_BYTES {
            return None;
        }
        let source = "draw.io".to_owned();
        let mut asset = self
            .renderer
            .normalize_asset(bytes, String::new(), source, 0)
            .ok()?;
        if let Some(a) = self.doc.assets.iter().find(|a| a.svg == asset.svg) {
            return Some(a.id);
        }
        if self.asset_bytes + asset.svg.len() > MAX_ASSET_BYTES
            || asset.svg.len() > 8 * 1024 * 1024
            || render::validate_svg(&asset.svg).is_err()
        {
            return None;
        }
        self.asset_bytes += asset.svg.len();
        asset.id = self.doc.id();
        asset.name = format!("draw.io の画像 {}", self.doc.assets.len() + 1);
        let id = asset.id;
        self.doc.assets.push(asset);
        Some(id)
    }
    fn outline(&mut self, xml: &str, rect: Rect) -> Option<Id> {
        let svg = outline_svg(xml, rect.w, rect.h)?;
        if let Some(found) = self.images.get(&svg) {
            return *found;
        }
        let asset = self.add_asset(svg.as_bytes());
        self.images.insert(svg, asset);
        asset
    }

    /// 線に付いた文字。位置は線に沿った割合と、そこからのずれで持つ。
    fn line_label(&self, c: &Cell, background: u32) -> LineLabel {
        let (s, g) = (&c.style, &c.geometry);
        let size = s.num("fontSize").unwrap_or(11.).clamp(4., 512.);
        let (text, markdown) = self.text(c, s.font_style(0));
        let block = label::layout(&text, markdown, size);
        let along = if g.relative { (g.x, g.y) } else { (0., 0.) };
        LineLabel {
            text,
            place: Place {
                at: along.0.clamp(-1., 1.),
                shift: along.1,
                offset: Point::new(
                    g.offset.x
                        + match s.get("align") {
                            Some("left") => block.width / 2.,
                            Some("right") => -block.width / 2.,
                            _ => 0.,
                        },
                    g.offset.y
                        + match s.get("verticalAlign") {
                            Some("top") => block.height / 2.,
                            Some("bottom") => -block.height / 2.,
                            _ => 0.,
                        },
                ),
            },
            size,
            color: s.color("fontColor").flatten().unwrap_or(0),
            background: s
                .get("labelBackgroundColor")
                .map_or(Some(Some(background)), color)
                .unwrap_or(Some(background)),
            markdown,
        }
    }

    fn edge(&mut self, wiring: Wiring, i: usize, labels: &[usize], lines: &mut Lines) {
        let Wiring {
            scene,
            nodes,
            index,
            background,
        } = wiring;
        let Scene {
            cells,
            contexts,
            placed,
        } = scene;
        let c = &cells[i];
        let s = &c.style;
        let cx = contexts[i];
        let g = &c.geometry;
        let abs = |p: Point| Point::new(p.x + cx.origin.x, p.y + cx.origin.y);
        // 線の途中につなぐ端（相手の線と、線に沿った割合）
        let on = |k: usize, t: Option<usize>| {
            c.on[k].or_else(|| t.filter(|t| cells[*t].edge).map(|t| (t, 0.5)))
        };
        let on = [on(0, c.source), on(1, c.target)];
        let source = terminal(cells, placed, c.source, cx.hidden);
        let target = terminal(cells, placed, c.target, cx.hidden);
        let position = |t: Option<usize>, free: Option<Point>, prefix: &str| -> Option<Point> {
            match t {
                Some(t) => {
                    if let Some(p) = placed[t] {
                        Some(fixed(s, prefix, p.rect).map_or(p.rect.center(), |q| p.turned(q)))
                    } else {
                        // 線につながる線は、相手の線の中ほどにつなぐ
                        let path = lines.paths.get(&t).cloned();
                        let path = path.unwrap_or_else(|| edge_points(scene, t, 1));
                        Some(geometry::along(&path, 0.5, 0.))
                    }
                }
                None => free.map(abs),
            }
        };
        let (Some(a), Some(b)) = (
            position(source, g.source, "exit"),
            position(target, g.target, "entry"),
        ) else {
            return; // 端の決まらない線は draw.io でも表示されない
        };
        let waypoints: Vec<Point> = g.points.iter().map(|p| abs(*p)).collect();
        let edge_style = s.get("edgeStyle").unwrap_or("none");
        // 二重線（矢じりは描かれない）
        let link = s.shape() == "link";
        let wide = wide(s);
        let entity = edge_style == "entityRelationEdgeStyle";
        let isometric = edge_style == "isometricEdgeStyle";
        let straight = edge_style == "none" || edge_style.is_empty() || link || isometric || entity;
        let shape_rect = |t: Option<usize>, p: Point| {
            t.and_then(|t| placed[t]).map_or(
                Rect {
                    x: p.x,
                    y: p.y,
                    w: 0.,
                    h: 0.,
                },
                |p| p.rect,
            )
        };
        let fixed_end = |t: Option<usize>, p: Point, prefix: &str| match t.and_then(|t| placed[t]) {
            Some(t) => fixed(s, prefix, t.rect),
            None => Some(p),
        };
        let waypoints = if entity {
            let end = |t: Option<usize>, p: Point, prefix: &str| match fixed_end(t, p, prefix) {
                Some(p) => shape_rect(None, p),
                None => shape_rect(t, p),
            };
            let segment = s.num("segment").unwrap_or(30.).clamp(0., 1e4);
            entity_bends(end(source, a, "exit"), end(target, b, "entry"), segment)
        } else if isometric && waypoints.is_empty() {
            isometric_bends(a, b, s.get("elbow") == Some("vertical"))
        } else {
            waypoints
        };
        let curved = s.on("curved");
        // 直交線の出入りする辺と折れ点（自分に戻る線は、右から出て下へ戻す）
        let looped = source.is_some() && source == target && waypoints.is_empty();
        let plain = !straight && !looped;
        let elbow = (edge_style == "elbowEdgeStyle").then(|| s.get("elbow") != Some("vertical"));
        let (sides, bends) = if plain {
            orthogonal_ends(
                [shape_rect(source, a), shape_rect(target, b)],
                [fixed_end(source, a, "exit"), fixed_end(target, b, "entry")],
                &waypoints,
                elbow,
                ["sourcePortConstraint", "targetPortConstraint"].map(|key| match s.get(key) {
                    Some("eastwest" | "east" | "west") => Some(true),
                    Some("northsouth" | "north" | "south") => Some(false),
                    _ => None,
                }),
            )
        } else {
            ([a, b], vec![])
        };
        let attach = |t: Option<usize>, own: Point, prefix: &str, next: Point| {
            let Some(p) = t.and_then(|t| placed[t]) else {
                return (Endpoint::Free(own), None);
            };
            let next = p.unturned(next);
            let node = p
                .node
                .and_then(|id| nodes.get(&id))
                .map(|n| &self.doc.nodes[*n]);
            let shape = node.map_or(Shape::Rectangle, |n| n.shape);
            let at = fixed(s, prefix, p.rect);
            let floating = at.is_none();
            // 線の端は、図形の縁（中心から見た向き）に止まる
            let project = floating || s.get(&format!("{prefix}Perimeter")) != Some("0");
            let point = at.unwrap_or_else(|| {
                if looped {
                    let c = p.rect.center();
                    return if prefix == "exit" {
                        Point::new(p.rect.x + p.rect.w, c.y)
                    } else {
                        Point::new(c.x, p.rect.y + p.rect.h)
                    };
                }
                if straight {
                    border(p.rect, next)
                } else {
                    sides[usize::from(prefix != "exit")]
                }
            });
            let point = match shape {
                Shape::Ellipse | Shape::Diamond if project => perimeter(shape, p.rect, point),
                _ => point,
            };
            let point = p.turned(point);
            let Some(n) = node else {
                return (Endpoint::Free(point), None);
            };
            let end = nearest_port(n, point);
            // 接続点と違う位置は、その位置に固定する
            let exact = !project
                || !floating && shape == Shape::Cylinder
                || matches!(
                    shape,
                    Shape::Rectangle
                        | Shape::Rounded
                        | Shape::Frame
                        | Shape::Text
                        | Shape::Ellipse
                        | Shape::Diamond
                );
            let pin = match end {
                Endpoint::Attached { side, .. }
                    if exact && ports::point(n, side).distance(point) > 0.05 =>
                {
                    let q = n.unturned(point);
                    let ratio =
                        Point::new((q.x - n.rect.x) / n.rect.w, (q.y - n.rect.y) / n.rect.h);
                    Some((side, ratio))
                }
                _ => None,
            };
            (end, pin)
        };
        let (start, start_pin) = attach(source, a, "exit", waypoints.first().copied().unwrap_or(b));
        let (end, end_pin) = attach(target, b, "entry", waypoints.last().copied().unwrap_or(a));
        // 端の図形の余白の中にある途中点は、線が図形を避けられなくなるので省く
        let mut waypoints = waypoints;
        if plain {
            waypoints = bends;
        } else if !straight {
            let near = |e: Endpoint, p: &Point| match e {
                Endpoint::Attached { node, .. } => nodes
                    .get(&node)
                    .is_some_and(|n| self.doc.nodes[*n].frame().expand(NODE_MARGIN).contains(*p)),
                _ => false,
            };
            while waypoints.first().is_some_and(|p| near(start, p)) {
                waypoints.remove(0);
            }
            while waypoints.last().is_some_and(|p| near(end, p)) {
                waypoints.pop();
            }
        }
        self.edges = true;
        let jump = s.get("jumpStyle").is_some_and(|j| j != "none");
        if jump && self.jumps.is_none() {
            self.jumps = Some((s.num("jumpSize").unwrap_or(6.) / 2.).clamp(0.5, 100.));
        }
        let own = !c.value.trim().is_empty();
        let text_cells: Vec<usize> = own
            .then_some(i)
            .into_iter()
            .chain(labels.iter().copied())
            .filter(|i| !cells[*i].value.trim().is_empty())
            .collect();
        let mut texts: Vec<LineLabel> = text_cells
            .iter()
            .map(|i| self.line_label(&cells[*i], background))
            .collect();
        let main = (!texts.is_empty()).then(|| texts.remove(0));
        let main_cell = text_cells.first().map_or(c, |i| &cells[*i]);
        // 帯だけの線は、線の太さが帯の幅になる
        let bare = matches!(s.shape(), "filledEdge" | "pipe");
        let width = if bare {
            1.
        } else {
            s.num("strokeWidth").unwrap_or(1.).clamp(0.1, 100.)
        };
        let mut line_style = LineStyle {
            start: head(s, "start"),
            end: head(s, "end"),
            dash: dashes(s, width),
            double: link,
            wide,
            pull: curved || plain,
            opacity: (u32::from(opacity(s, "opacity")) * u32::from(opacity(s, "strokeOpacity"))
                / 100) as u8,
            shadow: s.on("shadow"),
            pins: [start_pin, end_pin],
            labels: texts,
            underline: main_cell.style.font_style(0) & 4 != 0 && main.is_some(),
            font: self.font(main_cell),
            meta: c.meta.clone(),
            ..Default::default()
        };
        if line_style.dash == style::LINE_DASH {
            line_style.dash.clear();
        }
        if let Some(l) = &main {
            line_style.label_size = l.size;
            line_style.label_background = l.background;
            line_style.label_place = Some(l.place);
        }
        let mut connector = Connector {
            id: lines.ids[&i],
            start,
            end,
            waypoints,
            orthogonal: !straight,
            arrow_start: !link && !bare && s.get("startArrow").is_some_and(|a| a != "none"),
            arrow_end: !link && !bare && s.get("endArrow") != Some("none"),
            jump: match (jump, s.on("yyJump")) {
                (true, true) => Jump::Always,
                (true, false) => Jump::Auto,
                _ => Jump::Never,
            },
            color: s
                .color("strokeColor")
                .unwrap_or(Some(0))
                .unwrap_or(0xffffff),
            width,
            dashed: s.on("dashed"),
            label: main.as_ref().map_or(String::new(), |l| l.text.clone()),
            corner_radius: if s.get("rounded").is_none_or(|r| r == "1") && !curved {
                (s.num("arcSize").unwrap_or(20.) / 2.).clamp(0., 10000.)
            } else {
                0.
            },
            group: cx.group,
            text: TextStyle {
                color: main.as_ref().map_or(0, |l| l.color),
                markdown: main.as_ref().is_none_or(|l| l.markdown),
                ..Default::default()
            },
            curved,
            layer: if cx.hidden {
                self.hidden_layer()
            } else {
                cx.layer
            },
            style: line_style.into(),
        };
        if straight {
            let mut path = vec![a];
            path.extend(&connector.waypoints);
            path.push(b);
            restore_route(&mut connector, s, &path, cx.origin, index);
        }
        if lines.carriers.contains(&i) {
            lines.paths.insert(i, index.route(&connector).points);
        }
        // 折れ点を通る線が draw.io と違う形になるなら、折れ点をそのまま結ぶ
        if plain && !connector.waypoints.is_empty() {
            let mut line = connector.clone();
            line.curved = false;
            let route = index.route(&line).points;
            let mut length = 0.;
            let mut bent = vec![index.endpoint(&line, false)];
            bent.extend(&line.waypoints);
            bent.push(index.endpoint(&line, true));
            for w in bent.windows(2) {
                length += w[0].distance(w[1]);
            }
            let own: f64 = route.windows(2).map(|w| w[0].distance(w[1])).sum();
            if (own - length).abs() > 1. {
                connector.orthogonal = false;
            }
        }
        // yydraw の既定の位置の文字は、線に合わせて動くままにする
        if let Some(place) = connector.style.label_place {
            let points = index.route(&connector).points;
            let usual = label::connector_area(label::connector_anchor(&points)).center();
            if place.point(&points).distance(usual) < 0.05 {
                connector.style.label_place = None;
            }
        }
        for (k, on) in on.into_iter().enumerate() {
            let Some((line, at)) = on.filter(|on| on.0 != i) else {
                continue;
            };
            let free = [connector.start, connector.end].map(|e| match e {
                Endpoint::Free(p) => p,
                _ => Point::default(),
            });
            let points = lines.points.entry(connector.id).or_insert(free);
            points[k] = free[k];
            if let Some(line) = lines.ids.get(&line) {
                connector.attach(k == 1, Endpoint::OnLine { line: *line, at });
            }
        }
        self.doc.connectors.push(connector);
    }

    /// 最初のページと同じレイヤーのページは、レイヤーを共通にする。
    fn share_layers(&mut self) {
        let first = self.doc.pages[0].layers.take().unwrap_or_default();
        let names = |l: &PageLayers| -> Vec<(String, bool)> {
            let list = l.layers.iter().filter(|l| l.name != HIDDEN_LAYER);
            list.map(|l| (l.name.clone(), l.visible)).collect()
        };
        let mut shared = first.clone();
        for page in &mut self.doc.pages[1..] {
            let Some(own) = page.layers.take() else {
                continue;
            };
            let empty = page.nodes.is_empty() && page.connectors.is_empty();
            if !(empty && own.layers.len() <= 1) && names(&own) != names(&first) {
                page.layers = Some(own);
                continue;
            }
            let map: HashMap<Id, Id> = (own.layers.into_iter().enumerate())
                .map(|(i, l)| {
                    let same = |s: &&Layer| s.name == HIDDEN_LAYER;
                    let to = if l.name == HIDDEN_LAYER {
                        shared.layers.iter().find(same).map(|s| s.id)
                    } else {
                        shared.layers.get(i).map(|s| s.id)
                    };
                    let id = to.unwrap_or(l.id);
                    if to.is_none() {
                        shared.layers.push(l.clone());
                    }
                    (l.id, id)
                })
                .collect();
            for n in &mut page.nodes {
                n.layer = map[&n.layer];
            }
            for c in &mut page.connectors {
                c.layer = map[&c.layer];
            }
        }
        (self.doc.layers, self.doc.active_layer) = (shared.layers, shared.active);
    }

    fn finish(mut self, pages: Vec<Page>) -> Result<Document> {
        self.doc.pages = pages;
        self.share_layers();
        if self.edges {
            self.doc.jumps = self.jumps.is_some();
        }
        if let Some(r) = self.jumps {
            self.doc.jump_radius = r;
        } else {
            // 交差のアーチを後から有効にできるよう、線の設定は自動にしておく
            for c in self.doc.pages.iter_mut().flat_map(|p| &mut p.connectors) {
                c.jump = Jump::Auto;
            }
        }
        // フォントは文書で 1 つなので、いちばん多く使われているものにする
        let most = self.fonts.iter().map(|f| f.1).max();
        if let Some((name, _)) = self.fonts.iter().find(|f| Some(f.1) == most)
            && name != "Helvetica"
        {
            self.doc.font_family = font_name(name);
        }
        let family = self.doc.font_family.clone();
        for page in &mut self.doc.pages {
            let nodes = page.nodes.iter_mut().map(|n| &mut n.style.font);
            let lines = page.connectors.iter_mut().map(|c| &mut c.style.font);
            for font in nodes.chain(lines).filter(|f| **f == family) {
                font.clear();
            }
        }
        self.doc.nodes = std::mem::take(&mut self.doc.pages[0].nodes);
        self.doc.connectors = std::mem::take(&mut self.doc.pages[0].connectors);
        self.doc.validate()?;
        Ok(self.doc)
    }
}

/// `%name%` を、包んでいる要素の属性の値にする。
fn placeholders(value: &str, object: roxmltree::Node) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let found = rest.find('%').and_then(|end| {
            let name = &rest[..end];
            (name != "label")
                .then(|| object.attribute(name))
                .flatten()
                .map(|v| (v, end))
        });
        match found {
            Some((v, end)) if out.len() + v.len() <= 1024 * 1024 => {
                out.push_str(v);
                rest = &rest[end + 1..];
            }
            _ => out.push('%'),
        }
    }
    out + rest
}
fn geometry(cell: roxmltree::Node) -> Result<Geometry> {
    let mut out = Geometry::default();
    let Some(g) = cell.children().find(|n| n.has_tag_name("mxGeometry")) else {
        return Ok(out);
    };
    let get = |key| number(g, key).map(Option::unwrap_or_default);
    out.x = get("x")?;
    out.y = get("y")?;
    out.w = get("width")?.max(0.);
    out.h = get("height")?.max(0.);
    out.relative = g.attribute("relative") == Some("1");
    let point = |n: roxmltree::Node| -> Result<Point> {
        Ok(Point::new(
            number(n, "x")?.unwrap_or(0.),
            number(n, "y")?.unwrap_or(0.),
        ))
    };
    for n in g.children().filter(|n| n.is_element()) {
        match n.attribute("as") {
            Some("sourcePoint") => out.source = Some(point(n)?),
            Some("targetPoint") => out.target = Some(point(n)?),
            Some("offset") => out.offset = point(n)?,
            Some("alternateBounds") => {
                let size = |key| number(n, key).map(|v| v.filter(|v| *v >= 1.));
                out.alternate =
                    (size("width")?.zip(size("height")?)).map(|(w, h)| Point::new(w, h));
            }
            Some("points") => {
                for p in n.children().filter(|n| n.is_element()) {
                    out.points.push(point(p)?);
                }
                if out.points.len() > 1000 {
                    return Err("draw.io の線の途中点が多すぎます".into());
                }
            }
            _ => {}
        }
    }
    Ok(out)
}
/// 親の範囲から求めた、セルの範囲。
fn cell_rect(g: &Geometry, parent: &Context) -> Rect {
    let (x, y) = if g.relative {
        (
            g.x * parent.size.x + g.offset.x,
            g.y * parent.size.y + g.offset.y,
        )
    } else {
        (g.x, g.y)
    };
    Rect {
        x: parent.origin.x + x,
        y: parent.origin.y + y,
        w: g.w,
        h: g.h,
    }
}
/// 大きさを持たない入れ物（`transparentBounds`）の、子を囲む範囲。
fn around_children(cells: &[Cell], c: &Cell, origin: Point) -> Option<Rect> {
    let bounds = c
        .children
        .iter()
        .filter(|i| cells[**i].vertex && !cells[**i].geometry.relative)
        .map(|i| {
            let g = &cells[*i].geometry;
            Rect {
                x: origin.x + g.x,
                y: origin.y + g.y,
                w: g.w,
                h: g.h,
            }
        })
        .reduce(|a, b| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            Rect {
                x,
                y,
                w: (a.x + a.w).max(b.x + b.w) - x,
                h: (a.y + a.h).max(b.y + b.h) - y,
            }
        })?;
    let padding = c.style.num("groupPadding").unwrap_or(0.).clamp(0., 1000.);
    let mut out = bounds.expand(padding);
    if c.style.shape() == "swimlane" {
        let head = c.style.num("startSize").unwrap_or(23.).clamp(0., 1000.);
        if c.style.get("horizontal") == Some("0") {
            out.x -= head;
            out.w += head;
        } else {
            out.y -= head;
            out.h += head;
        }
    }
    Some(out)
}
/// 図形の子が受け継ぐもの。
fn inside(rect: Rect, cx: Context) -> Context {
    Context {
        origin: Point::new(rect.x, rect.y),
        size: Point::new(rect.w, rect.h),
        ..cx
    }
}
/// 親を子より先に並べる。循環・深すぎる親子はエラーにする。
fn depth_first(cells: &[Cell]) -> Result<Vec<usize>> {
    let mut order = Vec::with_capacity(cells.len());
    let mut stack: Vec<(usize, usize)> = (0..cells.len())
        .rev()
        .filter(|i| cells[*i].parent.is_none())
        .map(|i| (i, 0))
        .collect();
    while let Some((i, depth)) = stack.pop() {
        if depth > MAX_DEPTH {
            return Err("draw.io の図の親子関係が深すぎます".into());
        }
        order.push(i);
        stack.extend(cells[i].children.iter().rev().map(|c| (*c, depth + 1)));
    }
    if order.len() != cells.len() {
        return Err("draw.io の図の親子関係が循環しています".into());
    }
    Ok(order)
}
/// 線の端の図形。表示しない設定の図形につながる線は、見えている親につなぐ。
fn terminal(
    cells: &[Cell],
    placed: &[Option<Placed>],
    cell: Option<usize>,
    hidden: bool,
) -> Option<usize> {
    let start = cell.filter(|i| cells[*i].vertex || cells[*i].edge)?;
    let mut at = start;
    while !hidden && placed[at].is_some_and(|p| p.hidden) {
        match cells[at].parent.filter(|p| placed[*p].is_some()) {
            Some(p) => at = p,
            None => return Some(start),
        }
    }
    Some(at)
}
/// 線のおおよその経路（端の図形の中心と途中点）。
fn edge_points(scene: Scene, i: usize, depth: usize) -> Vec<Point> {
    let Scene {
        cells,
        contexts,
        placed,
    } = scene;
    let c = &cells[i];
    let o = contexts[i].origin;
    let abs = |p: Point| Point::new(p.x + o.x, p.y + o.y);
    let middle: Vec<Point> = c.geometry.points.iter().map(|p| abs(*p)).collect();
    let end = |t: Option<usize>, free: Option<Point>, prefix: &str| match t {
        Some(t) if placed[t].is_some() => {
            let p = placed[t]?;
            let at = fixed(&c.style, prefix, p.rect).map_or(p.rect.center(), |q| p.turned(q));
            Some((at, Some(p)))
        }
        Some(t) if cells[t].edge && depth < 8 => Some((
            geometry::along(&edge_points(scene, t, depth + 1), 0.5, 0.),
            None,
        )),
        _ => free.map(|p| (abs(p), None)),
    };
    let a = end(c.source, c.geometry.source, "exit");
    let b = end(c.target, c.geometry.target, "entry");
    let clip = |p: Option<(Point, Option<Placed>)>, next: Option<Point>| {
        p.map(|(p, at)| match (at, next) {
            (Some(q), Some(n)) if p == q.rect.center() => q.turned(border(q.rect, q.unturned(n))),
            _ => p,
        })
    };
    let first = middle.first().copied().or(b.map(|b| b.0));
    let last = middle.last().copied().or(a.map(|a| a.0));
    let mut out = vec![];
    out.extend(clip(a, first));
    out.extend(&middle);
    out.extend(clip(b, last));
    if out.is_empty() {
        out.push(o);
    }
    out
}
/// `exitX`・`entryX` などで決めた接続の位置。
fn fixed(s: &Style, prefix: &str, r: Rect) -> Option<Point> {
    let get = |k: &str| s.num(&format!("{prefix}{k}"));
    Some(Point::new(
        r.x + get("X")? * r.w + get("Dx").unwrap_or(0.),
        r.y + get("Y")? * r.h + get("Dy").unwrap_or(0.),
    ))
}
/// 中心から `to` へ向かう線が矩形の縁を通る点。
fn border(r: Rect, to: Point) -> Point {
    let c = r.center();
    let (dx, dy) = (to.x - c.x, to.y - c.y);
    let k = (r.w / 2. / dx.abs()).min(r.h / 2. / dy.abs());
    if k.is_finite() {
        Point::new(c.x + dx * k, c.y + dy * k)
    } else {
        Point::new(r.x + r.w, c.y)
    }
}
/// 楕円・ひし形の中心から `to` へ向かう線が縁を通る点。
fn perimeter(shape: Shape, r: Rect, to: Point) -> Point {
    let c = r.center();
    let (x, y) = ((to.x - c.x) / (r.w / 2.), (to.y - c.y) / (r.h / 2.));
    let k = if shape == Shape::Ellipse {
        x.hypot(y)
    } else {
        x.abs() + y.abs()
    };
    if k < 1e-9 || !k.is_finite() {
        return to;
    }
    Point::new(c.x + (to.x - c.x) / k, c.y + (to.y - c.y) / k)
}
/// `n` の回転に合わせて、枠 `whole` の中の図形の位置を直す。
fn around(n: &mut Node, whole: Rect) {
    let p = style::rotate(n.rect.center(), whole.center(), n.style.rotation);
    n.rect.x = p.x - n.rect.w / 2.;
    n.rect.y = p.y - n.rect.h / 2.;
}
fn font_name(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).collect()
}
/// `<object>` のリンク・ツールチップ・独自の属性。
fn meta(o: roxmltree::Node) -> Meta {
    let get = |key| truncate(o.attribute(key).unwrap_or(""), 65536);
    Meta {
        link: get("link"),
        tooltip: get("tooltip"),
        attributes: o
            .attributes()
            .filter(|a| {
                !matches!(
                    a.name(),
                    "id" | "label" | "link" | "tooltip" | "placeholders" | "placeholder"
                )
            })
            .take(1000)
            .map(|a| (truncate(a.name(), 1024), truncate(a.value(), 65536)))
            .collect(),
    }
}
/// 不透明度（%）。
fn opacity(s: &Style, key: &str) -> u8 {
    s.num(key).unwrap_or(100.).clamp(0., 100.).round() as u8
}
/// 破線の型（DIP）。実線なら空。
fn dashes(s: &Style, width: f64) -> Vec<f64> {
    if !s.on("dashed") {
        return vec![];
    }
    let scale = if s.on("fixDash") {
        1.
    } else {
        width.clamp(0.1, 100.)
    };
    let dash: Vec<f64> = s
        .get("dashPattern")
        .unwrap_or("3 3")
        .split([' ', ','])
        .filter_map(|v| v.parse::<f64>().ok())
        .filter(|v| (0.0..=1000.).contains(v))
        .take(16)
        .map(|v| (v * scale * 1000.).round() / 1000.)
        .collect();
    if dash.iter().sum::<f64>() < 0.1 {
        return vec![3. * scale, 3. * scale];
    }
    dash
}
/// 図形の塗り・線・文字の配置の書式。
fn node_style(s: &Style, width: f64, fill: Option<u32>, stroke: Option<u32>) -> NodeStyle {
    let pad = |key: &str| s.num(key).unwrap_or(0.);
    let spacing = s.num("spacing").unwrap_or(2.);
    let own: Vec<f64> = s
        .get("yyPad")
        .unwrap_or("")
        .split(' ')
        .filter_map(|v| v.parse().ok())
        .filter(|v: &f64| v.is_finite() && v.abs() <= 1e7)
        .collect();
    let padding = if let Ok(own) = <[f64; 4]>::try_from(own) {
        own
    } else if spacing == 0. {
        // yydraw の書き出しは、文字の位置を余白で表す
        [0.; 4]
    } else {
        ["spacingLeft", "spacingTop", "spacingRight", "spacingBottom"]
            .map(|key| pad(key) + spacing - 2.)
    };
    let mut padding = padding;
    if s.on("boundedLbl") && s.get("shape").is_some_and(|v| v.starts_with("cylinder")) {
        // 円柱の文字は、ふたを除いた範囲に置く
        let size = s.num("size").unwrap_or(15.).clamp(0., 1000.);
        padding[1] += size * 2.;
        padding[3] += size * 0.3;
    }
    NodeStyle {
        opacity: opacity(s, "opacity"),
        fill_opacity: opacity(s, "fillOpacity"),
        stroke_opacity: opacity(s, "strokeOpacity"),
        gradient: match s.color("gradientColor") {
            Some(Some(c)) if fill.is_some() => Some((
                c,
                match s.get("gradientDirection") {
                    Some("east") => 1,
                    Some("north") => 2,
                    Some("west") => 3,
                    Some("radial") => 4,
                    _ => 0,
                },
            )),
            _ => None,
        },
        shadow: s.on("shadow"),
        dash: dashes(s, width),
        no_fill: fill.is_none(),
        no_stroke: stroke.is_none(),
        vertical: s.get("horizontal") == Some("0"),
        padding,
        label_background: s.color("labelBackgroundColor").flatten(),
        ..Default::default()
    }
}
/// 太い矢印として描く線の形。
fn wide(s: &Style) -> Option<Wide> {
    let get = |key: &str, default: f64| s.num(key).unwrap_or(default).clamp(0., 1000.);
    let fill = s.color("fillColor").flatten();
    match s.shape() {
        "flexArrow" => {
            let head = |side: &str| {
                let length = get(&format!("{side}Size"), 6.) * 3.;
                (length.min(1000.), get(&format!("{side}Width"), 20.))
            };
            Some(Wide {
                width: get("width", 10.),
                heads: [head("start"), head("end")],
                fill,
            })
        }
        "arrow" => Some(Wide {
            heads: [(30., 20.); 2],
            fill,
            ..Default::default()
        }),
        "filledEdge" | "pipe" => Some(Wide {
            width: (get("strokeWidth", 1.) - 1.).max(1.),
            heads: [(0., 0.); 2],
            fill: fill.or(Some(0xffffff)),
        }),
        _ => None,
    }
}
/// 線の端の矢じり。`side` は `start` か `end`。
fn head(s: &Style, side: &str) -> Head {
    use HeadKind::*;
    let name = s.get(&format!("{side}Arrow"));
    let kind = match name.unwrap_or(if side == "end" { "classic" } else { "none" }) {
        "none" | "" => return Head::default(),
        "blockThin" => BlockThin,
        "classic" => Classic,
        "classicThin" => ClassicThin,
        "open" => Open,
        "openThin" => OpenThin,
        "diamond" => Diamond,
        "diamondThin" => DiamondThin,
        "oval" => Oval,
        "circle" => Circle,
        "circlePlus" => CirclePlus,
        "halfCircle" => HalfCircle,
        "box" => Box,
        "openAsync" => HalfOpen,
        "async" => HalfBlock,
        "doubleBlock" => DoubleBlock,
        "cross" => Cross,
        "dash" => Dash,
        "baseDash" => Bar,
        "ERone" => ErOne,
        "ERmandOne" => ErMandatoryOne,
        "ERmany" => ErMany,
        "ERoneToMany" => ErOneToMany,
        "ERzeroToOne" => ErZeroToOne,
        "ERzeroToMany" | "manyOptional" => ErZeroToMany,
        _ => Block,
    };
    // 塗りのない形は、塗りの指定を見ない
    let area = kind == CirclePlus || HEADS.iter().any(|h| h.0 == kind && h.1);
    Head {
        kind,
        filled: area && s.get(&format!("{side}Fill")) != Some("0"),
        size: s.num(&format!("{side}Size")).unwrap_or(6.).clamp(0., 500.),
    }
}
/// 両端から横へ短く出て、間を斜めに結ぶ線の折れ点。
fn entity_bends(r: Rect, t: Rect, segment: f64) -> Vec<Point> {
    let left = [t.x + t.w < r.x, r.x + r.w < t.x];
    let out = |r: Rect, left: bool| {
        let y = r.center().y;
        if left {
            Point::new(r.x - segment, y)
        } else {
            Point::new(r.x + r.w + segment, y)
        }
    };
    let (p, q) = (out(r, left[0]), out(t, left[1]));
    if left[0] == left[1] {
        // 同じ側から出入りする
        let x = if left[0] { p.x.min(q.x) } else { p.x.max(q.x) };
        vec![Point::new(x, p.y), Point::new(x, q.y)]
    } else if (p.x < q.x) == left[0] {
        let y = (p.y + q.y) / 2.;
        vec![p, Point::new(p.x, y), Point::new(q.x, y), q]
    } else {
        vec![p, q]
    }
}
/// 水平から 30° の 2 つの向きだけで進む線の折れ点。`steep` は、初めに左上がりへ進む。
fn isometric_bends(a: Point, b: Point, steep: bool) -> Vec<Point> {
    let (sin, cos) = 30_f64.to_radians().sin_cos();
    let (x, y) = ((b.x - a.x) / cos, (a.y - b.y) / sin);
    // 右上がりと左上がりに進む長さ
    let (right, left) = ((x + y) / 2., (y - x) / 2.);
    let step = |p: Point, right: f64, left: f64| {
        Point::new(p.x + (right - left) * cos, p.y - (right + left) * sin)
    };
    if right.abs() < 1e-6 || left.abs() < 1e-6 {
        return vec![];
    }
    let (first, second) = if steep {
        ((0., left / 2.), (right, 0.))
    } else {
        ((right / 2., 0.), (0., left))
    };
    let p = step(a, first.0, first.1);
    vec![p, step(p, second.0, second.1)]
}
/// 直交線の両端の位置と、途中点を通る折れ点（途中点がなければ空）を、draw.io と同じように決める。
/// `fixed` は位置の決まった端。`elbow` は折れ線の種類で、中ほどの区間が縦なら `Some(true)`。
/// `allowed` は端ごとの向きの制限で、横だけなら `Some(true)`。
fn orthogonal_ends(
    rects: [Rect; 2],
    fixed: [Option<Point>; 2],
    hints: &[Point],
    elbow: Option<bool>,
    allowed: [Option<bool>; 2],
) -> ([Point; 2], Vec<Point>) {
    let [r, t] = rects;
    let (a, b) = (r.center(), t.center());
    let side = |r: Rect, (dx, dy): (f64, f64)| {
        let c = r.center();
        Point::new(c.x + dx * r.w / 2., c.y + dy * r.h / 2.)
    };
    let sign = |v: bool| if v { 1. } else { -1. };
    let within = |v: f64, a: f64, l: f64| v >= a && v <= a + l;
    if let Some(sideways) = elbow {
        // 2 回折れる線。途中点は中ほどの区間の位置を決める
        let hint = hints.first().copied();
        let end = |k: usize| {
            let (r, other) = (rects[k], rects[1 - k].center());
            let to = hint.unwrap_or(other);
            let c = r.center();
            let mut p = if sideways {
                side(r, (sign(to.x > c.x), 0.))
            } else {
                side(r, (0., sign(to.y > c.y)))
            };
            if let Some(h) = hint {
                if sideways && within(h.y, r.y, r.h) {
                    p.y = h.y;
                } else if !sideways && within(h.x, r.x, r.w) {
                    p.x = h.x;
                }
            }
            fixed[k].unwrap_or(p)
        };
        let ends = [end(0), end(1)];
        let bends = hint.map_or(vec![], |h| {
            let on = |p: Point| {
                if sideways {
                    Point::new(h.x, p.y)
                } else {
                    Point::new(p.x, h.y)
                }
            };
            vec![on(ends[0]), on(ends[1])]
        });
        return (ends, bends);
    }
    if hints.is_empty() {
        // 離れている向きから、出入りする辺を選ぶ
        let across = (r.x - (t.x + t.w)).max(t.x - (r.x + r.w));
        let down = (r.y - (t.y + t.h)).max(t.y - (r.y + r.h));
        let right = r.x - (t.x + t.w) < t.x - (r.x + r.w);
        let below = r.y - (t.y + t.h) < t.y - (r.y + r.h);
        let horizontal = match (across > 0., down > 0.) {
            (true, true) => [true, false],
            (true, false) => [true, true],
            _ => [false, false],
        };
        let limited = [0, 1].map(|k| allowed[k].unwrap_or(horizontal[k]));
        let end = |k: usize| {
            let direction = if limited[k] {
                (sign(right == (k == 0)), 0.)
            } else {
                (0., sign(below == (k == 0)))
            };
            fixed[k].unwrap_or(side(rects[k], direction))
        };
        let ends = [end(0), end(1)];
        let bends = if limited != horizontal && limited[0] != limited[1] {
            let (p, q) = (ends[0], ends[1]);
            vec![if limited[0] {
                Point::new(q.x, p.y)
            } else {
                Point::new(p.x, q.y)
            }]
        } else {
            vec![]
        };
        return (ends, bends);
    }
    // 途中点は、縦と横の区間の位置を交互に決める。`vertical` は最初に縦へ進むか
    let mut hints = hints.to_vec();
    let last = hints.len() - 1;
    for (i, p) in [(0, fixed[0]), (last, fixed[1])] {
        if let Some(p) = p {
            if (hints[i].x - p.x).abs() < 1. {
                hints[i].x = p.x;
            }
            if (hints[i].y - p.y).abs() < 1. {
                hints[i].y = p.y;
            }
        }
    }
    let mut vertical = true;
    for k in 0..2 {
        let h = if k == 0 { hints[0] } else { hints[last] };
        let (row, column) = match fixed[k] {
            Some(p) => (p.y == h.y, p.x == h.x),
            None => (
                within(h.y, rects[k].y, rects[k].h),
                within(h.x, rects[k].x, rects[k].w),
            ),
        };
        if (row || column) && !(k == 0 && row && column) {
            vertical = if k == 1 && hints.len() % 2 == 1 {
                column
            } else {
                row
            };
            break;
        }
    }
    let mut p = fixed[0].unwrap_or(a);
    let outside = |k: usize, h: Point, vertical: bool| match (fixed[k], vertical) {
        (Some(p), true) => p.y != h.y,
        (Some(p), false) => p.x != h.x,
        (None, true) => !within(h.y, rects[k].y, rects[k].h),
        (None, false) => !within(h.x, rects[k].x, rects[k].w),
    };
    let mut path = vec![];
    let go = |p: &mut Point, h: Point, vertical: bool| {
        if vertical {
            p.y = h.y;
        } else {
            p.x = h.x;
        }
    };
    let push = outside(0, hints[0], vertical);
    go(&mut p, hints[0], vertical);
    if push {
        path.push(p);
    }
    for h in &hints {
        vertical = !vertical;
        go(&mut p, *h, vertical);
        path.push(p);
    }
    let h = hints[last];
    if outside(1, h, vertical) {
        let q = fixed[1].unwrap_or(b);
        path.push(if vertical {
            Point::new(q.x, h.y)
        } else {
            Point::new(h.x, q.y)
        });
    }
    path.dedup_by(|a, b| a.distance(*b) < 1e-6);
    // 位置の決まっていない端は、隣の折れ点からまっすぐ図形に入る位置
    for k in 0..2 {
        while fixed[k].is_none() && path.len() > 1 {
            let i = if k == 0 { 0 } else { path.len() - 1 };
            if !rects[k].expand(-1e-6).contains(path[i]) {
                break;
            }
            path.remove(i);
        }
    }
    let enter = |k: usize, p: Point| {
        let r = rects[k];
        if r.contains(p) {
            return border(r, p);
        }
        Point::new(p.x.clamp(r.x, r.x + r.w), p.y.clamp(r.y, r.y + r.h))
    };
    let ends = [
        fixed[0].unwrap_or_else(|| enter(0, path[0])),
        fixed[1].unwrap_or_else(|| enter(1, path[path.len() - 1])),
    ];
    (ends, path)
}
fn nearest_port(n: &Node, p: Point) -> Endpoint {
    let mut best = (f64::INFINITY, 0);
    // 書き出した文書の古い接続点（4〜19）にも戻せるよう、すべての番号から選ぶ
    for side in ports::ids(n).into_iter().chain(0..ports::COUNT) {
        let d = ports::point(n, side).distance(p);
        if d < best.0 - 1e-3 {
            best = (d, side);
        }
    }
    Endpoint::Attached {
        node: n.id,
        side: best.1,
    }
}
/// yydraw が書き出した線を、元の直交線・曲線に戻す。戻した線の経路が書き出された経路と
/// 違うとき（draw.io で動かした場合など）は、折れ線のままにする。
fn restore_route(
    c: &mut Connector,
    s: &Style,
    path: &[Point],
    origin: Point,
    index: &router::Index,
) {
    let mut points = path.to_vec();
    points.dedup_by(|a, b| a.distance(*b) < 1e-3);
    if c.style.pull && c.curved {
        points = geometry::sample_curve(&geometry::pulled_segments(&points));
    }
    let mut candidate = c.clone();
    candidate.style.pull |= s.on("yyPull");
    candidate.waypoints.clear();
    match s.get("yyRoute") {
        Some("curved") => candidate.curved = true,
        Some("orthogonal") => candidate.orthogonal = true,
        // この値を書かない版の出力: 折れて縦横だけに進む線を試す
        None if points.len() > 2
            && !c.curved
            && s.get("exitPerimeter").or(s.get("entryPerimeter")) == Some("0")
            && points
                .windows(2)
                .all(|w| (w[0].x - w[1].x).abs() < 1e-3 || (w[0].y - w[1].y).abs() < 1e-3) =>
        {
            candidate.orthogonal = true;
        }
        _ => return,
    }
    if let Some(v) = s.get("yyPoints") {
        let v: Vec<f64> = v
            .split(' ')
            .filter_map(|v| v.parse().ok())
            .filter(|v: &f64| v.is_finite() && v.abs() <= 1e7)
            .take(2000)
            .collect();
        candidate.waypoints = v
            .chunks_exact(2)
            .map(|p| Point::new(p[0] + origin.x, p[1] + origin.y))
            .collect();
    }
    // 折りたたんだ容器の外で書き出した経路は、元の経路と違っていてよい
    if s.on("yyFolded") {
        *c = candidate;
        return;
    }
    let mut route = index.route(&candidate).points;
    route.dedup_by(|a, b| a.distance(*b) < 1e-3);
    if route.len() == points.len()
        && route
            .iter()
            .zip(&points)
            .all(|(a, b)| a.distance(*b) < 0.05)
    {
        *c = candidate;
    }
}

/// 文字の位置と基準。
fn place_label(
    n: &mut Node,
    s: &Style,
    text_style: bool,
    icon: Option<LabelPosition>,
    header: bool,
) {
    let horizontal = match s.get("align") {
        Some("left") => -1,
        Some("right") => 1,
        None if s.named("text") => -1,
        _ => 0,
    };
    let image = n.shape == Shape::Icon && icon.is_none() && s.shape() == "image";
    let actor = matches!(s.shape(), "umlActor");
    let vertical = match s.get("verticalAlign") {
        Some("top") => -1,
        Some("bottom") => 1,
        None if text_style || header || image => -1,
        _ => 0,
    };
    n.text.anchor =
        Anchor::from_index(((vertical + 1) * 3 + horizontal + 1) as u8).unwrap_or_default();
    // yydraw の書き出しは、図形の外の文字を負の余白で表す
    let pad = |key: &str| s.num(key).unwrap_or(0.);
    let r = n.rect;
    let (left, right) = (pad("spacingLeft"), pad("spacingRight"));
    let (top, bottom) = (pad("spacingTop"), pad("spacingBottom"));
    let side = match (s.get("labelPosition"), s.get("verticalLabelPosition")) {
        (Some("left"), _) => LabelPosition::Left,
        (Some("right"), _) => LabelPosition::Right,
        (_, Some("top")) => LabelPosition::Top,
        (_, Some("bottom")) => LabelPosition::Bottom,
        (None, None) if image || actor => LabelPosition::Bottom,
        _ if bottom < 0. && top >= r.h - 0.01 => LabelPosition::Bottom,
        _ if top < 0. && bottom >= r.h - 0.01 => LabelPosition::Top,
        _ if right < 0. && left >= r.w - 0.01 => LabelPosition::Right,
        _ if left < 0. && right >= r.w - 0.01 => LabelPosition::Left,
        _ => LabelPosition::Auto,
    };
    if n.shape == Shape::Text {
        return;
    }
    if side != LabelPosition::Auto {
        // 外側の文字の、図形に接する向きの基準は配置で決まる
        let anchor = n.text.anchor;
        n.text.anchor = match side {
            LabelPosition::Top | LabelPosition::Bottom => {
                Anchor::from_index((anchor.horizontal() + 4) as u8)
            }
            _ => Anchor::from_index(((anchor.vertical() + 1) * 3 + 1) as u8),
        }
        .unwrap_or_default();
    }
    if n.shape != Shape::Icon || n.style.outline {
        n.text.position = side;
        return;
    }
    if let Some(icon) = icon {
        // 左右の文字と、画像に重ねた文字は、どちらも画像が枠いっぱいになる
        n.text.position = match (icon, side) {
            (LabelPosition::Center, LabelPosition::Left | LabelPosition::Right) => side,
            _ => icon,
        };
        return;
    }
    n.text.position = match side {
        _ if n.label.is_empty() => LabelPosition::Center,
        LabelPosition::Auto => LabelPosition::Center,
        side => side,
    };
    // yydraw は名前の分だけ画像を縮めるため、その分を枠に足して画像の大きさを保つ
    let block = label::placement(n).block;
    let band = (block.height + 4.).max(label::ICON_BAND);
    match n.text.position {
        LabelPosition::Top => {
            n.rect.y -= band;
            n.rect.h += band;
        }
        LabelPosition::Bottom => n.rect.h += band,
        _ => {}
    }
}

/// データ URI の中身。draw.io は `;base64` を省いて書く。
fn data_uri(uri: &str) -> Option<Vec<u8>> {
    let (head, data) = uri.strip_prefix("data:image/")?.split_once(',')?;
    if data.len() > 12 * 1024 * 1024 {
        return None;
    }
    let bytes = if !head.ends_with("base64") && (data.starts_with('%') || data.starts_with('<')) {
        drawio::percent_decode(data.as_bytes())
    } else if data.contains('%') {
        let data = String::from_utf8(drawio::percent_decode(data.as_bytes())).ok()?;
        drawio::decode_base64(&data)?
    } else {
        drawio::decode_base64(data)?
    };
    (bytes.len() <= 8 * 1024 * 1024).then_some(bytes)
}
struct ExportedIcon {
    href: String,
    flip_h: bool,
    flip_v: bool,
    label: LabelPosition,
    color: Option<u32>,
}
/// `drawio::export` がアイコンに使う、位置と反転を付けた入れ子の SVG を調べる。
fn exported_icon(uri: &str) -> Option<ExportedIcon> {
    let bytes = data_uri(uri)?;
    let source = std::str::from_utf8(&bytes).ok()?;
    if !source.starts_with("<svg") {
        return None;
    }
    let xml = parse_xml(source).ok()?;
    let root = xml.root_element();
    let only = |n: roxmltree::Node<'_, '_>| {
        let mut children = n.children().filter(|c| c.is_element());
        let first = children.next()?.id();
        children.next().is_none().then_some(first)
    };
    let group = xml.get_node(only(root)?)?;
    let svg = "http://www.w3.org/2000/svg";
    if !group.has_tag_name((svg, "g")) {
        return None;
    }
    let tint = root
        .attribute("data-yy-icon-tint")
        .and_then(color)
        .flatten();
    let image = if let Some(node) = only(group) {
        xml.get_node(node)?
    } else {
        // Direct bitmap export puts the color filter beside the filtered image.
        tint?;
        let mut children = group.children().filter(|n| n.is_element());
        let defs = children.next()?;
        let filtered = children.next()?;
        if !defs.has_tag_name((svg, "defs"))
            || !filtered.has_tag_name((svg, "g"))
            || !filtered
                .attribute("filter")?
                .starts_with("url(#yy-icon-tint-")
            || children.next().is_some()
        {
            return None;
        }
        xml.get_node(only(filtered)?)?
    };
    if !image.has_tag_name((svg, "image")) {
        return None;
    }
    let href = image.attribute("href")?;
    let bitmap =
        href.starts_with("data:image/png;base64,") || href.starts_with("data:image/jpeg;base64,");
    if !bitmap && !href.starts_with("data:image/svg+xml;base64,") {
        return None;
    }
    let transform = group.attribute("transform")?;
    let scale = transform.split("scale(").nth(1)?.split(')').next()?;
    let (sx, sy) = scale.split_once(' ')?;
    let get = |n: roxmltree::Node, k: &str| n.attribute(k)?.parse::<f64>().ok();
    let (y, h) = (get(image, "y")?, get(image, "height")?);
    let full = get(root, "height")?;
    let label = root
        .attribute("data-yy-icon-label")
        .and_then(|value| value.parse().ok())
        .and_then(LabelPosition::from_index)
        .unwrap_or(if y > 1e-3 {
            LabelPosition::Top
        } else if h < full - 1e-3 {
            LabelPosition::Auto
        } else {
            LabelPosition::Center
        });
    Some(ExportedIcon {
        href: href.to_owned(),
        flip_h: sx.starts_with('-'),
        flip_v: sy.starts_with('-'),
        label,
        color: tint.filter(|_| bitmap),
    })
}

const TRIANGLE_RIGHT: &str = "<shape w='100' h='100'><background><path><move x='0' y='0'/><line x='100' y='50'/><line x='0' y='100'/><close/></path></background><foreground><fillstroke/></foreground></shape>";
const TRIANGLE_LEFT: &str = "<shape w='100' h='100'><background><path><move x='100' y='0'/><line x='0' y='50'/><line x='100' y='100'/><close/></path></background><foreground><fillstroke/></foreground></shape>";
const MERGE: &str = "<shape w='100' h='100'><background><path><move x='0' y='0'/><line x='100' y='0'/><line x='50' y='100'/><close/></path></background><foreground><fillstroke/></foreground></shape>";
const ACTOR: &str = "<shape w='30' h='60'><foreground><ellipse x='7.5' y='0' w='15' h='15'/><fillstroke/><path><move x='15' y='15'/><line x='15' y='40'/><move x='0' y='20'/><line x='30' y='20'/><move x='0' y='60'/><line x='15' y='40'/><line x='30' y='60'/></path><stroke/></foreground></shape>";

/// ステンシルの命令（座標は 0〜100 にそろえる）。
#[derive(Clone, Debug, PartialEq)]
struct Op {
    kind: u8,
    points: Vec<Point>,
}
fn ops(xml: &str) -> Option<Vec<Op>> {
    let xml = parse_xml(xml).ok()?;
    let root = xml.root_element();
    let size = |k: &str| root.attribute(k)?.parse::<f64>().ok().filter(|v| *v > 0.);
    let (w, h) = (size("w")?, size("h")?);
    let mut out = vec![];
    for n in root.descendants().filter(|n| n.is_element()) {
        let keys: &[(&str, &str)] = match n.tag_name().name() {
            "move" | "line" => &[("x", "y")],
            "quad" => &[("x1", "y1"), ("x2", "y2")],
            "curve" => &[("x1", "y1"), ("x2", "y2"), ("x3", "y3")],
            _ => &[],
        };
        let kind = match n.tag_name().name() {
            "move" => 0,
            "line" => 1,
            "quad" => 2,
            "curve" => 3,
            "close" => 4,
            "fillstroke" => 5,
            "stroke" => 6,
            "background" => 7,
            "foreground" => 8,
            "path" => 9,
            "shape" => 10,
            _ => return None,
        };
        let mut points = vec![];
        for (x, y) in keys {
            let get = |k: &str| n.attribute(k)?.parse::<f64>().ok();
            points.push(Point::new(get(x)? / w * 100., get(y)? / h * 100.));
        }
        out.push(Op { kind, points });
        if out.len() > 1000 {
            return None;
        }
    }
    Some(out)
}
fn same_ops(a: &[Op], b: &[Op], tolerance: f64) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.kind == b.kind
                && a.points
                    .iter()
                    .zip(&b.points)
                    .all(|(a, b)| (a.x - b.x).abs().max((a.y - b.y).abs()) <= tolerance)
        })
}
fn probe(k: Known, w: f64, h: f64) -> Option<Vec<Op>> {
    let node = Node {
        id: 1,
        shape: k.shape,
        rect: Rect { x: 0., y: 0., w, h },
        label: String::new(),
        fill: 0,
        stroke: 0,
        line_width: 1.,
        font_size: 12.,
        asset: None,
        group: None,
        locked: false,
        flip_h: k.flip_h,
        flip_v: k.flip_v,
        tail: k.tail,
        text: TextStyle::default(),
        icon_color: None,
        layer: 0,
        style: Default::default(),
    };
    ops(&drawio::stencil_xml(&node))
}
const FLIPS: [(bool, bool); 4] = [(false, false), (true, false), (false, true), (true, true)];
/// ステンシルが yydraw の書き出したものなら、元の図形・反転・吹き出しのしっぽを返す。
fn recognize(xml: &str) -> Option<Known> {
    static TABLE: OnceLock<Vec<(Known, Vec<Op>)>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        // 左右のかっこのように、反転すると別の図形と同じ形になるものは、反転なしの図形にする
        FLIPS
            .iter()
            .flat_map(|&(flip_h, flip_v)| {
                SHAPES.iter().map(move |&(shape, _)| Known {
                    shape,
                    flip_h,
                    flip_v,
                    tail: None,
                })
            })
            .filter(|k| k.shape.is_extended() || matches!(k.shape, Shape::Triangle | Shape::Cloud))
            .filter_map(|k| Some((k, probe(k, 100., 100.)?)))
            .collect()
    });
    let found = ops(xml)?;
    let parsed = parse_xml(xml).ok()?;
    let size = |k: &str| parsed.root_element().attribute(k)?.parse::<f64>().ok();
    let (w, h) = (size("w")?, size("h")?);
    // 書き出しは座標を 1/10000 に丸める
    let tolerance = 1e-3 + 0.03 / w.min(h);
    if let Some((k, _)) = table.iter().find(|(_, o)| same_ops(o, &found, tolerance)) {
        return Some(*k);
    }
    for (flip_h, flip_v) in FLIPS {
        let k = Known {
            shape: Shape::Cylinder,
            flip_h,
            flip_v,
            tail: None,
        };
        if probe(k, w, h).is_some_and(|o| same_ops(&o, &found, tolerance)) {
            return Some(k);
        }
    }
    // しっぽを動かした吹き出し: 輪郭の頂点をしっぽの先とみなして作り直し、同じ形になるか調べる
    if found.len() > 200 {
        return None;
    }
    let ends: Vec<Point> = found
        .iter()
        .filter(|o| matches!(o.kind, 0 | 1))
        .map(|o| o.points[0])
        .collect();
    let last = found.iter().rfind(|o| o.kind == 0).map(|o| o.points[0]);
    for shape in [
        Shape::CalloutRect,
        Shape::CalloutRounded,
        Shape::CalloutOval,
        Shape::CalloutCloud,
        Shape::CalloutThought,
    ] {
        let tips: Vec<Point> = if shape == Shape::CalloutThought {
            // しっぽの先は最後の小さな円（半径 3.5）の中心
            last.iter()
                .flat_map(|p| [Point::new(p.x - 3.5, p.y), Point::new(p.x + 3.5, p.y)])
                .collect()
        } else {
            ends.clone()
        };
        for tip in tips {
            for (flip_h, flip_v) in FLIPS {
                let k = Known {
                    shape,
                    flip_h,
                    flip_v,
                    tail: Some(Point::new(
                        if flip_h { 100. - tip.x } else { tip.x },
                        if flip_v { 100. - tip.y } else { tip.y },
                    )),
                };
                if probe(k, 100., 100.).is_some_and(|o| same_ops(&o, &found, tolerance * 20.)) {
                    return Some(k);
                }
            }
        }
    }
    None
}

/// ステンシルの輪郭を、`w`×`h` の SVG にする。
fn outline_svg(xml: &str, w: f64, h: f64) -> Option<String> {
    // 塗り・線の色と線の太さは、描くときに図形の設定にする（`tint::outline`）
    let [fill, stroke] = tint::PAINTS.map(Some);
    #[derive(Clone)]
    struct Paint {
        fill: Option<u32>,
        stroke: Option<u32>,
        width: f64,
    }
    let xml = parse_xml(xml).ok()?;
    let root = xml.root_element();
    if !root.has_tag_name("shape") {
        return None;
    }
    let get = |n: roxmltree::Node, k: &str| {
        n.attribute(k)
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && v.abs() <= 1e7)
    };
    let sw = get(root, "w").filter(|v| *v > 0.).unwrap_or(100.);
    let sh = get(root, "h").filter(|v| *v > 0.).unwrap_or(100.);
    let (mut kx, mut ky) = (w / sw, h / sh);
    let (mut ox, mut oy) = (0., 0.);
    if root.attribute("aspect") == Some("fixed") {
        let k = kx.min(ky);
        ox += (kx - k) * sw / 2.;
        oy += (ky - k) * sh / 2.;
        (kx, ky) = (k, k);
    }
    let x = |v: f64| ((ox + v * kx) * 1000.).round() / 1000.;
    let y = |v: f64| ((oy + v * ky) * 1000.).round() / 1000.;
    let mut paint = Paint {
        fill,
        stroke,
        width: tint::WIDTH,
    };
    let mut saved: Vec<Paint> = vec![];
    let mut out = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}' viewBox='0 0 {w} {h}'>"
    );
    let mut path = String::new();
    let mut drawn = false;
    let steps = root
        .children()
        .filter(|n| n.has_tag_name("background") || n.has_tag_name("foreground"))
        .flat_map(|n| n.children().filter(|n| n.is_element()));
    for (count, n) in steps.enumerate() {
        if count > 5000 {
            return None;
        }
        let v = |k: &str| get(n, k).unwrap_or(0.);
        match n.tag_name().name() {
            "path" => {
                path.clear();
                for p in n.children().filter(|n| n.is_element()) {
                    let v = |k: &str| get(p, k).unwrap_or(0.);
                    let _ = match p.tag_name().name() {
                        "move" => write!(path, "M{} {} ", x(v("x")), y(v("y"))),
                        "line" => write!(path, "L{} {} ", x(v("x")), y(v("y"))),
                        "quad" => write!(
                            path,
                            "Q{} {} {} {} ",
                            x(v("x1")),
                            y(v("y1")),
                            x(v("x2")),
                            y(v("y2"))
                        ),
                        "curve" => write!(
                            path,
                            "C{} {} {} {} {} {} ",
                            x(v("x1")),
                            y(v("y1")),
                            x(v("x2")),
                            y(v("y2")),
                            x(v("x3")),
                            y(v("y3"))
                        ),
                        "arc" => write!(
                            path,
                            "A{} {} {} {} {} {} {} ",
                            v("rx").abs() * kx,
                            v("ry").abs() * ky,
                            v("x-axis-rotation"),
                            u8::from(v("large-arc-flag") != 0.),
                            u8::from(v("sweep-flag") != 0.),
                            x(v("x")),
                            y(v("y"))
                        ),
                        "close" => write!(path, "Z "),
                        _ => Ok(()),
                    };
                }
            }
            "rect" | "roundrect" => {
                let (a, b) = (x(v("x")), y(v("y")));
                let (c, d) = (x(v("x") + v("w")), y(v("y") + v("h")));
                path = format!("M{a} {b} L{c} {b} L{c} {d} L{a} {d} Z ");
            }
            "ellipse" => {
                let (rx, ry) = (v("w") * kx / 2., v("h") * ky / 2.);
                let (a, c) = (x(v("x")), x(v("x") + v("w")));
                let m = y(v("y") + v("h") / 2.);
                path = format!("M{a} {m} A{rx} {ry} 0 1 1 {c} {m} A{rx} {ry} 0 1 1 {a} {m} Z ");
            }
            kind @ ("fill" | "stroke" | "fillstroke") => {
                let show = |on: bool, c: Option<u32>| {
                    c.filter(|_| on)
                        .map_or("none".to_owned(), |c| format!("#{c:06x}"))
                };
                if path.starts_with('M') {
                    drawn = true;
                    let _ = write!(
                        out,
                        "<path d='{}' fill='{}' stroke='{}' stroke-width='{}'/>",
                        path.trim_end(),
                        show(kind != "stroke", paint.fill),
                        show(kind != "fill", paint.stroke),
                        paint.width
                    );
                }
                if out.len() > 4 * 1024 * 1024 {
                    return None;
                }
            }
            "fillcolor" | "strokecolor" => {
                let c = match n.attribute("color") {
                    Some("fill" | "fillColor") => fill,
                    Some("stroke" | "strokeColor") => stroke,
                    Some(c) => color(c).unwrap_or(fill),
                    None => fill,
                };
                if n.has_tag_name("fillcolor") {
                    paint.fill = c;
                } else {
                    paint.stroke = c;
                }
            }
            "strokewidth" => {
                let fixed = n.attribute("fixed") == Some("1");
                paint.width = (v("width") * if fixed { 1. } else { kx.min(ky) }).clamp(0.1, 100.);
            }
            "save" if saved.len() < 100 => saved.push(paint.clone()),
            "restore" => {
                if let Some(p) = saved.pop() {
                    paint = p;
                }
            }
            _ => {}
        }
    }
    out.push_str("</svg>");
    drawn.then_some(out)
}

//! Portable architecture diagrams. Coordinates are independent of display DPI.
pub mod assets;
pub mod catalog;
pub mod drawing;
pub mod drawio;
mod drawio_icons;
pub mod drawio_import;
mod drawio_shapes;
mod drawio_text;
pub mod editing;
pub mod format;
pub mod geometry;
pub mod groups;
pub mod guides;
pub mod jobs;
pub mod label;
pub mod layers;
pub mod layout;
pub mod library;
pub mod nesting;
mod pages;
pub mod ports;
pub mod render;
pub mod router;
pub mod search;
pub mod shapes;
pub mod style;
pub mod tint;

pub use nesting::GroupInfo;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
pub use style::{Head, HeadKind, LineLabel, LineStyle, Meta, NodeStyle, Place, Styled, Wide};

pub type Id = u64;
pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}
impl Point {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    pub fn distance(self, other: Self) -> f64 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
impl Rect {
    pub fn center(self) -> Point {
        Point::new(self.x + self.w / 2., self.y + self.h / 2.)
    }
    pub fn contains(self, p: Point) -> bool {
        p.x >= self.x && p.y >= self.y && p.x <= self.x + self.w && p.y <= self.y + self.h
    }
    pub fn union(self, b: Self) -> Self {
        let x = self.x.min(b.x);
        let y = self.y.min(b.y);
        Self {
            x,
            y,
            w: (self.x + self.w).max(b.x + b.w) - x,
            h: (self.y + self.h).max(b.y + b.h) - y,
        }
    }
    pub fn expand(self, n: f64) -> Self {
        Self {
            x: self.x - n,
            y: self.y - n,
            w: self.w + 2. * n,
            h: self.h + 2. * n,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Shape {
    Rectangle,
    Rounded,
    Ellipse,
    Diamond,
    Triangle,
    Cylinder,
    Cloud,
    Text,
    Frame,
    Icon,
    Junction,
    // Append-only: postcard discriminants in existing files must remain stable.
    RightTriangle,
    Parallelogram,
    Trapezoid,
    Pentagon,
    Hexagon,
    Octagon,
    Star4,
    Star5,
    Star6,
    Star8,
    Heart,
    Moon,
    Sun,
    Lightning,
    Donut,
    Plus,
    Minus,
    Multiply,
    Divide,
    Equals,
    NotEqual,
    LeftBrace,
    RightBrace,
    BracePair,
    LeftBracket,
    RightBracket,
    BracketPair,
    ArrowRight,
    ArrowLeft,
    ArrowUp,
    ArrowDown,
    ArrowBoth,
    ArrowUpDown,
    ArrowFourWay,
    ArrowBent,
    ArrowUTurn,
    Chevron,
    CalloutRect,
    CalloutRounded,
    CalloutOval,
    CalloutCloud,
    CalloutThought,
    FlowProcessDouble,
    FlowDocument,
    FlowMultiDocument,
    FlowTerminator,
    FlowManualInput,
    FlowPreparation,
    FlowOffpage,
    FlowDelay,
}
pub const SHAPES: &[(Shape, &str)] = &[
    (Shape::Rectangle, "矩形"),
    (Shape::Rounded, "角丸矩形"),
    (Shape::Ellipse, "楕円"),
    (Shape::Diamond, "ひし形"),
    (Shape::Triangle, "三角形"),
    (Shape::Cylinder, "データベース"),
    (Shape::Cloud, "雲"),
    (Shape::Text, "テキスト"),
    (Shape::Frame, "領域枠"),
    (Shape::Junction, "接続点"),
    (Shape::RightTriangle, "直角三角形"),
    (Shape::Parallelogram, "平行四辺形"),
    (Shape::Trapezoid, "台形"),
    (Shape::Pentagon, "五角形"),
    (Shape::Hexagon, "六角形"),
    (Shape::Octagon, "八角形"),
    (Shape::Star4, "四角星"),
    (Shape::Star5, "五角星"),
    (Shape::Star6, "六角星"),
    (Shape::Star8, "八角星"),
    (Shape::Heart, "ハート"),
    (Shape::Moon, "月"),
    (Shape::Sun, "太陽"),
    (Shape::Lightning, "稲妻"),
    (Shape::Donut, "ドーナツ"),
    (Shape::Plus, "＋ 加算"),
    (Shape::Minus, "－ 減算"),
    (Shape::Multiply, "× 乗算"),
    (Shape::Divide, "÷ 除算"),
    (Shape::Equals, "＝ 等号"),
    (Shape::NotEqual, "≠ 不等号"),
    (Shape::LeftBrace, "左中かっこ"),
    (Shape::RightBrace, "右中かっこ"),
    (Shape::BracePair, "中かっこ対"),
    (Shape::LeftBracket, "左大かっこ"),
    (Shape::RightBracket, "右大かっこ"),
    (Shape::BracketPair, "大かっこ対"),
    (Shape::ArrowRight, "右矢印"),
    (Shape::ArrowLeft, "左矢印"),
    (Shape::ArrowUp, "上矢印"),
    (Shape::ArrowDown, "下矢印"),
    (Shape::ArrowBoth, "左右矢印"),
    (Shape::ArrowUpDown, "上下矢印"),
    (Shape::ArrowFourWay, "四方向矢印"),
    (Shape::ArrowBent, "屈折矢印"),
    (Shape::ArrowUTurn, "Uターン矢印"),
    (Shape::Chevron, "山形矢印"),
    (Shape::CalloutRect, "四角形の吹き出し"),
    (Shape::CalloutRounded, "角丸の吹き出し"),
    (Shape::CalloutOval, "楕円の吹き出し"),
    (Shape::CalloutCloud, "雲の吹き出し"),
    (Shape::CalloutThought, "思考の吹き出し"),
    (Shape::FlowProcessDouble, "定義済み処理"),
    (Shape::FlowDocument, "書類"),
    (Shape::FlowMultiDocument, "複数書類"),
    (Shape::FlowTerminator, "開始・終了"),
    (Shape::FlowManualInput, "手入力"),
    (Shape::FlowPreparation, "準備"),
    (Shape::FlowOffpage, "他ページへの結合子"),
    (Shape::FlowDelay, "遅延"),
];
/// 図形に対する文字の位置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LabelPosition {
    /// 図形ごとの既定（アイコンは下、それ以外は内側の中央）。
    #[default]
    Auto,
    /// 図形の内側（アイコンは画像に重ねる）。
    Center,
    Top,
    Bottom,
    Left,
    Right,
}
pub const LABEL_POSITIONS: &[(LabelPosition, &str)] = &[
    (LabelPosition::Auto, "既定"),
    (LabelPosition::Center, "内側"),
    (LabelPosition::Top, "上"),
    (LabelPosition::Bottom, "下"),
    (LabelPosition::Left, "左"),
    (LabelPosition::Right, "右"),
];
/// 文字の基準。文字が増えたとき、この位置を動かさずに反対側へ伸ばす。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    #[default]
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}
pub const ANCHORS: &[(Anchor, &str)] = &[
    (Anchor::TopLeft, "左上"),
    (Anchor::Top, "上"),
    (Anchor::TopRight, "右上"),
    (Anchor::Left, "左"),
    (Anchor::Center, "中心"),
    (Anchor::Right, "右"),
    (Anchor::BottomLeft, "左下"),
    (Anchor::Bottom, "下"),
    (Anchor::BottomRight, "右下"),
];
impl Anchor {
    /// 横の揃え（-1 左・0 中央・1 右）。
    pub fn horizontal(self) -> i8 {
        match self {
            Self::TopLeft | Self::Left | Self::BottomLeft => -1,
            Self::Top | Self::Center | Self::Bottom => 0,
            _ => 1,
        }
    }
    /// 縦の揃え（-1 上・0 中央・1 下）。
    pub fn vertical(self) -> i8 {
        match self {
            Self::TopLeft | Self::Top | Self::TopRight => -1,
            Self::Left | Self::Center | Self::Right => 0,
            _ => 1,
        }
    }
    pub fn from_index(i: u8) -> Option<Self> {
        ANCHORS.get(usize::from(i)).map(|a| a.0)
    }
    pub fn index(self) -> u8 {
        ANCHORS.iter().position(|a| a.0 == self).unwrap_or(4) as u8
    }
}
impl LabelPosition {
    pub fn from_index(i: u8) -> Option<Self> {
        LABEL_POSITIONS.get(usize::from(i)).map(|a| a.0)
    }
    pub fn index(self) -> u8 {
        LABEL_POSITIONS
            .iter()
            .position(|a| a.0 == self)
            .unwrap_or(0) as u8
    }
}
/// 既定の文字色。
pub const TEXT_COLOR: u32 = 0x243044;
/// 文字の書式。旧形式を保つため TSTY チャンクに保存する。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextStyle {
    pub position: LabelPosition,
    pub anchor: Anchor,
    pub color: u32,
    /// 文字を Markdown として整形して表示する（既定で有効）。
    pub markdown: bool,
}
impl Default for TextStyle {
    fn default() -> Self {
        Self {
            position: LabelPosition::Auto,
            anchor: Anchor::Center,
            color: TEXT_COLOR,
            markdown: true,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: Id,
    pub shape: Shape,
    pub rect: Rect,
    pub label: String,
    pub fill: u32,
    pub stroke: u32,
    pub line_width: f64,
    pub font_size: f64,
    pub asset: Option<Id>,
    pub group: Option<Id>,
    pub locked: bool,
    /// 左右反転（文字は反転しない）。旧形式を保つため NSTY チャンクに保存する。
    #[serde(skip)]
    pub flip_h: bool,
    /// 上下反転（文字は反転しない）。
    #[serde(skip)]
    pub flip_v: bool,
    /// 吹き出しのしっぽの先。反転する前の図形の座標（左上 0・右下 100、枠の外も可）。
    /// `None` は図形ごとの既定の形。
    #[serde(skip)]
    pub tail: Option<Point>,
    /// 文字の位置・基準・色・Markdown。
    #[serde(skip)]
    pub text: TextStyle,
    /// アイコン画像の色（0xRRGGBB）。`None` は素材の元の色。ICOL チャンクに保存する。
    #[serde(skip)]
    pub icon_color: Option<u32>,
    /// 置いているレイヤー（`Layer::id`）。LAYR チャンクに保存する。
    #[serde(skip)]
    pub layer: Id,
    /// 回転・透明度・破線など。NSTX チャンクに保存する。
    #[serde(skip)]
    pub style: Styled<NodeStyle>,
}
/// お絵描きソフトのレイヤー。`Document::layers` の後ろほど手前に描く。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub id: Id,
    pub name: String,
    pub visible: bool,
}
impl Layer {
    /// 最初からあるレイヤー（ID 0）。旧形式の文書の図形・線はすべてここに置く。
    pub fn base() -> Self {
        Self {
            id: 0,
            name: "レイヤー 1".into(),
            visible: true,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Endpoint {
    Free(Point),
    Attached {
        node: Id,
        side: u8,
    },
    /// 別の線の途中。`at` は線に沿った割合（0 始点、1 終点）。
    OnLine {
        line: Id,
        at: f64,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Jump {
    Auto,
    Always,
    Never,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Connector {
    pub id: Id,
    pub start: Endpoint,
    pub end: Endpoint,
    pub waypoints: Vec<Point>,
    pub orthogonal: bool,
    pub arrow_start: bool,
    pub arrow_end: bool,
    pub jump: Jump,
    pub color: u32,
    pub width: f64,
    pub dashed: bool,
    pub label: String,
    /// Stored in the CRNR extension chunk to preserve older postcard layouts.
    #[serde(skip)]
    pub corner_radius: f64,
    /// Stored separately so the legacy document layout remains readable.
    #[serde(skip)]
    pub group: Option<Id>,
    /// 文字の色・Markdown（位置・基準は使わない）。
    #[serde(skip)]
    pub text: TextStyle,
    /// 曲線で結ぶ（途中点は曲線が通る点）。CURV チャンクに保存する。
    #[serde(skip)]
    pub curved: bool,
    /// 置いているレイヤー（`Layer::id`）。
    #[serde(skip)]
    pub layer: Id,
    /// 矢じり・文字の位置など。LSTX チャンクに保存する。
    #[serde(skip)]
    pub style: Styled<LineStyle>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub id: Id,
    pub name: String,
    pub source: String,
    pub svg: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub nodes: Vec<Node>,
    pub connectors: Vec<Connector>,
    pub assets: Vec<Asset>,
    pub font_family: String,
    pub font_size: f64,
    pub grid: f64,
    pub show_grid: bool,
    pub snap: bool,
    pub jumps: bool,
    pub jump_radius: f64,
    pub next_id: Id,
    pub pages: Vec<Page>,
    pub active_page: usize,
    pub packs: Vec<library::Pack>,
    #[serde(skip)]
    pub extra_chunks: Vec<format::Chunk>,
    /// 編集中のページのレイヤー（奥から手前の順）。ふつうは全ページ共通。LAYR チャンクに保存する。
    #[serde(skip)]
    pub layers: Vec<Layer>,
    /// 新しい図形・線を置くレイヤー。
    #[serde(skip)]
    pub active_layer: Id,
    /// グループとそのコピーを結ぶリンク（グループ ID → リンク ID）。ないグループは
    /// 自分の ID をリンクにする。GLNK チャンクに保存する。
    #[serde(skip)]
    pub links: std::collections::BTreeMap<Id, Id>,
    /// グループの親・容器・折りたたみ（既定と違うものだけ）。GTRE チャンクに保存する。
    #[serde(skip)]
    pub groups: std::collections::BTreeMap<Id, GroupInfo>,
    /// 編集中のページが自分だけのレイヤーを持つときの、全ページ共通のレイヤーの控え。
    #[serde(skip)]
    pub shared_layers: Option<PageLayers>,
}
/// 編集中でないページのレイヤー。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PageLayers {
    pub layers: Vec<Layer>,
    pub active: Id,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub name: String,
    pub width: f64,
    pub height: f64,
    pub nodes: Vec<Node>,
    pub connectors: Vec<Connector>,
    /// 背景色。`None` は白（書き出しでは出力の設定の背景色）。PGBG チャンクに保存する。
    #[serde(skip)]
    pub background: Option<u32>,
    /// このページだけのレイヤー。`None` は全ページ共通。編集中のページでは中身を
    /// `Document::layers` に置き、ここは空にする。PLYR チャンクに保存する。
    #[serde(skip)]
    pub layers: Option<PageLayers>,
}
impl Default for Page {
    fn default() -> Self {
        Self {
            name: "ページ 1".into(),
            width: 1122.,
            height: 794.,
            nodes: vec![],
            connectors: vec![],
            background: None,
            layers: None,
        }
    }
}
impl Default for Document {
    fn default() -> Self {
        Self {
            nodes: vec![],
            connectors: vec![],
            assets: vec![],
            font_family: "UDEV Gothic".into(),
            font_size: 14.6667,
            grid: 8.,
            show_grid: true,
            snap: true,
            jumps: true,
            jump_radius: 5.,
            next_id: 1,
            pages: vec![Page::default()],
            active_page: 0,
            packs: vec![],
            extra_chunks: vec![],
            layers: vec![Layer::base()],
            active_layer: 0,
            links: Default::default(),
            groups: Default::default(),
            shared_layers: None,
        }
    }
}
impl Document {
    pub fn id(&mut self) -> Id {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
    pub fn snap_point(&self, p: Point) -> Point {
        if self.snap {
            Point::new(
                (p.x / self.grid).round() * self.grid,
                (p.y / self.grid).round() * self.grid,
            )
        } else {
            p
        }
    }
    pub fn node(&self, id: Id) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }
    pub fn add_node(&mut self, shape: Shape, point: Point, asset: Option<Id>) -> Id {
        let id = self.id();
        let point = self.snap_point(point);
        let label = asset
            .and_then(|id| self.assets.iter().find(|a| a.id == id))
            .map(|a| a.name.clone())
            .unwrap_or_default();
        let (width, height) = shapes::default_size(shape);
        self.nodes.push(Node {
            id,
            shape,
            rect: Rect {
                x: point.x - if shape == Shape::Junction { 4. } else { 0. },
                y: point.y - if shape == Shape::Junction { 4. } else { 0. },
                w: width,
                h: height,
            },
            label,
            fill: 0xf0f6ff,
            stroke: 0x345782,
            line_width: 1.5,
            font_size: self.font_size,
            asset,
            group: None,
            locked: false,
            flip_h: false,
            flip_v: false,
            tail: None,
            text: TextStyle::default(),
            icon_color: None,
            layer: self.active_layer,
            style: Default::default(),
        });
        id
    }
    pub fn connect(&mut self, start: Endpoint, end: Endpoint, orthogonal: bool) -> Id {
        let id = self.id();
        self.connectors.push(Connector {
            id,
            start,
            end,
            waypoints: vec![],
            orthogonal,
            arrow_start: false,
            arrow_end: true,
            jump: Jump::Auto,
            color: 0x345782,
            width: 1.5,
            dashed: false,
            label: String::new(),
            corner_radius: 0.,
            group: None,
            text: TextStyle::default(),
            curved: false,
            layer: self.active_layer,
            style: Default::default(),
        });
        id
    }
    pub fn endpoint(&self, e: Endpoint) -> Point {
        match e {
            Endpoint::Free(p) => p,
            Endpoint::Attached { node, side } => self
                .node(node)
                .map(|n| ports::point(n, side))
                .unwrap_or_default(),
            Endpoint::OnLine { line, at } => router::Index::new(self).on_line(line, at),
        }
    }
    pub fn attach(&self, p: Point) -> Endpoint {
        self.attach_near(p, 8.)
    }
    pub fn delete(&mut self, selected: &[Id]) {
        let selected: HashSet<Id> = self.with_contents(selected).into_iter().collect();
        // Keep the visible end of a connection when its attached shape is deleted.
        let ends = self.line_ends();
        for (c, ends) in self.connectors.iter_mut().zip(ends) {
            c.detach(ends, |id| !selected.contains(&id));
        }
        self.nodes.retain(|n| !selected.contains(&n.id));
        self.connectors.retain(|c| !selected.contains(&c.id));
        if !self.groups.is_empty() || !self.links.is_empty() {
            let live = self.live_groups();
            self.links.retain(|g, _| live.contains(g));
            self.groups.retain(|g, info| {
                info.other.retain(|(id, _)| !selected.contains(id));
                live.contains(g) && info.head.is_none_or(|h| !selected.contains(&h))
            });
        }
    }
    pub fn translate(&mut self, ids: &[Id], dx: f64, dy: f64) {
        let ids: Vec<Id> = self.movable(ids).into_iter().collect();
        self.shift(&ids, Point::new(dx, dy));
    }
    /// 指定した図形・線だけを、固定・グループによらず動かす。
    pub fn shift(&mut self, ids: &[Id], d: Point) {
        let ids: HashSet<Id> = ids.iter().copied().collect();
        for n in self.nodes.iter_mut().filter(|n| ids.contains(&n.id)) {
            n.rect.x += d.x;
            n.rect.y += d.y;
        }
        for c in self.connectors.iter_mut().filter(|c| ids.contains(&c.id)) {
            c.shift(d.x, d.y);
        }
    }
    pub fn duplicate(&mut self, ids: &[Id]) -> Vec<Id> {
        self.duplicate_in(ids, None)
    }
    /// `duplicate` と同じ。グループ `scope` の編集中は、複製もその中に作る。
    pub fn duplicate_in(&mut self, ids: &[Id], scope: Option<Id>) -> Vec<Id> {
        let chosen: HashSet<Id> = ids.iter().copied().collect();
        let ids: HashSet<Id> = self.with_contents(ids).into_iter().collect();
        let tree = self.tree();
        let mut map = std::collections::HashMap::new();
        let mut groups = std::collections::HashMap::new();
        let mut copied = Vec::new();
        // 容器だけを複製しても、入っている容器は元のものを使う
        let heads: HashSet<Id> = (self.groups.iter())
            .filter(|(_, i)| i.head.is_some_and(|h| ids.contains(&h)))
            .map(|(g, _)| *g)
            .collect();
        let outer = |g: Id| tree.outside(Some(g), scope) == Some(g) && !heads.contains(&g);
        let mut copy = |doc: &mut Self, group: Option<Id>| {
            let own = group?;
            for g in tree.chain(group).take_while(|g| !outer(*g)) {
                groups.entry(g).or_insert_with(|| doc.id());
            }
            Some(groups.get(&own).copied().unwrap_or(own))
        };
        for mut n in self.nodes.clone() {
            if ids.contains(&n.id) {
                let old = n.id;
                n.id = self.id();
                map.insert(old, n.id);
                n.group = copy(self, n.group);
                n.rect.x += 16.;
                n.rect.y += 16.;
                if chosen.contains(&old) {
                    copied.push(n.id);
                }
                self.nodes.push(n);
            }
        }
        let lines: Vec<Connector> = (self.connectors.iter())
            .filter(|c| ids.contains(&c.id) || c.between(|id| ids.contains(&id)))
            .cloned()
            .collect();
        for c in &lines {
            let id = self.id();
            map.insert(c.id, id);
        }
        for mut c in lines {
            let old = c.id;
            c.id = map[&old];
            c.group = copy(self, c.group);
            c.shift(16., 16.);
            c.start.retarget(&map);
            c.end.retarget(&map);
            if chosen.contains(&old) || !ids.contains(&old) {
                copied.push(c.id);
            }
            self.connectors.push(c);
        }
        let source = self.groups.clone();
        self.copy_groups(&source, &map, &groups);
        // 元と同じ容器に入れる
        for (old, new) in &groups {
            let parent = source.get(old).and_then(|i| i.parent);
            if let Some(parent) = parent.filter(|p| !groups.contains_key(p)) {
                self.groups.entry(*new).or_default().parent = Some(parent);
            }
        }
        // コピーしたグループは元のグループとリンクする（グループの編集を反映する）
        for (old, new) in groups {
            let link = self.link_of(old);
            self.links.insert(new, link);
        }
        copied
    }
    pub fn bounds(&self) -> Rect {
        let shown = self.shown();
        let doc = &*shown;
        let mut bounds = None;
        let routes = router::Router::new(doc).all();
        for r in doc
            .nodes
            .iter()
            .map(|n| {
                n.turned_rect(shapes::visual_rect(n).union(label::node_label_rect(n)))
                    .expand(n.font_size * 2. + n.line_width)
            })
            .chain(
                routes
                    .iter()
                    .zip(&doc.connectors)
                    .flat_map(|(r, c)| label::placed_rects(c, &r.points)),
            )
            .chain(
                routes
                    .iter()
                    .zip(&doc.connectors)
                    .flat_map(|(r, c)| {
                        let reach = c.style.wide.as_ref().map_or(0., |w| w.reach(c.width));
                        r.points.iter().map(move |p| (*p, reach))
                    })
                    .map(|(p, reach)| {
                        Rect {
                            x: p.x,
                            y: p.y,
                            w: 0.,
                            h: 0.,
                        }
                        .expand((self.jump_radius + 20.).max(reach))
                    }),
            )
        {
            bounds = Some(bounds.map_or(r, |b: Rect| b.union(r)));
        }
        bounds
            .unwrap_or(Rect {
                x: 0.,
                y: 0.,
                w: 800.,
                h: 600.,
            })
            .expand(16.)
    }
    fn validate_active(&self) -> Result<()> {
        if self.next_id == 0 || self.next_id > 1_000_000_000_000 {
            return Err("ID の採番状態が不正です".into());
        }
        if self.nodes.len() > 100_000
            || self.connectors.len() > 100_000
            || self.assets.len() > 10_000
        {
            return Err("図の要素数が上限を超えています".into());
        }
        let finite = |v: f64| v.is_finite() && v.abs() <= 1e7;
        if !finite(self.grid)
            || self.grid < 1.
            || self.grid > 1000.
            || !finite(self.jump_radius)
            || !(0.5..=100.).contains(&self.jump_radius)
            || !finite(self.font_size)
            || !(4.0..=512.).contains(&self.font_size)
            || self.font_family.len() > 1024
        {
            return Err("文書の設定が不正です".into());
        }
        let mut ids = HashSet::new();
        for id in self
            .nodes
            .iter()
            .map(|n| n.id)
            .chain(self.connectors.iter().map(|c| c.id))
            .chain(self.assets.iter().map(|a| a.id))
        {
            if id == 0 || id >= self.next_id || !ids.insert(id) {
                return Err("要素の ID が不正です".into());
            }
        }
        for n in &self.nodes {
            if n.group
                .is_some_and(|id| id == 0 || id >= self.next_id || ids.contains(&id))
            {
                return Err("グループの ID が不正です".into());
            }
            let r = n.rect;
            if ![r.x, r.y, r.w, r.h, n.font_size, n.line_width]
                .into_iter()
                .all(finite)
                || r.w < 1.
                || r.h < 1.
                || !(4.0..=512.).contains(&n.font_size)
                || !(0.1..=100.).contains(&n.line_width)
                || n.label.len() > 65536
                || n.text.color > 0xffffff
                || n.icon_color.is_some_and(|c| c > 0xffffff)
                || !n.style.valid()
                || n.tail.is_some_and(|t| {
                    !finite(t.x) || !finite(t.y) || t.x.abs() > 10000. || t.y.abs() > 10000.
                })
            {
                return Err("図形の寸法・文字が不正です".into());
            }
            if n.asset
                .is_some_and(|id| !self.assets.iter().any(|a| a.id == id))
            {
                return Err("素材が見つかりません".into());
            }
        }
        for c in &self.connectors {
            if c.group
                .is_some_and(|id| id == 0 || id >= self.next_id || ids.contains(&id))
            {
                return Err("接続線のグループIDが不正です".into());
            }
            for e in [c.start, c.end] {
                match e {
                    Endpoint::Free(p) if !finite(p.x) || !finite(p.y) => {
                        return Err("接続位置が不正です".into());
                    }
                    Endpoint::Attached { node, .. } if self.node(node).is_none() => {
                        return Err("接続先が不正です".into());
                    }
                    Endpoint::OnLine { at, .. } if !(0.0..=1.).contains(&at) => {
                        return Err("線の途中の接続位置が不正です".into());
                    }
                    _ => {}
                }
            }
            if c.waypoints.len() > 1000
                || c.waypoints.iter().any(|p| !finite(p.x) || !finite(p.y))
                || !(0.1..=100.).contains(&c.width)
                || !c.corner_radius.is_finite()
                || !(0.0..=10000.).contains(&c.corner_radius)
                || c.text.color > 0xffffff
                || c.label.len() > 65536
                || !c.style.valid()
            {
                return Err("接続線が不正です".into());
            }
        }
        if !self.unsettled_lines().is_empty() {
            return Err("線のつながりが循環しているか、接続先の線がありません".into());
        }
        for a in &self.assets {
            if a.svg.len() > 8 * 1024 * 1024 || a.name.len() > 4096 || a.source.len() > 16384 {
                return Err("素材が大きすぎます".into());
            }
            render::validate_svg(&a.svg)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct History {
    undo: Vec<Document>,
    redo: Vec<Document>,
}
impl History {
    pub fn commit(&mut self, before: Document, after: &Document) {
        if &before != after {
            self.undo.push(before);
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo(&mut self, doc: &mut Document) {
        if let Some(d) = self.undo.pop() {
            self.redo.push(std::mem::replace(doc, d));
        }
    }
    pub fn redo(&mut self, doc: &mut Document) {
        if let Some(d) = self.redo.pop() {
            self.undo.push(std::mem::replace(doc, d));
        }
    }
}

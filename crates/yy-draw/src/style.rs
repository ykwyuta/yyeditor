//! 図形・線の追加の書式（回転・透明度・グラデーション・影・破線・矢じり・線の文字など）。
//!
//! すべて既定のままなら従来と同じ見た目になる。旧形式を保つため、既定と違う図形・線だけを
//! NSTX・LSTX チャンクに保存する。
use crate::*;

/// 破線の型（線と間の長さの繰り返し、DIP）。先頭の「実線」は空。
pub const DASHES: &[(&[f64], &str)] = &[
    (&[], "実線"),
    (&[6., 4.], "破線"),
    (&[12., 6.], "長い破線"),
    (&[2., 3.], "点線"),
    (&[10., 4., 2., 4.], "一点鎖線"),
];
/// 接続線の破線の既定の型。
pub const LINE_DASH: &[f64] = &[6., 4.];
/// グラデーションの向き。塗りの色から、この向きにグラデーションの色へ変わる。
pub const GRADIENTS: [&str; 5] = ["下へ", "右へ", "上へ", "左へ", "中心から外へ"];
/// 影のずれ（DIP）と色・濃さ。
pub const SHADOW: (f64, f64) = (2., 3.);
pub const SHADOW_COLOR: u32 = 0x808080;
pub const SHADOW_OPACITY: f64 = 0.4;
/// 二重線の 2 本の間隔（線幅 1 のとき）。
pub const DOUBLE_GAP: f64 = 4.;
/// 接続線の文字の既定の大きさ。
pub const LINE_FONT_SIZE: f64 = 14.;

/// 追加の書式の入れ物。既定のままなら実体を持たず、図形・線の複製と比較を軽くする
/// （編集のたびに文書全体を複製・比較するため）。中身は `Deref` でそのまま読み書きできる。
#[derive(Clone, Debug)]
pub struct Styled<T>(Option<std::boxed::Box<T>>);
/// `Styled` に入れる書式の、読むだけのときに見せる既定値。
pub trait Plain: Default + PartialEq + 'static {
    fn plain() -> &'static Self;
}
impl Plain for NodeStyle {
    fn plain() -> &'static Self {
        static PLAIN: std::sync::LazyLock<NodeStyle> = std::sync::LazyLock::new(Default::default);
        &PLAIN
    }
}
impl Plain for LineStyle {
    fn plain() -> &'static Self {
        static PLAIN: std::sync::LazyLock<LineStyle> = std::sync::LazyLock::new(Default::default);
        &PLAIN
    }
}
impl<T> Default for Styled<T> {
    fn default() -> Self {
        Self(None)
    }
}
impl<T: Plain> From<T> for Styled<T> {
    fn from(style: T) -> Self {
        Self((style != *T::plain()).then(|| std::boxed::Box::new(style)))
    }
}
impl<T: Plain> std::ops::Deref for Styled<T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0.as_deref().unwrap_or_else(|| T::plain())
    }
}
impl<T: Plain> std::ops::DerefMut for Styled<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.0.get_or_insert_with(Default::default)
    }
}
impl<T: Plain> PartialEq for Styled<T> {
    fn eq(&self, other: &Self) -> bool {
        // 書き換えて既定に戻したものは、実体があっても既定と等しい
        self.0.is_none() && other.0.is_none() || **self == **other
    }
}

/// 図形の追加の書式。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeStyle {
    /// 時計回りの回転（度、-180 より大きく 180 以下）。図形の中心を軸に、文字も一緒に回る。
    pub rotation: f64,
    /// 図形の不透明度（0〜100 %）。文字には掛けない。
    pub opacity: u8,
    /// 塗りだけ・枠線だけの不透明度（`opacity` に掛け合わせる）。
    pub fill_opacity: u8,
    pub stroke_opacity: u8,
    /// グラデーションの終わりの色と向き（`GRADIENTS` の番号）。
    pub gradient: Option<(u32, u8)>,
    pub shadow: bool,
    /// 枠線の破線の型。空なら実線。
    pub dash: Vec<f64>,
    pub no_fill: bool,
    pub no_stroke: bool,
    /// 素材が図形の輪郭で、塗り・線の色を図形の設定に合わせる（`tint::PAINTS` の色を置き換える）。
    pub outline: bool,
    pub underline: bool,
    /// 文字を下から上へ読む向きに 90° 回す。
    pub vertical: bool,
    /// 図形の幅に収まるように文字を折り返す。
    pub wrap: bool,
    /// 図形の中の文字の、左・上・右・下に足す余白（DIP、負なら広げる）。
    pub padding: [f64; 4],
    pub label_background: Option<u32>,
    /// フォント名。空なら文書のフォント。
    pub font: String,
    /// 取り込んでいない外部の画像の場所。表示せず、draw.io 形式への書き出しで元に戻す。
    pub picture: String,
    pub meta: Meta,
}
impl Default for NodeStyle {
    fn default() -> Self {
        Self {
            rotation: 0.,
            opacity: 100,
            fill_opacity: 100,
            stroke_opacity: 100,
            gradient: None,
            shadow: false,
            dash: vec![],
            no_fill: false,
            no_stroke: false,
            outline: false,
            underline: false,
            vertical: false,
            wrap: false,
            padding: [0.; 4],
            label_background: None,
            font: String::new(),
            picture: String::new(),
            meta: Meta::default(),
        }
    }
}
/// 見た目に出ない付加情報。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub link: String,
    pub tooltip: String,
    /// 独自の属性（名前と値）。
    pub attributes: Vec<(String, String)>,
}
/// 矢じりの形。追加は末尾だけ（保存した番号を保つ）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HeadKind {
    #[default]
    Block,
    BlockThin,
    Classic,
    ClassicThin,
    Open,
    OpenThin,
    Diamond,
    DiamondThin,
    Oval,
    Box,
    HalfOpen,
    HalfBlock,
    DoubleBlock,
    Cross,
    Dash,
    Bar,
    ErOne,
    ErMandatoryOne,
    ErMany,
    ErOneToMany,
    ErZeroToOne,
    ErZeroToMany,
    Circle,
    CirclePlus,
    HalfCircle,
}
use HeadKind::*;
/// 画面で選べる矢じり（形・塗り・名前）。
pub const HEADS: &[(HeadKind, bool, &str)] = &[
    (Block, true, "三角"),
    (Block, false, "三角（白抜き）"),
    (BlockThin, true, "細い三角"),
    (BlockThin, false, "細い三角（白抜き）"),
    (Classic, true, "矢羽根"),
    (Classic, false, "矢羽根（白抜き）"),
    (ClassicThin, true, "細い矢羽根"),
    (Open, false, "開いた矢"),
    (OpenThin, false, "細い開いた矢"),
    (HalfOpen, false, "片側だけの開いた矢"),
    (HalfBlock, true, "片側だけの三角"),
    (DoubleBlock, true, "二重の三角"),
    (DoubleBlock, false, "二重の三角（白抜き）"),
    (Diamond, true, "ひし形"),
    (Diamond, false, "ひし形（白抜き）"),
    (DiamondThin, true, "細いひし形"),
    (DiamondThin, false, "細いひし形（白抜き）"),
    (Oval, true, "丸"),
    (Oval, false, "丸（白抜き）"),
    (Box, true, "四角"),
    (Box, false, "四角（白抜き）"),
    (Cross, false, "×"),
    (Dash, false, "斜線"),
    (Bar, false, "縦線"),
    (ErOne, false, "ER: 1"),
    (ErMandatoryOne, false, "ER: 必ず 1"),
    (ErMany, false, "ER: 多"),
    (ErOneToMany, false, "ER: 1 以上"),
    (ErZeroToOne, false, "ER: 0 か 1"),
    (ErZeroToMany, false, "ER: 0 以上"),
    (Circle, true, "大きい丸"),
    (Circle, false, "大きい丸（白抜き）"),
    (CirclePlus, false, "丸に十字"),
    (HalfCircle, false, "半円"),
];
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Head {
    pub kind: HeadKind,
    pub filled: bool,
    /// 大きさ（DIP）。実際の長さはこれに線幅を足したもの。
    pub size: f64,
}
impl Default for Head {
    fn default() -> Self {
        Self {
            kind: Block,
            filled: true,
            size: 8.,
        }
    }
}
/// 線の上の文字の位置（文字の中心）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    /// 線に沿った位置（-1 始点、0 中ほど、1 終点）。
    pub at: f64,
    /// 線に垂直なずれ（進む向きの左が正）。
    pub shift: f64,
    /// 縦横のずれ。
    pub offset: Point,
}
impl Place {
    pub fn point(self, points: &[Point]) -> Point {
        let p = geometry::along(points, (self.at + 1.) / 2., self.shift);
        Point::new(p.x + self.offset.x, p.y + self.offset.y)
    }
}
/// 線に付ける 2 つ目以降の文字（多重度など）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LineLabel {
    pub text: String,
    pub place: Place,
    pub size: f64,
    pub color: u32,
    pub background: Option<u32>,
    pub markdown: bool,
}
impl LineLabel {
    /// 線の端に置く文字。
    pub fn at_end(text: String, end: bool, color: u32) -> Self {
        Self {
            text,
            place: Place {
                at: if end { 0.8 } else { -0.8 },
                shift: 12.,
                offset: Point::default(),
            },
            size: 12.,
            color,
            background: None,
            markdown: true,
        }
    }
}
/// 太い矢印の線の形（DIP）。経路に沿った帯の両端に、線の矢じりの代わりの三角の頭が付く。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wide {
    /// 帯の幅。
    pub width: f64,
    /// 始点・終点の頭の長さと、帯の幅からの広がり（両側の合計）。
    pub heads: [(f64, f64); 2],
    pub fill: Option<u32>,
}
impl Default for Wide {
    fn default() -> Self {
        Self {
            width: 10.,
            heads: [(18., 20.); 2],
            fill: None,
        }
    }
}
impl Wide {
    fn valid(&self) -> bool {
        let size = |v: f64| (0.0..=1000.).contains(&v);
        size(self.width)
            && self.heads.iter().all(|h| size(h.0) && size(h.1))
            && self.fill.is_none_or(|c| c <= 0xffffff)
    }
    /// 帯の中心から、いちばん広い所の縁までの距離。
    pub fn reach(&self, line: f64) -> f64 {
        let head = self.heads[0].1.max(self.heads[1].1);
        (self.width + (line - 1.).max(0.) + head + line) / 2.
    }
    /// 経路 `points` に沿った輪郭。`on` は始点・終点に頭を付けるか、`line` は縁の線の太さ。
    pub fn outline(&self, points: &[Point], on: [bool; 2], line: f64) -> Vec<Point> {
        let gap = line / 2.;
        let length = |i: usize| if on[i] { self.heads[i].0 + line } else { 0. };
        let ends = geometry::trimmed(points, gap, gap);
        let body = geometry::trimmed(&ends, length(0), length(1));
        let half = (self.width + (line - 1.).max(0.)) / 2.;
        let mut left = geometry::parallel(&body, half);
        let mut right = geometry::parallel(&body, -half);
        if left.len() < 2 {
            return vec![];
        }
        let head = |i: usize, base: Point, tip: Point| {
            let l = base.distance(tip);
            if !on[i] || l < 1e-6 {
                return None;
            }
            let k = (half + (self.heads[i].1 + line) / 2.) / l;
            let (x, y) = ((tip.y - base.y) * k, -(tip.x - base.x) * k);
            Some([
                Point::new(base.x + x, base.y + y),
                tip,
                Point::new(base.x - x, base.y - y),
            ])
        };
        let (first, last) = (body.first().copied(), body.last().copied());
        let tips = (ends.first().copied(), ends.last().copied());
        if let (Some(b), Some(t)) = (last, tips.1) {
            left.extend(head(1, b, t).into_iter().flatten());
        }
        right.reverse();
        left.append(&mut right);
        if let (Some(b), Some(t)) = (first, tips.0) {
            left.extend(head(0, b, t).into_iter().flatten());
        }
        left
    }
}
/// 接続線の追加の書式。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LineStyle {
    pub start: Head,
    pub end: Head,
    /// 破線の型（`Connector::dashed` のとき）。空なら `LINE_DASH`。
    pub dash: Vec<f64>,
    pub double: bool,
    /// 太い矢印。二重線・矢じりの形・破線の型より優先する。
    pub wide: Option<Wide>,
    /// draw.io と同じ通り方にする。曲線は途中点を通らず途中点へ引かれて曲がり、直交線は
    /// 図形を避けずに L 字か、中央で折る Z 字で結ぶ。
    pub pull: bool,
    pub opacity: u8,
    pub shadow: bool,
    /// 始点・終点の、接続点からずらした接続位置。`Endpoint` の接続点の番号と、図形の枠の中の
    /// 割合（回転する前）。番号が今の接続と違うときは使わない。
    pub pins: [Option<(u8, Point)>; 2],
    pub label_size: f64,
    pub label_background: Option<u32>,
    /// 文字の位置。`None` は従来の位置（中ほどの点の少し上）。
    pub label_place: Option<Place>,
    pub labels: Vec<LineLabel>,
    pub underline: bool,
    pub font: String,
    pub meta: Meta,
}
impl Default for LineStyle {
    fn default() -> Self {
        Self {
            start: Head::default(),
            end: Head::default(),
            dash: vec![],
            double: false,
            wide: None,
            pull: false,
            opacity: 100,
            shadow: false,
            pins: [None; 2],
            label_size: LINE_FONT_SIZE,
            label_background: None,
            label_place: None,
            labels: vec![],
            underline: false,
            font: String::new(),
            meta: Meta::default(),
        }
    }
}

fn finite(v: f64) -> bool {
    v.is_finite() && v.abs() <= 1e7
}
fn valid_dash(d: &[f64]) -> bool {
    d.len() <= 16
        && d.iter().all(|v| finite(*v) && *v >= 0.)
        && (d.is_empty() || d.iter().sum::<f64>() >= 0.1)
}
impl Meta {
    fn valid(&self) -> bool {
        self.link.len() <= 65536
            && self.tooltip.len() <= 65536
            && self.attributes.len() <= 1000
            && self
                .attributes
                .iter()
                .all(|(k, v)| k.len() <= 1024 && v.len() <= 65536)
    }
}
impl NodeStyle {
    pub fn valid(&self) -> bool {
        finite(self.rotation)
            && self.rotation > -180.
            && self.rotation <= 180.
            && [self.opacity, self.fill_opacity, self.stroke_opacity]
                .iter()
                .all(|v| *v <= 100)
            && self
                .gradient
                .is_none_or(|(c, d)| c <= 0xffffff && usize::from(d) < GRADIENTS.len())
            && valid_dash(&self.dash)
            && self.padding.iter().all(|v| finite(*v))
            && self.label_background.is_none_or(|c| c <= 0xffffff)
            && self.font.len() <= 1024
            && self.picture.len() <= 65536
            && self.meta.valid()
    }
}
impl LineStyle {
    pub fn valid(&self) -> bool {
        let place = |p: &Place| {
            (-1.0..=1.).contains(&p.at) && [p.shift, p.offset.x, p.offset.y].into_iter().all(finite)
        };
        let size = |v: f64| (4.0..=512.).contains(&v);
        [self.start, self.end]
            .iter()
            .all(|h| (0.0..=500.).contains(&h.size))
            && valid_dash(&self.dash)
            && self.opacity <= 100
            && self.wide.as_ref().is_none_or(Wide::valid)
            && self
                .pins
                .iter()
                .flatten()
                .all(|(_, p)| finite(p.x) && finite(p.y))
            && size(self.label_size)
            && self.label_background.is_none_or(|c| c <= 0xffffff)
            && self.label_place.as_ref().is_none_or(place)
            && self.labels.len() <= 100
            && self.labels.iter().all(|l| {
                l.text.len() <= 65536
                    && place(&l.place)
                    && size(l.size)
                    && l.color <= 0xffffff
                    && l.background.is_none_or(|c| c <= 0xffffff)
            })
            && self.font.len() <= 1024
            && self.meta.valid()
    }
}
/// 角度を -180 より大きく 180 以下にそろえる。
pub fn normalize_angle(degrees: f64) -> f64 {
    let v = degrees.rem_euclid(360.);
    if v > 180. { v - 360. } else { v }
}

/// `center` を軸に時計回りに回した点。
pub fn rotate(p: Point, center: Point, degrees: f64) -> Point {
    if degrees == 0. {
        return p;
    }
    // 90° 単位は誤差なく回す
    let (s, c) = match degrees.rem_euclid(360.) {
        90. => (1., 0.),
        180. => (0., -1.),
        270. => (-1., 0.),
        d => d.to_radians().sin_cos(),
    };
    let (dx, dy) = (p.x - center.x, p.y - center.y);
    Point::new(center.x + dx * c - dy * s, center.y + dx * s + dy * c)
}
impl Node {
    /// 図形と一緒に回した点（回転前の座標 → 文書の座標）。
    pub fn turned(&self, p: Point) -> Point {
        rotate(p, self.rect.center(), self.style.rotation)
    }
    /// `turned` の逆（文書の座標 → 回転前の座標）。
    pub fn unturned(&self, p: Point) -> Point {
        rotate(p, self.rect.center(), -self.style.rotation)
    }
    /// 回転前の矩形 `r` を回したものを囲む矩形。
    pub fn turned_rect(&self, r: Rect) -> Rect {
        if self.style.rotation == 0. {
            return r;
        }
        let at = |x: f64, y: f64| {
            let p = self.turned(Point::new(x, y));
            Rect {
                x: p.x,
                y: p.y,
                w: 0.,
                h: 0.,
            }
        };
        at(r.x, r.y)
            .union(at(r.x + r.w, r.y))
            .union(at(r.x, r.y + r.h))
            .union(at(r.x + r.w, r.y + r.h))
    }
    /// 回転を含めた、図形の枠を囲む矩形。
    pub fn frame(&self) -> Rect {
        self.turned_rect(self.rect)
    }
    /// 回転前の座標で枠を `r` に変える。中心が動いても、回した見た目で動かしていない側が
    /// 動かないように枠の位置を直す。
    pub fn reframe(&mut self, r: Rect) {
        let center = self.turned(r.center());
        self.rect = Rect {
            x: center.x - r.w / 2.,
            y: center.y - r.h / 2.,
            ..r
        };
    }
}
impl Connector {
    /// 接続している図形 `n` の上の、線の端の位置。
    pub fn end_on(&self, n: &Node, end: bool, side: u8) -> Point {
        match self.style.pins[usize::from(end)] {
            Some((pinned, p)) if pinned == side && n.shape != Shape::Junction => {
                let r = n.rect;
                n.turned(Point::new(r.x + r.w * p.x, r.y + r.h * p.y))
            }
            _ => ports::point(n, side),
        }
    }
    /// 線の端を付け替える。
    pub fn attach(&mut self, end: bool, e: Endpoint) {
        if end {
            self.end = e;
        } else {
            self.start = e;
        }
        self.style.pins[usize::from(end)] = None;
    }
}
impl Document {
    /// 線の端の位置。
    pub fn line_end(&self, c: &Connector, end: bool) -> Point {
        match if end { c.end } else { c.start } {
            Endpoint::Free(p) => p,
            Endpoint::Attached { node, side } => self
                .node(node)
                .map(|n| c.end_on(n, end, side))
                .unwrap_or_default(),
            Endpoint::OnLine { line, at } => router::Index::new(self).on_line(line, at),
        }
    }
}
/// 矢じりの分だけ線を短くする長さ。
pub fn trim(head: Head, width: f64) -> f64 {
    if head == Head::default() {
        return 0.; // 従来の矢じりは線の端に重ねる
    }
    let length = head.size + width;
    match head.kind {
        Block | BlockThin | HalfBlock => length + width * 1.118,
        DoubleBlock => 2. * length + width * 1.118,
        Classic | ClassicThin => length * 0.75 + width * 1.118,
        Open | OpenThin | HalfOpen => width * 1.118,
        Diamond | DiamondThin => length + width,
        Oval => head.size / 2.,
        Box | HalfCircle => length,
        Circle | CirclePlus => 2. * length,
        _ => 0.,
    }
}
/// 矢じりの SVG。`tip` が線の端、`from` が線の手前の点。片側だけの矢じりは、始点と終点
/// （`end`）で線の同じ側に出す。
pub fn head_svg(
    s: &mut String,
    head: Head,
    end: bool,
    (from, tip): (Point, Point),
    color: u32,
    width: f64,
) {
    use std::fmt::Write;
    let l = from.distance(tip);
    if l < 0.01 || head.size + width <= 0. {
        return;
    }
    let (ux, uy) = ((tip.x - from.x) / l, (tip.y - from.y) / l);
    // `a` は端から手前へ、`b` は横への距離
    let at = |a: f64, b: f64| {
        let round = |v: f64| (v * 1000.).round() / 1000.;
        format!(
            "{} {}",
            round(tip.x - ux * a - uy * b),
            round(tip.y - uy * a + ux * b)
        )
    };
    let length = head.size + width;
    let polygon = |points: &[(f64, f64)]| {
        let points: Vec<_> = points.iter().map(|(a, b)| at(*a, *b)).collect();
        format!("M {}", points.join(" L "))
    };
    let circle = |center: f64, r: f64| {
        format!(
            "M {} A {r} {r} 0 1 1 {} A {r} {r} 0 1 1 {} Z",
            at(center - r, 0.),
            at(center + r, 0.),
            at(center - r, 0.)
        )
    };
    let off = width * 1.118;
    let thin = |kind| if head.kind == kind { 3. } else { 2. };
    let mut paths: Vec<(String, bool)> = vec![];
    let many = |n: f64| polygon(&[(0., n / 2.), (n, 0.), (0., -n / 2.)]);
    let bar = |a: f64, n: f64| polygon(&[(a, n / 2.), (a, -n / 2.)]);
    let n = length + 1.;
    let half = if end { -length / 2. } else { length / 2. };
    match head.kind {
        Block | BlockThin => {
            let b = length / thin(BlockThin);
            paths.push((
                polygon(&[(off, 0.), (off + length, b), (off + length, -b)]) + " Z",
                true,
            ));
        }
        HalfBlock => paths.push((
            polygon(&[(off, 0.), (off + length, half), (off + length, 0.)]) + " Z",
            true,
        )),
        DoubleBlock => {
            for i in [0., 1.] {
                let o = off + length * i;
                paths.push((
                    polygon(&[
                        (o, 0.),
                        (o + length, length / 2.),
                        (o + length, -length / 2.),
                    ]) + " Z",
                    true,
                ));
            }
        }
        Classic | ClassicThin => {
            let b = length / thin(ClassicThin);
            paths.push((
                polygon(&[
                    (off, 0.),
                    (off + length, b),
                    (off + length * 0.75, 0.),
                    (off + length, -b),
                ]) + " Z",
                true,
            ));
        }
        Open | OpenThin => {
            let b = length / thin(OpenThin);
            paths.push((
                polygon(&[(off + length, b), (off, 0.), (off + length, -b)]),
                false,
            ));
        }
        HalfOpen => paths.push((polygon(&[(off + length, half), (off, 0.)]), false)),
        Diamond | DiamondThin => {
            let (o, b) = if head.kind == Diamond {
                (width * std::f64::consts::FRAC_1_SQRT_2, length / 2.)
            } else {
                (width * 0.9862, length / 3.4)
            };
            paths.push((
                polygon(&[
                    (o, 0.),
                    (o + length / 2., b),
                    (o + length, 0.),
                    (o + length / 2., -b),
                ]) + " Z",
                true,
            ));
        }
        Oval => paths.push((circle(0., head.size / 2.), true)),
        Box => {
            let b = length / 2.;
            paths.push((
                polygon(&[(0., b), (length, b), (length, -b), (0., -b)]) + " Z",
                true,
            ));
        }
        Cross => {
            let b = n / 2.;
            paths.push((polygon(&[(b, b), (b + n, -b)]), false));
            paths.push((polygon(&[(b, -b), (b + n, b)]), false));
        }
        Dash => paths.push((polygon(&[(n / 2., n / 2.), (n * 1.5, -n / 2.)]), false)),
        Bar => paths.push((bar(0., n), false)),
        ErOne => paths.push((bar(n / 2., n), false)),
        ErMandatoryOne => {
            paths.push((bar(n / 2., n), false));
            paths.push((bar(n, n), false));
        }
        ErMany => paths.push((many(n), false)),
        ErOneToMany => {
            paths.push((bar(n, n), false));
            paths.push((many(n), false));
        }
        ErZeroToOne => {
            paths.push((circle(n * 1.5, n / 2.), true));
            paths.push((bar(n / 2., n), false));
        }
        ErZeroToMany => {
            paths.push((circle(n * 1.5, n / 2.), true));
            paths.push((many(n), false));
        }
        Circle => paths.push((circle(length, length), true)),
        CirclePlus => {
            paths.push((circle(length, length), true));
            paths.push((polygon(&[(0., 0.), (2. * length, 0.)]), false));
            paths.push((bar(length, 2. * length), false));
        }
        HalfCircle => {
            let (a, b) = (at(0., length), at(0., -length));
            // 半円は線の側にふくらむ
            paths.push((format!("M {a} A {length} {length} 0 0 1 {b}"), false));
        }
    }
    let color = format!("#{:06x}", color & 0xffffff);
    for (path, area) in paths {
        let fill = if area && head.filled { &color } else { "none" };
        let _ = write!(
            s,
            "<path d='{path}' fill='{fill}' stroke='{color}' stroke-width='{width}' stroke-miterlimit='10'/>"
        );
    }
}
/// SVG の `fill-opacity`・`stroke-opacity` 属性（100 % なら空）。
pub fn opacity_attr(part: &str, percent: u8) -> String {
    if percent >= 100 {
        return String::new();
    }
    format!(" {part}-opacity='{}'", f64::from(percent) / 100.)
}
/// SVG の `stroke-dasharray` 属性（実線なら空）。
pub fn dash_attr(dash: &[f64]) -> String {
    if dash.is_empty() {
        return String::new();
    }
    let v: Vec<_> = dash.iter().map(f64::to_string).collect();
    format!(" stroke-dasharray='{}'", v.join(" "))
}

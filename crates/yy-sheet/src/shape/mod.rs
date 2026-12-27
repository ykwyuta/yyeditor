//! 図形・線・画像（シートの上に置く図のうち、グラフでないもの）。
//!
//! `.xlsx` の図形は元の XML をそのまま持ち、位置だけを付け替えて書き戻す（表示しない設定も残る）。
//! 画面には、XML から読み取った [`View`] を [`layout`] で並べて描く。

mod compose;
mod edit;
mod geometry;
mod handles;
pub mod ink;
pub mod layout;
mod node;
mod sites;
pub mod smart;
mod view;

use std::sync::Arc;

pub(crate) use compose::object;
pub use compose::{
    MAX_IMAGE, Member, Spot, can_group, group, image_type, is_group, join_sites, leaves_upright,
    picture, route, ungroup,
};
pub use edit::{Edit, Joins, KINDS, Kind, create, edit, joins, keeps_aspect, look, renumber, text};
pub(crate) use edit::{ids, set_id};
pub use layout::{handle_drag, handle_points, hit, is_line, layout, sideways, text_box};
pub use view::Look;
pub(crate) use view::view;

use crate::chart::Corner;
use crate::formula::Formula;
use crate::geom::Placement;
use crate::{Context, Workbook};

/// 1 枚のシートに置ける図形の数。
pub const MAX_OBJECTS: usize = 10_000;

/// 図形の種類（できる操作が違う）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    /// 図形・線・画像・グループ
    Shape,
    SmartArt,
    Slicer,
    Timeline,
    Ink,
    /// フォームのボタンなど・埋め込みオブジェクト（番号）
    Control(u32),
    /// そのほか（動かすことだけできる）
    Other,
}

impl Object {
    pub fn sort(&self) -> Sort {
        let head = |n: &str| {
            let i = self.xml.find(|c: char| c.is_ascii_whitespace() || c == '>');
            self.xml[..i.unwrap_or(0)].ends_with(n)
        };
        let has = |n: &str| self.xml.contains(n);
        if let Some(id) = crate::xlsx::control_id(&self.xml) {
            return Sort::Control(id);
        }
        if head("graphicFrame") || head("AlternateContent") {
            return if has("relIds ") {
                Sort::SmartArt
            } else if has(":timeslicer ") {
                Sort::Timeline
            } else if has(":slicer ") {
                Sort::Slicer
            } else if has("contentPart ") {
                Sort::Ink
            } else {
                Sort::Other
            };
        }
        if head("contentPart") {
            return Sort::Ink;
        }
        Sort::Shape
    }
}

/// 画像などのファイル。
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct Media {
    /// 拡張子（小文字）
    pub ext: String,
    pub bytes: Vec<u8>,
}

/// 図形の XML が使う、ほかの部品。
#[derive(Clone, Debug)]
pub struct Link {
    /// 関連の種類（`image`・`hyperlink`・`hdphoto`。ほかの部品では URL の全体）
    pub kind: String,
    pub to: Target,
}

#[derive(Clone, Debug)]
pub enum Target {
    Media(Arc<Media>),
    /// 外の場所（読みに行かない）か、ブックの中（`#Sheet1!A1`）
    Url {
        target: String,
        external: bool,
    },
    Part(Arc<Blob>),
}

/// 中身を変えずに残す部品（SmartArt の中身・コントロールの設定など）。
#[derive(Debug, Default)]
pub struct Blob {
    /// 書き戻すときの名前（番号と拡張子を除いたもの。`diagrams/data` など）
    pub name: String,
    pub ext: String,
    /// 内容の種類
    pub ctype: String,
    pub bytes: Vec<u8>,
    /// つながる部品（関連の番号と、先）
    pub links: Vec<(String, Link)>,
}

/// 図形。
#[derive(Clone, Debug)]
pub struct Object {
    pub name: Arc<str>,
    pub from: Corner,
    pub to: Corner,
    pub place: Placement,
    /// 重なりの順（大きいほど手前。グラフと共通）
    pub z: u32,
    /// 元の XML。部品への参照は [`REL`]、セルへの参照は [`TEXT_LINK`] に置き換えてある
    pub xml: Arc<str>,
    pub links: Vec<Link>,
    /// `clientData` の属性（印刷するか・保護するか）
    pub client: String,
    /// 文字を取るセル
    pub text_links: Vec<Formula>,
    /// 中のグラフ（XML では [`CHART`] と番号）
    pub charts: Vec<crate::chart::Chart>,
    pub view: Arc<View>,
}

/// 部品への参照の印（続けて番号）。
pub(crate) const REL: &str = "yy:rel:";
/// 文字をセルから取る図形の、参照の印（続けて番号）。
pub(crate) const TEXT_LINK: &str = "yy:text:";
/// グループの中のグラフの印（続けて番号）。
pub(crate) const CHART: &str = "yy:chart:";

/// 画面に出すための中身（グループの中は平らに並べる）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub hidden: bool,
    pub parts: Vec<Part>,
}

/// 長方形の回転と反転。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Turn {
    /// 左・上・幅・高さ（図全体に対する割合）
    pub at: (f32, f32, f32, f32),
    /// 時計回りの角度
    pub angle: f32,
    pub flip_h: bool,
    pub flip_v: bool,
}

/// 1 つの形。
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub turn: Turn,
    /// 入っているグループ（内側から）
    pub groups: Vec<Turn>,
    pub geometry: Geometry,
    /// 塗りの色と不透明度
    pub fill: Option<(u32, f32)>,
    pub line: Option<Stroke>,
    pub image: Option<Picture>,
    pub text: Option<Body>,
    /// グラフ（[`Object::charts`] の番号）
    pub chart: Option<usize>,
}

impl Part {
    /// 一番外の回転と反転。
    pub fn outer(&self) -> &Turn {
        self.groups.last().unwrap_or(&self.turn)
    }
}

impl View {
    /// 図全体の回転と反転。
    pub fn turn(&self) -> Turn {
        self.parts.first().map(|p| *p.outer()).unwrap_or_default()
    }

    /// 図全体の回転と反転を変える（動かしている途中の表示用。残すには [`edit`]）。
    pub fn set_turn(&mut self, angle: f32, flip_h: bool, flip_v: bool) {
        for p in &mut self.parts {
            let t = p.groups.last_mut().unwrap_or(&mut p.turn);
            (t.angle, t.flip_h, t.flip_v) = (angle, flip_h, flip_v);
        }
    }

    /// 調整値を変える（表示用）。
    pub fn set_adjust(&mut self, list: Vec<(String, f64)>) {
        if let [p] = &mut self.parts[..]
            && let Geometry::Preset(_, a) = &mut p.geometry
        {
            *a = list;
        }
    }

    /// 形の種類を変える（表示用）。
    pub fn set_preset(&mut self, name: &str) {
        if let [p] = &mut self.parts[..] {
            p.geometry = Geometry::Preset(name.into(), Vec::new());
        }
    }

    /// 1 つだけの組み込みの形の名前。
    pub fn preset(&self) -> Option<&str> {
        match &self.parts[..] {
            [
                Part {
                    geometry: Geometry::Preset(n, _),
                    ..
                },
            ] => Some(n),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    /// 名前と調整値
    Preset(String, Vec<(String, f64)>),
    Custom(Vec<Outline>),
}

/// 自由な形の 1 本の道（座標は 0〜1）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outline {
    pub steps: Vec<Step>,
    pub fill: bool,
    pub stroke: bool,
    /// 塗りの明るさ（白か黒を混ぜる割合。負なら黒）。立体的な形の面
    pub shade: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Move((f32, f32)),
    Line((f32, f32)),
    Cubic([(f32, f32); 3]),
    /// 半径・始めの角度・回る角度
    Arc((f32, f32), f32, f32),
    Close,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dash {
    #[default]
    Solid,
    Dot,
    Dash,
}

/// 線の端の形。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Head {
    pub kind: HeadKind,
    /// 線の太さに対する幅・長さ
    pub width: f32,
    pub length: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HeadKind {
    #[default]
    None,
    Triangle,
    Open,
    Stealth,
    Diamond,
    Oval,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
    pub color: u32,
    pub alpha: f32,
    /// 太さ（ポイント）
    pub width: f32,
    pub dash: Dash,
    /// 始め・終わりの端
    pub heads: [Head; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub media: Arc<Media>,
    /// 切り取る割合（左・上・右・下）
    pub crop: (f32, f32, f32, f32),
}

/// 図形の中の文字。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Body {
    pub paras: Vec<Para>,
    /// 縦の寄せ方（0: 上、1: 中央、2: 下）
    pub anchor: u8,
    /// 余白（ポイント。左・上・右・下）
    pub inset: (f32, f32, f32, f32),
    pub wrap: bool,
    /// 文字の向き（時計回りの角度。縦書きは 90 度）
    pub angle: f32,
    /// 縦書き
    pub upright: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Para {
    /// 0: 左、1: 中央、2: 右
    pub align: u8,
    pub runs: Vec<Run>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub text: String,
    /// 大きさ（ポイント）
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: u32,
    /// フォントの名前（空なら既定）
    pub font: String,
}

/// 1 つの書式の文字。`align` は 0: 左、1: 中央。
pub(crate) fn plain_text(text: &str, align: u8) -> Body {
    let runs = |t: &str| {
        vec![Run {
            text: t.to_owned(),
            size: 9.0,
            font: "Yu Gothic UI".into(),
            ..Run::default()
        }]
    };
    let paras = text.lines().map(|t| Para {
        align,
        runs: runs(t),
    });
    Body {
        paras: paras.collect(),
        anchor: 1,
        inset: (3.0, 1.0, 3.0, 1.0),
        ..Body::default()
    }
}

/// セルの値を出す図形の、今の値にしたもの（セルを見ない図形なら `None`）。
pub fn linked(o: &Object, book: &Workbook, ctx: &Context, sheet: usize) -> Option<Object> {
    let [f] = &o.text_links[..] else { return None };
    // グループの中の、どの形のものかは分からない
    let [part] = &o.view.parts[..] else {
        return None;
    };
    let body = part.text.as_ref()?;
    let run = body.paras.iter().flat_map(|p| &p.runs).next()?;
    let text = crate::chart::text_of(book, ctx, sheet, f)?;
    let mut view = (*o.view).clone();
    view.parts[0].text = Some(Body {
        paras: vec![Para {
            align: body.paras[0].align,
            runs: vec![Run {
                text,
                ..run.clone()
            }],
        }],
        ..body.clone()
    });
    Some(Object {
        view: Arc::new(view),
        ..o.clone()
    })
}

/// 色を変えたときの明るさ（HSL の明度を `mul` 倍して `add` を足す）と、鮮やかさ（`sat` 倍）。
pub(crate) fn lum(c: u32, mul: f64, add: f64, sat: f64) -> u32 {
    let ch = |s: u32| f64::from(c >> s & 0xFF) / 255.0;
    let (r, g, b) = (ch(16), ch(8), ch(0));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    let (h, s) = if d == 0.0 {
        (0.0, 0.0)
    } else {
        let s = if l > 0.5 {
            d / (2.0 - max - min)
        } else {
            d / (max + min)
        };
        let h = if max == r {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        (h / 6.0, s)
    };
    let unit = |v: f64| {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let (l, s) = (unit(l * mul + add), unit(s * sat));
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let f = |t: f64| {
        let t = t.rem_euclid(1.0);
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v * 255.0).round().clamp(0.0, 255.0) as u32
    };
    f(h + 1.0 / 3.0) << 16 | f(h) << 8 | f(h - 1.0 / 3.0)
}

#[cfg(test)]
mod tests;

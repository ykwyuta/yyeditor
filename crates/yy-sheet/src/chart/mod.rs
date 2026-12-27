//! グラフ（シートの上に置く図）。
//!
//! 棒（縦・横）・折れ線・面・円・ドーナツ・散布図を描く。値は持たず、セルの範囲への参照（式と同じ形）
//! だけを持つので、セルを変えればグラフも変わる。`.xlsx` から読んだグラフは元の XML も持ち、書き戻す
//! ときは参照だけを置き換えて使う（書体・目盛りなど、描かない設定も残る）。yysheet で種類・題名を変えた
//! グラフは作り直す。

mod ex;
pub(crate) mod geo;
pub mod layout;
mod plus;
mod states;
mod trend;

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use yy_formula::{Area, Edit, Expr};

use crate::formula::Formula;
use crate::geom::Placement;
use crate::{Context, Value, Workbook};

/// 1 枚のシートに置けるグラフの数。
pub const MAX_CHARTS: usize = 1000;
/// 1 つのグラフの系列の数。
pub const MAX_SERIES: usize = 255;
/// 1 つの系列で描く点の数（多ければ間引く）。
pub const MAX_POINTS: usize = 4000;

/// グラフの種類。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChartKind {
    /// 縦棒
    #[default]
    Column,
    /// 横棒
    Bar,
    Line,
    Area,
    Pie,
    Doughnut,
    Scatter,
    /// 描けない種類（枠だけを表示し、元の XML を残す）
    Other,
    // ここから下は、`.yys` では追加の記録に置く
    Radar,
    Bubble,
    Waterfall,
    Treemap,
    Sunburst,
    Histogram,
    Pareto,
    /// 箱ひげ図
    Box,
    Funnel,
    /// 株価（始値・高値・安値・終値。出来高は縦棒）
    Stock,
    /// 等高線
    Surface,
    /// 補助円・補助縦棒の付いた円
    OfPie,
    /// 国や地域を塗り分けた地図
    Map,
}

impl ChartKind {
    /// yysheet で作れる種類（メニューの順）。
    pub const ALL: [ChartKind; 20] = [
        ChartKind::Column,
        ChartKind::Bar,
        ChartKind::Line,
        ChartKind::Area,
        ChartKind::Pie,
        ChartKind::Doughnut,
        ChartKind::OfPie,
        ChartKind::Scatter,
        ChartKind::Bubble,
        ChartKind::Radar,
        ChartKind::Stock,
        ChartKind::Surface,
        ChartKind::Waterfall,
        ChartKind::Funnel,
        ChartKind::Histogram,
        ChartKind::Pareto,
        ChartKind::Box,
        ChartKind::Treemap,
        ChartKind::Sunburst,
        ChartKind::Map,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ChartKind::Column => "縦棒",
            ChartKind::Bar => "横棒",
            ChartKind::Line => "折れ線",
            ChartKind::Area => "面",
            ChartKind::Pie => "円",
            ChartKind::Doughnut => "ドーナツ",
            ChartKind::Scatter => "散布図",
            ChartKind::Other => "表示できないグラフ",
            ChartKind::Radar => "レーダー",
            ChartKind::Bubble => "バブル",
            ChartKind::Waterfall => "ウォーターフォール",
            ChartKind::Treemap => "ツリーマップ",
            ChartKind::Sunburst => "サンバースト",
            ChartKind::Histogram => "ヒストグラム",
            ChartKind::Pareto => "パレート図",
            ChartKind::Box => "箱ひげ図",
            ChartKind::Funnel => "じょうご",
            ChartKind::Stock => "株価",
            ChartKind::Surface => "等高線",
            ChartKind::OfPie => "補助円グラフ付き円",
            ChartKind::Map => "地図",
        }
    }

    /// Excel 2016 からの種類（ファイルでは別の形の部品になり、ほかの種類と重ねられない）か。
    pub fn is_ex(self) -> bool {
        matches!(
            self,
            ChartKind::Waterfall
                | ChartKind::Treemap
                | ChartKind::Sunburst
                | ChartKind::Histogram
                | ChartKind::Pareto
                | ChartKind::Box
                | ChartKind::Funnel
                | ChartKind::Map
        )
    }

    /// 横・縦の値の軸を持つ、点を置くグラフか。
    pub fn is_xy(self) -> bool {
        matches!(self, ChartKind::Scatter | ChartKind::Bubble)
    }

    /// 円・ドーナツ（軸がない）か。
    pub fn is_round(self) -> bool {
        matches!(
            self,
            ChartKind::Pie | ChartKind::Doughnut | ChartKind::OfPie
        )
    }
}

/// 積み上げ方。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stacking {
    #[default]
    None,
    Stacked,
    /// 100% 積み上げ
    Percent,
}

/// 凡例の位置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Legend {
    None,
    #[default]
    Right,
    Bottom,
    Top,
    Left,
}

/// 系列の名前。
#[derive(Clone, Debug, Default)]
pub enum SeriesName {
    #[default]
    None,
    Text(Arc<str>),
    Ref(Formula),
}

/// 系列。
#[derive(Clone, Debug)]
pub struct Series {
    pub name: SeriesName,
    /// 項目名（散布図では x の値）
    pub cats: Option<Formula>,
    pub vals: Formula,
    /// 棒と折れ線を重ねたグラフの、この系列の種類（なければグラフの種類）
    pub kind: Option<ChartKind>,
    /// 第 2 軸を使う
    pub secondary: bool,
    /// 色（なければ順に付ける）
    pub color: Option<u32>,
    /// 折れ線に点を付ける・散布図の点を線で結ぶ
    pub markers: bool,
    pub lines: bool,
    /// バブルの大きさ
    pub sizes: Option<Formula>,
    pub labels: Option<Labels>,
    /// ラベルの表示形式（なければセルと同じ）
    pub label_code: Option<Arc<str>>,
    pub trends: Vec<Trend>,
}

/// データ ラベル。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Labels {
    pub value: bool,
    pub category: bool,
    pub series: bool,
    /// 円グラフの割合
    pub percent: bool,
    pub pos: LabelPos,
    pub look: TextLook,
}

/// データ ラベルの位置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LabelPos {
    #[default]
    Auto,
    Center,
    InsideEnd,
    InsideBase,
    OutsideEnd,
    Above,
    Below,
    Left,
    Right,
}

impl LabelPos {
    /// 名前と、ファイルでの書き方。
    pub const ALL: [(LabelPos, &'static str, &'static str); 9] = [
        (LabelPos::Auto, "自動", ""),
        (LabelPos::Center, "中央", "ctr"),
        (LabelPos::InsideEnd, "内部外側", "inEnd"),
        (LabelPos::InsideBase, "内側軸寄り", "inBase"),
        (LabelPos::OutsideEnd, "外側", "outEnd"),
        (LabelPos::Above, "上", "t"),
        (LabelPos::Below, "下", "b"),
        (LabelPos::Left, "左", "l"),
        (LabelPos::Right, "右", "r"),
    ];

    /// この種類のグラフで選べる位置か（選べない位置を書くと、Excel が開けない）。
    pub fn fits(self, kind: ChartKind, stacking: Stacking) -> bool {
        use LabelPos as P;
        match kind {
            _ if self == P::Auto => true,
            ChartKind::Column | ChartKind::Bar => match self {
                P::Center | P::InsideEnd | P::InsideBase => true,
                P::OutsideEnd => stacking == Stacking::None,
                _ => false,
            },
            ChartKind::Line | ChartKind::Scatter | ChartKind::Bubble => {
                matches!(self, P::Center | P::Above | P::Below | P::Left | P::Right)
            }
            ChartKind::Pie | ChartKind::OfPie => {
                matches!(self, P::Center | P::InsideEnd | P::OutsideEnd)
            }
            ChartKind::Waterfall => {
                matches!(
                    self,
                    P::Center | P::InsideEnd | P::InsideBase | P::OutsideEnd
                )
            }
            ChartKind::Histogram | ChartKind::Pareto => {
                matches!(
                    self,
                    P::Center | P::InsideEnd | P::InsideBase | P::OutsideEnd
                )
            }
            _ => false,
        }
    }
}

/// 近似曲線の種類。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrendKind {
    #[default]
    Linear,
    Exponential,
    Logarithmic,
    Power,
    /// 次数（2〜6）
    Polynomial(u8),
    /// 移動平均の区間（2 以上）
    Average(u8),
}

impl TrendKind {
    /// 凡例に出す名前。
    pub fn label(self) -> String {
        match self {
            TrendKind::Linear => "線形".into(),
            TrendKind::Exponential => "指数".into(),
            TrendKind::Logarithmic => "対数".into(),
            TrendKind::Power => "累乗".into(),
            TrendKind::Polynomial(_) => "多項式".into(),
            TrendKind::Average(n) => format!("{n} 区間移動平均"),
        }
    }
}

/// 近似曲線。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Trend {
    pub kind: TrendKind,
    pub name: String,
    /// 前・後ろに延ばす長さ
    pub ahead: f64,
    pub back: f64,
    /// 式・決定係数を出す
    pub equation: bool,
    pub r2: bool,
    pub color: Option<u32>,
}

/// 文字の書式（決めていないものは既定）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TextLook {
    /// 大きさ（ポイント）
    pub size: Option<f32>,
    pub color: Option<u32>,
    pub bold: Option<bool>,
}

impl TextLook {
    /// 決めていないものを `base` で補う。
    pub fn or(self, base: TextLook) -> TextLook {
        TextLook {
            size: self.size.or(base.size),
            color: self.color.or(base.color),
            bold: self.bold.or(base.bold),
        }
    }
}

/// グラフの文字の書式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Looks {
    /// グラフの全体
    pub all: TextLook,
    pub title: TextLook,
    pub legend: TextLook,
    /// 項目（横）の軸・値（縦）の軸の、目盛りの文字と題名
    pub ticks: [TextLook; 2],
    pub axis_titles: [TextLook; 2],
}

/// Excel 2016 からの種類の設定。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExSet {
    /// ウォーターフォールの、合計にする点（0 から）
    pub totals: Vec<u32>,
    /// ヒストグラムの区間の幅・数・下と上のあふれ
    pub width: Option<f64>,
    pub count: Option<u32>,
    pub under: Option<f64>,
    pub over: Option<f64>,
}

/// 補助円グラフに置く点の決め方。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Split {
    /// 後ろの 1/3
    #[default]
    Auto,
    /// 後ろの何個か
    Last(usize),
    /// この値より小さいもの
    Below(f64),
    /// この割合（%）より小さいもの
    Percent(f64),
    Picked(Vec<u32>),
}

/// 株価・等高線・補助円・地図の設定。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plus {
    /// 高値と安値を結ぶ線・始値と終値の箱と、その色（上がった日・下がった日）
    pub hilo: bool,
    pub updown: bool,
    pub up: Option<u32>,
    pub down: Option<u32>,
    /// 箱の間隔・補助円との間（%）
    pub gap: u16,
    /// 等高線: 線だけ・真上から見る
    pub wire: bool,
    pub flat: bool,
    /// 見る向き（上下・左右）と、遠近の角度・奥行き（%）
    pub rot: [f32; 2],
    pub view: f32,
    pub right_angle: bool,
    pub depth: u16,
    /// 等高線の帯・円の項目の色
    pub bands: Vec<Option<u32>>,
    /// 補助縦棒にする・分け方・大きさ（%）
    pub bar: bool,
    pub split: Split,
    pub size: u16,
    /// 地図: 値の小さい・中くらい・大きい所の色、投影、表示する範囲、データの提供元
    pub shades: [Option<u32>; 3],
    pub projection: String,
    pub region: String,
    pub credit: String,
}

impl Default for Plus {
    fn default() -> Plus {
        Plus {
            hilo: false,
            updown: false,
            up: None,
            down: None,
            gap: 150,
            wire: false,
            flat: false,
            rot: [15.0, 20.0],
            view: 30.0,
            right_angle: false,
            depth: 100,
            bands: Vec::new(),
            bar: false,
            split: Split::Auto,
            size: 75,
            shades: [None; 3],
            projection: String::new(),
            region: String::new(),
            credit: String::new(),
        }
    }
}

impl Series {
    pub fn new(name: SeriesName, cats: Option<Formula>, vals: Formula) -> Series {
        Series {
            name,
            cats,
            vals,
            kind: None,
            secondary: false,
            color: None,
            markers: false,
            lines: false,
            sizes: None,
            labels: None,
            label_code: None,
            trends: Vec::new(),
        }
    }
}

/// 角の位置（セルと、セルの中の割合 0〜1）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Corner {
    pub row: u64,
    pub col: u32,
    pub y: f32,
    pub x: f32,
}

/// 元の XML（`c:chartSpace` の全体）。
#[derive(Clone, Debug)]
pub struct RawChart {
    pub xml: Arc<str>,
    /// XML の中の参照（`<c:f>` の現れる順。系列のほか、題名などの参照も含む）
    pub refs: Vec<Formula>,
}

/// 棒の間隔（棒の幅に対する %）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bars {
    /// 項目の間
    pub gap: u16,
    /// 同じ項目の棒の重なり（負なら間を空ける）
    pub overlap: i16,
}

impl Default for Bars {
    /// 指定がないときの Excel の値。
    fn default() -> Bars {
        Bars {
            gap: 150,
            overlap: 0,
        }
    }
}

impl Bars {
    /// 新しいグラフに Excel が付ける値。
    pub fn of(kind: ChartKind, stacking: Stacking) -> Bars {
        let (gap, overlap) = match (kind, stacking) {
            (_, Stacking::Stacked | Stacking::Percent) => (150, 100),
            (ChartKind::Bar, _) => (182, 0),
            (ChartKind::Waterfall, _) => (50, 0),
            (ChartKind::Funnel, _) => (6, 0),
            (ChartKind::Histogram | ChartKind::Pareto, _) => (0, 0),
            (ChartKind::Box, _) => (100, 0),
            _ => (219, -27),
        };
        Bars { gap, overlap }
    }
}

/// 軸の範囲（決めていないものは自動）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AxisRange {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub major: Option<f64>,
}

/// グラフ。
#[derive(Clone, Debug, Default)]
pub struct Chart {
    /// 図形の名前（「グラフ 1」）
    pub name: Arc<str>,
    pub kind: ChartKind,
    pub stacking: Stacking,
    pub title: Arc<str>,
    /// 題名が空のとき、系列の名前を題名にする（系列が 1 つのグラフ）
    pub auto_title: bool,
    pub x_title: Arc<str>,
    pub y_title: Arc<str>,
    pub legend: Legend,
    pub series: Vec<Series>,
    pub from: Corner,
    pub to: Corner,
    /// セルの寸法が変わったときの合わせ方
    pub place: Placement,
    /// 棒の間隔と、値の軸の範囲（第 1 軸・第 2 軸・散布図の横軸）
    pub bars: Bars,
    pub ranges: [AxisRange; 3],
    /// 同じ軸の、目盛りの表示形式（なければセルと同じ）
    pub codes: [Option<Arc<str>>; 3],
    /// 重なりの順（大きいほど手前）
    pub z: u32,
    pub looks: Looks,
    pub ex: ExSet,
    pub plus: Plus,
    /// 地図の形（ファイルに入っていたもの）
    pub geo: Option<Arc<geo::Geo>>,
    /// 表示しか残せない Excel 2016 からの種類（`kind` は [`ChartKind::Other`]）
    pub ex_other: bool,
    /// 元の XML が使う部品（参照は `yy:rel:` と番号。参照のない部品も含む）
    pub links: Vec<crate::shape::Link>,
    pub raw: Option<RawChart>,
}

impl Chart {
    /// 参照（系列ごとに 名前・項目・値 の順）。
    pub fn refs(&self) -> impl Iterator<Item = &Formula> {
        self.series.iter().flat_map(|s| {
            let name = match &s.name {
                SeriesName::Ref(f) => Some(f),
                _ => None,
            };
            name.into_iter()
                .chain(&s.cats)
                .chain([&s.vals])
                .chain(&s.sizes)
        })
    }

    fn refs_mut(&mut self) -> impl Iterator<Item = &mut Formula> {
        self.series.iter_mut().flat_map(|s| {
            let name = match &mut s.name {
                SeriesName::Ref(f) => Some(f),
                _ => None,
            };
            name.into_iter()
                .chain(&mut s.cats)
                .chain([&mut s.vals])
                .chain(&mut s.sizes)
        })
    }

    /// 株価のグラフにする（`volume` なら、1 つ目の系列は出来高の棒）。
    pub fn to_stock(&mut self, volume: bool) -> Result<(), String> {
        let prices = self.series.len() - usize::from(volume);
        if !(3..=4).contains(&prices) {
            return Err(
                "株価のグラフには、高値・安値・終値（または始値・高値・安値・終値）の順の列が要ります。\n\
                 左に出来高の列を付けることもできます。"
                    .into(),
            );
        }
        self.kind = ChartKind::Stock;
        self.bars = Bars {
            gap: 150,
            overlap: 0,
        };
        self.plus = Plus {
            hilo: true,
            updown: prices == 4,
            ..Plus::default()
        };
        let last = self.series.len() - 1;
        for (i, s) in self.series.iter_mut().enumerate() {
            let bar = volume && i == 0;
            s.kind = bar.then_some(ChartKind::Column);
            s.secondary = volume && !bar;
            s.markers = prices == 3 && i == last;
            s.trends.clear();
            s.labels = None;
        }
        Ok(())
    }

    /// データの参照をすべて渡す。
    pub(crate) fn each_ref(&mut self, f: &mut dyn FnMut(&mut Formula)) {
        self.refs_mut().for_each(&mut *f);
        if let Some(r) = &mut self.raw {
            r.refs.iter_mut().for_each(f);
        }
    }

    /// 行・列の挿入と削除に置き場所を合わせる。範囲ごと消えれば `false`。
    pub(crate) fn shift(&mut self, edit: Edit) -> bool {
        crate::geom::shift(edit, self.place, &mut self.from, &mut self.to)
    }
}

/// 描くための値。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Points {
    pub name: String,
    /// 項目名
    pub cats: Vec<String>,
    /// 項目の値（散布図の x。数値でなければ `None`）
    pub xs: Vec<Option<f64>>,
    pub vals: Vec<Option<f64>>,
    /// 値・x の表示形式（軸の数字に使う）
    pub format: Option<Arc<str>>,
    pub x_format: Option<Arc<str>>,
    /// バブルの大きさ
    pub sizes: Vec<Option<f64>>,
    /// 段になった項目名（点ごとに、外側から。1 段だけなら空）
    pub levels: Vec<Vec<String>>,
    /// 値が文字の点（番号と文字。地図の色分けに使う）
    pub words: Vec<(usize, String)>,
}

/// 参照の値（シートの番号・式のあるシート `here`）。1 つのセル・範囲・定義された名前。
pub(crate) fn read(
    book: &Workbook,
    ctx: &Context,
    here: usize,
    f: &Formula,
    out: &mut dyn FnMut(Value, Option<Arc<str>>),
) {
    if let Some(k) = &f.kept {
        for v in k.values.iter().take(MAX_POINTS) {
            out(v.clone(), None);
        }
        return;
    }
    let mut areas = Vec::new();
    match &*f.expr {
        Expr::Ref(_) | Expr::Name(_) => crate::formula::refs(&f.expr, here, None, book, &mut areas),
        _ => return,
    }
    let Some(&(si, a)) = areas.first() else {
        return;
    };
    let s = &book.sheets[si];
    let (rows, cols) = s.source_extent();
    let a = Area {
        r1: a.r1.min(rows.max(a.r0 + 1) - 1),
        c1: a.c1.min(cols.max(a.c0 + 1) - 1),
        ..a
    };
    if a.r0 > a.r1 || a.c0 > a.c1 {
        return;
    }
    let n = a.rows().saturating_mul(u64::from(a.cols()));
    // 多すぎる点は等間隔に間引く
    let step = n.div_ceil(MAX_POINTS as u64).max(1);
    let mut i = 0;
    while i < n {
        let (r, c) = (
            a.r0 + i / u64::from(a.cols()),
            a.c0 + (i % u64::from(a.cols())) as u32,
        );
        out(
            s.get_source(ctx, r, c).unwrap_or_default(),
            s.format_source(r, c),
        );
        i += step;
    }
}

/// 値の表示（表示形式を当てる）。
pub(crate) fn shown(v: &Value, fmt: Option<&str>, book: &Workbook) -> String {
    match (v, fmt) {
        (Value::Number(n), Some(f)) => yy_numfmt::format_number(f, *n, book.date_system),
        (v, _) => v.general_text(),
    }
}

/// 参照の先頭のセルの表示（参照でなければ `None`）。
pub(crate) fn text_of(book: &Workbook, ctx: &Context, here: usize, f: &Formula) -> Option<String> {
    let mut out = None;
    read(book, ctx, here, f, &mut |v, fmt| {
        out.get_or_insert_with(|| shown(&v, fmt.as_deref(), book));
    });
    out
}

/// 系列の値を読む（`here` はグラフのあるシート）。
pub fn points(book: &Workbook, ctx: &Context, here: usize, s: &Series) -> Points {
    let mut p = Points::default();
    match &s.name {
        SeriesName::None => {}
        SeriesName::Text(t) => p.name = t.to_string(),
        SeriesName::Ref(f) => read(book, ctx, here, f, &mut |v, fmt| {
            if !p.name.is_empty() {
                p.name.push(' ');
            }
            p.name.push_str(&shown(&v, fmt.as_deref(), book));
        }),
    }
    if let Some(c) = &s.cats {
        // 段になった項目名（`A2:B9`）は、最後の列だけを項目名にする
        let depth = match (&*c.expr, &c.kept) {
            (Expr::Ref(r), None) if r.area.rows() > 1 => r.area.cols().min(16) as usize,
            _ => 1,
        };
        let mut i = 0;
        let mut row: Vec<String> = Vec::new();
        read(book, ctx, here, c, &mut |v, fmt| {
            i += 1;
            if depth > 1 {
                row.push(shown(&v, fmt.as_deref(), book));
                if i % depth != 0 {
                    return;
                }
                // 空の段は、上と同じ
                let now = std::mem::take(&mut row);
                let last = p.levels.last().cloned().unwrap_or_default();
                let mut same = true;
                let now = now.into_iter().enumerate().map(|(k, t)| {
                    same &= t.is_empty();
                    match last.get(k) {
                        Some(l) if same && k + 1 < depth => l.clone(),
                        _ => t,
                    }
                });
                p.levels.push(now.collect());
            }
            p.xs.push(v.as_number());
            p.cats.push(shown(&v, fmt.as_deref(), book));
            if v.as_number().is_some() && p.x_format.is_none() {
                p.x_format = fmt;
            }
        });
    }
    if let Some(f) = &s.sizes {
        read(book, ctx, here, f, &mut |v, _| p.sizes.push(v.as_number()));
    }
    read(book, ctx, here, &s.vals, &mut |v, fmt| {
        if let Value::Text(t) = &v
            && !t.is_empty()
        {
            p.words.push((p.vals.len(), t.to_string()));
        }
        let v = v.as_number().filter(|x| x.is_finite());
        if v.is_some() && p.format.is_none() {
            p.format = fmt;
        }
        p.vals.push(v);
    });
    p
}

/// 選択範囲からグラフを作る。左の列が文字列なら項目名、上の行が文字列なら系列名にする。値の列（行が
/// 列より多くなければ行）ごとに 1 つの系列。
pub fn from_selection(
    book: &Workbook,
    ctx: &Context,
    sheet: usize,
    area: Area,
    kind: ChartKind,
) -> Result<Chart, String> {
    let s = &book.sheets[sheet];
    let (rows, cols) = s.source_extent();
    if rows == 0 || cols == 0 || area.r0 >= rows || area.c0 >= cols {
        return Err("グラフにする値がありません。値のある範囲を選んでください".into());
    }
    let (r0, c0) = (area.r0, area.c0);
    let (r1, c1) = (area.r1.min(rows - 1), area.c1.min(cols - 1));
    let get = |r: u64, c: u32| s.get_source(ctx, r, c).unwrap_or_default();
    let is_label = |v: &Value| matches!(v, Value::Text(_));
    // 見出し: 左上を除く上の行がどれも数値でなく、その下に数値がある
    let many_rows = r1 > r0;
    let many_cols = c1 > c0;
    let span = |c: u32| (r0 + 1..=r1.min(r0 + 100)).any(|r| get(r, c).as_number().is_some());
    let head = many_rows
        && (c0..=c1).any(|c| is_label(&get(r0, c)))
        && (c0 + u32::from(many_cols)..=c1).all(|c| get(r0, c).as_number().is_none());
    let first = r0 + u64::from(head);
    let label_col = many_cols
        && (first..=r1.min(first + 100)).all(|r| get(r, c0).as_number().is_none())
        && (c0 + 1..=c1)
            .any(|c| (first..=r1.min(first + 100)).any(|r| get(r, c).as_number().is_some()));
    // 日付の列も項目名にする
    let date_col = many_cols
        && !label_col
        && !kind.is_xy()
        && s.format_source(first, c0)
            .is_some_and(|f| yy_numfmt::format::parsed(&f).is_date());
    let labels = label_col || date_col;
    let name = s.name.clone();
    let make = |r0: u64, c0: u32, r1: u64, c1: u32| {
        Formula::reference(
            &name,
            Area {
                r0,
                c0,
                r1,
                c1,
                abs: [true; 4],
                kind: if r0 == r1 && c0 == c1 {
                    yy_formula::AreaKind::Cell
                } else {
                    yy_formula::AreaKind::Range
                },
            },
        )
    };
    let mut series = Vec::new();
    let body_cols = u64::from(c1 - c0 + 1) - u64::from(labels);
    let body_rows = r1 - first + 1;
    let tree = matches!(kind, ChartKind::Treemap | ChartKind::Sunburst);
    let by_col = body_rows >= body_cols || kind.is_xy() || tree;
    let title_of = |c: u32| {
        if head && !get(r0, c).is_empty() {
            SeriesName::Ref(make(r0, c, r0, c))
        } else {
            SeriesName::None
        }
    };
    if tree {
        // 左に続く文字の列は、どれも階層にする
        let Some(c) = (c0..=c1).find(|c| span(*c) || get(first, *c).as_number().is_some()) else {
            return Err("選択範囲に数値がありません。数値の入った範囲を選んでください".into());
        };
        let cats = (c > c0).then(|| make(first, c0, r1, c - 1));
        series.push(Series::new(title_of(c), cats, make(first, c, r1, c)));
    } else if kind == ChartKind::Bubble {
        // 横・縦・大きさの順。2 列なら縦・大きさ
        let xs = (c1 - c0 >= 2).then(|| make(first, c0, r1, c0));
        let mut c = c0 + u32::from(xs.is_some());
        while c <= c1 && series.len() < MAX_SERIES {
            let mut s = Series::new(title_of(c), xs.clone(), make(first, c, r1, c));
            s.sizes = (c < c1).then(|| make(first, c + 1, r1, c + 1));
            series.push(s);
            c += 2;
        }
    } else if by_col {
        // 散布図: 最初の列が x
        let x_col = labels || (kind == ChartKind::Scatter && many_cols);
        let cats = x_col.then(|| make(first, c0, r1, c0));
        for c in c0 + u32::from(x_col)..=c1 {
            if series.len() >= MAX_SERIES {
                break;
            }
            if !span(c) && get(first, c).as_number().is_none() {
                continue;
            }
            series.push(Series::new(
                title_of(c),
                cats.clone(),
                make(first, c, r1, c),
            ));
        }
    } else {
        let left = c0 + u32::from(labels);
        let cats = head.then(|| make(r0, left, r0, c1));
        for r in first..=r1 {
            if series.len() >= MAX_SERIES {
                break;
            }
            if (left..=c1).all(|c| get(r, c).as_number().is_none()) {
                continue;
            }
            let n = if labels {
                SeriesName::Ref(make(r, c0, r, c0))
            } else {
                SeriesName::None
            };
            series.push(Series::new(n, cats.clone(), make(r, left, r, c1)));
        }
    }
    if series.is_empty() {
        return Err("選択範囲に数値がありません。数値の入った範囲を選んでください".into());
    }
    // 1 つの系列だけを表すもの
    if kind.is_ex() && kind != ChartKind::Box {
        series.truncate(1);
    }
    if matches!(kind, ChartKind::Waterfall | ChartKind::Funnel) {
        // Excel の既定と同じく、値を出す
        let l = Labels {
            value: true,
            ..Labels::default()
        };
        series.iter_mut().for_each(|s| s.labels = Some(l));
    }
    if tree {
        let l = Labels {
            category: true,
            ..Labels::default()
        };
        series.iter_mut().for_each(|s| s.labels = Some(l));
    }
    if kind == ChartKind::Histogram {
        series.iter_mut().for_each(|s| s.cats = None);
    }
    if kind == ChartKind::Surface && series.len() < 2 {
        return Err("等高線には、2 つ以上の列（系列）が要ります".into());
    }
    if kind == ChartKind::Scatter {
        for s in &mut series {
            s.markers = true;
        }
    }
    if kind == ChartKind::Map && series[0].cats.is_none() {
        return Err("地図には、国や都道府県・州の名前の列と、その右に数値の列が要ります".into());
    }
    let keyed = matches!(kind, ChartKind::Waterfall | ChartKind::Map);
    let legend = if series.len() > 1 || kind.is_round() || keyed {
        Legend::Right
    } else {
        Legend::None
    };
    // 系列が 1 つなら、その名前を題名にする
    let auto_title = matches!((&series[..], &series[0].name), ([_], SeriesName::Ref(_)));
    let row = area.r0;
    let col = c1 + 1;
    let n = s.charts.len() + 1;
    let mut chart = Chart {
        name: format!("グラフ {n}").into(),
        kind,
        auto_title,
        legend,
        series,
        from: Corner {
            row,
            col,
            y: 0.0,
            x: 0.3,
        },
        to: Corner {
            row: row + 15,
            col: col + 7,
            y: 0.0,
            x: 0.3,
        },
        bars: Bars::of(kind, Stacking::None),
        z: s.top_z(),
        ..Chart::default()
    };
    if kind == ChartKind::Stock {
        let volume = is_volume(book, ctx, sheet, &chart.series);
        chart.to_stock(volume)?;
    }
    Ok(chart)
}

/// 1 つ目の系列が出来高か（ほかの値よりずっと大きい）。
pub fn is_volume(book: &Workbook, ctx: &Context, sheet: usize, series: &[Series]) -> bool {
    if series.len() == 5 {
        return true;
    }
    let top = |s: &Series| {
        let v = points(book, ctx, sheet, s).vals;
        v.into_iter().flatten().fold(0.0f64, f64::max)
    };
    series.len() == 4 && top(&series[0]) > top(&series[1]) * 3.0
}

/// 目盛りの範囲と間隔（1・2・5 の倍数）。
pub fn nice_scale(min: f64, max: f64, ticks: usize) -> (f64, f64, f64) {
    let (mut lo, mut hi) = (min, max);
    if !lo.is_finite() || !hi.is_finite() || lo > hi {
        (lo, hi) = (0.0, 1.0);
    }
    if lo == hi {
        if lo == 0.0 {
            hi = 1.0;
        } else if lo > 0.0 {
            lo = 0.0;
        } else {
            hi = 0.0;
        }
    }
    let raw = (hi / 2.0 - lo / 2.0) * 2.0 / ticks.max(1) as f64;
    if !raw.is_finite() || raw <= 0.0 {
        return (lo, hi, hi - lo);
    }
    let mag = 10f64.powf(raw.log10().floor());
    if mag == 0.0 {
        return (lo, hi, raw);
    }
    let step = [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|k| k * mag)
        .find(|s| *s >= raw * 0.999_999)
        .unwrap_or(10.0 * mag);
    let round = |x: f64| if x == 0.0 { 0.0 } else { x };
    (
        round((lo / step).floor() * step),
        round((hi / step - 1e-9).ceil() * step),
        step,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::Document;

    fn doc() -> Document {
        let ctx = Context::for_tests();
        let mut d = Document::with_book(ctx, Workbook::default());
        d.edit(|b, ctx| {
            let s = &mut b.sheets[0];
            for (r, row) in [
                ("月", "売上", "費用"),
                ("4月", "10", "5"),
                ("5月", "20", "8"),
                ("6月", "15", "9"),
            ]
            .iter()
            .enumerate()
            {
                for (c, v) in [row.0, row.1, row.2].iter().enumerate() {
                    let v = v
                        .parse::<f64>()
                        .map_or_else(|_| Value::text(v), Value::Number);
                    s.set(ctx, r as u64, c as u32, v)?;
                }
            }
            Ok(())
        })
        .unwrap();
        d
    }

    fn area(r0: u64, c0: u32, r1: u64, c1: u32) -> Area {
        Area {
            r1,
            c1,
            ..Area::cell(r0, c0)
        }
    }

    #[test]
    fn builds_series_from_a_selection() {
        let d = doc();
        let c = from_selection(&d.book, &d.ctx, 0, area(0, 0, 3, 2), ChartKind::Column).unwrap();
        assert_eq!(c.series.len(), 2);
        let refs: Vec<&str> = c.refs().map(|f| &*f.text).collect();
        assert_eq!(
            refs,
            [
                "=Sheet1!$B$1",
                "=Sheet1!$A$2:$A$4",
                "=Sheet1!$B$2:$B$4",
                "=Sheet1!$C$1",
                "=Sheet1!$A$2:$A$4",
                "=Sheet1!$C$2:$C$4"
            ]
        );
        let p = points(&d.book, &d.ctx, 0, &c.series[0]);
        assert_eq!(p.name, "売上");
        assert_eq!(p.cats, ["4月", "5月", "6月"]);
        assert_eq!(p.vals, [Some(10.0), Some(20.0), Some(15.0)]);
        // 数値だけの 1 列
        let c = from_selection(&d.book, &d.ctx, 0, area(1, 1, 3, 1), ChartKind::Line).unwrap();
        assert_eq!(c.series.len(), 1);
        assert!(c.series[0].cats.is_none());
        assert_eq!(c.legend, Legend::None);
        // 横長の範囲は行ごと
        let c = from_selection(&d.book, &d.ctx, 0, area(0, 0, 1, 2), ChartKind::Column).unwrap();
        assert_eq!(c.series.len(), 1);
        assert_eq!(&*c.series[0].vals.text, "=Sheet1!$B$2:$C$2");
        assert!(c.auto_title);
        assert!(from_selection(&d.book, &d.ctx, 0, area(0, 0, 0, 0), ChartKind::Pie).is_err());
        assert!(from_selection(&d.book, &d.ctx, 0, area(50, 0, 60, 3), ChartKind::Pie).is_err());
    }

    #[test]
    fn follows_row_and_column_edits() {
        let mut d = doc();
        let c = from_selection(&d.book, &d.ctx, 0, area(0, 0, 3, 1), ChartKind::Column).unwrap();
        d.edit(|b, _| {
            b.sheets[0].charts = Arc::new(vec![c]);
            Ok(())
        })
        .unwrap();
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::InsertRows(1, 2)))
            .unwrap();
        let c = &d.book.sheets[0].charts[0];
        assert_eq!(&*c.series[0].vals.text, "=Sheet1!$B$4:$B$6");
        assert_eq!((c.from.row, c.to.row), (0, 17));
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::DeleteCols(0, 1)))
            .unwrap();
        let c = &d.book.sheets[0].charts[0];
        assert_eq!(&*c.series[0].vals.text, "=Sheet1!$A$4:$A$6");
        assert_eq!(c.from.col, 1);
        // 項目名の列は消えた
        assert_eq!(&*c.series[0].cats.as_ref().unwrap().text, "=#REF!");
        assert!(points(&d.book, &d.ctx, 0, &c.series[0]).cats.is_empty());
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::DeleteCols(0, 20)))
            .unwrap();
        assert!(d.book.sheets[0].charts.is_empty());
        assert!(d.undo());
        assert_eq!(d.book.sheets[0].charts.len(), 1);
    }

    #[test]
    fn scales_are_round() {
        assert_eq!(nice_scale(0.0, 97.0, 5), (0.0, 100.0, 20.0));
        assert_eq!(nice_scale(-3.0, 7.0, 5), (-4.0, 8.0, 2.0));
        assert_eq!(nice_scale(5.0, 5.0, 5), (0.0, 5.0, 1.0));
        assert_eq!(nice_scale(0.0, 0.0, 5), (0.0, 1.0, 0.2));
        for (a, b) in [
            (f64::NAN, 1.0),
            (f64::MIN, f64::MAX),
            (0.0, f64::MIN_POSITIVE),
            (1e308, 1.7e308),
        ] {
            let (_, _, s) = nice_scale(a, b, 5);
            assert!(!s.is_nan());
        }
    }
}

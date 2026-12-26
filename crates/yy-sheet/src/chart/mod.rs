//! グラフ（シートの上に置く図）。
//!
//! 棒（縦・横）・折れ線・面・円・ドーナツ・散布図を描く。値は持たず、セルの範囲への参照（式と同じ形）
//! だけを持つので、セルを変えればグラフも変わる。`.xlsx` から読んだグラフは元の XML も持ち、書き戻す
//! ときは参照だけを置き換えて使う（書体・目盛りなど、描かない設定も残る）。yysheet で種類・題名を変えた
//! グラフは作り直す。

pub mod layout;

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
}

impl ChartKind {
    /// yysheet で作れる種類（メニューの順）。
    pub const ALL: [ChartKind; 7] = [
        ChartKind::Column,
        ChartKind::Bar,
        ChartKind::Line,
        ChartKind::Area,
        ChartKind::Pie,
        ChartKind::Doughnut,
        ChartKind::Scatter,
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
        }
    }

    /// 円・ドーナツ（軸がない）か。
    pub fn is_round(self) -> bool {
        matches!(self, ChartKind::Pie | ChartKind::Doughnut)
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
    /// 重なりの順（大きいほど手前）
    pub z: u32,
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
            name.into_iter().chain(&s.cats).chain([&s.vals])
        })
    }

    fn refs_mut(&mut self) -> impl Iterator<Item = &mut Formula> {
        self.series.iter_mut().flat_map(|s| {
            let name = match &mut s.name {
                SeriesName::Ref(f) => Some(f),
                _ => None,
            };
            name.into_iter().chain(&mut s.cats).chain([&mut s.vals])
        })
    }

    /// 行・列の挿入と削除に参照を合わせる（`hits` はその参照が編集したシートを指すか）。
    pub(crate) fn adjust(&mut self, edit: Edit, hits: &dyn Fn(Option<&str>) -> bool) {
        for f in self.refs_mut() {
            f.adjust(edit, hits);
        }
        if let Some(r) = &mut self.raw {
            r.refs.iter_mut().for_each(|f| f.adjust(edit, hits));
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
}

/// 参照の値（シートの番号・式のあるシート `here`）。1 つのセル・範囲・定義された名前。
fn read(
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
fn shown(v: &Value, fmt: Option<&str>, book: &Workbook) -> String {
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
        read(book, ctx, here, c, &mut |v, fmt| {
            p.xs.push(v.as_number());
            p.cats.push(shown(&v, fmt.as_deref(), book));
            if v.as_number().is_some() && p.x_format.is_none() {
                p.x_format = fmt;
            }
        });
    }
    read(book, ctx, here, &s.vals, &mut |v, fmt| {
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
        && (kind != ChartKind::Scatter)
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
    let by_col = body_rows >= body_cols || kind == ChartKind::Scatter;
    if by_col {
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
            let n = if head && !get(r0, c).is_empty() {
                SeriesName::Ref(make(r0, c, r0, c))
            } else {
                SeriesName::None
            };
            series.push(Series::new(n, cats.clone(), make(first, c, r1, c)));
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
    if kind == ChartKind::Scatter {
        for s in &mut series {
            s.markers = true;
        }
    }
    let legend = if series.len() > 1 || kind.is_round() {
        Legend::Right
    } else {
        Legend::None
    };
    // 系列が 1 つなら、その名前を題名にする
    let auto_title = matches!((&series[..], &series[0].name), ([_], SeriesName::Ref(_)));
    let row = area.r0;
    let col = c1 + 1;
    let n = s.charts.len() + 1;
    Ok(Chart {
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
    })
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

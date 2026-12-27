//! 独自形式のファイル（`.yys`。15 章 5）。
//!
//! ```text
//! ヘッダー（16 バイト: "YYSHEET\0"・形式の版・0）
//! チャンク …（8 バイト境界に揃える）
//! 目次（postcard。シート・列・区間・差分・自由なセル・列幅・チャンクの位置と統計）
//! 末尾（32 バイト: 目次の位置・長さ・チェックサム・"YYSEND01"）
//! ```
//!
//! 開くときは末尾と目次だけを読む。保存は、開いたファイルなら変わったチャンクと新しい目次・末尾を
//! 書き足すだけ（使われなくなった部分が 30% を超えたら、新しいファイルに書き直して置き換える）。
//! 書き足しの途中で落ちても、前の末尾が残っているので前に保存した状態で開ける。

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use yy_numfmt::DateSystem;

use crate::Context;
use crate::chart::{Chart, ChartKind, Corner, Legend, RawChart, Series, SeriesName, Stacking};
use crate::chunk::{Chunk, Stats};
use crate::column::{Column, Piece};
use crate::formula::{Formula, Name};
use crate::links::{Link, LinkSheet};
use crate::query::{ColFilter, SortKey};
use crate::sheet::{Document, Sheet, Table, Workbook};
use crate::store::{Region, Store};
use crate::style::{Layer, Styles};
use crate::tables::{ColumnInfo, TableDef};
use crate::value::Value;
use crate::yysmore::{Ext14, Ext15, ext14, ext15, put14, put15, uses_parts};

pub const MAGIC: &[u8; 8] = b"YYSHEET\0";
pub const END_MAGIC: &[u8; 8] = b"YYSEND01";
/// 形式の版
pub const VERSION: u32 = 1;
const TRAILER: u64 = 32;
/// 使われなくなった部分がこの割合を超えたら書き直す
const GARBAGE_RATIO: f64 = 0.3;

#[derive(Serialize, Deserialize)]
struct Dir {
    version: u32,
    date1904: bool,
    chunks: Vec<ChunkDir>,
    sheets: Vec<SheetDir>,
    /// 前の目次の位置（0 ならない）
    prev: u64,
}

/// 目次のあとに続ける追加の情報（ないファイルは既定）。版を重ねるごとに記録を後ろに足していき、
/// 古いファイル（記録が少ない）も読めるようにする。
#[derive(Serialize, Deserialize, Default)]
struct Ext {
    /// （シートの番号, 絞り込みの段階, 並べ替えのキー）
    views: Vec<(u32, Vec<ColFilter>, Vec<SortKey>)>,
}

/// 2 つ目の追加の記録: 書式。
#[derive(Serialize, Deserialize, Default)]
struct Ext2 {
    /// （シートの番号, 書式の層）
    styles: Vec<(u32, Vec<Layer>)>,
}

/// シートの式（シートの番号, （行, 列, 式の文字列））。
type SheetFormulas = (u32, Vec<(u64, u32, String)>);

/// 共有式（列, 始めの行, 終わりの行, 1 行目の式）。
type SharedDir = (u32, u64, u64, String);

/// 4 つ目の追加の記録: 共有式（シートの番号ごと）。
#[derive(Serialize, Deserialize, Default)]
struct Ext4 {
    shared: Vec<(u32, Vec<SharedDir>)>,
}

/// 5 つ目の追加の記録: 固定長ファイルの設定（シートの番号ごと）。
#[derive(Serialize, Deserialize, Default)]
struct Ext5 {
    fixed: Vec<(u32, FixedDir)>,
}

#[derive(Serialize, Deserialize)]
struct FixedDir {
    copybook: String,
    charset: String,
    little_endian: bool,
    separator: String,
    /// 列ごとの項目の番号
    fields: Vec<Option<u32>>,
}

/// 6 つ目の追加の記録: マルチレイアウト（シートの番号, （名前, コピーブック）の並び）。文字コード・
/// 区切り・列の項目は 5 つ目の記録に書く。
#[derive(Serialize, Deserialize, Default)]
struct Ext6 {
    multi: Vec<(u32, Vec<(String, String)>)>,
}

/// 8 つ目の追加の記録: 行の高さ（シートの番号, （行, 既定の何倍か））。
#[derive(Serialize, Deserialize, Default)]
struct Ext8 {
    heights: Vec<(u32, Vec<(u64, f32)>)>,
}

/// シートから開く図とページ（16 つ目の拡張）。
#[derive(Serialize, Deserialize, Default)]
struct Ext16 {
    drawings: Vec<(u32, crate::draw_link::Drawing)>,
}

/// 7 つ目の追加の記録: マルチレイアウトの 1 行のデータ長（シートの番号, バイト数）。
#[derive(Serialize, Deserialize, Default)]
struct Ext7 {
    data_len: Vec<(u32, u64)>,
}

/// 3 つ目の追加の記録: 数式（結果は開いたときに計算し直す）。
#[derive(Serialize, Deserialize, Default)]
struct Ext3 {
    formulas: Vec<SheetFormulas>,
}

/// 9 つ目の追加の記録: 定義された名前・計算できない式の値・グラフ。
#[derive(Serialize, Deserialize, Default)]
struct Ext9 {
    names: Vec<NameDir>,
    /// （シートの番号, 行, 列, 保存されていた値）
    kept: Vec<(u32, u64, u32, crate::formula::Kept)>,
    /// （シートの番号, グラフ）
    charts: Vec<(u32, ChartDir)>,
}

#[derive(Serialize, Deserialize)]
struct NameDir {
    /// このシートだけの名前なら、シートの番号
    sheet: Option<u32>,
    name: String,
    text: String,
    hidden: bool,
}

/// 式と、計算できない式の値。
pub(crate) type RefDir = (String, Option<crate::formula::Kept>);

#[derive(Serialize, Deserialize)]
pub(crate) struct ChartDir {
    name: String,
    kind: ChartKind,
    stacking: Stacking,
    title: String,
    auto_title: bool,
    x_title: String,
    y_title: String,
    legend: Legend,
    from: Corner,
    to: Corner,
    /// 元の XML と、その中の参照
    raw: Option<(String, Vec<String>)>,
    series: Vec<SeriesDir>,
}

#[derive(Serialize, Deserialize)]
struct SeriesDir {
    text: Option<String>,
    name: Option<RefDir>,
    cats: Option<RefDir>,
    vals: RefDir,
    kind: Option<ChartKind>,
    secondary: bool,
    color: Option<u32>,
    markers: bool,
    lines: bool,
}

pub(crate) fn ref_dir(f: &Formula) -> RefDir {
    (f.text.to_string(), f.kept.as_deref().cloned())
}

pub(crate) fn dir_ref(d: RefDir) -> Formula {
    let mut f = Formula::parse_kept(&d.0);
    f.kept = d.1.map(Arc::new);
    f
}

/// 9 つ目・12 個目の記録に置くグラフ。
fn old_charts(s: &Sheet) -> impl Iterator<Item = &Chart> {
    s.charts.iter().filter(|c| !crate::yysmore::new_chart(c))
}

impl ChartMore {
    pub(crate) fn of(c: &Chart) -> ChartMore {
        ChartMore {
            place: c.place,
            bars: c.bars,
            ranges: c.ranges,
            z: c.z,
        }
    }

    pub(crate) fn put(self, c: &mut Chart) {
        (c.place, c.bars, c.ranges, c.z) = (self.place, self.bars, self.ranges, self.z);
    }
}

impl ChartDir {
    pub(crate) fn of(c: &Chart) -> ChartDir {
        ChartDir {
            name: c.name.to_string(),
            kind: c.kind,
            stacking: c.stacking,
            title: c.title.to_string(),
            auto_title: c.auto_title,
            x_title: c.x_title.to_string(),
            y_title: c.y_title.to_string(),
            legend: c.legend,
            from: c.from,
            to: c.to,
            raw: c.raw.as_ref().map(|r| {
                let refs = r.refs.iter().map(|f| f.text.to_string()).collect();
                (r.xml.to_string(), refs)
            }),
            series: c
                .series
                .iter()
                .map(|s| SeriesDir {
                    text: match &s.name {
                        SeriesName::Text(t) => Some(t.to_string()),
                        _ => None,
                    },
                    name: match &s.name {
                        SeriesName::Ref(f) => Some(ref_dir(f)),
                        _ => None,
                    },
                    cats: s.cats.as_ref().map(ref_dir),
                    vals: ref_dir(&s.vals),
                    kind: s.kind,
                    secondary: s.secondary,
                    color: s.color,
                    markers: s.markers,
                    lines: s.lines,
                })
                .collect(),
        }
    }

    pub(crate) fn chart(self) -> Chart {
        Chart {
            name: self.name.into(),
            kind: self.kind,
            stacking: self.stacking,
            title: self.title.into(),
            auto_title: self.auto_title,
            x_title: self.x_title.into(),
            y_title: self.y_title.into(),
            legend: self.legend,
            from: self.from,
            to: self.to,
            raw: self.raw.map(|(xml, refs)| RawChart {
                xml: xml.into(),
                refs: refs.iter().map(|t| Formula::parse_kept(t)).collect(),
            }),
            series: self
                .series
                .into_iter()
                .map(|s| Series {
                    name: match (s.name, s.text) {
                        (Some(f), _) => SeriesName::Ref(dir_ref(f)),
                        (None, Some(t)) => SeriesName::Text(t.into()),
                        _ => SeriesName::None,
                    },
                    cats: s.cats.map(dir_ref),
                    vals: dir_ref(s.vals),
                    kind: s.kind,
                    secondary: s.secondary,
                    color: s.color,
                    markers: s.markers,
                    lines: s.lines,
                    sizes: None,
                    labels: None,
                    label_code: None,
                    trends: Vec::new(),
                })
                .collect(),
            ..Chart::default()
        }
    }
}

/// 10 個目の追加の記録: テーブルと、ほかのブックへのリンク（保存されていた値）。
#[derive(Serialize, Deserialize, Default)]
struct Ext10 {
    /// （シートの番号, テーブル）
    tables: Vec<(u32, TableDir)>,
    links: Vec<LinkDir>,
}

/// セルの行・列・ふりがなの番号。
type RubyCell = (u64, u32, u32);

/// 11 個目の追加の記録: ふりがな。
#[derive(Serialize, Deserialize, Default)]
struct Ext11 {
    rubies: Vec<crate::ruby::Ruby>,
    /// シートの番号と、セル
    cells: Vec<(u32, Vec<RubyCell>)>,
}

/// 12 個目の追加の記録: 既定の寸法と、図の置き方。
#[derive(Serialize, Deserialize, Default)]
struct Ext12 {
    fonts: Vec<crate::geom::BaseFont>,
    /// （シートの番号, フォントの番号, 既定の寸法）
    bases: Vec<(u32, u32, crate::geom::Base)>,
    /// 9 つ目の記録のグラフと同じ順
    charts: Vec<ChartMore>,
    /// 画像（拡張子と中身）
    media: Vec<(String, Vec<u8>)>,
    /// （シートの番号, 図形）
    shapes: Vec<(u32, ShapeDir)>,
}

#[derive(Serialize, Deserialize)]
struct ShapeDir {
    name: String,
    from: Corner,
    to: Corner,
    place: crate::geom::Placement,
    z: u32,
    xml: String,
    client: String,
    text_links: Vec<String>,
    links: Vec<(String, TargetDir)>,
}

#[derive(Serialize, Deserialize)]
enum TargetDir {
    Media(u32),
    Url(String, bool),
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ChartMore {
    place: crate::geom::Placement,
    bars: crate::chart::Bars,
    ranges: [crate::chart::AxisRange; 3],
    z: u32,
}

fn ext12(book: &Workbook) -> Ext12 {
    use crate::shape::Target;
    let sheets = || book.sheets.iter().enumerate();
    let mut fonts: Vec<crate::geom::BaseFont> = Vec::new();
    let mut bases = Vec::new();
    for (i, s) in sheets() {
        let Some(b) = &s.base else { continue };
        let k = fonts.iter().position(|f| *f == *b.font).unwrap_or_else(|| {
            fonts.push((*b.font).clone());
            fonts.len() - 1
        });
        bases.push((i as u32, k as u32, (**b).clone()));
    }
    let mut media = Vec::new();
    let mut index: HashMap<*const crate::shape::Media, u32> = HashMap::new();
    let mut shapes = Vec::new();
    for (i, s) in sheets() {
        for c in s.shapes.iter().filter(|c| !uses_parts(c)) {
            let links = c.links.iter().map(|l| {
                let to = match &l.to {
                    Target::Media(m) => {
                        TargetDir::Media(*index.entry(Arc::as_ptr(m)).or_insert_with(|| {
                            media.push((m.ext.clone(), m.bytes.clone()));
                            media.len() as u32 - 1
                        }))
                    }
                    Target::Url { target, external } => TargetDir::Url(target.clone(), *external),
                    // 上で除いている
                    Target::Part(_) => TargetDir::Url(String::new(), true),
                };
                (l.kind.clone(), to)
            });
            let links = links.collect();
            let dir = ShapeDir {
                name: c.name.to_string(),
                from: c.from,
                to: c.to,
                place: c.place,
                z: c.z,
                xml: c.xml.to_string(),
                client: c.client.clone(),
                text_links: c.text_links.iter().map(|f| f.text.to_string()).collect(),
                links,
            };
            shapes.push((i as u32, dir));
        }
    }
    Ext12 {
        fonts,
        bases,
        media,
        shapes,
        charts: sheets()
            .flat_map(|(_, s)| s.charts.iter())
            .filter(|c| !crate::yysmore::new_chart(c))
            .map(ChartMore::of)
            .collect(),
    }
}

/// 13 個目の追加の記録: 書式の残り・結合・非表示・文字ごとの書式・条件付き書式・テーブルの見た目。
#[derive(Serialize, Deserialize, Default)]
struct Ext13 {
    /// （シートの番号, 層の番号, 残りの項目, 横の配置, 罫線）。横の配置と罫線は、前の版で読めない種類が
    /// あるときだけ
    layers: Vec<(u32, u32, LayerMore)>,
    sheets: Vec<(u32, SheetMore)>,
    /// ブックに書かれていたテーブルの見た目（`styles.xml` の形）
    looks: String,
}

#[derive(Serialize, Deserialize)]
struct LayerMore {
    more: crate::style::More,
    align: Option<crate::style::HAlign>,
    border: Option<[Option<crate::style::Line>; 4]>,
}

#[derive(Serialize, Deserialize, Default)]
struct SheetMore {
    merges: Vec<crate::style::Rect>,
    hidden_rows: crate::ranges::Ranges,
    filtered_rows: crate::ranges::Ranges,
    hidden_cols: crate::ranges::Ranges,
    rich: Vec<(u64, u32, crate::rich::RichDir)>,
    no_grid: bool,
    tab: Option<u32>,
    /// 条件付き書式（`.xlsx` と同じ形の XML）
    conds: String,
}

/// 前の版でも読める形にした層と、失われる分。
fn plain_layer(l: &crate::style::Layer) -> (crate::style::Layer, Option<LayerMore>) {
    use crate::style::{HAlign, LineStyle};
    let mut out = l.clone();
    let mut more = LayerMore {
        more: l.style.more.clone(),
        align: None,
        border: None,
    };
    if let Some(a) = l.style.align
        && !matches!(
            a,
            HAlign::General | HAlign::Left | HAlign::Center | HAlign::Right
        )
    {
        more.align = Some(a);
        out.style.align = Some(match a {
            HAlign::Fill | HAlign::Justify => HAlign::Left,
            _ => HAlign::Center,
        });
    }
    for x in out.style.border.iter_mut().flatten() {
        let old = match x.style {
            LineStyle::Hair => LineStyle::Dotted,
            LineStyle::DashDot | LineStyle::DashDotDot => LineStyle::Dashed,
            LineStyle::MediumDashed
            | LineStyle::MediumDashDot
            | LineStyle::MediumDashDotDot
            | LineStyle::SlantDashDot => LineStyle::Medium,
            _ => continue,
        };
        x.style = old;
        more.border = Some(l.style.border);
    }
    let empty = more.more.is_empty() && more.align.is_none() && more.border.is_none();
    (out, (!empty).then_some(more))
}

fn ext13(book: &Workbook) -> Ext13 {
    let mut out = Ext13::default();
    for (i, s) in book.sheets.iter().enumerate() {
        for (k, l) in s.styles.layers().iter().enumerate() {
            if let Some(m) = plain_layer(l).1 {
                out.layers.push((i as u32, k as u32, m));
            }
        }
        let more = SheetMore {
            merges: s.merges.to_vec(),
            hidden_rows: s.hidden_rows.clone(),
            filtered_rows: s.filtered_rows.clone(),
            hidden_cols: s.hidden_cols.clone(),
            rich: s.rich.iter().map(|(&(r, c), x)| (r, c, x.dir())).collect(),
            no_grid: s.no_grid,
            tab: s.tab,
            conds: if s.conds.is_empty() {
                String::new()
            } else {
                crate::xlsx::cond::to_text(&s.conds)
            },
        };
        let empty = more.merges.is_empty()
            && more.hidden_rows.is_empty()
            && more.filtered_rows.is_empty()
            && more.hidden_cols.is_empty()
            && more.rich.is_empty()
            && !more.no_grid
            && more.tab.is_none()
            && more.conds.is_empty();
        if !empty {
            out.sheets.push((i as u32, more));
        }
    }
    if !book.table_looks.is_empty() {
        out.looks = crate::xlsx::styles::looks_text(&book.table_looks);
    }
    out
}

/// 13 個目の記録をブックに入れる（壊れた値は使わない）。
fn put13(book: &mut Workbook, ext: Ext13) {
    for (i, k, m) in ext.layers {
        let Some(s) = book.sheets.get_mut(i as usize) else {
            continue;
        };
        if let Some(l) = s.styles.layer_mut(k as usize) {
            l.style.more = m.more;
            if m.align.is_some() {
                l.style.align = m.align;
            }
            if let Some(b) = m.border {
                l.style.border = b;
            }
        }
    }
    for (i, m) in ext.sheets {
        let Some(s) = book.sheets.get_mut(i as usize) else {
            continue;
        };
        s.merges = Arc::new(
            m.merges
                .into_iter()
                .filter(|r| r.top <= r.bottom && r.left <= r.right)
                .collect(),
        );
        s.hidden_rows = m.hidden_rows;
        s.filtered_rows = m.filtered_rows;
        s.hidden_cols = m.hidden_cols;
        s.rich = Arc::new(
            m.rich
                .into_iter()
                .map(|(r, c, x)| ((r, c), Arc::new(x.rich())))
                .collect(),
        );
        s.no_grid = m.no_grid;
        s.tab = m.tab;
        if !m.conds.is_empty() {
            s.conds = Arc::new(crate::xlsx::cond::from_text(&m.conds).unwrap_or_default());
        }
    }
    if !ext.looks.is_empty() {
        book.table_looks = Arc::new(crate::xlsx::styles::looks_from(&ext.looks));
    }
}

fn ext11(book: &Workbook) -> Ext11 {
    let mut out = Ext11::default();
    let mut index: HashMap<&crate::ruby::Ruby, u32> = HashMap::new();
    for (i, s) in book.sheets.iter().enumerate() {
        if s.rubies.is_empty() {
            continue;
        }
        let cells = s.rubies.iter().map(|(&(r, c), ruby)| {
            let n = *index.entry(ruby).or_insert_with(|| {
                out.rubies.push((**ruby).clone());
                out.rubies.len() as u32 - 1
            });
            (r, c, n)
        });
        out.cells.push((i as u32, cells.collect()));
    }
    out
}

#[derive(Serialize, Deserialize)]
struct TableDir {
    name: String,
    /// 始めの行・列、終わりの行
    at: (u64, u32, u64),
    header: bool,
    totals: bool,
    filter: bool,
    style: crate::tables::TableStyle,
    /// 列の名前・集計の種類・列の式
    columns: Vec<(String, Option<String>, Option<String>)>,
}

impl TableDir {
    fn def(self) -> Option<TableDef> {
        if self.columns.is_empty() || self.at.2 < self.at.0 {
            return None;
        }
        Some(TableDef {
            table: yy_formula::Table {
                name: self.name.into(),
                r0: self.at.0,
                c0: self.at.1,
                r1: self.at.2,
                header: self.header,
                totals: self.totals,
                columns: self.columns.iter().map(|c| c.0.as_str().into()).collect(),
            },
            info: self
                .columns
                .into_iter()
                .map(|(_, total, formula)| ColumnInfo {
                    id: 0,
                    total: total.map(Arc::from),
                    formula: formula.map(|f| Formula::parse_kept(&f)),
                })
                .collect(),
            style: self.style,
            filter: self.filter,
            tests: Vec::new(),
            sort: Vec::new(),
            id: 0,
            query: None,
        })
    }
}

/// シートの名前・（行, 列, 値）。
type LinkSheetDir = (String, Vec<(u64, u32, Value)>);

#[derive(Serialize, Deserialize)]
struct LinkDir {
    name: String,
    target: String,
    sheets: Vec<LinkSheetDir>,
    /// 名前・式
    names: Vec<(String, String)>,
}

impl LinkDir {
    fn link(self) -> Link {
        Link {
            name: self.name.into(),
            target: self.target.into(),
            raw: None,
            sheets: self
                .sheets
                .into_iter()
                .map(|(name, cells)| {
                    let mut s = LinkSheet {
                        name: name.into(),
                        ..LinkSheet::default()
                    };
                    for (r, c, v) in cells {
                        s.put(r, c, v);
                    }
                    s
                })
                .collect(),
            names: self
                .names
                .into_iter()
                .map(|(n, f)| Name {
                    name: n.into(),
                    formula: Formula::parse_kept(&f),
                    hidden: false,
                })
                .collect(),
        }
    }
}

fn ext10(book: &Workbook) -> Ext10 {
    let mut tables = Vec::new();
    for (i, s) in book.sheets.iter().enumerate() {
        for d in s.tables.iter() {
            let t = &d.table;
            tables.push((
                i as u32,
                TableDir {
                    name: t.name.to_string(),
                    at: (t.r0, t.c0, t.r1),
                    header: t.header,
                    totals: t.totals,
                    filter: d.filter,
                    style: d.style.clone(),
                    columns: t
                        .columns
                        .iter()
                        .zip(&d.info)
                        .map(|(n, c)| {
                            (
                                n.to_string(),
                                c.total.as_deref().map(str::to_owned),
                                c.formula.as_ref().map(|f| f.text.to_string()),
                            )
                        })
                        .collect(),
                },
            ));
        }
    }
    let links = book
        .links
        .iter()
        .map(|l| LinkDir {
            name: l.name.to_string(),
            target: l.target.to_string(),
            sheets: l
                .sheets
                .iter()
                .map(|s| {
                    let cells = s.cells.iter().map(|(&(c, r), v)| (r, c, v.clone()));
                    (s.name.to_string(), cells.collect())
                })
                .collect(),
            names: l
                .names
                .iter()
                .map(|n| (n.name.to_string(), n.formula.text.to_string()))
                .collect(),
        })
        .collect();
    Ext10 { tables, links }
}

fn ext9(book: &Workbook) -> Ext9 {
    let mut out = Ext9::default();
    let mut names = |sheet: Option<u32>, list: &[Name]| {
        out.names.extend(list.iter().map(|n| NameDir {
            sheet,
            name: n.name.to_string(),
            text: n.formula.text.to_string(),
            hidden: n.hidden,
        }));
    };
    names(None, &book.names);
    for (i, s) in book.sheets.iter().enumerate() {
        names(Some(i as u32), &s.names);
    }
    for (i, s) in book.sheets.iter().enumerate() {
        for (&(r, c), f) in s.formulas.cells.iter() {
            if let Some(k) = &f.kept {
                out.kept.push((i as u32, r, c, (**k).clone()));
            }
        }
        out.charts
            .extend(old_charts(s).map(|c| (i as u32, ChartDir::of(c))));
    }
    out
}

#[derive(Serialize, Deserialize)]
struct ChunkDir {
    offset: u64,
    len: u64,
    rows: u32,
    stats: Stats,
}

#[derive(Serialize, Deserialize)]
struct SheetDir {
    name: String,
    header: bool,
    rows: u64,
    columns: Vec<ColDir>,
    cells: Vec<(u64, u32, Value)>,
    widths: Vec<(u32, f32)>,
    frozen: (u32, u32),
}

#[derive(Serialize, Deserialize)]
struct ColDir {
    name: String,
    format: Option<String>,
    /// （チャンクの番号, 始まり, 行数）
    pieces: Vec<(u32, u32, u32)>,
    delta: Vec<(u64, Value)>,
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_owned())
}

fn checksum(b: &[u8]) -> u64 {
    // FNV-1a
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &x in b {
        h ^= x as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 進みを知らせる（`false` を返したら中止）。
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64) -> bool;

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "中止しました")
}

/// ブックが使っているチャンク（重なりなし、出てきた順）。
fn live_chunks(book: &Workbook) -> Vec<Arc<Chunk>> {
    let mut seen = HashMap::new();
    let mut out = Vec::new();
    for s in &book.sheets {
        for c in s.table.columns.iter() {
            for p in c.pieces() {
                seen.entry(p.chunk.id).or_insert_with(|| {
                    out.push(p.chunk.clone());
                });
            }
        }
    }
    out
}

/// 保存の方法。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveKind {
    /// 開いたファイルに書き足した
    Appended,
    /// 新しいファイルに書いて置き換えた
    Rewritten,
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// 保存の前の状態（文書の外でバックグラウンドに保存するため）。
#[derive(Clone, Debug)]
pub struct SaveState {
    /// 開いた（保存した）独自形式のファイル
    pub file: Option<Arc<Store>>,
    /// そのファイルの最後の目次の位置
    pub last_dir: u64,
}

/// 保存の結果（[`Document::saved`] で文書に戻す）。
#[derive(Debug)]
pub struct Saved {
    pub kind: SaveKind,
    pub path: PathBuf,
    file: Arc<Store>,
    last_dir: u64,
}

impl Saved {
    /// Update the backing store after the caller moves the completed file within its folder.
    pub fn moved_to(mut self, path: PathBuf) -> Self {
        self.file.set_path(&path);
        self.path = path;
        self
    }
}

impl Document {
    /// 保存に要る状態（ブックは `self.book.clone()` で O(1) に複製できる）。
    pub fn save_state(&self) -> SaveState {
        SaveState {
            file: self.file.clone(),
            last_dir: self.last_dir,
        }
    }

    /// 保存の結果を戻す。
    pub fn saved(&mut self, s: Saved) {
        self.file = Some(s.file);
        self.last_dir = s.last_dir;
        self.path = Some(s.path);
        self.dirty = false;
    }
}

/// 保存する。
pub fn save(doc: &mut Document, path: &Path, progress: Progress<'_>) -> io::Result<SaveKind> {
    let s = save_book(&doc.book, doc.save_state(), path, progress)?;
    let kind = s.kind;
    doc.saved(s);
    Ok(kind)
}

/// ブックを保存する（文書を借りずに。結果は [`Document::saved`] で戻す）。
pub fn save_book(
    book: &Workbook,
    state: SaveState,
    path: &Path,
    progress: Progress<'_>,
) -> io::Result<Saved> {
    let chunks = live_chunks(book);
    let total: u64 = chunks.iter().map(|c| c.loc().len).sum();
    // 書き足せるか
    if let Some(store) = state.file.clone()
        && store.writable()
        && same_path(&store.path(), path)
    {
        let live_in_file: u64 = chunks
            .iter()
            .map(|c| c.loc())
            .filter(|l| l.store.id == store.id)
            .map(|l| l.len)
            .sum();
        let new_bytes = total - live_in_file;
        let after = store.len() + new_bytes;
        let garbage = after.saturating_sub(live_in_file + new_bytes);
        if (garbage as f64) <= after as f64 * GARBAGE_RATIO {
            let last_dir = write_into(book, state.last_dir, &store, &chunks, progress, total)?;
            return Ok(Saved {
                kind: SaveKind::Appended,
                path: path.to_owned(),
                file: store,
                last_dir,
            });
        }
    }
    // 新しいファイルに書いて置き換える
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty());
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "book.yys".into());
    let tmp = dir
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(format!(".{name}.{}.saving", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let store = Store::create(&tmp)?;
    let r = (|| {
        let mut header = Vec::with_capacity(16);
        header.extend_from_slice(MAGIC);
        header.extend_from_slice(&VERSION.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes());
        store.append(&header)?;
        write_into(book, 0, &store, &chunks, progress, total)
    })();
    let last_dir = match r {
        Ok(d) => d,
        Err(e) => {
            store.delete_when_dropped();
            return Err(e);
        }
    };
    // 開いているファイルを置き換えるなら、退避してから
    if let Some(old) = state.file.clone()
        && same_path(&old.path(), path)
        && path.exists()
    {
        let aside = tmp.with_extension(format!("old{}", old.id));
        std::fs::rename(path, &aside)?;
        old.set_path(&aside);
        old.delete_when_dropped();
    }
    std::fs::rename(&tmp, path)?;
    store.set_path(path);
    Ok(Saved {
        kind: SaveKind::Rewritten,
        path: path.to_owned(),
        file: store,
        last_dir,
    })
}

/// チャンク（`store` にないもの）・目次・末尾を `store` に書き足す。書いた目次の位置を返す。
fn write_into(
    book: &Workbook,
    prev: u64,
    store: &Arc<Store>,
    chunks: &[Arc<Chunk>],
    progress: Progress<'_>,
    total: u64,
) -> io::Result<u64> {
    let mut index = HashMap::new();
    let mut dirs = Vec::with_capacity(chunks.len());
    let mut moved: Vec<(Arc<Chunk>, Region)> = Vec::new();
    let mut done = 0u64;
    for (i, c) in chunks.iter().enumerate() {
        let loc = c.loc();
        let offset = if loc.store.id == store.id {
            loc.offset
        } else {
            let bytes = loc.read()?;
            let off = store.append(&bytes)?;
            moved.push((
                c.clone(),
                Region {
                    store: store.clone(),
                    offset: off,
                    len: loc.len,
                },
            ));
            off
        };
        done += loc.len;
        if i % 64 == 0 && !progress(done, total) {
            return Err(cancelled());
        }
        index.insert(c.id, i as u32);
        dirs.push(ChunkDir {
            offset,
            len: loc.len,
            rows: c.rows,
            stats: c.stats,
        });
    }
    let sheets = book
        .sheets
        .iter()
        .map(|s| SheetDir {
            name: s.name.to_string(),
            header: s.table.header,
            rows: s.table.rows,
            columns: s
                .table
                .columns
                .iter()
                .map(|c| ColDir {
                    name: c.name.to_string(),
                    format: c.format.as_deref().map(str::to_owned),
                    pieces: c
                        .pieces()
                        .iter()
                        .map(|p| (index[&p.chunk.id], p.start, p.len))
                        .collect(),
                    delta: c.delta().iter().map(|(r, v)| (*r, v.clone())).collect(),
                })
                .collect(),
            cells: s
                .cells
                .iter()
                .map(|(&(r, c), v)| (r, c, v.clone()))
                .collect(),
            widths: s.col_widths.iter().map(|(&c, &w)| (c, w)).collect(),
            frozen: s.frozen,
        })
        .collect();
    let dir = Dir {
        version: VERSION,
        date1904: book.date_system == DateSystem::D1904,
        chunks: dirs,
        sheets,
        prev,
    };
    let ext = Ext {
        views: book
            .sheets
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.view.is_empty())
            .map(|(i, s)| (i as u32, s.view.filters.clone(), s.view.sort.clone()))
            .collect(),
    };
    let mut bytes = postcard::to_allocvec(&dir).map_err(|e| invalid(&e.to_string()))?;
    bytes.extend(postcard::to_allocvec(&ext).map_err(|e| invalid(&e.to_string()))?);
    let ext2 = Ext2 {
        styles: book
            .sheets
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.styles.is_empty())
            .map(|(i, s)| {
                let layers = s.styles.layers().iter();
                (i as u32, layers.map(|l| plain_layer(l).0).collect())
            })
            .collect(),
    };
    bytes.extend(postcard::to_allocvec(&ext2).map_err(|e| invalid(&e.to_string()))?);
    let ext3 = Ext3 {
        formulas: book
            .sheets
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.formulas.cells.is_empty())
            .map(|(i, s)| {
                (
                    i as u32,
                    s.formulas
                        .cells
                        .iter()
                        .map(|(&(r, c), f)| (r, c, f.text.to_string()))
                        .collect(),
                )
            })
            .collect(),
    };
    bytes.extend(postcard::to_allocvec(&ext3).map_err(|e| invalid(&e.to_string()))?);
    let ext4 = Ext4 {
        shared: book
            .sheets
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.formulas.shared.is_empty())
            .map(|(i, s)| {
                (
                    i as u32,
                    s.formulas
                        .shared
                        .iter()
                        .map(|x| (x.col, x.r0, x.r1, x.formula.text.to_string()))
                        .collect(),
                )
            })
            .collect(),
    };
    bytes.extend(postcard::to_allocvec(&ext4).map_err(|e| invalid(&e.to_string()))?);
    let ext5 = Ext5 {
        fixed: book
            .sheets
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let f = s.fixed.as_ref()?;
                Some((
                    i as u32,
                    FixedDir {
                        copybook: f.copybook.to_string(),
                        charset: f.codec.charset.name().to_string(),
                        little_endian: f.codec.little_endian,
                        separator: f.separator.name().to_string(),
                        fields: s.table.columns.iter().map(|c| c.field).collect(),
                    },
                ))
            })
            .collect(),
    };
    bytes.extend(postcard::to_allocvec(&ext5).map_err(|e| invalid(&e.to_string()))?);
    let ext6 = Ext6 {
        multi: book
            .sheets
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let f = s.fixed.as_ref().filter(|f| f.is_multi())?;
                Some((
                    i as u32,
                    f.multi
                        .iter()
                        .map(|m| (m.name.to_string(), m.copybook.to_string()))
                        .collect(),
                ))
            })
            .collect(),
    };
    bytes.extend(postcard::to_allocvec(&ext6).map_err(|e| invalid(&e.to_string()))?);
    let ext7 = Ext7 {
        data_len: book
            .sheets
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let f = s.fixed.as_ref().filter(|f| f.is_multi())?;
                Some((i as u32, f.data_len as u64))
            })
            .collect(),
    };
    bytes.extend(postcard::to_allocvec(&ext7).map_err(|e| invalid(&e.to_string()))?);
    let ext8 = Ext8 {
        heights: book
            .sheets
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.row_heights.is_empty())
            .map(|(i, s)| {
                (
                    i as u32,
                    s.row_heights.iter().map(|(&r, &h)| (r, h)).collect(),
                )
            })
            .collect(),
    };
    bytes.extend(postcard::to_allocvec(&ext8).map_err(|e| invalid(&e.to_string()))?);
    bytes.extend(postcard::to_allocvec(&ext9(book)).map_err(|e| invalid(&e.to_string()))?);
    bytes.extend(postcard::to_allocvec(&ext10(book)).map_err(|e| invalid(&e.to_string()))?);
    bytes.extend(postcard::to_allocvec(&ext11(book)).map_err(|e| invalid(&e.to_string()))?);
    bytes.extend(postcard::to_allocvec(&ext12(book)).map_err(|e| invalid(&e.to_string()))?);
    bytes.extend(postcard::to_allocvec(&ext13(book)).map_err(|e| invalid(&e.to_string()))?);
    bytes.extend(postcard::to_allocvec(&ext14(book)).map_err(|e| invalid(&e.to_string()))?);
    bytes.extend(postcard::to_allocvec(&ext15(book)).map_err(|e| invalid(&e.to_string()))?);
    let destination = std::path::absolute(store.path())?;
    let drawings = book
        .sheets
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let mut drawing = s.drawing.clone()?;
            drawing.path = crate::draw_link::relative_to(&drawing.path, &destination);
            Some((i as u32, drawing))
        })
        .collect::<Vec<_>>();
    if !drawings.is_empty() {
        bytes.extend(
            postcard::to_allocvec(&Ext16 { drawings }).map_err(|e| invalid(&e.to_string()))?,
        );
    }
    let dir_off = store.append(&bytes)?;
    let mut trailer = Vec::with_capacity(TRAILER as usize);
    trailer.extend_from_slice(&dir_off.to_le_bytes());
    trailer.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    trailer.extend_from_slice(&checksum(&bytes).to_le_bytes());
    trailer.extend_from_slice(END_MAGIC);
    store.append(&trailer)?;
    store.sync()?;
    // 書けたので、チャンクの置き場所を新しいファイルに移す（Undo の履歴の分も同じチャンク）
    for (c, loc) in moved {
        c.relocate(loc);
    }
    progress(total, total);
    Ok(dir_off)
}

/// 末尾を探して目次を読む（末尾が壊れていれば、前の末尾を後ろから探す）。
type Exts = (
    Ext,
    Ext2,
    Ext3,
    Ext4,
    Ext5,
    Ext6,
    Ext7,
    Ext8,
    Ext9,
    Ext10,
    Ext11,
    Ext12,
    Ext13,
    Ext14,
    Ext15,
    Ext16,
);

fn read_dir(store: &Store) -> io::Result<(Dir, Exts, u64)> {
    let len = store.len();
    if len < 16 + TRAILER {
        return Err(invalid("yysheet のファイルではありません（短すぎます）"));
    }
    let head = store.read(0, 16)?;
    if &head[..8] != MAGIC {
        return Err(invalid("yysheet のファイルではありません"));
    }
    let version = u32::from_le_bytes(head[8..12].try_into().unwrap());
    if version > VERSION {
        return Err(invalid(&format!(
            "新しい版（{version}）の yysheet で保存されたファイルです"
        )));
    }
    let try_at = |end: u64| -> Option<(Dir, Exts, u64)> {
        let t = store.read(end - TRAILER, TRAILER).ok()?;
        if &t[24..32] != END_MAGIC {
            return None;
        }
        let off = u64::from_le_bytes(t[0..8].try_into().unwrap());
        let n = u64::from_le_bytes(t[8..16].try_into().unwrap());
        let sum = u64::from_le_bytes(t[16..24].try_into().unwrap());
        if off < 16 || off.checked_add(n)? > end - TRAILER {
            return None;
        }
        let b = store.read(off, n).ok()?;
        if checksum(&b) != sum {
            return None;
        }
        let (d, rest): (Dir, &[u8]) = postcard::take_from_bytes(&b).ok()?;
        let (ext, rest): (Ext, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext2, rest): (Ext2, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext3, rest): (Ext3, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext4, rest): (Ext4, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext5, rest): (Ext5, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext6, rest): (Ext6, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext7, rest): (Ext7, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext8, rest): (Ext8, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext9, rest): (Ext9, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext10, rest): (Ext10, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext11, rest): (Ext11, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext12, rest): (Ext12, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext13, rest): (Ext13, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext14, rest): (Ext14, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext15, rest): (Ext15, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        let (ext16, _): (Ext16, &[u8]) = postcard::take_from_bytes(rest).unwrap_or_default();
        Some((
            d,
            (
                ext, ext2, ext3, ext4, ext5, ext6, ext7, ext8, ext9, ext10, ext11, ext12, ext13,
                ext14, ext15, ext16,
            ),
            off,
        ))
    };
    if let Some(r) = try_at(len) {
        return Ok(r);
    }
    // 書き足しの途中で落ちたファイル: 後ろから前の末尾を探す（最大 1 GB）
    const BLOCK: u64 = 1 << 20;
    let mut end = len;
    let stop = len.saturating_sub(1 << 30).max(16 + TRAILER);
    while end > stop {
        let start = end.saturating_sub(BLOCK).max(16);
        let b = store.read(start, end - start)?;
        let mut i = b.len();
        while i >= 8 {
            i -= 1;
            if i + 1 >= 8 && &b[i + 1 - 8..i + 1] == END_MAGIC {
                let cand_end = start + i as u64 + 1;
                if cand_end >= 16 + TRAILER
                    && let Some(r) = try_at(cand_end)
                {
                    return Ok(r);
                }
            }
        }
        if start <= 16 {
            break;
        }
        end = start + 8; // 境目をまたぐ印を見落とさない
        if end >= len {
            break;
        }
    }
    Err(invalid("目次が見つかりません（ファイルが壊れています）"))
}

/// 開く。
pub fn open(ctx: Arc<Context>, path: &Path) -> io::Result<Document> {
    let store = Store::open(path)?;
    let (
        dir,
        (
            ext,
            ext2,
            ext3,
            ext4,
            ext5,
            ext6,
            ext7,
            ext8,
            ext9,
            ext10,
            ext11,
            ext12,
            ext13,
            ext14,
            ext15,
            ext16,
        ),
        dir_off,
    ) = read_dir(&store)?;
    let chunks: Vec<Arc<Chunk>> = dir
        .chunks
        .iter()
        .map(|c| {
            Chunk::stored(
                c.rows,
                c.stats,
                Region {
                    store: store.clone(),
                    offset: c.offset,
                    len: c.len,
                },
            )
        })
        .collect();
    let mut sheets = Vec::with_capacity(dir.sheets.len());
    for s in dir.sheets {
        let mut cols = Vec::with_capacity(s.columns.len());
        for c in s.columns {
            let mut pieces = Vec::with_capacity(c.pieces.len());
            for (i, start, len) in c.pieces {
                let chunk = chunks
                    .get(i as usize)
                    .ok_or_else(|| invalid("目次のチャンクの番号が正しくありません"))?
                    .clone();
                if start as u64 + len as u64 > chunk.rows as u64 {
                    return Err(invalid("目次の区間が正しくありません"));
                }
                pieces.push(Piece { chunk, start, len });
            }
            let mut col = Column::from_pieces(&c.name, pieces);
            if col.rows() != s.rows {
                return Err(invalid("列の行数が揃っていません"));
            }
            col.format = c.format.map(|f| Arc::from(f.as_str()));
            col.set_delta(c.delta.into_iter().collect());
            cols.push(col);
        }
        let mut sheet = Sheet::new(&s.name);
        sheet.table = Table {
            columns: Arc::new(cols),
            rows: s.rows,
            header: s.header,
        };
        sheet.cells = Arc::new(s.cells.into_iter().map(|(r, c, v)| ((r, c), v)).collect());
        sheet.col_widths = Arc::new(s.widths.into_iter().collect::<BTreeMap<_, _>>());
        sheet.frozen = s.frozen;
        sheets.push(sheet);
    }
    if sheets.is_empty() {
        sheets.push(Sheet::new("Sheet1"));
    }
    for (i, heights) in ext8.heights {
        if let Some(s) = sheets.get_mut(i as usize) {
            s.row_heights = Arc::new(heights.into_iter().collect());
        }
    }
    // 絞り込み・並べ替えの設定（表示する行は、開いたあとで計算する）
    for (i, filters, sort) in ext.views {
        if let Some(s) = sheets.get_mut(i as usize) {
            let cols = s.table.cols();
            s.view.filters = filters.into_iter().filter(|f| f.col < cols).collect();
            s.view.sort = sort.into_iter().filter(|k| k.col < cols).collect();
        }
    }
    for (i, layers) in ext2.styles {
        if let Some(s) = sheets.get_mut(i as usize) {
            s.styles = Styles::from_layers(layers);
        }
    }
    for (i, list) in ext3.formulas {
        if let Some(s) = sheets.get_mut(i as usize) {
            let cells = std::sync::Arc::make_mut(&mut s.formulas.cells);
            for (r, c, text) in list {
                // 解釈できない式（`.xlsx` にあった構造化参照など）も、式の文字列のまま残す
                cells.insert((r, c), Formula::parse_kept(&text));
            }
        }
    }
    for (i, list) in ext4.shared {
        if let Some(s) = sheets.get_mut(i as usize) {
            let shared = std::sync::Arc::make_mut(&mut s.formulas.shared);
            for (col, r0, r1, text) in list {
                if r0 <= r1 {
                    let formula = Formula::parse_kept(&text);
                    shared.push(crate::shared::Shared {
                        col,
                        r0,
                        r1,
                        formula,
                        results: None,
                    });
                }
            }
        }
    }
    for (i, f) in ext5.fixed {
        let (Some(s), Some(charset), Some(sep)) = (
            sheets.get_mut(i as usize),
            yy_cobol::Charset::from_name(&f.charset),
            crate::fixed::RecordSep::from_name(&f.separator),
        ) else {
            continue;
        };
        let codec = yy_cobol::Codec {
            charset,
            little_endian: f.little_endian,
        };
        // 読めないレイアウト（新しい版の書き方など）は設定ごと外す
        let spec = match ext6.multi.iter().find(|m| m.0 == i) {
            Some((_, layouts)) => {
                // 1 行のデータ長（なければ、いちばん長いレイアウトのレコード長）
                let len = match ext7.data_len.iter().find(|d| d.0 == i) {
                    Some(&(_, n)) => n as usize,
                    None => layouts
                        .iter()
                        .filter_map(|(_, c)| yy_cobol::parse(c).ok().map(|l| l.record_len))
                        .max()
                        .unwrap_or(0),
                };
                crate::fixed::FixedSpec::new_multi(layouts, len, codec, sep)
            }
            None => crate::fixed::FixedSpec::new(&f.copybook, codec, sep),
        };
        if let Ok(spec) = spec {
            let n = spec.max_fields() as u32;
            let multi = spec.is_multi();
            let cols = std::sync::Arc::make_mut(&mut s.table.columns);
            for (c, fi) in cols.iter_mut().zip(f.fields) {
                c.field = fi.filter(|&x| x < n || (multi && x == crate::fixed::LAYOUT_COL));
            }
            s.fixed = Some(std::sync::Arc::new(spec));
        }
    }
    for (i, mut drawing) in ext16.drawings {
        if let Some(sheet) = sheets.get_mut(i as usize) {
            drawing.path = crate::draw_link::resolve(&drawing.path, path);
            sheet.drawing = Some(drawing);
        }
    }
    for (i, r, c, k) in ext9.kept {
        if let Some(s) = sheets.get_mut(i as usize)
            && let Some(f) = Arc::make_mut(&mut s.formulas.cells).get_mut(&(r, c))
        {
            f.kept = Some(Arc::new(k));
        }
    }
    let mut more = ext12.charts.into_iter();
    for (i, c) in ext9.charts {
        let more = more.next();
        if let Some(s) = sheets.get_mut(i as usize) {
            let mut c = c.chart();
            match more {
                Some(m) => m.put(&mut c),
                None => {
                    // 前の版のファイル
                    c.bars = crate::chart::Bars::of(c.kind, c.stacking);
                    c.z = s.charts.len() as u32;
                }
            }
            Arc::make_mut(&mut s.charts).push(c);
        }
    }
    let fonts: Vec<Arc<crate::geom::BaseFont>> = ext12.fonts.into_iter().map(Arc::new).collect();
    for (i, f, mut b) in ext12.bases {
        if let Some(s) = sheets.get_mut(i as usize)
            && let Some(f) = fonts.get(f as usize)
            && b.usable()
        {
            b.font = f.clone();
            s.base = Some(Arc::new(b));
        }
    }
    let look = fonts
        .iter()
        .find(|f| !f.theme.is_empty())
        .and_then(|f| crate::shape::Look::read(f.theme.as_bytes()).ok())
        .unwrap_or_default();
    // 前の版は、ラベル・近似曲線・文字の書式を元の XML の中だけに持っていた
    for s in &mut sheets {
        if s.charts.iter().any(|c| c.raw.is_some()) {
            for c in Arc::make_mut(&mut s.charts) {
                crate::xlsx::reread(c, &look.theme);
            }
        }
    }
    let media: Vec<Arc<crate::shape::Media>> = ext12
        .media
        .into_iter()
        .map(|(ext, bytes)| Arc::new(crate::shape::Media { ext, bytes }))
        .collect();
    for (i, d) in ext12.shapes {
        let Some(s) = sheets.get_mut(i as usize) else {
            continue;
        };
        let links = d.links.into_iter().map(|(kind, to)| {
            let to = match to {
                TargetDir::Media(k) => crate::shape::Target::Media(media.get(k as usize)?.clone()),
                TargetDir::Url(target, external) => crate::shape::Target::Url { target, external },
            };
            Some(crate::shape::Link { kind, to })
        });
        let Some(links) = links.collect::<Option<Vec<_>>>() else {
            continue;
        };
        let view = crate::shape::view(&d.xml, &links, &look);
        Arc::make_mut(&mut s.shapes).push(crate::shape::Object {
            name: d.name.into(),
            from: d.from,
            to: d.to,
            place: d.place,
            z: d.z,
            view: Arc::new(view),
            xml: d.xml.into(),
            links,
            client: d.client,
            text_links: d
                .text_links
                .iter()
                .map(|t| Formula::parse_kept(t))
                .collect(),
            charts: Vec::new(),
        });
    }
    let mut names = Vec::new();
    for n in ext9.names {
        let name = Name {
            name: n.name.into(),
            formula: Formula::parse_kept(&n.text),
            hidden: n.hidden,
        };
        match n.sheet.map(|i| sheets.get_mut(i as usize)) {
            None => names.push(name),
            Some(Some(s)) => Arc::make_mut(&mut s.names).push(name),
            Some(None) => {}
        }
    }
    let rubies: Vec<Arc<crate::ruby::Ruby>> = ext11.rubies.into_iter().map(Arc::new).collect();
    for (i, cells) in ext11.cells {
        if let Some(s) = sheets.get_mut(i as usize) {
            let cells = cells.into_iter().filter_map(|(r, c, n)| {
                let ruby = rubies.get(n as usize)?;
                Some(((r, c), ruby.clone()))
            });
            s.rubies = Arc::new(cells.collect());
        }
    }
    for (i, t) in ext10.tables {
        if let Some(s) = sheets.get_mut(i as usize)
            && let Some(t) = t.def()
        {
            Arc::make_mut(&mut s.tables).push(t);
        }
    }
    let book = Workbook {
        sheets,
        names: Arc::new(names),
        links: Arc::new(ext10.links.into_iter().map(LinkDir::link).collect()),
        file: Some(path.to_string_lossy().into()),
        date_system: if dir.date1904 {
            DateSystem::D1904
        } else {
            DateSystem::D1900
        },
        table_looks: Arc::default(),
        caches: Arc::default(),
        exts: Arc::default(),
        outside: None,
        iterate: None,
        theme_colors: Arc::default(),
        protect: None,
    };
    let mut book = book;
    put13(&mut book, ext13);
    put14(&mut book, ext14, &look);
    put15(&mut book, ext15);
    crate::formula::recalc(&mut book, &ctx);
    let mut doc = Document::with_book(ctx, book);
    doc.file = Some(store);
    doc.path = Some(path.to_owned());
    doc.last_dir = dir_off;
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::{CellRef, Data};

    fn book(ctx: &Context, rows: usize) -> Workbook {
        let mut cols = Vec::new();
        for c in 0..3 {
            let mut pieces = Vec::new();
            let vals: Vec<Value> = (0..rows)
                .map(|r| match c {
                    0 => Value::Number(r as f64),
                    1 => Value::text(&format!("名前{}", r % 7)),
                    _ => Value::Bool(r % 2 == 0),
                })
                .collect();
            for part in vals.chunks(1000) {
                let ch =
                    Chunk::create(ctx, Data::from_values(part.iter().map(CellRef::of))).unwrap();
                pieces.push(Piece {
                    len: ch.rows,
                    chunk: ch,
                    start: 0,
                });
            }
            cols.push(Column::from_pieces(&format!("列{c}"), pieces));
        }
        let mut s = Sheet::new("データ");
        s.table = Table {
            columns: Arc::new(cols),
            rows: rows as u64,
            header: true,
        };
        Arc::make_mut(&mut s.cells).insert((0, 5), Value::text("集計"));
        Workbook {
            sheets: vec![s, Sheet::new("空")],
            date_system: DateSystem::D1900,
            names: Default::default(),
            links: Default::default(),
            table_looks: Default::default(),
            file: None,
            ..Workbook::default()
        }
    }

    fn values(ctx: &Context, d: &Document) -> Vec<Value> {
        let s = &d.book.sheets[0];
        let (rows, cols) = s.extent();
        let mut v = Vec::new();
        for r in 0..rows {
            for c in 0..cols {
                v.push(s.get(ctx, r, c).unwrap());
            }
        }
        v
    }

    #[test]
    fn keeps_row_heights_and_shifts_them_with_rows() {
        let ctx = Context::for_tests();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.yys");
        let mut b = book(&ctx, 100);
        b.sheets[0].set_row_lines(3, 2.5);
        b.sheets[0].set_row_lines(10, 4.0);
        b.sheets[0].set_row_lines(11, 1.0);
        b.sheets[0].set_row_lines(12, 1000.0);
        assert_eq!(b.sheets[0].row_lines(11), 1.0);
        assert_eq!(b.sheets[0].row_lines(12), crate::sheet::ROW_LINES_MAX);
        let mut doc = Document::with_book(ctx.clone(), b);
        save(&mut doc, &path, &mut |_, _| true).unwrap();
        let mut d2 = open(ctx.clone(), &path).unwrap();
        let s = &mut d2.book.sheets[0];
        assert_eq!(
            (s.row_lines(3), s.row_lines(10), s.row_lines(4)),
            (2.5, 4.0, 1.0)
        );
        assert!(d2.book.sheets[1].row_heights.is_empty());
        // 行を足す・消すと高さもずれる
        let s = &mut d2.book.sheets[0];
        s.insert_rows(&ctx, 5, 2).unwrap();
        assert_eq!(
            (s.row_lines(3), s.row_lines(10), s.row_lines(12)),
            (2.5, 1.0, 4.0)
        );
        s.delete_rows(&ctx, 2, 3).unwrap();
        assert_eq!(s.row_lines(2), 1.0);
        assert_eq!(s.row_lines(9), 4.0);
        assert_eq!(s.row_heights.len(), 2);
    }

    #[test]
    fn keeps_furigana_and_moves_it_with_cells() {
        use crate::ruby::{Align, Face, Kind, Ruby};
        let ctx = Context::for_tests();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.yys");
        let mut b = Workbook::default();
        let ruby = |t: &str, read: &str| {
            let mut x = Ruby::new(t, vec![(0, 1, read.into())], Kind::Katakana).unwrap();
            if read == "アズマ" {
                x.look.show = true;
                x.look.align = Align::Spread;
                x.look.face = Some(Face {
                    name: "游明朝".into(),
                    size: 750,
                    bold: true,
                    italic: false,
                    color: Some(0xFF),
                });
            }
            Arc::new(x)
        };
        let s = &mut b.sheets[0];
        for (r, read) in [(1, "ひがし"), (3, "アズマ")] {
            Arc::make_mut(&mut s.cells).insert((r, 0), Value::text("東"));
            Arc::make_mut(&mut s.rubies).insert((r, 0), ruby("東", read));
        }
        for (r, at) in [(1, 1), (3, 3)] {
            let f = crate::formula::Formula::parse(&format!("=PHONETIC(A{})", at + 1)).unwrap();
            Arc::make_mut(&mut s.formulas.cells).insert((r, 1), f);
        }
        let mut doc = Document::with_book(ctx.clone(), b);
        save(&mut doc, &path, &mut |_, _| true).unwrap();
        let mut d = open(ctx.clone(), &path).unwrap();
        assert_eq!(d.book.sheets[0].rubies, doc.book.sheets[0].rubies);
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, yy_formula::Edit::InsertRows(2, 5)))
            .unwrap();
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, yy_formula::Edit::InsertCols(0, 1)))
            .unwrap();
        let read = |d: &mut Document, r: u64| {
            d.book.sheets[0].formulas.touch_all();
            crate::formula::recalc(&mut d.book, &ctx);
            d.book.sheets[0].get(&ctx, r, 2).unwrap()
        };
        assert_eq!(read(&mut d, 1), Value::text("ヒガシ"));
        assert_eq!(read(&mut d, 8), Value::text("アズマ"));
        // 文字列が変われば使わない
        Arc::make_mut(&mut d.book.sheets[0].cells).insert((8, 1), Value::text("西"));
        assert_eq!(read(&mut d, 8), Value::text("西"));
    }

    #[test]
    fn keeps_filter_and_sort_settings() {
        use crate::query::{Cmp, ColFilter, Cond, SortKey};
        let ctx = Context::for_tests();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.yys");
        let mut b = book(&ctx, 100);
        b.sheets[0].view.filters.push(ColFilter {
            col: 0,
            cond: Cond::Number {
                op: Cmp::Lt,
                value: 10.0,
            },
        });
        b.sheets[0].view.sort.push(SortKey { col: 1, desc: true });
        let style = crate::style::Style {
            fill: Some(0x00FF_EE00),
            bold: Some(true),
            num_fmt: Some(Arc::from("0.00")),
            ..Default::default()
        };
        b.sheets[0]
            .styles
            .set(crate::style::Rect::new(1, 0, 4, 1), style.clone());
        let mut doc = Document::with_book(ctx.clone(), b);
        save(&mut doc, &path, &mut |_, _| true).unwrap();
        let d2 = open(ctx.clone(), &path).unwrap();
        let v = &d2.book.sheets[0].view;
        assert_eq!(v.filters.len(), 1);
        assert_eq!(v.sort, vec![SortKey { col: 1, desc: true }]);
        assert!(v.rows.is_none());
        assert!(d2.book.sheets[1].view.is_empty());
        let s = &d2.book.sheets[0];
        assert_eq!(s.style_at(2, 1), style);
        assert_eq!(s.format_at(2, 1).as_deref(), Some("0.00"));
        assert_eq!(s.style_at(5, 1), Default::default());
        assert!(d2.book.sheets[1].styles.is_empty());
    }

    #[test]
    fn saves_appends_and_reopens() {
        let ctx = Context::for_tests();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.yys");
        let mut doc = Document::with_book(ctx.clone(), book(&ctx, 2500));
        let want = values(&ctx, &doc);
        assert_eq!(
            save(&mut doc, &path, &mut |_, _| true).unwrap(),
            SaveKind::Rewritten
        );
        let len1 = std::fs::metadata(&path).unwrap().len();
        let d2 = open(ctx.clone(), &path).unwrap();
        assert_eq!(values(&ctx, &d2), want);
        assert_eq!(d2.book.sheets.len(), 2);

        // 1 セル直して保存: 書き足すだけ
        doc.edit(|b, ctx| b.sheets[0].set(ctx, 5, 0, Value::Number(-1.0)))
            .unwrap();
        assert_eq!(
            save(&mut doc, &path, &mut |_, _| true).unwrap(),
            SaveKind::Appended
        );
        let len2 = std::fs::metadata(&path).unwrap().len();
        assert!(len2 > len1 && len2 - len1 < 10_000, "{len1} {len2}");
        let d3 = open(ctx.clone(), &path).unwrap();
        assert_eq!(
            d3.book.sheets[0].get(&ctx, 5, 0).unwrap(),
            Value::Number(-1.0)
        );

        // 書き足しの途中で落ちた（末尾が壊れた）: 前の状態で開ける（開いている間はほかから書けない
        // 〔Windows〕ので写しで試す）
        let broken = dir.path().join("broken.yys");
        std::fs::copy(&path, &broken).unwrap();
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&broken)
                .unwrap();
            f.write_all(&[7u8; 100]).unwrap();
        }
        let d4 = open(ctx.clone(), &broken).unwrap();
        assert_eq!(
            d4.book.sheets[0].get(&ctx, 5, 0).unwrap(),
            Value::Number(-1.0)
        );
        drop((d2, d3, d4));

        // 大きく変えると書き直す
        doc.edit(|b, ctx| {
            let s = &mut b.sheets[0];
            for c in 0..3 {
                let col = &mut std::sync::Arc::make_mut(&mut s.table.columns)[c];
                col.compact(ctx)?;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(
            save(&mut doc, &path, &mut |_, _| true).unwrap(),
            SaveKind::Rewritten
        );
        let d5 = open(ctx.clone(), &path).unwrap();
        let mut want = want;
        want[5 * 6] = Value::Number(-1.0);
        assert_eq!(values(&ctx, &d5), want);
        // Undo で戻した状態も保存できる（古いチャンクを写す）
        assert!(doc.undo());
        assert!(doc.undo());
        save(&mut doc, &path, &mut |_, _| true).unwrap();
        let d6 = open(ctx.clone(), &path).unwrap();
        assert_eq!(
            d6.book.sheets[0].get(&ctx, 5, 0).unwrap(),
            Value::Number(4.0)
        );
    }

    #[test]
    fn drawing_reference_follows_the_book_and_diagram_when_moved_together() {
        let ctx = Context::for_tests();
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("作業");
        let moved = temp.path().join("移動先");
        std::fs::create_dir_all(original.join("図")).unwrap();
        let diagram = original.join("図/構成 図.yyd");
        std::fs::write(&diagram, b"test fixture").unwrap();
        let mut doc = Document::with_book(ctx.clone(), book(&ctx, 4));
        doc.edit(|book, _| {
            book.sheets[1].drawing = Some(crate::draw_link::Drawing {
                path: diagram,
                page: "配線図".into(),
            });
            Ok(())
        })
        .unwrap();
        save(&mut doc, &original.join("台帳.yys"), &mut |_, _| true).unwrap();
        drop(doc);

        std::fs::rename(&original, &moved).unwrap();
        let mut reopened = open(ctx.clone(), &moved.join("台帳.yys")).unwrap();
        assert!(reopened.book.sheets[0].drawing.is_none());
        let link = reopened.book.sheets[1].drawing.as_ref().unwrap();
        assert_eq!(link.page, "配線図");
        assert!(same_path(&link.path, &moved.join("図/構成 図.yyd")));

        let copy = temp.path().join("別名.yys");
        save(&mut reopened, &copy, &mut |_, _| true).unwrap();
        let again = open(ctx, &copy).unwrap();
        let link = again.book.sheets[1].drawing.as_ref().unwrap();
        assert!(same_path(&link.path, &moved.join("図/構成 図.yyd")));
    }

    #[test]
    fn rejects_other_files() {
        let ctx = Context::for_tests();
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.yys");
        std::fs::write(&p, b"hello, this is not a sheet at all......").unwrap();
        assert!(open(ctx, &p).is_err());
    }

    #[test]
    fn keeps_names_values_and_charts() {
        use crate::formula::Kept;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.yys");
        let ctx = Context::for_tests();
        let mut b = Workbook {
            names: Arc::new(vec![Name {
                name: "率".into(),
                formula: Formula::parse_kept("=Sheet1!$A$1"),
                hidden: true,
            }]),
            ..Workbook::default()
        };
        let s = &mut b.sheets[0];
        s.set(&ctx, 0, 0, 3.0.into()).unwrap();
        s.set_formula(&ctx, 0, 1, "=率*2").unwrap();
        let mut f = Formula::parse_kept("=表1[金額]");
        f.kept = Some(Arc::new(Kept::one("前の値".into())));
        Arc::make_mut(&mut s.formulas.cells).insert((0, 2), f);
        let mut chart = crate::chart::from_selection(
            &b,
            &ctx,
            0,
            yy_formula::Area::cell(0, 0),
            ChartKind::Line,
        )
        .unwrap();
        chart.title = "題名".into();
        chart.raw = Some(RawChart {
            xml: "<c:chart/>".into(),
            refs: vec![Formula::parse_kept("=Sheet1!A1")],
        });
        b.sheets[0].charts = Arc::new(vec![chart]);
        let mut d = Document::with_book(ctx.clone(), b);
        save(&mut d, &path, &mut |_, _| true).unwrap();
        let d = open(ctx, &path).unwrap();
        let s = &d.book.sheets[0];
        assert_eq!(s.get(&d.ctx, 0, 1).unwrap(), 6.0.into());
        assert_eq!(s.get(&d.ctx, 0, 2).unwrap(), "前の値".into());
        assert_eq!(&*s.formula_at(0, 2).unwrap().text, "=表1[金額]");
        assert!(d.book.names[0].hidden);
        let c = &s.charts[0];
        assert_eq!((c.kind, &*c.title), (ChartKind::Line, "題名"));
        assert_eq!(&*c.series[0].vals.text, "=Sheet1!$A$1");
        assert_eq!(&*c.raw.as_ref().unwrap().xml, "<c:chart/>");
    }
}

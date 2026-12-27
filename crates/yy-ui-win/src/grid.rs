//! 格子の描画（Direct2D / DirectWrite。15 章 12.1）。
//!
//! 見える範囲のセルだけを描く。列見出し・行番号・罫線・値（表示形式を当てた文字列）・選択範囲・
//! アクティブなセルの枠。

mod cells;
mod objects;
mod print;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{HSTRING, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::util::Context;
pub use print::{Band, HeadArt, Heads, NoteLine, PageArt, PrintJob};
use yy_sheet::chart::layout::{Anchor, Shape};
use yy_sheet::cond::{BarOut, Icon};
use yy_sheet::shape::layout::Item;
pub use yy_sheet::style::HAlign;
use yy_sheet::style::{Diagonal, Pattern, Script, Style, Underline, VAlign};

/// デバイスが失われた（描き直すときに作り直す）
const D2DERR_RECREATE_TARGET: windows::core::HRESULT =
    windows::core::HRESULT(0x8899000C_u32 as i32);

const PLAIN: Matrix3x2 = Matrix3x2 {
    M11: 1.0,
    M12: 0.0,
    M21: 0.0,
    M22: 1.0,
    M31: 0.0,
    M32: 0.0,
};
const BG: (u8, u8, u8) = (255, 255, 255);
const FG: (u8, u8, u8) = (0, 0, 0);
const GRID: (u8, u8, u8) = (218, 220, 224);
const HEAD_BG: (u8, u8, u8) = (243, 243, 243);
const HEAD_FG: (u8, u8, u8) = (68, 68, 68);
const HEAD_SEL_BG: (u8, u8, u8) = (210, 223, 214);
const HEAD_SEL_FG: (u8, u8, u8) = (16, 92, 52);
/// 列見出しの COBOL の型（固定長）
const TYPE_FG: (u8, u8, u8) = (31, 111, 208);
/// 選択範囲に重ねる色（[`ACTIVE`]）の濃さ。
const SEL_ALPHA: f32 = 0.25;
const ACTIVE: (u8, u8, u8) = (33, 115, 70);
const TABLE_HEAD_BG: (u8, u8, u8) = (231, 238, 233);
/// 絞り込み・並べ替えの表示中の行番号
const VIEW_ROW_FG: (u8, u8, u8) = (0, 84, 166);
const BUTTON_BG: (u8, u8, u8) = (252, 252, 252);
/// 固定した枠の境目
const FREEZE: (u8, u8, u8) = (128, 128, 128);
/// 改ページの線
const BREAK: (u8, u8, u8) = (47, 84, 150);
const CHART_EDGE: (u8, u8, u8) = (191, 191, 191);
const BUTTON_ON_BG: (u8, u8, u8) = (0, 84, 166);

/// 列見出しのボタンの状態。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ButtonState {
    /// 絞り込みの条件がある
    pub filtered: bool,
    /// 並べ替えのキー（`Some(true)` は降順）
    pub sorted: Option<bool>,
}

/// 罫線（種類・色）。
pub type Border = (yy_sheet::style::LineStyle, (u8, u8, u8));

/// 描くセル。
#[derive(Clone, Debug, Default)]
pub struct Cell {
    pub text: String,
    /// 横の配置（`General` は左）
    pub align: HAlign,
    /// 値がある（隣の文字がはみ出してこない）
    pub used: bool,
    /// 隣の空のセルへはみ出してよい（文字列）
    pub spill: bool,
    /// 数値（折り返さず、入らなければ「#」にする）
    pub number: bool,
    /// 結合したセルの中（中身は [`Span`] で描く。罫線だけ使う）
    pub covered: bool,
    pub color: Option<(u8, u8, u8)>,
    /// 表の見出し（列の名前）
    pub table_head: bool,
    pub fill: Option<(u8, u8, u8)>,
    pub bold: bool,
    pub italic: bool,
    /// 罫線（上・右・下・左）
    pub borders: [Option<Border>; 4],
    /// フォントの名前と大きさ（ポイント。`None` ならシートの標準）
    pub font: Option<Arc<str>>,
    pub size: Option<f32>,
    pub underline: Underline,
    pub strike: bool,
    pub script: Script,
    pub valign: VAlign,
    pub wrap: bool,
    pub shrink: bool,
    pub indent: u8,
    /// 文字の向き（`.xlsx` の値）
    pub rotation: u8,
    pub pattern: Option<Pattern>,
    pub diagonal: Option<Diagonal>,
    /// 文字ごとの書式（始まりの UTF-16 の位置）
    pub runs: Vec<(u32, Option<Style>)>,
    /// ふりがな（出すときだけ）
    pub ruby: Option<std::sync::Arc<yy_sheet::ruby::Ruby>>,
    /// 表示形式の `*` の位置（UTF-16）と、繰り返す文字
    pub stretch: Option<(usize, char)>,
    pub bar: Option<BarOut>,
    pub icon: Option<Icon>,
    /// スパークライン
    pub spark: Option<Arc<yy_sheet::spark::Spark>>,
    /// メモ（`Some(true)` はコメント）の印
    pub note: Option<bool>,
    /// オートフィルターのボタン
    pub drop: Option<ButtonState>,
}

impl Cell {
    /// 文字の下に描くもの（データバー・アイコン・スパークライン）があるか。
    fn marked(&self) -> bool {
        self.bar.is_some() || self.icon.is_some() || self.spark.is_some()
    }

    /// 書式のないセル。左寄せの文字は、右の空のセルへはみ出す。
    pub fn plain(text: String, align: HAlign) -> Cell {
        Cell {
            used: !text.is_empty(),
            spill: matches!(align, HAlign::General | HAlign::Left),
            text,
            align,
            ..Cell::default()
        }
    }
}

/// 結合したセル。
pub struct Span {
    pub range: Range4,
    /// 左・上・幅・高さ（DIP。格子の左上が原点。見えていない部分も含む）
    pub at: (f32, f32, f32, f32),
    pub cell: Cell,
}

impl Span {
    pub fn contains(&self, row: u64, col: u32) -> bool {
        let (t, l, b, r) = self.range;
        (t..=b).contains(&row) && (l..=r).contains(&col)
    }
}

/// 固定した枠で分けた、格子の 1 つの部分。
pub struct Pane {
    /// `Scene::rows`・`Scene::cols` の中の範囲
    pub rows: std::ops::Range<usize>,
    pub cols: std::ops::Range<usize>,
    pub cells: Vec<Vec<Cell>>,
    pub spans: Vec<Span>,
    pub outside: Vec<(usize, f32, f32, Cell)>,
}

/// 描く内容（位置はすべて DIP、格子の左上が原点）。
#[derive(Clone, Copy, Default)]
pub struct Scene<'a> {
    /// 見える列（列番号・左端・幅）
    pub cols: &'a [(u32, f32, f32)],
    /// 見える行（行番号・上端・高さ）
    pub rows: &'a [(u64, f32, f32)],
    pub header_w: f32,
    /// `[行][列]`
    pub cells: &'a [Vec<Cell>],
    /// 選択範囲（上・左・下・右。含む）
    pub sel: (u64, u32, u64, u32),
    pub active: (u64, u32),
    /// 編集中（アクティブなセルの中身を描かない）
    pub editing: bool,
    /// 行番号として出す数と、絞り込み・並べ替えの表示中か（`rows` と同じ並び）
    pub row_labels: &'a [(u64, bool)],
    /// ボタンを出す列（列番号・状態）
    pub buttons: &'a [(u32, ButtonState)],
    /// 固定長の項目の列の型（列番号・型。列見出しに列の名前と並べて出す）
    pub col_types: &'a [(u32, String)],
    /// 編集中の式の参照（範囲・色）
    pub marks: &'a [(Range4, (u8, u8, u8))],
    /// 式に入れている参照（点線の枠）
    pub point: Option<Range4>,
    /// フィルハンドルで広げる先（点線の枠）
    pub fill: Option<Range4>,
    /// コピー・切り取りした範囲（点線の枠）
    pub clip: Option<Range4>,
    /// フィルハンドルを描く
    pub handle: bool,
    /// オートフィル オプションのボタン（DIP。左・上・右・下）
    pub fill_button: Option<(f32, f32, f32, f32)>,
    /// Excel のファイルのシート（文字の余白・改行の出し方を合わせる）
    pub excel: bool,
    /// シートの標準のフォントの名前と大きさ（なければ格子のフォント・11 ポイント）
    pub font: Option<(&'a str, f32)>,
    /// インデント 1 つの幅（100% のときのピクセル）
    pub indent: f32,
    /// 格子の線を出さない
    pub no_grid: bool,
    /// 罫線・格子の線の太さの単位（印刷用。0 なら画面の点に合わせる）
    pub pen: f32,
    /// 改ページの位置（行か・番号・手動か。この前で分かれる）
    pub breaks: &'a [(bool, u64, bool)],
    /// 格子・見出しを描かず、図だけを出す（グラフだけのシート）
    pub only_pictures: bool,
    pub spans: &'a [Span],
    /// 左の外から文字の続くセル（`rows` の番号・左端・幅・セル）
    pub outside: &'a [(usize, f32, f32, Cell)],
    /// 部分ごとの中身（空なら `cells`・`spans`・`outside` が全体）
    pub panes: &'a [Pane],
    /// 固定した部分の幅・高さ（0 なら固定していない）
    pub split: (f32, f32),
    /// アクティブなセルの、リストから選ぶボタン（DIP。左・上・右・下）
    pub pick: Option<(f32, f32, f32, f32)>,
    /// 手前に出す説明（メモ・入力規則・リンク先）
    pub tips: &'a [Tip],
}

/// 手前に出す説明の枠（位置は DIP、格子の左上が原点）。
#[derive(Clone, Debug, Default)]
pub struct Tip {
    pub at: (f32, f32),
    /// 幅・高さ（なければ中身に合わせる）
    pub size: Option<(f32, f32)>,
    /// 引き出し線の始まり
    pub from: Option<(f32, f32)>,
    pub text: String,
    /// 始めから太字にする文字数（UTF-16）
    pub bold: u32,
    pub fill: (u8, u8, u8),
}

/// 範囲（上・左・下・右。含む）。
pub type Range4 = (u64, u32, u64, u32);

/// 式の参照の枠の色（Excel と同じく順に使う）。
pub const MARK_COLORS: [(u8, u8, u8); 7] = [
    (31, 111, 208),
    (208, 58, 47),
    (123, 63, 181),
    (46, 139, 87),
    (199, 107, 0),
    (0, 139, 139),
    (176, 48, 128),
];

/// 図の中身（座標は図の左上が原点）。
pub enum Picture {
    /// グラフ（白い地と枠を付ける）
    Chart(std::sync::Arc<Vec<Shape>>),
    /// 図形・線・画像
    Shape(std::sync::Arc<Vec<Item>>),
}

/// 格子の上に置く図。
pub struct ChartBox {
    /// 左・上・右・下（DIP。ウィンドウの左上が原点）
    pub at: (f32, f32, f32, f32),
    /// 出してよい範囲（固定した枠の中など。`None` なら格子の全体）
    pub clip: Option<(f32, f32, f32, f32)>,
    pub content: Picture,
    /// 選んでいる図の、枠とつまみ
    pub marks: Option<Marks>,
}

/// 選んでいる図の枠とつまみ（DIP。ウィンドウの左上が原点）。
#[derive(Clone, Debug, Default)]
pub struct Marks {
    /// 枠（回した図形は傾く）
    pub outline: Vec<(f32, f32)>,
    /// 大きさを変えるつまみ
    pub grips: Vec<(f32, f32)>,
    /// 回すつまみと、枠からの線の始まり
    pub turn: Option<[(f32, f32); 2]>,
    /// 形を調整するつまみ
    pub adjust: Vec<(f32, f32)>,
    /// コネクタをつなげる場所
    pub sites: Vec<(f32, f32)>,
}

/// 図のつまみの大きさ（DIP）。
pub const CHART_HANDLE: f32 = 8.0;

/// グラフの目盛りの文字の大きさ（11 ポイントの文字に対する 9 ポイント）。
const CHART_TEXT: f32 = 9.0 / 11.0;

/// フィルハンドルの大きさ（DIP）。
pub const HANDLE: f32 = 7.0;

fn rgb_f((r, g, b): (u8, u8, u8)) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: 1.0,
    }
}

fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: l,
        top: t,
        right: r,
        bottom: b,
    }
}

/// 描画の状態。
pub struct GridPainter {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    fonts: Option<IDWriteFontCollection>,
    family: String,
    size_pt: f32,
    dpi: f32,
    /// 左寄せ・右寄せ・中央・見出し（中央）
    formats: Vec<IDWriteTextFormat>,
    cell_fonts: std::cell::RefCell<cells::Fonts>,
    /// 点線・破線
    dot: Option<ID2D1StrokeStyle>,
    dash: Option<ID2D1StrokeStyle>,
    /// 丸い点線（近似曲線）
    round_dot: Option<ID2D1StrokeStyle>,
    strokes: cells::Strokes,
    /// 画面の点の太さで描く罫線（Excel の見た目）
    fine: cells::Strokes,
    /// 数字 1 文字の幅と行の高さ（DIP）
    pub char_w: f32,
    pub row_h: f32,
    /// 格子の上に置くグラフ（後のものほど上）
    pub charts: Vec<ChartBox>,
    /// グラフの目盛り（左・右・中央）と題名（中央）の文字
    /// グラフの文字の書式（寄せ方・大きさ・太字 → 書式）
    chart_text: RefCell<HashMap<(u8, u32, bool), IDWriteTextFormat>>,
    bitmaps: objects::Bitmaps,
    /// 描いておいたグラフの絵（今出しているもの）
    shots: Vec<Shot>,
    /// 大きさを変えている途中（点の多いグラフを、縁の滑らかさより速さを優先して描く）
    pub rough: bool,
    target: Option<(ID2D1HwndRenderTarget, ID2D1SolidColorBrush)>,
    /// 傾けて描いたあとに戻す、全体の座標の変換（印刷のページの位置と拡大・縮小）
    base: std::cell::Cell<Matrix3x2>,
}

impl GridPainter {
    pub fn new(family: &str, size_pt: f32, dpi: u32) -> Result<GridPainter> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .context("D2D1CreateFactory")?;
            let dwrite: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).context("DWriteCreateFactory")?;
            let fonts = crate::font::collection(&dwrite).ok();
            let strokes = cells::Strokes::new(&d2d, 1.0);
            let fine = cells::Strokes::new(&d2d, dpi.max(96) as f32 / 96.0);
            let mut p = GridPainter {
                d2d,
                dwrite,
                fonts,
                family: family.to_owned(),
                size_pt,
                dpi: dpi.max(96) as f32,
                formats: Vec::new(),
                cell_fonts: Default::default(),
                dot: None,
                dash: None,
                strokes,
                fine,
                char_w: 7.0,
                row_h: 20.0,
                charts: Vec::new(),
                chart_text: Default::default(),
                round_dot: None,
                bitmaps: Default::default(),
                shots: Vec::new(),
                rough: false,
                target: None,
                base: std::cell::Cell::new(PLAIN),
            };
            p.make_formats()?;
            let stroke = |dash: D2D1_DASH_STYLE| {
                let props = D2D1_STROKE_STYLE_PROPERTIES {
                    dashStyle: dash,
                    ..Default::default()
                };
                p.d2d.CreateStrokeStyle(&props, None).ok()
            };
            p.dot = stroke(D2D1_DASH_STYLE_DOT);
            p.dash = stroke(D2D1_DASH_STYLE_DASH);
            let props = D2D1_STROKE_STYLE_PROPERTIES {
                dashStyle: D2D1_DASH_STYLE_DOT,
                dashCap: D2D1_CAP_STYLE_ROUND,
                ..Default::default()
            };
            p.round_dot = p.d2d.CreateStrokeStyle(&props, None).ok();
            Ok(p)
        }
    }

    pub fn dpi(&self) -> f32 {
        self.dpi
    }

    pub fn size_pt(&self) -> f32 {
        self.size_pt
    }

    pub fn set_size(&mut self, pt: f32) -> Result<()> {
        self.size_pt = pt.clamp(6.0, 48.0);
        self.make_formats()
    }

    pub fn set_dpi(&mut self, dpi: u32) {
        self.dpi = dpi.max(96) as f32;
        self.fine = cells::Strokes::new(&self.d2d, self.dpi / 96.0);
        self.target = None;
    }

    /// 使うフォントの名前と、探す場所。
    fn family(&self) -> (String, Option<IDWriteFontCollection>) {
        if self.family.is_empty() {
            ("Yu Gothic UI".to_owned(), None)
        } else {
            crate::render::resolve_family(&self.dwrite, self.fonts.as_ref(), &self.family)
        }
    }

    /// 1 ポイントの長さ（DIP）。11 ポイントの文字を今の文字の大きさとみなす。
    pub fn point(&self) -> f32 {
        self.size_pt / 11.0 * 96.0 / 72.0
    }

    /// グラフの目盛りの文字の大きさ（格子の文字に対する）と、1 行の高さ。
    pub fn chart_line(&self) -> (f32, f32) {
        (CHART_TEXT, self.row_h / 1.45 * CHART_TEXT)
    }

    fn make_formats(&mut self) -> Result<()> {
        let (family, collection) = self.family();
        let family = HSTRING::from(family);
        let size_dip = self.size_pt * 96.0 / 72.0;
        self.cell_fonts.take();
        let mut formats = Vec::new();
        unsafe {
            for align in [
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            ] {
                let f = self
                    .dwrite
                    .CreateTextFormat(
                        &family,
                        collection.as_ref(),
                        DWRITE_FONT_WEIGHT_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size_dip,
                        w!("ja-jp"),
                    )
                    .context("CreateTextFormat")?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetTextAlignment(align)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                formats.push(f);
            }
            self.chart_text.take();
            let probe: Vec<u16> = "0000000000".encode_utf16().collect();
            let layout = self
                .dwrite
                .CreateTextLayout(&probe, &formats[0], 1.0e6, 1.0e6)
                .context("CreateTextLayout")?;
            let mut tm = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut tm)?;
            self.char_w = tm.widthIncludingTrailingWhitespace / 10.0;
            self.row_h = (tm.height * 1.45).ceil();
        }
        self.formats = formats;
        Ok(())
    }

    /// `text` を 1 行で出したときの幅（DIP。改行があれば一番長い行）。
    pub fn text_width(&self, text: &str) -> f32 {
        if text.is_empty() || self.formats.is_empty() {
            return 0.0;
        }
        let w: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self
                .dwrite
                .CreateTextLayout(&w, &self.formats[0], 1.0e6, 1.0e6)
            else {
                return 0.0;
            };
            let mut tm = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut tm).is_err() {
                return 0.0;
            }
            tm.widthIncludingTrailingWhitespace
        }
    }

    /// 列見出しのボタンの幅（DIP）。列の右端に置く。
    pub fn button_w(&self) -> f32 {
        (self.row_h - 4.0).max(8.0)
    }

    /// 列幅（文字数）を DIP にする（Excel と同じく、数字の幅 × 文字数 ＋ 余白）。
    pub fn col_px(&self, chars: f32) -> f32 {
        (chars * self.char_w + 5.0).round()
    }

    /// DIP を列幅（文字数）にする。
    pub fn col_chars(&self, dip: f32) -> f32 {
        ((dip - 5.0) / self.char_w).max(0.0)
    }

    pub fn to_dip(&self, px: i32) -> f32 {
        px as f32 * 96.0 / self.dpi
    }

    pub fn to_px(&self, dip: f32) -> i32 {
        (dip * self.dpi / 96.0).round() as i32
    }

    pub fn resize_target(&mut self, width: u32, height: u32) {
        if let Some((t, _)) = &self.target {
            unsafe {
                if t.Resize(&D2D_SIZE_U {
                    width: width.max(1),
                    height: height.max(1),
                })
                .is_err()
                {
                    self.target = None;
                }
            }
        }
    }

    fn ensure_target(&mut self, hwnd: HWND, width: u32, height: u32) -> Result<()> {
        if self.target.is_some() {
            return Ok(());
        }
        unsafe {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                dpiX: self.dpi,
                dpiY: self.dpi,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U {
                    width: width.max(1),
                    height: height.max(1),
                },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let rt = self
                .d2d
                .CreateHwndRenderTarget(&props, &hwnd_props)
                .context("CreateHwndRenderTarget")?;
            let brush = rt.CreateSolidColorBrush(&rgb_f(FG), None)?;
            // 画像は描画先ごとに作る
            self.bitmaps.clear();
            self.shots.clear();
            self.target = Some((rt, brush));
        }
        Ok(())
    }

    pub fn paint(&mut self, hwnd: HWND, width: u32, height: u32, s: &Scene) -> Result<()> {
        self.ensure_target(hwnd, width, height)?;
        if let Some((rt, _)) = &self.target {
            for c in &self.charts {
                if let Picture::Shape(items) = &c.content {
                    self.bitmaps.load(rt, items);
                }
            }
        }
        self.shoot();
        let (rt, brush) = self.target.as_ref().expect("target");
        let r = unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&rgb_f(BG)));
            self.draw(
                rt,
                brush,
                s,
                self.to_dip(width as i32),
                self.to_dip(height as i32),
            );
            rt.EndDraw(None, None)
        };
        if let Err(e) = r {
            self.target = None;
            if e.code() != D2DERR_RECREATE_TARGET {
                return Err(e);
            }
        }
        Ok(())
    }

    /// 座標を変える（`base` に重ねる）。
    fn turn(&self, rt: &ID2D1RenderTarget, m: Matrix3x2) {
        let b = self.base.get();
        let m = Matrix3x2 {
            M11: m.M11 * b.M11 + m.M12 * b.M21,
            M12: m.M11 * b.M12 + m.M12 * b.M22,
            M21: m.M21 * b.M11 + m.M22 * b.M21,
            M22: m.M21 * b.M12 + m.M22 * b.M22,
            M31: m.M31 * b.M11 + m.M32 * b.M21 + b.M31,
            M32: m.M31 * b.M12 + m.M32 * b.M22 + b.M32,
        };
        unsafe { rt.SetTransform(&m) };
    }

    /// 改ページの線（自動の改ページは点線）。
    fn break_lines(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        s: &Scene,
        area: D2D_RECT_F,
    ) {
        for &(row, at, manual) in s.breaks {
            let pos = if row {
                s.rows.iter().find(|r| r.0 == at).map(|r| r.1)
            } else {
                s.cols.iter().find(|c| u64::from(c.0) == at).map(|c| c.1)
            };
            let Some(p) = pos else { continue };
            let (a, b) = if row {
                let y = area.top + p - 0.5;
                ((area.left, y), (area.right, y))
            } else {
                let x = area.left + p - 0.5;
                ((x, area.top), (x, area.bottom))
            };
            unsafe {
                brush.SetColor(&rgb_f(BREAK));
                rt.DrawLine(
                    Vector2 { X: a.0, Y: a.1 },
                    Vector2 { X: b.0, Y: b.1 },
                    brush,
                    1.0,
                    self.dash.as_ref().filter(|_| !manual),
                );
            }
        }
    }

    fn text(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        text: &str,
        fmt: usize,
        r: D2D_RECT_F,
        color: (u8, u8, u8),
    ) {
        self.text_in(rt, brush, text, &self.formats[fmt], r, color);
    }

    fn text_in(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        text: &str,
        format: &IDWriteTextFormat,
        r: D2D_RECT_F,
        color: (u8, u8, u8),
    ) {
        if text.is_empty() {
            return;
        }
        let w: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            brush.SetColor(&rgb_f(color));
            rt.DrawText(
                &w,
                format,
                &r,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn fill(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        r: D2D_RECT_F,
        c: (u8, u8, u8),
    ) {
        unsafe {
            brush.SetColor(&rgb_f(c));
            rt.FillRectangle(&r, brush);
        }
    }

    /// 線（`(x0, y0, x1, y1)`、太さ 1）。
    fn line(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        (x0, y0, x1, y1): (f32, f32, f32, f32),
        c: (u8, u8, u8),
    ) {
        unsafe {
            brush.SetColor(&rgb_f(c));
            rt.DrawLine(
                Vector2 { X: x0, Y: y0 },
                Vector2 { X: x1, Y: y1 },
                brush,
                1.0,
                None,
            );
        }
    }

    /// 罫線を 1 本描く。`u` は線の太さの単位、座標はセルの境目（格子の線の右・下の端）。
    fn border(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        u: f32,
        (x0, y0, x1, y1): (f32, f32, f32, f32),
        style: yy_sheet::style::LineStyle,
        c: (u8, u8, u8),
    ) {
        use yy_sheet::style::LineStyle as L;
        let width = match style {
            L::None => return,
            L::Medium
            | L::MediumDashed
            | L::MediumDashDot
            | L::MediumDashDotDot
            | L::SlantDashDot => 2.0,
            L::Thick => 3.0,
            _ => 1.0,
        };
        let stroke = if u < 1.0 { &self.fine } else { &self.strokes }.get(style);
        unsafe {
            brush.SetColor(&rgb_f(c));
            // 太さの分だけ、境目の内側に寄せる（斜めの線は中央）
            let slant = x0 != x1 && y0 != y1;
            let inner = match () {
                _ if slant => 0.0,
                _ if width == 2.0 => -1.0,
                _ => -0.5,
            };
            let offsets: &[f32] = match style {
                L::Double if slant => &[-1.5, 1.5],
                L::Double => &[-1.0, 1.0],
                _ => &[0.0],
            };
            for &d in offsets {
                let d = (d + inner) * u;
                let (dx, dy) = if x0 == x1 { (d, 0.0) } else { (0.0, d) };
                rt.DrawLine(
                    Vector2 {
                        X: x0 + dx,
                        Y: y0 + dy,
                    },
                    Vector2 {
                        X: x1 + dx,
                        Y: y1 + dy,
                    },
                    brush,
                    width * u,
                    stroke,
                );
            }
        }
    }

    fn draw(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        s: &Scene,
        w: f32,
        h: f32,
    ) {
        if s.only_pictures {
            self.draw_charts(rt, brush, &self.charts, rect(0.0, 0.0, w, h));
            return;
        }
        let hh = self.row_h;
        let hw = s.header_w;
        let (top, left, bottom, right) = s.sel;
        // 範囲の見えている部分（行・列の並びの番号）。端が非表示でもよい
        let shown = |(top, left, bottom, right): Range4| -> Option<D2D_RECT_F> {
            let a = s.cols.iter().find(|c| c.0 >= left)?;
            let b = s.cols.iter().rev().find(|c| c.0 <= right)?;
            let c = s.rows.iter().find(|r| r.0 >= top)?;
            let d = s.rows.iter().rev().find(|r| r.0 <= bottom)?;
            (a.0 <= b.0 && c.0 <= d.0)
                .then(|| rect(hw + a.1, hh + c.1, hw + b.1 + b.2, hh + d.1 + d.2))
        };
        let clip = |r: Range4| shown(r);
        // アクティブなセル（結合していればその全体）
        let mut spans = s.panes.iter().flat_map(|p| &p.spans).chain(s.spans);
        let active = spans
            .find(|m| m.contains(s.active.0, s.active.1))
            .map_or((s.active.0, s.active.1, s.active.0, s.active.1), |m| {
                m.range
            });
        // 選択範囲の色は、塗りつぶしが透けて見えるように重ねる
        let tint = &|| {
            let Some(all) = shown(s.sel) else { return };
            let hole = shown(active).unwrap_or(rect(all.left, all.top, all.left, all.top));
            let (l, r) = (hole.left.max(all.left), hole.right.min(all.right));
            let (t, b) = (hole.top.max(all.top), hole.bottom.min(all.bottom));
            unsafe {
                brush.SetColor(&D2D1_COLOR_F {
                    a: SEL_ALPHA,
                    ..rgb_f(ACTIVE)
                });
                for r in [
                    rect(all.left, all.top, all.right, t),
                    rect(all.left, b, all.right, all.bottom),
                    rect(all.left, t, l, b),
                    rect(r, t, all.right, b),
                ] {
                    if r.right > r.left && r.bottom > r.top {
                        rt.FillRectangle(&r, brush);
                    }
                }
            }
        };
        if s.panes.is_empty() {
            self.cells(rt, brush, s, (hw, hh), tint);
        }
        for p in s.panes {
            let (rows, cols) = (&s.rows[p.rows.clone()], &s.cols[p.cols.clone()]);
            let (Some(top), Some(left)) = (rows.first(), cols.first()) else {
                continue;
            };
            let (r, b) = (rows[rows.len() - 1], cols[cols.len() - 1]);
            let area = rect(
                hw + left.1,
                hh + top.1,
                hw + b.1 + b.2 + 1.0,
                hh + r.1 + r.2 + 1.0,
            );
            let one = Scene {
                rows,
                cols,
                cells: &p.cells,
                spans: &p.spans,
                outside: &p.outside,
                ..*s
            };
            unsafe { rt.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED) };
            self.cells(rt, brush, &one, (hw, hh), tint);
            unsafe { rt.PopAxisAlignedClip() };
        }
        // 見出し
        self.fill(rt, brush, rect(0.0, 0.0, w, hh), HEAD_BG);
        self.fill(rt, brush, rect(0.0, 0.0, hw, h), HEAD_BG);
        let bw = self.button_w();
        for &(col, x, cw) in s.cols {
            let r = rect(hw + x, 0.0, hw + x + cw, hh);
            let on = (left..=right).contains(&col);
            if on {
                self.fill(rt, brush, r, HEAD_SEL_BG);
            }
            let button = s.buttons.iter().find(|b| b.0 == col).map(|b| b.1);
            let mut tr = r;
            if let Some(b) = button
                && cw > bw * 2.0
            {
                tr.right -= bw + 2.0;
                let br = rect(r.right - bw - 2.0, 2.0, r.right - 2.0, hh - 2.0);
                let active = b.filtered || b.sorted.is_some();
                self.fill(rt, brush, br, if active { BUTTON_ON_BG } else { BUTTON_BG });
                unsafe {
                    brush.SetColor(&rgb_f(GRID));
                    rt.DrawRectangle(&br, brush, 1.0, None);
                }
                let glyph = match (b.filtered, b.sorted) {
                    (_, Some(false)) => "↑",
                    (_, Some(true)) => "↓",
                    _ => "▼",
                };
                self.text(rt, brush, glyph, 3, br, if active { BG } else { HEAD_FG });
            }
            let head_fg = if on { HEAD_SEL_FG } else { HEAD_FG };
            match s.col_types.iter().find(|t| t.0 == col) {
                Some((_, ty)) => {
                    // 列の名前を左に、型をその右に（入らなければ切る）
                    let name = yy_sheet::col_name(col);
                    let name_w = self.char_w * name.len() as f32 + 8.0;
                    self.text(
                        rt,
                        brush,
                        &name,
                        0,
                        rect(tr.left + 4.0, tr.top, tr.right, tr.bottom),
                        head_fg,
                    );
                    self.text(
                        rt,
                        brush,
                        ty,
                        0,
                        rect(tr.left + 4.0 + name_w, tr.top, tr.right - 2.0, tr.bottom),
                        if on { HEAD_SEL_FG } else { TYPE_FG },
                    );
                }
                None => self.text(rt, brush, &yy_sheet::col_name(col), 3, tr, head_fg),
            }
            self.line(rt, brush, (r.right - 0.5, 0.0, r.right - 0.5, hh), GRID);
        }
        for (ri, &(row, y, rh)) in s.rows.iter().enumerate() {
            let r = rect(0.0, hh + y, hw, hh + y + rh);
            let on = (top..=bottom).contains(&row);
            if on {
                self.fill(rt, brush, r, HEAD_SEL_BG);
            }
            let (label, in_view) = s.row_labels.get(ri).copied().unwrap_or((row + 1, false));
            self.text(
                rt,
                brush,
                &label.to_string(),
                3,
                r,
                if on {
                    HEAD_SEL_FG
                } else if in_view {
                    VIEW_ROW_FG
                } else {
                    HEAD_FG
                },
            );
            self.line(rt, brush, (0.0, r.bottom - 0.5, hw, r.bottom - 0.5), GRID);
        }
        self.line(rt, brush, (0.0, hh - 0.5, w, hh - 0.5), GRID);
        self.line(rt, brush, (hw - 0.5, 0.0, hw - 0.5, h), GRID);
        // 固定した枠の境目
        if s.split.0 > 0.0 {
            let x = hw + s.split.0 - 0.5;
            self.line(rt, brush, (x, 0.0, x, h), FREEZE);
        }
        if s.split.1 > 0.0 {
            let y = hh + s.split.1 - 0.5;
            self.line(rt, brush, (0.0, y, w, y), FREEZE);
        }
        // 選択範囲とアクティブなセルの枠
        // 式の参照の枠
        for &(range, color) in s.marks {
            if let Some(r) = clip(range) {
                unsafe {
                    brush.SetColor(&rgb_f(color));
                    rt.DrawRectangle(&r, brush, 2.0, None);
                }
            }
        }
        if let Some(r) = clip(s.sel) {
            unsafe {
                brush.SetColor(&rgb_f(ACTIVE));
                rt.DrawRectangle(&r, brush, 2.0, None);
            }
        }
        for (range, color) in [(s.clip, ACTIVE), (s.point, ACTIVE), (s.fill, (90, 90, 90))] {
            if let Some(r) = range.and_then(clip) {
                unsafe {
                    brush.SetColor(&rgb_f(color));
                    rt.DrawRectangle(&r, brush, 2.0, self.dash.as_ref());
                }
            }
        }
        // フィルハンドル（選択範囲の右下の角が見えているとき）
        if s.handle
            && let Some(at) = shown(s.sel)
            && s.cols.last().is_some_and(|c| c.0 >= right)
            && s.rows.last().is_some_and(|r| r.0 >= bottom)
        {
            let (cx, cy) = (at.right, at.bottom);
            let d = HANDLE / 2.0;
            self.fill(
                rt,
                brush,
                rect(cx - d - 1.0, cy - d - 1.0, cx + d + 1.0, cy + d + 1.0),
                BG,
            );
            self.fill(rt, brush, rect(cx - d, cy - d, cx + d, cy + d), ACTIVE);
        }
        for (l, t, r, b) in s.fill_button.into_iter().chain(s.pick) {
            let br = rect(l, t, r, b);
            self.fill(rt, brush, br, HEAD_BG);
            unsafe {
                brush.SetColor(&rgb_f(GRID));
                rt.DrawRectangle(&br, brush, 1.0, None);
            }
            self.text(rt, brush, "▼", 3, br, ACTIVE);
        }
        if let Some(a) = shown(active) {
            let r = rect(a.left + 1.0, a.top + 1.0, a.right - 1.0, a.bottom - 1.0);
            unsafe {
                brush.SetColor(&rgb_f(ACTIVE));
                rt.DrawRectangle(&r, brush, 2.0, None);
            }
        }
        self.break_lines(rt, brush, s, rect(hw, hh, w, h));
        self.draw_charts(rt, brush, &self.charts, rect(hw, hh, w, h));
        for t in s.tips {
            let _ = self.tip(rt, brush, t, (w, h));
        }
    }

    /// 説明の枠を描く。
    fn tip(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        t: &Tip,
        (w, h): (f32, f32),
    ) -> Result<()> {
        const PAD: f32 = 6.0;
        /// 中身に合わせるときの幅の上限
        const WIDE: f32 = 300.0;
        let text: Vec<u16> = t.text.encode_utf16().collect();
        unsafe {
            let width = t.size.map_or(WIDE, |s| s.0) - PAD * 2.0;
            let l = self
                .dwrite
                .CreateTextLayout(&text, &self.formats[0], width.max(1.0), 1.0e5)?;
            l.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            let all = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: text.len() as u32,
            };
            l.SetFontSize(self.size_pt * 96.0 / 72.0 * 0.9, all)?;
            l.SetFontWeight(
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: t.bold,
                },
            )?;
            let mut m = DWRITE_TEXT_METRICS::default();
            l.GetMetrics(&mut m)?;
            let (tw, th) = t.size.unwrap_or((
                m.widthIncludingTrailingWhitespace.min(width) + PAD * 2.0 + 1.0,
                m.height + PAD * 2.0,
            ));
            // 決めた位置のもの以外は、画面の中に収める
            let (mut x, mut y) = t.at;
            if t.size.is_none() {
                x = x.min(w - tw - 2.0).max(0.0);
                y = y.min(h - th - 2.0).max(0.0);
            }
            if let Some((fx, fy)) = t.from {
                let to = if fx < x { x } else { x + tw };
                self.line(rt, brush, (fx, fy, to, y), HEAD_FG);
            }
            let r = rect(x, y, x + tw, y + th);
            brush.SetColor(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.15,
            });
            rt.FillRectangle(&rect(x + 2.0, y + 2.0, x + tw + 2.0, y + th + 2.0), brush);
            self.fill(rt, brush, r, t.fill);
            brush.SetColor(&rgb_f(FREEZE));
            rt.DrawRectangle(&r, brush, 1.0, None);
            brush.SetColor(&rgb_f(FG));
            rt.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED);
            rt.DrawTextLayout(
                Vector2 {
                    X: x + PAD,
                    Y: y + PAD,
                },
                &l,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            rt.PopAxisAlignedClip();
        }
        Ok(())
    }

    /// セルの角の、メモの印。
    fn note_mark(&self, rt: &ID2D1RenderTarget, x: f32, y: f32, comment: bool) -> Result<()> {
        const SIZE: f32 = 6.0;
        unsafe {
            let p = self.d2d.CreatePathGeometry()?;
            let sink = p.Open()?;
            sink.BeginFigure(Vector2 { X: x - SIZE, Y: y }, D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(Vector2 { X: x, Y: y });
            sink.AddLine(Vector2 { X: x, Y: y + SIZE });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            let c = if comment { (112, 48, 160) } else { (255, 0, 0) };
            let brush = rt.CreateSolidColorBrush(&rgb_f(c), None)?;
            rt.FillGeometry(&p, &brush, None);
        }
        Ok(())
    }

    /// セルの右下に置く、絞り込みのボタン。
    fn drop_button(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        (x, y, w, h): (f32, f32, f32, f32),
        b: ButtonState,
    ) {
        let bw = self.button_w().min(w);
        let br = rect(
            x + w - bw - 1.0,
            (y + h - bw - 1.0).max(y),
            x + w - 1.0,
            y + h - 1.0,
        );
        let active = b.filtered || b.sorted.is_some();
        self.fill(rt, brush, br, if active { BUTTON_ON_BG } else { BUTTON_BG });
        unsafe {
            brush.SetColor(&rgb_f(GRID));
            rt.DrawRectangle(&br, brush, 1.0, None);
        }
        let glyph = match (b.filtered, b.sorted) {
            (_, Some(false)) => "↑",
            (_, Some(true)) => "↓",
            _ => "▼",
        };
        self.text(rt, brush, glyph, 3, br, if active { BG } else { HEAD_FG });
    }
}

/// これより点の多いグラフは、描いた絵を取っておく。
const SHOT_POINTS: usize = 500;
/// 取っておく絵の大きさの上限（ピクセル）。これより大きいグラフは毎回描く。
const SHOT_SIDE: u32 = 4096;

/// 描いておいたグラフの絵。動かす・スクロールする間は、これを置くだけにする。
struct Shot {
    shapes: Arc<Vec<Shape>>,
    size: (u32, u32),
    rough: bool,
    bitmap: ID2D1Bitmap,
}

fn many_points(shapes: &[Shape]) -> bool {
    let mut n = 0;
    shapes.iter().any(|s| {
        n += match s {
            Shape::Line(p, ..) | Shape::Dotted(p, ..) | Shape::Polygon(p, _) => p.len(),
            _ => 1,
        };
        n > SHOT_POINTS
    })
}

impl GridPainter {
    fn shot_size(&self, (l, t, r, b): (f32, f32, f32, f32)) -> (u32, u32) {
        let px = |v: f32| (v * self.dpi / 96.0).round().max(1.0) as u32;
        (px(r - l), px(b - t))
    }

    fn shot(&self, shapes: &Arc<Vec<Shape>>, at: (f32, f32, f32, f32)) -> Option<&ID2D1Bitmap> {
        let size = self.shot_size(at);
        self.shots
            .iter()
            .find(|s| Arc::ptr_eq(&s.shapes, shapes) && s.size == size && s.rough == self.rough)
            .map(|s| &s.bitmap)
    }

    /// 点の多いグラフの絵を用意する（今出していないグラフのものは捨てる）。
    fn shoot(&mut self) {
        let Some((rt, brush)) = &self.target else {
            return;
        };
        let mut shots = Vec::new();
        for c in &self.charts {
            let Picture::Chart(shapes) = &c.content else {
                continue;
            };
            let size = self.shot_size(c.at);
            let bitmap = match self.shot(shapes, c.at) {
                Some(b) => b.clone(),
                None if size.0.max(size.1) > SHOT_SIDE || !many_points(shapes) => continue,
                None => match self.draw_shot(rt, brush, shapes, size) {
                    Ok(b) => b,
                    // 作れなければ毎回描く
                    Err(_) => continue,
                },
            };
            shots.push(Shot {
                shapes: shapes.clone(),
                size,
                rough: self.rough,
                bitmap,
            });
        }
        self.shots = shots;
    }

    fn draw_shot(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        shapes: &[Shape],
        (width, height): (u32, u32),
    ) -> Result<ID2D1Bitmap> {
        let size = D2D_SIZE_F {
            width: width as f32 * 96.0 / self.dpi,
            height: height as f32 * 96.0 / self.dpi,
        };
        unsafe {
            let to = rt.CreateCompatibleRenderTarget(
                Some(&size),
                Some(&D2D_SIZE_U { width, height }),
                None,
                D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE,
            )?;
            to.BeginDraw();
            to.Clear(Some(&rgb_f(BG)));
            for s in shapes {
                self.shape(&to, brush, (0.0, 0.0), s);
            }
            to.EndDraw(None, None)?;
            to.GetBitmap()
        }
    }

    /// 図を描く（見出しの上には出さない）。
    fn draw_charts(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        charts: &[ChartBox],
        area: D2D_RECT_F,
    ) {
        for c in charts {
            let (l, t, r, b) = c.at;
            let frame = rect(l, t, r, b);
            let own = c.clip.map_or(area, |(l, t, r, b)| rect(l, t, r, b));
            unsafe { rt.PushAxisAlignedClip(&own, D2D1_ANTIALIAS_MODE_ALIASED) };
            let edge = match &c.content {
                Picture::Chart(shapes) => {
                    if let Some(shot) = self.shot(shapes, c.at) {
                        // にじまないよう、画素の境目に置く
                        let snap = |v: f32| self.to_dip(self.to_px(v));
                        let (l, t) = (snap(l), snap(t));
                        unsafe {
                            let size = shot.GetSize();
                            rt.DrawBitmap(
                                shot,
                                Some(&rect(l, t, l + size.width, t + size.height)),
                                1.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                                None,
                            );
                        }
                    } else {
                        self.fill(rt, brush, frame, BG);
                        unsafe { rt.PushAxisAlignedClip(&frame, D2D1_ANTIALIAS_MODE_ALIASED) };
                        for s in shapes.iter() {
                            self.shape(rt, brush, (l, t), s);
                        }
                        unsafe { rt.PopAxisAlignedClip() };
                    }
                    true
                }
                Picture::Shape(items) => {
                    self.items(rt, brush, (l, t), items, self.point());
                    false
                }
            };
            if edge && c.marks.is_none() {
                unsafe {
                    brush.SetColor(&rgb_f(CHART_EDGE));
                    rt.DrawRectangle(&frame, brush, 1.0, None);
                }
            }
            unsafe { rt.PopAxisAlignedClip() };
        }
        // 枠とつまみは、ほかの図に隠れないように一番上に
        unsafe { rt.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED) };
        for c in charts {
            if let Some(m) = &c.marks {
                let edge = matches!(c.content, Picture::Chart(_));
                self.marks(rt, brush, m, if edge { 2.0 } else { 1.0 });
            }
        }
        unsafe { rt.PopAxisAlignedClip() };
    }

    fn marks(&self, rt: &ID2D1RenderTarget, brush: &ID2D1SolidColorBrush, m: &Marks, width: f32) {
        let at = |p: (f32, f32)| Vector2 { X: p.0, Y: p.1 };
        let line = |a, b, w| unsafe { rt.DrawLine(at(a), at(b), brush, w, None) };
        let dot = |p, fill| {
            let e = D2D1_ELLIPSE {
                point: at(p),
                radiusX: CHART_HANDLE / 2.0,
                radiusY: CHART_HANDLE / 2.0,
            };
            unsafe {
                brush.SetColor(&rgb_f(fill));
                rt.FillEllipse(&e, brush);
                brush.SetColor(&rgb_f(ACTIVE));
                rt.DrawEllipse(&e, brush, 1.0, None);
            }
        };
        unsafe { brush.SetColor(&rgb_f(ACTIVE)) };
        for (i, a) in m.outline.iter().enumerate() {
            line(*a, m.outline[(i + 1) % m.outline.len()], width);
        }
        if let Some([a, b]) = m.turn {
            line(a, b, 1.0);
            dot(b, BG);
        }
        m.grips.iter().for_each(|p| dot(*p, BG));
        m.adjust.iter().for_each(|p| dot(*p, (255, 192, 0)));
        m.sites.iter().for_each(|p| dot(*p, (128, 128, 128)));
    }

    fn shape(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        (ox, oy): (f32, f32),
        s: &Shape,
    ) {
        let color = |c: u32| ((c >> 16) as u8, (c >> 8) as u8, c as u8);
        match s {
            Shape::Rect((l, t, r, b), c) => {
                self.fill(rt, brush, rect(ox + l, oy + t, ox + r, oy + b), color(*c))
            }
            Shape::Line(p, w, c) => {
                if let &[a, b] = p.as_slice() {
                    unsafe {
                        brush.SetColor(&rgb_f(color(*c)));
                        rt.DrawLine(
                            Vector2 {
                                X: ox + a.0,
                                Y: oy + a.1,
                            },
                            Vector2 {
                                X: ox + b.0,
                                Y: oy + b.1,
                            },
                            brush,
                            *w,
                            None,
                        );
                    }
                } else if let Ok(g) = self.path(p, (ox, oy), false) {
                    unsafe {
                        brush.SetColor(&rgb_f(color(*c)));
                        rt.DrawGeometry(&g, brush, *w, None);
                    }
                }
            }
            Shape::Dotted(p, w, c) => {
                if let Ok(g) = self.path(p, (ox, oy), false) {
                    unsafe {
                        brush.SetColor(&rgb_f(color(*c)));
                        rt.DrawGeometry(&g, brush, *w, self.round_dot.as_ref());
                    }
                }
            }
            Shape::Polygon(p, c) => {
                if let Ok(g) = self.path(p, (ox, oy), true) {
                    unsafe {
                        brush.SetColor(&rgb_f(color(*c)));
                        // 点の多い形を滑らかに塗るのは遅い
                        let rough = self.rough && p.len() > SHOT_POINTS;
                        if rough {
                            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
                        }
                        rt.FillGeometry(&g, brush, None);
                        if rough {
                            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        }
                    }
                }
            }
            Shape::Dot(x, y, r, c) => unsafe {
                brush.SetColor(&rgb_f(color(*c)));
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2 {
                            X: ox + x,
                            Y: oy + y,
                        },
                        radiusX: *r,
                        radiusY: *r,
                    },
                    brush,
                );
            },
            Shape::Text {
                at: (l, t, r, b),
                text,
                anchor,
                size,
                color: c,
                bold,
            } => {
                if let Some(f) = self.chart_format(*anchor, *size, *bold) {
                    self.text_in(
                        rt,
                        brush,
                        &one_line(text),
                        &f,
                        rect(ox + l, oy + t, ox + r, oy + b),
                        color(*c),
                    );
                }
            }
        }
    }

    /// グラフの文字の書式（`size` は目盛りの文字に対する大きさ）。
    fn chart_format(&self, anchor: Anchor, size: f32, bold: bool) -> Option<IDWriteTextFormat> {
        let (n, align) = match anchor {
            Anchor::Start => (0, DWRITE_TEXT_ALIGNMENT_LEADING),
            Anchor::End => (1, DWRITE_TEXT_ALIGNMENT_TRAILING),
            Anchor::Middle => (2, DWRITE_TEXT_ALIGNMENT_CENTER),
        };
        let key = (n, (size * 1000.0) as u32, bold);
        if let Some(f) = self.chart_text.borrow().get(&key) {
            return Some(f.clone());
        }
        let (family, collection) = self.family();
        let f = unsafe {
            let f = self
                .dwrite
                .CreateTextFormat(
                    &HSTRING::from(family),
                    collection.as_ref(),
                    if bold {
                        DWRITE_FONT_WEIGHT_BOLD
                    } else {
                        DWRITE_FONT_WEIGHT_NORMAL
                    },
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    self.size_pt * 96.0 / 72.0 * CHART_TEXT * size.max(0.01),
                    w!("ja-jp"),
                )
                .ok()?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
            f.SetTextAlignment(align).ok()?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)
                .ok()?;
            f
        };
        let mut all = self.chart_text.borrow_mut();
        if all.len() > 200 {
            all.clear();
        }
        all.insert(key, f.clone());
        Some(f)
    }

    /// 折れ線・多角形の形。
    fn path(
        &self,
        p: &[(f32, f32)],
        (ox, oy): (f32, f32),
        filled: bool,
    ) -> Result<ID2D1PathGeometry> {
        let at = |p: &(f32, f32)| Vector2 {
            X: ox + p.0,
            Y: oy + p.1,
        };
        unsafe {
            let g = self.d2d.CreatePathGeometry()?;
            let sink = g.Open()?;
            if let Some((first, rest)) = p.split_first() {
                let (begin, end) = if filled {
                    (D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED)
                } else {
                    (D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN)
                };
                sink.BeginFigure(at(first), begin);
                let points: Vec<Vector2> = rest.iter().map(at).collect();
                sink.AddLines(&points);
                sink.EndFigure(end);
            }
            sink.Close()?;
            Ok(g)
        }
    }
}

/// 1 行で出すときの文字（改行を ↵ にして、改行の後ろも見えるようにする）。
pub fn one_line(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains(['\n', '\r']) {
        std::borrow::Cow::Owned(text.replace("\r\n", "↵").replace(['\n', '\r'], "↵"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newlines_show_as_marks_on_one_line() {
        assert_eq!(one_line("abc"), "abc");
        assert_eq!(one_line("1行目\n2行目\r\n3行目"), "1行目↵2行目↵3行目");
        assert!(matches!(one_line("abc"), std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn measures_text_width() {
        let p = GridPainter::new("", 11.0, 96).unwrap();
        assert_eq!(p.text_width(""), 0.0);
        let one = p.text_width("abcdef");
        assert!(one > 0.0);
        assert!(p.text_width("abcdefabcdef") > one * 1.5);
        // 改行があれば一番長い行の幅
        let two = p.text_width("abcdef\nab");
        assert!((two - one).abs() < 1.0, "{two} vs {one}");
    }
}

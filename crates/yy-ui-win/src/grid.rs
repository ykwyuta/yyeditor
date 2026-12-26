//! 格子の描画（Direct2D / DirectWrite。15 章 12.1）。
//!
//! 見える範囲のセルだけを描く。列見出し・行番号・罫線・値（表示形式を当てた文字列）・選択範囲・
//! アクティブなセルの枠。

mod objects;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{HSTRING, Result, w};
use windows_numerics::Vector2;

use crate::util::Context;
use yy_sheet::chart::layout::{Anchor, Shape};
use yy_sheet::shape::layout::Item;

/// デバイスが失われた（描き直すときに作り直す）
const D2DERR_RECREATE_TARGET: windows::core::HRESULT =
    windows::core::HRESULT(0x8899000C_u32 as i32);

const BG: (u8, u8, u8) = (255, 255, 255);
const FG: (u8, u8, u8) = (0, 0, 0);
const GRID: (u8, u8, u8) = (218, 220, 224);
const HEAD_BG: (u8, u8, u8) = (243, 243, 243);
const HEAD_FG: (u8, u8, u8) = (68, 68, 68);
const HEAD_SEL_BG: (u8, u8, u8) = (210, 223, 214);
const HEAD_SEL_FG: (u8, u8, u8) = (16, 92, 52);
/// 列見出しの COBOL の型（固定長）
const TYPE_FG: (u8, u8, u8) = (31, 111, 208);
const SEL_FILL: (u8, u8, u8) = (198, 222, 206);
const ACTIVE: (u8, u8, u8) = (33, 115, 70);
const TABLE_HEAD_BG: (u8, u8, u8) = (231, 238, 233);
/// 絞り込み・並べ替えの表示中の行番号
const VIEW_ROW_FG: (u8, u8, u8) = (0, 84, 166);
const BUTTON_BG: (u8, u8, u8) = (252, 252, 252);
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

/// 文字の寄せ方。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Right,
    Center,
}

/// 罫線（種類・色）。
pub type Border = (yy_sheet::style::LineStyle, (u8, u8, u8));

/// 描くセル。
#[derive(Clone, Debug, Default)]
pub struct Cell {
    pub text: String,
    pub align: Align,
    pub color: Option<(u8, u8, u8)>,
    /// 表の見出し（列の名前）
    pub table_head: bool,
    pub fill: Option<(u8, u8, u8)>,
    pub bold: bool,
    pub italic: bool,
    /// 罫線（上・右・下・左）
    pub borders: [Option<Border>; 4],
}

/// 描く内容（位置はすべて DIP、格子の左上が原点）。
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
    /// フィルハンドルを描く
    pub handle: bool,
    /// オートフィル オプションのボタン（DIP。左・上・右・下）
    pub fill_button: Option<(f32, f32, f32, f32)>,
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
    pub content: Picture,
    /// 枠とつまみを出す
    pub selected: bool,
}

/// グラフのつまみの大きさ（DIP）。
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
    /// 左寄せ・右寄せ・中央・見出し（中央）、続けて太字・斜体・太字斜体の左・右・中央
    formats: Vec<IDWriteTextFormat>,
    /// `formats` と同じ並びで、折り返して上から並べるもの（高くした行）
    wrapped: Vec<IDWriteTextFormat>,
    /// 点線・破線
    dot: Option<ID2D1StrokeStyle>,
    dash: Option<ID2D1StrokeStyle>,
    /// 数字 1 文字の幅と行の高さ（DIP）
    pub char_w: f32,
    pub row_h: f32,
    /// 格子の上に置くグラフ（後のものほど上）
    pub charts: Vec<ChartBox>,
    /// グラフの目盛り（左・右・中央）と題名（中央）の文字
    chart_text: Vec<IDWriteTextFormat>,
    bitmaps: objects::Bitmaps,
    target: Option<(ID2D1HwndRenderTarget, ID2D1SolidColorBrush)>,
}

impl GridPainter {
    pub fn new(family: &str, size_pt: f32, dpi: u32) -> Result<GridPainter> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .context("D2D1CreateFactory")?;
            let dwrite: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).context("DWriteCreateFactory")?;
            let fonts = crate::font::collection(&dwrite).ok();
            let mut p = GridPainter {
                d2d,
                dwrite,
                fonts,
                family: family.to_owned(),
                size_pt,
                dpi: dpi.max(96) as f32,
                formats: Vec::new(),
                wrapped: Vec::new(),
                dot: None,
                dash: None,
                char_w: 7.0,
                row_h: 20.0,
                charts: Vec::new(),
                chart_text: Vec::new(),
                bitmaps: Default::default(),
                target: None,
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
        let mut formats = Vec::new();
        let mut wrapped = Vec::new();
        let plain = [
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        ]
        .map(|a| (a, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL));
        let mut all = plain.to_vec();
        for (weight, style) in [
            (DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_NORMAL),
            (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_ITALIC),
            (DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_ITALIC),
        ] {
            for a in [
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            ] {
                all.push((a, weight, style));
            }
        }
        unsafe {
            for (align, weight, style) in all {
                let f = self
                    .dwrite
                    .CreateTextFormat(
                        &family,
                        collection.as_ref(),
                        weight,
                        style,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size_dip,
                        w!("ja-jp"),
                    )
                    .context("CreateTextFormat")?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetTextAlignment(align)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                formats.push(f);
                let g = self
                    .dwrite
                    .CreateTextFormat(
                        &family,
                        collection.as_ref(),
                        weight,
                        style,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size_dip,
                        w!("ja-jp"),
                    )
                    .context("CreateTextFormat")?;
                g.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                g.SetTextAlignment(align)?;
                g.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
                wrapped.push(g);
            }
            let mut chart_text = Vec::new();
            for (align, size) in [
                (DWRITE_TEXT_ALIGNMENT_LEADING, 1.0),
                (DWRITE_TEXT_ALIGNMENT_TRAILING, 1.0),
                (DWRITE_TEXT_ALIGNMENT_CENTER, 1.0),
                (DWRITE_TEXT_ALIGNMENT_CENTER, 14.0 / 9.0),
            ] {
                let f = self
                    .dwrite
                    .CreateTextFormat(
                        &family,
                        collection.as_ref(),
                        DWRITE_FONT_WEIGHT_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size_dip * CHART_TEXT * size,
                        w!("ja-jp"),
                    )
                    .context("CreateTextFormat")?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetTextAlignment(align)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                chart_text.push(f);
            }
            self.chart_text = chart_text;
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
        self.wrapped = wrapped;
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

    /// `text` を幅 `width`（DIP）で折り返したときの行数（改行を含む。空なら 1）。
    pub fn line_count(&self, text: &str, width: f32) -> u32 {
        if text.is_empty() || self.wrapped.is_empty() {
            return 1;
        }
        let w: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout) =
                self.dwrite
                    .CreateTextLayout(&w, &self.wrapped[0], (width - 6.0).max(4.0), 1.0e6)
            else {
                return 1;
            };
            let mut tm = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut tm).is_err() {
                return 1;
            }
            tm.lineCount.max(1)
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

    fn text(
        &self,
        rt: &ID2D1HwndRenderTarget,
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
        rt: &ID2D1HwndRenderTarget,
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
        rt: &ID2D1HwndRenderTarget,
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
        rt: &ID2D1HwndRenderTarget,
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

    /// 罫線を 1 本描く。
    fn border(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        (x0, y0, x1, y1): (f32, f32, f32, f32),
        style: yy_sheet::style::LineStyle,
        c: (u8, u8, u8),
    ) {
        use yy_sheet::style::LineStyle as L;
        let (width, stroke) = match style {
            L::None => return,
            L::Thin | L::Double => (1.0, None),
            L::Medium => (2.0, None),
            L::Thick => (3.0, None),
            L::Dotted => (1.0, self.dot.as_ref()),
            L::Dashed => (1.0, self.dash.as_ref()),
        };
        unsafe {
            brush.SetColor(&rgb_f(c));
            let horizontal = y0 == y1;
            let offsets: &[f32] = if style == L::Double {
                &[-1.0, 1.0]
            } else {
                &[0.0]
            };
            for &d in offsets {
                let (dx, dy) = if horizontal { (0.0, d) } else { (d, 0.0) };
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
                    width,
                    stroke,
                );
            }
        }
    }

    fn draw(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        s: &Scene,
        w: f32,
        h: f32,
    ) {
        let hh = self.row_h;
        let hw = s.header_w;
        let (top, left, bottom, right) = s.sel;
        let pad = 3.0;
        // セルの背景
        for (ri, &(row, y, rh)) in s.rows.iter().enumerate() {
            for (ci, &(col, x, cw)) in s.cols.iter().enumerate() {
                let r = rect(hw + x, hh + y, hw + x + cw, hh + y + rh);
                let selected = (top..=bottom).contains(&row) && (left..=right).contains(&col);
                let cell = s.cells.get(ri).and_then(|v| v.get(ci));
                if selected && (row, col) != s.active {
                    self.fill(rt, brush, r, SEL_FILL);
                } else if let Some(f) = cell.and_then(|c| c.fill) {
                    self.fill(rt, brush, r, f);
                } else if cell.is_some_and(|c| c.table_head) {
                    self.fill(rt, brush, r, TABLE_HEAD_BG);
                }
            }
        }
        // 罫線（格子）。文字の下に引く（はみ出した文字が線で切れて見えないように）
        for &(_, x, cw) in s.cols {
            self.line(
                rt,
                brush,
                (hw + x + cw - 0.5, hh, hw + x + cw - 0.5, h),
                GRID,
            );
        }
        for &(_, y, rh) in s.rows {
            self.line(
                rt,
                brush,
                (hw, hh + y + rh - 0.5, w, hh + y + rh - 0.5),
                GRID,
            );
        }
        // セルの文字。既定の高さの行は 1 行で出し、左寄せの長い文字は右の空のセルへはみ出させる
        // （Excel と同じ）。高くした行は、セルの幅で折り返して上から並べる
        for (ri, &(row, y, rh)) in s.rows.iter().enumerate() {
            let tall = rh > hh * 1.2;
            let line = s.cells.get(ri);
            for (ci, &(col, x, cw)) in s.cols.iter().enumerate() {
                let Some(c) = line.and_then(|v| v.get(ci)) else {
                    continue;
                };
                if c.text.is_empty() || (s.editing && (row, col) == s.active) {
                    continue;
                }
                let a = match c.align {
                    Align::Left => 0,
                    Align::Right => 1,
                    Align::Center => 2,
                };
                let fmt = match (c.bold, c.italic) {
                    (false, false) => a,
                    (true, false) => 4 + a,
                    (false, true) => 7 + a,
                    (true, true) => 10 + a,
                };
                let color = c.color.unwrap_or(FG);
                if tall {
                    let r = rect(
                        hw + x + pad,
                        hh + y + 2.0,
                        hw + x + cw - pad,
                        hh + y + rh - 1.0,
                    );
                    self.text_in(rt, brush, &c.text, &self.wrapped[fmt], r, color);
                    continue;
                }
                // 右の空のセルの分だけ広げる（編集中のセルの上には出さない）
                let mut right_edge = hw + x + cw;
                if c.align == Align::Left {
                    for (k, &(col2, x2, cw2)) in s.cols.iter().enumerate().skip(ci + 1) {
                        let empty = line
                            .and_then(|v| v.get(k))
                            .is_none_or(|n| n.text.is_empty());
                        if !empty || (s.editing && (row, col2) == s.active) {
                            break;
                        }
                        right_edge = hw + x2 + cw2;
                    }
                }
                let text = one_line(&c.text);
                self.text(
                    rt,
                    brush,
                    &text,
                    fmt,
                    rect(hw + x + pad, hh + y, right_edge - pad, hh + y + rh),
                    color,
                );
            }
        }
        // セルの罫線（重なる辺は太い線を後に描いて勝たせる）
        let mut lines = Vec::new();
        for (ri, &(_, y, rh)) in s.rows.iter().enumerate() {
            for (ci, &(_, x, cw)) in s.cols.iter().enumerate() {
                let Some(c) = s.cells.get(ri).and_then(|v| v.get(ci)) else {
                    continue;
                };
                let (l, t, r, b) = (
                    hw + x - 0.5,
                    hh + y - 0.5,
                    hw + x + cw - 0.5,
                    hh + y + rh - 0.5,
                );
                let edges = [(l, t, r, t), (r, t, r, b), (l, b, r, b), (l, t, l, b)];
                for (side, e) in edges.into_iter().enumerate() {
                    if let Some(bd) = c.borders[side] {
                        lines.push((bd.0.weight(), e, bd));
                    }
                }
            }
        }
        lines.sort_by_key(|l| l.0);
        for (_, e, (style, color)) in lines {
            self.border(rt, brush, e, style, color);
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
        // 選択範囲とアクティブなセルの枠
        let col_x = |c: u32| s.cols.iter().find(|x| x.0 == c).map(|x| (x.1, x.2));
        let row_y = |r: u64| s.rows.iter().find(|x| x.0 == r).map(|x| (x.1, x.2));
        let first_c = s.cols.first().map(|c| c.0).unwrap_or(0);
        let last_c = s.cols.last().map(|c| c.0).unwrap_or(0);
        let first_r = s.rows.first().map(|r| r.0).unwrap_or(0);
        let last_r = s.rows.last().map(|r| r.0).unwrap_or(0);
        // 範囲の見えている部分の長方形
        let clip = |(top, left, bottom, right): Range4| -> Option<D2D_RECT_F> {
            if !(right >= first_c && left <= last_c && bottom >= first_r && top <= last_r) {
                return None;
            }
            let (Some((lx, _)), Some((rx, rw)), Some((ty, _)), Some((by, bh))) = (
                col_x(left.max(first_c)),
                col_x(right.min(last_c)),
                row_y(top.max(first_r)),
                row_y(bottom.min(last_r)),
            ) else {
                return None;
            };
            Some(rect(hw + lx, hh + ty, hw + rx + rw, hh + by + bh))
        };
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
        for (range, color) in [(s.point, ACTIVE), (s.fill, (90, 90, 90))] {
            if let Some(r) = range.and_then(clip) {
                unsafe {
                    brush.SetColor(&rgb_f(color));
                    rt.DrawRectangle(&r, brush, 2.0, self.dash.as_ref());
                }
            }
        }
        // フィルハンドル（選択範囲の右下の角が見えているとき）
        if s.handle
            && let (Some((rx, rw)), Some((by, bh))) = (col_x(right), row_y(bottom))
        {
            let (cx, cy) = (hw + rx + rw, hh + by + bh);
            let d = HANDLE / 2.0;
            self.fill(
                rt,
                brush,
                rect(cx - d - 1.0, cy - d - 1.0, cx + d + 1.0, cy + d + 1.0),
                BG,
            );
            self.fill(rt, brush, rect(cx - d, cy - d, cx + d, cy + d), ACTIVE);
        }
        if let Some((l, t, r, b)) = s.fill_button {
            let br = rect(l, t, r, b);
            self.fill(rt, brush, br, HEAD_BG);
            unsafe {
                brush.SetColor(&rgb_f(GRID));
                rt.DrawRectangle(&br, brush, 1.0, None);
            }
            self.text(rt, brush, "▼", 3, br, ACTIVE);
        }
        if let (Some((ax, aw)), Some((ay, ah))) = (col_x(s.active.1), row_y(s.active.0)) {
            let r = rect(
                hw + ax + 1.0,
                hh + ay + 1.0,
                hw + ax + aw - 1.0,
                hh + ay + ah - 1.0,
            );
            unsafe {
                brush.SetColor(&rgb_f(ACTIVE));
                rt.DrawRectangle(&r, brush, 2.0, None);
            }
        }
        self.draw_charts(rt, brush, rect(hw, hh, w, h));
    }
}

impl GridPainter {
    /// 図を描く（見出しの上には出さない）。
    fn draw_charts(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        area: D2D_RECT_F,
    ) {
        for c in &self.charts {
            let (l, t, r, b) = c.at;
            let frame = rect(l, t, r, b);
            unsafe { rt.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED) };
            let edge = match &c.content {
                Picture::Chart(shapes) => {
                    self.fill(rt, brush, frame, BG);
                    unsafe { rt.PushAxisAlignedClip(&frame, D2D1_ANTIALIAS_MODE_ALIASED) };
                    for s in shapes.iter() {
                        self.shape(rt, brush, (l, t), s);
                    }
                    unsafe { rt.PopAxisAlignedClip() };
                    true
                }
                Picture::Shape(items) => {
                    self.items(rt, brush, (l, t), items, self.point());
                    false
                }
            };
            if edge || c.selected {
                unsafe {
                    brush.SetColor(&rgb_f(if c.selected { ACTIVE } else { CHART_EDGE }));
                    let w = if c.selected && edge { 2.0 } else { 1.0 };
                    rt.DrawRectangle(&frame, brush, w, None);
                }
            }
            if c.selected {
                let (mx, my) = ((l + r) / 2.0, (t + b) / 2.0);
                let h = CHART_HANDLE / 2.0;
                for (x, y) in [
                    (l, t),
                    (mx, t),
                    (r, t),
                    (l, my),
                    (r, my),
                    (l, b),
                    (mx, b),
                    (r, b),
                ] {
                    let at = rect(x - h, y - h, x + h, y + h);
                    self.fill(rt, brush, at, BG);
                    unsafe {
                        brush.SetColor(&rgb_f(ACTIVE));
                        rt.DrawRectangle(&at, brush, 1.0, None);
                    }
                }
            }
            unsafe { rt.PopAxisAlignedClip() };
        }
    }

    fn shape(
        &self,
        rt: &ID2D1HwndRenderTarget,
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
            Shape::Polygon(p, c) => {
                if let Ok(g) = self.path(p, (ox, oy), true) {
                    unsafe {
                        brush.SetColor(&rgb_f(color(*c)));
                        rt.FillGeometry(&g, brush, None);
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
            } => {
                let a = match anchor {
                    _ if *size > 1.0 => 3,
                    Anchor::Start => 0,
                    Anchor::End => 1,
                    Anchor::Middle => 2,
                };
                self.text_in(
                    rt,
                    brush,
                    &one_line(text),
                    &self.chart_text[a],
                    rect(ox + l, oy + t, ox + r, oy + b),
                    color(*c),
                );
            }
        }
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
    fn counts_wrapped_lines() {
        let p = GridPainter::new("", 11.0, 96).unwrap();
        assert_eq!(p.line_count("", 100.0), 1);
        assert_eq!(p.line_count("短い", 200.0), 1);
        assert_eq!(p.line_count("1\n2\n3", 200.0), 3);
        // 列の幅に入らない文字は折り返す（狭いほど行が増える）
        let long = "あいうえおかきくけこさしすせそたちつてと".repeat(3);
        let wide = p.line_count(&long, 400.0);
        let narrow = p.line_count(&long, 80.0);
        assert!(narrow > wide, "{narrow} > {wide}");
        assert!(wide >= 1);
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

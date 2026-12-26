//! 印刷のページの描画（プレビューとプリンターで同じものを描く）。
//!
//! プリンターへは Direct2D の印刷（文字・線のまま送る）を使う。

use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
use windows::Win32::Storage::Xps::Printing::{
    IPrintDocumentPackageTargetFactory, PrintDocumentPackageTargetFactory,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IStream};
use windows::core::{HSTRING, Interface, Result, w};
use windows_numerics::{Matrix3x2, Vector2};
use yy_sheet::page::Run;

use super::{
    BG, ChartBox, FG, GridPainter, HEAD_BG, HEAD_FG, PLAIN, Pane, Picture, Scene, rect, rgb_f,
};
use crate::util::Context;

/// 罫線・格子の線の太さの単位（0.5 ポイント）。
const PEN: f32 = 0.67;

/// 見出し・格子の線の色。
const LINE: (u8, u8, u8) = (128, 128, 128);

/// ページに置く、表の 1 つの部分（印刷タイトルか、本体）。
#[derive(Default)]
pub struct Band {
    /// 紙の上の左上（DIP）
    pub at: (f32, f32),
    /// 出してよい幅・高さ（拡大・縮小する前の DIP）
    pub size: (f32, f32),
    pub rows: Vec<(u64, f32, f32)>,
    pub cols: Vec<(u32, f32, f32)>,
    pub panes: Vec<Pane>,
    /// 図（左上が、表の部分の左上から `row_h` だけ上にある座標）
    pub charts: Vec<ChartBox>,
    /// 行の見出し（番号）・列の見出しを出す
    pub heads: (bool, bool),
}

/// ヘッダーかフッター。
pub struct Heads {
    pub runs: [Vec<Run>; 3],
    /// 左・右の端
    pub sides: (f32, f32),
    /// ヘッダーなら上の端、フッターなら下の端
    pub edge: f32,
    pub footer: bool,
    pub scale: f32,
}

/// 1 ページの中身。
#[derive(Default)]
pub struct PageArt {
    /// 紙の幅・高さ（DIP）
    pub paper: (f32, f32),
    pub scale: f32,
    pub bands: Vec<Band>,
    pub heads: Vec<Heads>,
    /// 行の見出しの幅
    pub head_w: f32,
    pub font: Option<(String, f32)>,
    pub excel: bool,
    pub indent: f32,
    pub grid: bool,
    /// グラフだけのシート
    pub only_pictures: bool,
}

/// プリンター（か PDF のファイル）への 1 つの印刷。
pub struct PrintJob {
    ctx: ID2D1DeviceContext,
    control: ID2D1PrintControl,
    brush: ID2D1SolidColorBrush,
}

fn device() -> Result<ID3D11Device> {
    let mut last = Err(windows::core::Error::empty());
    for kind in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut d = None;
        let r = unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d),
                None,
                None,
            )
        };
        match (r, d) {
            (Ok(()), Some(d)) => return Ok(d),
            (Err(e), _) => last = Err(e),
            _ => {}
        }
    }
    last
}

impl PrintJob {
    /// 始める。`out` があれば、出したものをプリンターでなくそこへ書く。
    pub fn new(
        p: &mut GridPainter,
        printer: &str,
        name: &str,
        out: Option<&IStream>,
        ticket: Option<&IStream>,
    ) -> Result<PrintJob> {
        unsafe {
            let factory: ID2D1Factory1 = p.d2d.cast().context("ID2D1Factory1")?;
            let dxgi: IDXGIDevice = device().context("D3D11CreateDevice")?.cast()?;
            let device = factory.CreateDevice(&dxgi).context("CreateDevice")?;
            let ctx = device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
                .context("CreateDeviceContext")?;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                    .context("WICImagingFactory")?;
            let makes: IPrintDocumentPackageTargetFactory = CoCreateInstance(
                &PrintDocumentPackageTargetFactory,
                None,
                CLSCTX_INPROC_SERVER,
            )
            .context("PrintDocumentPackageTargetFactory")?;
            let target = makes
                .CreateDocumentPackageTargetForPrintJob(
                    &HSTRING::from(printer),
                    &HSTRING::from(name),
                    out,
                    ticket,
                )
                .context("プリンターを開けません")?;
            let props = D2D1_PRINT_CONTROL_PROPERTIES {
                fontSubset: D2D1_PRINT_FONT_SUBSET_MODE_DEFAULT,
                rasterDPI: 300.0,
                colorSpace: D2D1_COLOR_SPACE_SRGB,
            };
            let control = device
                .CreatePrintControl(&wic, &target, Some(&props))
                .context("CreatePrintControl")?;
            let brush = ctx.CreateSolidColorBrush(&rgb_f(FG), None)?;
            // 画像は、描く先ごとに作る
            p.bitmaps.clear();
            p.target = None;
            Ok(PrintJob {
                ctx,
                control,
                brush,
            })
        }
    }

    pub fn page(
        &mut self,
        p: &mut GridPainter,
        art: &PageArt,
        ticket: Option<&IStream>,
    ) -> Result<()> {
        p.load_page(&self.ctx, art);
        unsafe {
            let list = self.ctx.CreateCommandList()?;
            self.ctx.SetTarget(&list);
            self.ctx.BeginDraw();
            p.draw_page(&self.ctx, &self.brush, art, PLAIN);
            self.ctx.EndDraw(None, None).context("ページを描けません")?;
            self.ctx.SetTarget(None);
            list.Close()?;
            let size = D2D_SIZE_F {
                width: art.paper.0,
                height: art.paper.1,
            };
            self.control
                .AddPage(&list, size, ticket, None, None)
                .context("ページを送れません")
        }
    }

    pub fn finish(self, p: &mut GridPainter) -> Result<()> {
        p.bitmaps.clear();
        unsafe { self.control.Close().context("印刷を終えられません") }
    }
}

impl GridPainter {
    /// ウィンドウが変わったので、描く先を作り直す。
    pub fn forget_target(&mut self) {
        self.target = None;
        self.bitmaps.clear();
    }

    fn load_page(&mut self, rt: &ID2D1RenderTarget, art: &PageArt) {
        for c in art.bands.iter().flat_map(|b| &b.charts) {
            if let Picture::Shape(items) = &c.content {
                self.bitmaps.load(rt, items);
            }
        }
    }

    /// プレビュー: ウィンドウの `at` の位置に `zoom` 倍でページを描く。
    pub fn paint_page(
        &mut self,
        hwnd: HWND,
        size: (u32, u32),
        art: Option<&PageArt>,
        at: (f32, f32),
        zoom: f32,
    ) -> Result<()> {
        self.ensure_target(hwnd, size.0, size.1)?;
        let Some((rt, brush)) = self.target.clone() else {
            return Ok(());
        };
        if let Some(a) = art {
            self.load_page(&rt, a);
        }
        let r = unsafe {
            rt.BeginDraw();
            rt.SetTransform(&PLAIN);
            rt.Clear(Some(&rgb_f((128, 128, 128))));
            if let Some(a) = art {
                let (w, h) = (a.paper.0 * zoom, a.paper.1 * zoom);
                let page = rect(at.0, at.1, at.0 + w, at.1 + h);
                let shade = rect(
                    page.left + 3.0,
                    page.top + 3.0,
                    page.right + 3.0,
                    page.bottom + 3.0,
                );
                self.fill(&rt, &brush, shade, (90, 90, 90));
                self.fill(&rt, &brush, page, BG);
                rt.PushAxisAlignedClip(&page, D2D1_ANTIALIAS_MODE_ALIASED);
                let view = Matrix3x2 {
                    M11: zoom,
                    M22: zoom,
                    M31: at.0,
                    M32: at.1,
                    ..PLAIN
                };
                self.draw_page(&rt, &brush, a, view);
                rt.PopAxisAlignedClip();
            }
            rt.EndDraw(None, None)
        };
        if r.is_err() {
            self.target = None;
        }
        r
    }

    /// ページを描く。`view` は紙の座標の変換。
    fn draw_page(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        art: &PageArt,
        view: Matrix3x2,
    ) {
        let place = |at: (f32, f32), scale: f32| Matrix3x2 {
            M11: scale * view.M11,
            M12: 0.0,
            M21: 0.0,
            M22: scale * view.M22,
            M31: at.0 * view.M11 + view.M31,
            M32: at.1 * view.M22 + view.M32,
        };
        for b in &art.bands {
            // 図は、画面と同じく列の見出しの分だけ下にずれた座標を持つ
            let lift = if art.only_pictures { 0.0 } else { self.row_h };
            self.base
                .set(place((b.at.0, b.at.1 - lift * art.scale), art.scale));
            self.turn(rt, PLAIN);
            let area = rect(-1.0, lift - 1.0, b.size.0 + 1.0, lift + b.size.1 + 1.0);
            unsafe { rt.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED) };
            if !art.only_pictures {
                self.band(rt, brush, art, b);
            }
            if art.grid && !art.only_pictures {
                // 左と上の端の線（ほかはセルの右・下に引いてある）
                let (w, h) = (
                    b.cols.last().map_or(0.0, |c| c.1 + c.2),
                    b.rows.last().map_or(0.0, |r| r.1 + r.2),
                );
                self.fill(rt, brush, rect(-PEN, lift, 0.0, lift + h), LINE);
                self.fill(rt, brush, rect(-PEN, lift - PEN, w, lift), LINE);
            }
            self.draw_charts(rt, brush, &b.charts, area);
            unsafe { rt.PopAxisAlignedClip() };
            if b.heads != (false, false) {
                self.band_heads(rt, brush, art, b);
            }
        }
        self.base.set(view);
        self.turn(rt, PLAIN);
        for h in &art.heads {
            let _ = self.page_heads(rt, brush, art, h);
        }
        self.base.set(PLAIN);
        self.turn(rt, PLAIN);
    }

    fn band(&self, rt: &ID2D1RenderTarget, brush: &ID2D1SolidColorBrush, art: &PageArt, b: &Band) {
        for p in &b.panes {
            let s = Scene {
                rows: &b.rows[p.rows.clone()],
                cols: &b.cols[p.cols.clone()],
                cells: &p.cells,
                spans: &p.spans,
                outside: &p.outside,
                // アクティブなセルの中身も描く
                editing: false,
                excel: art.excel,
                font: art.font.as_ref().map(|f| (f.0.as_str(), f.1)),
                indent: art.indent,
                no_grid: !art.grid,
                pen: PEN,
                ..Scene::default()
            };
            self.cells(rt, brush, &s, (0.0, self.row_h), || {});
        }
    }

    /// 行・列の見出し（部分の左と上の外に置く）。
    fn band_heads(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        art: &PageArt,
        b: &Band,
    ) {
        let top = self.row_h;
        let one = |r: D2D_RECT_F, text: &str| {
            self.fill(rt, brush, r, HEAD_BG);
            self.text(rt, brush, text, 3, r, HEAD_FG);
            unsafe {
                brush.SetColor(&rgb_f(LINE));
                rt.DrawRectangle(&r, brush, PEN, None);
            }
        };
        if b.heads.0 {
            for &(row, y, h) in &b.rows {
                let r = rect(-art.head_w, top + y, 0.0, top + y + h);
                one(r, &(row + 1).to_string());
            }
        }
        if b.heads.1 {
            for &(col, x, w) in &b.cols {
                one(rect(x, 0.0, x + w, top), &yy_sheet::col_name(col));
            }
        }
    }

    fn page_heads(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        art: &PageArt,
        h: &Heads,
    ) -> Result<()> {
        let (family, size) = match &art.font {
            Some((n, z)) if !n.is_empty() => (n.clone(), *z),
            f => (self.family().0, f.as_ref().map_or(11.0, |f| f.1)),
        };
        let point = 96.0 / 72.0 * h.scale;
        for (i, runs) in h.runs.iter().enumerate() {
            if runs.is_empty() {
                continue;
            }
            let text: Vec<u16> = runs.iter().flat_map(|r| r.text.encode_utf16()).collect();
            unsafe {
                let format = self.dwrite.CreateTextFormat(
                    &HSTRING::from(&family),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size * point,
                    w!("ja-jp"),
                )?;
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                format.SetTextAlignment(
                    [
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                    ][i],
                )?;
                let width = (h.sides.1 - h.sides.0).max(1.0);
                let l = self.dwrite.CreateTextLayout(&text, &format, width, 1.0e5)?;
                let mut at = 0;
                for r in runs {
                    let n = r.text.encode_utf16().count() as u32;
                    let range = DWRITE_TEXT_RANGE {
                        startPosition: at,
                        length: n,
                    };
                    at += n;
                    if let Some(f) = &r.font {
                        l.SetFontFamilyName(&HSTRING::from(f), range)?;
                    }
                    let small = if r.script != 0 { 0.66 } else { 1.0 };
                    l.SetFontSize(r.size.unwrap_or(size) * point * small, range)?;
                    if r.bold {
                        l.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range)?;
                    }
                    if r.italic {
                        l.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range)?;
                    }
                    l.SetUnderline(r.underline, range)?;
                    l.SetStrikethrough(r.strike, range)?;
                    if r.color != 0 {
                        let c = r.color;
                        let c = ((c >> 16) as u8, (c >> 8) as u8, c as u8);
                        l.SetDrawingEffect(&rt.CreateSolidColorBrush(&rgb_f(c), None)?, range)?;
                    }
                }
                let mut m = DWRITE_TEXT_METRICS::default();
                l.GetMetrics(&mut m)?;
                let y = if h.footer { h.edge - m.height } else { h.edge };
                brush.SetColor(&rgb_f(FG));
                let at = Vector2 { X: h.sides.0, Y: y };
                rt.DrawTextLayout(at, &l, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Ok(())
    }
}

//! 格子の上の図形・線・画像の描画。

use std::collections::HashMap;
use std::sync::Arc;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{HSTRING, Result, w};
use windows_numerics::{Matrix3x2, Vector2};
use yy_sheet::shape::layout::{Item, Matrix};
use yy_sheet::shape::{Body, Dash, Media, Para};

use super::{GridPainter, rect};

/// 画像を持つ大きさ（長い辺のピクセル）と、合計の上限。
const MAX_SIDE: u32 = 2048;
const MAX_BYTES: usize = 256 << 20;
/// これより大きい画像は開かない（画素の数）。
const MAX_PIXELS: u64 = 400_000_000;

/// 画面用に開いた画像（開けなかったものは `None`）。
#[derive(Default)]
pub(super) struct Bitmaps {
    /// 画像は消えないよう一緒に持つ（番地を鍵にするため）
    list: HashMap<*const Media, (Arc<Media>, Option<ID2D1Bitmap>)>,
    bytes: usize,
}

impl Bitmaps {
    pub(super) fn clear(&mut self) {
        self.list.clear();
        self.bytes = 0;
    }

    /// 描く前に開いておく。
    pub(super) fn load(&mut self, rt: &ID2D1RenderTarget, items: &[Item]) {
        for i in items {
            let Item::Image { media, .. } = i else {
                continue;
            };
            let key = Arc::as_ptr(media);
            if self.list.contains_key(&key) {
                continue;
            }
            let b = open(rt, media).ok();
            let size = b.as_ref().map_or(0, |b| {
                let s = unsafe { b.GetPixelSize() };
                s.width as usize * s.height as usize * 4
            });
            if self.bytes + size > MAX_BYTES {
                self.clear();
            }
            self.bytes += size;
            self.list.insert(key, (media.clone(), b));
        }
    }

    fn get(&self, m: &Arc<Media>) -> Option<&ID2D1Bitmap> {
        self.list.get(&Arc::as_ptr(m))?.1.as_ref()
    }
}

fn pixel_format() -> D2D1_BITMAP_PROPERTIES {
    D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    }
}

/// 縮めた大きさ。
fn fit(w: u32, h: u32) -> (u32, u32) {
    let k = f64::from(MAX_SIDE) / f64::from(w.max(h).max(1));
    if k >= 1.0 {
        return (w.max(1), h.max(1));
    }
    let f = |v: u32| ((f64::from(v) * k).round() as u32).max(1);
    (f(w), f(h))
}

fn open(rt: &ID2D1RenderTarget, m: &Media) -> Result<ID2D1Bitmap> {
    if matches!(m.ext.as_str(), "emf" | "wmf") {
        return metafile(rt, m);
    }
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = wic.CreateStream()?;
        stream.InitializeFromMemory(&m.bytes)?;
        let decoder =
            wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_FAIL,
            ));
        }
        let (tw, th) = fit(w, h);
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&frame, tw, th, WICBitmapInterpolationModeFant)?;
        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        rt.CreateBitmapFromWicBitmap(&conv, Some(&pixel_format()))
    }
}

/// `METAFILEPICT`（windows クレートにこの関数がないので、ここで宣言する）。
#[repr(C)]
struct WmfSize {
    mode: i32,
    width: i32,
    height: i32,
    handle: *const std::ffi::c_void,
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn SetWinMetaFileBits(
        size: u32,
        bits: *const u8,
        dc: HDC,
        pict: *const WmfSize,
    ) -> HENHMETAFILE;
}

/// 置き場所付きの WMF の大きさ（0.01 ミリ）。
fn wmf_size(b: &[u8]) -> Option<WmfSize> {
    let v = |i: usize| Some(i32::from(i16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?])));
    let inch = v(14)?.max(1);
    let side = |a: i32, b: i32| ((b - a).abs().max(1) * 2540 / inch).max(1);
    Some(WmfSize {
        // MM_ANISOTROPIC
        mode: 8,
        width: side(v(6)?, v(10)?),
        height: side(v(8)?, v(12)?),
        handle: std::ptr::null(),
    })
}

/// Windows のメタファイルを、画素にして開く。
fn metafile(rt: &ID2D1RenderTarget, m: &Media) -> Result<ID2D1Bitmap> {
    let fail = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
    // 置き場所付きの WMF は、先頭に 22 バイトの見出しがある
    let placed = m.ext == "wmf" && m.bytes.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A]);
    let body = if placed {
        m.bytes.get(22..).ok_or_else(fail)?
    } else {
        &m.bytes[..]
    };
    unsafe {
        let emf = if m.ext == "wmf" {
            let size = if placed { wmf_size(&m.bytes) } else { None };
            let size = size.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
            SetWinMetaFileBits(body.len() as u32, body.as_ptr(), HDC::default(), size)
        } else {
            SetEnhMetaFileBits(body)
        };
        if emf.is_invalid() {
            return Err(fail());
        }
        let r = (|| {
            let mut head = ENHMETAHEADER::default();
            let n = std::mem::size_of::<ENHMETAHEADER>() as u32;
            if GetEnhMetaFileHeader(emf, n, Some(&mut head)) == 0 {
                return Err(fail());
            }
            // 枠（0.01 ミリ）の 2 倍の細かさで描く
            let side = |a: i32, b: i32| {
                let v = (i64::from(b) - i64::from(a)).clamp(1, 1_000_000) as f64;
                (v / 2540.0 * 192.0).ceil() as u32
            };
            let f = head.rclFrame;
            let (w, h) = fit(side(f.left, f.right), side(f.top, f.bottom));
            let dc = CreateCompatibleDC(None);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0);
            let r = bmp.and_then(|bmp| {
                let old = SelectObject(dc, bmp.into());
                let len = w as usize * h as usize;
                let area = RECT {
                    left: 0,
                    top: 0,
                    right: w as i32,
                    bottom: h as i32,
                };
                // 白と黒の地に描いて、描かれていない所を透明にする
                let shot = |fill: u8| -> Vec<u8> {
                    std::ptr::write_bytes(bits.cast::<u8>(), fill, len * 4);
                    let _ = PlayEnhMetaFile(dc, emf, &area);
                    let _ = GdiFlush();
                    std::slice::from_raw_parts(bits.cast::<u8>(), len * 4).to_vec()
                };
                let (white, mut black) = (shot(255), shot(0));
                for (b, w) in black
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(white.as_chunks::<4>().0)
                {
                    let clear = (0..3).map(|i| w[i].saturating_sub(b[i])).min().unwrap_or(0);
                    b[3] = 255 - clear;
                    (0..3).for_each(|i| b[i] = b[i].min(b[3]));
                }
                let made = rt.CreateBitmap(
                    D2D_SIZE_U {
                        width: w,
                        height: h,
                    },
                    Some(black.as_ptr().cast()),
                    w * 4,
                    &pixel_format(),
                );
                SelectObject(dc, old);
                let _ = DeleteObject(bmp.into());
                made
            });
            let _ = DeleteDC(dc);
            r
        })();
        let _ = DeleteEnhMetaFile(Some(emf));
        r
    }
}

fn color(c: u32, alpha: f32) -> D2D1_COLOR_F {
    let f = |s: u32| (c >> s & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F {
        r: f(16),
        g: f(8),
        b: f(0),
        a: alpha,
    }
}

fn matrix(m: &Matrix, (ox, oy): (f32, f32)) -> Matrix3x2 {
    Matrix3x2 {
        M11: m.a,
        M12: m.b,
        M21: m.c,
        M22: m.d,
        M31: m.e + ox,
        M32: m.f + oy,
    }
}

const PLAIN: Matrix3x2 = Matrix3x2 {
    M11: 1.0,
    M12: 0.0,
    M21: 0.0,
    M22: 1.0,
    M31: 0.0,
    M32: 0.0,
};

impl GridPainter {
    /// 図形を描く（`at` は図の枠の左上。`zoom` は 1 ポイントの DIP）。
    pub(super) fn items(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        at: (f32, f32),
        items: &[Item],
        zoom: f32,
    ) {
        for i in items {
            // 描けない 1 つがあっても、残りは描く
            let _ = unsafe { self.item(rt, brush, at, i, zoom) };
        }
    }

    unsafe fn item(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        at: (f32, f32),
        item: &Item,
        zoom: f32,
    ) -> Result<()> {
        unsafe {
            match item {
                Item::Fill {
                    paths,
                    color: c,
                    alpha,
                } => {
                    let paths = paths.iter().map(|p| (p.as_slice(), true));
                    let g = self.outline(paths, at, true)?;
                    brush.SetColor(&color(*c, *alpha));
                    rt.FillGeometry(&g, brush, None);
                }
                Item::Line {
                    points,
                    closed,
                    width,
                    color: c,
                    alpha,
                    dash,
                } => {
                    let g = self.outline([(points.as_slice(), *closed)].into_iter(), at, false)?;
                    let style = match dash {
                        Dash::Solid => None,
                        Dash::Dot => self.dot.as_ref(),
                        Dash::Dash => self.dash.as_ref(),
                    };
                    brush.SetColor(&color(*c, *alpha));
                    rt.DrawGeometry(&g, brush, *width, style);
                }
                Item::Chart {
                    at: p,
                    size,
                    shapes,
                    ..
                } => {
                    let (l, t) = (at.0 + p.0, at.1 + p.1);
                    let frame = rect(l, t, l + size.0, t + size.1);
                    self.fill(rt, brush, frame, super::BG);
                    rt.PushAxisAlignedClip(&frame, D2D1_ANTIALIAS_MODE_ALIASED);
                    for s in shapes.iter() {
                        self.shape(rt, brush, (l, t), s);
                    }
                    rt.PopAxisAlignedClip();
                    brush.SetColor(&super::rgb_f(super::CHART_EDGE));
                    rt.DrawRectangle(&frame, brush, 1.0, None);
                }
                Item::Image {
                    media,
                    crop,
                    size,
                    matrix: m,
                    clip,
                } => {
                    let Some(b) = self.bitmaps.get(media) else {
                        return self.missing(rt, brush, at, m, *size);
                    };
                    let s = b.GetSize();
                    let src = rect(
                        s.width * crop.0,
                        s.height * crop.1,
                        s.width * (1.0 - crop.2),
                        s.height * (1.0 - crop.3),
                    );
                    if src.right <= src.left || src.bottom <= src.top {
                        return Ok(());
                    }
                    let (hw, hh) = (size.0 / 2.0, size.1 / 2.0);
                    let turn = matrix(m, at);
                    if clip.is_empty() {
                        rt.SetTransform(&turn);
                        rt.DrawBitmap(
                            b,
                            Some(&rect(-hw, -hh, hw, hh)),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            Some(&src),
                        );
                        rt.SetTransform(&PLAIN);
                        return Ok(());
                    }
                    // 画像を形の中に塗る
                    let (kx, ky) = (
                        size.0 / (src.right - src.left),
                        size.1 / (src.bottom - src.top),
                    );
                    let place = Matrix3x2 {
                        M11: kx,
                        M12: 0.0,
                        M21: 0.0,
                        M22: ky,
                        M31: -hw - src.left * kx,
                        M32: -hh - src.top * ky,
                    };
                    let props = D2D1_BRUSH_PROPERTIES {
                        opacity: 1.0,
                        transform: place * turn,
                    };
                    let fill = rt.CreateBitmapBrush(b, None, Some(&props))?;
                    let paths = clip.iter().map(|p| (p.as_slice(), true));
                    let g = self.outline(paths, at, true)?;
                    rt.FillGeometry(&g, &fill, None);
                }
                Item::Text {
                    body,
                    size,
                    matrix: m,
                } => {
                    rt.SetTransform(&matrix(m, at));
                    let r = self.body(rt, brush, body, *size, zoom);
                    rt.SetTransform(&PLAIN);
                    r?;
                }
            }
        }
        Ok(())
    }

    /// 表示できない画像の代わりの枠。
    fn missing(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        at: (f32, f32),
        m: &Matrix,
        size: (f32, f32),
    ) -> Result<()> {
        let (hw, hh) = (size.0 / 2.0, size.1 / 2.0);
        unsafe {
            rt.SetTransform(&matrix(m, at));
            brush.SetColor(&color(0xF3_F3F3, 1.0));
            rt.FillRectangle(&rect(-hw, -hh, hw, hh), brush);
            brush.SetColor(&color(0xA6_A6A6, 1.0));
            rt.DrawRectangle(&rect(-hw, -hh, hw, hh), brush, 1.0, None);
            for y in [-hh, hh] {
                let (a, b) = (Vector2 { X: -hw, Y: y }, Vector2 { X: hw, Y: -y });
                rt.DrawLine(a, b, brush, 1.0, None);
            }
            rt.SetTransform(&PLAIN);
        }
        Ok(())
    }

    fn outline<'a>(
        &self,
        paths: impl Iterator<Item = (&'a [(f32, f32)], bool)>,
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
            for (p, closed) in paths {
                let Some((first, rest)) = p.split_first() else {
                    continue;
                };
                sink.BeginFigure(
                    at(first),
                    if filled {
                        D2D1_FIGURE_BEGIN_FILLED
                    } else {
                        D2D1_FIGURE_BEGIN_HOLLOW
                    },
                );
                let points: Vec<Vector2> = rest.iter().map(at).collect();
                sink.AddLines(&points);
                sink.EndFigure(if closed {
                    D2D1_FIGURE_END_CLOSED
                } else {
                    D2D1_FIGURE_END_OPEN
                });
            }
            sink.Close()?;
            Ok(g)
        }
    }

    /// 1 つの段落を並べる。`length` は折り返す長さ（`None` なら折り返さない）。
    unsafe fn para(
        &self,
        p: &Para,
        length: f32,
        wrap: bool,
        upright: bool,
        zoom: f32,
    ) -> Result<(IDWriteTextLayout, f32)> {
        // 色は、描くときに文字の範囲ごとに付ける
        let mut text: Vec<u16> = Vec::new();
        let mut ranges = Vec::new();
        for r in &p.runs {
            let start = text.len() as u32;
            text.extend(r.text.encode_utf16());
            ranges.push((
                DWRITE_TEXT_RANGE {
                    startPosition: start,
                    length: text.len() as u32 - start,
                },
                r,
            ));
        }
        let size = |v: f32| (v * zoom).clamp(1.0, 5000.0);
        let first = p.runs.first().map_or(11.0, |r| r.size);
        unsafe {
            let (family, collection) = self.family();
            let f = self.dwrite.CreateTextFormat(
                &HSTRING::from(family),
                collection.as_ref(),
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size(first),
                w!("ja-jp"),
            )?;
            f.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            })?;
            if upright {
                f.SetReadingDirection(DWRITE_READING_DIRECTION_TOP_TO_BOTTOM)?;
                f.SetFlowDirection(DWRITE_FLOW_DIRECTION_RIGHT_TO_LEFT)?;
            }
            f.SetTextAlignment(match p.align {
                1 => DWRITE_TEXT_ALIGNMENT_CENTER,
                2 => DWRITE_TEXT_ALIGNMENT_TRAILING,
                _ => DWRITE_TEXT_ALIGNMENT_LEADING,
            })?;
            let length = length.max(1.0);
            let (lw, lh) = if upright {
                (1.0e5, length)
            } else {
                (length, 1.0e5)
            };
            let l = self.dwrite.CreateTextLayout(&text, &f, lw, lh)?;
            for (at, r) in ranges {
                if at.length == 0 {
                    continue;
                }
                l.SetFontSize(size(r.size), at)?;
                if r.italic {
                    l.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, at)?;
                }
                if r.underline {
                    l.SetUnderline(true, at)?;
                }
                if r.strike {
                    l.SetStrikethrough(true, at)?;
                }
                if !r.font.is_empty() {
                    let (family, weight) = self.named(&r.font);
                    l.SetFontFamilyName(&family, at)?;
                    l.SetFontWeight(weight, at)?;
                }
                if r.bold {
                    l.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, at)?;
                }
            }
            let mut tm = DWRITE_TEXT_METRICS::default();
            l.GetMetrics(&mut tm)?;
            let deep = if upright { tm.width } else { tm.height };
            if upright {
                l.SetMaxWidth(deep)?;
            }
            Ok((l, deep))
        }
    }

    /// 図形の中の文字（原点は範囲の中心）。
    unsafe fn body(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        b: &Body,
        size: (f32, f32),
        zoom: f32,
    ) -> Result<()> {
        let (hw, hh) = (size.0 / 2.0, size.1 / 2.0);
        let i = b.inset;
        let (l, t) = (-hw + i.0 * zoom, -hh + i.1 * zoom);
        let (r, u) = ((hw - i.2 * zoom).max(l), (hh - i.3 * zoom).max(t));
        // 行の並ぶ向きの長さと、行の長さ
        let (depth, length) = if b.upright {
            (r - l, u - t)
        } else {
            (u - t, r - l)
        };
        unsafe {
            let mut list = Vec::new();
            for p in &b.paras {
                list.push((p, self.para(p, length, b.wrap, b.upright, zoom)?));
            }
            let all: f32 = list.iter().map(|x| x.1.1).sum();
            let mut from = match b.anchor {
                1 => (depth - all) / 2.0,
                2 => depth - all,
                _ => 0.0,
            };
            for (p, (layout, deep)) in list {
                let mut start = 0;
                for run in &p.runs {
                    let n = run.text.encode_utf16().count() as u32;
                    if n > 0 {
                        let own = rt.CreateSolidColorBrush(&color(run.color, 1.0), None)?;
                        let range = DWRITE_TEXT_RANGE {
                            startPosition: start,
                            length: n,
                        };
                        layout.SetDrawingEffect(&own, range)?;
                    }
                    start += n;
                }
                let origin = if b.upright {
                    Vector2 {
                        X: r - from - deep,
                        Y: t,
                    }
                } else {
                    Vector2 { X: l, Y: t + from }
                };
                rt.DrawTextLayout(origin, &layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                from += deep;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yy_sheet::shape::Run;

    /// 画素（BGRA）に描く。
    fn draw(items: &[Item], w: u32, h: u32) -> Vec<u8> {
        drawn(w, h, |p, rt, brush| {
            p.bitmaps.load(rt, items);
            unsafe {
                rt.BeginDraw();
                rt.Clear(Some(&color(0xFF_FFFF, 1.0)));
            }
            p.items(rt, brush, (0.0, 0.0), items, 96.0 / 72.0);
        })
    }

    /// `f` が描き始めて描いた画素（BGRA）。
    fn drawn(
        w: u32,
        h: u32,
        f: impl FnOnce(&mut GridPainter, &ID2D1RenderTarget, &ID2D1SolidColorBrush),
    ) -> Vec<u8> {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            );
            let mut p = GridPainter::new("", 11.0, 96).unwrap();
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
            let format = &GUID_WICPixelFormat32bppPBGRA;
            let bmp = wic
                .CreateBitmap(w, h, format, WICBitmapCacheOnDemand)
                .unwrap();
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: pixel_format().pixelFormat,
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let rt = p.d2d.CreateWicBitmapRenderTarget(&bmp, &props).unwrap();
            let brush = rt.CreateSolidColorBrush(&color(0, 1.0), None).unwrap();
            f(&mut p, &rt, &brush);
            rt.EndDraw(None, None).unwrap();
            let mut out = vec![0; (w * h * 4) as usize];
            bmp.CopyPixels(std::ptr::null(), w * 4, &mut out).unwrap();
            out
        }
    }

    fn at(p: &[u8], w: u32, x: u32, y: u32) -> u32 {
        let i = ((y * w + x) * 4) as usize;
        u32::from(p[i + 2]) << 16 | u32::from(p[i + 1]) << 8 | u32::from(p[i])
    }

    fn turn(b: f32, c: f32, a: f32, e: f32, f: f32) -> Matrix {
        Matrix {
            a,
            b,
            c,
            d: a,
            e,
            f,
        }
    }

    /// 左が赤・右が青の BMP。
    fn picture() -> Arc<Media> {
        let mut b = b"BM".to_vec();
        for v in [62u32, 0, 54, 40, 2, 1, 1 | 24 << 16, 0, 8, 0, 0, 0, 0] {
            b.extend(v.to_le_bytes());
        }
        b.extend([0, 0, 255, 255, 0, 0, 0, 0]);
        Arc::new(Media {
            ext: "bmp".into(),
            bytes: b,
        })
    }

    /// 点の多いグラフの絵は、速く描く間も同じ所を塗る。
    #[test]
    fn keeps_a_picture_of_a_chart_with_many_points() {
        use yy_sheet::chart::layout::Shape;
        // 高さ 20 と 40 を行き来する面
        let mut area: Vec<(f32, f32)> = (0..=800)
            .map(|i| (i as f32 / 8.0, if i % 2 == 0 { 20.0 } else { 40.0 }))
            .collect();
        area.extend([(100.0, 80.0), (0.0, 80.0)]);
        let few = vec![(0.0, 0.0), (9.0, 0.0), (9.0, 9.0)];
        assert!(!crate::grid::many_points(&[Shape::Polygon(few, 0)]));
        let shapes = [Shape::Polygon(area, 0x00_8000)];
        assert!(crate::grid::many_points(&shapes));
        for rough in [false, true] {
            let p = drawn(100, 100, |p, rt, brush| unsafe {
                p.rough = rough;
                let shot = p.draw_shot(rt, brush, &shapes, (100, 100)).unwrap();
                rt.BeginDraw();
                rt.DrawBitmap(
                    &shot,
                    None,
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    None,
                );
            });
            let got = [10, 60, 90].map(|y| at(&p, 100, 50, y));
            assert_eq!(got, [0xFF_FFFF, 0x00_8000, 0xFF_FFFF], "{rough}");
        }
    }

    #[test]
    fn draws_fills_with_holes_pictures_and_text() {
        let sq = |a: f32, b: f32| vec![(a, a), (b, a), (b, b), (a, b)];
        let p = draw(
            &[Item::Fill {
                paths: vec![sq(10.0, 90.0), sq(30.0, 70.0)],
                color: 0x00_8000,
                alpha: 1.0,
            }],
            100,
            100,
        );
        assert_eq!(at(&p, 100, 20, 20), 0x00_8000);
        assert_eq!(at(&p, 100, 50, 50), 0xFF_FFFF);
        // 画像: そのまま・90 度・右半分だけ・開けないもの
        let image = |media: Arc<Media>, matrix, crop, clip| {
            let i = Item::Image {
                media,
                crop,
                size: (80.0, 80.0),
                matrix,
                clip,
            };
            draw(&[i], 100, 100)
        };
        let plain = turn(0.0, 0.0, 1.0, 50.0, 50.0);
        let none = (0.0, 0.0, 0.0, 0.0);
        let p = image(picture(), plain, none, Vec::new());
        assert_eq!(
            (at(&p, 100, 15, 50), at(&p, 100, 85, 50)),
            (0xFF_0000, 0xFF)
        );
        let p = image(
            picture(),
            turn(1.0, -1.0, 0.0, 50.0, 50.0),
            none,
            Vec::new(),
        );
        assert_eq!(
            (at(&p, 100, 50, 15), at(&p, 100, 50, 85)),
            (0xFF_0000, 0xFF)
        );
        let clip = vec![vec![(10.0, 10.0), (90.0, 10.0), (90.0, 90.0)]];
        let p = image(picture(), plain, none, clip);
        assert_eq!(
            (at(&p, 100, 20, 80), at(&p, 100, 85, 50)),
            (0xFF_FFFF, 0xFF)
        );
        let bad = Arc::new(Media {
            ext: "png".into(),
            bytes: vec![1, 2, 3],
        });
        assert_eq!(
            at(&image(bad, plain, none, Vec::new()), 100, 50, 20),
            0xF3_F3F3
        );
        // 文字: 右下に寄せる
        let body = |upright| Body {
            paras: vec![Para {
                align: 2,
                runs: vec![Run {
                    text: "字".into(),
                    size: 18.0,
                    bold: true,
                    color: 0xFF_0000,
                    ..Run::default()
                }],
            }],
            anchor: 2,
            wrap: true,
            upright,
            ..Body::default()
        };
        for upright in [false, true] {
            let i = Item::Text {
                body: Arc::new(body(upright)),
                size: (100.0, 100.0),
                matrix: plain,
            };
            let p = draw(&[i], 100, 100);
            let ink = |x0: u32, y0: u32| {
                (y0..y0 + 50)
                    .flat_map(|y| (x0..x0 + 50).map(move |x| (x, y)))
                    .filter(|&(x, y)| at(&p, 100, x, y) & 0xFF < 128)
                    .count()
            };
            // 縦書きの行は右から並ぶので、下寄せは左になる
            let (on, off) = if upright { (0, 50) } else { (50, 0) };
            assert!(ink(on, 50) > 20 && ink(off, 50) == 0, "{upright}");
        }
    }
}

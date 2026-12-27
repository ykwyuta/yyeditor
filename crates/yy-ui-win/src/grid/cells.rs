//! セルの塗りつぶし・データバー・文字・罫線の描画。

use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::core::{HSTRING, Interface, Result, w};
use windows_numerics::{Matrix3x2, Vector2};
use yy_sheet::ruby::{Align, Ruby};
use yy_sheet::style::{Gradient, HAlign, LineStyle, NO_COLOR, Pattern, Script, Underline, VAlign};

use super::{BG, Cell, FG, GRID, GridPainter, PLAIN, Scene, TABLE_HEAD_BG, rect, rgb_f};

/// 上付き・下付きの文字の大きさと、文字の大きさに対するずらす量。
const SCRIPT_SIZE: f32 = 0.66;
const SUPER_UP: f32 = 0.34;
const SUB_DOWN: f32 = 0.1;
/// 折り返さないときの幅。
const WIDE: f32 = 1.0e5;

/// 印刷した格子の線の色。
const PRINT_GRID: (u8, u8, u8) = (128, 128, 128);

/// 左・上・幅・高さ（DIP）。
type Place = (f32, f32, f32, f32);

fn unpack(c: u32) -> (u8, u8, u8) {
    ((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// 1 行の高さ（文字の大きさに対する、基準線の上と下）。Excel と同じく、行間は上下に半分ずつ分ける。
#[derive(Clone, Copy)]
struct Face {
    up: f32,
    down: f32,
    /// 日本語の文字を持つ
    japanese: bool,
}

/// 日本語のないフォントの、日本語の文字の分（游ゴシック）。
const JAPANESE: Face = Face {
    up: 1.1425,
    down: 0.4595,
    japanese: true,
};

/// 作ったフォント（名前・大きさ・太字・斜体ごと）。
#[derive(Default)]
pub(super) struct Fonts {
    formats: std::collections::HashMap<(String, u32, bool, bool), IDWriteTextFormat>,
    /// ファイルにある名前 → 使う名前と太さ
    names: std::collections::HashMap<String, (HSTRING, DWRITE_FONT_WEIGHT)>,
    faces: std::collections::HashMap<String, Option<Face>>,
}

/// 並べた文字。
struct Laid {
    layout: IDWriteTextLayout,
    /// 左上
    at: (f32, f32),
    /// はみ出せる範囲
    clip: D2D_RECT_F,
    /// 回す角度（ラジアン。時計回り）と中心
    turn: Option<(f32, f32, f32)>,
    color: (u8, u8, u8),
    /// （範囲, 色）
    colors: Vec<(DWRITE_TEXT_RANGE, u32)>,
    /// （範囲, 上げる量）。上付き・下付き
    scripts: Vec<(DWRITE_TEXT_RANGE, f32)>,
    /// 下線（範囲・種類）
    lines: Vec<(DWRITE_TEXT_RANGE, Underline)>,
    /// ふりがな（並べた文字と、`layout` の左上からの位置）と、その色
    rubies: Vec<(IDWriteTextLayout, f32, f32)>,
    ruby: Option<u32>,
    /// 会計用の下線の左端と右端（文字列はセルの幅いっぱい）
    wide: Option<(f32, f32)>,
    /// 1 ポイント
    k: f32,
}

/// 出す文字と、元の位置から出す文字の位置への対応。
struct Shown {
    text: Vec<u16>,
    /// 元の UTF-16 の位置 → 出す位置（元の長さ + 1 個）
    map: Vec<u32>,
}

impl Shown {
    fn new(text: &str, keep_lines: bool, mark: bool, stacked: bool) -> Shown {
        let mut out = Shown {
            text: Vec::new(),
            map: Vec::new(),
        };
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            let mut b = [0u16; 2];
            for _ in 0..c.len_utf16() {
                out.map.push(out.text.len() as u32);
            }
            match c {
                '\r' if chars.peek() == Some(&'\n') => {}
                '\r' | '\n' if keep_lines => out.text.push(10),
                '\r' | '\n' if mark => out.text.push(0x21B5),
                '\r' | '\n' => {}
                _ => {
                    out.text.extend_from_slice(c.encode_utf16(&mut b));
                    if stacked && chars.peek().is_some_and(|c| !matches!(c, '\r' | '\n')) {
                        out.text.push(10);
                    }
                }
            }
        }
        out.map.push(out.text.len() as u32);
        out
    }

    fn range(&self, a: u32, b: u32) -> DWRITE_TEXT_RANGE {
        let last = self.map.len() - 1;
        let at = |i: u32| self.map[(i as usize).min(last)];
        DWRITE_TEXT_RANGE {
            startPosition: at(a),
            length: at(b).saturating_sub(at(a)),
        }
    }
}

/// 均等割り付けで間を空けてよい文字か（漢字・かな・全角と空白）。
fn loose(c: u16) -> bool {
    c == 0x20 || c == 0x3000 || (0x2E80..0xD800).contains(&c) || (0xF900..0xFFDC).contains(&c)
}

/// 字の範囲の、初めの行での場所（左・上・幅）。
fn place(l: &IDWriteTextLayout, r: DWRITE_TEXT_RANGE) -> Option<(f32, f32, f32)> {
    if r.length == 0 {
        return None;
    }
    let mut at = [DWRITE_HIT_TEST_METRICS::default(); 16];
    let mut n = 0;
    unsafe {
        l.HitTestTextRange(r.startPosition, r.length, 0.0, 0.0, Some(&mut at), &mut n)
            .ok()?;
    }
    let all = at.get(..n as usize)?;
    let top = all.first()?.top;
    let line = all.iter().filter(|m| (m.top - top).abs() < 0.5);
    let left = line.clone().map(|m| m.left).fold(f32::MAX, f32::min);
    let right = line.map(|m| m.left + m.width).fold(f32::MIN, f32::max);
    Some((left, top, right - left))
}

fn metrics(l: &IDWriteTextLayout) -> DWRITE_TEXT_METRICS {
    let mut tm = DWRITE_TEXT_METRICS::default();
    unsafe {
        let _ = l.GetMetrics(&mut tm);
    }
    tm
}

fn line_metrics(l: &IDWriteTextLayout) -> Vec<DWRITE_LINE_METRICS> {
    let mut n = 0;
    unsafe {
        let _ = l.GetLineMetrics(None, &mut n);
        let mut out = vec![DWRITE_LINE_METRICS::default(); n as usize];
        if l.GetLineMetrics(Some(&mut out), &mut n).is_err() {
            out.clear();
        }
        out
    }
}

impl GridPainter {
    /// 名前のフォントと太さ。
    pub(super) fn named(&self, name: &str) -> (HSTRING, DWRITE_FONT_WEIGHT) {
        if let Some(x) = self.cell_fonts.borrow().names.get(name) {
            return x.clone();
        }
        let exists = |n: &str| unsafe {
            let mut all = None;
            let _ = self.dwrite.GetSystemFontCollection(&mut all, false);
            let (mut at, mut found) = (0, windows::core::BOOL(0));
            all.is_some_and(|c: IDWriteFontCollection| {
                c.FindFamilyName(&HSTRING::from(n), &mut at, &mut found)
                    .is_ok()
                    && found.as_bool()
            })
        };
        // 「游ゴシック Light」などは、太さの違う同じ書体
        let cut = [
            (" Light", DWRITE_FONT_WEIGHT_LIGHT),
            (" Medium", DWRITE_FONT_WEIGHT_MEDIUM),
            (" Semibold", DWRITE_FONT_WEIGHT_SEMI_BOLD),
            (" Demibold", DWRITE_FONT_WEIGHT_DEMI_BOLD),
        ]
        .into_iter()
        .find_map(|(s, w)| Some((name.strip_suffix(s)?, w)));
        let out = if exists(name) {
            (HSTRING::from(name), DWRITE_FONT_WEIGHT_NORMAL)
        } else if let Some((n, w)) = cut.filter(|c| exists(c.0)) {
            (HSTRING::from(n), w)
        } else {
            (HSTRING::from("Yu Gothic UI"), DWRITE_FONT_WEIGHT_NORMAL)
        };
        let mut f = self.cell_fonts.borrow_mut();
        if f.names.len() > 1000 {
            f.names.clear();
        }
        f.names.insert(name.to_owned(), out.clone());
        out
    }

    /// 名前のフォントの 1 行の高さ。
    fn face(&self, name: &str) -> Option<Face> {
        if let Some(f) = self.cell_fonts.borrow().faces.get(name) {
            return *f;
        }
        let (family, weight) = self.named(name);
        let f = unsafe { self.read_face(&family, weight) };
        let mut fonts = self.cell_fonts.borrow_mut();
        if fonts.faces.len() > 1000 {
            fonts.faces.clear();
        }
        fonts.faces.insert(name.to_owned(), f);
        f
    }

    unsafe fn read_face(&self, family: &HSTRING, weight: DWRITE_FONT_WEIGHT) -> Option<Face> {
        unsafe {
            let mut all = None;
            self.dwrite.GetSystemFontCollection(&mut all, false).ok()?;
            let all: IDWriteFontCollection = all?;
            let (mut at, mut found) = (0, windows::core::BOOL(0));
            all.FindFamilyName(family, &mut at, &mut found).ok()?;
            let font = all
                .GetFontFamily(at)
                .ok()?
                .GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)
                .ok()?;
            let face = font.CreateFontFace().ok()?;
            // 表の中の 16 ビットの数
            let read = |tag: &[u8; 4], at: &[usize]| -> Option<Vec<f32>> {
                let (mut data, mut size) = (std::ptr::null_mut(), 0);
                let (mut ctx, mut ok) = (std::ptr::null_mut(), windows::core::BOOL(0));
                face.TryGetFontTable(
                    u32::from_le_bytes(*tag),
                    &mut data,
                    &mut size,
                    &mut ctx,
                    &mut ok,
                )
                .ok()?;
                if !ok.as_bool() || data.is_null() {
                    return None;
                }
                let t = std::slice::from_raw_parts(data.cast::<u8>(), size as usize);
                let v = at
                    .iter()
                    .map(|&i| Some(f32::from(i16::from_be_bytes([*t.get(i)?, *t.get(i + 1)?]))))
                    .collect();
                face.ReleaseFontTable(ctx);
                v
            };
            let em = *read(b"head", &[18])?.first()?;
            let h = read(b"hhea", &[4, 6, 8])?;
            let w = read(b"OS/2", &[74, 76])?;
            if em <= 0.0 || w[0] + w[1] <= 0.0 {
                return None;
            }
            // GDI の行間（tmExternalLeading）
            let gap = (h[2] - ((w[0] + w[1]) - (h[0] - h[1]))).max(0.0);
            Some(Face {
                // 文字の大きさより低い行にはしない
                up: ((w[0] + gap / 2.0) / em).max(1.0),
                down: (w[1] + gap / 2.0) / em,
                japanese: font.HasCharacter(0x3042).is_ok_and(|b| b.as_bool()),
            })
        }
    }

    /// 画面の点の数に丸めた長さ（DIP）。
    pub fn snap(&self, dip: f32) -> f32 {
        let z = self.dpi / 96.0;
        (dip * z).round().max(1.0) / z
    }

    /// 画面の 1 点の長さ（DIP）。Excel の格子の線と罫線は、拡大していても 1〜3 点で描く。
    fn unit(&self, s: &Scene) -> f32 {
        match s.excel {
            _ if s.pen > 0.0 => s.pen,
            true => 96.0 / self.dpi,
            false => 1.0,
        }
    }

    /// セルの文字の 1 行の、基準線の上と下の高さ（DIP）と、下に揃えるときに空ける分。
    fn line_box(&self, s: &Scene, c: &Cell, text: &[u16], scale: f32) -> Option<(f32, f32, f32)> {
        if !s.excel {
            return None;
        }
        let (name, pt) = s.font?;
        let k = self.point() * scale;
        let base = c.font.as_deref().unwrap_or(name);
        let size = c.size.unwrap_or(pt);
        let wide = text.iter().any(|c| loose(*c) && *c != 0x20);
        let (mut up, mut down, mut low) = (0f32, 0f32, 0f32);
        let mut add = |font: &str, pt: f32| -> Option<()> {
            let mut f = self.face(font)?;
            let em = self.snap(pt * k);
            low = low.max(
                if f.japanese {
                    f.down
                } else {
                    f.down.max(JAPANESE.down)
                } * em,
            );
            if wide && !f.japanese {
                f.up = f.up.max(JAPANESE.up);
                f.down = f.down.max(JAPANESE.down);
            }
            up = up.max(f.up * em);
            down = down.max(f.down * em);
            Some(())
        };
        // 文字ごとの書式がすべての文字を覆うときも、セルの書式を含めてよい差に収まる
        add(base, size)?;
        for (_, st) in &c.runs {
            let Some(m) = st.as_ref().map(|s| &s.more) else {
                continue;
            };
            if m.font.is_some() || m.size.is_some() {
                let font = m.font.as_deref().unwrap_or(base);
                add(
                    if font.is_empty() { name } else { font },
                    m.size.filter(|z| *z > 0.0).unwrap_or(size),
                )?;
            }
        }
        let z = self.dpi / 96.0;
        let (up, down) = ((up * z).floor() / z, (down * z).ceil() / z);
        Some((up, down, ((low * z).ceil() / z - down).max(0.0)))
    }

    /// セルの文字の形式（名前が空なら格子のフォント）。
    fn cell_format(
        &self,
        name: &str,
        pt: f32,
        bold: bool,
        italic: bool,
    ) -> Result<IDWriteTextFormat> {
        let size = self.snap(pt * self.point()).clamp(1.0, 2000.0);
        let key = (name.to_owned(), size.to_bits(), bold, italic);
        if let Some(f) = self.cell_fonts.borrow().formats.get(&key) {
            return Ok(f.clone());
        }
        let (family, collection, weight) = if name.is_empty() {
            let (f, c) = self.family();
            (HSTRING::from(f), c, DWRITE_FONT_WEIGHT_NORMAL)
        } else {
            let (f, w) = self.named(name);
            (f, None, w)
        };
        let f = unsafe {
            self.dwrite.CreateTextFormat(
                &family,
                collection.as_ref(),
                if bold {
                    DWRITE_FONT_WEIGHT_BOLD
                } else {
                    weight
                },
                if italic {
                    DWRITE_FONT_STYLE_ITALIC
                } else {
                    DWRITE_FONT_STYLE_NORMAL
                },
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("ja-jp"),
            )?
        };
        let mut fonts = self.cell_fonts.borrow_mut();
        if fonts.formats.len() > 1000 {
            fonts.formats.clear();
        }
        fonts.formats.insert(key, f.clone());
        Ok(f)
    }

    /// 文字を並べる。`width` があれば折り返す。`scale` は縮小の割合。
    fn cell_layout(
        &self,
        s: &Scene,
        c: &Cell,
        t: &Shown,
        width: Option<f32>,
        scale: f32,
    ) -> Result<IDWriteTextLayout> {
        let (name, pt) = s.font.unwrap_or(("", 11.0));
        let pt = c.size.unwrap_or(pt);
        let name = c.font.as_deref().unwrap_or(name);
        let k = self.point() * scale;
        unsafe {
            let f = self.cell_format(name, pt * scale, c.bold, c.italic)?;
            let l =
                self.dwrite
                    .CreateTextLayout(&t.text, &f, width.unwrap_or(WIDE).max(1.0), WIDE)?;
            l.SetWordWrapping(if width.is_some() {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            })?;
            let all = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: t.text.len() as u32,
            };
            if c.underline == Underline::Single {
                l.SetUnderline(true, all)?;
            }
            if c.strike {
                l.SetStrikethrough(true, all)?;
            }
            if c.script != Script::Base {
                l.SetFontSize(self.snap(pt * k * SCRIPT_SIZE), all)?;
            }
            for (i, (from, st)) in c.runs.iter().enumerate() {
                let Some(st) = st else { continue };
                let r = t.range(*from, c.runs.get(i + 1).map_or(u32::MAX, |x| x.0));
                if r.length == 0 {
                    continue;
                }
                let m = &st.more;
                if let Some(n) = m.font.as_deref() {
                    let (family, weight) = if n.is_empty() {
                        self.named(s.font.map_or("", |f| f.0))
                    } else {
                        self.named(n)
                    };
                    l.SetFontFamilyName(&family, r)?;
                    l.SetFontWeight(weight, r)?;
                }
                let script = m.script.unwrap_or(c.script) != Script::Base;
                if m.size.is_some() || m.script.is_some() {
                    let z = m.size.filter(|z| *z > 0.0).unwrap_or(pt);
                    let z = z * k * if script { SCRIPT_SIZE } else { 1.0 };
                    l.SetFontSize(self.snap(z).min(2000.0), r)?;
                }
                if let Some(b) = st.bold {
                    let w = if b {
                        DWRITE_FONT_WEIGHT_BOLD
                    } else {
                        DWRITE_FONT_WEIGHT_NORMAL
                    };
                    l.SetFontWeight(w, r)?;
                }
                if let Some(b) = st.italic {
                    let w = if b {
                        DWRITE_FONT_STYLE_ITALIC
                    } else {
                        DWRITE_FONT_STYLE_NORMAL
                    };
                    l.SetFontStyle(w, r)?;
                }
                if let Some(u) = m.underline {
                    l.SetUnderline(u == Underline::Single, r)?;
                }
                if let Some(b) = m.strike {
                    l.SetStrikethrough(b, r)?;
                }
            }
            if let Some((up, down, _)) = self.line_box(s, c, &t.text, scale) {
                // 大きさの混ざった複数の行は、行ごとの高さに任せる
                let above = c
                    .ruby
                    .as_ref()
                    .map_or(0.0, |r| self.ruby_height(s, r, scale));
                let mixed = c.runs.iter().any(|r| {
                    r.1.as_ref()
                        .is_some_and(|s| s.more.size.is_some() || s.more.font.is_some())
                });
                if !mixed || metrics(&l).lineCount < 2 {
                    let (all, base) = (above + up + down, above + up);
                    l.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, all, base)?;
                }
            }
            Ok(l)
        }
    }

    /// セルの文字を左右の端まで広げる。1 行ごとに間を空ける。`last` でなければ、段落の最後の行は
    /// そのまま（両端揃え）。
    fn spread(&self, l: &IDWriteTextLayout, text: &[u16], width: f32, last: bool) -> Result<()> {
        let one: IDWriteTextLayout1 = l.cast()?;
        let mut from = 0usize;
        let mut plan = Vec::new();
        for m in line_metrics(l) {
            let end = (from + (m.length - m.trailingWhitespaceLength) as usize).min(text.len());
            let line = &text[from.min(end)..end];
            let mut r = DWRITE_TEXT_METRICS::default();
            let mut n = 0;
            let mut hits = [DWRITE_HIT_TEST_METRICS::default(); 1];
            unsafe {
                // 1 行の幅
                if l.HitTestTextRange(
                    from as u32,
                    line.len() as u32,
                    0.0,
                    0.0,
                    Some(&mut hits),
                    &mut n,
                )
                .is_ok()
                {
                    r.width = hits[0].width;
                }
            }
            let gaps: Vec<usize> = (0..line.len().saturating_sub(1))
                .filter(|&i| loose(line[i]) || loose(line[i + 1]))
                .collect();
            let ends = m.newlineLength > 0 || from + m.length as usize >= text.len();
            if r.width > 0.0 && r.width < width && !gaps.is_empty() && (last || !ends) {
                let extra = (width - r.width) / gaps.len() as f32;
                plan.extend(gaps.into_iter().map(|i| (from + i, extra)));
            }
            from += m.length as usize;
        }
        for (i, extra) in plan {
            unsafe {
                one.SetCharacterSpacing(
                    0.0,
                    extra,
                    0.0,
                    DWRITE_TEXT_RANGE {
                        startPosition: i as u32,
                        length: 1,
                    },
                )?;
            }
        }
        Ok(())
    }

    /// セルの文字の置き場所を決める。`free` は左・右へはみ出せる幅。
    fn arrange(
        &self,
        s: &Scene,
        c: &Cell,
        (x, y, w, h): Place,
        free: impl Fn(bool, f32) -> f32,
    ) -> Result<Option<Laid>> {
        if c.text.is_empty() || w <= 0.0 || h <= 0.0 {
            return Ok(None);
        }
        // 1 ピクセル（100%）
        let k = self.size_pt / 11.0;
        let u = self.unit(s);
        let (mut pl, mut pr) = if s.excel {
            // 余白は文字の大きさに比例する
            let z = c.size.or(s.font.map(|f| f.1)).unwrap_or(11.0) / 11.0 * k;
            (2.0 * z, k + 2.0 * z)
        } else {
            (3.0, 3.0)
        };
        let indent = f32::from(c.indent) * s.indent * k;
        let align = match c.align {
            // `*` で埋める文字は、左から並べる
            _ if c.number && c.stretch.is_some_and(|s| s.1 != ' ') => HAlign::Left,
            // インデントは、左・右・均等割り付けだけに効く
            HAlign::General => HAlign::Left,
            a => a,
        };
        match align {
            HAlign::Left => pl += indent,
            HAlign::Right => pr += indent,
            HAlign::Distributed => {
                pl += indent;
                pr += indent;
            }
            _ => {}
        }
        if c.icon.is_some() && align == HAlign::Left && !c.text.is_empty() {
            pl += self.icon_size(s, c) + 2.0 * k;
        }
        let avail = (w - pl - pr).max(1.0);
        let stacked = c.rotation == 255;
        let angle = match c.rotation {
            0 | 255 => 0.0,
            a @ 1..=90 => -f32::from(a),
            a => f32::from(a.min(180)) - 90.0,
        };
        let turned = angle != 0.0;
        let fold = !stacked
            && align != HAlign::Fill
            && !c.number
            && (c.wrap
                || matches!(align, HAlign::Justify | HAlign::Distributed)
                || matches!(c.valign, VAlign::Justify | VAlign::Distributed));
        // 折り返すときは、右の余白を 1 ピクセルだけ使う
        let avail = if fold && s.excel { avail + k } else { avail };
        let mut shown = Shown::new(&c.text, fold, !s.excel, stacked);
        let fold_width = fold.then_some(if turned {
            (h - 2.0 * k).max(1.0)
        } else {
            avail
        });
        let mut l = self.cell_layout(s, c, &shown, fold_width, 1.0)?;
        let mut tm = metrics(&l);
        let long = |tm: &DWRITE_TEXT_METRICS| tm.width.max(tm.widthIncludingTrailingWhitespace);
        if c.number && !turned && !stacked {
            if let Some((at, ch)) = c.stretch {
                // 表示形式の `*`: 文字を繰り返して幅を埋める
                let room = avail - long(&tm);
                let at = shown.map[at.min(shown.map.len() - 1)] as usize;
                if room > 0.0 {
                    let unit = self.width_of(s, c, &ch.to_string())?.max(0.5);
                    let n = (room / unit).floor().min(2000.0) as usize;
                    let fill: Vec<u16> = ch.to_string().repeat(n).encode_utf16().collect();
                    shown.text.splice(at..at, fill);
                    l = self.cell_layout(s, c, &shown, None, 1.0)?;
                    if ch == ' ' && n > 0 {
                        // 端数も埋めて、左右の端に揃える
                        let one: IDWriteTextLayout1 = l.cast()?;
                        let r = DWRITE_TEXT_RANGE {
                            startPosition: (at + n - 1) as u32,
                            length: 1,
                        };
                        let rest = (avail - long(&metrics(&l))).max(0.0);
                        unsafe { one.SetCharacterSpacing(0.0, rest, 0.0, r)? };
                    }
                    tm = metrics(&l);
                }
            }
            // 入らない数値は「#」で埋める（縮小して表示するときを除く）
            if !c.shrink && long(&tm) > w {
                let unit = self.width_of(s, c, "#")?.max(1.0);
                let n = (avail / unit).floor().clamp(1.0, 2000.0) as usize;
                shown = Shown::new(&"#".repeat(n), false, false, false);
                l = self.cell_layout(s, c, &shown, None, 1.0)?;
                tm = metrics(&l);
            }
        }
        if align == HAlign::Fill && !turned && !stacked && tm.width > 0.0 {
            let n = (avail / long(&tm)).floor().clamp(1.0, 2000.0) as usize;
            if n > 1 {
                shown.text = shown.text.repeat(n);
                l = self.cell_layout(s, c, &shown, None, 1.0)?;
                tm = metrics(&l);
            }
        }
        if c.shrink && !fold && !turned && long(&tm) > avail {
            let scale = (avail / long(&tm)).max(0.05);
            l = self.cell_layout(s, c, &shown, None, scale)?;
            tm = metrics(&l);
        }
        if fold && !turned {
            match align {
                HAlign::Distributed => {
                    self.spread(&l, &shown.text, avail, true)?;
                    // 広げられない行（英数字だけ）は中央
                    unsafe { l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)? };
                    tm = metrics(&l);
                }
                HAlign::Justify => {
                    self.spread(&l, &shown.text, avail, false)?;
                    tm = metrics(&l);
                }
                HAlign::Right => unsafe {
                    l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
                },
                HAlign::Center | HAlign::Across => unsafe {
                    l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                },
                _ => {}
            }
        } else if stacked {
            unsafe {
                l.SetMaxWidth(tm.width.max(1.0))?;
                l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            }
        }
        // 縦に広げる（両端揃え・均等割り付け）
        let deep = h - 2.0 * k;
        if matches!(c.valign, VAlign::Justify | VAlign::Distributed)
            && !turned
            && tm.lineCount > 1
            && tm.height < deep
        {
            let lines = line_metrics(&l);
            if let Some(m) = lines.first() {
                let step = (deep - m.height) / (tm.lineCount - 1) as f32;
                unsafe {
                    l.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, step, m.baseline)?;
                }
                tm.height = deep;
            }
        }
        // 文字の範囲の大きさ（折り返すときは、寄せ方を並べ方に任せる）
        let (tw, th) = (if fold && !turned { avail } else { long(&tm) }, tm.height);
        let (bw, bh) = if turned {
            let (sin, cos) = angle.to_radians().sin_cos();
            (
                tw * cos.abs() + th * sin.abs(),
                tw * sin.abs() + th * cos.abs(),
            )
        } else {
            (tw, th)
        };
        let (mut left, mut right) = (x, x + w);
        if c.spill && !fold && !stacked && !c.shrink {
            // 隣の空のセルへはみ出す
            let over = bw - avail;
            if over > 0.0 {
                let (a, b) = match align {
                    HAlign::Right => (over, 0.0),
                    HAlign::Center | HAlign::Across => (over / 2.0, over / 2.0),
                    _ => (0.0, over),
                };
                if a > 0.0 {
                    left -= free(false, a);
                }
                if b > 0.0 {
                    right += free(true, b);
                }
            }
        }
        let bx = match align {
            HAlign::Right => x + w - pr - bw,
            HAlign::Center | HAlign::Across => x + (w - k) / 2.0 - bw / 2.0,
            _ => x + pl,
        };
        let by = match c.valign {
            VAlign::Top | VAlign::Justify | VAlign::Distributed if s.excel => y,
            VAlign::Top | VAlign::Justify => y + k * 0.5,
            VAlign::Bottom if s.excel && !turned => {
                let low = self.line_box(s, c, &shown.text, 1.0).map_or(0.0, |b| b.2);
                // 会計用の下線の分
                let line = matches!(c.underline, Underline::SingleLow | Underline::DoubleLow);
                y + h - u - bh - low - if line { k } else { 0.0 }
            }
            VAlign::Bottom => y + h - k - bh,
            // 入らない文字は、上から見せる
            _ if fold && bh > h => y,
            _ => y + (h - u - bh) / 2.0,
        };
        let (at, turn) = if turned {
            let (cx, cy) = (bx + bw / 2.0, by + bh / 2.0);
            (
                (cx - tw / 2.0, cy - th / 2.0),
                Some((angle.to_radians(), cx, cy)),
            )
        } else {
            ((bx, by), None)
        };
        let all = shown.range(0, u32::MAX);
        let all = DWRITE_TEXT_RANGE {
            length: shown.text.len() as u32,
            ..all
        };
        let em = c.size.or(s.font.map(|f| f.1)).unwrap_or(11.0) * self.point();
        let raise = |v: Script, em: f32| match v {
            Script::Base => 0.0,
            Script::Super => -SUPER_UP * em,
            Script::Sub => SUB_DOWN * em,
        };
        let mut out = Laid {
            layout: l,
            at,
            clip: rect(left, y, right, y + h),
            turn,
            color: c.color.unwrap_or(FG),
            colors: Vec::new(),
            scripts: Vec::new(),
            lines: Vec::new(),
            rubies: Vec::new(),
            ruby: (c.ruby.as_ref()).and_then(|r| r.look.face.as_ref()?.color),
            wide: (c.spill && turn.is_none()).then_some((x + 2.0 * k, x + w - 3.0 * k)),
            k,
        };
        if let Some(r) = c.ruby.as_ref().filter(|_| s.excel && !stacked) {
            out.rubies = self.rubies(s, r, &shown, &out.layout)?;
        }
        if c.script != Script::Base {
            out.scripts.push((all, raise(c.script, em)));
        }
        if !matches!(c.underline, Underline::None | Underline::Single) {
            out.lines.push((all, c.underline));
        }
        for (i, (from, st)) in c.runs.iter().enumerate() {
            let Some(st) = st else { continue };
            let r = shown.range(*from, c.runs.get(i + 1).map_or(u32::MAX, |x| x.0));
            if r.length == 0 {
                continue;
            }
            if let Some(c) = st.color {
                out.colors.push((r, if c == NO_COLOR { 0 } else { c }));
            }
            if let Some(v) = st.more.script.filter(|v| *v != Script::Base) {
                let em = st.more.size.map_or(em, |z| z * self.point());
                out.scripts.push((r, raise(v, em)));
            }
            if let Some(u) = st
                .more
                .underline
                .filter(|u| !matches!(u, Underline::None | Underline::Single))
            {
                out.lines.push((r, u));
            }
        }
        Ok(Some(out))
    }

    fn ruby_face(&self, s: &Scene, r: &Ruby) -> Result<(IDWriteTextFormat, f32)> {
        let f = r.look.face.as_ref();
        let pt = f.map_or(6.0, |f| f.size as f32 / 100.0);
        let base = s.font.map_or("", |f| f.0);
        let name = f.map(|f| &*f.name).filter(|n| !n.is_empty());
        let (bold, italic) = f.map_or((false, false), |f| (f.bold, f.italic));
        let format = self.cell_format(name.unwrap_or(base), pt, bold, italic)?;
        Ok((format, pt))
    }

    /// ふりがなの行の高さ。
    fn ruby_height(&self, s: &Scene, r: &Ruby, scale: f32) -> f32 {
        let name = r.look.face.as_ref().map(|f| &*f.name);
        let name = name.filter(|n| !n.is_empty());
        let pt = r.look.face.as_ref().map_or(6.0, |f| f.size as f32 / 100.0);
        let em = self.snap(pt * self.point() * scale);
        let face = self.face(name.unwrap_or(s.font.map_or("", |f| f.0)));
        face.map_or(em * 1.3, |f| {
            (f.up.max(JAPANESE.up) + f.down.max(JAPANESE.down)) * em
        })
    }

    /// ふりがなを、もとの字の上に並べる（字の並びの左上からの位置）。
    fn rubies(
        &self,
        s: &Scene,
        r: &Ruby,
        shown: &Shown,
        base: &IDWriteTextLayout,
    ) -> Result<Vec<(IDWriteTextLayout, f32, f32)>> {
        let (format, _) = self.ruby_face(s, r)?;
        let high = self.ruby_height(s, r, 1.0);
        let mut list: Vec<(u32, u32, String)> = (r.runs.iter().take(1000))
            .map(|(a, b, t)| (*a, *b, r.convert(t)))
            .collect();
        if r.look.align == Align::Free {
            // かなの部分も含めた、全体の読み
            list = vec![(0, r.text.encode_utf16().count() as u32, r.reading())];
        }
        let mut out = Vec::new();
        for (a, b, t) in list {
            let at = shown.range(a, b);
            let Some((x, y, w)) = place(base, at) else {
                continue;
            };
            let t: Vec<u16> = t.encode_utf16().collect();
            if t.is_empty() {
                continue;
            }
            let l = unsafe { self.dwrite.CreateTextLayout(&t, &format, 1e5, 1e5)? };
            unsafe { l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)? };
            let own = metrics(&l);
            let room = w - own.width;
            let dx = match r.look.align {
                Align::Center => room / 2.0,
                Align::Spread if room > 0.0 => {
                    // 字の両側に、同じだけ空ける
                    let gap = room / t.len() as f32;
                    let one: IDWriteTextLayout1 = l.cast()?;
                    let all = DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: t.len() as u32,
                    };
                    unsafe { one.SetCharacterSpacing(gap / 2.0, gap / 2.0, 0.0, all)? };
                    0.0
                }
                Align::Spread => room / 2.0,
                _ => 0.0,
            };
            out.push((l, (x + dx).max(0.0), y + (high - own.height).min(0.0) / 2.0));
        }
        Ok(out)
    }

    fn width_of(&self, s: &Scene, c: &Cell, text: &str) -> Result<f32> {
        let plain = Cell {
            runs: Vec::new(),
            ..c.clone()
        };
        let l = self.cell_layout(s, &plain, &Shown::new(text, false, false, false), None, 1.0)?;
        Ok(metrics(&l).widthIncludingTrailingWhitespace)
    }

    /// セルの文字の大きさ（幅・高さ。DIP）。`width` があれば折り返す。
    pub fn cell_size(&self, s: &Scene, c: &Cell, width: Option<f32>) -> (f32, f32) {
        let stacked = c.rotation == 255;
        let shown = Shown::new(&c.text, c.wrap && !c.number, !s.excel, stacked);
        let k = self.size_pt / 11.0;
        let width = width
            .filter(|_| c.wrap && !c.number && matches!(c.rotation, 0))
            .map(|w| w - if s.excel { 4.0 } else { 5.0 } * k - f32::from(c.indent) * s.indent * k);
        let Ok(l) = self.cell_layout(s, c, &shown, width, 1.0) else {
            return (0.0, 0.0);
        };
        let tm = metrics(&l);
        let a = match c.rotation {
            0 | 255 => return (tm.widthIncludingTrailingWhitespace, tm.height),
            a @ 1..=90 => f32::from(a),
            a => f32::from(a.min(180)) - 90.0,
        };
        let (sin, cos) = a.to_radians().sin_cos();
        (
            tm.width * cos + tm.height * sin,
            tm.width * sin + tm.height * cos,
        )
    }

    fn icon_size(&self, s: &Scene, c: &Cell) -> f32 {
        c.size.or(s.font.map(|f| f.1)).unwrap_or(11.0) * self.point() * 1.1
    }

    /// 並べた文字を描く。
    fn draw_laid(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        l: &Laid,
    ) -> Result<()> {
        unsafe {
            for (r, c) in &l.colors {
                let own = rt.CreateSolidColorBrush(&rgb_f(unpack(*c)), None)?;
                l.layout.SetDrawingEffect(&own, *r)?;
            }
            rt.PushAxisAlignedClip(&l.clip, D2D1_ANTIALIAS_MODE_ALIASED);
            if let Some((a, cx, cy)) = l.turn {
                let (sin, cos) = a.sin_cos();
                self.turn(
                    rt,
                    Matrix3x2 {
                        M11: cos,
                        M12: sin,
                        M21: -sin,
                        M22: cos,
                        M31: cx - cx * cos + cy * sin,
                        M32: cy - cx * sin - cy * cos,
                    },
                );
            }
            brush.SetColor(&rgb_f(l.color));
            for (r, x, y) in &l.rubies {
                let at = Vector2 {
                    X: l.at.0 + x,
                    Y: l.at.1 + y,
                };
                match l.ruby {
                    Some(c) => {
                        let own = rt.CreateSolidColorBrush(&rgb_f(unpack(c)), None)?;
                        rt.DrawTextLayout(at, r, &own, D2D1_DRAW_TEXT_OPTIONS_NONE);
                    }
                    None => rt.DrawTextLayout(at, r, brush, D2D1_DRAW_TEXT_OPTIONS_NONE),
                }
            }
            let at = |dy: f32| Vector2 {
                X: l.at.0,
                Y: l.at.1 + dy,
            };
            let show = |dy: f32| {
                rt.DrawTextLayout(
                    at(dy),
                    &l.layout,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                )
            };
            if l.scripts.is_empty() {
                show(0.0);
            } else {
                self.draw_scripts(rt, l, &show)?;
            }
            for (r, u) in &l.lines {
                self.under(rt, brush, l, *r, *u);
            }
            self.turn(rt, PLAIN);
            rt.PopAxisAlignedClip();
        }
        Ok(())
    }

    /// 上付き・下付きの混ざった文字: 高さごとに、ほかの文字を透明にして描く。
    unsafe fn draw_scripts(
        &self,
        rt: &ID2D1RenderTarget,
        l: &Laid,
        show: &dyn Fn(f32),
    ) -> Result<()> {
        unsafe {
            let clear = rt.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
            let own = rt.CreateSolidColorBrush(&rgb_f(l.color), None)?;
            let all = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: u32::MAX,
            };
            let paint = |only: Option<&DWRITE_TEXT_RANGE>| -> Result<()> {
                l.layout.SetDrawingEffect(&own, all)?;
                for (r, c) in &l.colors {
                    let b = rt.CreateSolidColorBrush(&rgb_f(unpack(*c)), None)?;
                    l.layout.SetDrawingEffect(&b, *r)?;
                }
                match only {
                    // ほかを消す
                    Some(r) => {
                        for hide in [
                            DWRITE_TEXT_RANGE {
                                startPosition: 0,
                                length: r.startPosition,
                            },
                            DWRITE_TEXT_RANGE {
                                startPosition: r.startPosition + r.length,
                                length: u32::MAX - r.startPosition - r.length,
                            },
                        ] {
                            if hide.length > 0 {
                                l.layout.SetDrawingEffect(&clear, hide)?;
                            }
                        }
                    }
                    None => {
                        for (r, _) in &l.scripts {
                            l.layout.SetDrawingEffect(&clear, *r)?;
                        }
                    }
                }
                Ok(())
            };
            paint(None)?;
            show(0.0);
            for (r, dy) in l.scripts.iter().take(64) {
                paint(Some(r))?;
                show(*dy);
            }
        }
        Ok(())
    }

    /// 二重線・会計用の下線。
    unsafe fn under(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        l: &Laid,
        r: DWRITE_TEXT_RANGE,
        u: Underline,
    ) {
        let mut hits = vec![DWRITE_HIT_TEST_METRICS::default(); 256];
        let mut n = 0;
        unsafe {
            if l.layout
                .HitTestTextRange(
                    r.startPosition,
                    r.length,
                    l.at.0,
                    l.at.1,
                    Some(&mut hits),
                    &mut n,
                )
                .is_err()
            {
                return;
            }
        }
        let lines = line_metrics(&l.layout);
        for hit in hits.iter().take(n as usize) {
            // 行の基準線
            let mut top = l.at.1;
            let mut base = top + hit.height * 0.8;
            for m in &lines {
                if hit.top + hit.height / 2.0 < top + m.height {
                    base = top + m.baseline;
                    break;
                }
                top += m.height;
            }
            let drop: &[f32] = match u {
                Underline::Double => &[1.5, 2.5],
                Underline::SingleLow => &[4.5],
                _ => &[4.5, 5.5],
            };
            let (x0, x1) = l
                .wide
                .filter(|_| u != Underline::Double)
                .unwrap_or((hit.left, hit.left + hit.width));
            for d in drop {
                let y = base + d * l.k;
                unsafe {
                    rt.DrawLine(
                        Vector2 { X: x0, Y: y },
                        Vector2 { X: x1, Y: y },
                        brush,
                        self.snap(l.k * 0.5),
                        None,
                    );
                }
            }
        }
    }

    // ---- 塗りつぶし -------------------------------------------------------------------

    /// 網かけのブラシ（8×8 の模様の繰り返し）。
    fn hatch(
        &self,
        rt: &ID2D1RenderTarget,
        name: &str,
        back: (u8, u8, u8),
        fore: (u8, u8, u8),
    ) -> Result<ID2D1BitmapBrush> {
        let bits = hatch_bits(name);
        let mut data = Vec::with_capacity(256);
        for row in bits {
            for x in 0..8 {
                let (r, g, b) = if row >> (7 - x) & 1 == 1 { fore } else { back };
                data.extend([b, g, r, 255]);
            }
        }
        unsafe {
            let (mut dx, mut dy) = (96.0, 96.0);
            rt.GetDpi(&mut dx, &mut dy);
            // 模様の 1 点は、拡大率に合わせた大きさ
            let z = (dx / 96.0).round().max(1.0);
            let b = rt.CreateBitmap(
                D2D_SIZE_U {
                    width: 8,
                    height: 8,
                },
                Some(data.as_ptr().cast()),
                32,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: dx / z,
                    dpiY: dy / z,
                },
            )?;
            rt.CreateBitmapBrush(
                &b,
                Some(&D2D1_BITMAP_BRUSH_PROPERTIES {
                    extendModeX: D2D1_EXTEND_MODE_WRAP,
                    extendModeY: D2D1_EXTEND_MODE_WRAP,
                    interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                }),
                None,
            )
        }
    }

    fn linear(
        &self,
        rt: &ID2D1RenderTarget,
        stops: &[(f32, u32)],
        from: (f32, f32),
        to: (f32, f32),
    ) -> Result<ID2D1LinearGradientBrush> {
        let list: Vec<D2D1_GRADIENT_STOP> = stops
            .iter()
            .map(|(p, c)| D2D1_GRADIENT_STOP {
                position: *p,
                color: rgb_f(unpack(*c)),
            })
            .collect();
        unsafe {
            let s =
                rt.CreateGradientStopCollection(&list, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            rt.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2 {
                        X: from.0,
                        Y: from.1,
                    },
                    endPoint: Vector2 { X: to.0, Y: to.1 },
                },
                None,
                &s,
            )
        }
    }

    fn gradient(&self, rt: &ID2D1RenderTarget, r: D2D_RECT_F, g: &Gradient) -> Result<()> {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if g.stops.is_empty() {
            return Ok(());
        }
        if let Some(a) = g.angle {
            let (sin, cos) = a.to_radians().sin_cos();
            let half = (w * cos.abs() + h * sin.abs()) / 2.0;
            let (cx, cy) = (r.left + w / 2.0, r.top + h / 2.0);
            let b = self.linear(
                rt,
                &g.stops,
                (cx - cos * half, cy - sin * half),
                (cx + cos * half, cy + sin * half),
            )?;
            unsafe { rt.FillRectangle(&r, &b) };
            return Ok(());
        }
        // 中心の四角から 4 つの辺へ広がる
        let [cl, cr, ct, cb] = g.center.map(|v| v.clamp(0.0, 1.0));
        let (l, t) = (r.left + w * cl, r.top + h * ct);
        let (rr, b) = ((r.right - w * cr).max(l), (r.bottom - h * cb).max(t));
        let first = unpack(g.stops[0].1);
        unsafe {
            let solid = rt.CreateSolidColorBrush(&rgb_f(first), None)?;
            rt.FillRectangle(&rect(l, t, rr, b), &solid);
        }
        let corners = [
            (r.left, r.top),
            (r.right, r.top),
            (r.right, r.bottom),
            (r.left, r.bottom),
        ];
        let inner = [(l, t), (rr, t), (rr, b), (l, b)];
        let ends = [
            ((l, t), (l, r.top)),
            ((rr, t), (r.right, t)),
            ((l, b), (l, r.bottom)),
            ((l, t), (r.left, t)),
        ];
        for (i, (from, to)) in ends.into_iter().enumerate() {
            if (from.0 - to.0).abs() + (from.1 - to.1).abs() < 0.01 {
                continue;
            }
            let j = (i + 1) % 4;
            let shape = [corners[i], corners[j], inner[j], inner[i]];
            let path = self.path(&shape, (0.0, 0.0), true)?;
            let brush = self.linear(rt, &g.stops, from, to)?;
            unsafe {
                // 三角の境目に線を出さない
                rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
                rt.FillGeometry(&path, &brush, None);
                rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }
        }
        Ok(())
    }

    /// セルの塗りつぶし（格子の線を覆う）。
    fn background(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        u: f32,
        c: &Cell,
        (x, y, w, h): Place,
    ) {
        let r = rect(x - u, y - u, x + w, y + h);
        match &c.pattern {
            Some(Pattern::Hatch(name, fore)) => {
                let fore = if *fore == NO_COLOR { FG } else { unpack(*fore) };
                if let Ok(b) = self.hatch(rt, name, c.fill.unwrap_or(BG), fore) {
                    unsafe { rt.FillRectangle(&r, &b) };
                    return;
                }
            }
            Some(Pattern::Gradient(g)) if self.gradient(rt, r, g).is_ok() => return,
            _ => {}
        }
        if let Some(f) = c.fill {
            self.fill(rt, brush, r, f);
        }
    }

    /// 条件付き書式のデータバーとアイコン。
    fn marks_of(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        s: &Scene,
        c: &Cell,
        (x, y, w, h): Place,
    ) {
        let k = self.size_pt / 11.0;
        if let Some(sp) = &c.spark {
            unsafe {
                rt.PushAxisAlignedClip(&rect(x, y, x + w, y + h), D2D1_ANTIALIAS_MODE_ALIASED)
            };
            for p in sp.shapes(w, h, k, k * 96.0 / 72.0) {
                self.shape(rt, brush, (x, y), &p);
            }
            unsafe { rt.PopAxisAlignedClip() };
        }
        if let Some(b) = &c.bar {
            // 格子の線から 1 点ずつ離す
            let u = self.unit(s);
            let (l, t) = (x + u, y + u);
            let (bw, bh) = ((w - 3.0 * u).max(u), (h - 3.0 * u).max(u));
            let r = rect(l + bw * b.from, t, l + bw * b.to, t + bh);
            // Excel と同じく、1 点に満たないバーは描かない
            if r.right - r.left >= self.unit(s) {
                let ends = if b.from_right {
                    ((r.right, t), (r.left, t))
                } else {
                    ((r.left, t), (r.right, t))
                };
                let soft = {
                    let (cr, cg, cb) = unpack(b.color);
                    let f = |v: u8| u32::from(v) + (255 - u32::from(v)) * 9 / 10;
                    f(cr) << 16 | f(cg) << 8 | f(cb)
                };
                let brushed = b
                    .gradient
                    .then(|| {
                        self.linear(rt, &[(0.0, b.color), (1.0, soft)], ends.0, ends.1)
                            .ok()
                    })
                    .flatten();
                match brushed {
                    Some(g) => unsafe { rt.FillRectangle(&r, &g) },
                    None => self.fill(rt, brush, r, unpack(b.color)),
                }
                if let Some(c) = b.border {
                    unsafe {
                        brush.SetColor(&rgb_f(unpack(c)));
                        let d = u / 2.0;
                        let e = rect(r.left + d, t + d, r.right - d, t + bh - d);
                        rt.DrawRectangle(&e, brush, u, None);
                    }
                }
            }
            if let Some((at, color)) = b.axis {
                let ax: f32 = (l + bw * at).round() + 0.5;
                unsafe {
                    brush.SetColor(&rgb_f(unpack(color)));
                    rt.DrawLine(
                        Vector2 { X: ax, Y: y },
                        Vector2 { X: ax, Y: y + h },
                        brush,
                        1.0,
                        self.strokes.get(LineStyle::Dashed),
                    );
                }
            }
        }
        if let Some(i) = &c.icon {
            let z = self.icon_size(s, c).min(h).min(w.max(4.0));
            let left = if c.text.is_empty() {
                match c.align {
                    HAlign::Center | HAlign::Across => x + (w - z) / 2.0,
                    HAlign::Right if !c.number => x + w - z - 3.0 * k,
                    _ => x + k,
                }
            } else {
                x + k
            };
            let top = match c.valign {
                VAlign::Top => y + k,
                VAlign::Bottom => y + h - z - 2.0 * k,
                _ => y + (h - z) / 2.0 + k,
            };
            for p in yy_sheet::cond::icons::shapes(i.0, i.1, (0.0, 0.0, z, z)) {
                self.shape(rt, brush, (left, top), &p);
            }
        }
    }

    // ---- まとめ ----------------------------------------------------------------------

    /// 見えているセルを描く（見出し・選択の枠は別）。`tint` は選択範囲の色を付ける関数。
    pub(super) fn cells(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        s: &Scene,
        (hw, hh): (f32, f32),
        tint: impl Fn(),
    ) {
        let place = |ri: usize, ci: usize| -> Place {
            let (_, y, rh) = s.rows[ri];
            let (_, x, cw) = s.cols[ci];
            (hw + x, hh + y, cw, rh)
        };
        let cell = |ri: usize, ci: usize| s.cells.get(ri).and_then(|v| v.get(ci));
        let editing = |row: u64, col: u32| s.editing && (row, col) == s.active;
        let (nr, nc) = (s.rows.len(), s.cols.len());
        let u = self.unit(s);
        // 消す格子の線（セルの右・下）
        let mut gone = vec![[false; 2]; nr * nc];
        let mut texts = Vec::new();
        let row_free =
            |ri: usize, from: Option<usize>, right: bool, want: f32, gone: &mut Vec<[bool; 2]>| {
                // `from` の隣から、空のセルの分だけ広げる
                let row = s.rows[ri].0;
                let mut got = 0.0;
                let mut at = from;
                while got < want {
                    let next = match (at, right) {
                        (None, _) => Some(0),
                        (Some(c), true) => Some(c + 1).filter(|c| *c < nc),
                        (Some(c), false) => c.checked_sub(1),
                    };
                    let Some(n) = next else { return want };
                    let empty = cell(ri, n).is_none_or(|c| !c.used && !c.covered);
                    if !empty || editing(row, s.cols[n].0) {
                        break;
                    }
                    // 間の線を消す
                    if right {
                        if let Some(c) = at {
                            gone[ri * nc + c][0] = true;
                        }
                    } else {
                        gone[ri * nc + n][0] = true;
                    }
                    got += s.cols[n].2;
                    at = Some(n);
                }
                got
            };
        for (ri, &(row, ..)) in s.rows.iter().enumerate() {
            for (ci, &(col, ..)) in s.cols.iter().enumerate() {
                let Some(c) = cell(ri, ci) else { continue };
                if c.covered || c.text.is_empty() || editing(row, col) {
                    continue;
                }
                let mut at = place(ri, ci);
                if c.align == HAlign::Across {
                    // 右の、同じ配置の空のセルも含めた中央
                    for n in ci + 1..nc {
                        if !cell(ri, n).is_some_and(|c| c.align == HAlign::Across && !c.used) {
                            break;
                        }
                        gone[ri * nc + n - 1][0] = true;
                        at.2 += s.cols[n].2;
                    }
                }
                let g = std::cell::RefCell::new(&mut gone);
                let l = self.arrange(s, c, at, |right, want| {
                    row_free(ri, Some(ci), right, want, *g.borrow_mut())
                });
                texts.extend(l.ok().flatten());
            }
        }
        // 画面の左の外から続く文字
        for (ri, x, w, c) in s.outside {
            let (_, y, rh) = s.rows[*ri];
            let g = std::cell::RefCell::new(&mut gone);
            let l = self.arrange(s, c, (hw + x, hh + y, *w, rh), |right, want| {
                if right {
                    // 見えていない空の列の分も
                    -(x + w) + row_free(*ri, None, true, want, *g.borrow_mut())
                } else {
                    0.0
                }
            });
            texts.extend(l.ok().flatten());
        }
        for m in s.spans {
            let (t, l, b, r) = m.range;
            for (ri, &(row, ..)) in s.rows.iter().enumerate() {
                for (ci, &(col, ..)) in s.cols.iter().enumerate() {
                    if (t..=b).contains(&row) && (l..=r).contains(&col) {
                        gone[ri * nc + ci][0] |= col < r;
                        gone[ri * nc + ci][1] |= row < b;
                    }
                }
            }
            if !(m.range.0 == s.active.0 && m.range.1 == s.active.1 && s.editing) {
                let at = (hw + m.at.0, hh + m.at.1, m.at.2, m.at.3);
                texts.extend(self.arrange(s, &m.cell, at, |_, _| 0.0).ok().flatten());
            }
        }
        // 罫線のある辺は、線の間に格子の線を見せない
        for ri in 0..nr {
            for ci in 0..nc {
                let Some(c) = cell(ri, ci) else { continue };
                let [top, right, bottom, left] = c.borders.map(|b| b.is_some());
                gone[ri * nc + ci][0] |= right;
                gone[ri * nc + ci][1] |= bottom;
                if left && ci > 0 {
                    gone[ri * nc + ci - 1][0] = true;
                }
                if top && ri > 0 {
                    gone[(ri - 1) * nc + ci][1] = true;
                }
            }
        }
        // 表の見出しの地
        for ri in 0..nr {
            for ci in 0..nc {
                if cell(ri, ci).is_some_and(|c| c.table_head && c.fill.is_none()) {
                    let (x, y, w, h) = place(ri, ci);
                    self.fill(rt, brush, rect(x, y, x + w, y + h), TABLE_HEAD_BG);
                }
            }
        }
        // 格子の線（続く分をまとめて引く）
        let line = if s.pen > 0.0 { PRINT_GRID } else { GRID };
        if !s.no_grid && nr > 0 && nc > 0 {
            for ci in 0..nc {
                let (x, _, w, _) = place(0, ci);
                let x = x + w;
                let runs = (0..nr).map(|ri| (gone[ri * nc + ci][0], place(ri, ci)));
                segments(runs.map(|(g, (_, y, _, h))| (g, y, y + h)), |a, b| {
                    self.fill(rt, brush, rect(x - u, a, x, b), line)
                });
            }
            for ri in 0..nr {
                let (_, y, _, h) = place(ri, 0);
                let y = y + h;
                let runs = (0..nc).map(|ci| (gone[ri * nc + ci][1], place(ri, ci)));
                segments(runs.map(|(g, (x, _, w, _))| (g, x, x + w)), |a, b| {
                    self.fill(rt, brush, rect(a, y - u, b, y), line)
                });
            }
        }
        let filled = |c: &Cell| c.fill.is_some() || c.pattern.is_some();
        for ri in 0..nr {
            for ci in 0..nc {
                if let Some(c) = cell(ri, ci).filter(|c| filled(c) && !c.covered) {
                    self.background(rt, brush, u, c, place(ri, ci));
                }
            }
        }
        for m in s.spans {
            let at = (hw + m.at.0, hh + m.at.1, m.at.2, m.at.3);
            self.background(rt, brush, u, &m.cell, at);
        }
        tint();
        for ri in 0..nr {
            for ci in 0..nc {
                if let Some(c) = cell(ri, ci).filter(|c| c.marked() && !c.covered) {
                    self.marks_of(rt, brush, s, c, place(ri, ci));
                }
            }
        }
        for m in s.spans {
            let at = (hw + m.at.0, hh + m.at.1, m.at.2, m.at.3);
            self.marks_of(rt, brush, s, &m.cell, at);
        }
        for l in &texts {
            let _ = self.draw_laid(rt, brush, l);
        }
        // 罫線（重なる辺は太い線を後に描いて勝たせる）
        let mut lines = Vec::new();
        let mut edges = |c: &Cell, (x, y, w, h): Place, inside: [bool; 4]| {
            let (l, t, r, b) = (x, y, x + w, y + h);
            let at = [
                (l - u, t, r, t),
                (r, t - u, r, b),
                (l - u, b, r, b),
                (l, t - u, l, b),
            ];
            for (side, e) in at.into_iter().enumerate() {
                if let Some(bd) = c.borders[side].filter(|_| !inside[side]) {
                    lines.push((bd.0.weight(), e, bd));
                }
            }
        };
        for (ri, &(row, ..)) in s.rows.iter().enumerate() {
            for (ci, &(col, ..)) in s.cols.iter().enumerate() {
                let Some(c) = cell(ri, ci) else { continue };
                if c.borders.iter().all(Option::is_none) {
                    continue;
                }
                let mut inside = [false; 4];
                if c.covered
                    && let Some(m) = s.spans.iter().find(|m| m.contains(row, col))
                {
                    let (t, l, b, r) = m.range;
                    inside = [row > t, col < r, row < b, col > l];
                }
                edges(c, place(ri, ci), inside);
            }
        }
        // 隣り合うセルの同じ辺は、太いほうだけを描く
        let same = |e: &(f32, f32, f32, f32)| {
            [e.0, e.1, e.2, e.3].map(|v| (v * self.dpi / 96.0).round() as i32)
        };
        lines.sort_by_key(|l| (same(&l.1), std::cmp::Reverse(l.0)));
        lines.dedup_by_key(|l| same(&l.1));
        lines.sort_by_key(|l| l.0);
        // 画面の点に合わせて、にじませない
        unsafe { rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED) };
        for (_, e, (style, color)) in lines {
            self.border(rt, brush, u, e, style, color);
        }
        let cross = |c: &Cell, (x, y, w, h): Place| {
            let Some(d) = c.diagonal.filter(|d| d.line.style != LineStyle::None) else {
                return;
            };
            let clip = rect(x, y, x + w - u, y + h - u);
            let color = if d.line.color == NO_COLOR {
                FG
            } else {
                unpack(d.line.color)
            };
            unsafe { rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED) };
            if d.down {
                let e = (clip.left, clip.top, clip.right, clip.bottom);
                self.border(rt, brush, u, e, d.line.style, color);
            }
            if d.up {
                let e = (clip.left, clip.bottom, clip.right, clip.top);
                self.border(rt, brush, u, e, d.line.style, color);
            }
            unsafe { rt.PopAxisAlignedClip() };
        };
        for ri in 0..nr {
            for ci in 0..nc {
                if let Some(c) = cell(ri, ci).filter(|c| !c.covered) {
                    cross(c, place(ri, ci));
                }
            }
        }
        for m in s.spans {
            cross(&m.cell, (hw + m.at.0, hh + m.at.1, m.at.2, m.at.3));
        }
        unsafe { rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        let own = |c: &Cell, at: Place| {
            if let Some(comment) = c.note {
                let _ = self.note_mark(rt, at.0 + at.2 - u, at.1, comment);
            }
            if let Some(b) = c.drop {
                self.drop_button(rt, brush, at, b);
            }
        };
        for ri in 0..nr {
            for ci in 0..nc {
                if let Some(c) = cell(ri, ci).filter(|c| !c.covered) {
                    own(c, place(ri, ci));
                }
            }
        }
        for m in s.spans {
            own(&m.cell, (hw + m.at.0, hh + m.at.1, m.at.2, m.at.3));
        }
    }
}

/// 続いている（消さない）部分をまとめる。
fn segments(list: impl Iterator<Item = (bool, f32, f32)>, mut draw: impl FnMut(f32, f32)) {
    let mut now: Option<(f32, f32)> = None;
    for (gone, a, b) in list {
        match (&mut now, gone) {
            (Some(n), false) => n.1 = b,
            (None, false) => now = Some((a, b)),
            (Some(n), true) => {
                draw(n.0, n.1);
                now = None;
            }
            (None, true) => {}
        }
    }
    if let Some((a, b)) = now {
        draw(a, b);
    }
}

/// 網かけの模様（1 が線の色）。
fn hatch_bits(name: &str) -> [u8; 8] {
    match name {
        "gray0625" => [0x80, 0, 0x08, 0, 0x80, 0, 0x08, 0],
        "gray125" => [0x88, 0, 0x22, 0, 0x88, 0, 0x22, 0],
        "lightGray" => [0x88, 0x22, 0x88, 0x22, 0x88, 0x22, 0x88, 0x22],
        "mediumGray" => [0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
        "darkGray" => [0x77, 0xDD, 0x77, 0xDD, 0x77, 0xDD, 0x77, 0xDD],
        "darkHorizontal" => [0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0],
        "darkVertical" => [0xCC; 8],
        "darkDown" => [0xCC, 0x66, 0x33, 0x99, 0xCC, 0x66, 0x33, 0x99],
        "darkUp" => [0x33, 0x66, 0xCC, 0x99, 0x33, 0x66, 0xCC, 0x99],
        "darkGrid" => [0xCC, 0xCC, 0x33, 0x33, 0xCC, 0xCC, 0x33, 0x33],
        "darkTrellis" => [0xFF, 0x66, 0xFF, 0x99, 0xFF, 0x66, 0xFF, 0x99],
        "lightHorizontal" => [0xFF, 0, 0, 0, 0xFF, 0, 0, 0],
        "lightVertical" => [0x88; 8],
        "lightDown" => [0x88, 0x44, 0x22, 0x11, 0x88, 0x44, 0x22, 0x11],
        "lightUp" => [0x11, 0x22, 0x44, 0x88, 0x11, 0x22, 0x44, 0x88],
        "lightGrid" => [0xFF, 0x88, 0x88, 0x88, 0xFF, 0x88, 0x88, 0x88],
        "lightTrellis" => [0x88, 0x55, 0x22, 0x55, 0x88, 0x55, 0x22, 0x55],
        _ => [0xFF; 8],
    }
}

/// 罫線の点線・破線。
#[derive(Default)]
pub(super) struct Strokes(Vec<(LineStyle, ID2D1StrokeStyle)>);

impl Strokes {
    pub(super) fn new(d2d: &ID2D1Factory, zoom: f32) -> Strokes {
        use LineStyle as L;
        // 線の太さに対する、線と間の長さ
        let list: [(L, &[f32]); 9] = [
            (L::Hair, &[1.0, 1.0]),
            (L::Dotted, &[2.0, 2.0]),
            (L::Dashed, &[3.0, 1.0]),
            (L::DashDot, &[9.0, 3.0, 3.0, 3.0]),
            (L::DashDotDot, &[9.0, 3.0, 3.0, 3.0, 3.0, 3.0]),
            (L::MediumDashed, &[4.5, 1.5]),
            (L::MediumDashDot, &[4.5, 1.5, 1.5, 1.5]),
            (L::MediumDashDotDot, &[4.5, 1.5, 1.5, 1.5, 1.5, 1.5]),
            (L::SlantDashDot, &[5.5, 0.5, 2.5, 0.5]),
        ];
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            dashStyle: D2D1_DASH_STYLE_CUSTOM,
            ..Default::default()
        };
        Strokes(
            list.into_iter()
                .filter_map(|(s, d)| {
                    // 細い点線・破線だけは、画面の拡大率に合わせて粗くする
                    let z = if matches!(s, L::Hair | L::Dotted | L::Dashed) {
                        zoom.round().max(1.0)
                    } else {
                        1.0
                    };
                    let d: Vec<f32> = d.iter().map(|v| v * z).collect();
                    Some((s, unsafe { d2d.CreateStrokeStyle(&props, Some(&d)) }.ok()?))
                })
                .collect(),
        )
    }

    pub(super) fn get(&self, s: LineStyle) -> Option<&ID2D1StrokeStyle> {
        self.0.iter().find(|x| x.0 == s).map(|x| &x.1)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Span;
    use super::*;
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::*;
    use yy_sheet::cond::BarOut;

    const W: u32 = 200;
    const RED: (u8, u8, u8) = (255, 0, 0);
    const WHITE: u32 = 0xFF_FFFF;

    /// 幅 50・高さ 20 のセルを 4 列 4 行描いた画素を、位置で読む関数。
    fn draw(cells: &[Vec<Cell>], spans: &[Span], excel: bool) -> impl Fn(u32, u32) -> u32 {
        let cols: Vec<_> = (0..4).map(|c| (c, c as f32 * 50.0, 50.0)).collect();
        let rows: Vec<_> = (0..4).map(|r| (r, r as f32 * 20.0, 20.0)).collect();
        let s = Scene {
            cols: &cols,
            rows: &rows,
            header_w: 0.0,
            cells,
            sel: (9, 9, 9, 9),
            active: (9, 9),
            editing: false,
            row_labels: &[],
            buttons: &[],
            col_types: &[],
            marks: &[],
            point: None,
            fill: None,
            clip: None,
            handle: false,
            fill_button: None,
            excel,
            font: excel.then_some(("Arial", 11.0)),
            indent: 9.0,
            no_grid: false,
            spans,
            outside: &[],
            ..Scene::default()
        };
        let mut out = vec![0; (W * 80 * 4) as usize];
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let p = GridPainter::new("", 11.0, 96).unwrap();
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
            let format = &GUID_WICPixelFormat32bppPBGRA;
            let bmp = wic
                .CreateBitmap(W, 80, format, WICBitmapCacheOnDemand)
                .unwrap();
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let rt = p.d2d.CreateWicBitmapRenderTarget(&bmp, &props).unwrap();
            let brush = rt.CreateSolidColorBrush(&rgb_f(FG), None).unwrap();
            rt.BeginDraw();
            rt.Clear(Some(&rgb_f((255, 255, 255))));
            p.cells(&rt, &brush, &s, (0.0, 0.0), || {});
            rt.EndDraw(None, None).unwrap();
            bmp.CopyPixels(std::ptr::null(), W * 4, &mut out).unwrap();
        }
        move |x, y| {
            let i = ((y * W + x) * 4) as usize;
            u32::from(out[i + 2]) << 16 | u32::from(out[i + 1]) << 8 | u32::from(out[i])
        }
    }

    fn empty() -> Vec<Vec<Cell>> {
        vec![vec![Cell::default(); 4]; 4]
    }

    fn text(t: &str) -> Cell {
        Cell {
            text: t.into(),
            used: true,
            spill: true,
            ..Cell::default()
        }
    }

    fn grid() -> u32 {
        u32::from(GRID.0) << 16 | u32::from(GRID.1) << 8 | u32::from(GRID.2)
    }

    #[test]
    fn long_text_spills_until_a_used_cell() {
        let mut c = empty();
        c[0][0] = text("WWWWWWWWWWWWWWWWWWWWWWWWWWWW");
        c[1][0] = c[0][0].clone();
        c[1][1] = text("x");
        // 右揃えは左へ、中央揃えは両側へ
        c[2][3] = c[0][0].clone();
        c[2][3].align = HAlign::Right;
        let p = draw(&c, &[], true);
        // 間の格子の線は、はみ出した所だけ消える（文字のない、行の下の端で見る）
        assert_ne!(p(49, 18), grid());
        assert_ne!(p(99, 18), grid());
        assert_eq!((p(49, 38), p(99, 38)), (grid(), grid()));
        assert_ne!(p(149, 58), grid());
        assert_eq!(p(49, 78), grid());
    }

    #[test]
    fn numbers_that_do_not_fit_become_hashes_and_do_not_spill() {
        let mut c = empty();
        c[0][0] = Cell {
            number: true,
            spill: false,
            ..text("123456789012345678")
        };
        let p = draw(&c, &[], true);
        assert_eq!(p(49, 18), grid());
        assert!((50..99).all(|x| (1..18).all(|y| p(x, y) == WHITE)));
    }

    #[test]
    fn fills_borders_and_merges_cover_the_grid() {
        let mut c = empty();
        c[0][0].fill = Some(RED);
        c[0][0].borders[1] = Some((LineStyle::Thick, (0, 0, 255)));
        c[0][1].borders[3] = Some((LineStyle::Thin, (0, 255, 0)));
        c[2][2].borders[2] = Some((LineStyle::Medium, (0, 0, 0)));
        for x in c[1..=2].iter_mut().flat_map(|r| &mut r[..=1]) {
            x.covered = true;
        }
        let spans = [Span {
            range: (1, 0, 2, 1),
            at: (0.0, 20.0, 100.0, 40.0),
            cell: Cell {
                fill: Some((255, 255, 0)),
                used: true,
                ..Cell::default()
            },
        }];
        let p = draw(&c, &spans, true);
        assert_eq!(p(10, 10), 0xFF_0000);
        // 隣り合うセルの同じ辺は、太い線だけ（格子の線をはさむ 3 点）
        assert_eq!([48, 49, 50].map(|x| p(x, 10)), [0xFF; 3]);
        assert_eq!(p(51, 10), WHITE);
        // 結合したセルの中に格子の線はない
        assert_eq!(
            (p(49, 30), p(20, 39), p(70, 50)),
            (0xFF_FF00, 0xFF_FF00, 0xFF_FF00)
        );
        // 中くらいの線は格子の線とその手前
        assert_eq!((p(120, 58), p(120, 59), p(120, 60)), (0, 0, WHITE));
    }

    #[test]
    fn bars_patterns_and_diagonals() {
        let mut c = empty();
        c[0][0].bar = Some(BarOut {
            from: 0.0,
            to: 0.5,
            color: 0x0000FF,
            gradient: false,
            border: None,
            axis: None,
            from_right: false,
        });
        c[1][0].pattern = Some(Pattern::Hatch("darkHorizontal".into(), 0xFF_0000));
        c[1][0].fill = Some((255, 255, 0));
        c[2][0].pattern = Some(Pattern::Gradient(
            Gradient {
                angle: Some(0.0),
                center: [0.0; 4],
                stops: vec![(0.0, 0xFF_0000), (1.0, 0x0000FF)],
            }
            .into(),
        ));
        let p = draw(&c, &[], true);
        assert_eq!((p(10, 10), p(40, 10)), (0xFF, WHITE));
        // 2 点ずつの横の縞
        let row: Vec<u32> = (24..32).map(|y| p(10, y)).collect();
        assert_eq!(row.iter().filter(|v| **v == 0xFF_0000).count(), 4);
        assert_eq!(row.iter().filter(|v| **v == 0xFF_FF00).count(), 4);
        assert!(p(2, 50) >> 16 > 200 && p(46, 50) & 0xFF > 200);
    }

    #[test]
    fn wrapped_text_and_turned_text_have_their_sizes() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let p = GridPainter::new("", 11.0, 96).unwrap();
        let s = Scene {
            cols: &[],
            rows: &[],
            header_w: 0.0,
            cells: &[],
            sel: (0, 0, 0, 0),
            active: (0, 0),
            editing: false,
            row_labels: &[],
            buttons: &[],
            col_types: &[],
            marks: &[],
            point: None,
            fill: None,
            clip: None,
            handle: false,
            fill_button: None,
            excel: true,
            font: Some(("Arial", 11.0)),
            indent: 9.0,
            no_grid: false,
            spans: &[],
            outside: &[],
            ..Scene::default()
        };
        let mut c = text("one two three four five six");
        let (w, one) = p.cell_size(&s, &c, None);
        c.wrap = true;
        let folded = p.cell_size(&s, &c, Some(60.0));
        assert!(folded.0 <= 60.0 && folded.1 >= one * 3.0);
        c.wrap = false;
        c.rotation = 90;
        let turned = p.cell_size(&s, &c, None);
        assert!((turned.1 - w).abs() < 1.0 && (turned.0 - one).abs() < 1.0);
    }
}

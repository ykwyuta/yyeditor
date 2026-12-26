//! 書式（`styles.xml`・テーマの色）の読み書き。

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io;
use std::sync::Arc;

use super::Lost;
use super::draw::{SpanKind, spans};
use super::xml::{Event, Tag, Xml, esc};
use crate::geom::BaseFont;
use crate::style::{BOTTOM, HAlign, LEFT, Line, LineStyle, NO_COLOR, RIGHT, Rgb, Style, TOP};

/// 書式の数の上限（Excel の上限は 65,490）。
const MAX_XFS: usize = 70_000;

/// 組み込みの表示形式（日本語版 Excel の表示に合わせる）。
fn builtin(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 => "\"¥\"#,##0;\"¥\"-#,##0",
        6 => "\"¥\"#,##0;[Red]\"¥\"-#,##0",
        7 => "\"¥\"#,##0.00;\"¥\"-#,##0.00",
        8 => "\"¥\"#,##0.00;[Red]\"¥\"-#,##0.00",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 => "yyyy/m/d",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "yyyy/m/d h:mm",
        27 | 36 | 50 | 57 => "[$-411]ge.m.d",
        28 | 29 | 51 | 54 | 58 => "[$-411]ggge\"年\"m\"月\"d\"日\"",
        30 => "m/d/yy",
        31 => "yyyy\"年\"m\"月\"d\"日\"",
        32 => "h\"時\"mm\"分\"",
        33 => "h\"時\"mm\"分\"ss\"秒\"",
        34 | 52 | 55 => "yyyy\"年\"m\"月\"",
        35 | 53 | 56 => "m\"月\"d\"日\"",
        37 => "#,##0;-#,##0",
        38 => "#,##0;[Red]-#,##0",
        39 => "#,##0.00;-#,##0.00",
        40 => "#,##0.00;[Red]-#,##0.00",
        41 => "_ * #,##0_ ;_ * -#,##0_ ;_ * \"-\"_ ;_ @_ ",
        42 => "_ \"¥\"* #,##0_ ;_ \"¥\"* -#,##0_ ;_ \"¥\"* \"-\"_ ;_ @_ ",
        43 => "_ * #,##0.00_ ;_ * -#,##0.00_ ;_ * \"-\"??_ ;_ @_ ",
        44 => "_ \"¥\"* #,##0.00_ ;_ \"¥\"* -#,##0.00_ ;_ \"¥\"* \"-\"??_ ;_ @_ ",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => return None,
    })
}

/// 書き出しで組み込みの番号を使う形式（地域で表示が変わるものは、`yyyy/m/d` だけ）。
fn builtin_id(code: &str) -> Option<u32> {
    [
        1, 2, 3, 4, 9, 10, 11, 12, 13, 14, 20, 21, 45, 46, 47, 48, 49,
    ]
    .into_iter()
    .find(|&i| builtin(i) == Some(code))
}

/// 既定の色の表（8〜63。0〜7 は 8〜15 と同じ）。
const INDEXED: [Rgb; 56] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000,
    0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xC0C0C0, 0x808080, 0x9999FF, 0x993366,
    0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080, 0xFF00FF, 0xFFFF00,
    0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99,
    0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900,
    0xFF6600, 0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366,
    0x333399, 0x333333,
];

/// テーマの色（dk1・lt1・dk2・lt2・accent1〜6・hlink・folHlink。Office 2013 以降の既定）。
#[derive(Clone, Debug)]
pub(crate) struct Theme(pub(crate) [Rgb; 12]);

const THEME_NAMES: [&str; 12] = [
    "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6",
    "hlink", "folHlink",
];

impl Default for Theme {
    fn default() -> Theme {
        Theme([
            0x000000, 0xFFFFFF, 0x44546A, 0xE7E6E6, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000,
            0x5B9BD5, 0x70AD47, 0x0563C1, 0x954F72,
        ])
    }
}

pub(crate) fn hex(s: &str) -> Option<Rgb> {
    let s = s.trim();
    let s = match s.len() {
        8 => s.get(2..)?,
        6 => s,
        _ => return None,
    };
    u32::from_str_radix(s, 16).ok()
}

impl Theme {
    pub(crate) fn read(b: &[u8]) -> io::Result<Theme> {
        let mut t = Theme::default();
        let mut x = Xml::new(b);
        let mut slot = None;
        let mut inside = false;
        loop {
            match x.next()? {
                Event::Start(e) => match e.name {
                    "clrScheme" => inside = true,
                    "srgbClr" | "sysClr" if inside => {
                        let v = if e.name == "srgbClr" {
                            "val"
                        } else {
                            "lastClr"
                        };
                        if let (Some(i), Some(c)) = (slot, e.raw(v).and_then(hex)) {
                            let i: usize = i;
                            t.0[i] = c;
                        }
                    }
                    n if inside => {
                        if let Some(i) = THEME_NAMES.iter().position(|x| *x == n) {
                            slot = Some(i);
                        }
                    }
                    _ => {}
                },
                Event::End("clrScheme") | Event::Eof => return Ok(t),
                _ => {}
            }
        }
    }

    /// 名前（`accent1`・`tx1`・`bg1` など）から。
    pub(crate) fn named(&self, n: &str) -> Option<Rgb> {
        let n = match n {
            "tx1" => "dk1",
            "bg1" => "lt1",
            "tx2" => "dk2",
            "bg2" => "lt2",
            n => n,
        };
        THEME_NAMES.iter().position(|x| *x == n).map(|i| self.0[i])
    }

    /// セルの書式の番号（明るい色と暗い色の並びが XML と入れ替わっている）から。
    fn numbered(&self, i: usize) -> Option<Rgb> {
        let i = match i {
            0 => 1,
            1 => 0,
            2 => 3,
            3 => 2,
            i => i,
        };
        self.0.get(i).copied()
    }
}

/// 明るさを変える（`tint`: −1〜1。HSL の明度に当てる）。
pub(crate) fn tint(c: Rgb, t: f64) -> Rgb {
    if t == 0.0 || !t.is_finite() {
        return c;
    }
    let t = t.clamp(-1.0, 1.0);
    if t < 0.0 {
        crate::shape::lum(c, 1.0 + t, 0.0, 1.0)
    } else {
        crate::shape::lum(c, 1.0 - t, t, 1.0)
    }
}

/// 読んだ書式（番号 → 書式と、読まなかったもの）。
#[derive(Debug, Default)]
pub(crate) struct Xfs {
    pub(crate) list: Vec<Xf>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Xf {
    /// 同じ書式をまとめた番号（0 は既定）
    pub(crate) id: u32,
    pub(crate) style: Style,
    pub(crate) lost: Vec<&'static str>,
}

/// 色（自動なら `Some(None)`、色の指定がなければ `None`）。
fn color(t: &Tag<'_>, theme: &Theme, palette: &[Rgb]) -> Option<Option<Rgb>> {
    let base = if t.flag("auto") == Some(true) {
        None
    } else if let Some(c) = t.raw("rgb") {
        Some(hex(c)?)
    } else if let Some(i) = t.num::<usize>("theme") {
        Some(theme.numbered(i)?)
    } else {
        match t.num::<usize>("indexed")? {
            64.. => None,
            i => Some(*palette.get(if i < 8 { i } else { i - 8 })?),
        }
    };
    Some(base.map(|c| tint(c, t.num("tint").unwrap_or(0.0))))
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Font {
    bold: bool,
    italic: bool,
    /// 文字の色（自動・既定の文字色なら `None`）
    color: Option<Rgb>,
    line: bool,
    name: String,
    size: String,
}

/// 標準のスタイルのフォント（テーマは空のまま）。
pub(crate) fn normal_font(b: &[u8]) -> io::Result<Option<BaseFont>> {
    let mut fonts: Vec<BaseFont> = Vec::new();
    // 標準のスタイルの書式の番号と、書式ごとのフォントの番号
    let (mut normal, mut xfs) = (0usize, Vec::<usize>::new());
    let mut part = String::new();
    let mut x = Xml::new(b);
    loop {
        let depth = x.depth();
        match x.next()? {
            Event::Eof => break,
            Event::Start(t) if depth == 1 => part = t.name.to_owned(),
            Event::Start(t) => match (part.as_str(), t.name) {
                ("fonts", "font") if fonts.len() < MAX_XFS => fonts.push(BaseFont {
                    family: None,
                    charset: None,
                    ..BaseFont::default()
                }),
                ("fonts", n) => {
                    let Some(f) = fonts.last_mut() else { continue };
                    match n {
                        "name" => f.name = t.attr("val").unwrap_or_default().into_owned(),
                        "sz" => {
                            f.size = t
                                .num::<f32>("val")
                                .filter(|v| (1.0..=409.0).contains(v))
                                .unwrap_or(11.0);
                        }
                        "family" => f.family = t.num("val"),
                        "charset" => f.charset = t.num("val"),
                        "scheme" => f.minor = t.raw("val") == Some("minor"),
                        _ => {}
                    }
                }
                ("cellStyleXfs", "xf") if xfs.len() < MAX_XFS => {
                    xfs.push(t.num("fontId").unwrap_or(0));
                }
                ("cellStyles", "cellStyle") if t.num("builtinId") == Some(0) => {
                    normal = t.num("xfId").unwrap_or(0);
                }
                _ => {}
            },
            _ => {}
        }
    }
    let i = xfs.get(normal).copied().unwrap_or(0);
    let i = if i < fonts.len() { i } else { 0 };
    Ok(fonts.into_iter().nth(i).filter(|f| !f.name.is_empty()))
}

/// 残すテーマの大きさの上限。
const MAX_THEME: usize = 4 << 20;

/// 書き戻せるテーマの XML。背景の画像はただの塗りにする（部品への参照を残さない）。
pub(crate) fn keep_theme(b: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(b).ok()?.trim_start_matches('\u{FEFF}');
    if s.len() > MAX_THEME {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    let mut open = 0;
    for t in spans(s) {
        if t.name != "blipFill" {
            continue;
        }
        match t.kind {
            SpanKind::Open => {
                if open == 0 {
                    out.push_str(&s[at..t.start]);
                }
                open += 1;
            }
            SpanKind::Close if open > 0 => {
                open -= 1;
                if open == 0 {
                    out.push_str("<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>");
                    at = t.end;
                }
            }
            _ => {}
        }
    }
    if open > 0 {
        return None;
    }
    out.push_str(&s[at..]);
    // 正しい XML で、部品への参照が残っていないこと
    let mut x = Xml::new(out.as_bytes());
    let mut first = true;
    loop {
        match x.next().ok()? {
            Event::Eof => return (!first).then_some(out),
            Event::Start(t) => {
                if std::mem::take(&mut first) && !(t.name == "theme" && t.prefix == "a") {
                    return None;
                }
                let linked = |k: &str| {
                    k.split_once(':').is_some_and(|(p, l)| {
                        p != "xmlns" && matches!(l, "embed" | "link" | "id" | "pict")
                    })
                };
                if t.attrs().any(|(k, _)| linked(k)) {
                    return None;
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn read(b: &[u8], theme: &Theme) -> io::Result<Xfs> {
    let mut palette = INDEXED.to_vec();
    // 色の表は後ろにあるので、先に読む
    if memchr::memmem::find(b, b"indexedColors").is_some() {
        let mut x = Xml::new(b);
        let mut list = Vec::new();
        loop {
            match x.next()? {
                Event::Start(t) if t.name == "rgbColor" => {
                    list.push(t.raw("rgb").and_then(hex).unwrap_or(0));
                }
                Event::End("indexedColors") | Event::Eof => break,
                _ => {}
            }
        }
        for (p, c) in palette.iter_mut().zip(list.into_iter().skip(8)) {
            *p = c;
        }
    }
    let mut formats: HashMap<u32, Arc<str>> = HashMap::new();
    let mut fonts: Vec<Font> = Vec::new();
    let mut fills: Vec<(Option<Rgb>, bool)> = Vec::new();
    let mut borders: Vec<([Option<Line>; 4], bool)> = Vec::new();
    let mut out: Vec<Xf> = Vec::new();
    let mut ids: Vec<Style> = vec![Style::default()];
    let mut x = Xml::new(b);
    // 今いる節（styleSheet の直下の要素）
    let mut part = String::new();
    // 罫線の辺・塗りつぶしの色
    let mut side: Option<(usize, LineStyle)> = None;
    let mut stop = false;
    loop {
        let depth = x.depth();
        match x.next()? {
            Event::Eof => break,
            Event::End(n) => {
                if depth == 2 && n == part {
                    part.clear();
                }
                if let Some((i, st)) = side
                    && matches!(n, "left" | "right" | "top" | "bottom" | "start" | "end")
                {
                    if let Some(b) = borders.last_mut() {
                        b.0[i].get_or_insert(Line {
                            style: st,
                            color: 0,
                        });
                    }
                    side = None;
                }
            }
            Event::Start(t) => {
                if depth == 1 {
                    part = t.name.to_owned();
                    continue;
                }
                match (part.as_str(), t.name) {
                    ("numFmts", "numFmt") => {
                        if let (Some(id), Some(code)) = (t.num("numFmtId"), t.attr("formatCode")) {
                            formats.insert(id, code.as_ref().into());
                        }
                    }
                    ("fonts", "font") => fonts.push(Font::default()),
                    ("fonts", n) => {
                        let Some(f) = fonts.last_mut() else { continue };
                        let on = t.flag("val").unwrap_or(true);
                        match n {
                            "b" => f.bold = on,
                            "i" => f.italic = on,
                            "u" => f.line |= t.raw("val") != Some("none"),
                            "strike" | "vertAlign" | "outline" | "shadow" => f.line |= on,
                            "color" => f.color = color(&t, theme, &palette).flatten(),
                            "name" => f.name = t.attr("val").unwrap_or_default().into_owned(),
                            "sz" => f.size = t.raw("val").unwrap_or_default().to_owned(),
                            _ => {}
                        }
                    }
                    ("fills", "fill") => {
                        fills.push((None, false));
                        stop = false;
                    }
                    ("fills", "patternFill") => {
                        let Some(f) = fills.last_mut() else { continue };
                        match t.raw("patternType").unwrap_or("none") {
                            "none" => stop = true,
                            "solid" => {}
                            _ => f.1 = true,
                        }
                    }
                    ("fills", "gradientFill") => {
                        if let Some(f) = fills.last_mut() {
                            f.1 = true;
                        }
                    }
                    ("fills", n @ ("fgColor" | "bgColor" | "color")) => {
                        let Some(f) = fills.last_mut() else { continue };
                        let c = color(&t, theme, &palette).flatten();
                        // 網かけは地の色、塗りつぶしは前の色
                        let take = match n {
                            "bgColor" => f.1,
                            "fgColor" => !f.1,
                            _ => f.0.is_none(),
                        };
                        if !stop && take && c.is_some() {
                            f.0 = c;
                        }
                    }
                    ("borders", "border") => borders.push(Default::default()),
                    ("borders", n @ ("left" | "right" | "top" | "bottom" | "start" | "end")) => {
                        let i = match n {
                            "left" | "start" => LEFT,
                            "right" | "end" => RIGHT,
                            "top" => TOP,
                            _ => BOTTOM,
                        };
                        side = match t.raw("style").unwrap_or("none") {
                            "none" => None,
                            "thin" => Some(LineStyle::Thin),
                            "medium" => Some(LineStyle::Medium),
                            "thick" => Some(LineStyle::Thick),
                            "double" => Some(LineStyle::Double),
                            "dotted" | "hair" => Some(LineStyle::Dotted),
                            _ => Some(LineStyle::Dashed),
                        }
                        .map(|s| (i, s));
                    }
                    ("borders", "diagonal") => {
                        if let Some(b) = borders.last_mut() {
                            b.1 |= t.raw("style").is_some_and(|s| s != "none");
                        }
                    }
                    ("borders", "color") => {
                        if let (Some((i, st)), Some(b)) = (side, borders.last_mut()) {
                            b.0[i] = Some(Line {
                                style: st,
                                color: color(&t, theme, &palette).flatten().unwrap_or(0),
                            });
                        }
                    }
                    ("cellXfs", "xf") => {
                        if out.len() >= MAX_XFS {
                            return Err(super::zip::invalid("書式の数が多すぎます"));
                        }
                        out.push(xf(&t, &formats, &fonts, &fills, &borders));
                    }
                    ("cellXfs", "alignment") => {
                        let Some(xf) = out.last_mut() else { continue };
                        xf.style.align = match t.raw("horizontal").unwrap_or("general") {
                            "left" => Some(HAlign::Left),
                            "right" => Some(HAlign::Right),
                            "center" => Some(HAlign::Center),
                            "general" => None,
                            n => {
                                xf.lost
                                    .push("文字の配置（均等割り付け・折り返し・縦位置など）");
                                (n == "centerContinuous").then_some(HAlign::Center)
                            }
                        };
                        let rich = t.flag("wrapText") == Some(true)
                            || t.flag("shrinkToFit") == Some(true)
                            || t.raw("vertical")
                                .is_some_and(|v| v != "center" && v != "bottom")
                            || t.raw("textRotation").is_some_and(|v| v != "0")
                            || t.raw("indent").is_some_and(|v| v != "0");
                        if rich {
                            xf.lost
                                .push("文字の配置（均等割り付け・折り返し・縦位置など）");
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    for x in &mut out {
        x.lost.dedup();
        x.id = match ids.iter().position(|s| *s == x.style) {
            Some(i) if ids.len() <= 4096 => i as u32,
            _ => {
                ids.push(x.style.clone());
                (ids.len() - 1) as u32
            }
        };
    }
    Ok(Xfs { list: out })
}

fn xf(
    t: &Tag<'_>,
    formats: &HashMap<u32, Arc<str>>,
    fonts: &[Font],
    fills: &[(Option<Rgb>, bool)],
    borders: &[([Option<Line>; 4], bool)],
) -> Xf {
    let mut s = Style::default();
    let mut lost = Vec::new();
    let id = t.num("numFmtId").unwrap_or(0);
    s.num_fmt = formats
        .get(&id)
        .cloned()
        .or_else(|| builtin(id).map(Arc::from))
        .filter(|f| !f.eq_ignore_ascii_case("general"));
    if let Some(f) = fonts.get(t.num("fontId").unwrap_or(0usize)) {
        s.bold = f.bold.then_some(true);
        s.italic = f.italic.then_some(true);
        // 既定の文字と同じ黒は「自動」にする（暗い画面でも読めるように）
        s.color = f
            .color
            .filter(|&c| !(c == 0 && fonts[0].color.unwrap_or(0) == 0));
        if f.line {
            lost.push("下線・取り消し線・上付き文字など");
        }
        if f.name != fonts[0].name || f.size != fonts[0].size {
            lost.push("文字の種類・大きさ");
        }
    }
    if let Some(&(c, pattern)) = fills.get(t.num("fillId").unwrap_or(0usize)) {
        s.fill = c;
        // 番号 1 の網かけは、どのファイルにもある既定のもの
        if pattern {
            lost.push("網かけ・グラデーションの塗りつぶし");
        }
    }
    if let Some((b, diagonal)) = borders.get(t.num("borderId").unwrap_or(0usize)) {
        s.border = *b;
        if *diagonal {
            lost.push("斜めの罫線");
        }
    }
    Xf {
        id: 0,
        style: s,
        lost,
    }
}

impl Xfs {
    pub(crate) fn get(&self, i: usize) -> Option<&Xf> {
        self.list.get(i)
    }

    /// 使った書式の、読まなかったものを足す。
    pub(super) fn lost(&self, used: &[bool], lost: &mut Lost) {
        let mut seen: Vec<&'static str> = Vec::new();
        for (x, _) in self.list.iter().zip(used).filter(|(_, u)| **u) {
            for l in &x.lost {
                if !seen.contains(l) {
                    seen.push(l);
                    lost.add(l);
                }
            }
        }
    }
}

// ---- 書く ------------------------------------------------------------------------------

/// 書く書式を集める。
#[derive(Debug, Default)]
pub(crate) struct Writer {
    index: HashMap<String, u32>,
    xfs: String,
    fonts: Parts,
    fills: Parts,
    borders: Parts,
    formats: Vec<String>,
    base: Arc<BaseFont>,
}

#[derive(Debug, Default)]
struct Parts(HashMap<String, usize>, String);

impl Parts {
    fn add(&mut self, xml: String) -> usize {
        let n = self.0.len();
        *self.0.entry(xml).or_insert_with_key(|k| {
            self.1.push_str(k);
            n
        })
    }
}

fn font(base: &BaseFont, bold: bool, italic: bool, color: Option<Rgb>) -> String {
    let mut s = String::from("<font>");
    if bold {
        s.push_str("<b/>");
    }
    if italic {
        s.push_str("<i/>");
    }
    let _ = write!(s, "<sz val=\"{}\"/>", base.size);
    match color {
        Some(c) => {
            let _ = write!(s, "<color rgb=\"FF{c:06X}\"/>");
        }
        None => s.push_str("<color theme=\"1\"/>"),
    }
    let _ = write!(s, "<name val=\"{}\"/>", esc(&base.name));
    if let Some(f) = base.family {
        let _ = write!(s, "<family val=\"{f}\"/>");
    }
    if let Some(c) = base.charset {
        let _ = write!(s, "<charset val=\"{c}\"/>");
    }
    if base.minor {
        s.push_str("<scheme val=\"minor\"/>");
    }
    s.push_str("</font>");
    s
}

impl Writer {
    pub(crate) fn new(base: Arc<BaseFont>) -> Writer {
        let mut w = Writer {
            base,
            ..Writer::default()
        };
        w.fills
            .add("<fill><patternFill patternType=\"none\"/></fill>".into());
        w.fills
            .add("<fill><patternFill patternType=\"gray125\"/></fill>".into());
        w.id(&Style::default());
        w
    }

    /// 書式の番号。
    pub(crate) fn id(&mut self, s: &Style) -> u32 {
        let font = self.fonts.add(font(
            &self.base,
            s.bold == Some(true),
            s.italic == Some(true),
            s.color_rgb(),
        ));
        let fill = match s.fill_rgb() {
            None => 0,
            Some(c) => self.fills.add(format!(
                "<fill><patternFill patternType=\"solid\"><fgColor rgb=\"FF{c:06X}\"/><bgColor indexed=\"64\"/></patternFill></fill>"
            )),
        };
        let mut b = String::from("<border>");
        for (i, n) in [
            (LEFT, "left"),
            (RIGHT, "right"),
            (TOP, "top"),
            (BOTTOM, "bottom"),
        ] {
            match s.line(i) {
                None => {
                    let _ = write!(b, "<{n}/>");
                }
                Some(l) => {
                    let st = match l.style {
                        LineStyle::Thin | LineStyle::None => "thin",
                        LineStyle::Medium => "medium",
                        LineStyle::Thick => "thick",
                        LineStyle::Dotted => "dotted",
                        LineStyle::Dashed => "dashed",
                        LineStyle::Double => "double",
                    };
                    let color = if l.color == NO_COLOR || l.color == 0 {
                        "auto=\"1\"".to_owned()
                    } else {
                        format!("rgb=\"FF{:06X}\"", l.color)
                    };
                    let _ = write!(b, "<{n} style=\"{st}\"><color {color}/></{n}>");
                }
            }
        }
        b.push_str("<diagonal/></border>");
        let border = self.borders.add(b);
        let fmt = match &s.num_fmt {
            None => 0,
            Some(f) if f.eq_ignore_ascii_case("general") || f.is_empty() => 0,
            Some(f) => builtin_id(f).unwrap_or_else(|| {
                let i = self
                    .formats
                    .iter()
                    .position(|x| **x == **f)
                    .unwrap_or_else(|| {
                        self.formats.push(f.to_string());
                        self.formats.len() - 1
                    });
                176 + i as u32
            }),
        };
        let align = match s.align {
            Some(HAlign::Left) => "left",
            Some(HAlign::Center) => "center",
            Some(HAlign::Right) => "right",
            _ => "",
        };
        let mut xf = format!(
            "<xf numFmtId=\"{fmt}\" fontId=\"{font}\" fillId=\"{fill}\" borderId=\"{border}\" xfId=\"0\""
        );
        for (on, n) in [
            (fmt != 0, "NumberFormat"),
            (font != 0, "Font"),
            (fill != 0, "Fill"),
            (border != 0, "Border"),
            (!align.is_empty(), "Alignment"),
        ] {
            if on {
                let _ = write!(xf, " apply{n}=\"1\"");
            }
        }
        if align.is_empty() {
            xf.push_str("><alignment vertical=\"center\"/></xf>");
        } else {
            let _ = write!(
                xf,
                "><alignment horizontal=\"{align}\" vertical=\"center\"/></xf>"
            );
        }
        let n = self.index.len() as u32;
        *self.index.entry(xf).or_insert_with_key(|k| {
            self.xfs.push_str(k);
            n
        })
    }

    pub(crate) fn finish(self) -> String {
        let mut o = String::from(super::write::HEAD);
        o.push_str(
            "<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
        );
        if !self.formats.is_empty() {
            let _ = write!(o, "<numFmts count=\"{}\">", self.formats.len());
            for (i, f) in self.formats.iter().enumerate() {
                let _ = write!(
                    o,
                    "<numFmt numFmtId=\"{}\" formatCode=\"{}\"/>",
                    176 + i,
                    esc(f)
                );
            }
            o.push_str("</numFmts>");
        }
        for (n, p) in [
            ("fonts", &self.fonts),
            ("fills", &self.fills),
            ("borders", &self.borders),
        ] {
            let _ = write!(o, "<{n} count=\"{}\">{}</{n}>", p.0.len(), p.1);
        }
        let _ = write!(
            o,
            "<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"><alignment vertical=\"center\"/></xf></cellStyleXfs><cellXfs count=\"{}\">{}</cellXfs><cellStyles count=\"1\"><cellStyle name=\"標準\" xfId=\"0\" builtinId=\"0\"/></cellStyles><dxfs count=\"0\"/><tableStyles count=\"0\" defaultTableStyle=\"TableStyleMedium2\" defaultPivotStyle=\"PivotStyleLight16\"/></styleSheet>",
            self.index.len(),
            self.xfs
        );
        o
    }
}

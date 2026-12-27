//! 書式（`styles.xml`・テーマの色）の読み書き。

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io;
use std::sync::{Arc, Mutex};

use super::Lost;
use super::draw::{SpanKind, spans};
use super::xml::{Elem, Event, Tag, Xml, esc};
use crate::geom::BaseFont;
use crate::style::{
    BOTTOM, Diagonal, Gradient, HAlign, LEFT, Line, LineStyle, NO_COLOR, Pattern, RIGHT, Rgb,
    Script, Style, TOP, Underline, VAlign,
};
use crate::table_look::{TableLook, TablePart};

/// 書式の数の上限（Excel の上限は 65,490）。
const MAX_XFS: usize = 70_000;

/// 組み込みの表示形式（日本語版 Excel の表示に合わせる）。
pub(crate) fn builtin(id: u32) -> Option<&'static str> {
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
pub(crate) fn builtin_id(code: &str) -> Option<u32> {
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

/// 色の番号の、既定の色。
pub(crate) fn indexed(i: u32) -> Rgb {
    let i = i as usize;
    INDEXED[if i < 8 { i } else { (i - 8).min(55) }]
}

/// テーマの色（dk1・lt1・dk2・lt2・accent1〜6・hlink・folHlink。Office 2013 以降の既定）。
#[derive(Clone, Debug)]
pub struct Theme(pub(crate) [Rgb; 12]);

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
    /// アクセントの 6 色。
    pub fn accents(&self) -> [Rgb; 6] {
        std::array::from_fn(|i| self.0[4 + i])
    }

    pub fn read(b: &[u8]) -> io::Result<Theme> {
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

    /// セルの書式の番号と明るさから。
    pub(crate) fn cell(&self, i: usize, t: f64) -> Option<Rgb> {
        self.numbered(i).map(|c| tint(c, t))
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
    // Excel は、色相・明るさ・鮮やかさを 0〜240 の整数で計算する
    const M: i32 = 240;
    // ファイルの値は 32767 分のいくつか。元の割合（0.4 など）に戻す
    let t = (t.clamp(-1.0, 1.0) * 1000.0).round() / 1000.0;
    let [r, g, b] = [16, 8, 0].map(|s| (c >> s & 0xFF) as i32);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let light = ((max + min) * M + 255) / 510;
    let (mut hue, mut sat) = (0, 0);
    if max != min {
        let d = max - min;
        sat = if light <= M / 2 {
            (d * M + (max + min) / 2) / (max + min)
        } else {
            (d * M + (510 - max - min) / 2) / (510 - max - min)
        };
        let part = |x: i32| ((max - x) * (M / 6) + d / 2) / d;
        hue = if r == max {
            part(b) - part(g)
        } else if g == max {
            M / 3 + part(r) - part(b)
        } else {
            M * 2 / 3 + part(g) - part(r)
        }
        .rem_euclid(M);
    }
    let light = f64::from(light);
    let light = if t < 0.0 {
        light * (1.0 + t)
    } else {
        light * (1.0 - t) + f64::from(M) * t
    };
    let light = (light + 1e-6).floor() as i32;
    let high = if light <= M / 2 {
        (light * (M + sat) + M / 2) / M
    } else {
        light + sat - (light * sat + M / 2) / M
    };
    let low = 2 * light - high;
    let channel = |h: i32| {
        let v = match h.rem_euclid(M) {
            h if h < M / 6 => low + ((high - low) * h + M / 12) / (M / 6),
            h if h < M / 2 => high,
            h if h < M * 2 / 3 => low + ((high - low) * (M * 2 / 3 - h) + M / 12) / (M / 6),
            _ => low,
        };
        (((v * 255 + M / 2) / M).clamp(0, 255)) as Rgb
    };
    channel(hue + M / 3) << 16 | channel(hue) << 8 | channel(hue - M / 3)
}

#[cfg(test)]
mod tint_tests {
    use super::*;

    /// Excel の `TableStyleElements` の色と同じになる。
    #[test]
    fn matches_excel() {
        for (c, t, want) in [
            (0xFFFFFF, -0.349986266670736, 0xA6A6A6),
            (0x000000, 0.149998474074526, 0x262626),
            (0x000000, 0.249977111117893, 0x404040),
            (0x156082, -0.249977111117893, 0x104861),
            (0x156082, 0.399975585192419, 0x44B3E1),
            (0x156082, 0.799981688894314, 0xC0E6F5),
            (0xE97132, -0.499984740745262, 0x7E350E),
            (0x196B24, 0.599993896298105, 0x83E28E),
            (0x0F9ED5, -0.249977111117893, 0x0C769E),
            (0xA02B93, 0.399975585192419, 0xD86DCD),
            (0x4EA72E, 0.399975585192419, 0x8ED973),
            (0x4EA72E, 0.799981688894314, 0xDAF2D0),
            (0x4472C4, 0.799981688894314, 0xD9E1F2),
        ] {
            let got = tint(c, t);
            assert_eq!(got, want, "{c:06X} {t}: {got:06X}");
        }
    }
}

/// 読んだ色と、そのテーマの色（番号・明るさ）。ほかの書き方でも使われていれば `None`。
type Seen = HashMap<Rgb, Option<(u8, f64)>>;

/// 色の決め方（テーマと色の番号の表）。
#[derive(Clone, Debug)]
pub(crate) struct Colors {
    theme: Theme,
    palette: Vec<Rgb>,
    /// 読んだ色のもと（テーマの色でないものと重なれば `None`）
    seen: Arc<Mutex<Seen>>,
}

/// 控える色の数の上限。
const MAX_SEEN: usize = 4096;

impl Default for Colors {
    fn default() -> Colors {
        Colors {
            theme: Theme::default(),
            palette: INDEXED.to_vec(),
            seen: Arc::default(),
        }
    }
}

impl Colors {
    /// 色（自動なら [`NO_COLOR`]、色の指定がなければ `None`）。
    pub(crate) fn get(&self, t: &Tag<'_>) -> Option<Rgb> {
        let c = color(t, &self.theme, &self.palette)?;
        if let Some(c) = c {
            self.note(c, t);
        }
        Some(c.unwrap_or(NO_COLOR))
    }

    fn note(&self, c: Rgb, t: &Tag<'_>) {
        let from = match (t.raw("rgb"), t.num::<u8>("theme")) {
            (None, Some(i)) => Some((i, t.num("tint").unwrap_or(0.0))),
            _ => None,
        };
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if from.is_none() {
            seen.insert(c, None);
        } else if seen.len() < MAX_SEEN {
            seen.entry(c).or_insert(from);
        }
    }

    /// テーマの色として書かれていた色。
    pub(crate) fn themed(&self) -> BTreeMap<Rgb, (u8, f64)> {
        let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        seen.iter().filter_map(|(c, t)| Some((*c, (*t)?))).collect()
    }
}

/// 書いた色（` rgb="FF…"`）のうち、テーマの色だったものを、テーマの色の書き方に戻す。
pub(super) fn link_theme(xml: String, map: &BTreeMap<Rgb, (u8, f64)>) -> String {
    const MARK: &str = " rgb=\"FF";
    if map.is_empty() || !xml.contains(MARK) {
        return xml;
    }
    let mut out = String::with_capacity(xml.len());
    let mut rest = &xml[..];
    while let Some(i) = rest.find(MARK) {
        let end = i + MARK.len();
        // 文字の中の同じ形には触らない
        let before = rest[..i].rfind(['<', '>']).map(|k| rest.as_bytes()[k]);
        let hit = (rest.get(end..end + 7)).filter(|t| t.ends_with('"') && before == Some(b'<'));
        let hit = hit.and_then(|t| Rgb::from_str_radix(&t[..6], 16).ok());
        let Some((n, t)) = hit.and_then(|c| map.get(&c)) else {
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        };
        let _ = write!(out, "{} theme=\"{n}\"", &rest[..i]);
        if *t != 0.0 {
            let _ = write!(out, " tint=\"{t}\"");
        }
        rest = &rest[end + 7..];
    }
    out.push_str(rest);
    out
}

/// 読んだ書式（番号 → 書式と、読まなかったもの）。
#[derive(Debug, Default)]
pub(crate) struct Xfs {
    pub(crate) list: Vec<Xf>,
    /// 条件付き書式・テーブルの見た目の書式
    pub(crate) dxfs: Vec<Dxf>,
    /// ブックのテーブルの見た目
    pub(crate) tables: Vec<TableLook>,
    pub(crate) colors: Colors,
    /// ブックに書かれた表示形式（番号 → 記号）
    pub(crate) codes: HashMap<u32, Arc<str>>,
    /// フォント（ふりがなが番号で指す）
    pub(crate) fonts: Vec<Style>,
}

/// 差分の書式と、テーブルの中の罫線（横・縦）。
pub(crate) type Dxf = (Style, [Option<Line>; 2]);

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

/// 文字の書式の要素（`<font>`・`<rPr>` の中）を読む。書かれている項目だけを入れる。
pub(crate) fn font_item(f: &mut Style, t: &Tag<'_>, c: &Colors) {
    let on = t.flag("val").unwrap_or(true);
    let m = &mut f.more;
    match t.name {
        "b" => f.bold = Some(on),
        "i" => f.italic = Some(on),
        "strike" => m.strike = Some(on),
        "u" => {
            m.underline = Some(match t.raw("val").unwrap_or("single") {
                "none" => Underline::None,
                "double" => Underline::Double,
                "singleAccounting" => Underline::SingleLow,
                "doubleAccounting" => Underline::DoubleLow,
                _ => Underline::Single,
            });
        }
        "vertAlign" => {
            m.script = Some(match t.raw("val") {
                Some("superscript") => Script::Super,
                Some("subscript") => Script::Sub,
                _ => Script::Base,
            });
        }
        "color" => f.color = c.get(t),
        "name" | "rFont" => m.font = t.attr("val").map(|n| n.as_ref().into()),
        "sz" => m.size = t.num::<f32>("val").filter(|v| (1.0..=409.0).contains(v)),
        _ => {}
    }
}

/// 塗りつぶしを読んでいる途中。
#[derive(Clone, Debug, Default)]
struct FillXml {
    kind: Option<String>,
    fg: Option<Rgb>,
    bg: Option<Rgb>,
    gradient: Option<Gradient>,
}

impl FillXml {
    fn item(&mut self, t: &Tag<'_>, c: &Colors) {
        match t.name {
            "patternFill" => self.kind = t.raw("patternType").map(str::to_owned),
            "gradientFill" => {
                let n = |k| t.num::<f32>(k).filter(|v| v.is_finite()).unwrap_or(0.0);
                let path = t.raw("type") == Some("path");
                self.gradient = Some(Gradient {
                    angle: (!path).then(|| n("degree")),
                    center: ["left", "right", "top", "bottom"].map(|k| n(k).clamp(0.0, 1.0)),
                    stops: Vec::new(),
                });
            }
            "stop" => {
                if let Some(g) = &mut self.gradient
                    && g.stops.len() < 32
                {
                    let at = t.num::<f32>("position").filter(|v| v.is_finite());
                    g.stops.push((at.unwrap_or(0.0).clamp(0.0, 1.0), 0xFF_FFFF));
                }
            }
            "fgColor" => self.fg = c.get(t),
            "bgColor" => self.bg = c.get(t),
            "color" => {
                if let (Some(g), Some(c)) = (&mut self.gradient, c.get(t))
                    && let Some(s) = g.stops.last_mut()
                {
                    s.1 = if c == NO_COLOR { 0xFF_FFFF } else { c };
                }
            }
            _ => {}
        }
    }

    /// 書式に入れる。`diff` は差分の書式（単色の色が、地の色の側に書かれる）。
    fn put(&self, s: &mut Style, diff: bool) {
        let rgb = |c: Option<Rgb>| c.filter(|c| *c != NO_COLOR);
        if let Some(g) = &self.gradient {
            if g.stops.len() > 1 {
                s.more.pattern = Some(Pattern::Gradient(Arc::new(g.clone())));
                s.fill = Some(NO_COLOR);
            }
            return;
        }
        match self.kind.as_deref() {
            Some("none") if diff => {
                s.fill = Some(NO_COLOR);
                s.more.pattern = Some(Pattern::Plain);
            }
            Some("none") => {}
            None if !diff => {}
            None | Some("solid") => {
                s.fill = if diff {
                    self.bg.or(self.fg)
                } else {
                    // 色の指定がなければ黒で塗られる
                    Some(rgb(self.fg).unwrap_or(0))
                };
            }
            Some(k) => {
                s.fill = rgb(self.bg);
                let line = rgb(self.fg).unwrap_or(0);
                s.more.pattern = Some(Pattern::Hatch(k.into(), line));
            }
        }
    }
}

/// 罫線を読んでいる途中（辺は上・右・下・左・斜め・中の横・中の縦）。
#[derive(Clone, Debug, Default)]
struct BorderXml {
    lines: [Option<Line>; 7],
    up: bool,
    down: bool,
    at: Option<usize>,
}

fn line_style(s: &str) -> Option<LineStyle> {
    LINES.iter().find(|l| l.1 == s).map(|l| l.0)
}

/// 線の種類の名前。
const LINES: [(LineStyle, &str); 13] = [
    (LineStyle::Thin, "thin"),
    (LineStyle::Medium, "medium"),
    (LineStyle::Thick, "thick"),
    (LineStyle::Dotted, "dotted"),
    (LineStyle::Dashed, "dashed"),
    (LineStyle::Double, "double"),
    (LineStyle::Hair, "hair"),
    (LineStyle::MediumDashed, "mediumDashed"),
    (LineStyle::DashDot, "dashDot"),
    (LineStyle::MediumDashDot, "mediumDashDot"),
    (LineStyle::DashDotDot, "dashDotDot"),
    (LineStyle::MediumDashDotDot, "mediumDashDotDot"),
    (LineStyle::SlantDashDot, "slantDashDot"),
];

impl BorderXml {
    fn item(&mut self, t: &Tag<'_>, c: &Colors) {
        let side = match t.name {
            "border" => {
                self.up = t.flag("diagonalUp") == Some(true);
                self.down = t.flag("diagonalDown") == Some(true);
                return;
            }
            "color" => {
                if let (Some(i), Some(c)) = (self.at, c.get(t))
                    && let Some(l) = &mut self.lines[i]
                {
                    l.color = if c == NO_COLOR { 0 } else { c };
                }
                return;
            }
            "top" => TOP,
            "right" | "end" => RIGHT,
            "bottom" => BOTTOM,
            "left" | "start" => LEFT,
            "diagonal" => 4,
            "horizontal" => 5,
            "vertical" => 6,
            _ => return,
        };
        self.at = Some(side);
        let style = t.raw("style").and_then(line_style);
        self.lines[side] = style.map(|style| Line { style, color: 0 });
    }

    fn put(&self, s: &mut Style) {
        s.border = std::array::from_fn(|i| self.lines[i]);
        if let Some(line) = self.lines[4]
            && (self.up || self.down)
        {
            s.more.diagonal = Some(Diagonal {
                up: self.up,
                down: self.down,
                line,
            });
        }
    }
}

/// 差分の書式（`<dxf>` の中身）を、終わりまで読む。
pub(crate) fn dxf<R: io::Read>(x: &mut Xml<R>, c: &Colors) -> io::Result<Dxf> {
    let mut s = Style::default();
    let (mut fill, mut border) = (None::<FillXml>, None::<BorderXml>);
    let mut part = String::new();
    let mut open = 1;
    while open > 0 {
        match x.next()? {
            Event::Start(t) => {
                if open == 1 {
                    part = t.name.to_owned();
                }
                open += 1;
                match (part.as_str(), t.name) {
                    ("font", _) => font_item(&mut s, &t, c),
                    ("numFmt", "numFmt") => {
                        s.num_fmt = t.attr("formatCode").map(|f| f.as_ref().into());
                    }
                    ("fill", _) => fill.get_or_insert_default().item(&t, c),
                    ("border", _) => border.get_or_insert_default().item(&t, c),
                    _ => {}
                }
            }
            Event::End(_) => open -= 1,
            Event::Eof => break,
            _ => {}
        }
    }
    if let Some(f) = fill {
        f.put(&mut s, true);
    }
    let mut inner = [None; 2];
    if let Some(b) = border {
        b.put(&mut s);
        inner = [b.lines[5], b.lines[6]];
    }
    Ok((s, inner))
}

/// 標準のスタイルのフォント（テーマは空のまま）。
pub(crate) fn normal_font(b: &[u8]) -> io::Result<Option<BaseFont>> {
    let mut fonts: Vec<BaseFont> = Vec::new();
    // 標準のスタイルの書式の番号と、書式ごとのフォントの番号・縦の配置
    let (mut normal, mut xfs) = (0usize, Vec::<(usize, VAlign)>::new());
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
                    xfs.push((t.num("fontId").unwrap_or(0), VAlign::Bottom));
                }
                ("cellStyleXfs", "alignment") => {
                    if let Some(x) = xfs.last_mut() {
                        x.1 = valign(t.raw("vertical"));
                    }
                }
                ("cellStyles", "cellStyle") if t.num("builtinId") == Some(0) => {
                    normal = t.num("xfId").unwrap_or(0);
                }
                _ => {}
            },
            _ => {}
        }
    }
    let (i, valign) = xfs.get(normal).copied().unwrap_or((0, VAlign::Bottom));
    let i = if i < fonts.len() { i } else { 0 };
    let font = fonts.into_iter().nth(i).filter(|f| !f.name.is_empty());
    Ok(Some(BaseFont {
        valign,
        ..font.unwrap_or_default()
    }))
}

fn valign(s: Option<&str>) -> VAlign {
    match s {
        Some("top") => VAlign::Top,
        Some("center") => VAlign::Center,
        Some("justify") => VAlign::Justify,
        Some("distributed") => VAlign::Distributed,
        _ => VAlign::Bottom,
    }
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

pub(crate) fn read(b: &[u8], theme: &Theme, base: &BaseFont) -> io::Result<Xfs> {
    let mut colors = Colors {
        theme: theme.clone(),
        ..Colors::default()
    };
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
        for (p, c) in colors.palette.iter_mut().zip(list.into_iter().skip(8)) {
            *p = c;
        }
    }
    let mut formats: HashMap<u32, Arc<str>> = HashMap::new();
    let mut fonts: Vec<(Style, bool)> = Vec::new();
    let mut fills: Vec<FillXml> = Vec::new();
    let mut borders: Vec<BorderXml> = Vec::new();
    let mut out: Vec<Xf> = Vec::new();
    let mut dxfs: Vec<Dxf> = Vec::new();
    let mut tables: Vec<TableLook> = Vec::new();
    let mut ids: Vec<Style> = vec![Style::default()];
    let mut x = Xml::new(b);
    // 今いる節（styleSheet の直下の要素）
    let mut part = String::new();
    loop {
        let depth = x.depth();
        let mut diff = false;
        match x.next()? {
            Event::Eof => break,
            Event::End(n) => {
                if depth == 2 && n == part {
                    part.clear();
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
                    ("fonts", "font") => fonts.push(Default::default()),
                    ("fonts", n) => {
                        let Some(f) = fonts.last_mut() else { continue };
                        if matches!(n, "outline" | "shadow") {
                            f.1 |= t.flag("val").unwrap_or(true);
                        } else {
                            font_item(&mut f.0, &t, &colors);
                        }
                    }
                    ("fills", "fill") => fills.push(FillXml::default()),
                    ("fills", _) => {
                        if let Some(f) = fills.last_mut() {
                            f.item(&t, &colors);
                        }
                    }
                    ("borders", n) => {
                        if n == "border" {
                            borders.push(BorderXml::default());
                        }
                        if let Some(b) = borders.last_mut() {
                            b.item(&t, &colors);
                        }
                    }
                    ("cellXfs", "xf") => {
                        if out.len() >= MAX_XFS {
                            return Err(super::zip::invalid("書式の数が多すぎます"));
                        }
                        out.push(xf(&t, &formats, &fonts, &fills, &borders, base));
                    }
                    ("cellXfs", "alignment") => {
                        let Some(xf) = out.last_mut() else { continue };
                        alignment(&mut xf.style, &t, base);
                    }
                    ("cellXfs", "protection") => {
                        let Some(xf) = out.last_mut() else { continue };
                        let m = &mut xf.style.more;
                        m.unlocked = (t.flag("locked") == Some(false)).then_some(true);
                        m.hidden = t.flag("hidden").filter(|h| *h);
                    }
                    ("dxfs", "dxf") => diff = true,
                    ("tableStyles", "tableStyle") if tables.len() < 1000 => {
                        if let Some(n) = t.attr("name") {
                            tables.push(TableLook::new(&n));
                        }
                    }
                    ("tableStyles", "tableStyleElement") => {
                        if let (Some(l), Some(k), Some(d)) = (
                            tables.last_mut(),
                            t.raw("type").and_then(TablePart::from_name),
                            t.num::<usize>("dxfId"),
                        ) && let Some((style, inner)) = dxfs.get(d)
                        {
                            let size = t.num("size").unwrap_or(1).clamp(1, 1000);
                            l.set(k, style.clone(), *inner, size);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        if diff {
            let d = dxf(&mut x, &colors)?;
            if dxfs.len() >= MAX_XFS {
                return Err(super::zip::invalid("書式の数が多すぎます"));
            }
            dxfs.push(d);
        }
    }
    for x in &mut out {
        x.id = match ids.iter().position(|s| *s == x.style) {
            Some(i) if ids.len() <= 4096 => i as u32,
            _ => {
                ids.push(x.style.clone());
                (ids.len() - 1) as u32
            }
        };
    }
    Ok(Xfs {
        list: out,
        dxfs,
        tables,
        colors,
        codes: formats,
        fonts: fonts.into_iter().map(|f| f.0).collect(),
    })
}

fn alignment(s: &mut Style, t: &Tag<'_>, base: &BaseFont) {
    s.align = match t.raw("horizontal").unwrap_or("general") {
        "left" => Some(HAlign::Left),
        "right" => Some(HAlign::Right),
        "center" => Some(HAlign::Center),
        "fill" => Some(HAlign::Fill),
        "justify" => Some(HAlign::Justify),
        "centerContinuous" => Some(HAlign::Across),
        "distributed" => Some(HAlign::Distributed),
        _ => None,
    };
    let m = &mut s.more;
    m.valign = Some(valign(t.raw("vertical"))).filter(|v| *v != base.valign);
    m.wrap = t.flag("wrapText").filter(|w| *w);
    m.shrink = t.flag("shrinkToFit").filter(|w| *w);
    m.indent = t.num::<u8>("indent").filter(|v| *v > 0);
    m.rotation = t
        .num::<u8>("textRotation")
        .filter(|v| matches!(v, 1..=180 | 255));
}

fn xf(
    t: &Tag<'_>,
    formats: &HashMap<u32, Arc<str>>,
    fonts: &[(Style, bool)],
    fills: &[FillXml],
    borders: &[BorderXml],
    base: &BaseFont,
) -> Xf {
    let mut s = Style::default();
    let mut lost = Vec::new();
    if let Some((f, effect)) = fonts.get(t.num("fontId").unwrap_or(0usize)) {
        s = plain_font(f.clone(), base);
        // 既定の文字と同じ黒は「自動」にする（暗い画面でも読めるように）
        let first = fonts[0].0.color.unwrap_or(0);
        s.color = s
            .color
            .filter(|&c| c != NO_COLOR && !(c == 0 && (first == 0 || first == NO_COLOR)));
        if *effect {
            lost.push("文字の影・中抜き");
        }
    }
    let id = t.num("numFmtId").unwrap_or(0);
    s.num_fmt = formats
        .get(&id)
        .cloned()
        .or_else(|| builtin(id).map(Arc::from))
        .filter(|f| !f.eq_ignore_ascii_case("general"));
    if let Some(f) = fills.get(t.num("fillId").unwrap_or(0usize)) {
        f.put(&mut s, false);
    }
    if let Some(b) = borders.get(t.num("borderId").unwrap_or(0usize)) {
        b.put(&mut s);
    }
    // 配置の指定がなければ下に寄せる
    s.more.valign = Some(VAlign::Bottom).filter(|v| *v != base.valign);
    Xf {
        id: 0,
        style: s,
        lost,
    }
}

/// 標準と同じ項目を除く。
fn plain_font(mut f: Style, base: &BaseFont) -> Style {
    f.bold = f.bold.filter(|b| *b);
    f.italic = f.italic.filter(|b| *b);
    let m = &mut f.more;
    m.strike = m.strike.filter(|b| *b);
    m.underline = m.underline.filter(|u| *u != Underline::None);
    m.script = m.script.filter(|u| *u != Script::Base);
    m.font = m.font.take().filter(|n| **n != *base.name);
    m.size = m.size.filter(|v| (v - base.size).abs() > 1e-3);
    f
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
    dxfs: Parts,
    /// テーブルの見た目（数と中身）
    tables: (usize, String),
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

/// 文字の書式の要素（`<font>` の中身）。`full` でなければ、指定のある項目だけ（差分の書式）。
pub(crate) fn font_xml(s: &Style, base: &BaseFont, full: bool, name: &str) -> String {
    let mut o = String::new();
    let m = &s.more;
    let mut on = |v: Option<bool>, n: &str| match v {
        Some(true) => {
            let _ = write!(o, "<{n}/>");
        }
        Some(false) if !full => {
            let _ = write!(o, "<{n} val=\"0\"/>");
        }
        _ => {}
    };
    on(s.bold, "b");
    on(s.italic, "i");
    on(m.strike, "strike");
    let line = match m.underline {
        Some(Underline::Single) => "<u/>",
        Some(Underline::Double) => "<u val=\"double\"/>",
        Some(Underline::SingleLow) => "<u val=\"singleAccounting\"/>",
        Some(Underline::DoubleLow) => "<u val=\"doubleAccounting\"/>",
        Some(Underline::None) if !full => "<u val=\"none\"/>",
        _ => "",
    };
    let script = match m.script {
        Some(Script::Super) => "<vertAlign val=\"superscript\"/>",
        Some(Script::Sub) => "<vertAlign val=\"subscript\"/>",
        _ => "",
    };
    let own = m.font.as_deref().filter(|n| !n.is_empty());
    let size = m.size.filter(|v| *v > 0.0);
    // 要素の順は決まっている（セルの文字の中では、名前が先）
    let mut color = String::new();
    match s.color {
        Some(c) if c != NO_COLOR => {
            let _ = write!(color, "<color rgb=\"FF{c:06X}\"/>");
        }
        Some(_) if !full => color.push_str("<color auto=\"1\"/>"),
        _ if full => color.push_str("<color theme=\"1\"/>"),
        _ => {}
    }
    o.push_str(line);
    o.push_str(script);
    if full || size.is_some() {
        let _ = write!(o, "<sz val=\"{}\"/>", size.unwrap_or(base.size));
    }
    o.push_str(&color);
    match own {
        Some(n) => {
            let _ = write!(o, "<{name} val=\"{}\"/>", esc(n));
            // 日本語の名前のフォントは、文字の集合も書く
            if !n.is_ascii() {
                o.push_str("<charset val=\"128\"/>");
            }
        }
        None if full => {
            let _ = write!(o, "<{name} val=\"{}\"/>", esc(&base.name));
            if let Some(f) = base.family {
                let _ = write!(o, "<family val=\"{f}\"/>");
            }
            if let Some(c) = base.charset {
                let _ = write!(o, "<charset val=\"{c}\"/>");
            }
            if base.minor {
                o.push_str("<scheme val=\"minor\"/>");
            }
        }
        None => {}
    }
    o
}

/// 塗りつぶし（なければ `None`）。
fn fill_xml(s: &Style, diff: bool) -> Option<String> {
    let rgb = |n: &str, c: Rgb| format!("<{n} rgb=\"FF{c:06X}\"/>");
    let body = match &s.more.pattern {
        Some(Pattern::Gradient(g)) => {
            let mut o = String::from("<gradientFill");
            match g.angle {
                Some(a) if a != 0.0 => {
                    let _ = write!(o, " degree=\"{a}\"");
                }
                Some(_) => {}
                None => {
                    o.push_str(" type=\"path\"");
                    for (n, v) in ["left", "right", "top", "bottom"].iter().zip(g.center) {
                        if v != 0.0 {
                            let _ = write!(o, " {n}=\"{v}\"");
                        }
                    }
                }
            }
            o.push('>');
            for (p, c) in &g.stops {
                let _ = write!(o, "<stop position=\"{p}\">{}</stop>", rgb("color", *c));
            }
            o + "</gradientFill>"
        }
        Some(Pattern::Hatch(k, c)) => {
            let bg = s.fill_rgb().map_or_else(
                || "<bgColor indexed=\"65\"/>".to_owned(),
                |c| rgb("bgColor", c),
            );
            format!(
                "<patternFill patternType=\"{}\">{}{bg}</patternFill>",
                esc(k),
                rgb("fgColor", *c)
            )
        }
        _ => match s.fill {
            Some(NO_COLOR) if diff => "<patternFill patternType=\"none\"/>".into(),
            Some(c) if diff => format!("<patternFill>{}</patternFill>", rgb("bgColor", c)),
            None | Some(NO_COLOR) => return None,
            Some(c) => format!(
                "<patternFill patternType=\"solid\">{}<bgColor indexed=\"64\"/></patternFill>",
                rgb("fgColor", c)
            ),
        },
    };
    Some(format!("<fill>{body}</fill>"))
}

/// 罫線。`inner` はテーブルの中の線（横・縦）。
fn border_xml(s: &Style, inner: Option<&[Option<Line>; 2]>) -> String {
    let mut b = String::from("<border");
    let d = s.more.diagonal;
    if let Some(d) = d {
        for (on, n) in [(d.up, "diagonalUp"), (d.down, "diagonalDown")] {
            if on {
                let _ = write!(b, " {n}=\"1\"");
            }
        }
    }
    b.push('>');
    let mut line = |n: &str, l: Option<Line>| match l.filter(|l| l.style != LineStyle::None) {
        None => {
            let _ = write!(b, "<{n}/>");
        }
        Some(l) => {
            let st = LINES
                .iter()
                .find(|x| x.0 == l.style)
                .map_or("thin", |x| x.1);
            let color = if l.color == NO_COLOR || l.color == 0 {
                "auto=\"1\"".to_owned()
            } else {
                format!("rgb=\"FF{:06X}\"", l.color)
            };
            let _ = write!(b, "<{n} style=\"{st}\"><color {color}/></{n}>");
        }
    };
    for (i, n) in [
        (LEFT, "left"),
        (RIGHT, "right"),
        (TOP, "top"),
        (BOTTOM, "bottom"),
    ] {
        line(n, s.border[i]);
    }
    match inner {
        // 差分の書式では、中の線は縦・横の順
        Some([h, v]) => {
            line("vertical", *v);
            line("horizontal", *h);
        }
        None => line("diagonal", d.map(|d| d.line)),
    }
    b.push_str("</border>");
    b
}

/// テーブルの見た目を、`.yys` に置く形（`styles.xml` と同じ XML）にする。
pub(crate) fn looks_text(list: &[TableLook]) -> String {
    let mut w = Writer::new(Arc::default());
    list.iter().for_each(|l| w.table_look(l));
    w.finish()
}

pub(crate) fn looks_from(s: &str) -> Vec<TableLook> {
    read(s.as_bytes(), &Theme::default(), &BaseFont::default())
        .map(|x| x.tables)
        .unwrap_or_default()
}

/// 差分の書式（`<dxf>`）。
pub(crate) fn dxf_xml(s: &Style, inner: &[Option<Line>; 2], tag: &str) -> String {
    let mut o = format!("<{tag}>");
    let font = font_xml(s, &BaseFont::default(), false, "name");
    if !font.is_empty() {
        let _ = write!(o, "<font>{font}</font>");
    }
    if let Some(f) = &s.num_fmt {
        let id = builtin_id(f).unwrap_or(300);
        let _ = write!(o, "<numFmt numFmtId=\"{id}\" formatCode=\"{}\"/>", esc(f));
    }
    if let Some(f) = fill_xml(s, true) {
        o.push_str(&f);
    }
    if s.border.iter().chain(inner).any(Option::is_some) {
        o.push_str(&border_xml(s, Some(inner)));
    }
    let _ = write!(o, "</{tag}>");
    o
}

/// 文字の配置（標準のままなら `None`）。
fn alignment_xml(s: &Style, base: VAlign) -> (bool, String) {
    let mut o = String::from("<alignment");
    let h = match s.align {
        Some(HAlign::Left) => "left",
        Some(HAlign::Center) => "center",
        Some(HAlign::Right) => "right",
        Some(HAlign::Fill) => "fill",
        Some(HAlign::Justify) => "justify",
        Some(HAlign::Across) => "centerContinuous",
        Some(HAlign::Distributed) => "distributed",
        None | Some(HAlign::General) => "",
    };
    if !h.is_empty() {
        let _ = write!(o, " horizontal=\"{h}\"");
    }
    let m = &s.more;
    let v = match m.valign.unwrap_or(base) {
        VAlign::Top => "top",
        VAlign::Center => "center",
        VAlign::Bottom => "",
        VAlign::Justify => "justify",
        VAlign::Distributed => "distributed",
    };
    if !v.is_empty() {
        let _ = write!(o, " vertical=\"{v}\"");
    }
    let mut set = !h.is_empty() || m.valign.is_some_and(|v| v != base);
    if let Some(r) = m.rotation.filter(|r| *r != 0) {
        let _ = write!(o, " textRotation=\"{r}\"");
        set = true;
    }
    if m.wrap == Some(true) {
        o.push_str(" wrapText=\"1\"");
        set = true;
    }
    if let Some(i) = m.indent.filter(|i| *i != 0) {
        let _ = write!(o, " indent=\"{i}\"");
        set = true;
    }
    if m.shrink == Some(true) {
        o.push_str(" shrinkToFit=\"1\"");
        set = true;
    }
    if o == "<alignment" {
        return (set, String::new());
    }
    (set, o + "/>")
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

    /// 差分の書式の番号。
    pub(crate) fn dxf(&mut self, s: &Style, inner: &[Option<Line>; 2]) -> usize {
        self.dxfs.add(dxf_xml(s, inner, "dxf"))
    }

    /// `<dxf>` の XML のまま足す。
    pub(crate) fn raw_dxf(&mut self, xml: &str) -> usize {
        let ok = xml.starts_with("<dxf") && Elem::parse(xml.as_bytes()).is_ok();
        self.dxfs.add(if ok { xml } else { "<dxf/>" }.to_owned())
    }

    /// ブックのテーブルの見た目を足す。
    pub(crate) fn table_look(&mut self, l: &TableLook) {
        let mut o = String::new();
        let mut n = 0;
        for (part, p) in l.parts() {
            let id = self.dxf(&p.style, &p.inner);
            let _ = write!(o, "<tableStyleElement type=\"{}\"", part.name());
            if p.size > 1 {
                let _ = write!(o, " size=\"{}\"", p.size);
            }
            let _ = write!(o, " dxfId=\"{id}\"/>");
            n += 1;
        }
        let _ = write!(
            self.tables.1,
            "<tableStyle name=\"{}\" pivot=\"0\" count=\"{n}\">{o}</tableStyle>",
            esc(&l.name)
        );
        self.tables.0 += 1;
    }

    /// 表示形式の番号。
    pub(crate) fn format(&mut self, f: &str) -> u32 {
        if f.eq_ignore_ascii_case("general") || f.is_empty() {
            return 0;
        }
        builtin_id(f).unwrap_or_else(|| {
            let i = self
                .formats
                .iter()
                .position(|x| **x == *f)
                .unwrap_or_else(|| {
                    self.formats.push(f.to_owned());
                    self.formats.len() - 1
                });
            176 + i as u32
        })
    }

    /// ふりがなの文字のフォントの番号。
    pub(crate) fn face(&mut self, f: &crate::ruby::Face) -> usize {
        let mut s = Style {
            color: f.color.or(Some(NO_COLOR)),
            bold: Some(f.bold),
            italic: Some(f.italic),
            ..Style::default()
        };
        s.more.size = Some(f.size as f32 / 100.0);
        s.more.font = (!f.name.is_empty()).then(|| f.name.clone());
        let font = format!("<font>{}</font>", font_xml(&s, &self.base, true, "name"));
        self.fonts.add(font)
    }

    /// 書式の番号。
    pub(crate) fn id(&mut self, s: &Style) -> u32 {
        let font = format!("<font>{}</font>", font_xml(s, &self.base, true, "name"));
        let font = self.fonts.add(font);
        let fill = fill_xml(s, false).map_or(0, |f| self.fills.add(f));
        let border = self.borders.add(border_xml(s, None));
        let fmt = s.num_fmt.as_ref().map_or(0, |f| self.format(f));
        let (aligned, align) = alignment_xml(s, self.base.valign);
        let mut xf = format!(
            "<xf numFmtId=\"{fmt}\" fontId=\"{font}\" fillId=\"{fill}\" borderId=\"{border}\" xfId=\"0\""
        );
        let guard = s.more.unlocked == Some(true) || s.more.hidden == Some(true);
        for (on, n) in [
            (fmt != 0, "NumberFormat"),
            (font != 0, "Font"),
            (fill != 0, "Fill"),
            (border != 0, "Border"),
            (aligned, "Alignment"),
            (guard, "Protection"),
        ] {
            if on {
                let _ = write!(xf, " apply{n}=\"1\"");
            }
        }
        xf.push('>');
        xf.push_str(&align);
        if guard {
            xf.push_str("<protection");
            if s.more.unlocked == Some(true) {
                xf.push_str(" locked=\"0\"");
            }
            if s.more.hidden == Some(true) {
                xf.push_str(" hidden=\"1\"");
            }
            xf.push_str("/>");
        }
        xf.push_str("</xf>");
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
            "<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\">{}</xf></cellStyleXfs><cellXfs count=\"{}\">{}</cellXfs><cellStyles count=\"1\"><cellStyle name=\"標準\" xfId=\"0\" builtinId=\"0\"/></cellStyles><dxfs count=\"{}\">{}</dxfs><tableStyles count=\"{}\" defaultTableStyle=\"TableStyleMedium2\" defaultPivotStyle=\"PivotStyleLight16\">{}</tableStyles></styleSheet>",
            alignment_xml(&Style::default(), self.base.valign).1,
            self.index.len(),
            self.xfs,
            self.dxfs.0.len(),
            self.dxfs.1,
            self.tables.0,
            self.tables.1
        );
        o
    }
}

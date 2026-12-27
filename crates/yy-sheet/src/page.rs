//! 印刷のページ分けと、ヘッダー・フッターの文字。

use crate::extra::Print;
use crate::style::Rect;

/// 続いた行・列の範囲（始め・終わり）の並び。
type Spans = Vec<(u64, u64)>;

/// 1 インチの長さ（DIP）。
pub const INCH: f64 = 96.0;
/// 既定の余白（インチ。左・右・上・下・ヘッダー・フッター）。
pub const MARGINS: [f64; 6] = [0.7, 0.7, 0.75, 0.75, 0.3, 0.3];
/// 作るページの数の上限。
pub const MAX_PAGES: usize = 20_000;
/// 印刷する行の数の上限（`.xlsx` の行の数）。
const MAX_ROWS: u64 = 1_048_576;

/// 用紙（番号・名前・幅と高さの 0.1 mm）。
pub const PAPERS: [(u32, &str, u32, u32); 26] = [
    (9, "A4", 2100, 2970),
    (8, "A3", 2970, 4200),
    (11, "A5", 1480, 2100),
    (70, "A6", 1050, 1480),
    (66, "A2", 4200, 5940),
    (12, "B4 (JIS)", 2570, 3640),
    (13, "B5 (JIS)", 1820, 2570),
    (88, "B6 (JIS)", 1280, 1820),
    (1, "レター", 2159, 2794),
    (5, "リーガル", 2159, 3556),
    (3, "タブロイド", 2794, 4318),
    (4, "レジャー", 4318, 2794),
    (6, "ステートメント", 1397, 2159),
    (7, "エグゼクティブ", 1842, 2667),
    (14, "フォリオ", 2159, 3302),
    (43, "はがき", 1000, 1480),
    (69, "往復はがき", 2000, 1480),
    (20, "封筒 #10", 1048, 2413),
    (27, "封筒 DL", 1100, 2200),
    (28, "封筒 C5", 1620, 2290),
    (73, "封筒 長形 3 号", 1200, 2350),
    (74, "封筒 長形 4 号", 900, 2050),
    (71, "封筒 角形 2 号", 2400, 3320),
    (72, "封筒 角形 3 号", 2160, 2770),
    (33, "封筒 B4", 2500, 3530),
    (34, "封筒 B5", 1760, 2500),
];

/// 用紙の幅と高さ（DIP。向きも合わせる）。
pub fn paper_size(p: &Print) -> (f32, f32) {
    let own = PAPERS.iter().find(|x| x.0 == p.paper).unwrap_or(&PAPERS[0]);
    let dip = |v: u32| (f64::from(v) / 254.0 * INCH) as f32;
    let (w, h) = (dip(own.2), dip(own.3));
    if p.landscape { (h, w) } else { (w, h) }
}

pub fn margins(p: &Print) -> [f32; 6] {
    let m = p.margins.unwrap_or(MARGINS);
    m.map(|v| (v.clamp(0.0, 40.0) * INCH) as f32)
}

/// 1 ページに出す行・列（両端を含む）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Page {
    pub rows: (u64, u64),
    pub cols: (u32, u32),
    /// 印刷タイトルの行・列を繰り返す
    pub title_rows: Option<(u64, u64)>,
    pub title_cols: Option<(u32, u32)>,
}

/// ページの並び。
#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// 拡大・縮小（1 が 100%）
    pub scale: f32,
    pub pages: Vec<Page>,
    /// 改ページの行・列（この前で分ける）
    pub row_starts: Vec<u64>,
    pub col_starts: Vec<u32>,
}

/// 行・列の大きさ（DIP。非表示は 0）。
pub struct Sizes<'a> {
    pub row: &'a dyn Fn(u64) -> f32,
    pub col: &'a dyn Fn(u32) -> f32,
    /// 見出しも出すときの、行の見出しの幅と列の見出しの高さ
    pub heads: (f32, f32),
}

/// 1 つの向きを分ける。`sizes[i]` は `from + i` の大きさ。
fn cut(
    from: u64,
    sizes: &[f32],
    room: f32,
    titles: Option<(u64, u64)>,
    title: f32,
    breaks: &[u64],
) -> Spans {
    let mut out = Vec::new();
    let mut start = 0;
    let mut used = 0.0f32;
    let space = |start: usize| {
        let after = titles.is_some_and(|t| from + start as u64 > t.0);
        // 見出しが大きすぎるときも、少しは進める
        if after {
            (room - title).max(room * 0.05)
        } else {
            room
        }
    };
    for (i, s) in sizes.iter().enumerate() {
        let at = from + i as u64;
        let forced = i > start && breaks.binary_search(&at).is_ok();
        if i > start && (forced || used + s > space(start) + 0.01) {
            out.push((from + start as u64, at - 1));
            if out.len() >= MAX_PAGES {
                return out;
            }
            start = i;
            used = 0.0;
        }
        used += s;
    }
    if !sizes.is_empty() {
        out.push((from + start as u64, from + sizes.len() as u64 - 1));
    }
    out
}

/// 範囲をページに分ける。
pub fn plan(p: &Print, areas: &[Rect], sizes: &Sizes<'_>) -> Plan {
    let (pw, ph) = paper_size(p);
    let m = margins(p);
    let room = |scale: f32| {
        (
            ((pw - m[0] - m[1]) / scale - sizes.heads.0).max(8.0),
            ((ph - m[2] - m[3]) / scale - sizes.heads.1).max(8.0),
        )
    };
    struct Part {
        rows: (u64, Vec<f32>),
        cols: (u64, Vec<f32>),
    }
    let parts: Vec<Part> = areas
        .iter()
        .map(|a| {
            let bottom = a.bottom.min(MAX_ROWS - 1);
            let right = a.right.min(16_383);
            Part {
                rows: (a.top, (a.top..=bottom).map(sizes.row).collect()),
                cols: (u64::from(a.left), (a.left..=right).map(sizes.col).collect()),
            }
        })
        .collect();
    let title = |t: Option<(u64, u64)>, f: &dyn Fn(u64) -> f32| -> f32 {
        t.map_or(0.0, |(a, b)| (a..=b.min(a + 10_000)).map(f).sum())
    };
    let title_cols = p.title_cols.map(|t| (u64::from(t.0), u64::from(t.1)));
    let title_h = title(p.title_rows, sizes.row);
    let title_w = title(title_cols, &|c| (sizes.col)(c as u32));
    let col_breaks: Vec<u64> = p.col_breaks.iter().map(|c| u64::from(*c)).collect();
    let (row_breaks, col_breaks): (&[u64], &[u64]) = if p.fit.is_some() {
        // ページ数に合わせるときは、手動の改ページを使わない
        (&[], &[])
    } else {
        (&p.row_breaks, &col_breaks)
    };
    let cuts = |scale: f32| -> Vec<(Spans, Spans)> {
        let (w, h) = room(scale);
        parts
            .iter()
            .map(|x| {
                (
                    cut(x.rows.0, &x.rows.1, h, p.title_rows, title_h, row_breaks),
                    cut(x.cols.0, &x.cols.1, w, title_cols, title_w, col_breaks),
                )
            })
            .collect()
    };
    let scale = match p.fit {
        None if p.scale == 0 => 1.0,
        None => p.scale.clamp(10, 400) as f32 / 100.0,
        Some((w, h)) => {
            let fits = |percent: u32| {
                let c = cuts(percent as f32 / 100.0);
                let down: usize = c.iter().map(|x| x.0.len()).sum();
                let across = c.iter().map(|x| x.1.len()).max().unwrap_or(0);
                (w == 0 || across <= w as usize) && (h == 0 || down <= h as usize)
            };
            // 入るうちでいちばん大きいもの
            let (mut lo, mut hi) = (10u32, 100u32);
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                if fits(mid) {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            lo as f32 / 100.0
        }
    };
    let mut out = Plan {
        scale,
        ..Plan::default()
    };
    for (rows, cols) in cuts(scale) {
        out.row_starts.extend(rows.iter().map(|r| r.0));
        out.col_starts.extend(cols.iter().map(|c| c.0 as u32));
        let mut push = |r: (u64, u64), c: (u64, u64)| {
            if out.pages.len() < MAX_PAGES {
                out.pages.push(Page {
                    rows: r,
                    cols: (c.0 as u32, c.1 as u32),
                    title_rows: p
                        .title_rows
                        .filter(|t| r.0 > t.0)
                        .map(|t| (t.0, t.1.min(r.0 - 1))),
                    title_cols: p
                        .title_cols
                        .filter(|t| c.0 > u64::from(t.0))
                        .map(|t| (t.0, t.1.min(c.0 as u32 - 1))),
                });
            }
        };
        if p.over {
            for r in &rows {
                cols.iter().for_each(|c| push(*r, *c));
            }
        } else {
            for c in &cols {
                rows.iter().for_each(|r| push(*r, *c));
            }
        }
    }
    out.row_starts.sort_unstable();
    out.row_starts.dedup();
    out.col_starts.sort_unstable();
    out.col_starts.dedup();
    out
}

/// ヘッダー・フッターの記号に入れる値。
#[derive(Clone, Debug, Default)]
pub struct Values {
    pub page: i64,
    pub pages: i64,
    pub date: String,
    pub time: String,
    pub file: String,
    pub folder: String,
    pub sheet: String,
}

/// 同じ書式の文字の続き。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub text: String,
    /// フォント（なければシートの標準）
    pub font: Option<String>,
    pub size: Option<f32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// 上付き（1）・下付き（-1）
    pub script: i8,
    pub color: u32,
    /// 画像（`&G`）。`text` は 1 文字の目印
    pub picture: bool,
}

const PLAIN: Run = Run {
    text: String::new(),
    font: None,
    size: None,
    bold: false,
    italic: false,
    underline: false,
    strike: false,
    script: 0,
    color: 0,
    picture: false,
};

/// ヘッダー・フッターの文字列を、左・中央・右の文字にする。
pub fn head_runs(text: &str, v: &Values) -> [Vec<Run>; 3] {
    let mut out: [Vec<Run>; 3] = Default::default();
    let mut at = 1;
    let mut now = PLAIN;
    let mut it = text.chars().peekable();
    let put = |out: &mut [Vec<Run>; 3], at: usize, now: &Run, t: &str| {
        if t.is_empty() {
            return;
        }
        match out[at].last_mut() {
            Some(r)
                if (Run {
                    text: String::new(),
                    ..r.clone()
                }) == *now =>
            {
                r.text.push_str(t)
            }
            _ => out[at].push(Run {
                text: t.to_owned(),
                ..now.clone()
            }),
        }
    };
    while let Some(c) = it.next() {
        if c == '\r' {
            continue;
        }
        if c != '&' {
            put(&mut out, at, &now, c.encode_utf8(&mut [0; 4]));
            continue;
        }
        let Some(k) = it.next() else { break };
        match k.to_ascii_uppercase() {
            'L' | 'C' | 'R' => {
                at = match k.to_ascii_uppercase() {
                    'L' => 0,
                    'C' => 1,
                    _ => 2,
                };
                now = PLAIN;
            }
            'P' => {
                // `&P+1`・`&P-1`
                let mut add = 0;
                let mut ahead = it.clone();
                if let Some(sign @ ('+' | '-')) = ahead.next() {
                    let digits: String = ahead.take_while(char::is_ascii_digit).take(6).collect();
                    if let Ok(n) = digits.parse::<i64>() {
                        add = if sign == '-' { -n } else { n };
                        it.by_ref().take(digits.len() + 1).for_each(drop);
                    }
                }
                put(&mut out, at, &now, &(v.page + add).to_string());
            }
            'N' => put(&mut out, at, &now, &v.pages.to_string()),
            'D' => put(&mut out, at, &now, &v.date),
            'T' => put(&mut out, at, &now, &v.time),
            'F' => put(&mut out, at, &now, &v.file),
            'Z' => put(&mut out, at, &now, &v.folder),
            'A' => put(&mut out, at, &now, &v.sheet),
            '&' => put(&mut out, at, &now, "&"),
            'B' => now.bold = !now.bold,
            'I' => now.italic = !now.italic,
            'U' | 'E' => now.underline = !now.underline,
            'S' => now.strike = !now.strike,
            'X' => now.script = i8::from(now.script != 1),
            'Y' => now.script = -i8::from(now.script != -1),
            'K' => {
                let code: String = it.by_ref().take(6).collect();
                now.color = u32::from_str_radix(&code, 16).unwrap_or(0);
            }
            '"' => {
                let name: String = it.by_ref().take_while(|c| *c != '"').collect();
                let (font, style) = name.split_once(',').unwrap_or((&name, ""));
                if !font.is_empty() && font != "-" {
                    now.font = Some(font.to_owned());
                }
                let s = style.to_lowercase();
                now.bold = s.contains("bold") || s.contains("太字");
                now.italic = s.contains("italic") || s.contains("斜体");
            }
            '0'..='9' => {
                let mut n = k.to_digit(10).unwrap_or(0);
                while let Some(d) = it.peek().and_then(|c| c.to_digit(10)).filter(|_| n < 100) {
                    n = n * 10 + d;
                    it.next();
                }
                now.size = Some((n as f32).clamp(1.0, 409.0));
            }
            'G' => out[at].push(Run {
                text: "\u{FFFC}".into(),
                picture: true,
                ..now.clone()
            }),
            _ => {}
        }
    }
    out
}

/// 左・中央・右に分けた、記号の付いたままの文字列。
pub fn head_parts(text: &str) -> [String; 3] {
    let mut out: [String; 3] = Default::default();
    let mut at = 1;
    let mut it = text.chars();
    while let Some(c) = it.next() {
        if c != '&' {
            out[at].push(c);
            continue;
        }
        match it.next() {
            Some('L' | 'l') => at = 0,
            Some('C' | 'c') => at = 1,
            Some('R' | 'r') => at = 2,
            Some(k) => {
                out[at].push('&');
                out[at].push(k);
                if k == '"' {
                    for c in it.by_ref() {
                        out[at].push(c);
                        if c == '"' {
                            break;
                        }
                    }
                }
            }
            None => {}
        }
    }
    out
}

/// [`head_parts`] の逆。
pub fn head_text(parts: &[String; 3]) -> String {
    let mut out = String::new();
    for (mark, p) in ["&L", "&C", "&R"].iter().zip(parts) {
        if !p.is_empty() {
            out.push_str(mark);
            out.push_str(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes<'a>() -> Sizes<'a> {
        Sizes {
            row: &|r| if r == 5 { 0.0 } else { 20.0 },
            col: &|_| 72.0,
            heads: (0.0, 0.0),
        }
    }

    #[test]
    fn pages_follow_the_paper_breaks_and_titles() {
        // A4 の中は 659 × 979 DIP: 9 列・48 行（非表示の 1 行は数えない）
        let p = Print::default();
        let a = [Rect::new(0, 0, 99, 11)];
        let x = plan(&p, &a, &sizes());
        let rows: Vec<_> = x.pages.iter().map(|p| p.rows).collect();
        assert_eq!(rows[..3], [(0, 48), (49, 96), (97, 99)]);
        assert_eq!(x.pages[0].cols, (0, 8));
        assert_eq!(x.pages[3].cols, (9, 11));

        let p = Print {
            over: true,
            title_rows: Some((0, 1)),
            row_breaks: vec![10],
            ..Print::default()
        };
        let x = plan(&p, &a, &sizes());
        assert_eq!(x.pages[1].cols, (9, 11));
        assert_eq!(x.pages[0].title_rows, None);
        assert_eq!(
            (x.pages[2].rows, x.pages[2].title_rows),
            ((10, 55), Some((0, 1)))
        );
        assert_eq!(x.row_starts, [0, 10, 56]);

        let p = Print {
            fit: Some((1, 0)),
            ..Print::default()
        };
        let x = plan(&p, &a, &sizes());
        assert_eq!(x.scale, 0.76);
        assert!(x.pages.iter().all(|p| p.cols == (0, 11)));
        let p = Print {
            fit: Some((1, 1)),
            ..Print::default()
        };
        assert_eq!(plan(&p, &a, &sizes()).pages.len(), 1);
    }

    #[test]
    fn heads_replace_codes() {
        let v = Values {
            page: 3,
            pages: 9,
            sheet: "表".into(),
            ..Values::default()
        };
        let t = "&L&\"Arial,太字\"&14&A &&&R&P+2/&N&C&KFF0000中&U央";
        let [l, c, r] = head_runs(t, &v);
        assert_eq!(
            (l[0].text.as_str(), l[0].bold, l[0].size),
            ("表 &", true, Some(14.0))
        );
        assert_eq!(l[0].font.as_deref(), Some("Arial"));
        assert_eq!((c.len(), c[0].color, c[1].underline), (2, 0xFF_0000, true));
        assert_eq!(r[0].text, "5/9");
        assert_eq!(
            head_text(&head_parts(t)),
            "&L&\"Arial,太字\"&14&A &&&C&KFF0000中&U央&R&P+2/&N"
        );
        // 途中で切れた記号でも止まらない
        for t in ["&", "&\"", "&K12", "&P+", "&9999999999"] {
            head_runs(t, &v);
            head_parts(t);
        }
    }
}

//! 図形の XML から、画面に出す中身を読み取る。

use std::borrow::Cow;

use super::geometry::eccentric;
use super::node::Node;
use super::{
    Body, Dash, Geometry, Head, HeadKind, Link, Outline, Para, Part, Picture, REL, Run, Step,
    Stroke, Target, Turn, View, lum,
};
use crate::xlsx::styles::{Theme, hex};
use crate::xlsx::xml::{Event, Xml};

/// 1 つの図の中の形の数の上限（グループの中も数える）。
const MAX_PARTS: usize = 5000;
/// 自由な形の点の数の上限。
const MAX_STEPS: usize = 50_000;

/// 図形の見た目を決めるテーマ。
#[derive(Clone, Debug)]
pub struct Look {
    pub(crate) theme: Theme,
    /// 線の太さ（ポイント。細い・中・太い）
    pub(crate) lines: [f32; 3],
    /// 書体（本文・見出しの、英数字と日本語）
    fonts: [[String; 2]; 2],
}

impl Default for Look {
    fn default() -> Look {
        Look {
            theme: Theme::default(),
            lines: [0.5, 1.0, 1.5],
            fonts: [(); 2].map(|()| [(); 2].map(|()| "游ゴシック".to_owned())),
        }
    }
}

impl Look {
    /// 色の一覧（テーマの 10 色と、その明るさ・暗さを変えた 5 行。Excel と同じ並び）。
    pub fn palette(&self) -> [[crate::style::Rgb; 10]; 6] {
        const LIGHT: [f64; 5] = [-0.05, -0.15, -0.25, -0.35, -0.5];
        const DARK: [f64; 5] = [0.5, 0.35, 0.25, 0.15, 0.05];
        const PALE: [f64; 5] = [-0.1, -0.25, -0.5, -0.75, -0.9];
        const OTHER: [f64; 5] = [0.8, 0.6, 0.4, -0.25, -0.5];
        // 背景 1・文字 1・背景 2・文字 2・アクセント 1〜6
        let base = [1, 0, 3, 2, 4, 5, 6, 7, 8, 9].map(|i| self.theme.0[i]);
        std::array::from_fn(|r| {
            std::array::from_fn(|c| {
                if r == 0 {
                    return base[c];
                }
                let v = base[c];
                let sum = (v >> 16 & 0xFF) + (v >> 8 & 0xFF) + (v & 0xFF);
                let t = match (c, sum) {
                    (0..4, 700..) => LIGHT,
                    (0..4, ..=65) => DARK,
                    (0..4, 480..) => PALE,
                    _ => OTHER,
                };
                crate::xlsx::styles::tint(v, t[r - 1])
            })
        })
    }

    pub(crate) fn read(theme: &[u8]) -> std::io::Result<Look> {
        let mut look = Look {
            theme: Theme::read(theme)?,
            ..Look::default()
        };
        let mut x = Xml::new(theme);
        let mut n = None;
        let mut font: Option<usize> = None;
        let mut fonts: [[String; 2]; 2] = Default::default();
        loop {
            match x.next()? {
                Event::Start(t) => match (t.name, n) {
                    ("minorFont", _) => font = Some(0),
                    ("majorFont", _) => font = Some(1),
                    ("latin" | "ea" | "font", _) => {
                        if let (Some(i), Some(f)) = (font, t.attr("typeface"))
                            && !f.is_empty()
                        {
                            match (t.name, t.attr("script").as_deref()) {
                                ("latin", _) => fonts[i][0] = f.into_owned(),
                                ("ea", _) => fonts[i][1] = f.into_owned(),
                                // 日本語の書体の指定がなければ、文字の種類ごとの表から
                                (_, Some("Jpan")) if fonts[i][1].is_empty() => {
                                    fonts[i][1] = f.into_owned();
                                }
                                _ => {}
                            }
                        }
                    }
                    ("lnStyleLst", _) => n = Some(0),
                    ("ln", Some(i)) => {
                        if let (Some(w), Some(l)) = (t.num::<f32>("w"), look.lines.get_mut(i))
                            && (0.0..=20_116_800.0).contains(&w)
                        {
                            *l = w / 12_700.0;
                        }
                        n = Some(i + 1);
                    }
                    _ => {}
                },
                Event::End("minorFont" | "majorFont") => font = None,
                Event::End("lnStyleLst") | Event::Eof => {
                    look.fonts = fonts;
                    return Ok(look);
                }
                _ => {}
            }
        }
    }
}

impl Look {
    /// 書体の名前（`+mn-lt` などのテーマの書体は、その名前にする）。
    fn font(&self, name: &str) -> String {
        let i = match name.get(..3) {
            Some("+mn") => 0,
            Some("+mj") => 1,
            _ => return name.to_owned(),
        };
        self.fonts[i][usize::from(name.ends_with("-ea"))].clone()
    }
}

/// 英数字と日本語の文字の境で切る（書体が違うため）。どちらでもない文字は前に続ける。
fn scripts(text: &str) -> Vec<(bool, &str)> {
    let mut out: Vec<(bool, usize)> = Vec::new();
    for (i, c) in text.char_indices() {
        let wide = u32::from(c) >= 0x2E80;
        match out.last() {
            None => out.push((wide, 0)),
            Some(&(w, _)) if w != wide && !c.is_whitespace() => out.push((wide, i)),
            _ => {}
        }
    }
    if out.is_empty() {
        return vec![(false, text)];
    }
    let end = |k: usize| out.get(k + 1).map_or(text.len(), |x| x.1);
    let cut = |(k, &(w, i)): (usize, &(bool, usize))| (w, &text[i..end(k)]);
    out.iter().enumerate().map(cut).collect()
}

type Color = (u32, f32);

struct Reader<'a> {
    look: &'a Look,
    links: &'a [Link],
    parts: Vec<Part>,
}

/// 読めない XML なら空（何も描かない）。
pub(crate) fn view(xml: &str, links: &[Link], look: &Look) -> View {
    let Ok(root) = Node::parse(xml) else {
        return View::default();
    };
    let Some(n) = root.kids.first() else {
        return View::default();
    };
    let mut r = Reader {
        look,
        links,
        parts: Vec::new(),
    };
    // 新しい版向けの書き方が読めれば、それを使う
    let n = match n.name.as_str() {
        "AlternateContent" => match picked(n) {
            Some(n) => n,
            None => return View::default(),
        },
        _ => n,
    };
    match n.name.as_str() {
        "graphicFrame" => r.frame(n),
        _ => r.object(n, None, &[], None),
    }
    View {
        // コントロールの枠は、前の版のために隠してある
        hidden: hidden(n) && crate::xlsx::control_id(xml).is_none(),
        parts: r.parts,
    }
}

/// 版ごとの書き方から、読めるものを選ぶ。
fn picked(n: &Node) -> Option<&Node> {
    let ok = |k: &&Node| {
        matches!(
            k.name.as_str(),
            "sp" | "cxnSp" | "pic" | "grpSp" | "graphicFrame"
        )
    };
    let side = |name: &str| n.kid(name)?.kids.iter().find(ok);
    side("Choice").or_else(|| side("Fallback"))
}

fn hidden(n: &Node) -> bool {
    n.kids
        .iter()
        .filter(|k| k.name.starts_with("nv"))
        .filter_map(|k| k.kid("cNvPr"))
        .any(|c| c.on("hidden") == Some(true))
}

/// グループの中の座標（子の座標の左・上・幅・高さと、それが当たる割合）。
#[derive(Clone, Copy)]
struct Space {
    child: (f64, f64, f64, f64),
    at: (f32, f32, f32, f32),
}

/// 何も描かない四角。
pub(super) fn blank(turn: Turn, groups: &[Turn]) -> Part {
    Part {
        turn,
        groups: groups.to_vec(),
        geometry: Geometry::Preset("rect".into(), Vec::new()),
        fill: None,
        line: None,
        image: None,
        text: None,
        chart: None,
    }
}

/// 位置と大きさ。
fn box_of(x: &Node) -> Option<(f64, f64, f64, f64)> {
    let (o, e) = (x.kid("off")?, x.kid("ext")?);
    Some((o.num("x")?, o.num("y")?, e.num("cx")?, e.num("cy")?))
}

fn xfrm(p: Option<&Node>) -> (Option<(f64, f64, f64, f64)>, Turn) {
    let Some(x) = p.and_then(|p| p.kid("xfrm")) else {
        return (None, Turn::default());
    };
    let of = |a: &str, b: &str| {
        let (o, e) = (x.kid(a)?, x.kid(b)?);
        Some((o.num("x")?, o.num("y")?, e.num("cx")?, e.num("cy")?))
    };
    let turn = Turn {
        at: (0.0, 0.0, 1.0, 1.0),
        angle: (x.num("rot").unwrap_or(0.0) / 60_000.0).rem_euclid(360.0) as f32,
        flip_h: x.on("flipH") == Some(true),
        flip_v: x.on("flipV") == Some(true),
    };
    (of("off", "ext"), turn)
}

impl Space {
    fn place(&self, b: (f64, f64, f64, f64)) -> (f32, f32, f32, f32) {
        let (cx, cy, cw, ch) = self.child;
        let (l, t, w, h) = self.at;
        let part = |v: f64, all: f64| {
            if all > 0.0 {
                (v / all).clamp(-100.0, 100.0) as f32
            } else {
                0.0
            }
        };
        (
            l + part(b.0 - cx, cw) * w,
            t + part(b.1 - cy, ch) * h,
            part(b.2, cw).max(0.0) * w,
            part(b.3, ch).max(0.0) * h,
        )
    }
}

impl Reader<'_> {
    fn object(
        &mut self,
        n: &Node,
        space: Option<Space>,
        groups: &[Turn],
        group_fill: Option<Color>,
    ) {
        if self.parts.len() >= MAX_PARTS || (space.is_some() && hidden(n)) {
            return;
        }
        let props = match n.name.as_str() {
            "grpSp" => n.kid("grpSpPr"),
            // 枠は、位置を直接持つ
            "graphicFrame" => Some(n),
            _ => n.kid("spPr"),
        };
        let (rect, mut turn) = xfrm(props);
        if let Some(s) = space {
            let Some(b) = rect else { return };
            turn.at = s.place(b);
            // 横倒しの形も、回す前の位置と大きさで書かれている
        } else {
            turn.at = (0.0, 0.0, 1.0, 1.0);
        }
        if n.name == "grpSp" {
            if groups.len() > 50 {
                return;
            }
            let x = props.and_then(|p| p.kid("xfrm"));
            let child = x
                .and_then(|x| {
                    let (o, e) = (x.kid("chOff")?, x.kid("chExt")?);
                    Some((o.num("x")?, o.num("y")?, e.num("cx")?, e.num("cy")?))
                })
                .or(rect);
            let Some(child) = child else { return };
            let mut chain = vec![turn];
            chain.extend_from_slice(groups);
            let fill = props.and_then(|p| self.fill(p, group_fill)).flatten();
            let space = Space { child, at: turn.at };
            for k in &n.kids {
                let k = match k.name.as_str() {
                    "AlternateContent" => picked(k),
                    "sp" | "cxnSp" | "pic" | "grpSp" | "graphicFrame" => Some(k),
                    _ => None,
                };
                if let Some(k) = k {
                    self.object(k, Some(space), &chain, fill);
                }
            }
            return;
        }
        if n.name == "graphicFrame" {
            let chart = n.at(&["graphic", "graphicData", "chart"]);
            let id = chart.and_then(|c| c.attr("id")?.strip_prefix(super::CHART)?.parse().ok());
            self.parts.push(Part {
                chart: id,
                ..blank(turn, groups)
            });
            return;
        }
        let style = n.kid("style");
        let reference = |name: &str| {
            let r = style?.kid(name)?;
            let idx = r.num("idx").unwrap_or(0.0) as usize;
            Some((idx, self.color(r)))
        };
        let fill = match props.and_then(|p| self.fill(p, group_fill)) {
            Some(f) => f,
            None => match reference("fillRef") {
                Some((i, c)) if i > 0 => c,
                _ => None,
            },
        };
        let blip = n
            .kid("blipFill")
            .or_else(|| props.and_then(|p| p.kid("blipFill")));
        let line = self.line(props.and_then(|p| p.kid("ln")), reference("lnRef"));
        let color = reference("fontRef")
            .and_then(|r| r.1)
            .map_or(self.look.theme.named("tx1").unwrap_or(0), |c| c.0);
        self.parts.push(Part {
            turn,
            groups: groups.to_vec(),
            geometry: geometry(props),
            fill,
            line,
            image: blip.and_then(|b| self.picture(b)),
            text: n.kid("txBody").and_then(|t| self.body(t, color)),
            chart: None,
        });
        // SmartArt の文字は、形と別の場所に置く
        if let (Some(s), Some(t)) = (space, n.kid("txXfrm"))
            && let (Some(b), Some(p)) = (box_of(t), self.parts.last_mut())
            && let Some(text) = p.text.take()
        {
            let turn = Turn {
                at: s.place(b),
                angle: turn.angle + (t.num("rot").unwrap_or(0.0) / 60_000.0) as f32,
                ..Turn::default()
            };
            self.parts.push(Part {
                text: Some(text),
                ..blank(turn, groups)
            });
        }
    }

    /// SmartArt・スライサーなどの枠。
    fn frame(&mut self, n: &Node) {
        let whole = Turn {
            at: (0.0, 0.0, 1.0, 1.0),
            ..Turn::default()
        };
        let is_drawing = |l: &&Link| l.kind.ends_with("/diagramDrawing");
        let size = n.at(&["xfrm", "ext"]);
        let size = size.and_then(|e| Some((e.num("cx")?, e.num("cy")?)));
        let size = size.filter(|s| s.0 > 0.0 && s.1 > 0.0);
        let shown = match self.links.iter().find(is_drawing).map(|l| &l.to) {
            Some(Target::Part(b)) => std::str::from_utf8(&b.bytes).ok().map(Cow::Borrowed),
            // 中身を変えたものなど。種類に合わせて並べる
            _ => size
                .and_then(|s| super::smart::drawing(self.links, s))
                .map(Cow::Owned),
        };
        if let Some(xml) = shown
            && let Ok(root) = Node::parse(&xml)
            && let Some(tree) = root.at(&["drawing", "spTree"])
        {
            let (w, h) = size.unwrap_or((1.0, 1.0));
            let space = Space {
                child: (0.0, 0.0, w, h),
                at: whole.at,
            };
            // 選んだり動かしたりするための、全体の枠
            self.parts.push(blank(whole, &[]));
            for k in &tree.kids {
                if matches!(k.name.as_str(), "sp" | "cxnSp" | "pic" | "grpSp") {
                    // 横倒しの形があっても、全体の枠は回っていない
                    self.object(k, Some(space), &[whole], None);
                }
            }
            return;
        }
        let name = n.at(&["nvGraphicFramePr", "cNvPr"]);
        let name = name.and_then(|c| c.attr("name")).unwrap_or_default();
        self.parts.push(Part {
            fill: Some((0xFF_FFFF, 1.0)),
            line: Some(Stroke {
                color: 0xBF_BFBF,
                alpha: 1.0,
                width: 0.75,
                dash: Dash::Solid,
                heads: [Head::default(); 2],
            }),
            text: Some(super::plain_text(name, 1)),
            ..blank(whole, &[])
        });
    }

    /// 塗り（書かれていなければ `None`、塗らないなら `Some(None)`）。
    fn fill(&self, p: &Node, group: Option<Color>) -> Option<Option<Color>> {
        for k in &p.kids {
            match k.name.as_str() {
                "noFill" | "blipFill" => return Some(None),
                "solidFill" => return Some(self.color(k)),
                "grpFill" => return Some(group),
                "pattFill" => {
                    let c = |n: &str| k.kid(n).and_then(|c| self.color(c));
                    return Some(match (c("fgClr"), c("bgClr")) {
                        (Some(a), Some(b)) => Some(mix(&[a, b])),
                        (a, b) => a.or(b),
                    });
                }
                "gradFill" => {
                    // 段階的な色は、平均の色で塗る
                    let stops: Vec<Color> = k
                        .kid("gsLst")
                        .into_iter()
                        .flat_map(|l| &l.kids)
                        .filter_map(|g| self.color(g))
                        .collect();
                    return Some((!stops.is_empty()).then(|| mix(&stops)));
                }
                _ => {}
            }
        }
        None
    }

    /// 子にある色。
    fn color(&self, n: &Node) -> Option<Color> {
        n.kids.iter().find_map(|c| {
            let val = c.attr("val");
            let base = match c.name.as_str() {
                "srgbClr" => hex(val?)?,
                "schemeClr" => self.look.theme.named(val?)?,
                "sysClr" => c.attr("lastClr").and_then(hex).or(match val? {
                    "window" => Some(0xFF_FFFF),
                    _ => Some(0),
                })?,
                "prstClr" => named(val?),
                "scrgbClr" => {
                    let part = |k: &str| {
                        let v = c.num(k).unwrap_or(0.0) / 100_000.0;
                        (gamma(v) * 255.0).round() as u32
                    };
                    part("r") << 16 | part("g") << 8 | part("b")
                }
                _ => return None,
            };
            let mut out = (base, 1.0f32);
            for m in &c.kids {
                let v = m.num("val").unwrap_or(100_000.0) / 100_000.0;
                match m.name.as_str() {
                    "lumMod" => out.0 = lum(out.0, v, 0.0, 1.0),
                    "lumOff" => out.0 = lum(out.0, 1.0, v, 1.0),
                    "satMod" => out.0 = lum(out.0, 1.0, 0.0, v),
                    "shade" => out.0 = linear(out.0, |x| x * v),
                    "tint" => out.0 = linear(out.0, |x| 1.0 - (1.0 - x) * v),
                    "alpha" => out.1 = v.clamp(0.0, 1.0) as f32,
                    _ => {}
                }
            }
            Some(out)
        })
    }

    fn line(&self, ln: Option<&Node>, style: Option<(usize, Option<Color>)>) -> Option<Stroke> {
        let own = ln.and_then(|l| self.fill(l, None));
        let color = match own {
            Some(c) => c?,
            None => {
                let (i, c) = style?;
                if i == 0 {
                    return None;
                }
                c?
            }
        };
        let width = ln.and_then(|l| l.num("w")).map(|w| (w / 12_700.0) as f32);
        let width = width.unwrap_or_else(|| match style {
            Some((i, _)) if i > 0 => self.look.lines[(i - 1).min(2)],
            _ => 0.75,
        });
        let head = |n: &str| {
            let Some(h) = ln.and_then(|l| l.kid(n)) else {
                return Head::default();
            };
            let size = |k: &str| match h.attr(k) {
                Some("sm") => 2.0,
                Some("lg") => 5.0,
                _ => 3.0,
            };
            Head {
                kind: match h.attr("type") {
                    Some("triangle") => HeadKind::Triangle,
                    Some("arrow") => HeadKind::Open,
                    Some("stealth") => HeadKind::Stealth,
                    Some("diamond") => HeadKind::Diamond,
                    Some("oval") => HeadKind::Oval,
                    _ => HeadKind::None,
                },
                width: size("w"),
                length: size("len"),
            }
        };
        Some(Stroke {
            color: color.0,
            alpha: color.1,
            width: width.clamp(0.0, 1584.0),
            dash: match ln
                .and_then(|l| l.kid("prstDash"))
                .and_then(|d| d.attr("val"))
            {
                None | Some("solid") => Dash::Solid,
                Some("dot" | "sysDot") => Dash::Dot,
                _ => Dash::Dash,
            },
            heads: [head("headEnd"), head("tailEnd")],
        })
    }

    fn picture(&self, fill: &Node) -> Option<Picture> {
        let id = fill.kid("blip")?.attr("embed")?;
        let i: usize = id.strip_prefix(REL)?.parse().ok()?;
        let Target::Media(media) = &self.links.get(i)?.to else {
            return None;
        };
        let crop = |k: &str| {
            let v = fill.kid("srcRect").and_then(|r| r.num(k)).unwrap_or(0.0);
            (v / 100_000.0).clamp(0.0, 1.0) as f32
        };
        Some(Picture {
            media: media.clone(),
            crop: (crop("l"), crop("t"), crop("r"), crop("b")),
        })
    }

    fn body(&self, t: &Node, color: u32) -> Option<Body> {
        let p = t.kid("bodyPr");
        let inset = |k: &str, default: f64| {
            let v = p.and_then(|p| p.num(k)).unwrap_or(default);
            (v / 12_700.0).clamp(0.0, 1000.0) as f32
        };
        let vert = p.and_then(|p| p.attr("vert")).unwrap_or("horz");
        let mut paras = Vec::new();
        for n in t.kids.iter().filter(|k| k.name == "p") {
            let align = n.kid("pPr").and_then(|p| p.attr("algn"));
            let mut para = Para {
                align: match align {
                    Some("ctr") => 1,
                    Some("r") => 2,
                    _ => 0,
                },
                runs: Vec::new(),
            };
            for r in &n.kids {
                let text = match r.name.as_str() {
                    "r" | "fld" => r.kid("t").map_or("", |t| t.text.as_str()),
                    "br" => "\n",
                    // 空の段落の高さ
                    "endParaRPr" if para.runs.is_empty() => "",
                    _ => continue,
                };
                let own = if r.name == "endParaRPr" {
                    Some(r)
                } else {
                    r.kid("rPr")
                };
                let size = own.and_then(|p| p.num("sz")).unwrap_or(1100.0) / 100.0;
                let on = |k: &str| own.and_then(|p| p.on(k)) == Some(true);
                let set =
                    |k: &str, none: &str| own.and_then(|p| p.attr(k)).is_some_and(|v| v != none);
                let face = |k: &str, none: &str| {
                    let f = own.and_then(|p| p.kid(k)).and_then(|f| f.attr("typeface"));
                    self.look.font(f.filter(|f| !f.is_empty()).unwrap_or(none))
                };
                let fonts = [face("latin", "+mn-lt"), face("ea", "+mn-ea")];
                let text = text.replace('\r', "");
                let runs = scripts(&text).into_iter().map(|(wide, text)| Run {
                    text: text.to_owned(),
                    size: size.clamp(1.0, 4000.0) as f32,
                    bold: on("b"),
                    italic: on("i"),
                    underline: set("u", "none"),
                    strike: set("strike", "noStrike"),
                    color: own
                        .and_then(|p| self.fill(p, None))
                        .flatten()
                        .map_or(color, |c| c.0),
                    font: fonts[usize::from(wide)].clone(),
                });
                para.runs.extend(runs);
            }
            // 行頭の記号
            let mark = n.at(&["pPr", "buChar"]).and_then(|b| b.attr("char"));
            if let Some(c) = mark.and_then(|m| m.chars().next())
                && let Some(r) = para.runs.first_mut()
                && !r.text.is_empty()
            {
                // 記号の書体の文字は、丸にする
                let c = if ('\u{E000}'..='\u{F8FF}').contains(&c) {
                    '•'
                } else {
                    c
                };
                r.text.insert_str(0, &format!("{c} "));
            }
            paras.push(para);
        }
        if paras
            .iter()
            .flat_map(|p| &p.runs)
            .all(|r| r.text.trim().is_empty())
        {
            return None;
        }
        Some(Body {
            paras,
            anchor: match p.and_then(|p| p.attr("anchor")) {
                Some("ctr") => 1,
                Some("b") => 2,
                _ => 0,
            },
            inset: (
                inset("lIns", 91_440.0),
                inset("tIns", 45_720.0),
                inset("rIns", 91_440.0),
                inset("bIns", 45_720.0),
            ),
            wrap: p.and_then(|p| p.attr("wrap")) != Some("none"),
            angle: match vert {
                "vert" => 90.0,
                "vert270" => 270.0,
                _ => 0.0,
            },
            upright: matches!(
                vert,
                "eaVert" | "mongolianVert" | "wordArtVert" | "wordArtVertRtl"
            ),
        })
    }
}

fn geometry(p: Option<&Node>) -> Geometry {
    if let Some(g) = p.and_then(|p| p.kid("prstGeom")) {
        let adj = g
            .kid("avLst")
            .into_iter()
            .flat_map(|l| &l.kids)
            .filter_map(|g| {
                let v: f64 = g.attr("fmla")?.strip_prefix("val ")?.trim().parse().ok()?;
                v.is_finite()
                    .then(|| (g.attr("name").unwrap_or("").to_owned(), v))
            })
            .collect();
        return Geometry::Preset(g.attr("prst").unwrap_or("rect").to_owned(), adj);
    }
    let Some(list) = p.and_then(|p| p.at(&["custGeom", "pathLst"])) else {
        return Geometry::Preset("rect".into(), Vec::new());
    };
    let mut count = 0;
    let mut out = Vec::new();
    for path in &list.kids {
        let size = |k: &str| path.num(k).filter(|v| *v > 0.0);
        // 大きさのない道は図形の寸法（EMU）で書かれている
        let ext = |k: &str| {
            p.and_then(|p| p.at(&["xfrm", "ext"]))
                .and_then(|e| e.num(k))
                .filter(|v| *v > 0.0)
        };
        let (w, h) = (
            size("w").or_else(|| ext("cx")).unwrap_or(1.0),
            size("h").or_else(|| ext("cy")).unwrap_or(1.0),
        );
        // 式で書かれた座標（ガイド）は読まない
        let point = |n: &Node| Some(((n.num("x")? / w) as f32, (n.num("y")? / h) as f32));
        let mut steps = Vec::new();
        for s in &path.kids {
            count += 1;
            if count > MAX_STEPS {
                break;
            }
            let pts: Vec<(f32, f32)> = s.kids.iter().filter_map(point).collect();
            match (s.name.as_str(), pts.as_slice()) {
                ("moveTo", [p]) => steps.push(Step::Move(*p)),
                ("lnTo", [p]) => steps.push(Step::Line(*p)),
                ("cubicBezTo", [a, b, c]) => steps.push(Step::Cubic([*a, *b, *c])),
                ("quadBezTo", [a, b]) => steps.push(Step::Cubic([*a, *a, *b])),
                ("arcTo", _) => {
                    let a = |k: &str| s.num(k).unwrap_or(0.0);
                    let r = (a("wR"), a("hR"));
                    let sweep = (a("swAng") / 60_000.0).clamp(-360.0, 360.0);
                    let (st, sw) = eccentric(r, a("stAng") / 60_000.0, sweep);
                    steps.push(Step::Arc(
                        ((r.0 / w) as f32, (r.1 / h) as f32),
                        st as f32,
                        sw as f32,
                    ));
                }
                ("close", _) => steps.push(Step::Close),
                _ => {}
            }
        }
        out.push(Outline {
            shade: 0.0,
            steps,
            fill: path.attr("fill") != Some("none"),
            stroke: path.on("stroke") != Some(false),
        });
    }
    Geometry::Custom(out)
}

fn mix(c: &[Color]) -> Color {
    let n = c.len().max(1) as f64;
    let part = |s: u32| {
        let v: f64 = c.iter().map(|c| f64::from(c.0 >> s & 0xFF)).sum();
        (v / n).round() as u32
    };
    (
        part(16) << 16 | part(8) << 8 | part(0),
        c.iter().map(|c| c.1).sum::<f32>() / n as f32,
    )
}

/// 光の強さから sRGB へ。
fn gamma(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn linear(c: u32, f: impl Fn(f64) -> f64) -> u32 {
    [16, 8, 0].into_iter().fold(0, |out, s| {
        let v = f64::from(c >> s & 0xFF) / 255.0;
        let v = if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        };
        out | ((gamma(f(v)) * 255.0).round() as u32) << s
    })
}

fn named(n: &str) -> u32 {
    match n {
        "white" => 0xFF_FFFF,
        "red" => 0xFF_0000,
        "green" => 0x00_8000,
        "lime" => 0x00_FF00,
        "blue" => 0x00_00FF,
        "yellow" => 0xFF_FF00,
        "cyan" | "aqua" => 0x00_FFFF,
        "magenta" | "fuchsia" => 0xFF_00FF,
        "gray" | "grey" => 0x80_8080,
        "silver" => 0xC0_C0C0,
        "ltGray" | "lightGray" => 0xD3_D3D3,
        "dkGray" | "darkGray" => 0xA9_A9A9,
        "orange" => 0xFF_A500,
        "purple" => 0x80_0080,
        "maroon" => 0x80_0000,
        "navy" => 0x00_0080,
        "olive" => 0x80_8000,
        "teal" => 0x00_8080,
        "pink" => 0xFF_C0CB,
        "brown" => 0xA5_2A2A,
        "gold" => 0xFF_D700,
        _ => 0,
    }
}

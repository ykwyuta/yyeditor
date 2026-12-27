//! 図形の XML の書き換えと、新しい図形。
//!
//! 元の XML を木にし、変えるところだけを直して書き戻す。知らない要素・属性はそのまま残る。

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use super::{Look, Object, view};
use crate::Workbook;
use crate::chart::Corner;
use crate::geom::Placement;
use crate::xlsx::draw::{SpanKind, spans};
use crate::xlsx::xml::{attrs_of, esc, unescape};

/// 図形の変更。
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// 調整値（すべて）
    Adjust(Vec<(String, f64)>),
    /// 時計回りの角度と、左右・上下の反転
    Turn(f32, bool, bool),
    /// 中の文字（改行で段落を分ける。変えていない文字の書式は残る）
    Text(String),
    /// 塗り（`None` は塗らない）
    Fill(Option<u32>),
    Line(Option<u32>),
    /// 線の太さ（ポイント）
    Width(f32),
    TextColor(u32),
    Bold(bool),
    Italic(bool),
    Underline(bool),
    /// つないだ図形との関係を外す（線の始め・終わり）
    Loose(bool, bool),
    /// 線の始め（0）・終わり（1）を、図形の番号と、つなぐ場所の番号へ
    Join(usize, u32, usize),
    /// 組み込みの形の種類（調整値は初めの値に戻す）
    Preset(&'static str),
}

/// 新しく作れる図形。
#[derive(Clone, Copy, Debug)]
pub struct Kind {
    /// メニューの分類
    pub group: &'static str,
    /// 名前（Excel が付けるもの）
    pub name: &'static str,
    preset: &'static str,
    /// 線の始め・終わりの矢印
    heads: (bool, bool),
    /// 線・コネクタ
    pub line: bool,
    /// テキスト ボックス
    pub text: bool,
}

impl Kind {
    /// 組み込みの形の種類。
    pub fn preset(&self) -> &'static str {
        self.preset
    }
}

const fn shape(group: &'static str, name: &'static str, preset: &'static str) -> Kind {
    Kind {
        group,
        name,
        preset,
        heads: (false, false),
        line: false,
        text: false,
    }
}

const fn line(name: &'static str, preset: &'static str, heads: (bool, bool)) -> Kind {
    Kind {
        heads,
        line: true,
        ..shape("線(&L)", name, preset)
    }
}

const TEXT: &str = "テキスト ボックス(&T)";
const BOXES: &str = "四角形(&R)";
const BASIC: &str = "基本図形(&B)";
const ARROWS: &str = "ブロック矢印(&A)";
const FLOW: &str = "フローチャート(&F)";
const STARS: &str = "星とリボン(&S)";
const CALLS: &str = "吹き出し(&C)";

pub const KINDS: &[Kind] = &[
    Kind {
        text: true,
        ..shape(TEXT, "テキスト ボックス", "rect")
    },
    line("直線コネクタ", "line", (false, false)),
    line("直線矢印コネクタ", "straightConnector1", (false, true)),
    line(
        "直線矢印コネクタ（両端）",
        "straightConnector1",
        (true, true),
    ),
    line("コネクタ: カギ線", "bentConnector3", (false, false)),
    line("コネクタ: カギ線（矢印）", "bentConnector3", (false, true)),
    line("コネクタ: 曲線", "curvedConnector3", (false, false)),
    line("コネクタ: 曲線（矢印）", "curvedConnector3", (false, true)),
    shape(BOXES, "正方形/長方形", "rect"),
    shape(BOXES, "四角形: 角を丸くする", "roundRect"),
    shape(BOXES, "四角形: 1 つの角を切り取る", "snip1Rect"),
    shape(BOXES, "四角形: 上の 2 つの角を丸める", "round2SameRect"),
    shape(BASIC, "楕円", "ellipse"),
    shape(BASIC, "二等辺三角形", "triangle"),
    shape(BASIC, "直角三角形", "rtTriangle"),
    shape(BASIC, "平行四辺形", "parallelogram"),
    shape(BASIC, "台形", "trapezoid"),
    shape(BASIC, "ひし形", "diamond"),
    shape(BASIC, "五角形", "pentagon"),
    shape(BASIC, "六角形", "hexagon"),
    shape(BASIC, "八角形", "octagon"),
    shape(BASIC, "十字形", "plus"),
    shape(BASIC, "円柱", "can"),
    shape(BASIC, "直方体", "cube"),
    shape(BASIC, "四角形: 角度付き", "bevel"),
    shape(BASIC, "四角形: メモ", "foldedCorner"),
    shape(BASIC, "フレーム", "frame"),
    shape(BASIC, "円: 塗りつぶしなし", "donut"),
    shape(BASIC, "\"禁止\"マーク", "noSmoking"),
    shape(BASIC, "スマイル", "smileyFace"),
    shape(BASIC, "ハート", "heart"),
    shape(BASIC, "稲妻", "lightningBolt"),
    shape(BASIC, "雲", "cloud"),
    shape(BASIC, "左大かっこ", "leftBracket"),
    shape(BASIC, "右大かっこ", "rightBracket"),
    shape(BASIC, "左中かっこ", "leftBrace"),
    shape(BASIC, "右中かっこ", "rightBrace"),
    shape(ARROWS, "矢印: 右", "rightArrow"),
    shape(ARROWS, "矢印: 左", "leftArrow"),
    shape(ARROWS, "矢印: 上", "upArrow"),
    shape(ARROWS, "矢印: 下", "downArrow"),
    shape(ARROWS, "矢印: 左右", "leftRightArrow"),
    shape(ARROWS, "矢印: 上下", "upDownArrow"),
    shape(ARROWS, "矢印: 五方向", "homePlate"),
    shape(ARROWS, "矢印: 山形", "chevron"),
    shape(FLOW, "フローチャート: 処理", "flowChartProcess"),
    shape(FLOW, "フローチャート: 判断", "flowChartDecision"),
    shape(FLOW, "フローチャート: データ", "flowChartInputOutput"),
    shape(FLOW, "フローチャート: 書類", "flowChartDocument"),
    shape(FLOW, "フローチャート: 端子", "flowChartTerminator"),
    shape(FLOW, "フローチャート: 準備", "flowChartPreparation"),
    shape(
        FLOW,
        "フローチャート: 定義済み処理",
        "flowChartPredefinedProcess",
    ),
    shape(
        FLOW,
        "フローチャート: 磁気ディスク",
        "flowChartMagneticDisk",
    ),
    shape(FLOW, "フローチャート: 結合子", "flowChartConnector"),
    shape(STARS, "星: 4 pt", "star4"),
    shape(STARS, "星: 5 pt", "star5"),
    shape(STARS, "星: 6 pt", "star6"),
    shape(STARS, "星: 8 pt", "star8"),
    shape(STARS, "波線", "wave"),
    shape(CALLS, "吹き出し: 四角形", "wedgeRectCallout"),
    shape(CALLS, "吹き出し: 角を丸めた四角形", "wedgeRoundRectCallout"),
    shape(CALLS, "吹き出し: 円形", "wedgeEllipseCallout"),
    shape(CALLS, "思考の吹き出し: 雲形", "cloudCallout"),
    shape(CALLS, "吹き出し: 線", "borderCallout1"),
    shape(CALLS, "吹き出し: 折線", "borderCallout2"),
];

/// ブックのテーマの色。
pub fn look(book: &Workbook) -> Look {
    book.sheets
        .iter()
        .filter_map(|s| s.base.as_ref())
        .find(|b| !b.font.theme.is_empty())
        .and_then(|b| Look::read(b.font.theme.as_bytes()).ok())
        .unwrap_or_default()
}

const RUN: &str = "a:rPr kumimoji=\"1\" lang=\"ja-JP\" altLang=\"en-US\" sz=\"1100\"";

/// 新しい図形（`size` は EMU の幅・高さ）。番号と名前は [`renumber`] で付ける。
pub fn create(k: &Kind, look: &Look, (from, to): (Corner, Corner), size: (f64, f64)) -> Object {
    const NS: &str = "xmlns:xdr=\"http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"";
    let name = k.name.split('（').next().unwrap_or(k.name);
    let props = format!(
        "<a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{:.0}\" cy=\"{:.0}\"/></a:xfrm><a:prstGeom prst=\"{}\"><a:avLst/></a:prstGeom>",
        size.0.max(0.0),
        size.1.max(0.0),
        k.preset
    );
    let id = format!("<xdr:cNvPr id=\"2\" name=\"{}\"/>", esc(name));
    let body = |vert: &str| {
        format!(
            "<xdr:txBody><a:bodyPr vertOverflow=\"clip\" horzOverflow=\"clip\"{vert} rtlCol=\"0\" anchor=\"t\"/><a:lstStyle/><a:p><a:pPr algn=\"l\"/><a:endParaRPr{}/></a:p></xdr:txBody>",
            &RUN[5..]
        )
    };
    let xml = if k.line {
        let head = |n: &str, on: bool| {
            if on {
                format!("<a:{n} type=\"triangle\"/>")
            } else {
                String::new()
            }
        };
        let ends = head("headEnd", k.heads.0) + &head("tailEnd", k.heads.1);
        let ln = if ends.is_empty() {
            ends
        } else {
            format!("<a:ln>{ends}</a:ln>")
        };
        format!(
            "<xdr:cxnSp {NS} macro=\"\"><xdr:nvCxnSpPr>{id}<xdr:cNvCxnSpPr/></xdr:nvCxnSpPr><xdr:spPr>{props}{ln}</xdr:spPr><xdr:style><a:lnRef idx=\"1\"><a:schemeClr val=\"accent1\"/></a:lnRef><a:fillRef idx=\"0\"><a:schemeClr val=\"accent1\"/></a:fillRef><a:effectRef idx=\"0\"><a:schemeClr val=\"accent1\"/></a:effectRef><a:fontRef idx=\"minor\"><a:schemeClr val=\"tx1\"/></a:fontRef></xdr:style></xdr:cxnSp>"
        )
    } else if k.text {
        let none = "<a:scrgbClr r=\"0\" g=\"0\" b=\"0\"/>";
        format!(
            "<xdr:sp {NS} macro=\"\" textlink=\"\"><xdr:nvSpPr>{id}<xdr:cNvSpPr txBox=\"1\"/></xdr:nvSpPr><xdr:spPr>{props}<a:solidFill><a:schemeClr val=\"lt1\"/></a:solidFill><a:ln w=\"9525\" cmpd=\"sng\"><a:solidFill><a:schemeClr val=\"lt1\"><a:shade val=\"50000\"/></a:schemeClr></a:solidFill></a:ln></xdr:spPr><xdr:style><a:lnRef idx=\"0\">{none}</a:lnRef><a:fillRef idx=\"0\">{none}</a:fillRef><a:effectRef idx=\"0\">{none}</a:effectRef><a:fontRef idx=\"minor\"><a:schemeClr val=\"dk1\"/></a:fontRef></xdr:style>{}</xdr:sp>",
            body(" vert=\"horz\" wrap=\"square\"")
        )
    } else if k.preset.contains("Brac") {
        // かっこは線だけ
        format!(
            "<xdr:sp {NS} macro=\"\" textlink=\"\"><xdr:nvSpPr>{id}<xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr>{props}</xdr:spPr><xdr:style><a:lnRef idx=\"1\"><a:schemeClr val=\"accent1\"/></a:lnRef><a:fillRef idx=\"0\"><a:schemeClr val=\"accent1\"/></a:fillRef><a:effectRef idx=\"0\"><a:schemeClr val=\"accent1\"/></a:effectRef><a:fontRef idx=\"minor\"><a:schemeClr val=\"tx1\"/></a:fontRef></xdr:style>{}</xdr:sp>",
            body("")
        )
    } else {
        format!(
            "<xdr:sp {NS} macro=\"\" textlink=\"\"><xdr:nvSpPr>{id}<xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr>{props}</xdr:spPr><xdr:style><a:lnRef idx=\"2\"><a:schemeClr val=\"accent1\"><a:shade val=\"15000\"/></a:schemeClr></a:lnRef><a:fillRef idx=\"1\"><a:schemeClr val=\"accent1\"/></a:fillRef><a:effectRef idx=\"0\"><a:schemeClr val=\"accent1\"/></a:effectRef><a:fontRef idx=\"minor\"><a:schemeClr val=\"lt1\"/></a:fontRef></xdr:style>{}</xdr:sp>",
            body("")
        )
    };
    Object {
        name: name.into(),
        from,
        to,
        place: Placement::TwoCell,
        z: 0,
        view: Arc::new(view(&xml, &[], look)),
        xml: xml.into(),
        links: Vec::new(),
        client: String::new(),
        text_links: Vec::new(),
        charts: Vec::new(),
    }
}

// ---- 木 --------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(super) enum Kid {
    El(El),
    /// 文字・コメントなど（書かれていたまま）
    Raw(String),
}

#[derive(Clone, Debug)]
pub(super) struct El {
    /// タグの中身（接頭辞の付いた名前と属性）
    pub(super) head: String,
    pub(super) kids: Vec<Kid>,
}

impl El {
    pub(super) fn new(head: impl Into<String>) -> El {
        El {
            head: head.into(),
            kids: Vec::new(),
        }
    }

    pub(super) fn of(head: impl Into<String>, kids: Vec<El>) -> El {
        El {
            head: head.into(),
            kids: kids.into_iter().map(Kid::El).collect(),
        }
    }

    pub(super) fn parse(xml: &str) -> Option<El> {
        let tags = spans(xml);
        let mut open: Vec<El> = Vec::new();
        let mut at = 0;
        for t in &tags {
            if let Some(e) = open.last_mut()
                && t.start > at
            {
                e.kids.push(Kid::Raw(xml[at..t.start].to_owned()));
            }
            at = t.end;
            let body = &xml[t.start + 1..t.end - 1];
            let done = match t.kind {
                SpanKind::Open => {
                    open.push(El::new(body));
                    continue;
                }
                SpanKind::Empty => El::new(body[..body.len() - 1].trim_end()),
                SpanKind::Close => open.pop()?,
            };
            match open.last_mut() {
                Some(p) => p.kids.push(Kid::El(done)),
                None => return Some(done),
            }
        }
        None
    }

    pub(super) fn write(&self, o: &mut String) {
        let _ = write!(o, "<{}", self.head);
        if self.kids.is_empty() {
            o.push_str("/>");
            return;
        }
        o.push('>');
        for k in &self.kids {
            match k {
                Kid::El(e) => e.write(o),
                Kid::Raw(t) => o.push_str(t),
            }
        }
        let _ = write!(o, "</{}>", self.tag());
    }

    /// 接頭辞の付いた名前。
    fn tag(&self) -> &str {
        self.head
            .split(|c: char| c.is_ascii_whitespace())
            .next()
            .unwrap_or("")
    }

    pub(super) fn name(&self) -> &str {
        self.tag().split_once(':').map_or(self.tag(), |x| x.1)
    }

    pub(super) fn attr(&self, name: &str) -> Option<Cow<'_, str>> {
        attrs_of(&self.head)
            .find(|a| a.0 == name)
            .map(|a| unescape(a.1))
    }

    /// 属性を変える（`None` なら消す）。
    pub(super) fn set(&mut self, name: &str, value: Option<&str>) {
        let mut head = self.tag().to_owned();
        let mut left = value;
        for (k, v) in attrs_of(&self.head) {
            // 値はエスケープされたまま写す
            let v: Cow<'_, str> = if k != name {
                v.replace('"', "&quot;").into()
            } else if let Some(v) = left.take() {
                esc(v).replace('"', "&quot;").into()
            } else {
                continue;
            };
            let _ = write!(head, " {k}=\"{v}\"");
        }
        if let Some(v) = left {
            let _ = write!(head, " {name}=\"{}\"", esc(v).replace('"', "&quot;"));
        }
        self.head = head;
    }

    pub(super) fn els(&self) -> impl Iterator<Item = &El> {
        self.kids.iter().filter_map(|k| match k {
            Kid::El(e) => Some(e),
            Kid::Raw(_) => None,
        })
    }

    pub(super) fn els_mut(&mut self) -> impl Iterator<Item = &mut El> {
        self.kids.iter_mut().filter_map(|k| match k {
            Kid::El(e) => Some(e),
            Kid::Raw(_) => None,
        })
    }

    pub(super) fn kid(&self, name: &str) -> Option<&El> {
        self.els().find(|e| e.name() == name)
    }

    pub(super) fn kid_mut(&mut self, name: &str) -> Option<&mut El> {
        self.els_mut().find(|e| e.name() == name)
    }

    pub(super) fn drop_kids(&mut self, names: &[&str]) {
        self.kids
            .retain(|k| !matches!(k, Kid::El(e) if names.contains(&e.name())));
    }

    /// `before` の要素の後（なければ先頭）に置く。
    pub(super) fn insert(&mut self, new: El, before: &[&str]) {
        let at = self
            .kids
            .iter()
            .rposition(|k| matches!(k, Kid::El(e) if before.contains(&e.name())))
            .map_or(0, |i| i + 1);
        self.kids.insert(at, Kid::El(new));
    }

    /// 子の要素（なければ `before` の後に作る）。
    fn make(&mut self, name: &str, tag: String, before: &[&str]) -> Option<&mut El> {
        if self.kid(name).is_none() {
            self.insert(El::new(tag), before);
        }
        self.kid_mut(name)
    }

    pub(super) fn text(&self) -> String {
        self.kids
            .iter()
            .map(|k| match k {
                Kid::Raw(t) => match t.strip_prefix("<![CDATA[") {
                    Some(t) => t.trim_end_matches("]]>").to_owned(),
                    None => unescape(t).into_owned(),
                },
                Kid::El(e) => e.text(),
            })
            .collect()
    }

    /// 自分と、中のすべての要素。
    pub(super) fn each(&mut self, f: &mut dyn FnMut(&mut El)) {
        f(self);
        for k in self.els_mut() {
            k.each(f);
        }
    }
}

/// 図形・線・画像（グループの中も）。
fn shapes(root: &mut El, f: &mut dyn FnMut(&mut El)) {
    match root.name() {
        "sp" | "cxnSp" | "pic" => f(root),
        "grpSp" => root.els_mut().for_each(|k| shapes(k, f)),
        _ => {}
    }
}

const FILLS: [&str; 6] = [
    "noFill",
    "solidFill",
    "gradFill",
    "blipFill",
    "pattFill",
    "grpFill",
];

fn paint(a: &str, c: Option<u32>) -> El {
    match c {
        Some(c) => El::of(
            format!("{a}solidFill"),
            vec![El::new(format!("{a}srgbClr val=\"{c:06X}\""))],
        ),
        None => El::new(format!("{a}noFill")),
    }
}

/// 文字の書式の要素すべてに。
fn each_run(root: &mut El, a: &str, f: &mut dyn FnMut(&mut El)) {
    shapes(root, &mut |s| {
        let Some(body) = s.kid_mut("txBody") else {
            return;
        };
        for p in body.els_mut().filter(|e| e.name() == "p") {
            if p.els()
                .all(|e| !matches!(e.name(), "r" | "fld" | "endParaRPr"))
            {
                p.kids.push(Kid::El(El::new(format!("{a}endParaRPr"))));
            }
            for r in p.els_mut() {
                match r.name() {
                    "endParaRPr" => f(r),
                    "r" | "fld" | "br" => {
                        if let Some(p) = r.make("rPr", format!("{a}rPr"), &[]) {
                            f(p);
                        }
                    }
                    _ => {}
                }
            }
        }
    });
}

/// 図形の種類（`sp`・`cxnSp`・`pic`・`grpSp`）。
fn sort(o: &Object) -> &str {
    let head = o.xml.trim_start_matches('<');
    let tag = head
        .split(|c: char| c.is_ascii_whitespace() || matches!(c, '>' | '/'))
        .next()
        .unwrap_or("");
    tag.split_once(':').map_or(tag, |x| x.1)
}

/// 中の文字（文字を入れられない線・画像・グループは `None`）。
pub fn text(o: &Object) -> Option<String> {
    if sort(o) != "sp" {
        return None;
    }
    let root = El::parse(&o.xml)?;
    let Some(body) = root.kid("txBody") else {
        return Some(String::new());
    };
    let mut s: String = chars(body).0.iter().map(|c| c.c).collect();
    s.pop();
    Some(s)
}

/// 1 文字（改行は、段落の終わりか、段落の中の改行）。
#[derive(Clone, Copy)]
struct Char {
    c: char,
    /// 書式の番号
    fmt: usize,
    /// 段落の番号
    para: usize,
    br: bool,
}

/// 文字の並び・文字の書式・段落の書式と終わりの書式。
type Chars = (Vec<Char>, Vec<Option<El>>, Vec<[Option<El>; 2]>);

/// 本文を文字の並びにする（文字の書式と、段落の書式・終わりの書式）。最後は必ず段落の終わり。
fn chars(body: &El) -> Chars {
    let (mut out, mut fmts, mut paras) = (Vec::new(), Vec::new(), Vec::new());
    for p in body.els().filter(|e| e.name() == "p") {
        let para = paras.len();
        for r in p.els() {
            let br = r.name() == "br";
            if !br && !matches!(r.name(), "r" | "fld") {
                continue;
            }
            fmts.push(r.kid("rPr").cloned());
            let t = if br {
                "\n".to_owned()
            } else {
                r.kid("t").map(El::text).unwrap_or_default()
            };
            out.extend(t.chars().filter(|c| *c != '\r').map(|c| Char {
                c,
                fmt: fmts.len() - 1,
                para,
                br: true,
            }));
        }
        let end = p.kid("endParaRPr").cloned();
        // 終わりの書式がなければ、直前の文字と同じ
        fmts.push(end.clone().or_else(|| fmts.last().cloned().flatten()));
        out.push(Char {
            c: '\n',
            fmt: fmts.len() - 1,
            para,
            br: false,
        });
        paras.push([p.kid("pPr").cloned(), end]);
    }
    if paras.is_empty() {
        fmts.push(None);
        paras.push([None, None]);
        out.push(Char {
            c: '\n',
            fmt: 0,
            para: 0,
            br: false,
        });
    }
    (out, fmts, paras)
}

/// 残っている文字の対応（新しい文字ごとの、元の文字の番号）。
fn matches(old: &[char], new: &[char]) -> Vec<Option<usize>> {
    let n = old.len().min(new.len());
    let head = (0..n).take_while(|&i| old[i] == new[i]).count();
    let tail = (0..n - head)
        .take_while(|&i| old[old.len() - 1 - i] == new[new.len() - 1 - i])
        .count();
    let mut out = vec![None; new.len()];
    (0..head).for_each(|i| out[i] = Some(i));
    (1..=tail).for_each(|i| out[new.len() - i] = Some(old.len() - i));
    // 間は、一番長く共通する並び（大きすぎるなら、書き直したとみなす）
    let (a, b) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    if a.is_empty() || b.is_empty() || a.len() * b.len() > 4_000_000 {
        return out;
    }
    let w = b.len() + 1;
    let mut len = vec![0u32; (a.len() + 1) * w];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            len[i * w + j] = if a[i] == b[j] {
                len[(i + 1) * w + j + 1] + 1
            } else {
                len[(i + 1) * w + j].max(len[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            out[head + j] = Some(head + i);
            i += 1;
            j += 1;
        } else if len[(i + 1) * w + j] >= len[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

fn set_text(body: &mut El, a: &str, new: &str) {
    let (old, fmts, paras) = chars(body);
    let new: Vec<char> = new
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .chain(['\n'])
        .collect();
    let map = matches(&old.iter().map(|c| c.c).collect::<Vec<_>>(), &new);
    // 足した文字の書式は、前の文字に合わせる。行の始めなら、同じ行に残っている文字
    let mut list: Vec<Char> = Vec::with_capacity(new.len());
    for (i, &c) in new.iter().enumerate() {
        let near = match (map[i], list.last()) {
            (Some(k), _) => {
                list.push(old[k]);
                continue;
            }
            (None, Some(p)) if p.c != '\n' => *p,
            (None, p) => {
                let end = new[i..].iter().position(|c| *c == '\n').unwrap_or(0) + i;
                let same = map[i..=end].iter().find_map(|k| *k).map(|k| old[k]);
                same.or(p.copied()).unwrap_or(old[0])
            }
        };
        list.push(Char {
            c,
            br: false,
            ..near
        });
    }
    let run = |fmt: usize, name: &str| -> El {
        let mut e = fmts[fmt]
            .clone()
            .unwrap_or_else(|| El::new(RUN.replace("a:", a)));
        let tag = e.tag().len();
        let pre = e.tag().rfind(':').map_or(0, |i| i + 1);
        e.head = format!("{}{name}{}", &e.head[..pre], &e.head[tag..]);
        e
    };
    body.drop_kids(&["p"]);
    let mut kids: Vec<El> = Vec::new();
    let mut i = 0;
    while i < list.len() {
        let c = list[i];
        if c.c == '\n' {
            if c.br {
                kids.push(El::of(format!("{a}br"), vec![run(c.fmt, "rPr")]));
            } else {
                // 段落の書式は、段落の最初の文字があった段落のもの
                let start = list[..i]
                    .iter()
                    .rposition(|x| x.c == '\n' && !x.br)
                    .map_or(0, |k| k + 1);
                let [props, end] = &paras[list[start].para];
                if let Some(p) = props {
                    kids.insert(0, p.clone());
                }
                if kids.iter().all(|k| k.name() == "pPr")
                    || (end.is_some() && c.para == list[start].para)
                {
                    kids.push(run(c.fmt, "endParaRPr"));
                }
                let p = El::of(format!("{a}p"), std::mem::take(&mut kids));
                body.kids.push(Kid::El(p));
            }
            i += 1;
            continue;
        }
        let mut t = String::new();
        while i < list.len() && list[i].c != '\n' && list[i].fmt == c.fmt {
            t.push(list[i].c);
            i += 1;
        }
        let mut e = El::new(format!("{a}t"));
        e.kids.push(Kid::Raw(esc(&t)));
        kids.push(El::of(format!("{a}r"), vec![run(c.fmt, "rPr"), e]));
    }
}

/// 図形を変える。読めない XML・変えるところのない図形なら `false`。
pub fn edit(o: &mut Object, look: &Look, what: &Edit) -> bool {
    if o.sort() == super::Sort::Ink {
        return match what {
            Edit::Line(Some(c)) => super::ink::restyle(o, Some(*c), None, look),
            Edit::Width(w) => super::ink::restyle(o, None, Some(*w), look),
            _ => false,
        };
    }
    let Some(mut root) = El::parse(&o.xml) else {
        return false;
    };
    // 図形の部品（DrawingML）の接頭辞
    let a = attrs_of(&root.head)
        .find(|(_, v)| v.ends_with("drawingml/2006/main") || v.ends_with("drawingml/main"))
        .and_then(|(k, _)| k.strip_prefix("xmlns:").map(|p| format!("{p}:")));
    let a = match a {
        Some(a) => a,
        None => {
            root.set(
                "xmlns:a",
                Some("http://schemas.openxmlformats.org/drawingml/2006/main"),
            );
            "a:".to_owned()
        }
    };
    let a = a.as_str();
    let own = root
        .tag()
        .strip_suffix(root.name())
        .unwrap_or("")
        .to_owned();
    let mut done = false;
    match what {
        Edit::Adjust(list) => {
            let g = root.kid_mut("spPr").and_then(|p| p.kid_mut("prstGeom"));
            if let Some(l) = g.and_then(|g| g.make("avLst", format!("{a}avLst"), &[])) {
                l.kids = list
                    .iter()
                    .map(|(n, v)| {
                        Kid::El(El::new(format!(
                            "{a}gd name=\"{}\" fmla=\"val {v:.0}\"",
                            esc(n)
                        )))
                    })
                    .collect();
                done = true;
            }
        }
        Edit::Turn(angle, h, v) => {
            let name = if root.name() == "grpSp" {
                "grpSpPr"
            } else {
                "spPr"
            };
            let x = root
                .kid_mut(name)
                .and_then(|p| p.make("xfrm", format!("{a}xfrm"), &[]));
            if let Some(x) = x {
                let rot = (f64::from(angle.rem_euclid(360.0)) * 60_000.0).round() as i64;
                let rot = (rot % 21_600_000 != 0).then(|| rot.to_string());
                x.set("rot", rot.as_deref());
                x.set("flipH", h.then_some("1"));
                x.set("flipV", v.then_some("1"));
                done = true;
            }
        }
        Edit::Text(t) => {
            if root.name() == "sp" {
                let b = root.make(
                    "txBody",
                    format!("{own}txBody"),
                    &["nvSpPr", "spPr", "style"],
                );
                if let Some(b) = b {
                    if b.kids.is_empty() {
                        b.kids = [
                            format!("{a}bodyPr vertOverflow=\"clip\" horzOverflow=\"clip\" rtlCol=\"0\" anchor=\"ctr\""),
                            format!("{a}lstStyle"),
                        ]
                        .map(|h| Kid::El(El::new(h)))
                        .into();
                    }
                    set_text(b, a, t);
                    done = true;
                }
                // 自分で書いたら、セルの値は出さない
                if done && root.attr("textlink").is_some_and(|t| !t.is_empty()) {
                    root.set("textlink", Some(""));
                    o.text_links.clear();
                }
            }
        }
        Edit::Fill(c) => shapes(&mut root, &mut |s| {
            if s.name() == "sp"
                && let Some(p) = s.kid_mut("spPr")
            {
                p.drop_kids(&FILLS);
                p.insert(paint(a, *c), &["xfrm", "prstGeom", "custGeom"]);
                done = true;
            }
        }),
        Edit::Line(_) | Edit::Width(_) => shapes(&mut root, &mut |s| {
            let before: Vec<&str> = ["xfrm", "prstGeom", "custGeom"]
                .into_iter()
                .chain(FILLS)
                .collect();
            let ln = s
                .kid_mut("spPr")
                .and_then(|p| p.make("ln", format!("{a}ln"), &before));
            if let Some(ln) = ln {
                match what {
                    Edit::Line(c) => {
                        ln.drop_kids(&FILLS);
                        ln.insert(paint(a, *c), &[]);
                    }
                    Edit::Width(w) => {
                        let w = (f64::from(w.clamp(0.0, 1584.0)) * 12_700.0).round();
                        ln.set("w", Some(&w.to_string()));
                    }
                    _ => {}
                }
                done = true;
            }
        }),
        Edit::TextColor(c) => each_run(&mut root, a, &mut |r| {
            r.drop_kids(&FILLS);
            r.insert(paint(a, Some(*c)), &["ln"]);
            done = true;
        }),
        Edit::Bold(on) | Edit::Italic(on) => {
            let k = if matches!(what, Edit::Bold(_)) {
                "b"
            } else {
                "i"
            };
            each_run(&mut root, a, &mut |r| {
                r.set(k, on.then_some("1"));
                done = true;
            });
        }
        Edit::Underline(on) => each_run(&mut root, a, &mut |r| {
            r.set("u", on.then_some("sng"));
            done = true;
        }),
        Edit::Join(end, id, site) => {
            let c = root
                .kid_mut("nvCxnSpPr")
                .and_then(|n| n.kid_mut("cNvCxnSpPr"));
            if let Some(c) = c {
                let n = ["stCxn", "endCxn"][(*end).min(1)];
                c.drop_kids(&[n]);
                let before: &[&str] = if n == "stCxn" {
                    &["cxnSpLocks"]
                } else {
                    &["cxnSpLocks", "stCxn"]
                };
                c.insert(
                    El::new(format!("{a}{n} id=\"{id}\" idx=\"{site}\"")),
                    before,
                );
                done = true;
            }
        }
        Edit::Preset(name) => {
            if let Some(g) = root.kid_mut("spPr").and_then(|p| p.kid_mut("prstGeom")) {
                g.set("prst", Some(name));
                g.kids = vec![Kid::El(El::new(format!("{a}avLst")))];
                done = true;
            }
        }
        Edit::Loose(from, to) => {
            let c = root
                .kid_mut("nvCxnSpPr")
                .and_then(|n| n.kid_mut("cNvCxnSpPr"));
            if let Some(c) = c {
                for (n, on) in [("stCxn", from), ("endCxn", to)] {
                    if *on && c.kid(n).is_some() {
                        c.drop_kids(&[n]);
                        done = true;
                    }
                }
            }
        }
    }
    if done {
        store(o, &root, look);
    }
    done
}

fn store(o: &mut Object, root: &El, look: &Look) {
    let mut xml = String::with_capacity(o.xml.len() + 200);
    root.write(&mut xml);
    o.view = Arc::new(view(&xml, &o.links, look));
    o.xml = xml.into();
}

/// 図形の番号と、コネクタがつながる図形の番号。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Joins {
    /// 自分（グループなら中のものも）
    pub ids: Vec<u32>,
    /// 線の始め・終わりの相手
    pub ends: [Option<u32>; 2],
    /// 相手の、つなぐ場所の番号
    pub sites: [usize; 2],
}

pub fn joins(o: &Object) -> Joins {
    let mut out = Joins::default();
    let Some(mut root) = El::parse(&o.xml) else {
        return out;
    };
    let line = root.name() == "cxnSp";
    root.each(&mut |e| {
        let id = || e.attr("id").and_then(|i| i.parse().ok());
        match e.name() {
            "cNvPr" => out.ids.extend(id()),
            n @ ("stCxn" | "endCxn") if line => {
                let k = usize::from(n == "endCxn");
                out.ends[k] = id();
                out.sites[k] = e.attr("idx").and_then(|i| i.parse().ok()).unwrap_or(0);
            }
            _ => {}
        }
    });
    out
}

/// 縦横の比を変えない図形（画像など）か。
pub fn keeps_aspect(o: &Object) -> bool {
    o.xml.contains("noChangeAspect=\"1\"")
}

/// 使っている図形の番号（コントロールの、古い形式の図の番号も含む）。
pub(crate) fn ids(list: &[Object]) -> Vec<u32> {
    let mut out = Vec::new();
    for o in list {
        out.extend(crate::xlsx::control_id(&o.xml));
        if let Some(mut r) = El::parse(&o.xml) {
            r.each(&mut |e| {
                if e.name() == "cNvPr" {
                    out.extend(e.attr("id").and_then(|i| i.parse::<u32>().ok()));
                }
            });
        }
    }
    out
}

/// 1 つだけの図形の番号を変える。
pub(crate) fn set_id(xml: &str, id: u32) -> Option<String> {
    let mut r = El::parse(xml)?;
    let mut done = false;
    r.each(&mut |e| {
        if e.name() == "cNvPr" && !done {
            e.set("id", Some(&id.to_string()));
            done = true;
        }
    });
    let mut out = String::with_capacity(xml.len());
    r.write(&mut out);
    Some(out)
}

pub(super) fn top_id(list: &[Object]) -> u64 {
    ids(list).into_iter().max().map_or(1, u64::from).max(1)
}

/// `there` に加える図形に、重ならない番号と名前を付ける。写した図形どうしのつながりは保ち、
/// 写していない図形へのつながりは外す。
pub fn renumber(new: &mut [Object], there: &[Object], look: &Look) {
    let mut next = top_id(there) + 1;
    let mut map: HashMap<String, u64> = HashMap::new();
    let mut roots: Vec<Option<El>> = new.iter().map(|o| El::parse(&o.xml)).collect();
    for r in roots.iter_mut().flatten() {
        r.each(&mut |e| {
            if e.name() != "cNvPr" {
                return;
            }
            if let Some(i) = e.attr("id") {
                map.insert(i.into_owned(), next);
            }
            e.set("id", Some(&next.to_string()));
            if let Some(n) = e.attr("name").map(Cow::into_owned) {
                let base = n.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end();
                let base = if base.is_empty() { "図形" } else { base };
                e.set("name", Some(&format!("{base} {}", next - 1)));
            }
            // 作ったときの印は、図形ごとに違うもの
            if let Some(l) = e.kid_mut("extLst") {
                l.kids
                    .retain(|k| !matches!(k, Kid::El(x) if x.kid("creationId").is_some()));
                if l.els().next().is_none() {
                    e.drop_kids(&["extLst"]);
                }
            }
            next += 1;
        });
    }
    for (o, r) in new.iter_mut().zip(&mut roots) {
        let Some(r) = r else { continue };
        r.each(&mut |e| {
            if e.name() != "cNvCxnSpPr" {
                return;
            }
            e.kids.retain_mut(|k| {
                let Kid::El(c) = k else { return true };
                if !matches!(c.name(), "stCxn" | "endCxn") {
                    return true;
                }
                match c.attr("id").and_then(|i| map.get(&*i).copied()) {
                    Some(i) => {
                        c.set("id", Some(&i.to_string()));
                        true
                    }
                    None => false,
                }
            });
        });
        let mut name = None;
        r.each(&mut |e| {
            if e.name() == "cNvPr" && name.is_none() {
                name = e.attr("name").map(|n| n.into_owned());
            }
        });
        if let Some(n) = name {
            o.name = n.into();
        }
        store(o, r, look);
    }
}

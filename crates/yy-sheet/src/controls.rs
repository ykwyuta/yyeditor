//! フォームのコントロール（ボタン・チェック ボックスなど）と、埋め込みオブジェクトの表示・操作。
//!
//! 設定は `ctrlProps` の部品（`formControlPr`）の属性にあり、変えるときは属性だけを書き直す。

use std::sync::Arc;

use yy_formula::Expr;

use crate::extra::Control;
use crate::formula::Formula;
use crate::shape::layout::{Item, Matrix};
use crate::shape::{Blob, Body, Dash, Object, Para, Run, Sort, Target};
use crate::value::Value;
use crate::xlsx::xml::{attrs_of, esc, unescape};
use crate::{Context, Workbook};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Button,
    Check,
    Radio,
    /// 一覧（`true` なら、畳んだもの）
    List(bool),
    Spin,
    Scroll,
    Group,
    Label,
    /// 埋め込みオブジェクト
    Ole,
    Other,
}

/// コントロールの設定と、今の値。
#[derive(Clone, Debug)]
pub struct Props {
    pub kind: Kind,
    /// 値を入れるセル
    pub link: Option<Formula>,
    /// 一覧の範囲
    pub range: Option<Formula>,
    /// チェックの有無（2 はどちらでもない）・選んでいる項目（1 から）・スピンとスクロールの値
    pub value: i64,
    pub min: i64,
    pub max: i64,
    pub step: i64,
    pub page: i64,
    /// 一覧の、一番上に出す項目（0 から）
    pub top: i64,
    pub wide: bool,
}

/// クリックで起きること。
#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    /// マクロのボタン・見出し
    Nothing,
    Value(i64),
    /// 一覧の一番上
    Top(i64),
    /// つまみをつかんだ
    Thumb,
    /// 一覧を開く
    Open,
}

const SCROLL: f32 = 13.0;

fn blob(c: &Control) -> Option<&Arc<Blob>> {
    c.frag.links.iter().find_map(|l| match &l.to {
        Target::Part(b) if b.name.contains("ctrlProp") => Some(b),
        _ => None,
    })
}

/// `formControlPr` のタグの範囲。
fn tag(xml: &str) -> Option<(usize, usize)> {
    let i = xml.find("formControlPr")?;
    let start = xml[..i].rfind('<')?;
    let end = i + xml[i..].find('>')?;
    Some((start, end))
}

impl Props {
    fn read(c: &Control) -> Option<Props> {
        let mut p = Props {
            kind: Kind::Ole,
            link: None,
            range: None,
            value: 0,
            min: 0,
            max: 100,
            step: 1,
            page: 10,
            top: 0,
            wide: false,
        };
        if c.ole {
            return Some(p);
        }
        let xml = std::str::from_utf8(&blob(c)?.bytes).ok()?;
        let (a, b) = tag(xml)?;
        let mut sel = 0;
        for (k, v) in attrs_of(&xml[a..b]) {
            let v = unescape(v);
            let n = || v.trim().parse::<i64>().unwrap_or(0).clamp(-30_000, 1 << 20);
            let f =
                || (!v.trim().is_empty()).then(|| Formula::parse_kept(&format!("={}", v.trim())));
            match k {
                "objectType" => {
                    p.kind = match &*v {
                        "Button" => Kind::Button,
                        "CheckBox" => Kind::Check,
                        "Radio" => Kind::Radio,
                        "Drop" => Kind::List(true),
                        "List" => Kind::List(false),
                        "Spin" => Kind::Spin,
                        "Scroll" => Kind::Scroll,
                        "GBox" => Kind::Group,
                        "Label" => Kind::Label,
                        _ => Kind::Other,
                    }
                }
                "checked" => {
                    p.value = match &*v {
                        "Checked" => 1,
                        "Mixed" => 2,
                        _ => 0,
                    }
                }
                "fmlaLink" => p.link = f(),
                "fmlaRange" => p.range = f(),
                "sel" => sel = n(),
                "val" => p.top = n(),
                "min" => p.min = n(),
                "max" => p.max = n(),
                "inc" => p.step = n(),
                "page" => p.page = n(),
                "horiz" => p.wide = matches!(&*v, "1" | "true"),
                _ => {}
            }
        }
        match p.kind {
            Kind::List(_) => p.value = sel,
            Kind::Spin | Kind::Scroll => {
                p.value = std::mem::take(&mut p.top);
                p.max = p.max.max(p.min);
            }
            _ => {}
        }
        Some(p)
    }

    /// 一覧に出る行の数と、1 行の高さ。
    fn rows(&self, h: f32, zoom: f32) -> (usize, f32) {
        let line = 12.0 * zoom;
        (((h - 2.0) / line).floor().max(1.0) as usize, line)
    }

    /// つまみの位置（縦・横のどちらでも、始まりと長さ）と、両端の矢印の長さ。
    fn thumb(&self, long: f32, end: f32) -> (f32, f32) {
        let span = (self.max - self.min).max(0) as f32;
        let track = (long - 2.0 * end).max(0.0);
        let size = if span > 0.0 {
            (track * self.page.max(1) as f32 / (span + self.page.max(1) as f32)).max(8.0)
        } else {
            track
        }
        .min(track);
        let at = if span > 0.0 {
            (self.value - self.min) as f32 / span
        } else {
            0.0
        };
        (end + (track - size) * at.clamp(0.0, 1.0), size)
    }

    /// つまみを `d` だけ動かしたときの値。
    pub fn dragged(&self, from: i64, d: (f32, f32), (w, h): (f32, f32), zoom: f32) -> i64 {
        let (d, long, thick) = if self.wide { (d.0, w, h) } else { (d.1, h, w) };
        let (_, size) = self.thumb(long, thick.min(SCROLL * zoom));
        let track = (long - 2.0 * thick.min(SCROLL * zoom) - size).max(1.0);
        let v = from as f32 + d / track * (self.max - self.min) as f32;
        (v.round() as i64).clamp(self.min, self.max)
    }

    /// 枠の中の点を押したときに起きること。`count` は一覧の項目の数。
    pub fn press(&self, (x, y): (f32, f32), (w, h): (f32, f32), zoom: f32, count: usize) -> Hit {
        let step = |d: i64| Hit::Value((self.value + d).clamp(self.min, self.max));
        match self.kind {
            Kind::Check => Hit::Value(i64::from(self.value != 1)),
            Kind::Radio => Hit::Value(1),
            Kind::List(true) => Hit::Open,
            Kind::List(false) => {
                let (n, line) = self.rows(h, zoom);
                let last = count.saturating_sub(n) as i64;
                if x > w - SCROLL * zoom && last > 0 {
                    let d = if y < h / 2.0 { -1 } else { 1 };
                    // 矢印は 1 つずつ、間は 1 画面ずつ
                    let end = SCROLL * zoom;
                    let by = if y < end || y > h - end { 1 } else { n as i64 };
                    return Hit::Top((self.top + d * by).clamp(0, last));
                }
                let i = self.top + ((y - 1.0) / line).floor().max(0.0) as i64 + 1;
                if (1..=count as i64).contains(&i) {
                    Hit::Value(i)
                } else {
                    Hit::Nothing
                }
            }
            Kind::Spin if self.wide => step(if x < w / 2.0 { -self.step } else { self.step }),
            Kind::Spin => step(if y < h / 2.0 { self.step } else { -self.step }),
            Kind::Scroll => {
                let (at, long, thick) = if self.wide { (x, w, h) } else { (y, h, w) };
                let end = thick.min(SCROLL * zoom);
                let (t, size) = self.thumb(long, end);
                match at {
                    _ if at < end => step(-self.step),
                    _ if at > long - end => step(self.step),
                    _ if at < t => step(-self.page),
                    _ if at > t + size => step(self.page),
                    _ => Hit::Thumb,
                }
            }
            _ => Hit::Nothing,
        }
    }
}

impl Workbook {
    /// 図形が表すコントロール。
    fn control(&self, sheet: usize, o: &Object) -> Option<&Control> {
        let Sort::Control(id) = o.sort() else {
            return None;
        };
        self.sheets[sheet]
            .extra
            .controls
            .iter()
            .find(|c| c.id == id)
    }

    /// 同じ組のオプション ボタン（図形の番号。シートの中の順）。
    fn radios(&self, sheet: usize, o: &Object) -> Vec<usize> {
        let s = &self.sheets[sheet];
        let mid = |o: &Object| {
            let (l, t, w, h) = s.object_box(&o.from, &o.to);
            (l + w / 2.0, t + h / 2.0)
        };
        let of = |kind: Kind| -> Vec<usize> {
            let is = |o: &Object| {
                self.control(sheet, o)
                    .and_then(Props::read)
                    .is_some_and(|p| p.kind == kind)
            };
            (0..s.shapes.len()).filter(|i| is(&s.shapes[*i])).collect()
        };
        let boxes: Vec<_> = of(Kind::Group)
            .into_iter()
            .map(|i| s.object_box(&s.shapes[i].from, &s.shapes[i].to))
            .collect();
        let home = |o: &Object| {
            let (x, y) = mid(o);
            boxes
                .iter()
                .position(|(l, t, w, h)| (*l..=l + w).contains(&x) && (*t..=t + h).contains(&y))
        };
        let own = home(o);
        of(Kind::Radio)
            .into_iter()
            .filter(|i| home(&s.shapes[*i]) == own)
            .collect()
    }

    /// コントロールの設定と今の値（セルにつながっていれば、セルの値）。
    pub fn control_props(&self, ctx: &Context, sheet: usize, o: &Object) -> Option<Props> {
        let mut p = Props::read(self.control(sheet, o)?)?;
        if p.kind == Kind::Radio {
            let group = self.radios(sheet, o);
            let shapes = &self.sheets[sheet].shapes;
            let me = group.iter().position(|i| shapes[*i].xml == o.xml)?;
            p.link = group
                .iter()
                .find_map(|i| Props::read(self.control(sheet, &shapes[*i])?)?.link);
            if let Some(v) = self.linked_value(ctx, sheet, &p) {
                p.value = i64::from(number(&v) == Some(me as f64 + 1.0));
            }
            return Some(p);
        }
        let Some(v) = self.linked_value(ctx, sheet, &p) else {
            return Some(p);
        };
        let n = number(&v);
        match p.kind {
            Kind::Check => {
                p.value = match &v {
                    Value::Error(_) => 2,
                    _ => i64::from(n.is_some_and(|n| n != 0.0)),
                }
            }
            Kind::List(_) => p.value = n.unwrap_or(0.0) as i64,
            Kind::Spin | Kind::Scroll => {
                p.value = (n.unwrap_or(0.0) as i64).clamp(p.min, p.max);
            }
            _ => {}
        }
        Some(p)
    }

    fn linked_value(&self, ctx: &Context, sheet: usize, p: &Props) -> Option<Value> {
        let (i, r, c) = self.linked_cell(sheet, p)?;
        self.sheets[i].get_source(ctx, r, c).ok()
    }

    /// 値を入れるセル（シート・元の行・列）。
    pub fn linked_cell(&self, sheet: usize, p: &Props) -> Option<(usize, u64, u32)> {
        let Expr::Ref(r) = &*p.link.as_ref()?.expr else {
            return None;
        };
        let i = match &r.sheet {
            None => sheet,
            Some(n) => self
                .sheets
                .iter()
                .position(|s| yy_formula::eq_text(&s.name, n))?,
        };
        Some((i, r.area.r0, r.area.c0))
    }

    /// 一覧の項目。
    pub fn control_list(&self, ctx: &Context, sheet: usize, p: &Props) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(f) = &p.range {
            crate::chart::read(self, ctx, sheet, f, &mut |v, fmt| {
                out.push(crate::chart::shown(&v, fmt.as_deref(), self));
            });
        }
        out
    }

    /// コントロールの値を変える（つながったセルにも入れる）。
    pub fn set_control(
        &mut self,
        ctx: &Context,
        sheet: usize,
        shape: usize,
        value: i64,
    ) -> std::io::Result<()> {
        let o = self.sheets[sheet].shapes[shape].clone();
        let Some(p) = self.control_props(ctx, sheet, &o) else {
            return Ok(());
        };
        let mut cell = Value::Number(value as f64);
        match p.kind {
            Kind::Check => {
                self.put_prop(
                    sheet,
                    &o,
                    "checked",
                    (value == 1).then_some("Checked".into()),
                );
                cell = Value::Bool(value == 1);
            }
            Kind::Radio => {
                for (n, i) in self.radios(sheet, &o).into_iter().enumerate() {
                    let other = self.sheets[sheet].shapes[i].clone();
                    let on = i == shape;
                    self.put_prop(sheet, &other, "checked", on.then(|| "Checked".into()));
                    if on {
                        cell = Value::Number(n as f64 + 1.0);
                    }
                }
            }
            Kind::List(_) => self.put_prop(sheet, &o, "sel", Some(value.to_string())),
            Kind::Spin | Kind::Scroll => self.put_prop(sheet, &o, "val", Some(value.to_string())),
            _ => return Ok(()),
        }
        if let Some((i, r, c)) = self.linked_cell(sheet, &p) {
            self.sheets[i].set_source(ctx, r, c, cell)?;
        }
        Ok(())
    }

    /// 一覧の一番上に出す項目を変える。
    pub fn set_control_top(&mut self, sheet: usize, shape: usize, top: i64) {
        let o = self.sheets[sheet].shapes[shape].clone();
        self.put_prop(sheet, &o, "val", Some(top.to_string()));
    }

    fn put_prop(&mut self, sheet: usize, o: &Object, name: &str, value: Option<String>) {
        let Sort::Control(id) = o.sort() else { return };
        let x = Arc::make_mut(&mut self.sheets[sheet].extra);
        let Some(c) = x.controls.iter_mut().find(|c| c.id == id) else {
            return;
        };
        for l in &mut c.frag.links {
            let Target::Part(b) = &mut l.to else { continue };
            if !b.name.contains("ctrlProp") {
                continue;
            }
            let Ok(xml) = std::str::from_utf8(&b.bytes) else {
                continue;
            };
            let Some((start, end)) = tag(xml) else {
                continue;
            };
            let body = xml[start..end].trim_end_matches('/').trim_end();
            let head = body
                .split(|c: char| c.is_ascii_whitespace())
                .next()
                .unwrap_or("");
            let mut new = head.to_owned();
            for (k, v) in attrs_of(body).filter(|a| a.0 != name) {
                new.push_str(&format!(" {k}=\"{}\"", v.replace('"', "&quot;")));
            }
            if let Some(v) = &value {
                new.push_str(&format!(" {name}=\"{}\"", esc(v)));
            }
            if body.len() < end - start {
                new.push('/');
            }
            let bytes = format!("{}{new}{}", &xml[..start], &xml[end..]).into_bytes();
            *b = Arc::new(Blob {
                name: b.name.clone(),
                ext: b.ext.clone(),
                ctype: b.ctype.clone(),
                links: b.links.clone(),
                bytes,
            });
        }
    }

    /// コントロールを `w` × `h` DIP の枠に描く（コントロールでなければ `None`）。
    /// `value` は、つまみを動かしている間の値。
    pub fn control_items(
        &self,
        ctx: &Context,
        sheet: usize,
        o: &Object,
        size: (f32, f32),
        zoom: f32,
        value: Option<i64>,
    ) -> Option<Vec<Item>> {
        let c = self.control(sheet, o)?;
        let mut p = self.control_props(ctx, sheet, o)?;
        if let Some(v) = value {
            p.value = v;
        }
        let mut d = Draw {
            out: Vec::new(),
            zoom,
        };
        let part = o.view.parts.first();
        let text = part.and_then(|p| p.text.clone());
        let (w, h) = size;
        let whole = (0.0, 0.0, w, h);
        match p.kind {
            Kind::Ole => {
                let media = c.frag.links.iter().find_map(|l| match &l.to {
                    Target::Media(m) => Some(m.clone()),
                    _ => None,
                })?;
                d.out.push(Item::Image {
                    media,
                    crop: (0.0, 0.0, 0.0, 0.0),
                    size,
                    matrix: place(w / 2.0, h / 2.0),
                    clip: Vec::new(),
                });
            }
            Kind::Button => {
                d.panel(whole, 0xF0_F0F0, 0x8A_8A8A);
                d.body(text, whole, 1);
            }
            Kind::Check | Kind::Radio => {
                if let Some((c, _)) = part.and_then(|p| p.fill) {
                    d.fill(whole, c);
                }
                let s = 9.0 * zoom;
                let (l, t) = (3.0 * zoom, (h - s) / 2.0);
                if p.kind == Kind::Check {
                    let back = if p.value == 2 { 0xC8_C8C8 } else { 0xFF_FFFF };
                    d.panel((l, t, l + s, t + s), back, 0x60_6060);
                    if p.value == 1 {
                        d.line(
                            vec![
                                (l + s * 0.2, t + s * 0.5),
                                (l + s * 0.42, t + s * 0.74),
                                (l + s * 0.82, t + s * 0.24),
                            ],
                            1.5 * zoom,
                            0,
                        );
                    }
                } else {
                    let m = (l + s / 2.0, t + s / 2.0);
                    d.round(m, s / 2.0, 0x60_6060);
                    d.round(m, s / 2.0 - 1.0, 0xFF_FFFF);
                    if p.value == 1 {
                        d.round(m, s / 4.0, 0);
                    }
                }
                d.body(text, (l + s, 0.0, w, h), 1);
            }
            Kind::Label => d.body(text, whole, 0),
            Kind::Group => {
                let top = 6.0 * zoom;
                let c = 0xA0_A0A0;
                let wide = text.as_ref().map_or(0.0, |t| {
                    let n: f32 = t
                        .paras
                        .iter()
                        .flat_map(|p| &p.runs)
                        .flat_map(|r| r.text.chars().map(|c| (c, r.size)))
                        .map(|(c, s)| if c.is_ascii() { s * 0.55 } else { s })
                        .sum();
                    (n + 6.0) * zoom
                });
                let l = 6.0 * zoom;
                d.line(
                    vec![
                        (l, top),
                        (0.5, top),
                        (0.5, h - 0.5),
                        (w - 0.5, h - 0.5),
                        (w - 0.5, top),
                        ((l + wide).min(w - 0.5), top),
                    ],
                    1.0,
                    c,
                );
                if let Some(mut t) = text {
                    t.anchor = 0;
                    t.inset = (3.0, 0.0, 0.0, 0.0);
                    d.body(Some(t), (l, 0.0, w, top * 2.5), 0);
                }
            }
            Kind::List(drop) => {
                let list = self.control_list(ctx, sheet, &p);
                d.panel(whole, 0xFF_FFFF, 0x8A_8A8A);
                let side = (SCROLL * zoom).min(w);
                if drop {
                    let now = usize::try_from(p.value - 1).ok().and_then(|i| list.get(i));
                    d.words(now, (0.0, 0.0, w - side, h), 0);
                    d.arrow((w - side, 1.0, w - 1.0, h - 1.0), 2);
                } else {
                    let (n, line) = p.rows(h, zoom);
                    let last = list.len().saturating_sub(n);
                    let top = usize::try_from(p.top).unwrap_or(0).min(last);
                    let right = if last > 0 { w - side } else { w };
                    for (k, t) in list.iter().skip(top).take(n).enumerate() {
                        let y = 1.0 + k as f32 * line;
                        let b = (1.0, y, right - 1.0, (y + line).min(h - 1.0));
                        let on = p.value == (top + k + 1) as i64;
                        if on {
                            d.fill(b, 0x00_78D4);
                        }
                        d.words(Some(t), b, if on { 0xFF_FFFF } else { 0 });
                    }
                    if last > 0 {
                        let bar = Props {
                            value: top as i64,
                            min: 0,
                            max: last as i64,
                            page: n as i64,
                            wide: false,
                            ..p
                        };
                        d.bar(&bar, (w - side, 0.0, w, h));
                    }
                }
            }
            Kind::Spin if p.wide => {
                d.arrow((0.0, 0.0, w / 2.0, h), 3);
                d.arrow((w / 2.0, 0.0, w, h), 1);
            }
            Kind::Spin => {
                d.arrow((0.0, 0.0, w, h / 2.0), 0);
                d.arrow((0.0, h / 2.0, w, h), 2);
            }
            Kind::Scroll => d.bar(&p, whole),
            Kind::Other => return None,
        }
        Some(d.out)
    }
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => Some(*n),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    }
}

fn place(x: f32, y: f32) -> Matrix {
    Matrix {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: x,
        f: y,
    }
}

pub(crate) type Box4 = (f32, f32, f32, f32);

pub(crate) struct Draw {
    pub(crate) out: Vec<Item>,
    zoom: f32,
}

impl Draw {
    pub(crate) fn new(zoom: f32) -> Draw {
        Draw {
            out: Vec::new(),
            zoom,
        }
    }

    /// 1 行の文字（大きさ・色・太字）。`align` は 0: 左、1: 中央、2: 右。
    pub(crate) fn text(
        &mut self,
        t: &str,
        b: Box4,
        (size, color, bold): (f32, u32, bool),
        align: u8,
    ) {
        if t.is_empty() {
            return;
        }
        let run = Run {
            text: t.to_owned(),
            size,
            color,
            bold,
            font: "Yu Gothic UI".into(),
            ..Run::default()
        };
        let body = Body {
            paras: vec![Para {
                align,
                runs: vec![run],
            }],
            anchor: 1,
            inset: (2.0, 0.0, 1.0, 0.0),
            wrap: false,
            ..Body::default()
        };
        self.body(Some(body), b, 1);
    }

    pub(crate) fn poly(&mut self, points: Vec<(f32, f32)>, color: u32) {
        self.out.push(Item::Fill {
            paths: vec![points],
            color,
            alpha: 1.0,
        });
    }

    pub(crate) fn fill(&mut self, (l, t, r, b): Box4, color: u32) {
        self.poly(vec![(l, t), (r, t), (r, b), (l, b)], color);
    }

    pub(crate) fn panel(&mut self, b: Box4, back: u32, edge: u32) {
        self.fill(b, edge);
        self.fill((b.0 + 1.0, b.1 + 1.0, b.2 - 1.0, b.3 - 1.0), back);
    }

    pub(crate) fn line(&mut self, points: Vec<(f32, f32)>, width: f32, color: u32) {
        self.out.push(Item::Line {
            points,
            closed: false,
            width,
            color,
            alpha: 1.0,
            dash: Dash::Solid,
        });
    }

    fn round(&mut self, (x, y): (f32, f32), r: f32, color: u32) {
        let at = |i: i32| {
            let (s, c) = (i as f32 * std::f32::consts::TAU / 24.0).sin_cos();
            (x + r * c, y + r * s)
        };
        self.poly((0..24).map(at).collect(), color);
    }

    /// 矢印のボタン（0: 上、1: 右、2: 下、3: 左）。
    pub(crate) fn arrow(&mut self, b: Box4, to: u8) {
        self.panel(b, 0xF0_F0F0, 0xB4_B4B4);
        let (x, y) = ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
        let s = (b.2 - b.0).min(b.3 - b.1).min(14.0 * self.zoom) * 0.25;
        let v = [(-s, s / 2.0), (0.0, -s / 2.0), (s, s / 2.0)].map(|(a, c)| match to {
            0 => (x + a, y + c),
            1 => (x - c, y + a),
            2 => (x + a, y - c),
            _ => (x + c, y + a),
        });
        self.poly(v.to_vec(), 0x40_4040);
    }

    fn bar(&mut self, p: &Props, b: Box4) {
        let (w, h) = (b.2 - b.0, b.3 - b.1);
        self.fill(b, 0xE4_E4E4);
        let (long, thick) = if p.wide { (w, h) } else { (h, w) };
        let end = thick.min(SCROLL * self.zoom);
        let (t, size) = p.thumb(long, end);
        if p.wide {
            self.arrow((b.0, b.1, b.0 + end, b.3), 3);
            self.arrow((b.2 - end, b.1, b.2, b.3), 1);
            self.panel((b.0 + t, b.1, b.0 + t + size, b.3), 0xC2_C2C2, 0xA0_A0A0);
        } else {
            self.arrow((b.0, b.1, b.2, b.1 + end), 0);
            self.arrow((b.0, b.3 - end, b.2, b.3), 2);
            self.panel((b.0, b.1 + t, b.2, b.1 + t + size), 0xC2_C2C2, 0xA0_A0A0);
        }
    }

    pub(crate) fn body(&mut self, body: Option<Body>, b: Box4, anchor: u8) {
        let Some(mut body) = body else { return };
        body.anchor = body.anchor.max(anchor);
        self.out.push(Item::Text {
            body: Arc::new(body),
            size: ((b.2 - b.0).max(1.0), (b.3 - b.1).max(1.0)),
            matrix: place((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0),
        });
    }

    fn words(&mut self, text: Option<&String>, b: Box4, color: u32) {
        let Some(t) = text.filter(|t| !t.is_empty()) else {
            return;
        };
        let run = Run {
            text: t.clone(),
            size: 9.0,
            color,
            font: "Yu Gothic UI".into(),
            ..Run::default()
        };
        let body = Body {
            paras: vec![Para {
                align: 0,
                runs: vec![run],
            }],
            anchor: 1,
            inset: (3.0, 0.0, 1.0, 0.0),
            wrap: false,
            ..Body::default()
        };
        self.body(Some(body), b, 1);
    }
}

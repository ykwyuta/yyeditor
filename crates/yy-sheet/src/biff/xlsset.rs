//! `.xls` のシートの設定（列・印刷・フィルター・条件付き書式・メモ・図など）。

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io;

use super::xls::{Book, Links, MAX_ITEMS, Plan, Row, areas, broken, follow, record, ref8, refs};
use super::xls::{font_at, string};
use super::xlsb::{COMPARE, DYNAMIC, ICONS, PERIODS};
use super::xlsdraw::{self, Obj, Page, Picture};
use super::xlslook::{Look, color16};
use super::{Check, MAIN, RELS, Rd, area, cell, error, pick, rich, text};
use crate::controls::Kind;
use crate::ctlmake;
use crate::xlsx::xml::{Num, esc};

/// 条件付き書式のルール 1 つ。
#[derive(Default)]
struct Rule {
    /// 種類（1 値・2 式・3 色・4 バー・5 上位・6 アイコン）
    kind: u8,
    compare: u8,
    formulas: Vec<String>,
    dxf: Option<usize>,
    order: Option<u16>,
    stop: bool,
    /// 細かい種類と、その設定
    form: Option<u16>,
    params: Vec<u8>,
    /// 色・バー・アイコンの中身
    body: String,
}

/// 条件付き書式の範囲と、ルール。
struct Rules {
    id: u16,
    areas: Vec<[u32; 4]>,
    corner: (u32, u32),
    list: Vec<Rule>,
}

/// フィルターの列。
#[derive(Default)]
struct Column {
    hide: bool,
    body: String,
}

/// 表。
struct Table {
    id: u32,
    area: [u32; 4],
    head: bool,
    total: bool,
    filter: bool,
    /// 数と、中身
    columns: (u16, String),
    name: String,
    style: String,
}

/// メモ。
struct Note {
    at: (u32, u32),
    shown: bool,
    obj: u16,
    who: String,
}

/// 直した設定。
pub(super) struct Done {
    pub head: String,
    pub tail: String,
    pub parts: Vec<(String, Vec<u8>)>,
    pub links: Vec<(String, Links)>,
}

pub(super) struct Settings<'a> {
    book: &'a Book,
    look: &'a mut Look,
    filter: Option<[u32; 4]>,
    /// シートの番号（1 から）
    n: usize,
    pub calc: String,
    /// 反復計算（使うか・回数・誤差）
    turns: (u16, u16, f64),
    /// 列（始め・終わり・幅・書式・設定）
    cols: Vec<[u16; 5]>,
    chars: u16,
    wide: Option<u16>,
    height: (u16, u16),
    rows: BTreeMap<u16, Row>,
    flags: u16,
    tab: String,
    view: u16,
    pane: Option<(u16, u16)>,
    merges: String,
    guard: [bool; 3],
    password: u16,
    allow: Option<u32>,
    scenarios: String,
    links: String,
    rel: Links,
    linked: usize,
    checks: String,
    rules: Vec<Rules>,
    columns: BTreeMap<(u32, u16), Column>,
    margins: [Option<f64>; 6],
    print: [bool; 4],
    setup: Option<[u8; 34]>,
    words: [String; 6],
    word_flags: u16,
    breaks: [String; 2],
    drawing: Vec<u8>,
    objects: Vec<Obj>,
    notes: Vec<Note>,
    tables: Vec<Table>,
}

impl<'a> Settings<'a> {
    pub(super) fn new(
        book: &'a Book,
        look: &'a mut Look,
        filter: Option<[u32; 4]>,
        n: usize,
    ) -> Settings<'a> {
        Settings {
            book,
            look,
            filter,
            n,
            calc: String::new(),
            turns: (0, 100, 0.001),
            cols: Vec::new(),
            chars: 8,
            wide: None,
            height: (0, 255),
            rows: BTreeMap::new(),
            flags: 0xC0,
            tab: String::new(),
            view: 2,
            pane: None,
            merges: String::new(),
            guard: [false; 3],
            password: 0,
            allow: None,
            scenarios: String::new(),
            links: String::new(),
            rel: Links::default(),
            linked: 0,
            checks: String::new(),
            rules: Vec::new(),
            columns: BTreeMap::new(),
            margins: [None; 6],
            print: [false; 4],
            setup: None,
            words: Default::default(),
            word_flags: 0b1100,
            breaks: Default::default(),
            drawing: Vec::new(),
            objects: Vec::new(),
            notes: Vec::new(),
            tables: Vec::new(),
        }
    }

    /// シートの記録を読む。
    pub(super) fn read(&mut self, start: usize) -> io::Result<Plan> {
        let book = self.book;
        let b = &book.data[..];
        let Some((0x809, _, mut at)) = record(b, start) else {
            return Err(broken());
        };
        let mut plan = Plan::default();
        let mut depth = 0;
        while let Some((id, d, next)) = record(b, at) {
            if id == 0xEF && depth == 0 {
                // ふりがなを出す範囲
                let mut r = Rd(d.get(4..).unwrap_or_default());
                plan.shown = refs(&mut r).unwrap_or_default();
                plan.shown.truncate(8192);
            }
            let here = at;
            at = next;
            if id == 0x809 {
                // 中に置かれたグラフ
                if depth == 0
                    && let Some(o) = self.objects.last_mut()
                {
                    o.chart = Some(next);
                }
                depth += 1;
                continue;
            }
            if id == 0x0A {
                if depth == 0 {
                    break;
                }
                depth -= 1;
                continue;
            }
            if depth > 0 {
                continue;
            }
            match id {
                0x201 | 0x203 | 0x204 | 0x205 | 0x27E | 0xFD | 0xBD | 0xBE | 0x06 | 0xD6 => {
                    let mut r = Rd(d);
                    if let (Some(row), Some(col)) = (r.u16(), r.u16()) {
                        let key = u32::from(row) << 16 | u32::from(col);
                        plan.cells.push((key, here as u32));
                    }
                }
                0xEC => {
                    self.drawing.extend_from_slice(d);
                    let (more, to) = follow(b, next, 0x3C);
                    for d in more {
                        self.drawing.extend_from_slice(d);
                    }
                    at = to;
                }
                0x1B6 => {
                    let (more, _) = follow(b, next, 0x3C);
                    let mut used = 0;
                    let w = words(d, &more, &mut used);
                    for d in more.iter().take(used) {
                        at += 4 + d.len();
                    }
                    if let Some(o) = self.objects.last_mut() {
                        o.words = w;
                    }
                }
                // 図の続きは、部品や文字の後の `CONTINUE` にもある
                0x3C if !self.drawing.is_empty() => self.drawing.extend_from_slice(d),
                0x87E => {
                    let (more, to) = follow(b, next, 0x87F);
                    at = to;
                    let _ = self.filter12(d, &more);
                }
                0x872 | 0x878 => {
                    let mut all = d.to_vec();
                    let (more, to) = follow(b, next, 0x875);
                    at = to;
                    for d in more {
                        all.extend_from_slice(d.get(12..).unwrap_or(&[]));
                    }
                    if self.table(&all).is_none() {
                        book.lose("テーブルの設定（値は残します）");
                    }
                }
                _ => {
                    let _ = self.one(id, d);
                }
            }
        }
        if !plan.cells.is_sorted_by_key(|c| c.0) {
            plan.cells.sort_by_key(|c| c.0);
        }
        self.calc = format!(
            "<calcPr iterate=\"{}\" iterateCount=\"{}\" iterateDelta=\"{}\"/>",
            self.turns.0,
            self.turns.1,
            Num(self.turns.2)
        );
        plan.height = self.height.1;
        plan.rows.clone_from(&self.rows);
        Ok(plan)
    }

    fn one(&mut self, id: u16, d: &[u8]) -> Option<()> {
        let mut r = Rd(d);
        match id {
            0x0C => self.turns.1 = r.u16()?,
            0x10 => self.turns.2 = r.f64().filter(|v| v.is_finite())?,
            0x11 => self.turns.0 = r.u16()? & 1,
            0x12 => self.guard[0] = r.u16()? != 0,
            0x13 => self.password = r.u16()?,
            0x63 => self.guard[1] = r.u16()? != 0,
            0xDD => self.guard[2] = r.u16()? != 0,
            0x14 => self.words[0] = string(&mut r)?,
            0x15 => self.words[1] = string(&mut r)?,
            0x89C => {
                r.take(28)?;
                self.word_flags = r.u16()?;
                let n = [r.u16()?, r.u16()?, r.u16()?, r.u16()?];
                for (i, n) in n.into_iter().enumerate() {
                    if n > 0 {
                        self.words[i + 2] = string(&mut r)?;
                    }
                }
            }
            0x1A | 0x1B => {
                let i = usize::from(id == 0x1A);
                for _ in 0..r.u16()? {
                    let (at, a, b) = (r.u16()?, r.u16()?, r.u16()?);
                    let _ = write!(
                        self.breaks[i],
                        "<brk id=\"{at}\" min=\"{a}\" max=\"{}\" man=\"1\"/>",
                        if i == 0 {
                            16_383
                        } else {
                            u32::from(b).max(1_048_575)
                        }
                    );
                }
            }
            0x26..=0x29 => self.margins[usize::from(id - 0x26)] = r.f64(),
            0x2A => self.print[2] = r.u16()? != 0,
            0x2B => self.print[3] = r.u16()? != 0,
            0x83 => self.print[0] = r.u16()? != 0,
            0x84 => self.print[1] = r.u16()? != 0,
            0xA1 => {
                self.setup = d.get(..34).and_then(|b| b.try_into().ok());
                let mut r = Rd(d.get(16..)?);
                self.margins[4] = r.f64();
                self.margins[5] = r.f64();
            }
            0x55 => self.chars = r.u16()?.min(255),
            0x99 => self.wide = r.u16(),
            0x225 => self.height = (r.u16()?, r.u16()? & 0x7FFF),
            0x81 => self.flags = r.u16()?,
            0x862 => {
                r.take(12)?;
                let (size, i) = (r.u32()?, r.u32()? & 127);
                if size >= 0x28 {
                    r.take(4)?;
                    self.tab = color16(&mut r, "tabColor")?;
                }
                if self.tab.is_empty() && i != 127 {
                    self.tab = format!("<tabColor indexed=\"{i}\"/>");
                }
            }
            0x7D if self.cols.len() < MAX_ITEMS => {
                self.cols
                    .push([r.u16()?, r.u16()?, r.u16()?, r.u16()?, r.u16()?]);
            }
            0x208 => {
                let row = r.u16()?;
                r.take(4)?;
                let height = r.u16()?;
                r.take(4)?;
                self.rows.insert(
                    row,
                    Row {
                        height,
                        flags: r.u16()?,
                        style: r.u16()? & 0xFFF,
                    },
                );
            }
            0x23E => self.view = r.u16()?,
            0x41 => self.pane = Some((r.u16()?, r.u16()?)),
            0xE5 => {
                for a in refs(&mut r)? {
                    let _ = write!(self.merges, "<mergeCell ref=\"{}\"/>", area(a));
                }
            }
            0x867 => {
                r.take(12)?;
                if r.u16()? == 2 {
                    r.take(5)?;
                    self.allow = r.u32();
                }
            }
            0xAF => self.scenario(&mut r)?,
            0x1B8 => self.hyperlink(&mut r)?,
            0x800 => {
                r.take(10)?;
                let t = r.wide(r.0.len() / 2)?;
                let t = t.split('\0').next()?;
                // すぐ前のリンクに付ける
                if self.links.ends_with("/>") && !t.is_empty() {
                    self.links.truncate(self.links.len() - 2);
                    let _ = write!(self.links, " tooltip=\"{}\"/>", text(t));
                }
            }
            0x1BE => {
                let flags = r.u32()?;
                let words = [
                    string(&mut r)?,
                    string(&mut r)?,
                    string(&mut r)?,
                    string(&mut r)?,
                ];
                // 記録の順は、説明の題・エラーの題・説明・エラー
                let [pt, et, p, e] = words;
                let mut codes = || {
                    let n = r.u16()?;
                    r.take(2)?;
                    r.take(n.into())
                };
                let c = [codes()?, codes()?];
                let a = refs(&mut r)?;
                let base = (a[0][0], a[0][2]);
                let f = c.map(|c| {
                    (!c.is_empty())
                        .then(|| self.book.formula(c, &[], base))
                        .flatten()
                });
                Check {
                    flags,
                    words: [et, e, pt, p],
                    formulas: f,
                    areas: areas(&a),
                }
                .xml(&mut self.checks);
            }
            0x1B0 | 0x879 => {
                if id == 0x879 {
                    r.take(12)?;
                }
                r.take(2)?;
                let id = r.u16()? >> 1;
                let bound = ref8(&mut r)?;
                let areas = refs(&mut r)?;
                self.rules.push(Rules {
                    id,
                    areas,
                    corner: (bound[0], bound[2]),
                    list: Vec::new(),
                });
            }
            0x1B1 => {
                let one = self.rule(&mut r).unwrap_or_default();
                self.rules.last_mut()?.list.push(one);
            }
            0x87A => {
                let one = self.rule12(&mut r).unwrap_or_default();
                self.rules.last_mut()?.list.push(one);
            }
            0x87B => self.rule_more(&mut r)?,
            0x9E => self.filter8(&mut r)?,
            0x1C => {
                let at = (r.u16()?.into(), u32::from(r.u16()?).min(255));
                let (f, obj) = (r.u16()?, r.u16()?);
                self.notes.push(Note {
                    at,
                    shown: f & 2 != 0,
                    obj,
                    who: string(&mut r).unwrap_or_default(),
                });
            }
            0x5D if self.objects.len() < MAX_ITEMS => self.objects.push(xlsdraw::object(d)?),
            0x877 => self.table_more(&mut r)?,
            0xB0 => self.book.lose("ピボットテーブル（値は残します）"),
            0xDC | 0x1AD | 0x802 => {
                self.book.lose("外部データの接続（値は残します）");
            }
            _ => {}
        }
        Some(())
    }

    /// シナリオ。
    fn scenario(&mut self, r: &mut Rd<'_>) -> Option<()> {
        let n = r.u16()?;
        let (lock, hide) = (r.u8()?, r.u8()?);
        let (name, note, user) = (r.u8()?, r.u8()?, r.u8()?);
        let name = r.narrow(name.into())?;
        let user = if user > 0 { string(r)? } else { String::new() };
        let note = if note > 0 { string(r)? } else { String::new() };
        let mut at = Vec::new();
        for _ in 0..n {
            at.push((r.u16()?, r.u16()?));
        }
        let mut o = format!(
            "<scenario name=\"{}\" locked=\"{lock}\" hidden=\"{hide}\" comment=\"{}\" user=\"{}\">",
            text(&name),
            text(&note),
            text(&user)
        );
        for (row, col) in at {
            let v = string(r)?;
            let _ = write!(
                o,
                "<inputCells r=\"{}\" val=\"{}\"/>",
                cell(row.into(), u32::from(col).min(255)),
                text(&v)
            );
        }
        o.push_str("</scenario>");
        self.scenarios.push_str(&o);
        Some(())
    }

    fn hyperlink(&mut self, r: &mut Rd<'_>) -> Option<()> {
        let a = ref8(r)?;
        r.take(20)?;
        let f = r.u32()?;
        let words = |r: &mut Rd<'_>| -> Option<String> {
            let n = r.u32()?;
            let s = r.wide(n as usize)?;
            Some(s.split('\0').next().unwrap_or("").to_owned())
        };
        let show = if f & 0x10 != 0 {
            words(r)?
        } else {
            String::new()
        };
        if f & 0x80 != 0 {
            words(r)?;
        }
        let mut to = String::new();
        if f & 1 != 0 {
            if f & 0x100 != 0 {
                to = words(r)?;
            } else {
                match r.take(16)?[0] {
                    // URL
                    0xE0 => {
                        let n = r.u32()? as usize;
                        let mut b = Rd(r.take(n)?);
                        let s = b.wide(n / 2)?;
                        to = s.split('\0').next()?.to_owned();
                    }
                    // ファイル
                    3 => {
                        let up = r.u16()?;
                        let n = r.u32()?;
                        let short = r.take(n as usize)?;
                        r.take(24)?;
                        let n = r.u32()? as usize;
                        let mut b = Rd(r.take(n)?);
                        let long = (|| {
                            let n = b.u32()? as usize;
                            b.take(2)?;
                            b.wide(n / 2)
                        })();
                        let plain = || {
                            let s = short.split(|b| *b == 0).next().unwrap_or(&[]);
                            String::from_utf8_lossy(s).into_owned()
                        };
                        to = "..\\".repeat(up.min(32).into()) + &long.unwrap_or_else(plain);
                    }
                    _ => return None,
                }
            }
        }
        let place = if f & 8 != 0 { words(r)? } else { String::new() };
        let _ = write!(self.links, "<hyperlink ref=\"{}\"", area(a));
        if !to.is_empty() {
            self.linked += 1;
            let id = format!("h{}", self.linked);
            self.rel.add(&id, "hyperlink", &to, true);
            let _ = write!(self.links, " r:id=\"{id}\"");
        }
        for (n, v) in [("location", place), ("display", show)] {
            if !v.is_empty() {
                let _ = write!(self.links, " {n}=\"{}\"", text(&v));
            }
        }
        self.links.push_str("/>");
        Some(())
    }

    /// 条件付き書式のルール（前からある形）。
    fn rule(&mut self, r: &mut Rd<'_>) -> Option<Rule> {
        let (kind, compare, a, b) = (r.u8()?, r.u8()?, r.u16()?, r.u16()?);
        let (dxf, used) = self.look.dxf(r.0, false)?;
        r.take(used)?;
        let mut o = Rule {
            kind,
            compare,
            dxf: Some(dxf),
            ..Rule::default()
        };
        self.rule_formulas(&mut o, r, a, b)?;
        Some(o)
    }

    fn rule_formulas(&self, o: &mut Rule, r: &mut Rd<'_>, a: u16, b: u16) -> Option<()> {
        let base = self.rules.last()?.corner;
        for n in [a, b] {
            if n == 0 {
                continue;
            }
            match self.book.formula(r.take(n.into())?, &[], base) {
                Some(f) => o.formulas.push(f),
                None => self.book.lose("条件付き書式の一部"),
            }
        }
        Some(())
    }

    /// 書式の大きさと、書式。
    fn dxf12(&mut self, r: &mut Rd<'_>) -> Option<Option<usize>> {
        let n = r.u32()? as usize;
        if n == 0 {
            r.take(2)?;
            return Some(None);
        }
        let d = r.take(n)?;
        Some(self.look.dxf(d, true).map(|d| d.0))
    }

    /// 条件付き書式のルール（色・バー・アイコンなど）。
    fn rule12(&mut self, r: &mut Rd<'_>) -> Option<Rule> {
        r.take(12)?;
        let (kind, compare, a, b) = (r.u8()?, r.u8()?, r.u16()?, r.u16()?);
        let mut o = Rule {
            kind,
            compare,
            dxf: self.dxf12(r)?,
            ..Rule::default()
        };
        self.rule_formulas(&mut o, r, a, b)?;
        let n = r.u16()?;
        r.take(n.into())?;
        o.stop = r.u8()? & 2 != 0;
        o.order = Some(r.u16()?);
        o.form = Some(r.u16()?);
        let n = r.u8()?;
        o.params = r.take(n.into())?.to_vec();
        let base = self.rules.last()?.corner;
        let limit = |r: &mut Rd<'_>, gte: &dyn Fn(&mut Rd<'_>) -> Option<bool>| {
            let (t, n) = (r.u8()?, r.u16()?);
            let f = r.take(n.into())?;
            let mut v = String::new();
            if n > 0 {
                v = esc(&self.book.formula(f, &[], base)?);
            } else if !matches!(t, 2 | 3) {
                v = Num(r.f64()?).to_string();
            }
            let on = gte(r)?;
            let mut x = format!(
                "<cfvo type=\"{}\"",
                pick(
                    &[
                        "num",
                        "num",
                        "min",
                        "max",
                        "percent",
                        "percentile",
                        "num",
                        "formula"
                    ],
                    t.into()
                )
            );
            if !v.is_empty() {
                let _ = write!(x, " val=\"{v}\"");
            }
            x.push_str(if on { "/>" } else { " gte=\"0\"/>" });
            Some(x)
        };
        match kind {
            3 => {
                r.take(3)?;
                let (n, m) = (r.u8()?, r.u8()?);
                r.take(1)?;
                o.body.push_str("<colorScale>");
                for _ in 0..n {
                    let x = limit(r, &|_| Some(true))?;
                    r.take(8)?;
                    o.body.push_str(&x);
                }
                for _ in 0..m {
                    r.take(8)?;
                    o.body.push_str(&color16(r, "color")?);
                }
                o.body.push_str("</colorScale>");
            }
            4 => {
                r.take(3)?;
                let (f, low, high) = (r.u8()?, r.u8()?, r.u8()?);
                let c = color16(r, "color")?;
                let _ = write!(
                    o.body,
                    "<dataBar minLength=\"{low}\" maxLength=\"{high}\" showValue=\"{}\">{}{}{c}</dataBar>",
                    1 - (f >> 1 & 1),
                    limit(r, &|_| Some(true))?,
                    limit(r, &|_| Some(true))?
                );
            }
            6 => {
                r.take(3)?;
                let (n, set, f) = (r.u8()?, r.u8()?, r.u8()?);
                let _ = write!(
                    o.body,
                    "<iconSet iconSet=\"{}\" showValue=\"{}\" reverse=\"{}\">",
                    pick(&ICONS, set.into()),
                    1 - (f & 1),
                    f >> 2 & 1
                );
                for _ in 0..n {
                    let x = limit(r, &|r| {
                        let on = r.u8()? != 0;
                        r.take(4)?;
                        Some(on)
                    })?;
                    o.body.push_str(&x);
                }
                o.body.push_str("</iconSet>");
            }
            _ => {}
        }
        Some(o)
    }

    /// 前からある形のルールの、足りない設定。
    fn rule_more(&mut self, r: &mut Rd<'_>) -> Option<()> {
        r.take(12)?;
        let new = r.u32()? != 0;
        let id = r.u16()?;
        if new {
            // 次の記録が、このルール
            return None;
        }
        let i = r.u16()?;
        r.take(1)?;
        let (form, order, f) = (r.u8()?, r.u16()?, r.u8()?);
        let dxf = if r.u8()? != 0 { self.dxf12(r)? } else { None };
        let n = r.u8()?;
        let params = r.take(n.into())?.to_vec();
        let set = self.rules.iter_mut().find(|s| s.id == id)?;
        let rule = set.list.get_mut(usize::from(i))?;
        (rule.form, rule.order, rule.stop) = (Some(form.into()), Some(order), f & 2 != 0);
        rule.dxf = dxf.or(rule.dxf);
        rule.params = params;
        Some(())
    }

    fn rules_xml(&self) -> String {
        let mut o = String::new();
        for s in &self.rules {
            let _ = write!(o, "<conditionalFormatting sqref=\"{}\">", areas(&s.areas));
            for r in &s.list {
                let plain = if r.kind == 1 { 0 } else { 1 };
                let form = r.form.unwrap_or(plain);
                let mut p = Rd(&r.params);
                let mut a = String::new();
                let mut formulas = true;
                let name = match (r.kind, form) {
                    (3, _) => "colorScale",
                    (4, _) => "dataBar",
                    (6, _) => "iconSet",
                    (1, 0 | 1) => {
                        let op = pick(&COMPARE, u32::from(r.compare).wrapping_sub(1));
                        let _ = write!(a, " operator=\"{op}\"");
                        "cellIs"
                    }
                    (_, 5) => {
                        let f = p.u8().unwrap_or(1);
                        let _ = write!(
                            a,
                            " rank=\"{}\" bottom=\"{}\" percent=\"{}\"",
                            p.u16().unwrap_or(10),
                            1 - (f & 1),
                            f >> 1 & 1
                        );
                        formulas = false;
                        "top10"
                    }
                    (_, 7) => {
                        formulas = false;
                        "uniqueValues"
                    }
                    (_, 0x1B) => {
                        formulas = false;
                        "duplicateValues"
                    }
                    (_, 8) => {
                        let i = usize::from(p.u16().unwrap_or(0).min(3));
                        // 探す文字は、式の中にだけある
                        let f = r.formulas.first().map_or("", String::as_str);
                        match quoted(f) {
                            Some(t) => {
                                let _ = write!(
                                    a,
                                    " operator=\"{}\" text=\"{}\"",
                                    ["containsText", "notContains", "beginsWith", "endsWith"][i],
                                    text(&t)
                                );
                                ["containsText", "notContainsText", "beginsWith", "endsWith"][i]
                            }
                            None => "expression",
                        }
                    }
                    (_, 9) => "containsBlanks",
                    (_, 0xA) => "notContainsBlanks",
                    (_, 0xB) => "containsErrors",
                    (_, 0xC) => "notContainsErrors",
                    (_, 0xF..=0x18) => {
                        let _ = write!(
                            a,
                            " timePeriod=\"{}\"",
                            pick(&PERIODS, u32::from(form) - 0xF)
                        );
                        "timePeriod"
                    }
                    (_, 0x19 | 0x1A | 0x1D | 0x1E) => {
                        let _ = write!(
                            a,
                            " aboveAverage=\"{}\" equalAverage=\"{}\"",
                            u8::from(matches!(form, 0x19 | 0x1D)),
                            u8::from(form >= 0x1D)
                        );
                        if let Some(n) = p.u16().filter(|n| *n > 0) {
                            let _ = write!(a, " stdDev=\"{n}\"");
                        }
                        formulas = false;
                        "aboveAverage"
                    }
                    _ => "expression",
                };
                if formulas && r.body.is_empty() && r.formulas.is_empty() {
                    continue;
                }
                let _ = write!(o, "<cfRule type=\"{name}\"{a}");
                if let Some(n) = r.order {
                    let _ = write!(o, " priority=\"{n}\"");
                }
                if let Some(n) = r.dxf.filter(|_| r.body.is_empty()) {
                    let _ = write!(o, " dxfId=\"{n}\"");
                }
                if r.stop {
                    o.push_str(" stopIfTrue=\"1\"");
                }
                o.push('>');
                if formulas {
                    for f in &r.formulas {
                        // 先月・来月の式は、古い形式では書けない
                        let mut f = f.clone();
                        if f == "#VALUE!" && matches!(form, 0x13 | 0x14) {
                            let c = cell(s.corner.0, s.corner.1);
                            let t = if form == 0x13 { "0-1" } else { "0+1" };
                            let t = format!("EDATE(TODAY(),{t})");
                            f = format!("AND(MONTH({c})=MONTH({t}),YEAR({c})=YEAR({t}))");
                        }
                        let _ = write!(o, "<formula>{}</formula>", esc(&f));
                    }
                }
                let _ = write!(o, "{}</cfRule>", r.body);
            }
            o.push_str("</conditionalFormatting>");
        }
        o
    }

    /// フィルターの列（前からある形）。
    fn filter8(&mut self, r: &mut Rd<'_>) -> Option<()> {
        let (i, f) = (r.u16()?, r.u16()?);
        let c = self.columns.entry((u32::MAX, i)).or_default();
        if let Some(b) = custom(f, r) {
            c.body = b;
        }
        Some(())
    }

    /// フィルターの列（値の一覧・色・日付など）。
    fn filter12(&mut self, d: &[u8], more: &[&[u8]]) -> Option<()> {
        let mut r = Rd(d);
        r.take(12)?;
        let i = r.u16()?;
        let (hide, look, kind) = (r.u32()?, r.u32()?, r.u32()?);
        let (n, dates) = (r.u32()?, r.u32()?);
        r.take(6)?;
        let id = r.u32()?;
        r.take(16)?;
        let mut body = String::new();
        match look {
            1 | 2 => {
                if let Some(Some(d)) = self.dxf12(&mut r) {
                    body = format!(
                        "<colorFilter dxfId=\"{d}\" cellColor=\"{}\"/>",
                        u8::from(look == 1)
                    );
                }
            }
            3 => {
                let (s, i) = (r.u32()?, r.u32()?);
                body = format!("<iconFilter iconSet=\"{}\"", pick(&ICONS, s));
                if i != u32::MAX {
                    let _ = write!(body, " iconId=\"{i}\"");
                }
                body.push_str("/>");
            }
            _ => {}
        }
        let mut list = String::new();
        let mut blank = false;
        let mut value = None;
        let total = n as usize + dates as usize;
        for (k, d) in more.iter().take(total).enumerate() {
            let mut r = Rd(d.get(12..).unwrap_or(&[]));
            if k < n as usize {
                let (t, _) = (r.u8()?, r.u8()?);
                let v = r.take(8)?;
                match t {
                    6 => {
                        let wide = r.0.first().is_some_and(|f| f & 1 != 0);
                        let len = (r.0.len().saturating_sub(1)) >> u8::from(wide);
                        let _ = write!(list, "<filter val=\"{}\"/>", text(&r.narrow(len)?));
                    }
                    4 => {
                        let v = Rd(v).f64()?;
                        value = Some(v);
                        let _ = write!(list, "<filter val=\"{}\"/>", Num(v));
                    }
                    0x0C => blank = true,
                    _ => {}
                }
            } else {
                let v: [u32; 6] = [
                    r.u16()?.into(),
                    r.u16()?.into(),
                    r.u32()?,
                    r.u16()?.into(),
                    r.u16()?.into(),
                    r.u16()?.into(),
                ];
                r.take(6)?;
                let n = r.u32()?.min(5) + 1;
                list.push_str("<dateGroupItem");
                let names = ["year", "month", "day", "hour", "minute", "second"];
                for (n, v) in names.iter().zip(v).take(n as usize) {
                    let _ = write!(list, " {n}=\"{v}\"");
                }
                list.push_str("/>");
            }
        }
        if kind != 0 {
            body = format!("<dynamicFilter type=\"{}\"", pick(&DYNAMIC, kind));
            if let Some(v) = value {
                let _ = write!(body, " val=\"{}\"", Num(v));
            }
            body.push_str("/>");
        } else if !list.is_empty() || blank {
            body = format!("<filters blank=\"{}\">{list}</filters>", u8::from(blank));
        }
        let c = self.columns.entry((id, i)).or_default();
        c.hide = hide != 0;
        if !body.is_empty() {
            c.body = body;
        }
        Some(())
    }

    /// 表（`id` は表の番号。シートのフィルターは `u32::MAX`）のフィルターの中身。
    fn filter_xml(&self, id: u32, a: [u32; 4]) -> String {
        let mut o = format!("<autoFilter ref=\"{}\">", area(a));
        for ((_, i), c) in self.columns.iter().filter(|c| c.0.0 == id) {
            let _ = write!(
                o,
                "<filterColumn colId=\"{i}\" hiddenButton=\"{}\">{}</filterColumn>",
                u8::from(c.hide),
                c.body
            );
        }
        o.push_str("</autoFilter>");
        o
    }

    /// 表の設定。
    fn table(&mut self, d: &[u8]) -> Option<()> {
        let mut r = Rd(d);
        r.take(12)?;
        if r.u16()? != 5 {
            return Some(());
        }
        r.take(5)?;
        let n = r.u16()?;
        r.take(6)?;
        let a = ref8(&mut r)?;
        for _ in 1..n {
            r.take(8)?;
        }
        let kind = r.u32()?;
        let id = r.u32()?;
        let (head, total) = (r.u32()?, r.u32()?);
        r.take(8)?;
        // 大きさの決まった部分
        r.take(4)?;
        let flags = r.u32()?;
        r.take(32)?;
        let name = string(&mut r)?;
        let count = r.u16()?;
        for b in [14, 20] {
            if flags >> b & 1 == 1 {
                string(&mut r)?;
            }
        }
        // 外部データの表（3）は、ふつうの表にする
        if !matches!(kind, 0 | 3) || u32::from(count) != a[3] - a[2] + 1 {
            return None;
        }
        let mut columns = String::new();
        for i in 0..count {
            columns.push_str(&self.column(&mut r, u32::from(i) + 1, a, kind == 3)?);
        }
        self.tables.push(Table {
            id,
            area: a,
            head: head != 0,
            total: total != 0,
            filter: flags & 2 != 0,
            columns: (count, columns),
            name,
            style: String::new(),
        });
        Some(())
    }

    /// 表の列。
    fn column(&self, r: &mut Rd<'_>, i: u32, a: [u32; 4], outside: bool) -> Option<String> {
        const KINDS: [&str; 10] = [
            "none",
            "average",
            "count",
            "countNums",
            "max",
            "min",
            "sum",
            "stdDev",
            "var",
            "custom",
        ];
        r.take(12)?;
        let kind = r.u32()?;
        let agg = r.u32()?;
        r.take(4)?;
        let f = r.u32()?;
        let insert = r.u32()?;
        r.take(4)?;
        let first = string(r)?;
        let caption = string(r)?;
        r.take(agg as usize)?;
        r.take(insert as usize)?;
        if f & 1 != 0 {
            let n = r.u32()?;
            r.take(2)?;
            r.take(n as usize)?;
        }
        // XML の対応の付いた列は読まない
        if f & 4 != 0 {
            return None;
        }
        let mut formula = String::new();
        for (b, tag) in [(3, "calculatedColumnFormula"), (7, "totalsRowFormula")] {
            if f >> b & 1 == 0 {
                continue;
            }
            let n = r.u16()?;
            let c = r.take(n.into())?;
            if b == 7 && f & 0x100 != 0 {
                return None;
            }
            if let Some(t) = self.book.formula(c, &[], (a[0] + 1, a[2] + i - 1)) {
                let _ = write!(formula, "<{tag}>{}</{tag}>", esc(&t));
            }
        }
        let total = if f & 0x400 != 0 {
            string(r)?
        } else {
            String::new()
        };
        if outside {
            r.take(4)?;
        }
        let name = if caption.is_empty() { first } else { caption };
        let mut o = format!(
            "<tableColumn id=\"{i}\" name=\"{}\"",
            text(&name).replace('\n', "_x000a_")
        );
        if kind != 0 {
            let _ = write!(o, " totalsRowFunction=\"{}\"", pick(&KINDS, kind));
        } else if !total.is_empty() {
            let _ = write!(o, " totalsRowLabel=\"{}\"", text(&total));
        }
        let _ = write!(o, ">{formula}</tableColumn>");
        Some(o)
    }

    fn table_more(&mut self, r: &mut Rd<'_>) -> Option<()> {
        r.take(12)?;
        let (kind, id) = (r.u16()?, r.u32()?);
        let t = self.tables.iter_mut().find(|t| t.id == id)?;
        match kind {
            1 => {
                let f = r.u16()?;
                let name = string(r)?;
                t.style = format!(
                    "<tableStyleInfo name=\"{}\" showFirstColumn=\"{}\" showLastColumn=\"{}\" showRowStripes=\"{}\" showColumnStripes=\"{}\"/>",
                    text(&name),
                    f & 1,
                    f >> 1 & 1,
                    f >> 2 & 1,
                    f >> 3 & 1
                );
            }
            2 => {
                let name = string(r)?;
                if !name.is_empty() {
                    t.name = name;
                }
            }
            _ => {}
        }
        Some(())
    }

    /// 列の幅（ピクセル）。
    fn col_px(&self, c: u32) -> f64 {
        let (name, size) = self.look.base();
        let digit = f64::from(crate::geom::digit_px(name, size as f32));
        let set = self
            .cols
            .iter()
            .find(|s| (u32::from(s[0])..=u32::from(s[1])).contains(&c));
        match set {
            Some(s) if s[4] & 1 != 0 => 0.0,
            Some(s) => (f64::from(s[2]) / 256.0 * digit).round(),
            None => match self.wide {
                Some(w) => (f64::from(w) / 256.0 * digit).round(),
                None => ((f64::from(self.chars) * digit + 5.0) / 8.0).ceil() * 8.0,
            },
        }
    }

    fn row_px(&self, r: u32) -> f64 {
        let set = self.rows.get(&(r as u16));
        let h = match set {
            Some(s) if s.flags & 0x20 != 0 => 0,
            Some(s) => s.height & 0x7FFF,
            None if self.height.0 & 2 != 0 => 0,
            None => self.height.1,
        };
        (f64::from(h) / 15.0).round()
    }

    /// グラフだけのシートの設定（図の前に書くもの）。
    pub(super) fn chart_page(&self) -> String {
        let mut o = format!("<sheetPr>{}</sheetPr>", self.tab);
        let mut p = String::new();
        self.print_xml(&mut p);
        // セルのためのものは除く
        o.push_str(p.find("<pageMargins").map_or("", |i| &p[i..]));
        o
    }

    /// 設定を、セルの前後の XML と部品にする。
    pub(super) fn finish(mut self, pics: &[Picture]) -> Done {
        let n = self.n;
        let mut done = Done {
            head: String::new(),
            tail: String::new(),
            parts: Vec::new(),
            links: Vec::new(),
        };
        let mut o = format!("<worksheet xmlns=\"{MAIN}\" xmlns:r=\"{RELS}\"><sheetPr>");
        let _ = write!(
            o,
            "{}<outlinePr summaryBelow=\"{}\" summaryRight=\"{}\"/><pageSetUpPr fitToPage=\"{}\"/></sheetPr><sheetViews><sheetView showGridLines=\"{}\">",
            self.tab,
            self.flags >> 6 & 1,
            self.flags >> 7 & 1,
            self.flags >> 8 & 1,
            self.view >> 1 & 1
        );
        if self.view & 8 != 0
            && let Some((x, y)) = self.pane
        {
            let _ = write!(o, "<pane xSplit=\"{x}\" ySplit=\"{y}\" state=\"frozen\"/>");
        }
        let _ = write!(
            o,
            "</sheetView></sheetViews><sheetFormatPr baseColWidth=\"{}\" defaultRowHeight=\"{}\" customHeight=\"{}\" zeroHeight=\"{}\"",
            self.chars,
            f64::from(self.height.1) / 20.0,
            self.height.0 & 1,
            self.height.0 >> 1 & 1
        );
        if let Some(w) = self.wide {
            let _ = write!(o, " defaultColWidth=\"{}\"", f64::from(w) / 256.0);
        }
        o.push_str("/><cols>");
        for [a, b, w, s, f] in &self.cols {
            if *a > 255 || a > b {
                continue;
            }
            let _ = write!(
                o,
                "<col min=\"{}\" max=\"{}\" width=\"{}\" style=\"{s}\" hidden=\"{}\" customWidth=\"{}\" outlineLevel=\"{}\"/>",
                a + 1,
                b.min(&255) + 1,
                f64::from(*w) / 256.0,
                f & 1,
                f >> 1 & 1,
                f >> 8 & 7
            );
        }
        o.push_str("</cols><sheetData>");
        done.head = o;

        let mut o = String::from("</sheetData>");
        if self.guard[0] {
            o.push_str("<sheetProtection sheet=\"1\"");
            let _ = write!(
                o,
                " objects=\"{}\" scenarios=\"{}\"",
                u8::from(self.guard[1]),
                u8::from(self.guard[2])
            );
            let f = self.allow.unwrap_or(0x4400);
            for (i, n) in [
                "formatCells",
                "formatColumns",
                "formatRows",
                "insertColumns",
                "insertRows",
                "insertHyperlinks",
                "deleteColumns",
                "deleteRows",
                "selectLockedCells",
                "sort",
                "autoFilter",
                "pivotTables",
                "selectUnlockedCells",
            ]
            .iter()
            .enumerate()
            {
                let _ = write!(o, " {n}=\"{}\"", 1 - (f >> (i + 2) & 1));
            }
            if self.password != 0 {
                let _ = write!(o, " password=\"{:04X}\"", self.password);
            }
            o.push_str("/>");
        }
        if !self.scenarios.is_empty() {
            let _ = write!(o, "<scenarios>{}</scenarios>", self.scenarios);
        }
        // 表のフィルターは、表の中に書く
        let within = |a: [u32; 4]| self.tables.iter().any(|t| t.area == a);
        if let Some(a) = self.filter.filter(|a| !within(*a)) {
            o.push_str(&self.filter_xml(u32::MAX, a));
        }
        if !self.merges.is_empty() {
            let _ = write!(o, "<mergeCells>{}</mergeCells>", self.merges);
        }
        o.push_str(&self.rules_xml());
        if !self.checks.is_empty() {
            let _ = write!(o, "<dataValidations>{}</dataValidations>", self.checks);
        }
        if !self.links.is_empty() {
            let _ = write!(o, "<hyperlinks>{}</hyperlinks>", self.links);
        }
        self.print_xml(&mut o);
        self.pictures(pics, &mut o, &mut done);
        let list = std::mem::take(&mut self.tables);
        if !list.is_empty() {
            o.push_str("<tableParts>");
            for (k, t) in list.iter().enumerate() {
                let part = format!("tables/table{n}_{}.xml", k + 1);
                let id = format!("t{}", k + 1);
                self.rel.add(&id, "table", &format!("../{part}"), false);
                let _ = write!(o, "<tablePart r:id=\"{id}\"/>");
                let x = self.table_xml(t);
                done.parts.push((format!("xl/{part}"), x.into_bytes()));
            }
            o.push_str("</tableParts>");
        }
        o.push_str("</worksheet>");
        done.tail = o;
        done.links.push((
            format!("xl/worksheets/sheet{n}.xml"),
            std::mem::take(&mut self.rel),
        ));
        done
    }

    fn table_xml(&self, t: &Table) -> String {
        let mut o = format!(
            "<table xmlns=\"{MAIN}\" id=\"{}\" name=\"{1}\" displayName=\"{1}\" ref=\"{2}\" headerRowCount=\"{3}\" totalsRowCount=\"{4}\">",
            t.id,
            text(&t.name),
            area(t.area),
            u8::from(t.head),
            u8::from(t.total)
        );
        if t.filter && t.head {
            let mut a = t.area;
            if t.total && a[1] > a[0] {
                a[1] -= 1;
            }
            o.push_str(&self.filter_xml(t.id, a));
        }
        let _ = write!(o, "<tableColumns count=\"{}\">{}", t.columns.0, t.columns.1);
        let _ = write!(o, "</tableColumns>{}</table>", t.style);
        o
    }

    fn print_xml(&self, o: &mut String) {
        let p = self.print.map(u8::from);
        let _ = write!(
            o,
            "<printOptions horizontalCentered=\"{}\" verticalCentered=\"{}\" headings=\"{}\" gridLines=\"{}\"/><pageMargins",
            p[0], p[1], p[2], p[3]
        );
        let plain = [0.7, 0.7, 0.75, 0.75, 0.3, 0.3];
        for ((n, v), d) in ["left", "right", "top", "bottom", "header", "footer"]
            .iter()
            .zip(self.margins)
            .zip(plain)
        {
            let _ = write!(
                o,
                " {n}=\"{}\"",
                Num(v.filter(|v| v.is_finite()).unwrap_or(d))
            );
        }
        o.push_str("/>");
        if let Some(b) = &self.setup {
            let v = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
            let f = u32::from(v(10));
            let _ = write!(
                o,
                "<pageSetup fitToWidth=\"{}\" fitToHeight=\"{}\" pageOrder=\"{}\" blackAndWhite=\"{}\" draft=\"{}\"",
                v(6),
                v(8),
                pick(&["downThenOver", "overThenDown"], f & 1),
                f >> 3 & 1,
                f >> 4 & 1
            );
            // 用紙などは、決まっていないことがある
            if f & 4 == 0 {
                let _ = write!(o, " paperSize=\"{}\"", v(0));
                if v(2) != 100 {
                    let _ = write!(o, " scale=\"{}\"", v(2));
                }
                if v(32) > 1 {
                    let _ = write!(o, " copies=\"{}\"", v(32));
                }
                if f & 0x40 == 0 {
                    let _ = write!(
                        o,
                        " orientation=\"{}\"",
                        pick(&["landscape", "portrait"], f >> 1 & 1)
                    );
                }
            }
            if f >> 7 & 1 == 1 {
                let _ = write!(
                    o,
                    " firstPageNumber=\"{}\" useFirstPageNumber=\"1\"",
                    v(4) as i16
                );
            }
            if f >> 5 & 1 == 1 {
                let _ = write!(
                    o,
                    " cellComments=\"{}\"",
                    pick(&["asDisplayed", "atEnd"], f >> 9 & 1)
                );
            }
            if f >> 10 & 3 != 0 {
                let _ = write!(
                    o,
                    " errors=\"{}\"",
                    pick(&["displayed", "blank", "dash", "NA"], f >> 10 & 3)
                );
            }
            o.push_str("/>");
        }
        let on = |b: u16| self.word_flags >> b & 1;
        let _ = write!(
            o,
            "<headerFooter differentOddEven=\"{}\" differentFirst=\"{}\" scaleWithDoc=\"{}\" alignWithMargins=\"{}\">",
            on(0),
            on(1),
            on(2),
            on(3)
        );
        for (n, w) in [
            "oddHeader",
            "oddFooter",
            "evenHeader",
            "evenFooter",
            "firstHeader",
            "firstFooter",
        ]
        .iter()
        .zip(&self.words)
        {
            if !w.is_empty() {
                let _ = write!(o, "<{n}>{}</{n}>", text(w));
            }
        }
        o.push_str("</headerFooter>");
        for (n, b) in ["rowBreaks", "colBreaks"].iter().zip(&self.breaks) {
            if !b.is_empty() {
                let _ = write!(o, "<{n}>{b}</{n}>");
            }
        }
    }

    /// 図・グラフ・部品・メモ。
    fn pictures(&mut self, pics: &[Picture], o: &mut String, done: &mut Done) {
        let n = self.n;
        let shapes = xlsdraw::shapes(&self.drawing);
        let mut page = Page::default();
        let mut vml = String::new();
        let mut controls = String::new();
        let mut boxes: HashMap<u16, [i64; 8]> = HashMap::new();
        let mut next = 0;
        let mut skip = 0;
        let mut radio = false;
        for (k, s) in shapes.iter().enumerate() {
            let obj = s.client.then(|| {
                next += 1;
                self.objects.get(next - 1)
            });
            if skip > 0 {
                skip -= 1;
                continue;
            }
            skip = s.inside();
            let (Some(Some(obj)), Some((flags, a))) = (obj, &s.anchor) else {
                continue;
            };
            let ends = xlsdraw::ends(a, &|c| self.col_px(c), &|r| self.row_px(r));
            let px = {
                let x = |c: u16, d: u16| {
                    (f64::from(d) / 1024.0 * self.col_px(c.into()) + 0.25).floor() as i64
                };
                let y = |r: u16, d: u16| {
                    (f64::from(d) / 256.0 * self.row_px(r.into()) + 0.25).floor() as i64
                };
                [
                    a[0].into(),
                    x(a[0], a[1]),
                    a[2].into(),
                    y(a[2], a[3]),
                    a[4].into(),
                    x(a[4], a[5]),
                    a[6].into(),
                    y(a[6], a[7]),
                ]
            };
            if obj.own || matches!(obj.kind, 0x0D | 0x0F) {
                continue;
            }
            if obj.kind == 0x19 {
                boxes.insert(obj.id, px);
                continue;
            }
            let key = format!("s{n}_{}", k + 1);
            if let Some(at) = obj.chart {
                let Some(x) = super::xlschart::convert(self.book, self.look, at) else {
                    self.book.lose("グラフの一部");
                    continue;
                };
                let part = format!("charts/chart{key}.xml");
                page.links.add(&key, "chart", &format!("../{part}"), false);
                done.parts.push((format!("xl/{part}"), x.into_bytes()));
                page.add(*flags, &ends, &chart_frame(k + 2, &key));
                continue;
            }
            if let Some(kind) = obj.control() {
                let id = s.id;
                let (list, first) = obj.settings(&|c| self.book.formula(c, &[], (0, 0)));
                let words = obj.words.as_ref().map(|w| w.0.as_str());
                let first = kind == Kind::Radio && (first || !radio);
                radio |= kind == Kind::Radio;
                let Some(m) = ctlmake::made(kind, id, k + 1, words, first, px, &list) else {
                    continue;
                };
                let part = format!("ctrlProps/ctrlProp{key}.xml");
                self.rel.add(&key, "ctrlProp", &format!("../{part}"), false);
                done.parts
                    .push((format!("xl/{part}"), m.props.into_bytes()));
                page.add(*flags, &ends, &m.shape);
                vml.push_str(&m.vml);
                let at = ends
                    .replace("<xdr:from>", "<from>")
                    .replace("</xdr:from>", "</from>")
                    .replace("<xdr:to>", "<to>")
                    .replace("</xdr:to>", "</to>");
                controls.push_str(
                    &m.control
                        .replace("r:id=\"\"", &format!("r:id=\"{key}\""))
                        .replace("<from></from><to></to>", &at),
                );
                continue;
            }
            if obj.embedded() {
                self.book
                    .lose("埋め込みのオブジェクトの中身（絵は残します）");
            }
            match xlsdraw::convert(s, obj, k + 1, &key, pics, &self.look.fonts) {
                Some(m) => {
                    page.add(*flags, &ends, &m.xml);
                    for (id, kind, to) in m.links {
                        page.links.full(&id, &kind, &to);
                    }
                    done.parts.extend(m.parts);
                }
                None => self.book.lose("図形の一部"),
            }
        }
        if !page.body.is_empty() {
            let part = format!("xl/drawings/drawing{n}.xml");
            self.rel.add("dr", "drawing", &format!("/{part}"), false);
            o.push_str("<drawing r:id=\"dr\"/>");
            done.parts.push((part.clone(), page.xml().into_bytes()));
            done.links.push((part, page.links));
        }
        let notes = std::mem::take(&mut self.notes);
        if !notes.is_empty() {
            let x = self.notes_xml(&notes, &boxes, &mut vml);
            let part = format!("xl/comments{n}.xml");
            self.rel.add("co", "comments", &format!("/{part}"), false);
            done.parts.push((part, x.into_bytes()));
        }
        if !vml.is_empty() {
            let part = format!("xl/drawings/vmlDrawing{n}.vml");
            self.rel.add("vm", "vmlDrawing", &format!("/{part}"), false);
            o.push_str("<legacyDrawing r:id=\"vm\"/>");
            let x = format!(
                "<xml xmlns:v=\"urn:schemas-microsoft-com:vml\" xmlns:o=\"urn:schemas-microsoft-com:office:office\" xmlns:x=\"urn:schemas-microsoft-com:office:excel\">{vml}</xml>"
            );
            done.parts.push((part, x.into_bytes()));
        }
        if !controls.is_empty() {
            let _ = write!(o, "<controls>{controls}</controls>");
        }
    }

    fn notes_xml(
        &self,
        notes: &[Note],
        boxes: &HashMap<u16, [i64; 8]>,
        vml: &mut String,
    ) -> String {
        let mut who: Vec<&str> = Vec::new();
        let mut list = String::new();
        for (k, n) in notes.iter().enumerate() {
            let i = who.iter().position(|w| *w == n.who).unwrap_or_else(|| {
                who.push(&n.who);
                who.len() - 1
            });
            let mut t = String::new();
            let words = (self.objects.iter())
                .find(|o| o.kind == 0x19 && o.id == n.obj)
                .and_then(|o| o.words.as_ref());
            if let Some((s, runs)) = words {
                rich(s, runs, &self.look.fonts, &mut t);
            }
            let _ = write!(
                list,
                "<comment ref=\"{}\" authorId=\"{i}\"><text>{t}</text></comment>",
                cell(n.at.0, n.at.1)
            );
            let Some(a) = boxes.get(&n.obj) else { continue };
            let a = a.map(|v| v.to_string()).join(", ");
            let _ = write!(
                vml,
                "<v:shape id=\"_x0000_n{k}\" type=\"#_x0000_t202\"><x:ClientData ObjectType=\"Note\"><x:Anchor>{a}</x:Anchor><x:Row>{}</x:Row><x:Column>{}</x:Column>{}</x:ClientData></v:shape>",
                n.at.0,
                n.at.1,
                if n.shown { "<x:Visible/>" } else { "" }
            );
        }
        let who: String = who
            .iter()
            .map(|w| format!("<author>{}</author>", text(w)))
            .collect();
        format!(
            "<comments xmlns=\"{MAIN}\"><authors>{who}</authors><commentList>{list}</commentList></comments>"
        )
    }
}

/// グラフの枠。
pub(super) fn chart_frame(id: usize, rel: &str) -> String {
    format!(
        "<xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"{id}\" name=\"グラフ {}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></xdr:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"><c:chart xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" r:id=\"{rel}\"/></a:graphicData></a:graphic></xdr:graphicFrame>",
        id - 1
    )
}

/// 式の中の、初めの文字列（計算の部分がなければ）。
fn quoted(f: &str) -> Option<String> {
    let i = f.find('"')? + 1;
    let mut o = String::new();
    let mut it = f[i..].chars().peekable();
    while let Some(c) = it.next() {
        if c == '"' {
            if it.peek() != Some(&'"') {
                return Some(o);
            }
            it.next();
        }
        o.push(c);
    }
    None
}

/// 図の文字と、文字ごとのフォント。
fn words(d: &[u8], more: &[&[u8]], used: &mut usize) -> Option<(String, Vec<(u16, u16)>)> {
    let mut r = Rd(d.get(10..)?);
    let (n, size) = (usize::from(r.u16()?), usize::from(r.u16()?));
    if n == 0 {
        return None;
    }
    // 文字は、続きの記録にまたがることがある
    let mut left = n;
    let mut s = Vec::new();
    let mut parts = more.iter();
    while left > 0 {
        let p = parts.next()?;
        *used += 1;
        let wide = p.first()? & 1;
        let k = ((p.len() - 1) >> wide).min(left);
        if k == 0 {
            return None;
        }
        s.extend(Rd(p).narrow(k)?.encode_utf16());
        left -= k;
    }
    let mut all: Vec<u8> = Vec::new();
    while all.len() < size {
        all.extend_from_slice(parts.next()?);
        *used += 1;
    }
    let mut runs = Vec::new();
    for c in all.chunks_exact(8) {
        let at = u16::from_le_bytes([c[0], c[1]]);
        // 最後の 1 つは終わりの印
        if usize::from(at) < n {
            runs.push((at, font_at(u16::from_le_bytes([c[2], c[3]]))));
        }
    }
    Some((String::from_utf16_lossy(&s), runs))
}

/// 前からある形のフィルターの条件。
fn custom(f: u16, r: &mut Rd<'_>) -> Option<String> {
    const OPS: [&str; 7] = [
        "equal",
        "lessThan",
        "equal",
        "lessThanOrEqual",
        "greaterThan",
        "notEqual",
        "greaterThanOrEqual",
    ];
    let mut ops = Vec::new();
    for _ in 0..2 {
        let (t, op) = (r.u8()?, r.u8()?);
        ops.push((t, op, r.take(8)?));
    }
    if f & 0x10 != 0 {
        let limit = Rd(ops[0].2).f64()?;
        let mut o = format!(
            "<top10 top=\"{}\" percent=\"{}\" val=\"{}\"",
            f >> 5 & 1,
            f >> 6 & 1,
            f >> 7
        );
        if ops[0].0 == 4 {
            let _ = write!(o, " filterVal=\"{}\"", Num(limit));
        }
        o.push_str("/>");
        return Some(o);
    }
    let mut o = String::new();
    let mut n = 0;
    for (t, op, b) in ops {
        let v = match t {
            2 => Num(super::rk(Rd(b).u32()?)).to_string(),
            4 => Num(Rd(b).f64()?).to_string(),
            6 => text(&r.narrow(b[4].into())?),
            8 => {
                if b[1] != 0 {
                    error(b[0]).to_owned()
                } else {
                    b[0].to_string()
                }
            }
            // 空のセル・空でないセル
            0x0C => return Some("<filters blank=\"1\"/>".into()),
            0x0E => " ".into(),
            _ => continue,
        };
        n += 1;
        let op = if t == 0x0E { 5 } else { op };
        let _ = write!(
            o,
            "<customFilter operator=\"{}\" val=\"{v}\"/>",
            pick(&OPS, op.into())
        );
    }
    (n > 0).then(|| {
        format!(
            "<customFilters and=\"{}\">{o}</customFilters>",
            u8::from(n == 2 && f & 3 == 0)
        )
    })
}

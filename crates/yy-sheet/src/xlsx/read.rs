//! `.xlsx` を開く: 部品のつながり（関連）・ブック・共有文字列。シートの中身は [`super::sheet`]。

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read as _, Seek as _};
use std::path::Path;
use std::sync::Arc;

use yy_formula::Expr;
use yy_numfmt::DateSystem;

use super::kept::{self, PartCache};
use super::notes;
use super::objects;
use super::styles::{Colors, Xfs};
use super::xml::{Elem, Event, Xml, decode_x, unescape};
use super::zip::{Zip, invalid};
use super::{Loaded, Lost, Progress, cancelled, extra, parts, sheet, styles};
use crate::biff::{xls, xlsb};
use crate::extra::{BookProtect, Control, State};
use crate::formula::Iterate;
use crate::formula::{Formula, Name};
use crate::geom::BaseFont;
use crate::links::Link;
use crate::qtable;
use crate::rich::{MAX_RUNS, Rich};
use crate::ruby::{Align, Face, Kind, Ruby};
use crate::shape::Look;
use crate::style::Style;
use crate::tables::find_table;
use crate::{Context, Sheet, Workbook, cfb, crypt};

/// シートの数の上限。
const MAX_SHEETS: usize = 4096;
/// 定義された名前の数の上限。
const MAX_NAMES: usize = 65_536;
/// 共有文字列の、合計の長さと数の上限。
const MAX_STRINGS: u64 = 4 << 30;
const MAX_STRING_COUNT: usize = 100_000_000;
/// 1 つの文字列のふりがなの大きさ（バイト）と、ブック全体のふりがなの大きさ（バイト）
const MAX_READING: usize = 100_000;
const MAX_RUBY: usize = 256 << 20;
/// 書式・ブックなどの小さい部品の大きさの上限。
pub(super) const MAX_PART: u64 = 256 << 20;

/// 関連（部品から部品への参照）。
#[derive(Clone, Debug)]
pub(crate) struct Rel {
    pub id: String,
    /// 種類（URL の最後の部分。`worksheet`・`drawing` など）と、URL の全体
    pub kind: String,
    pub full: String,
    /// 部品の名前
    pub target: String,
    pub external: bool,
}

/// 部品の関連を読む（なければ空）。
pub(crate) fn rels(zip: &Zip, part: &str) -> io::Result<Vec<Rel>> {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    let name = if dir.is_empty() {
        format!("_rels/{file}.rels")
    } else {
        format!("{dir}/_rels/{file}.rels")
    };
    let Some(b) = zip.read(&name, MAX_PART)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let mut x = Xml::new(&b[..]);
    loop {
        match x.next()? {
            Event::Start(t) if t.name == "Relationship" => {
                let target = t.attr("Target").unwrap_or_default();
                let external = t.raw("TargetMode") == Some("External");
                out.push(Rel {
                    id: t.attr("Id").unwrap_or_default().into_owned(),
                    kind: t
                        .attr("Type")
                        .unwrap_or_default()
                        .rsplit('/')
                        .next()
                        .unwrap_or_default()
                        .to_owned(),
                    full: t.attr("Type").unwrap_or_default().into_owned(),
                    target: if external {
                        target.into_owned()
                    } else {
                        resolve(dir, &target)
                    },
                    external,
                });
            }
            Event::Eof => return Ok(out),
            _ => {}
        }
    }
}

/// 相対パスを部品の名前にする。
fn resolve(dir: &str, target: &str) -> String {
    let target = target.replace('\\', "/");
    if let Some(t) = target.strip_prefix('/') {
        return t.to_owned();
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for p in target.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

/// 共有文字列の表（まとめて 1 つの領域に置く）。
#[derive(Default)]
pub(super) struct Strings {
    text: String,
    ends: Vec<usize>,
    /// 文字ごとの書式
    rich: HashMap<usize, Arc<Rich>>,
    rubies: HashMap<usize, Arc<Ruby>>,
    /// 持っているふりがなと文字ごとの書式の大きさ（バイト）
    ruby_bytes: usize,
}

impl Strings {
    pub(super) fn get(&self, i: usize) -> Option<&str> {
        let end = *self.ends.get(i)?;
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        Some(&self.text[start..end])
    }

    pub(super) fn rich(&self, i: usize) -> Option<&Arc<Rich>> {
        self.rich.get(&i)
    }

    pub(super) fn ruby(&self, i: usize) -> Option<&Arc<Ruby>> {
        self.rubies.get(&i)
    }

    fn push(
        &mut self,
        s: &str,
        runs: Runs,
        ruby: Option<RubyXml>,
        fonts: &[Style],
    ) -> io::Result<()> {
        let s = &*decode_x(s);
        self.text.push_str(s);
        if self.ruby_bytes < MAX_RUBY
            && let Some(r) = ruby.and_then(|r| r.finish(s, fonts))
        {
            self.ruby_bytes += s.len() + r.runs.iter().map(|r| 32 + r.2.len()).sum::<usize>();
            self.rubies.insert(self.ends.len(), Arc::new(r));
        }
        if self.ruby_bytes < MAX_RUBY
            && let Some(r) = Rich::new(s, runs)
        {
            self.ruby_bytes += s.len() + r.runs.len() * std::mem::size_of::<Style>();
            self.rich.insert(self.ends.len(), Arc::new(r));
        }
        self.ends.push(self.text.len());
        if self.text.len() as u64 > MAX_STRINGS || self.ends.len() > MAX_STRING_COUNT {
            return Err(invalid("文字列が多すぎるため開けません"));
        }
        Ok(())
    }
}

/// 読んだままのふりがな。
#[derive(Default)]
pub(super) struct RubyXml {
    runs: Vec<(u32, u32, String)>,
    kind: Kind,
    align: Align,
    font: Option<usize>,
}

impl RubyXml {
    pub(super) fn finish(mut self, text: &str, fonts: &[Style]) -> Option<Ruby> {
        for r in &mut self.runs {
            r.2 = decode_x(&r.2).into_owned();
        }
        let mut r = Ruby::new(text, self.runs, self.kind)?;
        r.look.align = self.align;
        r.look.face = self.font.and_then(|i| fonts.get(i)).map(|s| Face {
            name: s.more.font.clone().unwrap_or_default(),
            size: (s.more.size.unwrap_or(6.0).clamp(1.0, 409.0) * 100.0).round() as u32,
            bold: s.bold == Some(true),
            italic: s.italic == Some(true),
            color: s.color.filter(|c| *c != crate::style::NO_COLOR),
        });
        Some(r)
    }
}

/// 文字の書式の区切り（始まる位置（UTF-16 の数）と書式）。
pub(super) type Runs = Vec<(u32, Option<Style>)>;

/// `<si>`・`<is>` の中の文字と、文字ごとの書式、ふりがな。
pub(super) fn rich_text<R: io::Read>(
    x: &mut Xml<R>,
    out: &mut String,
    colors: &Colors,
) -> io::Result<(Runs, Option<RubyXml>)> {
    let mut reads = RubyXml::default();
    let mut size = 0;
    out.clear();
    let mut runs = Runs::new();
    // 書式（`<rPr>`）の中にいる深さ
    let mut props = 0usize;
    // 文字の長さ（UTF-16）と、そこまでのバイト数
    let (mut units, mut seen) = (0u32, 0usize);
    let mut open = 1usize;
    let mut take = false;
    let mut ruby = 0usize;
    while open > 0 {
        match x.next()? {
            Event::Start(t) => {
                open += 1;
                match t.name {
                    "rPh" => {
                        ruby = open;
                        if reads.runs.len() <= MAX_READING {
                            reads.runs.push((
                                t.num("sb").unwrap_or(u32::MAX),
                                t.num("eb").unwrap_or(0),
                                String::new(),
                            ));
                        }
                    }
                    "phoneticPr" => {
                        reads.kind = match t.raw("type") {
                            Some("halfwidthKatakana") => Kind::Half,
                            Some("Hiragana") => Kind::Hiragana,
                            Some("noConversion") => Kind::Plain,
                            _ => Kind::Katakana,
                        };
                        reads.align = match t.raw("alignment") {
                            Some("noControl") => Align::Free,
                            Some("center") => Align::Center,
                            Some("distributed") => Align::Spread,
                            _ => Align::Left,
                        };
                        reads.font = t.num("fontId");
                    }
                    "r" if ruby == 0 && runs.len() < MAX_RUNS => {
                        units += decode_x(&out[seen..]).encode_utf16().count() as u32;
                        seen = out.len();
                        // 書式のない区切りは、先頭ならセルの書式、途中なら標準の書式になる
                        runs.push((units, (units > 0).then(Style::default)));
                    }
                    "rPr" => {
                        props = open;
                        if let Some(r) = runs.last_mut().filter(|r| r.0 == units) {
                            r.1 = Some(Style::default());
                        }
                    }
                    "t" => take = true,
                    _ if props > 0 => {
                        if let Some((_, Some(s))) = runs.last_mut() {
                            super::styles::font_item(s, &t, colors);
                        }
                    }
                    _ => {}
                }
            }
            Event::End(_) => {
                if ruby == open {
                    ruby = 0;
                }
                if props == open {
                    props = 0;
                }
                take = false;
                open -= 1;
            }
            Event::Text(_) | Event::Raw(_) if !take => {}
            Event::Text(t) if ruby == 0 => out.push_str(&unescape(t)),
            Event::Raw(t) if ruby == 0 => out.push_str(t),
            // ふりがなは Excel の文字列の上限まで
            Event::Text(t) => {
                size += t.len();
                if let Some(r) = reads.runs.last_mut().filter(|_| size <= MAX_READING) {
                    r.2.push_str(&unescape(t));
                }
            }
            Event::Raw(t) => {
                size += t.len();
                if let Some(r) = reads.runs.last_mut().filter(|_| size <= MAX_READING) {
                    r.2.push_str(t);
                }
            }
            Event::Eof => break,
        }
    }
    let found = !reads.runs.is_empty() && reads.runs.len() <= MAX_READING;
    Ok((runs, found.then_some(reads)))
}

/// 進み（圧縮した大きさで数える）。
pub(super) struct Meter<'a> {
    pub(super) progress: Progress<'a>,
    pub(super) done: u64,
    pub(super) total: u64,
}

impl Meter<'_> {
    pub(super) fn at(&mut self, n: u64) -> io::Result<()> {
        if (self.progress)((self.done + n).min(self.total), self.total) {
            Ok(())
        } else {
            Err(cancelled())
        }
    }
}

fn strings(zip: &Zip, part: &str, xfs: &styles::Xfs, m: &mut Meter<'_>) -> io::Result<Strings> {
    let mut out = Strings::default();
    let Some(r) = zip.stream(part)? else {
        return Ok(out);
    };
    let mut x = Xml::new(r);
    let mut buf = String::new();
    loop {
        match x.next()? {
            Event::Start(t) if t.name == "si" => {
                let (runs, ruby) = rich_text(&mut x, &mut buf, &xfs.colors)?;
                out.push(&buf, runs, ruby, &xfs.fonts)?;
                if out.ends.len() % 4096 == 0 {
                    m.at(x.inner().consumed())?;
                }
            }
            Event::Eof => {
                m.done += zip.packed(part);
                return Ok(out);
            }
            _ => {}
        }
    }
}

struct SheetEntry {
    name: String,
    rel: String,
    state: State,
    /// ファイルの中のシートの番号
    id: u32,
    /// グラフだけのシート
    chart: bool,
}

struct NameEntry {
    name: String,
    sheet: Option<usize>,
    text: String,
    hidden: bool,
}

/// 開けるように直した入れ物。
fn container(
    path: &Path,
    password: Option<&str>,
    lost: &mut Lost,
) -> io::Result<(Zip, Option<xls::Losses>)> {
    let mut file = File::open(path)?;
    let mut head = Vec::new();
    file.by_ref().take(8).read_to_end(&mut head)?;
    file.rewind()?;
    if head != cfb::MAGIC {
        return Ok((Zip::open(file)?, None));
    }
    let len = file.metadata()?.len();
    crypt::check_size(len)?;
    let mut all = Vec::with_capacity(len as usize);
    file.read_to_end(&mut all)?;
    let broken = || invalid("ファイルが壊れています（複合ファイルの形式が正しくありません）");
    let f = cfb::File::read(&all).ok_or_else(broken)?;
    drop(all);
    if crypt::is_locked(&f) {
        let b = crypt::unlock(&f, password)?;
        lost.add("開くときのパスワード");
        let len = b.len() as u64;
        return Ok((Zip::of(Box::new(io::Cursor::new(b)), len)?, None));
    }
    let (zip, losses) = xls::convert(&f)?;
    Ok((zip, Some(losses)))
}

/// パスワードが要る・違うために開けなかったか（違うときは `Some(true)`）。
pub fn wants_password(e: &io::Error) -> Option<bool> {
    Some(e.get_ref()?.downcast_ref::<crypt::Locked>()?.0)
}

/// `.xlsx`・`.xlsm` を開く。`progress(済んだ量, 全体)` が `false` を返したら中止する。
pub fn open(ctx: &Context, path: &Path, progress: Progress<'_>) -> io::Result<Loaded> {
    open_with(ctx, path, None, progress)
}

/// パスワードを渡して開く。
pub fn open_with(
    ctx: &Context,
    path: &Path,
    password: Option<&str>,
    progress: Progress<'_>,
) -> io::Result<Loaded> {
    let mut lost = Lost::default();
    let (mut zip, old) = container(path, password, &mut lost)?;
    let main = rels(&zip, "")?
        .into_iter()
        .find(|r| r.kind == "officeDocument")
        .map_or_else(|| "xl/workbook.xml".to_owned(), |r| r.target);
    let losses = if main.to_lowercase().ends_with(".bin") {
        Some(xlsb::convert(&mut zip, &main)?)
    } else {
        None
    };
    let Some(b) = zip.read(&main, MAX_PART)? else {
        return Err(invalid(
            "Excel のブックではありません（ブックの情報が見つかりません）",
        ));
    };
    let links = rels(&zip, &main)?;
    let part = |kind: &str| {
        links
            .iter()
            .find(|r| r.kind == kind && !r.external)
            .map(|r| r.target.clone())
    };
    let BookInfo {
        sheets,
        names,
        links: externals,
        date1904,
        full: full_calc,
        protect,
        caches,
        exts,
        ns,
        model,
        iterate,
    } = workbook(&b)?;
    let mut font = None;
    let (look, theme_xml) = match part("theme").map(|p| zip.read(&p, MAX_PART)).transpose()? {
        Some(Some(b)) => (Look::read(&b)?, styles::keep_theme(&b)),
        _ => (Look::default(), None),
    };
    let style_part = part("styles").map(|p| zip.read(&p, MAX_PART)).transpose()?;
    if let Some(Some(b)) = &style_part {
        font = styles::normal_font(b)?;
    }
    let font = Arc::new(BaseFont {
        theme: theme_xml.unwrap_or_default().into(),
        ..font.unwrap_or_default()
    });
    let xfs = match &style_part {
        Some(Some(b)) => styles::read(b, &look.theme, &font)?,
        _ => Xfs::default(),
    };
    // シートの部品
    let mut parts = Vec::new();
    for s in sheets {
        let rel = links.iter().find(|r| r.id == s.rel);
        match rel {
            Some(r) if r.kind == "worksheet" && zip.has(&r.target) => {
                parts.push((s, Some(r.target.clone())));
            }
            Some(r) if r.kind == "worksheet" => {
                return Err(invalid(format!(
                    "ファイルが壊れています（シート「{}」の中身がありません）",
                    s.name
                )));
            }
            Some(r) if r.kind == "chartsheet" && zip.has(&r.target) => {
                let mut s = s;
                s.chart = true;
                parts.push((s, Some(r.target.clone())));
            }
            Some(_) => {
                lost.add("マクロ・ダイアログのシート");
                parts.push((s, None));
            }
            None => {
                return Err(invalid(format!(
                    "ファイルが壊れています（シート「{}」への関連がありません）",
                    s.name
                )));
            }
        }
    }
    let mut outside = false;
    for r in &links {
        if r.kind == "connections" {
            outside = true;
        }
    }
    let macros = links.iter().any(|r| r.kind == "vbaProject");
    if macros {
        lost.add("マクロ");
    }
    let strings_part = part("sharedStrings");
    let total = parts
        .iter()
        .filter_map(|(_, p)| p.as_deref())
        .chain(strings_part.as_deref())
        .map(|p| zip.packed(p))
        .sum::<u64>()
        .max(1);
    let mut meter = Meter {
        progress,
        done: 0,
        total,
    };
    meter.at(0)?;
    let strings = match &strings_part {
        Some(p) => strings(&zip, p, &xfs, &mut meter)?,
        None => Strings::default(),
    };
    // ほかのブックの値（式の中の番号は、ブックに書かれた順）
    let mut books = Vec::new();
    let mut left = parts::LINK_CELLS;
    for id in externals {
        let rel = links
            .iter()
            .find(|r| r.id == id && r.kind == "externalLink" && !r.external);
        books.push(match rel {
            Some(r) => parts::link(&zip, &r.target, &books, &mut left, &mut lost)?,
            None => Link::default(),
        });
    }
    // 名前の番号は、読めないシートも数えた番号
    let mut map = Vec::new();
    let mut book = Workbook {
        sheets: Vec::new(),
        date_system: if date1904 {
            DateSystem::D1904
        } else {
            DateSystem::D1900
        },
        names: Arc::default(),
        links: Arc::new(books),
        table_looks: Arc::new(xfs.tables.clone()),
        caches: Arc::default(),
        exts: Arc::default(),
        outside: None,
        iterate,
        theme_colors: Arc::default(),
        protect: protect.map(Arc::new),
        file: None,
    };
    let mut kept_parts = Vec::new();
    for (s, p) in parts {
        map.push(p.is_some().then_some(book.sheets.len()));
        if let Some(p) = p {
            let mut sheet = Sheet::new(&s.name);
            let x = Arc::make_mut(&mut sheet.extra);
            (x.state, x.id, x.chart_sheet) = (s.state, s.id, s.chart);
            book.sheets.push(sheet);
            kept_parts.push(p);
        }
    }
    if book.sheets.is_empty() {
        return Err(invalid("開けるシートがありません"));
    }
    add_names(&mut book, names, &map, &mut lost);
    let mut sheet_rels = Vec::new();
    // 絞り込みの条件のあるテーブル（シート・範囲の行）
    let mut filtered: Vec<Vec<(u64, u64)>> = vec![Vec::new(); kept_parts.len()];
    for (i, p) in kept_parts.iter().enumerate() {
        let rels = rels(&zip, p)?;
        for r in rels.iter().filter(|r| r.kind == "table" && !r.external) {
            let def = match zip.read(&r.target, MAX_PART)? {
                Some(b) => parts::table(&b, &xfs)?,
                None => None,
            };
            match def {
                Some((mut d, on)) if find_table(&book, &d.table.name).is_none() => {
                    for f in d.info.iter_mut().filter_map(|c| c.formula.as_mut()) {
                        *f = Formula::from_expr(localize((*f.expr).clone(), &book.links));
                    }
                    if on {
                        filtered[i].push((d.table.r0, d.table.r1));
                    }
                    let own = self::rels(&zip, &r.target)?;
                    if let Some(q) = own.iter().find(|r| r.kind == "queryTable" && !r.external) {
                        d.query = zip
                            .read(&q.target, MAX_PART)?
                            .and_then(|b| qtable::read(&b));
                    }
                    Arc::make_mut(&mut book.sheets[i].tables).push(d);
                }
                _ => lost.add("テーブルの一部（値と書式は残ります）"),
            }
        }
        sheet_rels.push(rels);
    }
    let mut used = vec![false; xfs.list.len()];
    let mut kept = 0;
    let mut stale = full_calc;
    let mut drawings = Vec::new();
    let mut media = PartCache::default();
    let mut people = notes::Persons::new();
    for r in links.iter().filter(|r| r.kind == "person" && !r.external) {
        if let Some(b) = zip.read(&r.target, MAX_PART)? {
            people.extend(notes::persons(&b)?);
        }
    }
    for (i, p) in kept_parts.iter().enumerate() {
        let r = zip
            .stream(p)?
            .ok_or_else(|| invalid("シートがありません"))?;
        let mut out = sheet::read(
            sheet::Input {
                ctx,
                book: &book,
                index: i,
                strings: &strings,
                xfs: &xfs,
                used: &mut used,
                lost: &mut lost,
                font: &font,
                filtered: std::mem::take(&mut filtered[i]),
            },
            r,
            &mut meter,
        )?;
        meter.done += zip.packed(p);
        meter.at(0)?;
        kept += out.kept;
        stale |= out.stale;
        let rels = std::mem::take(&mut sheet_rels[i]);
        let drawing = rels
            .iter()
            .find(|r| r.kind == "drawing" && out.drawing.as_deref() == Some(r.id.as_str()));
        if let Some(r) = drawing {
            drawings.push((i, r.target.clone()));
        }
        let old = &book.sheets[i].extra;
        let new = Arc::make_mut(&mut out.sheet.extra);
        (new.state, new.id, new.chart_sheet) = (old.state, old.id, old.chart_sheet);
        (new.print.area, new.print.title_rows, new.print.title_cols) = (
            old.print.area.clone(),
            old.print.title_rows,
            old.print.title_cols,
        );
        for r in rels
            .iter()
            .filter(|r| r.kind == "queryTable" && !r.external)
        {
            let q = zip.read(&r.target, MAX_PART)?;
            new.queries.extend(q.and_then(|b| qtable::read(&b)));
        }
        let mut input = SheetParts {
            zip: &zip,
            cache: &mut media,
            rels: &rels,
            colors: &xfs.colors,
            people: &people,
            lost: &mut lost,
        };
        input.read(new, out.linked)?;
        out.sheet.names = book.sheets[i].names.clone();
        out.sheet.tables = book.sheets[i].tables.clone();
        book.sheets[i] = out.sheet;
    }
    let mut list = Vec::new();
    for (id, rel) in caches {
        let Some(r) = links.iter().find(|r| r.id == rel && !r.external) else {
            continue;
        };
        let Some(b) = zip.read(&r.target, MAX_PART)? else {
            continue;
        };
        let own = self::rels(&zip, &r.target)?;
        match media.frag(&zip, &Elem::parse(&b)?, &[], &own)? {
            Some(mut def) => {
                def.xml = crate::pivot::free_styles(&def.xml, &xfs).into();
                list.push(crate::pivot::Cache { id, def });
            }
            None => lost.add("ピボットテーブルのデータ"),
        }
    }
    book.caches = Arc::new(list);
    for s in &mut book.sheets {
        if !s.extra.pivots.is_empty() {
            for p in &mut Arc::make_mut(&mut s.extra).pivots {
                p.xml = crate::pivot::free_styles(&p.xml, &xfs).into();
            }
        }
    }
    if outside {
        // 接続の設定と、その使う部品（データ モデル・クエリー）
        let mut f = crate::extra::Frag {
            xml: "".into(),
            links: Vec::new(),
        };
        let mut all = true;
        for r in &links {
            if !matches!(&*r.kind, "connections" | "powerPivotData" | "customXml") {
                continue;
            }
            match media.target(&zip, r, 0)? {
                Some(to) => f.links.push(crate::shape::Link {
                    kind: r.full.clone(),
                    to,
                }),
                None => all = false,
            }
        }
        if let Some(e) = &model
            && let Some(x) = media.frag(&zip, e, &ns, &links)?
        {
            f.xml = x.xml;
        }
        if all {
            book.outside = Some(Arc::new(f));
        } else {
            lost.add("外部データの接続");
        }
    }
    book.theme_colors = Arc::new(xfs.colors.themed());
    let mut list = Vec::new();
    for e in exts {
        match media.frag(&zip, &e, &ns, &links)? {
            Some(f) => list.push(f),
            None => lost.add("スライサー"),
        }
    }
    book.exts = Arc::new(list);
    let caches = book.slicer_caches();
    if !caches.is_empty() {
        Arc::make_mut(&mut book.names).retain(|n| !caches.iter().any(|c| **c == *n.name));
    }
    for (i, target) in drawings {
        let mut input = objects::Input {
            zip: &zip,
            book: &book,
            look: &look,
            media: &mut media,
            lost: &mut lost,
        };
        let (charts, shapes) = objects::read(&mut input, &target, i)?;
        book.sheets[i].charts = Arc::new(charts);
        book.sheets[i].shapes = Arc::new(shapes);
    }
    for s in &mut book.sheets {
        // 図の側に枠のないコントロール（前の版で作ったもの）
        let own: Vec<u32> = s
            .shapes
            .iter()
            .filter_map(|o| super::write::control_id(&o.xml))
            .collect();
        let x = &s.extra;
        let ids = x.controls.iter().map(|c| c.id);
        let ids = ids.chain(x.vml.iter().map(|v| v.0));
        let loose: Vec<u32> = ids.filter(|i| !own.contains(i)).collect();
        if !loose.is_empty() {
            Arc::make_mut(&mut s.extra).loose = loose;
        }
    }
    xfs.lost(&used, &mut lost);
    let old = old.iter().flat_map(|l| l.list());
    for l in losses.iter().flat_map(|l| l.list()).chain(old) {
        lost.add(l);
    }
    crate::tables::sync(&mut book, ctx)?;
    if stale {
        for s in &mut book.sheets {
            s.formulas.touch_all();
        }
    }
    let volatile = book.sheets.iter().any(|s| {
        s.formulas
            .cells
            .values()
            .chain(s.formulas.shared.iter().map(|x| &x.formula))
            .any(|f| f.kept.is_none() && yy_formula::is_volatile(&f.expr))
    });
    if stale || volatile {
        crate::formula::recalc(&mut book, ctx);
    }
    Ok(Loaded {
        book,
        lost: lost.texts(),
        kept,
        macros,
    })
}

/// `workbook.xml` の中身。
#[derive(Default)]
struct BookInfo {
    sheets: Vec<SheetEntry>,
    names: Vec<NameEntry>,
    links: Vec<String>,
    date1904: bool,
    /// 開くときに計算し直す
    full: bool,
    iterate: Option<Iterate>,
    protect: Option<BookProtect>,
    /// ピボットテーブルのもとのデータ（番号・関連の番号）
    caches: Vec<(u32, String)>,
    /// スライサーなどの拡張と、囲む要素の名前空間の宣言
    exts: Vec<Elem>,
    ns: Vec<(String, String)>,
    /// データ モデルの拡張
    model: Option<Elem>,
}

/// シートの部品のほかの部品（メモ・コントロール・ピボットテーブルなど）を読む。
struct SheetParts<'a> {
    zip: &'a Zip,
    cache: &'a mut PartCache,
    rels: &'a [Rel],
    colors: &'a Colors,
    people: &'a notes::Persons,
    lost: &'a mut Lost,
}

impl SheetParts<'_> {
    /// 種類の合う部品の中身。
    fn parts(&self, kind: &str) -> io::Result<Vec<Vec<u8>>> {
        let hits = self.rels.iter().filter(|r| r.kind == kind && !r.external);
        let mut out = Vec::new();
        for r in hits {
            out.extend(self.zip.read(&r.target, MAX_PART)?);
        }
        Ok(out)
    }

    fn by_id(&self, id: Option<&String>) -> Option<&Rel> {
        self.rels.iter().find(|r| Some(&r.id) == id)
    }

    fn read(&mut self, x: &mut crate::extra::Extra, l: sheet::Linked) -> io::Result<()> {
        for (k, id) in &l.links {
            if let (Some(h), Some(r)) = (x.links.get_mut(*k), self.by_id(Some(id))) {
                if r.external {
                    h.target.clone_from(&r.target);
                } else if let Some(i) = r.target.find('#') {
                    r.target[i + 1..].clone_into(&mut h.location);
                }
            }
        }
        for b in self.parts("comments")? {
            notes::read(&b, self.colors, &mut x.notes)?;
        }
        for b in self.parts("threadedComment")? {
            notes::threads(&b, self.people, &mut x.notes)?;
        }
        for b in self.parts("pivotTable")? {
            match crate::pivot::Pivot::read(&b) {
                Some(p) => x.pivots.push(p),
                None => self.lost.add("ピボットテーブル"),
            }
        }
        if let Some(r) = self.by_id(l.legacy.as_ref())
            && let Some(b) = self.zip.read(&r.target, MAX_PART)?
        {
            let vml = String::from_utf8_lossy(&b);
            notes::places(&vml, &mut x.notes);
            let own = rels(self.zip, &r.target)?;
            for s in notes::vml_shapes(&vml) {
                if s.contains("ObjectType=\"Note\"") {
                    continue;
                }
                let Some(id) = kept::spid(s) else { continue };
                if let Some(f) = kept::vml_frag(self.cache, self.zip, s, &own)? {
                    x.vml.push((id, f));
                }
            }
        }
        for (ole, e) in &l.controls {
            let id = e.str("shapeId").parse().ok();
            let f = self.cache.frag(self.zip, e, &l.ns, self.rels)?;
            match (id, f) {
                (Some(id), Some(frag)) => x.controls.push(Control {
                    id,
                    ole: *ole,
                    frag,
                }),
                _ => self.lost.add("埋め込みのオブジェクト・コントロール"),
            }
        }
        for e in &l.exts {
            match self.cache.frag(self.zip, e, &l.ns, self.rels)? {
                Some(f) => x.exts.push(f),
                None => self.lost.add("スライサー"),
            }
        }
        for (id, to) in [
            (&l.picture, &mut x.background),
            (&l.legacy_head, &mut x.head_images),
        ] {
            let Some(r) = self.by_id(id.as_ref()) else {
                continue;
            };
            let r = r.clone();
            *to = self
                .cache
                .target(self.zip, &r, 0)?
                .map(|to| crate::shape::Link { kind: r.full, to });
        }
        Ok(())
    }
}

/// 式の中のほかのブックの番号（`[1]Sheet1!A1`）を名前（`[Book2.xlsx]Sheet1!A1`）にする。`[0]` はこの
/// ブック。
pub(super) fn localize(e: Expr, links: &[Link]) -> Expr {
    crate::links::rename_books(&e, &|_| false, &|n| match n.parse::<usize>().ok()? {
        0 => Some(None),
        i => links
            .get(i - 1)
            .filter(|l| !l.name.is_empty())
            .map(|l| Some(l.name.clone())),
    })
}

/// `workbook.xml` を読む。
fn workbook(b: &[u8]) -> io::Result<BookInfo> {
    let mut info = BookInfo::default();
    let BookInfo {
        sheets,
        names,
        links,
        date1904,
        full,
        iterate,
        protect,
        caches,
        exts,
        ns,
        model,
    } = &mut info;
    let mut x = Xml::new(b);
    let mut top = false;
    loop {
        match x.next()? {
            Event::Start(t) => match t.name {
                "workbook" => {
                    top = true;
                    let all = t.attrs().filter_map(|(n, v)| {
                        let p = n.strip_prefix("xmlns:")?;
                        Some((p.to_owned(), unescape(v).into_owned()))
                    });
                    ns.extend(all.take(100));
                }
                "workbookPr" => *date1904 = t.flag("date1904").unwrap_or(false),
                "calcPr" => {
                    *full = t.flag("fullCalcOnLoad").unwrap_or(false);
                    let d = Iterate::default();
                    let i = Iterate {
                        on: t.flag("iterate") == Some(true),
                        count: (t.num("iterateCount"))
                            .map_or(d.count, |n: u32| n.clamp(1, Iterate::MAX_COUNT)),
                        change: (t.num("iterateDelta"))
                            .filter(|x: &f64| x.is_finite() && *x >= 0.0)
                            .unwrap_or(d.change),
                    };
                    *iterate = (i != d).then_some(i);
                }
                "workbookProtection" => *protect = Some(extra::book_protect(&Elem::of(&t))),
                "pivotCache" if caches.len() < MAX_SHEETS => {
                    if let (Some(id), Some(r)) = (t.num("cacheId"), t.rel("id")) {
                        caches.push((id, r.into_owned()));
                    }
                }
                "ext" if t.raw("uri") == Some("{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}") => {
                    let head = Elem::of(&t);
                    *model = Some(x.tree(head)?);
                }
                "ext" if t.raw("uri").is_some_and(slicer_ext) => {
                    let head = Elem::of(&t);
                    exts.push(x.tree(head)?);
                }
                "sheet" => {
                    let name = t.attr("name").unwrap_or_default().into_owned();
                    if name.is_empty() || sheets.len() >= MAX_SHEETS {
                        return Err(invalid("ファイルが壊れています（シートの一覧）"));
                    }
                    sheets.push(SheetEntry {
                        name,
                        rel: t.rel("id").unwrap_or_default().into_owned(),
                        state: match t.raw("state") {
                            Some("hidden") => State::Hidden,
                            Some("veryHidden") => State::VeryHidden,
                            _ => State::Shown,
                        },
                        id: t.num("sheetId").unwrap_or(0),
                        chart: false,
                    });
                }
                "externalReference" if links.len() < parts::MAX_LINKS => {
                    links.push(t.rel("id").unwrap_or_default().into_owned());
                }
                "definedName" => {
                    let mut n = NameEntry {
                        name: t.attr("name").unwrap_or_default().into_owned(),
                        sheet: t.num("localSheetId"),
                        text: String::new(),
                        hidden: t.flag("hidden").unwrap_or(false),
                    };
                    let skip =
                        t.flag("function") == Some(true) || t.flag("vbProcedure") == Some(true);
                    n.text = x.text()?;
                    if names.len() < MAX_NAMES && !skip {
                        names.push(n);
                    }
                }
                "AlternateContent" | "ext" => x.skip()?,
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    if !top {
        return Err(invalid("Excel のブックではありません"));
    }
    Ok(info)
}

/// スライサー・タイムラインのもとの一覧の拡張か。
fn slicer_ext(uri: &str) -> bool {
    [
        "{BBE1A952-AA13-448e-AADC-164F8A28A991}",
        "{46BE6895-7355-4a93-B00E-2C351335B9C9}",
        "{D0CA8CA8-9F24-4464-BF8E-62219DCF47F9}",
        "{876F7934-8845-4945-9796-88D515C7AA90}",
    ]
    .iter()
    .any(|u| u.eq_ignore_ascii_case(uri))
}

fn add_names(book: &mut Workbook, names: Vec<NameEntry>, map: &[Option<usize>], lost: &mut Lost) {
    let mut global = Vec::new();
    let mut local: Vec<Vec<Name>> = vec![Vec::new(); book.sheets.len()];
    for n in names {
        // 印刷範囲・フィルターなど、Excel が決めた名前
        if let Some(k) = n.name.strip_prefix("_xlnm.") {
            match k {
                "Print_Area" | "Print_Titles" => {
                    let i = n.sheet.and_then(|i| map.get(i).copied().flatten());
                    let ok = i.is_some_and(|i| {
                        let x = Arc::make_mut(&mut book.sheets[i].extra);
                        extra::print_name(&mut x.print, k, &n.text)
                    });
                    if !ok {
                        lost.add("印刷の範囲の一部");
                    }
                }
                "_FilterDatabase" => {}
                _ => lost.add("定義された名前の一部"),
            }
            continue;
        }
        let v = Name {
            name: n.name.as_str().into(),
            formula: Formula::from_expr(localize(yy_formula::parse_file(&n.text), &book.links)),
            hidden: n.hidden,
        };
        match n.sheet {
            None => global.push(v),
            Some(i) => match map.get(i).copied().flatten() {
                Some(i) => local[i].push(v),
                None => lost.add("定義された名前の一部"),
            },
        }
    }
    book.names = Arc::new(global);
    for (s, l) in book.sheets.iter_mut().zip(local) {
        s.names = Arc::new(l);
    }
}

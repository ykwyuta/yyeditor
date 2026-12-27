//! `.yys` の 14 個目の追加の記録: シートの設定（[`crate::extra`]）と、中身を変えずに残す部品。

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::Workbook;
use crate::chart::{Chart, ChartKind, ExSet, Labels, Looks, Plus, Trend};
use crate::extra::{Control, Extra, Frag, Note, NoteBox, Post};
use crate::formula::Formula;
use crate::pivot::{Cache, Pivot};
use crate::rich::RichDir;
use crate::shape::{Blob, Link, Look, Media, Object, Target};
use crate::style::Rect;
use crate::xlsx::extra as xml;
use crate::yys::{ChartDir, ChartMore, RefDir, dir_ref, ref_dir};

#[derive(Serialize, Deserialize, Default)]
pub(crate) struct Ext14 {
    /// 画像（拡張子と中身）
    media: Vec<(String, Vec<u8>)>,
    blobs: Vec<BlobDir>,
    /// ほかの部品を使う図形（シートの番号・図形）
    shapes: Vec<(u32, ObjectDir)>,
    /// 前の版の記録に置けないグラフ
    charts: Vec<(u32, ChartFull)>,
    sheets: Vec<(u32, ExtraDir)>,
    /// テーブルの絞り込みの条件（シート・テーブルの番号）
    tables: Vec<(u32, u32, TableMore)>,
    protect: String,
    caches: Vec<(u32, FragDir)>,
    exts: Vec<FragDir>,
    outside: Option<FragDir>,
}

#[derive(Serialize, Deserialize)]
struct BlobDir {
    name: String,
    ext: String,
    ctype: String,
    bytes: Vec<u8>,
    links: Vec<(String, LinkDir)>,
}

type LinkDir = (String, To);

#[derive(Serialize, Deserialize)]
enum To {
    Media(u32),
    Url(String, bool),
    /// 先に書いた部品の番号
    Part(u32),
}

type FragDir = (String, Vec<LinkDir>);

#[derive(Serialize, Deserialize)]
struct ObjectDir {
    name: String,
    from: crate::chart::Corner,
    to: crate::chart::Corner,
    place: crate::geom::Placement,
    z: u32,
    client: String,
    text_links: Vec<String>,
    frag: FragDir,
    charts: Vec<ChartFull>,
}

/// グラフの全体。
#[derive(Serialize, Deserialize)]
struct ChartFull {
    base: ChartDir,
    more: ChartMore,
    /// 系列ごとの、大きさ・ラベル・近似曲線
    series: Vec<(Option<RefDir>, Option<Labels>, Vec<Trend>)>,
    looks: Looks,
    ex: ExSet,
    plus: Plus,
    ex_other: bool,
    links: Vec<LinkDir>,
}

#[derive(Serialize, Deserialize, Default)]
struct ExtraDir {
    text: String,
    id: u32,
    loose: Vec<u32>,
    notes: Vec<NoteDir>,
    pivots: Vec<(Rect, String)>,
    controls: Vec<(u32, bool, FragDir)>,
    vml: Vec<(u32, FragDir)>,
    exts: Vec<FragDir>,
    background: Option<LinkDir>,
    head_images: Option<LinkDir>,
}

#[derive(Serialize, Deserialize)]
struct NoteDir {
    at: (u64, u32),
    author: String,
    text: String,
    rich: Option<RichDir>,
    shown: bool,
    place: Option<NoteBox>,
    posts: Vec<Post>,
    done: bool,
}

#[derive(Serialize, Deserialize)]
struct TableMore {
    id: u32,
    columns: Vec<u32>,
    /// `<autoFilter>`
    filter: String,
}

/// 部品をまとめて置く。
#[derive(Default)]
struct Put {
    out: Ext14,
    media: HashMap<*const Media, u32>,
    blobs: HashMap<*const Blob, u32>,
}

impl Put {
    fn link(&mut self, l: &Link) -> LinkDir {
        let to = match &l.to {
            Target::Url { target, external } => To::Url(target.clone(), *external),
            Target::Media(m) => {
                let list = &mut self.out.media;
                To::Media(*self.media.entry(Arc::as_ptr(m)).or_insert_with(|| {
                    list.push((m.ext.clone(), m.bytes.clone()));
                    list.len() as u32 - 1
                }))
            }
            Target::Part(b) => To::Part(self.blob(b)),
        };
        (l.kind.clone(), to)
    }

    fn blob(&mut self, b: &Arc<Blob>) -> u32 {
        if let Some(k) = self.blobs.get(&Arc::as_ptr(b)) {
            return *k;
        }
        let links = b.links.iter().map(|(id, l)| (id.clone(), self.link(l)));
        let links = links.collect();
        self.out.blobs.push(BlobDir {
            name: b.name.clone(),
            ext: b.ext.clone(),
            ctype: b.ctype.clone(),
            bytes: b.bytes.clone(),
            links,
        });
        let k = self.out.blobs.len() as u32 - 1;
        self.blobs.insert(Arc::as_ptr(b), k);
        k
    }

    fn chart(&mut self, c: &Chart) -> ChartFull {
        ChartFull {
            base: ChartDir::of(c),
            more: ChartMore::of(c),
            series: c
                .series
                .iter()
                .map(|s| (s.sizes.as_ref().map(ref_dir), s.labels, s.trends.clone()))
                .collect(),
            looks: c.looks,
            ex: c.ex.clone(),
            plus: c.plus.clone(),
            ex_other: c.ex_other,
            links: c.links.iter().map(|l| self.link(l)).collect(),
        }
    }

    fn frag(&mut self, f: &Frag) -> FragDir {
        let links = f.links.iter().map(|l| self.link(l)).collect();
        (f.xml.to_string(), links)
    }
}

/// ほかの部品を使う図形か（12 個目の記録に置けない）。
pub(crate) fn uses_parts(o: &Object) -> bool {
    !o.charts.is_empty() || o.links.iter().any(|l| matches!(l.to, Target::Part(_)))
}

/// 新しい記録にしか置けないグラフか。
pub(crate) fn new_chart(c: &Chart) -> bool {
    c.ex_other
        || !c.links.is_empty()
        || c.raw
            .as_ref()
            .is_some_and(|r| r.xml.contains(crate::shape::REL))
        || newer(c.kind)
        || c.series.iter().any(|s| {
            s.kind.is_some_and(newer)
                || s.sizes.is_some()
                || s.labels.is_some()
                || !s.trends.is_empty()
        })
        || c.looks != Looks::default()
}

/// 前の版にない種類か。
fn newer(k: ChartKind) -> bool {
    k.is_ex()
        || matches!(
            k,
            ChartKind::Radar
                | ChartKind::Bubble
                | ChartKind::Stock
                | ChartKind::Surface
                | ChartKind::OfPie
        )
}

pub(crate) fn ext14(book: &Workbook) -> Ext14 {
    let mut p = Put::default();
    for (i, s) in book.sheets.iter().enumerate() {
        let i = i as u32;
        for o in s.shapes.iter().filter(|o| uses_parts(o)) {
            let links = o.links.iter().map(|l| p.link(l)).collect();
            let dir = ObjectDir {
                name: o.name.to_string(),
                from: o.from,
                to: o.to,
                place: o.place,
                z: o.z,
                client: o.client.clone(),
                text_links: o.text_links.iter().map(|f| f.text.to_string()).collect(),
                frag: (o.xml.to_string(), links),
                charts: o.charts.iter().map(|c| p.chart(c)).collect(),
            };
            p.out.shapes.push((i, dir));
        }
        for c in s.charts.iter().filter(|c| new_chart(c)) {
            let c = p.chart(c);
            p.out.charts.push((i, c));
        }
        for (k, t) in s.tables.iter().enumerate() {
            let a = Rect::new(t.table.r0, t.table.c0, t.table.r1, t.table.c1());
            let more = TableMore {
                id: t.id,
                columns: t.info.iter().map(|c| c.id).collect(),
                filter: xml::filter_xml(&a, "", &t.tests, &t.sort, "", &mut |_| None),
            };
            p.out.tables.push((i, k as u32, more));
        }
        let x = &s.extra;
        let dir = ExtraDir {
            text: xml::to_text(x),
            id: x.id,
            loose: x.loose.clone(),
            notes: x
                .notes
                .iter()
                .map(|(at, n)| NoteDir {
                    at: *at,
                    author: n.author.to_string(),
                    text: n.text.to_string(),
                    rich: n.rich.as_ref().map(|r| r.dir()),
                    shown: n.shown,
                    place: n.place,
                    posts: n.posts.clone(),
                    done: n.done,
                })
                .collect(),
            pivots: x
                .pivots
                .iter()
                .map(|v| (v.area, v.xml.to_string()))
                .collect(),
            controls: x
                .controls
                .iter()
                .map(|c| (c.id, c.ole, p.frag(&c.frag)))
                .collect(),
            vml: x.vml.iter().map(|v| (v.0, p.frag(&v.1))).collect(),
            exts: x.exts.iter().map(|e| p.frag(e)).collect(),
            background: x.background.as_ref().map(|l| p.link(l)),
            head_images: x.head_images.as_ref().map(|l| p.link(l)),
        };
        p.out.sheets.push((i, dir));
    }
    if let Some(b) = &book.protect {
        p.out.protect = xml::protect_text(b);
    }
    p.out.caches = book.caches.iter().map(|c| (c.id, p.frag(&c.def))).collect();
    p.out.exts = book.exts.iter().map(|e| p.frag(e)).collect();
    p.out.outside = book.outside.as_ref().map(|f| p.frag(f));
    p.out
}

/// 置いた部品を戻す。
struct Get {
    media: Vec<Arc<Media>>,
    blobs: Vec<Arc<Blob>>,
}

impl Get {
    fn link(&self, (kind, to): LinkDir) -> Option<Link> {
        let to = match to {
            To::Url(target, external) => Target::Url { target, external },
            To::Media(k) => Target::Media(self.media.get(k as usize)?.clone()),
            To::Part(k) => Target::Part(self.blobs.get(k as usize)?.clone()),
        };
        Some(Link { kind, to })
    }

    fn links(&self, l: Vec<LinkDir>) -> Option<Vec<Link>> {
        l.into_iter().map(|l| self.link(l)).collect()
    }

    fn chart(&self, d: ChartFull) -> Option<Chart> {
        let mut c = d.base.chart();
        d.more.put(&mut c);
        for (s, (sizes, labels, trends)) in c.series.iter_mut().zip(d.series) {
            (s.sizes, s.labels, s.trends) = (sizes.map(dir_ref), labels, trends);
        }
        (c.looks, c.ex, c.ex_other) = (d.looks, d.ex, d.ex_other);
        c.plus = d.plus;
        if c.kind == ChartKind::Map
            && let Some(r) = &c.raw
        {
            c.geo = crate::chart::geo::Geo::of_xml(&r.xml).map(Arc::new);
        }
        c.links = self.links(d.links)?;
        Some(c)
    }

    fn frag(&self, f: FragDir) -> Option<Frag> {
        Some(Frag {
            links: self.links(f.1)?,
            xml: f.0.into(),
        })
    }
}

/// 反復計算とデータ テーブル（シートの番号・一覧）。
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Ext15 {
    iterate: Option<crate::formula::Iterate>,
    tables: Vec<(u32, Vec<crate::whatif::DataTable>)>,
    /// 反復計算をするブックの、式の結果（続きから計算するため。シート・列・行・値）
    results: Vec<(u32, u32, u64, crate::value::Value)>,
    /// データベースから読んだ表の設定（シート・テーブルの番号。`None` は範囲だけのもの）
    queries: Vec<(u32, Option<u32>, String)>,
    /// ほかのアプリへのリンク（リンクの番号・もとの XML）
    apps: Vec<(u32, String)>,
    /// 色・テーマの色の番号・明るさ
    colors: Vec<(u32, u8, f64)>,
    /// ふりがなの見え方と、それを使うセル（シート・行・列・番号）
    ruby_looks: Vec<crate::ruby::Look>,
    ruby_cells: Vec<(u32, u64, u32, u32)>,
}

/// 書く結果の数の上限。
const RESULTS_MAX: usize = 1_000_000;

pub(crate) fn ext15(book: &Workbook) -> Ext15 {
    let mut ruby_looks = Vec::new();
    let mut ruby_cells = Vec::new();
    let mut index = HashMap::new();
    for (i, s) in book.sheets.iter().enumerate() {
        for (&(r, c), x) in s.rubies.iter() {
            if x.look == Default::default() {
                continue;
            }
            let n = *index.entry(&x.look).or_insert_with(|| {
                ruby_looks.push(x.look.clone());
                ruby_looks.len() as u32 - 1
            });
            ruby_cells.push((i as u32, r, c, n));
        }
    }
    let all = book.sheets.iter().enumerate();
    Ext15 {
        ruby_looks,
        ruby_cells,
        iterate: book.iterate,
        tables: all
            .filter(|(_, s)| !s.extra.tables.is_empty())
            .map(|(i, s)| (i as u32, s.extra.tables.clone()))
            .collect(),
        results: (book.sheets.iter().enumerate())
            .filter(|_| book.iterate.is_some_and(|i| i.on))
            .flat_map(|(i, s)| {
                let f = &s.formulas;
                f.cells.keys().filter_map(move |&(r, c)| {
                    Some((i as u32, c, r, f.results.get(&(c, r))?.clone()))
                })
            })
            .take(RESULTS_MAX)
            .collect(),
        queries: (book.sheets.iter().enumerate())
            .flat_map(|(i, s)| {
                let i = i as u32;
                let t = s.tables.iter().enumerate();
                let t = t.filter_map(move |(k, t)| {
                    Some((i, Some(k as u32), t.query.as_ref()?.to_string()))
                });
                t.chain(
                    s.extra
                        .queries
                        .iter()
                        .map(move |q| (i, None, q.to_string())),
                )
            })
            .collect(),
        apps: (book.links.iter().enumerate())
            .filter_map(|(i, l)| Some((i as u32, l.raw.as_ref()?.to_string())))
            .collect(),
        colors: (book.theme_colors.iter())
            .map(|(c, t)| (*c, t.0, t.1))
            .collect(),
    }
}

pub(crate) fn put15(book: &mut Workbook, ext: Ext15) {
    book.iterate = ext.iterate.filter(|i| i.change >= 0.0);
    for (i, mut list) in ext.tables {
        if let Some(s) = book.sheets.get_mut(i as usize) {
            list.retain(crate::whatif::DataTable::sound);
            Arc::make_mut(&mut s.extra).tables = list;
        }
    }
    // 同じふりがなは、書式を付けた後も 1 つにする
    let mut same: HashMap<(usize, u32), Arc<crate::ruby::Ruby>> = HashMap::new();
    let mut old = Vec::new();
    for (i, r, c, n) in ext.ruby_cells {
        let (Some(s), Some(look)) = (
            book.sheets.get_mut(i as usize),
            ext.ruby_looks.get(n as usize),
        ) else {
            continue;
        };
        if let Some(x) = Arc::make_mut(&mut s.rubies).get_mut(&(r, c)) {
            let new = same.entry((Arc::as_ptr(x) as usize, n)).or_insert_with(|| {
                old.push(x.clone());
                let mut y = (**x).clone();
                y.look = look.clone();
                Arc::new(y)
            });
            *x = new.clone();
        }
    }
    let colors = ext.colors.into_iter();
    let colors = colors.filter(|c| c.1 < 12 && (-1.0..=1.0).contains(&c.2));
    book.theme_colors = Arc::new(colors.map(|(c, i, t)| (c, (i, t))).collect());
    for (i, k, q) in ext.queries {
        let (Some(s), Some(q)) = (
            book.sheets.get_mut(i as usize),
            crate::qtable::read(q.as_bytes()),
        ) else {
            continue;
        };
        match k {
            None => Arc::make_mut(&mut s.extra).queries.push(q),
            Some(k) => {
                if let Some(t) = Arc::make_mut(&mut s.tables).get_mut(k as usize) {
                    t.query = Some(q);
                }
            }
        }
    }
    for (i, x) in ext.apps {
        if let Some(l) = Arc::make_mut(&mut book.links).get_mut(i as usize)
            && crate::xlsx::xml::Elem::parse(x.as_bytes()).is_ok()
        {
            l.raw = Some(x.into());
        }
    }
    for (i, c, r, v) in ext.results {
        if let Some(s) = book.sheets.get_mut(i as usize)
            && s.formulas.cells.contains_key(&(r, c))
        {
            Arc::make_mut(&mut s.formulas.results).insert((c, r), v);
            s.formulas.touch_all();
        }
    }
}

/// ブックに入れる（壊れた値は使わない）。
pub(crate) fn put14(book: &mut Workbook, ext: Ext14, look: &Look) {
    let mut g = Get {
        media: ext
            .media
            .into_iter()
            .map(|(ext, bytes)| Arc::new(Media { ext, bytes }))
            .collect(),
        blobs: Vec::new(),
    };
    for b in ext.blobs {
        let links = b.links.into_iter();
        let links = links.filter_map(|(id, l)| Some((id, g.link(l)?))).collect();
        g.blobs.push(Arc::new(Blob {
            name: b.name,
            ext: b.ext,
            ctype: b.ctype,
            bytes: b.bytes,
            links,
        }));
    }
    for (i, d) in ext.shapes {
        let (Some(s), Some(f)) = (book.sheets.get_mut(i as usize), g.frag(d.frag)) else {
            continue;
        };
        let charts = d.charts.into_iter().map(|c| g.chart(c));
        let Some(charts) = charts.collect::<Option<Vec<_>>>() else {
            continue;
        };
        let view = crate::shape::view(&f.xml, &f.links, look);
        Arc::make_mut(&mut s.shapes).push(Object {
            name: d.name.into(),
            from: d.from,
            to: d.to,
            place: d.place,
            z: d.z,
            view: Arc::new(view),
            xml: f.xml,
            links: f.links,
            client: d.client,
            text_links: d
                .text_links
                .iter()
                .map(|t| Formula::parse_kept(t))
                .collect(),
            charts,
        });
    }
    for (i, c) in ext.charts {
        if let (Some(s), Some(c)) = (book.sheets.get_mut(i as usize), g.chart(c)) {
            Arc::make_mut(&mut s.charts).push(c);
        }
    }
    for (i, k, m) in ext.tables {
        let Some(s) = book.sheets.get_mut(i as usize) else {
            continue;
        };
        let Some(t) = Arc::make_mut(&mut s.tables).get_mut(k as usize) else {
            continue;
        };
        t.id = m.id;
        for (c, id) in t.info.iter_mut().zip(m.columns) {
            c.id = id;
        }
        let a = Rect::new(t.table.r0, t.table.c0, t.table.r1, t.table.c1());
        (t.tests, t.sort) = xml::filter_text(&m.filter, &a);
    }
    for (i, d) in ext.sheets {
        let Some(s) = book.sheets.get_mut(i as usize) else {
            continue;
        };
        let base = xml::from_text(&d.text).unwrap_or_default();
        let notes = d.notes.into_iter().map(|n| {
            let note = Note {
                author: n.author.into(),
                text: n.text.into(),
                rich: n.rich.map(|r| Arc::new(r.rich())),
                shown: n.shown,
                place: n.place,
                posts: n.posts,
                done: n.done,
            };
            (n.at, Arc::new(note))
        });
        let pivots = d.pivots.into_iter().filter_map(|(area, x)| {
            let mut p = Pivot::read(x.as_bytes())?;
            p.area = area;
            Some(p)
        });
        let two = |l: Vec<(u32, FragDir)>| {
            let l = l.into_iter();
            l.filter_map(|(id, f)| Some((id, g.frag(f)?))).collect()
        };
        s.extra = Arc::new(Extra {
            id: d.id,
            loose: d.loose,
            notes: notes.collect::<BTreeMap<_, _>>(),
            pivots: pivots.collect(),
            controls: d
                .controls
                .into_iter()
                .filter_map(|(id, ole, f)| {
                    Some(Control {
                        id,
                        ole,
                        frag: g.frag(f)?,
                    })
                })
                .collect(),
            vml: two(d.vml),
            exts: d.exts.into_iter().filter_map(|f| g.frag(f)).collect(),
            background: d.background.and_then(|l| g.link(l)),
            head_images: d.head_images.and_then(|l| g.link(l)),
            ..base
        });
    }
    if !ext.protect.is_empty() {
        book.protect = xml::protect_from(&ext.protect).ok().map(Arc::new);
    }
    let caches = ext.caches.into_iter();
    let caches = caches.filter_map(|(id, f)| {
        Some(Cache {
            id,
            def: g.frag(f)?,
        })
    });
    book.caches = Arc::new(caches.collect());
    book.exts = Arc::new(ext.exts.into_iter().filter_map(|f| g.frag(f)).collect());
    book.outside = ext.outside.and_then(|f| g.frag(f)).map(Arc::new);
}

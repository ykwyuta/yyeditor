//! SmartArt の中身（項目と階層）の編集と、描いた形のないときの配置。
//!
//! 項目は `diagramData` の点とつながりで表し、形は Excel が描いた部品（`diagramDrawing`）にある。文字だけを
//! 変えたら、その部品の文字も変える。項目を増やす・減らす・段を変えたら、部品を外す（Excel は開いたときに
//! 描き直す）。外したあとは、レイアウトの種類に合わせてここで並べる。

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use super::edit::{El, Kid};
use super::{Blob, Link, Look, Object, Sort, Target, view};
use crate::xlsx::xml::esc;

/// 項目の数と、階層の深さの上限。
pub const MAX_ITEMS: usize = 500;
const MAX_LEVEL: usize = 16;
/// 1 つの項目の文字の数の上限。
const MAX_TEXT: usize = 10_000;

/// 作れる図の種類（レイアウトの名前・分類・画面に出す名前）。
pub const LAYOUTS: [(&str, &str, &str); 16] = [
    ("default", "list", "カード型リスト"),
    ("vList2", "list", "縦の箇条書き"),
    ("hList1", "list", "横の箇条書き"),
    ("vList5", "list", "縦のボックスと箇条書き"),
    ("process1", "process", "手順（矢印でつなぐ）"),
    ("chevron1", "process", "手順（山形の矢印）"),
    ("vProcess5", "process", "手順（段違い）"),
    ("cycle2", "cycle", "循環（円）"),
    ("cycle5", "cycle", "循環（四角）"),
    ("orgChart1", "hierarchy", "組織図"),
    ("hierarchy1", "hierarchy", "階層（縦）"),
    ("hierarchy2", "hierarchy", "階層（横）"),
    ("radial1", "relationship", "中心と周り"),
    ("venn1", "relationship", "ベン図"),
    ("matrix1", "matrix", "マトリックス"),
    ("pyramid1", "pyramid", "ピラミッド"),
];
/// 標準の部品の番号の頭。
const URN: &str = "urn:microsoft.com/office/officeart/2005/8/";
const DIAGRAM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
const RELS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// 1 つの項目。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// 段（0 から）
    pub level: usize,
    pub text: String,
}

fn part(links: &[Link], kind: &str) -> Option<El> {
    let b = links.iter().find_map(|l| match &l.to {
        Target::Part(b) if l.kind.ends_with(kind) => Some(b),
        _ => None,
    })?;
    let xml = std::str::from_utf8(&b.bytes).ok()?;
    El::parse(xml)
}

/// 段落の文字（改行は `\n`）。
fn read_text(body: &El) -> String {
    let mut out = String::new();
    for (i, p) in body.els().filter(|e| e.name() == "p").enumerate() {
        if i > 0 {
            out.push('\n');
        }
        for r in p.els() {
            match r.name() {
                "r" | "fld" => out.push_str(&r.kid("t").map(El::text).unwrap_or_default()),
                "br" => out.push('\n'),
                _ => {}
            }
        }
    }
    out
}

/// 段落の文字を変える。書式は初めの文字のもの。
fn write_text(p: &mut El, text: &str) {
    let of = |p: &El, name: &str| -> Option<El> {
        p.els()
            .filter(|e| name == "rPr" || e.name() == name)
            .find_map(|e| {
                if name == "rPr" {
                    e.kid("rPr").cloned()
                } else {
                    Some(e.clone())
                }
            })
    };
    let end = of(p, "endParaRPr");
    let run = of(p, "rPr").or_else(|| {
        let mut e = end.clone()?;
        e.head = e.head.replacen("endParaRPr", "rPr", 1);
        Some(e)
    });
    let run = run.unwrap_or_else(|| El::new("a:rPr lang=\"ja-JP\" altLang=\"en-US\""));
    p.drop_kids(&["r", "fld", "br", "endParaRPr"]);
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            p.kids.push(Kid::El(El::of("a:br", vec![run.clone()])));
        }
        if !line.is_empty() {
            let mut t = El::new("a:t");
            t.kids.push(Kid::Raw(esc(line)));
            p.kids.push(Kid::El(El::of("a:r", vec![run.clone(), t])));
        }
    }
    if let Some(e) = end {
        p.kids.push(Kid::El(e));
    }
}

/// 点（項目）の文字を変える。
fn write_point(pt: &mut El, text: &str) {
    if let Some(s) = pt.kid_mut("prSet") {
        s.set("phldr", None);
    }
    if pt.kid("t").is_none() {
        pt.insert(
            El::of(
                "dgm:t",
                vec![El::new("a:bodyPr"), El::new("a:lstStyle"), El::new("a:p")],
            ),
            &["prSet", "spPr"],
        );
    }
    let Some(t) = pt.kid_mut("t") else { return };
    let mut first = true;
    t.kids.retain(|k| match k {
        Kid::El(e) if e.name() == "p" => std::mem::take(&mut first),
        _ => true,
    });
    if let Some(p) = t.kid_mut("p") {
        write_text(p, text);
    }
}

fn id(e: &El) -> String {
    e.attr("modelId").unwrap_or_default().into_owned()
}

fn kind(e: &El) -> String {
    e.attr("type").unwrap_or_default().into_owned()
}

/// 項目のつながりか。
fn is_parent(c: &El) -> bool {
    matches!(&*kind(c), "" | "parOf")
}

#[derive(Clone, Debug)]
struct Topic {
    id: String,
    item: Item,
}

/// 項目を上から順に。
fn topics(data: &El) -> Option<(String, Vec<Topic>)> {
    let points = data.kid("ptLst")?;
    let doc = points.els().find(|p| kind(p) == "doc")?;
    let doc = id(doc);
    let text: HashMap<String, String> = points
        .els()
        .filter(|p| matches!(&*kind(p), "" | "node" | "asst"))
        .map(|p| (id(p), p.kid("t").map(read_text).unwrap_or_default()))
        .collect();
    let mut kids: HashMap<String, Vec<(u64, String)>> = HashMap::new();
    for c in data.kid("cxnLst")?.els().filter(|c| is_parent(c)) {
        let get = |n: &str| c.attr(n).unwrap_or_default().into_owned();
        let at = get("srcOrd").parse().unwrap_or(0);
        kids.entry(get("srcId"))
            .or_default()
            .push((at, get("destId")));
    }
    for k in kids.values_mut() {
        k.sort_by_key(|k| k.0);
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut open = vec![(doc.clone(), 0)];
    while let Some((at, level)) = open.pop() {
        if !seen.insert(at.clone()) || out.len() > MAX_ITEMS {
            continue;
        }
        if let Some(t) = text.get(&at) {
            out.push(Topic {
                id: at.clone(),
                item: Item {
                    level: level - 1,
                    text: t.clone(),
                },
            });
        }
        if level <= MAX_LEVEL
            && let Some(k) = kids.get(&at)
        {
            open.extend(k.iter().rev().map(|k| (k.1.clone(), level + 1)));
        }
    }
    Some((doc, out))
}

/// SmartArt の項目（SmartArt でなければ `None`）。
pub fn items(o: &Object) -> Option<Vec<Item>> {
    if o.sort() != Sort::SmartArt {
        return None;
    }
    let data = part(&o.links, "/diagramData")?;
    let (_, list) = topics(&data)?;
    Some(list.into_iter().map(|t| t.item).collect())
}

/// 段の抜け（いきなり 2 つ深いなど）をなくす。
fn level(new: &[Item]) -> Vec<Item> {
    let mut last = None;
    new.iter()
        .map(|i| {
            let top = last.map_or(0, |l: usize| l + 1).min(MAX_LEVEL - 1);
            let level = i.level.min(top);
            last = Some(level);
            Item {
                level,
                text: i.text.chars().take(MAX_TEXT).collect(),
            }
        })
        .collect()
}

/// 新しい項目ごとの、元の項目の番号。同じ文字のものを先に対応させ、残りは間の順に対応させる。
fn matched(old: &[Topic], new: &[Item]) -> Vec<Option<usize>> {
    let (n, m) = (old.len(), new.len());
    let same = |i: usize, j: usize| old[i].item.text == new[j].text;
    let mut best = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            best[i][j] = if same(i, j) {
                best[i + 1][j + 1] + 1
            } else {
                best[i + 1][j].max(best[i][j + 1])
            };
        }
    }
    let mut out = vec![None; m];
    let (mut i, mut j) = (0, 0);
    let (mut a, mut b) = (0, 0);
    let pair = |out: &mut Vec<Option<usize>>, a: usize, i: usize, b: usize, j: usize| {
        for (x, y) in (a..i).zip(b..j) {
            out[y] = Some(x);
        }
    };
    while i < n && j < m {
        if same(i, j) {
            pair(&mut out, a, i, b, j);
            out[j] = Some(i);
            (i, j) = (i + 1, j + 1);
            (a, b) = (i, j);
        } else if best[i + 1][j] >= best[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pair(&mut out, a, n, b, m);
    out
}

/// レイアウトの名前。
fn layout(points: &El) -> String {
    let doc = points.els().find(|p| kind(p) == "doc");
    let id = doc.and_then(|p| p.kid("prSet")?.attr("loTypeId"));
    let id = id.unwrap_or_default();
    let name = id.rsplit('/').next().unwrap_or("");
    name.split('#').next().unwrap_or("").to_owned()
}

/// 使っていない番号（GUID の形）を作る。
struct Ids(HashSet<String>, u32);

impl Ids {
    fn next(&mut self) -> String {
        loop {
            self.1 += 1;
            let id = format!("{{59595348-4545-4000-8000-{:012X}}}", self.1);
            if self.0.insert(id.clone()) {
                return id;
            }
        }
    }
}

/// 新しい SmartArt。`size` は枠（EMU）。番号と名前は [`super::renumber`] で付ける。
///
/// レイアウト・色・スタイルの部品は付けない。Excel は番号を見て、自分の標準のもので描く。
pub fn create(kind: usize, list: &[Item], size: (f64, f64), look: &Look) -> Object {
    const MAIN: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let (name, group, _) = LAYOUTS[kind.min(LAYOUTS.len() - 1)];
    let data = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<dgm:dataModel xmlns:dgm=\"{DIAGRAM}\" xmlns:a=\"{MAIN}\"><dgm:ptLst><dgm:pt modelId=\"{{59595348-4545-4000-8000-000000000000}}\" type=\"doc\"><dgm:prSet loTypeId=\"{URN}layout/{name}\" loCatId=\"{group}\" qsTypeId=\"{URN}quickstyle/simple1\" qsCatId=\"simple\" csTypeId=\"{URN}colors/accent1_2\" csCatId=\"accent1\"/><dgm:spPr/><dgm:t><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"ja-JP\"/></a:p></dgm:t></dgm:pt></dgm:ptLst><dgm:cxnLst/><dgm:bg/><dgm:whole/></dgm:dataModel>"
    );
    let links = vec![Link {
        kind: format!("{RELS}/diagramData"),
        to: Target::Part(Arc::new(Blob {
            name: "diagrams/data".into(),
            ext: "xml".into(),
            ctype: "application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml".into(),
            bytes: data.into_bytes(),
            links: Vec::new(),
        })),
    }];
    let xml = format!(
        "<xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"2\" name=\"図表\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{:.0}\" cy=\"{:.0}\"/></xdr:xfrm><a:graphic><a:graphicData uri=\"{DIAGRAM}\"><dgm:relIds xmlns:dgm=\"{DIAGRAM}\" xmlns:r=\"{RELS}\" r:dm=\"{}0\" r:lo=\"\" r:qs=\"\" r:cs=\"\"/></a:graphicData></a:graphic></xdr:graphicFrame>",
        size.0.max(1.0),
        size.1.max(1.0),
        super::REL,
    );
    let mut o = Object {
        name: "図表".into(),
        from: Default::default(),
        to: Default::default(),
        place: crate::geom::Placement::TwoCell,
        z: 0,
        view: Arc::new(view(&xml, &links, look)),
        xml: xml.into(),
        links,
        client: String::new(),
        text_links: Vec::new(),
        charts: Vec::new(),
    };
    set_items(&mut o, list, look);
    o
}

/// 図の種類（[`LAYOUTS`] の番号。ほかの種類なら `None`）。
pub fn kind_of(o: &Object) -> Option<usize> {
    let data = part(&o.links, "/diagramData")?;
    let name = layout(data.kid("ptLst")?);
    LAYOUTS.iter().position(|l| l.0 == name)
}

/// 図の種類を変える。変わったら `true`。
pub fn set_kind(o: &mut Object, new: usize, look: &Look) -> bool {
    let Some((name, group, _)) = LAYOUTS.get(new) else {
        return false;
    };
    if o.sort() != Sort::SmartArt || kind_of(o) == Some(new) {
        return false;
    }
    let Some(mut data) = part(&o.links, "/diagramData") else {
        return false;
    };
    let Some(points) = data.kid_mut("ptLst") else {
        return false;
    };
    // 描いた形の点と、そのつながりは、前の種類のもの
    points
        .kids
        .retain(|k| !matches!(k, Kid::El(e) if kind(e) == "pres"));
    let doc = points.els_mut().find(|p| kind(p) == "doc");
    let Some(set) = doc.and_then(|p| p.kid_mut("prSet")) else {
        return false;
    };
    set.set("loTypeId", Some(&format!("{URN}layout/{name}")));
    set.set("loCatId", Some(group));
    if let Some(l) = data.kid_mut("cxnLst") {
        l.kids.retain(|k| matches!(k, Kid::El(c) if is_parent(c)));
    }
    forget_drawing(&mut data);
    let mut links = o.links.clone();
    put(&mut links, "/diagramData", &data);
    // 番号は XML にあるので、外した部品の分を詰める
    let gone = |l: &Link| l.kind.ends_with("/diagramDrawing") || l.kind.ends_with("/diagramLayout");
    let mut at = Vec::new();
    let mut left = 0;
    for l in &links {
        at.push((!gone(l)).then_some(left));
        left += usize::from(!gone(l));
    }
    links.retain(|l| !gone(l));
    let xml = crate::xlsx::objects::fill(&o.xml, super::REL, &|k| match at.get(k) {
        Some(Some(n)) => format!("{}{n}", super::REL),
        _ => String::new(),
    });
    o.xml = xml.into();
    o.links = links;
    o.view = Arc::new(view(&o.xml, &o.links, look));
    true
}

/// 項目を変える。変わったら `true`。
pub fn set_items(o: &mut Object, new: &[Item], look: &Look) -> bool {
    if o.sort() != Sort::SmartArt || new.is_empty() || new.len() > MAX_ITEMS {
        return false;
    }
    let Some(mut data) = part(&o.links, "/diagramData") else {
        return false;
    };
    let Some((doc, old)) = topics(&data) else {
        return false;
    };
    let new = level(new);
    if old.iter().map(|t| &t.item).eq(&new) {
        return false;
    }
    let same = old.len() == new.len() && old.iter().zip(&new).all(|(a, b)| a.item.level == b.level);
    let at: Vec<Option<usize>> = if same {
        (0..new.len()).map(Some).collect()
    } else {
        matched(&old, &new)
    };
    let mut text: HashMap<String, String> = HashMap::new();
    for (i, n) in at.iter().zip(&new) {
        if let Some(t) = i.map(|i| &old[i]).filter(|t| t.item.text != n.text) {
            text.insert(t.id.clone(), n.text.clone());
        }
    }
    if let Some(l) = data.kid_mut("ptLst") {
        for p in l.els_mut() {
            if let Some(t) = text.get(&id(p)) {
                write_point(p, t);
            }
        }
    }
    let mut links = o.links.clone();
    if same {
        if let Some(mut d) = part(&links, "/diagramDrawing") {
            retext(&data, &mut d, &text);
            put(&mut links, "/diagramDrawing", &d);
        }
    } else {
        rebuild(&mut data, &doc, &old, &new, &at);
        links.retain(|l| !l.kind.ends_with("/diagramDrawing"));
    }
    put(&mut links, "/diagramData", &data);
    o.links = links;
    o.view = Arc::new(view(&o.xml, &o.links, look));
    true
}

fn put(links: &mut [Link], kind: &str, root: &El) {
    for l in links.iter_mut().filter(|l| l.kind.ends_with(kind)) {
        let Target::Part(b) = &mut l.to else { continue };
        let mut xml =
            String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
        root.write(&mut xml);
        *b = Arc::new(Blob {
            name: b.name.clone(),
            ext: b.ext.clone(),
            ctype: b.ctype.clone(),
            links: b.links.clone(),
            bytes: xml.into_bytes(),
        });
    }
}

/// 描いた形の文字を変える。あふれるなら、同じ大きさの文字をそろって小さくする。
fn retext(data: &El, drawing: &mut El, new: &HashMap<String, String>) {
    // 形の番号 → 段落の順の項目
    let mut shown: HashMap<String, Vec<(u64, String)>> = HashMap::new();
    for c in data.kid("cxnLst").into_iter().flat_map(El::els) {
        if kind(c) == "presOf" {
            let get = |n: &str| c.attr(n).unwrap_or_default().into_owned();
            let at = get("destOrd").parse().unwrap_or(0);
            shown
                .entry(get("destId"))
                .or_default()
                .push((at, get("srcId")));
        }
    }
    let mut smaller: HashMap<u32, u32> = HashMap::new();
    let Some(tree) = drawing.kid_mut("spTree") else {
        return;
    };
    for s in tree.els_mut().filter(|s| s.name() == "sp") {
        let Some(list) = shown.get(&id(s)) else {
            continue;
        };
        if !list.iter().any(|x| new.contains_key(&x.1)) {
            continue;
        }
        let Some(body) = s.kid_mut("txBody") else {
            continue;
        };
        let paras = body.els_mut().filter(|e| e.name() == "p");
        for (i, p) in paras.enumerate() {
            let of = list.iter().find(|x| x.0 == i as u64);
            if let Some(t) = of.and_then(|x| new.get(&x.1)) {
                write_text(p, t);
            }
        }
        // 収まる大きさ
        let mut top = 0;
        body.each(&mut |e| {
            if e.name() == "rPr"
                && let Some(n) = e.attr("sz").and_then(|v| v.parse::<u32>().ok())
            {
                top = top.max(n);
            }
        });
        let lines: Vec<(usize, String)> = (body.els().filter(|e| e.name() == "p"))
            .map(|p| {
                let level = p.kid("pPr").and_then(|p| p.attr("lvl"));
                let one = El::of("a:t", vec![p.clone()]);
                let level = level.and_then(|l| l.parse().ok()).unwrap_or(0);
                (level, read_text(&one))
            })
            .collect();
        let size = s
            .kid("txXfrm")
            .or_else(|| s.kid("spPr").and_then(|p| p.kid("xfrm")))
            .and_then(|x| x.kid("ext"));
        let get = |n: &str| -> Option<f64> { size?.attr(n)?.parse::<f64>().ok() };
        if let (Some(w), Some(h)) = (get("cx"), get("cy"))
            && top > 0
        {
            let fit = fitting(&lines, w / PT * 0.9, h / PT * 0.92, f64::from(top) / 100.0);
            let fit = (fit * 100.0) as u32;
            if fit < top {
                let e = smaller.entry(top).or_insert(fit);
                *e = (*e).min(fit);
            }
        }
    }
    if smaller.is_empty() {
        return;
    }
    tree.each(&mut |e| {
        if matches!(e.name(), "rPr" | "endParaRPr")
            && let Some(n) = e.attr("sz").and_then(|v| v.parse::<u32>().ok())
            && let Some(n) = smaller.get(&n)
        {
            e.set("sz", Some(&n.to_string()));
        }
    });
}

/// 点とつながりを、新しい項目に合わせて作り直す。
fn rebuild(data: &mut El, doc: &str, old: &[Topic], new: &[Item], at: &[Option<usize>]) {
    let mut ids = Ids(HashSet::new(), 0);
    for l in ["ptLst", "cxnLst"] {
        ids.0
            .extend(data.kid(l).into_iter().flat_map(El::els).map(id));
    }
    let names: Vec<String> = at
        .iter()
        .map(|i| i.map_or_else(|| ids.next(), |i| old[i].id.clone()))
        .collect();
    let live: HashSet<&str> = names.iter().map(String::as_str).chain([doc]).collect();
    // 元のつながり（下の項目から）
    let mut lines: HashMap<String, El> = data
        .kid("cxnLst")
        .into_iter()
        .flat_map(El::els)
        .filter(|c| is_parent(c))
        .map(|c| (c.attr("destId").unwrap_or_default().into_owned(), c.clone()))
        .collect();
    lines.retain(|k, _| live.contains(&**k));
    let trans: HashSet<String> = lines
        .values()
        .flat_map(|c| {
            ["parTransId", "sibTransId"].map(|n| c.attr(n).unwrap_or_default().into_owned())
        })
        .collect();
    let Some(points) = data.kid_mut("ptLst") else {
        return;
    };
    // 描いた形は Excel が作り直すが、個別に付けた色などはここにある
    // （ベン図は、数で形の名前が変わるので残せない）
    let venn = layout(points).contains("venn");
    let shown = |e: &El| {
        let of = e.kid("prSet").and_then(|s| s.attr("presAssocID"));
        !venn && of.is_some_and(|a| trans.contains(&*a) || live.contains(&*a))
    };
    points.kids.retain(|k| match k {
        Kid::El(e) => match &*kind(e) {
            "pres" => shown(e),
            "parTrans" | "sibTrans" => trans.contains(&id(e)),
            _ => live.contains(&*id(e)),
        },
        Kid::Raw(_) => false,
    });
    let point = |id: &str, more: &str, text: &str| {
        let mut p = El::of(
            format!("dgm:pt modelId=\"{id}\"{more}"),
            vec![El::new("dgm:prSet"), El::new("dgm:spPr")],
        );
        write_point(&mut p, text);
        p
    };
    let mut parents: Vec<&str> = vec![doc];
    let mut count: HashMap<&str, usize> = HashMap::new();
    let mut made = Vec::new();
    for ((name, item), from) in names.iter().zip(new).zip(at) {
        parents.truncate(item.level + 1);
        let up = *parents.last().unwrap_or(&doc);
        parents.push(name);
        if from.is_none() {
            points.kids.push(Kid::El(point(name, "", &item.text)));
        }
        let mut c = lines.remove(name).unwrap_or_else(|| {
            let c = ids.next();
            let (a, b) = (ids.next(), ids.next());
            for (id, kind) in [(&a, "parTrans"), (&b, "sibTrans")] {
                let more = format!(" type=\"{kind}\" cxnId=\"{c}\"");
                points.kids.push(Kid::El(point(id, &more, "")));
            }
            El::new(format!(
                "dgm:cxn modelId=\"{c}\" srcId=\"\" destId=\"{name}\" srcOrd=\"0\" destOrd=\"0\" parTransId=\"{a}\" sibTransId=\"{b}\""
            ))
        });
        let n = count.entry(up).or_default();
        c.set("srcId", Some(up));
        c.set("srcOrd", Some(&n.to_string()));
        *n += 1;
        made.push(Kid::El(c));
    }
    let all: HashSet<String> = data
        .kid("ptLst")
        .into_iter()
        .flat_map(El::els)
        .map(id)
        .collect();
    if let Some(l) = data.kid_mut("cxnLst") {
        l.kids.retain(|k| match k {
            Kid::El(c) => {
                let end = |n: &str| c.attr(n).is_some_and(|v| all.contains(&*v));
                !is_parent(c) && end("srcId") && end("destId")
            }
            Kid::Raw(_) => false,
        });
        l.kids.append(&mut made);
    }
    forget_drawing(data);
}

/// 描いた形の部品への参照を消す。
fn forget_drawing(data: &mut El) {
    if let Some(l) = data.kid_mut("extLst") {
        l.kids
            .retain(|k| !matches!(k, Kid::El(e) if e.kid("dataModelExt").is_some()));
        if l.els().next().is_none() {
            data.drop_kids(&["extLst"]);
        }
    }
}

// ---- 並べる ----------------------------------------------------------------------------

const PT: f64 = 12_700.0;

/// 文字の幅の見積もり（1 文字の大きさを 1 とする）。
fn width(t: &str) -> f64 {
    t.chars()
        .map(|c| match c {
            ' ' | 'i' | 'l' | 'j' | '.' | ',' | '\'' | '|' | '!' => 0.3,
            'm' | 'w' | 'M' | 'W' => 0.85,
            'A'..='Z' => 0.66,
            _ if c.is_ascii() => 0.55,
            _ => 1.0,
        })
        .sum()
}

/// 下の段の文字の大きさの割合。
const SUB: f64 = 0.78;

/// 枠に収まる文字の大きさ（ポイント）。
fn fitting(lines: &[(usize, String)], w: f64, h: f64, top: f64) -> f64 {
    let mixed = lines.iter().any(|l| l.0 == 0);
    let fits = |s: f64| {
        let mut all = 0.0;
        for (level, t) in lines {
            let (s, room) = if *level > 0 && mixed {
                (s * SUB, w - s)
            } else {
                (s, w)
            };
            for l in t.split('\n') {
                // 単語の途中では折らない
                let word = l
                    .split(' ')
                    .map(|x| if x.is_ascii() { width(x) } else { 1.0 });
                if word.fold(0.0, f64::max) * s > room {
                    return false;
                }
                // 日本語の書体は、行が高い
                let tall = if l.is_ascii() { 1.35 } else { 1.7 };
                all += (width(l) * s / room.max(1.0)).ceil().max(1.0) * s * tall;
            }
        }
        all <= h
    };
    let mut s = top.floor().max(5.0);
    while s > 5.0 && !fits(s) {
        s -= 1.0;
    }
    s
}

type Box4 = (f64, f64, f64, f64);

/// 並べた 1 つの形（ポイント）。
#[derive(Debug, Default)]
struct Shape {
    at: Box4,
    rot: f64,
    form: &'static str,
    /// 折れ線・多角形（枠の中の割合）
    path: Vec<(f64, f64)>,
    open: bool,
    /// 色の名前と、その中の順
    label: &'static str,
    nth: usize,
    lines: Vec<(usize, String)>,
    left: bool,
    top: bool,
    /// 文字の大きさをそろえる組
    group: u8,
    /// 文字の範囲（枠と違うとき）
    text_at: Option<Box4>,
}

struct Tree {
    items: Vec<Item>,
    kids: Vec<Vec<usize>>,
    top: Vec<usize>,
}

impl Tree {
    fn new(items: Vec<Item>) -> Tree {
        let mut kids = vec![Vec::new(); items.len()];
        let mut top = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        for (i, t) in items.iter().enumerate() {
            open.truncate(t.level);
            match open.last() {
                Some(p) => kids[*p].push(i),
                None => top.push(i),
            }
            open.push(i);
        }
        Tree { items, kids, top }
    }

    /// 項目の下のすべて。
    fn below(&self, i: usize) -> Vec<(usize, String)> {
        let l = self.items[i].level;
        self.items[i + 1..]
            .iter()
            .take_while(|t| t.level > l)
            .map(|t| (t.level - l, t.text.clone()))
            .collect()
    }

    fn own(&self, i: usize) -> Vec<(usize, String)> {
        vec![(0, self.items[i].text.clone())]
    }

    fn whole(&self, i: usize) -> Vec<(usize, String)> {
        let mut l = self.own(i);
        l.extend(self.below(i));
        l
    }

    fn leaves(&self, i: usize, hang: bool) -> f64 {
        let k = &self.kids[i];
        if k.is_empty() {
            1.0
        } else if hang && self.hangs(i) {
            1.25
        } else {
            k.iter().map(|k| self.leaves(*k, hang)).sum()
        }
    }

    /// 下の項目を縦に並べるか（組織図）。
    fn hangs(&self, i: usize) -> bool {
        self.items[i].level > 0
            && !self.kids[i].is_empty()
            && self.kids[i].iter().all(|k| self.kids[*k].is_empty())
    }

    fn depth(&self, i: usize, hang: bool) -> f64 {
        let k = &self.kids[i];
        if hang && self.hangs(i) {
            1.0 + k.len() as f64
        } else {
            1.0 + k.iter().map(|k| self.depth(*k, hang)).fold(0.0, f64::max)
        }
    }
}

fn line(points: &[(f64, f64)], label: &'static str) -> Shape {
    let f = |g: fn(f64, f64) -> f64, s: f64, x: bool| {
        points.iter().map(|p| if x { p.0 } else { p.1 }).fold(s, g)
    };
    let (l, t) = (f(f64::min, f64::MAX, true), f(f64::min, f64::MAX, false));
    let (r, b) = (f(f64::max, f64::MIN, true), f(f64::max, f64::MIN, false));
    let (w, h) = ((r - l).max(0.01), (b - t).max(0.01));
    Shape {
        at: (l, t, w, h),
        path: points
            .iter()
            .map(|p| ((p.0 - l) / w, (p.1 - t) / h))
            .collect(),
        open: true,
        label,
        ..Shape::default()
    }
}

/// 角度（上から時計回り、ラジアン）の点。
fn round((cx, cy): (f64, f64), r: f64, a: f64) -> (f64, f64) {
    (cx + r * a.sin(), cy - r * a.cos())
}

fn grid(t: &Tree, (w, h): (f64, f64)) -> Vec<Shape> {
    let n = t.top.len();
    let size = |c: usize| {
        let r = n.div_ceil(c) as f64;
        let c = c as f64;
        (w / (c + 0.1 * (c - 1.0))).min(h / (0.6 * r + 0.1 * (r - 1.0)))
    };
    let c = (1..=n).fold(1, |a, b| if size(b) > size(a) { b } else { a });
    let bw = size(c);
    let (bh, gap) = (bw * 0.6, bw * 0.1);
    let rows = n.div_ceil(c) as f64;
    let y0 = (h - rows * bh - (rows - 1.0) * gap) / 2.0;
    let place = |(k, i): (usize, &usize)| {
        let row = k / c;
        let in_row = (n - row * c).min(c) as f64;
        let x0 = (w - in_row * bw - (in_row - 1.0) * gap) / 2.0;
        Shape {
            at: (
                x0 + (k % c) as f64 * (bw + gap),
                y0 + row as f64 * (bh + gap),
                bw,
                bh,
            ),
            form: "rect",
            label: "node1",
            nth: k,
            lines: t.whole(*i),
            ..Shape::default()
        }
    };
    t.top.iter().enumerate().map(place).collect()
}

fn process(t: &Tree, (w, h): (f64, f64), down: bool) -> Vec<Shape> {
    let n = t.top.len() as f64;
    let deep = t.top.iter().any(|i| !t.kids[*i].is_empty());
    let mut out = Vec::new();
    // 縦なら、進む向きを縦にする
    let (bw, bh, gap) = if down {
        let bh = h / (n + 0.5 * (n - 1.0));
        ((bh * 3.0).min(w), bh, bh * 0.5)
    } else {
        let bw = w / (n + 0.4 * (n - 1.0));
        ((bw), (bw * if deep { 1.0 } else { 0.6 }).min(h), bw * 0.4)
    };
    for (k, i) in t.top.iter().enumerate() {
        let k0 = k as f64;
        let (x, y) = if down {
            ((w - bw) / 2.0, k0 * (bh + gap))
        } else {
            (k0 * (bw + gap), (h - bh) / 2.0)
        };
        out.push(Shape {
            at: (x, y, bw, bh),
            form: "roundRect",
            label: "node1",
            nth: k,
            lines: t.whole(*i),
            ..Shape::default()
        });
        if k + 1 < t.top.len() {
            let (l, s) = (
                gap * if down { 0.75 } else { 0.53 },
                if down { bh * 0.45 } else { bw * 0.25 },
            );
            let at = if down {
                (w / 2.0 - s / 2.0, y + bh + (gap - l) / 2.0, s, l)
            } else {
                (x + bw + (gap - l) / 2.0, h / 2.0 - s / 2.0, l, s)
            };
            out.push(Shape {
                at,
                form: if down { "downArrow" } else { "rightArrow" },
                label: "sibTrans2D1",
                nth: k,
                ..Shape::default()
            });
        }
    }
    out
}

/// 段のように並ぶ手順。
fn steps(t: &Tree, (w, h): (f64, f64)) -> Vec<Shape> {
    let n = t.top.len() as f64;
    let bh = h / (n + 0.13 * (n - 1.0));
    let bw = w * 0.77;
    let dx = if n > 1.0 { (w - bw) / (n - 1.0) } else { 0.0 };
    let mut out = Vec::new();
    for (k, i) in t.top.iter().enumerate() {
        let k0 = k as f64;
        let (x, y) = (k0 * dx, k0 * bh * 1.13);
        out.push(Shape {
            at: (x, y, bw, bh),
            form: "roundRect",
            label: "node1",
            nth: k,
            lines: t.whole(*i),
            left: true,
            ..Shape::default()
        });
    }
    for k in 0..t.top.len().saturating_sub(1) {
        let s = bh * 0.65;
        let k0 = k as f64;
        out.push(Shape {
            at: (k0 * dx + bw - s, k0 * bh * 1.13 + bh * 0.72, s, s),
            form: "downArrow",
            label: "fgAccFollowNode1",
            nth: k,
            ..Shape::default()
        });
    }
    out
}

fn chevrons(t: &Tree, (w, h): (f64, f64), form: &'static str) -> Vec<Shape> {
    let n = t.top.len() as f64;
    let deep = t.top.iter().any(|i| !t.kids[*i].is_empty());
    let bw = w / (n - 0.1 * (n - 1.0));
    let bh = (bw * 0.4).min(h);
    let sub = if deep { (h - bh).min(bw * 0.8) } else { 0.0 };
    let y = (h - bh - sub) / 2.0;
    let mut out = Vec::new();
    for (k, i) in t.top.iter().enumerate() {
        let x = k as f64 * bw * 0.9;
        out.push(Shape {
            at: (x, y, bw, bh),
            form,
            label: "node1",
            nth: k,
            lines: t.own(*i),
            text_at: Some((x + bh * 0.45, y, bw - bh * 0.9, bh)),
            ..Shape::default()
        });
        if !t.kids[*i].is_empty() {
            out.push(Shape {
                at: (x, y + bh * 1.1, bw * 0.8, sub - bh * 0.1),
                form: "rect",
                label: "revTx",
                nth: k,
                lines: t.below(*i),
                left: true,
                top: true,
                group: 1,
                ..Shape::default()
            });
        }
    }
    out
}

/// 見出しを縦に並べ、下の項目をその下に書く。
fn bars(t: &Tree, (w, h): (f64, f64)) -> Vec<Shape> {
    let n = t.top.len() as f64;
    let subs: usize = t.top.iter().map(|i| t.below(*i).len()).sum();
    let widest = t
        .top
        .iter()
        .map(|i| width(&t.items[*i].text))
        .fold(1.0, f64::max);
    let s = (h / (1.9 * n + 0.25 * n + 1.05 * subs as f64))
        .min(w * 0.92 / widest)
        .min(65.0);
    let all = s * (1.9 * n + 0.25 * n + 1.05 * subs as f64);
    let mut y = (h - all) / 2.0;
    let mut out = Vec::new();
    for (k, i) in t.top.iter().enumerate() {
        out.push(Shape {
            at: (0.0, y, w, s * 1.9),
            form: "roundRect",
            label: "node1",
            nth: k,
            lines: t.own(*i),
            left: true,
            ..Shape::default()
        });
        y += s * 1.9;
        let below = t.below(*i);
        if below.is_empty() {
            y += s * 0.25;
        } else {
            let sub = s * 1.05 * below.len() as f64;
            out.push(Shape {
                at: (0.0, y, w, sub + s * 0.2),
                form: "rect",
                label: "revTx",
                nth: k,
                lines: below,
                left: true,
                top: true,
                group: 1,
                ..Shape::default()
            });
            y += sub + s * 0.25;
        }
    }
    out
}

/// 見出しを左、下の項目を右に書く。
fn rows(t: &Tree, (w, h): (f64, f64)) -> Vec<Shape> {
    let n = t.top.len() as f64;
    let bh = h / (n + 0.05 * (n - 1.0));
    let mut out = Vec::new();
    for (k, i) in t.top.iter().enumerate() {
        let y = k as f64 * bh * 1.05;
        if !t.kids[*i].is_empty() {
            out.push(Shape {
                at: (w * 0.36, y + bh * 0.1, w * 0.64, bh * 0.8),
                form: "rect",
                label: "alignAccFollowNode1",
                nth: k,
                lines: t.below(*i),
                left: true,
                group: 1,
                ..Shape::default()
            });
        }
        out.push(Shape {
            at: (0.0, y, w * 0.36, bh),
            form: "roundRect",
            label: "node1",
            nth: k,
            lines: t.own(*i),
            ..Shape::default()
        });
    }
    out
}

fn columns(t: &Tree, (w, h): (f64, f64)) -> Vec<Shape> {
    let n = t.top.len() as f64;
    let bw = w / (n + 0.14 * (n - 1.0));
    let most = t.top.iter().map(|i| t.below(*i).len()).max().unwrap_or(0) as f64;
    let head = (bw * 0.35).min(h * 0.4);
    let body = (bw * 0.55).max(most * 13.0 + 8.0).min(h - head);
    let y = (h - head - body) / 2.0;
    let mut out = Vec::new();
    for (k, i) in t.top.iter().enumerate() {
        let x = k as f64 * bw * 1.14;
        for (at, label, lines, sub) in [
            ((x, y, bw, head), "alignNode1", t.own(*i), false),
            (
                (x, y + head, bw, body),
                "alignAccFollowNode1",
                t.below(*i),
                true,
            ),
        ] {
            out.push(Shape {
                at,
                form: "rect",
                label,
                nth: k,
                lines,
                left: sub,
                top: sub,
                group: u8::from(sub),
                ..Shape::default()
            });
        }
    }
    out
}

/// 輪に並べる。`oval` は丸、そうでなければ角の丸い四角。
fn cycle(t: &Tree, (w, h): (f64, f64), oval: bool) -> Vec<Shape> {
    let n = t.top.len();
    let tall = if oval { 1.0 } else { 0.65 };
    let step = std::f64::consts::TAU / n as f64;
    if n < 2 {
        return grid(t, (w, h));
    }
    // 半径 1 のときの、項目の幅
    let one = (2.0 * (step / 2.0).sin() / 1.52).min(1.1);
    let r = (h / (2.0 + one * tall)).min(w / (2.0 + one));
    let d = one * r;
    let c = (w / 2.0, h / 2.0);
    let mut out = Vec::new();
    for (k, i) in t.top.iter().enumerate() {
        let a = step * k as f64;
        let p = round(c, r, a);
        out.push(Shape {
            at: (p.0 - d / 2.0, p.1 - d * tall / 2.0, d, d * tall),
            form: if oval { "ellipse" } else { "roundRect" },
            label: "node1",
            nth: k,
            lines: t.whole(*i),
            ..Shape::default()
        });
        let a = a + step / 2.0;
        let p = round(c, r * (step / 2.0).cos().max(0.35), a);
        let (l, s) = (d * 0.27, d * 0.33);
        out.push(Shape {
            at: (p.0 - l / 2.0, p.1 - s / 2.0, l, s),
            rot: a.to_degrees(),
            form: "rightArrow",
            label: "sibTrans2D1",
            nth: k,
            ..Shape::default()
        });
    }
    out
}

/// 1 つ目を中心に、残りをまわりに。
fn radial(t: &Tree, (w, h): (f64, f64)) -> Vec<Shape> {
    let Some((mid, rest)) = t.top.split_first() else {
        return Vec::new();
    };
    let around: Vec<usize> = t.kids[*mid].iter().chain(rest).copied().collect();
    let n = around.len().max(1);
    let step = std::f64::consts::TAU / n as f64;
    let one = (2.0 * (step / 2.0).sin() / 1.52).clamp(0.05, 0.77);
    let r = h.min(w) / (2.0 + one);
    let d = one * r;
    let c = (w / 2.0, h / 2.0);
    let node = |p: (f64, f64), label, nth, lines| Shape {
        at: (p.0 - d / 2.0, p.1 - d / 2.0, d, d),
        form: "ellipse",
        label,
        nth,
        lines,
        group: u8::from(label == "node1"),
        ..Shape::default()
    };
    let mut out = vec![node(c, "node0", 0, t.own(*mid))];
    for (k, i) in around.iter().enumerate() {
        let a = step * k as f64;
        out.push(line(
            &[round(c, d / 2.0, a), round(c, r - d / 2.0, a)],
            "parChTrans1D2",
        ));
        out.push(node(round(c, r, a), "node1", k, t.whole(*i)));
    }
    out
}

const LEVELS: [&str; 5] = ["node0", "node1", "node2", "node3", "node4"];

/// 木。`side` なら左から右へ、`hang` なら一番下の組を縦に並べる。
fn tree(t: &Tree, (w, h): (f64, f64), side: bool, hang: bool) -> Vec<Shape> {
    let hang = hang && !side;
    let leaves: f64 = t.top.iter().map(|i| t.leaves(*i, hang)).sum();
    let depth = t.top.iter().map(|i| t.depth(*i, hang)).fold(1.0, f64::max);
    // 進む向き（深さ）と、並ぶ向き
    let (bw, bh) = if side {
        let bw =
            (w / (depth + 0.4 * (depth - 1.0))).min(2.0 * h / (leaves + 0.15 * (leaves - 1.0)));
        (bw, bw / 2.0)
    } else {
        let bw = (w / (leaves + 0.2 * (leaves - 1.0))).min(2.0 * h / (depth + 0.4 * (depth - 1.0)));
        (bw, bw / 2.0)
    };
    let (step, deep) = if side {
        (bh * 1.15, bw * 1.4)
    } else {
        (bw * 1.2, bh * 1.4)
    };
    let used = leaves * step - if side { bh * 0.15 } else { bw * 0.2 };
    let long = (depth - 1.0) * deep + if side { bw } else { bh };
    let (across, along) = if side { (h, w) } else { (w, h) };
    let mut out = Vec::new();
    let mut lines = Vec::new();
    // (項目, 場所の始まり, 深さ, 上の項目の中心)
    type Open = (usize, f64, f64, Option<(f64, f64)>);
    let mut open: Vec<Open> = Vec::new();
    let mut at = (across - used) / 2.0;
    for i in &t.top {
        open.push((*i, at, 0.0, None));
        at += t.leaves(*i, hang) * step;
    }
    open.reverse();
    while let Some((i, from, d, up)) = open.pop() {
        let room = t.leaves(i, hang) * step - (step - if side { bh } else { bw });
        let hung = hang && t.hangs(i);
        let size = if side { bh } else { bw };
        let mid = if hung {
            from + size / 2.0
        } else {
            from + room / 2.0
        };
        let deep0 = (along - long) / 2.0 + d * deep;
        let b = if side {
            (deep0, mid - bh / 2.0, bw, bh)
        } else {
            (mid - bw / 2.0, deep0, bw, bh)
        };
        let level = t.items[i].level.min(LEVELS.len() - 1);
        out.push(Shape {
            at: b,
            form: if hang { "rect" } else { "roundRect" },
            label: if level == 0 {
                "node0"
            } else {
                LEVELS[level.max(2)]
            },
            nth: out.len(),
            lines: t.own(i),
            ..Shape::default()
        });
        let label = if level > 1 {
            "parChTrans1D3"
        } else {
            "parChTrans1D2"
        };
        if let Some((x, y)) = up {
            lines.push(if side {
                line(&[(x, y), (b.0, mid)], label)
            } else {
                let half = (y + b.1) / 2.0;
                line(&[(x, y), (x, half), (mid, half), (mid, b.1)], label)
            });
        }
        let out_at = if side {
            (b.0 + bw, mid)
        } else {
            (mid, b.1 + bh)
        };
        if hung {
            for (k, c) in t.kids[i].iter().enumerate() {
                let y = deep0 + (k + 1) as f64 * deep;
                let x = b.0 + bw * 0.25;
                let stem = b.0 + bw * 0.1;
                let my = y + bh / 2.0;
                lines.push(line(
                    &[(stem, b.1 + bh), (stem, my), (x, my)],
                    "parChTrans1D3",
                ));
                out.push(Shape {
                    at: (x, y, bw, bh),
                    form: "rect",
                    label: LEVELS[(level + 1).clamp(2, 4)],
                    nth: out.len(),
                    lines: t.own(*c),
                    ..Shape::default()
                });
            }
            continue;
        }
        let mut at = from;
        let mut next = Vec::new();
        for k in &t.kids[i] {
            next.push((*k, at, d + 1.0, Some(out_at)));
            at += t.leaves(*k, hang) * step;
        }
        open.extend(next.into_iter().rev());
    }
    // 線は後ろに
    lines.append(&mut out);
    lines
}

fn pyramid(t: &Tree, (w, h): (f64, f64), upside: bool) -> Vec<Shape> {
    let n = t.top.len() as f64;
    let deep = t.top.iter().any(|i| !t.kids[*i].is_empty());
    let base = if deep { w * 0.68 } else { w };
    let bh = h / n;
    let mut out = Vec::new();
    for (k, i) in t.top.iter().enumerate() {
        let y = k as f64 * bh;
        // 上・下の辺の幅の割合
        let (a, b) = if upside {
            (1.0 - k as f64 / n, 1.0 - (k as f64 + 1.0) / n)
        } else {
            (k as f64 / n, (k as f64 + 1.0) / n)
        };
        let wide = a.max(b);
        let (l, bw) = (base * (1.0 - wide) / 2.0, base * wide);
        let below = t.below(*i);
        if !below.is_empty() {
            let mid = base / 2.0 + base * (a + b) / 4.0;
            out.push(Shape {
                at: (mid, y, w - mid, bh),
                form: "rect",
                label: "alignAcc1",
                nth: k,
                lines: below,
                left: true,
                group: 1,
                ..Shape::default()
            });
        }
        let inset = |v: f64| (1.0 - v / wide) / 2.0;
        let room = bw * ((a + b) / 2.0 / wide).max(0.5);
        out.push(Shape {
            at: (l, y, bw, bh),
            path: vec![
                (inset(a), 0.0),
                (1.0 - inset(a), 0.0),
                (1.0 - inset(b), 1.0),
                (inset(b), 1.0),
            ],
            label: "node1",
            nth: k,
            lines: t.own(*i),
            text_at: Some((l + (bw - room) / 2.0, y, room, bh)),
            ..Shape::default()
        });
    }
    out
}

fn matrix(t: &Tree, (w, h): (f64, f64)) -> Vec<Shape> {
    // 1 つだけなら、中心とまわりの 4 つ
    let mid = (t.top.len() == 1).then(|| t.top[0]);
    let parts: &[usize] = mid.map_or(&t.top, |i| &t.kids[i]);
    let (qw, qh, gap) = if mid.is_some() {
        (w / 2.0, h / 2.0, 0.0)
    } else {
        let s = w.min(h);
        (s * 0.48, s * 0.48, s * 0.04)
    };
    let (x0, y0) = ((w - 2.0 * qw - gap) / 2.0, (h - 2.0 * qh - gap) / 2.0);
    let mut out: Vec<Shape> = (0..4)
        .filter(|k| mid.is_some() || *k < parts.len())
        .map(|k| {
            let at = (
                x0 + (k % 2) as f64 * (qw + gap),
                y0 + (k / 2) as f64 * (qh + gap),
                qw,
                qh,
            );
            Shape {
                at,
                form: if mid.is_some() { "rect" } else { "roundRect" },
                label: "node1",
                nth: k,
                lines: parts.get(k).map(|i| t.whole(*i)).unwrap_or_default(),
                ..Shape::default()
            }
        })
        .collect();
    if let Some(i) = mid {
        let (bw, bh) = (w * 0.3, h * 0.25);
        out.push(Shape {
            at: ((w - bw) / 2.0, (h - bh) / 2.0, bw, bh),
            form: "roundRect",
            label: "fgShp",
            lines: t.own(i),
            group: 1,
            ..Shape::default()
        });
    }
    out
}

fn venn(t: &Tree, (w, h): (f64, f64)) -> Vec<Shape> {
    let n = t.top.len();
    let c = (w / 2.0, h / 2.0);
    let (d, r) = match n {
        1 => (w.min(h), 0.0),
        _ => {
            let d = h.min(w) / 1.9;
            (d, d * 0.45)
        }
    };
    let turn = if n == 2 { 0.25 } else { 0.0 };
    let place = |(k, i): (usize, &usize)| {
        let a = std::f64::consts::TAU * (k as f64 / n as f64 - turn);
        let p = round(c, r, a);
        let text = round(c, r * 1.35, a);
        let s = d * 0.5;
        Shape {
            at: (p.0 - d / 2.0, p.1 - d / 2.0, d, d),
            form: "ellipse",
            label: "vennNode1",
            nth: k,
            lines: t.whole(*i),
            text_at: Some((text.0 - s / 2.0, text.1 - s / 2.0, s, s)),
            ..Shape::default()
        }
    };
    t.top.iter().enumerate().map(place).collect()
}

/// 並べ方を、レイアウトの名前と分類から選ぶ。
fn arrange(name: &str, group: &str, t: &Tree, size: (f64, f64)) -> Vec<Shape> {
    let has = |p: &str| name.contains(p);
    let deep = t.top.iter().any(|i| !t.kids[*i].is_empty());
    match group {
        _ if name == "default" => grid(t, size),
        _ if has("chevron") || has("Chevron") => chevrons(t, size, "chevron"),
        _ if has("homePlate") => chevrons(t, size, "homePlate"),
        _ if has("orgChart") || has("OrganizationChart") => tree(t, size, has("Horizontal"), true),
        _ if has("hierarchy") || has("Hierarchy") || group == "hierarchy" => {
            tree(t, size, has("Horizontal") || has("hierarchy2"), false)
        }
        _ if has("yramid") || group == "pyramid" => pyramid(t, size, has("pyramid3")),
        _ if has("atrix") || group == "matrix" => matrix(t, size),
        _ if has("venn") => venn(t, size),
        _ if has("radial") => radial(t, size),
        _ if has("cycle") || group == "cycle" => cycle(t, size, !has("cycle5") && !has("cycle6")),
        _ if name == "vProcess5" => steps(t, size),
        _ if has("vProcess") || name == "process2" => process(t, size, true),
        "process" => process(t, size, false),
        _ if has("vList5") || has("vList6") => rows(t, size),
        _ if name.starts_with('v') => bars(t, size),
        _ if name.starts_with('h') && deep => columns(t, size),
        _ => grid(t, size),
    }
}

struct Paint {
    fill: String,
    line: String,
    text: String,
}

/// 色の部品から、名前の付いた色を選ぶ。
fn paint(colors: Option<&El>, label: &str, nth: usize, of: usize) -> Paint {
    let own = colors.and_then(|c| {
        c.els()
            .find(|e| e.name() == "styleLbl" && e.attr("name").as_deref() == Some(label))
    });
    let pick = |list: &str| -> Option<String> {
        let l = own?.kid(list)?;
        let all: Vec<&El> = l.els().collect();
        let i = match l.attr("meth").as_deref() {
            _ if all.is_empty() => return None,
            Some("repeat") => nth % all.len(),
            _ if of > 1 => (nth.min(of - 1) * (all.len() - 1) + (of - 1) / 2) / (of - 1),
            _ => 0,
        };
        let mut o = String::from("<a:solidFill>");
        all[i].write(&mut o);
        o.push_str("</a:solidFill>");
        Some(o)
    };
    let scheme = |c: &str| format!("<a:solidFill><a:schemeClr val=\"{c}\"/></a:solidFill>");
    let node = label.contains("ode") && !label.contains("Acc");
    Paint {
        fill: pick("fillClrLst").unwrap_or_else(|| {
            if node || label.contains("Trans") {
                scheme("accent1")
            } else {
                "<a:noFill/>".into()
            }
        }),
        line: pick("linClrLst").unwrap_or_else(|| {
            if label.contains("1D") {
                scheme("accent1")
            } else {
                "<a:noFill/>".into()
            }
        }),
        text: pick("txFillClrLst").unwrap_or_else(|| scheme(if node { "lt1" } else { "tx1" })),
    }
}

/// 描いた形の部品のない SmartArt を並べて、同じ書き方（`dsp:drawing`）で返す。`size` は枠（EMU）。
pub(super) fn drawing(links: &[Link], size: (f64, f64)) -> Option<String> {
    let data = part(links, "/diagramData")?;
    let (_, list) = topics(&data)?;
    if list.is_empty() || list.len() > MAX_ITEMS || size.0 <= 0.0 || size.1 <= 0.0 {
        return None;
    }
    let points = data.kid("ptLst")?;
    let name = layout(points);
    let doc = points.els().find(|p| kind(p) == "doc")?;
    let set = doc.kid("prSet")?;
    let group = set.attr("loCatId").unwrap_or_default();
    // 個別に付けた色
    let own: HashMap<String, &El> = points
        .els()
        .filter(|p| kind(p) == "pres")
        .filter_map(|p| {
            let of = p.kid("prSet")?.attr("presAssocID")?.into_owned();
            let props = p.kid("spPr")?;
            let fill = props
                .els()
                .find(|e| matches!(e.name(), "solidFill" | "gradFill" | "pattFill" | "noFill"))?;
            Some((of, fill))
        })
        .collect();
    let mut named: Vec<(String, Option<&El>)> = list
        .iter()
        .map(|t| (t.item.text.clone(), own.get(&t.id).copied()))
        .collect();
    let tree = Tree::new(level(&list.into_iter().map(|t| t.item).collect::<Vec<_>>()));
    let shapes = arrange(&name, &group, &tree, (size.0 / PT, size.1 / PT));
    let colors = part(links, "/diagramColors");
    let room = |s: &Shape| {
        let (_, _, w, h) = s.text_at.unwrap_or(s.at);
        let k = if s.form == "ellipse" && s.text_at.is_none() {
            0.71
        } else {
            0.9
        };
        (w * k, h * if k < 0.8 { k } else { 0.92 })
    };
    let mut sizes: HashMap<u8, f64> = HashMap::new();
    for s in shapes.iter().filter(|s| !s.lines.is_empty()) {
        let (w, h) = room(s);
        let e = sizes.entry(s.group).or_insert(65.0);
        *e = fitting(&s.lines, w, h, *e);
    }
    let of: HashMap<&str, usize> = shapes.iter().fold(HashMap::new(), |mut m, s| {
        *m.entry(s.label).or_default() += 1;
        m
    });
    let mut o = String::from("<dsp:drawing><dsp:spTree>");
    for s in &shapes {
        let mut p = paint(colors.as_ref(), s.label, s.nth, of[s.label]);
        if let Some((0, t)) = s.lines.first()
            && let Some(i) = named.iter().position(|n| n.0 == *t)
            && let Some(f) = named.remove(i).1
        {
            p.fill.clear();
            f.write(&mut p.fill);
        }
        let frame = |(x, y, w, h): Box4| {
            format!(
                "<a:off x=\"{:.0}\" y=\"{:.0}\"/><a:ext cx=\"{:.0}\" cy=\"{:.0}\"/>",
                x * PT,
                y * PT,
                (w * PT).max(1.0),
                (h * PT).max(1.0)
            )
        };
        let _ = write!(
            o,
            "<dsp:sp><dsp:spPr><a:xfrm rot=\"{:.0}\">{}</a:xfrm>",
            s.rot.rem_euclid(360.0) * 60_000.0,
            frame(s.at)
        );
        if s.path.is_empty() {
            let _ = write!(
                o,
                "<a:prstGeom prst=\"{}\"><a:avLst>{}</a:avLst></a:prstGeom>",
                s.form,
                if s.form == "roundRect" {
                    "<a:gd name=\"adj\" fmla=\"val 10000\"/>"
                } else {
                    ""
                }
            );
        } else {
            let (w, h) = ((s.at.2 * PT).max(1.0), (s.at.3 * PT).max(1.0));
            let _ = write!(
                o,
                "<a:custGeom><a:pathLst><a:path w=\"{w:.0}\" h=\"{h:.0}\"{}>",
                if s.open { " fill=\"none\"" } else { "" }
            );
            for (i, p) in s.path.iter().enumerate() {
                let tag = if i == 0 { "moveTo" } else { "lnTo" };
                let _ = write!(
                    o,
                    "<a:{tag}><a:pt x=\"{:.0}\" y=\"{:.0}\"/></a:{tag}>",
                    p.0 * w,
                    p.1 * h
                );
            }
            if !s.open {
                o.push_str("<a:close/>");
            }
            o.push_str("</a:path></a:pathLst></a:custGeom>");
        }
        let _ = write!(
            o,
            "{}<a:ln w=\"12700\">{}</a:ln></dsp:spPr>",
            p.fill, p.line
        );
        if !s.lines.is_empty() {
            let size = sizes[&s.group];
            let mixed = s.lines.iter().any(|l| l.0 == 0);
            let _ = write!(
                o,
                "<dsp:txBody><a:bodyPr wrap=\"square\" lIns=\"25400\" tIns=\"25400\" rIns=\"25400\" bIns=\"25400\" anchor=\"{}\"/>",
                if s.top { "t" } else { "ctr" }
            );
            for (level, t) in &s.lines {
                let left = s.left || (*level > 0);
                let pt = if *level > 0 && mixed {
                    size * SUB
                } else {
                    size
                };
                let mut mark = "\u{3000}".repeat(level.saturating_sub(1));
                if *level > 0 {
                    mark.push_str("• ");
                }
                let run = format!("sz=\"{:.0}\"", pt.floor() * 100.0);
                let _ = write!(
                    o,
                    "<a:p><a:pPr algn=\"{}\"/><a:r><a:rPr {run}>{}</a:rPr><a:t>{}</a:t></a:r></a:p>",
                    if left { "l" } else { "ctr" },
                    p.text,
                    esc(&format!("{mark}{}", t.replace('\n', " ")))
                );
            }
            let _ = write!(
                o,
                "</dsp:txBody><dsp:txXfrm>{}</dsp:txXfrm>",
                frame(s.text_at.unwrap_or(s.at))
            );
        }
        o.push_str("</dsp:sp>");
    }
    o.push_str("</dsp:spTree></dsp:drawing>");
    Some(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = "xmlns:dgm=\"http://schemas.openxmlformats.org/drawingml/2006/diagram\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"";

    fn blob(name: &str, xml: String) -> Link {
        Link {
            kind: format!("http://x/{name}"),
            to: Target::Part(Arc::new(Blob {
                name: name.into(),
                ext: "xml".into(),
                ctype: "x".into(),
                bytes: xml.into_bytes(),
                links: Vec::new(),
            })),
        }
    }

    /// A（子 B・C）、D。
    fn sample(name: &str, group: &str) -> Object {
        let mut points = format!(
            "<dgm:pt modelId=\"0\" type=\"doc\"><dgm:prSet loTypeId=\"urn:x/layout/{name}\" loCatId=\"{group}\"/></dgm:pt>"
        );
        let mut lines = String::new();
        for (i, (t, up, at)) in [("A", 0, 0), ("B", 1, 0), ("C", 1, 1), ("D", 0, 1)]
            .into_iter()
            .enumerate()
        {
            let n = i + 1;
            let _ = write!(
                points,
                "<dgm:pt modelId=\"{n}\"><dgm:prSet/><dgm:spPr/><dgm:t><a:bodyPr/><a:p><a:r><a:rPr b=\"1\"/><a:t>{t}</a:t></a:r></a:p></dgm:t></dgm:pt><dgm:pt modelId=\"1{n}\" type=\"parTrans\" cxnId=\"3{n}\"/><dgm:pt modelId=\"2{n}\" type=\"sibTrans\" cxnId=\"3{n}\"/><dgm:pt modelId=\"4{n}\" type=\"pres\"/>"
            );
            let _ = write!(
                lines,
                "<dgm:cxn modelId=\"3{n}\" srcId=\"{up}\" destId=\"{n}\" srcOrd=\"{at}\" destOrd=\"0\" parTransId=\"1{n}\" sibTransId=\"2{n}\"/><dgm:cxn modelId=\"5{n}\" type=\"presOf\" srcId=\"{n}\" destId=\"4{n}\" srcOrd=\"0\" destOrd=\"0\"/>"
            );
        }
        let data = format!(
            "<dgm:dataModel {NS}><dgm:ptLst>{points}</dgm:ptLst><dgm:cxnLst>{lines}</dgm:cxnLst><dgm:extLst><a:ext uri=\"u\"><dsp:dataModelExt xmlns:dsp=\"d\" relId=\"1\"/></a:ext></dgm:extLst></dgm:dataModel>"
        );
        let shape = "<dsp:sp modelId=\"42\"><dsp:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"635000\" cy=\"254000\"/></a:xfrm></dsp:spPr><dsp:txBody><a:p><a:r><a:rPr sz=\"1800\"/><a:t>B</a:t></a:r></a:p></dsp:txBody></dsp:sp>";
        let xml = "<xdr:graphicFrame xmlns:xdr=\"x\" xmlns:a=\"a\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"2\" name=\"図\"/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"3810000\" cy=\"2540000\"/></xdr:xfrm><a:graphic><a:graphicData><dgm:relIds xmlns:dgm=\"d\" r:dm=\"yy:rel:0\"/></a:graphicData></a:graphic></xdr:graphicFrame>";
        let look = Look::default();
        let mut o = super::super::create(
            &super::super::KINDS[0],
            &look,
            Default::default(),
            (1.0, 1.0),
        );
        o.xml = xml.into();
        o.links = vec![
            blob("diagramData", data),
            blob(
                "diagramDrawing",
                format!("<dsp:drawing><dsp:spTree>{shape}</dsp:spTree></dsp:drawing>"),
            ),
        ];
        o.view = Arc::new(view(&o.xml, &o.links, &look));
        o
    }

    fn list(l: &[(usize, &str)]) -> Vec<Item> {
        l.iter()
            .map(|(level, t)| Item {
                level: *level,
                text: (*t).into(),
            })
            .collect()
    }

    fn texts(o: &Object) -> Vec<String> {
        (o.view.parts.iter())
            .filter_map(|p| p.text.as_ref())
            .flat_map(|b| &b.paras)
            .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn edits_text_in_place() {
        let look = Look::default();
        let mut o = sample("default", "list");
        let mut l = items(&o).unwrap();
        assert_eq!(l, list(&[(0, "A"), (1, "B"), (1, "C"), (0, "D")]));
        assert!(!set_items(&mut o, &l, &look));
        l[1].text = "長い文字 <1>\n2 行目".into();
        assert!(set_items(&mut o, &l, &look));
        assert_eq!(items(&o).unwrap(), l);
        // 描いた形は残り、文字だけが変わって小さくなる
        assert_eq!(o.links.len(), 2);
        assert!(
            texts(&o).concat().contains("長い文字 <1>"),
            "{:?}",
            texts(&o)
        );
        let d = part(&o.links, "/diagramDrawing").unwrap();
        let mut s = String::new();
        d.write(&mut s);
        assert!(s.contains("sz=\"") && !s.contains("sz=\"1800\""), "{s}");
    }

    #[test]
    fn adds_moves_and_removes_items() {
        let look = Look::default();
        let mut o = sample("default", "list");
        // B を消し、C を上の段に、新しいものを 2 つ
        let new = list(&[(0, "A"), (0, "C"), (1, "新"), (0, "D"), (9, "末")]);
        assert!(set_items(&mut o, &new, &look));
        let want = list(&[(0, "A"), (0, "C"), (1, "新"), (0, "D"), (1, "末")]);
        assert_eq!(items(&o).unwrap(), want);
        assert_eq!(o.links.len(), 1);
        let data = part(&o.links, "/diagramData").unwrap();
        let mut s = String::new();
        data.write(&mut s);
        assert!(!s.contains("dataModelExt") && !s.contains("pres"), "{s}");
        // 番号は重ならず、つながりの両端がある
        let all: Vec<String> = data.kid("ptLst").unwrap().els().map(id).collect();
        let set: HashSet<&String> = all.iter().collect();
        assert_eq!(all.len(), 1 + 5 * 3);
        assert_eq!(set.len(), all.len());
        for c in data.kid("cxnLst").unwrap().els() {
            for n in ["srcId", "destId", "parTransId", "sibTransId"] {
                assert!(set.contains(&c.attr(n).unwrap().into_owned()), "{n}");
            }
        }
        // 元の項目は番号と書式を残す
        assert!(all.contains(&"3".into()) && !all.contains(&"2".into()));
        assert_eq!(s.matches("b=\"1\"").count(), 3);
        assert_eq!(texts(&o).len(), 5);
    }

    #[test]
    fn creates_and_changes_the_kind() {
        let look = Look::default();
        let new = list(&[(0, "社長"), (1, "営業 <1>"), (1, "開発"), (2, "試験")]);
        for k in 0..LAYOUTS.len() {
            let mut o = create(k, &new, (3_810_000.0, 2_540_000.0), &look);
            assert_eq!(o.sort(), Sort::SmartArt);
            assert_eq!((kind_of(&o), items(&o).as_ref()), (Some(k), Some(&new)));
            assert!(texts(&o).concat().contains("社長"), "{k}");
            let n = (k + 5) % LAYOUTS.len();
            assert!(set_kind(&mut o, n, &look) && !set_kind(&mut o, n, &look));
            assert_eq!((kind_of(&o), items(&o).as_ref()), (Some(n), Some(&new)));
        }
        // 部品の番号を詰める
        let mut o = sample("default", "list");
        let mut l = vec![blob("diagramLayout", "<a/>".into())];
        l.append(&mut o.links);
        l.push(blob("diagramColors", "<a/>".into()));
        o.links = l;
        o.xml = o
            .xml
            .replace(
                "r:dm=\"yy:rel:0\"",
                "r:dm=\"yy:rel:1\" r:lo=\"yy:rel:0\" r:cs=\"yy:rel:3\"",
            )
            .into();
        assert!(set_kind(&mut o, 9, &look));
        assert!(
            o.xml
                .contains("r:dm=\"yy:rel:0\" r:lo=\"\" r:cs=\"yy:rel:1\""),
            "{}",
            o.xml
        );
        assert!(o.links[1].kind.ends_with("Colors") && o.links.len() == 2);
    }

    #[test]
    fn lays_out_every_family() {
        let look = Look::default();
        for (name, group) in [
            ("default", "list"),
            ("process1", "process"),
            ("vProcess5", "process"),
            ("process2", "process"),
            ("chevron1", "process"),
            ("homePlate1", "process"),
            ("vList2", "list"),
            ("vList5", "list"),
            ("hList1", "list"),
            ("cycle2", "cycle"),
            ("cycle5", "cycle"),
            ("radial1", "relationship"),
            ("orgChart1", "hierarchy"),
            ("hierarchy1", "hierarchy"),
            ("hierarchy2", "hierarchy"),
            ("pyramid1", "pyramid"),
            ("pyramid3", "pyramid"),
            ("matrix1", "matrix"),
            ("matrix3", "matrix"),
            ("venn1", "relationship"),
            ("知らない", "relationship"),
        ] {
            for n in [1, 2, 3, 7, 40] {
                let mut o = sample(name, group);
                let new: Vec<Item> = (0..n)
                    .map(|i| Item {
                        level: [0, 1, 2, 0, 1][i % 5],
                        text: format!("項目 {i}"),
                    })
                    .collect();
                assert!(set_items(&mut o, &new, &look));
                let (w, h) = (3_810_000.0, 2_540_000.0);
                let t = Tree::new(level(&new));
                for s in arrange(name, group, &t, (w / PT, h / PT)) {
                    let (x, y, bw, bh) = s.at;
                    assert!(
                        x > -1.0 && y > -1.0 && bw > 0.0 && bh > 0.0,
                        "{name} {n} {s:?}"
                    );
                    assert!(
                        x + bw < w / PT + 1.0 && y + bh < h / PT + 1.0,
                        "{name} {n} {s:?}"
                    );
                }
                assert!(!texts(&o).is_empty(), "{name} {n}");
            }
        }
    }

    #[test]
    fn survives_loops_and_broken_data() {
        for cxn in [
            "<dgm:cxn srcId=\"1\" destId=\"1\"/><dgm:cxn srcId=\"0\" destId=\"1\"/><dgm:cxn srcId=\"1\" destId=\"0\"/>",
            "<dgm:cxn/>",
            "",
        ] {
            let data = format!(
                "<dgm:dataModel><dgm:ptLst><dgm:pt modelId=\"0\" type=\"doc\"/><dgm:pt modelId=\"1\"/><dgm:pt/></dgm:ptLst><dgm:cxnLst>{cxn}</dgm:cxnLst></dgm:dataModel>"
            );
            let mut o = sample("x", "y");
            o.links = vec![blob("diagramData", data)];
            let _ = drawing(&o.links, (1e6, 1e6));
            let _ = items(&o);
            set_items(&mut o, &list(&[(0, "a"), (1, "b")]), &Look::default());
        }
    }
}

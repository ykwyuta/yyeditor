//! 中身を変えずに残す部品（SmartArt・スライサー・コントロールなどの、つながった部品のまとまり）。

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io;
use std::sync::Arc;

use super::objects::media_type;
use super::read::{MAX_PART, Rel, rels};
use super::write::relations_to;
use super::xml::{Elem, esc, unescape};
use super::zip::{Zip, ZipWriter};
use crate::extra::Frag;
use crate::shape::{Blob, Link, Media, REL, Target};

/// 1 つの部品と、ブック全体の大きさ・数の上限。
const MAX_ONE: u64 = 64 << 20;
const MAX_TOTAL: usize = 512 << 20;
const MAX_COUNT: usize = 50_000;
/// 部品のつながりの深さの上限。
const MAX_DEPTH: usize = 8;

/// 読んだ画像と部品（同じものは 1 つだけ持つ）。
#[derive(Default)]
pub(super) struct PartCache {
    media: HashMap<String, Option<Arc<Media>>>,
    blobs: HashMap<String, Option<Arc<Blob>>>,
    /// 部品の名前・拡張子（小文字）→ 内容の種類
    types: Option<(HashMap<String, String>, HashMap<String, String>)>,
    total: usize,
}

impl PartCache {
    /// 画像。
    pub(super) fn media(&mut self, zip: &Zip, part: &str) -> io::Result<Option<Arc<Media>>> {
        if let Some(m) = self.media.get(part) {
            return Ok(m.clone());
        }
        let ext = part.rsplit_once('.').map_or("", |x| x.1).to_lowercase();
        let m = if media_type(&ext).is_none() || self.total >= MAX_TOTAL {
            None
        } else {
            match zip.read(part, MAX_ONE) {
                Ok(b) => b.map(|bytes| Arc::new(Media { ext, bytes })),
                Err(e) if e.kind() == io::ErrorKind::InvalidData => None,
                Err(e) => return Err(e),
            }
        };
        self.total += m.as_ref().map_or(0, |m| m.bytes.len());
        self.media.insert(part.to_owned(), m.clone());
        Ok(m)
    }

    fn content_type(&mut self, zip: &Zip, part: &str) -> io::Result<Option<String>> {
        if self.types.is_none() {
            let root = match zip.read("[Content_Types].xml", MAX_PART)? {
                Some(b) => Elem::parse(&b)?,
                None => Elem::default(),
            };
            let list = |tag: &str, key: &str| -> HashMap<String, String> {
                root.all(tag)
                    .map(|e| {
                        let k = e.str(key).trim_start_matches('/').to_lowercase();
                        (k, e.str("ContentType"))
                    })
                    .collect()
            };
            self.types = Some((list("Override", "PartName"), list("Default", "Extension")));
        }
        let name = part.to_lowercase();
        let ext = name.rsplit_once('.').map_or("", |x| x.1).to_owned();
        Ok(self
            .types
            .as_ref()
            .and_then(|(o, d)| o.get(&name).or_else(|| d.get(&ext)))
            .cloned())
    }

    /// 部品と、そこからつながる部品。残せなければ `None`。
    pub(super) fn blob(
        &mut self,
        zip: &Zip,
        part: &str,
        depth: usize,
    ) -> io::Result<Option<Arc<Blob>>> {
        if let Some(b) = self.blobs.get(part) {
            return Ok(b.clone());
        }
        if depth > MAX_DEPTH || self.blobs.len() >= MAX_COUNT || self.total >= MAX_TOTAL {
            return Ok(None);
        }
        // 輪になったつながりは切る
        self.blobs.insert(part.to_owned(), None);
        let bytes = match zip.read(part, MAX_ONE) {
            Ok(Some(b)) => b,
            Ok(None) => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => return Ok(None),
            Err(e) => return Err(e),
        };
        self.total += bytes.len();
        let mut links = Vec::new();
        for r in rels(zip, part)? {
            if let Some(to) = self.target(zip, &r, depth + 1)? {
                links.push((r.id, Link { kind: r.full, to }));
            }
        }
        let file = part.strip_prefix("xl/").unwrap_or(part);
        let (stem, ext) = file.rsplit_once('.').unwrap_or((file, "bin"));
        let plain = |s: &str| {
            let ok = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '/' | '_');
            s.chars().filter(ok).collect::<String>()
        };
        let base = plain(stem.trim_end_matches(|c: char| c.is_ascii_digit()));
        let blob = Arc::new(Blob {
            name: base.trim_matches('/').to_owned(),
            ext: plain(ext).to_lowercase(),
            ctype: self.content_type(zip, part)?.unwrap_or_default(),
            bytes,
            links,
        });
        self.blobs.insert(part.to_owned(), Some(blob.clone()));
        Ok(Some(blob))
    }

    /// 関連の先。
    pub(super) fn target(
        &mut self,
        zip: &Zip,
        r: &Rel,
        depth: usize,
    ) -> io::Result<Option<Target>> {
        if r.external {
            // 外の部品は読みに行かず、場所だけを残す
            return Ok(Some(Target::Url {
                target: r.target.clone(),
                external: true,
            }));
        }
        Ok(match r.kind.as_str() {
            "image" | "hdphoto" => self.media(zip, &r.target)?.map(Target::Media),
            "hyperlink" => r.target.find('#').map(|i| Target::Url {
                target: r.target[i..].to_owned(),
                external: false,
            }),
            _ => self.blob(zip, &r.target, depth)?.map(Target::Part),
        })
    }

    /// 要素（`ns` は囲む要素の名前空間の宣言）を、使う部品と一緒に切り出す。
    pub(super) fn frag(
        &mut self,
        zip: &Zip,
        e: &Elem,
        ns: &[(String, String)],
        rels: &[Rel],
    ) -> io::Result<Option<Frag>> {
        // 関連の接頭辞が `r` でないものは、番号を付け替えられない
        let other = |p: &str, v: &str| v.ends_with("/relationships") && p != "r";
        if ns.iter().any(|(p, v)| other(p, v)) {
            return Ok(None);
        }
        let mut links = Vec::new();
        let mut ids: HashMap<String, usize> = HashMap::new();
        let mut names = Vec::new();
        collect_rels(e, &mut names);
        for id in names {
            if ids.contains_key(&id) {
                continue;
            }
            let Some(r) = rels.iter().find(|r| r.id == id) else {
                return Ok(None);
            };
            let Some(to) = self.target(zip, r, 0)? else {
                // 印刷の設定など、なくても困らないものは番号だけを消す
                continue;
            };
            ids.insert(id, links.len());
            links.push(Link {
                kind: r.full.clone(),
                to,
            });
        }
        let mut o = String::new();
        e.write(&mut o, ns, &|v| {
            let k = ids.get(v)?;
            Some(format!("{REL}{k}"))
        });
        Ok(Some(Frag {
            xml: o.into(),
            links,
        }))
    }
}

/// 関連の番号の属性か。
fn is_rel(name: &str) -> bool {
    name.split_once(':')
        .is_some_and(|(p, n)| p == "r" && matches!(n, "id" | "embed" | "link" | "pict"))
}

fn collect_rels(e: &Elem, out: &mut Vec<String>) {
    let own = e.tag().attrs().filter(|a| is_rel(a.0) && !a.1.is_empty());
    out.extend(own.map(|a| unescape(a.1).into_owned()));
    e.kids.iter().for_each(|k| collect_rels(k, out));
}

impl Elem {
    /// そのまま XML に戻す。
    pub(crate) fn text(&self) -> String {
        let mut o = String::new();
        self.write(&mut o, &[], &|v| Some(v.to_owned()));
        o
    }

    fn prefixes<'a>(&'a self, out: &mut HashSet<&'a str>) {
        out.insert(&self.prefix);
        for (n, v) in self.tag().attrs() {
            if let Some((p, _)) = n.split_once(':') {
                out.insert(p);
            }
            // `Requires="x14"` も接頭辞を使う
            if matches!(n, "Requires" | "Ignorable") {
                out.extend(v.split_ascii_whitespace());
            }
        }
        self.kids.iter().for_each(|k| k.prefixes(out));
    }

    /// XML に戻す。使っている接頭辞の宣言を `ns` から足し、関連の番号を `rel` で置き換える
    /// （`None` なら属性ごと除く）。
    pub(super) fn write(
        &self,
        o: &mut String,
        ns: &[(String, String)],
        rel: &dyn Fn(&str) -> Option<String>,
    ) {
        let name = if self.prefix.is_empty() {
            self.name.clone()
        } else {
            format!("{}:{}", self.prefix, self.name)
        };
        let _ = write!(o, "<{name}");
        if !ns.is_empty() {
            let mut used = HashSet::new();
            self.prefixes(&mut used);
            for (p, v) in ns {
                let key = if p.is_empty() {
                    "xmlns".to_owned()
                } else {
                    format!("xmlns:{p}")
                };
                if used.contains(p.as_str()) && self.tag().raw(&key).is_none() {
                    let _ = write!(o, " {key}=\"{}\"", esc(v));
                }
            }
        }
        for (n, v) in self.tag().attrs() {
            if is_rel(n) && !v.is_empty() {
                if let Some(v) = rel(&unescape(v)) {
                    let _ = write!(o, " {n}=\"{}\"", esc(&v));
                }
                continue;
            }
            let _ = write!(o, " {n}=\"{}\"", v.replace('"', "&quot;"));
        }
        if self.kids.is_empty() && self.text.is_empty() {
            o.push_str("/>");
            return;
        }
        o.push('>');
        o.push_str(&esc(&self.text));
        self.kids.iter().for_each(|k| k.write(o, &[], rel));
        let _ = write!(o, "</{name}>");
    }
}

/// VML の図形が使う画像（`o:relid`）。
pub(super) fn vml_frag(
    cache: &mut PartCache,
    zip: &Zip,
    s: &str,
    rels: &[Rel],
) -> io::Result<Option<Frag>> {
    let mut links = Vec::new();
    let mut o = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("relid=\"") {
        let from = i + 7;
        let Some(n) = rest[from..].find('"') else {
            break;
        };
        o.push_str(&rest[..from]);
        let id = unescape(&rest[from..from + n]);
        let Some(r) = rels.iter().find(|r| *r.id == *id) else {
            return Ok(None);
        };
        let Some(to) = cache.target(zip, r, 0)? else {
            return Ok(None);
        };
        let _ = write!(o, "{REL}{}", links.len());
        links.push(Link {
            kind: r.full.clone(),
            to,
        });
        rest = &rest[from + n..];
    }
    o.push_str(rest);
    // 壊れた書き方を持ち込まない
    if Elem::parse(format!("<x xmlns:v=\"v\" xmlns:o=\"o\" xmlns:x=\"x\">{o}</x>").as_bytes())
        .is_err()
    {
        return Ok(None);
    }
    Ok(Some(Frag {
        xml: o.into(),
        links,
    }))
}

/// 図形の番号（`_x0000_s1025` の 1025）。
pub(super) fn spid(s: &str) -> Option<u32> {
    let i = s.find("_x0000_s")? + 8;
    let n = s[i..]
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(s.len() - i);
    s[i..i + n].parse().ok()
}

// ---- 書く ------------------------------------------------------------------------------

/// 部品を書く先。
pub(super) struct Out {
    pub(super) zip: ZipWriter,
    /// 内容の種類の一覧
    pub(super) types: String,
    exts: HashSet<String>,
    media: HashMap<*const Media, usize>,
    blobs: HashMap<*const Blob, String>,
    counts: HashMap<String, usize>,
}

impl Out {
    pub(super) fn new(zip: ZipWriter) -> Out {
        Out {
            zip,
            types: String::new(),
            exts: HashSet::new(),
            media: HashMap::new(),
            blobs: HashMap::new(),
            counts: HashMap::new(),
        }
    }

    /// 部品を書き、内容の種類を登録する。`part` は `xl/` から。
    /// データベースから読んだ表の設定。
    pub(super) fn query(&mut self, k: usize, xml: &str) -> io::Result<()> {
        self.part(
            &format!("xl/queryTables/queryTable{k}.xml"),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.queryTable+xml",
            format!("{}{xml}", super::write::HEAD).as_bytes(),
        )
    }

    pub(super) fn part(&mut self, part: &str, ctype: &str, body: &[u8]) -> io::Result<()> {
        self.zip.add(part, body)?;
        let _ = write!(
            self.types,
            "<Override PartName=\"/{part}\" ContentType=\"{ctype}\"/>"
        );
        Ok(())
    }

    pub(super) fn default_type(&mut self, ext: &str, ctype: &str) {
        if self.exts.insert(ext.to_owned()) {
            let _ = write!(
                self.types,
                "<Default Extension=\"{ext}\" ContentType=\"{ctype}\"/>"
            );
        }
    }

    /// ここから先は、書いた部品を使い回さない（写したグラフなどが、同じ部品を使うと Excel は開かない）。
    pub(super) fn apart(&mut self) {
        self.blobs.clear();
    }

    fn media(&mut self, m: &Arc<Media>) -> io::Result<String> {
        let next = self.media.len() + 1;
        let k = match self.media.get(&Arc::as_ptr(m)) {
            Some(k) => *k,
            None => {
                self.zip
                    .add(&format!("xl/media/image{next}.{}", m.ext), &m.bytes)?;
                if let Some(t) = media_type(&m.ext) {
                    self.default_type(&m.ext, t);
                }
                self.media.insert(Arc::as_ptr(m), next);
                next
            }
        };
        Ok(format!("/xl/media/image{k}.{}", m.ext))
    }

    fn blob(&mut self, b: &Arc<Blob>) -> io::Result<String> {
        if let Some(p) = self.blobs.get(&Arc::as_ptr(b)) {
            return Ok(p.clone());
        }
        // yysheet が作る部品と、番号が重ならないようにする
        let own = [
            "worksheets/",
            "drawings/",
            "charts/",
            "tables/",
            "media/",
            "comments",
        ];
        let start = if own.iter().any(|o| b.name.starts_with(o)) {
            10_000
        } else {
            0
        };
        let n = self.counts.entry(b.name.clone()).or_insert(start);
        *n += 1;
        let name = if b.name.is_empty() {
            "kept/part"
        } else {
            &b.name
        };
        let part = format!("xl/{name}{n}.{}", b.ext);
        self.blobs.insert(Arc::as_ptr(b), format!("/{part}"));
        let mut list = Vec::new();
        for (id, l) in &b.links {
            let (kind, target, external) = self.link(l)?;
            list.push((id.clone(), kind, target, external));
        }
        self.part(&part, &esc(&b.ctype), &b.bytes)?;
        if !list.is_empty() {
            let (dir, file) = part.rsplit_once('/').unwrap_or(("xl", &part));
            self.zip.add(
                &format!("{dir}/_rels/{file}.rels"),
                relations_to(&list).as_bytes(),
            )?;
        }
        Ok(format!("/{part}"))
    }

    /// 使う部品を書き、関連（種類・場所・ブックの外か）にする。
    pub(super) fn link(&mut self, l: &Link) -> io::Result<(String, String, bool)> {
        let kind = if l.kind == "hdphoto" {
            "http://schemas.microsoft.com/office/2007/relationships/hdphoto".to_owned()
        } else {
            l.kind.clone()
        };
        Ok(match &l.to {
            Target::Url { target, external } => (kind, target.clone(), *external),
            Target::Media(m) => (kind, self.media(m)?, false),
            Target::Part(b) => (kind, self.blob(b)?, false),
        })
    }
}

/// 1 つの部品の関連（番号・種類・場所・ブックの外か）。
#[derive(Default)]
pub(super) struct Rels(pub(super) Vec<(String, String, String, bool)>);

impl Rels {
    pub(super) fn add(&mut self, kind: &str, target: &str, external: bool) -> String {
        let id = format!("rId{}", self.0.len() + 1);
        let row = (id.clone(), kind.to_owned(), target.to_owned(), external);
        self.0.push(row);
        id
    }

    /// 切り出した要素を、部品を書いて元の形に戻す。
    pub(super) fn frag(&mut self, f: &Frag, out: &mut Out) -> io::Result<String> {
        let mut ids = Vec::new();
        for l in &f.links {
            let (kind, target, external) = out.link(l)?;
            ids.push(self.add(&kind, &target, external));
        }
        let get = |k: usize| ids.get(k).cloned().unwrap_or_default();
        Ok(super::objects::fill(&f.xml, REL, &get))
    }
}

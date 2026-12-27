//! メモ（`commentsN.xml`）とコメント（`threadedCommentN.xml`）、メモの枠の位置（`vmlDrawingN.vml`）。

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io;
use std::sync::Arc;

use super::read::rich_text;
use super::sheet::cell_ref;
use super::styles::Colors;
use super::write::{HEAD, MAIN, cell_name};
use super::xml::{Elem, Event, Xml, decode_x, esc};
use crate::extra::{Note, NoteBox, Post};
use crate::geom::BaseFont;
use crate::rich::Rich;
use crate::style::{More, Style};

pub(super) type Notes = BTreeMap<(u64, u32), Arc<Note>>;

/// 1 枚のシートのメモの数の上限。
const MAX_NOTES: usize = 200_000;
/// 1 つのコメントの返信の数の上限。
const MAX_POSTS: usize = 10_000;

const THREADED: &str = "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";

/// メモを読む。
pub(super) fn read(b: &[u8], colors: &Colors, out: &mut Notes) -> io::Result<()> {
    let mut authors: Vec<Arc<str>> = Vec::new();
    let mut x = Xml::new(b);
    let mut at = None;
    let mut buf = String::new();
    loop {
        match x.next()? {
            Event::Start(t) => match t.name {
                "author" => {
                    let s = x.text()?;
                    authors.push(decode_x(&s).as_ref().into());
                }
                "comment" => {
                    let who = t.num::<usize>("authorId").and_then(|i| authors.get(i));
                    at = t.raw("ref").and_then(cell_ref).map(|c| (c, who.cloned()));
                }
                "text" => {
                    let (runs, _) = rich_text(&mut x, &mut buf, colors)?;
                    let Some((cell, who)) = at.take().filter(|_| out.len() < MAX_NOTES) else {
                        continue;
                    };
                    let text = decode_x(&buf);
                    let note = Note {
                        author: who.unwrap_or_else(|| "".into()),
                        rich: Rich::new(&text, runs).map(Arc::new),
                        text: text.as_ref().into(),
                        ..Note::default()
                    };
                    out.insert(cell, Arc::new(note));
                }
                _ => {}
            },
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

/// コメントを書いた人（番号 → 名前・利用者の番号・種類）。
pub(super) type Persons = HashMap<String, (String, String, String)>;

pub(super) fn persons(b: &[u8]) -> io::Result<Persons> {
    let root = Elem::parse(b)?;
    let one = |p: &Elem| {
        (
            p.str("id"),
            (p.str("displayName"), p.str("userId"), p.str("providerId")),
        )
    };
    Ok(root.all("person").map(one).collect())
}

/// コメントを読み、メモに足す。
pub(super) fn threads(b: &[u8], persons: &Persons, out: &mut Notes) -> io::Result<()> {
    let root = Elem::parse(b)?;
    let mut ids: HashMap<String, (u64, u32)> = HashMap::new();
    for c in root.all("threadedComment") {
        let parent = c.str("parentId");
        let cell = if parent.is_empty() {
            cell_ref(&c.str("ref"))
        } else {
            ids.get(&parent).copied()
        };
        let Some(cell) = cell else { continue };
        if out.len() >= MAX_NOTES {
            break;
        }
        ids.insert(c.str("id"), cell);
        let who = persons.get(&c.str("personId")).cloned().unwrap_or_default();
        let n = Arc::make_mut(out.entry(cell).or_default());
        if n.posts.len() >= MAX_POSTS {
            continue;
        }
        n.done |= c.on("done");
        n.posts.push(Post {
            author: who.0,
            user: who.1,
            provider: who.2,
            time: c.str("dT"),
            text: c.kid("text").map_or(String::new(), |t| t.text.clone()),
        });
    }
    Ok(())
}

/// VML の、1 つずつの図形（`<v:shape …>…</v:shape>`）。
pub(super) fn vml_shapes(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.find("<v:shape ") {
        let Some(n) = rest[i..].find("</v:shape>") else {
            break;
        };
        out.push(&rest[i..i + n + 10]);
        rest = &rest[i + n + 10..];
    }
    out
}

/// 要素の中の文字（入れ子のない小さい要素用）。
pub(super) fn vml_text<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let i = s.find(&format!("<{tag}>"))? + tag.len() + 2;
    let n = s[i..].find('<')?;
    Some(s[i..i + n].trim())
}

/// `<x:Anchor>` の 8 つの数（左の列・ずれ・上の行・ずれ・右の列・ずれ・下の行・ずれ）。
pub(super) fn vml_anchor(s: &str) -> Option<[i64; 8]> {
    let mut out = [0; 8];
    let mut it = vml_text(s, "x:Anchor")?.split(',');
    for v in &mut out {
        *v = it.next()?.trim().parse().ok()?;
    }
    Some(out)
}

/// メモの枠の位置を VML から読む。
pub(super) fn places(vml: &str, out: &mut Notes) {
    for s in vml_shapes(vml) {
        if !s.contains("ObjectType=\"Note\"") {
            continue;
        }
        let n = |t| vml_text(s, t).and_then(|v| v.parse::<i64>().ok());
        let (Some(r), Some(c)) = (n("x:Row"), n("x:Column")) else {
            continue;
        };
        let (Ok(row), Ok(col)) = (u64::try_from(r), u32::try_from(c)) else {
            continue;
        };
        let Some(note) = out.get_mut(&(row, col)) else {
            continue;
        };
        let note = Arc::make_mut(note);
        note.shown = s.contains("<x:Visible");
        note.place = vml_anchor(s).and_then(|a| {
            let near = |v: i64| i32::try_from(v).ok().filter(|v| v.abs() < 1 << 20);
            let p = |v: i64, base: i64, d: i64| Some((near(v.checked_sub(base)?)?, near(d)?));
            Some([
                p(a[0], c, a[1])?,
                p(a[2], r, a[3])?,
                p(a[4], c, a[5])?,
                p(a[6], r, a[7])?,
            ])
        });
    }
}

/// 位置の決まっていないメモの枠（Excel の標準の大きさ）。
pub(crate) fn place(n: &Note, row: u64) -> NoteBox {
    n.place.unwrap_or_else(|| {
        let up = if row == 0 { 0 } else { -1 };
        let lines = n.shown_text().lines().count().clamp(4, 20) as i32;
        [(1, 15), (up, 2), (3, 15), (up + lines.min(12), 4)]
    })
}

/// コメントの番号（シート・セル・何番目かで決まる）。
fn guid(sheet: usize, cell: (u64, u32), k: usize) -> String {
    format!(
        "{{{:08X}-{:04X}-4{:03X}-8{:03X}-{:012X}}}",
        cell.0 as u32,
        cell.1 & 0xFFFF,
        sheet & 0xFFF,
        k >> 12 & 0xFFF,
        (k & 0xFFF) + 1
    )
}

fn person_id(i: usize) -> String {
    format!("{{5A5A0000-0000-4000-8000-{:012X}}}", i + 1)
}

/// コメントを書いた人の一覧（ブックで 1 つ）。
#[derive(Default)]
pub(super) struct People(Vec<(String, String, String)>);

impl People {
    fn id(&mut self, p: &Post) -> String {
        let key = (p.author.clone(), p.user.clone(), p.provider.clone());
        let i = self.0.iter().position(|x| *x == key).unwrap_or_else(|| {
            self.0.push(key);
            self.0.len() - 1
        });
        person_id(i)
    }

    pub(super) fn xml(&self) -> Option<String> {
        if self.0.is_empty() {
            return None;
        }
        let mut o = format!("{HEAD}<personList xmlns=\"{THREADED}\" xmlns:x=\"{MAIN}\">");
        for (i, (name, user, provider)) in self.0.iter().enumerate() {
            let or = |v: &str, d: &str| esc(if v.is_empty() { d } else { v });
            let _ = write!(
                o,
                "<person displayName=\"{}\" id=\"{}\" userId=\"{}\" providerId=\"{}\"/>",
                esc(name),
                person_id(i),
                or(user, name),
                or(provider, "None")
            );
        }
        o.push_str("</personList>");
        Some(o)
    }
}

/// 書く: （メモ, コメント）。
pub(super) fn write(
    notes: &Notes,
    sheet: usize,
    people: &mut People,
    base: &BaseFont,
) -> (String, Option<String>) {
    let mut authors: Vec<String> = Vec::new();
    let mut list = String::new();
    let mut thread = String::new();
    for (&cell, n) in notes {
        let at = cell_name(cell.0, cell.1);
        let head = guid(sheet, cell, 0);
        let author = if n.posts.is_empty() {
            n.author.to_string()
        } else {
            format!("tc={head}")
        };
        let a = authors
            .iter()
            .position(|x| *x == author)
            .unwrap_or_else(|| {
                authors.push(author);
                authors.len() - 1
            });
        let _ = write!(list, "<comment ref=\"{at}\" authorId=\"{a}\" shapeId=\"0\"");
        if !n.posts.is_empty() {
            let _ = write!(list, " xr:uid=\"{head}\"");
        }
        list.push_str("><text>");
        let small = Style {
            more: More {
                size: Some(9.0),
                ..More::default()
            },
            ..Style::default()
        };
        let own = match &n.rich {
            Some(r) if r.text == n.text && n.posts.is_empty() => (**r).clone(),
            _ => {
                let text = if n.posts.is_empty() {
                    n.text.to_string()
                } else {
                    // 前の版の Excel で見える文字
                    let mut t = String::from("[スレッド化されたコメント]\n\n");
                    for (k, p) in n.posts.iter().enumerate() {
                        let who = if k == 0 { "コメント" } else { "返信" };
                        let _ = writeln!(t, "{who}:\n    {}", p.text);
                    }
                    t
                };
                Rich {
                    text: text.into(),
                    runs: vec![(0, Some(small))],
                }
            }
        };
        list.push_str(&super::write::rich_element(&own, &Style::default(), base));
        list.push_str("</text></comment>");
        for (k, p) in n.posts.iter().enumerate() {
            let _ = write!(
                thread,
                "<threadedComment ref=\"{at}\"{} personId=\"{}\" id=\"{}\"",
                if p.time.is_empty() {
                    String::new()
                } else {
                    format!(" dT=\"{}\"", esc(&p.time))
                },
                people.id(p),
                guid(sheet, cell, k)
            );
            if k > 0 {
                let _ = write!(thread, " parentId=\"{head}\"");
            } else if n.done {
                thread.push_str(" done=\"1\"");
            }
            let _ = write!(thread, "><text>{}</text></threadedComment>", esc(&p.text));
        }
    }
    let authors: String = authors
        .iter()
        .map(|a| format!("<author>{}</author>", esc(a)))
        .collect();
    let xml = format!(
        "{HEAD}<comments xmlns=\"{MAIN}\" xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" mc:Ignorable=\"xr\" xmlns:xr=\"http://schemas.microsoft.com/office/spreadsheetml/2014/revision\"><authors>{authors}</authors><commentList>{list}</commentList></comments>"
    );
    let thread = (!thread.is_empty()).then(|| {
        format!(
            "{HEAD}<ThreadedComments xmlns=\"{THREADED}\" xmlns:x=\"{MAIN}\">{thread}</ThreadedComments>"
        )
    });
    (xml, thread)
}

/// 図形の番号の区切り（1024 ずつ。ブックの中で重ならないようにする）。
#[derive(Default)]
pub(super) struct Blocks {
    used: std::collections::HashSet<u32>,
    last: u32,
}

impl Blocks {
    pub(super) fn new(book: &crate::Workbook) -> Blocks {
        let ids = book.sheets.iter().flat_map(|s| &s.extra.vml);
        Blocks {
            used: ids.map(|v| v.0 / 1024).collect(),
            last: 0,
        }
    }

    fn take(&mut self) -> u32 {
        loop {
            self.last += 1;
            if !self.used.contains(&self.last) {
                return self.last;
            }
        }
    }
}

/// VML の全体。`kept` はメモのほかの図形（コントロールなど。元のまま）。
pub(super) fn vml(notes: &Notes, blocks: &mut Blocks, kept: &[&str]) -> String {
    let own = kept.iter().filter_map(|k| super::kept::spid(k));
    let mut used: Vec<u32> = own.map(|id| id / 1024).collect();
    used.sort_unstable();
    used.dedup();
    let mut body = String::new();
    if !notes.is_empty() {
        body.push_str("<v:shapetype id=\"_x0000_t202\" coordsize=\"21600,21600\" o:spt=\"202\" path=\"m,l,21600r21600,l21600,xe\"><v:stroke joinstyle=\"miter\"/><v:path gradientshapeok=\"t\" o:connecttype=\"rect\"/></v:shapetype>");
    }
    for k in kept {
        body.push_str(k);
    }
    let o = &mut body;
    let mut block = 0;
    for (i, (&(row, col), n)) in notes.iter().enumerate() {
        let k = i as u32 % 1023;
        if k == 0 {
            block = blocks.take();
            used.push(block);
        }
        let id = block * 1024 + k + 1;
        let b = place(n, row);
        let (r, c) = (row as i64, i64::from(col));
        let line = |v: (i32, i32), base: i64| ((base + i64::from(v.0)).max(0), v.1);
        let (l, t, rr, bb) = (line(b[0], c), line(b[1], r), line(b[2], c), line(b[3], r));
        let _ = write!(
            o,
            "<v:shape id=\"_x0000_s{id}\" type=\"#_x0000_t202\" style=\"position:absolute;margin-left:80pt;margin-top:2pt;width:108pt;height:60pt;z-index:1;visibility:{}\" fillcolor=\"infoBackground [80]\" strokecolor=\"none [81]\" o:insetmode=\"auto\"><v:fill color2=\"infoBackground [80]\"/><v:shadow color=\"none [81]\" obscured=\"t\"/><v:path o:connecttype=\"none\"/><v:textbox style=\"mso-direction-alt:auto\"><div style=\"text-align:left\"></div></v:textbox><x:ClientData ObjectType=\"Note\"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>{}, {}, {}, {}, {}, {}, {}, {}</x:Anchor><x:AutoFill>False</x:AutoFill><x:Row>{row}</x:Row><x:Column>{col}</x:Column>{}</x:ClientData></v:shape>",
            if n.shown { "visible" } else { "hidden" },
            l.0,
            l.1,
            t.0,
            t.1,
            rr.0,
            rr.1,
            bb.0,
            bb.1,
            if n.shown { "<x:Visible/>" } else { "" }
        );
    }
    let map: Vec<String> = used.iter().map(u32::to_string).collect();
    format!(
        "<xml xmlns:v=\"urn:schemas-microsoft-com:vml\" xmlns:o=\"urn:schemas-microsoft-com:office:office\" xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><o:shapelayout v:ext=\"edit\"><o:idmap v:ext=\"edit\" data=\"{}\"/></o:shapelayout>{body}</xml>",
        map.join(",")
    )
}

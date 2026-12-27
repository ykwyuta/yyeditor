//! 埋め込みオブジェクトの中身（元のファイル）の取り出しと差し替え。

use std::sync::Arc;

use crate::cfb;
use crate::extra::{Control, Extra};
use crate::shape::{Blob, Media, Target};

const NATIVE: &str = "\u{1}Ole10Native";

/// 取り出した中身。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Content {
    /// 元のファイルの名前（フォルダーは含まない。分からなければ `None`）
    pub name: Option<String>,
    /// 拡張子（小文字）
    pub ext: String,
    pub bytes: Vec<u8>,
}

/// 中身がどこにあるか。
enum Place {
    /// 部品そのもの
    Whole,
    /// 複合ファイルの中の、ファイルを包んだストリーム
    Native,
    /// 複合ファイルの中の、名前のあるストリーム
    Stream(&'static str),
}

fn part(c: &Control) -> Option<(usize, &Arc<Blob>)> {
    if !c.ole {
        return None;
    }
    let mut links = c.frag.links.iter().enumerate();
    links.find_map(|(i, l)| match &l.to {
        Target::Part(b) if l.kind.ends_with("/oleObject") || l.kind.ends_with("/package") => {
            Some((i, b))
        }
        _ => None,
    })
}

/// 包んだファイルの、データの位置と名前。
fn native(b: &[u8]) -> Option<(std::ops::Range<usize>, String)> {
    let u32_at = |at: usize| -> Option<usize> {
        let b = b.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    // 全体の長さ・印（2）・見出し・元の名前・0・種類（3）・一時ファイルの名前
    let mut at = 6;
    let mut names = Vec::new();
    for _ in 0..2 {
        let n = b.get(at..)?.iter().position(|c| *c == 0)?;
        names.push(&b[at..at + n]);
        at += n + 1;
    }
    at += 4;
    at = at.checked_add(4)?.checked_add(u32_at(at)?)?;
    let size = u32_at(at)?;
    at += 4;
    let data = at..at.checked_add(size)?;
    b.get(data.clone())?;
    // 後ろに、Unicode の名前（一時ファイル・見出し・元の名前）があれば使う
    let mut wide = Vec::new();
    let mut at = data.end;
    while let Some(n) = u32_at(at).and_then(|n| n.checked_mul(2)) {
        let Some(s) = at.checked_add(4).and_then(|a| b.get(a..a.checked_add(n)?)) else {
            break;
        };
        let w: Vec<u16> = (s.chunks_exact(2))
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        wide.push(String::from_utf16_lossy(&w));
        at += 4 + n;
    }
    let ansi = |b: &[u8]| match std::str::from_utf8(b) {
        Ok(s) => s.to_owned(),
        Err(_) => {
            let (t, _) = yy_encoding::decode_all(yy_encoding::Encoding::Cp932, b, false);
            String::from_utf8_lossy(&t).into_owned()
        }
    };
    let base = |s: &str| -> String {
        let s = s.trim_end_matches('\0');
        s.rsplit(['\\', '/']).next().unwrap_or("").to_owned()
    };
    let mut all = [wide.get(1).cloned(), wide.get(2).cloned()]
        .into_iter()
        .flatten()
        .chain(names.iter().map(|n| ansi(n)));
    let name = all.find(|s| base(s).contains('.')).map(|s| base(&s));
    Some((data, name.unwrap_or_default()))
}

fn ext_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((_, e)) if !e.is_empty() && e.len() <= 16 => e.to_lowercase(),
        _ => String::new(),
    }
}

fn open(b: &Blob) -> Option<(Place, Content)> {
    let whole = |ext: &str| {
        let c = Content {
            name: None,
            ext: ext.into(),
            bytes: b.bytes.clone(),
        };
        (Place::Whole, c)
    };
    if !b.bytes.starts_with(&cfb::MAGIC) {
        return (!b.bytes.is_empty()).then(|| whole(&b.ext.to_lowercase()));
    }
    let f = cfb::File::read(&b.bytes)?;
    if let Some(s) = f.stream(NATIVE) {
        let (at, name) = native(s)?;
        let c = Content {
            ext: ext_of(&name),
            name: Some(name).filter(|n| !n.is_empty()),
            bytes: s[at].to_vec(),
        };
        return Some((Place::Native, c));
    }
    // 古い形式の文書は、複合ファイル全体が 1 つのファイル
    for (stream, ext) in [
        ("WordDocument", "doc"),
        ("Workbook", "xls"),
        ("PowerPoint Document", "ppt"),
        ("VisioDocument", "vsd"),
    ] {
        if f.stream(stream).is_some() {
            return Some(whole(ext));
        }
    }
    for stream in ["Package", "CONTENTS"] {
        let Some(s) = f.stream(stream) else { continue };
        let ext = match s {
            [b'%', b'P', b'D', b'F', ..] => "pdf",
            [b'P', b'K', 3, 4, ..] if stream == "Package" => "zip",
            _ => continue,
        };
        let c = Content {
            name: None,
            ext: ext.into(),
            bytes: s.to_vec(),
        };
        return Some((Place::Stream(stream), c));
    }
    None
}

/// 中身を取り出す。ほかのファイルへのリンクや、決まったアプリだけが読める形なら `None`。
pub fn content(c: &Control) -> Option<Content> {
    open(part(c)?.1).map(|x| x.1)
}

/// 中身を、同じ種類のファイルの `bytes` に替える。見た目の絵は変えない。
pub fn set_content(c: &mut Control, bytes: Vec<u8>) -> bool {
    let Some((i, b)) = part(c) else {
        return false;
    };
    let Some((place, _)) = open(b) else {
        return false;
    };
    let new = match place {
        Place::Whole => {
            if b.bytes.starts_with(&cfb::MAGIC) != bytes.starts_with(&cfb::MAGIC) {
                return false;
            }
            bytes
        }
        _ => {
            let Some(mut f) = cfb::File::read(&b.bytes) else {
                return false;
            };
            let (stream, data) = match place {
                Place::Stream(s) => (s, bytes),
                _ => {
                    let Some(old) = f.stream(NATIVE) else {
                        return false;
                    };
                    let (Some((at, _)), Ok(n)) = (native(old), u32::try_from(bytes.len())) else {
                        return false;
                    };
                    let mut s = old[..at.start - 4].to_vec();
                    s.extend(n.to_le_bytes());
                    s.extend(bytes);
                    s.extend(&old[at.end..]);
                    let all = (s.len() - 4) as u32;
                    s[..4].copy_from_slice(&all.to_le_bytes());
                    (NATIVE, s)
                }
            };
            f.replace(stream, data);
            f.write()
        }
    };
    let blob = Blob {
        name: b.name.clone(),
        ext: b.ext.clone(),
        ctype: b.ctype.clone(),
        links: b.links.clone(),
        bytes: new,
    };
    c.frag.links[i].to = Target::Part(Arc::new(blob));
    true
}

/// シートに見せている絵。アイコンで見せているものは `None`（中身を替えても変わらない）。
pub fn picture(c: &Control) -> Option<&Arc<Media>> {
    if !c.ole || c.frag.xml.contains("DVASPECT_ICON") {
        return None;
    }
    c.frag.links.iter().find_map(|l| match &l.to {
        Target::Media(m) => Some(m),
        _ => None,
    })
}

/// 番号が `id` のオブジェクトの絵を替える（前の版向けの図形の絵も）。
pub fn set_picture(x: &mut Extra, id: u32, new: &Arc<Media>) {
    let own = (x.controls.iter_mut())
        .filter(|c| c.id == id)
        .map(|c| &mut c.frag);
    let old = x.vml.iter_mut().filter(|v| v.0 == id).map(|v| &mut v.1);
    for l in own.chain(old).flat_map(|f| &mut f.links) {
        if let Target::Media(m) = &mut l.to {
            *m = new.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extra::Frag;
    use crate::shape::Link;

    fn control(ext: &str, bytes: Vec<u8>) -> Control {
        let blob = Blob {
            name: "embeddings/oleObject".into(),
            ext: ext.into(),
            ctype: String::new(),
            bytes,
            links: Vec::new(),
        };
        Control {
            id: 1025,
            ole: true,
            frag: Frag {
                xml: "".into(),
                links: vec![Link {
                    kind: "http://x/oleObject".into(),
                    to: Target::Part(Arc::new(blob)),
                }],
            },
        }
    }

    fn packed(name: &str, wide: bool, data: &[u8]) -> Vec<u8> {
        let mut s = vec![0, 0, 0, 0, 2, 0];
        s.extend(name.as_bytes());
        s.push(0);
        s.extend(format!("C:\\a\\{name}\0").as_bytes());
        s.extend([0, 0, 3, 0, 3, 0, 0, 0, b'C', b':', 0]);
        s.extend((data.len() as u32).to_le_bytes());
        s.extend(data);
        if wide {
            for n in ["C:\\t\\x.txt", "メモ.txt", "C:\\a\\メモ.txt"] {
                let w: Vec<u16> = n.encode_utf16().collect();
                s.extend((w.len() as u32).to_le_bytes());
                s.extend(w.iter().flat_map(|c| c.to_le_bytes()));
            }
        }
        let n = (s.len() - 4) as u32;
        s[..4].copy_from_slice(&n.to_le_bytes());
        cfb::File::of(&[("\u{1}CompObj", vec![1; 80]), (NATIVE, s)]).write()
    }

    #[test]
    fn replaces_the_content() {
        for (wide, name) in [(false, "memo.txt"), (true, "メモ.txt")] {
            let mut c = control("bin", packed("memo.txt", wide, b"hello"));
            let old = content(&c).unwrap();
            assert_eq!((old.name.as_deref(), &*old.ext), (Some(name), "txt"));
            assert_eq!(old.bytes, b"hello");
            let new = vec![b'z'; 20_000];
            assert!(set_content(&mut c, new.clone()));
            let now = content(&c).unwrap();
            assert_eq!(now.name.as_deref(), Some(name));
            assert!(now.bytes == new);
        }
        let mut c = control("docx", b"PK\x03\x04old".to_vec());
        assert_eq!(content(&c).unwrap().ext, "docx");
        assert!(set_content(&mut c, b"PK\x03\x04new".to_vec()));
        assert_eq!(content(&c).unwrap().bytes, b"PK\x03\x04new");
        let word = cfb::File::of(&[("WordDocument", vec![5; 5000])]).write();
        let mut c = control("bin", word.clone());
        assert_eq!(content(&c).unwrap().ext, "doc");
        assert!(!set_content(&mut c, b"PK".to_vec()) && set_content(&mut c, word));
        let pdf = cfb::File::of(&[("CONTENTS", b"%PDF-1.7 a".to_vec())]).write();
        let mut c = control("bin", pdf);
        assert!(set_content(&mut c, b"%PDF-1.7 b".to_vec()));
        assert_eq!(content(&c).unwrap().bytes, b"%PDF-1.7 b");
    }

    #[test]
    fn changes_both_pictures() {
        let image = |b: u8| {
            Arc::new(Media {
                ext: "emf".into(),
                bytes: vec![b],
            })
        };
        let link = || Link {
            kind: "image".into(),
            to: Target::Media(image(1)),
        };
        let mut c = control("docx", b"PK".to_vec());
        c.frag.links.push(link());
        let mut x = Extra::default();
        let frag = Frag {
            xml: "".into(),
            links: vec![link()],
        };
        x.vml = vec![(1025, frag.clone()), (1026, frag)];
        x.controls = vec![c];
        set_picture(&mut x, 1025, &image(2));
        let shown = |f: &Frag| match &f.links.last().unwrap().to {
            Target::Media(m) => m.bytes[0],
            _ => 0,
        };
        assert_eq!(picture(&x.controls[0]).unwrap().bytes, [2]);
        assert_eq!((shown(&x.vml[0].1), shown(&x.vml[1].1)), (2, 1));
        assert_eq!(content(&x.controls[0]).unwrap().bytes, b"PK");
        x.controls[0].frag.xml = "<oleObject dvAspect=\"DVASPECT_ICON\"/>".into();
        assert!(picture(&x.controls[0]).is_none());
    }

    #[test]
    fn survives_broken_objects() {
        let good = packed("memo.txt", true, b"hello");
        for n in 0..good.len() {
            let mut b = good.clone();
            b[n] ^= 0xFF;
            let mut c = control("bin", b);
            content(&c);
            set_content(&mut c, b"x".to_vec());
            content(&control("bin", good[..n].to_vec()));
        }
        let mut c = control("bin", b"x".to_vec());
        c.frag.links[0].to = Target::Url {
            target: "C:\\a.docx".into(),
            external: true,
        };
        assert!(content(&c).is_none() && !set_content(&mut c, Vec::new()));
    }
}

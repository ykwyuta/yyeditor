//! `.xls` と `.xlsb` を開く試験。小さなファイルを、ここで組み立てる。

use super::*;
use crate::cfb;

/// `.xls` の記録。
fn rec(id: u16, d: &[u8]) -> Vec<u8> {
    let mut o = id.to_le_bytes().to_vec();
    o.extend((d.len() as u16).to_le_bytes());
    o.extend(d);
    o
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// 番号 `n` の、`.xls` のセルの頭。
fn at(r: u16, c: u16) -> Vec<u8> {
    cat(&[&r.to_le_bytes(), &c.to_le_bytes(), &0u16.to_le_bytes()])
}

const SHEET: &str = "集計";

fn old_book() -> Vec<u8> {
    let start = |kind: u16| {
        let k = kind.to_le_bytes();
        rec(0x809, &cat(&[&[0, 6], &k, &[0; 12]]))
    };
    let name = wide(SHEET);
    // 長い文字列は、`CONTINUE` で字の途中から分かれる
    let long = "あ".repeat(10);
    let sst = cat(&[
        &2u32.to_le_bytes(),
        &2u32.to_le_bytes(),
        &[3, 0, 0],
        b"abc",
        &[10, 0, 1],
        &wide(&long)[..8],
    ]);
    let more = cat(&[&[1], &wide(&long)[8..]]);
    let head = start(5);
    let tail = cat(&[&rec(0xFC, &sst), &rec(0x3C, &more), &rec(0x0A, &[])]);
    let tab = |at: usize| {
        let at = (at as u32).to_le_bytes();
        rec(
            0x85,
            &cat(&[&at, &[0, 0, SHEET.chars().count() as u8, 1], &name]),
        )
    };
    let body = head.len() + tab(0).len() + tail.len();
    // =A1*2
    let code = cat(&[&[0x44, 0, 0, 0, 0xC0], &[0x1E, 2, 0], &[0x05]]);
    let formula = cat(&[
        &at(1, 0),
        &3.0f64.to_le_bytes(),
        &[0; 6],
        &(code.len() as u16).to_le_bytes(),
        &code,
    ]);
    cat(&[
        &head,
        &tab(body),
        &tail,
        &start(0x10),
        &rec(0x203, &cat(&[&at(0, 0), &1.5f64.to_le_bytes()])),
        &rec(0xFD, &cat(&[&at(0, 1), &0u32.to_le_bytes()])),
        &rec(0xFD, &cat(&[&at(0, 2), &1u32.to_le_bytes()])),
        &rec(0x06, &formula),
        &rec(0xE5, &cat(&[&[1, 0], &[2, 0, 3, 0, 0, 0, 1, 0]])),
        &rec(0x0A, &[]),
    ])
}

/// `.xlsb` の記録。
fn bin(id: u32, d: &[u8]) -> Vec<u8> {
    let mut o = Vec::new();
    if id < 128 {
        o.push(id as u8);
    } else {
        o.extend([(id & 0x7F) as u8 | 0x80, (id >> 7) as u8]);
    }
    let mut n = d.len();
    while n > 127 {
        o.push((n & 0x7F) as u8 | 0x80);
        n >>= 7;
    }
    o.push(n as u8);
    o.extend(d);
    o
}

fn long(s: &str) -> Vec<u8> {
    cat(&[&(s.encode_utf16().count() as u32).to_le_bytes(), &wide(s)])
}

fn new_book() -> Vec<(&'static str, Vec<u8>)> {
    const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const P: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let rel = |id: &str, kind: &str, to: &str| {
        format!("<Relationship Id=\"{id}\" Type=\"{R}/{kind}\" Target=\"{to}\"/>")
    };
    let rels = |s: String| format!("<Relationships xmlns=\"{P}\">{s}</Relationships>").into_bytes();
    let cell = |c: u32| cat(&[&c.to_le_bytes(), &[0; 4]]);
    let row = |r: u32| bin(0, &cat(&[&r.to_le_bytes(), &[0; 4], &[0x2C, 1], &[0; 7]]));
    // =A1*2
    let code = cat(&[&[0x44, 0, 0, 0, 0, 0, 0xC0], &[0x1E, 2, 0], &[0x05]]);
    let formula = cat(&[
        &cell(0),
        &3.0f64.to_le_bytes(),
        &[0, 0],
        &(code.len() as u32).to_le_bytes(),
        &code,
        &[0; 4],
    ]);
    let tab = cat(&[&[0; 4], &1u32.to_le_bytes(), &long("rId1"), &long(SHEET)]);
    let sheet = cat(&[
        &bin(129, &[]),
        &bin(145, &[]),
        &row(0),
        &bin(5, &cat(&[&cell(0), &1.5f64.to_le_bytes()])),
        &bin(6, &cat(&[&cell(1), &long("abc")])),
        &bin(7, &cat(&[&cell(2), &0u32.to_le_bytes()])),
        &row(1),
        &bin(9, &formula),
        &bin(146, &[]),
        &bin(177, &1u32.to_le_bytes()),
        &bin(176, &[2u32, 3, 0, 1].map(u32::to_le_bytes).concat()),
        &bin(178, &[]),
        &bin(130, &[]),
    ]);
    let strings = cat(&[
        &bin(159, &[1, 0, 0, 0, 1, 0, 0, 0]),
        &bin(19, &cat(&[&[0], &long(&"あ".repeat(10))])),
        &bin(160, &[]),
    ]);
    vec![
        (
            "_rels/.rels",
            rels(rel("rId1", "officeDocument", "xl/workbook.bin")),
        ),
        (
            "xl/_rels/workbook.bin.rels",
            rels(
                rel("rId1", "worksheet", "worksheets/sheet1.bin")
                    + &rel("rId2", "sharedStrings", "sharedStrings.bin"),
            ),
        ),
        (
            "xl/workbook.bin",
            cat(&[
                &bin(131, &[]),
                &bin(143, &[]),
                &bin(156, &tab),
                &bin(144, &[]),
                &bin(132, &[]),
            ]),
        ),
        ("xl/worksheets/sheet1.bin", sheet),
        ("xl/sharedStrings.bin", strings),
    ]
}

fn zipped(path: &Path, parts: &[(&str, Vec<u8>)]) {
    let mut w = ZipWriter::new(File::create(path).unwrap());
    for (n, b) in parts {
        w.add(n, b).unwrap();
    }
    w.finish().unwrap();
}

fn check(ctx: &Context, path: &Path) {
    let l = open(ctx, path, &mut |_, _| true).unwrap();
    assert!(l.lost.is_empty(), "{:?}", l.lost);
    let s = &l.book.sheets[0];
    assert_eq!(&*s.name, SHEET);
    let v = |r, c| format!("{:?}", s.get(ctx, r, c).unwrap());
    assert_eq!(v(0, 0), "Number(1.5)");
    assert!(v(0, 1).contains("\"abc\""), "{}", v(0, 1));
    assert!(v(0, 2).contains(&"あ".repeat(10)), "{}", v(0, 2));
    assert_eq!(v(1, 0), "Number(3.0)");
    assert_eq!(&*s.formula_at(1, 0).unwrap().text, "=A1*2");
    assert_eq!(s.merges.len(), 1);
}

#[test]
fn opens_xls() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::for_tests();
    let p = dir.path().join("a.xls");
    let f = cfb::File::of(&[("Workbook", old_book())]);
    std::fs::write(&p, f.write()).unwrap();
    check(&ctx, &p);
    // Excel 95 までのものと、パスワードの付いたもの
    let f = cfb::File::of(&[("Book", old_book())]);
    std::fs::write(&p, f.write()).unwrap();
    assert!(open(&ctx, &p, &mut |_, _| true).is_err());
    let mut b = old_book();
    b.splice(20..20, rec(0x2F, &[1; 54]));
    let f = cfb::File::of(&[("Workbook", b)]);
    std::fs::write(&p, f.write()).unwrap();
    let e = open(&ctx, &p, &mut |_, _| true).unwrap_err().to_string();
    assert!(e.contains("パスワード"), "{e}");
}

#[test]
fn opens_xlsb() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::for_tests();
    let p = dir.path().join("a.xlsb");
    zipped(&p, &new_book());
    check(&ctx, &p);
}

/// 1 バイトずつ壊しても・途中で切れても、パニックしない。
#[test]
fn broken_old_books_do_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::for_tests();
    let p = dir.path().join("a.xls");
    let good = old_book();
    let read = |b: Vec<u8>| {
        std::fs::write(&p, cfb::File::of(&[("Workbook", b)]).write()).unwrap();
        let _ = open(&ctx, &p, &mut |_, _| true);
    };
    for i in 0..good.len() {
        let mut b = good.clone();
        b[i] = if i % 2 == 0 { 0xFF } else { b[i] ^ 0x41 };
        read(b);
        read(good[..i].to_vec());
    }
    let parts = new_book();
    let p = dir.path().join("a.xlsb");
    for k in 2..parts.len() {
        for i in 0..parts[k].1.len() {
            let mut q = parts.clone();
            q[k].1[i] ^= 0xFF;
            if i % 3 == 0 {
                q[k].1.truncate(i);
            }
            zipped(&p, &q);
            let _ = open(&ctx, &p, &mut |_, _| true);
        }
    }
}

/// 本物の `.xls`（`YY_DAMAGE_XLS` に `;` で並べる）を壊しても、パニックしない。回数は `YY_DAMAGE_N`。
#[test]
fn damaged_real_old_books_do_not_panic() {
    let Ok(list) = std::env::var("YY_DAMAGE_XLS") else {
        return;
    };
    let times: u64 = std::env::var("YY_DAMAGE_N").map_or(200, |n| n.parse().unwrap());
    let ctx = Context::for_tests();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("d.xls");
    let mut bad = Vec::new();
    for p in list.split(';') {
        let raw = std::fs::read(p).unwrap();
        let file = cfb::File::read(&raw).unwrap();
        let book = file.stream("Workbook").unwrap().to_vec();
        let mut ok = 0;
        for round in 0..times {
            let mut seed = (round + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut next = |n: usize| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 16) as usize % n.max(1)
            };
            // 10 回に 1 回は、入れ物のほうを壊す
            let whole = round % 10 == 9;
            let mut b = if whole { raw.clone() } else { book.clone() };
            for _ in 0..1 + round % 5 {
                let i = next(b.len());
                match next(8) {
                    0 => b[i] = 0xFF,
                    1 => b[i] = 0,
                    2 | 3 => {
                        let v = [0xFFFFu16, 0x8000, 0x7FFF, 1, 0][next(5)].to_le_bytes();
                        let i = i & !1;
                        b[i..].iter_mut().zip(v).for_each(|(a, v)| *a = v);
                    }
                    4 => {
                        let v = [u32::MAX, 0x7FFF_FFFF, 0x1000_0000][next(3)].to_le_bytes();
                        b[i..].iter_mut().zip(v).for_each(|(a, v)| *a = v);
                    }
                    5 if next(6) == 0 => b.truncate(i.max(1)),
                    _ => b[i] = next(256) as u8,
                }
            }
            if !whole {
                let mut f = cfb::File::read(&raw).unwrap();
                assert!(f.replace("Workbook", b));
                b = f.write();
            }
            std::fs::write(&path, b).unwrap();
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                open(&ctx, &path, &mut |_, _| true)
                    .map(|l| super::roundtrip::exercise(&ctx, &mut { l.book }))
                    .is_ok()
            }));
            match run {
                Ok(o) => ok += u32::from(o),
                Err(_) => bad.push(format!("{p} {round} 回目")),
            }
        }
        println!("{p}: {times} 回のうち {ok} 回は開けた");
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

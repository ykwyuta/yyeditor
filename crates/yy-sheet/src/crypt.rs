//! パスワードの付いた `.xlsx`（ECMA-376 の暗号化。MS-OFFCRYPTO）を開く。
//!
//! 開くのに要る AES の復号と SHA だけを持つ。暗号のためのクレートを足すと、yysheet を使うほかのアプリの
//! 依存まで増えるため。暗号化（書き込み）はしない。

use std::io;

use crate::cfb;
use crate::xlsx::xml::Elem;
use crate::xlsx::zip::invalid;

/// 開ける大きさの上限（中身をメモリーに置くため）。
const MAX_FILE: u64 = 1 << 30;
/// 鍵を作る繰り返しの上限（規格の上限）。
const MAX_SPIN: u32 = 10_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    fn of(name: &str) -> Option<Hash> {
        Some(match name.replace('-', "").to_ascii_uppercase().as_str() {
            "SHA1" => Hash::Sha1,
            "SHA256" => Hash::Sha256,
            "SHA384" => Hash::Sha384,
            "SHA512" => Hash::Sha512,
            _ => return None,
        })
    }

    fn run(self, parts: &[&[u8]]) -> Vec<u8> {
        let b = parts.concat();
        match self {
            Hash::Sha1 => sha1(&b),
            Hash::Sha256 => sha256(&b),
            Hash::Sha384 => sha512(&b, SHA384, 48),
            Hash::Sha512 => sha512(&b, SHA512, 64),
        }
    }
}

/// 終わりに長さを付けて、区画の大きさにそろえる。
fn pad(b: &[u8], block: usize) -> Vec<u8> {
    let mut v = b.to_vec();
    v.push(0x80);
    let tail = block / 8;
    while v.len() % block != block - tail {
        v.push(0);
    }
    v.resize(v.len() + tail - 8, 0);
    v.extend((b.len() as u64 * 8).to_be_bytes());
    v
}

fn sha1(b: &[u8]) -> Vec<u8> {
    let mut h = [
        0x6745_2301u32,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    for block in pad(b, 64).chunks_exact(64) {
        let mut w = [0u32; 80];
        for (x, c) in w.iter_mut().zip(block.chunks_exact(4)) {
            *x = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, w) in w.iter().enumerate() {
            let (f, k) = match i {
                0..20 => ((b & c) | (!b & d), 0x5A82_7999),
                20..40 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..60 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*w);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, t);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    h.iter().flat_map(|x| x.to_be_bytes()).collect()
}

const SHA384: [u64; 8] = [
    0xcbbb9d5dc1059ed8,
    0x629a292a367cd507,
    0x9159015a3070dd17,
    0x152fecd8f70e5939,
    0x67332667ffc00b31,
    0x8eb44a8768581511,
    0xdb0c2e0d64f98fa7,
    0x47b5481dbefa4fa4,
];
const SHA512: [u64; 8] = [
    0x6a09e667f3bcc908,
    0xbb67ae8584caa73b,
    0x3c6ef372fe94f82b,
    0xa54ff53a5f1d36f1,
    0x510e527fade682d1,
    0x9b05688c2b3e6c1f,
    0x1f83d9abfb41bd6b,
    0x5be0cd19137e2179,
];

/// SHA-2 の定数（素数の立方根の小数部分の 64 ビット。SHA-256 は、その上の 32 ビット）。
fn cube_roots() -> &'static [u64; 80] {
    static K: std::sync::OnceLock<[u64; 80]> = std::sync::OnceLock::new();
    K.get_or_init(|| {
        let mut out = [0u64; 80];
        let primes = (2u32..).filter(|n| (2..*n).all(|d| n % d != 0));
        for (k, p) in out.iter_mut().zip(primes) {
            // x^3 <= p * 2^192 となる最大の x の、下の 64 ビット
            let mut x = 0u128;
            for bit in (0..67).rev() {
                let y = x | 1 << bit;
                if cube_fits(y, p) {
                    x = y;
                }
            }
            *k = x as u64;
        }
        out
    })
}

/// `y^3 <= p * 2^192` か（`y` は 67 ビットまで）。
fn cube_fits(y: u128, p: u32) -> bool {
    // 32 ビットずつの掛け算
    let limbs = |mut v: u128| -> Vec<u64> {
        let mut o = Vec::new();
        while v > 0 {
            o.push((v & 0xFFFF_FFFF) as u64);
            v >>= 32;
        }
        o
    };
    let mul = |a: &[u64], b: &[u64]| -> Vec<u64> {
        let mut o = vec![0u64; a.len() + b.len() + 1];
        for (i, x) in a.iter().enumerate() {
            let mut carry = 0u64;
            for (j, y) in b.iter().enumerate() {
                let t = o[i + j] + x * y + carry;
                o[i + j] = t & 0xFFFF_FFFF;
                carry = t >> 32;
            }
            o[i + b.len()] += carry;
        }
        o
    };
    let a = limbs(y);
    let mut c = mul(&mul(&a, &a), &a);
    c.resize(12, 0);
    let mut want = [0u64; 12];
    want[6] = u64::from(p);
    c.iter().rev().le(want.iter().rev())
}

fn sha256(b: &[u8]) -> Vec<u8> {
    let mut h: [u32; 8] = SHA512.map(|x| (x >> 32) as u32);
    let key = cube_roots();
    for block in pad(b, 64).chunks_exact(64) {
        let mut w = [0u32; 64];
        for (x, c) in w.iter_mut().zip(block.chunks_exact(4)) {
            *x = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        }
        for i in 16..64 {
            let (x, y) = (w[i - 15], w[i - 2]);
            let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
            let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let [a, b, c, _, e, f, g, last] = v;
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let t1 = last
                .wrapping_add(s1)
                .wrapping_add((e & f) ^ (!e & g))
                .wrapping_add((key[i] >> 32) as u32)
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            v.rotate_right(1);
            v[4] = v[4].wrapping_add(t1);
            v[0] = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip(v) {
            *x = x.wrapping_add(y);
        }
    }
    h.iter().flat_map(|x| x.to_be_bytes()).collect()
}

fn sha512(b: &[u8], mut h: [u64; 8], size: usize) -> Vec<u8> {
    let key = cube_roots();
    for block in pad(b, 128).chunks_exact(128) {
        let mut w = [0u64; 80];
        for (x, c) in w.iter_mut().zip(block.chunks_exact(8)) {
            *x = c.iter().fold(0, |n, b| n << 8 | u64::from(*b));
        }
        for i in 16..80 {
            let (x, y) = (w[i - 15], w[i - 2]);
            let s0 = x.rotate_right(1) ^ x.rotate_right(8) ^ (x >> 7);
            let s1 = y.rotate_right(19) ^ y.rotate_right(61) ^ (y >> 6);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..80 {
            let [a, b, c, _, e, f, g, last] = v;
            let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let t1 = last
                .wrapping_add(s1)
                .wrapping_add((e & f) ^ (!e & g))
                .wrapping_add(key[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            v.rotate_right(1);
            v[4] = v[4].wrapping_add(t1);
            v[0] = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip(v) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out: Vec<u8> = h.iter().flat_map(|x| x.to_be_bytes()).collect();
    out.truncate(size);
    out
}

/// GF(2^8) の掛け算。
fn mul(mut a: u8, mut b: u8) -> u8 {
    let mut o = 0;
    while b > 0 {
        if b & 1 == 1 {
            o ^= a;
        }
        a = (a << 1) ^ if a & 0x80 == 0 { 0 } else { 0x1B };
        b >>= 1;
    }
    o
}

struct Tables {
    back: [u8; 256],
    sub: [u8; 256],
    /// 逆の代入と列の混ぜ合わせをまとめた表
    mix: [u32; 256],
}

fn tables() -> &'static Tables {
    static T: std::sync::OnceLock<Tables> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = Tables {
            back: [0; 256],
            sub: [0; 256],
            mix: [0; 256],
        };
        for i in 0..=255u8 {
            let inv = (1..=255u8).find(|j| mul(i, *j) == 1).unwrap_or(0);
            let s = (1..5).fold(inv, |n, k| n ^ inv.rotate_left(k)) ^ 0x63;
            t.sub[usize::from(i)] = s;
            t.back[usize::from(s)] = i;
        }
        for i in 0..256 {
            let x = t.back[i];
            t.mix[i] = u32::from_be_bytes([mul(x, 14), mul(x, 9), mul(x, 13), mul(x, 11)]);
        }
        t
    })
}

/// AES の復号。
struct Aes {
    keys: Vec<[u32; 4]>,
}

impl Aes {
    /// 鍵（16・24・32 バイト）。
    fn new(key: &[u8]) -> Aes {
        let t = tables();
        let sub = |w: u32| u32::from_be_bytes(w.to_be_bytes().map(|b| t.sub[usize::from(b)]));
        let n = key.len() / 4;
        let mut w: Vec<u32> = key
            .chunks_exact(4)
            .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        let rounds = n + 6;
        let mut rc = 1u8;
        for i in n..4 * (rounds + 1) {
            let mut x = w[i - 1];
            if i % n == 0 {
                x = sub(x.rotate_left(8)) ^ u32::from(rc) << 24;
                rc = mul(rc, 2);
            } else if n > 6 && i % n == 4 {
                x = sub(x);
            }
            w.push(w[i - n] ^ x);
        }
        let mut keys: Vec<[u32; 4]> = w
            .chunks_exact(4)
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect();
        // 途中の鍵は、列の混ぜ合わせを逆にしておく
        for k in &mut keys[1..rounds] {
            for w in k {
                let b = w.to_be_bytes().map(|b| usize::from(t.sub[usize::from(b)]));
                *w = t.mix[b[0]]
                    ^ t.mix[b[1]].rotate_right(8)
                    ^ t.mix[b[2]].rotate_right(16)
                    ^ t.mix[b[3]].rotate_right(24);
            }
        }
        Aes { keys }
    }

    fn block(&self, b: &mut [u8]) {
        let t = tables();
        let last = self.keys.len() - 1;
        let mut s = [0u32; 4];
        for (i, x) in s.iter_mut().enumerate() {
            let c = &b[i * 4..i * 4 + 4];
            *x = u32::from_be_bytes([c[0], c[1], c[2], c[3]]) ^ self.keys[last][i];
        }
        let at = |s: &[u32; 4], i: usize, k: usize| -> usize {
            (s[(i + 4 - k) % 4] >> (24 - 8 * k) & 0xFF) as usize
        };
        for r in (1..last).rev() {
            let mut n = [0u32; 4];
            for (i, x) in n.iter_mut().enumerate() {
                *x = t.mix[at(&s, i, 0)]
                    ^ t.mix[at(&s, i, 1)].rotate_right(8)
                    ^ t.mix[at(&s, i, 2)].rotate_right(16)
                    ^ t.mix[at(&s, i, 3)].rotate_right(24)
                    ^ self.keys[r][i];
            }
            s = n;
        }
        for i in 0..4 {
            let w = u32::from_be_bytes([0, 1, 2, 3].map(|k| t.back[at(&s, i, k)]));
            b[i * 4..i * 4 + 4].copy_from_slice(&(w ^ self.keys[0][i]).to_be_bytes());
        }
    }

    /// CBC（`iv` があるとき）か ECB で復号する。端数は捨てる。
    fn decrypt(&self, b: &[u8], iv: Option<&[u8]>) -> Vec<u8> {
        let mut out = b[..b.len() / 16 * 16].to_vec();
        for i in (0..out.len()).step_by(16).rev() {
            self.block(&mut out[i..i + 16]);
            let Some(iv) = iv else { continue };
            for k in 0..16 {
                out[i + k] ^= if i == 0 { iv[k] } else { b[i - 16 + k] };
            }
        }
        out
    }
}

/// 足りない分を `0x36` で埋めて、長さをそろえる。
fn fit(mut b: Vec<u8>, n: usize) -> Vec<u8> {
    b.resize(n, 0x36);
    b
}

fn base64(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut n, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        n = n << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
            n &= (1 << bits) - 1;
        }
    }
    out
}

/// パスワードが要る（`true` なら、渡したものが違う）。
#[derive(Debug)]
pub(crate) struct Locked(pub(crate) bool);

impl std::fmt::Display for Locked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0 {
            "パスワードが違います"
        } else {
            "パスワードの付いたファイルです"
        })
    }
}

impl std::error::Error for Locked {}

fn wrong() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, Locked(true))
}

fn broken() -> io::Error {
    invalid("ファイルが壊れています（暗号化の設定が読めません）")
}

fn unknown() -> io::Error {
    invalid("対応していない方式で暗号化されたファイルです")
}

fn u32_at(b: &[u8], at: usize) -> io::Result<u32> {
    let b = b.get(at..at + 4).ok_or_else(broken)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// パスワードの付いたファイルか。
pub(crate) fn is_locked(f: &cfb::File) -> bool {
    f.stream("EncryptionInfo").is_some() && f.stream("EncryptedPackage").is_some()
}

/// 開ける大きさか。
pub(crate) fn check_size(len: u64) -> io::Result<()> {
    if len > MAX_FILE {
        return Err(invalid("この形式のファイルとしては大きすぎます"));
    }
    Ok(())
}

/// 復号した `.xlsx`。パスワードがない・違うときは `PermissionDenied`。
pub(crate) fn unlock(f: &cfb::File, password: Option<&str>) -> io::Result<Vec<u8>> {
    let (Some(info), Some(body)) = (f.stream("EncryptionInfo"), f.stream("EncryptedPackage"))
    else {
        return Err(broken());
    };
    let Some(password) = password else {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            Locked(false),
        ));
    };
    let word: Vec<u8> = password.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let size = u32_at(body, 0)? as usize | (u32_at(body, 4)? as usize) << 32;
    let body = &body[8..];
    if size > body.len() {
        return Err(broken());
    }
    let version = u32_at(info, 0)?;
    let mut out = if version == 0x0004_0004 {
        agile(&info[8.min(info.len())..], body, &word)?
    } else if version >> 16 == 2 && matches!(version & 0xFFFF, 2..=4) {
        standard(info, body, &word)?
    } else {
        return Err(unknown());
    };
    out.truncate(size);
    Ok(out)
}

/// Excel 2007 の方式。
fn standard(info: &[u8], body: &[u8], word: &[u8]) -> io::Result<Vec<u8>> {
    let n = u32_at(info, 8)? as usize;
    let (algorithm, bits) = (u32_at(info, 20)?, u32_at(info, 28)? as usize);
    if !matches!(
        (algorithm, bits),
        (0x660E, 128) | (0x660F, 192) | (0x6610, 256)
    ) {
        return Err(unknown());
    }
    let v = info.get(12usize.saturating_add(n)..).ok_or_else(broken)?;
    if v.len() < 72 {
        return Err(broken());
    }
    let (salt, check, hash) = (&v[4..20], &v[20..36], &v[40..72]);
    let mut h = sha1(&[salt, word].concat());
    for i in 0..50_000u32 {
        h = sha1(&[&i.to_le_bytes()[..], &h].concat());
    }
    h = sha1(&[&h[..], &[0; 4]].concat());
    let half = |fill: u8| {
        let mut b = [fill; 64];
        b.iter_mut().zip(&h).for_each(|(b, h)| *b ^= h);
        sha1(&b)
    };
    let key = [half(0x36), half(0x5C)].concat();
    let aes = Aes::new(&key[..bits / 8]);
    if sha1(&aes.decrypt(check, None)) != aes.decrypt(hash, None)[..20] {
        return Err(wrong());
    }
    Ok(aes.decrypt(body, None))
}

/// 方式の設定（`keyData`・`encryptedKey`）。
struct Suite {
    salt: Vec<u8>,
    block: usize,
    key: usize,
    hash: Hash,
    size: usize,
}

impl Suite {
    fn of(e: &Elem) -> io::Result<Suite> {
        let num = |n: &str| e.tag().num::<usize>(n).ok_or_else(broken);
        let s = Suite {
            salt: base64(&e.str("saltValue")),
            block: num("blockSize")?,
            key: num("keyBits")? / 8,
            hash: Hash::of(&e.str("hashAlgorithm")).ok_or_else(unknown)?,
            size: num("hashSize")?,
        };
        let aes = e.str("cipherAlgorithm") == "AES" && e.str("cipherChaining") == "ChainingModeCBC";
        if !aes || s.block != 16 || !matches!(s.key, 16 | 24 | 32) || s.size > 64 {
            return Err(unknown());
        }
        Ok(s)
    }
}

/// Excel 2010 からの方式。
fn agile(xml: &[u8], body: &[u8], word: &[u8]) -> io::Result<Vec<u8>> {
    let root = Elem::parse(xml).map_err(|_| broken())?;
    let data = Suite::of(root.kid("keyData").ok_or_else(broken)?)?;
    let keys = root.kid("keyEncryptors").ok_or_else(broken)?;
    let e = (keys.kids.iter())
        .find_map(|k| {
            k.kid("encryptedKey")
                .filter(|e| !e.str("spinCount").is_empty())
        })
        .ok_or_else(unknown)?;
    let own = Suite::of(e)?;
    let spin: u32 = e.tag().num("spinCount").ok_or_else(broken)?;
    if spin > MAX_SPIN {
        return Err(broken());
    }
    let mut h = own.hash.run(&[&own.salt, word]);
    for i in 0..spin {
        h = own.hash.run(&[&i.to_le_bytes(), &h]);
    }
    let iv = fit(own.salt.clone(), own.block);
    let open = |name: &str, block: [u8; 8]| {
        let key = fit(own.hash.run(&[&h, &block]), own.key);
        Aes::new(&key).decrypt(&base64(&e.str(name)), Some(&iv))
    };
    let input = open(
        "encryptedVerifierHashInput",
        [0xfe, 0xa7, 0xd2, 0x76, 0x3b, 0x4b, 0x9e, 0x79],
    );
    let want = open(
        "encryptedVerifierHashValue",
        [0xd7, 0xaa, 0x0f, 0x6d, 0x30, 0x61, 0x34, 0x4e],
    );
    let got = own.hash.run(&[&input]);
    if input.is_empty() || want.len() < got.len() || want[..got.len()] != got[..] {
        return Err(wrong());
    }
    let key = open(
        "encryptedKeyValue",
        [0x14, 0x6e, 0x0b, 0xe7, 0xab, 0xac, 0xd0, 0xd6],
    );
    let key = key.get(..data.key).ok_or_else(broken)?;
    let aes = Aes::new(key);
    let mut out = Vec::with_capacity(body.len());
    for (i, part) in body.chunks(4096).enumerate() {
        let iv = data.hash.run(&[&data.salt, &(i as u32).to_le_bytes()]);
        out.extend(aes.decrypt(part, Some(&fit(iv, data.block))));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// FIPS 180-4 の例。
    #[test]
    fn hashes_match_the_standard() {
        assert_eq!(
            hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&Hash::Sha384.run(&[b"abc"])),
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7"
        );
        assert_eq!(
            hex(&Hash::Sha512.run(&[b"a", b"bc"])),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        // 区画の境目
        let long = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(hex(&sha1(long)), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
        assert_eq!(
            hex(&sha256(long)),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    /// FIPS 197 の例。
    #[test]
    fn aes_matches_the_standard() {
        let plain = "00112233445566778899aabbccddeeff";
        let bytes = |s: &str| -> Vec<u8> {
            (0..s.len() / 2)
                .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap())
                .collect()
        };
        for (n, c) in [
            (16, "69c4e0d86a7b0430d8cdb78070b4c55a"),
            (24, "dda97ca4864cdfe06eaf70a0ec0d7191"),
            (32, "8ea2b7ca516745bfeafc49904b496089"),
        ] {
            let key: Vec<u8> = (0..n).collect();
            assert_eq!(hex(&Aes::new(&key).decrypt(&bytes(c), None)), plain, "{n}");
        }
    }

    /// 試験のための、素朴な AES の暗号化（ECB）。
    fn encrypt(key: &[u8], b: &[u8]) -> Vec<u8> {
        let t = tables();
        let aes = Aes::new(key);
        let last = aes.keys.len() - 1;
        // 途中の鍵は、列の混ぜ合わせを逆にしてあるので戻す
        let mix = |w: u32| {
            let b = w.to_be_bytes();
            let m =
                |i: usize| mul(b[i], 2) ^ mul(b[(i + 1) % 4], 3) ^ b[(i + 2) % 4] ^ b[(i + 3) % 4];
            u32::from_be_bytes([m(0), m(1), m(2), m(3)])
        };
        let key = |r: usize, i: usize| match r {
            0 => aes.keys[0][i],
            r if r == last => aes.keys[r][i],
            r => mix(aes.keys[r][i]),
        };
        let mut out = Vec::new();
        for c in b.chunks_exact(16) {
            let mut s: Vec<u32> = (0..4)
                .map(|i| u32::from_be_bytes(c[i * 4..i * 4 + 4].try_into().unwrap()) ^ key(0, i))
                .collect();
            for r in 1..=last {
                s = (0..4)
                    .map(|i| {
                        let w =
                            [0, 1, 2, 3].map(|k| t.sub[s[(i + k) % 4].to_be_bytes()[k] as usize]);
                        let w = u32::from_be_bytes(w);
                        (if r == last { w } else { mix(w) }) ^ key(r, i)
                    })
                    .collect();
            }
            out.extend(s.iter().flat_map(|w| w.to_be_bytes()));
        }
        out
    }

    /// Excel 2007 の方式（今の Excel では作れないので、規格の手順で作る）。
    #[test]
    fn opens_the_2007_way() {
        let key: Vec<u8> = (0..16).collect();
        let plain: Vec<u8> = (0..=255).collect();
        assert_eq!(Aes::new(&key).decrypt(&encrypt(&key, &plain), None), plain);

        let word: Vec<u8> = "鍵x".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let salt = [7u8; 16];
        let mut h = sha1(&[&salt[..], &word].concat());
        for i in 0..50_000u32 {
            h = sha1(&[&i.to_le_bytes()[..], &h].concat());
        }
        h = sha1(&[&h[..], &[0; 4]].concat());
        h.resize(64, 0);
        let k: Vec<u8> = h.iter().map(|b| b ^ 0x36).collect();
        let key = &sha1(&k)[..16];
        let check = [9u8; 16];
        let mut hash = sha1(&check);
        hash.resize(32, 0);
        let word = |n: u32| n.to_le_bytes();
        let info = [
            &word(0x0002_0003)[..],
            &word(0x24),
            &word(34),
            &word(0x24),
            &word(0),
            &word(0x660E),
            &word(0x8004),
            &word(128),
            &word(0x18),
            &[0; 10],
            &word(16),
            &salt,
            &encrypt(key, &check),
            &word(20),
            &encrypt(key, &hash),
        ]
        .concat();
        let body = encrypt(key, &plain);
        let pass: Vec<u8> = "鍵x".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(standard(&info, &body, &pass).unwrap(), plain);
        assert!(standard(&info, &body, b"x\0").is_err());
        // 途中で切れていても、パニックしない
        for n in 0..info.len() {
            assert!(standard(&info[..n], &body, &pass).is_err());
        }
    }

    /// Excel が作ったファイル（`YY_LOCKED`。パスワードは `ab鍵1`）。
    #[test]
    fn opens_locked_books() {
        let Ok(p) = std::env::var("YY_LOCKED") else {
            return;
        };
        let ctx = crate::Context::for_tests();
        let open = |w: Option<&str>| {
            crate::xlsx::open_with(&ctx, std::path::Path::new(&p), w, &mut |_, _| true)
        };
        for (w, bad) in [(None, false), (Some("ab"), true)] {
            let e = open(w).err().unwrap();
            assert_eq!(crate::xlsx::wants_password(&e), Some(bad));
        }
        let l = open(Some("ab鍵1")).unwrap();
        println!("{:?} {}", l.lost, l.book.sheets.len());
    }
}

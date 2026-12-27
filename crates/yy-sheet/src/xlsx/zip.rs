//! `.xlsx` の入れ物（ZIP）の読み書き。
//!
//! 読む側は信頼できないファイルを相手にする: 中央ディレクトリだけを信じ、項目の数・展開した大きさ・
//! 圧縮率に上限を設け、CRC を確かめる。展開は少しずつ行い、全体をメモリに置かない。

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;

/// 項目の数の上限。
const MAX_ENTRIES: u64 = 65_535;
/// 1 つの項目の、展開した大きさの上限。
const MAX_ENTRY: u64 = 16 << 30;
/// すべての項目の、展開した大きさの合計の上限。
const MAX_TOTAL: u64 = 32 << 30;
/// 圧縮率の上限（これを超えて膨らむのは壊れた・悪意のあるファイル。Excel の XML は大きくても 100 倍ほど）。
const MAX_RATIO: u64 = 600;
/// 圧縮率を調べ始める大きさ。
const RATIO_FROM: u64 = 32 << 20;

pub(crate) fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

fn broken() -> io::Error {
    invalid("ファイルが壊れています（ZIP の形式が正しくありません）")
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    method: u16,
    crc: u32,
    packed: u64,
    size: u64,
    offset: u64,
    encrypted: bool,
}

/// 読むもと（ファイルか、メモリーの中の中身）。
pub(crate) trait Source: Read + Seek + Send {}
impl<T: Read + Seek + Send> Source for T {}
type Shared = Arc<Mutex<Box<dyn Source>>>;

/// ほかの形式から XML に直しながら読むもの。
pub(crate) trait Made: Read + Send {
    /// もとのデータを読んだ量。
    fn consumed(&self) -> u64;
}

/// 直した中身。
#[derive(Clone)]
pub(crate) enum Swap {
    Bytes(Arc<[u8]>),
    Stream(
        Arc<dyn Fn() -> io::Result<Box<dyn Made>> + Send + Sync>,
        u64,
    ),
}

struct Whole(io::Cursor<Arc<[u8]>>);

impl Read for Whole {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Made for Whole {
    fn consumed(&self) -> u64 {
        self.0.position()
    }
}

/// 読む ZIP。
pub(crate) struct Zip {
    file: Shared,
    len: u64,
    /// 名前（小文字・`/` 区切り）→ 項目
    entries: HashMap<String, Entry>,
    /// XML に直した部品（ZIP の中のものより先に使う）
    swaps: HashMap<String, Swap>,
    /// これまでに展開した大きさ
    total: Arc<Mutex<u64>>,
}

fn u16_at(b: &[u8], i: usize) -> io::Result<u16> {
    b.get(i..i + 2)
        .map(|x| u16::from_le_bytes([x[0], x[1]]))
        .ok_or_else(broken)
}

fn u32_at(b: &[u8], i: usize) -> io::Result<u32> {
    b.get(i..i + 4)
        .and_then(|x| x.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(broken)
}

fn u64_at(b: &[u8], i: usize) -> io::Result<u64> {
    b.get(i..i + 8)
        .and_then(|x| x.try_into().ok())
        .map(u64::from_le_bytes)
        .ok_or_else(broken)
}

fn read_at(file: &Mutex<Box<dyn Source>>, offset: u64, n: usize) -> io::Result<Vec<u8>> {
    let mut f = file.lock().unwrap();
    f.seek(SeekFrom::Start(offset))?;
    let mut b = vec![0; n];
    f.read_exact(&mut b).map_err(|e| {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            broken()
        } else {
            e
        }
    })?;
    Ok(b)
}

fn key(name: &str) -> String {
    name.replace('\\', "/")
        .trim_start_matches('/')
        .to_lowercase()
}

impl Zip {
    pub(crate) fn open(file: File) -> io::Result<Zip> {
        let len = file.metadata()?.len();
        Zip::of(Box::new(file), len)
    }

    /// ZIP の形をしていないファイルから作ったもの（中身は [`Zip::swap`] で足す）。
    pub(crate) fn made() -> Zip {
        Zip {
            file: Arc::new(Mutex::new(Box::new(io::empty()))),
            len: 0,
            entries: HashMap::new(),
            swaps: HashMap::new(),
            total: Arc::default(),
        }
    }

    /// 直した中身を持たない、同じファイルの入れ物。
    pub(crate) fn plain(&self) -> Zip {
        Zip {
            file: self.file.clone(),
            len: self.len,
            entries: self.entries.clone(),
            swaps: HashMap::new(),
            total: self.total.clone(),
        }
    }

    pub(crate) fn swap(&mut self, name: &str, with: Swap) {
        self.swaps.insert(key(name), with);
    }

    pub(crate) fn of(file: Box<dyn Source>, len: u64) -> io::Result<Zip> {
        let file = Mutex::new(file);
        // 末尾の記録（後ろに最大 64 KB の注釈が付く）
        let tail_len = len.min(65_557);
        let tail = read_at(&file, len - tail_len, tail_len as usize)?;
        let end = (0..tail.len().saturating_sub(21))
            .rev()
            .find(|&i| tail[i..].starts_with(b"PK\x05\x06"))
            .ok_or_else(|| invalid("Excel のファイル（.xlsx）ではないか、途中で切れています"))?;
        let mut count = u64::from(u16_at(&tail, end + 10)?);
        let mut size = u64::from(u32_at(&tail, end + 12)?);
        let mut offset = u64::from(u32_at(&tail, end + 16)?);
        if count == 0xFFFF || size == 0xFFFF_FFFF || offset == 0xFFFF_FFFF {
            // ZIP64
            let at = len - tail_len + end as u64;
            if let Some(loc) = at.checked_sub(20) {
                let l = read_at(&file, loc, 20)?;
                if l.starts_with(b"PK\x06\x07") {
                    let e = read_at(&file, u64_at(&l, 8)?, 56)?;
                    if !e.starts_with(b"PK\x06\x06") {
                        return Err(broken());
                    }
                    count = u64_at(&e, 32)?;
                    size = u64_at(&e, 40)?;
                    offset = u64_at(&e, 48)?;
                }
            }
        }
        if count > MAX_ENTRIES || size > 64 << 20 || offset.saturating_add(size) > len {
            return Err(broken());
        }
        let dir = read_at(&file, offset, size as usize)?;
        let mut entries = HashMap::new();
        let mut i = 0;
        for _ in 0..count {
            if !dir.get(i..).is_some_and(|d| d.starts_with(b"PK\x01\x02")) {
                return Err(broken());
            }
            let flags = u16_at(&dir, i + 8)?;
            let (n, x, c) = (
                usize::from(u16_at(&dir, i + 28)?),
                usize::from(u16_at(&dir, i + 30)?),
                usize::from(u16_at(&dir, i + 32)?),
            );
            let name = dir.get(i + 46..i + 46 + n).ok_or_else(broken)?;
            let mut e = Entry {
                method: u16_at(&dir, i + 10)?,
                crc: u32_at(&dir, i + 16)?,
                packed: u64::from(u32_at(&dir, i + 20)?),
                size: u64::from(u32_at(&dir, i + 24)?),
                offset: u64::from(u32_at(&dir, i + 42)?),
                encrypted: flags & 1 != 0,
            };
            // ZIP64 の追加の項目
            let extra = dir.get(i + 46 + n..i + 46 + n + x).ok_or_else(broken)?;
            let mut k = 0;
            while k + 4 <= extra.len() {
                let (id, m) = (u16_at(extra, k)?, usize::from(u16_at(extra, k + 2)?));
                let body = extra.get(k + 4..k + 4 + m).ok_or_else(broken)?;
                if id == 1 {
                    let mut p = 0;
                    for f in [&mut e.size, &mut e.packed, &mut e.offset] {
                        if *f == 0xFFFF_FFFF {
                            *f = u64_at(body, p)?;
                            p += 8;
                        }
                    }
                }
                k += 4 + m;
            }
            entries.insert(key(&String::from_utf8_lossy(name)), e);
            i += 46 + n + x + c;
        }
        Ok(Zip {
            file: Arc::new(file),
            len,
            entries,
            swaps: HashMap::new(),
            total: Arc::default(),
        })
    }

    /// 部品の名前（小文字）の一覧。
    pub(crate) fn names(&self) -> Vec<String> {
        let mut all: Vec<String> = self.entries.keys().cloned().collect();
        all.sort();
        all
    }

    pub(crate) fn has(&self, name: &str) -> bool {
        let k = key(name);
        self.swaps.contains_key(&k) || self.entries.contains_key(&k)
    }

    /// 圧縮した大きさ（進みの計算用）。
    pub(crate) fn packed(&self, name: &str) -> u64 {
        let k = key(name);
        match self.swaps.get(&k) {
            Some(Swap::Bytes(b)) => b.len() as u64,
            Some(Swap::Stream(_, n)) => *n,
            None => self.entries.get(&k).map_or(0, |e| e.packed),
        }
    }

    /// 項目を少しずつ読む。なければ `None`。
    pub(crate) fn stream(&self, name: &str) -> io::Result<Option<EntryReader>> {
        let Some(s) = self.swaps.get(&key(name)) else {
            return self.raw(name);
        };
        let made: Box<dyn Made> = match s {
            Swap::Bytes(b) => Box::new(Whole(io::Cursor::new(b.clone()))),
            Swap::Stream(f, _) => f()?,
        };
        Ok(Some(EntryReader {
            inner: Inner::Made(made),
            crc: crc32fast::Hasher::new(),
            want: 0,
            packed: 0,
            out: 0,
            total: self.total.clone(),
            done: false,
        }))
    }

    /// ZIP の中の項目（直した中身があっても、もとのほう）。
    pub(crate) fn raw(&self, name: &str) -> io::Result<Option<EntryReader>> {
        let Some(e) = self.entries.get(&key(name)) else {
            return Ok(None);
        };
        if e.encrypted {
            return Err(invalid("暗号化されたファイルは開けません"));
        }
        let h = read_at(&self.file, e.offset, 30)?;
        if !h.starts_with(b"PK\x03\x04") {
            return Err(broken());
        }
        let start = e.offset + 30 + u64::from(u16_at(&h, 26)?) + u64::from(u16_at(&h, 28)?);
        if start.saturating_add(e.packed) > self.len {
            return Err(broken());
        }
        let raw = Raw {
            file: self.file.clone(),
            pos: start,
            end: start + e.packed,
        };
        let raw = io::BufReader::with_capacity(64 << 10, raw);
        let inner = match e.method {
            0 => Inner::Stored(raw),
            8 => Inner::Deflate(Box::new(DeflateDecoder::new(raw))),
            _ => return Err(invalid("対応していない圧縮方式のファイルです")),
        };
        Ok(Some(EntryReader {
            inner,
            crc: crc32fast::Hasher::new(),
            want: e.crc,
            packed: e.packed,
            out: 0,
            total: self.total.clone(),
            done: false,
        }))
    }

    /// 小さい項目（`limit` まで）をすべて読む。なければ `None`。
    pub(crate) fn read(&self, name: &str, limit: u64) -> io::Result<Option<Vec<u8>>> {
        let Some(mut r) = self.stream(name)? else {
            return Ok(None);
        };
        let mut out = Vec::new();
        (&mut r).take(limit + 1).read_to_end(&mut out)?;
        if out.len() as u64 > limit {
            return Err(invalid(format!("ファイルの中の {name} が大きすぎます")));
        }
        Ok(Some(out))
    }
}

/// 圧縮されたままのデータ。
struct Raw {
    file: Shared,
    pos: u64,
    end: u64,
}

impl Read for Raw {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = (self.end - self.pos).min(buf.len() as u64) as usize;
        if n == 0 {
            return Ok(0);
        }
        let mut f = self.file.lock().unwrap();
        f.seek(SeekFrom::Start(self.pos))?;
        let k = f.read(&mut buf[..n])?;
        self.pos += k as u64;
        Ok(k)
    }
}

enum Inner {
    Stored(io::BufReader<Raw>),
    Deflate(Box<DeflateDecoder<io::BufReader<Raw>>>),
    Made(Box<dyn Made>),
}

/// 展開しながら読む項目。
pub(crate) struct EntryReader {
    inner: Inner,
    crc: crc32fast::Hasher,
    want: u32,
    packed: u64,
    out: u64,
    total: Arc<Mutex<u64>>,
    done: bool,
}

impl EntryReader {
    /// これまでに読んだ、圧縮した側の大きさ。
    pub(crate) fn consumed(&self) -> u64 {
        match &self.inner {
            Inner::Stored(_) => self.out,
            Inner::Deflate(d) => d.total_in(),
            Inner::Made(m) => m.consumed(),
        }
    }
}

impl Read for EntryReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.done || buf.is_empty() {
            return Ok(0);
        }
        let n = match &mut self.inner {
            Inner::Stored(r) => r.read(buf),
            Inner::Deflate(r) => r.read(buf),
            Inner::Made(r) => r.read(buf),
        }
        .map_err(|e| match e.kind() {
            io::ErrorKind::InvalidInput
            | io::ErrorKind::InvalidData
            | io::ErrorKind::UnexpectedEof => {
                invalid("ファイルが壊れています（圧縮データを展開できません）")
            }
            _ => e,
        })?;
        if n == 0 {
            self.done = true;
            let crc = std::mem::take(&mut self.crc).finalize();
            if crc != self.want && !matches!(self.inner, Inner::Made(_)) {
                return Err(invalid("ファイルが壊れています（CRC が合いません）"));
            }
            return Ok(0);
        }
        self.crc.update(&buf[..n]);
        self.out += n as u64;
        let total = {
            let mut t = self.total.lock().unwrap();
            *t += n as u64;
            *t
        };
        let made = matches!(self.inner, Inner::Made(_));
        let ratio = !made && self.out > RATIO_FROM && self.out / self.packed.max(1) > MAX_RATIO;
        if self.out > MAX_ENTRY || total > MAX_TOTAL || ratio {
            return Err(invalid(
                "展開した大きさが大きすぎるため、読み込みを中止しました（壊れたファイルか、不正なファイルのおそれがあります）",
            ));
        }
        Ok(n)
    }
}

// ---- 書く ------------------------------------------------------------------------------

struct Written {
    name: String,
    crc: u32,
    packed: u32,
    size: u32,
    offset: u32,
}

/// 書く ZIP。
pub(crate) struct ZipWriter {
    file: io::BufWriter<File>,
    entries: Vec<Written>,
}

/// 1980-01-01 00:00（作成日時は入れない）。
const DOS_DATE: u16 = 0x0021;

fn too_big() -> io::Error {
    io::Error::other(
        "Excel のファイルに書ける大きさ（4 GB）を超えます。シートを分けるか、.yys・CSV で保存してください",
    )
}

/// 書いている途中の項目。
pub(crate) struct EntryWriter<'a> {
    enc: DeflateEncoder<CountWriter<'a>>,
    crc: crc32fast::Hasher,
    size: u64,
}

struct CountWriter<'a> {
    file: &'a mut io::BufWriter<File>,
    n: u64,
}

impl Write for CountWriter<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let k = self.file.write(b)?;
        self.n += k as u64;
        Ok(k)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Write for EntryWriter<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.enc.write_all(b)?;
        self.crc.update(b);
        self.size += b.len() as u64;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 本文を圧縮して書く（CRC・圧縮した大きさ・元の大きさ）。
fn pack(
    file: &mut io::BufWriter<File>,
    f: impl FnOnce(&mut EntryWriter<'_>) -> io::Result<()>,
) -> io::Result<(u32, u32, u32)> {
    let mut w = EntryWriter {
        enc: DeflateEncoder::new(CountWriter { file, n: 0 }, flate2::Compression::new(4)),
        crc: crc32fast::Hasher::new(),
        size: 0,
    };
    f(&mut w)?;
    let EntryWriter { enc, crc, size } = w;
    let packed = enc.finish()?.n;
    Ok((
        crc.finalize(),
        u32::try_from(packed).map_err(|_| too_big())?,
        u32::try_from(size).map_err(|_| too_big())?,
    ))
}

impl ZipWriter {
    pub(crate) fn new(file: File) -> ZipWriter {
        ZipWriter {
            file: io::BufWriter::with_capacity(1 << 20, file),
            entries: Vec::new(),
        }
    }

    fn header(w: &mut Vec<u8>, e: &Written) {
        for x in [20u16, 0x0800, 8, 0, DOS_DATE] {
            w.extend(x.to_le_bytes());
        }
        for x in [e.crc, e.packed, e.size] {
            w.extend(x.to_le_bytes());
        }
        w.extend((e.name.len() as u16).to_le_bytes());
        w.extend(0u16.to_le_bytes());
    }

    /// 項目を書く（本文は `f` が書く）。
    pub(crate) fn entry(
        &mut self,
        name: &str,
        f: impl FnOnce(&mut EntryWriter<'_>) -> io::Result<()>,
    ) -> io::Result<()> {
        let offset = self.file.stream_position()?;
        let mut e = Written {
            name: name.to_owned(),
            crc: 0,
            packed: 0,
            size: 0,
            offset: u32::try_from(offset).map_err(|_| too_big())?,
        };
        let mut h = b"PK\x03\x04".to_vec();
        ZipWriter::header(&mut h, &e);
        h.extend(name.as_bytes());
        self.file.write_all(&h)?;
        (e.crc, e.packed, e.size) = pack(&mut self.file, f)?;
        // 大きさと CRC を書き直す
        let end = self.file.stream_position()?;
        self.file.seek(SeekFrom::Start(offset + 14))?;
        for x in [e.crc, e.packed, e.size] {
            self.file.write_all(&x.to_le_bytes())?;
        }
        self.file.seek(SeekFrom::Start(end))?;
        self.entries.push(e);
        Ok(())
    }

    pub(crate) fn add(&mut self, name: &str, body: &[u8]) -> io::Result<()> {
        self.entry(name, |w| w.write_all(body))
    }

    /// 目次を書いて閉じる。
    pub(crate) fn finish(mut self) -> io::Result<()> {
        let start = self.file.stream_position()?;
        let mut d = Vec::new();
        for e in &self.entries {
            d.extend(b"PK\x01\x02");
            d.extend(20u16.to_le_bytes());
            ZipWriter::header(&mut d, e);
            d.extend([0; 10]);
            d.extend(e.offset.to_le_bytes());
            d.extend(e.name.as_bytes());
        }
        let n = u16::try_from(self.entries.len()).map_err(|_| too_big())?;
        let mut end = b"PK\x05\x06\0\0\0\0".to_vec();
        end.extend(n.to_le_bytes());
        end.extend(n.to_le_bytes());
        end.extend((d.len() as u32).to_le_bytes());
        end.extend(u32::try_from(start).map_err(|_| too_big())?.to_le_bytes());
        end.extend(0u16.to_le_bytes());
        self.file.write_all(&d)?;
        self.file.write_all(&end)?;
        let f = self.file.into_inner().map_err(|e| e.into_error())?;
        f.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(dir: &std::path::Path) -> std::path::PathBuf {
        let p = dir.join("a.zip");
        let mut z = ZipWriter::new(File::create(&p).unwrap());
        z.add("a/b.txt", b"hello").unwrap();
        z.add("big", &vec![b'x'; 300_000]).unwrap();
        z.finish().unwrap();
        p
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let z = Zip::open(File::open(sample(dir.path())).unwrap()).unwrap();
        assert_eq!(z.read("/A/B.TXT", 100).unwrap().unwrap(), b"hello");
        assert_eq!(z.read("big", 1 << 20).unwrap().unwrap().len(), 300_000);
        assert!(z.read("big", 1000).is_err());
        assert!(z.read("none", 1000).unwrap().is_none());
    }

    /// 1 バイトずつ壊しても・途中で切っても、パニックせずエラーか正しい中身になる。
    #[test]
    fn broken_files_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let good = std::fs::read(sample(dir.path())).unwrap();
        let p = dir.path().join("bad");
        let check = |b: &[u8]| {
            std::fs::write(&p, b).unwrap();
            if let Ok(z) = Zip::open(File::open(&p).unwrap())
                && let Ok(Some(x)) = z.read("a/b.txt", 1 << 20)
            {
                assert_eq!(x, b"hello");
            }
        };
        for i in 0..good.len() {
            let mut b = good.clone();
            b[i] ^= 0xFF;
            check(&b);
        }
        for i in (0..good.len()).step_by(7) {
            check(&good[..i]);
        }
    }

    #[test]
    fn bombs_are_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("bomb");
        let mut z = ZipWriter::new(File::create(&p).unwrap());
        z.entry("x", |w| {
            let zeros = vec![0u8; 1 << 20];
            for _ in 0..80 {
                w.write_all(&zeros)?;
            }
            Ok(())
        })
        .unwrap();
        z.finish().unwrap();
        let z = Zip::open(File::open(&p).unwrap()).unwrap();
        let mut r = z.stream("x").unwrap().unwrap();
        let e = io::copy(&mut r, &mut io::sink()).unwrap_err();
        // 0 だけのデータは deflate の上限（約 1000 倍）まで縮む
        assert!(e.to_string().contains("大きすぎる"), "{e}");
    }
}

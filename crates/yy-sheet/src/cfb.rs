//! 複合ファイル（OLE2）の読み書き。中のストリームの差し替えに要る分だけ。

const FREE: u32 = 0xFFFF_FFFF;
const END: u32 = 0xFFFF_FFFE;
const FAT: u32 = 0xFFFF_FFFD;
const DIFAT: u32 = 0xFFFF_FFFC;
const SECTOR: usize = 512;
const MINI: usize = 64;
/// これより小さいストリームは、小さい区画に置く。
const CUTOFF: usize = 4096;
pub(crate) const MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const MAX_ENTRIES: usize = 10_000;

struct Entry {
    /// 名前・種類・左右と子の番号・クラスの ID・日時（書くときもそのまま使う 116 バイト）
    head: [u8; 116],
    data: Vec<u8>,
}

impl Entry {
    fn kind(&self) -> u8 {
        self.head[66]
    }

    fn name(&self) -> String {
        let n = usize::from(u16::from_le_bytes([self.head[64], self.head[65]]));
        let n = (n.saturating_sub(2)).min(62) / 2;
        let w: Vec<u16> = (0..n)
            .map(|i| u16::from_le_bytes([self.head[i * 2], self.head[i * 2 + 1]]))
            .collect();
        String::from_utf16_lossy(&w)
    }
}

pub(crate) struct File {
    entries: Vec<Entry>,
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    let b = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// 続き番号をたどって読む。`size` より先は読まない。
fn chain(
    next: &[u32],
    mut at: u32,
    size: usize,
    unit: usize,
    get: impl Fn(u32) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    // 輪になっていても、表の長さで止まる
    let mut left = next.len() + 1;
    while out.len() < size && at < DIFAT {
        left = left.checked_sub(1)?;
        out.extend(get(at)?);
        at = *next.get(at as usize)?;
    }
    // 最後の区画は、途中で切れていてもよい
    if size != usize::MAX {
        if out.len().next_multiple_of(unit) < size {
            return None;
        }
        out.resize(size, 0);
    }
    Some(out)
}

impl File {
    pub(crate) fn read(b: &[u8]) -> Option<File> {
        if !b.starts_with(&MAGIC) {
            return None;
        }
        let shift = u16::from_le_bytes([*b.get(30)?, *b.get(31)?]);
        if !matches!(shift, 9 | 12) || b.get(32..34)? != [6, 0] {
            return None;
        }
        let unit = 1usize << shift;
        let sector = |n: u32| -> Option<Vec<u8>> {
            let at = (n as usize).checked_add(1)?.checked_mul(unit)?;
            let mut v = b.get(at..b.len().min(at.checked_add(unit)?))?.to_vec();
            v.resize(unit, 0);
            Some(v)
        };
        let words =
            |v: &[u8]| -> Vec<u32> { (0..v.len() / 4).filter_map(|i| u32_at(v, i * 4)).collect() };
        let most = b.len() / unit + 1;
        let mut tables: Vec<u32> = (0..109).filter_map(|i| u32_at(b, 76 + i * 4)).collect();
        let mut at = u32_at(b, 68)?;
        let mut left = most;
        while at < DIFAT {
            left = left.checked_sub(1)?;
            let mut w = words(&sector(at)?);
            at = w.pop()?;
            tables.extend(w);
        }
        let mut fat = Vec::new();
        for t in tables.into_iter().filter(|t| *t < DIFAT).take(most) {
            fat.extend(words(&sector(t)?));
        }
        let all = usize::MAX;
        let dir = chain(&fat, u32_at(b, 48)?, all, unit, sector)?;
        let minis = words(&chain(&fat, u32_at(b, 60)?, all, unit, sector)?);
        let mut entries = Vec::new();
        let mut small = Vec::new();
        for d in dir.chunks_exact(128).take(MAX_ENTRIES) {
            let mut e = Entry {
                head: d[..116].try_into().ok()?,
                data: Vec::new(),
            };
            let (start, size) = (u32_at(d, 116)?, u32_at(d, 120)? as usize);
            if size > b.len() {
                return None;
            }
            match e.kind() {
                5 => small = chain(&fat, start, size, unit, sector)?,
                2 if size >= CUTOFF => e.data = chain(&fat, start, size, unit, sector)?,
                2 if size > 0 => {
                    e.data = chain(&minis, start, size, MINI, |n| {
                        let at = (n as usize).checked_mul(MINI)?;
                        let mut v = small.get(at..small.len().min(at + MINI))?.to_vec();
                        v.resize(MINI, 0);
                        Some(v)
                    })?;
                }
                _ => {}
            }
            entries.push(e);
        }
        // 先頭は根
        (entries.first()?.kind() == 5).then_some(File { entries })
    }

    fn find(&self, name: &str) -> Option<usize> {
        (self.entries.iter()).position(|e| e.kind() == 2 && e.name().eq_ignore_ascii_case(name))
    }

    pub(crate) fn stream(&self, name: &str) -> Option<&[u8]> {
        Some(&self.entries[self.find(name)?].data)
    }

    /// 入れ物（フォルダー）があるか。
    pub(crate) fn has(&self, name: &str) -> bool {
        (self.entries.iter()).any(|e| e.kind() == 1 && e.name().eq_ignore_ascii_case(name))
    }

    pub(crate) fn replace(&mut self, name: &str, data: Vec<u8>) -> bool {
        let at = self.find(name);
        if let Some(i) = at {
            self.entries[i].data = data;
        }
        at.is_some()
    }

    pub(crate) fn write(&self) -> Vec<u8> {
        let mut body: Vec<u8> = Vec::new();
        let mut fat: Vec<u32> = Vec::new();
        // 区画に置き、始めの番号を返す
        let mut put = |data: &[u8], fill: u8| -> u32 {
            if data.is_empty() {
                return END;
            }
            let first = fat.len() as u32;
            body.extend(data);
            body.resize(body.len().next_multiple_of(SECTOR), fill);
            let n = data.len().div_ceil(SECTOR) as u32;
            fat.extend((1..n).map(|i| first + i));
            fat.push(END);
            first
        };
        let mut small: Vec<u8> = Vec::new();
        let mut minis: Vec<u32> = Vec::new();
        let mut at: Vec<(u32, usize)> = Vec::new();
        for e in &self.entries {
            let n = e.data.len();
            at.push(match e.kind() {
                2 if n >= CUTOFF => (put(&e.data, 0), n),
                2 if n > 0 => {
                    let first = minis.len() as u32;
                    small.extend(&e.data);
                    small.resize(small.len().next_multiple_of(MINI), 0);
                    minis.extend((1..n.div_ceil(MINI) as u32).map(|i| first + i));
                    minis.push(END);
                    (first, n)
                }
                2 => (END, 0),
                _ => (0, 0),
            });
        }
        at[0] = (put(&small, 0), small.len());
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let mini_at = put(&bytes(&minis), 0xFF);
        let mini_count = (minis.len() * 4).div_ceil(SECTOR) as u32;
        let mut dir = Vec::new();
        for (e, (start, size)) in self.entries.iter().zip(&at) {
            dir.extend(e.head);
            dir.extend(start.to_le_bytes());
            dir.extend((*size as u64).to_le_bytes());
        }
        while dir.len() % SECTOR != 0 {
            // 使っていない項目
            let mut d = [0u8; 128];
            d[68..80].fill(0xFF);
            dir.extend(d);
        }
        let dir_at = put(&dir, 0);
        // 続き番号の表も区画に置くので、数が落ち着くまで数える
        let used = fat.len();
        let (mut tables, mut more) = (0usize, 0usize);
        loop {
            let t = (used + tables + more).div_ceil(SECTOR / 4);
            let m = t.saturating_sub(109).div_ceil(SECTOR / 4 - 1);
            if (t, m) == (tables, more) {
                break;
            }
            (tables, more) = (t, m);
        }
        fat.extend(std::iter::repeat_n(FAT, tables));
        fat.extend(std::iter::repeat_n(DIFAT, more));
        fat.resize(fat.len().next_multiple_of(SECTOR / 4), FREE);
        body.extend(bytes(&fat));
        let list: Vec<u32> = (0..tables).map(|i| (used + i) as u32).collect();
        let (near, far) = list.split_at(list.len().min(109));
        let far_at = (used + tables) as u32;
        for (i, c) in far.chunks(SECTOR / 4 - 1).enumerate() {
            let mut w = c.to_vec();
            w.resize(SECTOR / 4 - 1, FREE);
            w.push(if i + 1 < more {
                far_at + i as u32 + 1
            } else {
                END
            });
            body.extend(bytes(&w));
        }
        let mut out = vec![0u8; 76];
        out[..8].copy_from_slice(&MAGIC);
        out[24] = 0x3E;
        out[26] = 3;
        out[28..30].copy_from_slice(&[0xFE, 0xFF]);
        out[30] = 9;
        out[32] = 6;
        let mut set = |at: usize, v: u32| out[at..at + 4].copy_from_slice(&v.to_le_bytes());
        set(44, tables as u32);
        set(48, dir_at);
        set(56, CUTOFF as u32);
        set(60, mini_at);
        set(64, mini_count);
        set(68, if more > 0 { far_at } else { END });
        set(72, more as u32);
        let mut near = near.to_vec();
        near.resize(109, FREE);
        out.extend(bytes(&near));
        out.extend(body);
        out
    }

    /// 試験のための、根とストリーム 1 つずつの並び。
    #[cfg(test)]
    pub(crate) fn of(streams: &[(&str, Vec<u8>)]) -> File {
        let mut entries = Vec::new();
        let n = streams.len() as u32;
        let root = ("Root Entry", 5u8, Vec::new());
        let rest = streams.iter().map(|(n, d)| (*n, 2u8, d.clone()));
        for (i, (name, kind, data)) in std::iter::once(root).chain(rest).enumerate() {
            let mut head = [0u8; 116];
            let w: Vec<u16> = name.encode_utf16().collect();
            for (k, c) in w.iter().enumerate() {
                head[k * 2..k * 2 + 2].copy_from_slice(&c.to_le_bytes());
            }
            head[64] = (w.len() * 2 + 2) as u8;
            head[66] = kind;
            head[67] = 1;
            head[68..80].fill(0xFF);
            let i = i as u32;
            if i == 0 && n > 0 {
                head[76..80].copy_from_slice(&1u32.to_le_bytes());
            } else if i > 0 && i < n {
                head[72..76].copy_from_slice(&(i + 1).to_le_bytes());
            }
            entries.push(Entry { head, data });
        }
        File { entries }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 + i / 251) as u8).collect()
    }

    #[test]
    fn writes_what_it_reads() {
        // 小さい区画・大きい区画・続き番号の表が別の所へ続く大きさ
        for sizes in [
            vec![0, 1, 64, 65],
            vec![4095, 4096, 4097],
            vec![100, 9_000_000],
        ] {
            let names = ["\u{1}Ole", "CONTENTS", "長い名前", "x"];
            let list: Vec<(&str, Vec<u8>)> = (names.iter().zip(&sizes))
                .map(|(n, s)| (*n, data(*s)))
                .collect();
            let mut f = File::read(&File::of(&list).write()).unwrap();
            for (n, d) in &list {
                assert!(f.stream(n) == Some(d), "{n:?}");
            }
            assert!(f.replace("contents", data(5000)) && !f.replace("ない", Vec::new()));
            let f = File::read(&f.write()).unwrap();
            assert!(f.stream("CONTENTS") == Some(&data(5000)));
            assert!(f.stream(list[0].0) == Some(&list[0].1));
        }
    }

    #[test]
    fn survives_broken_files() {
        let good = File::of(&[("a", data(3000)), ("b", data(6000))]).write();
        for n in 0..good.len().min(1024) {
            for v in [0, 1, 0x7F, 0xFF] {
                let mut b = good.clone();
                b[n] = v;
                if let Some(f) = File::read(&b) {
                    f.write();
                }
            }
        }
        for n in (0..good.len()).step_by(97) {
            if let Some(f) = File::read(&good[..n]) {
                f.write();
            }
        }
        // 目次の所
        for n in good.len() - 1500..good.len() {
            let mut b = good.clone();
            b[n] ^= 0xFF;
            if let Some(f) = File::read(&b) {
                f.write();
            }
        }
    }
}

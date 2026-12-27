//! 同梱した都道府県・州の形（Natural Earth。パブリック ドメイン）。`tools/world-map/states.py` で作る。
//!
//! 国ごとに縮めてあり、名前の一覧だけを先に読んで、使う国の形だけを広げる。

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use flate2::read::DeflateDecoder;

use super::geo::{Bytes, Geo, Place, plain};

static STATES: &[u8] = include_bytes!("states.bin");

const MAX_BYTES: u64 = 16 << 20;
/// 1 つの地図に合わせて出す国の数と、覚えておく地図の数。
const MAX_SETS: usize = 8;
const KEEP: usize = 16;

/// 1 つの国の分け方。
struct Set {
    /// 1 目盛りの度
    unit: f32,
    /// 形のある所（ファイルの中）
    at: std::ops::Range<usize>,
    places: Vec<Place>,
}

struct Index {
    sets: Vec<Set>,
    /// 整えた名前 → 国の分け方の番号
    names: HashMap<String, Vec<u16>>,
}

fn inflate(b: &[u8]) -> Option<Bytes> {
    let mut out = Vec::new();
    let mut from = DeflateDecoder::new(b).take(MAX_BYTES);
    from.read_to_end(&mut out).ok()?;
    Some(Bytes(out.into_iter()))
}

fn read(file: &[u8]) -> Option<Index> {
    let n = u32::from_le_bytes(file.get(..4)?.try_into().ok()?) as usize;
    let mut at = n.checked_add(4)?;
    let mut b = inflate(file.get(4..at)?)?;
    let mut x = Index {
        sets: Vec::new(),
        names: HashMap::new(),
    };
    for k in 0..b.short()? {
        let n = b.0.next()?;
        b.text(n.into())?;
        let unit = f32::from_le_bytes(b.four()?);
        let end = at.checked_add(u32::from_le_bytes(b.four()?) as usize)?;
        let mut places = Vec::new();
        for _ in 0..b.short()? {
            let p = b.place()?;
            for n in &p.names {
                let l = x.names.entry(n.clone()).or_default();
                if l.last() != Some(&k) {
                    l.push(k);
                }
            }
            places.push(p);
        }
        x.sets.push(Set {
            unit,
            at: at..end,
            places,
        });
        at = end;
    }
    Some(x)
}

fn index() -> Option<&'static Index> {
    static ALL: OnceLock<Option<Index>> = OnceLock::new();
    ALL.get_or_init(|| read(STATES)).as_ref()
}

/// 名前（整えたもの）に合う国を、多く合う順に選ぶ。合った数も返す。
fn choose(x: &Index, names: &[String]) -> (Vec<u16>, usize) {
    let mut rest: Vec<&[u16]> = (names.iter())
        .filter_map(|n| Some(&x.names.get(n)?[..]))
        .collect();
    let (mut sets, all) = (Vec::new(), rest.len());
    while !rest.is_empty() && sets.len() < MAX_SETS {
        let mut count = vec![0usize; x.sets.len()];
        rest.iter().flat_map(|l| *l).for_each(|k| {
            count[usize::from(*k)] += 1;
        });
        // 同じ数なら前のもの（日本・アメリカ…の順に並べてある）
        let best = (0..count.len()).rev().max_by_key(|k| count[*k]);
        let Some(best) = best.map(|k| k as u16) else {
            break;
        };
        sets.push(best);
        rest.retain(|l| !l.contains(&best));
    }
    (sets, all - rest.len())
}

fn load(file: &[u8], x: &Index, sets: &[u16]) -> Option<Geo> {
    let mut places = Vec::new();
    for k in sets {
        let s = x.sets.get(usize::from(*k))?;
        let mut b = inflate(file.get(s.at.clone())?)?;
        for p in &s.places {
            let mut p = p.clone();
            p.rings = b.rings(s.unit)?;
            places.push(p);
        }
    }
    Some(Geo::states(places))
}

/// `names` に、`least` より多く合う地図。
pub(super) fn find(names: &[String], least: usize) -> Option<Arc<Geo>> {
    type Kept = Vec<(Vec<u16>, Arc<Geo>)>;
    static MADE: Mutex<Kept> = Mutex::new(Vec::new());
    let x = index()?;
    let names: Vec<String> = names.iter().map(|n| plain(n)).collect();
    let (sets, n) = choose(x, &names);
    if n <= least {
        return None;
    }
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(m) = made.iter().find(|m| m.0 == sets) {
        return Some(m.1.clone());
    }
    let g = Arc::new(load(STATES, x, &sets)?);
    if made.len() >= KEEP {
        made.remove(0);
    }
    made.push((sets, g.clone()));
    Some(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(names: &[&str]) -> Vec<String> {
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        let Some(g) = find(&names, 0) else {
            return Vec::new();
        };
        let id = |n: &String| g.find(n).map_or("", |i| g.id(i)).to_owned();
        names.iter().map(id).collect()
    }

    #[test]
    fn knows_the_states() {
        for (names, want) in [
            (
                &[
                    "東京都",
                    "東京",
                    "Tokyo",
                    "京都",
                    "京都府",
                    "Kyoto",
                    "JP-26",
                ][..],
                &[
                    "JP-13", "JP-13", "JP-13", "JP-26", "JP-26", "JP-26", "JP-26",
                ][..],
            ),
            (
                &["北海道", "神奈川", "沖縄県", "Osaka Prefecture"],
                &["JP-01", "JP-14", "JP-47", "JP-27"],
            ),
            (
                &["Texas", "カリフォルニア州", "ニューヨーク", "GA"],
                &["US-TX", "US-CA", "US-NY", "US-GA"],
            ),
            (
                &["Texas", "California", "Ontario"],
                &["US-TX", "US-CA", "CA-ON"],
            ),
            (&["バイエルン", "Hessen"], &["DE-BY", "DE-HE"]),
            (&["広東省", "北京", "上海市"], &["CN-GD", "CN-BJ", "CN-SH"]),
            (&["ブルターニュ", "Normandie"], &["FRA+2", "FRA+8"]),
            (&["イングランド", "Wales"], &["GBR+0", "GBR+2"]),
            (&["ありえない名前"], &[]),
        ] {
            assert_eq!(ids(names), want, "{names:?}");
        }
    }

    #[test]
    fn every_shape_is_in_range() {
        let x = index().unwrap();
        assert_eq!(x.sets.last().unwrap().at.end, STATES.len());
        let mut without = 0;
        for k in 0..x.sets.len() as u16 {
            let g = load(STATES, x, &[k]).unwrap();
            without += g.check();
        }
        assert!(without < 5, "{without}");
        // 日本の都道府県はすべてある
        assert_eq!(x.sets[0].places.len(), 47);
    }

    #[test]
    fn damaged_data_does_not_panic() {
        let x = index().unwrap();
        for n in (0..STATES.len()).step_by(99_991) {
            let _ = read(&STATES[..n]);
        }
        for n in (0..20_000).step_by(991) {
            let mut b = STATES.to_vec();
            b[n] ^= 0x55;
            if let Some(x) = read(&b) {
                let _ = load(&b, &x, &[0]);
            }
            let at = x.sets[1].at.start + n % x.sets[1].at.len();
            let mut b = STATES.to_vec();
            b[at] ^= 0x55;
            let _ = load(&b, x, &[1]);
        }
    }
}

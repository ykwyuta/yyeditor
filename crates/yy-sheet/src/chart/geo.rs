//! 塗り分けた地図のグラフ。
//!
//! 土地の形は、Excel がファイルに入れたもの（`cx:geoCache`）か、同梱した国の形（[`world`]）・都道府県と州の形
//! （[`super::states`]）を使い、外には取りに行かない。どちらにもない名前だけなら、値の一覧を代わりに出す。

use std::io::Read;
use std::sync::{Arc, OnceLock};

use flate2::read::DeflateDecoder;

use super::layout::{Anchor, Box4, Out, Shape, label_at, label_look, number};
use super::{Chart, Legend, Points};
use crate::xlsx::xml::{Event, Xml, unescape};

/// 展開した XML の大きさ・点の数・場所の数の上限。
const MAX_BYTES: u64 = 64 << 20;
const MAX_POINTS: usize = 4_000_000;
const MAX_PLACES: usize = 50_000;

/// 1 つの場所（国・都道府県など）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    /// 番号と、比べるために整えた名前
    pub(super) id: String,
    pub(super) names: Vec<String>,
    /// 外周（経度・緯度）
    pub(super) rings: Vec<Vec<(f32, f32)>>,
}

/// ファイルに入っていた地図。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geo {
    places: Vec<Place>,
    /// Excel が調べた名前（整えたもの）と、その場所の経度・緯度
    found: Vec<(String, (f32, f32))>,
    /// 経度・緯度と場所の番号
    points: Vec<((f32, f32), String)>,
    credit: String,
    /// 同梱した地図か
    own: bool,
    /// 同梱した都道府県・州の地図か
    states: bool,
}

/// 国の形（Natural Earth。パブリック ドメイン）。`tools/world-map/generate.py` で作る。
static WORLD: &[u8] = include_bytes!("world.bin");

/// 同梱した世界地図。
fn world() -> Option<&'static Arc<Geo>> {
    static MAP: OnceLock<Option<Arc<Geo>>> = OnceLock::new();
    MAP.get_or_init(|| read_world(WORLD).map(Arc::new)).as_ref()
}

/// 同梱の地図の読み取り。
pub(super) struct Bytes(pub std::vec::IntoIter<u8>);

impl Bytes {
    pub(super) fn short(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes([self.0.next()?, self.0.next()?]))
    }

    pub(super) fn four(&mut self) -> Option<[u8; 4]> {
        let b = &mut self.0;
        Some([b.next()?, b.next()?, b.next()?, b.next()?])
    }

    pub(super) fn text(&mut self, n: usize) -> Option<String> {
        String::from_utf8(self.0.by_ref().take(n).collect()).ok()
    }

    /// 可変長の数（符号付き）。
    fn number(&mut self) -> Option<i32> {
        let (mut n, mut shift) = (0u32, 0);
        loop {
            let v = self.0.next()?;
            n |= u32::from(v & 127).checked_shl(shift)?;
            if v < 128 {
                return Some((n >> 1) as i32 ^ -((n & 1) as i32));
            }
            shift += 7;
        }
    }

    /// 番号と名前（形は空）。
    pub(super) fn place(&mut self) -> Option<Place> {
        let n = self.short()?;
        let text = self.text(n.into())?;
        Some(Place {
            id: text.split('|').next()?.to_owned(),
            names: text.split('|').map(plain).collect(),
            rings: Vec::new(),
        })
    }

    /// 1 つの場所の形。`unit` は 1 目盛りの度。
    pub(super) fn rings(&mut self, unit: f32) -> Option<Vec<Vec<(f32, f32)>>> {
        let mut rings = Vec::new();
        for _ in 0..self.short()? {
            let n = self.number()?;
            let (mut x, mut y) = (0i32, 0i32);
            let mut ring = Vec::new();
            for _ in 0..n {
                x = x.checked_add(self.number()?)?;
                y = y.checked_add(self.number()?)?;
                ring.push((x as f32 * unit, y as f32 * unit));
            }
            rings.push(ring);
        }
        Some(rings)
    }
}

fn read_world(packed: &[u8]) -> Option<Geo> {
    let mut b = Vec::new();
    let mut from = DeflateDecoder::new(packed).take(MAX_BYTES);
    from.read_to_end(&mut b).ok()?;
    let mut b = Bytes(b.into_iter());
    let mut g = Geo {
        own: true,
        ..Geo::default()
    };
    for _ in 0..b.short()? {
        let mut p = b.place()?;
        p.rings = b.rings(0.01)?;
        g.places.push(p);
    }
    Some(g)
}

/// 使う地図。ファイルの地図より同梱の地図のほうが多くの名前に合えば（項目を変えたとき）、そちらにする。
/// 国の名前にも都道府県・州の名前にも同じ数だけ合えば、国とみなす。
fn pick(c: &Chart, d: &Points) -> Option<Arc<Geo>> {
    let count = |g: &Geo| d.cats.iter().filter(|n| g.find(n).is_some()).count();
    let file = c.geo.as_ref();
    let most = d.cats.iter().filter(|n| !n.is_empty()).count();
    let had = file.map_or(0, |g| count(g));
    if had == most && file.is_some() {
        return file.cloned();
    }
    let (best, had) = match world() {
        Some(w) if count(w) > had => (Some(w), count(w)),
        _ => (file, had),
    };
    if had < most
        && let Some(g) = super::states::find(&d.cats, had)
    {
        return Some(g);
    }
    best.cloned()
}

fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut n, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            c if c.is_ascii_whitespace() => continue,
            _ => return None,
        };
        n = n << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    Some(out)
}

/// 詰めた点の並び（Bing の地図と同じ詰め方）を戻す。
fn unpack(s: &str) -> Option<Vec<(f32, f32)>> {
    let mut out = Vec::new();
    let (mut x, mut y) = (0i64, 0i64);
    let (mut n, mut shift) = (0u64, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'_' => 62,
            b'-' => 63,
            _ => return None,
        };
        if shift > 55 {
            return None;
        }
        n |= u64::from(v & 31) << shift;
        shift += 5;
        if v >= 32 {
            continue;
        }
        // 2 つの差を、斜めの順の 1 つの番号にしてある
        let d = (((8 * u128::from(n) + 1).isqrt() - 1) / 2) as u64;
        let low = n - (u128::from(d) * u128::from(d + 1) / 2) as u64;
        let of = |v: u64| (v >> 1) as i64 ^ -((v & 1) as i64);
        x = x.checked_add(of(d - low))?;
        y = y.checked_add(of(low))?;
        let p = (x as f64 / 1e5, y as f64 / 1e5);
        if p.0.abs() > 400.0 || p.1.abs() > 90.0 {
            return None;
        }
        out.push((p.0 as f32, p.1 as f32));
        (n, shift) = (0, 0);
    }
    Some(out)
}

/// 比べるための名前（大文字・小文字、空白と記号、「県」などの違いをなくす）。
pub(super) fn plain(s: &str) -> String {
    let s = s.split(" (").next().unwrap_or(s);
    let t: String = s
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    let long = t.chars().count();
    let cut = match t.chars().last() {
        Some('県' | '府') if long > 2 => t.strip_suffix(['県', '府']),
        Some('都') if t == "東京都" => t.strip_suffix('都'),
        _ => None,
    };
    let t = cut.map(str::to_owned).unwrap_or(t);
    for (a, b) in [
        ("prefecture", ""),
        ("共和国", ""),
        ("王国", ""),
        ("theunited", "united"),
    ] {
        if let Some(x) = t.strip_suffix(a).filter(|x| x.chars().count() > 1) {
            return x.to_owned();
        }
        if !b.is_empty()
            && let Some(x) = t.strip_prefix(a)
        {
            return format!("{b}{x}");
        }
    }
    t
}

/// よく使う別の名前（右は英語の名前）。
const ALIASES: &[(&str, &str)] = &[
    ("米国", "unitedstates"),
    ("アメリカ", "unitedstates"),
    ("usa", "unitedstates"),
    ("us", "unitedstates"),
    ("unitedstatesofamerica", "unitedstates"),
    ("英国", "unitedkingdom"),
    ("uk", "unitedkingdom"),
    ("greatbritain", "unitedkingdom"),
    ("韓国", "southkorea"),
    ("korea", "southkorea"),
    ("北朝鮮", "northkorea"),
    ("中国", "china"),
    ("prc", "china"),
    ("台湾", "taiwan"),
    ("豪州", "australia"),
    ("モンゴル", "mongolia"),
    ("タイ", "thailand"),
    ("マリ", "mali"),
    ("南アフリカ", "southafrica"),
    ("チェコ", "czechia"),
    ("czechrepublic", "czechia"),
    ("トルコ", "türkiye"),
    ("turkey", "türkiye"),
    ("オランダ", "netherlands"),
    ("holland", "netherlands"),
    ("russianfederation", "russia"),
    ("vietnam", "vietnam"),
    ("uae", "unitedarabemirates"),
    ("コンゴ", "republicofthecongo"),
    ("ivorycoast", "côtedivoire"),
    ("burma", "myanmar"),
    ("エスワティニ", "eswatini"),
    ("グルジア", "georgia"),
    ("アイボリーコースト", "côtedivoire"),
    ("コートジボアール", "côtedivoire"),
    ("東チモール", "timorleste"),
    ("マケドニア", "northmacedonia"),
    ("スワジランド", "eswatini"),
    ("ボスニア", "bosniaandherzegovina"),
    ("バチカン市国", "vatican"),
    ("ヴァチカン", "vatican"),
    ("ギリシア", "greece"),
    ("カーボヴェルデ", "caboverde"),
    ("モンゴル国", "mongolia"),
    ("アラブ首長国", "unitedarabemirates"),
    ("コンゴ民主共和国", "democraticrepublicofthecongo"),
    ("drc", "democraticrepublicofthecongo"),
    ("サウジ", "saudiarabia"),
    ("キルギスタン", "kyrgyzstan"),
    ("ドミニカ国", "dominica"),
    ("セイシェル", "seychelles"),
    ("ホンコン", "hongkong"),
];

impl Geo {
    /// 残した XML から読む。
    pub(crate) fn of_xml(xml: &str) -> Option<Geo> {
        let a = xml.find("geoCache")?;
        let rest = &xml[a..];
        let mut g = Geo::default();
        if let Some(i) = rest.find("binary>") {
            let body = &rest[i + 7..];
            let packed = base64(&body[..body.find('<')?])?;
            let mut out = Vec::new();
            // Excel は終わりの印を書かないので、最後は「途中で切れた」になる
            let _ = DeflateDecoder::new(&packed[..])
                .take(MAX_BYTES + 1)
                .read_to_end(&mut out);
            if out.len() as u64 > MAX_BYTES {
                return None;
            }
            g.read(&out)?;
        } else {
            g.read(xml.as_bytes())?;
        }
        (!g.places.is_empty()).then_some(g)
    }

    fn read(&mut self, b: &[u8]) -> Option<()> {
        let mut x = Xml::new(b);
        let mut points = 0;
        let mut credits: Vec<String> = Vec::new();
        let mut in_credit = false;
        let mut asked = String::new();
        let mut spot = None;
        let mut others: Vec<(String, String)> = Vec::new();
        loop {
            match x.next().ok()? {
                Event::Eof => break,
                Event::Text(t) if in_credit => {
                    let t = unescape(t).trim().to_owned();
                    if !t.is_empty() && credits.len() < 20 && !credits.contains(&t) {
                        credits.push(t);
                    }
                }
                Event::End("copyright") => in_credit = false,
                Event::Start(t) => {
                    let s = |n: &str| t.attr(n).map(|v| v.into_owned()).unwrap_or_default();
                    match t.name {
                        "copyright" => in_credit = true,
                        "geoData" if self.places.len() < MAX_PLACES => self.places.push(Place {
                            id: s("entityId"),
                            names: vec![plain(&s("entityName"))],
                            rings: Vec::new(),
                        }),
                        "geoHierarchyEntity" if others.len() < MAX_PLACES => {
                            others.push((s("entityId"), plain(&s("entityName"))));
                        }
                        "geoPolygon" => {
                            let Some(p) = self.places.last_mut() else {
                                continue;
                            };
                            // 始めは形の版。その後は、外周と穴（穴は使わない）
                            let rings = s("pcaRings");
                            let Some(r) = rings.split(',').nth(1).and_then(unpack) else {
                                continue;
                            };
                            points += r.len();
                            if points > MAX_POINTS {
                                return None;
                            }
                            if r.len() > 2 {
                                p.rings.push(r);
                            }
                        }
                        "geoLocationQuery" => {
                            asked = ["adminDistrict2", "adminDistrict1", "countryRegion"]
                                .into_iter()
                                .chain(["postalCode"])
                                .map(s)
                                .find(|v| !v.is_empty())
                                .map(|v| plain(&v))
                                .unwrap_or_default();
                        }
                        "geoLocation" => {
                            let at = (t.num("longitude"), t.num("latitude"));
                            if let (Some(x), Some(y)) = at
                                && !asked.is_empty()
                                && self.found.len() < MAX_PLACES
                            {
                                self.found.push((std::mem::take(&mut asked), (x, y)));
                            }
                        }
                        "geoDataPointQuery" => {
                            spot = t.num("longitude").zip(t.num("latitude"));
                        }
                        "geoDataPointToEntityQuery" => {
                            if let Some(p) = spot.take()
                                && self.points.len() < MAX_PLACES
                            {
                                self.points.push((p, s("entityId")));
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        let index: std::collections::HashMap<&str, usize> = (self.places.iter().enumerate())
            .map(|(i, p)| (p.id.as_str(), i))
            .collect();
        let add: Vec<(usize, String)> = others
            .into_iter()
            .filter_map(|(id, n)| Some((*index.get(id.as_str())?, n)))
            .collect();
        for (i, n) in add {
            let l = &mut self.places[i].names;
            if !l.contains(&n) && l.len() < 10 {
                l.push(n);
            }
        }
        self.credit = credits.join(", ");
        Some(())
    }

    /// 同梱した都道府県・州の地図。
    pub(super) fn states(places: Vec<Place>) -> Geo {
        Geo {
            places,
            own: true,
            states: true,
            ..Geo::default()
        }
    }

    #[cfg(test)]
    pub(super) fn id(&self, i: usize) -> &str {
        &self.places[i].id
    }

    /// 形が範囲の中にあるかを確かめ、形のない場所を数える。
    #[cfg(test)]
    pub(super) fn check(&self) -> usize {
        for (x, y) in self.places.iter().flat_map(|p| p.rings.iter().flatten()) {
            assert!((-215.0..=215.0).contains(x) && (-90.0..=90.0).contains(y));
        }
        self.places.iter().filter(|p| p.rings.is_empty()).count()
    }

    /// 名前に合う場所。
    pub(super) fn find(&self, name: &str) -> Option<usize> {
        let n = plain(name);
        if n.is_empty() {
            return None;
        }
        let by_id = |id: &str| self.places.iter().position(|p| p.id == id);
        // Excel が調べたものを先に
        if let Some((_, at)) = self.found.iter().find(|f| f.0 == n)
            && let Some((_, id)) = self.points.iter().find(|p| p.0 == *at)
            && let Some(i) = by_id(id)
        {
            return Some(i);
        }
        let by = |n: &str| (self.places.iter()).position(|p| p.names.iter().any(|x| x == n));
        by(&n).or_else(|| {
            let a = ALIASES.iter().find(|a| a.0 == n)?;
            by(a.1)
        })
    }
}

/// 本土と、`near` 度より近くの島だけの範囲（離れた領土は、寄せるときに使わない）。
fn mainland(p: &Place, near: f32) -> Option<(f32, f32, f32, f32)> {
    let one = |r: &Vec<(f32, f32)>| {
        bounds(&Place {
            rings: vec![r.clone()],
            ..Place::default()
        })
    };
    let all: Vec<_> = p.rings.iter().filter_map(one).collect();
    let size = |b: &(f32, f32, f32, f32)| (b.2 - b.0) * (b.3 - b.1);
    let m = *all.iter().max_by(|a, b| size(a).total_cmp(&size(b)))?;
    let close = |b: &&(f32, f32, f32, f32)| {
        b.0 < m.2 + near && b.2 > m.0 - near && b.1 < m.3 + near && b.3 > m.1 - near
    };
    (all.iter().filter(close).copied())
        .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
}

/// 投影。
#[derive(Clone, Copy, PartialEq)]
enum Flat {
    Mercator,
    Miller,
    Robinson,
    /// 正積円錐（中央の経度・緯線の定数）
    Albers(f64, f64, f64, f64),
}

/// ロビンソン図法の表（緯度 5 度ごとの、幅と高さ）。
const ROBINSON: [(f64, f64); 19] = [
    (1.0, 0.0),
    (0.9986, 0.062),
    (0.9954, 0.124),
    (0.99, 0.186),
    (0.9822, 0.248),
    (0.973, 0.31),
    (0.96, 0.372),
    (0.9427, 0.434),
    (0.9216, 0.4958),
    (0.8962, 0.5571),
    (0.8679, 0.6176),
    (0.835, 0.6769),
    (0.7986, 0.7346),
    (0.7597, 0.7903),
    (0.7186, 0.8435),
    (0.6732, 0.8936),
    (0.6213, 0.9394),
    (0.5722, 0.9761),
    (0.5322, 1.0),
];

impl Flat {
    fn at(self, (lon, lat): (f32, f32)) -> (f64, f64) {
        let (x, y) = (f64::from(lon).to_radians(), f64::from(lat));
        let quarter = std::f64::consts::FRAC_PI_4;
        match self {
            Flat::Mercator => {
                let y = y.clamp(-85.0, 85.0).to_radians();
                (x, -(quarter + y / 2.0).tan().ln())
            }
            Flat::Miller => {
                let y = y.to_radians();
                (x, -1.25 * (quarter + 0.4 * y).tan().ln())
            }
            Flat::Robinson => {
                let k = (y.abs() / 5.0).min(17.999);
                let (i, t) = (k as usize, k.fract());
                let (a, b) = (ROBINSON[i], ROBINSON[i + 1]);
                let (w, h) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                (0.8487 * w * x, -1.3523 * h * y.signum())
            }
            Flat::Albers(mid, n, c, r0) => {
                let r = (c - 2.0 * n * y.to_radians().sin()).max(0.0).sqrt() / n;
                let t = n * (x - mid.to_radians());
                (r * t.sin(), -(r0 - r * t.cos()))
            }
        }
    }

    fn albers(b: (f32, f32, f32, f32)) -> Flat {
        let of = |t: f32| f64::from(b.1 + (b.3 - b.1) * t).to_radians().sin();
        let (a, z) = (of(1.0 / 6.0), of(5.0 / 6.0));
        let n = (a + z) / 2.0;
        if n.abs() < 0.05 {
            return Flat::Miller;
        }
        let c = 1.0 - a * a + 2.0 * n * a;
        let r0 = (c - 2.0 * n * of(0.5)).max(0.0).sqrt() / n;
        Flat::Albers(f64::from((b.0 + b.2) / 2.0), n, c, r0)
    }
}

fn mix(a: u32, b: u32, t: f64) -> u32 {
    [16, 8, 0].into_iter().fold(0, |out, s| {
        let (x, y) = (f64::from(a >> s & 0xFF), f64::from(b >> s & 0xFF));
        out | ((x + (y - x) * t.clamp(0.0, 1.0)).round() as u32) << s
    })
}

fn bounds(p: &Place) -> Option<(f32, f32, f32, f32)> {
    let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in p.rings.iter().flatten() {
        b = (b.0.min(*x), b.1.min(*y), b.2.max(*x), b.3.max(*y));
    }
    (b.0 <= b.2).then_some(b)
}

pub(super) fn draw(c: &Chart, d: &Points, mut area: Box4, o: &mut Out<'_>) {
    let nums: Vec<f64> = d.vals.iter().flatten().copied().collect();
    let words: Vec<&str> = {
        let mut v: Vec<&str> = Vec::new();
        for w in d.words.iter().map(|w| w.1.as_str()) {
            if !v.contains(&w) && v.len() < 200 {
                v.push(w);
            }
        }
        v
    };
    let (lo, hi) = (nums.iter()).fold((f64::MAX, f64::MIN), |s, v| (s.0.min(*v), s.1.max(*v)));
    let own = c.series[0].color.unwrap_or(super::layout::color(o.m, 0));
    let high = c.plus.shades[2].unwrap_or(mix(own, 0, 0.25));
    let low = c.plus.shades[0].unwrap_or(mix(own, 0xFF_FFFF, 0.75));
    let shade = |t: f64| match c.plus.shades[1] {
        Some(m) if t < 0.5 => mix(low, m, t * 2.0),
        Some(m) => mix(m, high, t * 2.0 - 1.0),
        None => mix(low, high, t),
    };
    let fill = |j: usize| -> Option<u32> {
        if let Some(v) = d.vals.get(j).copied().flatten() {
            let t = if hi > lo { (v - lo) / (hi - lo) } else { 1.0 };
            return Some(shade(t));
        }
        let w = d.words.iter().find(|w| w.0 == j)?;
        let k = words.iter().position(|x| *x == w.1)?;
        Some(super::layout::color(o.m, k))
    };
    if area.2 - area.0 < 40.0 || area.3 - area.1 < o.height(o.looks.all) * 2.0 {
        return;
    }
    // 凡例（狭ければ出さない）
    let roomy = area.3 - area.1 > o.height(o.looks.legend) * 5.0;
    if c.legend != Legend::None && !nums.is_empty() && roomy {
        let look = o.looks.legend;
        let line = o.height(look);
        let format = d.format.as_deref();
        let (a, b) = (number(hi, format, o.m), number(lo, format, o.m));
        let across = matches!(c.legend, Legend::Top | Legend::Bottom);
        let text = o.width(&a, look).max(o.width(&b, look)) + 6.0;
        let steps = 32;
        if across {
            let w = (area.2 - area.0) * 0.3;
            let x = (area.0 + area.2 - w) / 2.0;
            let y = if c.legend == Legend::Top {
                area.1 += line + 6.0;
                area.1 - line - 4.0
            } else {
                area.3 -= line + 6.0;
                area.3 + 4.0
            };
            for i in 0..steps {
                let at = |i: i32| x + w * i as f32 / steps as f32;
                let r = (at(i), y + line * 0.25, at(i + 1), y + line * 0.75);
                o.shapes.push(Shape::Rect(
                    r,
                    shade((f64::from(i) + 0.5) / f64::from(steps)),
                ));
            }
            o.text((x - text, y, x - 4.0, y + line), &b, Anchor::End, look);
            o.text(
                (x + w + 4.0, y, x + w + text, y + line),
                &a,
                Anchor::Start,
                look,
            );
        } else {
            let name = o.width(&d.name, look) + 4.0;
            let w = (text + 14.0).max(name).min((area.2 - area.0) * 0.35);
            let x = if c.legend == Legend::Left {
                area.0 += w + 6.0;
                area.0 - w - 6.0
            } else {
                area.2 -= w + 6.0;
                area.2 + 6.0
            };
            o.text(
                (x, area.1, x + w, area.1 + line),
                &d.name,
                Anchor::Start,
                look,
            );
            let top = area.1 + line * 1.5;
            let h = ((area.3 - area.1) * 0.3).max(line * 2.0).min(area.3 - top);
            for i in 0..steps {
                let at = |i: i32| top + h * i as f32 / steps as f32;
                let r = (x + 4.0, at(i), x + 14.0, at(i + 1));
                let t = 1.0 - (f64::from(i) + 0.5) / f64::from(steps);
                o.shapes.push(Shape::Rect(r, shade(t)));
            }
            let x = x + 18.0;
            o.text(
                (x, top - line / 2.0, x + text, top + line / 2.0),
                &a,
                Anchor::Start,
                look,
            );
            let y = top + h;
            o.text(
                (x, y - line / 2.0, x + text, y + line / 2.0),
                &b,
                Anchor::Start,
                look,
            );
        }
    } else if c.legend != Legend::None && nums.is_empty() {
        let entries: Vec<super::layout::Entry> = words
            .iter()
            .enumerate()
            .map(|(k, w)| {
                (
                    (*w).to_owned(),
                    super::layout::color(o.m, k),
                    super::layout::Key::Box,
                )
            })
            .collect();
        super::layout::legend(c.legend, &entries, &mut area, o);
    }
    let Some(g) = pick(c, d) else {
        return listed(d, area, &fill, o);
    };
    // データの提供元
    let small = super::TextLook {
        size: Some(6.0),
        ..o.looks.all
    };
    for t in [&g.credit, &c.plus.credit] {
        let h = o.height(small);
        // 同梱の形は、ファイルにある提供元のものではない
        if !g.own && !t.is_empty() && area.3 - area.1 > h * 8.0 {
            o.text((area.0, area.3 - h, area.2, area.3), t, Anchor::End, small);
            area.3 -= h;
        }
    }
    let mut hits: Vec<Option<usize>> = vec![None; g.places.len()];
    for (j, name) in d.cats.iter().enumerate() {
        if let Some(i) = g.find(name) {
            hits[i].get_or_insert(j);
        }
    }
    let g = &*g;
    let boxes: Vec<Option<(f32, f32, f32, f32)>> = g.places.iter().map(bounds).collect();
    let near: Vec<_> = if g.own {
        (g.places.iter().zip(&hits))
            .map(|(p, h)| h.and_then(|_| mainland(p, if g.states { 4.0 } else { 15.0 })))
            .collect()
    } else {
        boxes.clone()
    };
    let around = |only: bool| {
        (if only { &near } else { &boxes }.iter().zip(&hits))
            .filter(|b| !only || b.1.is_some())
            .filter_map(|b| *b.0)
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
    };
    let Some(whole) = around(false) else {
        return listed(d, area, &fill, o);
    };
    // 値のある所だけが狭ければ、そこに寄せる
    let edge = if g.states { 0.04 } else { 0.15 };
    let view = match (&*c.plus.region, around(true)) {
        ("world", _) | (_, None) => whole,
        ("dataOnly", Some(b)) => b,
        (_, Some(b)) if g.states || b.2 - b.0 < 100.0 => {
            let m = ((b.2 - b.0).max(b.3 - b.1) * edge).max(edge * 6.0);
            (b.0 - m, (b.1 - m).max(-85.0), b.2 + m, (b.3 + m).min(85.0))
        }
        _ => whole,
    };
    let flat = match &*c.plus.projection {
        "mercator" => Flat::Mercator,
        "miller" => Flat::Miller,
        "robinson" => Flat::Robinson,
        "albers" if view.2 - view.0 < 180.0 => Flat::albers(view),
        // 東西に広い国は、傾いて見えないように
        _ if g.states && view.2 - view.0 >= 40.0 && view.2 - view.0 < 180.0 => Flat::albers(view),
        _ if view.2 - view.0 < 100.0 => Flat::Mercator,
        _ => Flat::Robinson,
    };
    // 見える範囲（辺をたどって求める）
    let mut b = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for i in 0..=20 {
        let t = i as f32 / 20.0;
        let (x, y) = (
            view.0 + (view.2 - view.0) * t,
            view.1 + (view.3 - view.1) * t,
        );
        for p in [(x, view.1), (x, view.3), (view.0, y), (view.2, y)] {
            let q = flat.at(p);
            b = (b.0.min(q.0), b.1.min(q.1), b.2.max(q.0), b.3.max(q.1));
        }
    }
    let (w, h) = (f64::from(area.2 - area.0), f64::from(area.3 - area.1));
    let k = (w / (b.2 - b.0).max(1e-9)).min(h / (b.3 - b.1).max(1e-9));
    if !k.is_finite() || w < 5.0 || h < 5.0 {
        return;
    }
    let mid = ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
    let center = (f64::from(area.0) + w / 2.0, f64::from(area.1) + h / 2.0);
    let at = |p: (f32, f32)| {
        let q = flat.at(p);
        (
            (center.0 + (q.0 - mid.0) * k) as f32,
            (center.1 + (q.1 - mid.1) * k) as f32,
        )
    };
    // 値のない所を先に、広い所から順に
    let mut order: Vec<usize> = (0..g.places.len()).collect();
    let size = |i: usize| boxes[i].map_or(0.0, |b| (b.2 - b.0) * (b.3 - b.1));
    order.sort_by(|a, b| {
        // 同梱の地図は重ならず、国の中の国を後から描けばよい
        let first = |i: usize| !g.own && hits[i].is_some();
        (first(*a).cmp(&first(*b))).then(size(*b).total_cmp(&size(*a)))
    });
    let mut labels = Vec::new();
    for i in order {
        if hits[i].is_none() && c.plus.region == "dataOnly" {
            continue;
        }
        let paint = hits[i].and_then(fill).unwrap_or(0xDF_DFDF);
        let mut big: Option<(f32, (f32, f32))> = None;
        for r in &g.places[i].rings {
            // 画面で見分けられない点は省く
            let mut p: Vec<(f32, f32)> = Vec::new();
            for q in r.iter().map(|q| at(*q)) {
                if p.last()
                    .is_none_or(|l| (l.0 - q.0).abs() + (l.1 - q.1).abs() > 0.7)
                {
                    p.push(q);
                }
            }
            if p.len() < 3 {
                continue;
            }
            if let Some(p) = inside(&p, area) {
                let s = p
                    .iter()
                    .fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, q| {
                        (b.0.min(q.0), b.1.min(q.1), b.2.max(q.0), b.3.max(q.1))
                    });
                let a = (s.2 - s.0) * (s.3 - s.1);
                if big.is_none_or(|b| b.0 < a) {
                    big = Some((a, ((s.0 + s.2) / 2.0, (s.1 + s.3) / 2.0)));
                }
                let mut edge = p.clone();
                edge.push(p[0]);
                o.shapes.push(Shape::Polygon(p, paint));
                o.shapes.push(Shape::Line(edge, 0.5, 0xFF_FFFF));
            }
        }
        if let (Some(l), Some(j), Some((_, at))) = (&c.series[0].labels, hits[i], big) {
            labels.push((
                super::layout::label_text(l, (d, c.series[0].label_code.as_deref()), j, None, o),
                at,
                *l,
            ));
        }
    }
    for (text, at, mut l) in labels {
        l.look = label_look(&l, o);
        label_at(&text, at, &l, o);
    }
}

/// 枠の中に残る部分。
fn inside(p: &[(f32, f32)], b: Box4) -> Option<Vec<(f32, f32)>> {
    let mut p = p.to_vec();
    if p.iter()
        .all(|q| q.0 >= b.0 && q.0 <= b.2 && q.1 >= b.1 && q.1 <= b.3)
    {
        return Some(p);
    }
    // 4 つの辺で順に切る
    for (side, at) in [(0, b.0), (1, b.1), (2, b.2), (3, b.3)] {
        let v = |q: (f32, f32)| match side {
            0 => q.0 - at,
            1 => q.1 - at,
            2 => at - q.0,
            _ => at - q.1,
        };
        let mut out = Vec::with_capacity(p.len());
        for (i, &a) in p.iter().enumerate() {
            let z = p[(i + 1) % p.len()];
            let (da, dz) = (v(a), v(z));
            if da >= 0.0 {
                out.push(a);
            }
            if (da >= 0.0) != (dz >= 0.0) {
                let t = da / (da - dz);
                out.push((a.0 + (z.0 - a.0) * t, a.1 + (z.1 - a.1) * t));
            }
        }
        p = out;
        if p.len() < 3 {
            return None;
        }
    }
    Some(p)
}

/// 土地の形がないときの、値の一覧。
fn listed(d: &Points, area: Box4, fill: &dyn Fn(usize) -> Option<u32>, o: &mut Out<'_>) {
    let look = o.looks.all;
    let line = o.height(look);
    let head = "この名前の場所の形がないため、値の一覧で表示しています";
    o.text(
        (area.0, area.1, area.2, area.1 + line),
        head,
        Anchor::Middle,
        look,
    );
    let top = area.1 + line * 1.5;
    if area.3 - top < line {
        return;
    }
    let rows = (((area.3 - top) / (line * 1.3)) as usize).max(1);
    let n = d.cats.len().min(500);
    let cols = n.div_ceil(rows).clamp(1, 6);
    let w = (area.2 - area.0) / cols as f32;
    for j in 0..n.min(rows * cols) {
        let x = area.0 + w * (j / rows) as f32;
        let y = top + line * 1.3 * (j % rows) as f32;
        if let Some(c) = fill(j) {
            let r = (
                x + 2.0,
                y + line * 0.2,
                x + 2.0 + line * 0.6,
                y + line * 0.8,
            );
            o.shapes.push(Shape::Rect(r, c));
        }
        let v = match d.vals.get(j).copied().flatten() {
            Some(v) => number(v, d.format.as_deref(), o.m),
            None => String::new(),
        };
        let text = format!("{}  {v}", d.cats[j]);
        o.text((x + line, y, x + w, y + line), &text, Anchor::Start, look);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_countries() {
        let g = world().unwrap();
        assert_eq!(g.places.len(), 241);
        for (n, id) in [
            ("日本", "JPN"),
            ("japan", "JPN"),
            ("JP", "JPN"),
            ("アメリカ", "USA"),
            ("U.S.A.", "USA"),
            ("中国", "CHN"),
            ("台湾", "TWN"),
            ("韓国", "KOR"),
            ("北朝鮮", "PRK"),
            ("イギリス", "GBR"),
            ("トルコ", "TUR"),
            ("コンゴ", "COG"),
            ("コンゴ民主共和国", "COD"),
            ("ドミニカ共和国", "DOM"),
            ("ドミニカ国", "DMA"),
            ("南アフリカ", "ZAF"),
            ("シンガポール", "SGP"),
            ("Czech Republic", "CZE"),
        ] {
            let i = g.find(n).unwrap_or_else(|| panic!("{n}"));
            assert_eq!(g.places[i].id, id, "{n}");
        }
        for a in ALIASES {
            assert!(g.find(a.0).is_some(), "{} がない", a.0);
        }
        // 日本の範囲。離れた領土は、寄せる範囲に入れない
        let b = bounds(&g.places[g.find("日本").unwrap()]).unwrap();
        assert!(
            b.0 > 122.0 && b.2 < 154.0 && b.1 > 20.0 && b.3 < 46.0,
            "{b:?}"
        );
        let f = &g.places[g.find("フランス").unwrap()];
        assert!(bounds(f).unwrap().0 < -50.0 && mainland(f, 15.0).unwrap().0 > -10.0);
        for n in (0..WORLD.len()).step_by(999) {
            read_world(&WORLD[..n]);
            let mut b = WORLD.to_vec();
            b[n] ^= 0x55;
            read_world(&b);
        }
    }

    #[test]
    fn unpacks_points_and_matches_names() {
        // Excel が書いた並び（オランダの島）
        let p = unpack("04y8q38r8B8jz3Fp3vtuB0g4sB3gt_DslmqRox4hHw-9kI0z00C").unwrap();
        assert_eq!(p.len(), 9);
        assert_eq!((p[0], p[8]), ((4.65447, 52.95607), (4.65447, 52.95607)));
        assert_eq!(unpack("!"), None);
        assert_eq!(unpack(&"_".repeat(40)), None);
        let xml = "<a><geoCache><clear><geoData entityName=\"大韓民国\" entityId=\"7\"/>\
            <geoData entityName=\"東京都\" entityId=\"8\"/>\
            <geoHierarchyEntity entityName=\"South Korea\" entityId=\"7\"/>\
            <geoLocationQuery adminDistrict1=\"江戸\"/><geoLocation longitude=\"1\" latitude=\"2\"/>\
            <geoDataPointQuery longitude=\"1\" latitude=\"2\"/><geoDataPointToEntityQuery entityId=\"8\"/>\
            </clear></geoCache></a>";
        let g = Geo::of_xml(xml).unwrap();
        for (n, i) in [("韓国", 0), ("south korea", 0), ("東京", 1), ("江戸", 1)] {
            assert_eq!(g.find(n), Some(i), "{n}");
        }
        assert_eq!(g.find("火星"), None);
    }
}

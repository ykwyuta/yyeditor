//! 文字列の大小（並べ替え・比較の演算子・近似の検索）。
//!
//! 記号・数字・英字・かな・漢字の順。かなは読みの順で、同じ読みは清音・濁音、小さい字・大きい字、
//! 半角・全角、カタカナ・ひらがなの順（Excel の日本語の並びと同じ）。漢字は文字コードの順。
//! 等しいのは、大文字・小文字の違いだけの文字列に限る。

use std::cmp::Ordering;

/// 記号の順（`'` と `-` はほかがすべて同じときだけ比べる）。
const SYMBOLS: &str = " !\"#$%&()*,./:;?@[]^_`{|}~\\+<=>";
/// 半角カナ（U+FF66 から）と同じ字。
const HALF: &str = "をぁぃぅぇぉゃゅょっーあいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわん";
/// 濁音・半濁音と清音。
const VOICED: &str = "がかぎきぐくげけごこざさじしずすぜせぞそだたぢちづつでてどとばはびひぶふべへぼほぱはぴひぷふぺへぽほゔう";
const SMALL: &str = "ぁあぃいぅうぇえぉおっつゃやゅゆょよゎわゕかゖけ";
/// 段の母音（長音の読み）。
const VOWELS: [(&str, char); 5] = [
    ("あかさたなはまやらわ", 'あ'),
    ("いきしちにひみりゐ", 'い'),
    ("うくすつぬふむゆる", 'う'),
    ("えけせてねへめれゑ", 'え'),
    ("おこそとのほもよろを", 'お'),
];
const ACCENTS: [(&str, char); 6] = [
    ("àáâãäå", 'a'),
    ("ç", 'c'),
    ("èéêë", 'e'),
    ("ìíîï", 'i'),
    ("ñ", 'n'),
    ("òóôõö", 'o'),
];

/// 2 文字ずつの表から、組の後の字を引く。
fn pair(table: &str, c: char) -> Option<char> {
    let mut it = table.chars();
    while let (Some(a), Some(b)) = (it.next(), it.next()) {
        if a == c {
            return Some(b);
        }
    }
    None
}

/// 比べる 1 字: 読み・濁点など・字の種類。
#[derive(Clone, Copy)]
struct Key {
    first: u32,
    second: u8,
    third: u8,
}

struct Keys<I> {
    chars: I,
    kana: Option<char>,
}

impl<I: Iterator<Item = char>> Iterator for Keys<std::iter::Peekable<I>> {
    type Item = Key;

    fn next(&mut self) -> Option<Key> {
        let c = loop {
            match self.chars.next()? {
                '\'' | '-' => {}
                c => break c,
            }
        };
        let before = self.kana.take();
        // 全角の英数字・記号
        let (c, wide) = match c {
            '\u{FF01}'..='\u{FF5E}' => (char::from_u32(c as u32 - 0xFEE0).unwrap_or(c), 1),
            '\u{3000}' => (' ', 1),
            c => (c, 0),
        };
        let key = |first: u32, second: u8, third: u8| {
            Some(Key {
                first,
                second,
                third,
            })
        };
        if c.is_ascii() {
            return match SYMBOLS.find(c) {
                Some(i) => key(i as u32, 0, wide),
                None if c.is_ascii_alphanumeric() => key(0x2_0000 + c as u32, 0, wide),
                None => key(0x100 + c as u32, 0, wide),
            };
        }
        // かな
        let (kana, kind) = match c {
            '\u{3041}'..='\u{3096}' => (c, 2),
            '\u{30A1}'..='\u{30F6}' => (char::from_u32(c as u32 - 0x60).unwrap_or(c), 1),
            '\u{FF66}'..='\u{FF9D}' => (HALF.chars().nth(c as usize - 0xFF66).unwrap_or(c), 0),
            c => (c, 1),
        };
        if kana == 'ー' {
            let vowel = before.and_then(|b| {
                VOWELS
                    .iter()
                    .find(|(row, _)| row.contains(b))
                    .map(|(_, v)| *v)
            });
            self.kana = vowel;
            return key(0x2_0000 + vowel.unwrap_or(kana) as u32, 1, kind);
        }
        if ('\u{3041}'..='\u{3096}').contains(&kana) {
            let (base, mut second) = match pair(VOICED, kana) {
                Some(b) => (
                    b,
                    if "ぱぴぷぺぽ".contains(kana) {
                        2
                    } else {
                        1
                    },
                ),
                None => (kana, 0),
            };
            let (base, size) = match pair(SMALL, base) {
                Some(b) => (b, 0),
                None => (base, 3),
            };
            // 半角の濁点・半濁点、合成用の濁点・半濁点
            if let Some(mark) = self.chars.peek().and_then(|m| match m {
                '\u{FF9E}' | '\u{3099}' => Some(1),
                '\u{FF9F}' | '\u{309A}' => Some(2),
                _ => None,
            }) {
                self.chars.next();
                second = mark;
            }
            self.kana = Some(base);
            return key(0x2_0000 + base as u32, second, size + kind);
        }
        if let Some((_, base)) = ACCENTS.iter().find(|(all, _)| all.contains(c)) {
            return key(0x2_0000 + *base as u32, 1, 0);
        }
        // 記号は数字の前（和文の句読点・かっこ、そのほかの記号の順）
        let start = match c {
            '\u{3001}'..='\u{3004}' | '\u{3006}'..='\u{3040}' | '\u{FF61}'..='\u{FF65}' => 0x200,
            '\u{80}'..='\u{BF}' | '\u{2000}'..='\u{2BFF}' | '\u{30FB}' => 0x1_0000,
            _ => 0x2_0000,
        };
        key(start + c as u32, 0, 0)
    }
}

fn keys(s: &str) -> impl Iterator<Item = Key> {
    Keys {
        chars: s.chars().flat_map(char::to_lowercase).peekable(),
        kana: None,
    }
}

/// 文字列を比べる（大文字・小文字を区別しない）。
pub fn cmp_text(a: &str, b: &str) -> Ordering {
    // 英数字と空白だけなら、文字コードの順と同じ
    let plain = |s: &str| s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b' ');
    let codes = || {
        let x = a.chars().flat_map(char::to_lowercase);
        x.cmp(b.chars().flat_map(char::to_lowercase))
    };
    if a == b {
        return Ordering::Equal;
    }
    if plain(a) && plain(b) {
        return codes();
    }
    let (mut x, mut y) = (keys(a), keys(b));
    let (mut second, mut third) = (Ordering::Equal, Ordering::Equal);
    loop {
        match (x.next(), y.next()) {
            (Some(p), Some(q)) => {
                if p.first != q.first {
                    return p.first.cmp(&q.first);
                }
                second = second.then(p.second.cmp(&q.second));
                third = third.then(p.third.cmp(&q.third));
            }
            (None, None) => break,
            (p, _) => {
                return if p.is_none() {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
            }
        }
    }
    let marks = |s: &str| s.bytes().filter(|c| matches!(c, b'\'' | b'-')).count();
    second
        .then(third)
        .then_with(|| marks(a).cmp(&marks(b)))
        .then_with(codes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本物の Excel の `SORT` で確かめた順。
    #[test]
    fn order_is_the_same_as_excel() {
        for list in [
            "- -- 1 -1 １ a -a ａ ab a'b a-b b ァ ぁ ｱ ア あ アア アあ あア あい ｶ カ か ｶﾞ ガ が カア かあ カー がい かう き 亜",
            "! % （ 、 → 9 e é f z あ 漢",
            "a a_b a1",
        ] {
            let list: Vec<&str> = list.split(' ').collect();
            for (i, a) in list.iter().enumerate() {
                for (j, b) in list.iter().enumerate() {
                    assert_eq!(cmp_text(a, b), i.cmp(&j), "{a} {b}");
                }
            }
        }
        assert!(cmp_text("ＡbÉ", "ａBé").is_eq());
    }
}

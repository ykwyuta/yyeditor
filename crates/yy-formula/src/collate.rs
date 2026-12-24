//! 文字列の大小（並べ替え・比較の演算子・近似の検索）。
//!
//! 記号・数字・英字・かな・漢字の順。かなは読みの順で、同じ読みは清音・濁音、小さい字・大きい字、
//! 半角・全角、カタカナ・ひらがなの順（Excel の日本語の並びと同じ）。漢字は JIS の順（第 1 水準、
//! 第 2 水準、IBM 拡張）で、JIS にないものはその後に文字コードの順。
//! 等しいのは、大文字・小文字の違いだけの文字列に限る。

use std::cmp::{Ordering, Reverse};
use std::sync::OnceLock;

/// ほかがすべて同じときだけ比べる字。
const IGNORED: [char; 9] = ['\'', '＇', '-', '－', '−', '‐', '〜', '゛', '゜'];
/// 記号・数字・英字の順（空白の次から。空白で区切った組の中の違いは、ほかが同じときだけ比べる）。
const TABLE: &str = "!！ \"＂ #＃ $＄ %％ &＆ (（ )） *＊ ,， 、､ .． 。｡ /／ :： ;； ?？ @＠ [［ ＼ ]］ ^＾ _＿ `｀ {｛ |｜ }｝ ~～ ¡ ¦￤ \
    ¨ ¯￣ ´ ¸ ¿ ‖ ‘ ’ “ ” ′″ 〈 〉 ¢《￠ £￡ ¤》 \\¥￥ 「｢ 」｣ 『 』 【 】 〔 〕 〝 〟 〃 〆 +＋ <＜ =＝≠ >＞ ± « ≪ » \
    ≫ × ÷ ∀ ∂ ∃ ∇ ∈ ∋ ∑ √ ∝ ∟ ∠ ∥ ∧ ∨ ∩ ∪ ∫ ∮ ∴ ∵ ∽ ≒ ≡ ≦ ≧ ⊂ ⊃ ⊆ ⊇ ⊥ ⊿ ⌒ ■□ ▲△ ◯ ▼▽ ◆◇ ○◎● \
    ↑ →⇒ ↓ ← ⇔ ─━ │┃ ┌┏ ┐┓ └┗ ┘┛ ├┝┠┣ ┤┥┨┫ ┬┯┰┳ ┴┷┸┻ ┼┿╂╋ § © ¬￢ ® ° µ ¶ · ・･ ‥ … ∬ 〒 〓 ☆ ★ \
    ♀ ♂ ♪ ♭ ♯ † ‡ ‰ ※  0０〇 ¼ ½ ¾ 1¹①１ 2²②２ 3³③３ 4④４ 5⑤５ 6⑥６ 7⑦７ 8⑧８ 9⑨９ ⑩ ⑪ ⑫ ⑬ ⑭ ⑮ ⑯ ⑰ ⑱ ⑲ \
    ⑳ ⅰ ⅱ ⅲ ⅳ ⅴ ⅵ ⅶ ⅷ ⅸ ⅹ ∞ aａªáàâäãå æ bｂ cｃ℃ç ㏄ ㎝ dｄð eｅéèêë fｆ gｇ hｈ iｉíìîï jｊ kｋ ㎏ ㏍ ㎞ \
    lｌ mｍ㎡ ㎎ ㎜ nｎñ № oｏºóòôöõø pｐ qｑ rｒ sｓ ß tｔ þ ℡ uｕúùûü vｖ wｗ xｘ yｙýÿ zｚ";
/// 組の中で、濁点などと同じように比べる字（ほかは、全角・半角などと同じ）。
const ACCENTS: &str = "ðéèêëíìîïñóòôöõøúùûüÿýáàâäãåç";
/// かなの後、漢字の前に並ぶ記号。
const UNITS: &str = "㍉㌔㌢㍍㌘㌧㌃㌶㍑㍗㌍㌦㌣㌫㍊㌻";
const ERAS: &str = "㍾㍽㍼㍻";
/// 漢字 1 字と同じ位置の記号。
const CIRCLED: &str = "㊨右㊦下㈱株㊧左㊤上㈹代㊥中㈲有";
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

/// 比べる 1 字。始めの項目から順に、文字列全体で比べる。
#[derive(Clone, Copy, Default)]
struct Key {
    /// 読み・字の位置
    first: u32,
    /// 濁点など
    second: u8,
    /// 小さい字・大きい字・繰り返しの記号
    size: u8,
    /// カタカナ・ひらがな
    kana: u8,
    /// 半角・全角（並べ替えでは区別しない）
    width: u8,
}

/// 記号・数字・英字の位置（`TABLE` から作る）。
fn listed(c: char) -> Option<Key> {
    const SIZE: usize = 0x2700;
    static KEYS: OnceLock<Vec<Option<Key>>> = OnceLock::new();
    // 全角の字は表の後ろに続ける
    let slot = |c: char| match c {
        '\u{FF00}'..='\u{FFEF}' => Some(SIZE + c as usize - 0xFF00),
        '\u{0}'..'\u{2700}' => Some(c as usize),
        '\u{3000}'..='\u{303F}' => Some(SIZE + 0x100 + c as usize - 0x3000),
        '\u{338E}'..='\u{33CD}' => Some(SIZE + 0x140 + c as usize - 0x338E),
        '・' => Some(SIZE + 0x180),
        _ => None,
    };
    let keys = KEYS.get_or_init(|| {
        let mut keys = vec![None; SIZE + 0x181];
        let groups = std::iter::once(" \u{3000}").chain(TABLE.split_ascii_whitespace());
        for (first, group) in groups.enumerate() {
            for (at, c) in group.chars().enumerate() {
                let accent = ACCENTS.contains(c);
                let digit = group.starts_with(|c: char| c.is_ascii_digit());
                // 全角・半角の違い（丸付き・上付きの数字も同じ）と、そのほかの違い
                let (size, width) = match c {
                    _ if accent => (0, 0),
                    '\u{FF61}'..='\u{FF65}' => (0, 0),
                    '。' | '「' | '」' | '、' | '・' => (0, 1),
                    '\u{FF01}'..='\u{FFEF}' | '\u{3000}' => (0, 1),
                    '〇' => (3, 0),
                    _ if digit && at > 0 => (0, 2),
                    _ => (at as u8, 0),
                };
                if let Some(i) = slot(c) {
                    keys[i] = Some(Key {
                        first: first as u32,
                        second: if accent { at as u8 } else { 0 },
                        size,
                        kana: 0,
                        width,
                    });
                }
            }
        }
        keys
    });
    keys.get(slot(c)?).copied().flatten()
}

/// 漢字の位置（漢字でなければ `None`）。
fn kanji(c: char) -> Option<u32> {
    const FIRST: usize = 0x4E00;
    static RANKS: OnceLock<Vec<u16>> = OnceLock::new();
    let code = c as u32;
    let ranks = || {
        RANKS.get_or_init(|| {
            // 文字コード 0x4E00–0xA000 と、互換漢字（0xF900–0xFB00）
            let mut ranks = vec![0; 0xA000 - FIRST + 0x200];
            // 「仝」だけは記号の行にあり、始めに並ぶ
            ranks['仝' as usize - FIRST] = 1;
            let mut next = 2;
            for lead in (0x88..=0x9F).chain(0xE0..=0xEE) {
                for trail in (0x40..=0x7E).chain(0x80..=0xFC) {
                    // 第 1 水準の前と、第 2 水準の後の記号の行は除く
                    if (lead, trail) < (0x88, 0x9F) || matches!(lead, 0xEB | 0xEC) {
                        continue;
                    }
                    let (text, _) = yy_encoding::decode_all(
                        yy_encoding::Encoding::Cp932,
                        &[lead, trail],
                        false,
                    );
                    let Some(c) = std::str::from_utf8(&text).ok().and_then(|t| {
                        let mut t = t.chars();
                        t.next().filter(|_| t.next().is_none())
                    }) else {
                        continue;
                    };
                    let slot = match c as usize {
                        c @ FIRST..0xA000 => c - FIRST,
                        c @ 0xF900..0xFB00 => 0xA000 - FIRST + c - 0xF900,
                        _ => continue,
                    };
                    if ranks[slot] == 0 {
                        ranks[slot] = next;
                        next += 1;
                    }
                }
            }
            ranks
        })
    };
    let ranked = |slot: usize, rest: u32| {
        Some(match ranks()[slot] {
            0 => rest,
            rank => 0x3_0000 + u32::from(rank) * 2,
        })
    };
    match code {
        0x4E00..0xA000 => ranked(code as usize - FIRST, 0x3_4000 + code),
        0x3400..0x4DC0 => Some(0x3_E000 + code - 0x3400),
        0xF900..0xFB00 => ranked(
            code as usize - 0xF900 + 0xA000 - FIRST,
            0x4_0000 + code - 0xF900,
        ),
        _ => None,
    }
}

/// ひらがなの清音の大きい字、清音・濁音・半濁音（0〜2）、小さい字・大きい字（0・1）。
fn sound(kana: char) -> (char, u8, u8) {
    static SOUNDS: OnceLock<Vec<(char, u8, u8)>> = OnceLock::new();
    let sounds = SOUNDS.get_or_init(|| {
        ('\u{3041}'..='\u{3096}')
            .map(|kana| {
                let (base, second) = match pair(VOICED, kana) {
                    Some(b) if "ぱぴぷぺぽ".contains(kana) => (b, 2),
                    Some(b) => (b, 1),
                    None => (kana, 0),
                };
                match pair(SMALL, base) {
                    Some(b) => (b, second, 0),
                    None => (base, second, 1),
                }
            })
            .collect()
    });
    sounds[kana as usize - 0x3041]
}

struct Keys<I> {
    chars: I,
    /// 前の字がかなだったときの、清音の大きい字
    kana: Option<char>,
    /// 前の字の位置
    last: Option<u32>,
}

impl<I: Iterator<Item = char>> Keys<std::iter::Peekable<I>> {
    fn key(&mut self) -> Option<Key> {
        let c = loop {
            match self.chars.next()? {
                c if IGNORED.contains(&c) => {}
                c => break c,
            }
        };
        let before = self.kana.take();
        let key = |first: u32| {
            Some(Key {
                first,
                ..Key::default()
            })
        };
        // 多い漢字は、ほかの表を見ない
        if ('\u{4E00}'..'\u{A000}').contains(&c) {
            return key(kanji(c)?);
        }
        if let Some(k) = listed(c) {
            return Some(k);
        }
        // 前の字の繰り返し（前の字がなければ最後に並ぶ）
        let mark = "―々ーｰゝヽゞヾ".chars().position(|m| m == c);
        if let Some(i) = mark {
            return Some(match (before, self.last, i) {
                (Some(b), _, 0 | 2 | 3) => {
                    let vowel = VOWELS
                        .iter()
                        .find(|(row, _)| row.contains(b))
                        .map_or(b, |(_, v)| *v);
                    self.kana = Some(vowel);
                    Key {
                        first: 0x2_0000 + vowel as u32,
                        second: 1,
                        width: u8::from(i != 3),
                        ..Key::default()
                    }
                }
                (Some(b), _, 4..) => {
                    self.kana = before;
                    Key {
                        first: 0x2_0000 + b as u32,
                        second: u8::from(i >= 6),
                        size: 2,
                        kana: u8::from(matches!(c, 'ゝ' | 'ゞ')),
                        width: 1,
                    }
                }
                (_, Some(first), _) => Key {
                    first,
                    size: if matches!(i, 0 | 2) { 1 } else { 1 + i as u8 },
                    ..Key::default()
                },
                _ => return key(0x5_0000),
            });
        }
        // かな
        let (kana, katakana, width) = match c {
            '\u{3041}'..='\u{3096}' => (c, false, 1),
            '\u{30A1}'..='\u{30F6}' => (char::from_u32(c as u32 - 0x60).unwrap_or(c), true, 1),
            '\u{FF66}'..='\u{FF9D}' => {
                (HALF.chars().nth(c as usize - 0xFF66).unwrap_or(c), true, 0)
            }
            c => (c, false, 1),
        };
        if ('\u{3041}'..='\u{3096}').contains(&kana) {
            let (base, mut second, size) = sound(kana);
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
            return Some(Key {
                first: 0x2_0000 + base as u32,
                second,
                size,
                kana: u8::from(!katakana),
                width,
            });
        }
        if let Some(first) = kanji(c) {
            return key(first);
        }
        if let Some(first) = pair(CIRCLED, c).and_then(kanji) {
            return key(first + 1);
        }
        let at = |list: &str| list.chars().position(|x| x == c).map(|i| i as u32);
        if let Some(i) = at(UNITS) {
            return key(0x2_3098 + i);
        }
        if let Some(i) = at(ERAS) {
            return key(0x2_F000 + i);
        }
        // 表にない記号は数字の前（和文の句読点・かっこ、そのほかの記号の順）
        let start = match c {
            '\u{0}'..='\u{BF}' | '\u{3001}'..='\u{3004}' | '\u{3006}'..='\u{3040}' => 0x1000,
            '\u{2000}'..='\u{2BFF}' => 0x1000,
            _ => 0x2_0000,
        };
        key(start + c as u32)
    }
}

impl<I: Iterator<Item = char>> Iterator for Keys<std::iter::Peekable<I>> {
    type Item = Key;

    fn next(&mut self) -> Option<Key> {
        let key = self.key()?;
        self.last = Some(key.first);
        Some(key)
    }
}

fn keys(s: &str) -> impl Iterator<Item = Key> {
    Keys {
        chars: s.chars().flat_map(char::to_lowercase).peekable(),
        kana: None,
        last: None,
    }
}

/// 文字列を比べる（大文字・小文字を区別しない）。比較の演算子と `MATCH` などの順。
pub fn cmp_text(a: &str, b: &str) -> Ordering {
    compare(a, b, false)
}

/// 並べ替えの順。[`cmp_text`] と違い、全角・半角だけが違う文字列は同じとみなす。
pub fn sort_text(a: &str, b: &str) -> Ordering {
    compare(a, b, true)
}

/// 小文字にし、全角・半角などの違いをなくした字（`XLOOKUP`・`UNIQUE` などが同じ値とみなすもの）。
/// 小文字にしただけのものと同じなら `None`。
pub(crate) fn fold(s: &str) -> Option<String> {
    if s.is_ascii() {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    let mut changed = false;
    for c in s.chars().flat_map(char::to_lowercase) {
        let to = match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{3000}' => ' ',
            '①'..='⑨' => char::from_u32(c as u32 - '①' as u32 + '1' as u32).unwrap_or(c),
            '¹' => '1',
            '²' => '2',
            '³' => '3',
            '｡' => '。',
            '｢' => '「',
            '｣' => '」',
            '､' => '、',
            '･' => '・',
            '¥' | '￥' => '\\',
            '￠' => '¢',
            '￡' => '£',
            '￢' => '¬',
            '￣' => '¯',
            '￤' => '¦',
            '―' | 'ｰ' => 'ー',
            'ς' => 'σ',
            '\u{FF66}'..='\u{FF9D}' => HALF
                .chars()
                .nth(c as usize - 0xFF66)
                .and_then(|c| char::from_u32(c as u32 + 0x60))
                .unwrap_or(c),
            // 前のかなと合わせた字
            '゛' | '\u{3099}' | 'ﾞ' | '゜' | '\u{309A}' | 'ﾟ' => {
                let voiced = matches!(c, '゛' | '\u{3099}' | 'ﾞ');
                let joined = out.chars().next_back().and_then(|k| voice(k, voiced));
                if let Some(k) = joined {
                    out.pop();
                    out.push(k);
                    changed = true;
                    continue;
                }
                c
            }
            c => c,
        };
        changed |= to != c;
        out.push(to);
    }
    changed.then_some(out)
}

/// 清音のかなに濁点・半濁点を付けた字。
fn voice(kana: char, voiced: bool) -> Option<char> {
    let shift = match kana {
        '\u{30A1}'..='\u{30F6}' => 0x60,
        _ => 0,
    };
    let base = char::from_u32(kana as u32 - shift)?;
    let mut it = VOICED.chars();
    while let (Some(a), Some(b)) = (it.next(), it.next()) {
        if b == base && "ぱぴぷぺぽ".contains(a) != voiced {
            return char::from_u32(a as u32 + shift);
        }
    }
    None
}

/// かなの種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kana {
    Katakana,
    /// 半角カタカナ
    Half,
    Hiragana,
}

/// かなの種類を揃える（ほかの字はそのまま）。
pub fn kana(s: &str, to: Kana) -> String {
    let shift = |c: char, n: i32| char::from_u32((c as i32 + n) as u32).unwrap_or(c);
    let full = s.chars().map(|c| match c {
        'ぁ'..='ゖ' | 'ゝ' | 'ゞ' if to != Kana::Hiragana => shift(c, 0x60),
        'ァ'..='ヶ' | 'ヽ' | 'ヾ' if to == Kana::Hiragana => shift(c, -0x60),
        c => c,
    });
    if to != Kana::Half {
        return full.collect();
    }
    let mut out = String::with_capacity(s.len());
    for c in full {
        let hira = if ('ァ'..='ヶ').contains(&c) {
            shift(c, -0x60)
        } else {
            c
        };
        let (base, mark) = match pair(VOICED, hira) {
            Some(b) if "ぱぴぷぺぽ".contains(hira) => (b, "ﾟ"),
            Some(b) => (b, "ﾞ"),
            None => (hira, ""),
        };
        match HALF.chars().position(|h| h == base) {
            Some(i) => {
                out.push(shift('\u{FF66}', i as i32));
                out.push_str(mark);
            }
            None => out.push(c),
        }
    }
    out
}

/// 大文字・小文字と、全角・半角を区別せずに等しいか。
pub(crate) fn same_text(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    let whole = |s: &str| fold(s).unwrap_or_else(|| s.to_lowercase());
    whole(a) == whole(b)
}

/// 前の字によらずに順の決まる字か（英数字と、記号でないかな・漢字）。
fn starts(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '\u{3041}'..='\u{3096}' | '\u{30A1}'..='\u{30F6}' | '\u{4E00}'..'\u{A000}')
}

fn compare(a: &str, b: &str, loose: bool) -> Ordering {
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
    // 同じ始まりは飛ばす（繰り返しの記号や濁点は前の字で決まるので、かな・漢字などの始まる所まで戻る）
    let mut skip = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    while skip > 0 && !(a.is_char_boundary(skip) && b.is_char_boundary(skip)) {
        skip -= 1;
    }
    let from = a[..skip]
        .char_indices()
        .rev()
        .find(|(_, c)| starts(*c))
        .map_or(0, |(i, _)| i);
    let (mut x, mut y) = (keys(&a[from..]), keys(&b[from..]));
    let mut rest = [Ordering::Equal; 4];
    loop {
        match (x.next(), y.next()) {
            (Some(p), Some(q)) => {
                if p.first != q.first {
                    return p.first.cmp(&q.first);
                }
                for (o, now) in rest.iter_mut().zip([
                    p.second.cmp(&q.second),
                    p.size.cmp(&q.size),
                    p.kana.cmp(&q.kana),
                    p.width.cmp(&q.width),
                ]) {
                    *o = o.then(now);
                }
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
    if loose {
        rest[3] = Ordering::Equal;
    }
    // どの字の位置も同じ文字列（`①` と `¹`、`ー` と `―`）は等しい
    let [second, size, kana, width] = rest;
    second
        .then(size)
        .then(kana)
        .then(width)
        .then_with(|| marks(a, loose).cmp(&marks(b, loose)))
}

/// 無視する記号の位置と種類。後ろにある記号ほど小さい（`ab` < `ab-` < `a-b` < `-ab`）。
fn marks(s: &str, loose: bool) -> Vec<(Reverse<usize>, usize)> {
    let mut at = 0;
    let mut list = Vec::new();
    for c in s.chars() {
        match IGNORED.iter().position(|m| *m == c) {
            // 全角・半角だけの違い
            Some(i) if loose && matches!(i, 1 | 3) => list.push((Reverse(at), i - 1)),
            Some(i) => list.push((Reverse(at), i)),
            None => at += 1,
        }
    }
    list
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
            "→ ・ ☆ ① 9 あ あ・い あ☆い あい",
            "ab ab' ab- ab-- a'b a'b- a'-b a-b a-b' a-b- a-'b a--b 'ab 'a-b -ab -ab- -a'b -a-b --ab",
            "佐 佐― 佐々 佐佐木 佐々木 佐左 佐鎖 佐渡 佐藤 佐伯 佐熙 佐纊 佐龥",
            "z ω я あ う ヴ ろ わ ゐ を ん ㍉ ㌢ ㌃ ㌻ ㄅ 가 ㍻ 亜 羽 ㈱ 熙 丂 鿋 㐂 𠮷 ―",
            "か かあ かか カヽ かゝ かが かゞ がゝ かき かん",
            "０a 〇a 0b ① １a ①a 1b",
            "1a ¹a 1b",
            "ｃa ℃a ça cb ea ｅa éa eb",
            "あ あ〜 あ゛ あ～い あーい あい あ‐い あ〜い い",
            "（株） Ａ社 b社 かんじ 株式会社 ㈱ 幹事 感じ 漢 漢字 監事 第1 第10 第２ 第一 第三",
            "( ) 、 。 ? 「 」 〒 ☆ ★ ※ 0 ½ 1 ① ９ ⑩ ⑳ ⅰ ∞ a № 亜",
        ] {
            let list: Vec<&str> = list.split(' ').collect();
            for (i, a) in list.iter().enumerate() {
                for (j, b) in list.iter().enumerate() {
                    assert_eq!(cmp_text(a, b), i.cmp(&j), "{a} {b}");
                }
            }
        }
        for (a, b) in [
            ("1a", "１a"),
            ("ア", "ｱ"),
            ("(株)", "（株）"),
            ("①", "1"),
            ("。", "｡"),
        ] {
            assert!(cmp_text(a, b).is_ne() && sort_text(a, b).is_eq(), "{a} {b}");
        }
        for (a, b) in [
            ("ア", "あ"),
            ("か", "が"),
            ("a", "a-"),
            ("０", "〇"),
            ("■", "□"),
        ] {
            assert!(cmp_text(a, b).is_lt() && sort_text(a, b).is_lt(), "{a} {b}");
        }
        assert!(
            cmp_text("あー", "あ―").is_eq()
                && cmp_text("ー", "―").is_eq()
                && cmp_text("株式", "㈱").is_lt()
        );
        assert!(cmp_text("1", "１").is_lt() && cmp_text("１", "①").is_lt());
        assert!(cmp_text("ＡbÉ", "ａBé").is_eq());
    }
}

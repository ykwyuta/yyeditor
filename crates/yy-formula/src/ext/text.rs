//! 文字列の関数。文字の位置・数は Excel と同じく UTF-16 の単位で数える。

use yy_numfmt::format::parsed;
use yy_numfmt::{FmtValue, general};

use super::{done, lift, matrix, n, n_or, s};
use yy_encoding::Encoding;

use crate::eval::{Context, eval, num, text as to_text};
use crate::func::{MAX_TEXT, missing, opt_num, round_to};
use crate::parse::{Expr, Rounding};
use crate::{Error, Val};

type R = Result<Val, Error>;

fn u16s(t: &str) -> Vec<u16> {
    t.encode_utf16().collect()
}

fn from16(u: &[u16]) -> Val {
    Val::text(&String::from_utf16_lossy(u))
}

/// 0 以上の整数の引数（文字の数など）。
pub(super) fn count(v: &[Val], i: usize, default: f64, cx: &Context<'_>) -> Result<usize, Error> {
    let x = n_or(v, i, default, cx)?.trunc();
    if x < 0.0 {
        return Err(Error::Value);
    }
    Ok(x.min(1e9) as usize)
}

/// 1 以上の位置の引数。
pub(super) fn position(v: &[Val], i: usize, cx: &Context<'_>) -> Result<usize, Error> {
    match count(v, i, 1.0, cx)? {
        0 => Err(Error::Value),
        p => Ok(p),
    }
}

pub(super) fn checked(t: String) -> R {
    if t.len() > MAX_TEXT && t.encode_utf16().count() > MAX_TEXT {
        return Err(Error::Value);
    }
    Ok(Val::text(&t))
}

pub(super) fn len(v: &[Val], _: &Context<'_>) -> R {
    Ok(Val::Num(s(v, 0)?.encode_utf16().count() as f64))
}

pub(super) fn left(v: &[Val], cx: &Context<'_>) -> R {
    let t = u16s(&s(v, 0)?);
    let k = count(v, 1, 1.0, cx)?.min(t.len());
    Ok(from16(&t[..k]))
}

pub(super) fn right(v: &[Val], cx: &Context<'_>) -> R {
    let t = u16s(&s(v, 0)?);
    let k = count(v, 1, 1.0, cx)?.min(t.len());
    Ok(from16(&t[t.len() - k..]))
}

pub(super) fn mid(v: &[Val], cx: &Context<'_>) -> R {
    let t = u16s(&s(v, 0)?);
    let from = (position(v, 1, cx)? - 1).min(t.len());
    let to = from.saturating_add(count(v, 2, 0.0, cx)?).min(t.len());
    Ok(from16(&t[from..to]))
}

/// 日本語の環境でのバイト数（半角 1・全角 2）。
pub(super) fn width(c: char) -> usize {
    if c.is_ascii() || ('\u{FF61}'..='\u{FF9F}').contains(&c) {
        1
    } else {
        2 * c.len_utf16()
    }
}

/// バイトの位置で切り出す（全角の途中で切れた部分は空白）。
pub(super) fn bytes(t: &str, from: usize, to: usize) -> Val {
    let mut out = String::new();
    let mut at = 0;
    for c in t.chars() {
        let end = at + width(c);
        if at >= from && end <= to {
            out.push(c);
        } else if at < to && end > from {
            out.extend(std::iter::repeat_n(' ', end.min(to) - at.max(from)));
        }
        at = end;
    }
    Val::text(&out)
}

pub(super) fn lenb(v: &[Val], _: &Context<'_>) -> R {
    Ok(Val::Num(s(v, 0)?.chars().map(width).sum::<usize>() as f64))
}

pub(super) fn leftb(v: &[Val], cx: &Context<'_>) -> R {
    Ok(bytes(&s(v, 0)?, 0, count(v, 1, 1.0, cx)?))
}

pub(super) fn rightb(v: &[Val], cx: &Context<'_>) -> R {
    let t = s(v, 0)?;
    let all: usize = t.chars().map(width).sum();
    Ok(bytes(&t, all.saturating_sub(count(v, 1, 1.0, cx)?), all))
}

pub(super) fn midb(v: &[Val], cx: &Context<'_>) -> R {
    let from = position(v, 1, cx)? - 1;
    Ok(bytes(
        &s(v, 0)?,
        from,
        from.saturating_add(count(v, 2, 0.0, cx)?),
    ))
}

/// 部分の並びの位置。
fn find_in(hay: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    if from > hay.len() {
        return None;
    }
    if needle.is_empty() {
        return Some(from);
    }
    hay[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

pub(super) fn find(v: &[Val], cx: &Context<'_>) -> R {
    let (needle, hay) = (u16s(&s(v, 0)?), u16s(&s(v, 1)?));
    let from = position(v, 2, cx)? - 1;
    find_in(&hay, &needle, from)
        .map(|p| Val::Num((p + 1) as f64))
        .ok_or(Error::Value)
}

pub(super) fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

pub(super) fn search(v: &[Val], cx: &Context<'_>) -> R {
    let (pat, hay) = (s(v, 0)?, s(v, 1)?);
    let from = position(v, 2, cx)? - 1;
    if pat.contains(['*', '?', '~']) {
        let pat = format!("{pat}*");
        let mut at = 0;
        for (i, c) in hay.char_indices() {
            if at >= from && crate::wildcard_match(&pat, &hay[i..]) {
                return Ok(Val::Num((at + 1) as f64));
            }
            at += c.len_utf16();
        }
        return Err(Error::Value);
    }
    let fold = |t: &str| -> Vec<u16> {
        let l: String = t.chars().map(lower).collect();
        u16s(&l)
    };
    find_in(&fold(&hay), &fold(&pat), from)
        .map(|p| Val::Num((p + 1) as f64))
        .ok_or(Error::Value)
}

pub(super) fn replace(v: &[Val], cx: &Context<'_>) -> R {
    let t = u16s(&s(v, 0)?);
    let from = (position(v, 1, cx)? - 1).min(t.len());
    let to = from.saturating_add(count(v, 2, 0.0, cx)?).min(t.len());
    let mut out = t[..from].to_vec();
    out.extend(u16s(&s(v, 3)?));
    out.extend(&t[to..]);
    checked(String::from_utf16_lossy(&out))
}

pub(super) fn substitute(v: &[Val], cx: &Context<'_>) -> R {
    let (t, old, new) = (s(v, 0)?, s(v, 1)?, s(v, 2)?);
    let nth = match v.len() {
        4 => Some(position(v, 3, cx)?),
        _ => None,
    };
    if old.is_empty() {
        return Ok(Val::text(&t));
    }
    let Some(nth) = nth else {
        let hits = t.matches(&old).count();
        if t.len() + hits * new.len() > MAX_TEXT * 4 {
            return Err(Error::Value);
        }
        return checked(t.replace(&old, &new));
    };
    match t.match_indices(&old).nth(nth - 1) {
        Some((i, m)) => checked(format!("{}{new}{}", &t[..i], &t[i + m.len()..])),
        None => Ok(Val::text(&t)),
    }
}

/// `TRIM`: 前後の空白を除き、間の続いた空白は最初の 1 つにする（日本語の Excel と同じく全角の空白も）。
pub(super) fn trim(v: &[Val], _: &Context<'_>) -> R {
    let blank = |c: char| c == ' ' || c == '\u{3000}';
    let t = s(v, 0)?;
    let mut out = String::with_capacity(t.len());
    let mut last = false;
    for c in t.trim_matches(blank).chars() {
        if !(blank(c) && last) {
            out.push(c);
        }
        last = blank(c);
    }
    Ok(Val::text(&out))
}

pub(super) fn clean(v: &[Val], _: &Context<'_>) -> R {
    let t: String = s(v, 0)?.chars().filter(|c| *c >= ' ').collect();
    Ok(Val::text(&t))
}

pub(super) fn upper(v: &[Val], _: &Context<'_>) -> R {
    Ok(Val::text(&s(v, 0)?.to_uppercase()))
}

pub(super) fn lower_(v: &[Val], _: &Context<'_>) -> R {
    Ok(Val::text(&s(v, 0)?.to_lowercase()))
}

pub(super) fn proper(v: &[Val], _: &Context<'_>) -> R {
    let mut out = String::new();
    let mut word = false;
    for c in s(v, 0)?.chars() {
        if word {
            out.extend(c.to_lowercase());
        } else {
            out.extend(c.to_uppercase());
        }
        word = c.is_alphabetic();
    }
    Ok(Val::text(&out))
}

pub(super) fn rept(v: &[Val], cx: &Context<'_>) -> R {
    let (t, k) = (s(v, 0)?, count(v, 1, 0.0, cx)?);
    if t.encode_utf16().count().saturating_mul(k) > MAX_TEXT {
        return Err(Error::Value);
    }
    Ok(Val::text(&t.repeat(if t.is_empty() { 0 } else { k })))
}

pub(super) fn exact(v: &[Val], _: &Context<'_>) -> R {
    Ok(Val::Bool(s(v, 0)? == s(v, 1)?))
}

/// `TEXT(値, 表示形式)`。
pub(super) fn text(v: &[Val], cx: &Context<'_>) -> R {
    let code = s(v, 1)?;
    if code.is_empty() {
        return Ok(Val::text(""));
    }
    let f = parsed(&code);
    let r = match &v[0] {
        Val::Bool(_) => return Ok(Val::text(&s(v, 0)?)),
        Val::Text(t) => match num(&v[0], cx.sys) {
            Ok(x) => f.format(FmtValue::Number(x), cx.sys),
            Err(_) => f.format(FmtValue::Text(t), cx.sys),
        },
        x => f.format(FmtValue::Number(num(x, cx.sys)?), cx.sys),
    };
    if r.overflow {
        return Err(Error::Value);
    }
    Ok(Val::text(&r.text))
}

pub(super) fn value(v: &[Val], cx: &Context<'_>) -> R {
    match &v[0] {
        Val::Bool(_) => Err(Error::Value),
        x => num(x, cx.sys).map(Val::Num),
    }
}

pub(super) fn numbervalue(v: &[Val], _: &Context<'_>) -> R {
    let first = |i: usize, d: char| -> Result<char, Error> {
        if i < v.len() {
            s(v, i)?.chars().next().ok_or(Error::Value)
        } else {
            Ok(d)
        }
    };
    let (dec, group) = (first(1, '.')?, first(2, ',')?);
    let mut t: String = s(v, 0)?.chars().filter(|c| !c.is_whitespace()).collect();
    if t.is_empty() {
        return Ok(Val::Num(0.0));
    }
    let mut scale = 1.0;
    while t.ends_with('%') {
        t.pop();
        scale /= 100.0;
    }
    let mut out = String::new();
    let mut after = false;
    for c in t.chars() {
        if c == dec {
            if after {
                return Err(Error::Value);
            }
            after = true;
            out.push('.');
        } else if c == group {
            if after {
                return Err(Error::Value);
            }
        } else if c.is_ascii_digit() || matches!(c, '+' | '-' | 'e' | 'E') {
            out.push(c);
        } else {
            return Err(Error::Value);
        }
    }
    out.parse::<f64>()
        .map(|x| Val::Num(x * scale))
        .map_err(|_| Error::Value)
}

/// `CHAR`: ASCII と半角カタカナ（日本語の Windows の文字コードの 1 バイトの範囲）。
/// `CHAR`: 1〜255 は 1 バイトの文字、ほかは JIS コード（日本語版の Excel と同じ。33〜152 区は機種依存文字）。
pub(super) fn char_(v: &[Val], cx: &Context<'_>) -> R {
    let x = n(v, 0, cx)?.trunc();
    let c = match x {
        x if (1.0..=128.0).contains(&x) || x == 160.0 || (253.0..=255.0).contains(&x) => x as u32,
        x if (161.0..=223.0).contains(&x) => 0xFF61 + (x as u32 - 161),
        x if (129.0..=252.0).contains(&x) => 0x20,
        x if (256.0..65536.0).contains(&x) => {
            let (hi, lo) = ((x as u32 >> 8) as u8, x as u32 as u8);
            if !(0x21..=0x98).contains(&hi) || !(0x21..=0x7E).contains(&lo) {
                return Err(Error::Value);
            }
            let row = (hi - 0x21) / 2;
            let lead = row + if row < 0x1F { 0x81 } else { 0xC1 };
            let trail = match (hi % 2 == 1, lo) {
                (true, ..0x60) => lo + 0x1F,
                (true, _) => lo + 0x20,
                (false, _) => lo + 0x7E,
            };
            // 割り当てのない所は「・」
            let (t, _) = yy_encoding::decode_all(Encoding::Cp932, &[lead, trail], false);
            let t = String::from_utf8_lossy(&t);
            let mut it = t.chars();
            match (it.next(), it.next()) {
                (Some(c), None) if c != '\u{FFFD}' => c as u32,
                _ => 0x30FB,
            }
        }
        _ => return Err(Error::Value),
    };
    Ok(Val::text(
        &char::from_u32(c).ok_or(Error::Value)?.to_string(),
    ))
}

/// `CODE`: 先頭の文字の番号（[`char_`] の逆。JIS にない文字は 63）。
pub(super) fn code(v: &[Val], _: &Context<'_>) -> R {
    let c = s(v, 0)?.chars().next().ok_or(Error::Value)?;
    match c {
        '\u{81}'..='\u{9F}' => return Ok(Val::Num(0.0)),
        '\u{A0}' | '\u{FD}'..='\u{FF}' => return Ok(Val::Num(f64::from(c as u32))),
        // CP932 の 0xA0・0xFD〜0xFF を表す外字
        '\u{F8F0}' => return Ok(Val::Num(160.0)),
        '\u{F8F1}'..='\u{F8F3}' => return Ok(Val::Num(f64::from(c as u32 - 0xF8F1 + 253))),
        _ => {}
    }
    let mut buf = [0; 4];
    let b = yy_encoding::encode_all(
        Encoding::Cp932,
        c.encode_utf8(&mut buf).as_bytes(),
        yy_encoding::EscapeMode::Literal,
    );
    Ok(Val::Num(match b.as_deref() {
        Ok([x]) => f64::from(*x),
        // 似た文字への置き換え（`¥` → `￥` など）はしない
        Ok(b @ [lead, trail])
            if yy_encoding::decode_all(Encoding::Cp932, b, false).0
                == c.encode_utf8(&mut [0; 4]).as_bytes() =>
        {
            let row = lead - if *lead < 0xA0 { 0x81 } else { 0xC1 };
            let mut hi = u32::from(row) * 2 + 0x21;
            let lo = if *trail >= 0x9F {
                hi += 1;
                trail - 0x7E
            } else {
                trail - if *trail > 0x7F { 0x20 } else { 0x1F }
            };
            f64::from(hi * 256 + u32::from(lo))
        }
        _ => 63.0,
    }))
}

pub(super) fn unichar(v: &[Val], cx: &Context<'_>) -> R {
    let x = n(v, 0, cx)?.trunc();
    if !(1.0..=1_114_111.0).contains(&x) {
        return Err(Error::Value);
    }
    let c = char::from_u32(x as u32).ok_or(Error::NA)?;
    // 文字に割り当てないと決められた番号
    if matches!(c, '\u{FDD0}'..='\u{FDEF}') || (c as u32) & 0xFFFE == 0xFFFE {
        return Err(Error::NA);
    }
    Ok(Val::text(&c.to_string()))
}

pub(super) fn unicode(v: &[Val], _: &Context<'_>) -> R {
    let c = s(v, 0)?.chars().next().ok_or(Error::Value)?;
    Ok(Val::Num(f64::from(c as u32)))
}

/// 桁数 `d` の固定小数（`commas` は桁区切り）。絶対値の文字列。
fn fixed_text(x: f64, d: i32, commas: bool) -> String {
    let t = format!(
        "{:.*}",
        d.max(0) as usize,
        round_to(x.abs(), d, Rounding::HalfUp)
    );
    if !commas {
        return t;
    }
    let (int, frac) = t.split_once('.').map_or((&*t, ""), |(a, b)| (a, b));
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if !frac.is_empty() {
        out.push('.');
        out.push_str(frac);
    }
    out
}

fn digits(v: &[Val], i: usize, default: f64, cx: &Context<'_>) -> Result<i32, Error> {
    let d = n_or(v, i, default, cx)?.trunc();
    if d > 127.0 {
        return Err(Error::Value);
    }
    Ok(d.max(-308.0) as i32)
}

fn negative(x: f64, d: i32) -> bool {
    round_to(x, d, Rounding::HalfUp) < 0.0
}

pub(super) fn fixed(v: &[Val], cx: &Context<'_>) -> R {
    let (x, d) = (n(v, 0, cx)?, digits(v, 1, 2.0, cx)?);
    let commas = n_or(v, 2, 0.0, cx)? == 0.0;
    let sign = if negative(x, d) { "-" } else { "" };
    checked(format!("{sign}{}", fixed_text(x, d, commas)))
}

pub(super) fn dollar(v: &[Val], cx: &Context<'_>) -> R {
    let (x, d) = (n(v, 0, cx)?, digits(v, 1, 2.0, cx)?);
    let t = fixed_text(x, d, true);
    checked(if negative(x, d) {
        format!("(${t})")
    } else {
        format!("${t}")
    })
}

pub(super) fn yen(v: &[Val], cx: &Context<'_>) -> R {
    let (x, d) = (n(v, 0, cx)?, digits(v, 1, 0.0, cx)?);
    let sign = if negative(x, d) { "-" } else { "" };
    checked(format!("¥{sign}{}", fixed_text(x, d, true)))
}

/// 全角カタカナ・記号と半角の対応（半角の並びの順。濁点・半濁点の付く字は別に扱う）。
const KANA: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン゛゜";
/// 濁点の付く字とその元。
const DAKU: &str =
    "ヴウガカギキグクゲケゴコザサジシズスゼセゾソダタヂチヅツデテドトバハビヒブフベヘボホ";
const HANDAKU: &str = "パハピヒプフペヘポホ";

fn half_kana(c: char) -> Option<char> {
    let i = KANA.chars().position(|k| k == c)?;
    char::from_u32(0xFF61 + i as u32)
}

/// 濁点・半濁点の付く字を、元の字にする。
fn base_of(table: &str, c: char) -> Option<char> {
    let mut it = table.chars();
    while let (Some(v), Some(b)) = (it.next(), it.next()) {
        if v == c {
            return Some(b);
        }
    }
    None
}

fn voiced(table: &str, base: char) -> Option<char> {
    let mut it = table.chars();
    while let (Some(v), Some(b)) = (it.next(), it.next()) {
        if b == base {
            return Some(v);
        }
    }
    None
}

pub(super) fn asc(v: &[Val], _: &Context<'_>) -> R {
    let mut out = String::new();
    for c in s(v, 0)?.chars() {
        match c {
            '\u{FF01}'..='\u{FF5E}' => {
                out.push(char::from_u32(c as u32 - 0xFEE0).unwrap_or(c));
            }
            '\u{3000}' => out.push(' '),
            '￥' => out.push('\\'),
            '’' => out.push('\''),
            '”' => out.push('"'),
            c => {
                if let Some(h) = half_kana(c) {
                    out.push(h);
                } else if let Some(h) = base_of(DAKU, c).and_then(half_kana) {
                    out.push(h);
                    out.push('ﾞ');
                } else if let Some(h) = base_of(HANDAKU, c).and_then(half_kana) {
                    out.push(h);
                    out.push('ﾟ');
                } else {
                    out.push(c);
                }
            }
        }
    }
    checked(out)
}

pub(super) fn jis(v: &[Val], _: &Context<'_>) -> R {
    let mut out = String::new();
    let t = s(v, 0)?;
    let mut it = t.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            ' ' => out.push('\u{3000}'),
            '\\' => out.push('￥'),
            '\'' => out.push('’'),
            '"' => out.push('”'),
            '!'..='~' => out.push(char::from_u32(c as u32 + 0xFEE0).unwrap_or(c)),
            '\u{FF61}'..='\u{FF9F}' => {
                let full = KANA.chars().nth(c as usize - 0xFF61).unwrap_or(c);
                let with = match it.peek() {
                    Some('ﾞ') => voiced(DAKU, full),
                    Some('ﾟ') => voiced(HANDAKU, full),
                    _ => None,
                };
                if with.is_some() {
                    it.next();
                }
                out.push(with.unwrap_or(full));
            }
            c => out.push(c),
        }
    }
    checked(out)
}

/// `TEXTBEFORE`・`TEXTAFTER`。
fn around(args: &[Expr], cx: &Context<'_>, before: bool) -> Val {
    let go = || -> R {
        let delims: Vec<String> = matrix(&args[1], cx)?
            .data
            .iter()
            .map(|d| to_text(d.cell()))
            .collect::<Result<_, _>>()?;
        let nth = opt_num(args, 2, 1.0, cx)?.trunc();
        if nth == 0.0 {
            return Err(Error::Value);
        }
        let fold = opt_num(args, 3, 0.0, cx)? != 0.0;
        let match_end = opt_num(args, 4, 0.0, cx)? != 0.0;
        let key = |t: &str| -> Vec<char> {
            if fold {
                t.chars().map(lower).collect()
            } else {
                t.chars().collect()
            }
        };
        let keys: Vec<Vec<char>> = delims.iter().map(|d| key(d)).collect();
        Ok(lift(&[eval(&args[0], cx)], &|v| {
            let t = match to_text(v[0].cell()) {
                Ok(t) => t,
                Err(e) => return Val::Err(e),
            };
            let chars: Vec<char> = t.chars().collect();
            let hay = key(&t);
            // 区切りの位置（始め・終わり）
            let mut hits: Vec<(usize, usize)> = Vec::new();
            if keys.iter().any(Vec::is_empty) {
                hits.push(if nth > 0.0 {
                    (0, 0)
                } else {
                    (hay.len(), hay.len())
                });
            } else {
                let mut i = 0;
                while i < hay.len() {
                    let hit = keys
                        .iter()
                        .filter(|k| hay[i..].starts_with(k))
                        .map(Vec::len)
                        .max();
                    match hit {
                        Some(l) => {
                            hits.push((i, i + l));
                            i += l;
                        }
                        None => i += 1,
                    }
                }
                if match_end {
                    if nth > 0.0 {
                        hits.push((hay.len(), hay.len()));
                    } else {
                        hits.insert(0, (0, 0));
                    }
                }
            }
            let k = (nth.abs() - 1.0).min(1e9) as usize;
            let hit = if nth > 0.0 {
                hits.get(k)
            } else {
                hits.iter().rev().nth(k)
            };
            match hit {
                Some(&(a, b)) => {
                    let part = if before { &chars[..a] } else { &chars[b..] };
                    Val::text(&part.iter().collect::<String>())
                }
                None if missing(args, 5) => Val::Err(Error::NA),
                None => eval(&args[5], cx),
            }
        }))
    };
    done(go())
}

pub(super) fn textbefore(args: &[Expr], cx: &Context<'_>) -> Val {
    around(args, cx, true)
}

pub(super) fn textafter(args: &[Expr], cx: &Context<'_>) -> Val {
    around(args, cx, false)
}

/// `VALUETOTEXT`・`ARRAYTOTEXT` の形式（0 は簡潔、1 は厳密。ほかは `#VALUE!`）。
pub(super) fn strict(v: &Val, cx: &Context<'_>) -> Result<bool, Error> {
    match crate::eval::num(v, cx.sys)?.trunc() {
        0.0 => Ok(false),
        1.0 => Ok(true),
        _ => Err(Error::Value),
    }
}

/// `VALUETOTEXT(値, [形式])`: 形式 1 は文字列を引用符で囲む。
pub(super) fn valuetotext(v: &[Val], cx: &Context<'_>) -> R {
    let strict = strict(v.get(1).unwrap_or(&Val::Empty), cx)?;
    Ok(Val::text(&match &v[0] {
        Val::Err(e) => e.text().to_owned(),
        Val::Num(x) => general(*x),
        Val::Text(t) if strict => format!("\"{}\"", t.replace('"', "\"\"")),
        x => to_text(x.cell())?,
    }))
}

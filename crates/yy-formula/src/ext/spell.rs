//! 数の読み・ローマ数字・バイト単位の検索など、文字列の関数の残り。

use super::text::{bytes, checked, count, lower, position, width};
use super::{done, n, n_or, s};
use crate::eval::{Context, eval, number_text};
use crate::func::{opt_num, round_to};
use crate::parse::{Expr, Rounding};
use crate::{Error, Val};

type R = Result<Val, Error>;

/// 整数の数字の並び（15 けたで丸める）。
fn digits(x: f64) -> Vec<usize> {
    let t = format!("{x:.14e}");
    let (d, e) = t.split_once('e').unwrap_or((&t, "0"));
    let whole = e.parse::<usize>().map_or(0, |e| e + 1);
    let mut out: Vec<usize> = d
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|c| usize::from(c - b'0'))
        .collect();
    out.resize(whole.max(1), 0);
    out
}

/// タイ語の数字と位。
const THAI: [&str; 10] = [
    "ศูนย์",
    "หนึ่ง",
    "สอง",
    "สาม",
    "สี่",
    "ห้า",
    "หก",
    "เจ็ด",
    "แปด",
    "เก้า",
];
const THAI_UNITS: [&str; 6] = ["", "สิบ", "ร้อย", "พัน", "หมื่น", "แสน"];

fn thai(d: &[usize], out: &mut String) {
    let mut seen = false;
    for (i, &k) in d.iter().enumerate() {
        let left = d.len() - 1 - i;
        let place = left % 6;
        match (k, place) {
            (0, _) => {}
            (1, 0) if seen => out.push_str("เอ็ด"),
            (1, 1) => out.push_str("สิบ"),
            (2, 1) => out.push_str("ยี่สิบ"),
            _ => {
                out.push_str(THAI[k]);
                out.push_str(THAI_UNITS[place]);
            }
        }
        seen |= k > 0;
        if left > 0 && place == 0 {
            out.push_str("ล้าน");
        }
    }
}

/// 数値をタイ語の金額（バーツ・サタン）にする。
pub(super) fn bahttext(v: &[Val], cx: &Context<'_>) -> R {
    let x = n(v, 0, cx)?;
    let r = round_to(x.abs(), 2, Rounding::HalfUp);
    let satang = ((r - r.trunc()) * 100.0).round();
    let mut out = String::from(if x < 0.0 { "ลบ" } else { "" });
    if r >= 1.0 {
        thai(&digits(r.trunc()), &mut out);
    } else if satang == 0.0 {
        out.push_str(THAI[0]);
    }
    if r >= 1.0 || satang == 0.0 {
        out.push_str("บาท");
    }
    if satang > 0.0 {
        thai(&digits(satang), &mut out);
        out.push_str("สตางค์");
    } else {
        out.push_str("ถ้วน");
    }
    checked(out)
}

/// `NUMBERSTRING(数値, 種類)`: 1 は一二三、2 は壱弐参、3 は位を付けない。
pub(super) fn numberstring(v: &[Val], cx: &Context<'_>) -> R {
    let (x, kind) = (n(v, 0, cx)?, n(v, 1, cx)?.trunc());
    if x < 0.0 || !(1.0..=3.0).contains(&kind) {
        return Err(Error::Num);
    }
    let formal = kind == 2.0;
    let (names, small, large) = if formal {
        (
            "〇壱弐参四伍六七八九",
            ["", "拾", "百", "阡"],
            ["", "萬", "億", "兆"],
        )
    } else {
        (
            "〇一二三四五六七八九",
            ["", "十", "百", "千"],
            ["", "万", "億", "兆"],
        )
    };
    let names: Vec<char> = names.chars().collect();
    let d = digits((x + 0.5).floor());
    let mut out = String::new();
    if kind == 3.0 || d == [0] {
        out.extend(d.iter().map(|k| names[*k]));
        return checked(out);
    }
    // 4 けたずつ（兆より上は 1 つの組にする）
    let top = d.len().saturating_sub(12);
    let (head, rest) = d.split_at(top);
    let mut groups: Vec<&[usize]> = vec![head];
    let first = rest.len() % 4;
    groups.extend((!rest[..first].is_empty()).then_some(&rest[..first]));
    groups.extend(rest[first..].chunks(4));
    let last = groups.len() - 1;
    for (i, g) in groups.into_iter().enumerate() {
        if g.iter().all(|k| *k == 0) {
            continue;
        }
        if g.len() > 4 {
            out.extend(g.iter().map(|k| names[*k]));
        } else {
            for (j, &k) in g.iter().enumerate() {
                let place = g.len() - 1 - j;
                if k == 0 {
                    continue;
                }
                if k > 1 || place == 0 || formal {
                    out.push(names[k]);
                }
                out.push_str(small[place]);
            }
        }
        out.push_str(if i == 0 { large[3] } else { large[last - i] });
    }
    checked(out)
}

/// URL に書けるように `%XX` にする。
pub(super) fn encodeurl(v: &[Val], _: &Context<'_>) -> R {
    let mut out = String::new();
    for b in s(v, 0)?.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    checked(out)
}

/// `from` バイト目から後ろの文字の位置（バイトの位置・文字列の位置）。
fn places(t: &str, from: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut at = 0;
    t.char_indices()
        .map(move |(i, c)| {
            let here = at;
            at += width(c);
            (here, i)
        })
        .filter(move |(b, _)| *b >= from)
}

pub(super) fn findb(v: &[Val], cx: &Context<'_>) -> R {
    let (pat, t) = (s(v, 0)?, s(v, 1)?);
    let from = position(v, 2, cx)? - 1;
    let all = t.chars().map(width).sum();
    places(&t, from)
        .chain((from <= all).then_some((all, t.len())))
        .find(|(_, i)| t[*i..].starts_with(&*pat))
        .map(|(b, _)| Val::Num((b + 1) as f64))
        .ok_or(Error::Value)
}

pub(super) fn searchb(v: &[Val], cx: &Context<'_>) -> R {
    let (pat, t) = (s(v, 0)?, s(v, 1)?);
    let from = position(v, 2, cx)? - 1;
    let wild = pat.contains(['*', '?', '~']);
    let any = format!("{pat}*");
    let starts = |t: &str| {
        let mut it = t.chars();
        pat.chars()
            .all(|p| it.next().is_some_and(|c| lower(c) == lower(p)))
    };
    places(&t, from)
        .find(|(_, i)| {
            if wild {
                crate::wildcard_match(&any, &t[*i..])
            } else {
                starts(&t[*i..])
            }
        })
        .map(|(b, _)| Val::Num((b + 1) as f64))
        .ok_or(Error::Value)
}

pub(super) fn replaceb(v: &[Val], cx: &Context<'_>) -> R {
    let t = s(v, 0)?;
    let from = position(v, 1, cx)? - 1;
    let to = from.saturating_add(count(v, 2, 0.0, cx)?);
    let (Val::Text(a), Val::Text(b)) = (bytes(&t, 0, from), bytes(&t, to, usize::MAX)) else {
        return Err(Error::Value);
    };
    checked(format!("{a}{}{b}", s(v, 3)?))
}

const ROMAN: [(char, u32); 7] = [
    ('M', 1000),
    ('D', 500),
    ('C', 100),
    ('L', 50),
    ('X', 10),
    ('V', 5),
    ('I', 1),
];

/// `ROMAN(数値, [書式])`: 書式が大きいほど、離れた字を前に置いて短く書く。
pub(super) fn roman(v: &[Val], cx: &Context<'_>) -> R {
    let x = n(v, 0, cx)?.trunc();
    let form = match v.get(1) {
        Some(Val::Bool(b)) => f64::from(if *b { 0u8 } else { 4 }),
        _ => n_or(v, 1, 0.0, cx)?.trunc(),
    };
    if !(0.0..4000.0).contains(&x) || !(0.0..=4.0).contains(&form) {
        return Err(Error::Value);
    }
    // 1 字と、小さい字を前に置いた 2 字の組
    let mut parts: Vec<(u32, String)> = ROMAN.iter().map(|(c, k)| (*k, c.to_string())).collect();
    for (i, (big, k)) in ROMAN.iter().enumerate() {
        // ふつうに前に置ける字（1・10・100）
        let near = i + if i % 2 == 0 { 2 } else { 1 };
        for (small, j) in ROMAN.iter().skip(near).take(form as usize + 1) {
            parts.push((k - j, format!("{small}{big}")));
        }
    }
    parts.sort_by_key(|p| std::cmp::Reverse(p.0));
    let mut left = x as u32;
    let mut out = String::new();
    while let Some((k, t)) = parts.iter().find(|p| p.0 <= left && p.0 > 0) {
        out.push_str(t);
        left -= k;
    }
    Ok(Val::text(&out))
}

/// ローマ数字を数値にする（後ろにより大きい字があれば引く）。
pub(super) fn arabic(v: &[Val], _: &Context<'_>) -> R {
    let Val::Text(t) = &v[0] else {
        return match &v[0] {
            Val::Empty => Ok(Val::Num(0.0)),
            _ => Err(Error::Value),
        };
    };
    if t.chars().count() > 255 {
        return Err(Error::Value);
    }
    let t = t.trim_matches(' ');
    let (t, sign) = match t.strip_prefix('-') {
        Some("") => return Err(Error::Num),
        Some(t) => (t, -1.0),
        None => (t, 1.0),
    };
    let (mut sum, mut most) = (0.0, 0);
    for c in t.chars().rev() {
        let k = ROMAN
            .iter()
            .find(|r| r.0 == c.to_ascii_uppercase())
            .ok_or(Error::Value)?
            .1;
        if k < most {
            sum -= f64::from(k);
        } else {
            sum += f64::from(k);
            most = k;
        }
    }
    Ok(Val::Num(sign * sum))
}

/// `ARRAYTOTEXT(配列, [形式])`: 0 は `, ` で並べ、1 は配列の書き方にする。
pub(super) fn arraytotext(args: &[Expr], cx: &Context<'_>) -> Val {
    let go = || -> R {
        let v = eval(&args[0], cx);
        if let Val::Err(e) = v {
            return Err(e);
        }
        let strict = match opt_num(args, 1, 0.0, cx)?.trunc() {
            0.0 => false,
            1.0 => true,
            _ => return Err(Error::Value),
        };
        let m = super::to_matrix(v)?;
        let mut out = String::from(if strict { "{" } else { "" });
        for (i, v) in m.data.iter().enumerate() {
            if i > 0 {
                out.push_str(match (strict, i % m.cols) {
                    (false, _) => ", ",
                    (true, 0) => ";",
                    (true, _) => ",",
                });
            }
            match v {
                Val::Err(e) => out.push_str(e.text()),
                Val::Num(x) => out.push_str(&number_text(*x, 20)),
                Val::Text(t) if strict => {
                    out.push('"');
                    out.push_str(&t.replace('"', "\"\""));
                    out.push('"');
                }
                v => out.push_str(&crate::eval::text(v.cell())?),
            }
            if out.len() > 4 * crate::func::MAX_TEXT {
                return Err(Error::Value);
            }
        }
        if strict {
            out.push('}');
        }
        checked(out)
    };
    done(go())
}

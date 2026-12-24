//! 日付・時刻の関数。

use yy_numfmt::date::{
    datetime_from_serial, days_from_civil, serial_from_date, time_fraction, valid_date, weekday,
};
use yy_numfmt::{DateSystem, Parsed};

use super::{done, lift, n, n_or, s};
use crate::eval::{Context, eval, num};
use crate::func::missing;
use crate::parse::Expr;
use crate::{Error, Val};

type R = Result<Val, Error>;

/// シリアル値の上限（9999/12/31 の次の日）。
const END: f64 = 2_958_466.0;

/// 日付の引数（時刻を切り捨てたシリアル値）。
pub(super) fn day(v: &[Val], i: usize, cx: &Context<'_>) -> Result<f64, Error> {
    let x = n(v, i, cx)?.floor();
    if (0.0..END).contains(&x) {
        Ok(x)
    } else {
        Err(Error::Num)
    }
}

pub(super) fn ymd(serial: f64, sys: DateSystem) -> Result<(i32, u32, u32), Error> {
    datetime_from_serial(sys, serial)
        .map(|d| (d.year, d.month, d.day))
        .ok_or(Error::Num)
}

/// 年・月（1〜12 の外は繰り上げる）・日（その月の外は日数として足す）のシリアル値。
fn from_parts(y: f64, m: f64, d: f64, sys: DateSystem) -> Result<f64, Error> {
    let months = y * 12.0 + m - 1.0;
    if !(1899.0 * 12.0..120_000.0).contains(&months) || d.abs() > 4e6 {
        return Err(Error::Num);
    }
    let (y, m) = ((months / 12.0).floor() as i32, (months % 12.0) as u32 + 1);
    let first = match serial_from_date(sys, y, m, 1) {
        Some(f) => f,
        // 日付の始まりより前の月は、その月の 1 日が負になる
        None => {
            let base = serial_from_date(sys, 1904, 1, 1).ok_or(Error::Num)?;
            let fake = f64::from(u8::from(sys == DateSystem::D1900));
            base - fake - (days_from_civil(1904, 1, 1) - days_from_civil(y, m, 1)) as f64
        }
    };
    let r = first + d - 1.0;
    if (0.0..END).contains(&r) {
        Ok(r)
    } else {
        Err(Error::Num)
    }
}

pub(super) fn date(v: &[Val], cx: &Context<'_>) -> R {
    let (y, m, d) = (
        n(v, 0, cx)?.trunc(),
        n(v, 1, cx)?.trunc(),
        n(v, 2, cx)?.trunc(),
    );
    if !(0.0..10_000.0).contains(&y) {
        return Err(Error::Num);
    }
    let y = if y < 1900.0 { y + 1900.0 } else { y };
    from_parts(y, m, d, cx.sys).map(Val::Num)
}

pub(super) fn time(v: &[Val], cx: &Context<'_>) -> R {
    let mut p = [0.0; 3];
    for (i, x) in p.iter_mut().enumerate() {
        *x = n(v, i, cx)?.trunc();
        if x.abs() > 32_767.0 {
            return Err(Error::Num);
        }
    }
    let secs = p[0] * 3600.0 + p[1] * 60.0 + p[2];
    if secs < 0.0 {
        return Err(Error::Num);
    }
    Ok(Val::Num(secs % 86_400.0 / 86_400.0))
}

/// 日付・時刻に読める文字列のシリアル値。
fn date_text(v: &[Val], cx: &Context<'_>) -> Result<f64, Error> {
    let Val::Text(t) = &v[0] else {
        return Err(Error::Value);
    };
    match yy_numfmt::parse_input(t, cx.sys) {
        Parsed::Number(x, Some(f)) if yy_numfmt::format::parsed(f).is_date() => Ok(x),
        _ => Err(Error::Value),
    }
}

pub(super) fn datevalue(v: &[Val], cx: &Context<'_>) -> R {
    date_text(v, cx).map(|x| Val::Num(x.floor()))
}

pub(super) fn timevalue(v: &[Val], cx: &Context<'_>) -> R {
    date_text(v, cx).map(|x| Val::Num(x - x.floor()))
}

pub(super) fn year(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Num(f64::from(ymd(day(v, 0, cx)?, cx.sys)?.0)))
}

pub(super) fn month(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Num(f64::from(ymd(day(v, 0, cx)?, cx.sys)?.1)))
}

pub(super) fn day_(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Num(f64::from(ymd(day(v, 0, cx)?, cx.sys)?.2)))
}

/// 時刻の秒（0〜86399。秒に丸める）。
fn secs(v: &[Val], cx: &Context<'_>) -> Result<u32, Error> {
    let x = n(v, 0, cx)?;
    if !(0.0..END).contains(&x) {
        return Err(Error::Num);
    }
    Ok(((x - x.floor()) * 86_400.0).round() as u32 % 86_400)
}

pub(super) fn hour(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Num(f64::from(secs(v, cx)? / 3600)))
}

pub(super) fn minute(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Num(f64::from(secs(v, cx)? / 60 % 60)))
}

pub(super) fn second(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Num(f64::from(secs(v, cx)? % 60)))
}

pub(super) fn today(_: &[Val], cx: &Context<'_>) -> R {
    let t = cx.now.ok_or(Error::Value)?;
    serial_from_date(cx.sys, t.year, t.month, t.day)
        .map(Val::Num)
        .ok_or(Error::Num)
}

pub(super) fn now(_: &[Val], cx: &Context<'_>) -> R {
    let t = cx.now.ok_or(Error::Value)?;
    let d = serial_from_date(cx.sys, t.year, t.month, t.day).ok_or(Error::Num)?;
    Ok(Val::Num(
        d + time_fraction(t.hour, t.minute, t.second, t.milli),
    ))
}

/// 曜日（0 = 日曜）。
fn dow(serial: f64, sys: DateSystem) -> Result<u32, Error> {
    weekday(sys, serial).ok_or(Error::Num)
}

pub(super) fn weekday_(v: &[Val], cx: &Context<'_>) -> R {
    let w = dow(day(v, 0, cx)?, cx.sys)?;
    let r = match n_or(v, 1, 1.0, cx)?.trunc() as i64 {
        1 | 17 => w + 1,
        2 | 11 => (w + 6) % 7 + 1,
        3 => (w + 6) % 7,
        t @ 12..=16 => (w + 7 - (t as u32 - 10)) % 7 + 1,
        _ => return Err(Error::Num),
    };
    Ok(Val::Num(f64::from(r)))
}

fn iso_week(serial: f64, sys: DateSystem) -> Result<f64, Error> {
    // 1900 年 1 月 1 日まで（Excel では日曜）は前の年の最後の週
    if sys == DateSystem::D1900 && serial < 2.0 {
        return Ok(52.0);
    }
    // その週の木曜の年の何週目か
    let w = (dow(serial, sys)? + 6) % 7;
    let thursday = serial - f64::from(w) + 3.0;
    let (y, ..) = ymd(thursday.max(0.0), sys)?;
    let first = from_parts(f64::from(y), 1.0, 1.0, sys)?;
    Ok(((thursday - first) / 7.0).floor() + 1.0)
}

pub(super) fn isoweeknum(v: &[Val], cx: &Context<'_>) -> R {
    iso_week(day(v, 0, cx)?, cx.sys).map(Val::Num)
}

pub(super) fn weeknum(v: &[Val], cx: &Context<'_>) -> R {
    super::own_errors(v)?;
    let d = day(v, 0, cx)?;
    // 週の始まりの曜日（0 = 日曜）
    let start = match n_or(v, 1, 1.0, cx)?.trunc() as i64 {
        1 | 17 => 0,
        2 => 1,
        t @ 11..=16 => t as u32 - 10,
        21 => return iso_week(d, cx.sys).map(Val::Num),
        _ => return Err(Error::Num),
    };
    let (y, ..) = ymd(d, cx.sys)?;
    let first = from_parts(f64::from(y), 1.0, 1.0, cx.sys)?;
    let lead = (dow(first, cx.sys)? + 7 - start) % 7;
    Ok(Val::Num(
        ((d - first + f64::from(lead)) / 7.0).floor() + 1.0,
    ))
}

pub(super) fn last_day(y: i32, m: u32) -> u32 {
    (28..=31).rev().find(|d| valid_date(y, m, *d)).unwrap_or(28)
}

/// `months` か月後の年・月。
fn add_months(v: &[Val], cx: &Context<'_>) -> Result<(i32, u32, u32), Error> {
    super::own_errors(v)?;
    let (y, m, d) = ymd(day(v, 0, cx)?, cx.sys)?;
    let k = n(v, 1, cx)?.trunc();
    if k.abs() > 120_000.0 {
        return Err(Error::Num);
    }
    let t = i64::from(y) * 12 + i64::from(m) - 1 + k as i64;
    if t < 0 {
        return Err(Error::Num);
    }
    Ok(((t / 12) as i32, (t % 12) as u32 + 1, d))
}

pub(super) fn edate(v: &[Val], cx: &Context<'_>) -> R {
    let (y, m, d) = add_months(v, cx)?;
    serial_from_date(cx.sys, y, m, d.min(last_day(y, m)).max(1))
        .map(Val::Num)
        .ok_or(Error::Num)
}

pub(super) fn eomonth(v: &[Val], cx: &Context<'_>) -> R {
    let (y, m, _) = add_months(v, cx)?;
    serial_from_date(cx.sys, y, m, last_day(y, m))
        .map(Val::Num)
        .ok_or(Error::Num)
}

pub(super) fn datedif(v: &[Val], cx: &Context<'_>) -> R {
    let (a, b) = (day(v, 0, cx)?, day(v, 1, cx)?);
    if a > b {
        return Err(Error::Num);
    }
    let ((y0, m0, d0), (y1, m1, d1)) = (ymd(a, cx.sys)?, ymd(b, cx.sys)?);
    let months = (y1 - y0) * 12 + m1 as i32 - m0 as i32 - i32::from(d1 < d0);
    let days = |y: i32, m: u32, d: u32| days_from_civil(y, m, d.max(1));
    Ok(Val::Num(match s(v, 2)?.to_ascii_uppercase().as_str() {
        "Y" => f64::from(months / 12),
        "M" => f64::from(months),
        "D" => b - a,
        "YM" => f64::from(months % 12),
        "MD" if d1 >= d0 => f64::from(d1 - d0),
        "MD" => {
            // 前の月の同じ日から
            let (y, m) = if m1 == 1 { (y1 - 1, 12) } else { (y1, m1 - 1) };
            (days(y1, m1, d1) - (days(y, m, 1) + i64::from(d0) - 1)) as f64
        }
        "YD" => {
            let y = if (m1, d1) < (m0, d0) { y1 - 1 } else { y1 };
            (days(y1, m1, d1) - (days(y, m0, 1) + i64::from(d0) - 1)) as f64
        }
        _ => return Err(Error::Num),
    }))
}

pub(super) fn days(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Num(day(v, 0, cx)? - day(v, 1, cx)?))
}

/// 1 年を 360 日とした日数。
fn diff360(a: (i32, u32, u32), b: (i32, u32, u32), european: bool) -> f64 {
    let ((y0, m0, mut d0), (mut y1, mut m1, mut d1)) = (a, b);
    if european {
        d0 = d0.min(30);
        d1 = d1.min(30);
    } else {
        if d0 == last_day(y0, m0) {
            d0 = 30;
        }
        if d1 == 31 {
            if d0 < 30 {
                d1 = 1;
                m1 += 1;
                if m1 > 12 {
                    m1 = 1;
                    y1 += 1;
                }
            } else {
                d1 = 30;
            }
        }
    }
    f64::from((y1 - y0) * 360 + (m1 as i32 - m0 as i32) * 30 + d1 as i32 - d0 as i32)
}

pub(super) fn days360(v: &[Val], cx: &Context<'_>) -> R {
    let (a, b) = (ymd(day(v, 0, cx)?, cx.sys)?, ymd(day(v, 1, cx)?, cx.sys)?);
    Ok(Val::Num(diff360(a, b, n_or(v, 2, 0.0, cx)? != 0.0)))
}

pub(super) fn is_leap(y: i32) -> bool {
    valid_date(y, 2, 29)
}

/// 米国（NASD）の 360 日の日数（どちらも 2 月の末日なら終わりも 30 日）。
pub(super) fn days_us(a: f64, b: f64, sys: DateSystem) -> Result<f64, Error> {
    let (mut p, mut q) = (ymd(a, sys)?, ymd(b, sys)?);
    let feb = |d: (i32, u32, u32)| d.1 == 2 && d.2 == last_day(d.0, 2);
    if feb(p) && feb(q) || q.2 == 31 && p.2 >= 30 {
        q.2 = 30;
    }
    if feb(p) {
        p.2 = 30;
    }
    p.2 = p.2.min(30);
    Ok(f64::from(
        (q.0 - p.0) * 360 + (q.1 as i32 - p.1 as i32) * 30 + q.2 as i32 - p.2 as i32,
    ))
}

/// 米国の 360 日の日数で、終わりの 31 日・2 月の末日も始めにかかわらず 30 日とするもの。
pub(super) fn days_us_ends(a: f64, b: f64, sys: DateSystem) -> Result<f64, Error> {
    let (p, q) = (ymd(a, sys)?, ymd(b, sys)?);
    let day = |(y, m, d): (i32, u32, u32)| {
        if m == 2 && d == last_day(y, 2) {
            30
        } else {
            d.min(30) as i32
        }
    };
    Ok(f64::from(
        (q.0 - p.0) * 360 + (q.1 as i32 - p.1 as i32) * 30 + day(q) - day(p),
    ))
}

/// ヨーロッパの 360 日の日数。
pub(super) fn days_eu(a: f64, b: f64, sys: DateSystem) -> Result<f64, Error> {
    Ok(diff360(ymd(a, sys)?, ymd(b, sys)?, true))
}

/// `k` か月後の日（月末の日は月末のまま）。
pub(super) fn month_after(d: f64, k: i32, sys: DateSystem) -> Result<f64, Error> {
    let (y, m, day) = ymd(d, sys)?;
    let t = y * 12 + m as i32 - 1 + k;
    let (y1, m1) = (t.div_euclid(12), t.rem_euclid(12) as u32 + 1);
    let last = last_day(y1, m1);
    let day = if day == last_day(y, m) {
        last
    } else {
        day.min(last)
    };
    serial_from_date(sys, y1, m1, day).ok_or(Error::Num)
}

/// `k` か月後の同じ日（その月になければ月末）。
pub(super) fn month_clip(d: f64, k: i32, sys: DateSystem) -> Result<f64, Error> {
    let (y, m, day) = ymd(d, sys)?;
    let t = y * 12 + m as i32 - 1 + k;
    let (y, m) = (t.div_euclid(12), t.rem_euclid(12) as u32 + 1);
    serial_from_date(sys, y, m, day.min(last_day(y, m))).ok_or(Error::Num)
}

/// `k` か月後の月の末日。
pub(super) fn month_last(d: f64, k: i32, sys: DateSystem) -> Result<f64, Error> {
    let (y, m, _) = ymd(d, sys)?;
    let t = y * 12 + m as i32 - 1 + k;
    let (y, m) = (t.div_euclid(12), t.rem_euclid(12) as u32 + 1);
    serial_from_date(sys, y, m, last_day(y, m)).ok_or(Error::Num)
}

/// 月末の日か。
pub(super) fn is_month_end(d: f64, sys: DateSystem) -> Result<bool, Error> {
    let (y, m, day) = ymd(d, sys)?;
    Ok(day == last_day(y, m))
}

/// 基準 1（実際の日数）の 1 年の日数。
pub(super) fn year_length(a: f64, b: f64, sys: DateSystem) -> Result<f64, Error> {
    let (p, q) = (ymd(a, sys)?, ymd(b, sys)?);
    let year_or_less = p.0 == q.0 || (p.0 + 1 == q.0 && (p.1, p.2) >= (q.1, q.2));
    Ok(if year_or_less {
        let leap = if p.0 == q.0 {
            is_leap(p.0)
        } else {
            (is_leap(p.0) && (p.1, p.2) <= (2, 29)) || (is_leap(q.0) && (q.1, q.2) >= (2, 29))
        };
        if leap { 366.0 } else { 365.0 }
    } else {
        let years = f64::from(q.0 - p.0 + 1);
        (days_from_civil(q.0 + 1, 1, 1) - days_from_civil(p.0, 1, 1)) as f64 / years
    })
}

/// `a`〜`b`（`a <= b`）の年数。
pub(super) fn year_fraction(a: f64, b: f64, basis: u8, sys: DateSystem) -> Result<f64, Error> {
    Ok(match basis {
        0 => days_us(a, b, sys)? / 360.0,
        1 => (b - a) / year_length(a, b, sys)?,
        2 => (b - a) / 360.0,
        3 => (b - a) / 365.0,
        4 => days_eu(a, b, sys)? / 360.0,
        _ => return Err(Error::Num),
    })
}

pub(super) fn yearfrac(v: &[Val], cx: &Context<'_>) -> R {
    super::own_errors(v)?;
    let basis = n_or(v, 2, 0.0, cx)?.trunc();
    if !(0.0..=4.0).contains(&basis) {
        return Err(Error::Num);
    }
    let (a, b) = (day(v, 0, cx)?, day(v, 1, cx)?);
    year_fraction(a.min(b), a.max(b), basis as u8, cx.sys).map(Val::Num)
}

/// 週末の曜日（0 = 日曜）の指定。
fn weekend(v: &Val, cx: &Context<'_>) -> Result<[bool; 7], Error> {
    let mut off = [false; 7];
    if let Val::Text(t) = v {
        // 月曜から 7 文字の 0・1
        let t = t.as_bytes();
        if t.len() != 7 || t.iter().any(|c| !matches!(c, b'0' | b'1')) {
            return Err(Error::Value);
        }
        for (i, c) in t.iter().enumerate() {
            off[(i + 1) % 7] = *c == b'1';
        }
        return Ok(off);
    }
    match num(v, cx.sys)?.trunc() as i64 {
        k @ 1..=7 => {
            off[(k as usize + 5) % 7] = true;
            off[(k as usize + 6) % 7] = true;
        }
        k @ 11..=17 => off[k as usize - 11] = true,
        _ => return Err(Error::Num),
    }
    Ok(off)
}

/// 営業日の数え方。
struct Work {
    off: [bool; 7],
    /// 祝日（並べて重複を除いたもの。週末は含まない）
    holidays: Vec<f64>,
}

impl Work {
    fn new(args: &[Expr], cx: &Context<'_>, intl: bool) -> Result<Work, Error> {
        let off = if intl && !missing(args, 2) {
            weekend(&eval(&args[2], cx), cx)?
        } else {
            weekend(&Val::Num(1.0), cx)?
        };
        let mut holidays = Vec::new();
        let at = if intl { 3 } else { 2 };
        if !missing(args, at) {
            let v = eval(&args[at], cx);
            let cells = match &v {
                Val::Array(a) => &a.data[..],
                v => std::slice::from_ref(v),
            };
            for c in cells {
                if *c != Val::Empty {
                    let d = num(c, cx.sys)?.floor();
                    if (0.0..END).contains(&d) && !off[dow(d, cx.sys)? as usize] {
                        holidays.push(d);
                    }
                }
            }
            holidays.sort_by(f64::total_cmp);
            holidays.dedup();
        }
        Ok(Work { off, holidays })
    }

    fn is_work(&self, d: f64, sys: DateSystem) -> Result<bool, Error> {
        Ok(!self.off[dow(d, sys)? as usize]
            && self.holidays.binary_search_by(|h| h.total_cmp(&d)).is_err())
    }

    /// `a`〜`b`（両端を含む）の営業日の数。
    fn count(&self, a: f64, b: f64, sys: DateSystem) -> Result<f64, Error> {
        let per_week = self.off.iter().filter(|o| !**o).count() as f64;
        let len = b - a + 1.0;
        let weeks = (len / 7.0).floor();
        let mut total = weeks * per_week;
        let mut d = a + weeks * 7.0;
        while d <= b {
            total += f64::from(u8::from(!self.off[dow(d, sys)? as usize]));
            d += 1.0;
        }
        let h =
            self.holidays.partition_point(|h| *h <= b) - self.holidays.partition_point(|h| *h < a);
        Ok(total - h as f64)
    }
}

fn networkdays_with(args: &[Expr], cx: &Context<'_>, intl: bool) -> Val {
    let w = match Work::new(args, cx, intl) {
        Ok(w) => w,
        Err(e) => return Val::Err(e),
    };
    lift(&[eval(&args[0], cx), eval(&args[1], cx)], &|v| {
        done((|| {
            let (a, b) = (day(v, 0, cx)?, day(v, 1, cx)?);
            let r = if a <= b {
                w.count(a, b, cx.sys)?
            } else {
                -w.count(b, a, cx.sys)?
            };
            Ok(Val::Num(if r == 0.0 { 0.0 } else { r }))
        })())
    })
}

pub(super) fn networkdays(args: &[Expr], cx: &Context<'_>) -> Val {
    networkdays_with(args, cx, false)
}

pub(super) fn networkdays_intl(args: &[Expr], cx: &Context<'_>) -> Val {
    networkdays_with(args, cx, true)
}

fn workday_with(args: &[Expr], cx: &Context<'_>, intl: bool) -> Val {
    let w = match Work::new(args, cx, intl) {
        Ok(w) => w,
        Err(e) => return Val::Err(e),
    };
    lift(&[eval(&args[0], cx), eval(&args[1], cx)], &|v| {
        done((|| {
            let mut d = day(v, 0, cx)?;
            let mut left = n(v, 1, cx)?.trunc();
            let step = if left < 0.0 { -1.0 } else { 1.0 };
            left = left.abs();
            if w.off.iter().all(|o| *o) {
                return Err(Error::Value);
            }
            // 1 日ずつ進める（日付の範囲は 300 万日なので有限）
            while left > 0.0 {
                d += step;
                if !(0.0..END).contains(&d) {
                    return Err(Error::Num);
                }
                if w.is_work(d, cx.sys)? {
                    left -= 1.0;
                }
            }
            Ok(Val::Num(d))
        })())
    })
}

pub(super) fn workday(args: &[Expr], cx: &Context<'_>) -> Val {
    workday_with(args, cx, false)
}

pub(super) fn workday_intl(args: &[Expr], cx: &Context<'_>) -> Val {
    workday_with(args, cx, true)
}

/// `DATESTRING`: 和暦の日付（日本語の Excel）。
pub(super) fn datestring(v: &[Val], cx: &Context<'_>) -> R {
    let d = day(v, 0, cx)?;
    let r = yy_numfmt::format::parsed("gggee\"年\"mm\"月\"dd\"日\"")
        .format(yy_numfmt::FmtValue::Number(d), cx.sys);
    if r.overflow {
        return Err(Error::Num);
    }
    Ok(Val::text(&r.text))
}

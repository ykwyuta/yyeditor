//! ODBC の接続から読む。
//!
//! ADO を通すと、長い文字列の化け・その後ろの列の抜け・時刻の抜けがあるので、Excel と同じく直接呼ぶ。

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use yy_sheet::pivot::Key;
use yy_sheet::pivot::data::{Given, dated};

use super::dbread::{MAX_CELLS, MAX_COLS, MAX_ROWS, Res, STEP};

type Handle = *mut c_void;

#[link(name = "odbc32.dll", kind = "raw-dylib", modifiers = "+verbatim")]
unsafe extern "system" {
    fn SQLAllocHandle(kind: i16, from: Handle, out: *mut Handle) -> i16;
    fn SQLFreeHandle(kind: i16, h: Handle) -> i16;
    fn SQLSetEnvAttr(h: Handle, attr: i32, v: *const c_void, n: i32) -> i16;
    fn SQLSetConnectAttrW(h: Handle, attr: i32, v: *const c_void, n: i32) -> i16;
    fn SQLSetStmtAttrW(h: Handle, attr: i32, v: *const c_void, n: i32) -> i16;
    fn SQLDriverConnectW(
        h: Handle,
        window: *const c_void,
        text: *const u16,
        n: i16,
        out: *mut u16,
        max: i16,
        got: *mut i16,
        prompt: u16,
    ) -> i16;
    fn SQLDisconnect(h: Handle) -> i16;
    fn SQLExecDirectW(h: Handle, sql: *const u16, n: i32) -> i16;
    fn SQLNumResultCols(h: Handle, n: *mut i16) -> i16;
    fn SQLDescribeColW(
        h: Handle,
        col: u16,
        name: *mut u16,
        max: i16,
        got: *mut i16,
        kind: *mut i16,
        size: *mut usize,
        digits: *mut i16,
        null: *mut i16,
    ) -> i16;
    fn SQLFetch(h: Handle) -> i16;
    fn SQLGetData(
        h: Handle,
        col: u16,
        kind: i16,
        to: *mut c_void,
        max: isize,
        got: *mut isize,
    ) -> i16;
    fn SQLGetDiagRecW(
        kind: i16,
        h: Handle,
        i: i16,
        state: *mut u16,
        native: *mut i32,
        text: *mut u16,
        max: i16,
        got: *mut i16,
    ) -> i16;
}

const ENV: i16 = 1;
const DBC: i16 = 2;
const STMT: i16 = 3;
const NO_DATA: i16 = 100;
const NULL: isize = -1;
const C_WCHAR: i16 = -8;
const C_DOUBLE: i16 = 8;
const C_TIMESTAMP: i16 = 93;
/// 1 つの文字列の長さの上限（Excel のセルの上限）。
const MAX_TEXT: usize = 32_767;

fn ok(r: i16) -> bool {
    matches!(r, 0 | 1)
}

/// 終わったら片付ける持ち手。
struct Own(i16, Handle, bool);

impl Own {
    fn new(kind: i16, from: Handle) -> Res<Own> {
        let mut h = null_mut();
        let r = unsafe { SQLAllocHandle(kind, from, &mut h) };
        if ok(r) && !h.is_null() {
            Ok(Own(kind, h, false))
        } else {
            Err("Windows のデータベースの部品（ODBC）を使えません".into())
        }
    }

    /// うまくいかなければ、相手の言う理由を返す。
    fn check(&self, r: i16) -> Res<()> {
        if ok(r) {
            return Ok(());
        }
        let mut all: Vec<String> = Vec::new();
        for i in 1..=4 {
            let mut state = [0u16; 6];
            let mut text = [0u16; 1024];
            let (mut native, mut n) = (0, 0);
            let r = unsafe {
                SQLGetDiagRecW(
                    self.0,
                    self.1,
                    i,
                    state.as_mut_ptr(),
                    &mut native,
                    text.as_mut_ptr(),
                    text.len() as i16,
                    &mut n,
                )
            };
            if !ok(r) {
                break;
            }
            let n = usize::try_from(n).unwrap_or(0).min(text.len() - 1);
            let t = String::from_utf16_lossy(&text[..n]).trim().to_owned();
            if !t.is_empty() && !all.contains(&t) {
                all.push(t);
            }
        }
        Err(match all.is_empty() {
            true => "データベースの答えを読めません".into(),
            false => all.join("\n"),
        })
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        unsafe {
            if self.2 {
                SQLDisconnect(self.1);
            }
            SQLFreeHandle(self.0, self.1);
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct Stamp {
    year: i16,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    nano: u32,
}

impl Stamp {
    fn key(&self) -> Key {
        // 1899 年 12 月 30 日からの日数
        let (m, d) = (i64::from(self.month), i64::from(self.day));
        let y = i64::from(self.year) - i64::from(m <= 2);
        let era = y.div_euclid(400);
        let year = y.rem_euclid(400);
        let day = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
        let days = era * 146_097 + year * 365 + year / 4 - year / 100 + day - 719_468 + 25_569;
        let seconds = f64::from(self.hour) * 3600.0
            + f64::from(self.minute) * 60.0
            + f64::from(self.second)
            + f64::from(self.nano) / 1e9;
        dated(days as f64 + seconds / 86_400.0).unwrap_or_else(|| {
            let mut t = format!("{:04}-{m:02}-{d:02}", self.year);
            if seconds > 0.0 {
                t.push_str(&format!(
                    " {:02}:{:02}:{:02}",
                    self.hour, self.minute, self.second
                ));
            }
            Key::Text(t.into())
        })
    }
}

/// 列の読み方。
enum How {
    Number,
    Date,
    Text,
    /// 番号（GUID）
    Id,
    /// 表に出せないもの
    Skip,
}

fn how(kind: i16) -> How {
    match kind {
        -7..=-5 | 2..=8 => How::Number,
        9 | 11 | 91 | 93 => How::Date,
        -4..=-2 => How::Skip,
        -11 => How::Id,
        _ => How::Text,
    }
}

fn value(s: &Own, col: u16, how: &How, buf: &mut [u16]) -> Res<Key> {
    let mut n = 0isize;
    let mut take = |kind: i16, to: *mut c_void, max: usize| -> Res<Option<(isize, bool)>> {
        let r = unsafe { SQLGetData(s.1, col, kind, to, max as isize, &mut n) };
        if r == NO_DATA {
            return Ok(None);
        }
        s.check(r)?;
        Ok((n != NULL).then_some((n, r == 1)))
    };
    Ok(match how {
        How::Skip => Key::Blank,
        How::Number => {
            let mut v = 0f64;
            match take(C_DOUBLE, (&raw mut v).cast(), size_of::<f64>())? {
                Some(_) if v.is_finite() => Key::Num(v),
                _ => Key::Blank,
            }
        }
        How::Date => {
            let mut v = Stamp::default();
            let got = take(C_TIMESTAMP, (&raw mut v).cast(), size_of::<Stamp>())?;
            got.map_or(Key::Blank, |_| v.key())
        }
        How::Text | How::Id => {
            let mut t: Vec<u16> = Vec::new();
            while let Some((n, more)) = take(C_WCHAR, buf.as_mut_ptr().cast(), size_of_val(buf))? {
                // 入りきらなければ、終わりの印の手前までが入っている
                let full = buf.len() - 1;
                let n = usize::try_from(n).map_or(full, |n| (n / 2).min(full));
                t.extend_from_slice(&buf[..n]);
                if !more || n == 0 || t.len() > MAX_TEXT {
                    break;
                }
            }
            t.truncate(MAX_TEXT);
            let t = String::from_utf16_lossy(&t);
            match t.as_str() {
                "" => Key::Blank,
                t if matches!(how, How::Id) => Key::Text(t.trim_matches(['{', '}']).into()),
                t => Key::Text(t.into()),
            }
        }
    })
}

/// つないで読む。
pub(super) fn read(connection: &str, sql: &str, go: &dyn Fn(usize) -> bool) -> Res<Vec<Given>> {
    let number = |n: usize| n as *const c_void;
    let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let env = Own::new(ENV, null_mut())?;
    // ODBC 3
    env.check(unsafe { SQLSetEnvAttr(env.1, 200, number(3), 0) })?;
    let mut con = Own::new(DBC, env.1)?;
    unsafe {
        // つなぐまでの秒数と、読むだけの指定（対応しない相手は無視する）
        SQLSetConnectAttrW(con.1, 103, number(15), 0);
        SQLSetConnectAttrW(con.1, 101, number(1), 0);
    }
    let text = wide(connection);
    let n = i16::try_from(text.len()).map_err(|_| "接続の書き方を読めません")?;
    let r = unsafe {
        SQLDriverConnectW(
            con.1,
            null(),
            text.as_ptr(),
            n,
            null_mut(),
            0,
            null_mut(),
            0,
        )
    };
    con.check(r)?;
    con.2 = true;
    if !go(0) {
        return Err("中止しました".into());
    }
    let s = Own::new(STMT, con.1)?;
    unsafe { SQLSetStmtAttrW(s.1, 0, number(300), 0) };
    let sql = wide(sql);
    let n = i32::try_from(sql.len()).map_err(|_| "命令が長すぎます")?;
    s.check(unsafe { SQLExecDirectW(s.1, sql.as_ptr(), n) })?;
    let mut n = 0;
    s.check(unsafe { SQLNumResultCols(s.1, &mut n) })?;
    if !(1..=MAX_COLS).contains(&i32::from(n)) {
        return Err("列の数が多すぎるか、列がありません".into());
    }
    let mut out = Vec::new();
    let mut hows = Vec::new();
    for c in 1..=n as u16 {
        let mut name = [0u16; 512];
        let (mut got, mut kind, mut size, mut digits, mut null) = (0, 0, 0, 0, 0);
        s.check(unsafe {
            SQLDescribeColW(
                s.1,
                c,
                name.as_mut_ptr(),
                name.len() as i16,
                &mut got,
                &mut kind,
                &mut size,
                &mut digits,
                &mut null,
            )
        })?;
        let got = usize::try_from(got).unwrap_or(0).min(name.len() - 1);
        out.push(Given {
            name: String::from_utf16_lossy(&name[..got]),
            keys: Vec::new(),
        });
        hows.push(how(kind));
    }
    let mut buf = vec![0u16; 4096];
    let mut rows = 0;
    loop {
        let r = unsafe { SQLFetch(s.1) };
        if r == NO_DATA {
            return Ok(out);
        }
        s.check(r)?;
        // 前の列から順に読む（後ろから戻れない相手がある）
        for (i, (g, h)) in out.iter_mut().zip(&hows).enumerate() {
            g.keys.push(value(&s, i as u16 + 1, h, &mut buf)?);
        }
        rows += 1;
        if rows > MAX_ROWS || rows * hows.len() > MAX_CELLS {
            return Err("データが大きすぎます".into());
        }
        if rows % STEP as usize == 0 && !go(rows) {
            return Err("中止しました".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_dates() {
        let of = |year, month, day, hour| {
            Stamp {
                year,
                month,
                day,
                hour,
                ..Stamp::default()
            }
            .key()
        };
        assert_eq!(of(2026, 1, 2, 12), Key::Date(46_024.5));
        assert_eq!(of(1900, 1, 1, 0), Key::Date(1.0));
        assert_eq!(of(1900, 3, 1, 0), Key::Date(61.0));
        assert_eq!(of(9999, 12, 31, 0), Key::Date(2_958_465.0));
        assert_eq!(of(1899, 12, 31, 0), Key::Date(0.0));
        assert_eq!(of(1, 1, 1, 0), Key::Text("0001-01-01".into()));
    }

    #[test]
    fn tells_why_it_failed() {
        let e = read("DRIVER={ないドライバー};SERVER=x;", "select 1", &|_| true).unwrap_err();
        assert!(!e.is_empty());
    }
}

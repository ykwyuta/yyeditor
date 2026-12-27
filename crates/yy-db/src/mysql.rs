//! MySQL。

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use mysql::consts::{ColumnFlags, ColumnType};
use mysql::prelude::Queryable;
use mysql::{Column, Conn, DriverError, Error, OptsBuilder, SslOpts};
use yy_sheet::pivot::Key;
use yy_sheet::pivot::data::Given;
use yy_sheet::pivot::db::{Host, Tls};

use super::{CONNECT, Out, QUERY, Res, STEP, Told, aside, num, stamp, text};

fn why(e: Error) -> String {
    match e {
        Error::MySqlError(e) => e.message,
        e => e.to_string(),
    }
}

pub(super) fn read(
    s: &Host,
    user: &str,
    word: &str,
    sql: &str,
    go: &dyn Fn(usize) -> bool,
) -> Res<Vec<Given>> {
    let c = OptsBuilder::default()
        .ip_or_hostname(Some(&s.host))
        .tcp_port(s.port)
        .prefer_socket(false)
        .db_name(Some(&s.database).filter(|d| !d.is_empty()))
        .user(Some(user))
        .pass(Some(word))
        .read_timeout(Some(QUERY))
        .write_timeout(Some(CONNECT))
        .tcp_connect_timeout(Some(CONNECT));
    let (tls, sql) = (s.tls, sql.to_owned());
    aside(go, move |to| run(c, tls, &sql, to))
}

fn run(c: OptsBuilder, tls: Tls, sql: &str, to: &Out) -> Res<()> {
    let ssl = SslOpts::default()
        .with_danger_accept_invalid_certs(matches!(tls, Tls::Prefer | Tls::Require))
        .with_danger_skip_domain_validation(tls != Tls::Full);
    let first = c.clone().ssl_opts((tls != Tls::Off).then_some(ssl));
    let mut conn = match Conn::new(first) {
        // 相手が暗号にできないときだけ、そのままつなぐ
        Err(Error::DriverError(DriverError::TlsNotSupported)) if tls == Tls::Prefer => Conn::new(c),
        r => r,
    }
    .map_err(why)?;
    to.send(Told::Connected)?;
    conn.query_drop("START TRANSACTION READ ONLY")
        .map_err(why)?;
    let mut all = conn.query_iter(sql).map_err(why)?;
    // 答えの表は 1 つだけを使う
    let rows = all.iter().ok_or("データを読む命令ではありません")?;
    let columns = rows.columns().as_ref().to_vec();
    let names = columns.iter().map(|c| c.name_str().into_owned()).collect();
    to.send(Told::Names(names))?;
    let mut l = Vec::new();
    for row in rows {
        let row = row.map_err(why)?.unwrap();
        l.push(row.iter().zip(&columns).map(|(v, c)| value(v, c)).collect());
        if l.len() == STEP {
            to.send(Told::Rows(std::mem::take(&mut l)))?;
        }
    }
    to.send(Told::Rows(l))
}

fn value(v: &mysql::Value, c: &Column) -> Key {
    let mysql::Value::Bytes(b) = v else {
        // 文字で受け取るので、ほかは空だけ
        return Key::Blank;
    };
    of(
        b,
        c.column_type(),
        c.flags().contains(ColumnFlags::BINARY_FLAG) && c.character_set() == 63,
    )
}

/// 1 つの値（相手の書いた文字から）。`raw` は、文字でないデータの列か。
fn of(b: &[u8], ty: ColumnType, raw: bool) -> Key {
    use ColumnType as T;
    if ty == T::MYSQL_TYPE_BIT {
        let n = b.iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
        return if b.len() <= 8 {
            num(n as f64)
        } else {
            Key::Blank
        };
    }
    let Ok(t) = std::str::from_utf8(b) else {
        return Key::Blank;
    };
    match ty {
        T::MYSQL_TYPE_DECIMAL
        | T::MYSQL_TYPE_NEWDECIMAL
        | T::MYSQL_TYPE_TINY
        | T::MYSQL_TYPE_SHORT
        | T::MYSQL_TYPE_LONG
        | T::MYSQL_TYPE_LONGLONG
        | T::MYSQL_TYPE_INT24
        | T::MYSQL_TYPE_YEAR
        | T::MYSQL_TYPE_FLOAT
        | T::MYSQL_TYPE_DOUBLE => t.parse().map_or_else(|_| text(t), num),
        // 0000-00-00 は、番号にできない
        T::MYSQL_TYPE_DATE => NaiveDate::parse_from_str(t, "%Y-%m-%d")
            .map_or_else(|_| text(t), |d| stamp(d.and_time(NaiveTime::MIN))),
        T::MYSQL_TYPE_DATETIME | T::MYSQL_TYPE_TIMESTAMP => {
            NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S%.f").map_or_else(|_| text(t), stamp)
        }
        T::MYSQL_TYPE_GEOMETRY => Key::Blank,
        T::MYSQL_TYPE_TINY_BLOB
        | T::MYSQL_TYPE_MEDIUM_BLOB
        | T::MYSQL_TYPE_LONG_BLOB
        | T::MYSQL_TYPE_BLOB
        | T::MYSQL_TYPE_STRING
        | T::MYSQL_TYPE_VAR_STRING
        | T::MYSQL_TYPE_VARCHAR
            if raw =>
        {
            Key::Blank
        }
        _ => text(t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_values() {
        use ColumnType as T;
        assert_eq!(of(b"0.1", T::MYSQL_TYPE_FLOAT, false), Key::Num(0.1));
        assert_eq!(of(&[1, 2], T::MYSQL_TYPE_BIT, true), Key::Num(258.0));
        assert_eq!(
            of(b"2026-01-02", T::MYSQL_TYPE_DATE, true),
            Key::Date(46_024.0)
        );
        let none = of(b"0000-00-00", T::MYSQL_TYPE_DATE, true);
        assert_eq!(none, Key::Text("0000-00-00".into()));
        let at = of(b"2026-01-02 12:00:00.000", T::MYSQL_TYPE_DATETIME, true);
        assert_eq!(at, Key::Date(46_024.5));
        assert_eq!(of(b"ab", T::MYSQL_TYPE_BLOB, true), Key::Blank);
        assert_eq!(of(b"ab", T::MYSQL_TYPE_BLOB, false), Key::Text("ab".into()));
        assert_eq!(
            of(b"12:34:56", T::MYSQL_TYPE_TIME, true),
            Key::Text("12:34:56".into())
        );
    }
}

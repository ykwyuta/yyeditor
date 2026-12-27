//! PostgreSQL。

use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime};
use futures_util::TryStreamExt;
use postgres_native_tls::MakeTlsConnector;
use tokio_postgres::types::Type;
use tokio_postgres::{Client, Config, SimpleQueryMessage, config::SslMode};
use yy_sheet::pivot::Key;
use yy_sheet::pivot::data::Given;
use yy_sheet::pivot::db::{Host, Tls};

use super::{CONNECT, QUERY, Res, Rows, num, runtime, stamp, text, watch};

fn why(e: tokio_postgres::Error) -> String {
    match e.as_db_error() {
        Some(d) => d.message().to_owned(),
        None => {
            // 「error connecting to server」だけでは、理由が分からない
            let more = std::error::Error::source(&e).map(|s| format!("（{s}）"));
            format!("{e}{}", more.unwrap_or_default())
        }
    }
}

pub(super) fn read(
    s: &Host,
    user: &str,
    word: &str,
    sql: &str,
    go: &dyn Fn(usize) -> bool,
) -> Res<Vec<Given>> {
    let mut c = Config::new();
    c.host(&s.host)
        .port(s.port)
        .user(user)
        .password(word)
        .application_name("yysheet")
        .ssl_mode(match s.tls {
            Tls::Off => SslMode::Disable,
            Tls::Prefer => SslMode::Prefer,
            Tls::Require | Tls::Ca | Tls::Full => SslMode::Require,
        });
    if !s.database.is_empty() {
        c.dbname(&s.database);
    }
    let tls = native_tls::TlsConnector::builder()
        .danger_accept_invalid_certs(matches!(s.tls, Tls::Prefer | Tls::Require))
        .danger_accept_invalid_hostnames(s.tls != Tls::Full)
        .build()
        .map_err(|e| e.to_string())?;
    let tls = MakeTlsConnector::new(tls);
    runtime()?.block_on(async {
        let until = Instant::now() + CONNECT;
        let connect = async { c.connect(tls.clone()).await.map_err(why) };
        let (client, wire) = watch(until, 0, go, connect).await?;
        let wire = tokio::spawn(wire);
        let cancel = client.cancel_token();
        let r = run(&client, sql, go).await;
        if r.is_err() {
            // やめたら、相手の側の仕事も止める
            let stop = cancel.cancel_query(tls);
            let _ = tokio::time::timeout(Duration::from_secs(2), stop).await;
        }
        wire.abort();
        r
    })
}

async fn run(client: &Client, sql: &str, go: &dyn Fn(usize) -> bool) -> Res<Vec<Given>> {
    let until = Instant::now() + QUERY;
    let start = async {
        // 読むだけにし、日付の書き方をそろえる
        let set =
            "BEGIN READ ONLY; SET LOCAL datestyle TO 'ISO, YMD'; SET LOCAL bytea_output TO 'hex'";
        client.batch_execute(set).await.map_err(why)?;
        // 列の種類を求める。2 つ以上の命令は、ここで断られる
        let s = client.prepare(sql).await.map_err(why)?;
        let types: Vec<Type> = s.columns().iter().map(|c| c.type_().clone()).collect();
        let names = s.columns().iter().map(|c| c.name().to_owned()).collect();
        // 値は文字で受け取る（どの種類の列も、相手の書いたとおりに読める）
        let rows = client.simple_query_raw(sql).await.map_err(why)?;
        Ok((types, Rows::new(names)?, rows))
    };
    let (types, mut out, rows) = watch(until, 0, go, start).await?;
    let mut rows = std::pin::pin!(rows);
    loop {
        let next = async { rows.try_next().await.map_err(why) };
        match watch(until, out.1, go, next).await? {
            None => return Ok(out.0),
            Some(SimpleQueryMessage::Row(row)) => {
                if row.len() != types.len() {
                    return Err("データベースの答えを読めません".into());
                }
                let one = |(i, t)| {
                    let v = row.try_get(i).map_err(why)?;
                    Ok(v.map_or(Key::Blank, |v| value(v, t)))
                };
                let keys = types.iter().enumerate().map(one).collect::<Res<Vec<_>>>()?;
                out.push(keys, go)?;
            }
            Some(_) => {}
        }
    }
}

/// 1 つの値（相手の書いた文字から）。
fn value(v: &str, ty: &Type) -> Key {
    let date = |t: &str| NaiveDate::parse_from_str(t, "%Y-%m-%d").ok();
    match *ty {
        Type::INT2
        | Type::INT4
        | Type::INT8
        | Type::OID
        | Type::FLOAT4
        | Type::FLOAT8
        | Type::NUMERIC => v.parse().map_or_else(|_| text(v), num),
        // ODBC の接続なので、SQL Server の ODBC と同じく 1・0 にする
        Type::BOOL => num(f64::from(u8::from(v == "t"))),
        // 紀元前や infinity は、番号にできない
        Type::DATE => date(v).map_or_else(|| text(v), |d| stamp(d.and_time(NaiveTime::MIN))),
        Type::TIMESTAMP => {
            NaiveDateTime::parse_from_str(v, "%Y-%m-%d %H:%M:%S%.f").map_or_else(|_| text(v), stamp)
        }
        // PC の時間帯の日時にする
        Type::TIMESTAMPTZ => DateTime::parse_from_str(v, "%Y-%m-%d %H:%M:%S%.f%#z").map_or_else(
            |_| text(v),
            |t| stamp(t.with_timezone(&Local).naive_local()),
        ),
        // 表に出せないもの
        Type::BYTEA => Key::Blank,
        _ => text(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_values() {
        assert_eq!(value("-0.0001", &Type::NUMERIC), Key::Num(-0.0001));
        assert_eq!(value("NaN", &Type::NUMERIC), Key::Blank);
        assert_eq!(value("t", &Type::BOOL), Key::Num(1.0));
        assert_eq!(value("2026-01-02", &Type::DATE), Key::Date(46_024.0));
        assert_eq!(value("infinity", &Type::DATE), Key::Text("infinity".into()));
        let at = value("2026-01-02 12:00:00", &Type::TIMESTAMP);
        assert_eq!(at, Key::Date(46_024.5));
        let utc = DateTime::from_timestamp(1_767_355_200, 0).unwrap();
        let local = stamp(utc.with_timezone(&Local).naive_local());
        assert_eq!(value("2026-01-02 12:00:00+00", &Type::TIMESTAMPTZ), local);
        assert_eq!(
            value("2026-01-02 08:30:00-03:30", &Type::TIMESTAMPTZ),
            local
        );
        assert_eq!(value("{1,2}", &Type::INT4_ARRAY), Key::Text("{1,2}".into()));
    }
}

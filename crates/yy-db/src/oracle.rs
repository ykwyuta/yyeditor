//! Oracle（Thin）。

use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDateTime, TimeDelta, TimeZone};
use yy_sheet::pivot::Key;
use yy_sheet::pivot::data::Given;

use super::{CONNECT, QUERY, Res, Rows, STEP, STOPPED, num, stamp, text};

/// 読むスレッドからの知らせ。
enum Told {
    Connected,
    Names(Vec<String>),
    Rows(Vec<Vec<Key>>),
    End(Res<()>),
}

fn why(e: oracledb::Error) -> String {
    e.to_string()
}

/// ドライバーは待つ間に止められないので、別のスレッドで動かし、中止と時間切れはこちらで見る。
pub(super) fn read(
    connect: &str,
    user: &str,
    word: &str,
    sql: &str,
    go: &dyn Fn(usize) -> bool,
) -> Res<Vec<Given>> {
    if user.is_empty() {
        return Err("Oracle には、利用者の名前と合い言葉が要ります".into());
    }
    let c = oracledb::Config::default()
        .set_credentials(user, word)
        .set_connect_string(connect)
        .map_err(|e| {
            format!(
                "{}\n（tnsnames.ora の名前なら、環境変数 TNS_ADMIN か ORACLE_HOME が要ります。「サーバー:1521/サービス名」の形なら要りません）",
                why(e)
            )
        })?;
    let (tx, rx) = sync_channel(4);
    let sql = sql.to_owned();
    std::thread::spawn(move || {
        let r = run(c, &sql, &tx);
        // 受け取る側がやめていれば、送れなくてよい
        let _ = tx.send(Told::End(r));
    });
    let mut until = Instant::now() + CONNECT;
    let mut out: Option<Rows> = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Told::Connected) => until = Instant::now() + QUERY,
            Ok(Told::Names(n)) => out = Some(Rows::new(n)?),
            Ok(Told::Rows(l)) => {
                let out = out.as_mut().ok_or("データベースの答えを読めません")?;
                for r in l {
                    out.push(r, go)?;
                }
            }
            Ok(Told::End(r)) => {
                r?;
                let out = out.ok_or("データベースの答えに表がありません")?;
                return Ok(out.0);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err("データベースの答えを読めません".into());
            }
        }
        if !go(out.as_ref().map_or(0, |r| r.1)) {
            return Err(STOPPED.into());
        }
        if Instant::now() >= until {
            return Err("時間内に答えがありませんでした".into());
        }
    }
}

fn run(c: oracledb::Config, sql: &str, tx: &SyncSender<Told>) -> Res<()> {
    let send = |t| tx.send(t).map_err(|_| STOPPED.to_owned());
    let c = oracledb::connect(c).map_err(why)?;
    send(Told::Connected)?;
    c.set_call_timeout(Some(QUERY)).map_err(why)?;
    // 読むだけにする
    c.execute("SET TRANSACTION READ ONLY", &[]).map_err(why)?;
    let s = c.statement(sql).map_err(why)?.build().map_err(why)?;
    if !s.is_query() {
        return Err("データを読む命令ではありません".into());
    }
    let cursor = s.query(&[]).map_err(why)?;
    let meta = cursor.columns().to_vec();
    send(Told::Names(
        meta.iter().map(|m| m.name().to_owned()).collect(),
    ))?;
    let local = |m: &oracledb::Metadata| m.db_type() == oracledb::DB_TYPE_TIMESTAMP_LTZ;
    let zone = if meta.iter().any(local) {
        base_zone(&c)?
    } else {
        0
    };
    let mut l = Vec::new();
    for row in cursor {
        let row = row.map_err(why)?;
        let one = |(i, m): (usize, &oracledb::Metadata)| value(&row, i, m.db_type(), zone);
        l.push(meta.iter().enumerate().map(one).collect::<Res<Vec<_>>>()?);
        if l.len() == STEP {
            send(Told::Rows(std::mem::take(&mut l)))?;
        }
    }
    send(Told::Rows(l))
}

/// データベースの時間帯の、協定世界時との差（分）。`TIMESTAMP WITH LOCAL TIME ZONE` は、この時間帯で届く。
fn base_zone(c: &oracledb::Connection) -> Res<i64> {
    let row = c
        .query_row("SELECT TZ_OFFSET(DBTIMEZONE) FROM dual", &[])
        .map_err(why)?;
    let t = row.get::<String>(0).map_err(why)?;
    minutes(&t).ok_or_else(|| "データベースの時間帯を読めません".into())
}

/// `+09:00` の形の差（分）。
fn minutes(t: &str) -> Option<i64> {
    let t = t.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    let (h, m) = t.trim_start_matches(['+', '-']).split_once(':')?;
    let n = h.parse::<u8>().ok()? as i64 * 60 + m.parse::<u8>().ok()? as i64;
    Some(if t.starts_with('-') { -n } else { n })
}

/// 時差のある日時（SQL Server と同じ書き方の文字）。
fn zoned(t: &oracledb::OracleTimestamp) -> Key {
    let (h, m) = (t.tz_hour_offset(), t.tz_minute_offset());
    let sign = if h < 0 || m < 0 { '-' } else { '+' };
    let zone = format!("{sign}{:02}:{:02}", h.unsigned_abs(), m.unsigned_abs());
    match NaiveDateTime::try_from(*t) {
        Ok(n) => text(&format!("{n} {zone}")),
        Err(_) => text(&t.to_string()),
    }
}

fn value(row: &oracledb::Row, i: usize, ty: &oracledb::DbType, zone: i64) -> Res<Key> {
    macro_rules! get {
        ($t:ty, $f:expr) => {
            row.get::<Option<$t>>(i).map_err(why)?.map($f)
        };
    }
    let k = if ty == oracledb::DB_TYPE_NUMBER {
        get!(oracledb::OracleNumber, |n| n
            .to_string()
            .parse()
            .map_or(Key::Blank, num))
    } else if [oracledb::DB_TYPE_DATE, oracledb::DB_TYPE_TIMESTAMP].contains(&ty) {
        get!(oracledb::OracleTimestamp, |t| {
            let n = NaiveDateTime::try_from(t);
            n.map_or_else(|_| text(&t.to_string()), stamp)
        })
    } else if ty == oracledb::DB_TYPE_TIMESTAMP_LTZ {
        get!(oracledb::OracleTimestamp, |t| {
            let n = NaiveDateTime::try_from(t).ok();
            let utc = n.and_then(|n| n.checked_sub_signed(TimeDelta::minutes(zone)));
            utc.map_or_else(
                || text(&t.to_string()),
                |u| stamp(Local.from_utc_datetime(&u).naive_local()),
            )
        })
    } else if ty == oracledb::DB_TYPE_TIMESTAMP_TZ {
        get!(oracledb::OracleTimestamp, |t| zoned(&t))
    } else if ty == oracledb::DB_TYPE_INTERVAL_DS {
        get!(oracledb::OracleIntervalDS, |t| text(&t.to_string()))
    } else if ty == oracledb::DB_TYPE_INTERVAL_YM {
        get!(oracledb::OracleIntervalYM, |t| text(&t.to_string()))
    } else if ty == oracledb::DB_TYPE_BINARY_DOUBLE {
        get!(f64, num)
    } else if ty == oracledb::DB_TYPE_BINARY_FLOAT {
        get!(f32, |n| num(n.to_string().parse().unwrap_or(f64::from(n))))
    } else if ty == oracledb::DB_TYPE_BOOLEAN {
        get!(bool, Key::Bool)
    } else if ty.is_binary_type() {
        // 表に出せないもの
        None
    } else {
        get!(String, |t| text(&t))
    };
    Ok(k.unwrap_or(Key::Blank))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_zones() {
        assert_eq!(minutes("+09:00\0"), Some(540));
        assert_eq!(minutes("-03:30"), Some(-210));
        assert_eq!(minutes("UTC"), None);
        let t = oracledb::OracleTimestamp::new_timestamp_tz(2026, 1, 2, 3, 4, 5, 0, 0, -30);
        assert_eq!(zoned(&t), Key::Text("2026-01-02 03:04:05 -00:30".into()));
    }
}

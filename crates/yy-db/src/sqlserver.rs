//! SQL Server（TDS）。

use std::future::Future;
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime};
use futures_util::TryStreamExt;
use tiberius::{AuthMethod, Client, ColumnData, Config, EncryptionLevel, QueryItem, SqlBrowser};
use tokio::net::TcpStream;
use tokio_util::compat::TokioAsyncWriteCompatExt;
use yy_sheet::pivot::Key;
use yy_sheet::pivot::data::Given;
use yy_sheet::pivot::db::SqlServer;

use super::{CONNECT, QUERY, Res, Rows, STOPPED, num, stamp, text};

/// 待つ間も、中止と時間切れを見る。
async fn watch<T>(
    until: Instant,
    rows: usize,
    go: &dyn Fn(usize) -> bool,
    f: impl Future<Output = Res<T>>,
) -> Res<T> {
    let mut f = std::pin::pin!(f);
    loop {
        if let Ok(r) = tokio::time::timeout(Duration::from_millis(100), f.as_mut()).await {
            return r;
        }
        if !go(rows) {
            return Err(STOPPED.into());
        }
        if Instant::now() >= until {
            return Err("時間内に答えがありませんでした".into());
        }
    }
}

fn why(e: tiberius::error::Error) -> String {
    match e {
        tiberius::error::Error::Server(t) => t.message().to_owned(),
        e => e.to_string(),
    }
}

pub(super) fn read(
    s: &SqlServer,
    user: &str,
    word: &str,
    sql: &str,
    go: &dyn Fn(usize) -> bool,
) -> Res<Vec<Given>> {
    let mut c = Config::new();
    c.host(&s.host);
    if let Some(p) = s.port {
        c.port(p);
    }
    if let Some(n) = &s.instance {
        c.instance_name(n);
    }
    if !s.database.is_empty() {
        c.database(&s.database);
    }
    c.application_name("yysheet");
    c.readonly(s.read_only);
    c.authentication(if user.is_empty() {
        AuthMethod::Integrated
    } else {
        AuthMethod::sql_server(user, word)
    });
    c.encryption(if s.encrypt {
        EncryptionLevel::Required
    } else {
        // 求められていなくても、相手ができるなら全体を暗号にする
        EncryptionLevel::On
    });
    if s.trust {
        c.trust_cert();
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(run(c, sql, s.bits, go))
}

async fn run(c: Config, sql: &str, bits: bool, go: &dyn Fn(usize) -> bool) -> Res<Vec<Given>> {
    let until = Instant::now() + CONNECT;
    let connect = async {
        let tcp = TcpStream::connect_named(&c).await.map_err(|e| {
            format!(
                "{}\n（SQL Server の側で、TCP/IP の接続が有効になっている必要があります）",
                why(e)
            )
        })?;
        tcp.set_nodelay(true).map_err(|e| e.to_string())?;
        Client::connect(c.clone(), tcp.compat_write())
            .await
            .map_err(why)
    };
    let mut client = watch(until, 0, go, connect).await?;
    let until = Instant::now() + QUERY;
    let start = async { client.simple_query(sql).await.map_err(why) };
    let mut stream = watch(until, 0, go, start).await?;
    let mut out: Option<Rows> = None;
    loop {
        let n = out.as_ref().map_or(0, |r| r.1);
        let next = async { stream.try_next().await.map_err(why) };
        match watch(until, n, go, next).await? {
            None => break,
            // 答えの表は 1 つだけを使う
            Some(QueryItem::Metadata(_)) if out.is_some() => break,
            Some(QueryItem::Metadata(m)) => {
                let names = m.columns().iter().map(|c| c.name().to_owned());
                out = Some(Rows::new(names.collect())?);
            }
            Some(QueryItem::Row(row)) => {
                let keys = (0..row.len())
                    .map(|i| value(&row, i, bits))
                    .collect::<Res<Vec<_>>>()?;
                let out = out.as_mut().ok_or("データベースの答えを読めません")?;
                out.push(keys, go)?;
            }
        }
    }
    out.map(|r| r.0)
        .ok_or_else(|| "データベースの答えに表がありません".into())
}

fn value(row: &tiberius::Row, i: usize, bits: bool) -> Res<Key> {
    macro_rules! time {
        ($t:ty, $f:expr) => {
            row.try_get::<$t, _>(i).map_err(why)?.map($f)
        };
    }
    let k = match row.get_column_data(i).map_err(why)? {
        ColumnData::U8(n) => n.map(|n| num(n.into())),
        ColumnData::I16(n) => n.map(|n| num(n.into())),
        ColumnData::I32(n) => n.map(|n| num(n.into())),
        ColumnData::I64(n) => n.map(|n| num(n as f64)),
        // 0.1 のような数が、広げたときに 0.10000000149 にならないようにする
        ColumnData::F32(n) => n.map(|n| num(n.to_string().parse().unwrap_or(f64::from(n)))),
        ColumnData::F64(n) => n.map(num),
        ColumnData::Bit(b) => b.map(|b| match bits {
            true => num(b.into()),
            false => Key::Bool(b),
        }),
        ColumnData::String(s) => s.as_deref().map(text),
        ColumnData::Guid(g) => g.map(|g| text(&g.to_string().to_uppercase())),
        ColumnData::Numeric(n) => n.map(|n| {
            let t = format!("{}e-{}", n.value(), n.scale());
            t.parse().map_or(Key::Blank, num)
        }),
        ColumnData::Xml(x) => x.as_ref().map(|x| text(&x.to_string())),
        // 表に出せないもの
        ColumnData::Binary(_) => None,
        ColumnData::DateTime(_) | ColumnData::SmallDateTime(_) | ColumnData::DateTime2(_) => {
            time!(NaiveDateTime, stamp)
        }
        ColumnData::Date(_) => time!(NaiveDate, |d| stamp(d.and_time(NaiveTime::MIN))),
        // 時刻と時差のあるものは、Excel と同じく文字にする
        ColumnData::Time(_) => time!(NaiveTime, |t| text(&t.to_string())),
        ColumnData::DateTimeOffset(_) => {
            time!(DateTime<FixedOffset>, |t| text(&t.to_string()))
        }
    };
    Ok(k.unwrap_or(Key::Blank))
}

//! データベースのデータを、yydbmanager と同じ組み込みのドライバーで読む（yysheet 用）。
//!
//! PC にデータベースのドライバーを入れなくてよい。つなぐ相手と命令の確かめは `yy_sheet::pivot::db` がする。
#![cfg(windows)]

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use chrono::{NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use yy_sheet::pivot::Key;
use yy_sheet::pivot::data::{Given, dated};
use yy_sheet::pivot::db::{Kind, Server};

mod db2;
mod mysql;
mod oracle;
mod postgres;
mod sqlite;
mod sqlserver;

/// 行・列・値の数の上限。
const MAX_ROWS: usize = 5_000_000;
const MAX_CELLS: usize = 60_000_000;
const MAX_COLS: usize = 16_384;
/// 途中の知らせの間隔（行）。
const STEP: usize = 1_000;
/// 1 つの文字列の長さの上限（Excel のセルの上限）。
const MAX_TEXT: usize = 32_767;
const CONNECT: Duration = Duration::from_secs(15);
const QUERY: Duration = Duration::from_secs(300);
const STOPPED: &str = "中止しました";

type Res<T> = Result<T, String>;

/// つないで読む。`go` には読んだ行の数を渡し、`false` が返れば止める（別のスレッドで呼ぶこと）。
/// `login` は、利用者が今入れた名前と合い言葉（なければ、接続の文字列のものを使う）。
pub fn read(
    s: &Server,
    sql: &str,
    login: &(String, String),
    go: &dyn Fn(usize) -> bool,
) -> Res<Vec<Given>> {
    let (user, word) = if login.0.is_empty() {
        (&s.user, &s.password)
    } else {
        (&login.0, &login.1)
    };
    // ドライバーが壊れた答えで止まっても、画面を待たせたままにしない
    let r = catch_unwind(AssertUnwindSafe(|| match &s.kind {
        Kind::SqlServer(k) => sqlserver::read(k, user, word, sql, go),
        Kind::Oracle(k) => oracle::read(k, user, word, sql, go),
        Kind::PostgreSql(k) => postgres::read(k, user, word, sql, go),
        Kind::MySql(k) => mysql::read(k, user, word, sql, go),
        Kind::Db2(k) => db2::read(k, user, word, sql, go),
        Kind::Sqlite(k) => sqlite::read(k, sql, go),
    }))
    .unwrap_or_else(|_| Err("データベースの答えを読めません".into()));
    // 相手の知らせに合い言葉が入っていても、画面に出さない
    r.map_err(|e| match word.is_empty() {
        true => e,
        false => e.replace(word.as_str(), "***"),
    })
}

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

fn runtime() -> Res<tokio::runtime::Runtime> {
    let mut b = tokio::runtime::Builder::new_current_thread();
    b.enable_all().build().map_err(|e| e.to_string())
}

/// 別のスレッドで読む側からの知らせ。
enum Told {
    Connected,
    Names(Vec<String>),
    Rows(Vec<Vec<Key>>),
    End(Res<()>),
}

type Stop = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

/// 別のスレッドで読む側の、知らせる先。
struct Out(SyncSender<Told>, Stop);

impl Out {
    fn send(&self, t: Told) -> Res<()> {
        self.0.send(t).map_err(|_| STOPPED.to_owned())
    }

    /// やめるときに、相手の側の仕事を止める手続き。
    fn on_stop(&self, f: impl FnOnce() + Send + 'static) {
        *self.1.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(f));
    }
}

/// 待つ間に止められないドライバーを、別のスレッドで動かす。中止と時間切れはこちらで見る。
fn aside(
    go: &dyn Fn(usize) -> bool,
    f: impl FnOnce(&Out) -> Res<()> + Send + 'static,
) -> Res<Vec<Given>> {
    let (tx, rx) = sync_channel(4);
    let stop = Stop::default();
    let to = Out(tx, stop.clone());
    std::thread::spawn(move || {
        let r = f(&to);
        // 受け取る側がやめていれば、送れなくてよい
        let _ = to.send(Told::End(r));
    });
    let mut until = Instant::now() + CONNECT;
    let mut out: Option<Rows> = None;
    let mut step = || -> Res<bool> {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Told::Connected) => until = Instant::now() + QUERY,
            Ok(Told::Names(n)) => out = Some(Rows::new(n)?),
            Ok(Told::Rows(l)) => {
                let out = out.as_mut().ok_or("データベースの答えを読めません")?;
                for r in l {
                    out.push(r, go)?;
                }
            }
            Ok(Told::End(r)) => return r.map(|()| true),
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
        Ok(false)
    };
    let end = loop {
        match step() {
            Ok(false) => {}
            Ok(true) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    if let Err(e) = end {
        let f = stop.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(f) = f {
            f();
        }
        return Err(e);
    }
    out.map(|r| r.0)
        .ok_or_else(|| "データベースの答えに表がありません".into())
}

/// 読んだ行をためる。
struct Rows(Vec<Given>, usize);

impl Rows {
    fn new(names: Vec<String>) -> Res<Rows> {
        if !(1..=MAX_COLS).contains(&names.len()) {
            return Err("列の数が多すぎるか、列がありません".into());
        }
        let of = |name| Given {
            name,
            keys: Vec::new(),
        };
        Ok(Rows(names.into_iter().map(of).collect(), 0))
    }

    fn push(&mut self, row: Vec<Key>, go: &dyn Fn(usize) -> bool) -> Res<()> {
        if row.len() != self.0.len() {
            return Err("データベースの答えを読めません".into());
        }
        self.1 += 1;
        if self.1 > MAX_ROWS || self.1 * row.len() > MAX_CELLS {
            return Err("データが大きすぎます".into());
        }
        for (g, k) in self.0.iter_mut().zip(row) {
            g.keys.push(k);
        }
        if self.1.is_multiple_of(STEP) && !go(self.1) {
            return Err(STOPPED.into());
        }
        Ok(())
    }
}

fn text(t: &str) -> Key {
    match t.char_indices().nth(MAX_TEXT) {
        _ if t.is_empty() => Key::Blank,
        Some((i, _)) => Key::Text(t[..i].into()),
        None => Key::Text(t.into()),
    }
}

fn num(n: f64) -> Key {
    if n.is_finite() {
        Key::Num(n)
    } else {
        Key::Blank
    }
}

/// 日付。Excel の番号にできない昔のものは文字にする。
fn stamp(t: NaiveDateTime) -> Key {
    let zero = NaiveDate::from_ymd_opt(1899, 12, 30).unwrap_or_default();
    let days = t.date().signed_duration_since(zero).num_days() as f64;
    let time = t.time();
    let part = f64::from(time.num_seconds_from_midnight()) + f64::from(time.nanosecond()) / 1e9;
    dated(days + part / 86_400.0).unwrap_or_else(|| {
        let how = if time == NaiveTime::MIN {
            "%Y-%m-%d"
        } else {
            "%Y-%m-%d %H:%M:%S"
        };
        text(&t.format(how).to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use yy_sheet::pivot::db::Db;

    #[test]
    fn converts_values() {
        let at = |y, m, d, h| {
            let d = NaiveDate::from_ymd_opt(y, m, d).unwrap();
            stamp(d.and_hms_opt(h, 0, 0).unwrap())
        };
        assert_eq!(at(2026, 1, 2, 12), Key::Date(46_024.5));
        assert_eq!(at(1900, 1, 1, 0), Key::Date(1.0));
        assert_eq!(at(1900, 3, 1, 0), Key::Date(61.0));
        assert_eq!(at(9999, 12, 31, 0), Key::Date(2_958_465.0));
        assert_eq!(at(1, 1, 1, 0), Key::Text("0001-01-01".into()));
        assert_eq!(at(1800, 1, 1, 5), Key::Text("1800-01-01 05:00:00".into()));
        assert_eq!(text(""), Key::Blank);
        assert_eq!(num(f64::NAN), Key::Blank);
        let long = text(&"あ".repeat(MAX_TEXT + 5));
        assert!(matches!(long, Key::Text(t) if t.chars().count() == MAX_TEXT));
    }

    #[test]
    fn limits_and_stops() {
        assert!(Rows::new(Vec::new()).is_err());
        let mut r = Rows::new(vec!["a".into()]).unwrap();
        assert!(r.push(Vec::new(), &|_| true).is_err());
        for _ in 1..STEP {
            r.push(vec![Key::Blank], &|_| false).unwrap();
        }
        assert!(r.push(vec![Key::Blank], &|_| false).is_err());
    }

    fn try_read(connection: &str, login: (&str, &str), go: &dyn Fn(usize) -> bool) -> String {
        let db = Db::of(connection, "select 1", false).unwrap();
        let r = db.ready().unwrap();
        let login = (login.0.into(), login.1.into());
        read(&r.server, &r.sql, &login, go).unwrap_err()
    }

    /// 話の通じない相手・途中で切る相手・黙っている相手でも、理由を返して終わる。
    #[test]
    fn bad_servers_are_errors() {
        use std::io::Write;
        let listen = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listen.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut keep = Vec::new();
            for (i, s) in listen.incoming().flatten().enumerate() {
                let mut s = s;
                match i % 8 {
                    0..=4 => {
                        let _ = s.write_all(&[4, 1, 0, 12, 0, 0, 1, 0, 0xff, 0xff, 0xff, 0xff]);
                    }
                    _ if i < 8 => {}
                    _ => keep.push(s),
                }
            }
        });
        for _ in 0..2 {
            for c in [
                format!("Provider=SQLOLEDB;Data Source=127.0.0.1,{port};User ID=u"),
                format!("Provider=OraOLEDB.Oracle;Data Source=127.0.0.1:{port}/x;User ID=u"),
                format!("Driver=PostgreSQL;Server=127.0.0.1;Port={port};UID=u"),
                format!("Driver=MySQL ODBC;Server=127.0.0.1;Port={port};UID=u"),
                format!("Driver=IBM DB2;Hostname=127.0.0.1;Port={port};Database=d;UID=u"),
            ] {
                let begin = std::time::Instant::now();
                // 黙っている相手は、利用者が止める
                let stop = |_| begin.elapsed() < Duration::from_secs(1);
                assert!(!try_read(&c, ("u", "p"), &stop).is_empty());
                assert!(begin.elapsed() < Duration::from_secs(10), "{c}");
            }
        }
    }

    /// `YY_DB_LIVE` に「つなぐ文字列;;SQL;;利用者;;パスワード」を改行で並べて、本物のサーバーから読む。
    #[test]
    fn reads_live_servers() {
        let Ok(all) = std::env::var("YY_DB_LIVE") else {
            return;
        };
        let mut bad = 0;
        for l in all.lines().filter(|l| !l.trim().is_empty()) {
            let p: Vec<&str> = l.split(";;").collect();
            println!("## {}", p[0]);
            let r = Db::of(p[0], p[1], false).unwrap().ready().unwrap();
            match read(&r.server, &r.sql, &(p[2].into(), p[3].into()), &|_| true) {
                Ok(l) => l.iter().for_each(|g| println!("{}: {:?}", g.name, g.keys)),
                Err(e) => {
                    bad += 1;
                    println!("!! {e}");
                }
            }
        }
        assert_eq!(bad, 0);
    }
}

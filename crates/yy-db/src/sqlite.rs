//! SQLite（ファイル）。

use std::time::Duration;

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};
use yy_sheet::pivot::Key;
use yy_sheet::pivot::data::Given;

use super::{Out, Res, STEP, Told, aside, num, stamp, text};

fn why(e: rusqlite::Error) -> String {
    e.to_string()
}

pub(super) fn read(path: &str, sql: &str, go: &dyn Fn(usize) -> bool) -> Res<Vec<Given>> {
    let (path, sql) = (path.to_owned(), sql.to_owned());
    aside(go, move |to| run(&path, &sql, to))
}

fn run(path: &str, sql: &str, to: &Out) -> Res<()> {
    // 読むだけ。ファイルがなくても作らず、「file:」の書き方も使わない
    let how = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let c = Connection::open_with_flags(path, how).map_err(why)?;
    c.busy_timeout(Duration::from_secs(5)).map_err(why)?;
    let stop = c.get_interrupt_handle();
    to.on_stop(move || stop.interrupt());
    to.send(Told::Connected)?;
    let mut s = c.prepare(sql).map_err(why)?;
    if !s.readonly() {
        return Err("データを読む命令ではありません".into());
    }
    let types: Vec<String> = s
        .columns()
        .iter()
        .map(|c| c.decl_type().unwrap_or("").to_lowercase())
        .collect();
    let names = s.column_names().into_iter().map(str::to_owned).collect();
    to.send(Told::Names(names))?;
    let mut rows = s.query([]).map_err(why)?;
    let mut l = Vec::new();
    while let Some(row) = rows.next().map_err(why)? {
        let one = |(i, t): (usize, &String)| Ok(value(row.get_ref(i).map_err(why)?, t));
        l.push(types.iter().enumerate().map(one).collect::<Res<Vec<_>>>()?);
        if l.len() == STEP {
            to.send(Told::Rows(std::mem::take(&mut l)))?;
        }
    }
    to.send(Told::Rows(l))
}

/// 1 つの値。日付の種類はないので、列の宣言が日付で、日付と読める文字を日付にする。
fn value(v: ValueRef<'_>, ty: &str) -> Key {
    match v {
        ValueRef::Null | ValueRef::Blob(_) => Key::Blank,
        ValueRef::Integer(n) => num(n as f64),
        ValueRef::Real(n) => num(n),
        ValueRef::Text(b) => {
            let t = &*String::from_utf8_lossy(b);
            let day = NaiveDate::parse_from_str(t, "%Y-%m-%d").map(|d| d.and_time(NaiveTime::MIN));
            let time = |f| NaiveDateTime::parse_from_str(t, f).ok();
            let at = match ty.starts_with("date") || ty.starts_with("timestamp") {
                true => (day.ok())
                    .or_else(|| time("%Y-%m-%d %H:%M:%S%.f"))
                    .or_else(|| time("%Y-%m-%dT%H:%M:%S%.f"))
                    .or_else(|| time("%Y-%m-%d %H:%M")),
                false => None,
            };
            at.map_or_else(|| text(t), stamp)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_file() {
        let at = std::env::temp_dir().join(format!("yy-db-日本 語-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&at);
        let c = Connection::open(&at).unwrap();
        c.execute_batch(
            "CREATE TABLE \"売上 表\"(id INTEGER, 店 TEXT, 率 REAL, 日 DATE, 時 DATETIME, 生 BLOB);
             INSERT INTO \"売上 表\" VALUES(1,'東京',0.5,'2026-01-02','2026-01-02 12:00:00',x'01'),(2,NULL,-1,'昔',NULL,NULL);",
        )
        .unwrap();
        drop(c);
        let path = at.to_str().unwrap();
        let l = read(path, "SELECT * FROM \"売上 表\" ORDER BY id", &|_| true).unwrap();
        let keys: Vec<_> = l.iter().map(|g| (&*g.name, g.keys.clone())).collect();
        assert_eq!(keys[1], ("店", vec![Key::Text("東京".into()), Key::Blank]));
        assert_eq!(keys[2].1, [Key::Num(0.5), Key::Num(-1.0)]);
        assert_eq!(keys[3].1, [Key::Date(46_024.0), Key::Text("昔".into())]);
        assert_eq!(keys[4].1, [Key::Date(46_024.5), Key::Blank]);
        assert_eq!(keys[5].1, [Key::Blank, Key::Blank]);
        for q in ["DELETE FROM \"売上 表\"", "SELECT * FROM ない"] {
            assert!(read(path, q, &|_| true).is_err(), "{q}");
        }
        // 終わらない命令も、止められる
        let long =
            "WITH RECURSIVE x(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM x) SELECT max(n) FROM x";
        let begin = std::time::Instant::now();
        assert!(
            read(path, long, &|_| begin.elapsed()
                < Duration::from_millis(300))
            .is_err()
        );
        assert!(begin.elapsed() < Duration::from_secs(5));
        let none = format!("{path}.none");
        assert!(read(&none, "SELECT 1", &|_| true).is_err());
        assert!(!std::path::Path::new(&none).exists());
        // 止めた命令がファイルを放すのを待つ
        while std::fs::remove_file(&at).is_err() {
            assert!(begin.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

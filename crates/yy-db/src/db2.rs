//! Db2（LUW）。

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use rust_db2_driver::{Connection, Params, Rows, SqlCa, Value};
use yy_sheet::pivot::Key;
use yy_sheet::pivot::data::Given;
use yy_sheet::pivot::db::{Host, Tls};

use super::{MAX_CELLS, MAX_ROWS, Out, Res, STEP, Told, aside, num, stamp, text};

fn why(e: rust_db2_driver::Error) -> String {
    let t = e.to_string();
    match t.contains("SECCHKCD") {
        true => format!("利用者の名前か合い言葉が違います（{t}）"),
        false => t,
    }
}

fn check(ca: &SqlCa) -> Res<()> {
    if ca.sqlcode >= 0 {
        return Ok(());
    }
    let about = match ca.sqlcode {
        -204 => "表がありません",
        -206 => "列がありません",
        -104 => "命令の書き方が正しくありません",
        -551 => "読む権限がありません",
        _ => "命令を実行できませんでした",
    };
    Err(format!(
        "{about}（SQLCODE={} SQLSTATE={} {}）",
        ca.sqlcode,
        ca.sqlstate,
        ca.tokens.join(" ")
    ))
}

pub(super) fn read(
    s: &Host,
    user: &str,
    word: &str,
    sql: &str,
    go: &dyn Fn(usize) -> bool,
) -> Res<Vec<Given>> {
    if user.is_empty() || word.is_empty() {
        return Err("Db2 には、利用者の名前と合い言葉が要ります".into());
    }
    let p = Params {
        host: s.host.clone(),
        port: s.port,
        database: s.database.clone(),
        user: user.into(),
        password: word.into(),
    };
    let (tls, sql) = (s.tls != Tls::Off, sql.to_owned());
    aside(go, move |to| run(&p, tls, &sql, to))
}

fn run(p: &Params, tls: bool, sql: &str, to: &Out) -> Res<()> {
    let mut c = match tls {
        true => Connection::connect_tls(p),
        false => Connection::connect(p),
    }
    .map_err(why)?;
    let cancel = c.cancel_handle();
    to.on_stop(move || {
        let _ = cancel.cancel();
    });
    to.send(Told::Connected)?;
    let Rows {
        columns,
        rows,
        sqlca,
    } = c.query(sql).map_err(why)?;
    let _ = c.rollback();
    check(&sqlca)?;
    if rows.len() > MAX_ROWS || rows.len().saturating_mul(columns.len()) > MAX_CELLS {
        return Err("データが大きすぎます".into());
    }
    let name = |(i, c): (usize, &rust_db2_driver::Column)| match c.name.is_empty() {
        true => (i + 1).to_string(),
        false => c.name.clone(),
    };
    to.send(Told::Names(columns.iter().enumerate().map(name).collect()))?;
    let mut rows = rows.into_iter();
    loop {
        let one = |(v, c): (&Value, &rust_db2_driver::Column)| value(v, c.drda_type);
        let all = |r: Vec<Value>| r.iter().zip(&columns).map(one).collect();
        let l: Vec<Vec<Key>> = rows.by_ref().take(STEP).map(all).collect();
        if l.is_empty() {
            return Ok(());
        }
        to.send(Told::Rows(l))?;
    }
}

fn value(v: &Value, ty: u8) -> Key {
    match v {
        Value::Null | Value::Bytes(_) => Key::Blank,
        Value::Int(n) => num(*n as f64),
        Value::Dec(t) => t.parse().map_or_else(|_| text(t), num),
        // 0.1 のような REAL の数が、0.10000000149 にならないようにする
        Value::Float(n) if ty & !1 == 0x0c => num((*n as f32).to_string().parse().unwrap_or(*n)),
        Value::Float(n) => num(*n),
        // 奇数は、空を許す列
        Value::Str(t) => match ty & !1 {
            0x20 => NaiveDate::parse_from_str(t, "%Y-%m-%d")
                .map_or_else(|_| text(t), |d| stamp(d.and_time(NaiveTime::MIN))),
            0x22 => text(&t.replace('.', ":")),
            0x24 => ["%Y-%m-%d-%H.%M.%S%.f", "%Y-%m-%d %H:%M:%S%.f"]
                .iter()
                .find_map(|f| NaiveDateTime::parse_from_str(t, f).ok())
                .map_or_else(|| text(t), stamp),
            _ => text(t),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_values() {
        let s = |t: &str, ty| value(&Value::Str(t.into()), ty);
        assert_eq!(
            value(&Value::Dec("-1234.50".into()), 0x0f),
            Key::Num(-1234.5)
        );
        assert_eq!(s("2026-01-02", 0x21), Key::Date(46_024.0));
        assert_eq!(s("12.34.56", 0x22), Key::Text("12:34:56".into()));
        assert_eq!(s("2026-01-02-12.00.00.000000", 0x25), Key::Date(46_024.5));
        assert_eq!(s("2026-01-02", 0x32), Key::Text("2026-01-02".into()));
        assert_eq!(value(&Value::Float(0.1f32.into()), 0x0d), Key::Num(0.1));
        assert_eq!(value(&Value::Bytes(vec![1]), 0x26), Key::Blank);
    }
}

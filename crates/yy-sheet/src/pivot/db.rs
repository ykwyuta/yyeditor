//! データベースへの接続（ブックの `connections` にあるもの）の確かめ。
//!
//! つなぐのは利用者が選んだときだけで、つなぐのは画面の側がする。接続と命令はファイルから来るので、
//! 読むだけの命令と、知っている種類の相手だけを通す。

/// データベースの接続。
#[derive(Clone, Debug, PartialEq)]
pub struct Db {
    pub name: String,
    connection: String,
    command: String,
    /// 命令が表の名前か（違えば SQL）
    table: bool,
}

/// つなぐ準備のできた形。
#[derive(Clone, Debug, PartialEq)]
pub struct Ready {
    /// 接続の文字列（利用者の名前と合い言葉は含まないことがある）
    pub connection: String,
    pub sql: String,
    /// 画面に出す、相手の場所
    pub place: String,
    /// 利用者の名前と合い言葉を聞く必要があるか（あれば、書いてある名前）
    pub login: Option<String>,
}

impl Ready {
    /// ODBC の接続なら、利用者の名前と合い言葉を足した文字列。
    pub fn odbc(&self, user: &str, word: &str) -> Option<String> {
        let mut all = pairs(&self.connection)?;
        if get(&all, &["Provider"]).is_some() {
            return None;
        }
        if !user.is_empty() {
            let old = ["uid", "user id", "user", "pwd", "password"];
            all.retain(|x| !old.contains(&&*x.0.to_lowercase()));
            all.push(("UID".into(), user.into()));
            all.push(("PWD".into(), word.into()));
        }
        let mut out = String::new();
        for (k, v) in &all {
            let v = if v.contains([';', '{', '}', '=', '"', '\'']) || k == "PWD" {
                format!("{{{}}}", v.replace('}', "}}"))
            } else {
                v.clone()
            };
            out.push_str(&format!("{k}={v};"));
        }
        Some(out)
    }
}

type Pairs = Vec<(String, String)>;

/// 接続の文字列を、名前と値に分ける。書き方の崩れたものは `None`。
fn pairs(text: &str) -> Option<Pairs> {
    let mut out = Vec::new();
    let mut rest = text.trim_start_matches([';', ' ', '\r', '\n', '\t']);
    while !rest.is_empty() {
        let (k, v) = rest.split_once('=')?;
        let v = v.trim_start();
        let (v, next) = match v.chars().next() {
            Some(q @ ('"' | '\'' | '{')) => {
                let q = if q == '{' { '}' } else { q };
                let mut own = String::new();
                let mut it = v[1..].char_indices().peekable();
                let end = loop {
                    let (i, c) = it.next()?;
                    if c != q {
                        own.push(c);
                    } else if it.peek().is_some_and(|n| n.1 == q) {
                        own.push(q);
                        it.next();
                    } else {
                        break i + 1 + c.len_utf8();
                    }
                };
                let next = v[end..].trim_start();
                if !next.is_empty() && !next.starts_with(';') {
                    return None;
                }
                (own, next)
            }
            _ => {
                let i = v.find(';').unwrap_or(v.len());
                (v[..i].trim_end().to_owned(), &v[i..])
            }
        };
        let k = k.trim();
        if k.is_empty() || k.contains(['"', '{', '}', ';']) || out.len() > 100 {
            return None;
        }
        out.push((k.to_owned(), v));
        rest = next.trim_start_matches([';', ' ', '\r', '\n', '\t']);
    }
    Some(out)
}

fn get<'a>(p: &'a Pairs, names: &[&str]) -> Option<&'a str> {
    p.iter()
        .find(|x| names.iter().any(|n| x.0.eq_ignore_ascii_case(n)))
        .map(|x| x.1.as_str())
        .filter(|v| !v.is_empty())
}

/// つないでよい相手（OLE DB のプロバイダーの名前の頭）。
const PROVIDERS: [&str; 7] = [
    "sqloledb",
    "msoledbsql",
    "sqlncli",
    "microsoft.ace.oledb.",
    "microsoft.jet.oledb.",
    "oraoledb.oracle",
    "msdasql",
];

/// 別の設定やプログラムを読み込ませる項目。
const BANNED: [&str; 6] = [
    "file name",
    "filedsn",
    "savefile",
    "remote provider",
    "remote server",
    "data provider",
];

/// 書き換えや、プログラム・ほかの場所を使う命令の語。
const WORDS: [&str; 27] = [
    "insert",
    "update",
    "delete",
    "drop",
    "alter",
    "create",
    "exec",
    "execute",
    "into",
    "merge",
    "truncate",
    "grant",
    "revoke",
    "deny",
    "call",
    "begin",
    "commit",
    "declare",
    "backup",
    "restore",
    "shutdown",
    "use",
    "waitfor",
    "openrowset",
    "opendatasource",
    "openquery",
    "shell",
];

/// SQL の、文字列・囲んだ名前・注釈の外にある語。書き方の崩れたもの・2 つ以上の命令は `None`。
fn words(sql: &str) -> Option<Vec<String>> {
    let c: Vec<char> = sql.trim().trim_end_matches(';').chars().collect();
    let (mut out, mut i) = (Vec::new(), 0);
    let mut word = String::new();
    while i < c.len() {
        let two = (c[i], c.get(i + 1).copied());
        let close = match two {
            ('\'', _) => Some('\''),
            ('"', _) => Some('"'),
            ('`', _) => Some('`'),
            ('[', _) => Some(']'),
            _ => None,
        };
        let part = c[i].is_alphanumeric() || matches!(c[i], '_' | '@' | '#' | '$');
        if (close.is_some() || !part) && !word.is_empty() {
            out.push(std::mem::take(&mut word).to_lowercase());
        }
        if let Some(q) = close {
            i += 1;
            loop {
                if *c.get(i)? != q {
                    i += 1;
                } else if c.get(i + 1) == Some(&q) {
                    i += 2;
                } else {
                    break;
                }
            }
        } else if two == ('-', Some('-')) {
            while i < c.len() && !matches!(c[i], '\r' | '\n') {
                i += 1;
            }
            continue;
        } else if two == ('/', Some('*')) {
            i += 2;
            while two_at(&c, i)? != ('*', '/') {
                i += 1;
            }
            i += 1;
        } else if c[i] == ';' {
            return None;
        } else if part {
            word.push(c[i]);
        }
        i += 1;
    }
    if !word.is_empty() {
        out.push(word.to_lowercase());
    }
    Some(out)
}

fn two_at(c: &[char], i: usize) -> Option<(char, char)> {
    Some((*c.get(i)?, *c.get(i + 1)?))
}

/// 読むだけの命令か。
fn reads(sql: &str) -> bool {
    let Some(w) = words(sql) else {
        return false;
    };
    let banned = |w: &String| WORDS.contains(&&**w) || w.starts_with("xp_") || w.starts_with("sp_");
    matches!(w.first().map(String::as_str), Some("select" | "with"))
        && w.iter().any(|w| w == "select")
        && !w.iter().any(banned)
}

/// 表の名前だけの命令を、SQL の名前にする。
fn table_name(t: &str) -> Option<String> {
    let t = t.trim();
    if t.is_empty() || t.chars().any(char::is_control) {
        return None;
    }
    // `"db"."dbo"."表"`・`[表]` のように囲んであれば、そのまま
    if t.contains(['"', '[', '`']) {
        let outside = words(t)?;
        let plain = outside.iter().all(|w| !WORDS.contains(&&**w));
        let marks = t.matches(['(', ',']).count();
        return (plain && marks == 0).then(|| t.to_owned());
    }
    if t.contains([']', '\'', ';']) {
        return None;
    }
    if t.chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
    {
        return Some(t.to_owned());
    }
    Some(format!("[{t}]"))
}

impl Db {
    /// `kind` は `dbPr` の `commandType`（2 が SQL、3 が表。なければ SQL）。
    pub(super) fn new(name: &str, connection: &str, command: &str, kind: &str) -> Option<Db> {
        let table = match kind {
            "3" => true,
            "" | "2" | "4" => false,
            _ => return None,
        };
        let filled = !connection.trim().is_empty() && !command.trim().is_empty();
        filled.then(|| Db {
            name: name.to_owned(),
            connection: connection.to_owned(),
            command: command.to_owned(),
            table,
        })
    }

    /// つないでよいかを確かめ、つなぐ準備をする。
    pub fn ready(&self) -> Result<Ready, String> {
        const BAD: &str = "接続の書き方を読めません";
        const KIND: &str = "この種類の接続には対応していません";
        let t = self.connection.trim_start();
        let head = |h: &str| t.get(..h.len()).is_some_and(|x| x.eq_ignore_ascii_case(h));
        let t = if head("OLEDB;") || head("ODBC;") {
            &t[t.find(';').unwrap_or(0) + 1..]
        } else {
            t
        };
        let all = pairs(t).ok_or(BAD)?;
        let provider = get(&all, &["Provider"]).map(str::to_lowercase);
        if let Some(p) = &provider
            && !PROVIDERS.iter().any(|x| p.starts_with(x))
        {
            return Err(format!("{KIND}（{p}）"));
        }
        let odbc = provider.as_deref().is_none_or(|p| p.starts_with("msdasql"));
        // ODBC の接続は、中にもう 1 つの文字列を持つことがある
        let inner = match get(&all, &["Extended Properties"]).filter(|_| odbc) {
            Some(t) => pairs(t).ok_or(BAD)?,
            None => Vec::new(),
        };
        for (k, v) in all.iter().chain(&inner) {
            let k = k.to_lowercase();
            if BANNED.contains(&&*k) || (k == "driver" && v.contains(['\\', '/', ':'])) {
                return Err(format!("{KIND}（{k}）"));
            }
        }
        if v_empty(&all) {
            return Err(BAD.into());
        }
        let both: Pairs = all.iter().chain(&inner).cloned().collect();
        let sql = if self.table {
            let t = table_name(&self.command).ok_or("表の名前を読めません")?;
            format!("SELECT * FROM {t}")
        } else {
            let t = self.command.trim();
            if !reads(t) {
                return Err(
                    "データを読むだけの命令（1 つの SELECT）ではないため、実行しません".into(),
                );
            }
            t.to_owned()
        };
        // 書き方を整えて組み直す（読み違いで、確かめたのと別の意味にならないように）
        let mut connection = String::new();
        for (k, v) in &all {
            let v = if odbc && provider.is_none() {
                if v.contains([';', '{', '}', '=', '"', '\'']) {
                    format!("{{{}}}", v.replace('}', "}}"))
                } else {
                    v.clone()
                }
            } else {
                format!("\"{}\"", v.replace('"', "\"\""))
            };
            connection.push_str(&format!("{k}={v};"));
        }
        let place: Vec<&str> = [
            &["Data Source", "Server", "DBQ", "DSN"][..],
            &["Initial Catalog", "Database"][..],
        ]
        .iter()
        .filter_map(|n| get(&both, n))
        .collect();
        let file = (provider.as_deref()).is_some_and(|p| p.starts_with("microsoft."))
            || get(&both, &["DBQ"]).is_some();
        let trusted = get(&both, &["Integrated Security", "Trusted_Connection"]).is_some_and(|v| {
            ["sspi", "yes", "true"]
                .iter()
                .any(|x| v.eq_ignore_ascii_case(x))
        });
        let given = get(&both, &["Password", "PWD"]).is_some();
        let dsn = get(&both, &["DSN"]).is_some();
        let user = get(&both, &["User ID", "UID", "User"]).unwrap_or("");
        let login = !file && !trusted && !given && (!dsn || !user.is_empty());
        Ok(Ready {
            connection,
            sql,
            place: place.join(" の "),
            login: login.then(|| user.to_owned()),
        })
    }
}

fn v_empty(p: &Pairs) -> bool {
    p.iter().all(|x| x.1.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db(connection: &str, command: &str, kind: &str) -> Result<Ready, String> {
        Db::new("x", connection, command, kind).unwrap().ready()
    }

    #[test]
    fn prepares_known_connections() {
        let r = db(
            "OLEDB;Provider=SQLOLEDB.1;Integrated Security=SSPI;Data Source=srv\\a;Initial Catalog=売上",
            "\"売上\".\"dbo\".\"明細\"",
            "3",
        )
        .unwrap();
        assert_eq!(r.sql, "SELECT * FROM \"売上\".\"dbo\".\"明細\"");
        assert_eq!((&*r.place, r.login), ("srv\\a の 売上", None));
        let r = db(
            "Provider=MSOLEDBSQL;User ID=sa;Data Source=s",
            "select 1",
            "2",
        )
        .unwrap();
        assert_eq!(r.login.as_deref(), Some("sa"));
        let r = db(
            "DRIVER={SQL Server};SERVER=s;UID=u;PWD=a}b;",
            "select 1",
            "",
        )
        .unwrap();
        assert_eq!(r.login, None);
        assert_eq!(r.connection, "DRIVER=SQL Server;SERVER=s;UID=u;PWD={a}}b};");
        assert_eq!(r.odbc("", "").unwrap(), r.connection);
        let own = r.odbc("x", "p;}").unwrap();
        assert_eq!(own, "DRIVER=SQL Server;SERVER=s;UID=x;PWD={p;}}};");
        let r = db(
            "Provider=Microsoft.ACE.OLEDB.12.0;Data Source=C:\\a;b.accdb;",
            "売上 表",
            "3",
        );
        assert!(r.is_err());
        let r = db(
            "Provider=Microsoft.ACE.OLEDB.12.0;Data Source=\"C:\\a;b.accdb\";Jet OLEDB:Database Password=\"\";Jet OLEDB:Don't Copy Locale on Compact=False",
            "売上 表",
            "3",
        )
        .unwrap();
        assert_eq!(
            (&*r.sql, &*r.place),
            ("SELECT * FROM [売上 表]", "C:\\a;b.accdb")
        );
        assert!(r.connection.contains("Data Source=\"C:\\a;b.accdb\";"));
    }

    #[test]
    fn refuses_dangerous_connections() {
        for c in [
            "Provider=MSDataShape;Data Provider=SQLOLEDB;Data Source=s",
            "Provider=MSPersist;",
            "File Name=\\\\x\\a.udl",
            "FILEDSN=\\\\x\\a.dsn",
            "DRIVER={C:\\x.dll};SERVER=s",
            "Provider=MSDASQL;Extended Properties=\"DRIVER=\\\\x\\y.dll\"",
            "Provider=\"SQLOLEDB",
            "Provider='SQLOLEDB'x;Data Source=s",
            "nothing",
            ";",
        ] {
            assert!(db(c, "select 1", "2").is_err(), "{c}");
        }
        assert!(Db::new("x", "DSN=a", "cube", "1").is_none());
        assert!(Db::new("x", "", "select 1", "2").is_none());
    }

    #[test]
    fn allows_only_reading() {
        for s in [
            "select * from t",
            "SELECT a, 'drop; it''s' FROM [delete me] -- update\r\nWHERE b=1;",
            "with x as (select 1 a) select * from x /* ; */",
            "select \"into\" from t",
        ] {
            assert!(reads(s), "{s}");
        }
        for s in [
            "",
            "drop table t",
            "select * into b from t",
            "select 1; drop table t",
            "select 1 /* a */ ; delete from t",
            "with x as (select 1 a) delete from x",
            "select * from openrowset('x','y','z')",
            "exec xp_cmdshell 'dir'",
            "select 'open",
            "select shell('calc')",
            "select 1 /* open",
            "with x",
        ] {
            assert!(!reads(s), "{s}");
        }
        assert_eq!(table_name("dbo.t").as_deref(), Some("dbo.t"));
        assert_eq!(table_name("a b").as_deref(), Some("[a b]"));
        for t in [
            "t; drop table x",
            "[a]; drop table x",
            "[a] where shell(1)",
            "",
            "a]b",
        ] {
            assert_eq!(table_name(t), None, "{t}");
        }
    }
}

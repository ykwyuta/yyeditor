//! データベースへの接続（ブックの `connections` にあるもの）の確かめ。
//!
//! つなぐのは利用者が選んだときだけで、つなぐのは画面の側がする。接続と命令はファイルから来るので、
//! 読むだけの命令と、知っている種類の相手だけを通す。相手の種類は yydbmanager が対応するものに合わせ、
//! 組み込みのドライバーで読む（Windows の ODBC・OLE DB は使わない）。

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
    pub sql: String,
    /// 画面に出す、相手の場所
    pub place: String,
    /// 利用者の名前と合い言葉を聞く必要があるか（あれば、書いてある名前）
    pub login: Option<String>,
    pub server: Server,
}

/// つなぐ相手。
#[derive(Clone, PartialEq)]
pub struct Server {
    pub kind: Kind,
    /// 接続の文字列に書いてあった、利用者の名前と合い言葉
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.kind)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    SqlServer(SqlServer),
    /// `サーバー:ポート/サービス名`・`(DESCRIPTION=…)`・tnsnames.ora の名前
    Oracle(String),
    PostgreSql(Host),
    MySql(Host),
    Db2(Host),
    /// ファイルの場所
    Sqlite(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SqlServer {
    pub host: String,
    pub instance: Option<String>,
    pub port: Option<u16>,
    pub database: String,
    /// 暗号にできなければ、つながない
    pub encrypt: bool,
    /// 証明書を確かめない
    pub trust: bool,
    pub read_only: bool,
    /// ビットを 1・0 にする（ODBC の接続。Excel と同じ）
    pub bits: bool,
}

/// サーバーの名前とポートでつなぐ相手。
#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub tls: Tls,
}

/// 通信の暗号。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tls {
    Off,
    /// 相手ができれば暗号にする（証明書は確かめない）
    Prefer,
    /// 必ず暗号にする（証明書は確かめない）
    Require,
    /// 証明書を確かめる（サーバーの名前は確かめない）
    Ca,
    /// 証明書とサーバーの名前を確かめる
    Full,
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

/// 書き換えや、プログラム・ほかの場所を使う命令の語。
const WORDS: [&str; 32] = [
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
    "load_file",
    "load_extension",
    "lo_export",
    "dblink",
    "dblink_exec",
];

/// 種類で違う、SQL の書き方。
#[derive(Clone, Copy, Default)]
struct Marks {
    /// `[名前]`
    square: bool,
    /// MySQL の `#` の注釈と、空白の要る `--`
    hash: bool,
    /// PostgreSQL の `$$文字列$$`
    dollar: bool,
    /// 文字列の中の `\'`（MySQL・PostgreSQL の `E'…'`）
    escape: bool,
}

impl Kind {
    fn marks(&self) -> Marks {
        let my = matches!(self, Kind::MySql(_));
        let pg = matches!(self, Kind::PostgreSql(_));
        Marks {
            square: matches!(self, Kind::SqlServer(_) | Kind::Sqlite(_)),
            hash: my,
            dollar: pg,
            escape: my || pg,
        }
    }
}

/// SQL の、文字列・囲んだ名前・注釈の外にある語。書き方の崩れたもの・2 つ以上の命令は `None`。
/// 相手と読み方が食い違い、命令を見落とすおそれのある書き方も `None` にする。
fn words(sql: &str, m: Marks) -> Option<Vec<String>> {
    let c: Vec<char> = sql.trim().trim_end_matches(';').chars().collect();
    let (mut out, mut i) = (Vec::new(), 0);
    let mut word = String::new();
    while i < c.len() {
        let two = (c[i], c.get(i + 1).copied());
        let close = match two {
            ('\'', _) => Some('\''),
            ('"', _) => Some('"'),
            ('`', _) => Some('`'),
            ('[', _) if m.square => Some(']'),
            _ => None,
        };
        let part = c[i].is_alphanumeric() || matches!(c[i], '_' | '@' | '#' | '$');
        if (close.is_some() || !part) && !word.is_empty() {
            out.push(std::mem::take(&mut word).to_lowercase());
        }
        let odd = match c[i] {
            '#' => m.hash,
            '$' => m.dollar && word.is_empty(),
            '-' => m.hash && two.1 == Some('-') && c.get(i + 2).is_some_and(|n| *n > ' '),
            // 相手しだいで動く注釈（`/*! … */`）
            '/' => two.1 == Some('*') && matches!(c.get(i + 2), Some('!' | 'M')),
            _ => false,
        };
        if odd {
            return None;
        }
        if let Some(q) = close {
            i += 1;
            loop {
                if m.escape && two_at(&c, i) == Some(('\\', q)) {
                    return None;
                }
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
                // 注釈の中の注釈は、相手によって終わりが違う
                if two_at(&c, i) == Some(('/', '*')) {
                    return None;
                }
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
fn reads(sql: &str, m: Marks) -> bool {
    let Some(w) = words(sql, m) else {
        return false;
    };
    let banned = |w: &String| WORDS.contains(&&**w) || w.starts_with("xp_") || w.starts_with("sp_");
    matches!(w.first().map(String::as_str), Some("select" | "with"))
        && w.iter().any(|w| w == "select")
        && !w.iter().any(banned)
}

/// 表の名前だけの命令を、SQL の名前にする。
fn table_name(t: &str, kind: &Kind) -> Option<String> {
    let t = t.trim();
    if t.is_empty() || t.chars().any(char::is_control) {
        return None;
    }
    // `"db"."dbo"."表"`・`[表]` のように囲んであれば、そのまま
    if t.contains(['"', '[', '`']) {
        let outside = words(t, kind.marks())?;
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
    Some(match kind {
        Kind::SqlServer(_) => format!("[{t}]"),
        Kind::MySql(_) => format!("`{t}`"),
        _ => format!("\"{t}\""),
    })
}

/// Windows の利用者でつなぐか。
fn trusted(p: &Pairs) -> bool {
    get(p, &["Integrated Security", "Trusted_Connection"])
        .is_some_and(|v| v.eq_ignore_ascii_case("sspi") || yes(v))
}

/// 書いてあるとおりに「はい」か。
fn yes(v: &str) -> bool {
    let v = v.trim().to_lowercase();
    ["true", "yes", "1", "mandatory", "strict"].contains(&&*v)
}

/// SQL Server の場所（`tcp:サーバー\\名前,ポート`）を分ける。TCP で届かない形は `None`。
fn sql_server(place: &str) -> Option<(String, Option<String>, Option<u16>)> {
    let mut t = place.trim();
    if t.get(..4).is_some_and(|h| h.eq_ignore_ascii_case("tcp:")) {
        t = t[4..].trim();
    }
    let (t, port) = match t.split_once(',') {
        Some((t, p)) => (t.trim(), Some(p.trim().parse().ok().filter(|p| *p > 0)?)),
        None => (t, None),
    };
    let (host, name) = match t.split_once('\\') {
        Some((h, n)) => (h.trim(), Some(n.trim())),
        None => (t, None),
    };
    let host = match &*host.to_lowercase() {
        "." | "(local)" => "localhost",
        // np:・lpc:・(localdb) と、名前でないもの
        "" | "(localdb)" => return None,
        h if h.contains([':', '/', '\\', '(', ' ']) && h.parse::<std::net::Ipv6Addr>().is_err() => {
            return None;
        }
        _ => host,
    };
    let plain = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '#' | '-');
    if name.is_some_and(|n| n.is_empty() || !n.chars().all(plain)) {
        return None;
    }
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let name = name.filter(|n| port.is_none() && !n.eq_ignore_ascii_case("mssqlserver"));
    Some((host, name.map(str::to_owned), port))
}

const KIND: &str = "この種類の接続には対応していません";

/// サーバーの名前とポート。`about` は相手の種類の名前。
fn host(
    host: Option<&str>,
    port: Option<&str>,
    usual: u16,
    about: &str,
) -> Result<(String, u16), String> {
    let t = host
        .map(str::trim)
        .ok_or_else(|| format!("{about} のサーバーの名前が、接続に書いてありません"))?;
    let odd = |c: char| c.is_control() || c.is_whitespace() || "/\\,;@()[]".contains(c);
    let port = match port {
        Some(p) => p.trim().parse().ok().filter(|p| *p > 0),
        None => Some(usual),
    };
    match port {
        Some(p) if !t.contains(odd) => Ok((t.to_owned(), p)),
        _ => Err(format!("{about} のサーバーの名前かポートを読めません")),
    }
}

/// PostgreSQL・MySQL の `SSLMODE`。
fn tls(p: &Pairs) -> Result<Tls, String> {
    let Some(v) = get(p, &["sslmode", "ssl-mode"]) else {
        return Ok(Tls::Prefer);
    };
    Ok(match &*v.trim().to_lowercase() {
        "disable" | "disabled" => Tls::Off,
        "allow" | "prefer" | "preferred" => Tls::Prefer,
        "require" | "required" => Tls::Require,
        "verify-ca" | "verify_ca" => Tls::Ca,
        "verify-full" | "verify_identity" => Tls::Full,
        _ => return Err(format!("暗号の指定（SSLMODE={v}）を読めません")),
    })
}

/// つなぐ相手（`p` は接続の文字列の全体）。
fn server(p: &Pairs, provider: Option<&str>) -> Result<Server, String> {
    let driver = get(p, &["Driver"]).unwrap_or("").to_lowercase();
    let is = |heads: &[&str]| provider.is_some_and(|p| heads.iter().any(|h| p.starts_with(h)));
    let odbc = |word: &str| (provider.is_none() || is(&["msdasql"])) && driver.contains(word);
    let ms = odbc("sql server") || odbc("sql native client");
    let database = |names: &[&str]| get(p, names).unwrap_or("").trim().to_owned();
    let kind = if is(&["sqloledb", "msoledbsql", "sqlncli"]) || ms {
        let places = [
            "Data Source",
            "Server",
            "Address",
            "Addr",
            "Network Address",
        ];
        let (host, instance, port) = get(p, &places).and_then(sql_server).ok_or(
            "SQL Server の場所を読めません。TCP/IP でつなげる「サーバー,ポート」か「サーバー\\インスタンス名」が要ります（名前付きパイプ・LocalDB には対応していません）",
        )?;
        // 新しいドライバーは、書いてなければ暗号と証明書の確かめをする
        let new = is(&["msoledbsql19"]) || driver.contains("driver 18");
        let encrypt = get(p, &["Encrypt", "Use Encryption for Data"]).map_or(new, yes);
        let trust = get(p, &["TrustServerCertificate", "Trust Server Certificate"]);
        Kind::SqlServer(SqlServer {
            host,
            instance,
            port,
            database: database(&["Initial Catalog", "Database"]),
            encrypt,
            trust: trust.map_or(!encrypt, |t| yes(t) || !encrypt),
            read_only: get(p, &["ApplicationIntent", "Application Intent"])
                .is_some_and(|v| v.to_lowercase().replace(' ', "") == "readonly"),
            bits: ms,
        })
    } else if is(&["oraoledb.oracle", "msdaora"]) || odbc("oracle") {
        let place = get(p, &["Data Source", "DBQ", "Server"]).ok_or("つなぐ相手がありません")?;
        // 証明書などのファイルの場所を、ブックに決めさせない
        if place.to_lowercase().contains("wallet") {
            return Err("ウォレットの場所を書いた接続には対応していません".into());
        }
        Kind::Oracle(place.trim().to_owned())
    } else if odbc("postgresql") || odbc("psqlodbc") {
        let at = get(p, &["Server", "Servername", "Host"]);
        let (host, port) = host(at, get(p, &["Port"]), 5432, "PostgreSQL")?;
        Kind::PostgreSql(Host {
            host,
            port,
            database: database(&["Database"]),
            tls: tls(p)?,
        })
    } else if odbc("mysql") {
        let at = get(p, &["Server", "Host"]);
        let (host, port) = host(at, get(p, &["Port"]), 3306, "MySQL")?;
        Kind::MySql(Host {
            host,
            port,
            database: database(&["Database", "DB"]),
            tls: tls(p)?,
        })
    } else if is(&["ibmdadb2", "ibmoledb"]) || odbc("db2") {
        let (mut at, mut port) = (get(p, &["Hostname"]), get(p, &["Port", "ServiceName"]));
        if at.is_none()
            && let Some((h, n)) = get(p, &["Location"]).and_then(|l| l.rsplit_once(':'))
        {
            (at, port) = (Some(h), Some(n));
        }
        if at.is_none() {
            return Err("Db2 には、サーバーの名前（Hostname）とポートを書いた接続でつなぎます。PC に登録した別名には対応していません".into());
        }
        let (host, port) = host(at, port, 50_000, "Db2")?;
        let tls = match get(p, &["Security"]) {
            Some(v) if v.trim().eq_ignore_ascii_case("ssl") => Tls::Full,
            Some(_) => return Err("Db2 の Security の指定を読めません".into()),
            None => Tls::Off,
        };
        Kind::Db2(Host {
            host,
            port,
            database: database(&["Database", "Data Source", "Initial Catalog"]),
            tls,
        })
    } else if odbc("sqlite") {
        let at = get(p, &["Database", "DBQ"]).ok_or("SQLite のファイルの場所がありません")?;
        // 今のフォルダーしだいで別のファイルにならないように、場所の全体を求める
        let b = at.as_bytes();
        let full = b.len() > 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/');
        if !full && !at.starts_with("\\\\") {
            return Err(
                "SQLite のファイルの場所は、ドライブの名前から書いてある必要があります".into(),
            );
        }
        Kind::Sqlite(at.to_owned())
    } else {
        let what = if let Some(d) = get(p, &["DSN", "FILEDSN"]) {
            format!("DSN: {d}")
        } else {
            match provider.filter(|p| !p.starts_with("msdasql")) {
                Some(p) => p.to_owned(),
                None => driver,
            }
        };
        return Err(format!(
            "{KIND}（{what}）。\nつなげるのは、SQL Server・Oracle・PostgreSQL・MySQL・Db2・SQLite です"
        ));
    };
    // Windows の利用者でつなぐときは、書いてある名前を使わない
    let user = get(p, &["User ID", "UID", "User", "Username"]).filter(|_| !trusted(p));
    Ok(Server {
        kind,
        user: user.unwrap_or("").into(),
        password: get(p, &["Password", "PWD"]).unwrap_or("").into(),
    })
}

/// 画面に出す、相手の場所。
fn place(kind: &Kind, p: &Pairs) -> String {
    let (at, db) = match kind {
        Kind::SqlServer(s) => {
            let names = [
                "Data Source",
                "Server",
                "Address",
                "Addr",
                "Network Address",
            ];
            (get(p, &names).unwrap_or("").to_owned(), &s.database)
        }
        Kind::Oracle(t) | Kind::Sqlite(t) => return t.clone(),
        Kind::PostgreSql(h) | Kind::MySql(h) | Kind::Db2(h) => {
            (format!("{}:{}", h.host, h.port), &h.database)
        }
    };
    match db.is_empty() {
        true => at,
        false => format!("{at} の {db}"),
    }
}

impl Db {
    /// 試験用: 接続の文字列と命令から作る。
    #[doc(hidden)]
    pub fn of(connection: &str, command: &str, table: bool) -> Option<Db> {
        Db::new("", connection, command, if table { "3" } else { "2" })
    }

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
        let t = self.connection.trim_start();
        let head = |h: &str| t.get(..h.len()).is_some_and(|x| x.eq_ignore_ascii_case(h));
        let t = if head("OLEDB;") || head("ODBC;") {
            &t[t.find(';').unwrap_or(0) + 1..]
        } else {
            t
        };
        let mut all = pairs(t).ok_or(BAD)?;
        let provider = get(&all, &["Provider"]).map(str::to_lowercase);
        // ODBC の接続は、中にもう 1 つの文字列を持つことがある
        if provider.as_deref().is_none_or(|p| p.starts_with("msdasql"))
            && let Some(t) = get(&all, &["Extended Properties"])
        {
            let inner = pairs(t).ok_or(BAD)?;
            all.extend(inner);
        }
        if all.iter().all(|x| x.1.is_empty()) {
            return Err(BAD.into());
        }
        let server = server(&all, provider.as_deref())?;
        let sql = if self.table {
            let t = table_name(&self.command, &server.kind).ok_or("表の名前を読めません")?;
            format!("SELECT * FROM {t}")
        } else {
            let t = self.command.trim();
            if !reads(t, server.kind.marks()) {
                return Err(
                    "データを読むだけの命令（1 つの SELECT）ではないため、実行しません".into(),
                );
            }
            // Oracle は、終わりの「;」を受け付けない
            t.trim_end_matches([';', ' ', '\r', '\n', '\t']).to_owned()
        };
        let user = get(&all, &["User ID", "UID", "User", "Username"]).unwrap_or("");
        let free = matches!(server.kind, Kind::Sqlite(_))
            || (trusted(&all) && matches!(server.kind, Kind::SqlServer(_)));
        let login = !free && server.password.is_empty();
        Ok(Ready {
            sql,
            place: place(&server.kind, &all),
            login: login.then(|| user.to_owned()),
            server,
        })
    }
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
        let login = |c: &str| db(c, "select 1", "2").unwrap().login;
        let c = "Provider=MSOLEDBSQL;User ID=sa;Data Source=s";
        assert_eq!(login(c).as_deref(), Some("sa"));
        let r = db(
            "DRIVER={SQL Server};SERVER=s;UID=u;PWD={a}}b;};",
            "a b",
            "3",
        )
        .unwrap();
        assert_eq!((r.login, &*r.server.password), (None, "a}b;"));
        assert_eq!(r.sql, "SELECT * FROM [a b]");
    }

    #[test]
    fn finds_sql_server_and_oracle() {
        let of = |c: &str| db(c, "select 1 ;", "2").unwrap();
        let ms = |c: &str| match of(c).server.kind {
            Kind::SqlServer(s) => s,
            x => panic!("{x:?}"),
        };
        let s =
            ms("Provider=SQLOLEDB.1;Data Source=tcp:db.x , 11433;Initial Catalog=売上;User ID=u");
        assert_eq!(
            (&*s.host, s.port, &*s.database),
            ("db.x", Some(11433), "売上")
        );
        assert!(!s.encrypt && s.trust && !s.bits);
        let s = ms("Driver={ODBC Driver 18 for SQL Server};Server=.\\SQLEXPRESS;UID=u");
        assert_eq!(
            (&*s.host, s.instance.as_deref()),
            ("localhost", Some("SQLEXPRESS"))
        );
        assert!(s.encrypt && !s.trust && s.bits);
        let s =
            ms("Provider=MSOLEDBSQL;Data Source=h;Encrypt=Mandatory;TrustServerCertificate=Yes");
        assert!(s.encrypt && s.trust);
        let s = ms("Provider=MSOLEDBSQL;Data Source=::1;Application Intent=READONLY");
        assert!(s.host == "[::1]" && s.read_only);
        let s = ms("Provider=MSDASQL.1;Extended Properties=\"DRIVER=SQL Server;SERVER=h\"");
        assert_eq!(&*s.host, "h");
        let r = of("Provider=SQLOLEDB;Data Source=h;Integrated Security=SSPI;User ID=u");
        assert_eq!((r.login, &*r.server.user), (None, ""));
        let r = of("Provider=OraOLEDB.Oracle.1;Data Source=h:1521/x;User ID=u;Password=p");
        assert_eq!(r.sql, "select 1");
        let s = r.server;
        assert_eq!(s.kind, Kind::Oracle("h:1521/x".into()));
        assert_eq!((&*s.user, &*s.password), ("u", "p"));
        assert!(!format!("{s:?}").contains("\"p\""));
        let c = "Driver={Oracle in OraClient19Home1};DBQ=orcl;UID=u";
        let r = db(c, "売上 表", "3").unwrap();
        assert_eq!(r.sql, "SELECT * FROM \"売上 表\"");
        let bad = "Provider=OraOLEDB.Oracle;Data Source=\"(DESCRIPTION=(SECURITY=(MY_WALLET_DIRECTORY=\\\\x\\y)))\"";
        assert!(db(bad, "select 1", "2").is_err());
    }

    #[test]
    fn finds_other_servers() {
        let host = |port, tls| Host {
            host: "db.x".into(),
            port,
            database: "売上".into(),
            tls,
        };
        for (c, kind, table) in [
            (
                "Driver={PostgreSQL Unicode(x64)};Server=db.x;Database=売上;UID=u;sslmode=verify-full",
                Kind::PostgreSql(host(5432, Tls::Full)),
                "\"a b\"",
            ),
            (
                "Provider=MSDASQL;Extended Properties=\"DRIVER={MySQL ODBC 8.0 Unicode Driver};SERVER=db.x;PORT=13306;DATABASE=売上\"",
                Kind::MySql(host(13306, Tls::Prefer)),
                "`a b`",
            ),
            (
                "Provider=IBMDADB2.DB2COPY1;Data Source=売上;Location=db.x:15000;Security=SSL",
                Kind::Db2(host(15000, Tls::Full)),
                "\"a b\"",
            ),
            (
                "Driver={IBM DB2 ODBC DRIVER};Database=売上;Hostname=db.x;Protocol=TCPIP",
                Kind::Db2(host(50000, Tls::Off)),
                "\"a b\"",
            ),
        ] {
            let r = db(c, "a b", "3").unwrap();
            assert_eq!(r.server.kind, kind);
            assert_eq!(r.sql, format!("SELECT * FROM {table}"));
            assert!(r.place.starts_with("db.x:") && r.login.is_some(), "{c}");
        }
        let r = db("Driver={SQLite3 ODBC Driver};Database=C:\\a b.db", "t", "3").unwrap();
        assert_eq!(r.server.kind, Kind::Sqlite("C:\\a b.db".into()));
        assert_eq!((&*r.place, r.login), ("C:\\a b.db", None));
    }

    #[test]
    fn refuses_other_connections() {
        for c in [
            "Provider=MSDataShape;Data Provider=SQLOLEDB;Data Source=s",
            "Provider=MSPersist;",
            "File Name=\\\\x\\a.udl",
            "FILEDSN=\\\\x\\a.dsn",
            "DSN=a;UID=u",
            "DRIVER={C:\\x.dll};SERVER=s",
            "Provider=MSDASQL;Extended Properties=\"DRIVER=\\\\x\\y.dll\"",
            "Provider=\"SQLOLEDB",
            "Provider='SQLOLEDB'x;Data Source=s",
            "nothing",
            ";",
            // yydbmanager が対応していないもの
            "Provider=Microsoft.ACE.OLEDB.12.0;Data Source=C:\\a.accdb",
            "Driver={Microsoft Access Driver (*.mdb, *.accdb)};DBQ=C:\\a.accdb",
            "Provider=SQLOLEDB;Data Source=np:\\\\h\\pipe\\sql",
            "Provider=MSOLEDBSQL;Data Source=(localdb)\\MSSQLLocalDB",
            "Provider=SQLOLEDB;Data Source=h,x",
            "Provider=IBMDADB2;Data Source=ALIAS",
            "Driver={PostgreSQL Unicode};Database=d",
            "Driver={PostgreSQL Unicode};Server=h;Port=x",
            "Driver={PostgreSQL Unicode};Server=h;sslmode=?",
            "Driver={MySQL ODBC 8.0 Unicode Driver};Server=/tmp/x",
            "Driver={SQLite3 ODBC Driver};Database=a.db",
        ] {
            assert!(db(c, "select 1", "2").is_err(), "{c}");
        }
        assert!(Db::new("x", "DSN=a", "cube", "1").is_none());
        assert!(Db::new("x", "", "select 1", "2").is_none());
    }

    /// 相手と読み方の違う書き方で、読むだけでない命令を隠せない。
    #[test]
    fn dialects_cannot_hide_words() {
        let of = |c: &str, q: &str| db(&format!("Driver={{{c}}};Server=h"), q, "2").is_ok();
        for q in [
            r"select 'a\'' into outfile '/x' -- '",
            "select 1--1 into outfile '/x'",
            "select 1 # '\n into outfile '/x'",
            "select 1 /*! into outfile '/x' */",
            "select [ into outfile '/x' ]",
        ] {
            assert!(!of("MySQL ODBC", q), "{q}");
        }
        for q in [
            r"select E'a\'' into b -- '",
            "select $$'$$ into b from t --'",
            "select $a$'$a$ into b from t --'",
            "select a[1] into b from t",
            "select 1 /* /* */ ' */ into b --'",
        ] {
            assert!(!of("PostgreSQL", q), "{q}");
        }
        assert!(of(
            "PostgreSQL",
            r"select a[1], 'C:\x' from t where b = 'it''s' -- c"
        ));
        assert!(of("MySQL ODBC", r"select `into`, 'a\n' from t -- c"));
    }

    #[test]
    fn allows_only_reading() {
        let k = db("Driver={SQL Server};Server=s", "select 1", "2")
            .unwrap()
            .server
            .kind;
        let m = k.marks();
        for s in [
            "select * from t",
            "SELECT a, 'drop; it''s' FROM [delete me] -- update\r\nWHERE b=1;",
            "with x as (select 1 a) select * from x /* ; */",
            "select \"into\" from t",
        ] {
            assert!(reads(s, m), "{s}");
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
            assert!(!reads(s, m), "{s}");
        }
        assert_eq!(table_name("dbo.t", &k).as_deref(), Some("dbo.t"));
        assert_eq!(table_name("a b", &k).as_deref(), Some("[a b]"));
        for t in [
            "t; drop table x",
            "[a]; drop table x",
            "[a] where shell(1)",
            "",
            "a]b",
        ] {
            assert_eq!(table_name(t, &k), None, "{t}");
        }
    }
}

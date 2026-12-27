//! データベースのデータを、実行ファイルが渡した組み込みのドライバー（`yy-db`）で読む。

use std::sync::OnceLock;

use yy_sheet::pivot::data::Given;
use yy_sheet::pivot::db::{Ready, Server};

/// データベースを読む関数（つなぐ相手・SQL・利用者の名前と合い言葉・途中の知らせ）。
pub type DbReadFn =
    fn(&Server, &str, &(String, String), &dyn Fn(usize) -> bool) -> Result<Vec<Given>, String>;

static READ: OnceLock<DbReadFn> = OnceLock::new();

pub(super) fn set(f: Option<DbReadFn>) {
    if let Some(f) = f {
        let _ = READ.set(f);
    }
}

/// つないで読む。`go` には読んだ行の数を渡し、`false` が返れば止める（別のスレッドで呼ぶこと）。
pub(super) fn read(
    r: &Ready,
    login: &(String, String),
    go: &dyn Fn(usize) -> bool,
) -> Result<Vec<Given>, String> {
    let f = READ
        .get()
        .ok_or("この版の yysheet は、データベースの読み取りを含んでいません")?;
    f(&r.server, &r.sql, login, go)
}

//! yysheet の実行ファイル（スプレッドシート。15 章）。
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    // yysheet [ファイル（.yys・.xlsx・.xlsb・.xls・.csv・.tsv・固定長）| ssh://接続先/パス]
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if first.as_deref().is_some_and(|arg| arg == "--mcp") {
        if let Err(e) =
            yy_win::run_sheet_mcp(args.next().map(std::path::PathBuf::from), ssh(), db())
        {
            eprintln!("yysheet: {e}");
            std::process::exit(1);
        }
        return;
    }
    let initial = first.map(std::path::PathBuf::from);
    let target = args
        .next()
        .filter(|s| s == "--yy-draw-target")
        .and_then(|_| args.next()?.into_string().ok());
    if let Err(e) = yy_win::run_sheet_at(initial, ssh(), db(), target) {
        eprintln!("yysheet: {e}");
        std::process::exit(1);
    }
}

/// SSH の接続の実装（OpenSSH は使わない。11 章 4）。
#[cfg(all(windows, feature = "ssh"))]
fn ssh() -> Option<yy_win::ConnectorFactory> {
    Some(yy_ssh::SshConnector::factory())
}

#[cfg(all(windows, not(feature = "ssh")))]
fn ssh() -> Option<yy_win::ConnectorFactory> {
    None
}

/// データベースを読む実装（yydbmanager と同じドライバー）。
#[cfg(all(windows, feature = "db"))]
fn db() -> Option<yy_win::DbReadFn> {
    Some(yy_db::read)
}

#[cfg(all(windows, not(feature = "db")))]
fn db() -> Option<yy_win::DbReadFn> {
    None
}

#[cfg(not(windows))]
fn main() {
    eprintln!(
        "yysheet は Windows 専用です。中核（yy-sheet・yy-numfmt）は `cargo test` で検証できます。"
    );
    std::process::exit(1);
}

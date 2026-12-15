//! yysftpcmd の実行ファイル（スクリプト・対話のコマンドで転送する。WinSCP の winscp.com に当たる）。
//!
//! yysftpcmd /script=ファイル | /command "コマンド" … | （なしで対話）

#[cfg(windows)]
fn main() {
    std::process::exit(yy_win::run_sftp_console(std::env::args().skip(1), ssh()));
}

/// SSH の接続の実装（OpenSSH は使わない）。
#[cfg(all(windows, feature = "ssh"))]
fn ssh() -> Option<yy_win::ConnectorFactory> {
    Some(yy_ssh::SshConnector::factory())
}

#[cfg(all(windows, not(feature = "ssh")))]
fn ssh() -> Option<yy_win::ConnectorFactory> {
    None
}

#[cfg(not(windows))]
fn main() {
    eprintln!(
        "yysftpcmd は Windows 専用です。コマンドの中核（yy-remote の script）は `cargo test` で検証できます。"
    );
    std::process::exit(1);
}

//! yysftpcmd の実行ファイルを動かす（接続しないコマンドと終了コード）。

#![cfg(windows)]

use std::process::Command;

fn run(args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_yysftpcmd"))
        .args(args)
        .output()
        .expect("yysftpcmd を起動できません");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

#[test]
fn runs_commands_and_returns_exit_codes() {
    let dir = std::env::temp_dir().join(format!("yysftpcmd-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let d = dir.display().to_string();
    let (code, text) = run(&[
        "/command",
        "echo こんにちは",
        &format!("lcd \"{d}\""),
        "lpwd",
        "exit",
    ]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("こんにちは"), "{text}");

    // 失敗したら止めて 1
    let (code, text) = run(&["/command", "frobnicate", "echo after"]);
    assert_eq!(code, 1, "{text}");
    assert!(!text.contains("after"), "{text}");

    // 接続していないのに転送しようとした
    let (code, text) = run(&[
        "/command",
        "option batch continue",
        "get x",
        "echo after",
        "exit",
    ]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("after"), "{text}");

    // スクリプトのファイル（UTF-8、BOM 付きでもよい）
    let script = dir.join("s.txt");
    std::fs::write(&script, "\u{feff}# 注釈\necho from-script\nexit\n").unwrap();
    let (code, text) = run(&[&format!("/script={}", script.display())]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("from-script"), "{text}");

    let (code, text) = run(&["/help"]);
    assert_eq!(code, 0, "{text}");
    let (code, _) = run(&["/nosuch"]);
    assert_eq!(code, 1);
    let _ = std::fs::remove_dir_all(&dir);
}

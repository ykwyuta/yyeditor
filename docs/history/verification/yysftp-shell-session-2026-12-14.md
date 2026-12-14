# シェル1本方式（shell_session）の検証記録

> 検討・作業記録です。現在の設定は[同梱ヘルプ](../../../crates/yy-win/help/help.md#sftp-gateway)を参照してください。

## 背景

WinSCPのSCPでは転送できるSSHゲートウェイで、yysftp（SCP・`exec_via_shell`を含む）では転送できない事例があった。
WinSCPのソース（`source/core/SecureShell.cpp`の`StoreToConfig`、`source/core/ScpFileSystem.cpp`）を確認した結果、
次の違いが原因と推定した（実機では未確認）。

| | WinSCP（SCP） | yysftp（従来） |
|---|---|---|
| チャネル | PTYなしshellを接続全体で1本（`CONF_remote_cmd=""`・`CONF_nopty`） | コマンドごとにexec（`exec_via_shell`でもコマンドごとにshell） |
| コマンドの区切り | `echo "WinSCP: this is end-of-file:$?"` | チャネルのEOF・exit-status・close |
| `scp -t`の終わり | `E`行（`CopyToRemoteFinalize`） | 標準入力のEOF |
| 一覧・転送のチャネル | 同じshell | 一覧・転送・照合で別々 |

exec拒否、チャネル数の制限、EOF・exit-statusを中継しないゲートウェイでは、従来方式だけが失敗する。

## 対応

`ssh.shell_session = true`で、WinSCPと同じくshell 1本の中で一覧・SCPを実行する`SessionTransport`を追加した。
SCPの送信は方式に関わらず`E`行で終えるようにした（通常のexecでもOpenSSHの`scp -t`は`E`で終了する）。

## 確認した範囲（Linux、2026-12-14）

- `cargo test -p yy-remote`（92件）: `shellsession`の単体試験6件、exec・subsystemを拒否しshellを1本だけ許す
  模擬ゲートウェイでのSCP転送（切断・レジュームを含む上り・下り）、既存のSCP・SFTP試験。
- `cargo test -p yy-ssh -p yy-config`: 実SSHソケットの模擬ゲートウェイ（`tests/shell_gateway.rs`。exec・subsystem・PTY拒否、
  sessionチャネル1本、EOF非中継、バナーあり）の先の実`sh`・`scp`で、一覧・名前変更・削除・SCP送受信（150万バイトの全値）。
- 製品実機（SecureCube Access Check等）での接続は未検証。対話メニューが出る環境は時間切れになる。

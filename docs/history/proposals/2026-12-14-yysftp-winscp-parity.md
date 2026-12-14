# yysftp と WinSCP の機能差（2026-12-14）

WinSCP（<https://github.com/winscp/winscp>、`source/core` の `SftpFileSystem`・`ScpFileSystem`・
`SecureShell`・`CopyParam`・`FileMasks`・`Script`、`source/forms`）を読み、yysftp と比べた差と対応の順序。
現行の仕様は同梱ヘルプ（13 章）と `docs/developer` を正とし、この文書は検討の記録とする。

## 1. 対応済み（この時点まで）

| 項目 | WinSCP | yysftp |
|------|--------|--------|
| SFTP 転送・一覧 | SFTP v3〜6 | SFTP v3（OpenSSH sftp-server 前提） |
| SCP 転送 | シェル 1 本、`scp -r -d -t/-f`、`E` で終える | 同じ方式（`shell_session`）と、従来の exec 方式 |
| SCP の一覧 | `ls -la` をシェルで実行 | GNU コマンド（`list_command` で変更可） |
| PTY なし・exec 拒否のゲートウェイ | 既定でシェル 1 本 | `shell_session = true`（PR #38） |
| 踏み台・プロキシ・ホスト鍵・保存パスワード | あり | あり（yyeditor・yyterm と共通） |
| レジューム | SFTP のみ（`.filepart`） | SFTP・SCP とも（`.yypart`、ジャーナル、異常終了後も） |
| 転送の一覧（キュー） | あり（並列可） | あり（並列。`parallel`、既定 2） |
| ドラッグ＆ドロップ | あり | エクスプローラーからのアップロード |
| エディタ・ターミナル連携 | 外部エディタ・PuTTY | yyeditor・yyterm、ワークスペース連携（PR #39） |

## 2. 差（優先度順）

### A. リモートのファイル操作（コアは追加済み、画面は未）

- プロパティ: 権限（chmod、8 進・rwx、再帰、フォルダのみ・ファイルのみ）、所有者・グループ
  （`users-groups-by-id@openssh.com` で名前表示）、更新日時の設定。
- シンボリックリンク・ハードリンクの作成（`SSH_FXP_SYMLINK` は OpenSSH の引数の順、
  `hardlink@openssh.com`）、リンク先の表示（`SSH_FXP_READLINK`）。
- 接続先内の複製（`copy-data`、なければシェルの `cp -p`）と移動（`posix-rename@openssh.com`）。
- ファイルのハッシュ（`check-file-name`、なければシェルの `sha256sum` 等）。
- 容量（`statvfs@openssh.com`）・サーバーの上限（`limits@openssh.com`）の表示。
- 一覧の長い形式（`longname`）からの所有者・グループの表示。

### B. 転送の条件（コアは追加済み、転送への組み込みは未）

- ファイルマスク（`含める|除く`、フォルダ・パス、大きさ・更新日時）を転送・同期・検索に使う。
- 転送の設定: 更新日時の保持、権限の設定・保持、新しいものだけ送る、上書きの確認の既定、
  テキスト/バイナリ（改行の変換）、ファイル名の変換、速度の上限。

### C. 同期

- 「同期」（手元→リモート、リモート→手元、両方向。比較は更新日時・大きさ、削除の有無、プレビュー）。
- 「最新に保つ」（手元のフォルダの変更を監視して送る）。
- フォルダの比較（一覧で差を色分け）。

### D. スクリプト・コンソール

- `winscp.com` 相当のコマンドライン（`open`・`cd`・`ls`・`get`・`put`・`rm`・`mv`・`mkdir`・`chmod`・
  `synchronize`・`keepuptodate`・`call`・`exit`、`/script`・`/command`・`/log`、終了コード）。
- 任意コマンドの実行（シェル）と結果の表示。

### E. 画面

- 2 ペイン（コマンダー）表示、手元のフォルダの一覧、ペイン間の転送。
- 検索（名前・マスク・大きさ・日時。`find` をシェルで、なければ SFTP で辿る）。
- ブックマーク（接続先ごとのフォルダ）。
- 列の追加（権限・所有者・リンク先）、表示の保存。
- 並列転送、転送の優先順位。

### F. その他のプロトコル（対象外とするか後で判断）

- FTP・FTPS・WebDAV・S3。YY シリーズは SSH を前提にしているため、現時点では対象外とする。

## 3. 対応の順序

1. A（コア → yysftp の右クリック・メニュー・プロパティ画面）
2. B（転送の設定とマスク）
3. C（同期 → 最新に保つ）
4. D（コンソール・スクリプト）
5. E（2 ペイン・検索・ブックマーク・並列転送）

各段で、実際の sftp-server・scp・シェルを使う Linux の試験（`yy-remote`）と、Windows の画面試験を加える。

# yymail

Windows のメールクライアントです。左でフォルダーを選び、中央でメールを探し、右で本文と添付ファイルを確認します。アカウントを登録する前にデモメールで操作を試せます。

## アカウントを追加する

| 接続先 | 設定 |
| --- | --- |
| Gmail・Google Workspace | Google Cloud で Gmail API を有効にし、OAuth 同意画面と「デスクトップ アプリ」のクライアントを登録します。yymail にクライアント ID と、発行されたデスクトップ用シークレットを入力します。テスト公開中はログインするユーザーをテストユーザーに追加してください。 [Google の設定手順](https://developers.google.com/identity/protocols/oauth2/native-app) |
| Exchange Online・Outlook.com | Microsoft Entra でアプリを登録し、「モバイルとデスクトップ アプリケーション」のリダイレクト URI に `http://localhost` を指定します。Microsoft Graph の委任権限 `Mail.ReadWrite`、`Mail.Send`、`User.Read` を設定します。クライアント ID とテナントを yymail に入力します。個人と組織の両方を許可する登録ではテナントに `common` を使えます。組織でアプリの同意が制限されている場合は管理者による許可が必要です。 [Microsoft の認証手順](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow) |
| IMAP／SMTP | メールアドレス、提供元が指定するホストとポート、ログイン名、パスワードを入力します。ログイン名の既定値はメールアドレスです。IMAP は TLS 接続、SMTP は STARTTLS または接続時からの TLS を選べます。Yahoo や iCloud などでアプリ用パスワードが必要な場合は、提供元で発行したものを使います。 |

Google と Microsoft のログインは既定のブラウザーで行います。yymail に Google や Microsoft のアカウントパスワードを入力する操作はありません。設定は `%LOCALAPPDATA%\yyeditor\yymail` に置き、パスワード、シークレット、更新トークンは Windows DPAPI で保護します。

IMAP／SMTP では、たとえば Yahoo Mail に `imap.mail.yahoo.com:993` と `smtp.mail.yahoo.com:465`（接続時から TLS）、iCloud Mail に `imap.mail.me.com:993` と `smtp.mail.me.com:587`（STARTTLS）を指定します。いずれも提供元のアプリ用パスワードを使用します。 [Yahoo Mail の設定](https://help.yahoo.com/kb/imap-settings-sln4075.html) / [iCloud Mail の設定](https://support.apple.com/102525)

## メールを読む・送る

- 「新規メール」または「返信」から宛先、CC、件名、本文を入力して送信します。添付は 16 個、合計 2 MiB までです。
- 「検索」は選択中のフォルダーを検索します。「さらに表示」で残りを読み込みます。
- 本文の表示はテキストです。HTML だけのメールもテキストに変換し、リモート画像を読み込みません。受信メールは 1 通 32 MiB までです。添付は「添付を保存」で保存先を選びます。
- 「ゴミ箱へ」は Gmail のゴミ箱または Exchange の削除済みアイテムへサーバー上で移動します。移動後は Web 版や別のメールアプリにも反映されます。IMAP ではサーバーが `MOVE` とゴミ箱フォルダーを提供している場合に利用できます。復元は接続先のゴミ箱で行えます。 [Gmail のゴミ箱](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/trash) / [Exchange のフォルダー移動](https://learn.microsoft.com/en-us/graph/api/message-move?view=graph-rest-1.0)

## 自動振り分けと削除

1. 対象のアカウントを選び、「振り分け」を開きます。
2. 差出人または件名に含めたい文字を入力します。両方を入力すると両方に一致する必要があります。大文字と小文字は区別しません。
3. 指定フォルダーまたは「サーバーのゴミ箱へ移動」を選び、「ルールを追加」を押します。Gmail の振り分け先はユーザーラベルです。移動時はラベルを付けて受信トレイから外します。

ルールはアカウント単位で保存し、上から最初に一致したルールを実行します。yymail が起動している間、選択中アカウントの受信トレイを更新したときと、メール一覧画面で約 3 分ごとに新しい側から最大 25 件を処理します。すでに受信トレイにあるメールも対象です。アプリを閉じている間に常時実行したい場合は、接続先の Web 画面でサーバーのルールを設定します。

## 受信後にスクリプトを起動する

対象アカウントを選び、「受信スクリプト」を押します。メモ帳に開いた設定を保存して、受信トレイを更新してください。最初の更新は開始位置の記録に使います。その後に届いたメールを、受信トレイの更新時と約 3 分ごとの定期確認時に処理します。定期確認は yymail が起動し、対象アカウントのメール一覧を表示している間に動きます。

```json
{
  "hooks": [
    {
      "id": "notification",
      "enabled": true,
      "executable": "C:/Python313/python.exe",
      "script": "C:/mail-scripts/on_mail.py",
      "arguments": [],
      "from_contains": "alerts@example.test",
      "subject_contains": "通知"
    }
  ]
}
```

実行ファイルとスクリプトは、どちらもローカルの絶対パスで指定します。差出人と件名は部分一致で、大文字と小文字を区別しません。条件を両方入力すると両方への一致が必要です。条件に一致したスクリプトをすべて登録します。差出人の表示情報は送信元認証として扱わず、スクリプトでもメールの内容は入力データとして扱ってください。

スクリプトには、UTF-8 の JSON を標準入力から 1 件ずつ渡します。メールはコマンド引数に入りません。JSON には `event_id`、`account`、`mail` があり、`mail` には差出人、宛先、件名、日時、本文、添付の名前とサイズが入ります。本文は最大 512 KiB で、切り詰めた場合は `body_truncated` が `true` になります。添付ファイルのバイト列は渡しません。

```python
import json
import sys
from pathlib import Path

event = json.load(sys.stdin.buffer)
with Path(__file__).with_name("received.jsonl").open("a", encoding="utf-8") as log:
    summary = {"event_id": event["event_id"], "subject": event["mail"]["subject"]}
    log.write(json.dumps(summary, ensure_ascii=False) + "\n")
```

待機ジョブは Windows DPAPI で保護して保存します。同じ Windows ユーザーの yymail では、複数起動しても実行可能なジョブを登録順に 1 件ずつ起動します。スクリプトが終了コード 0 を返すと完了で、失敗や 30 秒の時間切れでは間隔を空けて再試行します。再試行の待ち時間には後続のジョブを進め、yymail を開き直した後もキューを引き継ぎます。設定で同じ ID を無効にすると、そのスクリプトの待機ジョブを取り消します。

振り分けやゴミ箱移動の前にメールをキューへ登録します。受信チェック 1 回の差分走査は 20 ページ、待機ジョブは 128 件までです。上限や登録失敗時は処理状況を画面下部に表示します。実行直後に強制終了した場合は同じイベントが再実行されることがあるため、外部への書き込みなどの副作用には `event_id` を重複防止キーとして使ってください。

## MCP

アカウントを yymail の画面で登録したあと、MCP クライアントに実行ファイルを stdio で登録します。Windows の同じユーザーで起動してください。

```toml
[mcp_servers.yymail]
command = 'C:\path\to\yymail.exe'
args = ['--mcp']
```

| ツール | 操作 |
| --- | --- |
| `list_accounts` | 登録済みアカウントの ID とアドレスを取得 |
| `list_folders` | アカウントのフォルダーを取得 |
| `list_messages` | フォルダー内の一覧・検索。応答の `next` で次のページへ進む |
| `read_message` | 本文のテキスト、添付名とサイズを取得。最大 128 KiB の本文を返す |
| `set_message_read` | `--mcp-write` を追加した場合に利用。サーバー側の既読状態を更新 |
| `trash_message` | `--mcp-write` を追加した場合に利用。対象を確認して `confirm: true` を渡すとサーバーのゴミ箱へ移動 |

メールを指定するツールには `list_messages` が返した `key` を渡します。MCP クライアントにはメール本文を開示できるため、信頼できるクライアントに登録してください。

## 開発ビルド

```powershell
cargo build -p yymail --locked
target/debug/yymail.exe --demo
cargo test -p yymail --locked
```

Python の受信スクリプトを使う再現試験は、Windows で Python のパスを設定して実行します。

```powershell
$env:YYMAIL_TEST_PYTHON = (Get-Command python).Source
cargo test -p yymail --locked python_receives_only_matching_mail_serially_and_retries_after_failure -- --include-ignored
```

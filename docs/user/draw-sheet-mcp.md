# yydraw・yysheet を MCP で操作する

MCP クライアントから Windows 版の実行ファイルを `--mcp` 付きで起動すると、そのウィンドウを AI から操作できます。AI が選択した図形やセル範囲は画面で選択されます。一括編集は通常の編集履歴に入り、`Ctrl+Z` でまとめて元に戻せます。

## クライアントへの登録

接続方式は stdio です。Codex の `config.toml` には、たとえば次のように登録できます。配布版を使う場合は、配置した実行ファイルの絶対パスを指定します。 [Codex の MCP 設定](https://learn.chatgpt.com/docs/extend/mcp?surface=cli#configure-with-configtoml)

```toml
[mcp_servers.yydraw]
command = 'D:\workspace\yyeditor\target\debug\yydraw.exe'
args = ['--mcp']

[mcp_servers.yysheet]
command = 'D:\workspace\yyeditor\target\debug\yysheet.exe'
args = ['--mcp']
```

起動時に文書を開くには、`args` の `--mcp` に続けてファイルの絶対パスを指定します。AI が操作するのは、この起動で表示されたウィンドウです。「MCP → AI操作を一時停止」でツールの実行を一時停止できます。接続が終了したときに未保存の変更がある場合は、画面で保存できます。

## yydraw で図を作る

| ツール | 操作 |
| --- | --- |
| `get_state` | 開いているタブ、ページ、選択中の ID、更新世代を調べる |
| `draw_read` | ページ上の図形の位置・大きさや、接続線の両端・ラベルを読む |
| `draw_find_icons` | 組み込みアイコンを名前や分類で検索する |
| `draw_apply` | 図形を置く・編集する、接続線を引く、要素を削除する。複数の編集を一度に反映する |
| `draw_focus` | プロパティを確認したいページ・図形へ移動する |

次は `draw_apply` の引数です。作成した図形にその呼び出し内の `key` を付けると、ID の問い合わせを挟まずに接続線を作れます。組み込みアイコンを置くには、`shape` の代わりに `draw_find_icons` が返した `icon_index` を指定します。

```json
{
  "new_page": "処理フロー",
  "operations": [
    {"op": "add_node", "key": "input", "shape": "Rounded", "x": 48, "y": 96, "label": "受付"},
    {"op": "add_node", "key": "ledger", "shape": "Cylinder", "x": 264, "y": 96, "label": "台帳"},
    {"op": "add_connector", "from": "input", "to": "ledger", "label": "登録"}
  ]
}
```

## yysheet で表を作る

| ツール | 操作 |
| --- | --- |
| `get_state` | シート名、使用範囲、選択セル、更新世代を調べる |
| `sheet_read` | A1 形式の範囲から値・数式・エラーを読む |
| `sheet_write` | セルの値・数式・表示形式・色などを一括で変更する |
| `sheet_focus` | 対象シートに切り替え、指定したセル範囲を選択する |
| `sheet_add` | 空のシートを追加して表示する |

次は `sheet_write` の引数です。文字列を指定すれば、機器 ID の先頭のゼロを保てます。`null` はセルの消去、`{"formula":"=…"}` は数式です。A1 アドレスには、絞り込みや並べ替えをする前の行番号を使います。

```json
{
  "blocks": [
    {"start": "A1", "rows": [["機器ID", "台数"], ["001", 2], ["002", 3], ["合計", {"formula": "=SUM(B2:B3)"}]]}
  ],
  "styles": [{"range": "A1:B1", "bold": true, "fill": 14412026}]
}
```

## 文書の操作と保存

両アプリで `open_document`、`save_document`、`undo`、`redo` を使えます。新しい保存先を指定するときは、yydraw なら `.yyd`、yysheet なら `.yys` を指定します。現在の保存先と異なる既存ファイルを上書きする場合は `overwrite` を明示します。

読み取り結果に含まれる `revision` を編集ツールの `if_revision` に渡すと、読み取り後に文書や対象タブが変わった場合は編集を始める前に通知します。エラーになった一括編集では、それより前の項目も取り消されます。

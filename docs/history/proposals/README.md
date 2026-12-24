# 提案書・要求・ロードマップの履歴

ここには検討時点の要求・判断・作業進捗を保存します。下表の実装済み/実装中は当時の記録です。
現在の機能と内部仕様は[文書案内](../../README.md)を参照してください。

- [YYシリーズ連携の追加候補（2026-10-24）](2026-10-24-series-integration.md)
- [SSH接続先GUI・SecureCube／WinSCP設定の対応表（2026-10-25）](2026-10-25-ssh-site-settings.md)
- [yyfilemanager の拡張: エクスプローラーの代替・フラットビュー・一括リネーム・圧縮ファイル（2026-10-27）](2026-10-27-filemanager-explorer.md)
- [yysftp と WinSCP の機能差と対応の順序（2026-12-14）](2026-12-14-yysftp-winscp-parity.md)
- [yyDraw 作図オブジェクト拡張案（2026-12-23）](2026-12-23-yydraw-object-packs.md)

## 1. 目的と要求

| # | 要求 | 対応する章 |
|---|------|-----------|
| R1 | Windows で動作する軽量なテキストエディタ | [01-architecture](01-architecture.md), [07-ui-rendering](07-ui-rendering.md) |
| R2 | 数 GB 級のファイルを開いて編集できる巨大ファイル対応（EmEditor 相当） | [02-buffer-large-file](02-buffer-large-file.md) |
| R3 | 任意の区切り文字のファイルで列を揃えて表示・編集できる区切り文字編集モード | [04-delimited-csv](04-delimited-csv.md) |
| R4 | R3 のうち、RFC 4180 に準拠した複雑な CSV（引用符・フィールド内改行・`""` エスケープ）への対応 | [04-delimited-csv](04-delimited-csv.md) |
| R5 | UTF-8 だけでなく、EBCDIC を含む日本で使われる幅広い文字コードへの対応 | [03-encoding](03-encoding.md) |
| R6 | 正規表現による検索と置換 | [05-search-replace](05-search-replace.md) |
| R7 | Undo / Redo | [06-undo-backup-save](06-undo-backup-save.md) |
| ~~R8~~ | ~~自動バックアップ（クラッシュ時の復元）~~ **（2026-09-29 要件から取り下げ）** | [06-undo-backup-save](06-undo-backup-save.md) |
| R9 | 保存時の拡張子変更と文字コード変換 | [06-undo-backup-save](06-undo-backup-save.md) |
| R10 | 矩形選択、マルチカーソルによる複数行同時編集 | [09-multi-cursor-rectangle](09-multi-cursor-rectangle.md) |
| R11 | ファイル種類別のシンタックスハイライト | [10-syntax-highlight](10-syntax-highlight.md) |
| R12 | SSH 接続先のファイルのリモート編集（接続先にエージェントを置く方式。端末側は OpenSSH に依存しない） | [11-remote-ssh](11-remote-ssh.md) |
| R13 | 同じクレートを使った別のアプリとしてのターミナル（ワークスペース、同じ同梱フォント、OpenSSH に依存しない SSH） | [12-terminal](12-terminal.md) |
| R14 | 同じクレートを使った別のアプリとしての SFTP・SCP のファイル転送（巨大ファイル、切断後のレジューム、詳しい記録、エクスプローラー風の UI） | [13-transfer](13-transfer.md) |
| R15 | ターミナルの 3270 エミュレーター（TN3270・TN3270E、日本語 DBCS、キーパッド、IND$FILE、プリンター 3287、マクロ、SSH 経由・TLS）**（実装済み）** | [14-tn3270](14-tn3270.md) |
| R16 | 同じクレートを使った別のアプリとしてのスプレッドシート（50 億セル〔1000 列 × 500 万行・100 列 × 5000 万行〕を数秒で並べ替え・絞り込み・集計、メモリ 8 GB まで、独自形式と RFC 4180 の CSV、Excel 互換の一部の関数と表示形式、色・罫線）**（実装中）** | [15-spreadsheet](15-spreadsheet.md) |
| R17 | 独立した Windows 常駐アプリ yyclip でクリップボード履歴を記録・復元する | [16-clipboard-history](16-clipboard-history.md) |
| R18 | 独立した構成図アプリ yydraw（方眼紙・基本図形・クラウドアイコン・線の交差アーチ、共通フォント、独自バイナリ保存、SVG・PNG 出力）**（提案）** | [21-draw](21-draw.md) |
| R19 | 独立したDB管理アプリ yydbmanager（7種類のDB、SQL編集・実行、結果格子、ER図、実行計画の可視化、全形式の入出力、SQLite・DuckDB同梱、専用CI）**（提案）** | [22-dbmanager](22-dbmanager.md) |
| R20 | 独立した高機能diff／mergeアプリ yymerge（2／3方向比較・マージ、フォルダー統合、CLI、Git連携、多形式比較、共通UI・ヘルプ・アイコン、専用CI）**（初期実装中。[実装範囲](../../../apps/yymerge/README.md)）** | [23-merge](23-merge.md) |

> 依頼文の「encdic」は、IBM メインフレーム系の **EBCDIC**（日本では EBCDIK / IBM CCSID 930・939・1390・1399、富士通 JEF、日立 KEIS などの EBCDIC 系漢字コード）を指すものと解釈しています。

## 2. 提案の要点（サマリ）

1. **コアとUIを完全に分離した Cargo ワークスペース構成。**
   バッファ・文字コード・検索・CSV などのコアは OS 非依存のライブラリクレートとし、Linux CI でもテスト可能にします。Windows 固有部分は `yy-win` クレートに閉じ込めます。

2. **GUI は Win32 API ＋ Direct2D / DirectWrite によるネイティブ実装**（`windows` クレート使用）。
   汎用 GUI フレームワークは「数 GB のテキストを仮想スクロールで描く独自コントロール」と「日本語 IME のインライン変換」に対する制御が弱いため採用しません。バイナリは数 MB、起動は 100ms 未満を目標とします。

3. **巨大ファイルは「メモリマップ ＋ 永続（イミュータブル）ピースツリー」で扱う。**
   元ファイルはコピーせず `mmap` で参照し、編集差分だけを追記バッファに持ちます。ツリーの各ノードにバイト数と改行数を集約するため、行番号→オフセット変換は O(log n) で、全行分のインデックスを持つ必要がありません（10 GB のファイルでも管理メモリは数 MB）。
   ノードを `Arc` で共有する永続構造のため、**スナップショットが O(1)** で取れ、Undo・バックグラウンド保存・検索・自動バックアップがすべて同じ仕組みで実現できます。

4. **内部表現は常に UTF-8。** UTF-8 / ASCII のファイルは mmap をそのまま参照（ゼロコピー）、それ以外の文字コードはバックグラウンドで UTF-8 の一時ファイルへストリーミング変換し、それを mmap します。変換中も変換済みの先頭部分から表示・閲覧可能です。変換できないバイトはロスレスに保持し、保存時に元のバイトへ戻します。

5. **文字コードは自前の `yy-encoding` クレートに集約。** `encoding_rs` を土台に、JIS X 0213（Shift_JIS-2004 / EUC-JIS-2004）、CP932 と JIS の差異（波ダッシュ問題など）、ISO-2022-JP 系各種、EBCDIC 系（CCSID 290/930/939/1390/1399 ほか）をテーブル駆動で実装し、ベンダー固有コード（JEF/KEIS 等）は外部マッピングファイルで追加できる設計にします。

6. **CSV は「レコードインデックス＋引用符状態チェックポイント」で巨大ファイルでも正しく扱う。**
   フィールド内改行によって「行 ≠ レコード」になる問題を、ファイル走査時に CSV 状態機械の状態をチェックポイントとして記録することで解決します。編集で引用符の対応が崩れた場合も、状態が既存チェックポイントと一致（収束）した地点で再走査を打ち切る差分再計算を行います。

7. **正規表現は `regex` クレート（線形時間保証）を標準、後方参照・先読みが必要な場合のみ `fancy-regex` にフォールバック。** 巨大ファイルの全置換は数百万個のピースを生成せず、新しい一時ファイルへストリーミング出力して 1 つの Undo 単位として差し替えます。

8. **保存は常に「一時ファイルへ書き出し → 原子的差し替え」。** 文字コード変換時は事前に変換不能文字を検査して一覧表示し、中止／代替文字／数値文字参照などを選択できます。拡張子変更で CSV→TSV のような区切り文字変換も行えます。

9. **矩形選択とマルチカーソルは同じ「一括編集」経路で処理する。**
   矩形は表示桁（全角=2、タブ展開後）で定義して行ごとの範囲を遅延展開するため、100 万行の矩形でも選択・スクロールは表示範囲分のコストのみです。全カーソル分の編集は 1 つのスナップショット（= 1 回の Undo）として適用し、巨大な矩形の編集は全置換と同じストリーミング方式に切り替えます。CSV モードではセル範囲の矩形選択になります。

10. **シンタックスハイライトは独自の軽量エンジン（宣言的な TOML 定義＋状態機械）で行う。**
   拡張子・ファイル名・先頭行などでファイル種類を判定します。行をまたぐ状態（ブロックコメント等）は CSV と同じ「状態チェックポイント＋収束判定」で管理するため、数 GB のファイルでも表示範囲だけを処理して即座に色付けでき、入力時の再処理も数行で済みます。COBOL・JCL のような固定桁形式にも対応します。

11. **リモート編集は「組み込み SSH ＋ 接続先エージェント」で行う。**
   VS Code の Remote - SSH と同様に接続先へ小さなエージェント（`yy-agent`）を送り込みますが、SSH は `ssh.exe` を使わず exe に組み込んだ Pure Rust 実装（`russh`）で話すため、端末側は OpenSSH に依存しません。編集（ピースツリー）は手元に持って入力の応答を回線遅延から切り離し、バイトの実体は接続先に置いたまま表示範囲だけを取り寄せます。ソースが追記専用であることを利用してスナップショットを接続先に再構成し、保存・検索・Grep・文字コード変換を接続先で実行するため、10 GB のファイルの 1 行修正も数 KB の転送で保存できます。

## 3. 文書構成

| ファイル | 内容 |
|---------|------|
| [01-architecture.md](01-architecture.md) | 全体アーキテクチャ、技術選定、プロジェクト（ワークスペース）構成、スレッドモデル |
| [02-buffer-large-file.md](02-buffer-large-file.md) | テキストバッファ（永続ピースツリー）、巨大ファイル制御、行インデックス |
| [03-encoding.md](03-encoding.md) | 文字コード対応範囲、自動判別、コーデック設計、EBCDIC |
| [04-delimited-csv.md](04-delimited-csv.md) | 区切り文字編集モード、RFC 4180 CSV、列揃え表示 |
| [05-search-replace.md](05-search-replace.md) | 正規表現検索・置換エンジン |
| [06-undo-backup-save.md](06-undo-backup-save.md) | Undo/Redo、自動バックアップと復元（取り下げ）、保存パイプライン（拡張子・文字コード変換） |
| [07-ui-rendering.md](07-ui-rendering.md) | Win32 UI、DirectWrite 描画、IME、長大行対策 |
| [08-roadmap-testing.md](08-roadmap-testing.md) | 開発ロードマップ、テスト・性能目標、リスクと対策 |
| [09-multi-cursor-rectangle.md](09-multi-cursor-rectangle.md) | 矩形選択、マルチカーソル・複数行同時編集、CSV のセル範囲選択 |
| [10-syntax-highlight.md](10-syntax-highlight.md) | ファイル種類の判定、ハイライト定義の形式、巨大ファイル対応のハイライトエンジン、カラーテーマ |
| [11-remote-ssh.md](11-remote-ssh.md) | SSH 経由のリモート編集：組み込み SSH、エージェントの配置、疎キャッシュ、接続先でのジョブ実行、保存・再接続、プロトコル |
| [15-spreadsheet.md](15-spreadsheet.md) | スプレッドシート（yysheet）：列指向の保管、独自形式、CSV の並列の取り込み、数式と関数、表示形式、絞り込み・並べ替え、性能の見積もり |
| [16-clipboard-history.md](16-clipboard-history.md) | yyclip のクリップボード監視、1 MiB 制限、履歴と定型文のタブ |
| [17-git.md](17-git.md) | ソース管理（Git）：リポジトリの検出と選択、git コマンドの呼び方、ソース管理のビュー |
| [18-filemanager.md](18-filemanager.md) | ファイル管理（yyfilemanager）：共有フォルダへのレジュームつき同期、ファイルの検索、似た名前の版の判定、重複の検出、確かめてからの一括削除 |
| [19-browser.md](19-browser.md) | タブブラウザ（yybrowser）：OS と別のプロキシ（直接・指定・PAC・SOCKS）、プロファイルごとのデータ、最低限のタブブラウザの機能 |
| [20-adblock.md](20-adblock.md) | yybrowser の広告ブロック：有名なフィルタリスト（EasyList など）の自動更新、要求の遮断、広告の枠の非表示、プロファイル・サイトごとの入切 |
| [21-draw.md](21-draw.md) | 構成図（yydraw）：方眼紙、基本図形・クラウドアイコン、接続線の交差アーチ、共通フォント、独自バイナリ保存、SVG・PNG 出力 |
| [22-dbmanager.md](22-dbmanager.md) | DB管理（yydbmanager）：7種類のDB、共通フォントと既存編集・格子・図資産の再利用、SSMS風の実行計画、CSV・TSV・任意区切り・Parquet・COBOL固定長の入出力、同梱エンジン、独立CI |
| [23-merge.md](23-merge.md) | 差分比較・マージ（yymerge）：2／3方向とフォルダーの比較・統合、多形式対応、CLIとGit連携、共通UI・ヘルプ・アイコン、独立CI、性能・正確性の評価 |
| [YYSort](https://github.com/ykwyuta/YYSort/blob/master/docs/history/proposals/initial-design.md) | CLI専用yysort：DFSORT互換処理の対応目標、固定長・CSV、巨大ファイル外部ソート、CPU・メモリ上限、独立CI |
| [DuckDB-FileIndex](https://github.com/ykwyuta/DuckDB-FileIndex/blob/master/docs/design.md) | DuckDB独立拡張fileindex：CSV・固定長ファイルの永続索引、SQL条件からのレコード位置検索、単独実行、専用CI |

## 4. 性能・品質目標（抜粋）

| 項目 | 目標値 |
|------|-------|
| 起動（空ウィンドウ表示まで） | 100 ms 未満 |
| 10 GB の UTF-8 ファイルを開き最初の画面を表示 | 0.5 秒未満（ファイルサイズに依存しない） |
| 10 GB の全行数確定（NVMe SSD） | 5 秒程度（ディスク読み出し速度律速、バックグラウンド） |
| 10 GB ファイル閲覧時の常駐メモリ | 100 MB 未満（OS のページキャッシュを除く） |
| 1 文字入力から再描画まで | 16 ms 未満（ファイルサイズに依存しない） |
| 実行ファイルサイズ | 10 MB 未満（外部ランタイム不要の単一 exe） |

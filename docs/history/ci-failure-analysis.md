# CI失敗の分析と再発防止

> 検討・作業記録です。現在の操作・内部仕様は[文書案内](../README.md)を参照してください。

調査日: 2026-10-23。2026-10-19〜23の通常CI・yymerge・yydbmanagerから、失敗した13実行のログと関係する修正を確認した。以下は確認した範囲の分類であり、全期間の失敗を網羅するものではない。ルートの[AGENTS.md](../../AGENTS.md)を今後の作業ルールとする。

## 確認した失敗と原因

| 分類 | 根拠となる実行 | 確認した内容と対応 |
| --- | --- | --- |
| Linuxの実行ファイル競合（2回） | [39854093445](https://github.com/ykwyuta/yyeditor/actions/runs/39854093445)、[39870809817](https://github.com/ykwyuta/yyeditor/actions/runs/39870809817) | `git_tools::setup`でコピーしたバイナリを直後に起動し、`ExecutableFileBusy / Text file busy`。書き込みFDが他の並列子プロセスに継承される競合が原因として考えられる。コピーを避け、バイナリと同一ファイルシステムの一時フォルダーにハードリンクを作る方式へ修正。引用符・空白・日本語を含む実行パスの検証は残す。FD継承そのものをトレースしたわけではないため、機序は推定とする。 |
| ダイアログ終了とモデル反映の競合 | [39863141760](https://github.com/ykwyuta/yyeditor/actions/runs/39863141760) | yydbmanagerの空ER作成後、古いステータスを読んで失敗。コード上、親のEnableWindowはモデル反映前に行われる。ダイアログ破棄・期待ステータス・SQL欄と結果欄の非表示まで期限付きで待つよう`4ca4c4a`で修正。[修正後の実行](https://github.com/ykwyuta/yyeditor/actions/runs/39870549669)は成功。 |
| C++依存とランナー更新の非互換（3回） | [39561826514](https://github.com/ykwyuta/yyeditor/actions/runs/39561826514)、[39571971646](https://github.com/ykwyuta/yyeditor/actions/runs/39571971646)、[39588987697](https://github.com/ykwyuta/yyeditor/actions/runs/39588987697) | DuckDB 1.4.1同梱fmtが`stdext::checked_array_iterator`を参照し、VS 2026/MSVC 14.51でコンパイル失敗。現行workflowはVS 2022の`windows-2022`へ固定し、キャッシュキーにも反映済み。対応理由と上流修正へのリンクを維持する。 |
| 新しいClippy lint（2回） | [39341455214](https://github.com/ykwyuta/yyeditor/actions/runs/39341455214)、[39342671301](https://github.com/ykwyuta/yyeditor/actions/runs/39342671301) | Rust 1.99の`manual_checked_ops`が描画の除算を検出し、`-D warnings`で失敗。CIと同じツールチェーンで全ターゲットを検査し、計算を修正する。警告抑止を対策にしない。 |
| 小さいCI画面での描画座標（2回） | [39359636143](https://github.com/ykwyuta/yyeditor/actions/runs/39359636143)、[39361113888](https://github.com/ykwyuta/yyeditor/actions/runs/39361113888) | yydrawのリサイズハンドル試験が`Drag::Resize`へ入らない。修正`9954858`はハンドルを小さいビューポート内へ収めている。ウィンドウサイズ・DPI・ズームに従う座標を使う。前者はWebView2が利用できない失敗も併発しており、その起動失敗の詳細原因まではログだけでは断定しない。 |
| Git設定による改行変換 | [39588987713](https://github.com/ykwyuta/yyeditor/actions/runs/39588987713) | Windowsのパッチ適用結果がCRLF、期待値がLFで不一致。現在の試験は一時Git設定を隔離し改行を固定する。正確なバイト比較を弱めない。 |
| Windowsの短縮パス | [39247604422](https://github.com/ykwyuta/yyeditor/actions/runs/39247604422) | yyclip履歴で`runneradmin`と`RUNNER~1`を表示文字列として比較し不一致。同じファイルの異なるパス表記を正規化する修正`ef321ca`を確認。 |
| 非対話端末と永続セッション | [39246090686](https://github.com/ykwyuta/yyeditor/actions/runs/39246090686) | tmuxで新規作成の衝突を期待して成功扱いになり、screenで作成済みセッションを確認できず失敗。修正`f76c9e3`でCI依存と端末試験条件を見直している。現在はPTYと入力エコーを避けた完了マーカーを使い、実セッションの状態を待つ。 |

## 再発の共通点

「ローカルで一度通る」「親画面が操作可能」「ファイルコピーが返った」という中間状態を、CI上でも処理が完了している根拠にしていたケースがある。また、OS固有の改行・パス、ランナーのC++環境、Rust stableのlint更新が検証条件から抜けていた。

対策は成功条件そのものの改善と環境の明示である。UIは完成した状態、Gitは結果バイト、プロセスは安全に公開済みの実行ファイルを確認する。単なるsleep延長、無条件リトライ、失敗試験のスキップでは原因が残る。

## 今回のローカル検証

- yydbmanager: `windows-shell.ps1`をCIと同じ編集済みER YAMLで実行し、ER新規作成、7 DBの型選択、列の一括編集、Excelコピー、Undo、サイズ変更、ヘルプ、接続設定の保存・再読込まで成功。
- yymerge: WindowsのGit連携2試験が成功。LinuxはRust 1.99.0の既存Dockerイメージ、ソースとCargoレジストリを読み取り専用、ビルド用ボリュームを分離、外部ネットワークなしでヘッドレス全91試験が成功。
- yymergeのWindows・Linux両方でClippyが成功。Linuxの並列Git連携2試験は10回連続実行も成功した。Linux Clippyのコンポーネント取得時だけネットワークを有効にし、依存解決はキャッシュを使用した。
- WindowsのGit Bash試験を通常のサンドボックスで実行した際は`NtCreateDirectoryObject ... Access denied`となったが、制限外の同じ試験は成功した。これはGit連携の期待終了コードを変更する理由にはしない。

最新コミットのGitHub Actions完了結果は、修正の報告時に実行URLとともに確認する。ローカル成功だけから全CI成功とは記載しない。

## 2026-10-23 デモ接続の追加と保存試験の固定件数

[実行39917757769](https://github.com/ykwyuta/yyeditor/actions/runs/39917757769)のWindowsシェル試験で、保存した接続先の再読込時に「件数が1、対象は先頭」と仮定して失敗した。原因は確認済み。初期デモ接続7件の追加後も試験側が固定件数と固定インデックスを使っていた。削除後0件という仮定と、初回保存前に設定ファイルが存在しないという待機条件も同じ理由で無効になった。

保存・再読込・削除の対象を接続名の完全一致で検索し、保存完了はダイアログ終了と接続名のモデル反映で待つ。再読込時には7種類のデモ接続もそれぞれ名前で確認する。初期データを追加する変更では、空の一覧・固定件数・先頭項目への依存を持つUI回帰試験を併せて見直す。

## 2026-10-25 共有SSH型の変更とLinux専用結合試験

[実行40108059549](https://github.com/ykwyuta/yyeditor/actions/runs/40108059549)と[実行40132807221のLinuxジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/40132807221/job/120987941981)で、`apps/yy-agent/tests/ssh.rs:358`の`HostSpec`初期化に`ssh`フィールドがなく、E0063で失敗した。最新SHA `f1318b7b85dec19763c7e467fdcb925eefad7525`のログでも同じ本文を確認した。Armのエージェント結合試験も同じ原因で失敗している。

原因は確認済み。共有型へのSSH詳細設定の追加時に、`#![cfg(unix)]`の利用側試験を更新し忘れていた。Windows全対象Clippyではこのソースが除外される。Linuxでも`-p yy-remote -p yy-ssh -p yy-config`だけでは`yy-agent`の結合試験はコンパイルされず、部分的な成功からルート全体の成功を見込んでいた。

試験用HostSpecに`ssh: Default::default()`を追加する。試験除外や`allow`は追加しない。AGENTS.mdには、共有型の変更時にLinux専用の利用側初期化を確認し、Linuxルート全ワークスペースの全対象Clippyを実施することを明記した。

## 2026-10-26 ODBC廃止時のWindowsリンクとDb2接続識別子

今回はローカル検証で確認した失敗であり、該当するCI失敗実行URLはない。ODBC削除後、DuckDBの `RmStartSession` 等がLNK2019となったため、yy-db-coreのbuild.rsからWindows Restart Managerを明示的にリンクした。Windowsワークスペース全体のClippy・試験・実行ファイルビルドで検証した。

Db2の新ドライバーはCRRTKNが固定で、異なる接続のAPPLICATION_IDとUOW/activityキーが衝突したことをサーバーログで確認した。繰り返し実測取得時にはEXPLAIN_FROM_ACTIVITY内でサーバーがSIGSEGVとなったが、衝突からトラップに至る内部経路の全容は未確定。上流へ一意な接続識別子と並列・再接続の回帰試験を追加した。[修正PR](https://github.com/ykwyuta/rust-db2-driver/pull/1)、[修正SHAのCI成功](https://github.com/ykwyuta/rust-db2-driver/actions/runs/40299413772)。過去のモニターレコードを残した同じ専用Db2を含む5DB回帰が成功した。詳細と検証範囲は[移行の検証記録](verification/yydbmanager-db2-driver-2026-10-26.md)を参照。

## 2026-10-26: Office変換ツール導入による長時間化

[実行40284650502](https://github.com/ykwyuta/yyeditor/actions/runs/40284650502)ではLibreOffice・日本語フォントの導入に約68分を要した。aptログの160 MB取得に1時間7分41秒という記録から、Ubuntuミラーの転送待ちが主因と確認した。利用者の指示によりExcel・PowerPointの画像比較を廃止し、変換コードとCIの導入・専用試験を削除する。Office内容比較・通常画像・PDF比較の試験は維持する。[変更と検証記録](verification/yymerge-no-office-images-2026-10-26.md)を参照。変更後CIの所要時間は未測定。

## 2026-10-29: 画面試験の閉鎖待ちとキャプチャ対象の診断

[実行40792413651のyydbmanager Windowsジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/40792413651/job/123180588392)（SHA `30df3fa0ac4f0cd521907b52616ba884f9738bfd`）で、`windows-shell.ps1` の `Snapshot` がBitmap生成時に `Parameter is not valid` で失敗した。直前の同じyydbmanagerソースに対する[実行40788137025](https://github.com/ykwyuta/yyeditor/actions/runs/40788137025)は成功している。

取得先の矩形・画面名がログにないため、今回無効になったウィンドウと機序は未確定。コード上は `GetWindowRect` の失敗を無視しており、無効な対象では0サイズのBitmapを生成してしまう。また、各ヘルプを `PostMessage(WM_CLOSE)` で閉じた後、固定40msだけで次を開いており、古いヘルプを次の検索で拾う競合がある。これは確認した試験上の問題であり、今回の直接原因という断定はしない。

ヘルプの実際の破棄を期限付きで待ってから次へ進むよう変更する。キャプチャは取得対象名を記録し、矩形取得失敗・0サイズでは対象ハンドル・矩形・同一プロセス内の画面情報を付けて失敗させる。PrintWindowや保存の失敗時もGDIオブジェクトをfinallyで解放する。試験のスキップや失敗の無視、固定待機時間の延長は行わない。

ローカルの独立ワークスペースで書式・全対象Clippy・通常試験61件が成功した。最新ビルドを用いたSQL実行計画・編集済みER・WebView2なしのヘルプの画面回帰も成功した。修正後SHAのCI完了結果も確認する。

## 2026-10-29: Zstd参照CSVのWindows改行変換

[実行40858184952のyydbmanager Windowsジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/40858184952/job/123394390752)（SHA `f076538a6c433870092ac1b7983ec7fa7a79dbe2`）の`Test embedded engines, plans and transfer`で、`yy-parquet-zstd/tests/codec.rs`の参照フレーム読み込み・連結フレーム読み込みの2件が`Zstd decoded size does not match Parquet page size`で失敗した。Parquetの22レベル相互運用と、同じコーデックの圧縮・展開往復は成功していた。

原因は確認済み。固定Zstdフレームの元データはLFの132,667バイトだが、期待値を`include_bytes!`する`corpus.csv`に改行属性がなかった。実際のGitで`core.autocrlf=true`・`core.eol=crlf`の`checkout-index`を使うと、1,401個のLFにCRが加わり134,068バイトになる。手元の`core.autocrlf=input`とLinuxでは元のLFを保つため、従来のローカル試験では検出できなかった。

当該CSVだけを`.gitattributes`の`text eol=lf`で固定し、参照データの説明にバイト一致の要件を明記する。同じGitチェックアウト条件で修正後のCSVが132,667バイト・CRなしとなり、元データとバイト一致することを確認する。参照圧縮ファイルの再生成、サイズ・バイト比較の緩和、失敗試験の除外は行わない。独立yydbmanagerワークスペースの書式・全対象Clippy・通常試験をWindows/Linuxで検証し、修正SHAのCI完了まで確認する。

ローカルではRust 1.99.0で独立ワークスペース全体の書式・全対象ClippyがWindows/Linuxとも成功し、通常試験はWindows 67件・Linux 57件成功した。Windowsの一時ファイル置換はサンドボックスで拒否されたため、実ファイル操作の権限を付けて成功を確認した。外部DB等を必要とする既存のignored試験は実行していない。ログは`target/ci-zstd-db-clippy-windows.log`、`target/ci-zstd-db-tests-windows.log`、`target/ci-zstd-db-linux.log`。

## 2026-11-23: Rust 1.100の新しいClippy検査（cfgで定数になる真偽値・添字だけのループ）

[実行45161077755](https://github.com/ykwyuta/yyeditor/actions/runs/45161077755)（SHA `bc9512d99f241f0dac76b44488b9da1a5135dc74`）で、次の3ジョブがClippyの段階で失敗した。

- [Linux (core crates)](https://github.com/ykwyuta/yyeditor/actions/runs/45161077755/job/137646397809)
- [yymerge Linux CLI](https://github.com/ykwyuta/yyeditor/actions/runs/45161077755/job/137646397420)
- [yymerge Windows](https://github.com/ykwyuta/yyeditor/actions/runs/45161077755/job/137646397974)

同じブランチのpushによる実行は、後続の実行に置き換わってキャンセルされており、失敗ではない。

原因は確認済み。CIの`stable`がRust 1.100へ更新され、変更していない既存コードが新しい検査に該当した。

- `needless_bool`: `crates/yy-browser/src/history.rs`の`same_download_metadata`と、yymergeの`yy-merge-cli/src/git_tool.rs`の`null_role`。どちらも`#[cfg(not(windows))]`の側が`true`・`false`だけを返すため、早期`return`との組み合わせとして検出された。
- `needless_range_loop`: yymergeの`yy-merge-ui/src/encoding_view.rs`と`native.rs`（Windowsだけでコンパイルされる）で、添字にだけ使うループ変数が検出された。

手元はRust 1.97.0で、同じ検査は成功していた。AGENTS.mdにある「ローカルのRustがCIより古い場合は、その結果でCI成功を見込まない」状況にあたる。

`allow`は追加せず、計算をまとめ直した。真偽値は条件式にまとめ、Windowsでの判定は変えていない（拡張子が異なる場合はZone情報を読まない、`nul`の判定）。ループは先頭2つのエディタのスライスを反復する形にした。

検証範囲は次のとおり。

- ローカルのRust 1.100.0で、ルートワークスペースの書式・全対象Clippyが成功した。
- yymergeは、Linuxの`--no-default-features`とWindowsターゲットの全対象Clippyがともに成功した。
- ルートのWindowsターゲットは、CIの型検査と同じUI各パッケージのClippyが成功した。`yy-browser`単体の`--all-targets`は、`ring`のビルドにC コンパイラが必要なため未検証。WindowsのCIジョブで確認する。

## 2026-11-23: ubuntu-latest の更新とSSH試験コンテナのglibc

上記のClippy修正後の[実行45165519140のyymerge Linux CLIジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/45165519140/job/137661331376)（SHA `dbf2177c2636dc8cf570af55afb022fa3af18a85`）で、Clippy・通常試験は成功した。一方、`Real SSH large files and host-key rejection in an isolated container`が失敗した。ホストでビルドした`target/debug/yymerge`を`ubuntu:24.04`のコンテナで起動すると、``version `GLIBC_2.43' not found``となる。

glibcの版が合わないことはログで確認済み。`ubuntu-latest`がglibc 2.43の新しいUbuntuへ更新され、24.04（glibc 2.39）に固定したコンテナで新しいシンボルを解決できない。ランナーの具体的なUbuntuの版は、glibcの版からの推定である。

コンテナのイメージを、ランナーの`/etc/os-release`の`ID:VERSION_ID`から決めるよう変更した。実際に使ったイメージ名はログに出す。SSH試験の内容、必須指定（`YYMERGE_REQUIRE_SFTP`）、ホスト鍵拒否の確認は変えていない。ランナーを古い版に固定することや、試験の省略はしていない。

手元は24.04で同じ不一致を再現できず、Dockerもない。そのため、変更後のCIでの成功を検証の条件とする。

## 2026-12-15: 同梱ヘルプを読む試験とWindowsのCRLF

[実行49469817683のWindowsジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/49469817683/job/152289980200)（SHA `4d8711164546ff14b4854d2e62ec08b42a73093d`）の`test`ステップで、`yy-config`の`connections::tests::gateway_guide_example_loads`が`Option::unwrap`で失敗した。

原因は確認済み。試験は`include_str!`で同梱ヘルプ（`crates/yy-win/help/help.md`）を読み、`` ```toml\n `` で設定例を探す。Windowsのチェックアウトでは改行がCRLFになり、LFを前提にした検索が一致しなかった（[Zstd参照CSVの改行変換](#2026-10-29-zstd参照csvのwindows改行変換)と同じ種類）。Linuxでは再現しない。

ヘルプはWindowsの利用者が開く文書なので`.gitattributes`で改行を固定せず、試験側で読み込んだ文字列のCRLFをLFにそろえてから探すよう修正した。Linuxで同試験・書式・Clippyが成功したことを確認し、Windowsでの成功は修正後のCIで確認する。

## 2026-12-16: Unix専用の試験用接続をOS共通の試験で使用

[masterのWindowsジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/49716389344/job/153153105758)（SHA `f2f69f8`、#43のマージ後）の`test`ステップで、`yy-remote`の試験がコンパイルできなかった（`cannot find local in the crate root`）。

原因は確認済み。#43で追加した`listing::tests::falls_back_to_ls_information_when_stat_is_unavailable`が、`cfg(unix)`のモジュール`crate::local::LocalTransport`を使っていた。Linuxでの試験とWindowsターゲットのClippy（`yy-win`等の指定）では`yy-remote`自身の試験をWindows向けにコンパイルしていなかった。

試験は一覧の出力を返すだけの接続に置き換え、Windowsでも実行するようにした。Linuxでの試験と、`cargo clippy --target x86_64-pc-windows-msvc -p yy-remote --all-targets`の成功を確認した。OS共通の試験を追加したときは、そのクレートもWindowsターゲットで`--all-targets`検査する。

## 2026-12-24: 再帰する構文解析と、新しいRustでのスタック使用量

[実行51511020802のLinuxジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/51511020802/job/159192200353)と[Windowsジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/51511020802/job/159195529489)（SHA `3314cf9`、#51）の`test`ステップで、`yy-formula`の`ext::xml::tests::broken_input_is_an_error`がスタックを使い切って異常終了した。後続の試験は実行されていない。

原因は確認済み。`FILTERXML`のXPathの解析は、演算子の強さごとに関数を1段呼ぶため、かっこ1組で9段になっていた。段数の上限（1024）は、試験用スレッドの2 MBに対して余裕がなかった。ローカルではClippyだけを新しいRustで実行し、試験は1.92で実行していたため見落とした。Windowsの1.99で同じ失敗を再現した（1.92では2 MBで成功し、1 MBで失敗する）。

試験のスタックは広げず、かっこ1組で1段になるよう解析を書き直し、入れ子の上限を128にした。長い連結をかっこで重ねると上限を超えて高い木ができたので、計算と破棄で再帰する木の高さも制限した。Windowsの1.92と1.99で、2 MBと1 MBのどちらでも同試験が成功した。Linuxと1.100.1での成功は修正後のCIで確認する。再帰の上限を決めるときは、CIと同じか近い版のデバッグビルドで、`RUST_MIN_STACK`を小さくした試験も実行する。

この修正後の[実行51522343734](https://github.com/ykwyuta/yyeditor/actions/runs/51522343734/job/159232312350)（SHA `7f7b019`）では、Linux（1.100.1）は成功し、Windowsでも同試験は成功した。一方、Windowsで`tests::excel::functions_match_excel`が`Option::unwrap`で失敗した。原因は確認済みで、Excelの答えを入れた`excel.tsv`がチェックアウトでCRLFになり、空行を`\n\n`で探す処理が一致しなかった（Zstd参照CSVの改行変換と同じ種類）。`.gitattributes`で`crates/yy-formula/src/tests/*.tsv`をLFに固定した。`core.autocrlf=true`でチェックアウトし直し、修正前の失敗と修正後の成功を確認した。

## 2026-12-18: 表記をそろえる検索と、UI試験の期待値

[実行50205803007のWindowsジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/50205803007/job/154841982632)（SHA `b8f5d98`、#45）の`test`ステップで、`yy-win`の`draw::tests::yydraw_native_edit_connect_save_and_export`が失敗した（`assertion failed: a.palette_state.items[0].category.contains("「+」に一致")`）。

原因は確認済み。図形検索は全角・半角をそろえて比べる。「+」で検索すると、図形名「＋ 加算」の全角「＋」が名前として一致する。そのため、別名で一致したときだけ出す「〜に一致」は表示されない。製品の動作は意図どおりで、試験の期待値が誤っていた。Windows UI試験はこの環境で実行できないため、Windowsターゲットのコンパイル検査だけで見落とした。

試験を直した。「+」では図形が先頭に出ることを確かめ、一致した言葉の表示は名前にない別名「足し算」で確かめる。「足し算」で先頭に出て「『足し算』に一致」と表示されることは、同じ点数計算を使ってLinuxで確認した。UI試験の成功は修正後のCIで確認する。検索・並べ替えの規則を変えたときは、UI試験で使う検索語が名前・別名のどちらで一致するかを、点数計算で確かめてから期待値を書く。

## 2026-12-24 yyDrawの日本語描画試験と並行描画

マージ済みの `ef9770765d8c2b437db6edc7e24a220a726abbd9` を対象とするCIで、Linux・Windowsともに `test` ステップが失敗した。

- Linuxでは `label_of_a_straight_line_is_centered` が、ラベルの有無で変わった画素を一つも見つけられず `Option::unwrap` で失敗した。試験コードは日本語を描画する際にランナーのフォントに依存していた。同梱UDEV Gothicを明示して実行し、ラベルが描画されなかった場合の診断を加えた。[Linuxジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/51359173613/job/158674597947)
- Windowsでは `every_shape_and_flip_survives_a_round_trip` が `parsed fragment` でパニックになり、同じレンダラーを使う4試験が続いて `PoisonError` で失敗した。キャッシュの確認と利用の間はロックを外しており、その間に別の描画が確認済みの断片を追い出せる。既存の解析済みツリーを使い終えるまで保持し、キャッシュから消えた場合はそのツリーを再挿入する。コード上の競合は確認済み。失敗時のスレッド順序はログに記録されていない。[Windowsジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/51359173613/job/158680167002)

PRの最初のLinux実行では直線ラベル位置の試験を通過し、その後に `every_style_changes_the_picture` の下線の比較で失敗した。この試験も日本語の描画をランナーのフォントに頼っていた。差分描画と全描画の双方で、同じ同梱フォントを使うようにした。[PRのLinuxジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/51481324706/job/159094351632)

文字位置、書式、draw.io読み込みの回帰試験を実行する。修正後のLinux・Windowsの結果はPRのCIで確認する。

## 2026-12-24 SSHのポート転送試験

Armのエージェント結合試験で、`forwards_ports_and_reports_failures` が時々失敗した。同じ変更を試した別の実行では成功しており、変更内容とは関係しない。

- 転送を止めた0.2秒後にも接続できた（[実行51487449352](https://github.com/ykwyuta/yyeditor/actions/runs/51487449352)、[実行51499909396](https://github.com/ykwyuta/yyeditor/actions/runs/51499909396)）。待ち受けを閉じる処理は、同じプロセスの全接続で共有する1本の通信用スレッドで動く。x86_64のLinuxで測ると、通常は1ミリ秒以内に閉じるが、同時に大量のデータを受信すると5〜25ミリ秒遅れた。Armでは同時に動くファイル転送試験に数秒かかるため、遅れが0.2秒を超えたと推定する。0.2秒を超える遅れは手元で再現していない。固定の待ち時間をやめ、閉じるまで期限（10秒）付きで待つ。
- 待ち受けに使うポートが使用中だった（[実行51181627105](https://github.com/ykwyuta/yyeditor/actions/runs/51181627105)）。空きポートを調べてから待ち受けるまでに、ほかの処理が使える。使用中なら別のポートでやり直す。
- 手元の繰り返しでは、ファイル記述子の不足でも失敗した。待ち受けるポートと「閉じたポート」を別々に調べるため、まれに同じ番号になり、自分自身へ転送し続けることが原因と推定する。閉じたポートには、空きポートとして割り当てられない1番を使う。

修正後、x86_64のLinuxで繰り返し実行し、約890回で失敗はなかった。Armでの結果はCIで確認する。

## 2026-12-27 Rust 1.101 での Clippy 検証

[PR #53 の Linux ジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/52111515941/job/161135395079)は、Rust 1.101.0 の `unnecessary_lazy_evaluations` が `yy-draw` の `nearest_on` で `bool::then` に渡したクロージャーを検出し、Clippy で失敗した。原因はログで確認済み。

長さが正のときにだけ除算する条件分岐に書き換え、長さがゼロまたは NaN の経路では従来どおり `None` を返す。描画ライブラリのテストと、修正コミットのルート全ワークスペース・全ターゲットの CI で検証する。

[次の Linux ジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/52112191056/job/161137587873)では、`yy-sheet` の `xlsx/styles.rs` が `items_after_test_module` で失敗した。テストモジュールの後ろに実装があることをログで確認したため、既存のテーマ色テストをファイル末尾に移す。色の計算と期待値は従来どおりとし、同じテストと全ターゲットの Clippy で検証する。

## 2026-12-30 Ubuntu 26.04 の stat（uutils）と、Git Bash のパスの別名

PR #57 で足した `shell_file_operations_work_with_real_gnu_tools` の確認が、LinuxとWindowsの両方で失敗した（[実行52745136991](https://github.com/ykwyuta/yyeditor/actions/runs/52745136991)）。

- Linux（[ジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/52745136991/job/163247883975)）: まとめて情報を尋ねる `stat_many` の応答を読めなかった。`ubuntu-latest` は Ubuntu 26.04 で、`stat` が uutils の実装になっている。`--printf` を使えるか確かめる `stat --printf= -- /` が、空の書式に対して既定の表示を出力し、応答に混ざったと推定する（uutils の現在の原典には、空の書式もそのまま使うという修正が入っている）。接続先が新しい Ubuntu の場合にも起きるため、空でない書式を使い、確かめる出力は捨てる。
- Windows（[ジョブ](https://github.com/ykwyuta/yyeditor/actions/runs/52745136991/job/163256472502)）: 同じフォルダを、片方は `/tmp/…`、もう片方は `/c/Users/…` と返した（ログで確認済み）。表記でなく、同じフォルダか（inode）を比べる。

手元の試験はWindowsで通した。Ubuntu 26.04での結果は修正後のCIで確認する。

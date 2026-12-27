# リモート通信・データモデルの内部仕様

## SSHとエージェント

[yy-ssh](../../crates/yy-ssh/src/lib.rs)がSSHの接続・転送を担当し、
[yy-remote](../../crates/yy-remote/src/lib.rs)がリモートファイル操作とエージェント連携を扱います。
エージェント不要のSFTP/SCP経路と、配置したyy-agent経由の操作を区別します。
ゲートウェイの利用者設定は[転送例](../../demo/yysftp/README.md)へ分けています。

[yy-proto](../../crates/yy-proto/src/lib.rs)は標準入出力を通るフレームを定義します。
フレームはu32 LEの長さ、u32 LEの要求ID、postcardの本体で、長さはIDと本体の合計です。
応答は同じ要求IDを返し、複数要求を並行させます。起動時のMAGICでシェル出力との同期を取り、
VERSIONが異なるエージェントは配置し直します。上限・チャンク長・FileIdの各定義はソースの定数と型を正とします。
メッセージ形状を変えるときはVERSIONと利用側・エージェントの組を更新します。

## スプレッドシート

[yy-sheet](../../crates/yy-sheet/src/lib.rs)は値、型別の列チャンク、列の編集差分、シートとUndoを分離します。
Contextがメモリ予算・チャンクキャッシュ・作業用Storeを文書間で共有します。
編集のたびにUndo用の写しを残すので、自由なセル・式・式の結果は[gridmap](../../crates/yy-sheet/src/gridmap.rs)で行の
まとまりごとに、書式の層は512個ごとに共有し、変えたまとまりだけを写します。使っている範囲（`extent`）もまとまりごとに覚えます。
再計算は、大きな範囲への依存を式のまとまりの節でつなぎ、計算の済んだ範囲の検索の索引・`SUMIFS`の集計を同じ回の中で
使い回します。範囲に値を置く式（スピル・`CBL.MOVE`）が値を置いたら捨てます。式ごとにシート全体を調べる処理を足さないこと。
共有式と結合は[arealist](../../crates/yy-sheet/src/arealist.rs)の索引で引きます（並びを順に調べないこと）。依存と計算の順は
ハッシュの並びに左右されないようにします（スピルの取り合いなどで、計算のたびに結果が変わるため）。
点の多いグラフは[grid](../../crates/yy-ui-win/src/grid.rs)が描いた絵を取っておき、配置が変わるまで使い回します。
操作ごとの速さは`cargo run --release -p yy-sheet --example opsbench -- 行数`で測ります
（[測定履歴](../history/benchmarks/yysheet.md)）。
CSV取り込み・固定長レイアウト・クエリ・数式・`.yys`保存は各モジュールで扱います。
[xlsx](../../crates/yy-sheet/src/xlsx/mod.rs)はZIPとXMLの読み取りも自前で持ち、シートのXMLを逐次に読み書きします
（外部クレートはflate2とcrc32fastだけ。パスワードの復号に使うAES・SHAも、依存を増やさないよう自前）。
`.xlsb`・`.xls`は[biff](../../crates/yy-sheet/src/biff/mod.rs)が、部品ごとに`.xlsx`のXMLへ直しながら同じ読み手に渡します（シートは逐次。
読み手を2つ持たないため）。直せないものは`lose`で集めます。同じブックの3つの形式の読み取りは、`YY_SAME`に並べた組で突き合わせます。
大きな表は列チャンクへ、少ないセルは自由なセルへ入れます。
展開後の大きさ・圧縮率・エントリー数・XMLの深さ・行列の範囲に上限を設け、外部参照は取得しません。
引き継げないものは種類ごとに集め、開いたとき・上書きするときに画面が知らせます。
値・書式のほかのシートの設定（グループ化・入力規則・メモ・リンク・オートフィルター・保護・印刷・スパークライン）は
[extra](../../crates/yy-sheet/src/extra.rs)の`Extra`にまとめ、`.yys`には`.xlsx`と同じ書き手のXMLで入れます。中身を解釈しない部品
（拡張など）は、関連する部品ごと`Frag`で持ち、`Elem`で必要な属性だけを直して書き戻します。
地図のグラフの国の形は[world.bin](../../crates/yy-sheet/src/chart/world.bin)で、Natural Earth（パブリックドメイン）から
[generate.py](../../tools/world-map/generate.py)で作ります（元のファイルのURLとSHA-256もそこにあります）。
都道府県・州は[states.bin](../../crates/yy-sheet/src/chart/states.bin)（約1.1MB）で、[states.py](../../tools/world-map/states.py)が、隣との境が
ずれないように境を共有する線に分けてから点を減らして作ります。名前の目次だけを先に読み、多く合う国の形だけを広げます
（[states](../../crates/yy-sheet/src/chart/states.rs)）。
図の中身の編集は、SmartArtが[smart](../../crates/yy-sheet/src/shape/smart.rs)（項目の構成を変えたら描画済みの部品を外し、Excelに並べ直させる）、
手書きが[ink](../../crates/yy-sheet/src/shape/ink.rs)（InkMLと、代わりの図形）、フォームの部品が[ctlmake](../../crates/yy-sheet/src/ctlmake.rs)、
埋め込みが[ole](../../crates/yy-sheet/src/ole.rs)と[cfb](../../crates/yy-sheet/src/cfb.rs)（複合ファイル）です。部品の番号は、図形の`cNvPr`とVMLの番号を
同じにし、ほかの図形と重ねません（重なるとExcelが片方を読みません）。
[pivot](../../crates/yy-sheet/src/pivot/mod.rs)はピボットテーブルで、元のXMLを正とし、`Table`（配置）と`Data`（キャッシュ）を読んで
計算し、変えたところをXMLに戻します。結果はExcelが書いたセルと突き合わせます（`YY_PIVOTS`にブックを並べて`pivot::`の試験を動かす）。
[slicer](../../crates/yy-sheet/src/slicer.rs)の部品は、画面の設定がシート側、選んだ項目がブック側にあり、図の名前でつながります。
図やシートを写す・消すときは`tidy_slicers`・`copy_slicers`で名前と部品をそろえます（そろわないとExcelが開けません）。
`YY_ROUND`にブックを並べて`real_books`の試験を動かすと、`.xlsx`と`.yys`の往復で設定が変わらないことを確かめられます。
ほかのブックのファイルは、`yy-win`の[linkui](../../crates/yy-win/src/sheet/linkui.rs)で利用者が更新を選んだときだけ読みます。
印刷のページ分けは[page](../../crates/yy-sheet/src/page.rs)、作画は`yy-win`の`sheet/printui`です。
セルの書式は[style](../../crates/yy-sheet/src/style.rs)の層で持ち、テーブルの色（[table_look](../../crates/yy-sheet/src/table_look.rs)）
→セルの書式→条件付き書式の順に重ねます。条件付き書式は[cond](../../crates/yy-sheet/src/cond/mod.rs)が規則を持ち、
[view](../../crates/yy-sheet/src/cond/view.rs)が見えているセルだけを計算します。順位・平均・重複・最小と最大は範囲の全体が要るので、
50万セルを超えるときは`yy-win`の[look](../../crates/yy-win/src/sheet/look.rs)が別スレッドで読みます。
描画は`yy-ui-win`の[cells](../../crates/yy-ui-win/src/grid/cells.rs)です。`.xlsx`から読んだシート（`Sheet::base`がある）では、
Excelの画面に合わせて、文字の大きさ・行の高さ・列の幅を画面の点に丸め、行間（GDIの`tmExternalLeading`）を上下に半分ずつ分け、
格子の線と罫線を拡大率によらず1〜3点で描きます。
計算できない式は`Kept`として式と値を残します（[formula](../../crates/yy-sheet/src/formula.rs)）。
Excelのファイルの中だけの書き方（`_xlfn.`、配列の式、日本語版で名前の違う`YEN`・`DOLLAR`・`JIS`）は
[file](../../crates/yy-formula/src/file.rs)が変換します。
[tables](../../crates/yy-sheet/src/tables.rs)は`.xlsx`のテーブル（`表1[金額]`）で、見出しのセルと列の名前を編集のたびに
そろえます（違うとExcelが修復するため）。[links](../../crates/yy-sheet/src/links.rs)はほかのブックの保存済みの値で、評価では
このブックのシートの後ろに続く番号のシートとして読みます。3次元の参照は集計の関数だけがシートごとの範囲に分けて受け取ります。
`yy-formula/src/tests/excel.tsv`は本物のExcelの答えで、財務・分布・複素数・データベース・工学・回帰・正規表現・集計表などの関数と突き合わせます。
財務の関数はExcelの日数の数え方の癖（月末の扱い、期間を1つずつ戻るときの日のずれ）まで合わせており、
[bond](../../crates/yy-formula/src/ext/bond.rs)のコメントに規則を書いてあります。
ほかのブックを使うブックを書くときは`fullCalcOnLoad`を付けません。`fileVersion`・`calcId`・`calcFeatures`と、計算のたびに
変わる式の`ca`（配列の式は`aca`も）が1つでも欠けると、Excelは開いたときに全体を計算し直し、閉じているブックの範囲を使う
`SUMIFS`などがエラーになります。
関数を足すときは[ext/table](../../crates/yy-formula/src/ext/table.rs)に説明と引数を書き、ヘルプの関数の表にも加えます
（`help.rs`の試験が照合します）。
外部への接続やほかのプログラムの実行が要る関数（`WEBSERVICE`・`CUBE…`・`RTD`など）は表の`Outside`で、接続せず計算もしません。
`evaluable`が偽を返すので、`.xlsx`にあった値は`Kept`のまま残ります。`ISFORMULA`・`SHEET`・`CELL`などは`Grid`の
`sheet_name`・`book_path`・`look`でブックを調べ、位置だけを見る引数（`looks_only`）は計算の依存に数えません。
[ets](../../crates/yy-formula/src/ext/ets.rs)の始めの値・更新式・信頼区間はExcelの答えから確かめたものですが、平滑化の係数は
Excelと同じく候補の中から選びます（10点を超えるデータは始めの6割で学び、残り4割の予測の誤差も加える）。季節の自動検出だけは
周期図と自己相関による近似です。文字列の順は[collate](../../crates/yy-formula/src/collate.rs)がExcelの日本語の並びに合わせます（漢字は
`yy-encoding`のcp932の表から求めたJISの順）。画面の並べ替えも同じ順で、等しいものは文字コードで比べます。
名前を使う式を`.xlsx`に書くときは、Excelと同じく、名前が1つのセル・定数でなければ配列の式にします（しないとExcelが`@`を付ける）。
[ruby](../../crates/yy-sheet/src/ruby.rs)は`.xlsx`のふりがなで、セルの文字が変わらない間だけ使い、`.xlsx`・`.yys`に保存します。
出す・出さないと置き方は`Look`にあり、`.yys`では後から足した記録（`Ext15`）に分けて置きます。
データ テーブル・シナリオは[whatif](../../crates/yy-sheet/src/whatif.rs)、データベースの表・接続は、利用者が更新を選んだときだけつなぎます。
接続の文字列の確かめと読み替えは[db](../../crates/yy-sheet/src/pivot/db.rs)、読み取りは[yy-db](../../crates/yy-db/src/lib.rs)です。
**対応する相手は、yydbmanagerが対応するものだけ**とし、同じドライバーの同じ版で直接つなぎます（SQL Server・Oracle・PostgreSQL・MySQL・Db2・SQLite）。
WindowsのODBC・OLE DBは使わず、Access・DSNなどは理由を示して断ります。DuckDBはyydbmanagerだけが対応します（本体が大きいC++のため、yysheetには入れていない）。
SQLの検査は相手ごとの書き方（MySQLの`#`・`/*!`、PostgreSQLの`$$`、`\'`など）で行い、読み方が食い違うおそれのあるものは断ります。
SQLiteは読み取り専用で開き、PostgreSQL・MySQL・Oracleは読み取り専用のトランザクションで読みます。oracledbとrust-db2-driverは、RustCryptoを使うように直した
[写し](../../vendor/oracledb/YYEDITOR-PATCH.md)（[Db2](../../vendor/rust-db2-driver/YYEDITOR-PATCH.md)）です。yysheetの実行ファイルだけが`db`機能で取り込み、`run_sheet`に関数として渡します。
実物のサーバーでの確認は、環境変数`YY_DB_LIVE`に「接続の文字列;;SQL;;利用者;;パスワード」を並べて`cargo test -p yy-db reads_live`で行います。
[chart](../../crates/yy-sheet/src/chart/mod.rs)は参照だけを持つグラフのモデル、
[chart/layout](../../crates/yy-sheet/src/chart/layout.rs)は描く図形を求める計算で、描画は`yy-ui-win`の`grid`が行います。
読んだグラフは元のXMLも持ち、書き戻すときは参照だけを置き換えます。
[shape](../../crates/yy-sheet/src/shape/mod.rs)は図形・線・画像で、元のXML（関連は`yy:rel:`の印に置き換えたもの）を正とし、表示用の
`View`はそこから作ります。書き戻すのは元のXMLなので、表示していない効果も残ります。変更（文字・色・向き・調整値）は[edit](../../crates/yy-sheet/src/shape/edit.rs)が
XMLの変えるところだけを直し、[handles](../../crates/yy-sheet/src/shape/handles.rs)が調整のつまみの位置と調整値を対応させます。
画面の操作は`yy-win`の`sheet/chartui`（選択・つまみ。グラフと共通）と`sheet/shapeui`（作る・写す・文字・色）、枠の計算は`sheet/frame`です。

セルのコピーは、クリップボードには文字だけを置き、元のシートの写しを`sheet/clipui`が持ちます。貼り付けのときにクリップボードの番号が
変わっていなければ写しを使います。範囲の写し・移動は`yy-sheet`の`paste`（移動は参照の付け替えも）、シートの名前の変更・複製・
移動・削除は`sheets`にあり、式・定義された名前・条件付き書式・グラフの参照は`each_formula`でまとめて直します。
選択範囲は、アクティブなセル（`cur`）・選び始めた角（`anchor`）・動かす角（`end`）の3つで持ちます。
ツールバー（`sheet/bar`）は共通コントロールに絵を自前で描き、`App::invalidate`のたびにまとめて1回送る`WM_APP_BAR`で状態を合わせます。
[geom](../../crates/yy-sheet/src/geom.rs)は標準のフォント・既定の列幅と行高（`Base`）と、図の位置の計算です。Excelの既定の寸法は標準のフォントで
決まるので、フォントとテーマを読んだまま書き戻さないと、図の位置と大きさがずれます。`workbookPr`の`defaultThemeVersion`は書きません
（古い版を書くと、Excelがファイルのテーマを捨てて置き換えます）。列幅は余白を除いた文字数で持ちます。行・列の寸法を変えるときは
`pin_objects`と`unpin_objects`で挟みます（セルに合わせて伸びる図も、角のセルの左上からの距離は変えないため）。
90度に近い角度（45〜135度・225〜315度）の図形は、Excelが幅と高さを入れ替えた枠で置き場所を書きます。
固定長の推定結果も編集可能なレイアウトとして扱い、COBOLの符号・桁数の処理はyy-cobolを利用します。
操作と保存項目は[シートヘルプ](../../crates/yy-win/help/sheet.md)を参照します。

## 構成図と立体モデル

[yy-draw](../../crates/yy-draw/src/lib.rs)はDPIから独立した座標、ノード、ポート、接続・経路、描画、素材と保存を持ちます。
[format](../../crates/yy-draw/src/format.rs)が文書の読込・保存、[router](../../crates/yy-draw/src/router.rs)が経路、
[render](../../crates/yy-draw/src/render.rs)が描画を担当します。文書には利用した素材を含め、別環境で再編集できるようにします。
性能測定の結果は[測定履歴](../history/benchmarks/yydraw.md)へ分離します。

[yy3-core](../../apps/yy3designer/crates/yy3-core/src/lib.rs)はmodel・paint・image・sculpt・mesh・storageを公開します。
2Dの編集モデル、6方向の画像と立体化、ドットごとの厚み、丸み、プロジェクト保存と出力をUIから切り離します。
保存・往復・隣接ドットの接続の検証はyy3-coreの試験を参照します。

## 比較・DBのモデル

[yy-merge-core](../../apps/yymerge/crates/yy-merge-core/src/lib.rs)の厳密比較と、表示上の規則による同値を区別します。
正規化した比較用テキストを自動マージへ流用しません。sync_planが候補を作り、sync_runが明示的な実行・復旧を扱います。
画像・Office・PDFの比較モデルはCLIとUIで共有し、対応外のマージを成功扱いにしません。

[yy-db-core](../../apps/yydbmanager/crates/yy-db-core/src/lib.rs)はsession/native、values、catalog、
plan/plan_file/plan_visual、schema、transfer、diagnosticsを分離します。
DB別の生計画を保持した共通計画モデル、ER定義と配置・表示、精度を保つ値をUIへ渡します。
利用者のER YAML仕様・取得権限は[DBヘルプ](../../apps/yydbmanager/help/help.md)を正とします。

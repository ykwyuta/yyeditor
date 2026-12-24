# yydraw のビルド・検証

コマンドはリポジトリルートから実行します。

```powershell
cargo run -p yydraw
.\target\debug\yydraw.exe diagram.yyd
```

```powershell
cargo run -p yy-draw --example sample -- target/yydraw-sample
```

公式クラウド素材の取得とカタログ再生成: `python tools/cloud-icons/fetch.py`。
## 反転・吹き出しの尻尾・接続点（内部仕様）

- `Node` の `flip_h`・`flip_v`・`tail` は `.yyd` の NSTY チャンク（フラグ1、`(Id, 反転ビット, 尻尾)` の一覧）に保存します。
  NSTY があるときだけ形式の小版数を 6 にし、反転・尻尾のない文書は従来どおりの版で保存します。
- 尻尾の先は反転前の図形内の百分率座標で持つため、反転すると尻尾も一緒に鏡映されます。文字は反転しません。
- 拡張図形は輪郭・本文枠を反転したジオメトリ（`shapes::node_geometry`）で描画・当たり判定・接続点を求めます。
  従来図形は SVG の変換で反転し、接続点は中心について鏡映します。
- 接続点の ID は 0..20 が従来の辺上の割合位置（既存文書の互換用）、20 以上が方眼点
  `20 + 4 * i + 辺` です。方眼点は文書座標で 16 間隔（`ports::SPACING`）に揃え、輪郭へ垂直に投影します。
  新しい接続に出す点は `ports::ids` で、中点が方眼に乗るときは従来の中点 ID を使います。
- グループの反転（`Document::flip`）は単位の外枠中心で各図形を鏡映して向きを反転し、
  自由端・途中点を鏡映し、図形に付いた端点は鏡映後の位置に最も近い接続点へ付け直します。

## 文字の書式・接続線の編集（内部仕様）

- `Node.text`・`Connector.text`（`TextStyle`: 位置・基準・色・Markdown）は `.yyd` の TSTY チャンク
  （必須、`(Id, 位置, 基準, 色, Markdown)` の一覧）に保存し、既定と違うものだけを書きます。TSTY があるときだけ
  形式の小版数を 7 にします。Markdown は既定で有効で、無効にしたものだけを記録するため、既定の書式だけの文書は従来の版で保存します。
- `label` は文字を行・断片に分け（`parse`・`inline`）、同梱フォント（半角 0.5 em・全角 1 em）で大きさを見積もります。
  `placement` が図形に対する文字の範囲・基準と、アイコンの画像の範囲を決めます。外側の文字は `visual_rect` から
  `GAP` 離し、アイコンは名前の欄（最小 24 DIP）を除いた残りに画像を縮めます。足りなければ欄を図形の外へ伸ばします。
  描画・当たり判定（外側の文字）・`Document::bounds`・draw.io の書き出しは同じ配置を使います。
- 太字は同梱フォントに太字がないため輪郭（stroke）で太らせ、斜体は断片ごとに `skewX` で傾けます。
  書式のない 1 行は従来と同じ `<text>` を出します。
- `Node.icon_color` は ICOL チャンク（必須、`(Id, 色)` の一覧）に保存し、ある文書だけ小版数を 8 にします。
  `tint::recolor` は素材の SVG（usvg で正規化済み）の `#rrggbb` を置き換えます。彩度 0.15 超・明度 0.08～0.95 の色を対象とし、
  最多の色を選んだ色に、ほかは色相を揃えて彩度の比と明度の差を保ちます。対象がなければ明度 0.9 未満の色（線画）、
  色の値が一つもなければ `feColorMatrix` で明るさに応じて塗り直します。素材そのものは変えず、描画・`raster_flat_icons`
  （素材 ID と色ごとにキャッシュ）・draw.io の書き出しで `tint::icon_svg` を使います。
- PNG や JPEG から取り込んだ素材は SVG の中に画像を入れた形で保存します。画像1枚だけを含む素材は、文書の描画と
  SVG・draw.ioへの書き出しで画像を直接参照します。色替えは同じ明度ベースのフィルターを画像に適用します。
  draw.io への書き出しでは、ラベル位置と単体画像の色替えを埋め込みSVGの属性に記録し、読み戻し時に復元します。
  複数の図形と画像が混ざったSVGの内部画像には、入れ子のSVGを扱うレンダラーの制約が残ります。
- `render::fragments` は図形の後に接続線を並べ、線を図形の上に描きます（`raster_flat_icons` も同じ順）。
- `editing::segment_handles` は経路の各区間（16 DIP 以上）の中点、`editing::drag_segment` は区間を動かした途中点を返します。
  直交線は区間を垂直方向へ平行移動し、端の区間は図形から出る 16 DIP を残して段差を作ります。直線は区間に折れ点を足します。
- プロパティのボタンの番号は、色が 73～75（塗り・線・文字）、Markdown の切り替えが 140 です。以前の色ボタン（40・41）は
  「表示・接続」の矢印切り替えと重なり、メニューから色の画面が開いていました。

## 作図オブジェクトの追加

画像生成で透過シートを作るときは、同じ寸法のセルと各セル内の透明な余白を指定します。原本を `yyassets` に登録し、作業ツリーに置いたシートのコピーから、行優先の順で個別PNGを作ります。PythonのPillowが必要です。

```powershell
python tools/object-icons/crop.py target/venues-sheet.png target/venues-objects 3 3 restaurant-table examination-couch school-desk office-desks roller-conveyor greengrocer grapes carrot cow
```

既存の出力ファイルがある場合は別の出力先を指定します。セル端にかかる画像はシートの配置を見直し、出力前に余白と透明部分を確認します。採用した384 px四方の透過PNGを `crates/yy-draw/assets/objects/` に置き、`crates/yy-draw/src/object_catalog.rs` にカテゴリ・名前・検索語を登録します。

透明なすき間が等間隔からずれた場合は、`--column-cuts`・`--row-cuts` に内側の境界の画素座標を左から右、上から下の順に渡せます。

透明部分に薄い市松模様が残ったシートは、輪郭の外に残った画素を `--clean-alpha` で取り除けます。半透明の表現を含む素材は、処理後にその表現と輪郭が残っているか確認します。

## レイヤー・グループの編集・曲線（内部仕様）

- `Document::layers`（全ページ共通、奥から手前の順）と `active_layer`、`Node.layer`・`Connector.layer` は LAYR チャンク
  （`(一覧, 今のレイヤー, レイヤー 0 以外の (ID, レイヤー))`）に保存します。最初のレイヤーは ID 0 で、LAYR がない文書は
  レイヤー 0 だけです。`layers::node_order`・`connector_order` が描く順（レイヤーの順、同じレイヤーは配列の順、非表示を除く）で、
  `render::fragments` はレイヤーごとに図形・線の順で描き、`geometry::hit_where` も同じ順で選びます（同じレイヤーでは線が上）。
- グループのリンクは `Document::links`（グループ → リンク）を GLNK チャンクに保存します（自分以外へのリンクだけ）。
  `duplicate` は元のリンクを引き継ぎ、`paste` は同じ構成（形・素材の並び）のグループが貼り付け先にあるときだけ引き継ぎます。
  `isolate` は編集中のグループだけの文書、`sync_group` は同じリンクのグループ（全ページ）を、編集前の先頭の図形からのずれで
  位置を合わせて置き換えます。図形・線は同じ順番のものの ID を使い回し、外からつないだ線を保ちます。
- `Connector.curved` は CURV チャンクに保存します。`router` は曲線の経路を、両端と途中点を通る 3 次ベジェ（端は接続点の辺に垂直、
  途中は Catmull-Rom の接線）を `Route::curve` に持ち、それを折れ線で近似した点列を `Route::points` にします。
  当たり判定・交差・矢印・draw.io は点列を、画面・SVG・PNG の線はベジェ（交差のアーチがある線だけ点列）を使います。
- LAYR・CURV・GLNK のどれかがある文書は形式の小版数を 9 にします。
- 「書式」の値は `style.rs` の `NodeStyle`・`LineStyle`、ページの背景色は `Page::background` です。serde の対象外にし、
  既定と違うものだけを NSTX（図形）・LSTX（線）・PGBG（ページの背景）に、入れ子・容器は GTRE、ページだけのレイヤーは PLYR に書きます。どれかがある文書は小版数を 10 にし、
  なければ従来と同じバイト列にします。`HeadKind` は番号で保存するため、追加は末尾に行います。
- 回転した図形の `Node::rect` は回転前の範囲です。文書の座標との変換は `turned`・`unturned`、見た目の外接矩形は `frame`、
  大きさの変更は動かしていない側の位置を保つ `reframe` を使います。線の端は `Document::line_end` で求めます
  （`LineStyle::pins` は端の任意の位置。付け替えは `Connector::attach` で、古い位置を消します）。
- 図形・線の `group` はいちばん内側のグループです。親・容器の図形・折りたたみは `Document::groups`（`nesting.rs` の
  `GroupInfo`、既定と違うものだけ）に持ちます。`head` があるグループが容器で、選択のまとまり（`unit_of`）は容器を越えません。
- 折りたたみは文書を変えず、描画・当たり判定・出力が `Document::shown`（中身を除き、中へつないだ線を容器の辺へ付け替えた写し）を使います。
- 線の途中への接続は `Endpoint::OnLine { line, at }` です。`router::Index` が相手の線を先に求めます。
  循環・相手の欠落・`MAX_CHAIN` より深いつながりは `unsettled_lines` が見つけ、`validate` が拒みます。
- ページだけのレイヤーは `Page::layers` です。編集中のページの分は `Document::layers` にあり、共通の一覧は
  `shared_layers` に控えます（`park_layers`・`unpark_layers`）。
- `LineStyle::pull` は draw.io と同じ通り方です。直交線は `router::plain_path`（障害物を見ない）、曲線は
  `geometry::pulled_segments`。結べない配置では従来の直交線に戻ります。
- 「書式」メニューは `yy-win/src/draw/styles.rs` で、命令の番号は 200～349 です。リンクは http・https・mailto だけを開きます。
- Windows の UI 試験（`yydraw_layers_group_edit_and_curves` など）は、Linux では `x86_64-pc-windows-gnu` 向けにビルドし
  Wine で実行して確認できます（Wine は環境変数を整理した `env -i` で起動）。

## draw.io 形式の出力（内部仕様）

- `drawio::export` は全ページを非圧縮の `<mxfile>` にします（`<diagram>` の中に `<mxGraphModel>` をそのまま置く）。
  編集中でないページは `Page` から経路計算用の文書を組み立てて書き出します。
- 矩形・角丸（`absoluteArcSize=1;arcSize=24` で半径 12）・楕円・ひし形・テキスト・領域枠・接続点は標準図形、
  それ以外は `shape=stencil(...)` にします。ステンシルは図形の実寸を `w`・`h` とした XML で、反転・尻尾を
  焼き込み、`Graph.compress` と同じく URI 符号化・raw deflate・Base64 にします（`drawio::compress`）。
  draw.io のステンシルは非ゼロ規則で塗るため、入れ子の深さが奇数の輪郭を逆向きにして `render` の偶奇規則と同じ穴にします。
- 文字は `render` の本文枠（拡張図形の `text_rect`、アイコンは下 24 DIP）に合わせ、`spacingLeft/Top/Right/Bottom` で中央に置きます。
- アイコンは名前の欄を空けて素材を置いた SVG（反転を含む）を `image=data:image/svg+xml,<Base64>` で埋め込みます。
- 接続線は `edgeStyle=none` とし、ルーターの経路の中間点を `points` に、端を `exitX/exitY`・`entryX/entryY`
  （`Perimeter=0`）に書きます。文字は draw.io が置く経路の長さの中点から、yydraw の位置（中ほどの点 `label::connector_anchor` の 18 DIP 上。折れない線は中点、折れる線は中ほどの頂点）への差を `offset` にします。
- 直交・曲線の線は、読み戻し用に `yyRoute=orthogonal|curved` と元の途中点 `yyPoints=x y x y…`（親からの相対）も書きます。
  `pull` の直交線は `yyPull=1`、折りたたんだ容器の外で見える経路を書いた線は `yyFolded=1`（読むときに経路を照合しない）です。
  交差の「優先」は `yyJump=1`、文字の余白は `yyPad`、輪郭の図形は `yyOutline=1` で表します。
  draw.io はこれらを使わず、保存しても残します。
- リンク・ツールチップ・独自の属性があるセルは `<object>` で包み、端の文字は線の子の `edgeLabel` にします。
- グループは外接矩形を持つ `group` セル、容器はその図形のセル（`container=1`）にして入れ子の親子で書き、子の座標を左上からの相対にします。
  枠と帯だけの見出しは、条件（`drawio.rs` の `Cells`）を満たせば `swimlane` 1 セルにします。折りたたみは `collapsed` と `alternateBounds` です。
- 線につながる端は、中点なら `source`・`target` に線の ID を、ほかは位置を固定した端と `yyOnStart`・`yyOnEnd` を書きます。
- 図形を先に、接続線を後に書き、線を図形の上に置きます。文字色・位置・基準は `fontColor`・`align`・`verticalAlign`・
  余白（外側は負の値）にし、Markdown の書式があるときは `html=1` と `label::html` の HTML にします。
- 結合試験は `crates/yy-draw/tests/drawio.rs` です。見た目は draw.io のビューア
  （jgraph/drawio の `viewer-static.min.js`）で描いた画像と `Renderer::png` の画像を並べて確認しました。

## draw.io 形式の読み込み（内部仕様）

- `drawio_import::open` は内容が XML なら `import`、そうでなければ `format::decode` で読みます（拡張子は見ません）。
  画面は `Outcome::Opened { converted: true }` を保存先なしのタブ（`Tab::imported` に元のパス）にし、
  `save_current` は `.drawio`・`.xml` への独自形式の保存を拒みます。
- 入力は信頼しません。`MAX_BYTES`（ファイルと展開後の合計）・`MAX_CELLS`・`MAX_DEPTH`・XML の節の数・画像の合計を制限し、
  DTD を認めず、親子の循環・範囲外の座標はエラーにします。最後に `Document::validate` を通します。
- セルは親を先にした順で処理し、`Context` で原点・レイヤー・グループ・ロック・非表示を子へ渡します。
  線の子の文字は `LineLabel` にし、線に付けたままにします。
- ステンシルは `recognize` が、全図形・全反転の `drawio::stencil_xml` と命令・座標（0～100 に換算）を比べて元の図形を探します。
  円柱は縦横比で形が変わるため実寸で、尻尾を動かした吹き出しは輪郭の頂点を尻尾の先とみなして作り直して比べます。
  見つからないステンシルは `outline_svg` で SVG の素材にします。書き出しの輪郭を変えると旧版の出力を読み戻せなくなるので、
  変えるときは旧形も候補に残します。
- `restore_route` は `yyRoute`・`yyPoints` から線を作り、経路が書き出された途中点と一致したときだけ採用します。
  draw.io で動かした線は折れ線のままです。値のない旧版の出力は、縦横だけの線なら直交線として試します。
- 文字は `drawio_text` が行と書式に直し、Markdown にした結果を `label::parse` で読み直して同じ文字・書式になるときだけ
  Markdown にします。ならないときは記号を `\` で避け、それでも違えば平文（`markdown: false`）にします。
- yydraw にない標準図形は、`drawio_shapes::outline` が図形の大きさに合わせたステンシルを作り、輪郭の画像にします。
  塗りと線は仮の色（`tint::PAINTS`）で作り、`NodeStyle::outline` の図形として描くときに図形の色へ置き換えます。
  座標は draw.io の SVG 出力で測り、`dx` などの値に従う式にしています。互いの色を使う部分は `tint::Paint::Other` です。
- 直交線の出入りする辺と折れ点は `orthogonal_ends`、実体関連・等角の線は `entity_bends`・`isometric_bends` が draw.io に合わせて決めます。
- クラウドのアイコンは `drawio_icons` が名前（と別名の表）から同梱のカタログを探します。
  表の行・セルは、表の `rowLines`・`columnLines` と自身の辺の指定から、線のある辺だけを描きます。
- 見た目は draw.io 33.0.8（Web 版）の標準パレットを並べた図を draw.io の PNG 出力と比べて確認しました。
  `tests/data/drawio-compressed.drawio` は draw.io が書き出した圧縮形式のファイルです。
- 書式の保存・描画・往復の試験は `crates/yy-draw/tests/styles.rs`、画面は `yydraw_styles_rotate_and_keep_line_ends` です。
- 結合試験は `crates/yy-draw/tests/drawio_import.rs`（往復・標準の XML・圧縮・異常入力）、画面は
  `yydraw_native_edit_connect_save_and_export` です。

## 描画の再利用（内部仕様）

- `render::fragments` は文書を描く順（接続線、図形）の SVG 断片に分けます。`Renderer` は断片の文字列ごとに
  解析済みツリーを持ち、編集で変わった断片だけを解析します。
- 背景・方眼なしの描画（画面用）では、倍率・画像の大きさが前回と同じなら、増えた・消えた断片の範囲だけを
  描き直します。範囲は、線は区間ごと、塗りつぶす図形・文字は外接矩形ごとに求め（`render::screen_parts`）、
  16 画素の升目にそろえて横・縦に続く升目をまとめた重ならない矩形にします（`tile_regions`）。
  前回の画像の範囲を空にし、範囲に掛かる断片の画像を順に、範囲の中だけに重ねて、
  全体を描いた画像と画素単位で一致させます（`tests/incremental.rs`）。
  重なり順が変わったときと、範囲の合計が画像の半分を超えるときは全体を描きます。
- 画面用の描画では、すべての断片を断片ごとの画像（`Sprites`）に描いて重ねます。
  512×512 画素を超える断片（長い線・容器など）は、断片の座標で決めた 256 画素の升目に分け、塗る範囲のある升目だけを
  その範囲に切り詰めて画像にします。
  断片・倍率・傾きと位置の画素未満の端数（1/256 画素にそろえる）が同じなら同じ画像なので、整数の画素だけ動いた図形・表示の移動では
  描き直さずに重ねるだけです。画像を覚えるのは同じ条件で二度目に描くときで、初めての断片は使い回す作業領域へ
  同じように描いて重ねます（覚えた画像と同じ画素になり、拡大・縮小の途中のように一度しか使わない倍率で
  画像を作らない）。合計 96 MiB を超えると長く使っていないものから捨てます。重ねる処理は乗算済みの
  source-over を自前で行います。書き出し（背景あり）では使わず、断片を直接描きます。
- 表示範囲が整数の画素だけずれたとき（表示の移動）は、前回の画像をその場でずらし、新しく見えた帯だけに重ねます。
  tiny-skia は画像の端で切り取って塗った図形の形が少し違いますが、画像は断片の座標で描き、表示範囲の端では
  切らないので、毎回全体を描いた画像と画素単位で一致します。画面用の描画で断片を画像へ直接描かないでください。
- 直交線の経路は `router::Incremental` が前回の結果を使い回します。経路を探すときに調べた範囲（図形の対と余白ごとの
  最後の範囲）を覚え、位置・大きさが変わった図形・増えた図形・消えた図形の前後の矩形がその範囲に掛からず、
  両端の図形・端点・途中点・形が同じ線は計算し直しません。図形の重なり順が変わったときはすべて計算し直します。
  `tests/routing_cache.rs` は無作為な編集の後で、すべてを計算し直した結果と一致することを確かめます。
- 同梱字体にない文字は、usvg の既定ではすべての字体のファイルを順に開いて代わりを探し、使うたびにファイルを開き直します。
  `Renderer` は文字と使用済みの字体ごとに選んだ字体を覚え、選んだ字体のファイルを一度だけメモリに読み込み、
  以後はそれを使います（`tests/fallback_font.rs` は既定の選び方と同じ画像になることを確かめます）。
  代わりの字体での組版の準備（rustybuzz の shaping plan）は解析のたびに作られ、外から使い回せないため、
  そうした文字を含む文字の解析はなお同梱字体だけの文字より重くなります。
- 画面の白地と方眼は Direct2D で描きます。CPU の画像は透明の上に図形・線・選択表示だけを描きます。
- 編集 1 回の描画時間は `cargo run --release -p yy-draw --example perf_edit` で測ります。
- アイコン・Markdown の文字・曲線・レイヤー・グループを含む図（図形 600・線 575）の段階ごとの時間は
  `cargo run --release -p yy-draw --example perf_frame` で測ります。`PERF_COLD_ONLY=1`・`PERF_EDIT_ONLY=1`（と `N=回数`）で
  最初の描画・編集の描画だけにでき、`valgrind --tool=callgrind` の命令数で変更前後を比べられます。
  `NO_ICON=1`・`NO_LABEL=1`・`NO_CURVE=1` でそれぞれを除け、`SYMBOLS=1` で同梱字体にない記号を文字に足します。
  `PERF_PAN_ONLY=1`・`PERF_DROP_ONLY=1`・`PERF_ZOOM_ONLY=1` は、表示の移動・図形 40 個の移動・倍率の変更の
  描画だけを測ります。`SAVE=ファイル名` で測る図を保存し、アプリで開いて確かめられます。
- 図形・線の追加の書式（`Node::style`・`Connector::style`）は `Styled` に入れ、既定のままなら実体を持ちません。
  編集のたびに文書全体を複製・比較するため、ここに直接項目を足すと大きな図の編集が遅くなります。
- 線につながる線は、相手の線の経路が決まった後で、その位置の自由な端として求めます。相手が動かなければ
  `router::Incremental` が前回の経路を使います。端の位置だけが要るときも経路の索引は 1 度だけ作ります
  （`Document::line_end` を線の数だけ呼ばない）。
- 線の端をドラッグしている間につなげる線は `Document::line_targets` で 1 度だけ求めます。
- 影・半透明の群は `render::faded_group` が別の画像に描いて整数で重ね、グラデーションは `render::gradient_path` が
  塗る範囲だけを tiny-skia で求めて色を表から引きます（どちらも Resvg では 1 画素ずつの一般の計算になって遅い）。
  見た目が Resvg と同じことは `tests/styles.rs` で確かめます。
- `cargo run --release -p yy-draw --example perf_ops [図の種類…]` は、マウスの移動・ドラッグ・画面 1 枚の処理を、
  図の種類（従来の図、容器、折りたたみ、線につながる線、影・グラデーション、draw.io から読み込んだ図など）
  ごとに測ります。`SCALE=5` で図形 3,000 にし、図の大きさの 2 乗に比例する処理を見つけられます。
- 描画の断片（`render::fragments`）は、図形を自分の左上、線の文字を中ほどの点を原点に書き、描くときに位置をずらします。
  動かしただけの図形・文字は同じ文字列になり、解析結果（文字の輪郭化が重い）を使い回します。
  `Renderer` は図形・線ごとに前回の SVG を覚え、図形（左上を原点にしたもの）・字体・素材、線・経路・交差のアーチが
  同じなら作り直しません。曲線はアーチがなければベジェ（`C`）のまま書きます。

## 画面の構成と配置ガイド

- ツールバー・下端の表示は `draw/chrome.rs`、右の欄は `draw/panel.rs`、左の一覧は `draw/palette.rs` にあります。
  座標は 96 DPI の画素で書き、`App::px`・`layout` が画面の倍率を掛けます。最小の窓（980×640）に収まるようにします。
- 右の欄は行（`Row`）の並びです。行ごとに属するタブと、出す条件（図形・線・アイコンを選んでいるか）を持ち、
  `layout_panel` が出す行だけを上から詰めます。値の欄の番号（`App::fields`）は表示にかかわらず変わりません。
- ボタンの有効・押下の状態は `poll_chrome` が、選択・道具・文書の版が変わったときだけ反映します。
  形を変え続けるドラッグの間は反映しません。
- 配置ガイドの計算は `yy_draw::guides` で、Win32 に依存しません。相手（`Targets`）はドラッグの最初に 1 度だけ集め、
  移動のたびに図形の数に比例する計算だけをします。相手は見えている範囲・選べる図形・用紙です。
  軸ごとに最も近い候補へ吸着し、吸着後の位置で成り立つものだけを線と両矢印にします。候補がない軸は方眼に合わせます。
- 使うかどうかは設定フォルダの `yydraw/view.txt`（`smart_guides=true／false`）に保存します。試験では読み書きしません。

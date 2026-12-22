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
- PNG から取り込んだ素材は SVG の中に PNG を入れた形で、usvg は入れ子の SVG の中の画像を読まないため、
  文書の描画には現れません（draw.io では表示されます）。
- `render::fragments` は図形の後に接続線を並べ、線を図形の上に描きます（`raster_flat_icons` も同じ順）。
- `editing::segment_handles` は経路の各区間（16 DIP 以上）の中点、`editing::drag_segment` は区間を動かした途中点を返します。
  直交線は区間を垂直方向へ平行移動し、端の区間は図形から出る 16 DIP を残して段差を作ります。直線は区間に折れ点を足します。
- プロパティのボタンの番号は、色が 73～75（塗り・線・文字）、Markdown の切り替えが 140 です。以前の色ボタン（40・41）は
  「表示・接続」の矢印切り替えと重なり、メニューから色の画面が開いていました。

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
  （`Perimeter=0`）に書きます。文字は draw.io が置く経路の長さの中点から、yydraw の位置（中ほどの点の 18 DIP 上）への差を `offset` にします。
- グループはメンバーの外接矩形を持つ `group` セルにし、子の座標をその左上からの相対にします。
- 図形を先に、接続線を後に書き、線を図形の上に置きます。文字色・位置・基準は `fontColor`・`align`・`verticalAlign`・
  余白（外側は負の値）にし、Markdown の書式があるときは `html=1` と `label::html` の HTML にします。
- 結合試験は `crates/yy-draw/tests/drawio.rs` です。見た目は draw.io のビューア
  （jgraph/drawio の `viewer-static.min.js`）で描いた画像と `Renderer::png` の画像を並べて確認しました。

## 描画の再利用（内部仕様）

- `render::fragments` は文書を描く順（接続線、図形）の SVG 断片に分けます。`Renderer` は断片の文字列ごとに
  解析済みツリーを持ち、編集で変わった断片だけを解析します。断片は文書の座標のまま、変換なしで描きます。
- 背景・方眼なしの描画（画面用）では、表示範囲・倍率が前回と同じなら、増えた・消えた断片の範囲だけを
  描き直します。tiny-skia は画像の端で切り取った線のぼかしが変わるため、同じ大きさの作業用画像に
  範囲に掛かる断片だけを描いて写し、全体を描いた画像と画素単位で一致させます（`tests/incremental.rs`）。
  重なり順が変わったときと、変わった範囲が画像の半分を超えるときは全体を描きます。
- 画面の白地と方眼は Direct2D で描きます。CPU の画像は透明の上に図形・線・選択表示だけを描きます。
- 編集 1 回の描画時間は `cargo run --release -p yy-draw --example perf_edit` で測ります。
- アイコン・Markdown の文字・曲線・レイヤー・グループを含む図（図形 600・線 575）の段階ごとの時間は
  `cargo run --release -p yy-draw --example perf_frame` で測ります。`PERF_COLD_ONLY=1`・`PERF_EDIT_ONLY=1`（と `N=回数`）で
  最初の描画・編集の描画だけにでき、`valgrind --tool=callgrind` の命令数で変更前後を比べられます。
  `NO_ICON=1`・`NO_LABEL=1`・`NO_CURVE=1` でそれぞれを除けます。
- 描画の断片（`render::fragments`）は、図形を自分の左上、線の文字を中ほどの点を原点に書き、描くときに位置をずらします。
  動かしただけの図形・文字は同じ文字列になり、解析結果（文字の輪郭化が重い）を使い回します。
  `Renderer` は図形・線ごとに前回の SVG を覚え、図形（左上を原点にしたもの）・字体・素材、線・経路・交差のアーチが
  同じなら作り直しません。曲線はアーチがなければベジェ（`C`）のまま書きます。

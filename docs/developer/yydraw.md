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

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

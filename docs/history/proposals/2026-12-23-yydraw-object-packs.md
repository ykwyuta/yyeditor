# yyDraw 作図オブジェクト拡張案

2026-12-23 提案。業務フロー、案内図、教材、ゲームの仕様図で、役割・場所・持ち物・状態を一目で伝えられる作図オブジェクトをそろえる。基本32種と場所・食材・動物の追加36種を合わせて初回68種、段階的な拡張は222種を目安とする。既存カタログの再利用分は点数に含めない。

最初の試作では17種を「作図オブジェクト」に組み込んだ。続いて透過シート6枚から51種を切り出し、基本32種と場所・食材・動物36種の計68種を初回カタログに収録した。[作図オブジェクト一覧](../../user/yydraw.md#作図オブジェクト一覧)

ゲーム素材6点と倉庫の検品台は、輪郭から離れた半透明画素を切り出し時に除去した。PNGはすべて384 px四方で、アーケード入口とパン屋の店先は初期の測定目安とした150 KiBを上回る。

2026-12-24 追記。案内図向けに、出入口・階段・エレベーター・横断歩道を透過シート1枚から切り出し、作図オブジェクトは72種になった。

街と交通、施設の設備、食材と動物、ゲーム素材の4分野でさらに48種を追加し、作図オブジェクトは120種になった。各分野の原本は4列3行の透過シート1枚。街と交通は駐車場の輪郭を切らないよう、列の内側の境界を左から362、724、1064 pxに合わせて切り出した。

<details>
<summary>追加48点に使った透過シート4枚の生成プロンプト（組み込み画像生成）</summary>

### town-and-access

```text
Use case: stylized-concept. Produce ONE sprite sheet of exactly 12 original yyDraw drawing assets on genuine fully transparent RGBA canvas. Landscape canvas, 4 equal columns × 3 equal rows. There are exactly 12 equal square-ish cells, one independent specified object per cell. All bounds STRICTLY within the center 72% of the cell, with at least 14% completely EMPTY transparent gutter along all four edges of every cell, including the outside edge of the sheet. Place sprite centers precisely on a uniform regular grid. No cropping, touching, overflow or overlap. No backdrop, no atmosphere or glow, no fake checkerboard, no floor or stand-alone shadow, no divider, captions, lettering, brands or watermarks. The reference image applies to style only. Use the reference's refined editorial, vector-like asset style. Restrained navy, teal, ivory and amber, natural colors for plants and animals. Clean silhouettes, restrained highlights, gentle upper-left light, natural proportion and consistent three-quarter view as appropriate. Clear identity at 32 to 48 pixels, no excessive texture or decorative detail.
ROW 1, EXACTLY left to right: C1 a single curbside bus stop shelter with a slim teal awning and a little bus pictogram on the pole, no letters | C2 one muted gray ground bicycle rack with one teal everyday bicycle visibly secured beside it, no large platform | C3 one compact pedestrian signal on a short pole, upper red standing person and lower green walking person pictograms, rectangular dark casing | C4 a small isolated angled pavement tile with three parallel white parking bay outlines and one muted blue car parked inside one bay, zero text.
ROW 2, EXACTLY left to right: C1 a compact small bookstore facade with a dark indigo awning and clearly visible books in two large windows, no text | C2 a small flower shop facade, with a soft sage awning and two groups of simple flower buckets out front, no text | C3 a simple small fishmonger facade with a blue striped awning and a fish silhouette pictogram above a cold display case, no text | C4 a small street pharmacy facade, cream walls and teal trim, with a simple teal medical plus pictogram and plainly visible boxed stock, no text.
ROW 3, EXACTLY left to right: C1 a compact neighborhood cafe facade with ochre awning, a simple cup pictogram and two seats visible behind the front windows, no text | C2 one short sloped access ramp rising steadily from left to right with a simple teal handrail and a small upper landing, rendered as a clean 3/4 cutaway and with zero steps | C3 one ivory interior doorway with a muted blue door and two small simple toilet wayfinding person pictograms on a panel, no letters | C4 one public park bench made of warm wood slats, simple navy cast metal feet, open 3/4 view, no floor.
Verify the 4-by-3 layout, 12 objects, strict order, true transparent margins, and unbiased even spacing before returning one sprite sheet.
```

### workplace-equipment

```text
Use case: stylized-concept. Produce ONE sprite sheet of exactly 12 original yyDraw drawing assets on genuine fully transparent RGBA canvas. Landscape canvas, 4 equal columns × 3 equal rows. There are exactly 12 equal square-ish cells, one independent specified object per cell. All bounds STRICTLY within the center 72% of the cell, with at least 14% completely EMPTY transparent gutter along all four edges of every cell, including the outside edge of the sheet. Place sprite centers precisely on a uniform regular grid. No cropping, touching, overflow or overlap. No backdrop, no atmosphere or glow, no fake checkerboard, no floor or stand-alone shadow, no divider, captions, lettering, brands or watermarks. The reference image applies to style only. Use the reference's refined editorial, vector-like asset style. Restrained navy, teal, ivory and amber, natural colors for plants and animals. Clean silhouettes, restrained highlights, gentle upper-left light, natural proportion and consistent three-quarter view as appropriate. Clear identity at 32 to 48 pixels, no excessive texture or decorative detail.
ROW 1, EXACTLY left to right: C1 one short restaurant counter with two stools aligned in front, honey wood counter and teal upholstered seats | C2 one small physical countertop cash register with rounded till drawer, keys and a tiny blank tilted screen, dark teal, no words | C3 one small restaurant pickup service window in an isolated warm terracotta wall segment, open hatch and one small plain paper food bag on the serving ledge | C4 one medical hospital bed with wheels, rails, clean light-blue blanket and a white pillow, clear 3/4 view.
ROW 2, EXACTLY left to right: C1 compact L-shaped mint and cream nurses station with a small monitor and organized medical drawers, angled view, small blank header board, no personnel or text | C2 one unoccupied manual wheelchair, large rear wheels, navy seat and small footrests readily recognizable | C3 one school lunch cart with two stacked levels, a single large closed silver pot and bundled blue trays, no floor | C4 one compact school laboratory table with wooden top, small water tap and two simple colored sealed flasks as classroom equipment, three-quarter view.
ROW 3, EXACTLY left to right: C1 one compact school library counter with navy sides and a warm top holding a small stack of books and one plain barcode scanner, no lettering | C2 one small warehouse packing workbench carrying a kraft paper roll and a blue tape dispenser next to a half-folded carton, navy frame | C3 one unfolded, open blue collapsible plastic crate with ribbed hinged sides and simple cutout handles, 3/4 perspective | C4 one low warehouse platform weighing scale with a rectangular silver weighing pan carrying a small kraft parcel, simple upright blank digital readout, no numbers.
Verify the 4-by-3 layout, 12 objects, strict order, true transparent margins, and unbiased even spacing before returning one sprite sheet.
```

### orchard-garden-farm

```text
Use case: stylized-concept. Produce ONE sprite sheet of exactly 12 original yyDraw drawing assets on genuine fully transparent RGBA canvas. Landscape canvas, 4 equal columns × 3 equal rows. There are exactly 12 equal square-ish cells, one independent specified object per cell. All bounds STRICTLY within the center 72% of the cell, with at least 14% completely EMPTY transparent gutter along all four edges of every cell, including the outside edge of the sheet. Place sprite centers precisely on a uniform regular grid. No cropping, touching, overflow or overlap. No backdrop, no atmosphere or glow, no fake checkerboard, no floor or stand-alone shadow, no divider, captions, lettering, brands or watermarks. The reference image applies to style only. Use the reference's refined editorial, vector-like asset style. Restrained navy, teal, ivory and amber, natural colors for plants and animals. Clean silhouettes, restrained highlights, gentle upper-left light, natural proportion and consistent three-quarter view as appropriate. Clear identity at 32 to 48 pixels, no excessive texture or decorative detail.
ROW 1, EXACTLY left to right: C1 one ripe red strawberry with broad green leaves and simplified tiny seeds | C2 one small bright red triangular watermelon slice with an unmistakable green rind, three dark seeds | C3 one Japanese nashi pear, round russet skin and a small brown stem with one leaf | C4 one plump pale pink and orange peach with distinct seam, small muted green leaf.
ROW 2, EXACTLY left to right: C1 one long slightly curved dark green garden cucumber with one little circular slice alongside | C2 one golden ear of sweet corn partially wrapped in simple fresh green husks | C3 one glossy purple eggplant with an elongated round form and distinctive dark green top | C4 one squat Japanese kabocha with deep green skin, ridges and ochre stem.
ROW 3, EXACTLY left to right: C1 one natural proportion cream rabbit crouching with two ears erect and a small visible tail | C2 one natural proportion cream woolly sheep standing on four dark gray legs, friendly 3/4 view | C3 one natural proportion white domestic duck with distinctive flattened ochre beak and webbed feet, 3/4 profile | C4 one natural proportion chestnut pony standing, dark brown mane, all four hooves visible, side three-quarter view.
Verify the 4-by-3 layout, 12 objects, strict order, true transparent margins, and unbiased even spacing before returning one sprite sheet.
```

### roleplaying-items-and-cast

```text
Use case: stylized-concept. Produce ONE sprite sheet of exactly 12 original yyDraw drawing assets on genuine fully transparent RGBA canvas. Landscape canvas, 4 equal columns × 3 equal rows. There are exactly 12 equal square-ish cells, one independent specified object per cell. All bounds STRICTLY within the center 72% of the cell, with at least 14% completely EMPTY transparent gutter along all four edges of every cell, including the outside edge of the sheet. Place sprite centers precisely on a uniform regular grid. No cropping, touching, overflow or overlap. No backdrop, no atmosphere or glow, no fake checkerboard, no floor or stand-alone shadow, no divider, captions, lettering, brands or watermarks. The reference image applies to style only. Use the reference's third, storybook game row as the style reference. Original broad-shape RPG illustration with subtle cel shading, readable emerald, navy, gold and plum color accents. Give the four characters on the bottom row strictly two-head-high proportions. No effect sprites, glow, checkerboards or cast shadows. Clear identity at 32 to 48 pixels, no excessive texture or decorative detail.
ROW 1, EXACTLY left to right: C1 one clear original fantasy healing herb, a small bunch of flat olive green leaves tied with a short loose cord | C2 one dark slate rock with two large warm amber crystal facets protruding, no glow or sparkles | C3 one compact pile of rounded gold coins with simple blank centers and a single tilted front coin | C4 a square unfolded old parchment map with simple coastline outlines, tiny blue river and a dark point marker, zero letters or numbers.
ROW 2, EXACTLY left to right: C1 one small round scored bread loaf partially wrapped in a simple warm ochre cloth for a medieval traveler | C2 one original small oval bronze award medallion with a simple mountain emblem on a dark teal ribbon, no words | C3 one empty transparent clear-blue round glass potion bottle with a subtle highlight and separate small cork next to it, no liquid | C4 one small bound bundle of two warm brown short cut hardwood logs, large distinct light-colored crosscut ends, no background.
ROW 3, EXACTLY left to right: C1 one full-body original strictly two-heads-tall chibi scholar in a plum cape, round spectacles and a large open book, feet visible | C2 one full-body original strictly two-heads-tall chibi cook, ivory chef hat, blue apron and wooden spoon, both feet visible | C3 one full-body original strictly two-heads-tall chibi wandering traveler, wide muted ochre hat, blue-green cape and short bundled bedroll, boots visible | C4 one original small friendly two-head-proportion stylized fox companion, expressive head, large fluffy cinnamon tail and a small blue bandanna.
Verify the 4-by-3 layout, 12 objects, strict order, true transparent margins, and unbiased even spacing before returning one sprite sheet.
```

</details>

<details>
<summary>案内図用の透過シートの生成プロンプト（組み込み画像生成）</summary>

```text
Use case: stylized-concept. Create ONE production sprite sheet on a genuinely transparent alpha canvas, precisely 2 columns by 2 rows with four equal sized cells, one isolated original yyDraw wayfinding object per cell. Use the attached yyDraw catalogue board only as a reference for muted color, simple shape design and illustration style. The objects below are all new. Use refined editorial illustration and crisp vector-like color planes, restrained small highlights and a light from the upper left, cool navy and muted teal alongside warm ivory. Give every object at least 15% completely transparent padding inside its entire cell, including the outer edges of the sheet. Exactly these four sprites in this order. Top left: an ordinary facility entrance/exit as a compact cutaway ivory wall and a pair of visibly open teal-framed glass doors with a clear, wide passage through the middle. No person or signage. Top right: one short straight indoor staircase with five clearly staggered warm gray treads rising toward the upper right and one simple teal handrail, viewed from a front three-quarter angle, isolated from any floor or wall. Bottom left: one unmistakable elevator as a pair of CLOSED brushed-metal sliding panels in a compact warm ivory wall surround, a small dark call panel with tiny up/down arrow pictograms, no text and no numbers, a front view. Bottom right: one compact flat segment of charcoal paved street with five bold white zebra-crossing stripes across it and short muted warm-gray sidewalk ends, viewed slightly from above so the zebra pattern is obvious at 32 pixels. Use distinct silhouettes for all four; the stair treads must show different heights and the crossing is flat. Genuine alpha all around and through open portions as appropriate, no background pixels, no residual grid or checkerboard, no lettering, no watermark, no cells outlines or borders, no stand-alone shadow, no traffic signs or vehicles.
```

</details>

![業務用とゲーム用の画風を比較するコンセプト画像](2026-12-23-yydraw-object-packs-concept.png)

上段は物流担当者、掛け時計、段ボール箱、スーツケース。下段は宝箱、ポーション、二頭身の探索者と商人。画風の比較用に生成した画像で、配布候補は個別に透過素材として制作する。

## 基本の作図オブジェクト

| 分野 | 第1弾の32種 | 拡張候補（第1弾込みの目安） | 主な作図用途 |
| --- | --- | --- | --- |
| 人物・役割 | 物流担当、受付、顧客、配達員、現場作業員、案内係（6） | 医療スタッフ、講師、保守員、車いす利用者、家族、チーム、同一人物の案内・確認ポーズ（18） | 顧客導線、業務分担、設備点検、案内マニュアル |
| 時計・予定・書類 | 掛け時計、タイマー、カレンダー、クリップボード、書類トレー（5） | 砂時計、チェックリスト、予約票、伝票、書類受領・差し戻し（16） | 所要時間、締切、申請、手順書 |
| 荷物・物流・移動 | 封かん箱、開封箱、返品箱、スーツケース、運搬台車、パレット、配送車（7） | 検品済み箱、破損箱、封筒、工具ケース、買い物袋、リュック、棚、搬入口（20） | 入出荷、返品、出張、手荷物預かり |
| 施設・環境 | 受付カウンター、倉庫棚、ロッカー、案内板（4） | 入口・出口、エレベーター、会議室、店舗、机、ベンチ、樹木、橋、階段（18） | 施設案内、レイアウト、店舗動線、企画用のマップ |
| ゲームアイテム | 閉じた宝箱、開いた宝箱、ポーション、鍵、クエスト巻物（5） | 素材、鉱石、薬草、通貨、食料、地図、クエスト品、空き瓶、状態を示すマーカー（24） | インベントリ、採集・クラフト、報酬、クエスト遷移 |
| 二頭身のミニキャラクター | 探索者、商人、整備士、案内ロボット、スライム（5） | 学者、旅人、料理人、小動物、案内・調べる・手渡すなど用途の異なるポーズ（18） | NPC配置、ストーリーボード、会話・イベント設計、子ども向け説明図 |

既存の[業務・ITアイコン376種](../../user/yydraw-business-icons.md)と[イラストアイコン220種](../../user/yydraw-friendly-icons.md)には人物や業務シーンがある。新作の人物は、全身の姿勢と手持ちの道具で役割を示し、同じ図の中で並べられるようにする。箱の封かん・開封・返品や、宝箱の開閉は、同じ大きさと視点でそろえる。状態は色に加え、ふた・テープ・札の形でも読み分けられるようにする。

## 場所・食材・動物

![飲食店・病院・学校・オフィス・倉庫・商店街・果物・野菜・動物の画風見本](2026-12-23-yydraw-object-packs-venues.png)

| 分野 | 初回の36種 | 拡張候補（初回込みの目安） | 作図例 |
| --- | --- | --- | --- |
| 飲食店 | 二人席、厨房作業台、配膳トレー、注文端末（4） | カウンター席、レジ、受取口、ドリンクサーバー、冷蔵庫、手洗い台、定食、テイクアウト容器（12） | 店内案内、注文から配膳まで、テイクアウト導線 |
| 病院・クリニック | 診察台、待合ベンチ、検査室入口、薬受け渡し窓口（4） | 病床、点滴スタンド、検体トレー、血圧計、ナースステーション、車いす、リハビリ用平行棒、案内表示付き受付（12） | 受付・待合・診察・会計の案内、院内のフロアマップ |
| 学校 | 生徒用机と椅子、黒板、上履き入れ、体育用具棚（4） | 教卓、理科実験台、給食ワゴン、図書館の貸出窓口、保健室のベッド、体操マット、楽器棚、校門（12） | 教室の座席表、校内案内、給食当番、学校行事 |
| オフィス | デスク島、会議テーブル、複合機、入館ゲート（4） | 昇降デスク、集中ブース、ホワイトボード、ロッカー列、執務チェア、電話ブース、郵便受け、備品棚（12） | 来客受付、座席表、会議室配置、郵便物の流れ |
| 倉庫 | 検品台、ローラーコンベア、出荷バース、フォークリフト（4） | 梱包台、折りたたみコンテナ、搬入ゲート、計量台、棚番号札、ハンディスキャナー置き場、返品置き場、冷蔵区画（12） | 入出荷・仕分け、ピッキング経路、棚卸し |
| 町・商店街 | 八百屋の店先、パン屋の店先、アーケード入口、立て看板（4） | 本屋、花屋、魚屋、薬局、喫茶店、横断歩道、バス停、自転車置き場（12） | 店舗マップ、買い物ルート、地域イベント、ゲームの町 |
| 果物 | りんごの断面、みかん、バナナ、ぶどう（4） | いちご、梨、桃、柿、レモン、すいか、キウイ、ブルーベリー（12） | メニュー、売り場、食育、採集・回復アイテム |
| 野菜 | にんじん、トマト、キャベツ、じゃがいも（4） | たまねぎ、きゅうり、なす、ブロッコリー、ピーマン、だいこん、かぼちゃ、とうもろこし（12） | 青果売り場、献立、畑の区画、クラフト素材 |
| 動物 | 犬、猫、牛、ニワトリ（4） | うさぎ、馬、羊、豚、ヤギ、アヒル、カエル、スズメ（12） | 牧場・園内案内、生き物の分類、ペットの案内、ゲームの生息地 |

場所別のセットは、見取り図に置く設備、場面を示す小物、必要に応じて組み合わせる既存の人物・外観で構成する。机や棚、正面案内用の建物、簡略化した上面図のように、用途が異なる見え方は名前で区別する。共通のレジ・トレー・ベンチは一つの素材を複数の用途から探せるようにする。病院・学校の施設全体を示す既存アイコンや、既存のりんごも見本図で再利用する。

## 画風と素材形式

- **業務・案内用**は濃紺・青灰・暖色を軸とした簡潔な編集イラスト。小さく配置しても役割が分かる姿勢と持ち物を優先する。時計針、目盛り、状態マーカーなど、変更や色替えが必要な部分は編集できる図形やパスで作る。
- **ゲーム用**は輪郭を優先した、柔らかなセル塗りの絵本調。アイテムは共通の斜め視点でそろえ、二頭身の人物は頭身と足元の基準をそろえる。髪型・体格・衣装・小物の組み合わせで役割を見分けられるようにする。
- **施設・食材・動物**は、業務用の画風と並べやすい色・視点を基本とする。施設案内用の外観と室内の設備は、同じ図の中で視点をそろえて配置できるようにする。食材はヘタ・葉・皮などの特徴が小さくても読める形にする。動物は耳・脚・尾・体型で種類が判別できる自然な全身像を基本とする。
- **共通**で画像に文字を焼き込まず、名前と説明はyyDrawのラベルで編集できるようにする。透明余白は視覚上の中心と足元を基準に整える。線が絵から離れて見える場合は、まず余白と配置サイズを見直す。
- **配布形式**は、時計・マーカーなど形や色を変える記号にはSVG、陰影や人物表現を活かす素材には透過PNGを候補とする。生成した絵は輪郭の簡略化や縮小確認の基準にも使う。透過PNGは長辺512 px、1点150 KiB以下を初期の測定目安にして調整する。

## 使い方を確認する見本図

| 見本図 | 素材をどう使うか | 確認すること |
| --- | --- | --- |
| 倉庫の入荷・検品・返品フロー | 出荷バース、封かん箱、コンベア、物流担当と検品台、開封箱、返品箱を配置する。 | 接続線とラベルを動かせる。箱の状態を小さく並べても区別できる。 |
| 施設での手荷物預かり | 顧客、スーツケース、受付カウンター、ロッカー、案内板で受付から返却までを描く。 | 人物と設備を同じ縮尺で組み合わせられる。順路の矢印が素材に自然につながる。 |
| RPGのクエスト遷移 | 商人 → 探索者と巻物 → 鍵 → 閉じた宝箱 → 開いた宝箱とポーション。 | キャラクターとアイテムを混在させても読みやすい。同じ場所に置いた開閉差分の位置がぶれない。 |
| 飲食店の注文・配膳・持ち帰り | 注文端末、厨房作業台、配膳トレー、二人席を置き、着席・持ち帰りの経路を分ける。 | 設備の役割が読め、矢印が家具やラベルを隠さない。 |
| クリニックのフロア案内 | 受付、待合ベンチ、診察台、検査室入口、薬受け渡し窓口を置く。 | 部屋の場所と利用順を、設備と文字の両方から読める。 |
| 学校・オフィスの座席配置 | 生徒用机やデスク島を複製し、出入口・黒板・入館ゲート・会議テーブルを配置する。 | 反復する家具の縮尺と向きがそろい、座席名を編集できる。 |
| 商店街の買い物マップ | アーケード入口、パン屋、八百屋を並べ、各店舗の脇に果物や野菜を置く。 | 店の外観が小さくても区別でき、食材だけを商品一覧に使い回せる。 |
| 牧場と畑の案内 | 牛とニワトリの見学区画、にんじんとキャベツの収穫区画、ぶどうの販売所を描く。 | 動物と食材を同じ図に置いても輪郭が明瞭で、別の教材やゲーム企画にも再利用できる。 |

見本図は個々のオブジェクト、ラベル、矢印を編集できる `.yyd` にする。配置例のまとまりは既存のグループ機能で複製できるようにする。

## 試作から同梱まで

1. **17点で試作。** 基本の8モチーフと、場所・食材・動物の9分野から各1点を個別素材にする。時計はSVGで作る。生成する素材は、画風をそろえたい対象を透明背景の等間隔シートにまとめて切り出す。基本の7点は個別生成した原稿を使い、追加9点でシートからの切り出しを試す。パレットサイズで人物の道具、動物の輪郭、施設の特徴が読めるか確認する。
2. **描画経路を確認。** 基準コミット `be90366` では、取り込んだPNGを入れ子のSVGとして扱うと文書描画に現れなかった。画像1枚の埋め込み素材は描画とSVG・draw.io出力で直接参照し、色替えのフィルターを適用する。パレット、キャンバス、保存・再読込、SVG・PNG・draw.ioの出力で確認する。既存文書の埋め込みPNGも確認対象に含める。[開発者向け仕様](../../developer/yydraw.md)
3. **基本32種、場所・食材・動物36種を初回カタログに収録。** 施設内の設備と専用の小物、荷物・宝箱の状態差分、ゲーム用素材を日本語・英語の別名で検索できるよう、同梱カタログで確認する。後続の追加パックを試験配布する場合は[既存のTOML素材パック](../../user/yydraw.md)を使う。追加パックに同等の別名検索が必要なら、既存TOMLとの互換性を保ってメタデータを拡張する。
4. **使い道を確認して222種まで拡張。** 手順図で使われる状態差分、案内図の設備、クエスト図の場面を優先して足す。見本図で見分けにくいモチーフは、点数を増やす前に形・視点・余白をそろえる。パックの版を上げ、同じ名前で既存の図面が変わらないかを確認する。

### 受け入れ確認

- 24 pxのパレット、32〜48 pxの作図、128 pxの拡大で確認する。白背景と濃色背景で輪郭と透過境界を確認し、色の違いだけに頼る状態は見直す。
- 「荷物」「段ボール」「parcel」で封かん箱に、「かばん」「スーツケース」「luggage」で旅行鞄にたどり着ける構成を試す。「診察台」「examination couch」、「八百屋」「青果店」「greengrocer」、「果物」「くだもの」「fruit」、「宝箱」「chest」も確認する。
- 接続、ラベル編集、縦横比、反転、複製、`.yyd`保存・再読込、SVG・PNG・draw.ioの出力を見本図で確認する。パックの未使用素材を文書に取り込まないことと、繰り返し置いた画像の重複が抑えられることを確認する。
- 既存素材を含むパレットを開き、検索・スクロール・表示の拡大縮小を計測する。試作17点と基礎32点の見本でパックと文書のサイズを測り、画像の寸法と圧縮を調整する。コード変更時はルートの書式・Clippy・yy-drawの試験を実行し、パレットとエクスポートはWindowsでも確認する。

### 生成原本の管理

組み込み画像生成で出力した原本は `yyassets` の `ingest.py` で台帳に登録する。分類は完成素材の用途に応じて `characters`、`items`、`buildings` などを使い、作図用に切り出しや縮小をしたコピーをパックに入れる。表情差分を追加する場合は、確認済みの設定画を基準に、眉・目・頬・口元がつながった顔を一枚として生成する。同じ頭の位置と輪郭を保ち、原寸と作図サイズで並べて確認する。

<details>
<summary>コンセプト画像の生成プロンプト（組み込み画像生成）</summary>

```text
Use case: stylized-concept. Create ONE wide polished concept board for yyDraw's proposed original drawing-object library. This is a coherent art-direction comparison board, with eight distinct silhouettes only. Clean light cool-gray split canvas, upper half soft almost white blue and lower half warm neutral white; a hairline separator. Equal four columns, generous empty gutters and padding, no icons overlapping each other. No text, no letters, no logos, no titles, no frames, no UI chrome, no badges, no visible checkerboard. Top row, in this order: a full-body modern logistics coordinator holding a slate blue clipboard with a clear standing pose; a round analog wall clock with visible dark hands and simple tick marks but no numerals; a compact closed brown parcel with one wrap of blue tape; a navy wheeled hard-shell suitcase with extended handle. Top row style: refined editorial vector-like illustration, simple almost flat color planes, subtle shading to convey shape, muted navy and warm ochre accents, harmonious line weights, a restrained professional palette, shapes identifiable at 32 pixels. Objects in three-quarter view where natural, clock viewed straight on. Bottom row, in this order: an original plum-brown and worn brass treasure chest; a round blue glass potion with a cork and one visible clean glint; an original full-body 2-head-tall chibi explorer, big head and compact body, amber muffler, teal jacket, slate trousers and small boots; an original full-body 2-head-tall chibi merchant with dark curly hair, orange apron and sturdy boots, with distinct hair and silhouette. Bottom row style: sophisticated illustrative game art with soft cel shading, a restrained storybook palette, no ornate filigree, no sparks or busy visual effects, no franchise references, character poses readable at 48 pixels. Strong silhouette, optically equal size, consistent upper-left light, all objects sit visually on a common baseline within each row, avoid prominent drop shadows. Airy, art-directed comparison for a professional product proposal, crisp edges and expert color separation. This is the preview board so use the specified solid background.
```

</details>

<details>
<summary>組み込み試作の生成プロンプト（基本7点と追加9点の透過シート）</summary>

```text
[logistics-coordinator]
Use case: productivity-visual. A single isolated, centered square drawing-library asset for yyDraw. Genuine alpha transparency all around, without floor, backdrop, checkerboard, border, letters, text, branding or watermark. Clean silhouette, 12% safety margin at all edges, consistent gentle upper-left lighting and crisp edges. Deliberately simplify details to read at 32–48px. A full-body modern logistics coordinator holding a slate blue clipboard, navy work clothes, safety vest with muted warm amber trim, confidently standing, subtle friendly expression. Full shoes visible. Refined editorial vector-like illustration, restrained color planes, subtle cel shading.

[sealed-parcel]
Use case: productivity-visual. A single isolated, centered square drawing-library asset for yyDraw. Genuine alpha transparency all around, without floor, backdrop, checkerboard, border, letters, text, branding or watermark. Clean silhouette, 12% safety margin at all edges, consistent gentle upper-left lighting and crisp edges. Deliberately simplify details to read at 32–48px. A single closed ordinary kraft corrugated parcel, packed and sealed, one wrap of muted blue tape crossing the top and dropping slightly down front. Calm three-quarter view, top and two sides, refined editorial vector-like illustration, subtle cel shading.

[rolling-suitcase]
Use case: productivity-visual. A single isolated, centered square drawing-library asset for yyDraw. Genuine alpha transparency all around, without floor, backdrop, checkerboard, border, letters, text, branding or watermark. Clean silhouette, 12% safety margin at all edges, consistent gentle upper-left lighting and crisp edges. Deliberately simplify details to read at 32–48px. A navy compact hard-shell rolling suitcase with clearly extended telescopic handle and visible wheels, isolated, three-quarter front view, restrained blue with one tiny warm accent, refined professional editorial vector-like illustration, subtle cel shading.

[treasure-chest]
Use case: stylized-concept. A single isolated, centered square drawing-library asset for yyDraw. Genuine alpha transparency all around, without floor, backdrop, checkerboard, border, letters, text, branding or watermark. Clean silhouette, 12% safety margin at all edges, consistent gentle upper-left lighting and crisp edges. Deliberately simplify details to read at 32–48px. One original closed rounded fantasy treasure chest, plum-brown wood, worn brass structural bands and one large dark keyhole, compact three-quarter front view. Storybook game art, simple bold silhouette and restrained cel shading. A few big color areas, very little wood texture and no ornate details.

[blue-potion]
Use case: stylized-concept. A single isolated, centered square drawing-library asset for yyDraw. Genuine alpha transparency all around, without floor, backdrop, checkerboard, border, letters, text, branding or watermark. Clean silhouette, 12% safety margin at all edges, consistent gentle upper-left lighting and crisp edges. Deliberately simplify details to read at 32–48px. One original rounded blue potion glass bottle with a cork, cobalt contents, one clean glint. Storybook item icon, restrained cel shading, strong silhouette, slightly raised view and no props.

[chibi-explorer]
Use case: stylized-concept. A single isolated, centered square drawing-library asset for yyDraw. Genuine alpha transparency all around, without floor, backdrop, checkerboard, border, letters, text, branding or watermark. Clean silhouette, 12% safety margin at all edges, consistent gentle upper-left lighting and crisp edges. Deliberately simplify details to read at 32–48px. One original full-body two-head-tall chibi explorer, large head, compact body, brown hair and brown goggles pushed up, amber muffler, teal jacket, slate trousers, small sturdy boots. Relaxed legs and ready posture, distinct cartoony silhouette. Polished storybook illustration, softly cel shaded, no franchise references.

[chibi-merchant]
Use case: stylized-concept. A single isolated, centered square drawing-library asset for yyDraw. Genuine alpha transparency all around, without floor, backdrop, checkerboard, border, letters, text, branding or watermark. Clean silhouette, 12% safety margin at all edges, consistent gentle upper-left lighting and crisp edges. Deliberately simplify details to read at 32–48px. One original full-body two-head-tall chibi market merchant, large head, compact body, deep brown curly hair in a high puff, amber-orange apron over linen rolled sleeves and sturdy boots. Hands on hips in a gentle welcome pose. Polished storybook illustration, softly cel shaded, no franchise references.

[venues-and-nature-sheet]
Use case: stylized-concept. Generate ONE production sprite sheet on genuine fully transparent alpha canvas, a mathematically regular 3 by 3 grid, nine distinct independent sprites drawn with disciplined precision for automated equal-cell cropping. Each cell uses exactly the same width and height and each object is at geometric center inside its cell. Each object has at least 12 percent empty transparent margin on each side of ITS OWN cell. No cell dividers, background color, checkerboard, cast shadows, floor, text, letters, signage, logos, outer border or marks. Read order strictly top row left to right then middle row then bottom. Row 1: one small restaurant dining table with two chairs and simple plates, one medical clinic examination couch with a navy cushion and crisp white exam paper, one wood school desk with its single chair. Row 2: one office two-person desk cluster with monitors, one short warehouse roller conveyor with a brown parcel, one little greengrocer shop front with a blank green striped awning and display crates. Row 3: one compact bunch of purple grapes with a leaf, one whole orange carrot with its leafy top, one friendly natural-proportioned black-and-white Holstein cow with four legs visible. Each of the nine separate sprites must be complete, with no overlapping, nothing enters gutters between cells, empty margins around top and bottom row too. Consistent refined editorial illustration, simple flat color planes and restrained cel shading, muted navy, teal and ochre alongside natural produce colors. Well-defined silhouette readable at 32–48px, three-quarter view as appropriate. Square sheet, even spacing and genuine alpha transparency are essential.
```

</details>

<details>
<summary>場所・食材・動物の画風見本の生成プロンプト（組み込み画像生成）</summary>

```text
Use case: stylized-concept. Create one polished 3-by-3 illustrated concept board for yyDraw's new community, food and animal drawing objects. Use a warm ivory solid background, completely even, and a square or slightly wide 3-by-3 layout. Exactly nine cells, with generous invisible gutters, equal visual weight, no lettering, no logos, no headlines, no visible lines or cell outlines. One isolated subject in each cell, with full silhouettes and no overlap. Top row from left to right: a small restaurant two-seat table with two chairs and simple tabletop place settings, an examination couch with a navy cushion and a paper roll in the manner of a clinic, a wooden school pupil desk and chair. Middle row: a compact contemporary two-person office desk cluster with simple monitors, a warehouse roller conveyor with one taped carton, a cheerful neighborhood greengrocer storefront façade with open produce display crates and blank awning, no signage or letters. Bottom row: a compact bunch of purple grapes with a single green leaf, a fresh carrot with a small cluster of green leaves, a compact black-and-white Holstein cow standing on four natural legs seen from a near-side three-quarter view. Refined Japanese editorial illustration suitable for professional training and public wayfinding diagrams, vector-like color planes with restrained soft shading and crisp edges, navy, muted teal, warm ochre and natural accents. A consistent 3/4 view and gentle upper-left lighting, clear proportions and minimal decorative detail. Each object must remain understandable as a small drawing symbol. Keep backgrounds completely empty and avoid cast shadows outside objects. Produce an art-direction board, no UI or annotations.
```

</details>

<details>
<summary>初回カタログの追加51点に使った透過シート6枚の生成プロンプト（組み込み画像生成）</summary>

### people-and-office-tools

```text
Use case: stylized-concept. Produce exactly ONE yyDraw production sprite sheet, genuine transparent alpha canvas, 3 columns and 3 rows in a mathematically regular equal-cell grid. The icon clusters are deliberately small enough to fit within the CENTER 72% of their own cell width and height. Leave at least 14% TRANSPARENT FREE SPACE along each edge within EVERY cell, including outermost cells. Each cell contains exactly one described icon, which can be a small cluster of the specified parts, isolated and centered. All parts of each icon must fit inside their own cell. Absolutely no grid marks, colored backdrop, outlines around cells, cast shadows, text, numbers, framing, watermarks or brand marks. Refined clear editorial vector-like illustration as in the attached reference, subtle cel shading, cool navy, blue-gray, teal and warm ochre, natural colors when appropriate. Use the reference as a style reference only. Keep meaningful features readable at 24–48 pixel square and use upper-left light. Row-major placement is critical.
ROW 1, left to right: full-body receptionist in a teal cardigan with a small blank badge and a welcoming open-hand gesture, no furniture | full-body casually dressed customer carrying a single small ochre shopping tote, a relaxed standing pose | full-body parcel courier in navy cap and muted blue uniform holding one small kraft package in both hands.
ROW 2, left to right: full-body site worker standing, amber helmet and practical dark overalls | full-body guide in a smart navy jacket pointing clearly to their left with an outstretched arm | small round freestanding amber kitchen countdown dial timer with marks but no numerals.
ROW 3, left to right: compact standing desk calendar with a clean white paper page, simple unlettered mini grid and one muted orange highlighted cell | navy clipboard at a slight angle with a pale sheet, a soft amber pencil attached, and simple bullet checkmarks | one blue desktop in-tray with a simple white stack of paper, at a calm 3/4 angle.
Return one aligned production sheet, one transparent background, no dividers or decoration.
```

### parcels-and-facilities

```text
Use case: stylized-concept. Produce exactly ONE yyDraw production sprite sheet, genuine transparent alpha canvas, 3 columns and 3 rows in a mathematically regular equal-cell grid. The icon clusters are deliberately small enough to fit within the CENTER 72% of their own cell width and height. Leave at least 14% TRANSPARENT FREE SPACE along each edge within EVERY cell, including outermost cells. Each cell contains exactly one described icon, which can be a small cluster of the specified parts, isolated and centered. All parts of each icon must fit inside their own cell. Absolutely no grid marks, colored backdrop, outlines around cells, cast shadows, text, numbers, framing, watermarks or brand marks. Refined clear editorial vector-like illustration as in the attached reference, subtle cel shading, cool navy, blue-gray, teal and warm ochre, natural colors when appropriate. Use the reference as a style reference only. Keep meaningful features readable at 24–48 pixel square and use upper-left light. Row-major placement is critical.
ROW 1, left to right: one open corrugated kraft box with open flaps and an obvious empty interior, muted blue tape remnants. Same box proportions and front-right three-quarter camera as the reference sealed blue-tape package | one closed corrugated kraft package of matching shape and angle with matching blue tape, add one conspicuous off-white return label with a large, simple red U-turn arrow, icon only | one upright metal L-shaped hand truck with blue frame, dark wheels and an empty flat toe plate.
ROW 2, left to right: one wooden transport pallet from a shallow three-quarter view, warm brown slats, show the forklift entry gaps, empty | one small modern delivery van, unbranded, light slate gray with a navy panel, three-quarter front view | one compact L-shaped reception desk without staff, warm wood and muted navy base, one small monitor.
ROW 3, left to right: one industrial blue-gray three-level shelf, limited tan parcel boxes on two shelves, hollow space in the lower bay, clear outline | one compact row of three tall slate and teal metal cubby lockers with tiny vent slots, front-facing 3/4 | one freestanding indoor large navy framed directional directory on its own pole and base, off-white panel with three unmistakable arrows and NO lettering.
Return one aligned production sheet, one transparent background, no dividers or decoration.
```

### fantasy-items-and-characters

```text
Use case: stylized-concept. Produce exactly ONE yyDraw production sprite sheet, genuine transparent alpha canvas, 3 columns and 2 rows in a mathematically regular equal-cell grid. The icon clusters are deliberately small enough to fit within the CENTER 72% of their own cell width and height. Leave at least 14% TRANSPARENT FREE SPACE along each edge within EVERY cell, including outermost cells. Each cell contains exactly one described icon, which can be a small cluster of the specified parts, isolated and centered. All parts of each icon must fit inside their own cell. Absolutely no grid marks, colored backdrop, outlines around cells, cast shadows, text, numbers, framing, watermarks or brand marks. Polished storybook game illustration, broad color planes with restrained cel shading, dark plum, amber, teal, and olive; human and robot bodies exactly two heads tall. The attached sheet is a style reference, its bottom row shows the current characters and treasure chest. Keep meaningful features readable at 24–48 pixel square and use upper-left light. Row-major placement is critical.
ROW 1, left to right: original open treasure chest with warm metal banding and plum-brown wood matching the closed chest from the reference, at the same angle, lid clearly open and a few large round golden coins visible, no glitter | one antique brass fantasy door key with a round bow, tooth visibly distinct, gently diagonal, ample open negative area | one partially open parchment scroll with small restrained rolled end and a burgundy wax seal, no writing.
ROW 2, left to right: one original two-heads-tall full-body chibi mechanic with dark skin, close-cropped hair, navy coveralls, orange neckerchief, boots, holding a large silver wrench, cheerful neutral pose | one original two-heads-tall full-body chibi guide robot with rounded blue body, ivory casing, blue glass face plate with two ecru oval eyes, a tiny pointer gesture, short sturdy feet | one original friendly compact moss-green game slime, gently irregular gummy silhouette, two small oval eyes, one rounded leaf-shaped crest, appealing and simple.
Return one aligned production sheet, one transparent background, no dividers or decoration.
```

### restaurant-clinic-school

```text
Use case: stylized-concept. Produce exactly ONE yyDraw production sprite sheet, genuine transparent alpha canvas, 3 columns and 3 rows in a mathematically regular equal-cell grid. The icon clusters are deliberately small enough to fit within the CENTER 72% of their own cell width and height. Leave at least 14% TRANSPARENT FREE SPACE along each edge within EVERY cell, including outermost cells. Each cell contains exactly one described icon, which can be a small cluster of the specified parts, isolated and centered. All parts of each icon must fit inside their own cell. Absolutely no grid marks, colored backdrop, outlines around cells, cast shadows, text, numbers, framing, watermarks or brand marks. Refined clear editorial vector-like illustration as in the attached reference, subtle cel shading, cool navy, blue-gray, teal and warm ochre, natural colors when appropriate. Use the reference as a style reference only. Keep meaningful features readable at 24–48 pixel square and use upper-left light. Row-major placement is critical.
ROW 1, left to right: simple stainless-steel restaurant prep station with a single wooden board and lower shelf, three-quarter view | one navy rectangular meal tray with one plain plate and one cup, viewed from slight above | one contemporary restaurant order kiosk on narrow pedestal with a simple clean touchscreen showing unlettered abstract rectangles.
ROW 2, left to right: one two-seat hospital waiting bench with two individual sea-blue upholstered seats joined by a metal base, no people | one clinic room doorway framed by a thin cutaway of ivory wall, closed muted blue solid door with small rectangular window, tiny adjacent unlettered lab vial pictogram panel | one hospital pharmacy pickup counter and central open service window with two blank pill bottles visible on the shelf, compact cutaway front view.
ROW 3, left to right: one framed dark green classroom chalkboard with simple chalk ledge and chalk eraser, no marks on the board, near frontal view | one small open wooden school shoe cubby arrangement, eight compartments and two pairs of simple indoor slip-on shoes visible | one simple school gym equipment rack, with orange basketballs, navy and cream playground balls, and two neatly stacked teal foam mats.
Return one aligned production sheet, one transparent background, no dividers or decoration.
```

### office-warehouse-town

```text
Use case: stylized-concept. Produce exactly ONE yyDraw production sprite sheet, genuine transparent alpha canvas, 3 columns and 3 rows in a mathematically regular equal-cell grid. The icon clusters are deliberately small enough to fit within the CENTER 72% of their own cell width and height. Leave at least 14% TRANSPARENT FREE SPACE along each edge within EVERY cell, including outermost cells. Each cell contains exactly one described icon, which can be a small cluster of the specified parts, isolated and centered. All parts of each icon must fit inside their own cell. Absolutely no grid marks, colored backdrop, outlines around cells, cast shadows, text, numbers, framing, watermarks or brand marks. Refined clear editorial vector-like illustration as in the attached reference, subtle cel shading, cool navy, blue-gray, teal and warm ochre, natural colors when appropriate. Use the reference as a style reference only. Keep meaningful features readable at 24–48 pixel square and use upper-left light. Row-major placement is critical.
ROW 1, left to right: one contemporary oval office conference table with four plain blue chairs, warm wood top, slight 3/4 view | one compact office multifunction copier with sheet feeder, two stacked paper drawers, plain front, light warm gray and slate | one slim modern office entrance speed gate, two waist-high navy posts with two transparent glass gates, visible small plain card reader.
ROW 2, left to right: one warehouse inspection bench, blue frame with wood counter, small taped parcel and a scanner in a dock, viewed from front 3/4 | one independent loading dock doorway as a compact slab of warehouse wall, one gray roll-up door, bumpers, short raised dock ledge and yellow painted edge, no vehicle | one ordinary compact muted yellow industrial forklift with visibly broad mast and fork blades low, three-quarter view, no driver and no logo.
ROW 3, left to right: one small welcoming bakery shopfront, cream wall, a muted terracotta striped awning, a simple loaf icon with no words above the door, visible bread in window | one crisp compact frontal entrance arch of a covered neighborhood shopping arcade, curved turquoise canopy and two warm ivory supports, a blank little fascia and see-through inner arch | one small dark freestanding wooden A-frame chalkboard pavement sign standing at a three-quarter angle, blank board and no letters.
Return one aligned production sheet, one transparent background, no dividers or decoration.
```

### fruit-vegetables-animals

```text
Use case: stylized-concept. Produce exactly ONE yyDraw production sprite sheet, genuine transparent alpha canvas, 3 columns and 3 rows in a mathematically regular equal-cell grid. The icon clusters are deliberately small enough to fit within the CENTER 72% of their own cell width and height. Leave at least 14% TRANSPARENT FREE SPACE along each edge within EVERY cell, including outermost cells. Each cell contains exactly one described icon, which can be a small cluster of the specified parts, isolated and centered. All parts of each icon must fit inside their own cell. Absolutely no grid marks, colored backdrop, outlines around cells, cast shadows, text, numbers, framing, watermarks or brand marks. Refined clear editorial vector-like illustration as in the attached reference, subtle cel shading, cool navy, blue-gray, teal and warm ochre, natural colors when appropriate. Use the reference as a style reference only. Keep meaningful features readable at 24–48 pixel square and use upper-left light. Row-major placement is critical.
ROW 1, left to right: one red apple half standing with the cut face in view, creamy flesh, clear centered brown pips and a slice of peel | one single round bright orange mandarin and its leaf, peel dimpled very subtly | one small bunch of three unmistakable gently curved warm yellow bananas.
ROW 2, left to right: one bright red garden tomato, green star-shaped top and a restrained highlight | one compact pale-green round cabbage head with distinctive overlapping folded leaves, no other produce | one rounded brown unpeeled potato with two tiny shallow eyes and simplified patches of ochre, no other produce.
ROW 3, left to right: one full-body natural-proportioned Shiba Inu dog with ochre and cream fur, four feet showing and a curled tail, standing at 3/4 | one full-body natural-proportioned ginger tabby cat sitting with tail wrapped gently toward front, nose and two ears clearly visible | one full-body natural-proportioned white hen in profile, red comb, ochre feet, and clear short tail silhouette.
Return one aligned production sheet, one transparent background, no dividers or decoration.
```

</details>

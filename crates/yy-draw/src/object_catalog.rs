//! Original drawing objects, stored as separate PNG or SVG artwork.
use super::Entry;

fn entry(category: &str, name: &str, keywords: &str, file: &str, svg: String) -> Entry {
    Entry {
        vendor: "作図オブジェクト".into(),
        category: category.into(),
        name: name.into(),
        keywords: keywords.into(),
        source: "yydraw:object-icons/v1".into(),
        file: file.into(),
        svg,
    }
}

pub(super) fn entries() -> Vec<Entry> {
    macro_rules! png {
        ($category:literal, $name:literal, $keywords:literal, $file:literal) => {
            entry(
                $category,
                $name,
                $keywords,
                concat!($file, ".png"),
                crate::render::png_asset_svg(
                    include_bytes!(concat!("../assets/objects/", $file, ".png")),
                    384,
                    384,
                ),
            )
        };
    }
    vec![
        png!(
            "人物・役割",
            "物流担当者",
            "物流 人物 担当者 倉庫 clipboard coordinator logistics",
            "logistics-coordinator"
        ),
        entry(
            "時計・予定",
            "掛け時計",
            "アナログ 時計 掛時計 時間 wall clock analog",
            "wall-clock.svg",
            include_str!("../assets/objects/wall-clock.svg").into(),
        ),
        png!(
            "荷物・移動",
            "封かん箱",
            "荷物 段ボール 梱包 封函 配送 parcel cardboard package",
            "sealed-parcel"
        ),
        png!(
            "荷物・移動",
            "スーツケース",
            "荷物 かばん 旅行鞄 キャリーケース luggage rolling suitcase",
            "rolling-suitcase"
        ),
        png!(
            "飲食店",
            "二人席",
            "席 飲食店 レストラン カフェ テーブル restaurant dining table",
            "restaurant-table"
        ),
        png!(
            "病院・クリニック",
            "診察台",
            "病院 診療所 クリニック 診察室 examination couch hospital",
            "examination-couch"
        ),
        png!(
            "学校",
            "生徒用机と椅子",
            "学校 教室 学習机 椅子 座席 school student desk classroom",
            "school-desk"
        ),
        png!(
            "オフィス",
            "デスク島",
            "オフィス 事務所 机 座席配置 office desks workstation",
            "office-desks"
        ),
        png!(
            "倉庫",
            "ローラーコンベア",
            "倉庫 搬送 仕分け コンベヤ 荷物 roller conveyor warehouse",
            "roller-conveyor"
        ),
        png!(
            "町・商店街",
            "八百屋の店先",
            "八百屋 青果店 商店街 外観 店舗 greengrocer storefront",
            "greengrocer"
        ),
        png!(
            "果物",
            "ぶどう",
            "果物 くだもの フルーツ 葡萄 fruit grapes",
            "grapes"
        ),
        png!(
            "野菜",
            "にんじん",
            "野菜 人参 食材 根菜 vegetable carrot",
            "carrot"
        ),
        png!(
            "動物",
            "牛",
            "動物 ウシ 乳牛 牧場 ホルスタイン cow cattle animal",
            "cow"
        ),
        png!(
            "ゲームアイテム",
            "閉じた宝箱",
            "宝箱 報酬 ゲーム アイテム chest treasure loot",
            "treasure-chest"
        ),
        png!(
            "ゲームアイテム",
            "青いポーション",
            "ポーション ゲーム アイテム びん 薬 potion flask bottle",
            "blue-potion"
        ),
        png!(
            "二頭身キャラクター",
            "探索者",
            "人物 二頭身 2頭身 ミニキャラ ゲーム 冒険者 explorer chibi",
            "chibi-explorer"
        ),
        png!(
            "二頭身キャラクター",
            "商人",
            "人物 二頭身 2頭身 ミニキャラ ゲーム 店主 merchant chibi",
            "chibi-merchant"
        ),
        png!(
            "人物・役割",
            "受付担当者",
            "人物 受付窓口 案内 フロント receptionist reception front desk",
            "receptionist"
        ),
        png!(
            "人物・役割",
            "顧客",
            "人物 来客 お客様 利用者 接客 customer client visitor",
            "customer"
        ),
        png!(
            "人物・役割",
            "配達員",
            "人物 宅配 配送 荷物 配達 宅配員 courier delivery driver",
            "courier"
        ),
        png!(
            "人物・役割",
            "現場作業員",
            "人物 現場 施設 工事 作業員 ヘルメット worker technician hardhat",
            "site-worker"
        ),
        png!(
            "人物・役割",
            "案内係",
            "人物 案内 誘導 スタッフ 施設 案内員 guide attendant usher",
            "guide"
        ),
        png!(
            "時計・予定",
            "タイマー",
            "時間 計測 残り時間 キッチンタイマー timer countdown stopwatch",
            "timer"
        ),
        png!(
            "時計・予定",
            "カレンダー",
            "日付 予定 スケジュール 卓上カレンダー calendar schedule date",
            "calendar"
        ),
        png!(
            "時計・予定",
            "クリップボード",
            "記録 板 チェックリスト 書類 バインダー clipboard checklist",
            "clipboard"
        ),
        png!(
            "時計・予定",
            "書類トレー",
            "書類 仕分け ファイル 受け皿 document paper tray inbox",
            "document-tray"
        ),
        png!(
            "荷物・移動",
            "開封箱",
            "荷物 開封 段ボール 箱 梱包 parcel cardboard open box",
            "open-parcel"
        ),
        png!(
            "荷物・移動",
            "返品箱",
            "荷物 返品 返送 段ボール 箱 return parcel cardboard package",
            "return-parcel"
        ),
        png!(
            "荷物・移動",
            "運搬台車",
            "荷物 台車 運搬 物流 倉庫 hand trolley hand truck dolly",
            "hand-trolley"
        ),
        png!(
            "荷物・移動",
            "パレット",
            "荷物 台板 木製パレット 物流 倉庫 pallet skid warehouse",
            "pallet"
        ),
        png!(
            "荷物・移動",
            "配送車",
            "荷物 トラック 宅配 バン 配送 delivery van truck vehicle",
            "delivery-van"
        ),
        png!(
            "施設・環境",
            "受付カウンター",
            "受付 窓口 施設フロント 案内 reception front desk counter",
            "reception-counter"
        ),
        png!(
            "施設・環境",
            "倉庫棚",
            "倉庫 保管 棚 ラック 物流 warehouse shelving rack storage",
            "warehouse-shelf"
        ),
        png!(
            "施設・環境",
            "ロッカー",
            "更衣室 保管 収納 荷物 ロッカールーム locker storage cabinet",
            "locker"
        ),
        png!(
            "施設・環境",
            "案内板",
            "案内 標識 誘導 看板 情報 施設 wayfinding sign board information",
            "wayfinding-sign"
        ),
        png!(
            "ゲームアイテム",
            "開いた宝箱",
            "宝箱 開封 報酬 ゲーム アイテム treasure open chest loot",
            "open-treasure-chest"
        ),
        png!(
            "ゲームアイテム",
            "鍵",
            "ゲーム アイテム 開錠 カギ 宝箱 ダンジョン key lock quest",
            "quest-key"
        ),
        png!(
            "ゲームアイテム",
            "クエスト巻物",
            "ゲーム アイテム 巻物 依頼 地図 クエスト quest scroll parchment",
            "quest-scroll"
        ),
        png!(
            "二頭身キャラクター",
            "整備士",
            "人物 二頭身 2頭身 ミニキャラ ゲーム メカニック mechanic chibi wrench",
            "chibi-mechanic"
        ),
        png!(
            "二頭身キャラクター",
            "案内ロボット",
            "二頭身 2頭身 ミニキャラ ゲーム ロボット ガイド robot guide chibi",
            "chibi-guide-robot"
        ),
        png!(
            "二頭身キャラクター",
            "スライム",
            "ミニキャラ ゲーム モンスター 生き物 slime monster chibi creature",
            "chibi-slime"
        ),
        png!(
            "飲食店",
            "厨房作業台",
            "飲食店 厨房 調理台 キッチン 台所 kitchen prep table worktop",
            "kitchen-prep-table"
        ),
        png!(
            "飲食店",
            "配膳トレー",
            "飲食店 給食 配膳 料理 お盆 トレイ serving tray meal cafeteria",
            "serving-tray"
        ),
        png!(
            "飲食店",
            "注文端末",
            "飲食店 注文 タッチパネル 券売機 セルフオーダー order kiosk terminal restaurant",
            "order-kiosk"
        ),
        png!(
            "病院・クリニック",
            "待合ベンチ",
            "病院 クリニック 待合室 ベンチ 長椅子 waiting room bench seating",
            "waiting-bench"
        ),
        png!(
            "病院・クリニック",
            "検査室入口",
            "病院 クリニック 検査室 ドア 入口 examination room lab doorway",
            "exam-room-door"
        ),
        png!(
            "病院・クリニック",
            "薬受け渡し窓口",
            "病院 薬局 調剤 薬 受け取り 窓口 pharmacy prescription dispensing window",
            "pharmacy-window"
        ),
        png!(
            "学校",
            "黒板",
            "学校 教室 授業 板書 チョーク blackboard chalkboard classroom",
            "school-blackboard"
        ),
        png!(
            "学校",
            "上履き入れ",
            "学校 玄関 靴箱 下駄箱 靴入れ school shoe cubbies locker",
            "school-shoe-cubbies"
        ),
        png!(
            "学校",
            "体育用具棚",
            "学校 体育 体育館 ボール 用具 収納 gym equipment rack school",
            "gym-equipment-rack"
        ),
        png!(
            "オフィス",
            "会議テーブル",
            "オフィス 会議室 打ち合わせ 会議机 meeting conference table",
            "conference-table"
        ),
        png!(
            "オフィス",
            "複合機",
            "オフィス コピー機 プリンター 印刷 スキャン copier multifunction printer office",
            "office-copier"
        ),
        png!(
            "オフィス",
            "入館ゲート",
            "オフィス 入退館 受付 入場 ゲート 入退室 access gate office card reader",
            "access-gate"
        ),
        png!(
            "倉庫",
            "検品台",
            "倉庫 検品 作業台 物流 入荷 確認 warehouse inspection bench quality check",
            "inspection-bench"
        ),
        png!(
            "倉庫",
            "出荷バース",
            "倉庫 出荷 搬入 搬出口 ドック 積み込み loading dock shipping bay warehouse",
            "loading-dock"
        ),
        png!(
            "倉庫",
            "フォークリフト",
            "倉庫 荷役 パレット 運搬 車両 forklift loader warehouse",
            "forklift"
        ),
        png!(
            "町・商店街",
            "パン屋の店先",
            "パン ベーカリー 商店街 店舗 外観 bakery storefront bread shop",
            "bakery-storefront"
        ),
        png!(
            "町・商店街",
            "アーケード入口",
            "町 商店街 アーケード 通り 入口 屋根 shopping arcade entrance covered street",
            "arcade-entrance"
        ),
        png!(
            "町・商店街",
            "立て看板",
            "町 商店街 店先 黒板 看板 メニュー A型看板 sidewalk sign a-frame sandwich board",
            "sidewalk-sign"
        ),
        png!(
            "果物",
            "りんごの断面",
            "果物 くだもの 林檎 フルーツ apple sliced cut fruit",
            "apple-half"
        ),
        png!(
            "果物",
            "みかん",
            "果物 くだもの ミカン 蜜柑 柑橘 orange mandarin tangerine fruit",
            "mandarin"
        ),
        png!(
            "果物",
            "バナナ",
            "果物 くだもの フルーツ banana fruit",
            "banana"
        ),
        png!(
            "野菜",
            "トマト",
            "野菜 食材 とまと 畑 tomato vegetable produce",
            "tomato"
        ),
        png!(
            "野菜",
            "キャベツ",
            "野菜 食材 甘藍 きゃべつ cabbage vegetable produce",
            "cabbage"
        ),
        png!(
            "野菜",
            "じゃがいも",
            "野菜 食材 馬鈴薯 ジャガイモ 芋 potato vegetable produce",
            "potato"
        ),
        png!(
            "動物",
            "犬",
            "動物 いぬ イヌ ペット 柴犬 dog shiba animal pet",
            "dog"
        ),
        png!(
            "動物",
            "猫",
            "動物 ねこ ネコ ペット 茶トラ cat tabby animal pet",
            "cat"
        ),
        png!(
            "動物",
            "ニワトリ",
            "動物 にわとり 鶏 牧場 家畜 chicken hen poultry animal",
            "chicken"
        ),
        png!(
            "施設・環境",
            "出入口",
            "施設 入口 出口 出入り口 玄関 ドア entrance exit doorway access",
            "entrance-exit"
        ),
        png!(
            "施設・環境",
            "階段",
            "施設 段差 手すり 上り 下り stairs staircase steps stairway",
            "staircase"
        ),
        png!(
            "施設・環境",
            "エレベーター",
            "施設 エレベータ 昇降機 階移動 elevator lift",
            "elevator"
        ),
        png!(
            "町・商店街",
            "横断歩道",
            "町 道路 歩行者 渡る 交差点 crosswalk pedestrian crossing zebra crossing",
            "pedestrian-crossing"
        ),
        png!(
            "町・商店街",
            "バス停",
            "町 バス 停留所 交通 路線バス バス乗り場 bus stop transit",
            "bus-stop"
        ),
        png!(
            "町・商店街",
            "自転車置き場",
            "町 自転車 駐輪場 駐輪 bike bicycle rack parking",
            "bike-rack"
        ),
        png!(
            "町・商店街",
            "歩行者用信号",
            "町 信号 歩行者 交差点 横断歩道 pedestrian signal traffic light crossing",
            "pedestrian-signal"
        ),
        png!(
            "町・商店街",
            "駐車場",
            "町 車 駐車 パーキング 駐車区画 parking car lot",
            "parking-lot"
        ),
        png!(
            "町・商店街",
            "本屋の店先",
            "町 商店街 本屋 書店 店舗 外観 bookstore bookshop storefront",
            "bookshop-storefront"
        ),
        png!(
            "町・商店街",
            "花屋の店先",
            "町 商店街 花屋 生花 店舗 外観 florist flower shop storefront",
            "florist-storefront"
        ),
        png!(
            "町・商店街",
            "魚屋の店先",
            "町 商店街 魚屋 鮮魚店 店舗 外観 fishmonger fish shop storefront",
            "fish-shop-storefront"
        ),
        png!(
            "町・商店街",
            "薬局の店先",
            "町 商店街 薬局 調剤 ドラッグストア 店舗 外観 pharmacy drugstore storefront",
            "pharmacy-storefront"
        ),
        png!(
            "町・商店街",
            "喫茶店の店先",
            "町 商店街 喫茶店 カフェ 店舗 外観 cafe coffee shop storefront",
            "cafe-storefront"
        ),
        png!(
            "施設・環境",
            "スロープ",
            "施設 車いす 段差 バリアフリー 斜路 ramp wheelchair accessible slope",
            "access-ramp"
        ),
        png!(
            "施設・環境",
            "トイレ入口",
            "施設 トイレ お手洗い 化粧室 便所 restroom toilet bathroom entrance",
            "restroom-entrance"
        ),
        png!(
            "施設・環境",
            "屋外ベンチ",
            "施設 町 公園 休憩 長椅子 屋外 outdoor park bench seat",
            "park-bench"
        ),
        png!(
            "飲食店",
            "カウンター席",
            "飲食店 カウンター テーブル 椅子 バー レストラン counter seats bar stools",
            "counter-seating"
        ),
        png!(
            "飲食店",
            "レジ",
            "飲食店 店舗 会計 精算 販売 キャッシュレジ cash register checkout POS",
            "cash-register"
        ),
        png!(
            "飲食店",
            "テイクアウト受取口",
            "飲食店 持ち帰り 受け取り 窓口 テイクアウト takeout pickup window",
            "takeout-window"
        ),
        png!(
            "病院・クリニック",
            "病床",
            "病院 クリニック 病室 ベッド 入院 hospital bed inpatient",
            "hospital-bed"
        ),
        png!(
            "病院・クリニック",
            "ナースステーション",
            "病院 看護 看護師 詰所 ステーション nurses nursing station hospital",
            "nursing-station"
        ),
        png!(
            "病院・クリニック",
            "車いす",
            "病院 車椅子 車イス バリアフリー 移動補助 wheelchair mobility",
            "wheelchair"
        ),
        png!(
            "学校",
            "給食ワゴン",
            "学校 給食 ワゴン 配膳 カート cafeteria lunch cart school",
            "school-lunch-cart"
        ),
        png!(
            "学校",
            "理科実験台",
            "学校 理科 実験室 実験机 科学 化学 science lab bench school",
            "science-lab-bench"
        ),
        png!(
            "学校",
            "図書館の貸出窓口",
            "学校 図書館 本 貸出 カウンター library circulation checkout",
            "library-circulation-desk"
        ),
        png!(
            "倉庫",
            "梱包台",
            "倉庫 梱包 包装 作業台 荷物 packing station packing table warehouse",
            "packing-table"
        ),
        png!(
            "倉庫",
            "折りたたみコンテナ",
            "倉庫 コンテナ 折り畳み ケース 樹脂 箱 folding crate collapsible container warehouse",
            "folding-crate"
        ),
        png!(
            "倉庫",
            "計量台",
            "倉庫 重量 はかり 秤 物流 体重計 scale weighing platform warehouse",
            "parcel-scale"
        ),
        png!(
            "果物",
            "いちご",
            "果物 くだもの 苺 イチゴ strawberry fruit",
            "strawberry"
        ),
        png!(
            "果物",
            "すいか",
            "果物 くだもの 西瓜 スイカ watermelon fruit",
            "watermelon"
        ),
        png!(
            "果物",
            "梨",
            "果物 くだもの なし ナシ 梨 pear fruit",
            "pear"
        ),
        png!("果物", "桃", "果物 くだもの もも モモ peach fruit", "peach"),
        png!(
            "野菜",
            "きゅうり",
            "野菜 胡瓜 キュウリ 食材 cucumber vegetable produce",
            "cucumber"
        ),
        png!(
            "野菜",
            "とうもろこし",
            "野菜 コーン トウモロコシ 玉蜀黍 corn maize vegetable",
            "corn"
        ),
        png!(
            "野菜",
            "なす",
            "野菜 茄子 ナス 食材 eggplant aubergine vegetable",
            "eggplant"
        ),
        png!(
            "野菜",
            "かぼちゃ",
            "野菜 カボチャ 南瓜 食材 pumpkin squash vegetable",
            "pumpkin"
        ),
        png!(
            "動物",
            "うさぎ",
            "動物 兎 ウサギ 小動物 rabbit bunny pet animal",
            "rabbit"
        ),
        png!(
            "動物",
            "羊",
            "動物 ひつじ ヒツジ 家畜 牧場 sheep lamb farm animal",
            "sheep"
        ),
        png!(
            "動物",
            "アヒル",
            "動物 あひる 家禽 牧場 duck farm animal",
            "duck"
        ),
        png!(
            "動物",
            "馬",
            "動物 うま ウマ 家畜 牧場 horse pony farm animal",
            "horse"
        ),
        png!(
            "ゲームアイテム",
            "薬草",
            "ゲーム アイテム 採集 回復 ハーブ 素材 herb healing plant RPG",
            "healing-herb"
        ),
        png!(
            "ゲームアイテム",
            "鉱石",
            "ゲーム アイテム 採掘 石 採集 クラフト ore mineral crystal RPG",
            "ore-chunk"
        ),
        png!(
            "ゲームアイテム",
            "コイン",
            "ゲーム アイテム 通貨 金貨 ゴールド お金 coin currency gold loot",
            "gold-coins"
        ),
        png!(
            "ゲームアイテム",
            "冒険地図",
            "ゲーム アイテム 地図 マップ 冒険 探索 adventure map treasure parchment",
            "adventure-map"
        ),
        png!(
            "ゲームアイテム",
            "携帯食",
            "ゲーム アイテム 食べ物 食料 パン 遠征 配給 ration travel food bread RPG",
            "trail-ration"
        ),
        png!(
            "ゲームアイテム",
            "クエストのメダル",
            "ゲーム アイテム 報酬 クエスト品 メダル 証 quest medal keepsake token",
            "quest-medal"
        ),
        png!(
            "ゲームアイテム",
            "空き瓶",
            "ゲーム アイテム びん 瓶 ガラス ポーション flask empty glass bottle",
            "empty-flask"
        ),
        png!(
            "ゲームアイテム",
            "木材",
            "ゲーム アイテム 採集 クラフト 木 製材 素材 lumber wood logs crafting",
            "crafting-wood"
        ),
        png!(
            "二頭身キャラクター",
            "学者",
            "人物 二頭身 ミニキャラ ゲーム 研究者 学者 scholar researcher chibi",
            "chibi-scholar"
        ),
        png!(
            "二頭身キャラクター",
            "料理人",
            "人物 二頭身 ミニキャラ ゲーム シェフ コック chef cook chibi",
            "chibi-cook"
        ),
        png!(
            "二頭身キャラクター",
            "旅人",
            "人物 二頭身 ミニキャラ ゲーム 旅 旅行 traveler wanderer chibi",
            "chibi-traveler"
        ),
        png!(
            "二頭身キャラクター",
            "キツネの相棒",
            "動物 二頭身 ミニキャラ ゲーム きつね キツネ 仲間 fox companion chibi",
            "chibi-fox-companion"
        ),
    ]
}

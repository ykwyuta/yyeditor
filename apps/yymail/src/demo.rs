//! A local mailbox for exploring yymail without credentials or network access.

use crate::{Folder, Message, MessageKey, Page, Summary};

struct Item {
    from: &'static str,
    address: &'static str,
    subject: &'static str,
    date: &'static str,
    body: &'static str,
    unread: bool,
    folder: &'static str,
}

const ITEMS: &[Item] = &[
    Item {
        from: "田中 葵",
        address: "aoi@example.test",
        subject: "月曜のレビュー資料を共有します",
        date: "2026-12-28 09:20",
        unread: true,
        folder: "inbox",
        body: "チームのみなさま\n\n月曜のレビューでは、次のリリースに向けた確認項目を整理します。\n前回から変更があった項目は、当日までに一覧へ追記してください。\n\n議題\n・受信トレイの操作確認\n・問い合わせ窓口の引き継ぎ\n・配布前のチェック\n\nよろしくお願いします。\n田中",
    },
    Item {
        from: "進行管理",
        address: "schedule@example.test",
        subject: "今週の作業予定",
        date: "2026-12-28 08:10",
        unread: true,
        folder: "inbox",
        body: "今週は水曜の午後に定例を行います。参加できない場合は、火曜までに進捗を共有してください。\n\n次回の確認項目は議事録に追記します。",
    },
    Item {
        from: "佐藤 海",
        address: "kai@example.test",
        subject: "年末年始の窓口について",
        date: "2026-12-25 17:45",
        unread: false,
        folder: "inbox",
        body: "年末年始の窓口は 12 月 29 日から 1 月 3 日まで休止します。通常の対応は 1 月 4 日に再開します。",
    },
    Item {
        from: "高橋 凛",
        address: "rin@example.test",
        subject: "サンプルデータの確認が完了しました",
        date: "2026-12-25 14:05",
        unread: false,
        folder: "inbox",
        body: "日本語の件名、大きな添付ファイル、未読・既読の切り替えを確認しました。次回はフォルダーが多いアカウントを試します。",
    },
    Item {
        from: "自分",
        address: "me@example.test",
        subject: "配布日の候補をまとめました",
        date: "2026-12-24 12:40",
        unread: false,
        folder: "sent",
        body: "配布日の候補をカレンダーに追記しました。都合の悪い日があればお知らせください。",
    },
];

pub fn folders() -> Vec<Folder> {
    [
        ("inbox", "受信トレイ"),
        ("sent", "送信済み"),
        ("archive", "アーカイブ"),
    ]
    .map(|(id, name)| Folder {
        id: id.into(),
        name: name.into(),
    })
    .into()
}

pub fn list(folder: &str, query: &str) -> Page {
    let query = query.trim().to_lowercase();
    let messages = ITEMS
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            item.folder == folder
                && [item.subject, item.from, item.body]
                    .into_iter()
                    .any(|field| field.to_lowercase().contains(&query))
        })
        .map(|(i, item)| Summary {
            key: MessageKey {
                id: i.to_string(),
                folder: folder.into(),
                mailbox_version: None,
            },
            subject: item.subject.into(),
            from: item.from.into(),
            date: item.date.into(),
            unread: item.unread,
            received_millis: None,
        })
        .collect();
    Page {
        messages,
        next: None,
    }
}

pub fn read(key: &MessageKey) -> Option<Message> {
    let item = ITEMS.get(key.id.parse::<usize>().ok()?)?;
    Some(Message {
        subject: item.subject.into(),
        from: format!("{} <{}>", item.from, item.address),
        reply_to: item.address.into(),
        to: "me@example.test".into(),
        date: item.date.into(),
        body: item.body.into(),
        attachments: Vec::new(),
        message_id: None,
        thread_id: None,
    })
}

use crate::{
    Attachment, Draft, Error, MAX_MESSAGE_BYTES, MAX_SEND_ATTACHMENT_BYTES, Message, Result,
};
use lettre::message::{Mailbox, MultiPart, SinglePart, header::ContentType};
use mail_parser::{Address, MessageParser, MimeHeaders};

pub fn address_list(addresses: Option<&Address<'_>>) -> String {
    addresses
        .into_iter()
        .flat_map(Address::iter)
        .map(|address| match (address.name(), address.address()) {
            (Some(name), Some(email)) if name != email => format!("{name} <{email}>"),
            (_, Some(email)) => email.to_string(),
            (Some(name), _) => name.to_string(),
            _ => String::new(),
        })
        .filter(|address| !address.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn parse(raw: &[u8], thread_id: Option<String>) -> Result<Message> {
    if raw.len() > MAX_MESSAGE_BYTES {
        return Err(Error::Message(
            "このメッセージは最大サイズ（32 MB）を超えています。".into(),
        ));
    }
    let message = MessageParser::default().parse(raw).ok_or(Error::Response)?;
    let attachments = message
        .attachments()
        .enumerate()
        .map(|(i, part)| Attachment {
            name: part
                .attachment_name()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("attachment-{}", i + 1)),
            data: part.contents().to_vec(),
        })
        .collect();
    let reply_to = message
        .reply_to()
        .and_then(Address::first)
        .or_else(|| message.from().and_then(Address::first))
        .and_then(mail_parser::Addr::address)
        .unwrap_or_default()
        .to_owned();
    Ok(Message {
        subject: message.subject().unwrap_or_default().to_owned(),
        from: address_list(message.from()),
        reply_to,
        to: address_list(message.to()),
        date: message
            .date()
            .map(|date| date.to_rfc3339())
            .unwrap_or_default(),
        body: message
            .body_text(0)
            .map(|body| body.into_owned())
            .unwrap_or_default(),
        attachments,
        message_id: message.message_id().map(str::to_owned),
        thread_id,
    })
}

fn recipients(input: &str) -> Result<lettre::message::Mailboxes> {
    input
        .replace(';', ",")
        .parse()
        .map_err(|_| Error::Message("宛先のメールアドレスを確認してください。".into()))
}

pub fn validate_address(input: &str) -> Result<()> {
    input
        .parse::<lettre::Address>()
        .map(|_| ())
        .map_err(|_| Error::Message("メールアドレスを確認してください。".into()))
}

pub fn compose(from: &str, draft: &Draft) -> Result<lettre::Message> {
    if draft.to.trim().is_empty() || draft.subject.contains(['\r', '\n', '\0']) {
        return Err(Error::Message(
            "宛先を入力し、件名を一行で指定してください。".into(),
        ));
    }
    if draft
        .attachments
        .iter()
        .map(|a| a.data.len())
        .sum::<usize>()
        > MAX_SEND_ATTACHMENT_BYTES
    {
        return Err(Error::Message(
            "添付ファイルは合計 2 MB 以下にしてください。".into(),
        ));
    }
    let sender = from
        .parse::<Mailbox>()
        .map_err(|_| Error::Message("差出人のメールアドレスが無効です。".into()))?;
    let mut builder = lettre::Message::builder()
        .from(sender)
        .date_now()
        .message_id(None)
        .subject(&draft.subject);
    for to in recipients(&draft.to)? {
        builder = builder.to(to);
    }
    if !draft.cc.trim().is_empty() {
        for cc in recipients(&draft.cc)? {
            builder = builder.cc(cc);
        }
    }
    if let Some(id) = &draft.in_reply_to {
        let id = id.trim_matches(['<', '>']);
        if !id.is_empty() && !id.contains(['\r', '\n', '<', '>', '\0']) {
            builder = builder
                .in_reply_to(format!("<{id}>"))
                .references(format!("<{id}>"));
        }
    }
    let body = SinglePart::plain(draft.body.clone());
    let result = if draft.attachments.is_empty() {
        builder.singlepart(body)
    } else {
        let mut contents = MultiPart::mixed().singlepart(body);
        for file in &draft.attachments {
            if file.name.contains(['\r', '\n', '\0']) {
                return Err(Error::Message(
                    "添付ファイル名に無効な文字があります。".into(),
                ));
            }
            contents =
                contents.singlepart(lettre::message::Attachment::new(file.name.clone()).body(
                    file.data.clone(),
                    ContentType::parse("application/octet-stream").expect("static MIME type"),
                ));
        }
        builder.multipart(contents)
    };
    result.map_err(|_| {
        Error::Message(
            "メッセージを作成できませんでした。宛先と添付ファイルを確認してください。".into(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_text_and_binary_attachments_round_trip() {
        let draft = Draft {
            to: "you@example.test, another@example.test".into(),
            cc: "cc@example.test".into(),
            subject: "資料の確認".into(),
            body: "添付資料をご覧ください。".into(),
            attachments: vec![Attachment {
                name: "台帳.txt".into(),
                data: vec![0, 1, 127, 255],
            }],
            in_reply_to: Some("previous@example.test".into()),
            ..Draft::default()
        };
        let raw = compose("me@example.test", &draft).unwrap().formatted();
        let result = parse(&raw, None).unwrap();
        assert_eq!(result.subject, draft.subject);
        assert_eq!(result.body.trim(), draft.body);
        assert_eq!(result.attachments[0].data, draft.attachments[0].data);
        assert_eq!(result.attachments[0].name, draft.attachments[0].name);
        assert_eq!(result.reply_to, "me@example.test");
        assert!(
            String::from_utf8(raw)
                .unwrap()
                .contains("In-Reply-To: <previous@example.test>")
        );
    }

    #[test]
    fn html_only_mail_becomes_plain_text() {
        let raw = b"From: me@example.test\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Hello <b>world</b></p><img src='https://example.test/pixel'>";
        let message = parse(raw, None).unwrap();
        assert!(message.body.contains("Hello world"));
    }

    #[test]
    fn older_japanese_mail_is_decoded_by_its_declared_charset() {
        let raw = b"From: me@example.test\r\nContent-Type: text/plain; charset=Shift_JIS\r\n\r\n\x93\xfa\x96\x7b";
        assert_eq!(parse(raw, None).unwrap().body.trim(), "日本");
    }
}

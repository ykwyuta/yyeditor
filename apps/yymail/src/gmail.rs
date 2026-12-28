use crate::{
    Draft, Error, Folder, MAX_MESSAGE_BYTES, Message, MessageKey, PAGE_SIZE, Page, Result, Summary,
    http, mime,
};
use base64::Engine;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::json;
use ureq::Agent;
use url::Url;

const BASE: &str = "https://gmail.googleapis.com/gmail/v1/users/me/";
const META_LIMIT: usize = 2 * 1024 * 1024;

fn endpoint(parts: &[&str]) -> Url {
    http::url(BASE, parts)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    email_address: String,
}

pub fn profile(agent: &Agent, token: &str) -> Result<String> {
    let result: Profile = http::json(get(agent, &endpoint(&["profile"]), token), META_LIMIT)?;
    Ok(result.email_address)
}

#[derive(Deserialize)]
struct Labels {
    #[serde(default)]
    labels: Vec<Label>,
}

#[derive(Deserialize)]
struct Label {
    id: String,
    name: String,
}

const SYSTEM: &[(&str, &str)] = &[
    ("INBOX", "受信トレイ"),
    ("SENT", "送信済み"),
    ("DRAFT", "下書き"),
    ("STARRED", "スター付き"),
    ("IMPORTANT", "重要"),
    ("SPAM", "迷惑メール"),
    ("TRASH", "ゴミ箱"),
];

pub fn folders(agent: &Agent, token: &str) -> Result<Vec<Folder>> {
    let labels: Labels = http::json(get(agent, &endpoint(&["labels"]), token), META_LIMIT)?;
    let mut list: Vec<_> = SYSTEM
        .iter()
        .map(|&(id, name)| Folder {
            id: id.into(),
            name: name.into(),
        })
        .collect();
    list.extend(
        labels
            .labels
            .into_iter()
            .filter(|label| label.id.starts_with("Label_"))
            .map(|label| Folder {
                id: label.id,
                name: label.name,
            }),
    );
    Ok(list)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    #[serde(default)]
    messages: Vec<Id>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    #[serde(default)]
    label_ids: Vec<String>,
    payload: Option<Payload>,
    internal_date: Option<String>,
}

#[derive(Deserialize)]
struct Payload {
    #[serde(default)]
    headers: Vec<Header>,
}

#[derive(Deserialize)]
struct Header {
    name: String,
    value: String,
}

pub fn list(
    agent: &Agent,
    token: &str,
    folder: &str,
    query: &str,
    cursor: Option<&str>,
) -> Result<Page> {
    let mut url = endpoint(&["messages"]);
    {
        let mut params = url.query_pairs_mut();
        params
            .append_pair("maxResults", &PAGE_SIZE.to_string())
            .append_pair("labelIds", folder);
        if matches!(folder, "SPAM" | "TRASH") {
            params.append_pair("includeSpamTrash", "true");
        }
        if !query.trim().is_empty() {
            params.append_pair("q", query);
        }
        if let Some(cursor) = cursor {
            params.append_pair("pageToken", cursor);
        }
    }
    let listing: Listing = http::json(get(agent, &url, token), META_LIMIT)?;
    let mut messages = Vec::with_capacity(listing.messages.len());
    for message in listing.messages {
        let mut url = endpoint(&["messages", &message.id]);
        url.query_pairs_mut()
            .append_pair("format", "metadata")
            .extend_pairs(
                ["Subject", "From", "Date"]
                    .into_iter()
                    .map(|name| ("metadataHeaders", name)),
            );
        let details: Details = match http::json(get(agent, &url, token), META_LIMIT) {
            Ok(details) => details,
            Err(Error::Http(404)) => continue,
            Err(error) => return Err(error),
        };
        let header = |key: &str| -> String {
            details
                .payload
                .as_ref()
                .into_iter()
                .flat_map(|p| &p.headers)
                .find(|h| h.name.eq_ignore_ascii_case(key))
                .map(|h| h.value.clone())
                .unwrap_or_default()
        };
        messages.push(Summary {
            key: MessageKey {
                id: message.id,
                folder: folder.into(),
                mailbox_version: None,
            },
            from: header("From"),
            subject: header("Subject"),
            date: header("Date"),
            unread: details.label_ids.iter().any(|label| label == "UNREAD"),
            received_millis: details
                .internal_date
                .as_deref()
                .and_then(|value| value.parse().ok()),
        });
    }
    Ok(Page {
        messages,
        next: listing.next_page_token,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Raw {
    raw: String,
    thread_id: Option<String>,
}

pub fn read(agent: &Agent, token: &str, key: &MessageKey) -> Result<Message> {
    let mut url = endpoint(&["messages", &key.id]);
    url.query_pairs_mut().append_pair("format", "raw");
    let message: Raw = http::json(
        get(agent, &url, token),
        MAX_MESSAGE_BYTES * 4 / 3 + 1024 * 1024,
    )?;
    let data = URL_SAFE_NO_PAD
        .decode(&message.raw)
        .or_else(|_| URL_SAFE.decode(&message.raw))
        .map_err(|_| Error::Response)?;
    if data.len() > MAX_MESSAGE_BYTES {
        return Err(Error::Message(
            "このメッセージは最大サイズ（32 MB）を超えています。".into(),
        ));
    }
    mime::parse(&data, message.thread_id)
}

pub fn set_read(agent: &Agent, token: &str, key: &MessageKey, read: bool) -> Result<()> {
    let field = if read {
        "removeLabelIds"
    } else {
        "addLabelIds"
    };
    http::response(
        agent
            .post(endpoint(&["messages", &key.id, "modify"]).as_str())
            .header("Authorization", &format!("Bearer {token}"))
            .send_json(json!({field: ["UNREAD"]})),
    )?;
    Ok(())
}

pub fn send(agent: &Agent, token: &str, raw: &[u8], draft: &Draft) -> Result<()> {
    let mut payload = json!({"raw": URL_SAFE_NO_PAD.encode(raw)});
    if let Some(thread) = draft
        .thread_id
        .as_ref()
        .filter(|_| draft.in_reply_to.is_some())
    {
        payload["threadId"] = json!(thread);
    }
    http::response(
        agent
            .post(endpoint(&["messages", "send"]).as_str())
            .header("Authorization", &format!("Bearer {token}"))
            .send_json(payload),
    )?;
    Ok(())
}

pub fn trash(agent: &Agent, token: &str, key: &MessageKey) -> Result<()> {
    http::response(
        agent
            .post(endpoint(&["messages", &key.id, "trash"]).as_str())
            .header("Authorization", &format!("Bearer {token}"))
            .send_empty(),
    )?;
    Ok(())
}

pub fn move_to(agent: &Agent, token: &str, key: &MessageKey, folder: &str) -> Result<()> {
    if !folder.starts_with("Label_") {
        return Err(Error::Message(
            "Gmail の振り分け先にはユーザーラベルを指定してください。".into(),
        ));
    }
    http::response(
        agent
            .post(endpoint(&["messages", &key.id, "modify"]).as_str())
            .header("Authorization", &format!("Bearer {token}"))
            .send_json(json!({"addLabelIds":[folder],"removeLabelIds":[key.folder]})),
    )?;
    Ok(())
}

fn get(
    agent: &Agent,
    url: &Url,
    token: &str,
) -> std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    agent
        .get(url.as_str())
        .header("Authorization", &format!("Bearer {token}"))
        .call()
}

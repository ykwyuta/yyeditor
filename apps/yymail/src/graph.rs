use crate::{
    Error, Folder, MAX_MESSAGE_BYTES, Message, MessageKey, PAGE_SIZE, Page, Result, Summary, http,
    mime,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::json;
use ureq::Agent;
use url::Url;

const BASE: &str = "https://graph.microsoft.com/v1.0/me/";
const META_LIMIT: usize = 4 * 1024 * 1024;
const IMMUTABLE: &str = "IdType=\"ImmutableId\"";

fn endpoint(parts: &[&str]) -> Url {
    http::url(BASE, parts)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    mail: Option<String>,
    user_principal_name: Option<String>,
}

pub fn profile(agent: &Agent, token: &str) -> Result<String> {
    let mut url = endpoint(&[]);
    url.query_pairs_mut()
        .append_pair("$select", "mail,userPrincipalName");
    let profile: Profile = http::json(get(agent, &url, token), META_LIMIT)?;
    profile
        .mail
        .filter(|mail| !mail.is_empty())
        .or(profile.user_principal_name)
        .ok_or(Error::Response)
}

#[derive(Deserialize)]
struct Collection<T> {
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphFolder {
    id: String,
    display_name: String,
}

fn checked_cursor(input: &str, collection: &str) -> Result<Url> {
    let url = Url::parse(input).map_err(|_| Error::Response)?;
    if url.scheme() != "https"
        || url.host_str() != Some("graph.microsoft.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !url.path().starts_with("/v1.0/")
        || url.path_segments().and_then(|mut path| path.next_back()) != Some(collection)
    {
        return Err(Error::Response);
    }
    Ok(url)
}

pub fn folders(agent: &Agent, token: &str) -> Result<Vec<Folder>> {
    let inbox: GraphFolder = http::json(
        get(agent, &endpoint(&["mailFolders", "inbox"]), token),
        META_LIMIT,
    )?;
    let mut url = endpoint(&["mailFolders"]);
    url.query_pairs_mut()
        .append_pair("$top", "100")
        .append_pair("$select", "id,displayName");
    let mut list = vec![Folder {
        id: "inbox".into(),
        name: inbox.display_name,
    }];
    for _ in 0..20 {
        let result: Collection<GraphFolder> = http::json(get(agent, &url, token), META_LIMIT)?;
        list.extend(
            result
                .value
                .into_iter()
                .filter(|folder| folder.id != inbox.id)
                .map(|folder| Folder {
                    id: folder.id,
                    name: folder.display_name,
                }),
        );
        let Some(cursor) = result.next else {
            return Ok(list);
        };
        url = checked_cursor(&cursor, "mailFolders")?;
    }
    Err(Error::Message("フォルダー一覧が上限を超えました。".into()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    id: String,
    subject: Option<String>,
    from: Option<Recipient>,
    received_date_time: Option<String>,
    is_read: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recipient {
    email_address: Address,
}

#[derive(Deserialize)]
struct Address {
    name: Option<String>,
    address: Option<String>,
}

pub fn list(
    agent: &Agent,
    token: &str,
    folder: &str,
    query: &str,
    cursor: Option<&str>,
) -> Result<Page> {
    let url = if let Some(cursor) = cursor {
        checked_cursor(cursor, "messages")?
    } else {
        let mut url = endpoint(&["mailFolders", folder, "messages"]);
        {
            let mut params = url.query_pairs_mut();
            params
                .append_pair("$top", &PAGE_SIZE.to_string())
                .append_pair("$select", "id,subject,from,receivedDateTime,isRead");
            if query.trim().is_empty() {
                params.append_pair("$orderby", "receivedDateTime desc");
            } else {
                let search = query.trim().replace('\\', "\\\\").replace('"', "\\\"");
                params.append_pair("$search", &format!("\"{search}\""));
            }
        }
        url
    };
    let listing: Collection<Listing> = http::json(get(agent, &url, token), META_LIMIT)?;
    Ok(Page {
        messages: listing
            .value
            .into_iter()
            .map(|mail| {
                let from = mail
                    .from
                    .map(|sender| {
                        let Address { name, address } = sender.email_address;
                        match (name, address) {
                            (Some(name), Some(address)) if !name.is_empty() && name != address => {
                                format!("{name} <{address}>")
                            }
                            (name, address) => address.or(name).unwrap_or_default(),
                        }
                    })
                    .unwrap_or_default();
                let received_millis = mail
                    .received_date_time
                    .as_deref()
                    .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
                    .and_then(|date| u64::try_from(date.timestamp_millis()).ok());
                Summary {
                    key: MessageKey {
                        id: mail.id,
                        folder: folder.into(),
                        mailbox_version: None,
                    },
                    subject: mail.subject.unwrap_or_default(),
                    from,
                    date: mail.received_date_time.unwrap_or_default(),
                    unread: !mail.is_read,
                    received_millis,
                }
            })
            .collect(),
        next: listing.next,
    })
}

pub fn read(agent: &Agent, token: &str, key: &MessageKey) -> Result<Message> {
    let url = endpoint(&["messages", &key.id, "$value"]);
    let raw = http::bytes(get(agent, &url, token), MAX_MESSAGE_BYTES)?;
    mime::parse(&raw, None)
}

pub fn set_read(agent: &Agent, token: &str, key: &MessageKey, read: bool) -> Result<()> {
    let url = endpoint(&["messages", &key.id]);
    http::response(
        agent
            .patch(url.as_str())
            .header("Authorization", &format!("Bearer {token}"))
            .header("Prefer", IMMUTABLE)
            .send_json(json!({"isRead": read})),
    )?;
    Ok(())
}

pub fn send(agent: &Agent, token: &str, raw: &[u8]) -> Result<()> {
    let url = endpoint(&["sendMail"]);
    http::response(
        agent
            .post(url.as_str())
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "text/plain")
            .send(STANDARD.encode(raw)),
    )?;
    Ok(())
}

pub fn trash(agent: &Agent, token: &str, key: &MessageKey) -> Result<()> {
    move_to(agent, token, key, "deleteditems")
}

pub fn move_to(agent: &Agent, token: &str, key: &MessageKey, folder: &str) -> Result<()> {
    let url = endpoint(&["messages", &key.id, "move"]);
    http::response(
        agent
            .post(url.as_str())
            .header("Authorization", &format!("Bearer {token}"))
            .header("Prefer", IMMUTABLE)
            .send_json(json!({"destinationId": folder})),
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
        .header("Prefer", IMMUTABLE)
        .call()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paging_never_passes_a_token_to_a_different_origin() {
        assert!(
            checked_cursor(
                "https://graph.microsoft.com/v1.0/me/mailFolders/id/messages?$skip=25",
                "messages"
            )
            .is_ok()
        );
        for invalid in [
            "https://example.test/v1.0/me/messages",
            "http://graph.microsoft.com/v1.0/me/messages",
            "https://graph.microsoft.com:444/v1.0/me/messages",
            "https://graph.microsoft.com/v1.0/me/calendar",
        ] {
            assert!(checked_cursor(invalid, "messages").is_err());
        }
    }
}

use crate::{
    Account, Error, Folder, MAX_MESSAGE_BYTES, Message, MessageKey, PAGE_SIZE, Page, Provider,
    Result, Summary, mime,
};
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use imap::types::Flag;
use imap_proto::NameAttribute;
use lettre::{SmtpTransport, Transport, transport::smtp::authentication::Credentials};
use mail_parser::MessageParser;
use native_tls::{Protocol, TlsConnector, TlsStream};
use std::{
    io::{self, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    time::Duration,
};

type Imap = imap::Session<BoundedStream<TlsStream<TcpStream>>>;
const TIMEOUT: Duration = Duration::from_secs(15);
// Each connection is used for one mailbox operation. Allow framing, metadata and
// unsolicited responses in addition to a maximum-sized message.
const RESPONSE_BUDGET: usize = MAX_MESSAGE_BYTES + 8 * 1024 * 1024;

struct BoundedStream<T> {
    stream: T,
    remaining: usize,
}

impl<T: Read> Read for BoundedStream<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "IMAP response budget exhausted",
            ));
        }
        let limit = self.remaining.min(buf.len());
        let n = self.stream.read(&mut buf[..limit])?;
        self.remaining -= n;
        Ok(n)
    }
}

impl<T: Write> Write for BoundedStream<T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn connect(account: &Account, password: &str) -> Result<Imap> {
    let Provider::Imap {
        login,
        imap_host,
        imap_port,
        ..
    } = &account.provider
    else {
        return Err(Error::Response);
    };
    if password.is_empty() {
        return Err(Error::SignIn);
    }
    let destinations = (imap_host.as_str(), *imap_port)
        .to_socket_addrs()
        .map_err(|_| Error::Network)?;
    let stream = destinations
        .take(4)
        .find_map(|address| TcpStream::connect_timeout(&address, TIMEOUT).ok())
        .ok_or(Error::Network)?;
    stream
        .set_read_timeout(Some(TIMEOUT))
        .map_err(|_| Error::Network)?;
    stream
        .set_write_timeout(Some(TIMEOUT))
        .map_err(|_| Error::Network)?;
    let tls = TlsConnector::builder()
        .min_protocol_version(Some(Protocol::Tlsv12))
        .build()
        .map_err(|_| Error::Network)?;
    let mut client = imap::Client::new(BoundedStream {
        stream: tls.connect(imap_host, stream).map_err(|_| Error::Network)?,
        remaining: RESPONSE_BUDGET,
    });
    client.read_greeting().map_err(|_| Error::Response)?;
    client.login(login, password).map_err(|_| Error::SignIn)
}

pub fn folders(account: &Account, password: &str) -> Result<Vec<Folder>> {
    let mut session = connect(account, password)?;
    let names = session.list(None, Some("*")).map_err(|_| Error::Response)?;
    let mut folders: Vec<_> = names
        .iter()
        .filter(|name| !name.attributes().contains(&NameAttribute::NoSelect))
        .map(|name| Folder {
            id: name.name().into(),
            name: display_name(name.name()),
        })
        .collect();
    folders.sort_by_key(|folder| {
        (
            !folder.id.eq_ignore_ascii_case("INBOX"),
            folder.name.to_lowercase(),
        )
    });
    let _ = session.logout();
    Ok(folders)
}

fn display_name(name: &str) -> String {
    if name.eq_ignore_ascii_case("INBOX") {
        return "受信トレイ".into();
    }
    let mut remaining = name;
    let mut text = String::new();
    while let Some((prefix, tail)) = remaining.split_once('&') {
        text.push_str(prefix);
        let Some((encoded, after)) = tail.split_once('-') else {
            return name.into();
        };
        if encoded.is_empty() {
            text.push('&');
        } else {
            let Ok(bytes) = STANDARD_NO_PAD.decode(encoded.replace(',', "/")) else {
                return name.into();
            };
            if bytes.len() % 2 != 0 {
                return name.into();
            }
            let units: Vec<_> = bytes
                .chunks_exact(2)
                .map(|b| u16::from_be_bytes([b[0], b[1]]))
                .collect();
            let Ok(decoded) = String::from_utf16(&units) else {
                return name.into();
            };
            text.push_str(&decoded);
        }
        remaining = after;
    }
    text.push_str(remaining);
    text
}

fn search_text(query: &str) -> Result<String> {
    let query = query.trim();
    if query.contains(['\0', '\r', '\n']) || query.len() > 512 {
        return Err(Error::Message(
            "検索語を一行、512 バイト以内で入力してください。".into(),
        ));
    }
    if query.is_empty() {
        return Ok("ALL".into());
    }
    let charset = if query.is_ascii() {
        ""
    } else {
        "CHARSET UTF-8 "
    };
    Ok(format!(
        "{charset}TEXT \"{}\"",
        query.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

fn same_mailbox(found: Option<u32>, expected: Option<u32>) -> Result<()> {
    if found != expected {
        return Err(Error::Message(
            "フォルダーが更新されました。メール一覧を再読み込みしてください。".into(),
        ));
    }
    Ok(())
}

pub fn list(
    account: &Account,
    password: &str,
    folder: &str,
    query: &str,
    cursor: Option<&str>,
) -> Result<Page> {
    let query = search_text(query)?;
    let mut session = connect(account, password)?;
    let mailbox = session.examine(folder).map_err(|_| Error::Response)?;
    let version = mailbox.uid_validity.ok_or(Error::Response)?;
    let before = cursor
        .map(|cursor| {
            let (saved, uid) = cursor.split_once(':').ok_or(Error::Response)?;
            same_mailbox(Some(version), saved.parse().ok())?;
            uid.parse::<u32>().map_err(|_| Error::Response)
        })
        .transpose()?;
    let mut ids: Vec<_> = session
        .uid_search(query)
        .map_err(|_| Error::Message("IMAP サーバーが検索を受け付けませんでした。".into()))?
        .into_iter()
        .filter(|&uid| before.is_none_or(|before| uid < before))
        .collect();
    ids.sort_unstable_by(|a, b| b.cmp(a));
    let has_more = ids.len() > PAGE_SIZE;
    ids.truncate(PAGE_SIZE);
    let next = ids
        .last()
        .filter(|_| has_more)
        .map(|uid| format!("{version}:{uid}"));
    let mut messages = Vec::new();
    if !ids.is_empty() {
        let set = ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        let fetch = session
            .uid_fetch(set, "(UID FLAGS BODY.PEEK[HEADER]<0.131072>)")
            .map_err(|_| Error::Response)?;
        messages = fetch
            .iter()
            .filter_map(|item| {
                let parsed = MessageParser::default().parse(item.header()?)?;
                Some((
                    item.uid?,
                    Summary {
                        key: MessageKey {
                            id: item.uid?.to_string(),
                            folder: folder.into(),
                            mailbox_version: Some(version),
                        },
                        subject: parsed.subject().unwrap_or_default().into(),
                        from: mime::address_list(parsed.from()),
                        date: parsed
                            .date()
                            .map(|date| date.to_rfc3339())
                            .unwrap_or_default(),
                        unread: !item.flags().contains(&Flag::Seen),
                        received_millis: None,
                    },
                ))
            })
            .collect::<Vec<_>>();
        messages.sort_unstable_by_key(|message| std::cmp::Reverse(message.0));
    }
    let _ = session.logout();
    Ok(Page {
        messages: messages.into_iter().map(|(_, summary)| summary).collect(),
        next,
    })
}

pub fn read(account: &Account, password: &str, key: &MessageKey) -> Result<Message> {
    let uid = key
        .id
        .parse::<u32>()
        .map_err(|_| Error::Response)?
        .to_string();
    let mut session = connect(account, password)?;
    same_mailbox(
        session
            .examine(&key.folder)
            .map_err(|_| Error::Response)?
            .uid_validity,
        key.mailbox_version,
    )?;
    let size = session
        .uid_fetch(&uid, "RFC822.SIZE")
        .map_err(|_| Error::Response)?
        .iter()
        .next()
        .and_then(|fetch| fetch.size)
        .ok_or(Error::Response)?;
    if size as usize > MAX_MESSAGE_BYTES {
        return Err(Error::Message(
            "このメッセージは最大サイズ（32 MB）を超えています。".into(),
        ));
    }
    let fetch = session
        .uid_fetch(&uid, "BODY.PEEK[]")
        .map_err(|_| Error::Response)?;
    let body = fetch
        .iter()
        .next()
        .and_then(|item| item.body())
        .ok_or(Error::Response)?;
    let message = mime::parse(body, None);
    let _ = session.logout();
    message
}

pub fn set_read(account: &Account, password: &str, key: &MessageKey, read: bool) -> Result<()> {
    let uid = key
        .id
        .parse::<u32>()
        .map_err(|_| Error::Response)?
        .to_string();
    let mut session = connect(account, password)?;
    same_mailbox(
        session
            .select(&key.folder)
            .map_err(|_| Error::Response)?
            .uid_validity,
        key.mailbox_version,
    )?;
    let change = if read {
        "+FLAGS.SILENT (\\Seen)"
    } else {
        "-FLAGS.SILENT (\\Seen)"
    };
    session
        .uid_store(uid, change)
        .map_err(|_| Error::Response)?;
    let _ = session.logout();
    Ok(())
}

pub fn send(account: &Account, password: &str, message: &lettre::Message) -> Result<()> {
    let Provider::Imap {
        login,
        smtp_host,
        smtp_port,
        smtp_starttls,
        ..
    } = &account.provider
    else {
        return Err(Error::Response);
    };
    let builder = if *smtp_starttls {
        SmtpTransport::starttls_relay(smtp_host)
    } else {
        SmtpTransport::relay(smtp_host)
    };
    let transport = builder
        .map_err(|_| Error::Network)?
        .port(*smtp_port)
        .timeout(Some(TIMEOUT))
        .credentials(Credentials::new(login.clone(), password.into()))
        .build();
    transport.send(message).map_err(|_| Error::Message("SMTP 送信の成功を確認できませんでした。通信が切れた場合は、再送する前に送信済みを確認してください。".into()))?;
    Ok(())
}

pub fn trash(account: &Account, password: &str, key: &MessageKey) -> Result<()> {
    let mut session = connect(account, password)?;
    let folders = session.list(None, Some("*")).map_err(|_| Error::Response)?;
    let trash = folders
        .iter()
        .find(|folder| folder.attributes().contains(&NameAttribute::Trash))
        .or_else(|| {
            folders
                .iter()
                .find(|folder| folder.name().eq_ignore_ascii_case("Trash"))
        })
        .map(|name| name.name())
        .ok_or_else(|| Error::Message("IMAP サーバーにゴミ箱が見つかりません。".into()))?;
    if key.folder == trash {
        return Ok(());
    }
    relocate(&mut session, key, trash)
}

pub fn move_to(account: &Account, password: &str, key: &MessageKey, folder: &str) -> Result<()> {
    relocate(&mut connect(account, password)?, key, folder)
}

fn relocate(session: &mut Imap, key: &MessageKey, folder: &str) -> Result<()> {
    let uid = key
        .id
        .parse::<u32>()
        .map_err(|_| Error::Response)?
        .to_string();
    if !session
        .capabilities()
        .map_err(|_| Error::Response)?
        .has_str("MOVE")
    {
        return Err(Error::Message(
            "この IMAP サーバーはメッセージの移動（MOVE）に対応していません。".into(),
        ));
    }
    same_mailbox(
        session
            .select(&key.folder)
            .map_err(|_| Error::Response)?
            .uid_validity,
        key.mailbox_version,
    )?;
    session.uid_mv(uid, folder).map_err(|_| Error::Response)?;
    let _ = session.logout();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mailbox_display_and_search_preserve_protocol_values() {
        assert_eq!(display_name("&U,BTFw-/A&-B"), "台北/A&B");
        assert_eq!(search_text("a\"b").unwrap(), "TEXT \"a\\\"b\"");
        assert!(search_text("a\r\nLOGOUT").is_err());
        assert!(same_mailbox(Some(9), Some(10)).is_err());
    }

    #[test]
    fn imap_response_budget_caps_reads_across_calls() {
        let mut stream = BoundedStream {
            stream: b"greeting and response".as_slice(),
            remaining: 11,
        };
        let mut header = [0; 9];
        stream.read_exact(&mut header).unwrap();
        assert_eq!(&header, b"greeting ");
        let mut response = Vec::new();
        assert_eq!(
            stream.read_to_end(&mut response).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(response, b"an");
    }
}

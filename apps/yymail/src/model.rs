use serde::{Deserialize, Serialize};

pub const PAGE_SIZE: usize = 25;
pub const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_SEND_ATTACHMENT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub address: String,
    pub provider: Provider,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Provider {
    Gmail {
        client_id: String,
    },
    Microsoft {
        client_id: String,
        tenant: String,
    },
    Imap {
        login: String,
        imap_host: String,
        imap_port: u16,
        smtp_host: String,
        smtp_port: u16,
        smtp_starttls: bool,
    },
}

impl Provider {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Gmail { .. } => "Gmail",
            Self::Microsoft { .. } => "Microsoft 365 / Outlook.com",
            Self::Imap { .. } => "IMAP / SMTP",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Folder {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageKey {
    pub id: String,
    pub folder: String,
    pub mailbox_version: Option<u32>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Summary {
    pub key: MessageKey,
    pub subject: String,
    pub from: String,
    pub date: String,
    pub unread: bool,
    /// Arrival time supplied by the provider, independent of the MIME Date header.
    #[serde(skip)]
    pub received_millis: Option<u64>,
}

#[derive(Serialize)]
pub struct Page {
    pub messages: Vec<Summary>,
    pub next: Option<String>,
}

#[derive(Clone)]
pub struct Attachment {
    pub name: String,
    pub data: Vec<u8>,
}

pub struct Message {
    pub subject: String,
    pub from: String,
    pub reply_to: String,
    pub to: String,
    pub date: String,
    pub body: String,
    pub attachments: Vec<Attachment>,
    pub message_id: Option<String>,
    pub thread_id: Option<String>,
}

#[derive(Default)]
pub struct Draft {
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub body: String,
    pub attachments: Vec<Attachment>,
    pub in_reply_to: Option<String>,
    pub thread_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Rule {
    pub id: String,
    pub account: String,
    pub from_contains: String,
    pub subject_contains: String,
    pub action: RuleAction,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RuleAction {
    Move { folder: String, name: String },
    Trash,
}

pub fn first_matching_rule<'a>(rules: &'a [Rule], summary: &Summary) -> Option<&'a Rule> {
    rules
        .iter()
        .find(|rule| summary.matches(&rule.from_contains, &rule.subject_contains))
}

impl Summary {
    pub fn matches(&self, from_contains: &str, subject_contains: &str) -> bool {
        let from = from_contains.trim();
        let subject = subject_contains.trim();
        (!from.is_empty() || !subject.is_empty())
            && (from.is_empty() || self.from.to_lowercase().contains(&from.to_lowercase()))
            && (subject.is_empty()
                || self
                    .subject
                    .to_lowercase()
                    .contains(&subject.to_lowercase()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_checks_both_fields_and_uses_the_first_match() {
        let summary = Summary {
            key: MessageKey {
                id: "1".into(),
                folder: "inbox".into(),
                mailbox_version: None,
            },
            subject: "月次 report".into(),
            from: "Ops <ops@example.test>".into(),
            date: String::new(),
            unread: true,
            received_millis: None,
        };
        let rule = |id: &str, from: &str, subject: &str| Rule {
            id: id.into(),
            account: "test".into(),
            from_contains: from.into(),
            subject_contains: subject.into(),
            action: RuleAction::Trash,
        };
        let rules = [
            rule("empty", "", ""),
            rule("wrong", "OPS", "invoice"),
            rule("first", "OPS", "月次"),
            rule("last", "", "report"),
        ];
        assert_eq!(first_matching_rule(&rules, &summary).unwrap().id, "first");
    }
}

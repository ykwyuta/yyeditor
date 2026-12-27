//! Mail providers and the portable message model used by yymail.

pub mod auth;
pub mod demo;
mod gmail;
mod graph;
mod http;
mod internet_mail;
mod mime;
mod model;

pub use mime::validate_address;
pub use model::*;

use serde::Deserialize;
use std::time::{Duration, Instant};
use zeroize::Zeroize;

/// Credentials are persisted separately from account settings.
#[derive(Default, serde::Serialize, Deserialize)]
pub struct Secrets {
    pub password: String,
    pub client_secret: String,
    pub refresh_token: String,
}

impl Drop for Secrets {
    fn drop(&mut self) {
        self.password.zeroize();
        self.client_secret.zeroize();
        self.refresh_token.zeroize();
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Message(String),
    #[error("サーバーが要求を受け付けませんでした（HTTP {0}）")]
    Http(u16),
    #[error("通信に失敗しました。ネットワークとサーバー設定を確認してください")]
    Network,
    #[error("サーバーの応答を読み取れませんでした")]
    Response,
    #[error("もう一度ログインしてください")]
    SignIn,
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct Session {
    pub account: Account,
    secrets: Secrets,
    access: Option<(zeroize::Zeroizing<String>, Instant)>,
    http: ureq::Agent,
    credential_changed: bool,
}

impl Session {
    pub fn new(account: Account, secrets: Secrets) -> Self {
        Self {
            account,
            secrets,
            access: None,
            http: http::agent(),
            credential_changed: false,
        }
    }

    pub fn replace_authorization(&mut self, tokens: auth::Tokens) -> Result<()> {
        if tokens.refresh_token.as_deref().is_none_or(str::is_empty) {
            return Err(Error::Message("更新トークンを取得できませんでした。アカウントへのアクセスを許可してから、もう一度ログインしてください。".into()));
        }
        self.apply_tokens(tokens);
        Ok(())
    }

    fn apply_tokens(&mut self, mut tokens: auth::Tokens) {
        let lifetime = tokens.expires_in.saturating_sub(45).min(86_400);
        self.access = Some((
            zeroize::Zeroizing::new(std::mem::take(&mut tokens.access_token)),
            Instant::now() + Duration::from_secs(lifetime),
        ));
        if let Some(mut refresh) = tokens.refresh_token.take().filter(|s| !s.is_empty()) {
            if self.secrets.refresh_token != refresh {
                self.secrets.refresh_token.zeroize();
                std::mem::swap(&mut self.secrets.refresh_token, &mut refresh);
                self.credential_changed = true;
            }
            refresh.zeroize();
        }
    }

    pub fn credentials(&self) -> &Secrets {
        &self.secrets
    }

    /// Pick up changes saved by another instance while retaining a valid access token.
    pub fn apply_stored_credentials(&mut self, secrets: Secrets) {
        if self.secrets.password != secrets.password
            || self.secrets.client_secret != secrets.client_secret
        {
            self.access = None;
        }
        self.secrets = secrets;
    }

    pub fn take_credentials_changed(&mut self) -> bool {
        std::mem::take(&mut self.credential_changed)
    }

    pub fn who_am_i(&mut self) -> Result<String> {
        if matches!(&self.account.provider, Provider::Imap { .. }) {
            internet_mail::folders(&self.account, &self.secrets.password)?;
            return Ok(self.account.address.clone());
        }
        self.authorized(
            |agent, provider, token| match provider {
                Provider::Gmail { .. } => gmail::profile(agent, token),
                Provider::Microsoft { .. } => graph::profile(agent, token),
                Provider::Imap { .. } => unreachable!(),
            },
            true,
        )
    }

    pub fn folders(&mut self) -> Result<Vec<Folder>> {
        if matches!(&self.account.provider, Provider::Imap { .. }) {
            return internet_mail::folders(&self.account, &self.secrets.password);
        }
        self.authorized(
            |agent, provider, token| match provider {
                Provider::Gmail { .. } => gmail::folders(agent, token),
                Provider::Microsoft { .. } => graph::folders(agent, token),
                Provider::Imap { .. } => unreachable!(),
            },
            true,
        )
    }

    pub fn list(&mut self, folder: &str, query: &str, cursor: Option<&str>) -> Result<Page> {
        if matches!(&self.account.provider, Provider::Imap { .. }) {
            return internet_mail::list(
                &self.account,
                &self.secrets.password,
                folder,
                query,
                cursor,
            );
        }
        self.authorized(
            |agent, provider, token| match provider {
                Provider::Gmail { .. } => gmail::list(agent, token, folder, query, cursor),
                Provider::Microsoft { .. } => graph::list(agent, token, folder, query, cursor),
                Provider::Imap { .. } => unreachable!(),
            },
            true,
        )
    }

    pub fn read(&mut self, key: &MessageKey) -> Result<Message> {
        if matches!(&self.account.provider, Provider::Imap { .. }) {
            return internet_mail::read(&self.account, &self.secrets.password, key);
        }
        self.authorized(
            |agent, provider, token| match provider {
                Provider::Gmail { .. } => gmail::read(agent, token, key),
                Provider::Microsoft { .. } => graph::read(agent, token, key),
                Provider::Imap { .. } => unreachable!(),
            },
            true,
        )
    }

    pub fn set_read(&mut self, key: &MessageKey, read: bool) -> Result<()> {
        if matches!(&self.account.provider, Provider::Imap { .. }) {
            return internet_mail::set_read(&self.account, &self.secrets.password, key, read);
        }
        self.authorized(
            |agent, provider, token| match provider {
                Provider::Gmail { .. } => gmail::set_read(agent, token, key, read),
                Provider::Microsoft { .. } => graph::set_read(agent, token, key, read),
                Provider::Imap { .. } => unreachable!(),
            },
            true,
        )
    }

    pub fn send(&mut self, draft: &Draft) -> Result<()> {
        let message = mime::compose(&self.account.address, draft)?;
        if matches!(&self.account.provider, Provider::Imap { .. }) {
            return internet_mail::send(&self.account, &self.secrets.password, &message);
        }
        let raw = message.formatted();
        self.authorized(
            |agent, provider, token| match provider {
                Provider::Gmail { .. } => gmail::send(agent, token, &raw, draft),
                Provider::Microsoft { .. } => graph::send(agent, token, &raw),
                Provider::Imap { .. } => unreachable!(),
            },
            false,
        )
    }

    pub fn trash(&mut self, key: &MessageKey) -> Result<()> {
        if matches!(&self.account.provider, Provider::Imap { .. }) {
            return internet_mail::trash(&self.account, &self.secrets.password, key);
        }
        self.authorized(
            |agent, provider, token| match provider {
                Provider::Gmail { .. } => gmail::trash(agent, token, key),
                Provider::Microsoft { .. } => graph::trash(agent, token, key),
                Provider::Imap { .. } => unreachable!(),
            },
            false,
        )
    }

    pub fn move_to(&mut self, key: &MessageKey, folder: &str) -> Result<()> {
        if key.folder == folder {
            return Err(Error::Message("移動元と移動先が同じです。".into()));
        }
        if matches!(&self.account.provider, Provider::Imap { .. }) {
            return internet_mail::move_to(&self.account, &self.secrets.password, key, folder);
        }
        self.authorized(
            |agent, provider, token| match provider {
                Provider::Gmail { .. } => gmail::move_to(agent, token, key, folder),
                Provider::Microsoft { .. } => graph::move_to(agent, token, key, folder),
                Provider::Imap { .. } => unreachable!(),
            },
            false,
        )
    }

    fn ensure_token(&mut self) -> Result<()> {
        if self
            .access
            .as_ref()
            .is_some_and(|(_, expiry)| *expiry > Instant::now())
        {
            return Ok(());
        }
        let token = auth::refresh(&self.http, &self.account.provider, &self.secrets)?;
        self.apply_tokens(token);
        Ok(())
    }

    fn authorized<T>(
        &mut self,
        action: impl Fn(&ureq::Agent, &Provider, &str) -> Result<T>,
        retry_unauthorized: bool,
    ) -> Result<T> {
        self.ensure_token()?;
        let result = action(
            &self.http,
            &self.account.provider,
            &self.access.as_ref().ok_or(Error::SignIn)?.0,
        );
        if matches!(&result, Err(Error::Http(401))) {
            self.access = None;
            if retry_unauthorized {
                self.ensure_token()?;
                return action(
                    &self.http,
                    &self.account.provider,
                    &self.access.as_ref().ok_or(Error::SignIn)?.0,
                )
                .map_err(|error| {
                    if matches!(error, Error::Http(401)) {
                        Error::SignIn
                    } else {
                        error
                    }
                });
            }
            return Err(Error::SignIn);
        }
        result
    }
}

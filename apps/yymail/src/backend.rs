//! Shared account sessions for the window and stdio server.
use std::collections::HashMap;
use yymail::{Account, Error, Provider, Result, Secrets, Session, auth};

use crate::storage::Store;

pub struct Mailboxes {
    pub store: Store,
    sessions: HashMap<String, Session>,
}

impl Mailboxes {
    pub fn new(store: Store) -> Self {
        Self {
            store,
            sessions: HashMap::new(),
        }
    }

    pub fn with<T>(
        &mut self,
        id: &str,
        action: impl FnOnce(&mut Session) -> Result<T>,
    ) -> Result<T> {
        let account = self
            .store
            .settings()?
            .accounts
            .into_iter()
            .find(|account| account.id == id)
            .ok_or_else(|| Error::Message("アカウントが見つかりません。".into()))?;
        let _lock = self.store.account_lock(id)?;
        let secrets = self.store.credentials(id)?;
        let session = match self.sessions.entry(id.to_owned()) {
            std::collections::hash_map::Entry::Occupied(entry)
                if entry.get().account == account =>
            {
                let session = entry.into_mut();
                session.apply_stored_credentials(secrets);
                session
            }
            entry => entry
                .insert_entry(Session::new(account, secrets))
                .into_mut(),
        };
        let result = action(session);
        if session.take_credentials_changed()
            && let Err(error) = self.store.save_credentials(id, session.credentials())
        {
            // An already accepted message must not look like a failed send.
            eprintln!("yymail: {error}");
            if result.is_err() {
                return Err(error);
            }
        }
        result
    }

    pub fn authorize(
        &mut self,
        mut account: Account,
        secrets: Secrets,
        open_browser: impl FnOnce(&url::Url) -> Result<()>,
    ) -> Result<Account> {
        let existing = self
            .store
            .settings()?
            .accounts
            .into_iter()
            .find(|entry| entry.id == account.id);
        let mut session = if matches!(&account.provider, Provider::Imap { .. }) {
            Session::new(account.clone(), secrets)
        } else {
            let mut secrets = secrets;
            if secrets.client_secret.is_empty()
                && existing.is_some()
                && matches!(&account.provider, Provider::Gmail { .. })
                && let Ok(mut previous) = self.store.credentials(&account.id)
            {
                secrets.client_secret = std::mem::take(&mut previous.client_secret);
            }
            let tokens =
                auth::authorize(&account.provider, &secrets, &account.address, open_browser)?;
            let mut session = Session::new(account.clone(), secrets);
            session.replace_authorization(tokens)?;
            session
        };
        account.address = session.who_am_i()?;
        yymail::validate_address(&account.address)?;
        if existing.is_some_and(|entry| !entry.address.eq_ignore_ascii_case(&account.address)) {
            return Err(Error::Message(
                "再ログインでは、登録済みのメールアカウントを選んでください。".into(),
            ));
        }
        self.store.register(&account, session.credentials())?;
        session.account = account.clone();
        session.take_credentials_changed();
        self.sessions.insert(account.id.clone(), session);
        Ok(account)
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        self.sessions.remove(id);
        self.store.remove(id)
    }
}

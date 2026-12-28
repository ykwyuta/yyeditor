//! Local profile and user-scoped Windows DPAPI credentials.
#![allow(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    },
    core::w,
};
use yymail::{Account, Error, Result, Rule, Secrets};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone)]
pub struct Store(PathBuf);

#[derive(Default, Deserialize, Serialize)]
pub struct Settings {
    pub accounts: Vec<Account>,
    #[serde(default)]
    pub rules: Vec<Rule>,
}

fn storage_error() -> Error {
    Error::Message("yymail の設定または資格情報を読み書きできませんでした。".into())
}

impl Store {
    pub fn open() -> Result<Self> {
        let root = std::env::var_os("LOCALAPPDATA")
            .map(|base| PathBuf::from(base).join("yyeditor").join("yymail"))
            .ok_or_else(storage_error)?;
        fs::create_dir_all(&root).map_err(|_| storage_error())?;
        Ok(Self(root))
    }

    pub fn settings(&self) -> Result<Settings> {
        let file = match File::open(self.0.join("accounts.json")) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
            Err(_) => return Err(storage_error()),
        };
        let mut bytes = Vec::new();
        file.take(1024 * 1024)
            .read_to_end(&mut bytes)
            .map_err(|_| storage_error())?;
        let settings: Settings = serde_json::from_slice(&bytes).map_err(|_| storage_error())?;
        if settings
            .accounts
            .iter()
            .any(|account| !valid_id(&account.id))
        {
            return Err(storage_error());
        }
        Ok(settings)
    }

    pub fn account_lock(&self, id: &str) -> Result<File> {
        self.lock(&format!("{}.lock", checked_id(id)?))
    }

    pub fn receive_lock(&self, id: &str) -> Result<File> {
        self.lock(&format!("receive-{}.lock", checked_id(id)?))
    }

    pub fn queue_lock(&self) -> Result<File> {
        self.lock("receive-queue.lock")
    }

    pub fn try_queue_runner(&self) -> Result<Option<File>> {
        let file = self.lock_file("receive-runner.lock")?;
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Some(file)),
            Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                Ok(None)
            }
            Err(_) => Err(storage_error()),
        }
    }

    pub fn profile_path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    pub fn receive_path(&self, id: &str) -> Result<PathBuf> {
        Ok(self.0.join(format!("receive-{}.json", checked_id(id)?)))
    }

    pub fn receive_config(&self, id: &str) -> Result<PathBuf> {
        let path = self.receive_path(id)?;
        let template = include_bytes!("receive-template.json");
        if path.try_exists().map_err(|_| storage_error())? {
            return Ok(path);
        }
        let _lock = self.receive_lock(id)?;
        if !path.try_exists().map_err(|_| storage_error())? {
            self.write(&path, template)?;
        }
        Ok(path)
    }

    pub fn receive_state<T: serde::de::DeserializeOwned>(&self, id: &str) -> Result<Option<T>> {
        let path = self.receive_state_path(id)?;
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(storage_error()),
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| storage_error())
    }

    pub fn save_receive_state(&self, id: &str, state: &impl Serialize) -> Result<()> {
        let data = serde_json::to_vec(state).map_err(|_| storage_error())?;
        self.write(&self.receive_state_path(id)?, &data)
    }

    fn receive_state_path(&self, id: &str) -> Result<PathBuf> {
        Ok(self
            .0
            .join(format!("receive-{}.state.json", checked_id(id)?)))
    }

    fn lock(&self, name: &str) -> Result<File> {
        let file = self.lock_file(name)?;
        fs2::FileExt::lock_exclusive(&file).map_err(|_| storage_error())?;
        Ok(file)
    }

    fn lock_file(&self, name: &str) -> Result<File> {
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.0.join(name))
            .map_err(|_| storage_error())
    }

    pub fn credentials(&self, id: &str) -> Result<Secrets> {
        let file = File::open(self.credential_path(id)?).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                Error::SignIn
            } else {
                storage_error()
            }
        })?;
        let mut protected = Vec::new();
        file.take(128 * 1024)
            .read_to_end(&mut protected)
            .map_err(|_| storage_error())?;
        let decrypted = Zeroizing::new(protect(&mut protected, false)?);
        serde_json::from_slice(&decrypted).map_err(|_| storage_error())
    }

    pub fn save_credentials(&self, id: &str, secrets: &Secrets) -> Result<()> {
        let plain = serde_json::to_vec(secrets).map_err(|_| storage_error())?;
        let bytes = protect(&mut Zeroizing::new(plain), true)?;
        self.write(&self.credential_path(id)?, &bytes)
    }

    pub fn register(&self, account: &Account, secret: &Secrets) -> Result<()> {
        let _account_lock = self.account_lock(&account.id)?;
        let _settings_lock = self.lock("accounts.lock")?;
        let mut settings = self.settings()?;
        let existing = settings
            .accounts
            .iter()
            .position(|entry| entry.id == account.id);
        if settings.accounts.iter().any(|entry| {
            entry.id != account.id
                && entry.address.eq_ignore_ascii_case(&account.address)
                && entry.provider.label() == account.provider.label()
        }) {
            return Err(Error::Message("このメールアカウントは登録済みです。既存アカウントを選び「再ログイン」を使ってください。".into()));
        }
        self.save_credentials(&account.id, secret)?;
        if let Some(index) = existing {
            settings.accounts[index] = account.clone();
        } else {
            settings.accounts.push(account.clone());
        }
        match self.write_settings(&settings) {
            Err(error) if existing.is_none() => {
                let _ = fs::remove_file(self.credential_path(&account.id)?);
                Err(error)
            }
            result => result,
        }
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        let _account_lock = self.account_lock(id)?;
        let _settings_lock = self.lock("accounts.lock")?;
        let mut settings = self.settings()?;
        settings.accounts.retain(|account| account.id != id);
        settings.rules.retain(|rule| rule.account != id);
        self.write_settings(&settings)?;
        match fs::remove_file(self.credential_path(id)?) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(Error::Message(
                "アカウントは一覧から削除されましたが、保存した資格情報を削除できませんでした。"
                    .into(),
            )),
        }
    }

    pub fn add_rule(&self, rule: Rule) -> Result<()> {
        let _lock = self.lock("accounts.lock")?;
        let mut settings = self.settings()?;
        if !settings
            .accounts
            .iter()
            .any(|account| account.id == rule.account)
        {
            return Err(Error::Message("アカウントが見つかりません。".into()));
        }
        if settings
            .rules
            .iter()
            .filter(|entry| entry.account == rule.account)
            .count()
            >= 100
        {
            return Err(Error::Message(
                "登録できるルールはアカウントごとに 100 件までです。".into(),
            ));
        }
        settings.rules.push(rule);
        self.write_settings(&settings)
    }

    pub fn remove_rule(&self, account: &str, id: &str) -> Result<()> {
        let _lock = self.lock("accounts.lock")?;
        let mut settings = self.settings()?;
        settings
            .rules
            .retain(|rule| rule.account != account || rule.id != id);
        self.write_settings(&settings)
    }

    fn credential_path(&self, id: &str) -> Result<PathBuf> {
        Ok(self.0.join(format!("{}.dpapi", checked_id(id)?)))
    }

    fn write_settings(&self, settings: &Settings) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(settings).map_err(|_| storage_error())?;
        self.write(&self.0.join("accounts.json"), &bytes)
    }

    pub(crate) fn write(&self, path: &Path, data: &[u8]) -> Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(&self.0).map_err(|_| storage_error())?;
        temp.write_all(data).map_err(|_| storage_error())?;
        temp.as_file().sync_all().map_err(|_| storage_error())?;
        temp.persist(path).map_err(|_| storage_error())?;
        Ok(())
    }

    #[cfg(test)]
    pub fn test_profile(path: &Path) -> Self {
        Self(path.to_owned())
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 43
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn checked_id(id: &str) -> Result<&str> {
    valid_id(id).then_some(id).ok_or_else(storage_error)
}

pub(crate) fn protect(input: &mut [u8], encrypt: bool) -> Result<Vec<u8>> {
    let source = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(input.len()).map_err(|_| storage_error())?,
        pbData: input.as_mut_ptr(),
    };
    let mut result = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if encrypt {
            CryptProtectData(
                &source,
                w!("yymail"),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut result,
            )
        } else {
            CryptUnprotectData(
                &source,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut result,
            )
        }
        .map_err(|_| storage_error())?;
        if result.pbData.is_null() {
            return Err(storage_error());
        }
        let bytes = std::slice::from_raw_parts_mut(result.pbData, result.cbData as usize);
        let saved = bytes.to_vec();
        if !encrypt {
            bytes.zeroize();
        }
        let _ = LocalFree(Some(HLOCAL(result.pbData.cast())));
        Ok(saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_round_trip_without_plaintext_in_the_profile() {
        let root = tempfile::tempdir().unwrap();
        let store = Store(root.path().into());
        let id = yymail::auth::random_id().unwrap();
        let secrets = Secrets {
            password: "yymail-private-test-credential".into(),
            client_secret: String::new(),
            refresh_token: String::new(),
        };
        store.save_credentials(&id, &secrets).unwrap();
        let encoded = fs::read(store.credential_path(&id).unwrap()).unwrap();
        assert!(
            !encoded
                .windows(secrets.password.len())
                .any(|part| part == secrets.password.as_bytes())
        );
        assert_eq!(store.credentials(&id).unwrap().password, secrets.password);
        assert!(store.credentials("../outside").is_err());
    }
}

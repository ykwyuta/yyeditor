//! Desktop authorization with the system browser and a loopback callback.

use crate::{Error, Provider, Result, Secrets, http};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::time::{Duration, Instant};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

#[derive(Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: u64,
}

impl Drop for Tokens {
    fn drop(&mut self) {
        self.access_token.zeroize();
        if let Some(refresh) = &mut self.refresh_token {
            refresh.zeroize();
        }
    }
}

const GOOGLE_SCOPE: &str = "https://www.googleapis.com/auth/gmail.modify";
const MICROSOFT_SCOPE: &str = "https://graph.microsoft.com/Mail.ReadWrite https://graph.microsoft.com/Mail.Send https://graph.microsoft.com/User.Read offline_access";

struct Endpoints<'a> {
    id: &'a str,
    authorize: Url,
    token: Url,
    scope: &'static str,
    google: bool,
}

fn endpoints(provider: &Provider) -> Result<Endpoints<'_>> {
    match provider {
        Provider::Gmail { client_id } if !client_id.is_empty() => Ok(Endpoints {
            id: client_id,
            authorize: http::url(
                "https://accounts.google.com/",
                &["o", "oauth2", "v2", "auth"],
            ),
            token: http::url("https://oauth2.googleapis.com/", &["token"]),
            scope: GOOGLE_SCOPE,
            google: true,
        }),
        Provider::Microsoft { client_id, tenant }
            if !client_id.is_empty()
                && !tenant.is_empty()
                && tenant.len() <= 253
                && tenant
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && tenant
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.')) =>
        {
            let base = "https://login.microsoftonline.com/";
            Ok(Endpoints {
                id: client_id,
                authorize: http::url(base, &[tenant, "oauth2", "v2.0", "authorize"]),
                token: http::url(base, &[tenant, "oauth2", "v2.0", "token"]),
                scope: MICROSOFT_SCOPE,
                google: false,
            })
        }
        _ => Err(Error::Message(
            "OAuth クライアント ID またはテナントの設定を確認してください。".into(),
        )),
    }
}

pub fn random_id() -> Result<String> {
    let mut random = Zeroizing::new([0_u8; 32]);
    getrandom::fill(&mut *random)
        .map_err(|_| Error::Message("乱数を生成できませんでした。".into()))?;
    Ok(URL_SAFE_NO_PAD.encode(*random))
}

pub fn authorize(
    provider: &Provider,
    secrets: &Secrets,
    login_hint: &str,
    open_browser: impl FnOnce(&Url) -> Result<()>,
) -> Result<Tokens> {
    let mut endpoints = endpoints(provider)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| Error::Network)?;
    listener.set_nonblocking(true).map_err(|_| Error::Network)?;
    let port = listener.local_addr().map_err(|_| Error::Network)?.port();
    let host = if endpoints.google {
        "127.0.0.1"
    } else {
        "localhost"
    };
    let redirect = format!("http://{host}:{port}/");
    let state = Zeroizing::new(random_id()?);
    let verifier = Zeroizing::new(random_id()?);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    {
        let mut query = endpoints.authorize.query_pairs_mut();
        query.extend_pairs([
            ("client_id", endpoints.id),
            ("redirect_uri", redirect.as_str()),
            ("response_type", "code"),
            ("scope", endpoints.scope),
            ("state", state.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
        ]);
        if !login_hint.is_empty() {
            query.append_pair("login_hint", login_hint);
        }
        if endpoints.google {
            query
                .append_pair("access_type", "offline")
                .append_pair("prompt", "consent");
        } else {
            query
                .append_pair("response_mode", "query")
                .append_pair("prompt", "select_account");
        }
    }
    open_browser(&endpoints.authorize)?;
    let code = Zeroizing::new(wait_for_code(&listener, &state)?);
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("code_verifier", verifier.as_str()),
        ("client_id", endpoints.id),
    ];
    if endpoints.google && !secrets.client_secret.is_empty() {
        form.push(("client_secret", &secrets.client_secret));
    }
    http::json(
        http::agent().post(endpoints.token.as_str()).send_form(form),
        128 * 1024,
    )
}

pub(crate) fn refresh(
    agent: &ureq::Agent,
    provider: &Provider,
    secrets: &Secrets,
) -> Result<Tokens> {
    if secrets.refresh_token.is_empty() {
        return Err(Error::SignIn);
    }
    let endpoints = endpoints(provider)?;
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", secrets.refresh_token.as_str()),
        ("client_id", endpoints.id),
    ];
    if endpoints.google {
        if !secrets.client_secret.is_empty() {
            form.push(("client_secret", &secrets.client_secret));
        }
    } else {
        form.push(("scope", endpoints.scope));
    }
    match http::json(
        agent.post(endpoints.token.as_str()).send_form(form),
        128 * 1024,
    ) {
        Err(Error::Http(400 | 401)) => Err(Error::SignIn),
        result => result,
    }
}

fn callback(line: &str, expected_state: &str) -> Option<Result<String>> {
    let mut fields = line.split_whitespace();
    if fields.next()? != "GET" {
        return None;
    }
    let target = fields.next()?.strip_prefix("/?")?;
    let mut state = None;
    let mut code = None;
    let mut denied = false;
    for (key, value) in url::form_urlencoded::parse(target.as_bytes()) {
        match key.as_ref() {
            "state" => {
                if state.replace(value).is_some() {
                    return None;
                }
            }
            "code" => {
                if code.replace(value).is_some() {
                    return None;
                }
            }
            "error" => denied = true,
            _ => (),
        }
    }
    if state.as_deref()? != expected_state {
        return None;
    }
    if denied {
        Some(Err(Error::Message(
            "ブラウザーで認証が中止されたか、アクセスが許可されませんでした。".into(),
        )))
    } else {
        code.filter(|code| !code.is_empty())
            .map(|code| Ok(code.into_owned()))
    }
}

fn request(stream: &mut TcpStream, state: &str) -> Option<Result<String>> {
    stream.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .ok()?;
    let mut line = String::new();
    BufReader::new(&mut *stream)
        .take(8192)
        .read_line(&mut line)
        .ok()?;
    let result = callback(&line, state);
    let (status, message) = match &result {
        Some(Ok(_)) => ("200 OK", "認証を受け付けました。yymail に戻ってください。"),
        Some(Err(_)) => ("200 OK", "認証が中止されました。yymail に戻ってください。"),
        None => ("400 Bad Request", "このリクエストは無効です。"),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{message}",
        message.len()
    );
    result
}

fn wait_for_code(listener: &TcpListener, state: &str) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(180);
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _)) => {
                if let Some(result) = request(&mut stream, state) {
                    return result;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(35));
            }
            Err(_) => return Err(Error::Network),
        }
    }
    Err(Error::Message(
        "ブラウザーからの認証を受け取れませんでした。もう一度ログインしてください。".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_requires_the_expected_path_state_and_unique_code() {
        assert!(callback("GET /?code=a&state=other HTTP/1.1", "s").is_none());
        assert!(callback("GET /other?code=a&state=s HTTP/1.1", "s").is_none());
        assert!(callback("GET /?code=a&code=b&state=s HTTP/1.1", "s").is_none());
        assert_eq!(
            callback("GET /?code=a%2Bb&state=s HTTP/1.1", "s")
                .unwrap()
                .unwrap(),
            "a+b"
        );
        assert!(
            callback("GET /?error=access_denied&state=s HTTP/1.1", "s")
                .unwrap()
                .is_err()
        );
    }
}

use crate::{Error, Result};
use serde::de::DeserializeOwned;
use std::{sync::Arc, time::Duration};
use ureq::http::Response;
use url::Url;

pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(20)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .unversioned_rustls_crypto_provider(Arc::new(yy_tls_crypto::provider()))
                .build(),
        )
        .build()
        .new_agent()
}

pub fn url(base: &str, segments: &[&str]) -> Url {
    let mut url = Url::parse(base).expect("provider base URL");
    url.path_segments_mut()
        .expect("provider URL base")
        .pop_if_empty()
        .extend(segments);
    url
}

pub fn response(
    response: std::result::Result<Response<ureq::Body>, ureq::Error>,
) -> Result<ureq::Body> {
    match response {
        Ok(response) if response.status().is_success() => Ok(response.into_body()),
        Ok(response) => Err(Error::Http(response.status().as_u16())),
        Err(ureq::Error::StatusCode(code)) => Err(Error::Http(code)),
        Err(_) => Err(Error::Network),
    }
}

pub fn json<T: DeserializeOwned>(
    response_value: std::result::Result<Response<ureq::Body>, ureq::Error>,
    limit: usize,
) -> Result<T> {
    let bytes = bytes(response_value, limit)?;
    serde_json::from_slice(&bytes).map_err(|_| Error::Response)
}

pub fn bytes(
    response_value: std::result::Result<Response<ureq::Body>, ureq::Error>,
    limit: usize,
) -> Result<Vec<u8>> {
    response(response_value)?
        .with_config()
        .limit(limit as u64)
        .read_to_vec()
        .map_err(|_| Error::Response)
}

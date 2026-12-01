use crate::Error;
use reqwest::{Url, header::HeaderMap};
use serde_json::Value;
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::Mutex,
    time::{Duration, Instant},
};

pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
pub type TransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<Value>, Error>> + Send + 'a>>;

#[derive(Debug)]
pub struct Request {
    pub url: Url,
    pub headers: HeaderMap,
}

impl Request {
    pub fn new(endpoint: &str) -> Result<Self, Error> {
        Ok(Self {
            url: Url::parse(endpoint)
                .map_err(|_| Error::Config("Invalid source endpoint".into()))?,
            headers: HeaderMap::new(),
        })
    }
}

pub trait Transport: Send + Sync {
    fn get(&self, request: Request) -> TransportFuture<'_>;
}

pub struct Http {
    client: reqwest::Client,
    cooldowns: Mutex<HashMap<String, Instant>>,
}

impl Http {
    pub fn new() -> Result<Self, Error> {
        let client = reqwest::Client::builder()
            .https_only(true)
            .user_agent(concat!(
                "Capsule/",
                env!("CARGO_PKG_VERSION"),
                " (https://github.com/getcapsule/reimagined)"
            ))
            .timeout(Duration::from_secs(8))
            .redirect(redirect_policy())
            .build()
            .map_err(|_| Error::Network)?;
        Ok(Self {
            client,
            cooldowns: Mutex::new(HashMap::new()),
        })
    }

    async fn request(&self, request: Request) -> Result<Option<Value>, Error> {
        let origin = request.url.origin().ascii_serialization();
        let remaining = self
            .cooldowns
            .lock()
            .map_err(|_| Error::Network)?
            .get(&origin)
            .and_then(|until| until.checked_duration_since(Instant::now()));
        if let Some(delay) = remaining {
            return Err(Error::RateLimited(delay.as_secs().saturating_add(1)));
        }
        let mut response = self
            .client
            .get(request.url)
            .headers(request.headers)
            .send()
            .await
            .map_err(network_error)?;
        let code = response.status().as_u16();
        if code == 404 {
            return Ok(None);
        }
        if code == 429 {
            let seconds = retry_after(
                response
                    .headers()
                    .get("retry-after")
                    .and_then(|s| s.to_str().ok()),
            );
            let until = Instant::now()
                .checked_add(Duration::from_secs(seconds))
                .ok_or(Error::Invalid("Retry-After exceeds clock range"))?;
            self.cooldowns
                .lock()
                .map_err(|_| Error::Network)?
                .insert(origin, until);
            return Err(Error::RateLimited(seconds));
        }
        if !(200..300).contains(&code) {
            return Err(Error::Http(code));
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_RESPONSE_BYTES as u64)
        {
            return Err(Error::TooLarge);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network_error)? {
            if chunk.len() > MAX_RESPONSE_BYTES.saturating_sub(bytes.len()) {
                return Err(Error::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| Error::Invalid("Expected JSON response"))
    }
}

impl Transport for Http {
    fn get(&self, request: Request) -> TransportFuture<'_> {
        Box::pin(self.request(request))
    }
}

fn network_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        Error::Timeout
    } else {
        Error::Network
    }
}

fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() < 3
            && attempt
                .previous()
                .first()
                .is_some_and(|first| first.origin() == attempt.url().origin())
        {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

fn retry_after(value: Option<&str>) -> u64 {
    let Some(value) = value else {
        return 60;
    };
    if let Ok(seconds) = value.parse() {
        return seconds;
    }
    time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc2822)
        .ok()
        .map(|until| {
            (until - time::OffsetDateTime::now_utc())
                .whole_seconds()
                .max(1) as u64
        })
        .unwrap_or(60)
}

#[cfg(test)]
mod tests;

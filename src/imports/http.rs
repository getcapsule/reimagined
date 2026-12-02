//! Bounded, cancellable access to official metadata APIs. Never returns raw HTTP
//! errors: those may contain a YouTube API key in the request URL.
use super::model::Platform;
use serde_json::Value;
use std::{future::Future, pin::Pin};
use tokio::sync::watch;

#[derive(Clone)]
pub struct Cancellation(
    watch::Sender<bool>,
    std::sync::Arc<std::sync::OnceLock<Result<super::public_http::Transport, String>>>,
);
impl Default for Cancellation {
    fn default() -> Self {
        Self(watch::channel(false).0, std::sync::Arc::default())
    }
}
impl Cancellation {
    pub(super) fn transport(&self) -> Result<&super::public_http::Transport, String> {
        self.1
            .get_or_init(super::public_http::Transport::new)
            .as_ref()
            .map_err(Clone::clone)
    }
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }
    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }
    pub async fn cancelled(&self) {
        let mut receiver = self.0.subscribe();
        loop {
            if *receiver.borrow_and_update() {
                return;
            }
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.is_cancelled() {
            Err("Import cancelled.".into())
        } else {
            Ok(())
        }
    }
}

pub(crate) type JsonFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, String>> + Send + 'a>>;
pub(crate) trait JsonTransport: Send + Sync {
    fn get<'a>(
        &'a self,
        platform: Platform,
        path: &'a str,
        authorization: Option<&'a str>,
        cancel: &'a Cancellation,
    ) -> JsonFuture<'a>;
}

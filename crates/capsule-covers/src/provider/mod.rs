mod deezer;
mod musicbrainz;

use crate::config::{COVER_ART_ARCHIVE, MUSICBRAINZ_RATE_LIMIT};
use reqwest::Client;
use std::sync::{Arc, Mutex};
use tokio::time::Instant;

#[derive(Debug, Clone, Default)]
pub struct Candidates {
    urls: Vec<String>,
}

impl Candidates {
    fn push(&mut self, url: String) {
        if !self.urls.contains(&url) {
            self.urls.push(url);
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.urls.iter().map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.urls.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct Provider {
    http: Client,
    next_request: Arc<Mutex<Instant>>,
}

impl Provider {
    pub fn new(http: Client) -> Self {
        Self {
            http,
            next_request: Arc::new(Mutex::new(Instant::now())),
        }
    }

    pub async fn candidates(
        &self,
        title: &str,
        artist: &str,
        duration_ms: Option<u64>,
    ) -> Candidates {
        let mut candidates = Candidates::default();
        if title.trim().is_empty() || artist.trim().is_empty() {
            return candidates;
        }
        self.throttle().await;
        if let Ok((release_group, release)) =
            musicbrainz::find_release(&self.http, title, artist).await
        {
            if let Some(release) = &release {
                candidates.push(format!("{COVER_ART_ARCHIVE}/release/{release}/front-1200"));
                candidates.push(format!("{COVER_ART_ARCHIVE}/release/{release}/front-500"));
            }
            if let Some(group) = release_group {
                candidates.push(format!(
                    "{COVER_ART_ARCHIVE}/release-group/{group}/front-500"
                ));
            }
        }
        if let Ok(Some(url)) = deezer::search_album(&self.http, title, artist, duration_ms).await {
            candidates.push(url);
        }
        candidates
    }

    async fn throttle(&self) {
        let wait = {
            let mut next = self.next_request.lock().unwrap();
            let now = Instant::now();
            let ready = *next;
            *next = now.max(ready) + MUSICBRAINZ_RATE_LIMIT;
            ready.saturating_duration_since(now)
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

impl Default for Provider {
    fn default() -> Self {
        Self::new(Client::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires MusicBrainz and Deezer network"]
    async fn live_lookup_returns_cover_candidates() {
        let provider = Provider::new(Client::new());
        let candidates = provider
            .candidates("Louise", "TV Girl", Some(201_000))
            .await;
        assert!(!candidates.is_empty());
        assert!(candidates.iter().any(|url| url.starts_with("https://")));
    }
}

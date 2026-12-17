use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CoverKey {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
}

impl CoverKey {
    pub fn new(title: &str, artist: &str, album: Option<&str>, duration_ms: Option<u64>) -> Self {
        Self {
            title: normalize(title),
            artist: normalize(artist),
            album: album.map(normalize),
            duration_ms,
        }
    }

    pub fn to_storage_key(&self) -> String {
        let mut parts = vec![self.title.clone(), self.artist.clone()];
        if let Some(album) = &self.album {
            parts.push(album.clone());
        }
        if let Some(duration) = self.duration_ms {
            parts.push(duration.to_string());
        }
        parts.join("\u{1f}")
    }

    pub fn from_storage_key(key: &str) -> Option<Self> {
        let mut parts = key.split('\u{1f}');
        let title = parts.next()?;
        let artist = parts.next()?;
        let album = parts.next().map(str::to_owned);
        let duration_ms = parts.next().and_then(|value| value.parse().ok());
        Some(Self {
            title: title.to_owned(),
            artist: artist.to_owned(),
            album,
            duration_ms,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheEntry {
    pub url: Option<String>,
    pub created: u64,
    pub modified: u64,
}

impl CacheEntry {
    pub fn new(url: Option<String>) -> Self {
        let now = now();
        Self {
            url,
            created: now,
            modified: now,
        }
    }

    pub fn is_expired(&self, ttl: Duration) -> bool {
        now().saturating_sub(self.modified) > ttl.as_secs()
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ')
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

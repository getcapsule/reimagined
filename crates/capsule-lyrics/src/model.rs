use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProviderId(String);

impl ProviderId {
    pub fn new(value: impl Into<String>) -> Result<Self, Error> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(Error::Config(
                "Source IDs must contain 1-64 lowercase letters, digits, or hyphens".into(),
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ProviderId {
    type Error = Error;
    fn try_from(value: String) -> Result<Self, Error> {
        Self::new(value)
    }
}
impl From<ProviderId> for String {
    fn from(value: ProviderId) -> Self {
        value.0
    }
}
impl std::fmt::Display for ProviderId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrackKey(String);
impl TrackKey {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlaybackId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub key: TrackKey,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Automatic,
    Source(ProviderId),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Candidate {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    pub instrumental: bool,
    pub plain: Option<String>,
    pub synced: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lyrics {
    Plain(String),
    Synced(crate::SyncedLyrics),
    Instrumental,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    pub lyrics: Lyrics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Fresh,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultLyrics {
    pub provider: ProviderId,
    pub document: Document,
    pub freshness: Freshness,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Loading,
    Ready {
        result: ResultLyrics,
        searching_synced: bool,
    },
    Instrumental(ResultLyrics),
    MissingMetadata,
    SourceUnavailable(ProviderId),
    NotFound,
    Failed(Vec<ProviderFailure>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub playback: PlaybackId,
    pub state: State,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderFailure {
    pub provider: ProviderId,
    pub reason: String,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Source configuration: {0}")]
    Config(String),
    #[error("Missing credential environment variable: {0}")]
    MissingCredential(String),
    #[error("Lyrics request timed out")]
    Timeout,
    #[error("Lyrics request failed")]
    Network,
    #[error("Lyrics source returned HTTP {0}")]
    Http(u16),
    #[error("Lyrics source is rate limited for {0} seconds")]
    RateLimited(u64),
    #[error("Lyrics response exceeds the size limit")]
    TooLarge,
    #[error("Invalid lyrics response: {0}")]
    Invalid(&'static str),
    #[error("Lyrics cache: {0}")]
    Cache(#[from] rusqlite::Error),
    #[error("Lyrics data could not be decoded")]
    Json(#[from] serde_json::Error),
    #[error("Lyrics storage task failed")]
    StorageTask,
    #[error("Lyrics configuration file could not be read")]
    Io(#[from] std::io::Error),
}

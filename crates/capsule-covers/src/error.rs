use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("Cover configuration is invalid")]
    Config,
    #[error("Cover request timed out")]
    Timeout,
    #[error("Cover request failed")]
    Network,
    #[error("Cover source returned HTTP {0}")]
    Http(u16),
    #[error("Cover source is rate limited for {0} seconds")]
    RateLimited(u64),
    #[error("Cover response exceeds the size limit")]
    TooLarge,
    #[error("Invalid cover response: {0}")]
    Invalid(&'static str),
    #[error("Cover image could not be decoded")]
    Image,
    #[error("Cover cache: {0}")]
    Cache(#[from] rusqlite::Error),
    #[error("Cover response is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Cover storage task failed")]
    StorageTask,
    #[error("Cover cache could not be read")]
    Io(#[from] std::io::Error),
    #[error("Cover HTTP request failed: {0}")]
    HttpReq(#[from] reqwest::Error),
}

impl Error {
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::Timeout | Self::Network | Self::Http(_) | Self::RateLimited(_)
        )
    }
}

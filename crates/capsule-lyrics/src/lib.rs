mod cache;
mod config;
mod http;
mod lrc;
mod matching;
mod model;
mod provider;
mod providers;
mod service;

pub use cache::{Cache, CacheEntry, Preferences, SourcePreference};
pub use config::{ApiConfig, DurationUnit, HeaderConfig, ResponseMapping, load_configs};
pub use http::{Http, Request, Transport, TransportFuture};
pub use lrc::{Line, SyncedLyrics, Word, parse_lrc};
pub use matching::Mismatch;
pub(crate) use matching::normalize;
pub use model::*;
pub use provider::{Provider, ProviderFuture};
pub use providers::builtins;
pub use service::{Service, SourceInfo};

#[cfg(test)]
mod provider_tests;
#[cfg(test)]
mod tests;

pub mod cache;
mod config;
mod error;
pub mod processor;
pub mod provider;
mod service;

pub use cache::CoverCache;
pub use error::Error;
pub use processor::{is_valid_for_discord, process, resize_to_square, to_discord_dimensions};
pub use provider::{Candidates, Provider};
pub use service::{Cover, Service};

pub type Result<T> = std::result::Result<T, Error>;

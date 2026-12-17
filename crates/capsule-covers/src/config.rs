use std::time::Duration;

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
pub const MUSICBRAINZ_RATE_LIMIT: Duration = Duration::from_millis(1100);
pub const MAX_CACHE_ENTRIES: i64 = 1000;
pub const MAX_CACHE_BYTES: i64 = 64 * 1024 * 1024;
pub const CACHE_TTL: Duration = Duration::from_secs(60 * 60 * 24 * 30);
pub const USER_AGENT: &str = "Capsule/1.5.0 (saint@afra.id)";
pub const COVER_ART_ARCHIVE: &str = "https://coverartarchive.org";
pub const DISCORD_MAX_DIMENSION: u32 = 512;
pub const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;

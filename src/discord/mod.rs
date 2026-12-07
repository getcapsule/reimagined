mod activity;
mod ipc;
mod manager;
mod preference;

pub use activity::{NowPlaying, PlaybackState, TrackPresence};
pub use manager::{DiscordPresence, configured};
pub use preference::Preference;

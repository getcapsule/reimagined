use discord_rich_presence::activity::{
    Activity, ActivityType, Assets, Button, StatusDisplayType, Timestamps,
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CAPSULE_URL: &str = "https://github.com/getcapsule/reimagined/releases";
const FALLBACK_ARTWORK: &str = "capsule";
const MAX_TEXT: usize = 128;
const MAX_URL: usize = 512;
const YOUTUBE_THUMBNAILS: [&str; 2] = ["https://i.ytimg.com/vi/", "https://img.youtube.com/vi/"];
const HIGH_RES_THUMBNAILS: [&str; 2] = ["maxresdefault.jpg", "hq720.jpg"];
const DEFAULT_THUMBNAIL: &str = "mqdefault.jpg";
const CROP_SERVICE: &str = "https://wsrv.nl/";
const SQUARE_SIDE: u32 = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackPresence {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub artwork: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Playing { position: Duration },
    Paused { position: Duration },
}

impl PlaybackState {
    pub fn position(self) -> Duration {
        match self {
            Self::Playing { position } | Self::Paused { position } => position,
        }
    }

    pub fn playing(self) -> bool {
        matches!(self, Self::Playing { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NowPlaying {
    pub track: TrackPresence,
    pub state: PlaybackState,
    pub duration: Option<Duration>,
}

pub fn activity(now: &NowPlaying, at: SystemTime) -> Activity<'static> {
    let title = clip(&now.track.title, MAX_TEXT, "Unknown track");
    let artist = clip(&now.track.artist, MAX_TEXT, "Unknown artist");
    let album = now
        .track
        .album
        .as_deref()
        .map(|album| clip(album, MAX_TEXT, ""))
        .filter(|album| {
            let album = album.as_str();
            !album.is_empty() && album != artist.as_str() && album != title.as_str()
        });
    let artwork = artwork_url(now.track.artwork.as_deref());
    let mut assets = Assets::new().large_image(artwork);
    if let Some(album) = album {
        assets = assets.large_text(album);
    }
    Activity::new()
        .activity_type(ActivityType::Listening)
        // Discord's status text defaults to the application name; showing the state
        // field puts the artist in the member list, the way Spotify does.
        .status_display_type(StatusDisplayType::State)
        .details(title)
        .state(state_line(now, &artist))
        .assets(assets)
        .buttons(vec![Button::new("Get capsule", CAPSULE_URL)])
        .timestamps(timestamps(now, at))
}

fn state_line(now: &NowPlaying, artist: &str) -> String {
    // Discord timestamps always advance, so a paused track freezes its position in the text.
    match now.state {
        PlaybackState::Playing { .. } => artist.to_owned(),
        PlaybackState::Paused { position } if position.is_zero() => {
            clip(&format!("Paused - {artist}"), MAX_TEXT, "Paused")
        }
        PlaybackState::Paused { position } => clip(
            &format!("Paused - {artist} ({})", clock(position)),
            MAX_TEXT,
            "Paused",
        ),
    }
}

fn clock(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn artwork_url(source: Option<&str>) -> String {
    source
        .and_then(square_artwork)
        .unwrap_or_else(|| FALLBACK_ARTWORK.to_owned())
}

/// Discord letterboxes artwork in a square slot, so YouTube's 16:9 frames are
/// center cropped instead of showing bars. The crop service caches the result.
fn square_artwork(url: &str) -> Option<String> {
    let url = url.trim();
    if !remote_image(url) {
        return None;
    }
    let Some((id, file)) = youtube_thumbnail(url) else {
        return Some(url.to_owned());
    };
    let source = if HIGH_RES_THUMBNAILS.contains(&file) {
        file
    } else {
        DEFAULT_THUMBNAIL
    };
    Some(format!(
        "{CROP_SERVICE}?url=i.ytimg.com/vi/{id}/{source}&w={SQUARE_SIDE}&h={SQUARE_SIDE}&fit=cover&output=jpg"
    ))
}

fn youtube_thumbnail(url: &str) -> Option<(&str, &str)> {
    let rest = YOUTUBE_THUMBNAILS
        .iter()
        .find_map(|prefix| url.strip_prefix(prefix))?;
    let (id, file) = rest.split_once('/')?;
    let file = file.split('?').next().unwrap_or(file);
    let valid = id.len() == 11
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    valid.then_some((id, file))
}

/// Discord draws its own counting timer when the timestamps are missing, even
/// while paused. Only a start/end pair replaces that counter with a progress
/// bar, so a paused card keeps the pair anchored at the frozen position and the
/// manager republishes it to put the bar back where it belongs.
fn timestamps(now: &NowPlaying, at: SystemTime) -> Timestamps {
    let position = now.state.position();
    let start = unix_millis(at).saturating_sub(millis(position));
    let mut stamps = Timestamps::new().start(start);
    if let Some(duration) = now.duration.filter(|duration| *duration > position) {
        stamps = stamps.end(start.saturating_add(millis(duration)));
    }
    stamps
}

fn unix_millis(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

fn remote_image(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://")) && url.len() <= MAX_URL
}

fn clip(value: &str, limit: usize, fallback: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return fallback.to_owned();
    }
    if value.chars().count() <= limit {
        return value.to_owned();
    }
    let mut clipped: String = value.chars().take(limit - 3).collect();
    clipped.push_str("...");
    clipped
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn track() -> TrackPresence {
        TrackPresence {
            title: "Weird Fishes".into(),
            artist: "Radiohead".into(),
            album: Some("In Rainbows".into()),
            artwork: Some("https://i.ytimg.com/vi/V_Ydoe4Q-Gg/hqdefault.jpg".into()),
        }
    }

    fn encode(now: &NowPlaying, at: SystemTime) -> Value {
        serde_json::to_value(activity(now, at)).expect("activity JSON")
    }

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn cropped(source: &str) -> String {
        format!(
            "https://wsrv.nl/?url=i.ytimg.com/vi/V_Ydoe4Q-Gg/{source}&w=512&h=512&fit=cover&output=jpg"
        )
    }

    #[test]
    fn playing_activity_uses_listening_type_and_playback_progress() {
        let now = NowPlaying {
            track: track(),
            state: PlaybackState::Playing {
                position: Duration::from_secs(20),
            },
            duration: Some(Duration::from_secs(200)),
        };
        let value = encode(&now, at(1_000));
        assert_eq!(value["type"], json!(2));
        assert_eq!(
            value["status_display_type"],
            json!(1),
            "the member list shows the state field, not the app name"
        );
        assert_eq!(value["details"], json!("Weird Fishes"));
        assert_eq!(value["state"], json!("Radiohead"));
        assert_eq!(
            value["assets"]["large_image"],
            json!(cropped("mqdefault.jpg"))
        );
        assert_eq!(value["assets"]["large_text"], json!("In Rainbows"));
        assert_eq!(
            value["timestamps"],
            json!({ "start": 980_000, "end": 1_180_000 })
        );
        assert_eq!(occurrences(&value, "Weird Fishes"), 1);
        assert_eq!(occurrences(&value, "Radiohead"), 1);
        assert_eq!(
            value["buttons"],
            json!([{
                "label": "Get capsule",
                "url": CAPSULE_URL
            }])
        );
    }

    #[test]
    fn paused_activity_anchors_the_progress_bar_at_the_frozen_position() {
        let now = NowPlaying {
            track: track(),
            state: PlaybackState::Paused {
                position: Duration::from_secs(65),
            },
            duration: Some(Duration::from_secs(200)),
        };
        let value = encode(&now, at(1_000));
        assert_eq!(
            value["timestamps"],
            json!({ "start": 935_000, "end": 1_135_000 }),
            "a start/end pair suppresses Discord's own counting timer"
        );
        assert_eq!(value["state"], json!("Paused - Radiohead (1:05)"));
        assert_eq!(value["details"], json!("Weird Fishes"));
        assert_eq!(occurrences(&value, "Weird Fishes"), 1);
        assert_eq!(occurrences(&value, "Radiohead"), 1);
    }

    #[test]
    fn paused_activity_shows_the_stopped_position_instead_of_zero() {
        let now = NowPlaying {
            track: track(),
            state: PlaybackState::Paused {
                position: Duration::from_secs(79),
            },
            duration: Some(Duration::from_secs(200)),
        };
        let value = encode(&now, at(1_000));
        assert_eq!(
            value["timestamps"],
            json!({ "start": 921_000, "end": 1_121_000 })
        );
        assert_eq!(value["state"], json!("Paused - Radiohead (1:19)"));
        assert!(!value["state"].as_str().unwrap().contains("0:00"));
    }

    #[test]
    fn resuming_from_pause_anchors_the_timestamp_to_the_stored_position() {
        let now = NowPlaying {
            track: track(),
            state: PlaybackState::Playing {
                position: Duration::from_secs(79),
            },
            duration: Some(Duration::from_secs(200)),
        };
        let value = encode(&now, at(1_000));
        assert_eq!(
            value["timestamps"],
            json!({ "start": 921_000, "end": 1_121_000 })
        );
        assert_eq!(value["state"], json!("Radiohead"));
    }

    #[test]
    fn seeking_moves_the_timestamp_to_the_new_position() {
        let now = NowPlaying {
            track: track(),
            state: PlaybackState::Playing {
                position: Duration::from_secs(120),
            },
            duration: Some(Duration::from_secs(200)),
        };
        let value = encode(&now, at(1_000));
        assert_eq!(
            value["timestamps"],
            json!({ "start": 880_000, "end": 1_080_000 })
        );
    }

    #[test]
    fn a_new_track_restarts_the_timestamp_at_zero_progress() {
        let value = encode(
            &NowPlaying {
                track: track(),
                state: PlaybackState::Playing {
                    position: Duration::ZERO,
                },
                duration: Some(Duration::from_secs(200)),
            },
            at(1_000),
        );
        assert_eq!(
            value["timestamps"],
            json!({ "start": 1_000_000, "end": 1_200_000 })
        );
    }

    #[test]
    fn missing_artwork_falls_back_to_the_application_asset() {
        let mut song = track();
        song.artwork = Some("file:///music/cover.jpg".into());
        let now = NowPlaying {
            track: song,
            state: PlaybackState::Playing {
                position: Duration::ZERO,
            },
            duration: None,
        };
        let value = encode(&now, at(10));
        assert_eq!(value["assets"]["large_image"], json!(FALLBACK_ARTWORK));
        assert_eq!(
            value["timestamps"],
            json!({ "start": 10_000 }),
            "unknown duration must not invent an end timestamp"
        );
    }

    #[test]
    fn local_track_keeps_only_the_get_capsule_button() {
        let mut song = track();
        song.artwork = None;
        song.album = None;
        let now = NowPlaying {
            track: song,
            state: PlaybackState::Paused {
                position: Duration::ZERO,
            },
            duration: None,
        };
        let value = encode(&now, at(1));
        assert!(
            value["assets"].get("large_text").is_none(),
            "the artist is already in the state line"
        );
        assert_eq!(
            value["buttons"],
            json!([{ "label": "Get capsule", "url": CAPSULE_URL }])
        );
        assert_eq!(value["buttons"].as_array().map(Vec::len), Some(1));
        assert_eq!(value["state"], json!("Paused - Radiohead"));
        assert_eq!(occurrences(&value, "Radiohead"), 1);
    }

    #[test]
    fn long_fields_are_clipped_to_discord_limits() {
        let mut song = track();
        song.title = "a".repeat(200);
        song.artist = "b".repeat(200);
        song.album = Some("c".repeat(200));
        let now = NowPlaying {
            track: song,
            state: PlaybackState::Playing {
                position: Duration::ZERO,
            },
            duration: None,
        };
        let value = encode(&now, at(1));
        for field in [
            value["details"].as_str().unwrap(),
            value["state"].as_str().unwrap(),
            value["assets"]["large_text"].as_str().unwrap(),
        ] {
            assert_eq!(field.chars().count(), MAX_TEXT);
            assert!(field.ends_with("..."));
        }
    }

    #[test]
    fn empty_track_fields_use_readable_fallbacks() {
        let now = NowPlaying {
            track: TrackPresence {
                title: "  ".into(),
                artist: String::new(),
                album: Some(String::new()),
                artwork: None,
            },
            state: PlaybackState::Paused {
                position: Duration::ZERO,
            },
            duration: None,
        };
        let value = encode(&now, at(1));
        assert_eq!(value["details"], json!("Unknown track"));
        assert_eq!(value["state"], json!("Paused - Unknown artist"));
        assert!(value["assets"].get("large_text").is_none());
    }

    #[test]
    fn letterboxed_youtube_thumbnails_use_a_clean_square_crop_source() {
        let mut song = track();
        for letterboxed in [
            "https://i.ytimg.com/vi/V_Ydoe4Q-Gg/hqdefault.jpg",
            "https://i.ytimg.com/vi/V_Ydoe4Q-Gg/sddefault.jpg?sqp=abc",
            "https://img.youtube.com/vi/V_Ydoe4Q-Gg/default.jpg",
        ] {
            song.artwork = Some(letterboxed.into());
            let value = encode(
                &NowPlaying {
                    track: song.clone(),
                    state: PlaybackState::Playing {
                        position: Duration::ZERO,
                    },
                    duration: None,
                },
                at(1),
            );
            assert_eq!(
                value["assets"]["large_image"],
                json!(cropped("mqdefault.jpg")),
                "4:3 frames carry black bars, so crop a 16:9 frame instead"
            );
        }
    }

    #[test]
    fn max_resolution_frames_keep_their_detail_when_cropped() {
        let mut song = track();
        for source in ["maxresdefault.jpg", "hq720.jpg"] {
            song.artwork = Some(format!("https://i.ytimg.com/vi/V_Ydoe4Q-Gg/{source}"));
            let value = encode(
                &NowPlaying {
                    track: song.clone(),
                    state: PlaybackState::Playing {
                        position: Duration::ZERO,
                    },
                    duration: None,
                },
                at(1),
            );
            assert_eq!(value["assets"]["large_image"], json!(cropped(source)));
        }
    }

    #[test]
    fn square_artwork_passes_through_untouched() {
        let mut song = track();
        song.artwork = Some("https://lh3.googleusercontent.com/cover=w544-h544-l90-rj".into());
        let value = encode(
            &NowPlaying {
                track: song,
                state: PlaybackState::Playing {
                    position: Duration::ZERO,
                },
                duration: None,
            },
            at(1),
        );
        assert_eq!(
            value["assets"]["large_image"],
            json!("https://lh3.googleusercontent.com/cover=w544-h544-l90-rj")
        );
    }

    #[test]
    fn duplicated_album_tags_do_not_repeat_the_artist() {
        let mut song = track();
        song.album = Some("Radiohead".into());
        let value = encode(
            &NowPlaying {
                track: song,
                state: PlaybackState::Playing {
                    position: Duration::ZERO,
                },
                duration: None,
            },
            at(1),
        );
        assert!(value["assets"].get("large_text").is_none());
        assert_eq!(occurrences(&value, "Radiohead"), 1);
    }

    fn occurrences(value: &Value, needle: &str) -> usize {
        value.to_string().matches(needle).count()
    }
}

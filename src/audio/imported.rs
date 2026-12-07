use super::{AudioError, AudioSource, MediaSource, Source, YouTubeSource};
use crate::{
    imports::ImportedTrack,
    providers::youtube::{Track, Youtube},
};
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

#[derive(Debug, Clone)]
pub struct ImportedSource {
    pub track: ImportedTrack,
    resolved: Arc<Mutex<Option<YouTubeSource>>>,
}
impl From<ImportedTrack> for ImportedSource {
    fn from(track: ImportedTrack) -> Self {
        Self {
            track,
            resolved: Arc::default(),
        }
    }
}
impl AudioSource for ImportedSource {
    fn open_media(&self) -> Result<Box<dyn MediaSource>, AudioError> {
        self.open_cancellable(Arc::default())
    }

    fn open_cancellable(
        &self,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Box<dyn MediaSource>, AudioError> {
        let cached = self
            .resolved
            .lock()
            .map_err(|_| io::Error::other("Playlist playback cache failed"))?
            .clone();
        let source = if let Some(source) = cached {
            source
        } else {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let metadata = &self.track.metadata;
            let tracks = runtime
                .block_on(Youtube::default().search_music(
                    &format!(
                        "{} {}",
                        metadata.artists.join(" "),
                        recording_title(&metadata.title, &metadata.artists)
                    ),
                    8,
                ))
                .map_err(|error| io::Error::other(error.to_string()))?;
            let matched = tracks.into_iter().find(|track| compatible(&self.track, track))
                .ok_or_else(|| io::Error::other("No matching YouTube Music recording found for this imported song. Try searching for another version."))?;
            let source: YouTubeSource = matched.into();
            *self
                .resolved
                .lock()
                .map_err(|_| io::Error::other("Playlist playback cache failed"))? =
                Some(source.clone());
            source
        };
        if cancelled.load(Relaxed) {
            return Err(AudioError::Disconnected);
        }
        Source::YouTube(source).open_cancellable(cancelled)
    }
}

fn normalized(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
fn compatible(imported: &ImportedTrack, track: &Track) -> bool {
    let metadata = &imported.metadata;
    let artist = normalized(track.artist.trim_end_matches(" - Topic"));
    normalized(recording_title(&metadata.title, &metadata.artists)) == normalized(&track.title)
        && (metadata
            .artists
            .iter()
            .any(|value| !value.trim().is_empty() && normalized(value) == artist)
            || (!artist.is_empty() && normalized(&metadata.artists.join(" & ")) == artist))
        && metadata
            .duration_ms
            .zip(track.duration)
            .is_none_or(|(wanted, actual)| wanted.abs_diff(actual.as_millis() as u64) <= 3000)
}

fn recording_title<'a>(title: &'a str, artists: &[String]) -> &'a str {
    if let Some((artist, song)) = title.split_once(" - ")
        && !song.trim().is_empty()
        && artists
            .iter()
            .any(|value| normalized(value) == normalized(artist))
    {
        return song.trim();
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imports_match_music_metadata_without_accepting_wrong_recordings() {
        let wanted = crate::imports::model::fixture("a", "Song");
        let mut candidate = Track {
            id: "V_Ydoe4Q-Gg".to_owned().try_into().unwrap(),
            title: "Song".into(),
            artist: "Artist".into(),
            thumbnail: None,
            duration: Some(std::time::Duration::from_secs(200)),
        };
        assert!(compatible(&wanted, &candidate));
        let mut prefixed = wanted.clone();
        prefixed.metadata.title = "Artist - Song".into();
        assert!(compatible(&prefixed, &candidate));
        candidate.title = "Song (Live)".into();
        assert!(!compatible(&wanted, &candidate));
        candidate.title = "Song".into();
        candidate.artist = "Other artist".into();
        assert!(!compatible(&wanted, &candidate));
        candidate.artist = "Artist".into();
        candidate.duration = Some(std::time::Duration::from_secs(240));
        assert!(!compatible(&wanted, &candidate));
    }
}

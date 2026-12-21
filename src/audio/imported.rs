use super::{AudioError, AudioSource, MediaSource, Source, YouTubeSource};
use crate::{imports::ImportedTrack, providers::youtube::Youtube};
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
impl ImportedSource {
    pub fn resolved_video_id(&self) -> Option<crate::providers::youtube::VideoId> {
        self.resolved
            .lock()
            .ok()?
            .as_ref()
            .map(|source| source.id.clone())
    }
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
            let matched = runtime
                .block_on(crate::providers::youtube::music::match_recording(
                    &Youtube::default(),
                    &self.track.metadata,
                ))
                .map_err(|error| io::Error::other(error.to_string()))?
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

#[cfg(test)]
mod tests {
    use crate::providers::youtube::{Track, music::compatible};
    #[test]
    fn imports_match_music_metadata_without_accepting_wrong_recordings() {
        let wanted = crate::imports::model::fixture("a", "Song");
        let mut candidate = Track {
            id: "V_Ydoe4Q-Gg".to_owned().try_into().unwrap(),
            title: "Song".into(),
            artist: "Artist".into(),
            album: None,
            thumbnail: None,
            duration: Some(std::time::Duration::from_secs(200)),
        };
        assert!(compatible(&wanted.metadata, &candidate));
        let mut prefixed = wanted.clone();
        prefixed.metadata.title = "Artist - Song".into();
        assert!(compatible(&prefixed.metadata, &candidate));
        candidate.title = "Song (Live)".into();
        assert!(!compatible(&wanted.metadata, &candidate));
        candidate.title = "Song".into();
        candidate.artist = "Other artist".into();
        assert!(!compatible(&wanted.metadata, &candidate));
        candidate.artist = "Artist".into();
        candidate.duration = Some(std::time::Duration::from_secs(240));
        assert!(!compatible(&wanted.metadata, &candidate));
    }
}

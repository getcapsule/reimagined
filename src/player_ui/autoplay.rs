use super::{App, Message, QueueItem, Source, Transport};
use capsule::{
    audio::YouTubeSource,
    imports::model::Metadata,
    providers::youtube::{RadioCursor, RadioPage, RadioSeed, VideoId},
};
use iced::Task;
use std::{collections::VecDeque, path::Path, time::Duration};

const PREFERENCE: &str = "autoplay";
const PREVIEW_COUNT: usize = 5;
const HISTORY_COUNT: usize = 60;
const MAX_EMPTY_PAGES: u8 = 3;
const PREPARE_BEFORE_END: Duration = Duration::from_secs(20);

#[derive(Default)]
pub(super) struct Autoplay {
    pub(super) enabled: bool,
    pub(super) preference_error: Option<String>,
    revision: u64,
    pub(super) continuing: bool,
    radio: Option<Radio>,
    last_playback: Option<u64>,
    recent: VecDeque<Recording>,
}

struct Radio {
    page: Page,
    upcoming: VecDeque<YouTubeSource>,
    prepared: Option<VideoId>,
    empty_pages: u8,
}

enum Page {
    Loading,
    More(RadioCursor),
    Exhausted,
}

struct Recording {
    id: Option<VideoId>,
    artist: String,
    title: String,
}

impl Recording {
    fn new(id: Option<VideoId>, artist: &str, title: &str) -> Self {
        Self {
            id,
            artist: normalize(artist.trim_end_matches(" - Topic")),
            title: normalize(title),
        }
    }

    fn matches(&self, other: &Self) -> bool {
        (self.id.is_some() && self.id == other.id)
            || (!self.artist.is_empty()
                && !self.title.is_empty()
                && self.artist == other.artist
                && self.title == other.title)
    }
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

impl Autoplay {
    pub(super) fn load() -> Self {
        Self {
            enabled: capsule::library::data_dir().is_ok_and(|dir| read_preference(&dir)),
            ..Self::default()
        }
    }

    pub(super) fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.reset();
        self.preference_error = capsule::library::data_dir()
            .map_err(|error| error.to_string())
            .and_then(|dir| save_preference(&dir, enabled).map_err(|error| error.to_string()))
            .err();
    }

    pub(super) fn reset(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.continuing = false;
        self.radio = None;
    }

    pub(super) fn upcoming(&self) -> impl Iterator<Item = &YouTubeSource> {
        self.radio
            .iter()
            .flat_map(|radio| &radio.upcoming)
            .take(PREVIEW_COUNT)
    }

    pub(super) fn loading(&self) -> bool {
        self.radio
            .as_ref()
            .is_some_and(|radio| matches!(radio.page, Page::Loading))
    }

    pub(super) fn receive(&mut self, revision: u64, result: Option<RadioPage>) {
        if revision != self.revision {
            return;
        }
        let Some(radio) = self.radio.as_mut() else {
            return;
        };
        if !matches!(radio.page, Page::Loading) {
            return;
        }
        radio.page = Page::Exhausted;
        let Some(page) = result else { return };
        let mut accepted: VecDeque<(Recording, YouTubeSource)> = VecDeque::new();
        for track in page.tracks {
            let recording = Recording::new(Some(track.id.clone()), &track.artist, &track.title);
            if self.recent.iter().any(|recent| recent.matches(&recording))
                || radio.upcoming.iter().any(|upcoming| {
                    Recording::new(Some(upcoming.id.clone()), &upcoming.artist, &upcoming.title)
                        .matches(&recording)
                })
                || accepted.iter().any(|(seen, _)| seen.matches(&recording))
            {
                continue;
            }
            accepted.push_back((recording, track.into()));
        }
        if accepted.is_empty() {
            radio.empty_pages += 1;
            if radio.empty_pages < MAX_EMPTY_PAGES
                && let Some(cursor) = page.next
            {
                radio.page = Page::More(cursor);
            }
            return;
        }
        radio.empty_pages = 0;
        let mut last_artist = radio
            .upcoming
            .back()
            .map(|track| normalize(&track.artist))
            .or_else(|| self.recent.back().map(|recording| recording.artist.clone()));
        while let Some(next) = accepted
            .iter()
            .position(|(recording, _)| last_artist.as_ref() != Some(&recording.artist))
            .or_else(|| (!accepted.is_empty()).then_some(0))
            .and_then(|index| accepted.remove(index))
        {
            last_artist = Some(next.0.artist);
            radio.upcoming.push_back(next.1);
        }
        if let Some(cursor) = page.next {
            radio.page = Page::More(cursor);
        }
    }
}

impl App {
    pub(super) fn next_track_action(&self) -> Option<Message> {
        let next = self.queue.index() + 1;
        if next < self.queue.entries().len() {
            return Some(Message::Select(next));
        }
        (self.autoplay.enabled && !self.repeat && self.autoplay.upcoming().next().is_some())
            .then_some(Message::AutoplayNext)
    }

    pub(super) fn play_autoplay_next(&mut self, playing: bool) -> bool {
        if !matches!(self.next_track_action(), Some(Message::AutoplayNext)) {
            return false;
        }
        let Some(radio) = &mut self.autoplay.radio else {
            return false;
        };
        let Some(track) = radio.upcoming.pop_front() else {
            return false;
        };
        radio.prepared = None;
        self.autoplay.continuing = false;
        let index = self.queue.entries().len();
        if let Some(order) = &mut self.shuffle_order {
            order.push(index);
        }
        self.queue
            .push_back(QueueItem::Direct(Source::YouTube(track)));
        self.queue.select(index);
        self.info = None;
        self.start(Duration::ZERO, playing);
        true
    }

    pub(super) fn sync_autoplay(&mut self) -> Task<Message> {
        if !self.autoplay.enabled
            || self.repeat
            || self.queue.index() + 1 < self.queue.entries().len()
            || !(matches!(self.transport, Transport::Playing(_)) || self.autoplay.continuing)
        {
            return Task::none();
        }

        if self.autoplay.radio.is_none() {
            let Some(seed) = self.radio_seed() else {
                return Task::none();
            };
            self.autoplay.radio = Some(Radio {
                page: Page::Loading,
                upcoming: VecDeque::new(),
                prepared: None,
                empty_pages: 0,
            });
            let revision = self.autoplay.revision;
            let youtube = self.youtube.clone();
            return Task::perform(async move { youtube.radio(seed).await.ok() }, move |page| {
                Message::AutoplayLoaded(revision, page)
            });
        }

        if self.autoplay.continuing {
            if self.play_autoplay_next(true) {
                return Task::none();
            }
            if self
                .autoplay
                .radio
                .as_ref()
                .is_some_and(|radio| matches!(radio.page, Page::Exhausted))
            {
                self.autoplay.continuing = false;
            }
        }

        let position = self.position();
        let near_end = matches!(self.transport, Transport::Playing(_))
            && self
                .track_duration(position)
                .is_some_and(|end| end.saturating_sub(position) <= PREPARE_BEFORE_END);
        let Some(radio) = &mut self.autoplay.radio else {
            return Task::none();
        };
        let mut prepare = Task::none();
        if near_end
            && let Some(track) = radio.upcoming.front()
            && radio.prepared.as_ref() != Some(&track.id)
        {
            radio.prepared = Some(track.id.clone());
            let track = track.clone();
            prepare = Task::perform(
                async move {
                    let _ = track.prepare().await;
                },
                |()| Message::Tick,
            );
        }
        if radio.upcoming.len() <= 1
            && matches!(radio.page, Page::More(_))
            && let Page::More(cursor) = std::mem::replace(&mut radio.page, Page::Loading)
        {
            let revision = self.autoplay.revision;
            return Task::batch([
                prepare,
                Task::perform(async move { cursor.next().await.ok() }, move |page| {
                    Message::AutoplayLoaded(revision, page)
                }),
            ]);
        }
        prepare
    }

    pub(super) fn remember_played_track(&mut self) {
        if !self.autoplay.enabled
            || !matches!(self.transport, Transport::Playing(_))
            || self.autoplay.last_playback == Some(self.lyrics_playback)
        {
            return;
        }
        let Some(item) = self.queue.current() else {
            return;
        };
        let recording = match item {
            QueueItem::Direct(Source::YouTube(track)) => {
                Recording::new(Some(track.id.clone()), &track.artist, &track.title)
            }
            QueueItem::Direct(Source::Imported(track)) => {
                let metadata = &track.track.metadata;
                let artist = metadata.artists.first().map_or("", String::as_str);
                Recording::new(track.resolved_video_id(), artist, &metadata.title)
            }
            _ => {
                let Some((title, artist)) = self.radio_file_tags(item) else {
                    return;
                };
                Recording::new(None, artist, title)
            }
        };
        self.autoplay.last_playback = Some(self.lyrics_playback);
        self.autoplay.recent.push_back(recording);
        if self.autoplay.recent.len() > HISTORY_COUNT {
            self.autoplay.recent.pop_front();
        }
    }

    fn radio_seed(&self) -> Option<RadioSeed> {
        match self.queue.current()? {
            QueueItem::Direct(Source::YouTube(track)) => Some(RadioSeed::Video(track.id.clone())),
            QueueItem::Direct(Source::Imported(track)) => {
                Some(track.resolved_video_id().map_or_else(
                    || RadioSeed::Recording(track.track.metadata.clone()),
                    RadioSeed::Video,
                ))
            }
            item => {
                let (title, artist) = self.radio_file_tags(item)?;
                let duration_ms = self
                    .info
                    .and_then(|info| info.duration)
                    .map(|value| value.as_millis() as u64);
                Some(RadioSeed::Recording(Metadata {
                    title: title.to_owned(),
                    artists: vec![artist.to_owned()],
                    album: None,
                    duration_ms,
                    artwork_url: None,
                    isrc: None,
                    explicit: None,
                }))
            }
        }
    }

    fn radio_file_tags<'a>(&'a self, item: &'a QueueItem) -> Option<(&'a str, &'a str)> {
        let details = self.artwork.file_details(item.path()?);
        let (title, artist) = match item {
            QueueItem::Indexed(track) => (
                details
                    .and_then(|value| value.title.as_deref())
                    .unwrap_or(&track.title),
                details
                    .and_then(|value| value.artist.as_deref())
                    .unwrap_or(&track.artist),
            ),
            _ => {
                let details = details?;
                (details.title.as_deref()?, details.artist.as_deref()?)
            }
        };
        let (title, artist) = (title.trim(), artist.trim());
        (!title.is_empty() && !artist.is_empty()).then_some((title, artist))
    }
}

fn read_preference(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(PREFERENCE)).is_ok_and(|value| value.trim() == "enabled")
}

fn save_preference(dir: &Path, enabled: bool) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(if enabled { b"enabled" } else { b"disabled" })?;
    file.persist(dir.join(PREFERENCE))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use capsule::{
        audio::{OutputDevice, Player},
        library::playlists::SavedTrack,
        providers::youtube::Track,
    };

    fn track(id: &str, title: &str, artist: &str) -> Track {
        Track {
            id: id.to_owned().try_into().unwrap(),
            artist: artist.into(),
            title: title.into(),
            album: None,
            duration: None,
            thumbnail: None,
        }
    }

    fn app_waiting_for_radio() -> anyhow::Result<App> {
        let mut app = App::new(
            iced::Theme::Dark,
            Player::new()?,
            std::iter::empty(),
            vec![OutputDevice::System],
        );
        app.autoplay.enabled = true;
        app.autoplay.continuing = true;
        app.autoplay.radio = Some(Radio {
            page: Page::Loading,
            upcoming: VecDeque::new(),
            prepared: None,
            empty_pages: 0,
        });
        app.queue.push_back(QueueItem::Direct(Source::StereoCheck));
        app.transport = Transport::Ended(Duration::from_secs(3));
        Ok(app)
    }

    fn loaded(app: &App) -> Message {
        Message::AutoplayLoaded(
            app.autoplay.revision,
            Some(RadioPage {
                tracks: vec![track("song0000001", "Related", "Artist")],
                next: None,
            }),
        )
    }

    #[test]
    fn autoplay_default_and_preference_round_trip() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(!read_preference(dir.path()));
        save_preference(dir.path(), true)?;
        assert!(read_preference(dir.path()));
        save_preference(dir.path(), false)?;
        assert!(!read_preference(dir.path()));
        Ok(())
    }

    #[test]
    fn autoplay_deduplicates_recordings_and_spaces_out_artists() -> anyhow::Result<()> {
        let mut app = app_waiting_for_radio()?;
        app.autoplay
            .recent
            .push_back(Recording::new(None, "Artist", "Played"));
        app.autoplay.receive(
            app.autoplay.revision,
            Some(RadioPage {
                tracks: vec![
                    track("song0000001", "Played", "Artist - Topic"),
                    track("song0000002", "Another", "Artist"),
                    track("song0000003", "Another", "Artist"),
                    track("song0000004", "Different", "Other artist"),
                ],
                next: None,
            }),
        );
        let upcoming: Vec<_> = app
            .autoplay
            .upcoming()
            .map(|track| track.title.as_str())
            .collect();
        assert_eq!(upcoming, ["Different", "Another"]);
        Ok(())
    }

    #[test]
    fn autoplay_ignores_late_results_after_stop_repeat_or_enqueue() -> anyhow::Result<()> {
        for action in [
            Message::Stop,
            Message::Repeat,
            Message::Enqueue(SavedTrack::StereoCheck),
        ] {
            let mut app = app_waiting_for_radio()?;
            let response = loaded(&app);
            let _ = app.update(action);
            let _ = app.update(response);
            assert!(!app.autoplay.continuing);
            assert!(app.autoplay.upcoming().next().is_none());
            assert!(
                app.queue
                    .entries()
                    .iter()
                    .all(|item| { matches!(item, QueueItem::Direct(Source::StereoCheck)) })
            );
        }
        Ok(())
    }

    #[test]
    fn autoplay_appends_only_the_next_track_after_queue_completion() -> anyhow::Result<()> {
        let mut app = app_waiting_for_radio()?;
        let response = loaded(&app);
        let _ = app.update(response);
        assert_eq!(app.queue.index(), 1);
        assert_eq!(app.queue.entries().len(), 2);
        assert!(
            matches!(app.queue.current(), Some(QueueItem::Direct(Source::YouTube(track))) if track.title == "Related")
        );
        assert!(!app.autoplay.continuing);
        Ok(())
    }

    #[test]
    fn next_uses_queued_tracks_first_then_ready_autoplay_tracks() -> anyhow::Result<()> {
        let mut app = app_waiting_for_radio()?;
        app.autoplay.continuing = false;
        assert!(app.next_track_action().is_none());
        let _ = app.update(loaded(&app));
        assert!(matches!(
            app.next_track_action(),
            Some(Message::AutoplayNext)
        ));

        app.queue.push_back(QueueItem::Direct(Source::StereoCheck));
        assert!(matches!(app.next_track_action(), Some(Message::Select(1))));
        let _ = app.update(Message::AutoplayNext);
        assert_eq!(app.queue.index(), 0);
        assert_eq!(app.autoplay.upcoming().count(), 1);

        app.queue.select(1);
        let _ = app.update(app.next_track_action().unwrap());
        assert_eq!(app.queue.index(), 2);
        assert!(
            matches!(app.queue.current(), Some(QueueItem::Direct(Source::YouTube(track))) if track.title == "Related")
        );
        Ok(())
    }
}

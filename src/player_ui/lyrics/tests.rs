use super::*;

#[test]
fn manual_scroll_cancels_outstanding_follow_and_restarts_from_viewport() {
    let mut pane = Pane {
        open: true,
        ..Pane::default()
    };
    let generation = pane.scrolling.generation();
    let geometry = motion::Geometry {
        current: 24.,
        target: 200.,
    };
    let _ = pane.update(Msg::Measured(generation, geometry));
    assert!(pane.animating());
    let _ = pane.update(Msg::ManualScroll);
    let _ = pane.update(Msg::Measured(generation, geometry));
    assert!(!pane.follow && !pane.animating());

    let _ = pane.update(Msg::Follow(true));
    let generation = pane.scrolling.generation();
    let geometry = motion::Geometry {
        current: 120.,
        target: 200.,
    };
    let _ = pane.update(Msg::Measured(generation, geometry));
    assert_eq!(pane.scrolling.spring.value(), 120.);
    assert!(pane.animating());
}
use capsule::lyrics::{Cache, Candidate, Provider, ProviderFuture, ProviderId, Service};

#[test]
fn online_lookup_uses_explicit_artist_titles_without_erasing_recording_versions() {
    assert_eq!(
        online_metadata("Brent Faiyaz - JACKIE BROWN", ""),
        ("JACKIE BROWN", "Brent Faiyaz")
    );
    assert_eq!(
        online_metadata("bladee - Hotel Breakfast (Official Audio)", "drain gang"),
        ("Hotel Breakfast", "bladee")
    );
    assert_eq!(
        online_metadata("Hotel Breakfast (Slowed)", "Bladee - Topic"),
        ("Hotel Breakfast (Slowed)", "Bladee")
    );
    assert_eq!(
        online_metadata("Song - Part I", "Artist"),
        ("Song - Part I", "Artist")
    );
}

struct Fixture {
    id: ProviderId,
    synced: bool,
}
impl Provider for Fixture {
    fn id(&self) -> &ProviderId {
        &self.id
    }
    fn name(&self) -> &str {
        self.id.as_str()
    }
    fn fingerprint(&self) -> String {
        "ui-fixture-1".into()
    }
    fn fetch<'a>(&'a self, track: &'a Track) -> ProviderFuture<'a> {
        Box::pin(async move {
            tokio::task::yield_now().await;
            Ok(vec![Candidate {
                title: track.title.clone(),
                artist: track.artist.clone(),
                duration_ms: track.duration_ms,
                plain: (!self.synced).then(|| "Plain fixture".into()),
                synced: self
                    .synced
                    .then(|| "[00:01.00]First\n[00:03.00]Second".into()),
                ..Default::default()
            }])
        })
    }
}

fn track() -> Track {
    Track {
        key: TrackKey::new("fixture"),
        title: "Song".into(),
        artist: "Artist".into(),
        album: None,
        duration_ms: Some(10000),
    }
}

async fn controller() -> (tempfile::TempDir, Arc<engine::Controller>) {
    let directory = tempfile::tempdir().unwrap();
    let providers: Vec<Arc<dyn Provider>> = vec![
        Arc::new(Fixture {
            id: ProviderId::new("lrclib").unwrap(),
            synced: false,
        }),
        Arc::new(Fixture {
            id: ProviderId::new("netease").unwrap(),
            synced: true,
        }),
    ];
    let service = Service::new(Cache::open(directory.path()).unwrap(), providers)
        .await
        .unwrap();
    (directory, engine::Controller::spawn(service))
}

async fn settled(controller: &engine::Controller, revision: u64) -> engine::Snapshot {
    let mut updates = controller.snapshots.clone();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let value = updates.borrow().clone();
            if value.revision == revision
                && !matches!(
                    value.state,
                    Some(
                        State::Loading
                            | State::Ready {
                                searching_synced: true,
                                ..
                            }
                    )
                )
            {
                return value;
            }
            updates.changed().await.unwrap();
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn controller_loads_lyrics_and_persists_exclusive_source_selection() {
    let (directory, controller) = controller().await;
    controller
        .request(engine::Request {
            revision: 1,
            playback: PlaybackId(1),
            track: Some(track()),
            mode: Mode::Automatic,
            refresh: false,
        })
        .unwrap();
    let result = settled(&controller, 1).await;
    assert!(
        matches!(result.state,Some(State::Ready{result,..}) if matches!(result.document.lyrics,Lyrics::Synced(_)))
    );
    let mode = Mode::Source(ProviderId::new("lrclib").unwrap());
    controller
        .request(engine::Request {
            revision: 2,
            playback: PlaybackId(1),
            track: Some(track()),
            mode: mode.clone(),
            refresh: false,
        })
        .unwrap();
    let result = settled(&controller, 2).await;
    assert!(
        matches!(result.state,Some(State::Ready{result,..}) if result.provider.as_str()=="lrclib" && matches!(result.document.lyrics,Lyrics::Plain(_)))
    );
    assert_eq!(
        Cache::open(directory.path())
            .unwrap()
            .preferences()
            .unwrap()
            .unwrap()
            .mode,
        mode
    );
}

#[tokio::test]
async fn pane_follows_playback_and_ignores_old_track_snapshots() {
    let (_directory, controller) = controller().await;
    let mut pane = Pane {
        open: true,
        engine: Some(Arc::clone(&controller)),
        ..Default::default()
    };
    let _ = pane.sync(Some(track()), PlaybackId(1), Duration::from_secs(1));
    let old = pane.revision;
    let _ = settled(&controller, old).await;
    let _ = pane.sync(Some(track()), PlaybackId(1), Duration::from_secs(1));
    assert_eq!(pane.active_index, Some(0));
    let _ = pane.sync(Some(track()), PlaybackId(1), Duration::from_secs(3));
    assert_eq!(pane.active_index, Some(1));
    let _ = pane.update(Msg::Source(Choice {
        mode: Mode::Source(ProviderId::new("lrclib").unwrap()),
        name: "LRCLIB".into(),
    }));
    let _ = pane.sync(Some(track()), PlaybackId(1), Duration::from_secs(3));
    let strict = settled(&controller, pane.revision).await;
    assert!(
        matches!(strict.state,Some(State::Ready {result,..}) if result.provider.as_str()=="lrclib")
    );
    let _ = pane.sync(Some(track()), PlaybackId(2), Duration::ZERO);
    assert!(pane.revision > old);
    assert!(pane.active_index.is_none());
    let _ = pane.close();
    assert!(!pane.open);
    assert!(pane.receiver_state.is_none());
}

#[tokio::test]
async fn current_player_opens_lyrics_for_current_track_and_clears_on_stop() {
    use crate::player_ui::{App, Message, QueueItem, Transport};
    use capsule::audio::{OutputDevice, Player, Source};
    let (_directory, controller) = controller().await;
    let mut app = App::new(
        iced::Theme::Dark,
        Player::new().unwrap(),
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    app.lyrics.engine = Some(Arc::clone(&controller));
    app.queue = [QueueItem::Direct(Source::YouTube(
        capsule::providers::youtube::Track {
            id: "dQw4w9WgXcQ".to_owned().try_into().unwrap(),
            title: "Song".into(),
            artist: "Artist".into(),
            album: None,
            thumbnail: None,
            duration: Some(Duration::from_secs(10)),
        }
        .into(),
    ))]
    .into_iter()
    .collect();
    app.transport = Transport::Ended(Duration::from_secs(1));
    let _ = app.update(Message::ShowLyrics);
    let _ = settled(&controller, app.lyrics.revision).await;
    let _ = app.update(Message::Tick);
    assert_eq!(app.lyrics.active_index, Some(0));
    assert_eq!(
        app.lyrics
            .requested
            .as_ref()
            .unwrap()
            .track
            .as_ref()
            .unwrap()
            .title,
        "Song"
    );
    let revision = app.lyrics.revision;
    let playback = app.lyrics_playback;
    let _ = app.update(Message::Scrub(2.0));
    let _ = app.update(Message::Seek);
    assert_eq!(app.lyrics_playback, playback);
    assert_eq!(app.lyrics.revision, revision);
    assert!(matches!(
        app.lyrics.receiver_state,
        Some(State::Ready { .. })
    ));
    let _ = app.update(Message::Stop);
    assert!(app.lyrics.requested.as_ref().unwrap().track.is_none());
    assert!(app.lyrics.receiver_state.is_none());
    let _ = app.update(Message::ShowDiscover);
    assert!(!app.lyrics.visible());
}

#[test]
fn untagged_local_paths_are_not_used_as_remote_lookup_metadata() {
    use crate::player_ui::{App, QueueItem, artwork};
    use capsule::audio::{OutputDevice, Player, Source};
    let mut app = App::new(
        iced::Theme::Dark,
        Player::new().unwrap(),
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    app.queue = [QueueItem::Direct(Source::File(std::path::PathBuf::from(
        "C:/Private Music/not-a-tagged-song.flac",
    )))]
    .into_iter()
    .collect();
    let query = app.lyrics_track().unwrap();
    assert!(query.title.is_empty());
    assert!(query.artist.is_empty());
    assert!(!query.key.as_str().contains("Private"));
    app.queue = [QueueItem::Indexed(capsule::library::Track {
        path: "C:/Private Music/not-a-tagged-song.flac".into(),
        title: "not-a-tagged-song".into(),
        artist: "Unknown artist".into(),
    })]
    .into_iter()
    .collect();
    let query = app.lyrics_track().unwrap();
    assert!(query.title.is_empty());
    assert!(query.artist.is_empty());
    app.artwork.details = Some(artwork::Details {
        title: Some("Tagged song".into()),
        artist: Some("Tagged artist".into()),
        ..Default::default()
    });
    let query = app.lyrics_track().unwrap();
    assert_eq!(query.title, "Tagged song");
    assert_eq!(query.artist, "Tagged artist");
}

#[test]
fn word_animation_uses_exact_starts_and_rewinds_without_inventing_timing() {
    let lyrics =
        capsule::lyrics::parse_lrc("[offset:100]\n[00:01.00]<00:01.00>First <00:02.00>second")
            .unwrap();
    let word = &lyrics.lines()[0].words[1];
    assert_eq!(
        word_highlight(lyrics.adjusted_position(1800, 0), word.at_ms),
        0.
    );
    assert_eq!(
        word_highlight(lyrics.adjusted_position(1960, 0), word.at_ms),
        0.5
    );
    assert_eq!(
        word_highlight(lyrics.adjusted_position(2020, 0), word.at_ms),
        1.
    );
    assert_eq!(
        word_highlight(lyrics.adjusted_position(1000, 0), word.at_ms),
        0.
    );
    assert_eq!(
        word_highlight(lyrics.adjusted_position(1000, 1020), word.at_ms),
        1.
    );
    let mut pane = Pane {
        open: true,
        active_index: Some(0),
        ..Default::default()
    };
    assert!(!pane.animating());
    pane.receiver_state = Some(State::Ready {
        result: capsule::lyrics::ResultLyrics {
            provider: ProviderId::new("fixture").unwrap(),
            document: capsule::lyrics::Document {
                title: "Song".into(),
                artist: "Artist".into(),
                album: None,
                duration_ms: Some(10000),
                lyrics: Lyrics::Synced(lyrics),
            },
            freshness: capsule::lyrics::Freshness::Fresh,
        },
        searching_synced: false,
    });
    assert!(!pane.animating());
    pane.open = false;
    assert!(!pane.animating());
}

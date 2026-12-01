use super::*;

fn track() -> Track {
    Track {
        key: TrackKey::new("test-track"),
        title: "Yellow".into(),
        artist: "Coldplay".into(),
        album: None,
        duration_ms: Some(266_000),
    }
}

#[test]
fn timed_lines_group_repeats_keep_gaps_and_seek_with_offsets() {
    let lyrics = parse_lrc(
        "[offset:100]\n[00:01.2][00:03.00]First\n[00:01.200]Second\n[00:02.00]\n[00:04.999]Last",
    )
    .unwrap();
    assert!(lyrics.active_lines(899, 0).is_empty());
    assert_eq!(lyrics.active_lines(1100, 0).len(), 2);
    assert_eq!(lyrics.active_lines(2000, 0)[0].text, "");
    assert_eq!(lyrics.active_lines(2900, 0)[0].text, "First");
    assert_eq!(lyrics.active_lines(3000, -1000)[0].text, "");
    assert_eq!(lyrics.active_lines(u64::MAX, i64::MAX)[0].text, "Last");
    assert!(parse_lrc("[00:99]bad\n[offset:abc]").is_err());
}

#[test]
fn lrc_keeps_bracketed_lyric_text_after_a_timestamp() {
    let document = parse_lrc("[00:01.00][Chorus] sing").unwrap();
    assert_eq!(document.lines()[0].text, "[Chorus] sing");
}

#[test]
fn lrc_rejects_expansion_bombs_and_timestamp_only_documents() {
    let attack = format!("{}{}", "[00:01.00]".repeat(2000), "x".repeat(1000));
    assert!(parse_lrc(&attack).is_err());
    assert!(parse_lrc("[00:01.00]  \n[00:02.00]").is_err());
}

#[test]
fn enhanced_words_preserve_text_repeats_offsets_and_old_cache_documents() {
    let lyrics =
        parse_lrc("[offset:100]\n[00:01.00][00:05.00]<00:01.00>Hello <00:01.50>世界<00:02.00>")
            .unwrap();
    assert!(lyrics.has_words());
    assert_eq!(lyrics.plain_text(), "Hello 世界\nHello 世界");
    assert_eq!(lyrics.lines()[0].words[1].at_ms, 1500);
    assert_eq!(lyrics.lines()[1].words[1].at_ms, 5500);
    assert_eq!(lyrics.lines()[0].words.len(), 2);
    assert_eq!(lyrics.adjusted_position(1000, -200), 900);
    assert_eq!(lyrics.adjusted_position(0, -200), -100);
    assert!(parse_lrc("[00:01.00]<00:02.00>A<00:01.00>B").is_err());
    let old: SyncedLyrics =
        serde_json::from_str(r#"{"lines":[{"at_ms":1000,"text":"Old cache"}],"offset_ms":0}"#)
            .unwrap();
    assert!(!old.has_words());
    assert!(!parse_lrc("[00:01.00]No exact words").unwrap().has_words());
    assert!(
        !parse_lrc("[00:01.00]Untimed <00:02.00>suffix")
            .unwrap()
            .has_words()
    );
    assert_eq!(
        serde_json::from_str::<SyncedLyrics>(&serde_json::to_string(&lyrics).unwrap()).unwrap(),
        lyrics
    );
}

#[tokio::test]
async fn automatic_upgrades_line_sync_to_exact_words_but_strict_source_does_not() {
    use crate::provider_tests::Fixtures;
    use std::sync::Arc;
    let transport = Arc::new(Fixtures::new(vec![
        serde_json::json!([{"trackName":"Yellow","artistName":"Coldplay","duration":266,"syncedLyrics":"[00:01.00]Line only"}]),
        serde_json::json!({"code":200,"result":{"songs":[{"id":42,"name":"Yellow","artists":[{"name":"Coldplay"}],"duration":266000}]}}),
        serde_json::json!({"code":200,"yrc":{"lyric":"{\"t\":0,\"c\":[]}\n[1000,2000](1000,500,0)Hello (1500,500,0)world"},"lrc":{"lyric":"[00:01.00]Hello world"}}),
    ]));
    let directory = tempfile::tempdir().unwrap();
    let mut service = Service::new(
        Cache::open(directory.path()).unwrap(),
        builtins(transport.clone()).unwrap(),
    )
    .await
    .unwrap();
    let mut updates = service.start(PlaybackId(1), track(), Mode::Automatic, false);
    let state = terminal(&mut updates).await;
    let State::Ready {
        result,
        searching_synced: false,
    } = state
    else {
        panic!("Expected word-timed lyrics")
    };
    assert_eq!(result.provider.as_str(), "netease");
    let Lyrics::Synced(lyrics) = result.document.lyrics else {
        panic!("Expected synced lyrics")
    };
    assert_eq!(lyrics.lines()[0].text, "Hello world");
    assert_eq!(lyrics.lines()[0].words[1].at_ms, 1500);
    assert_eq!(
        transport.requests.lock().unwrap()[2].url.path(),
        "/api/song/lyric/v1"
    );
    let mut strict = service.start(
        PlaybackId(2),
        track(),
        Mode::Source(ProviderId::new("lrclib").unwrap()),
        false,
    );
    assert!(
        matches!(terminal(&mut strict).await, State::Ready {result, searching_synced:false}
        if matches!(&result.document.lyrics, Lyrics::Synced(lyrics) if !lyrics.has_words()))
    );
    assert_eq!(transport.requests.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn malformed_word_timing_keeps_valid_line_lyrics() {
    use crate::provider_tests::Fixtures;
    use std::sync::Arc;
    let transport = Arc::new(Fixtures::new(vec![
        serde_json::json!({"code":200,"result":{"songs":[{"id":42,"name":"Yellow","artists":[{"name":"Coldplay"}],"duration":266000}]}}),
        serde_json::json!({"code":200,"yrc":{"lyric":"[1000,2000](1500,500,0)Hello (1000,500,0)world"},"lrc":{"lyric":"[00:01.00]Hello world"}}),
    ]));
    let provider = builtins(transport).unwrap().remove(1);
    let candidates = provider.fetch(&track()).await.unwrap();
    let document = candidates[0].document(&track()).unwrap();
    assert!(
        matches!(document.lyrics, Lyrics::Synced(lyrics) if !lyrics.has_words() && lyrics.plain_text() == "Hello world")
    );
}

#[test]
fn malformed_synced_content_is_an_error_without_a_usable_fallback() {
    let mut candidate = Candidate {
        title: "Yellow".into(),
        artist: "Coldplay".into(),
        duration_ms: Some(266000),
        synced: Some("[00:xx]broken".into()),
        ..Default::default()
    };
    assert!(candidate.resolve(&track()).is_err());
    candidate.plain = Some("Valid fixture plain".into());
    assert!(matches!(
        candidate.resolve(&track()).unwrap().unwrap().lyrics,
        Lyrics::Plain(_)
    ));
}

#[tokio::test]
async fn netease_lyric_application_errors_are_provider_failures() {
    use std::sync::Arc;
    for response in [
        serde_json::json!({"code":403,"message":"fixture denial"}),
        serde_json::json!({"code":200,"lrc":{"lyric":42}}),
    ] {
        let transport = Arc::new(crate::provider_tests::Fixtures::new(vec![
            serde_json::json!({"result":{"songs":[{"id":42,"name":"Yellow","artists":[{"name":"Coldplay"}],"duration":266000}]}}),
            response,
        ]));
        let providers = builtins(transport).unwrap();
        assert!(providers[1].fetch(&track()).await.is_err());
    }
}

#[tokio::test]
async fn invalid_lyrics_do_not_overwrite_cached_positive_data_with_a_miss() {
    use std::sync::Arc;
    let directory = tempfile::tempdir().unwrap();
    let cache = Cache::open(directory.path()).unwrap();
    let transport = Arc::new(crate::provider_tests::Fixtures::new(vec![
        serde_json::json!([{
            "trackName":"Yellow","artistName":"Coldplay","duration":266,"syncedLyrics":"[broken]lyrics"
        }]),
    ]));
    let providers = builtins(transport).unwrap();
    let id = providers[0].id().clone();
    let fingerprint = providers[0].fingerprint();
    let key = crate::cache::track_signature(&track()).unwrap();
    let doc = Document {
        title: "Yellow".into(),
        artist: "Coldplay".into(),
        album: None,
        duration_ms: Some(266000),
        lyrics: Lyrics::Plain("retained fixture".into()),
    };
    cache.store(&key, &id, &fingerprint, Some(&doc), 1).unwrap();
    let mut service = Service::new(cache.clone(), providers).await.unwrap();
    let mut updates = service.start(PlaybackId(1), track(), Mode::Source(id.clone()), false);
    assert!(matches!(terminal(&mut updates).await,State::Ready{result,..} if result.document==doc));
    assert_eq!(
        cache
            .lookup(&key, &id, &fingerprint, crate::cache::now())
            .unwrap()
            .unwrap()
            .document,
        Some(doc)
    );
}

#[test]
fn matching_preserves_recording_versions_and_requires_duration_for_sync() {
    let query = track();
    let mut candidate = Candidate {
        title: " YELLOW ".into(),
        artist: "coldplay".into(),
        album: None,
        duration_ms: Some(267_000),
        instrumental: false,
        plain: None,
        synced: Some("[00:01.00]Fixture lyric".into()),
    };
    assert!(matches!(
        candidate.document(&query).unwrap().lyrics,
        Lyrics::Synced(_)
    ));
    candidate.duration_ms = None;
    assert!(matches!(
        candidate.document(&query).unwrap().lyrics,
        Lyrics::Plain(_)
    ));
    candidate.title = "Yellow (Live)".into();
    assert!(candidate.document(&query).is_none());
    assert_eq!(candidate.match_recording(&query), Err(Mismatch::Title));
    assert_eq!(normalize("ＳＡＤＥ  É"), normalize("sade E\u{301}"));
    assert!(ProviderId::new("../bad").is_err());
}

#[tokio::test]
async fn builtins_normalize_contract_fixtures_in_default_order() {
    use crate::provider_tests::Fixtures;
    use std::sync::Arc;
    let transport = Arc::new(Fixtures::new(vec![
        serde_json::json!([{ "trackName":"Yellow", "artistName":"Coldplay", "duration":266, "syncedLyrics":"[00:01.00]Fixture" }]),
        serde_json::json!({"result":{"songs":[{"id":42,"name":"Yellow","artists":[{"name":"Coldplay"}],"duration":266000}]}}),
        serde_json::json!({"lrc":{"lyric":"[00:01.00]Fixture"}}),
        serde_json::json!({"candidates":[{"id":"43","accesskey":"temporary-test-key","song":"Yellow","singer":"Coldplay","duration":266000}]}),
        serde_json::json!({"content":"WzAwOjAxLjAwXUZpeHR1cmU="}),
    ]));
    let providers = builtins(transport.clone()).unwrap();
    assert_eq!(
        providers
            .iter()
            .map(|p| p.id().as_str())
            .collect::<Vec<_>>(),
        ["lrclib", "netease", "kugou"]
    );
    for provider in providers {
        let values = provider.fetch(&track()).await.unwrap();
        assert!(matches!(
            values[0].document(&track()).unwrap().lyrics,
            Lyrics::Synced(_)
        ));
    }
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 5);
    assert_eq!(
        requests[2]
            .url
            .query_pairs()
            .find(|(k, _)| k == "id")
            .unwrap()
            .1,
        "42"
    );
    assert!(
        requests[4]
            .url
            .query_pairs()
            .any(|(k, v)| k == "fmt" && v == "lrc")
    );
}

#[tokio::test]
async fn configured_api_maps_nested_records_and_encodes_query_values() {
    use std::sync::Arc;
    let json = serde_json::json!({
        "version":1,"id":"custom-test","name":"Test API","endpoint":"https://example.invalid/lyrics",
        "query":{"q":"{title}","by":"{artist}","album":"{album}"},
        "response":{"records":"/data/items","title":"/name","artist":"/by","duration":"/length","duration_unit":"seconds","plain":"/words","synced":"/lrc"}
    });
    let config: ApiConfig = serde_json::from_value(json).unwrap();
    let transport = Arc::new(crate::provider_tests::Fixtures::new(vec![
        serde_json::json!({"data":{"items":[{"name":"Yellow","by":"Coldplay","length":266,"words":"Fixture plain"}]}}),
    ]));
    let provider = config.provider(transport.clone()).unwrap();
    let values = provider.fetch(&track()).await.unwrap();
    assert!(matches!(
        values[0].document(&track()).unwrap().lyrics,
        Lyrics::Plain(_)
    ));
    let requests = transport.requests.lock().unwrap();
    assert!(
        requests[0]
            .url
            .query_pairs()
            .any(|(k, v)| k == "q" && v == "Yellow")
    );
    assert!(!requests[0].url.query_pairs().any(|(k, _)| k == "album"));
    let invalid: ApiConfig = serde_json::from_value(serde_json::json!({"version":1,"id":"lrclib","name":"bad","endpoint":"http://example.com","response":{"title":"/title","artist":"/artist"}})).unwrap();
    assert!(invalid.validate().is_err());
}

#[test]
fn cache_scopes_results_expires_and_preserves_settings_on_clear() {
    let temp = tempfile::tempdir().unwrap();
    let cache = Cache::open(temp.path()).unwrap();
    let provider = ProviderId::new("lrclib").unwrap();
    let document = Document {
        title: "Yellow".into(),
        artist: "Coldplay".into(),
        album: None,
        duration_ms: Some(266000),
        lyrics: Lyrics::Plain("fixture".into()),
    };
    cache
        .store("track", &provider, "v1", Some(&document), 100)
        .unwrap();
    assert_eq!(
        cache
            .lookup("track", &provider, "v1", 101)
            .unwrap()
            .unwrap()
            .freshness,
        Freshness::Fresh
    );
    assert!(
        cache
            .lookup("track", &provider, "v2", 101)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        cache
            .lookup("track", &provider, "v1", 100 + 7 * 86400)
            .unwrap()
            .unwrap()
            .freshness,
        Freshness::Stale
    );
    cache.set_offset(&track().key, 200).unwrap();
    cache.set_preferences(&Preferences::default()).unwrap();
    drop(cache);
    let cache = Cache::open(temp.path()).unwrap();
    assert_eq!(cache.offset(&track().key).unwrap(), 200);
    cache.clear_results().unwrap();
    assert!(
        cache
            .lookup("track", &provider, "v1", 101)
            .unwrap()
            .is_none()
    );
    assert_eq!(cache.offset(&track().key).unwrap(), 200);
    assert!(cache.preferences().unwrap().is_some());
}

struct StaticProvider {
    id: ProviderId,
    delay_ms: u64,
    synced: bool,
    fail: bool,
}
impl Provider for StaticProvider {
    fn id(&self) -> &ProviderId {
        &self.id
    }
    fn name(&self) -> &str {
        self.id.as_str()
    }
    fn fingerprint(&self) -> String {
        "fixture-v1".into()
    }
    fn fetch<'a>(&'a self, query: &'a Track) -> ProviderFuture<'a> {
        Box::pin(async move {
            tokio::time::sleep(std::time::Duration::from_millis(self.delay_ms)).await;
            if self.fail {
                return Err(Error::Network);
            }
            Ok(vec![Candidate {
                title: query.title.clone(),
                artist: query.artist.clone(),
                album: None,
                duration_ms: query.duration_ms,
                instrumental: false,
                plain: (!self.synced).then(|| "Fixture plain".into()),
                synced: self.synced.then(|| "[00:01.00]Fixture synced".into()),
            }])
        })
    }
}

async fn terminal(receiver: &mut tokio::sync::watch::Receiver<Update>) -> State {
    loop {
        let state = receiver.borrow().state.clone();
        if !matches!(
            state,
            State::Loading
                | State::Ready {
                    searching_synced: true,
                    ..
                }
        ) {
            return state;
        }
        if receiver.changed().await.is_err() {
            return receiver.borrow().state.clone();
        }
    }
}

#[tokio::test]
async fn automatic_upgrades_plain_but_explicit_source_remains_exclusive() {
    use std::sync::Arc;
    let directory = tempfile::tempdir().unwrap();
    let providers: Vec<Arc<dyn Provider>> = vec![
        Arc::new(StaticProvider {
            id: ProviderId::new("lrclib").unwrap(),
            delay_ms: 1,
            synced: false,
            fail: false,
        }),
        Arc::new(StaticProvider {
            id: ProviderId::new("netease").unwrap(),
            delay_ms: 80,
            synced: true,
            fail: false,
        }),
    ];
    let mut service = Service::new(Cache::open(directory.path()).unwrap(), providers)
        .await
        .unwrap();
    let mut updates = service.start(PlaybackId(1), track(), Mode::Automatic, false);
    while !matches!(
        updates.borrow().state,
        State::Ready {
            searching_synced: true,
            ..
        }
    ) {
        updates.changed().await.unwrap();
    }
    assert!(
        matches!(&updates.borrow().state,State::Ready{result,..} if matches!(result.document.lyrics,Lyrics::Plain(_)))
    );
    assert!(
        matches!(terminal(&mut updates).await,State::Ready{result,..} if result.provider.as_str()=="netease" && matches!(result.document.lyrics,Lyrics::Synced(_)))
    );
    let mut strict = service.start(
        PlaybackId(2),
        track(),
        Mode::Source(ProviderId::new("lrclib").unwrap()),
        false,
    );
    assert!(
        matches!(terminal(&mut strict).await,State::Ready{result,searching_synced:false} if result.provider.as_str()=="lrclib" && matches!(result.document.lyrics,Lyrics::Plain(_)))
    );
}

#[tokio::test]
async fn starting_a_new_playback_cancels_previous_and_failed_upgrades_keep_plain() {
    use std::sync::Arc;
    let directory = tempfile::tempdir().unwrap();
    let providers: Vec<Arc<dyn Provider>> = vec![
        Arc::new(StaticProvider {
            id: ProviderId::new("lrclib").unwrap(),
            delay_ms: 1,
            synced: false,
            fail: false,
        }),
        Arc::new(StaticProvider {
            id: ProviderId::new("netease").unwrap(),
            delay_ms: 40,
            synced: true,
            fail: true,
        }),
    ];
    let mut service = Service::new(Cache::open(directory.path()).unwrap(), providers)
        .await
        .unwrap();
    let old = service.start(PlaybackId(1), track(), Mode::Automatic, true);
    let mut current = service.start(PlaybackId(2), track(), Mode::Automatic, true);
    assert!(
        matches!(terminal(&mut current).await,State::Ready{result,searching_synced:false} if matches!(result.document.lyrics,Lyrics::Plain(_)))
    );
    assert_eq!(current.borrow().playback, PlaybackId(2));
    assert_eq!(old.borrow().playback, PlaybackId(1));
    let mut disabled = service.start(
        PlaybackId(3),
        track(),
        Mode::Source(ProviderId::new("missing").unwrap()),
        false,
    );
    assert!(matches!(
        terminal(&mut disabled).await,
        State::SourceUnavailable(_)
    ));
}

#[tokio::test]
async fn offline_stale_cache_and_disabled_sources_stay_provider_scoped() {
    use std::sync::Arc;
    let directory = tempfile::tempdir().unwrap();
    let cache = Cache::open(directory.path()).unwrap();
    let query = track();
    let key = crate::cache::track_signature(&query).unwrap();
    let id = ProviderId::new("lrclib").unwrap();
    let doc = Document {
        title: query.title.clone(),
        artist: query.artist.clone(),
        album: None,
        duration_ms: query.duration_ms,
        lyrics: Lyrics::Plain("offline fixture".into()),
    };
    cache.store(&key, &id, "fixture-v1", Some(&doc), 1).unwrap();
    let providers: Vec<Arc<dyn Provider>> = vec![Arc::new(StaticProvider {
        id: id.clone(),
        delay_ms: 1,
        synced: false,
        fail: true,
    })];
    let mut service = Service::new(cache, providers).await.unwrap();
    let mut updates = service.start(
        PlaybackId(1),
        query.clone(),
        Mode::Source(id.clone()),
        false,
    );
    assert!(
        matches!(terminal(&mut updates).await,State::Ready{result,..} if result.freshness==Freshness::Stale && result.provider==id)
    );
    let mut preferences = service.preferences().clone();
    preferences.sources[0].enabled = false;
    service.configure(preferences).await.unwrap();
    let mut updates = service.start(PlaybackId(2), query, Mode::Source(id), false);
    assert!(matches!(
        terminal(&mut updates).await,
        State::SourceUnavailable(_)
    ));
}

#[tokio::test]
async fn fresh_negative_cache_prevents_requests_and_transient_errors_are_not_cached() {
    use std::sync::Arc;
    let directory = tempfile::tempdir().unwrap();
    let cache = Cache::open(directory.path()).unwrap();
    let key = crate::cache::track_signature(&track()).unwrap();
    let id = ProviderId::new("lrclib").unwrap();
    cache
        .store(&key, &id, "fixture-v1", None, crate::cache::now())
        .unwrap();
    let providers: Vec<Arc<dyn Provider>> = vec![Arc::new(StaticProvider {
        id: id.clone(),
        delay_ms: 1,
        synced: false,
        fail: true,
    })];
    let mut service = Service::new(cache.clone(), providers).await.unwrap();
    let mut updates = service.start(PlaybackId(1), track(), Mode::Source(id.clone()), false);
    assert!(matches!(terminal(&mut updates).await, State::NotFound));
    service.clear_cache().await.unwrap();
    let mut updates = service.start(PlaybackId(2), track(), Mode::Source(id.clone()), false);
    assert!(matches!(terminal(&mut updates).await, State::Failed(_)));
    assert!(
        cache
            .lookup(&key, &id, "fixture-v1", crate::cache::now())
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn missing_metadata_does_not_query_sources() {
    use std::sync::Arc;
    let directory = tempfile::tempdir().unwrap();
    let http = Arc::new(crate::provider_tests::Fixtures::new(Vec::new()));
    let mut service = Service::new(
        Cache::open(directory.path()).unwrap(),
        builtins(http.clone()).unwrap(),
    )
    .await
    .unwrap();
    let mut query = track();
    query.artist.clear();
    let mut updates = service.start(PlaybackId(1), query, Mode::Automatic, false);
    assert!(matches!(
        terminal(&mut updates).await,
        State::MissingMetadata
    ));
    assert!(http.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn config_reload_registers_disabled_sources_and_detects_duplicate_files() {
    use std::sync::Arc;
    let directory = tempfile::tempdir().unwrap();
    let config_dir = directory.path().join("sources");
    std::fs::create_dir(&config_dir).unwrap();
    let config=serde_json::json!({"version":1,"id":"custom-test","name":"Custom","endpoint":"https://example.invalid/lyrics","response":{"title":"/title","artist":"/artist","plain":"/lyrics"}}).to_string();
    std::fs::write(config_dir.join("one.json"), &config).unwrap();
    let http = Arc::new(crate::provider_tests::Fixtures::new(Vec::new()));
    let mut service = Service::new(
        Cache::open(directory.path()).unwrap(),
        builtins(http.clone()).unwrap(),
    )
    .await
    .unwrap();
    service
        .reload_configs(config_dir.clone(), http.clone())
        .await
        .unwrap();
    let sources = service.sources();
    assert_eq!(sources.len(), 4);
    assert!(!sources.last().unwrap().enabled);
    std::fs::write(config_dir.join("two.json"), &config).unwrap();
    assert!(service.reload_configs(config_dir, http).await.is_err());
    assert_eq!(service.sources().len(), 4);
}

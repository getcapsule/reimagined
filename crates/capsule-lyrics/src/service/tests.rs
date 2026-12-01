use super::*;

struct Slow {
    id: ProviderId,
    entered: Arc<tokio::sync::Notify>,
}
impl Provider for Slow {
    fn id(&self) -> &ProviderId {
        &self.id
    }
    fn name(&self) -> &str {
        self.id.as_str()
    }
    fn fingerprint(&self) -> String {
        "fixture".into()
    }
    fn fetch<'a>(&'a self, _: &'a Track) -> crate::ProviderFuture<'a> {
        Box::pin(async move {
            self.entered.notify_one();
            std::future::pending().await
        })
    }
}

fn query() -> Track {
    Track {
        key: TrackKey::new("fixture"),
        title: "Song".into(),
        artist: "Artist".into(),
        album: None,
        duration_ms: Some(100000),
    }
}

async fn expire_lookup(
    query: Track,
    providers: Vec<Arc<dyn Provider>>,
    cache: Arc<Cache>,
    entered: Arc<tokio::sync::Notify>,
) -> State {
    let (sender, receiver) = watch::channel(Update {
        playback: PlaybackId(1),
        state: State::Loading,
    });
    let budget = Budget {
        deadline: tokio::time::Instant::now() + Duration::from_secs(30),
        generation: cache.generation(),
    };
    let worker = tokio::spawn(async move {
        lookup(
            &query,
            &Mode::Automatic,
            false,
            &providers,
            cache,
            &sender,
            budget,
        )
        .await;
    });
    tokio::time::timeout(Duration::from_secs(10), entered.notified())
        .await
        .expect("lookup must finish reading cache and enter the provider");
    assert!(!worker.is_finished());
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    tokio::time::timeout(Duration::from_secs(1), worker)
        .await
        .expect("session deadline must terminate a pending provider")
        .expect("lookup worker must not panic");
    receiver.borrow().state.clone()
}

#[tokio::test]
async fn session_deadline_preserves_confirmed_instrumental() -> Result<(), Error> {
    let directory = tempfile::tempdir()?;
    let cache = Arc::new(Cache::open(directory.path())?);
    let query = query();
    let key = crate::cache::track_signature(&query)?;
    let first = ProviderId::new("lrclib")?;
    let doc = Document {
        title: query.title.clone(),
        artist: query.artist.clone(),
        album: None,
        duration_ms: query.duration_ms,
        lyrics: Lyrics::Instrumental,
    };
    cache.store(&key, &first, "fixture", Some(&doc), crate::cache::now())?;
    let entered = Arc::new(tokio::sync::Notify::new());
    let providers: Vec<Arc<dyn Provider>> = vec![
        Arc::new(Slow {
            id: first,
            entered: Arc::clone(&entered),
        }),
        Arc::new(Slow {
            id: ProviderId::new("netease")?,
            entered: Arc::clone(&entered),
        }),
    ];
    let state = expire_lookup(query, providers, cache, entered).await;
    assert!(matches!(state, State::Instrumental(_)));
    Ok(())
}

#[tokio::test]
async fn session_deadline_can_use_eligible_cached_fallback() -> Result<(), Error> {
    let directory = tempfile::tempdir()?;
    let cache = Arc::new(Cache::open(directory.path())?);
    let query = query();
    let id = ProviderId::new("lrclib")?;
    let doc = Document {
        title: query.title.clone(),
        artist: query.artist.clone(),
        album: None,
        duration_ms: query.duration_ms,
        lyrics: Lyrics::Plain("cached fixture".into()),
    };
    cache.store(
        &crate::cache::track_signature(&query)?,
        &id,
        "fixture",
        Some(&doc),
        1,
    )?;
    let entered = Arc::new(tokio::sync::Notify::new());
    let providers: Vec<Arc<dyn Provider>> = vec![Arc::new(Slow {
        id,
        entered: Arc::clone(&entered),
    })];
    let state = expire_lookup(query, providers, cache, entered).await;
    assert!(
        matches!(state,State::Ready{result,searching_synced:false} if result.freshness==Freshness::Stale)
    );
    Ok(())
}

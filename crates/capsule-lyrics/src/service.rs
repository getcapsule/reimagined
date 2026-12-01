use crate::{
    Cache, Document, Error, Freshness, Http, Lyrics, Mode, PlaybackId, Preferences, Provider,
    ProviderFailure, ProviderId, ResultLyrics, SourcePreference, State, Track, TrackKey, Update,
};
use std::{collections::HashSet, path::PathBuf, sync::Arc, time::Duration};
use tokio::{sync::watch, task::JoinHandle};

#[derive(Debug, Clone)]
pub struct SourceInfo {
    pub id: ProviderId,
    pub name: String,
    pub enabled: bool,
}

pub struct Service {
    cache: Arc<Cache>,
    providers: Vec<Arc<dyn Provider>>,
    preferences: Preferences,
    active: Option<Active>,
}

struct Active {
    playback: PlaybackId,
    track: Track,
    mode: Mode,
    receiver: watch::Receiver<Update>,
    task: JoinHandle<()>,
}

impl Drop for Service {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Service {
    pub async fn with_builtins(directory: PathBuf) -> Result<Self, Error> {
        let cache = blocking(move || Cache::open(&directory)).await?;
        let providers = crate::builtins(Arc::new(Http::new()?))?;
        Self::new(cache, providers).await
    }

    pub async fn new(cache: Cache, providers: Vec<Arc<dyn Provider>>) -> Result<Self, Error> {
        let mut ids = HashSet::new();
        if providers.iter().any(|p| !ids.insert(p.id().clone())) {
            return Err(Error::Config("Duplicate provider ID".into()));
        }
        let cache = Arc::new(cache);
        let read = Arc::clone(&cache);
        let mut preferences = blocking(move || read.preferences())
            .await?
            .unwrap_or_default();
        validate_preferences(&preferences)?;
        for provider in &providers {
            if !preferences.sources.iter().any(|s| &s.id == provider.id()) {
                preferences.sources.push(SourcePreference {
                    id: provider.id().clone(),
                    enabled: matches!(provider.id().as_str(), "lrclib" | "netease" | "kugou"),
                });
            }
        }
        Ok(Self {
            cache,
            providers,
            preferences,
            active: None,
        })
    }

    pub fn sources(&self) -> Vec<SourceInfo> {
        self.preferences
            .sources
            .iter()
            .filter_map(|s| {
                let provider = self.providers.iter().find(|p| p.id() == &s.id)?;
                Some(SourceInfo {
                    id: s.id.clone(),
                    name: provider.name().to_owned(),
                    enabled: s.enabled,
                })
            })
            .collect()
    }

    pub fn preferences(&self) -> &Preferences {
        &self.preferences
    }

    pub async fn configure(&mut self, preferences: Preferences) -> Result<(), Error> {
        validate_preferences(&preferences)?;
        let store = preferences.clone();
        let cache = Arc::clone(&self.cache);
        blocking(move || cache.set_preferences(&store)).await?;
        self.cancel();
        self.preferences = preferences;
        Ok(())
    }

    pub fn register(&mut self, provider: Arc<dyn Provider>) -> Result<(), Error> {
        if self.providers.iter().any(|p| p.id() == provider.id()) {
            return Err(Error::Config("Duplicate provider ID".into()));
        }
        if !self
            .preferences
            .sources
            .iter()
            .any(|s| &s.id == provider.id())
        {
            self.preferences.sources.push(SourcePreference {
                id: provider.id().clone(),
                enabled: false,
            });
        }
        self.providers.push(provider);
        Ok(())
    }

    pub async fn reload_configs(
        &mut self,
        directory: PathBuf,
        http: Arc<dyn crate::Transport>,
    ) -> Result<(), Error> {
        let configs = blocking(move || crate::load_configs(&directory)).await?;
        let configured: Vec<_> = configs
            .into_iter()
            .map(|config| config.provider(Arc::clone(&http)))
            .collect::<Result<_, _>>()?;
        self.cancel();
        self.providers
            .retain(|p| matches!(p.id().as_str(), "lrclib" | "netease" | "kugou"));
        for provider in configured {
            self.register(provider)?;
        }
        Ok(())
    }

    pub fn cancel(&mut self) {
        if let Some(active) = self.active.take() {
            active.task.abort();
            self.cache.invalidate_pending();
        }
    }

    pub fn start(
        &mut self,
        playback: PlaybackId,
        track: Track,
        mode: Mode,
        refresh: bool,
    ) -> watch::Receiver<Update> {
        if !refresh
            && let Some(active) = &self.active
            && active.playback == playback
            && active.track == track
            && active.mode == mode
        {
            return active.receiver.clone();
        }
        self.cancel();
        let (sender, receiver) = watch::channel(Update {
            playback,
            state: State::Loading,
        });
        let providers: Vec<_> = self
            .preferences
            .sources
            .iter()
            .filter(|s| s.enabled)
            .filter_map(|s| self.providers.iter().find(|p| p.id() == &s.id))
            .filter(|p| {
                matches!(&mode, Mode::Automatic) || matches!(&mode,Mode::Source(id) if id==p.id())
            })
            .cloned()
            .collect();
        let cache = Arc::clone(&self.cache);
        let query = track.clone();
        let selection = mode.clone();
        let task = tokio::spawn(async move {
            if query.title.trim().is_empty() || query.artist.trim().is_empty() {
                publish(&sender, State::MissingMetadata);
                return;
            }
            if let Mode::Source(id) = &selection
                && providers.is_empty()
            {
                publish(&sender, State::SourceUnavailable(id.clone()));
                return;
            }
            let budget = Budget {
                deadline: tokio::time::Instant::now() + Duration::from_secs(30),
                generation: cache.generation(),
            };
            lookup(
                &query, &selection, refresh, &providers, cache, &sender, budget,
            )
            .await;
        });
        self.active = Some(Active {
            playback,
            track,
            mode,
            receiver: receiver.clone(),
            task,
        });
        receiver
    }

    pub async fn offset(&self, key: TrackKey) -> Result<i64, Error> {
        let cache = Arc::clone(&self.cache);
        blocking(move || cache.offset(&key)).await
    }
    pub async fn set_offset(&self, key: TrackKey, ms: i64) -> Result<(), Error> {
        let cache = Arc::clone(&self.cache);
        blocking(move || cache.set_offset(&key, ms)).await
    }
    pub async fn clear_cache(&mut self) -> Result<(), Error> {
        self.cancel();
        let cache = Arc::clone(&self.cache);
        blocking(move || cache.clear_results()).await
    }
}

fn validate_preferences(preferences: &Preferences) -> Result<(), Error> {
    let mut ids = HashSet::new();
    if preferences.sources.len() > 128
        || preferences
            .sources
            .iter()
            .any(|source| !ids.insert(&source.id))
    {
        return Err(Error::Config(
            "Too many or duplicate source preferences".into(),
        ));
    }
    Ok(())
}

fn publish(sender: &watch::Sender<Update>, state: State) {
    sender.send_modify(|update| update.state = state);
}

async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(job)
        .await
        .map_err(|_| Error::StorageTask)?
}

async fn cached(
    cache: Arc<Cache>,
    key: String,
    id: ProviderId,
    fingerprint: String,
) -> Result<Option<crate::CacheEntry>, Error> {
    blocking(move || cache.lookup(&key, &id, &fingerprint, crate::cache::now())).await
}

async fn store(
    cache: Arc<Cache>,
    key: String,
    id: ProviderId,
    fingerprint: String,
    document: Option<Document>,
    generation: u64,
) -> Result<(), Error> {
    blocking(move || {
        cache.store_generation(
            &key,
            &id,
            &fingerprint,
            document.as_ref(),
            crate::cache::now(),
            generation,
        )
    })
    .await
}

#[derive(Clone, Copy)]
struct Budget {
    deadline: tokio::time::Instant,
    generation: u64,
}

async fn within<T>(
    budget: Budget,
    future: impl std::future::Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    tokio::time::timeout_at(budget.deadline, future)
        .await
        .map_err(|_| Error::Timeout)?
}

fn rank(document: &Document, query: &Track) -> (u8, u64) {
    let kind = match document.lyrics {
        Lyrics::Synced(ref lyrics) if lyrics.has_words() => 0,
        Lyrics::Synced(_) => 1,
        Lyrics::Plain(_) => 2,
        Lyrics::Instrumental => 3,
    };
    (
        kind,
        document
            .duration_ms
            .zip(query.duration_ms)
            .map_or(u64::MAX, |(a, b)| a.abs_diff(b)),
    )
}

fn choose(values: Vec<crate::Candidate>, query: &Track) -> Result<Option<Document>, Error> {
    let mut best = None;
    let mut failure = None;
    for candidate in values.into_iter().take(20) {
        match candidate.resolve(query) {
            Ok(Some(document)) => {
                if best
                    .as_ref()
                    .is_none_or(|previous| rank(&document, query) < rank(previous, query))
                {
                    best = Some(document);
                }
            }
            Err(error) => {
                if failure.is_none() {
                    failure = Some(error);
                }
            }
            _ => {}
        }
    }
    if best.is_none()
        && let Some(error) = failure
    {
        return Err(error);
    }
    Ok(best)
}

async fn lookup(
    query: &Track,
    mode: &Mode,
    refresh: bool,
    providers: &[Arc<dyn Provider>],
    cache: Arc<Cache>,
    sender: &watch::Sender<Update>,
    budget: Budget,
) {
    let Ok(key) = crate::cache::track_signature(query) else {
        publish(sender, State::NotFound);
        return;
    };
    let automatic = matches!(mode, Mode::Automatic);
    let mut failures = Vec::new();
    let mut fresh = HashSet::new();
    let mut fallback = std::collections::HashMap::new();
    let mut retained = None;
    let mut instrumental = None;
    for provider in providers {
        match within(
            budget,
            cached(
                Arc::clone(&cache),
                key.clone(),
                provider.id().clone(),
                provider.fingerprint(),
            ),
        )
        .await
        {
            Ok(Some(entry)) => {
                if !refresh && entry.freshness == Freshness::Fresh {
                    fresh.insert(provider.id().clone());
                    if let Some(document) = entry.document {
                        let result = ResultLyrics {
                            provider: provider.id().clone(),
                            document,
                            freshness: Freshness::Fresh,
                        };
                        if accept(result, automatic, &mut retained, &mut instrumental, sender) {
                            return;
                        }
                    }
                } else if let Some(document) = entry.document {
                    fallback.insert(
                        provider.id().clone(),
                        ResultLyrics {
                            provider: provider.id().clone(),
                            document,
                            freshness: entry.freshness,
                        },
                    );
                }
            }
            Err(error) => {
                failures.push(ProviderFailure {
                    provider: provider.id().clone(),
                    reason: error.to_string(),
                });
                if tokio::time::Instant::now() >= budget.deadline {
                    break;
                }
            }
            _ => {}
        }
    }
    for provider in providers {
        if fresh.contains(provider.id()) {
            continue;
        }
        let result = within(budget, provider.fetch(query))
            .await
            .and_then(|values| choose(values, query));
        match result {
            Ok(document) => {
                if let Err(error) = within(
                    budget,
                    store(
                        Arc::clone(&cache),
                        key.clone(),
                        provider.id().clone(),
                        provider.fingerprint(),
                        document.clone(),
                        budget.generation,
                    ),
                )
                .await
                {
                    failures.push(ProviderFailure {
                        provider: provider.id().clone(),
                        reason: error.to_string(),
                    });
                }
                if let Some(document) = document {
                    let result = ResultLyrics {
                        provider: provider.id().clone(),
                        document,
                        freshness: Freshness::Fresh,
                    };
                    if accept(result, automatic, &mut retained, &mut instrumental, sender) {
                        return;
                    }
                }
            }
            Err(error) => {
                failures.push(ProviderFailure {
                    provider: provider.id().clone(),
                    reason: error.to_string(),
                });
                if let Some(result) = fallback.remove(provider.id())
                    && accept(result, automatic, &mut retained, &mut instrumental, sender)
                {
                    return;
                }
            }
        }
        if tokio::time::Instant::now() >= budget.deadline {
            break;
        }
    }
    if tokio::time::Instant::now() >= budget.deadline {
        for provider in providers {
            if let Some(result) = fallback.remove(provider.id())
                && accept(result, automatic, &mut retained, &mut instrumental, sender)
            {
                return;
            }
        }
    }
    if let Some(result) = retained {
        publish(
            sender,
            State::Ready {
                result,
                searching_synced: false,
            },
        );
    } else if let Some(result) = instrumental {
        publish(sender, State::Instrumental(result));
    } else if failures.is_empty() {
        publish(sender, State::NotFound);
    } else {
        publish(sender, State::Failed(failures));
    }
}

fn accept(
    result: ResultLyrics,
    automatic: bool,
    retained: &mut Option<ResultLyrics>,
    instrumental: &mut Option<ResultLyrics>,
    sender: &watch::Sender<Update>,
) -> bool {
    match &result.document.lyrics {
        Lyrics::Synced(lyrics) => {
            let complete = !automatic || lyrics.has_words();
            if !complete
                && matches!(
                    retained.as_ref().map(|result| &result.document.lyrics),
                    Some(Lyrics::Synced(_))
                )
            {
                return false;
            }
            if !complete {
                *retained = Some(result.clone());
            }
            publish(
                sender,
                State::Ready {
                    result,
                    searching_synced: !complete,
                },
            );
            complete
        }
        Lyrics::Plain(_) => {
            if retained.is_none() {
                *retained = Some(result.clone());
                publish(
                    sender,
                    State::Ready {
                        result,
                        searching_synced: automatic,
                    },
                );
            }
            !automatic
        }
        Lyrics::Instrumental => {
            if instrumental.is_none() {
                *instrumental = Some(result);
            }
            false
        }
    }
}

#[cfg(test)]
mod tests;

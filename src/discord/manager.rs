use super::activity::{NowPlaying, activity};
use super::ipc::Client;
use discord_rich_presence::activity::Activity;
use std::{
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};
use thiserror::Error;

/// Replace with the Capsule Discord application ID, or set `CAPSULE_DISCORD_APP_ID`.
pub(crate) const APPLICATION_ID: &str = "1577367506853564599";
const ENV_APPLICATION_ID: &str = "CAPSULE_DISCORD_APP_ID";
const CONNECT_RETRY_MIN: Duration = Duration::from_secs(2);
const CONNECT_RETRY_MAX: Duration = Duration::from_secs(60);
const PROGRESS_THRESHOLD: Duration = Duration::from_millis(1_500);
const REFRESH_INTERVAL: Duration = Duration::from_secs(20);
const IDLE_WAIT: Duration = Duration::from_secs(30 * 60);
const MIN_WAIT: Duration = Duration::from_millis(100);

#[derive(Debug, Error)]
enum DiscordError {
    #[error("Discord is not running")]
    Unavailable,
    #[error("Discord rejected the connection: {0}")]
    Connection(String),
    #[error("Discord could not update the activity: {0}")]
    Activity(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ApplicationId(String);

impl ApplicationId {
    fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        let digits = value.len() >= 17 && value.len() <= 20;
        (digits
            && value.bytes().all(|byte| byte.is_ascii_digit())
            && value.bytes().any(|byte| byte != b'0'))
        .then(|| Self(value.to_owned()))
    }

    fn as_str(&self) -> &str {
        &self.0
    }
}

fn application_id() -> Option<ApplicationId> {
    std::env::var(ENV_APPLICATION_ID)
        .ok()
        .and_then(|value| ApplicationId::parse(&value))
        .or_else(|| ApplicationId::parse(APPLICATION_ID))
}

pub fn configured() -> bool {
    application_id().is_some()
}

trait Transport {
    fn connect(&mut self) -> Result<(), DiscordError>;
    fn set(&mut self, activity: Activity<'static>) -> Result<(), DiscordError>;
    fn clear(&mut self) -> Result<(), DiscordError>;
    fn close(&mut self);
}

struct DiscordClient {
    client: Client,
}

impl DiscordClient {
    fn new(id: &ApplicationId) -> Self {
        Self {
            client: Client::new(id.as_str()),
        }
    }
}

impl Transport for DiscordClient {
    fn connect(&mut self) -> Result<(), DiscordError> {
        self.client.connect().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                DiscordError::Unavailable
            } else {
                DiscordError::Connection(error.to_string())
            }
        })
    }

    fn set(&mut self, activity: Activity<'static>) -> Result<(), DiscordError> {
        self.client
            .update(Some(activity))
            .map_err(|error| DiscordError::Activity(error.to_string()))
    }

    fn clear(&mut self) -> Result<(), DiscordError> {
        self.client
            .update(None)
            .map_err(|error| DiscordError::Activity(error.to_string()))
    }

    fn close(&mut self) {
        self.client.close();
    }
}

struct Session<T> {
    transport: T,
    enabled: bool,
    connected: bool,
    pending: Option<Snapshot>,
    dirty: bool,
    last_sent: Instant,
    backoff: Duration,
    next_attempt: Instant,
}

impl<T: Transport> Session<T> {
    fn new(transport: T, enabled: bool, clock: Instant) -> Self {
        Self {
            transport,
            enabled,
            connected: false,
            pending: None,
            dirty: false,
            last_sent: clock,
            backoff: CONNECT_RETRY_MIN,
            next_attempt: clock,
        }
    }

    fn publish(&mut self, next: Option<Snapshot>) {
        if differs(self.pending.as_ref(), next.as_ref()) {
            self.dirty = true;
            self.pending = next;
        }
    }

    fn set_enabled(&mut self, enabled: bool, clock: Instant) {
        if enabled == self.enabled {
            return;
        }
        self.enabled = enabled;
        if enabled {
            self.next_attempt = clock;
            self.dirty = self.pending.is_some();
            return;
        }
        self.pending = None;
        self.disconnect();
    }

    fn disconnect(&mut self) {
        self.dirty = false;
        if self.connected {
            let _ = self.transport.clear();
            self.transport.close();
            self.connected = false;
        }
    }

    fn shutdown(&mut self) {
        self.enabled = false;
        self.pending = None;
        self.disconnect();
    }

    fn service(&mut self, clock: Instant, wall: SystemTime) -> Duration {
        if !self.enabled || self.pending.is_none() {
            self.disconnect();
            self.backoff = CONNECT_RETRY_MIN;
            self.next_attempt = clock;
            return IDLE_WAIT;
        }
        if !self.connected {
            if clock < self.next_attempt {
                return self.next_attempt.saturating_duration_since(clock);
            }
            if self.transport.connect().is_err() {
                return self.retry(clock);
            }
            self.connected = true;
            self.backoff = CONNECT_RETRY_MIN;
            self.dirty = self.pending.is_some();
        }
        if self.pending.is_some()
            && clock.saturating_duration_since(self.last_sent) >= REFRESH_INTERVAL
        {
            self.dirty = true;
        }
        if self.dirty {
            let applied = match &self.pending {
                Some(snapshot) => {
                    let observed_at = wall
                        .checked_sub(clock.saturating_duration_since(snapshot.observed))
                        .unwrap_or(wall);
                    self.transport.set(activity(&snapshot.now, observed_at))
                }
                None => self.transport.clear(),
            };
            if applied.is_err() {
                self.transport.close();
                self.connected = false;
                self.dirty = true;
                return self.retry(clock);
            }
            self.dirty = false;
            self.last_sent = clock;
        }
        if self.pending.is_some() {
            (self.last_sent + REFRESH_INTERVAL)
                .saturating_duration_since(clock)
                .max(MIN_WAIT)
        } else {
            IDLE_WAIT
        }
    }

    fn retry(&mut self, clock: Instant) -> Duration {
        self.next_attempt = clock + self.backoff;
        let wait = self.backoff;
        self.backoff = (self.backoff * 2).min(CONNECT_RETRY_MAX);
        wait
    }
}

#[derive(Clone)]
struct Snapshot {
    now: NowPlaying,
    observed: Instant,
}

fn differs(previous: Option<&Snapshot>, next: Option<&Snapshot>) -> bool {
    let (Some(previous), Some(next)) = (previous, next) else {
        return previous.is_some() != next.is_some();
    };
    if previous.now.track != next.now.track
        || previous.now.duration != next.now.duration
        || previous.now.state.playing() != next.now.state.playing()
    {
        return true;
    }
    let elapsed = next.observed.saturating_duration_since(previous.observed);
    let expected = if previous.now.state.playing() {
        previous.now.state.position().saturating_add(elapsed)
    } else {
        previous.now.state.position()
    };
    expected.abs_diff(next.now.state.position()) >= PROGRESS_THRESHOLD
}

#[derive(Default)]
struct Desired {
    enabled: bool,
    now: Option<Snapshot>,
    shutdown: bool,
}

struct Worker {
    desired: Arc<Mutex<Desired>>,
    wake: SyncSender<()>,
    thread: JoinHandle<()>,
}

#[derive(Default)]
pub struct DiscordPresence {
    worker: Option<Worker>,
}

impl DiscordPresence {
    pub fn start(enabled: bool) -> Self {
        let mut presence = Self::default();
        if enabled {
            presence.set_enabled(true);
        }
        presence
    }

    pub fn active(&self) -> bool {
        self.worker.is_some()
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if enabled
            && self.worker.is_none()
            && let Some(id) = application_id()
        {
            let desired = Arc::new(Mutex::new(Desired::default()));
            let shared = desired.clone();
            let (wake, inbox) = mpsc::sync_channel(1);
            if let Ok(thread) =
                thread::Builder::new()
                    .name("capsule-discord".into())
                    .spawn(move || {
                        let client = DiscordClient::new(&id);
                        worker(Session::new(client, false, Instant::now()), &shared, inbox);
                    })
            {
                self.worker = Some(Worker {
                    desired,
                    wake,
                    thread,
                });
            }
        }
        self.update(|desired| {
            let changed = desired.enabled != enabled;
            desired.enabled = enabled;
            if !enabled {
                desired.now = None;
            }
            changed
        });
    }

    pub fn publish(&self, now: Option<NowPlaying>) {
        self.update(|desired| {
            let now = now
                .filter(|now| desired.enabled && now.state.playing())
                .map(|now| Snapshot {
                    now,
                    observed: Instant::now(),
                });
            if !differs(desired.now.as_ref(), now.as_ref()) {
                return false;
            }
            desired.now = now;
            true
        });
    }

    fn update(&self, update: impl FnOnce(&mut Desired) -> bool) {
        if let Some(worker) = &self.worker
            && let Ok(mut desired) = worker.desired.lock()
            && update(&mut desired)
        {
            let _ = worker.wake.try_send(());
        }
    }
}

impl Drop for DiscordPresence {
    fn drop(&mut self) {
        self.update(|desired| {
            desired.shutdown = true;
            true
        });
        if let Some(worker) = self.worker.take() {
            drop(worker.wake);
            let _ = worker.thread.join();
        }
    }
}

fn worker<T: Transport>(mut session: Session<T>, desired: &Mutex<Desired>, inbox: Receiver<()>) {
    loop {
        let Ok(state) = desired.lock() else { break };
        if state.shutdown {
            break;
        }
        let (enabled, now) = (state.enabled, state.now.clone());
        drop(state);
        let clock = Instant::now();
        session.set_enabled(enabled, clock);
        session.publish(now);
        let wait = session.service(clock, SystemTime::now());
        if matches!(
            inbox.recv_timeout(wait),
            Err(RecvTimeoutError::Disconnected)
        ) {
            break;
        }
    }
    session.shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discord::activity::{PlaybackState, TrackPresence};
    use serde_json::Value;

    #[derive(Default)]
    struct Fake {
        connected: bool,
        connects: usize,
        closes: usize,
        clears: usize,
        activities: Vec<Value>,
        fail_connect: bool,
        fail_set: bool,
    }

    impl Transport for Fake {
        fn connect(&mut self) -> Result<(), DiscordError> {
            self.connects += 1;
            if self.fail_connect {
                return Err(DiscordError::Unavailable);
            }
            self.connected = true;
            Ok(())
        }

        fn set(&mut self, activity: Activity<'static>) -> Result<(), DiscordError> {
            if self.fail_set {
                return Err(DiscordError::Activity("broken pipe".into()));
            }
            self.activities
                .push(serde_json::to_value(activity).unwrap());
            Ok(())
        }

        fn clear(&mut self) -> Result<(), DiscordError> {
            self.clears += 1;
            Ok(())
        }

        fn close(&mut self) {
            self.connected = false;
            self.closes += 1;
        }
    }

    fn song(position: Duration) -> NowPlaying {
        NowPlaying {
            track: TrackPresence {
                title: "Weird Fishes".into(),
                artist: "Radiohead".into(),
                album: Some("In Rainbows".into()),
                artwork: None,
            },
            state: PlaybackState::Playing { position },
            duration: Some(Duration::from_secs(200)),
        }
    }

    #[test]
    fn resolved_artwork_republishes_the_same_song() {
        let mut track = song(Duration::from_secs(10));
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(Snapshot {
            now: track.clone(),
            observed: now,
        }));
        session.service(now, SystemTime::now());
        let cover = "https://is1-ssl.mzstatic.com/album/600x600bb.jpg";
        track.track.artwork = Some(cover.into());
        session.publish(Some(Snapshot {
            now: track,
            observed: now + Duration::from_secs(1),
        }));
        session.service(now + Duration::from_secs(1), SystemTime::now());
        assert_eq!(session.transport.activities.len(), 2);
        assert_eq!(
            session.transport.activities[1]["assets"]["large_image"],
            cover
        );
    }

    #[test]
    fn connects_automatically_and_publishes_the_current_track_once() {
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(Snapshot {
            now: song(Duration::from_secs(10)),
            observed: now,
        }));
        session.service(now, SystemTime::now());
        assert_eq!(session.transport.connects, 1);
        assert_eq!(session.transport.activities.len(), 1);
        let value = &session.transport.activities[0];
        assert_eq!(value["details"], "Weird Fishes");
        assert!(value.get("assets").is_none());
        assert_eq!(value["buttons"][0]["label"], "Get capsule");
    }

    #[test]
    fn normal_progress_keeps_the_connection_and_the_original_timestamps() {
        let now = Instant::now();
        let wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(Snapshot {
            now: song(Duration::from_secs(10)),
            observed: now,
        }));
        session.service(now, wall);

        for seconds in 1..=60 {
            let elapsed = Duration::from_secs(seconds);
            session.publish(Some(Snapshot {
                now: song(Duration::from_secs(10 + seconds)),
                observed: now + elapsed,
            }));
            session.service(now + elapsed, wall + elapsed);
        }

        assert_eq!(session.transport.connects, 1);
        assert_eq!(session.transport.closes, 0);
        assert_eq!(session.transport.activities.len(), 4);
        for value in &session.transport.activities {
            assert_eq!(value["timestamps"]["start"], 990_000);
            assert_eq!(value["timestamps"]["end"], 1_190_000);
        }

        let elapsed = Duration::from_secs(61);
        session.publish(Some(Snapshot {
            now: song(Duration::from_secs(90)),
            observed: now + elapsed,
        }));
        session.service(now + elapsed, wall + elapsed);
        assert_eq!(session.transport.activities.len(), 5);
        assert_eq!(
            session.transport.activities[4]["timestamps"]["start"],
            971_000
        );
    }

    #[test]
    fn pausing_clears_closes_and_stays_idle_until_playback_resumes() {
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(Snapshot {
            now: song(Duration::from_secs(10)),
            observed: now,
        }));
        session.service(now, SystemTime::now());
        session.publish(None);
        assert_eq!(
            session.service(now + Duration::from_secs(1), SystemTime::now()),
            IDLE_WAIT
        );
        assert_eq!(session.transport.clears, 1);
        assert_eq!(session.transport.closes, 1);
        session.service(now + Duration::from_secs(120), SystemTime::now());
        assert_eq!(session.transport.connects, 1);
        session.publish(Some(Snapshot {
            now: song(Duration::from_secs(10)),
            observed: now + Duration::from_secs(121),
        }));
        session.service(now + Duration::from_secs(121), SystemTime::now());
        assert_eq!(session.transport.connects, 2);
        assert_eq!(session.transport.activities.len(), 2);
    }

    #[test]
    fn reconnection_restores_the_current_track_after_discord_restarts() {
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(Snapshot {
            now: song(Duration::from_secs(10)),
            observed: now,
        }));
        session.service(now, SystemTime::now());
        session.transport.fail_set = true;
        session.publish(Some(Snapshot {
            now: song(Duration::from_secs(30)),
            observed: now + Duration::from_secs(1),
        }));
        let wait = session.service(now + Duration::from_secs(1), SystemTime::now());
        assert!(!session.connected);
        assert_eq!(session.transport.closes, 1);
        assert_eq!(wait, CONNECT_RETRY_MIN);
        session.transport.fail_set = false;
        session.service(now + Duration::from_secs(1) + wait, SystemTime::now());
        assert_eq!(session.transport.connects, 2);
        assert_eq!(session.transport.activities.len(), 2);
        assert_eq!(session.transport.activities[1]["details"], "Weird Fishes");
    }

    #[test]
    fn retries_grow_exponentially_and_stop_at_the_cap() {
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.transport.fail_connect = true;
        session.publish(Some(Snapshot {
            now: song(Duration::ZERO),
            observed: now,
        }));
        let mut clock = now;
        let mut waits = Vec::new();
        for _ in 0..7 {
            waits.push(session.service(clock, SystemTime::now()));
            clock += waits.last().copied().unwrap();
        }
        assert_eq!(
            waits,
            [
                Duration::from_secs(2),
                Duration::from_secs(4),
                Duration::from_secs(8),
                Duration::from_secs(16),
                Duration::from_secs(32),
                CONNECT_RETRY_MAX,
                CONNECT_RETRY_MAX,
            ]
        );
        assert!(!session.connected);
    }

    #[test]
    fn disabling_clears_the_activity_and_stops_reconnecting() {
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(Snapshot {
            now: song(Duration::from_secs(10)),
            observed: now,
        }));
        session.service(now, SystemTime::now());
        session.set_enabled(false, now);
        assert_eq!(session.transport.clears, 1);
        assert_eq!(session.transport.closes, 1);
        let connects = session.transport.connects;
        let clears = session.transport.clears;
        assert_eq!(
            session.service(now + Duration::from_secs(120), SystemTime::now()),
            IDLE_WAIT
        );
        assert_eq!(session.transport.connects, connects);
        assert_eq!(session.transport.clears, clears);
        assert_eq!(session.transport.activities.len(), 1);
    }

    #[test]
    fn track_completion_clears_the_activity() {
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(Snapshot {
            now: song(Duration::from_secs(10)),
            observed: now,
        }));
        session.service(now, SystemTime::now());
        session.publish(None);
        session.service(now + Duration::from_secs(1), SystemTime::now());
        assert_eq!(session.transport.clears, 1);
        assert_eq!(session.transport.activities.len(), 1);
    }

    #[test]
    fn shutdown_clears_the_activity_and_releases_the_connection() {
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(Snapshot {
            now: song(Duration::from_secs(10)),
            observed: now,
        }));
        session.service(now, SystemTime::now());
        session.shutdown();
        assert_eq!(session.transport.clears, 1);
        assert_eq!(session.transport.closes, 1);
        assert!(!session.connected);
    }

    #[test]
    fn application_ids_reject_placeholders_and_accept_discord_snowflakes() {
        assert!(ApplicationId::parse("000000000000000000").is_none());
        assert!(ApplicationId::parse("not-a-snowflake").is_none());
        assert!(ApplicationId::parse("1234").is_none());
        assert_eq!(
            ApplicationId::parse(" 1234567890123456789 ")
                .unwrap()
                .as_str(),
            "1234567890123456789"
        );
    }
}

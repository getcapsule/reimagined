use super::activity::{NowPlaying, PlaybackState, activity};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient, activity::Activity};
use std::{
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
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
// Discord animates the progress bar client-side, so a paused card is republished
// often enough to keep the bar anchored at the frozen position. Its update budget
// is five per twenty seconds, so four seconds is the fastest safe cadence.
const PAUSED_REFRESH: Duration = Duration::from_secs(4);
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
    client: DiscordIpcClient,
}

impl DiscordClient {
    fn new(id: &ApplicationId) -> Self {
        Self {
            client: DiscordIpcClient::new(id.as_str()),
        }
    }
}

impl Transport for DiscordClient {
    fn connect(&mut self) -> Result<(), DiscordError> {
        self.client.connect().map_err(|error| {
            if matches!(error, discord_rich_presence::error::Error::IPCNotFound) {
                DiscordError::Unavailable
            } else {
                DiscordError::Connection(error.to_string())
            }
        })
    }

    fn set(&mut self, activity: Activity<'static>) -> Result<(), DiscordError> {
        self.client
            .set_activity(activity)
            .map_err(|error| DiscordError::Activity(error.to_string()))
    }

    fn clear(&mut self) -> Result<(), DiscordError> {
        self.client
            .clear_activity()
            .map_err(|error| DiscordError::Activity(error.to_string()))
    }

    fn close(&mut self) {
        let _ = self.client.close();
    }
}

struct Session<T> {
    transport: T,
    enabled: bool,
    connected: bool,
    pending: Option<NowPlaying>,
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

    fn publish(&mut self, next: Option<NowPlaying>) {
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
        self.dirty = false;
        if self.connected {
            let _ = self.transport.clear();
            self.transport.close();
            self.connected = false;
        }
    }

    fn shutdown(&mut self) {
        self.enabled = false;
        if self.connected {
            let _ = self.transport.clear();
            self.transport.close();
            self.connected = false;
        }
    }

    fn service(&mut self, clock: Instant, wall: SystemTime) -> Duration {
        if !self.enabled {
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
            && clock.saturating_duration_since(self.last_sent) >= self.refresh_interval()
        {
            self.dirty = true;
        }
        if self.dirty {
            let applied = match &self.pending {
                Some(now) => self.transport.set(activity(now, wall)),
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
            (self.last_sent + self.refresh_interval())
                .saturating_duration_since(clock)
                .max(MIN_WAIT)
        } else {
            IDLE_WAIT
        }
    }

    fn refresh_interval(&self) -> Duration {
        match self.pending.as_ref().map(|now| now.state.playing()) {
            Some(false) => PAUSED_REFRESH,
            _ => REFRESH_INTERVAL,
        }
    }

    fn retry(&mut self, clock: Instant) -> Duration {
        self.next_attempt = clock + self.backoff;
        let wait = self.backoff;
        self.backoff = (self.backoff * 2).min(CONNECT_RETRY_MAX);
        wait
    }
}

fn differs(previous: Option<&NowPlaying>, next: Option<&NowPlaying>) -> bool {
    let (Some(previous), Some(next)) = (previous, next) else {
        return previous.is_some() != next.is_some();
    };
    if previous.track != next.track || previous.duration != next.duration {
        return true;
    }
    match (previous.state, next.state) {
        (PlaybackState::Paused { position: before }, PlaybackState::Paused { position: after }) => {
            before != after
        }
        _ => {
            previous.state.playing() != next.state.playing()
                || previous.state.position().abs_diff(next.state.position()) >= PROGRESS_THRESHOLD
        }
    }
}

enum Command {
    Publish(Option<NowPlaying>),
    Enable(bool),
    Shutdown,
}

pub struct DiscordPresence {
    commands: Option<Sender<Command>>,
    worker: Option<JoinHandle<()>>,
}

impl DiscordPresence {
    pub fn start(enabled: bool) -> Self {
        let Some(id) = application_id() else {
            return Self {
                commands: None,
                worker: None,
            };
        };
        let (commands, inbox) = mpsc::channel();
        let session = Session::new(DiscordClient::new(&id), enabled, Instant::now());
        match thread::Builder::new()
            .name("capsule-discord".into())
            .spawn(move || worker(session, inbox))
        {
            Ok(worker) => Self {
                commands: Some(commands),
                worker: Some(worker),
            },
            Err(_) => Self {
                commands: None,
                worker: None,
            },
        }
    }

    pub fn active(&self) -> bool {
        self.commands.is_some()
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.send(Command::Enable(enabled));
    }

    pub fn publish(&self, now: Option<NowPlaying>) {
        self.send(Command::Publish(now));
    }

    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }
}

impl Drop for DiscordPresence {
    fn drop(&mut self) {
        self.send(Command::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn worker<T: Transport>(mut session: Session<T>, inbox: Receiver<Command>) {
    loop {
        let wait = session.service(Instant::now(), SystemTime::now());
        match inbox.recv_timeout(wait) {
            Ok(Command::Publish(next)) => session.publish(next),
            Ok(Command::Enable(enabled)) => session.set_enabled(enabled, Instant::now()),
            Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                session.shutdown();
                break;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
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

    fn paused(position: Duration) -> NowPlaying {
        NowPlaying {
            state: PlaybackState::Paused { position },
            ..song(position)
        }
    }

    #[test]
    fn resolved_artwork_republishes_the_same_song_while_playing_or_paused() {
        for mut track in [
            song(Duration::from_secs(10)),
            paused(Duration::from_secs(10)),
        ] {
            let now = Instant::now();
            let mut session = Session::new(Fake::default(), true, now);
            session.publish(Some(track.clone()));
            session.service(now, SystemTime::now());
            let cover = "https://i.scdn.co/image/album-cover";
            track.track.artwork = Some(cover.into());
            session.publish(Some(track));
            session.service(now + Duration::from_secs(1), SystemTime::now());
            assert_eq!(session.transport.activities.len(), 2);
            assert_eq!(
                session.transport.activities[1]["assets"]["large_image"],
                cover
            );
        }
    }

    #[test]
    fn connects_automatically_and_publishes_the_current_track_once() {
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(song(Duration::from_secs(10))));
        session.service(now, SystemTime::now());
        assert_eq!(session.transport.connects, 1);
        assert_eq!(session.transport.activities.len(), 1);
        let value = &session.transport.activities[0];
        assert_eq!(value["details"], "Weird Fishes");
        assert_eq!(value["assets"]["large_image"], "capsule");
        assert_eq!(value["buttons"][0]["label"], "Get capsule");
    }

    #[test]
    fn normal_progress_does_not_republish_but_seeking_does() {
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(song(Duration::from_secs(10))));
        session.service(now, SystemTime::now());
        session.publish(Some(song(Duration::from_millis(10_400))));
        session.service(now + Duration::from_millis(400), SystemTime::now());
        assert_eq!(session.transport.activities.len(), 1);
        session.publish(Some(song(Duration::from_secs(90))));
        session.service(now + Duration::from_secs(1), SystemTime::now());
        assert_eq!(session.transport.activities.len(), 2);
        assert!(session.transport.activities[1].get("timestamps").is_some());
    }

    #[test]
    fn pausing_anchors_the_bar_at_the_position_and_resuming_restores_the_timer() {
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(song(Duration::from_secs(10))));
        session.service(now, SystemTime::now());
        assert!(session.transport.activities[0].get("timestamps").is_some());
        session.publish(Some(paused(Duration::from_secs(12))));
        session.service(now + Duration::from_secs(1), SystemTime::now());
        assert_eq!(session.transport.activities.len(), 2);
        let frozen = &session.transport.activities[1]["timestamps"];
        let (start, end) = (
            frozen["start"].as_i64().unwrap(),
            frozen["end"].as_i64().unwrap(),
        );
        assert_eq!(
            end - start,
            200_000,
            "the whole duration still bounds the bar"
        );
        assert_eq!(
            session.transport.activities[1]["state"],
            "Paused - Radiohead (0:12)"
        );
        session.publish(Some(song(Duration::from_secs(12))));
        session.service(now + Duration::from_secs(2), SystemTime::now());
        let resumed = &session.transport.activities[2]["timestamps"];
        let start = resumed["start"].as_i64().unwrap();
        let end = resumed["end"].as_i64().unwrap();
        assert_eq!(end - start, 200_000);
    }

    #[test]
    fn paused_presence_is_rerepublished_to_keep_the_bar_anchored() {
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(paused(Duration::from_secs(30))));
        session.service(now, SystemTime::now());
        assert_eq!(session.transport.activities.len(), 1);
        let wait = session.service(now + PAUSED_REFRESH, SystemTime::now());
        assert_eq!(session.transport.activities.len(), 2);
        assert_eq!(
            session.transport.activities[1]["state"],
            "Paused - Radiohead (0:30)"
        );
        assert!(
            session.transport.activities[1]["timestamps"]["end"].is_i64(),
            "a re-anchored card keeps its start/end pair"
        );
        assert_eq!(wait, PAUSED_REFRESH.max(MIN_WAIT));
    }

    #[test]
    fn seeking_while_paused_republishes_the_frozen_position() {
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(paused(Duration::from_secs(10))));
        session.service(now, SystemTime::now());
        session.publish(Some(paused(Duration::from_secs(75))));
        session.service(now + Duration::from_secs(1), SystemTime::now());
        assert_eq!(session.transport.activities.len(), 2);
        assert_eq!(
            session.transport.activities[1]["state"],
            "Paused - Radiohead (1:15)"
        );
        let frozen = &session.transport.activities[1]["timestamps"];
        let (start, end) = (
            frozen["start"].as_i64().unwrap(),
            frozen["end"].as_i64().unwrap(),
        );
        assert_eq!(end - start, 200_000);
    }

    #[test]
    fn reconnection_restores_the_current_track_after_discord_restarts() {
        let now = Instant::now();
        let mut session = Session::new(Fake::default(), true, now);
        session.publish(Some(song(Duration::from_secs(10))));
        session.service(now, SystemTime::now());
        session.transport.fail_set = true;
        session.publish(Some(song(Duration::from_secs(30))));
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
        session.publish(Some(song(Duration::from_secs(10))));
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
        session.publish(Some(song(Duration::from_secs(10))));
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
        session.publish(Some(song(Duration::from_secs(10))));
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

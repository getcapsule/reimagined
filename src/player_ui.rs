use capsule::audio::{AudioError, Event, OutputDevice, Playback, Player, Source, TrackInfo};
use capsule::discord::{DiscordPresence, NowPlaying, PlaybackState, Preference, TrackPresence};
mod artwork;
mod autoplay;
mod background;
mod context;
mod discover;
mod dock;
mod equalizer;
#[cfg(windows)]
mod frame;
mod library;
mod lyrics;
mod material;
mod mini;
#[cfg(windows)]
mod mini_frame;
mod motion;
mod playlists;
mod search;
mod skeleton;
use capsule::library::Track;
use capsule::library::playlists::SavedTrack;
use capsule::queue::Queue;
use iced::{Color, Element, Size, Subscription, Task, Theme, window};
use std::{path::PathBuf, time::Duration};

pub(super) fn run(player: Player, paths: impl Iterator<Item = PathBuf> + 'static) -> iced::Result {
    let theme = Theme::custom(
        String::from("Capsule"),
        iced::theme::Palette {
            background: background::BASE,
            text: material::TEXT,
            primary: background::FALLBACK_ACCENT,
            success: Color::from_rgb8(124, 205, 165),
            warning: Color::from_rgb8(224, 181, 113),
            danger: Color::from_rgb8(255, 153, 139),
        },
    );
    let paths: Vec<_> = paths.collect();
    let boot = move || {
        let (_, open) = window::open(main_window_settings());
        let mut app = App::new(
            theme.clone(),
            player.clone(),
            paths.iter().cloned(),
            vec![OutputDevice::System],
        );
        if let Ok(dir) = capsule::library::data_dir()
            && let Ok(service) = capsule::covers::Service::new(reqwest::Client::new(), &dir)
        {
            app.artwork.attach_service(std::sync::Arc::new(service));
        }
        let window = open.then(|_| {
            #[cfg(windows)]
            {
                frame::install()
            }
            #[cfg(not(windows))]
            {
                Task::none()
            }
        });
        let task = Task::batch([
            window,
            load_devices(OutputDevice::available),
            app.sync_art(),
            app.discover.refresh(app.youtube.clone()),
            app.library.update(library::Msg::Open).map(Message::Library),
        ]);
        (app, task)
    };
    iced::daemon(boot, App::update, App::daemon_view)
        .title(|app: &App, window| {
            if app.mini.window == Some(window) {
                String::from("Capsule Mini Player")
            } else {
                String::from("capsule")
            }
        })
        .settings(iced::Settings {
            default_text_size: iced::Pixels(13.),
            antialiasing: true,
            ..Default::default()
        })
        .font(include_bytes!("../assets/fonts/Manrope.ttf").as_slice())
        .default_font(material::TYPE)
        .theme(|app: &App, _| app.theme.clone())
        .style(|_, theme| iced::theme::Style {
            background_color: Color::TRANSPARENT,
            text_color: theme.palette().text,
        })
        .subscription(App::subscription)
        .run()
}

fn main_window_settings() -> window::Settings {
    window::Settings {
        size: WINDOW_SIZE,
        transparent: false,
        decorations: !cfg!(windows),
        icon: image::load_from_memory(include_bytes!("../assets/logo.png"))
            .ok()
            .and_then(|img| {
                let rgba = img.thumbnail(48, 48).to_rgba8();
                let (w, h) = rgba.dimensions();
                window::icon::from_rgba(rgba.into_raw(), w, h).ok()
            }),
        min_size: Some(Size::new(570.0, 445.0)),
        exit_on_close_request: false,
        ..Default::default()
    }
}

const WINDOW_SIZE: Size = Size::new(1080., 740.);

fn load_devices(discover: impl FnOnce() -> Vec<OutputDevice> + Send + 'static) -> Task<Message> {
    Task::perform(
        async move {
            tokio::task::spawn_blocking(discover)
                .await
                .unwrap_or_else(|_| vec![OutputDevice::System])
        },
        Message::DevicesLoaded,
    )
}

fn playback_keys() -> Subscription<Message> {
    iced::event::listen_with(|event, status, _| {
        if status != iced::event::Status::Ignored {
            return None;
        }
        if let iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
            key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Space),
            modifiers,
            repeat: false,
            ..
        }) = event
            && modifiers == iced::keyboard::Modifiers::empty()
        {
            Some(Message::Toggle)
        } else {
            None
        }
    })
}

enum Transport {
    Idle,
    Opening { playback: Playback, playing: bool },
    Playing(Playback),
    Paused(Playback),
    Ended(Duration),
    Failed(String),
}

#[derive(Debug, Clone)]
enum QueueItem {
    Direct(Source),
    Indexed(Track),
}
impl QueueItem {
    fn path(&self) -> Option<&std::path::Path> {
        match self {
            Self::Direct(Source::File(path)) => Some(path),
            Self::Indexed(track) => Some(&track.path),
            Self::Direct(Source::StereoCheck | Source::YouTube(_) | Source::Imported(_)) => None,
        }
    }
    fn saved(&self) -> SavedTrack {
        match self {
            Self::Indexed(t) => SavedTrack::File(t.clone()),
            Self::Direct(Source::StereoCheck) => SavedTrack::StereoCheck,
            Self::Direct(Source::YouTube(t)) => SavedTrack::YouTube((**t).clone()),
            Self::Direct(Source::Imported(t)) => SavedTrack::Imported(t.track.clone()),
            Self::Direct(Source::File(path)) => SavedTrack::File(Track {
                path: path.clone(),
                title: self.title().to_owned(),
                artist: String::new(),
            }),
        }
    }
    fn from_saved(track: &SavedTrack) -> Self {
        match track {
            SavedTrack::File(t) => Self::Indexed(t.clone()),
            SavedTrack::StereoCheck => Self::Direct(Source::StereoCheck),
            SavedTrack::YouTube(t) => Self::Direct(Source::YouTube(t.clone().into())),
            SavedTrack::Imported(t) => Self::Direct(Source::Imported(t.clone().into())),
        }
    }
    fn into_source(self) -> Source {
        match self {
            Self::Direct(s) => s,
            Self::Indexed(t) => Source::File(t.path),
        }
    }
    fn title(&self) -> &str {
        match self {
            Self::Direct(s) => source_name(s),
            Self::Indexed(t) => &t.title,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
enum Screen {
    Settings,
    Discover,
    Audio,
    Player,
    Library,
    Playlists,
    Lyrics,
    SplitPlayer,
}

impl Screen {
    fn shows_lyrics(self) -> bool {
        matches!(self, Self::Lyrics | Self::SplitPlayer)
    }

    const ALL: [Self; 8] = [
        Self::Settings,
        Self::Discover,
        Self::Audio,
        Self::Player,
        Self::Library,
        Self::Playlists,
        Self::Lyrics,
        Self::SplitPlayer,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DockPopup {
    Queue,
    Volume,
}

struct App {
    search: search::Pane,
    youtube: std::sync::Arc<capsule::providers::youtube::Youtube>,
    library: library::Pane,
    playlists: playlists::Pane,
    lyrics: lyrics::Pane,
    lyrics_playback: u64,
    playlist_picker: Option<playlists::Pane>,
    picker_revision: u64,
    screen: Screen,
    split_return: Screen,
    theme: Theme,
    motion: motion::Motion,
    ambient: background::Transition,
    player: Player,
    queue: Queue<QueueItem>,
    menu: Option<(iced::Point, Vec<(&'static str, Message)>)>,
    request_end: usize,
    request_start: usize,
    skipped: std::collections::BTreeMap<usize, String>,
    artwork: artwork::Artwork,
    mini: mini::Mini,
    equalizer: equalizer::Equalizer,
    appearance: material::Appearance,
    appearance_error: Option<String>,
    presence: DiscordPresence,
    presence_enabled: bool,
    presence_error: Option<String>,
    logo: iced::widget::image::Handle,
    shuffle_order: Option<Vec<usize>>,
    repeat: bool,
    autoplay: autoplay::Autoplay,
    discover: discover::Pane,
    #[cfg(windows)]
    maximized: bool,
    window_size: Size,
    sidebar_expanded: bool,
    dock_popup: Option<DockPopup>,
    transport: Transport,
    info: Option<TrackInfo>,
    devices: Vec<OutputDevice>,
    device: OutputDevice,
    volume: u8,
    mute_restore: u8,
    muted: bool,
    scrub: Option<f32>,
}

#[derive(Debug, Clone)]
enum Message {
    DevicesLoaded(Vec<OutputDevice>),
    Lyrics(lyrics::Msg),
    ShowLyrics,
    ToggleSplitPlayer,
    Search(search::Msg),
    ShowDiscover,
    RefreshDiscover,
    Discover(discover::Msg),
    DiscoverLoaded(u64, Result<std::sync::Arc<[discover::Pick]>, String>),
    DiscoverPlay {
        revision: u64,
        index: usize,
    },
    DiscoverCover(
        u64,
        capsule::providers::youtube::VideoId,
        Result<Option<iced::widget::image::Handle>, String>,
    ),
    #[cfg(windows)]
    Window(frame::Action),
    #[cfg(windows)]
    FrameUnavailable,
    WindowResized(window::Id, Size),
    WindowMoved(window::Id, iced::Point),
    WindowClosed(window::Id),
    WindowCloseRequested(window::Id),
    WindowUnfocused(window::Id),
    OpenMiniPlayer,
    #[cfg(windows)]
    MiniOpened(window::Id),
    #[cfg(windows)]
    MiniBackdrop(window::Id, bool),
    CloseMiniPlayer,
    ShowMainWindow,
    MiniDrag,
    MiniResize(window::Direction),
    MiniPersist(u64),
    ToggleMiniLyrics,
    ToggleMiniVolume,
    CloseMiniVolume,
    ToggleMute,
    ShowLibrary,
    ShowPlaylists,
    SaveQueue,
    Shuffle,
    Repeat,
    Autoplay(bool),
    AutoplayNext,
    AutoplayLoaded(u64, Option<capsule::providers::youtube::RadioPage>),
    AudioSettings,
    EqualizerEnabled(bool),
    EqualizerPreventClipping(bool),
    EqualizerPreset(equalizer::Preset),
    EqualizerBand(usize, f32),
    EqualizerBandReset(usize),
    EqualizerResetAll,
    EqualizerCommit,
    CloseMenu,
    TrackMenu(SavedTrack, iced::Point),
    QueueMenu(usize, iced::Point),
    Enqueue(SavedTrack),
    SaveTrack(SavedTrack),
    PlaylistPicker(u64, playlists::Msg),
    ClosePlaylistPicker,
    ShowSettings,
    Opacity(u8),
    Blur(bool),
    DiscordPresence(bool),
    #[cfg(windows)]
    Maximized(bool),
    Resize(Size),
    ToggleSidebar,
    ToggleQueue,
    ToggleVolume,
    CloseVolume,
    Artwork(artwork::Key, Result<artwork::Details, String>),
    Playlists(playlists::Msg),
    ShowPlayer,
    Library(library::Msg),
    Browse,
    Picked(Vec<PathBuf>),
    Select(usize),
    Test,
    Toggle,
    Stop,
    Tick,
    Frame(std::time::Instant),
    MotionPointer(motion::Control, motion::Pointer),
    Scrub(f32),
    Seek,
    Volume(u8),
    Device(OutputDevice),
}

impl App {
    fn tint(&self) -> Option<&background::Tint> {
        if self.queue.current().is_some() {
            return self.artwork.tint.as_ref();
        }
        if self.screen == Screen::Library
            && let Some(tint) = self.library.tint()
        {
            return Some(tint);
        }
        self.discover.tint()
    }

    fn backdrop(&self) -> Option<&iced::widget::image::Handle> {
        self.tint().map(|tint| &tint.canvas)
    }
    fn new(
        theme: Theme,
        player: Player,
        paths: impl Iterator<Item = PathBuf>,
        devices: Vec<OutputDevice>,
    ) -> Self {
        let preference = Preference::load();
        let equalizer = equalizer::Equalizer::load();
        player.set_equalizer(&equalizer.settings());
        let mut app = App {
            theme,
            motion: motion::Motion::default(),
            ambient: background::Transition::default(),
            player,
            search: Default::default(),
            youtube: Default::default(),
            library: library::Pane::default(),
            playlists: playlists::Pane::default(),
            lyrics: lyrics::Pane::default(),
            lyrics_playback: 0,
            playlist_picker: None,
            picker_revision: 0,
            screen: Screen::Discover,
            split_return: Screen::Player,
            queue: paths.map(Source::File).map(QueueItem::Direct).collect(),
            menu: None,
            request_end: 0,
            request_start: 0,
            skipped: Default::default(),
            artwork: Default::default(),
            mini: mini::Mini::load(),
            equalizer,
            appearance: material::Appearance::load(),
            appearance_error: None,
            presence: DiscordPresence::start(preference.enabled),
            presence_enabled: preference.enabled,
            presence_error: None,
            logo: iced::widget::image::Handle::from_bytes(
                include_bytes!("../assets/logo.png").as_slice(),
            ),
            shuffle_order: None,
            repeat: false,
            autoplay: autoplay::Autoplay::load(),
            discover: discover::Pane::load(),
            #[cfg(windows)]
            maximized: false,
            window_size: WINDOW_SIZE,
            sidebar_expanded: true,
            dock_popup: None,
            transport: Transport::Idle,
            info: None,
            device: OutputDevice::System,
            devices,
            volume: 65,
            mute_restore: 65,
            muted: false,
            scrub: None,
        };
        if app.queue.current().is_some() {
            app.start(Duration::ZERO, true);
        }
        app.publish_presence();
        app
    }
    fn load(&mut self, sources: impl IntoIterator<Item = QueueItem>) {
        self.autoplay.reset();
        self.shuffle_order = None;
        self.queue = sources.into_iter().collect();
        self.info = None;
        self.start(Duration::ZERO, true);
    }

    fn start(&mut self, offset: Duration, playing: bool) {
        self.lyrics_playback = self.lyrics_playback.wrapping_add(1);
        self.reopen(offset, playing);
    }

    fn reopen(&mut self, offset: Duration, playing: bool) {
        if self.queue.current().is_none() {
            return;
        }
        self.scrub = None;
        self.request_start = self.queue.index();
        self.request_end = self.queue.entries().len();
        self.skipped.clear();
        self.transport = match self.player.open_queue(
            self.queue.remaining().map(QueueItem::into_source),
            self.device.clone(),
            offset,
            playing,
            self.effective_volume(),
        ) {
            Ok(playback) => Transport::Opening { playback, playing },
            Err(e) => Transport::Failed(e.to_string()),
        };
    }

    fn effective_volume(&self) -> u8 {
        if self.muted { 0 } else { self.volume }
    }

    fn apply_volume(&self) {
        if let Some(playback) = self.active() {
            playback.set_volume(self.effective_volume());
        }
    }

    fn apply_equalizer(&self) {
        self.player.set_equalizer(&self.equalizer.settings());
    }

    fn active(&self) -> Option<&Playback> {
        match &self.transport {
            Transport::Playing(p)
            | Transport::Paused(p)
            | Transport::Opening { playback: p, .. } => Some(p),
            _ => None,
        }
    }

    fn position(&self) -> Duration {
        if let Transport::Ended(position) = self.transport {
            return position;
        }
        self.active().map_or(Duration::ZERO, Playback::position)
    }

    fn track_duration(&self, position: Duration) -> Option<Duration> {
        [
            self.info.and_then(|i| i.duration),
            self.artwork.details.as_ref().and_then(|d| d.duration),
        ]
        .into_iter()
        .flatten()
        .find(|d| !d.is_zero() && d.as_secs() >= position.as_secs())
    }

    fn select_available(&mut self, start: usize) {
        if let Some(index) =
            (start..self.queue.entries().len()).find(|i| !self.skipped.contains_key(i))
        {
            if self.queue.index() != index {
                self.lyrics_playback = self.lyrics_playback.wrapping_add(1);
            }
            self.queue.select(index);
        }
    }

    fn poll(&mut self) {
        while let Some(playback) = self.active() {
            match playback.poll() {
                Ok(Some(Event::Skipped { index, error })) => {
                    self.skipped
                        .insert(self.request_start + index, error.to_string());
                }
                Ok(Some(Event::Ready(info))) => {
                    self.select_available(self.request_start);
                    self.info = Some(info);
                    if let Transport::Opening { playback, playing } =
                        std::mem::replace(&mut self.transport, Transport::Idle)
                    {
                        self.transport = if playing {
                            Transport::Playing(playback)
                        } else {
                            Transport::Paused(playback)
                        };
                    }
                }
                Ok(Some(Event::Advanced { info, .. })) => {
                    self.select_available(self.queue.index() + 1);
                    self.info = Some(info);
                    self.scrub = None;
                }
                Ok(Some(Event::NextFailed(error))) => {
                    self.select_available(self.queue.index() + 1);
                    self.info = None;
                    self.fail(error);
                }
                Ok(Some(Event::Ended)) if self.queue.select(self.request_end) => {
                    self.info = None;
                    self.start(Duration::ZERO, true);
                }
                Ok(Some(Event::Ended)) => {
                    let completed = matches!(self.transport, Transport::Playing(_));
                    if matches!(self.transport, Transport::Opening { .. }) {
                        self.info = None;
                        let failed_online = self.skipped.keys().rev().copied().find(|&index| {
                            matches!(
                                self.queue.entries().get(index),
                                Some(QueueItem::Direct(Source::YouTube(_)))
                            )
                        });
                        if let Some(error) =
                            failed_online.and_then(|index| self.skipped.remove(&index))
                        {
                            self.autoplay.reset();
                            self.transport = Transport::Failed(error);
                            self.scrub = None;
                            continue;
                        }
                    }
                    let position = self.position();
                    if let Some(info) = &mut self.info {
                        info.duration = Some(position);
                    }
                    self.transport = Transport::Ended(position);
                    if self.repeat && self.info.is_some() && !position.is_zero() {
                        self.queue.select(0);
                        self.info = None;
                        self.start(Duration::ZERO, true);
                    } else {
                        self.autoplay.continuing = self.autoplay.enabled
                            && !self.repeat
                            && completed
                            && !position.is_zero();
                    }
                    self.scrub = None;
                }
                Ok(Some(Event::Failed(e))) | Err(e) => {
                    if matches!(self.transport, Transport::Opening { .. }) {
                        self.select_available(self.request_start);
                    }
                    self.fail(e);
                }
                Ok(None) => break,
            }
        }
    }

    fn fail(&mut self, error: AudioError) {
        self.autoplay.reset();
        self.transport = Transport::Failed(error.to_string());
        self.scrub = None;
    }

    fn track_menu(&mut self, track: SavedTrack, point: iced::Point) {
        self.menu = Some((
            point,
            vec![
                ("Add to queue", Message::Enqueue(track.clone())),
                ("Add to playlist", Message::SaveTrack(track)),
            ],
        ));
    }

    fn open_picker(&mut self, track: SavedTrack) -> Task<Message> {
        self.menu = None;
        self.picker_revision += 1;
        let revision = self.picker_revision;
        let mut picker = playlists::Pane::default();
        let task = picker.open(playlists::Mode::AddTrack(track));
        self.playlist_picker = Some(picker);
        task.map(move |msg| Message::PlaylistPicker(revision, msg))
    }

    fn open_playlists(&mut self, mode: playlists::Mode) -> Task<Message> {
        self.screen = Screen::Playlists;
        self.playlists.open(mode).map(Message::Playlists)
    }

    fn sync_art(&mut self) -> Task<Message> {
        self.artwork
            .sync(self.queue.current().map(|item| match item {
                QueueItem::Direct(Source::YouTube(track)) => artwork::Request::YouTube(track),
                QueueItem::Direct(Source::Imported(track)) => {
                    artwork::Request::Imported(&track.track)
                }
                _ => artwork::Request::File(item.path()),
            }))
    }

    fn shuffle(&mut self) {
        let len = self.queue.entries().len();
        if len < 2 {
            return;
        }
        let index = self.queue.index();
        let (order, current) = if let Some(original) = self.shuffle_order.take() {
            let mut order = vec![0; len];
            for (pos, &old) in original.iter().enumerate() {
                order[old] = pos;
            }
            (order, original[index])
        } else {
            let mut order: Vec<_> = (0..len).collect();
            fastrand::shuffle(&mut order[index + 1..]);
            self.shuffle_order = Some(order.clone());
            (order, index)
        };
        let offset = self.position();
        self.queue = order
            .iter()
            .map(|&i| self.queue.entries()[i].clone())
            .collect();
        self.queue.select(current);
        if self.active().is_some() {
            let playing = !matches!(
                self.transport,
                Transport::Paused(_) | Transport::Opening { playing: false, .. }
            );
            self.reopen(offset, playing);
        } else {
            self.skipped.clear();
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        if let Message::WindowMoved(id, position) = message {
            if self.mini.window == Some(id) {
                return self.mini.moved(position);
            }
            return Task::none();
        }
        if let Message::MiniPersist(revision) = message {
            self.mini.persist_if_current(revision);
            return Task::none();
        }
        if let Message::WindowClosed(id) = message {
            return self.window_closed(id);
        }
        if let Message::WindowCloseRequested(id) = message {
            return self.close_requested(id);
        }
        if let Message::WindowUnfocused(id) = message {
            if self.mini.window == Some(id) {
                self.mini.volume_open = false;
                return Task::none();
            }
            return self.update(Message::CloseMenu);
        }
        let message = match message {
            Message::WindowResized(id, size) if self.mini.window == Some(id) => {
                return self.mini.resized(size);
            }
            Message::WindowResized(_, size) => Message::Resize(size),
            other => other,
        };
        if let Message::MotionPointer(key, pointer) = message {
            self.motion.pointer(key, pointer, std::time::Instant::now());
            return Task::none();
        }
        if let Message::Frame(now) = message {
            let rail_was_moving = self.motion.rail.active();
            self.motion.step(now);
            self.mini.frame(now);
            if !self.screen.shows_lyrics()
                && !self.motion.views[Screen::Lyrics as usize].active()
                && !self.motion.views[Screen::SplitPlayer as usize].active()
            {
                self.lyrics.clear_departing();
            }
            let lyrics_reflow = if rail_was_moving && !self.motion.rail.active() {
                self.lyrics.remeasure();
                self.sync_lyrics()
            } else {
                Task::none()
            };
            self.ambient.step(now);
            self.update_accent();
            return Task::batch([
                lyrics_reflow,
                if self.lyrics.animating() {
                    self.lyrics.frame(now, self.position()).map(Message::Lyrics)
                } else {
                    Task::none()
                },
                if self.screen == Screen::Discover {
                    self.discover.frame(now)
                } else {
                    Task::none()
                },
            ]);
        }
        if matches!(message, Message::Resize(_)) {
            self.lyrics.remeasure();
        }
        let screen = self.screen;
        let action = self.handle(message);
        self.remember_played_track();
        let autoplay = self.sync_autoplay();
        let artwork = self.sync_art();
        let now = std::time::Instant::now();
        if screen != self.screen {
            if screen.shows_lyrics() && self.screen.shows_lyrics() {
                self.lyrics.remeasure();
            }
            for (index, spring) in self.motion.views.iter_mut().enumerate() {
                spring.retarget(
                    if index == self.screen as usize {
                        1.
                    } else {
                        0.
                    },
                    now,
                );
            }
        }
        self.motion
            .rail
            .retarget(if self.sidebar_expanded { 1. } else { 0. }, now);
        let navigation = self.navigation_index();
        if let Some(index) = navigation {
            self.motion.navigation.retarget(f32::from(index), now);
        }
        self.motion
            .navigation_opacity
            .retarget(if navigation.is_some() { 1. } else { 0. }, now);
        let accent = self
            .tint()
            .map_or(background::FALLBACK_ACCENT, |tint| tint.accent);
        if !self.artwork.loading() || self.artwork.tint.is_some() {
            self.motion.set_accent(accent, now);
            self.ambient.retarget(self.backdrop().cloned(), now);
        }
        let lyrics = self.sync_lyrics();
        self.publish_presence();
        Task::batch([action, autoplay, artwork, lyrics])
    }

    fn update_accent(&mut self) {
        let accent = self.motion.accent();
        let mut palette = self.theme.palette();
        if palette.primary != accent {
            palette.primary = accent;
            self.theme = Theme::custom(String::from("Capsule"), palette);
        }
    }

    fn navigation_index(&self) -> Option<u8> {
        if self.search.open {
            return Some(0);
        }
        match self.screen {
            Screen::Discover => Some(1),
            Screen::Library => Some(2),
            Screen::Playlists => Some(3),
            _ => None,
        }
    }

    fn publish_presence(&self) {
        if self.presence.active() {
            self.presence.publish(self.now_playing());
        }
    }

    fn now_playing(&self) -> Option<NowPlaying> {
        let item = self.queue.current()?;
        if !matches!(self.transport, Transport::Playing(_)) {
            return None;
        }
        let position = self.position();
        presence_snapshot(item, &self.artwork, position, self.track_duration(position))
    }

    fn set_appearance(&mut self, next: material::Appearance) -> Task<Message> {
        self.appearance = next;
        self.appearance_error = capsule::library::data_dir()
            .and_then(|dir| Ok(next.save(&dir)?))
            .err()
            .map(|e| format!("Could not save appearance: {e}"));
        #[cfg(windows)]
        if let Some(id) = self.mini.window {
            return Task::done(Message::MiniBackdrop(id, next.backdrop()));
        }
        Task::none()
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        self.poll();
        match message {
            Message::Frame(_) | Message::MotionPointer(_, _) => {}
            Message::WindowResized(_, _)
            | Message::WindowMoved(_, _)
            | Message::WindowClosed(_)
            | Message::WindowCloseRequested(_)
            | Message::WindowUnfocused(_)
            | Message::MiniPersist(_) => {}
            Message::OpenMiniPlayer => return self.open_mini(),
            #[cfg(windows)]
            Message::MiniOpened(id) => {
                if self.mini.window == Some(id) {
                    return mini_frame::apply(id, self.appearance.backdrop());
                }
            }
            #[cfg(windows)]
            Message::MiniBackdrop(id, backdrop) => {
                if self.mini.window == Some(id) {
                    return mini_frame::apply(id, backdrop);
                }
            }
            Message::CloseMiniPlayer => return self.close_mini(),
            Message::ShowMainWindow => return self.show_main(),
            Message::MiniDrag => return self.mini_drag(),
            Message::MiniResize(direction) => return self.mini_resize(direction),
            Message::ToggleMiniLyrics => return self.toggle_mini_lyrics(),
            Message::ToggleMiniVolume => return self.toggle_mini_volume(),
            Message::CloseMiniVolume => return self.close_mini_volume(),
            Message::ToggleMute => {
                if self.muted || self.volume == 0 {
                    self.muted = false;
                    if self.volume == 0 {
                        self.volume = self.mute_restore.max(1);
                    }
                } else {
                    self.muted = true;
                }
                self.apply_volume();
            }
            Message::Lyrics(msg) => return self.lyrics.update(msg).map(Message::Lyrics),
            Message::ShowLyrics => {
                self.screen = if self.screen == Screen::Lyrics {
                    Screen::Player
                } else {
                    self.dock_popup = None;
                    Screen::Lyrics
                }
            }
            Message::ToggleSplitPlayer => {
                self.dock_popup = None;
                if self.screen == Screen::SplitPlayer {
                    self.screen = self.split_return;
                } else {
                    self.split_return = self.screen;
                    self.screen = Screen::SplitPlayer;
                }
            }
            Message::Search(msg) => {
                self.dock_popup = None;
                return self.search_action(msg);
            }
            #[cfg(windows)]
            Message::Maximized(maximized) => self.maximized = maximized,
            Message::Resize(size) => {
                self.window_size = size;
                #[cfg(windows)]
                return iced::window::oldest()
                    .and_then(iced::window::is_maximized)
                    .map(Message::Maximized);
            }
            Message::ToggleSidebar => self.sidebar_expanded = !self.sidebar_expanded,
            Message::ToggleQueue => {
                self.dock_popup = (!self.queue_is_open()).then_some(DockPopup::Queue);
                self.menu = None;
            }
            Message::ToggleVolume => {
                self.dock_popup = (!self.volume_is_open()).then_some(DockPopup::Volume);
                self.menu = None;
            }
            Message::CloseVolume => {
                if self.volume_is_open() {
                    self.dock_popup = None;
                }
            }
            Message::CloseMenu => {
                if self.playlist_picker.is_some() {
                    return self.update(Message::ClosePlaylistPicker);
                }
                self.dock_popup = None;
                self.menu = None;
                if self.search.open {
                    return iced::widget::operation::focus(search::INPUT);
                }
            }
            Message::QueueMenu(i, point) => {
                if let Some(item) = self.queue.entries().get(i) {
                    self.menu = Some((
                        point,
                        vec![("Add to playlist", Message::SaveTrack(item.saved()))],
                    ));
                }
            }
            Message::TrackMenu(track, point) => self.track_menu(track, point),
            Message::Library(library::Msg::TrackMenu(i, point)) => {
                if let Some(track) = self.library.tracks().and_then(|tracks| tracks.get(i)) {
                    self.track_menu(SavedTrack::File(track.clone()), point);
                }
            }
            Message::Library(library::Msg::SaveTrack(i)) => {
                if let Some(track) = self.library.tracks().and_then(|tracks| tracks.get(i)) {
                    return self.open_picker(SavedTrack::File(track.clone()));
                }
            }
            Message::Playlists(playlists::Msg::TrackMenu(i, point)) => {
                if !self.playlists.busy()
                    && let Some(list) = self.playlists.contents()
                    && let Some(entry) = list.entries.get(i)
                {
                    use capsule::library::playlists::Edit;
                    let edit = |action| Message::Playlists(playlists::Msg::Edit(action));
                    let mut actions = vec![
                        ("Add to queue", Message::Enqueue(entry.track.clone())),
                        ("Add to playlist", Message::SaveTrack(entry.track.clone())),
                    ];
                    if i > 0 {
                        actions.push(("Move up", edit(Edit::Earlier(entry.id))));
                    }
                    if i + 1 < list.entries.len() {
                        actions.push(("Move down", edit(Edit::Later(entry.id))));
                    }
                    actions.push(("Remove from playlist", edit(Edit::Remove(entry.id))));
                    self.menu = Some((point, actions));
                }
            }
            Message::Playlists(playlists::Msg::SaveTrack(i)) => {
                if !self.playlists.busy()
                    && let Some(track) = self
                        .playlists
                        .contents()
                        .and_then(|list| list.entries.get(i))
                {
                    return self.open_picker(track.track.clone());
                }
            }
            Message::Enqueue(track) => {
                self.autoplay.reset();
                self.menu = None;
                let index = self.queue.entries().len();
                if let Some(order) = &mut self.shuffle_order {
                    order.push(index);
                }
                self.queue.push_back(QueueItem::from_saved(&track));
                if matches!(self.transport, Transport::Ended(_)) {
                    self.queue.select(index);
                    self.info = None;
                    self.transport = Transport::Idle;
                }
            }
            Message::SaveTrack(track) => return self.open_picker(track),
            Message::PlaylistPicker(revision, msg) => {
                if revision == self.picker_revision
                    && let Some(picker) = &mut self.playlist_picker
                {
                    let focus = if matches!(msg, playlists::Msg::Listed(Ok(_))) {
                        iced::widget::operation::focus("playlist-picker-filter")
                    } else {
                        Task::none()
                    };
                    let refresh = if let playlists::Msg::Loaded(Ok(contents)) = &msg
                        && self
                            .playlists
                            .contents()
                            .is_some_and(|list| list.playlist.id == contents.playlist.id)
                    {
                        self.playlists
                            .update(playlists::Msg::Loaded(Ok(contents.clone())))
                            .map(Message::Playlists)
                    } else {
                        Task::none()
                    };
                    return Task::batch([
                        refresh,
                        focus,
                        picker
                            .update(msg)
                            .map(move |msg| Message::PlaylistPicker(revision, msg)),
                    ]);
                }
            }
            Message::ClosePlaylistPicker => {
                if self
                    .playlist_picker
                    .as_ref()
                    .is_some_and(playlists::Pane::saving)
                {
                    return Task::none();
                }
                self.playlist_picker = None;
                if self.search.open {
                    return iced::widget::operation::focus(search::INPUT);
                }
            }
            Message::ShowSettings => self.screen = Screen::Settings,
            Message::Opacity(value) => {
                let mut next = material::Appearance::new(value);
                next.blur = self.appearance.blur;
                return self.set_appearance(next);
            }
            Message::DiscordPresence(enabled) => {
                self.presence_enabled = enabled;
                self.presence.set_enabled(enabled);
                self.presence_error = capsule::library::data_dir()
                    .and_then(|dir| Ok(Preference { enabled }.save(&dir)?))
                    .err()
                    .map(|error| format!("Could not save Discord presence: {error}"));
                if enabled {
                    self.publish_presence();
                }
            }
            Message::Blur(blur) => {
                let mut next = self.appearance;
                next.blur = blur;
                return self.set_appearance(next);
            }
            #[cfg(windows)]
            Message::FrameUnavailable => {
                self.appearance_error = Some("Could not configure window controls.".into());
            }
            Message::AudioSettings => self.screen = Screen::Audio,
            Message::EqualizerEnabled(enabled) => {
                if self.equalizer.set_enabled(enabled) {
                    self.apply_equalizer();
                    self.equalizer.persist();
                }
            }
            Message::EqualizerPreventClipping(prevent) => {
                if self.equalizer.set_prevent_clipping(prevent) {
                    self.apply_equalizer();
                    self.equalizer.persist();
                }
            }
            Message::EqualizerPreset(preset) => {
                if self.equalizer.select_preset(preset) {
                    self.apply_equalizer();
                    self.equalizer.persist();
                }
            }
            Message::EqualizerBand(index, gain) => {
                if self.equalizer.set_band(index, gain) {
                    self.apply_equalizer();
                }
            }
            Message::EqualizerBandReset(index) => {
                if self.equalizer.reset_band(index) {
                    self.apply_equalizer();
                    self.equalizer.persist();
                }
            }
            Message::EqualizerResetAll => {
                if self.equalizer.reset_all() {
                    self.apply_equalizer();
                    self.equalizer.persist();
                }
            }
            Message::EqualizerCommit => self.equalizer.persist(),
            #[cfg(windows)]
            Message::Window(action) => {
                return match action {
                    frame::Action::Close => self.request_main_close(),
                    action => frame::perform(action),
                };
            }
            Message::ShowDiscover => self.screen = Screen::Discover,
            Message::Discover(msg) => return self.discover.update(msg),
            Message::RefreshDiscover => return self.discover.refresh(self.youtube.clone()),
            Message::DiscoverLoaded(id, result) => return self.discover.loaded(id, result),
            Message::DiscoverCover(revision, id, cover) => {
                self.discover.cover(revision, &id, cover)
            }
            Message::DiscoverPlay { revision, index } => {
                if let Some(track) = self.discover.track(revision, index) {
                    self.load([QueueItem::Direct(Source::YouTube(track.clone().into()))]);
                }
            }
            Message::Repeat => {
                self.autoplay.reset();
                self.repeat = !self.repeat;
            }
            Message::Shuffle => {
                self.autoplay.reset();
                self.shuffle();
            }
            Message::Autoplay(enabled) => self.autoplay.set_enabled(enabled),
            Message::AutoplayNext => {
                let playing = !matches!(
                    self.transport,
                    Transport::Paused(_) | Transport::Opening { playing: false, .. }
                );
                self.play_autoplay_next(playing);
            }
            Message::AutoplayLoaded(revision, page) => self.autoplay.receive(revision, page),
            Message::Artwork(path, details) => {
                self.artwork.received(&path, details);
                self.publish_presence();
            }
            Message::ShowPlaylists => return self.open_playlists(playlists::Mode::Browse),
            Message::SaveQueue => {
                if !self.queue.entries().is_empty() {
                    let tracks = self.queue.entries().iter().map(QueueItem::saved).collect();
                    return self.open_playlists(playlists::Mode::SaveQueue(tracks));
                }
            }
            Message::Playlists(playlists::Msg::Play(index)) => {
                if !self.playlists.busy()
                    && let Some(list) = self.playlists.contents()
                    && index < list.entries.len()
                {
                    self.autoplay.reset();
                    self.shuffle_order = None;
                    self.queue = list
                        .entries
                        .iter()
                        .map(|entry| QueueItem::from_saved(&entry.track))
                        .collect();
                    self.queue.select(index);
                    self.info = None;
                    self.start(Duration::ZERO, true);
                    self.screen = Screen::Player;
                }
            }
            Message::Playlists(msg @ playlists::Msg::Cover(..)) => {
                return self.playlists.update(msg).map(Message::Playlists);
            }
            Message::Playlists(msg) => {
                self.menu = None;
                return self.playlists.update(msg).map(Message::Playlists);
            }
            Message::ShowLibrary => {
                self.screen = Screen::Library;
                return self
                    .library
                    .update(library::Msg::Open)
                    .map(Message::Library);
            }
            Message::ShowPlayer => self.screen = Screen::Player,
            Message::Library(library::Msg::Play) => {
                if let Some(tracks) = self.library.tracks()
                    && !tracks.is_empty()
                {
                    self.autoplay.reset();
                    self.shuffle_order = None;
                    self.queue = tracks.iter().cloned().map(QueueItem::Indexed).collect();
                    self.info = None;
                    self.start(Duration::ZERO, true);
                    self.screen = Screen::Player;
                }
            }
            Message::Library(msg) => {
                return self.library.update(msg).map(Message::Library);
            }
            Message::Browse => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .add_filter(
                                "Audio",
                                &["mp3", "flac", "m4a", "mp4", "wav", "ogg", "oga", "aac"],
                            )
                            .pick_files()
                            .await
                            .unwrap_or_default()
                            .into_iter()
                            .map(|file| file.path().to_owned())
                            .collect()
                    },
                    Message::Picked,
                );
            }
            Message::Picked(paths) if !paths.is_empty() => {
                self.load(paths.into_iter().map(Source::File).map(QueueItem::Direct))
            }
            Message::Picked(_) | Message::Tick => {}
            Message::Test => self.load([QueueItem::Direct(Source::StereoCheck)]),
            Message::Select(index) => {
                if self.queue.select(index) {
                    self.autoplay.reset();
                    let playing = !matches!(
                        self.transport,
                        Transport::Paused(_) | Transport::Opening { playing: false, .. }
                    );
                    self.info = None;
                    self.start(Duration::ZERO, playing);
                }
            }
            Message::Toggle => {
                let state = std::mem::replace(&mut self.transport, Transport::Idle);
                let playing = matches!(state, Transport::Paused(_));
                match state {
                    Transport::Playing(p) | Transport::Paused(p) => {
                        match self.player.set_playing(playing) {
                            Ok(()) => {
                                self.transport = if playing {
                                    Transport::Playing(p)
                                } else {
                                    Transport::Paused(p)
                                }
                            }
                            Err(e) => self.fail(e),
                        }
                    }
                    Transport::Opening { playback, playing } => {
                        if let Err(error) = self.player.set_playing(!playing) {
                            self.fail(error);
                        } else {
                            self.transport = Transport::Opening {
                                playback,
                                playing: !playing,
                            };
                        }
                    }
                    Transport::Ended(_) => {
                        self.autoplay.reset();
                        self.queue.select(0);
                        self.info = None;
                        self.start(Duration::ZERO, true);
                    }
                    _ => self.start(Duration::ZERO, true),
                }
            }
            Message::Stop => {
                self.autoplay.reset();
                self.transport = Transport::Idle;
                self.scrub = None;
                if let Err(e) = self.player.stop() {
                    self.fail(e);
                }
            }
            Message::Volume(volume) => {
                self.volume = volume;
                self.muted = false;
                if volume > 0 {
                    self.mute_restore = volume;
                }
                self.apply_volume();
            }
            Message::Scrub(value) => self.scrub = Some(value),
            Message::Seek => {
                if let Some(secs) = self.scrub.take() {
                    let playing =
                        matches!(self.transport, Transport::Playing(_) | Transport::Ended(_));
                    let end = self
                        .track_duration(self.position())
                        .unwrap_or(Duration::MAX);
                    if Duration::from_secs_f32(secs) >= end {
                        self.autoplay.reset();
                        if self.queue.select(self.queue.index() + 1) {
                            self.info = None;
                            self.start(Duration::ZERO, playing);
                        } else if let Err(e) = self.player.stop() {
                            self.fail(e);
                        } else {
                            self.transport = Transport::Ended(end);
                        }
                    } else {
                        self.reopen(Duration::from_secs_f32(secs), playing);
                    }
                }
            }
            Message::DevicesLoaded(devices) => self.devices = devices,
            Message::Device(device) => {
                self.device = device;
                if self.active().is_some() {
                    let playing = matches!(
                        self.transport,
                        Transport::Playing(_) | Transport::Opening { playing: true, .. }
                    );
                    self.reopen(self.position(), playing);
                }
            }
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        let playback = if self.search.open || self.playlist_picker.is_some() {
            Subscription::none()
        } else {
            playback_keys()
        };
        let dismiss =
            if self.menu.is_some() || self.dock_popup.is_some() || self.playlist_picker.is_some() {
                iced::event::listen_with(|event, _, id| match event {
                    iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                        key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                        ..
                    }) => Some(Message::CloseMenu),
                    iced::Event::Window(iced::window::Event::Unfocused) => {
                        Some(Message::WindowUnfocused(id))
                    }
                    _ => None,
                })
            } else {
                Subscription::none()
            };
        let resize = iced::event::listen_with(|event, _, id| match event {
            iced::Event::Window(iced::window::Event::Resized(size)) => {
                Some(Message::WindowResized(id, size))
            }
            iced::Event::Window(iced::window::Event::Moved(position)) => {
                Some(Message::WindowMoved(id, position))
            }
            iced::Event::Window(iced::window::Event::Closed) => Some(Message::WindowClosed(id)),
            iced::Event::Window(iced::window::Event::CloseRequested) => {
                Some(Message::WindowCloseRequested(id))
            }
            _ => None,
        });
        let resize = Subscription::batch([
            resize,
            dismiss,
            playback,
            if self.playlist_picker.is_none() {
                search::keys(self.search.open && self.menu.is_none())
            } else {
                Subscription::none()
            },
        ]);
        let frames = if self.motion.active()
            || self.ambient.active()
            || self.lyrics.animating()
            || self.mini.animating()
            || (self.screen == Screen::Discover && self.discover.animating())
        {
            iced::window::frames().map(Message::Frame)
        } else {
            Subscription::none()
        };
        let resize = Subscription::batch([resize, frames]);
        let period = match self.transport {
            Transport::Opening { .. } | Transport::Playing(_) => 100,
            Transport::Paused(_) => 500,
            _ if self.lyrics.visible() => 250,
            _ => return resize,
        };
        Subscription::batch([
            resize,
            iced::time::every(Duration::from_millis(period)).map(|_| Message::Tick),
        ])
    }

    pub(super) fn daemon_view(&self, window: window::Id) -> Element<'_, Message> {
        if self.mini.window == Some(window) {
            self.mini_view()
        } else {
            self.view()
        }
    }

    fn view(&self) -> Element<'_, Message> {
        use iced::widget::{Space, column, container, mouse_area, opaque, pin, stack, text};
        let mut layers = stack![self.shell()];
        if self.volume_is_open() {
            layers = layers
                .push(
                    container(opaque(
                        mouse_area(Space::new().width(iced::Fill).height(iced::Fill))
                            .on_press(Message::CloseVolume),
                    ))
                    .width(iced::Fill)
                    .height(iced::Fill)
                    .padding(iced::Padding::default().bottom(dock::DOCK_INSET)),
                )
                .push(self.volume_popup());
        }
        if self.search.open {
            layers = layers.push(Element::new(context::PaletteBackdrop)).push(
                container(opaque(
                    self.search.view(self.window_size.height, self.appearance),
                ))
                .center_x(iced::Fill)
                .padding(iced::Padding::new(12.).top((self.window_size.height * 0.16).min(110.))),
            );
        }
        if let Some(picker) = &self.playlist_picker {
            return layers
                .push(opaque(
                    mouse_area(
                        container(Space::new().width(iced::Fill).height(iced::Fill)).style(|_| {
                            iced::widget::container::Style {
                                background: Some(Color::from_rgba(0., 0., 0., 0.42).into()),
                                ..Default::default()
                            }
                        }),
                    )
                    .on_press(Message::ClosePlaylistPicker),
                ))
                .push(
                    container(opaque(picker.picker_view(
                        self.picker_revision,
                        self.appearance,
                        self.window_size,
                    )))
                    .center_x(iced::Fill)
                    .center_y(iced::Fill),
                )
                .into();
        }
        let Some((point, actions)) = &self.menu else {
            return layers.into();
        };
        let width = 184.;
        let height = actions.len() as f32 * 32. + 8.;
        let x = point.x.min(self.window_size.width - width).max(0.);
        let y = point.y.min(self.window_size.height - height).max(0.);
        let mut items = column![];
        for (label, action) in actions {
            items = items.push(
                material::button(container(text(*label).size(13)).center_y(iced::Fill))
                    .width(iced::Fill)
                    .height(32)
                    .padding([0, 10])
                    .style(material::menu_item)
                    .on_press(action.clone()),
            );
        }
        let menu = material::floating(self.appearance, items, 4, width, iced::Shrink);
        layers
            .push(opaque(
                mouse_area(Space::new().width(iced::Fill).height(iced::Fill))
                    .on_press(Message::CloseMenu)
                    .on_right_press(Message::CloseMenu),
            ))
            .push(pin(opaque(menu)).x(x).y(y))
            .into()
    }
}

fn clock(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn presence_snapshot(
    item: &QueueItem,
    artwork: &artwork::Artwork,
    position: Duration,
    duration: Option<Duration>,
) -> Option<NowPlaying> {
    let QueueItem::Direct(Source::YouTube(track)) = item else {
        return None;
    };
    Some(NowPlaying {
        track: TrackPresence {
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: None,
            artwork: artwork.youtube_cover_url(&track.id).map(str::to_owned),
        },
        state: PlaybackState::Playing { position },
        duration,
    })
}

fn source_name(source: &Source) -> &str {
    match source {
        Source::File(path) => path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Local audio"),
        Source::StereoCheck => "Stereo check",
        Source::YouTube(t) => &t.title,
        Source::Imported(t) => &t.track.metadata.title,
    }
}

#[cfg(test)]
mod tests;

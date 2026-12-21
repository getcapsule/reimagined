use super::{App, Message, QueueItem, Transport, clock, material};
use crate::player_ui::motion::{Spring, visual};
use capsule::audio::Source;
use iced::{
    Alignment, Border, Color, Element, Font, Length, Pixels, Point, Rectangle, Renderer, Shadow,
    Size, Task, Theme, Vector,
    advanced::{
        Layout, Renderer as _, Widget, layout, renderer,
        text::{
            self as advanced_text, LineHeight, Paragraph, Renderer as TextRenderer, Text, Wrapping,
        },
        widget::{Tree, tree},
    },
    mouse,
    widget::{
        Space, column, container, mouse_area, opaque, pin, row, slider, stack, svg, text, tooltip,
    },
    window,
};
use std::{
    borrow::Cow,
    cell::RefCell,
    io,
    path::Path,
    time::{Duration, Instant},
};

const STATE_FILE: &str = "mini-player-state";
const LEGACY_POSITION_FILE: &str = "mini-player-position";
const CARD_RADIUS: f32 = material::RADIUS;
const BOTTOM_BAR_HEIGHT: f32 = 48.;
const CONTROLS_HEIGHT: f32 = 38.;
const PROGRESS_HEIGHT: f32 = 10.;
const ACTION_SIZE: f32 = 24.;
const VOLUME_POPOVER_WIDTH: f32 = 204.;
const VOLUME_POPOVER_HEIGHT: f32 = 46.;
const RESIZE_EDGE: f32 = 5.;
const RESIZE_CORNER: f32 = 12.;
const PERSIST_DELAY: Duration = Duration::from_millis(350);

pub(super) const WINDOW_SIZE: Size = Size::new(512., 184.);
pub(super) const MIN_WINDOW_SIZE: Size = Size::new(400., 160.);
pub(super) const MAX_WINDOW_SIZE: Size = Size::new(960., 640.);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum MiniMode {
    #[default]
    NowPlaying,
    Lyrics,
}

impl MiniMode {
    fn toggled(self) -> Self {
        match self {
            Self::NowPlaying => Self::Lyrics,
            Self::Lyrics => Self::NowPlaying,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::NowPlaying => "now-playing",
            Self::Lyrics => "lyrics",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "now-playing" => Some(Self::NowPlaying),
            "lyrics" => Some(Self::Lyrics),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct MiniPlacement {
    position: Option<Point>,
    size: Size,
    mode: MiniMode,
}

impl Default for MiniPlacement {
    fn default() -> Self {
        Self {
            position: None,
            size: WINDOW_SIZE,
            mode: MiniMode::NowPlaying,
        }
    }
}

#[derive(Debug)]
pub(super) struct Mini {
    pub(super) window: Option<window::Id>,
    placement: MiniPlacement,
    saved: MiniPlacement,
    pub(super) volume_open: bool,
    revision: u64,
    transition: Spring,
}

impl Default for Mini {
    fn default() -> Self {
        Self {
            window: None,
            placement: MiniPlacement::default(),
            saved: MiniPlacement::default(),
            volume_open: false,
            revision: 0,
            transition: Spring::new(1., 32., 0.01),
        }
    }
}

impl Mini {
    pub(super) fn load() -> Self {
        let placement = capsule::library::data_dir()
            .ok()
            .map_or_else(MiniPlacement::default, |dir| Self::read_state(&dir));
        Self {
            window: None,
            placement,
            saved: placement,
            volume_open: false,
            revision: 0,
            transition: Spring::new(1., 32., 0.01),
        }
    }

    pub(super) fn animating(&self) -> bool {
        self.transition.active()
    }

    pub(super) fn frame(&mut self, now: Instant) {
        self.transition.step(now);
    }

    fn start_transition(&mut self, now: Instant) {
        self.transition.jump(0.);
        self.transition.retarget(1., now);
    }

    fn transition_value(&self) -> f32 {
        if self.transition.active() {
            self.transition.value().clamp(0., 1.)
        } else {
            1.
        }
    }

    pub(super) fn size(&self) -> Size {
        self.placement.size
    }

    pub(super) fn mode(&self) -> MiniMode {
        self.placement.mode
    }

    pub(super) fn lyrics_active(&self) -> bool {
        self.window.is_some() && self.placement.mode == MiniMode::Lyrics
    }

    fn read_state(dir: &Path) -> MiniPlacement {
        let mut placement = MiniPlacement::default();
        let contents = std::fs::read_to_string(dir.join(STATE_FILE))
            .or_else(|_| {
                std::fs::read_to_string(dir.join(LEGACY_POSITION_FILE))
                    .map(|position| format!("position {position}"))
            })
            .unwrap_or_default();
        for line in contents.lines() {
            let mut parts = line.split_whitespace();
            match parts.next() {
                Some("position") => {
                    if let (Some(x), Some(y), None) = (
                        parts.next().and_then(|v| v.parse::<f32>().ok()),
                        parts.next().and_then(|v| v.parse::<f32>().ok()),
                        parts.next(),
                    ) && x.is_finite()
                        && y.is_finite()
                    {
                        placement.position = Some(Point::new(x, y));
                    }
                }
                Some("size") => {
                    if let (Some(width), Some(height), None) = (
                        parts.next().and_then(|v| v.parse::<f32>().ok()),
                        parts.next().and_then(|v| v.parse::<f32>().ok()),
                        parts.next(),
                    ) && width.is_finite()
                        && height.is_finite()
                    {
                        placement.size = clamp_size(Size::new(width, height));
                    }
                }
                Some("mode") => {
                    if let Some(mode) = parts.next().and_then(MiniMode::parse)
                        && parts.next().is_none()
                    {
                        placement.mode = mode;
                    }
                }
                _ => {}
            }
        }
        placement
    }

    fn write_state(dir: &Path, placement: MiniPlacement) -> io::Result<()> {
        use std::io::Write;
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        if let Some(position) = placement.position {
            writeln!(file, "position {} {}", position.x, position.y)?;
        }
        writeln!(
            file,
            "size {} {}",
            placement.size.width, placement.size.height
        )?;
        writeln!(file, "mode {}", placement.mode.as_str())?;
        file.persist(dir.join(STATE_FILE))?;
        Ok(())
    }

    fn persist(&mut self) {
        if self.placement == self.saved {
            return;
        }
        if cfg!(test) {
            self.saved = self.placement;
            return;
        }
        if let Ok(dir) = capsule::library::data_dir()
            && Self::write_state(&dir, self.placement).is_ok()
        {
            self.saved = self.placement;
        }
    }

    fn schedule_persist(&mut self) -> Task<Message> {
        self.revision = self.revision.wrapping_add(1);
        let revision = self.revision;
        Task::perform(
            async move {
                tokio::time::sleep(PERSIST_DELAY).await;
            },
            move |()| Message::MiniPersist(revision),
        )
    }

    pub(super) fn persist_if_current(&mut self, revision: u64) {
        if self.revision == revision {
            self.persist();
        }
    }

    pub(super) fn moved(&mut self, position: Point) -> Task<Message> {
        if self.placement.position == Some(position) {
            return Task::none();
        }
        self.placement.position = Some(position);
        self.schedule_persist()
    }

    pub(super) fn resized(&mut self, size: Size) -> Task<Message> {
        if !size.width.is_finite()
            || !size.height.is_finite()
            || size.width <= 0.
            || size.height <= 0.
            || size.width > MAX_WINDOW_SIZE.width + 0.5
            || size.height > MAX_WINDOW_SIZE.height + 0.5
        {
            return Task::none();
        }
        let size = clamp_size(size);
        if self.placement.size == size {
            return Task::none();
        }
        self.placement.size = size;
        self.schedule_persist()
    }

    fn window_settings(placement: MiniPlacement, backdrop: bool) -> window::Settings {
        let settings = window::Settings {
            size: placement.size,
            position: placement
                .position
                .map_or(window::Position::Centered, window::Position::Specific),
            min_size: Some(MIN_WINDOW_SIZE),
            max_size: Some(MAX_WINDOW_SIZE),
            resizable: true,
            decorations: false,
            transparent: true,
            blur: !cfg!(windows) && backdrop,
            level: window::Level::AlwaysOnTop,
            exit_on_close_request: true,
            ..Default::default()
        };
        #[cfg(windows)]
        let settings = {
            let mut settings = settings;
            settings.platform_specific.skip_taskbar = true;
            settings.platform_specific.corner_preference =
                window::settings::platform::CornerPreference::Round;
            settings
        };
        settings
    }
}

fn clamp_size(size: Size) -> Size {
    Size::new(
        size.width
            .clamp(MIN_WINDOW_SIZE.width, MAX_WINDOW_SIZE.width),
        size.height
            .clamp(MIN_WINDOW_SIZE.height, MAX_WINDOW_SIZE.height),
    )
}

fn horizontal_padding(width: f32) -> f32 {
    if width < 450. { 14. } else { 18. }
}

fn top_padding(height: f32) -> f32 {
    if height < 150. { 10. } else { 12. }
}

fn volume_popover_origin(window: Size, padding: f32) -> Point {
    let x = (window.width - padding - VOLUME_POPOVER_WIDTH)
        .max(padding.min((window.width - VOLUME_POPOVER_WIDTH).max(0.)));
    let y = (window.height - BOTTOM_BAR_HEIGHT - VOLUME_POPOVER_HEIGHT - 4.)
        .max(8_f32.min((window.height - VOLUME_POPOVER_HEIGHT).max(0.)));
    Point::new(x, y)
}

macro_rules! icon {
    ($name:literal, $size:expr) => {
        iced::widget::svg(iced::widget::svg::Handle::from_memory(
            include_bytes!(concat!("../../assets/icons/", $name, ".svg")).as_slice(),
        ))
        .width($size)
        .height($size)
    };
}

fn clean_text(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn strip_topic(artist: &str) -> &str {
    let artist = artist.trim();
    artist.strip_suffix(" - Topic").unwrap_or(artist).trim()
}

fn dedup_artists<'a>(artists: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut names: Vec<&str> = Vec::new();
    for artist in artists {
        for part in artist.split(" & ") {
            let artist = strip_topic(part);
            if artist.is_empty()
                || names
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(artist))
            {
                continue;
            }
            names.push(artist);
        }
    }
    (!names.is_empty()).then(|| names.join(" & "))
}

fn local_title(path: &Path) -> String {
    path.file_stem()
        .and_then(|name| name.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or_else(|| path.file_name().and_then(|name| name.to_str()))
        .map(str::to_owned)
        .unwrap_or_else(|| "Untitled".to_owned())
}

fn strip_repeated_artist(title: String, artist: Option<&str>) -> String {
    let Some(artist) = artist else {
        return title;
    };
    if let Some((prefix, rest)) = title.split_once(" - ")
        && prefix.trim().eq_ignore_ascii_case(artist)
        && !rest.trim().is_empty()
    {
        return rest.trim().to_owned();
    }
    title
}

struct TrackDisplay {
    title: String,
    artist: Option<String>,
    explicit: bool,
}

impl App {
    pub(super) fn open_mini(&mut self) -> iced::Task<Message> {
        if let Some(id) = self.mini.window {
            return window::gain_focus(id);
        }
        let (id, open) = window::open(Mini::window_settings(
            self.mini.placement,
            self.appearance.backdrop(),
        ));
        self.mini.window = Some(id);
        self.mini.volume_open = false;
        #[cfg(windows)]
        {
            open.map(Message::MiniOpened)
        }
        #[cfg(not(windows))]
        {
            open.discard()
        }
    }

    pub(super) fn close_mini(&mut self) -> iced::Task<Message> {
        let Some(id) = self.mini.window else {
            return iced::Task::none();
        };
        self.mini.persist();
        window::close(id)
    }

    pub(super) fn mini_drag(&self) -> iced::Task<Message> {
        let Some(id) = self.mini.window else {
            return iced::Task::none();
        };
        window::drag(id)
    }

    pub(super) fn mini_resize(&self, direction: window::Direction) -> iced::Task<Message> {
        let Some(id) = self.mini.window else {
            return iced::Task::none();
        };
        window::drag_resize(id, direction)
    }

    pub(super) fn toggle_mini_lyrics(&mut self) -> iced::Task<Message> {
        if self.mini.window.is_some() {
            self.mini.placement.mode = self.mini.placement.mode.toggled();
            self.mini.volume_open = false;
            self.mini.start_transition(Instant::now());
            self.mini.persist();
        }
        iced::Task::none()
    }

    pub(super) fn toggle_mini_volume(&mut self) -> iced::Task<Message> {
        if self.mini.window.is_some() {
            self.mini.volume_open = !self.mini.volume_open;
        }
        iced::Task::none()
    }

    pub(super) fn close_mini_volume(&mut self) -> iced::Task<Message> {
        self.mini.volume_open = false;
        iced::Task::none()
    }

    #[cfg(windows)]
    pub(super) fn request_main_close(&mut self) -> iced::Task<Message> {
        self.mini.persist();
        let close_mini = self
            .mini
            .window
            .map_or_else(iced::Task::none, window::close);
        let close_main = window::oldest()
            .and_then(|id| window::set_mode(id, window::Mode::Hidden).chain(iced::exit()));
        close_mini.chain(close_main)
    }

    pub(super) fn close_requested(&mut self, id: window::Id) -> iced::Task<Message> {
        if self.mini.window == Some(id) {
            return iced::Task::none();
        }
        self.mini.persist();
        let close_mini = self
            .mini
            .window
            .map_or_else(iced::Task::none, window::close);
        close_mini.chain(iced::exit())
    }

    pub(super) fn show_main(&mut self) -> iced::Task<Message> {
        window::oldest().and_then(|id| {
            window::minimize::<Message>(id, false)
                .chain(window::set_mode::<Message>(id, window::Mode::Windowed))
                .chain(window::gain_focus(id))
        })
    }

    pub(super) fn window_closed(&mut self, id: window::Id) -> iced::Task<Message> {
        if self.mini.window == Some(id) {
            self.mini.window = None;
            self.mini.volume_open = false;
            self.mini.persist();
            self.scrub = None;
            iced::Task::none()
        } else {
            self.mini.persist();
            let close_mini = self
                .mini
                .window
                .map_or_else(iced::Task::none, window::close);
            close_mini.chain(iced::exit())
        }
    }

    fn mini_track(&self) -> Option<TrackDisplay> {
        let item = self.queue.current()?;
        let (title, artist, explicit) = match item {
            QueueItem::Direct(Source::StereoCheck) => ("Stereo check".to_owned(), None, false),
            QueueItem::Direct(Source::YouTube(track)) => {
                let title = clean_text(Some(track.title.as_str())).unwrap_or("Untitled");
                let artist = clean_text(Some(track.artist.as_str()))
                    .and_then(|artist| dedup_artists(std::iter::once(artist)));
                (title.to_owned(), artist, false)
            }
            QueueItem::Direct(Source::Imported(source)) => {
                let metadata = &source.track.metadata;
                let title = clean_text(Some(metadata.title.as_str())).unwrap_or("Untitled");
                let artist = dedup_artists(metadata.artists.iter().map(String::as_str));
                (title.to_owned(), artist, metadata.explicit == Some(true))
            }
            QueueItem::Direct(Source::File(path)) => {
                let details = self.artwork.file_details(path);
                let title = clean_text(details.and_then(|d| d.title.as_deref()))
                    .map(str::to_owned)
                    .unwrap_or_else(|| local_title(path));
                let artist = clean_text(details.and_then(|d| d.artist.as_deref()))
                    .map(strip_topic)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned);
                (title, artist, false)
            }
            QueueItem::Indexed(track) => {
                let details = self.artwork.file_details(&track.path);
                let title = clean_text(details.and_then(|d| d.title.as_deref()))
                    .or_else(|| clean_text(Some(track.title.as_str())))
                    .map(str::to_owned)
                    .unwrap_or_else(|| local_title(&track.path));
                let artist = clean_text(details.and_then(|d| d.artist.as_deref()))
                    .or_else(|| clean_text(Some(track.artist.as_str())))
                    .map(strip_topic)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned);
                (title, artist, false)
            }
        };
        let title = strip_repeated_artist(title, artist.as_deref());
        Some(TrackDisplay {
            title: if title.is_empty() {
                "Untitled".to_owned()
            } else {
                title
            },
            artist,
            explicit,
        })
    }

    pub(super) fn mini_view(&self) -> Element<'_, Message> {
        let window_size = self.mini.size();
        let padding = horizontal_padding(window_size.width);
        let top_pad = top_padding(window_size.height);
        let compact = window_size.width < 450.;
        let main_height = (window_size.height - BOTTOM_BAR_HEIGHT).max(1.);
        let main: Element<'_, Message> = match self.mini.mode() {
            MiniMode::NowPlaying => {
                self.mini_now_playing(window_size, main_height, padding, top_pad)
            }
            MiniMode::Lyrics => self.mini_lyrics(window_size, main_height, padding, top_pad),
        };
        let main_area = stack![container(main).width(Length::Fill).height(Length::Fill)];
        let transition = self.mini.transition_value();
        let main_area = visual::effect(
            main_area,
            0.992 + 0.008 * transition,
            Vector::new(0., 3. * (1. - transition)),
            0.3 + 0.7 * transition,
            false,
        );
        let bottom = self.mini_bottom_bar(window_size.width, padding, compact);
        let body = column![main_area, bottom]
            .width(Length::Fill)
            .height(Length::Fill);
        let card = container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .style(card_style(self.appearance));
        let mut layers = stack![card, Element::new(material::rim::Rim { top: 0.24 })];
        for handle in resize_handles(window_size) {
            layers = layers.push(handle);
        }

        if self.mini.volume_open {
            layers = layers.push(opaque(
                mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                    .on_press(Message::CloseMiniVolume),
            ));
            let popover = self.mini_volume_popover();
            let origin = volume_popover_origin(window_size, padding);
            layers = layers.push(pin(opaque(popover)).x(origin.x).y(origin.y));
        }
        layers.into()
    }

    fn mini_actions(&self) -> Element<'_, Message> {
        row![
            control_button(
                icon!("restore", 12),
                ACTION_SIZE,
                12.,
                Some(Message::ShowMainWindow),
                material::SECONDARY,
                false,
                false,
            ),
            control_button(
                icon!("close", 10),
                ACTION_SIZE,
                10.,
                Some(Message::CloseMiniPlayer),
                material::SECONDARY,
                false,
                false,
            ),
        ]
        .spacing(4)
        .align_y(Alignment::Center)
        .into()
    }

    fn mini_now_playing(
        &self,
        card: Size,
        main_height: f32,
        padding: f32,
        top_pad: f32,
    ) -> Element<'_, Message> {
        let track = self.mini_track();
        let (title, artist, explicit) = match track {
            Some(track) => (
                Cow::Owned(track.title),
                Cow::Owned(track.artist.unwrap_or_else(|| "Unknown artist".to_owned())),
                track.explicit,
            ),
            None => (
                Cow::Borrowed("Nothing playing"),
                Cow::Borrowed("Play a song in the main window"),
                false,
            ),
        };
        let bottom_pad = 6.;
        let inner_height = (main_height - top_pad - bottom_pad).max(1.);
        let gap = if card.width < 460. { 10. } else { 14. };
        let side_cap = (card.width * 0.26).clamp(72., 156.);
        let side = inner_height.clamp(48., side_cap);
        let right_width = (card.width - 2. * padding - side - gap).max(1.);
        let compact = right_width < 300.;
        let title_size = if compact {
            15.
        } else if card.width >= 640. {
            20.
        } else {
            17.5
        };
        let artist_size = if compact {
            11.5
        } else if card.width >= 640. {
            14.
        } else {
            13.
        };
        let badge_width = if explicit { 15. + 5. } else { 0. };
        let title = mouse_area(Element::new(Ellipsis::new(
            title,
            title_size,
            material::HEADING,
            material::TEXT,
            (right_width - badge_width).max(32.),
        )))
        .on_press(Message::MiniDrag)
        .interaction(mouse::Interaction::Grab);
        let mut title_row = row![title].spacing(5).align_y(Alignment::Center);
        if explicit {
            title_row = title_row.push(explicit_badge());
        }
        let artist = mouse_area(Element::new(Ellipsis::new(
            artist,
            artist_size,
            material::TYPE,
            material::SECONDARY,
            right_width,
        )))
        .on_press(Message::MiniDrag)
        .interaction(mouse::Interaction::Grab);
        let heading = column![title_row, artist].spacing(4).width(right_width);
        let info = column![
            container(self.mini_actions())
                .width(Length::Fill)
                .align_x(Alignment::End),
            container(heading)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(Alignment::Center),
        ]
        .spacing(2)
        .width(right_width)
        .height(Length::Fill);
        let artwork = mouse_area(self.cover_art(side, 12.))
            .on_press(Message::MiniDrag)
            .interaction(mouse::Interaction::Grab);
        container(
            row![artwork, info]
                .spacing(gap)
                .align_y(Alignment::Center)
                .height(Length::Fill),
        )
        .padding(
            iced::Padding::new(0.)
                .top(top_pad)
                .bottom(bottom_pad)
                .left(padding)
                .right(padding),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn mini_lyrics(
        &self,
        card: Size,
        main_height: f32,
        padding: f32,
        top_pad: f32,
    ) -> Element<'_, Message> {
        let width = (card.width - 2. * padding).max(1.);
        let header = top_pad + ACTION_SIZE + 2.;
        let height = (main_height - header - 4.).max(1.);
        column![
            container(self.mini_actions())
                .width(Length::Fill)
                .align_x(Alignment::End)
                .padding(iced::Padding::default().top(top_pad).right(padding)),
            container(self.lyrics.mini_view(width, height))
                .padding(
                    iced::Padding::new(0.)
                        .bottom(4.)
                        .left(padding)
                        .right(padding),
                )
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn mini_bottom_bar(
        &self,
        card_width: f32,
        padding: f32,
        compact: bool,
    ) -> Element<'_, Message> {
        let item = self.queue.current();
        let has_track = item.is_some();
        let position = self.position();
        let duration = self.track_duration(position);
        let elapsed = self.scrub.map(Duration::from_secs_f32).unwrap_or(position);
        let elapsed = duration.map_or(elapsed, |total| elapsed.min(total));
        let playing = matches!(
            self.transport,
            Transport::Playing(_) | Transport::Opening { playing: true, .. }
        );
        let muted = self.muted || self.volume == 0;
        let lyrics_mode = self.mini.mode() == MiniMode::Lyrics;
        let accent = self.theme.palette().primary;
        let play = if playing {
            icon!("pause", 18)
        } else {
            icon!("play", 18)
        };
        let volume_glyph = if muted {
            icon!("volume-mute", 16)
        } else {
            icon!("audio", 16)
        };
        let transport = row![
            control_button(
                icon!("previous", 16),
                30.,
                16.,
                self.queue.index().checked_sub(1).map(Message::Select),
                Color::WHITE,
                false,
                false,
            ),
            control_button(
                play,
                38.,
                18.,
                has_track.then_some(Message::Toggle),
                Color::WHITE,
                true,
                false,
            ),
            control_button(
                icon!("next", 16),
                30.,
                16.,
                self.next_track_action(),
                Color::WHITE,
                false,
                false,
            ),
        ]
        .spacing(5)
        .align_y(Alignment::Center);
        let lyrics_button = tooltip(
            control_button(
                icon!("lyrics", 16),
                30.,
                16.,
                Some(Message::ToggleMiniLyrics),
                if lyrics_mode { accent } else { Color::WHITE },
                false,
                lyrics_mode,
            ),
            text(if lyrics_mode {
                "Show Artwork"
            } else {
                "Show Lyrics"
            })
            .size(12),
            tooltip::Position::Top,
        )
        .gap(6)
        .style(material::tooltip);
        let volume_button = tooltip(
            control_button(
                volume_glyph,
                30.,
                16.,
                Some(Message::ToggleMiniVolume),
                if self.mini.volume_open {
                    accent
                } else {
                    Color::WHITE
                },
                false,
                self.mini.volume_open,
            ),
            text("Volume").size(12),
            tooltip::Position::Top,
        )
        .gap(6)
        .style(material::tooltip);
        let show_times = !compact && card_width >= 450.;
        let time = |value: String, alignment| -> Element<'_, Message> {
            text(value)
                .font(material::CLOCK)
                .size(10.5)
                .color(material::SECONDARY)
                .width(Length::Fixed(40.))
                .align_x(alignment)
                .wrapping(advanced_text::Wrapping::None)
                .into()
        };
        let left: Element<'_, Message> = if show_times {
            time(clock(elapsed), advanced_text::Alignment::Left)
        } else {
            Space::new().into()
        };
        let mut right_items = row![].spacing(4).align_y(Alignment::Center);
        if show_times {
            right_items = right_items.push(time(
                duration.map_or_else(|| "--:--".to_owned(), clock),
                advanced_text::Alignment::Right,
            ));
        }
        right_items = right_items.push(lyrics_button).push(volume_button);
        let controls = row![
            container(left)
                .width(Length::Fill)
                .align_x(Alignment::Start),
            transport,
            container(right_items)
                .width(Length::Fill)
                .align_x(Alignment::End),
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .height(Length::Fixed(CONTROLS_HEIGHT));
        let progress = container(self.mini_progress())
            .width(Length::Fill)
            .height(Length::Fixed(PROGRESS_HEIGHT))
            .align_y(Alignment::End);
        container(column![controls, progress].width(Length::Fill))
            .padding(iced::Padding::default().left(padding).right(padding))
            .width(Length::Fill)
            .height(Length::Fixed(BOTTOM_BAR_HEIGHT))
            .into()
    }

    fn mini_volume_popover(&self) -> Element<'_, Message> {
        let muted = self.muted || self.volume == 0;
        let accent = self.theme.palette().primary;
        let glyph = if muted {
            icon!("volume-mute", 15)
        } else {
            icon!("audio", 15)
        };
        let mute = control_button(
            glyph,
            26.,
            15.,
            Some(Message::ToggleMute),
            if muted { accent } else { Color::WHITE },
            false,
            muted,
        );
        let level = slider(0..=100, self.volume, Message::Volume)
            .width(Length::Fixed(104.))
            .height(20)
            .style(volume_style);
        container(
            row![
                mute,
                level,
                text(format!("{}%", self.volume))
                    .size(11)
                    .font(material::CLOCK)
                    .color(material::SECONDARY)
                    .width(Length::Fixed(34.))
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([8, 10])
        .style(popover_style(accent))
        .width(Length::Fixed(VOLUME_POPOVER_WIDTH))
        .height(Length::Fixed(VOLUME_POPOVER_HEIGHT))
        .into()
    }

    fn mini_progress(&self) -> Element<'_, Message> {
        let position = self.position();
        let duration = self.track_duration(position);
        let seekable = self.queue.current().is_some()
            && matches!(
                self.transport,
                Transport::Playing(_) | Transport::Paused(_) | Transport::Ended(_)
            );
        if let Some(total) = duration.filter(|value| seekable && !value.is_zero()) {
            let elapsed = self
                .scrub
                .map(Duration::from_secs_f32)
                .unwrap_or(position)
                .min(total);
            return slider(
                0.0..=total.as_secs_f32(),
                elapsed.as_secs_f32(),
                Message::Scrub,
            )
            .height(PROGRESS_HEIGHT)
            .step(0.05_f32)
            .on_release(Message::Seek)
            .style(progress_style)
            .into();
        }
        let fraction = duration
            .filter(|value| !value.is_zero())
            .map_or(0., |total| {
                (position.as_secs_f32() / total.as_secs_f32()).clamp(0., 1.)
            });
        Element::new(ProgressRail { fraction })
    }
}

fn resize_handles<'a>(size: Size) -> Vec<Element<'a, Message>> {
    let w = size.width;
    let h = size.height;
    let edge = RESIZE_EDGE;
    let corner = RESIZE_CORNER;
    let handle = |x, y, width, height, direction, interaction| -> Element<'a, Message> {
        pin(mouse_area(
            Space::new()
                .width(Length::Fixed(width))
                .height(Length::Fixed(height)),
        )
        .on_press(Message::MiniResize(direction))
        .interaction(interaction))
        .x(x)
        .y(y)
        .into()
    };
    vec![
        handle(
            corner,
            0.,
            (w - 2. * corner).max(0.),
            edge,
            window::Direction::North,
            mouse::Interaction::ResizingVertically,
        ),
        handle(
            corner,
            h - edge,
            (w - 2. * corner).max(0.),
            edge,
            window::Direction::South,
            mouse::Interaction::ResizingVertically,
        ),
        handle(
            0.,
            corner,
            edge,
            (h - 2. * corner).max(0.),
            window::Direction::West,
            mouse::Interaction::ResizingHorizontally,
        ),
        handle(
            w - edge,
            corner,
            edge,
            (h - 2. * corner).max(0.),
            window::Direction::East,
            mouse::Interaction::ResizingHorizontally,
        ),
        handle(
            0.,
            0.,
            corner,
            corner,
            window::Direction::NorthWest,
            mouse::Interaction::ResizingDiagonallyUp,
        ),
        handle(
            w - corner,
            0.,
            corner,
            corner,
            window::Direction::NorthEast,
            mouse::Interaction::ResizingDiagonallyDown,
        ),
        handle(
            0.,
            h - corner,
            corner,
            corner,
            window::Direction::SouthWest,
            mouse::Interaction::ResizingDiagonallyDown,
        ),
        handle(
            w - corner,
            h - corner,
            corner,
            corner,
            window::Direction::SouthEast,
            mouse::Interaction::ResizingDiagonallyUp,
        ),
    ]
}

fn card_style(appearance: material::Appearance) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let background = if appearance.glass() {
            let opacity = f32::from(appearance.percent()) / 100.;
            let frost = 0.14;
            Color::from_rgba(0.075, 0.082, 0.10, frost + (1. - frost) * opacity.powf(1.6))
        } else {
            Color::from_rgb8(24, 27, 33)
        };
        container::Style {
            text_color: Some(material::TEXT),
            background: Some(background.into()),
            border: Border {
                radius: CARD_RADIUS.into(),
                width: 1.,
                color: Color::from_rgba(1., 1., 1., if appearance.glass() { 0.12 } else { 0.08 }),
            },
            ..Default::default()
        }
    }
}

fn popover_style(accent: Color) -> impl Fn(&Theme) -> container::Style {
    let tint = |base: f32, channel: f32| (base + channel * 0.18).min(1.);
    let background = Color::from_rgba(
        tint(0.075, accent.r),
        tint(0.082, accent.g),
        tint(0.105, accent.b),
        0.98,
    );
    let border = Color::from_rgba(accent.r, accent.g, accent.b, 0.38);
    move |_| container::Style {
        text_color: Some(material::TEXT),
        background: Some(background.into()),
        border: Border {
            radius: 10.into(),
            width: 1.,
            color: border,
        },
        shadow: Shadow {
            color: Color::from_rgba(0., 0., 0., 0.32),
            offset: Vector::new(0., 3.),
            blur_radius: 10.,
        },
        ..Default::default()
    }
}

fn volume_style(theme: &Theme, status: slider::Status) -> slider::Style {
    let grow = match status {
        slider::Status::Dragged => 2.,
        slider::Status::Hovered => 1.,
        _ => 0.,
    };
    let mut style = slider::default(theme, status).with_circular_handle(5. + grow);
    style.rail.width = 3.;
    style.rail.border = Border::default().rounded(8);
    style.rail.backgrounds = (
        theme.palette().primary.into(),
        Color::from_rgba(1., 1., 1., 0.15).into(),
    );
    style.handle.background = material::TEXT.into();
    style.handle.border_width = 1.;
    style.handle.border_color = Color::from_rgba(1., 1., 1., 0.8);
    style
}

fn progress_style(theme: &Theme, status: slider::Status) -> slider::Style {
    let (rail, handle) = match status {
        slider::Status::Dragged => (4., 4.5),
        slider::Status::Hovered => (3., 3.5),
        slider::Status::Active => (2., 0.),
    };
    let mut style = slider::default(theme, status).with_circular_handle(handle);
    style.rail.width = rail;
    style.rail.border = Border::default().rounded(8);
    style.rail.backgrounds = (
        theme.palette().primary.into(),
        Color::from_rgba(1., 1., 1., 0.13).into(),
    );
    style.handle.background = material::TEXT.into();
    style.handle.border_width = 0.;
    style.handle.border_color = Color::TRANSPARENT;
    style
}

fn explicit_badge<'a>() -> Element<'a, Message> {
    container(
        text("E")
            .size(9)
            .font(material::HEADING)
            .color(material::TEXT),
    )
    .center_x(Length::Fixed(15.))
    .center_y(Length::Fixed(15.))
    .style(|_| container::Style {
        background: Some(Color::from_rgba(1., 1., 1., 0.16).into()),
        border: Border::default().rounded(4),
        ..Default::default()
    })
    .into()
}

fn control_button<'a>(
    glyph: svg::Svg<'a>,
    size: f32,
    glyph_size: f32,
    msg: Option<Message>,
    tint: Color,
    primary: bool,
    active: bool,
) -> Element<'a, Message> {
    let face = glyph
        .width(glyph_size)
        .height(glyph_size)
        .opacity(if msg.is_some() { 1. } else { 0.36_f32 })
        .style(move |_, _| svg::Style { color: Some(tint) });
    let enabled = msg.is_some();
    iced::widget::button(
        container(face)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(size)
    .height(size)
    .padding(0)
    .on_press_maybe(msg)
    .style(move |theme, status| {
        let hovered = matches!(status, iced::widget::button::Status::Hovered);
        let pressed = matches!(status, iced::widget::button::Status::Pressed);
        let disabled = matches!(status, iced::widget::button::Status::Disabled);
        let background = if primary {
            Some(material::selection(
                theme,
                if disabled {
                    0.10
                } else if pressed {
                    0.54
                } else if hovered {
                    0.46
                } else {
                    0.34
                },
            ))
        } else if active {
            Some(material::glaze(
                if pressed {
                    0.24
                } else if hovered {
                    0.18
                } else {
                    0.13
                },
                if pressed {
                    0.10
                } else if hovered {
                    0.07
                } else {
                    0.05
                },
            ))
        } else if pressed {
            Some(material::glaze(0.16, 0.07))
        } else if hovered {
            Some(material::glaze(0.10, 0.04))
        } else {
            None
        };
        iced::widget::button::Style {
            background,
            text_color: tint,
            border: Border {
                radius: if primary {
                    size / 2.
                } else {
                    8.0_f32.min(size / 2.)
                }
                .into(),
                width: if primary && enabled { 1. } else { 0. },
                color: Color::from_rgba(
                    1.,
                    1.,
                    1.,
                    if pressed {
                        0.34
                    } else if hovered {
                        0.28
                    } else {
                        0.18
                    },
                ),
            },
            shadow: if primary && enabled {
                Shadow {
                    color: Color::from_rgba(0., 0., 0., 0.30),
                    offset: Vector::new(0., 2.),
                    blur_radius: 8.,
                }
            } else {
                Shadow::default()
            },
            ..Default::default()
        }
    })
    .into()
}

struct ProgressRail {
    fraction: f32,
}

impl Widget<Message, Theme, Renderer> for ProgressRail {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(PROGRESS_HEIGHT))
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fixed(PROGRESS_HEIGHT))
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let y = bounds.y + (bounds.height - 2.) / 2.;
        let track = Rectangle {
            x: bounds.x,
            y,
            width: bounds.width,
            height: 2.,
        };
        renderer.with_layer(clip, |renderer| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: track,
                    border: Border::default().rounded(1),
                    ..Default::default()
                },
                Color::from_rgba(1., 1., 1., 0.13),
            );
            let fraction = self.fraction.clamp(0., 1.);
            if fraction > 0. {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            width: track.width * fraction,
                            ..track
                        },
                        border: Border::default().rounded(1),
                        ..Default::default()
                    },
                    theme.palette().primary,
                );
            }
        });
    }
}

type ParagraphOf = <Renderer as TextRenderer>::Paragraph;

struct ParagraphCache(RefCell<Vec<ParagraphOf>>);

struct Ellipsis<'a> {
    content: Cow<'a, str>,
    size: f32,
    font: Font,
    color: Color,
    width: f32,
}

impl<'a> Ellipsis<'a> {
    fn new(
        content: impl Into<Cow<'a, str>>,
        size: f32,
        font: Font,
        color: Color,
        width: f32,
    ) -> Self {
        Self {
            content: content.into(),
            size,
            font,
            color,
            width,
        }
    }

    fn height(&self) -> f32 {
        (self.size * 1.35).ceil()
    }

    fn paragraph(&self, content: &str, bounds: Size) -> ParagraphOf {
        <ParagraphOf as Paragraph>::with_text(Text {
            content,
            bounds,
            size: Pixels(self.size),
            line_height: LineHeight::Relative(1.2),
            font: self.font,
            align_x: advanced_text::Alignment::Left,
            align_y: iced::alignment::Vertical::Center,
            shaping: advanced_text::Shaping::default(),
            wrapping: Wrapping::None,
        })
    }

    fn width_of(&self, content: &str, height: f32) -> f32 {
        self.paragraph(content, Size::new(1_000_000., height))
            .min_bounds()
            .width
    }

    fn fitted(&self, content: &str, width: f32, height: f32) -> String {
        let mut boundaries: Vec<usize> = content.char_indices().map(|(index, _)| index).collect();
        boundaries.push(content.len());
        let count = boundaries.len() - 1;
        let (mut low, mut high) = (0usize, count);
        let mut best = String::from("\u{2026}");
        while low <= high {
            let mid = low + (high - low) / 2;
            let end = boundaries[mid];
            let mut candidate = String::with_capacity(end + 3);
            candidate.push_str(&content[..end]);
            candidate.push('\u{2026}');
            if self.width_of(&candidate, height) <= width {
                best = candidate;
                low = mid + 1;
            } else if mid == 0 {
                break;
            } else {
                high = mid - 1;
            }
        }
        best
    }
}

impl<'a> Widget<Message, Theme, Renderer> for Ellipsis<'a> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ParagraphCache>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(ParagraphCache(RefCell::new(Vec::new())))
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.width), Length::Fixed(self.height()))
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(
            limits,
            Length::Fixed(self.width),
            Length::Fixed(self.height()),
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let content = self.content.as_ref();
        let fitted = (self.width_of(content, bounds.height) > bounds.width)
            .then(|| self.fitted(content, bounds.width, bounds.height));
        let paragraph = self.paragraph(
            fitted.as_deref().unwrap_or(content),
            Size::new(bounds.width.max(1.), bounds.height),
        );
        let size = paragraph.min_bounds();
        let y = bounds.y + (bounds.height - size.height).max(0.) / 2.;
        let cache = tree.state.downcast_ref::<ParagraphCache>();
        let mut cache = cache.0.borrow_mut();
        cache.clear();
        cache.push(paragraph);
        TextRenderer::fill_paragraph(
            renderer,
            &cache[0],
            Point::new(bounds.x, y),
            self.color,
            clip,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use capsule::{
        audio::{OutputDevice, Player},
        imports::model::{ImportedTrack, Metadata, Origin, Platform},
        library::Track,
        providers::youtube::Track as YouTubeTrack,
    };

    fn test_app() -> anyhow::Result<App> {
        let mut app = App::new(
            Theme::Dark,
            Player::new()?,
            std::iter::empty(),
            vec![OutputDevice::System],
        );
        app.mini = Mini::default();
        Ok(app)
    }

    #[test]
    fn mini_track_prefers_authoritative_queue_metadata() -> anyhow::Result<()> {
        let mut app = test_app()?;
        app.queue = [QueueItem::Direct(Source::YouTube(
            YouTubeTrack {
                id: "V_Ydoe4Q-Gg"
                    .to_owned()
                    .try_into()
                    .map_err(anyhow::Error::msg)?,
                title: "Artist - Real Song".into(),
                artist: "Artist - Topic".into(),
                album: None,
                thumbnail: None,
                duration: None,
            }
            .into(),
        ))]
        .into_iter()
        .collect();
        let track = app.mini_track().expect("youtube track");
        assert_eq!(track.title, "Real Song");
        assert_eq!(track.artist.as_deref(), Some("Artist"));
        assert!(!track.explicit);

        app.queue = [QueueItem::Direct(Source::Imported(
            ImportedTrack {
                origin: Origin {
                    platform: Platform::Spotify,
                    external_id: "track-1".into(),
                    url: None,
                },
                metadata: Metadata {
                    title: "Imported Song".into(),
                    artists: vec!["One".into(), "One".into(), "Two - Topic".into()],
                    album: None,
                    duration_ms: Some(200_000),
                    artwork_url: None,
                    isrc: None,
                    explicit: Some(true),
                },
            }
            .into(),
        ))]
        .into_iter()
        .collect();
        let track = app.mini_track().expect("imported track");
        assert_eq!(track.title, "Imported Song");
        assert_eq!(track.artist.as_deref(), Some("One & Two"));
        assert!(track.explicit);
        Ok(())
    }

    #[test]
    fn mini_track_ignores_stale_local_details_and_never_uses_app_name() -> anyhow::Result<()> {
        let mut app = test_app()?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Local Song.flac");
        app.artwork.details = Some(crate::player_ui::artwork::Details {
            title: Some("Previous Song".into()),
            artist: Some("Previous Artist".into()),
            ..Default::default()
        });
        app.queue = [QueueItem::Indexed(Track {
            path: path.clone(),
            title: "Library Title".into(),
            artist: "Library Artist".into(),
        })]
        .into_iter()
        .collect();
        let track = app.mini_track().expect("library track");
        assert_eq!(track.title, "Library Title");
        assert_eq!(track.artist.as_deref(), Some("Library Artist"));

        app.queue = [QueueItem::Indexed(Track {
            path,
            title: String::new(),
            artist: String::new(),
        })]
        .into_iter()
        .collect();
        let track = app.mini_track().expect("untagged track");
        assert_eq!(track.title, "Local Song");
        assert_eq!(track.artist, None);
        assert_ne!(track.title, "capsule");
        Ok(())
    }

    #[test]
    fn mini_player_paints_title_text() -> anyhow::Result<()> {
        use iced_runtime::{UserInterface, core::renderer::Headless};
        let mut app = test_app()?;
        app.queue = [QueueItem::Direct(Source::StereoCheck)]
            .into_iter()
            .collect();
        app.artwork.details = Some(crate::player_ui::artwork::Details {
            title: Some("Visible title".into()),
            artist: Some("Visible artist".into()),
            ..Default::default()
        });
        let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
            iced::Font::DEFAULT,
            iced::Pixels(13.),
            Some("tiny-skia"),
        ))
        .expect("test renderer");
        let mut ui = UserInterface::build(
            app.mini_view(),
            WINDOW_SIZE,
            Default::default(),
            &mut renderer,
        );
        ui.draw(
            &mut renderer,
            &app.theme,
            &iced::advanced::renderer::Style {
                text_color: material::TEXT,
            },
            mouse::Cursor::Unavailable,
        );
        let pixels = renderer.screenshot(
            iced::Size::new(WINDOW_SIZE.width as u32, WINDOW_SIZE.height as u32),
            1.,
            Color::BLACK,
        );
        let mut bright = 0;
        for y in 40..105usize {
            for x in 150..440usize {
                let i = (y * WINDOW_SIZE.width as usize + x) * 4;
                let lum = 0.2126 * f32::from(pixels[i])
                    + 0.7152 * f32::from(pixels[i + 1])
                    + 0.0722 * f32::from(pixels[i + 2]);
                if lum > 120. {
                    bright += 1;
                }
            }
        }
        println!("BRIGHT RIGHT INFO PIXELS: {bright}");
        assert!(bright > 100, "title and artist should paint visible pixels");
        Ok(())
    }

    #[test]
    fn mini_geometry_fills_window_and_positions_popover_inside_bounds() {
        assert_eq!(WINDOW_SIZE, Size::new(512., 184.));
        assert_eq!(MIN_WINDOW_SIZE, Size::new(400., 160.));
        assert_eq!(MAX_WINDOW_SIZE, Size::new(960., 640.));
        assert_eq!(
            volume_popover_origin(WINDOW_SIZE, horizontal_padding(WINDOW_SIZE.width)),
            Point::new(290., 86.)
        );
        assert_eq!(
            volume_popover_origin(MIN_WINDOW_SIZE, horizontal_padding(MIN_WINDOW_SIZE.width)),
            Point::new(182., 62.)
        );
        assert_eq!(
            volume_popover_origin(MAX_WINDOW_SIZE, horizontal_padding(MAX_WINDOW_SIZE.width)),
            Point::new(738., 542.)
        );
    }

    #[test]
    fn mini_player_card_fills_window_with_rounded_corners() -> anyhow::Result<()> {
        use iced_runtime::{UserInterface, core::renderer::Headless};
        let mut app = test_app()?;
        app.appearance = material::Appearance::default();
        let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
            iced::Font::DEFAULT,
            iced::Pixels(13.),
            Some("tiny-skia"),
        ))
        .expect("test renderer");
        let mut ui = UserInterface::build(
            app.mini_view(),
            WINDOW_SIZE,
            Default::default(),
            &mut renderer,
        );
        ui.draw(
            &mut renderer,
            &app.theme,
            &iced::advanced::renderer::Style {
                text_color: material::TEXT,
            },
            mouse::Cursor::Unavailable,
        );
        let width = WINDOW_SIZE.width as usize;
        let height = WINDOW_SIZE.height as usize;
        let pixels = renderer.screenshot(
            iced::Size::new(width as u32, height as u32),
            1.,
            Color::TRANSPARENT,
        );
        let alpha = |x: usize, y: usize| pixels[(y * width + x) * 4 + 3];
        assert!(alpha(2, height / 2) > 20, "left edge should be painted");
        assert!(
            alpha(width - 3, height / 2) > 20,
            "right edge should be painted"
        );
        assert!(alpha(width / 2, 2) > 20, "top edge should be painted");
        assert!(
            alpha(width / 2, height - 3) > 20,
            "bottom edge should be painted"
        );
        assert!(
            alpha(0, 0) < 10,
            "corner remains transparent outside the radius"
        );
        Ok(())
    }

    #[test]
    fn mini_state_round_trips_position_size_and_mode() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        assert_eq!(Mini::read_state(dir.path()), MiniPlacement::default());
        let placement = MiniPlacement {
            position: Some(Point::new(120.5, -40.25)),
            size: Size::new(640., 320.),
            mode: MiniMode::Lyrics,
        };
        Mini::write_state(dir.path(), placement)?;
        assert_eq!(Mini::read_state(dir.path()), placement);
        Ok(())
    }

    #[test]
    fn mini_state_migrates_legacy_position_and_clamps_sizes() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join(LEGACY_POSITION_FILE), "12.5 -8")?;
        let placement = Mini::read_state(dir.path());
        assert_eq!(placement.position, Some(Point::new(12.5, -8.)));
        assert_eq!(placement.size, WINDOW_SIZE);
        assert_eq!(placement.mode, MiniMode::NowPlaying);

        std::fs::write(
            dir.path().join(STATE_FILE),
            "position NaN 12\nsize 10 9999\nmode lyrics\n",
        )?;
        let placement = Mini::read_state(dir.path());
        assert_eq!(placement.position, None);
        assert_eq!(
            placement.size,
            Size::new(MIN_WINDOW_SIZE.width, MAX_WINDOW_SIZE.height)
        );
        assert_eq!(placement.mode, MiniMode::Lyrics);
        Ok(())
    }

    #[test]
    fn artists_are_deduplicated_and_topic_suffixes_removed() {
        assert_eq!(
            dedup_artists(["Artist - Topic", "Artist", "Other"]),
            Some("Artist & Other".to_owned())
        );
        assert_eq!(dedup_artists(["  ", ""]), None);
        assert_eq!(
            strip_repeated_artist("Artist - Song".to_owned(), Some("Artist")),
            "Song"
        );
        assert_eq!(
            strip_repeated_artist("Song - Part I".to_owned(), Some("Artist")),
            "Song - Part I"
        );
    }
}

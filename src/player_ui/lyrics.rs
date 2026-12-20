use super::{
    dock, material,
    motion::{Control, Motion, Spring, visual},
};
use capsule::lyrics::{Lyrics, Mode, PlaybackId, State, Track, TrackKey};
use iced::{
    Element, Length, Task,
    widget::{
        Space, column, container, pick_list, rich_text, row, scrollable, space::horizontal, span,
        stack, text,
    },
};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

mod edge_blur;
mod engine;
mod mini;
mod motion;

const SCROLLBAR_WIDTH: f32 = 8.;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Choice {
    mode: Mode,
    name: String,
}
impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.name.fmt(f)
    }
}

#[derive(Debug, Clone)]
pub(super) enum Msg {
    Opened(Result<Arc<engine::Controller>, String>),
    Source(Choice),
    Refresh,
    Retry,
    Follow(bool),
    ManualScroll,
    Measured(u64, motion::Geometry),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Query {
    playback: PlaybackId,
    track: Option<Track>,
    mode: Mode,
}

pub(super) struct Pane {
    open: bool,
    opening: bool,
    engine: Option<Arc<engine::Controller>>,
    snapshots: Option<tokio::sync::watch::Receiver<engine::Snapshot>>,
    revision: u64,
    requested: Option<Query>,
    choices: Vec<Choice>,
    choice: Choice,
    receiver_state: Option<State>,
    departing: Option<State>,
    error: Option<String>,
    offset_ms: i64,
    active_index: Option<usize>,
    position_ms: u64,
    follow: bool,
    refresh: bool,
    scrolling: motion::Follow,
    measure_line: bool,
    focus: BTreeMap<usize, Spring>,
    focus_center: Spring,
    word_focus: Option<(u64, Spring)>,
}

impl Default for Pane {
    fn default() -> Self {
        let automatic = Choice {
            mode: Mode::Automatic,
            name: "Automatic".into(),
        };
        Self {
            open: false,
            opening: false,
            engine: None,
            snapshots: None,
            revision: 0,
            requested: None,
            choices: vec![automatic.clone()],
            choice: automatic,
            receiver_state: None,
            departing: None,
            error: None,
            offset_ms: 0,
            active_index: None,
            position_ms: 0,
            follow: true,
            refresh: false,
            scrolling: motion::Follow::default(),
            measure_line: false,
            focus: BTreeMap::new(),
            focus_center: Spring::new(0., 26., 0.04),
            word_focus: None,
        }
    }
}

impl Pane {
    pub(super) fn visible(&self) -> bool {
        self.open
    }
    pub(super) fn animating(&self) -> bool {
        self.open
            && (self.scrolling.spring.active()
                || self.focus_center.active()
                || self
                    .word_focus
                    .as_ref()
                    .is_some_and(|(_, spring)| spring.active())
                || self.focus.values().any(Spring::active))
    }

    pub(super) fn remeasure(&mut self) {
        if self.open && self.follow {
            self.measure_line = true;
        }
    }

    pub(super) fn frame(&mut self, now: Instant, position: Duration) -> Task<Msg> {
        if !self.animating() {
            return Task::none();
        }
        self.position_ms = milliseconds(position);
        self.sync_word_focus(self.active_index);
        self.focus_center.step(now);
        if let Some((_, spring)) = &mut self.word_focus {
            spring.step(now);
        }
        self.focus.retain(|_, spring| {
            spring.step(now);
            spring.active() || spring.value() > 0.
        });
        self.scrolling.advance(now)
    }

    pub(super) fn show(&mut self) -> Task<Msg> {
        self.open = true;
        self.departing = None;
        if self.engine.is_none() && !self.opening && self.error.is_none() {
            return self.initialize();
        }
        Task::none()
    }

    fn initialize(&mut self) -> Task<Msg> {
        self.opening = true;
        self.error = None;
        Task::perform(engine::Controller::open(), Msg::Opened)
    }

    pub(super) fn close(&mut self) -> Task<Msg> {
        if !self.open {
            return Task::none();
        }
        self.open = false;
        self.scrolling.cancel();
        self.revision += 1;
        if let Some(engine) = &self.engine {
            let _ = engine.request(engine::Request {
                revision: self.revision,
                playback: PlaybackId(self.revision),
                track: None,
                mode: self.choice.mode.clone(),
                refresh: false,
            });
        }
        self.requested = None;
        self.departing = self.receiver_state.take();
        self.active_index = None;
        Task::none()
    }

    pub(super) fn clear_departing(&mut self) {
        self.departing = None;
        if !self.open {
            self.focus.clear();
            self.word_focus = None;
        }
    }

    pub(super) fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Opened(Ok(engine)) => {
                self.opening = false;
                let snapshot = engine.snapshots.borrow().clone();
                self.set_choices(&snapshot);
                self.snapshots = Some(engine.snapshots.clone());
                self.engine = Some(engine);
                self.requested = None;
            }
            Msg::Opened(Err(error)) => {
                self.opening = false;
                self.error = Some(error);
            }
            Msg::Source(choice) => {
                self.choice = choice;
                self.requested = None;
                self.active_index = None;
            }
            Msg::Refresh => self.refresh = true,
            Msg::Retry => {
                self.engine = None;
                self.snapshots = None;
                self.requested = None;
                return self.initialize();
            }
            Msg::Follow(follow) => {
                self.follow = follow;
                self.measure_line = follow;
                self.scrolling.cancel();
            }
            Msg::ManualScroll => {
                self.follow = false;
                self.measure_line = false;
                self.scrolling.cancel();
            }
            Msg::Measured(generation, geometry) => {
                if self.follow && self.scrolling.generation() == generation {
                    if !self.scrolling.spring.active() {
                        self.scrolling.spring.jump(geometry.current);
                    }
                    self.scrolling
                        .spring
                        .retarget(geometry.target, Instant::now());
                }
            }
        }
        Task::none()
    }

    fn set_choices(&mut self, snapshot: &engine::Snapshot) {
        self.choices = std::iter::once(Choice {
            mode: Mode::Automatic,
            name: "Automatic".into(),
        })
        .chain(
            snapshot
                .sources
                .iter()
                .filter(|source| source.enabled)
                .map(|source| Choice {
                    mode: Mode::Source(source.id.clone()),
                    name: source.name.clone(),
                }),
        )
        .collect();
        self.choice = self
            .choices
            .iter()
            .find(|choice| choice.mode == snapshot.mode)
            .cloned()
            .unwrap_or_else(|| Choice {
                mode: snapshot.mode.clone(),
                name: "Unavailable source".into(),
            });
    }

    pub(super) fn sync(
        &mut self,
        track: Option<Track>,
        playback: PlaybackId,
        position: Duration,
    ) -> Task<Msg> {
        self.position_ms = milliseconds(position);
        if !self.open {
            return Task::none();
        }
        let Some(engine) = &self.engine else {
            return Task::none();
        };
        if self.snapshots.is_none() {
            self.snapshots = Some(engine.snapshots.clone());
        }
        let query = Query {
            playback,
            track,
            mode: self.choice.mode.clone(),
        };
        let reset_scroll = self.requested.as_ref() != Some(&query) || self.refresh;
        if reset_scroll {
            self.scrolling.cancel();
            self.scrolling.spring.jump(0.);
            self.focus_center.jump(0.);
            self.focus.clear();
            self.word_focus = None;
            self.revision += 1;
            self.receiver_state = query.track.as_ref().map(|_| State::Loading);
            self.active_index = None;
            self.offset_ms = 0;
            self.error = engine
                .request(engine::Request {
                    revision: self.revision,
                    playback,
                    track: query.track.clone(),
                    mode: query.mode.clone(),
                    refresh: std::mem::take(&mut self.refresh),
                })
                .err();
            self.requested = Some(query);
        }
        if let Some(receiver) = &mut self.snapshots
            && receiver.has_changed().unwrap_or(false)
        {
            let snapshot = receiver.borrow_and_update();
            if snapshot.revision == self.revision {
                self.receiver_state = snapshot.state.clone();
                self.error = snapshot.error.clone();
                self.offset_ms = snapshot.offset_ms;
            }
        }
        let active = match &self.receiver_state {
            Some(State::Ready { result, .. }) => match &result.document.lyrics {
                Lyrics::Synced(lyrics) => lyrics
                    .active_lines(milliseconds(position), self.offset_ms)
                    .first()
                    .map(|line| {
                        lyrics
                            .lines()
                            .partition_point(|item| item.at_ms < line.at_ms)
                    }),
                _ => None,
            },
            _ => None,
        };
        if active != self.active_index {
            let now = Instant::now();
            if let Some(previous) = self
                .active_index
                .and_then(|index| self.focus.get_mut(&index))
            {
                previous.retarget(0., now);
            }
            if let Some(index) = active {
                if self.active_index.is_none() {
                    self.focus_center.jump(index as f32);
                } else {
                    self.focus_center.retarget(index as f32, now);
                }
                self.focus
                    .entry(index)
                    .or_insert_with(|| Spring::new(0., 29., 0.006))
                    .retarget(1., now);
                self.measure_line = self.follow;
            } else {
                self.scrolling.cancel();
            }
            self.active_index = active;
        }
        self.sync_word_focus(active);
        if self.follow && self.measure_line && active.is_some() {
            self.measure_line = false;
            let generation = self.scrolling.invalidate();
            return motion::measure().map(move |geometry| Msg::Measured(generation, geometry));
        }
        if reset_scroll {
            return self.scrolling.scroll(0.);
        }
        Task::none()
    }

    fn sync_word_focus(&mut self, active: Option<usize>) {
        let Some(State::Ready { result, .. }) = &self.receiver_state else {
            return;
        };
        let Lyrics::Synced(lyrics) = &result.document.lyrics else {
            return;
        };
        let Some(line) = active.and_then(|index| lyrics.lines().get(index)) else {
            self.word_focus = None;
            return;
        };
        let position = lyrics.adjusted_position(self.position_ms, self.offset_ms);
        let index = line
            .words
            .partition_point(|word| i128::from(word.at_ms) <= position);
        let word = index.checked_sub(1).map(|index| line.words[index].at_ms);
        if word == self.word_focus.as_ref().map(|(at, _)| *at) {
            return;
        }
        self.word_focus = word.map(|at| {
            let mut spring = Spring::new(word_highlight(position, at), 48., 0.008);
            spring.retarget(1., Instant::now());
            (at, spring)
        });
    }

    pub(super) fn view(
        &self,
        width: f32,
        height: f32,
        motion: &Motion,
        view_opacity: f32,
    ) -> Element<'_, super::Message> {
        let compact = width < 600.;
        let edge_height = (height * 0.14).clamp(58., 156.);
        let narrow = width < 350.;
        let inset: f32 = if narrow {
            8.
        } else if compact {
            16.
        } else {
            36.
        };
        let size = if narrow {
            21
        } else if compact {
            27
        } else {
            34
        };
        let source = pick_list(
            self.choices.as_slice(),
            Some(self.choice.clone()),
            |choice| super::Message::Lyrics(Msg::Source(choice)),
        )
        .width(if narrow { 107 } else { 140 })
        .text_size(12)
        .padding([7, 10])
        .style(material::select)
        .menu_style(material::select_menu);
        let heading = || text("Lyrics").size(14).color(material::SECONDARY);
        let mut tools = row![
            (!narrow).then(heading),
            (!narrow).then(horizontal),
            source,
            dock::control(
                dock::icon!("repeat"),
                "Refresh lyrics",
                self.engine
                    .as_ref()
                    .map(|_| super::Message::Lyrics(Msg::Refresh)),
                false,
                false,
            ),
        ]
        .spacing(if narrow { 4 } else { 10 })
        .align_y(iced::Alignment::Center);
        let shown = self.receiver_state.as_ref().or(self.departing.as_ref());
        if matches!(shown, Some(State::Ready { result, .. }) if matches!(result.document.lyrics, Lyrics::Synced(_)))
        {
            let (hover, press) = motion.sample(Control::Following);
            let follow = self.follow;
            tools = tools.push(visual::detent(
                material::button(if follow { "Following" } else { "Follow" })
                    .padding([6, 10])
                    .style(move |theme, _| {
                        let mut style = if follow {
                            material::selected_button(theme, iced::widget::button::Status::Active)
                        } else {
                            material::text_button(theme, iced::widget::button::Status::Active)
                        };
                        if hover > 0. {
                            style.background = Some(if follow {
                                material::selection(theme, 0.23 + 0.08 * hover)
                            } else {
                                material::glaze(0.16 * hover, 0.05 * hover)
                            });
                        }
                        style
                    })
                    .on_press(super::Message::Lyrics(Msg::Follow(!follow))),
                Control::Following,
                press,
                true,
            ));
        }
        let mut content = column![narrow.then(heading), tools]
            .spacing(if narrow { 6 } else { 12 })
            .width(Length::Fill);
        if let Some(error) = &self.error {
            content = content.push(text(error).size(13).color(material::SECONDARY));
        }
        if (self.engine.is_none() || self.error.is_some()) && !self.opening {
            content = content.push(
                material::button("Retry lyrics")
                    .style(material::secondary_button)
                    .on_press(super::Message::Lyrics(Msg::Retry)),
            );
        }
        let quiet = iced::Color::from_rgba(0.96, 0.97, 0.99, 0.42);
        let message = |label| -> Element<'_, super::Message> {
            text(label)
                .size(size)
                .font(material::HEADING)
                .color(quiet)
                .into()
        };
        let (body, credit): (Element<'_, super::Message>, Option<String>) = match shown {
            Some(State::Ready {
                result,
                searching_synced,
            }) => {
                let name = self
                    .choices
                    .iter()
                    .find(
                        |choice| matches!(&choice.mode, Mode::Source(id) if id == &result.provider),
                    )
                    .map_or(result.provider.as_str(), |choice| choice.name.as_str());
                let mut credit = format!("Lyrics from {name}");
                if result.freshness == capsule::lyrics::Freshness::Stale {
                    credit.push_str(" (cached, offline)");
                }
                if *searching_synced {
                    credit.push_str(" / Looking for word timing");
                }
                let body = match &result.document.lyrics {
                    Lyrics::Plain(plain) => text(plain)
                        .size(size)
                        .font(material::HEADING)
                        .line_height(1.55)
                        .width(Length::Fill)
                        .color(material::TEXT)
                        .into(),
                    Lyrics::Synced(lyrics) => {
                        let position = lyrics.adjusted_position(self.position_ms, self.offset_ms);
                        lyrics
                            .lines()
                            .iter()
                            .enumerate()
                            .fold(
                                column![].spacing(22).width(Length::Fill),
                                |lines, (index, line)| {
                                    let focus = self
                                        .focus
                                        .get(&index)
                                        .map_or(0., Spring::value)
                                        .clamp(0., 1.);
                                    let distance = (index as f32 - self.focus_center.value()).abs();
                                    let inactive = (0.50 - distance * 0.047).max(0.24);
                                    let opacity = |amount| iced::Color {
                                        a: inactive + (1. - inactive) * amount,
                                        ..material::TEXT
                                    };
                                    let face: Element<'_, super::Message> =
                                        if line.text.trim().is_empty() {
                                            Space::new().height(5).into()
                                        } else if line.words.is_empty() || focus == 0. {
                                            text(&line.text)
                                                .size(size)
                                                .font(material::HEADING)
                                                .line_height(1.25)
                                                .width(Length::Fill)
                                                .color(opacity(focus))
                                                .into()
                                        } else {
                                            let words = line
                                                .words
                                                .iter()
                                                .map(|word| {
                                                    let word_focus = self
                                                        .word_focus
                                                        .as_ref()
                                                        .filter(|(at, _)| {
                                                            *at == word.at_ms
                                                                && i128::from(*at) <= position
                                                        })
                                                        .map_or_else(
                                                            || word_highlight(position, word.at_ms),
                                                            |(_, spring)| spring.value(),
                                                        );
                                                    let amount = focus * (0.30 + 0.70 * word_focus);
                                                    span::<(), iced::Font>(word.text.as_str())
                                                        .color(opacity(amount))
                                                })
                                                .collect::<Vec<_>>();
                                            rich_text(words)
                                                .size(size)
                                                .font(material::HEADING)
                                                .line_height(1.25)
                                                .width(Length::Fill)
                                                .into()
                                        };
                                    let face = if focus > 0. {
                                        visual::lyric_focus(face, focus)
                                    } else {
                                        face
                                    };
                                    let line = container(face).width(Length::Fill);
                                    if self.active_index == Some(index) {
                                        lines.push(line.id(motion::ACTIVE_LINE))
                                    } else {
                                        lines.push(line)
                                    }
                                },
                            )
                            .into()
                    }
                    Lyrics::Instrumental => message("Instrumental track"),
                };
                (body, Some(credit))
            }
            Some(State::Loading) => (message("Finding lyrics..."), None),
            Some(State::Instrumental(_)) => (message("Instrumental track"), None),
            Some(State::MissingMetadata) => (
                message("This version is missing song title or artist information."),
                None,
            ),
            Some(State::SourceUnavailable(_)) => (
                message("This source is unavailable. Choose another above."),
                None,
            ),
            Some(State::NotFound) => (message("No lyrics found for this recording."), None),
            Some(State::Failed(_)) => (
                message("Could not load lyrics. Refresh or choose another source."),
                None,
            ),
            None => (
                message(if self.opening {
                    "Starting lyrics..."
                } else {
                    "Play a song to see its lyrics."
                }),
                None,
            ),
        };
        let mut lines = column![body].spacing(36).width(Length::Fill);
        if let Some(credit) = credit {
            lines = lines.push(text(credit).size(12).color(material::SECONDARY));
        }
        let lyrics = material::scrollable(visual::fade_scroll_edges(
            container(lines)
                .padding(
                    iced::Padding::default()
                        .top(edge_height * 0.58)
                        .bottom(edge_height)
                        .right(inset.min(18.)),
                )
                .width(Length::Fill),
            edge_height,
            edge_height,
        ))
        .id(motion::SCROLLER)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(SCROLLBAR_WIDTH)
                .scroller_width(6)
                .spacing(8),
        ));
        let lyrics = visual::observe_scroll(
            lyrics,
            self.follow
                .then_some(super::Message::Lyrics(Msg::ManualScroll)),
        );
        let side_padding = iced::Padding::default().left(inset).right(inset);
        let soft_edge = |edge| {
            let shader = iced::widget::shader(edge)
                .width(Length::Fill)
                .height(edge_height);
            visual::effect(shader, 1., iced::Vector::ZERO, view_opacity, true)
        };
        let glass_padding = iced::Padding::default().right(inset + SCROLLBAR_WIDTH);
        let lyrics = stack![
            container(lyrics).padding(side_padding),
            container(soft_edge(edge_blur::Edge::Top))
                .width(Length::Fill)
                .padding(glass_padding)
                .align_top(Length::Fill),
            container(soft_edge(edge_blur::Edge::Bottom))
                .width(Length::Fill)
                .padding(glass_padding)
                .align_bottom(Length::Fill),
        ];
        let lyrics = container(lyrics).clip(true).height(Length::Fill);
        container(
            column![container(content).padding(side_padding), lyrics]
                .spacing(if narrow { 6 } else { 12 })
                .height(Length::Fill),
        )
        .padding(iced::Padding::default().top(24))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

pub(super) fn milliseconds(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn word_highlight(position_ms: i128, word_ms: u64) -> f32 {
    word_highlight_with_duration(position_ms, word_ms, 120.)
}

fn online_metadata<'a>(title: &'a str, artist: &'a str) -> (&'a str, &'a str) {
    let original = title.trim();
    let mut title = original;
    for suffix in [
        "(official audio)",
        "(official video)",
        "(official music video)",
        "[official audio]",
        "[official video]",
        "(lyrics)",
        "[lyrics]",
        "(visualizer)",
    ] {
        if let Some(start) = title.len().checked_sub(suffix.len())
            && title
                .get(start..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
        {
            title = title[..start].trim_end();
        }
    }
    let artist = artist
        .trim()
        .strip_suffix(" - Topic")
        .unwrap_or(artist.trim());
    if let Some((prefix, song)) = title.split_once(" - ")
        && !prefix.trim().is_empty()
        && !song.trim().is_empty()
        && (artist.is_empty() || title != original || prefix.trim().eq_ignore_ascii_case(artist))
    {
        return (song.trim(), prefix.trim());
    }
    (title, artist)
}

fn word_highlight_with_duration(position_ms: i128, word_ms: u64, duration_ms: f32) -> f32 {
    let progress = ((position_ms - i128::from(word_ms)) as f32 / duration_ms).clamp(0., 1.);
    progress * progress * (3. - 2. * progress)
}

impl super::App {
    pub(super) fn sync_lyrics(&mut self) -> Task<super::Message> {
        if !self.screen.shows_lyrics() && !self.mini.lyrics_active() {
            return self.lyrics.close().map(super::Message::Lyrics);
        }
        let show = self.lyrics.show().map(super::Message::Lyrics);
        let query = if matches!(
            self.transport,
            super::Transport::Idle | super::Transport::Failed(_)
        ) {
            None
        } else {
            self.lyrics_track()
        };
        let sync = self
            .lyrics
            .sync(query, PlaybackId(self.lyrics_playback), self.position())
            .map(super::Message::Lyrics);
        Task::batch([show, sync])
    }

    fn lyrics_track(&self) -> Option<Track> {
        use super::{QueueItem, Source};
        use std::hash::{Hash, Hasher};
        let item = self.queue.current()?;
        let details = self.artwork.details.as_ref();
        let (key, title, artist, duration) = match item {
            QueueItem::Direct(Source::StereoCheck) => return None,
            QueueItem::Direct(Source::Imported(source)) => {
                let track = &source.track;
                return Some(Track {
                    key: TrackKey::new(format!(
                        "{}:{}",
                        track.origin.platform.as_str(),
                        track.origin.external_id
                    )),
                    title: track.metadata.title.clone(),
                    artist: track.metadata.artists.join(" & "),
                    album: track.metadata.album.clone(),
                    duration_ms: self
                        .info
                        .and_then(|info| info.duration)
                        .map(milliseconds)
                        .or(track.metadata.duration_ms),
                });
            }
            QueueItem::Direct(Source::YouTube(track)) => {
                let (title, artist) = online_metadata(&track.title, &track.artist);
                (
                    format!("youtube:{}", track.id.as_str()),
                    title,
                    artist,
                    track.duration,
                )
            }
            _ => {
                let mut hash = std::hash::DefaultHasher::new();
                item.path()?.hash(&mut hash);
                let title = details.and_then(|d| d.title.as_deref()).unwrap_or("");
                let artist = details.and_then(|d| d.artist.as_deref()).unwrap_or("");
                (
                    format!("local:{:016x}", hash.finish()),
                    title,
                    artist,
                    details.and_then(|d| d.duration),
                )
            }
        };
        Some(Track {
            key: TrackKey::new(key),
            title: title.into(),
            artist: artist.into(),
            album: None,
            duration_ms: duration
                .or_else(|| self.info.and_then(|info| info.duration))
                .map(milliseconds),
        })
    }
}

#[cfg(test)]
mod tests;

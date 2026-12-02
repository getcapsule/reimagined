use super::{dock, material};
use capsule::lyrics::{Lyrics, Mode, PlaybackId, State, Track, TrackKey};
use iced::{
    Element, Length, Task,
    widget::{
        column, container, pick_list, rich_text, row, scrollable, space::horizontal, span, text,
    },
};
use std::{sync::Arc, time::Duration};

mod engine;
mod motion;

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
    error: Option<String>,
    offset_ms: i64,
    active_index: Option<usize>,
    position_ms: u64,
    follow: bool,
    refresh: bool,
    scrolling: motion::Follow,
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
            error: None,
            offset_ms: 0,
            active_index: None,
            position_ms: 0,
            follow: true,
            refresh: false,
            scrolling: motion::Follow::default(),
        }
    }
}

impl Pane {
    pub(super) fn visible(&self) -> bool {
        self.open
    }
    pub(super) fn animates_lines(&self) -> bool {
        self.open
            && matches!(&self.receiver_state, Some(State::Ready {result, ..}) if matches!(result.document.lyrics, Lyrics::Synced(_)))
    }
    pub(super) fn is_scrolling(&self) -> bool {
        self.open && self.follow && self.scrolling.moving()
    }
    pub(super) fn show(&mut self) -> Task<Msg> {
        self.open = true;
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
        self.receiver_state = None;
        self.active_index = None;
        Task::none()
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
                if follow {
                    self.active_index = None;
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
            self.scrolling = motion::Follow::default();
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
            self.active_index = active;
            if self.follow
                && let Some(index) = active
                && let Some(State::Ready { result, .. }) = &self.receiver_state
                && let Lyrics::Synced(lyrics) = &result.document.lyrics
            {
                self.scrolling.retarget(
                    index.saturating_sub(2) as f32
                        / lyrics.lines().len().saturating_sub(1).max(1) as f32,
                    std::time::Instant::now(),
                );
            }
        }
        if self.follow
            && let Some(y) = self.scrolling.sample(std::time::Instant::now())
        {
            return iced::widget::operation::snap_to(
                "lyrics-lines",
                scrollable::RelativeOffset { x: 0., y },
            );
        }
        if reset_scroll {
            return iced::widget::operation::snap_to(
                "lyrics-lines",
                scrollable::RelativeOffset { x: 0., y: 0. },
            );
        }
        Task::none()
    }

    pub(super) fn view(&self, width: f32) -> Element<'_, super::Message> {
        let compact = width < 600.;
        let inset = if compact { 16 } else { 36 };
        let size = if compact { 27 } else { 34 };
        let source = pick_list(
            self.choices.as_slice(),
            Some(self.choice.clone()),
            |choice| super::Message::Lyrics(Msg::Source(choice)),
        )
        .width(140)
        .text_size(12)
        .padding([7, 10])
        .style(material::select)
        .menu_style(material::select_menu);
        let mut tools = row![
            text("Lyrics").size(14).color(material::SECONDARY),
            horizontal(),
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
        .spacing(10)
        .align_y(iced::Alignment::Center);
        if matches!(&self.receiver_state, Some(State::Ready { result, .. }) if matches!(result.document.lyrics, Lyrics::Synced(_)))
        {
            tools = tools.push(
                material::button(if self.follow { "Following" } else { "Follow" })
                    .padding([6, 10])
                    .style(if self.follow {
                        material::secondary_button
                    } else {
                        material::text_button
                    })
                    .on_press(super::Message::Lyrics(Msg::Follow(!self.follow))),
            );
        }
        let mut content = column![tools].spacing(12).width(Length::Fill);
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
        let (body, credit): (Element<'_, super::Message>, Option<String>) = match &self
            .receiver_state
        {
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
                            .fold(column![].spacing(22).width(Length::Fill), |lines, line| {
                                let next = lyrics
                                    .lines()
                                    .get(
                                        lyrics
                                            .lines()
                                            .partition_point(|next| next.at_ms <= line.at_ms),
                                    )
                                    .map(|line| line.at_ms);
                                let line_amount = motion::line(position, line.at_ms, next);
                                if !line.words.is_empty() {
                                    let words = line
                                        .words
                                        .iter()
                                        .map(|word| {
                                            let amount =
                                                line_amount * word_highlight(position, word.at_ms);
                                            span::<(), iced::Font>(word.text.as_str()).color(
                                                iced::Color {
                                                    a: quiet.a + (1. - quiet.a) * amount,
                                                    ..material::TEXT
                                                },
                                            )
                                        })
                                        .collect::<Vec<_>>();
                                    return lines.push(
                                        rich_text(words)
                                            .size(size)
                                            .font(material::HEADING)
                                            .line_height(1.25)
                                            .width(Length::Fill),
                                    );
                                }
                                lines.push(
                                    text(if line.text.is_empty() {
                                        " "
                                    } else {
                                        &line.text
                                    })
                                    .size(size)
                                    .font(material::HEADING)
                                    .line_height(1.25)
                                    .width(Length::Fill)
                                    .color(iced::Color {
                                        a: quiet.a + (1. - quiet.a) * line_amount,
                                        ..material::TEXT
                                    }),
                                )
                            })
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
        let lyrics = scrollable(
            container(lines)
                .padding(
                    iced::Padding::default()
                        .top(if compact { 30 } else { 52 })
                        .bottom(160)
                        .right(8),
                )
                .width(Length::Fill),
        )
        .id("lyrics-lines")
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new().width(3).scroller_width(3),
        ))
        .style(|theme, status| {
            let mut style = scrollable::default(theme, status);
            style.vertical_rail.background = None;
            style.vertical_rail.border.width = 0.;
            style.vertical_rail.scroller.background =
                iced::Color::from_rgba(1., 1., 1., 0.15).into();
            style
        });
        container(content.push(lyrics).height(Length::Fill))
            .padding(iced::Padding::default().top(24).left(inset).right(inset))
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
        if self.screen != super::Screen::Lyrics {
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

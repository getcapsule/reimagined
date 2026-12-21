use super::{App, Message, QueueItem, artwork, context, dock, library::background, material};
use capsule::library::{Library, playlists::SavedTrack};
use iced::{
    Element, Fill, Subscription, Task,
    keyboard::{self, Key, key::Named},
    widget::{column, operation, row, scrollable, text, text_input},
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

type Hits = Arc<[(SavedTrack, String)]>;
pub(super) const INPUT: &str = "global-search-input";
const LIST: &str = "global-search-results";

#[derive(Debug, Clone)]
pub(super) enum Msg {
    Open,
    Close,
    Query(String),
    Debounced(u64),
    Scope(Scope),
    Move(bool),
    Submit,
    Play {
        revision: u64,
        index: usize,
    },
    Command(Command),
    Results(u64, Result<Hits, String>),
    Cover(
        u64,
        String,
        Result<Option<iced::widget::image::Handle>, String>,
    ),
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Command {
    Library,
    Playlists,
    OpenFiles,
    Settings,
}
impl Command {
    fn label(self) -> &'static str {
        match self {
            Self::Library => "Go to library",
            Self::Playlists => "Go to playlists",
            Self::OpenFiles => "Open files",
            Self::Settings => "Open settings",
        }
    }
    fn action(self) -> Message {
        match self {
            Self::Library => Message::ShowLibrary,
            Self::Playlists => Message::ShowPlaylists,
            Self::OpenFiles => Message::Browse,
            Self::Settings => Message::ShowSettings,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Scope {
    #[default]
    YouTube,
    Local,
}

#[derive(Default, PartialEq, Eq)]
enum Lookup {
    #[default]
    Idle,
    Searching,
    SubmitOnCompletion,
    Debouncing,
    SubmitOnDebounce,
}

#[derive(Default)]
pub(super) struct Pane {
    pub(super) open: bool,
    query: String,
    scope: Scope,
    hits: Hits,
    covers: HashMap<String, Option<iced::widget::image::Handle>>,
    selected: usize,
    revision: u64,
    lookup_state: Lookup,
    error: Option<String>,
}

pub(super) fn keys(search_active: bool) -> Subscription<Message> {
    let global = iced::event::listen_with(|event, _, _| {
        if let iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Character(key),
            modifiers,
            repeat: false,
            ..
        }) = event
            && modifiers == keyboard::Modifiers::CTRL
            && key.eq_ignore_ascii_case("k")
        {
            Some(Message::Search(Msg::Open))
        } else {
            None
        }
    });
    if !search_active {
        return global;
    }
    let navigation = iced::event::listen_with(|event, _, _| {
        let iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(key),
            ..
        }) = event
        else {
            return None;
        };
        Some(Message::Search(match key {
            Named::Escape => Msg::Close,
            Named::ArrowDown => Msg::Move(true),
            Named::ArrowUp => Msg::Move(false),
            _ => return None,
        }))
    });
    Subscription::batch([global, navigation])
}

fn hit_key(track: &SavedTrack) -> Option<String> {
    match track {
        SavedTrack::YouTube(track) => Some(format!("y:{}", track.id.as_str())),
        SavedTrack::File(track) => Some(format!("f:{}", track.path.to_string_lossy())),
        SavedTrack::Imported(track) => Some(format!(
            "i:{}:{}",
            track.origin.platform.as_str(),
            track.origin.external_id
        )),
        SavedTrack::StereoCheck => None,
    }
}

fn hit_artist(track: &SavedTrack) -> &str {
    match track {
        SavedTrack::File(track) => track.artist.as_str(),
        SavedTrack::YouTube(track) => track.artist.as_str(),
        SavedTrack::Imported(track) => track.metadata.artists.first().map_or("", String::as_str),
        SavedTrack::StereoCheck => "",
    }
}

fn hit_duration(track: &SavedTrack) -> Option<Duration> {
    match track {
        SavedTrack::YouTube(track) => track.duration,
        SavedTrack::Imported(track) => track.metadata.duration_ms.map(Duration::from_millis),
        SavedTrack::File(_) | SavedTrack::StereoCheck => None,
    }
}

fn format_clock(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

fn unavailable_art(side: f32) -> Element<'static, Message> {
    iced::widget::container(dock::icon!("library"))
        .center(side)
        .style(|_| iced::widget::container::Style {
            background: Some(material::glaze(0.10, 0.04)),
            border: iced::Border {
                radius: 8.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

impl Pane {
    fn load_covers(&mut self) -> Task<Message> {
        let revision = self.revision;
        let client = Arc::new(artwork::CoverClient);
        let slots = Arc::new(tokio::sync::Semaphore::new(4));
        let mut keys = HashSet::new();
        let mut tasks = Vec::new();
        for (track, _) in self.hits.iter() {
            let Some(key) = hit_key(track) else {
                continue;
            };
            if !keys.insert(key.clone()) {
                continue;
            }
            let track = track.clone();
            let client = Arc::clone(&client);
            let slots = Arc::clone(&slots);
            tasks.push(Task::perform(
                async move {
                    let _permit = slots.acquire_owned().await.ok();
                    let result = tokio::task::spawn_blocking(move || match track {
                        SavedTrack::YouTube(track) => artwork::youtube_cover(&client, &track, 96),
                        SavedTrack::File(track) => Ok(artwork::image_file(&track.path, 96)),
                        SavedTrack::Imported(track) => {
                            if let Some(url) = track.metadata.artwork_url.as_deref() {
                                artwork::remote_cover(&client, url, 96)
                            } else {
                                Ok(None)
                            }
                        }
                        SavedTrack::StereoCheck => Ok(None),
                    })
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|result| result);
                    (key, result)
                },
                move |(key, result)| Message::Search(Msg::Cover(revision, key, result)),
            ));
        }
        Task::batch(tasks)
    }

    fn lookup(
        &mut self,
        db: Option<&Library>,
        youtube: Arc<capsule::providers::youtube::Youtube>,
    ) -> Task<Message> {
        if self.lookup_state != Lookup::Idle || self.query.trim().is_empty() {
            return Task::none();
        }
        self.lookup_state = Lookup::Searching;
        let db = db.cloned();
        let query = self.query.clone();
        let revision = self.revision;
        let scope = self.scope;
        Task::perform(
            async move {
                match scope {
                    Scope::YouTube => youtube
                        .search_music(&query, 15)
                        .await
                        .map(|tracks| {
                            Arc::from(
                                tracks
                                    .into_iter()
                                    .map(|t| {
                                        let album = t.album.clone().unwrap_or_default();
                                        (SavedTrack::YouTube(t), album)
                                    })
                                    .collect::<Vec<_>>(),
                            )
                        })
                        .map_err(|e| e.to_string()),
                    Scope::Local => {
                        background(move || {
                            let db = match db {
                                Some(db) => db,
                                None => Library::local()?,
                            };
                            db.search_tracks(&query).map(|tracks| {
                                Arc::from(
                                    tracks
                                        .into_iter()
                                        .map(|(t, a)| (SavedTrack::File(t), a))
                                        .collect::<Vec<_>>(),
                                )
                            })
                        })
                        .await
                    }
                }
            },
            move |result| Message::Search(Msg::Results(revision, result)),
        )
    }

    fn commands(&self) -> impl Iterator<Item = Command> {
        let term = self.query.trim().to_lowercase();
        [
            Command::Library,
            Command::Playlists,
            Command::OpenFiles,
            Command::Settings,
        ]
        .into_iter()
        .filter(move |cmd| cmd.label().to_lowercase().contains(&term))
    }

    pub(super) fn view(
        &self,
        height: f32,
        appearance: material::Appearance,
    ) -> Element<'_, Message> {
        use iced::{
            Alignment, Border, Color,
            widget::{container, rule::horizontal},
        };
        let input = text_input("Search music or run a command", &self.query)
            .id(INPUT)
            .on_input(|s| Message::Search(Msg::Query(s)))
            .on_submit(Message::Search(Msg::Submit))
            .size(16)
            .padding([9, 3])
            .style(material::search_field);
        let header = row![
            dock::icon!("search"),
            input,
            super::material::button(text("esc").size(11))
                .style(dock::soft_button)
                .on_press(Message::Search(Msg::Close))
        ]
        .align_y(Alignment::Center)
        .spacing(9);
        let sources = row![
            super::material::button("YouTube Music")
                .style(if self.scope == Scope::YouTube {
                    dock::soft_button
                } else {
                    super::material::text_button
                })
                .on_press(Message::Search(Msg::Scope(Scope::YouTube))),
            super::material::button("Local library")
                .style(if self.scope == Scope::Local {
                    dock::soft_button
                } else {
                    super::material::text_button
                })
                .on_press(Message::Search(Msg::Scope(Scope::Local)))
        ]
        .spacing(3);
        let sources = container(sources).padding(3).style(|_| container::Style {
            background: Some(material::glaze(0.055, 0.02)),
            border: Border {
                radius: 10.into(),
                width: 1.,
                color: Color::from_rgba(1., 1., 1., 0.10),
            },
            ..Default::default()
        });
        let mut page = column![header, sources, horizontal(1)].spacing(7);
        let mut rows = column![].spacing(2);
        let commands: Vec<_> = self.commands().collect();
        if let Some(error) = &self.error {
            page = page.push(text(error));
        } else if !self.query.trim().is_empty()
            && self.hits.is_empty()
            && self.lookup_state != Lookup::Idle
        {
            rows = rows.push(super::skeleton::rows(5, false));
        } else if !self.query.trim().is_empty() && self.hits.is_empty() && commands.is_empty() {
            page = page.push(text("No matching tracks.").size(13));
        } else if !self.hits.is_empty() {
            rows = rows.push(
                text("Tracks")
                    .size(11)
                    .color(Color::from_rgb8(176, 176, 183)),
            );
            for (i, (track, album)) in self.hits.iter().enumerate() {
                let key = hit_key(track);
                let art: Element<'_, Message> =
                    match key.as_deref().and_then(|key| self.covers.get(key)) {
                        Some(Some(handle)) => iced::widget::image(handle.clone())
                            .width(42)
                            .height(42)
                            .content_fit(iced::ContentFit::Cover)
                            .border_radius(8)
                            .into(),
                        Some(None) => unavailable_art(42.),
                        None if key.is_some() => super::skeleton::block(42., 42.),
                        None => unavailable_art(42.),
                    };
                let artist = hit_artist(track);
                let album = album.trim();
                let source = if album.is_empty() {
                    match track {
                        SavedTrack::File(_) => "Local library",
                        SavedTrack::YouTube(_) => "YouTube Music",
                        SavedTrack::Imported(_) => "Imported",
                        SavedTrack::StereoCheck => "",
                    }
                } else {
                    album
                };
                let label = if artist.is_empty() {
                    source.to_owned()
                } else {
                    format!("{artist} \u{b7} {source}")
                };
                let mut content = row![
                    art,
                    iced::widget::container(
                        column![
                            text(track.title())
                                .size(14)
                                .font(material::HEADING)
                                .wrapping(iced::widget::text::Wrapping::None),
                            text(label)
                                .size(12)
                                .color(material::SECONDARY)
                                .wrapping(iced::widget::text::Wrapping::None),
                        ]
                        .spacing(2)
                    )
                    .width(Fill)
                    .clip(true),
                ]
                .spacing(9)
                .align_y(iced::Alignment::Center);
                if let Some(duration) = hit_duration(track) {
                    content = content.push(
                        text(format_clock(duration))
                            .size(11)
                            .font(material::CLOCK)
                            .color(material::SECONDARY),
                    );
                }
                let item = super::material::button(content)
                    .width(Fill)
                    .padding([6, 7])
                    .style(if self.selected == i {
                        dock::soft_button
                    } else {
                        super::material::text_button
                    })
                    .on_press(Message::Search(Msg::Play {
                        revision: self.revision,
                        index: i,
                    }));
                let item = row![
                    item,
                    dock::queue_button(move || track.clone()),
                    dock::save_button(move || track.clone())
                ]
                .spacing(4)
                .align_y(iced::Alignment::Center);
                rows = rows.push(context::row(item, move |point| {
                    Message::TrackMenu(track.clone(), point)
                }));
            }
        }
        if !commands.is_empty() {
            rows = rows.push(
                text("Commands")
                    .size(11)
                    .color(Color::from_rgb8(176, 176, 183)),
            );
            for (i, command) in commands.into_iter().enumerate() {
                let icon = match command {
                    Command::Library => dock::icon!("library"),
                    Command::Playlists => dock::icon!("playlist-add"),
                    Command::OpenFiles => dock::icon!("folder"),
                    Command::Settings => dock::icon!("settings"),
                };
                rows = rows.push(
                    super::material::button(
                        row![
                            icon,
                            text(command.label())
                                .size(14)
                                .color(Color::from_rgb8(233, 233, 236))
                        ]
                        .align_y(Alignment::Center)
                        .spacing(9),
                    )
                    .padding([6, 8])
                    .width(Fill)
                    .style(if self.selected == self.hits.len() + i {
                        dock::soft_button
                    } else {
                        super::material::text_button
                    })
                    .on_press(Message::Search(Msg::Command(command))),
                );
            }
        }
        page = page.push(
            container(material::scrollable(rows).id(LIST))
                .max_height((height * 0.55).clamp(95., 330.)),
        );
        container(material::floating(appearance, page, 12, Fill, iced::Shrink))
            .width(Fill)
            .max_width(520)
            .into()
    }
}

impl App {
    pub(super) fn search_action(&mut self, msg: Msg) -> Task<Message> {
        let active = self.search.open;
        match msg {
            Msg::Open => {
                if !active {
                    self.search.query.clear();
                    self.search.hits = Arc::default();
                    self.search.covers.clear();
                    self.search.selected = 0;
                    if self.search.lookup_state == Lookup::SubmitOnCompletion {
                        self.search.lookup_state = Lookup::Searching;
                    }
                    self.search.error = None;
                    self.search.revision += 1;
                }
                self.menu = None;
                self.search.open = !active;
                if active {
                    return Task::none();
                }
                return operation::focus(INPUT);
            }
            Msg::Results(revision, result) => {
                let submit =
                    std::mem::take(&mut self.search.lookup_state) == Lookup::SubmitOnCompletion;
                if !active {
                    return Task::none();
                }
                if revision != self.search.revision {
                    let task = self
                        .search
                        .lookup(self.library.database(), self.youtube.clone());
                    if submit && self.search.lookup_state == Lookup::Searching {
                        self.search.lookup_state = Lookup::SubmitOnCompletion;
                    }
                    return task;
                }
                let covers = match result {
                    Ok(hits) => {
                        self.search.hits = hits;
                        self.search.covers.clear();
                        self.search.load_covers()
                    }
                    Err(e) => {
                        self.search.hits = Arc::default();
                        self.search.covers.clear();
                        self.search.error = Some(e);
                        Task::none()
                    }
                };
                if submit {
                    return Task::batch([covers, self.search_action(Msg::Submit)]);
                }
                return covers;
            }
            Msg::Cover(revision, key, result) => {
                if revision == self.search.revision {
                    self.search.covers.insert(key, result.ok().flatten());
                }
            }
            _ if !active => {}
            Msg::Close => self.search.open = false,
            Msg::Scope(scope) => {
                self.search.scope = scope;
                return self.search_action(Msg::Query(self.search.query.clone()));
            }
            Msg::Debounced(revision) => {
                if revision == self.search.revision
                    && matches!(
                        self.search.lookup_state,
                        Lookup::Debouncing | Lookup::SubmitOnDebounce
                    )
                {
                    let submit = self.search.lookup_state == Lookup::SubmitOnDebounce;
                    self.search.lookup_state = Lookup::Idle;
                    let task = self
                        .search
                        .lookup(self.library.database(), self.youtube.clone());
                    if submit && self.search.lookup_state == Lookup::Searching {
                        self.search.lookup_state = Lookup::SubmitOnCompletion;
                    }
                    return task;
                }
            }
            Msg::Query(query) => {
                self.search.query = query;
                self.search.revision += 1;
                self.search.selected = 0;
                self.search.error = None;
                self.search.hits = Arc::default();
                self.search.covers.clear();
                self.search.lookup_state = match self.search.lookup_state {
                    Lookup::Searching | Lookup::SubmitOnCompletion => Lookup::Searching,
                    _ => Lookup::Debouncing,
                };
                let revision = self.search.revision;
                return Task::perform(
                    async move {
                        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                        revision
                    },
                    |revision| Message::Search(Msg::Debounced(revision)),
                );
            }
            Msg::Move(down) => {
                let Some(last) =
                    (self.search.hits.len() + self.search.commands().count()).checked_sub(1)
                else {
                    return Task::none();
                };
                self.search.selected = if down {
                    (self.search.selected + 1).min(last)
                } else {
                    self.search.selected.saturating_sub(1)
                };
                return operation::snap_to(
                    LIST,
                    scrollable::RelativeOffset {
                        x: 0.,
                        y: self.search.selected as f32 / last.max(1) as f32,
                    },
                );
            }
            Msg::Command(command) => {
                self.search.open = false;
                return self.handle(command.action());
            }
            Msg::Submit => {
                if self.search.selected < self.search.hits.len() {
                    return self.search_action(Msg::Play {
                        revision: self.search.revision,
                        index: self.search.selected,
                    });
                }
                let command = self
                    .search
                    .commands()
                    .nth(self.search.selected.saturating_sub(self.search.hits.len()));
                if (self.search.lookup_state == Lookup::Idle || self.search.query.trim().is_empty())
                    && let Some(command) = command
                {
                    return self.search_action(Msg::Command(command));
                }
                if !self.search.query.trim().is_empty() {
                    self.search.lookup_state = match self.search.lookup_state {
                        Lookup::Searching => Lookup::SubmitOnCompletion,
                        Lookup::Debouncing => Lookup::SubmitOnDebounce,
                        Lookup::SubmitOnCompletion => Lookup::SubmitOnCompletion,
                        Lookup::SubmitOnDebounce => Lookup::SubmitOnDebounce,
                        Lookup::Idle => Lookup::Idle,
                    };
                }
            }
            Msg::Play { revision, index } => {
                if revision == self.search.revision
                    && let Some((track, _)) = self.search.hits.get(index)
                {
                    self.search.open = false;
                    self.load([QueueItem::from_saved(track)]);
                }
            }
        }
        Task::none()
    }
}

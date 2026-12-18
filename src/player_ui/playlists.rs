use super::library::background;
use capsule::library::{
    LibraryError,
    playlists::{Contents, Edit, Playlist, PlaylistId, SavedTrack, Store},
};
use iced::widget::image::Handle;
use iced::{
    Alignment, Element, Length, Task,
    widget::{column, row, space::horizontal as horizontal_space, text, text_input},
};
use std::{collections::HashMap, sync::Arc};
mod import;

#[derive(Default)]
pub(super) enum Mode {
    #[default]
    Browse,
    SaveQueue(Arc<[SavedTrack]>),
    AddTrack(SavedTrack),
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::StreamExt;

    async fn drive(pane: &mut Pane, task: Task<Msg>) {
        let mut pending = vec![task];
        while let Some(task) = pending.pop() {
            if let Some(mut stream) = iced_runtime::task::into_stream(task) {
                while let Some(iced_runtime::Action::Output(msg)) = stream.next().await {
                    pending.push(pane.update(msg));
                }
            }
        }
    }

    #[tokio::test]
    async fn failed_cover_is_optional_and_does_not_replace_playlist_errors() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        let contents = Arc::new(store.create("Evening", &[SavedTrack::StereoCheck])?);
        let mut pane = Pane {
            contents: Some(contents.clone()),
            ..Default::default()
        };
        let key = super::super::artwork::Key::Remote("spotify:song".into());
        for existing in ["", "Could not save playlist"] {
            pane.error = existing.into();
            let _ = pane.update(Msg::Cover(contents.clone(), key.clone(), Err("error sending request for url (https://image-cdn-fa.spotifycdn.com/image/cover)".into())));
            assert_eq!(pane.error, existing);
            assert!(matches!(pane.covers.get(&key), Some(None)));
            assert_eq!(pane.contents().unwrap().entries.len(), 1);
        }
        Ok(())
    }

    #[tokio::test]
    async fn import_preview_saves_every_occurrence_and_keeps_preview_on_duplicate_name()
    -> anyhow::Result<()> {
        use capsule::imports::{
            ImportedCollection,
            model::{ImportedTrack, Metadata, Origin, Platform},
            urls::ContentKind,
        };
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        let track = ImportedTrack {
            origin: Origin {
                platform: Platform::Spotify,
                external_id: "original-song".into(),
                url: None,
            },
            metadata: Metadata {
                title: "Somewhere, Tonight".into(),
                artists: vec!["Evening Echoes".into()],
                album: Some("Night Drive".into()),
                duration_ms: Some(200000),
                artwork_url: None,
                isrc: None,
                explicit: None,
            },
        };
        let mut pane = Pane::default();
        let _ = pane.update(Msg::Listed(Ok((store.clone(), Vec::new()))));
        let _ = pane.update(Msg::Import(import::Msg::Open));
        pane.importer.name = "Night drive".into();
        pane.importer.preview = Some(Arc::new(ImportedCollection {
            source_url: "https://open.spotify.com/playlist/mix".into(),
            provider: Platform::Spotify,
            kind: ContentKind::Playlist,
            title: "Night drive".into(),
            artwork_url: None,
            tracks: vec![track.clone(), track],
            warnings: Vec::new(),
        }));
        let task = pane.update(Msg::Import(import::Msg::Save));
        drive(&mut pane, task).await;
        assert_eq!(pane.contents().unwrap().entries.len(), 2);
        assert!(!pane.importer.open);
        assert!(matches!(
            pane.contents().unwrap().entries[0].track,
            SavedTrack::Imported(_)
        ));
        let _ = pane.update(Msg::Import(import::Msg::Open));
        let task = pane.update(Msg::Import(import::Msg::Save));
        drive(&mut pane, task).await;
        assert!(pane.importer.open && pane.importer.preview.is_some() && !pane.error.is_empty());
        assert_eq!(store.list()?.len(), 1);
        if let Some(path) = std::env::var_os("CAPSULE_UI_PREVIEW") {
            use iced_runtime::{
                UserInterface,
                core::{mouse, renderer::Headless},
            };
            let mut app = crate::player_ui::App::new(
                iced::Theme::Dark,
                capsule::audio::Player::new()?,
                std::iter::empty(),
                vec![capsule::audio::OutputDevice::System],
            );
            let _ = pane.update(Msg::Import(import::Msg::Close));
            let task = pane.update(Msg::List);
            drive(&mut pane, task).await;
            app.playlists = pane;
            app.screen = crate::player_ui::Screen::Playlists;
            match std::env::var("CAPSULE_UI_PREVIEW_SCREEN").as_deref() {
                Ok("settings") => app.screen = crate::player_ui::Screen::Settings,
                Ok("audio") => app.screen = crate::player_ui::Screen::Audio,
                _ => {}
            }
            iced::advanced::graphics::text::font_system()
                .write()
                .map_err(|_| anyhow::anyhow!("Font system unavailable"))?
                .load_font(std::borrow::Cow::Borrowed(include_bytes!(
                    "../../assets/fonts/Manrope.ttf"
                )));
            let mut renderer = iced::Renderer::new(
                super::super::material::TYPE,
                iced::Pixels(13.),
                Some("tiny-skia"),
            )
            .await
            .ok_or_else(|| anyhow::anyhow!("No preview renderer"))?;
            let mut ui = UserInterface::build(
                app.view(),
                app.window_size,
                Default::default(),
                &mut renderer,
            );
            let _ = ui.update(
                &[iced::Event::Window(iced::window::Event::RedrawRequested(
                    std::time::Instant::now(),
                ))],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut iced_runtime::core::clipboard::Null,
                &mut Vec::new(),
            );
            ui.draw(
                &mut renderer,
                &app.theme,
                &iced::advanced::renderer::Style {
                    text_color: super::super::material::TEXT,
                },
                mouse::Cursor::Unavailable,
            );
            let size = iced::Size::new(app.window_size.width as u32, app.window_size.height as u32);
            let pixels = renderer.screenshot(size, 1., iced::Color::BLACK);
            drop(ui);
            ::image::RgbaImage::from_raw(size.width, size.height, pixels)
                .ok_or_else(|| anyhow::anyhow!("Invalid preview pixels"))?
                .save(path)?;
        }
        Ok(())
    }

    #[test]
    fn picker_adds_once_and_keeps_confirmation_without_loading_artwork() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        let list = store.create("Evening", &[])?;
        let mut pane = Pane {
            mode: Mode::AddTrack(SavedTrack::StereoCheck),
            ..Default::default()
        };
        let _ = pane.update(Msg::Listed(Ok((store.clone(), store.list()?))));
        let task = pane.update(Msg::Select(list.playlist.id));
        assert!(pane.busy());
        let duplicate = pane.update(Msg::Select(list.playlist.id));
        let runtime = tokio::runtime::Builder::new_current_thread().build()?;
        runtime.block_on(drive(&mut pane, duplicate));
        runtime.block_on(drive(&mut pane, task));
        assert!(!pane.busy());
        assert_eq!(pane.contents().unwrap().playlist.name, "Evening");
        assert_eq!(
            Store::open(dir.path())?
                .contents(list.playlist.id)?
                .entries
                .len(),
            1
        );
        assert!(pane.covers.is_empty());
        Ok(())
    }

    #[test]
    fn picker_preserves_track_after_create_error_and_can_create_another_playlist()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        store.create("Evening", &[])?;
        let mut pane = Pane {
            mode: Mode::AddTrack(SavedTrack::StereoCheck),
            ..Default::default()
        };
        let _ = pane.update(Msg::Listed(Ok((store.clone(), store.list()?))));
        let runtime = tokio::runtime::Builder::new_current_thread().build()?;
        let _ = pane.update(Msg::Name("evening".into()));
        let task = pane.update(Msg::Create);
        runtime.block_on(drive(&mut pane, task));
        assert!(!pane.error.is_empty());
        assert!(pane.contents().is_none());
        let _ = pane.update(Msg::Name("Morning".into()));
        let task = pane.update(Msg::Create);
        runtime.block_on(drive(&mut pane, task));
        assert!(pane.error.is_empty());
        let saved = pane.contents().unwrap();
        assert_eq!(saved.playlist.name, "Morning");
        assert_eq!(store.contents(saved.playlist.id)?.entries.len(), 1);
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub(super) enum Msg {
    Import(import::Msg),
    New,
    Listed(Result<(Store, Vec<Playlist>), String>),
    List,
    Retry,
    Name(String),
    Filter(String),
    Create,
    Select(PlaylistId),
    TrackMenu(usize, iced::Point),
    SaveTrack(usize),
    Edit(Edit),
    Loaded(Result<Arc<Contents>, String>),
    Play(usize),
    Cover(
        Arc<Contents>,
        super::artwork::Key,
        Result<Option<Handle>, String>,
    ),
}

#[derive(Default)]
pub(super) struct Pane {
    db: Option<Store>,
    lists: Vec<Playlist>,
    contents: Option<Arc<Contents>>,
    covers: HashMap<super::artwork::Key, Option<Handle>>,
    mode: Mode,
    name: String,
    filter: String,
    error: String,
    busy: bool,
    importer: import::Pane,
    creating: bool,
}

impl Pane {
    pub(super) fn saving(&self) -> bool {
        self.busy && self.db.is_some()
    }
    pub(super) fn busy(&self) -> bool {
        self.busy
    }
    pub(super) fn contents(&self) -> Option<&Contents> {
        self.contents.as_deref()
    }

    pub(super) fn open(&mut self, mode: Mode) -> Task<Msg> {
        self.mode = mode;
        self.name.clear();
        self.contents = None;
        self.covers.clear();
        self.list()
    }

    fn list(&mut self) -> Task<Msg> {
        self.busy = true;
        self.error.clear();
        let db = self.db.clone();
        Task::perform(
            background(move || {
                let db = match db {
                    Some(db) => db,
                    None => Store::local()?,
                };
                let lists = db.list()?;
                Ok((db, lists))
            }),
            Msg::Listed,
        )
    }

    fn load(
        &mut self,
        job: impl FnOnce(Store) -> Result<Contents, LibraryError> + Send + 'static,
    ) -> Task<Msg> {
        let Some(db) = self.db.clone() else {
            return Task::none();
        };
        self.busy = true;
        self.error.clear();
        Task::perform(background(move || job(db).map(Arc::new)), Msg::Loaded)
    }

    pub(super) fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::New => self.creating = !self.creating,
            Msg::Import(import::Msg::Save)
                if !self.busy && self.importer.open && matches!(self.mode, Mode::Browse) =>
            {
                if let Some(preview) = &self.importer.preview {
                    let tracks = preview
                        .tracks
                        .iter()
                        .cloned()
                        .map(SavedTrack::Imported)
                        .collect::<Vec<_>>();
                    let name = self.importer.name.clone();
                    self.importer.saving = true;
                    return self.load(move |db| db.create(&name, &tracks));
                }
            }
            Msg::Import(import::Msg::Save) => {}
            Msg::Import(_) if self.busy => {}
            Msg::Import(msg) => return self.importer.update(msg).map(Msg::Import),
            Msg::Listed(result) => {
                self.busy = false;
                match result {
                    Ok((db, lists)) => {
                        self.db = Some(db);
                        self.lists = lists;
                    }
                    Err(e) => self.error = e,
                }
            }
            Msg::Loaded(result) => {
                let importing = std::mem::take(&mut self.importer.saving);
                if importing && result.is_ok() {
                    self.importer.open = false;
                }
                self.busy = false;
                match result {
                    Ok(contents) => {
                        if matches!(self.mode, Mode::AddTrack(_)) {
                            self.contents = Some(contents);
                            return Task::none();
                        }
                        self.contents = Some(contents.clone());
                        self.mode = Mode::Browse;
                        self.name.clear();
                        let jobs: HashMap<_, _> = contents
                            .entries
                            .iter()
                            .take(80)
                            .filter_map(|entry| match &entry.track {
                                SavedTrack::File(track) => Some((
                                    super::artwork::Key::File(track.path.clone()),
                                    (None, None),
                                )),
                                SavedTrack::YouTube(track) => Some((
                                    super::artwork::Key::YouTube(track.id.clone()),
                                    (track.thumbnail.clone(), None),
                                )),
                                SavedTrack::StereoCheck => None,
                                SavedTrack::Imported(track) => Some((
                                    super::artwork::Key::Remote(format!(
                                        "{}:{}",
                                        track.origin.platform.as_str(),
                                        track.origin.external_id
                                    )),
                                    (None, Some(track.clone())),
                                )),
                            })
                            .collect();
                        self.covers.retain(|key, _| jobs.contains_key(key));
                        let client = Arc::new(super::artwork::CoverClient::default());
                        let slots = Arc::new(tokio::sync::Semaphore::new(4));
                        let cancel = capsule::imports::Cancellation::default();
                        let tasks = jobs
                            .into_iter()
                            .filter(|(key, _)| !self.covers.contains_key(key))
                            .map(|(key, (url, imported))| {
                                let contents = contents.clone();
                                let client = Arc::clone(&client);
                                let slots = slots.clone();
                                let cancel = cancel.clone();
                                Task::perform(
                                    async move {
                                        let job_key = key.clone();
                                        let cover = match slots.acquire_owned().await {
                                            Ok(_permit) => {
                                                let url = match imported {
                                                    Some(track) => {
                                                        capsule::imports::artwork_url(
                                                            &track, &cancel,
                                                        )
                                                        .await
                                                    }
                                                    None => Ok(url),
                                                };
                                                tokio::task::spawn_blocking(move || match job_key {
                                                    super::artwork::Key::File(path) => {
                                                        Ok(super::artwork::cover(&path, 64))
                                                    }
                                                    super::artwork::Key::YouTube(_)
                                                    | super::artwork::Key::Remote(_) => url?
                                                        .as_deref()
                                                        .map(|url| {
                                                            super::artwork::remote_cover(
                                                                &client, url, 64,
                                                            )
                                                        })
                                                        .transpose()
                                                        .map(Option::flatten),
                                                })
                                                .await
                                                .map_err(|e| e.to_string())
                                                .and_then(|r| r)
                                            }
                                            Err(e) => Err(e.to_string()),
                                        };
                                        (contents, key, cover)
                                    },
                                    |(contents, key, cover)| Msg::Cover(contents, key, cover),
                                )
                            })
                            .collect::<Vec<_>>();
                        return Task::batch(tasks);
                    }
                    Err(e) => self.error = e,
                }
            }
            Msg::Cover(contents, key, cover) => {
                if self
                    .contents
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &contents))
                {
                    match cover {
                        Ok(cover) => {
                            self.covers.insert(key, cover);
                        }
                        Err(_) => {
                            self.covers.insert(key, None);
                        }
                    }
                }
            }
            _ if self.busy => {}
            Msg::Retry => return self.list(),
            Msg::List => return self.open(Mode::Browse),
            Msg::Name(s) => self.name = s,
            Msg::Filter(s) => self.filter = s,
            Msg::Create => {
                let tracks = match &self.mode {
                    Mode::SaveQueue(items) => Arc::clone(items),
                    Mode::AddTrack(track) => Arc::from([track.clone()]),
                    Mode::Browse => Arc::from([]),
                };
                let name = self.name.clone();
                return self.load(move |db| db.create(&name, &tracks));
            }
            Msg::Select(id) => {
                if let Mode::AddTrack(track) = &self.mode {
                    let track = track.clone();
                    return self.load(move |db| db.add(id, &track));
                }
                return self.load(move |db| db.contents(id));
            }
            Msg::Edit(edit) => {
                if let Some(contents) = &self.contents {
                    let id = contents.playlist.id;
                    return self.load(move |db| db.edit(id, edit));
                }
            }
            Msg::TrackMenu(..) | Msg::SaveTrack(_) | Msg::Play(_) => {}
        }
        Task::none()
    }

    pub(super) fn view<'a>(&'a self, fallback: &'a Handle) -> Element<'a, Msg> {
        if self.importer.open && matches!(self.mode, Mode::Browse) {
            return column![
                text(&self.error).size(13),
                self.importer.view().map(Msg::Import)
            ]
            .spacing(10)
            .height(Length::Fill)
            .into();
        }
        let ready = !self.busy;
        let mut col = column![].spacing(9);
        if !self.error.is_empty() {
            col = col.push(text(&self.error));
        }
        if let Some(contents) = &self.contents {
            col = col
                .push(
                    super::material::button("All playlists")
                        .style(super::material::text_button)
                        .on_press_maybe(ready.then_some(Msg::List)),
                )
                .push(
                    row![
                        iced::widget::container(
                            super::dock::icon!("playlists").width(30).height(30)
                        )
                        .center(72)
                        .style(|_| iced::widget::container::Style {
                            background: Some(super::material::glaze(0.14, 0.04)),
                            border: iced::Border {
                                radius: 12.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                        column![
                            text(&contents.playlist.name)
                                .size(28)
                                .font(super::material::HEADING),
                            text(format!("{} tracks", contents.entries.len()))
                                .size(13)
                                .color(super::material::SECONDARY)
                        ]
                        .spacing(7),
                        horizontal_space(),
                        super::dock::control(
                            super::dock::icon!("play"),
                            "Play playlist",
                            (ready && !contents.entries.is_empty()).then_some(Msg::Play(0)),
                            true,
                            false
                        )
                    ]
                    .align_y(Alignment::Center)
                    .spacing(10),
                );
            if contents.entries.is_empty() {
                col = col.push(
                    text("Add songs from search or your library.")
                        .color(super::material::SECONDARY),
                );
            }
            let mut rows = column![].spacing(2);
            for (i, entry) in contents.entries.iter().enumerate() {
                let mut label = column![
                    text(entry.track.title())
                        .size(14)
                        .font(super::material::HEADING)
                        .wrapping(text::Wrapping::None)
                ]
                .spacing(2);
                let artist = match &entry.track {
                    SavedTrack::File(t) => t.artist.as_str(),
                    SavedTrack::YouTube(t) => t.artist.as_str(),
                    SavedTrack::StereoCheck => "",
                    SavedTrack::Imported(track) => {
                        track.metadata.artists.first().map_or("", String::as_str)
                    }
                };
                if !artist.is_empty() {
                    label = label.push(
                        text(artist)
                            .size(12)
                            .color(super::material::SECONDARY)
                            .wrapping(text::Wrapping::None),
                    );
                }
                let duration = match &entry.track {
                    SavedTrack::YouTube(track) => track.duration,
                    SavedTrack::Imported(track) => track
                        .metadata
                        .duration_ms
                        .map(std::time::Duration::from_millis),
                    _ => None,
                };
                let key = match &entry.track {
                    SavedTrack::File(track) => Some(super::artwork::Key::File(track.path.clone())),
                    SavedTrack::YouTube(track) => {
                        Some(super::artwork::Key::YouTube(track.id.clone()))
                    }
                    SavedTrack::StereoCheck => None,
                    SavedTrack::Imported(track) => Some(super::artwork::Key::Remote(format!(
                        "{}:{}",
                        track.origin.platform.as_str(),
                        track.origin.external_id
                    ))),
                };
                let slot = key
                    .as_ref()
                    .filter(|_| i < 80)
                    .map(|key| self.covers.get(key));
                let cover: Element<'_, Msg> = match slot {
                    Some(None) => super::skeleton::block(36., 36.),
                    loaded => iced::widget::image(
                        loaded
                            .flatten()
                            .and_then(Option::as_ref)
                            .unwrap_or(fallback),
                    )
                    .height(36)
                    .width(36)
                    .border_radius(super::material::INNER_RADIUS)
                    .into(),
                };
                let row = row![
                    cover,
                    iced::widget::container(label)
                        .width(Length::Fill)
                        .clip(true),
                    text(duration.map_or_else(|| "--:--".to_owned(), super::clock))
                        .size(11)
                        .font(super::material::CLOCK)
                        .color(super::material::SECONDARY)
                        .width(56)
                        .align_x(iced::alignment::Horizontal::Right),
                    super::dock::control(
                        super::dock::icon!("playlist-add"),
                        "Add to playlist",
                        ready.then_some(Msg::SaveTrack(i)),
                        false,
                        false,
                    )
                ]
                .align_y(Alignment::Center)
                .spacing(10)
                .padding([4, 8]);
                rows = if ready {
                    rows.push(super::context::track_row(
                        iced::widget::mouse_area(row).on_double_click(Msg::Play(i)),
                        move |p| Msg::TrackMenu(i, p),
                    ))
                } else {
                    rows.push(row)
                };
            }
            col = col.push(super::material::scrollable(rows));
        } else if self.busy {
            col = col
                .push(text("Playlists").size(23).font(super::material::HEADING))
                .push(super::skeleton::rows(6, false));
        } else if self.db.is_none() {
            col = col.push(super::material::button("Retry").on_press(Msg::Retry));
        } else {
            let action = match &self.mode {
                Mode::SaveQueue(tracks) => {
                    col = col.push(text(format!("Save queue ({} tracks)", tracks.len())).size(17));
                    "Save queue"
                }
                Mode::AddTrack(track) => {
                    col = col.push(text(format!("Add '{}' to a playlist", track.title())).size(17));
                    "Create and add"
                }
                Mode::Browse => {
                    col = col
                        .push(
                            row![
                                text("Playlists").size(23).font(super::material::HEADING),
                                horizontal_space(),
                                super::material::button("New playlist")
                                    .style(super::material::secondary_button)
                                    .on_press(Msg::New),
                                super::material::button("Import playlist")
                                    .style(super::material::primary_button)
                                    .on_press(Msg::Import(import::Msg::Open))
                            ]
                            .spacing(10)
                            .align_y(Alignment::Center),
                        )
                        .push(
                            text(format!("{} saved playlists", self.lists.len()))
                                .size(13)
                                .color(super::material::SECONDARY),
                        );
                    "Create playlist"
                }
            };
            let create = (!self.name.trim().is_empty()).then_some(Msg::Create);
            if self.creating || !matches!(self.mode, Mode::Browse) {
                col = col.push(
                    row![
                        text_input("Playlist name", &self.name)
                            .style(super::material::input)
                            .on_input(Msg::Name)
                            .on_submit_maybe(create.clone()),
                        super::material::button(action)
                            .style(super::material::secondary_button)
                            .on_press_maybe(create)
                    ]
                    .spacing(8),
                );
            }
            if !matches!(self.mode, Mode::SaveQueue(_)) {
                if self.lists.is_empty() {
                    col = col.push(
                        text("Create a playlist or bring one from another music service.")
                            .size(14)
                            .color(super::material::SECONDARY),
                    );
                }
                let mut lists = column![].spacing(4);
                for playlist in &self.lists {
                    lists = lists.push(
                        super::material::button(
                            row![
                                iced::widget::container(
                                    super::dock::icon!("playlists").width(26).height(26)
                                )
                                .center(56)
                                .style(|_| {
                                    iced::widget::container::Style {
                                        background: Some(super::material::glaze(0.14, 0.04)),
                                        border: iced::Border {
                                            radius: 10.into(),
                                            ..Default::default()
                                        },
                                        ..Default::default()
                                    }
                                }),
                                column![
                                    text(&playlist.name)
                                        .size(16)
                                        .color(super::material::TEXT)
                                        .font(super::material::HEADING),
                                    text("Playlist").size(12).color(super::material::SECONDARY)
                                ]
                                .spacing(5),
                                horizontal_space(),
                                super::dock::icon!("chevron-right")
                            ]
                            .spacing(16)
                            .align_y(Alignment::Center),
                        )
                        .style(super::material::text_button)
                        .padding([10, 12])
                        .width(Length::Fill)
                        .on_press(Msg::Select(playlist.id)),
                    );
                }
                col = col.push(super::material::scrollable(lists));
            }
        }
        iced::widget::container(col)
            .padding([16, 20])
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    pub(super) fn picker_view(
        &self,
        revision: u64,
        appearance: super::material::Appearance,
        size: iced::Size,
    ) -> Element<'_, super::Message> {
        use super::{Message, dock, material};
        let close = || {
            dock::control(
                dock::icon!("chevron-left"),
                "Close playlist picker",
                Some(Message::ClosePlaylistPicker),
                false,
                false,
            )
        };
        let header = row![
            text("Add to playlist").size(20).font(material::HEADING),
            horizontal_space(),
            close()
        ]
        .align_y(Alignment::Center);
        let mut page = column![header].spacing(12);
        if let Some(contents) = &self.contents {
            page = page
                .push(text(format!("Added to {}", contents.playlist.name)).size(15))
                .push(material::button("Done").on_press(Message::ClosePlaylistPicker));
        } else {
            if let Mode::AddTrack(track) = &self.mode {
                page = page.push(text(track.title()).size(13).color(material::SECONDARY));
            }
            let map = move |msg| Message::PlaylistPicker(revision, msg);
            if !self.error.is_empty() {
                page = page.push(text(&self.error).size(13));
            }
            if self.db.is_none() {
                page = if self.busy {
                    page.push(text("Loading playlists...").size(13))
                } else {
                    page.push(material::button("Retry").on_press(map(Msg::Retry)))
                };
            } else {
                let ready = !self.busy;
                page = page.push(
                    text_input("Find a playlist", &self.filter)
                        .id("playlist-picker-filter")
                        .style(material::input)
                        .on_input(move |s| map(Msg::Filter(s))),
                );
                let query = self.filter.trim().to_lowercase();
                let mut lists = column![].spacing(3);
                let mut count = 0;
                for playlist in self
                    .lists
                    .iter()
                    .filter(|p| p.name.to_lowercase().contains(&query))
                {
                    count += 1;
                    lists = lists.push(
                        material::button(
                            row![
                                dock::icon!("playlist-add"),
                                text(&playlist.name).size(14),
                                horizontal_space()
                            ]
                            .spacing(10)
                            .align_y(Alignment::Center),
                        )
                        .padding([9, 10])
                        .width(Length::Fill)
                        .style(material::menu_item)
                        .on_press_maybe(ready.then(|| map(Msg::Select(playlist.id)))),
                    );
                }
                if count == 0 {
                    lists = lists.push(
                        text(if self.lists.is_empty() {
                            "Create your first playlist below."
                        } else {
                            "No matching playlists."
                        })
                        .size(13)
                        .color(material::SECONDARY),
                    );
                }
                page = page.push(
                    super::material::scrollable(lists).height((size.height * 0.3).clamp(60., 240.)),
                );
                let create = (ready && !self.name.trim().is_empty()).then(|| map(Msg::Create));
                page = page.push(
                    row![
                        text_input("New playlist name", &self.name)
                            .style(material::input)
                            .on_input(move |s| map(Msg::Name(s)))
                            .on_submit_maybe(create.clone()),
                        material::button("Create and add").on_press_maybe(create)
                    ]
                    .spacing(8),
                );
                if self.busy {
                    page = page.push(text("Adding track...").size(13));
                }
            }
        }
        material::floating(
            appearance,
            page,
            18,
            (size.width - 32.).clamp(240., 440.),
            Length::Shrink,
        )
    }
}

use super::*;
use std::{thread, time::Instant};

#[test]
fn space_toggles_playback_only_when_the_event_is_unhandled() {
    use iced::{
        advanced::subscription,
        futures::{StreamExt, stream},
        keyboard::{self, Key},
    };
    let space = |status, modifiers, repeat| subscription::Event::Interaction {
        window: iced::window::Id::unique(),
        status,
        event: iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(keyboard::key::Named::Space),
            modified_key: Key::Named(keyboard::key::Named::Space),
            modifiers,
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Space),
            location: keyboard::Location::Standard,
            text: Some(" ".into()),
            repeat,
        }),
    };
    let ignored = iced::event::Status::Ignored;
    let captured = iced::event::Status::Captured;
    let recipe = subscription::into_recipes(playback_keys())
        .pop()
        .expect("space key subscription");
    let mut events = recipe.stream(
        stream::iter([
            space(captured, keyboard::Modifiers::empty(), false),
            space(ignored, keyboard::Modifiers::SHIFT, false),
            space(ignored, keyboard::Modifiers::empty(), true),
            space(ignored, keyboard::Modifiers::empty(), false),
        ])
        .boxed(),
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("test runtime");
    assert!(matches!(
        runtime.block_on(events.next()),
        Some(Message::Toggle)
    ));
    assert!(runtime.block_on(events.next()).is_none());
}

#[test]
fn dock_popups_replace_each_other_instead_of_overlapping() -> anyhow::Result<()> {
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    for _ in 0..2 {
        let _ = app.update(Message::ToggleQueue);
        assert!(app.queue_is_open());
        let _ = app.update(Message::ToggleVolume);
        assert!(app.volume_is_open());
        assert!(!app.queue_is_open());
        let _ = app.update(Message::ToggleQueue);
        assert!(app.queue_is_open());
        assert!(!app.volume_is_open());
        let _ = app.update(Message::ToggleQueue);
        assert!(!app.queue_is_open());
    }
    Ok(())
}

#[test]
fn playlist_scrollbar_stops_above_the_dock() -> anyhow::Result<()> {
    use iced_runtime::{
        UserInterface,
        core::{
            Rectangle, Vector,
            renderer::Headless,
            widget::{Id, Operation, operation::Scrollable},
        },
    };
    #[derive(Default)]
    struct Viewports(Vec<Rectangle>, bool);
    impl Operation for Viewports {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn text(&mut self, _: Option<&Id>, _: Rectangle, text: &str) {
            self.1 |= text.contains("spotifycdn.com");
        }
        fn scrollable(
            &mut self,
            _: Option<&Id>,
            bounds: Rectangle,
            content: Rectangle,
            _: Vector,
            _: &mut dyn Scrollable,
        ) {
            if content.height > bounds.height {
                self.0.push(bounds);
            }
        }
    }
    let dir = tempfile::tempdir()?;
    let store = capsule::library::playlists::Store::open(dir.path())?;
    let contents = store.create("Long playlist", &vec![SavedTrack::StereoCheck; 120])?;
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    let _ = app
        .playlists
        .update(playlists::Msg::Loaded(Ok(std::sync::Arc::new(contents))));
    app.screen = Screen::Playlists;
    app.artwork.error = Some(
        "error sending request for url (https://image-cdn-fa.spotifycdn.com/image/cover)".into(),
    );
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    for size in [WINDOW_SIZE, iced::Size::new(570., 700.)] {
        app.window_size = size;
        let mut ui = UserInterface::build(app.view(), size, Default::default(), &mut renderer);
        let mut viewports = Viewports::default();
        ui.operate(&renderer, &mut viewports);
        assert!(!viewports.1, "cover download errors stay out of the UI");
        assert!(!viewports.0.is_empty(), "long playlist has a scrollbar");
        assert!(
            viewports
                .0
                .iter()
                .all(|bounds| bounds.y + bounds.height <= size.height - dock::DOCK_INSET),
            "scrollbar stays outside the dock area: {:?}",
            viewports.0
        );
    }
    Ok(())
}

#[tokio::test]
async fn device_discovery_is_deferred_until_after_the_boot_task_is_returned() -> anyhow::Result<()>
{
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let called = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&called);
    let task = load_devices(move || {
        flag.store(true, Ordering::SeqCst);
        vec![
            OutputDevice::System,
            OutputDevice::Named("Fixture output".into()),
        ]
    });
    assert!(!called.load(Ordering::SeqCst));
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    drive(&mut app, task).await;
    assert!(called.load(Ordering::SeqCst));
    assert_eq!(app.devices.len(), 2);
    Ok(())
}

#[test]
fn playlist_picker_keeps_browsing_and_ignores_results_from_a_closed_picker() -> anyhow::Result<()> {
    use capsule::library::playlists::Store;
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path())?;
    let list = store.create("Evening", &[])?;
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    app.search.open = true;
    let _ = app.update(Message::SaveTrack(SavedTrack::StereoCheck));
    let stale = app.picker_revision;
    assert!(matches!(app.screen, Screen::Discover));
    assert!(app.search.open);
    let _ = app.update(Message::ClosePlaylistPicker);
    let _ = app.update(Message::SaveTrack(SavedTrack::StereoCheck));
    let revision = app.picker_revision;
    let _ = app.update(Message::PlaylistPicker(
        stale,
        playlists::Msg::Loaded(Ok(std::sync::Arc::new(list.clone()))),
    ));
    assert!(app.playlist_picker.as_ref().unwrap().contents().is_none());
    let _ = app.update(Message::PlaylistPicker(
        revision,
        playlists::Msg::Listed(Ok((store.clone(), store.list()?))),
    ));
    let task = app.update(Message::PlaylistPicker(
        revision,
        playlists::Msg::Select(list.playlist.id),
    ));
    let _ = app.update(Message::ClosePlaylistPicker);
    assert!(app.playlist_picker.is_some());
    tokio::runtime::Builder::new_current_thread()
        .build()?
        .block_on(drive(&mut app, task));
    assert_eq!(store.contents(list.playlist.id)?.entries.len(), 1);
    let _ = app.update(Message::CloseMenu);
    assert!(app.playlist_picker.is_none());
    assert!(matches!(app.screen, Screen::Discover));
    assert!(app.search.open);
    assert!(app.queue.entries().is_empty());
    assert!(matches!(app.transport, Transport::Idle));
    Ok(())
}

fn wait_for(app: &mut App, ready: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !ready(app) {
        app.poll();
        if let Transport::Failed(error) = &app.transport {
            panic!("{error}");
        }
        assert!(Instant::now() < deadline, "playback transition timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "requires an audio output device"]
fn queue_transport_on_device() -> Result<(), AudioError> {
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/stereo-check.wav");
    let _ = app.update(Message::Volume(0));
    let _ = app.update(Message::Picked(vec![path.clone(), path]));
    wait_for(&mut app, |app| {
        matches!(app.transport, Transport::Playing(_))
    });
    let _ = app.update(Message::Toggle);
    let _ = app.update(Message::Select(1));
    wait_for(&mut app, |app| {
        matches!(app.transport, Transport::Paused(_))
    });
    assert_eq!(app.queue.index(), 1);
    assert_eq!(app.position(), Duration::ZERO);
    let _ = app.update(Message::Select(0));
    wait_for(&mut app, |app| {
        matches!(app.transport, Transport::Paused(_))
    });
    assert_eq!(app.queue.index(), 0);
    let _ = app.update(Message::Scrub(3.5));
    let _ = app.update(Message::Seek);
    wait_for(&mut app, |app| {
        matches!(app.transport, Transport::Paused(_))
    });
    assert_eq!(app.position(), Duration::from_millis(3500));
    let _ = app.update(Message::Toggle);
    wait_for(&mut app, |app| app.queue.index() == 1);
    assert!(app.position() < Duration::from_millis(500));
    wait_for(&mut app, |app| matches!(app.transport, Transport::Ended(_)));
    assert_eq!(app.position(), Duration::from_secs(4));
    let _ = app.update(Message::Toggle);
    wait_for(&mut app, |app| {
        matches!(app.transport, Transport::Playing(_))
    });
    assert_eq!(app.queue.index(), 0);
    let _ = app.update(Message::Stop);
    assert!(matches!(app.transport, Transport::Idle));
    Ok(())
}
async fn drive(app: &mut App, task: Task<Message>) {
    use iced::futures::StreamExt;
    let mut tasks = vec![task];
    while let Some(task) = tasks.pop() {
        if let Some(mut stream) = iced_runtime::task::into_stream(task) {
            while let Some(action) = stream.next().await {
                if let iced_runtime::Action::Output(msg) = action {
                    tasks.push(app.update(msg));
                }
            }
        }
    }
}

#[test]
#[ignore = "requires an audio output device"]
fn reopened_library_plays_album_without_picking_files() -> anyhow::Result<()> {
    use capsule::library::Library;
    use std::fs;
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("Album");
    let data = temp.path().join("index");
    fs::create_dir(&root)?;
    for file in ["Overture.wav", "Finale.wav"] {
        fs::write(
            root.join(file),
            include_bytes!("../../assets/stereo-check.wav"),
        )?;
    }
    let db = Library::open(&data)?;
    let mut first = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    let task = first.update(Message::Library(library::Msg::Opened(Ok(db))));
    runtime.block_on(drive(&mut first, task));
    let task = first.update(Message::Library(library::Msg::Folder(Some(root))));
    runtime.block_on(drive(&mut first, task));
    drop(first);
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    let db = Library::open(&data)?;
    let task = app.update(Message::Library(library::Msg::Opened(Ok(db))));
    runtime.block_on(drive(&mut app, task));
    assert!(app.screen == Screen::Discover);
    let picks = app.library.database().unwrap().discover()?;
    let (album, track) = picks.into_iter().next().unwrap();
    let _ = app.update(Message::Volume(0));
    app.load([QueueItem::Indexed(track)]);
    wait_for(&mut app, |app| app.position() > Duration::ZERO);
    let _ = app.update(Message::Stop);
    let _ = app.update(Message::ShowLibrary);
    let task = app.update(Message::Library(library::Msg::Album(album)));
    runtime.block_on(drive(&mut app, task));
    assert!(app.screen == Screen::Library);
    assert_eq!(app.library.tracks().unwrap().len(), 2);
    let task = app.update(Message::Library(library::Msg::Query("overture".into())));
    runtime.block_on(drive(&mut app, task));
    let album = app
        .library
        .albums()
        .first()
        .expect("album in search results")
        .clone();
    let task = app.update(Message::Library(library::Msg::Album(album)));
    runtime.block_on(drive(&mut app, task));
    let _ = app.update(Message::Volume(0));
    let _ = app.update(Message::Library(library::Msg::Play));
    wait_for(&mut app, |app| app.position() > Duration::ZERO);
    assert_eq!(app.queue.entries().len(), 2);
    assert_eq!(app.queue.current().unwrap().title(), "Finale");
    let _ = app.update(Message::Stop);
    Ok(())
}

#[test]
#[ignore = "requires an audio output device"]
fn global_search_plays_latest_query_and_restores_previous_screen() -> anyhow::Result<()> {
    use capsule::library::Library;
    use search::Msg;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let temp = tempfile::tempdir()?;
    let album = temp.path().join("Night");
    std::fs::create_dir(&album)?;
    for title in ["First", "Second"] {
        std::fs::write(
            album.join(format!("{title}.wav")),
            include_bytes!("../../assets/stereo-check.wav"),
        )?;
    }
    let db = Library::open(temp.path())?;
    db.scan(Some(&album))?;
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    let task = app.update(Message::Library(library::Msg::Opened(Ok(db))));
    runtime.block_on(drive(&mut app, task));
    let _ = app.update(Message::Volume(0));
    let _ = app.update(Message::ShowSettings);
    use iced::{
        advanced::subscription,
        futures::{StreamExt, stream},
        keyboard::{self, Key},
    };
    let key = Key::Character("k".into());
    let event = subscription::Event::Interaction {
        window: iced::window::Id::unique(),
        status: iced::event::Status::Captured,
        event: iced::Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            modifiers: keyboard::Modifiers::CTRL,
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyK),
            location: keyboard::Location::Standard,
            text: None,
            repeat: false,
        }),
    };
    let shortcut = subscription::into_recipes(search::keys(false))
        .pop()
        .unwrap();
    let mut events = shortcut.stream(stream::iter([event]).boxed());
    let _ = app.update(runtime.block_on(events.next()).expect("Ctrl+K shortcut"));
    assert!(app.search.open && app.screen == Screen::Settings);
    let _ = app.update(Message::Search(Msg::Scope(search::Scope::Local)));
    let pending = app.update(Message::Search(Msg::Query("first".into())));
    let latest = app.update(Message::Search(Msg::Query("sEcOnD".into())));
    let _ = app.update(Message::Search(Msg::Submit));
    runtime.block_on(drive(&mut app, pending));
    runtime.block_on(drive(&mut app, latest));
    wait_for(&mut app, |app| app.position() > Duration::ZERO);
    assert_eq!(app.queue.current().unwrap().title(), "Second");
    assert!(app.screen == Screen::Settings);
    let _ = app.update(Message::Search(Msg::Open));
    let task = app.update(Message::Search(Msg::Query("night".into())));
    runtime.block_on(drive(&mut app, task));
    let _ = app.update(Message::Search(Msg::Move(true)));
    let _ = app.update(Message::Search(Msg::Submit));
    assert_eq!(app.queue.current().unwrap().title(), "Second");
    let _ = app.update(Message::Search(Msg::Open));
    let _ = app.update(Message::Search(Msg::Close));
    assert!(app.screen == Screen::Settings);
    assert!(!app.search.open);
    let _ = app.update(Message::Search(Msg::Open));
    let _ = app.update(Message::Search(Msg::Submit));
    assert!(!app.search.open && app.screen == Screen::Library);
    Ok(())
}

#[test]
fn palette_backdrop_dismisses_without_activating_sidebar() -> anyhow::Result<()> {
    use iced_runtime::{
        UserInterface,
        core::{clipboard, mouse, renderer::Headless},
    };
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    let _ = app.update(Message::ShowSettings);
    let _ = app.update(Message::Search(search::Msg::Open));
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    let mut ui = UserInterface::build(app.view(), WINDOW_SIZE, Default::default(), &mut renderer);
    let mut messages = Vec::new();
    let _ = ui.update(
        &[iced::Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Left,
        ))],
        mouse::Cursor::Available(iced::Point::new(55., 85.)),
        &mut renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    assert!(matches!(
        messages.as_slice(),
        [Message::Search(search::Msg::Close)]
    ));
    drop(ui);
    let _ = app.update(messages.pop().unwrap());
    assert!(!app.search.open && app.screen == Screen::Settings);
    Ok(())
}

#[test]
#[ignore = "requires an audio output device"]
fn saved_playlist_reopens_and_plays_in_edited_order() -> anyhow::Result<()> {
    use capsule::library::{
        Library,
        playlists::{Edit, Store},
    };
    use std::fs;

    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    let send = |app: &mut App, message| {
        let task = app.update(message);
        runtime.block_on(drive(app, task));
    };
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("Music");
    let data = temp.path().join("Data");
    for (album, title) in [("One", "First"), ("One", "Second"), ("Two", "Third")] {
        let folder = root.join(album);
        fs::create_dir_all(&folder)?;
        fs::write(
            folder.join(format!("{title}.wav")),
            include_bytes!("../../assets/stereo-check.wav"),
        )?;
    }
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    send(&mut app, Message::Volume(0));
    send(
        &mut app,
        Message::Library(library::Msg::Opened(Ok(Library::open(&data)?))),
    );
    send(&mut app, Message::Library(library::Msg::Folder(Some(root))));
    let albums = app.library.albums().to_vec();
    assert_eq!(albums.len(), 2);
    send(
        &mut app,
        Message::Library(library::Msg::Album(albums[0].clone())),
    );
    send(&mut app, Message::Library(library::Msg::Play));
    send(
        &mut app,
        Message::Playlists(playlists::Msg::Listed(Ok((
            Store::open(&data)?,
            Vec::new(),
        )))),
    );
    send(&mut app, Message::SaveQueue);
    send(
        &mut app,
        Message::Playlists(playlists::Msg::Name("Night".into())),
    );
    send(&mut app, Message::Playlists(playlists::Msg::Create));
    let id = app.playlists.contents().unwrap().playlist.id;
    send(&mut app, Message::ShowLibrary);
    send(
        &mut app,
        Message::Library(library::Msg::Album(albums[1].clone())),
    );
    let track = app.library.tracks().unwrap()[0].clone();
    let _ = app.update(Message::SaveTrack(SavedTrack::File(track)));
    let revision = app.picker_revision;
    let store = Store::open(&data)?;
    send(
        &mut app,
        Message::PlaylistPicker(
            revision,
            playlists::Msg::Listed(Ok((store.clone(), store.list()?))),
        ),
    );
    send(
        &mut app,
        Message::PlaylistPicker(revision, playlists::Msg::Select(id)),
    );
    send(&mut app, Message::ClosePlaylistPicker);
    send(&mut app, Message::Playlists(playlists::Msg::Select(id)));
    let entry = app
        .playlists
        .contents()
        .and_then(|list| list.entries.get(2))
        .ok_or_else(|| anyhow::anyhow!("the playlist picker did not add the third track"))?
        .id;
    for _ in 0..2 {
        send(
            &mut app,
            Message::Playlists(playlists::Msg::Edit(Edit::Earlier(entry))),
        );
    }
    assert_eq!(app.queue.entries().len(), 2);
    assert!(app.active().is_some());
    drop(app);

    let mut reopened = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    send(&mut reopened, Message::Volume(0));
    let db = Store::open(&data)?;
    let lists = db.list()?;
    assert_eq!(lists[0].name, "Night");
    let id = lists[0].id;
    send(
        &mut reopened,
        Message::Playlists(playlists::Msg::Listed(Ok((db, lists)))),
    );
    send(&mut reopened, Message::ShowPlaylists);
    send(
        &mut reopened,
        Message::Playlists(playlists::Msg::Select(id)),
    );
    send(&mut reopened, Message::Playlists(playlists::Msg::Play(0)));
    for (i, title) in ["Third", "First", "Second"].into_iter().enumerate() {
        wait_for(&mut reopened, |app| {
            app.queue.index() == i && app.position() > Duration::ZERO
        });
        assert_eq!(reopened.queue.current().unwrap().title(), title);
    }
    wait_for(&mut reopened, |app| {
        matches!(app.transport, Transport::Ended(_))
    });
    send(&mut reopened, Message::Playlists(playlists::Msg::Play(1)));
    wait_for(&mut reopened, |app| {
        app.queue.index() == 1 && app.position() > Duration::ZERO
    });
    assert_eq!(reopened.queue.current().unwrap().title(), "First");
    assert_eq!(reopened.queue.entries().len(), 3);
    Ok(())
}

#[test]
#[ignore = "requires an audio output device"]
fn moved_playlist_track_is_skipped_and_restored_on_replay() -> anyhow::Result<()> {
    use capsule::library::playlists::Store;
    let temp = tempfile::tempdir()?;
    let mut tracks = Vec::new();
    for title in ["First", "Middle", "Last"] {
        let path = temp.path().join(title).with_extension("wav");
        std::fs::write(&path, include_bytes!("../../assets/stereo-check.wav"))?;
        tracks.push(SavedTrack::File(Track {
            title: title.into(),
            artist: String::new(),
            path,
        }));
    }
    let middle = temp.path().join("Middle.wav");
    let moved = temp.path().join("Moved.wav");
    let store = Store::open(temp.path())?;
    let playlist = store.create("Mix", &tracks)?.playlist;
    std::fs::rename(&middle, &moved)?;
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    let _ = app.update(Message::Volume(0));
    let _ = app.update(Message::Playlists(playlists::Msg::Listed(Ok((
        store.clone(),
        store.list()?,
    )))));
    let task = app.update(Message::Playlists(playlists::Msg::Select(playlist.id)));
    runtime.block_on(drive(&mut app, task));
    let _ = app.update(Message::Playlists(playlists::Msg::Play(0)));
    wait_for(&mut app, |a| {
        a.queue.index() == 0 && a.position() > Duration::ZERO
    });
    wait_for(&mut app, |a| {
        a.queue.index() == 2 && a.position() > Duration::ZERO
    });
    assert!(app.skipped.contains_key(&1));
    assert_eq!(store.contents(playlist.id)?.entries.len(), 3);
    std::fs::rename(moved, middle)?;
    let _ = app.update(Message::Playlists(playlists::Msg::Play(0)));
    wait_for(&mut app, |a| {
        a.queue.index() == 1 && a.position() > Duration::ZERO
    });
    assert!(app.skipped.is_empty());
    wait_for(&mut app, |a| {
        a.queue.index() == 2 && a.position() > Duration::ZERO
    });
    Ok(())
}

#[test]
#[ignore = "requires an audio output device"]
fn unavailable_ends_of_queue_and_replay() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let missing = temp.path().join("Offline.wav");
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    let _ = app.update(Message::Volume(0));
    let file = || QueueItem::Direct(Source::File(missing.clone()));
    app.load([
        file(),
        file(),
        QueueItem::Direct(Source::StereoCheck),
        file(),
    ]);
    wait_for(&mut app, |a| {
        a.queue.index() == 2 && a.position() > Duration::ZERO
    });
    wait_for(&mut app, |a| matches!(a.transport, Transport::Ended(_)));
    assert_eq!(app.skipped.keys().copied().collect::<Vec<_>>(), [0, 1, 3]);
    assert_eq!(app.queue.index(), 2);
    app.load([file(), file()]);
    wait_for(&mut app, |a| matches!(a.transport, Transport::Ended(_)));
    assert_eq!(app.skipped.len(), 2);
    assert!(app.info.is_none());
    std::fs::write(missing, include_bytes!("../../assets/stereo-check.wav"))?;
    let _ = app.update(Message::Toggle);
    wait_for(&mut app, |a| a.position() > Duration::ZERO);
    assert!(app.skipped.is_empty());
    assert_eq!(app.queue.index(), 0);
    Ok(())
}

#[test]
#[ignore = "requires an audio output device"]
fn dock_shuffle_restores_order_and_repeat_loops() -> anyhow::Result<()> {
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    let _ = app.update(Message::Volume(0));
    app.queue = ["a", "b", "c", "d"]
        .map(|s| QueueItem::Direct(Source::File(s.into())))
        .into_iter()
        .collect();
    app.queue.select(1);
    let _ = app.update(Message::Shuffle);
    assert!(app.shuffle_order.is_some());
    assert_eq!(app.queue.current().unwrap().title(), "b");
    let _ = app.update(Message::Shuffle);
    assert_eq!(
        app.queue
            .entries()
            .iter()
            .map(QueueItem::title)
            .collect::<Vec<_>>(),
        ["a", "b", "c", "d"]
    );
    let _ = app.update(Message::Test);
    wait_for(&mut app, |a| a.position() > Duration::ZERO);
    let _ = app.update(Message::Repeat);
    let _ = app.update(Message::Scrub(3.8));
    let _ = app.update(Message::Seek);
    wait_for(&mut app, |a| {
        matches!(a.transport, Transport::Playing(_)) && a.position() < Duration::from_secs(1)
    });
    Ok(())
}

#[test]
fn listening_view_and_duration_follow_available_track_data() -> anyhow::Result<()> {
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    app.queue = [QueueItem::Direct(Source::StereoCheck)]
        .into_iter()
        .collect();
    assert!(!app.queue_is_open());
    let _ = app.update(Message::ToggleQueue);
    assert!(app.queue_is_open());
    let _ = app.update(Message::Resize(Size::new(590., 450.)));
    assert!(app.queue_is_open());
    let _ = app.update(Message::ToggleQueue);
    assert!(!app.queue_is_open());
    app.info = Some(TrackInfo {
        input_rate: 44100,
        input_channels: 2,
        output_rate: 48000,
        output_channels: 2,
        duration: Some(Duration::ZERO),
    });
    assert!(app.track_duration(Duration::from_secs(1)).is_none());
    app.artwork.details = Some(artwork::Details {
        duration: Some(Duration::from_secs(125)),
        ..Default::default()
    });
    assert_eq!(
        app.track_duration(Duration::from_secs(1)),
        Some(Duration::from_secs(125))
    );
    assert!(app.track_duration(Duration::from_secs(130)).is_none());
    Ok(())
}

#[test]
#[ignore = "requires an audio output device"]
fn dragging_the_playback_bar_seeks_the_paused_track() -> anyhow::Result<()> {
    use iced_runtime::{
        UserInterface,
        core::{clipboard, mouse, renderer::Headless},
    };
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    let _ = app.update(Message::Volume(0));
    app.load([QueueItem::Direct(Source::StereoCheck)]);
    wait_for(&mut app, |a| matches!(a.transport, Transport::Playing(_)));
    let _ = app.update(Message::Toggle);
    app.screen = Screen::Player;
    app.appearance = material::Appearance::default();
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    let mut ui = UserInterface::build(app.view(), WINDOW_SIZE, Default::default(), &mut renderer);
    let mut messages = Vec::new();
    for (x, event) in [
        (320., mouse::Event::ButtonPressed(mouse::Button::Left)),
        (
            700.,
            mouse::Event::CursorMoved {
                position: iced::Point::new(700., 707.),
            },
        ),
        (700., mouse::Event::ButtonReleased(mouse::Button::Left)),
    ] {
        let _ = ui.update(
            &[iced::Event::Mouse(event)],
            mouse::Cursor::Available(iced::Point::new(x, 707.)),
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
    }
    drop(ui);
    assert!(
        matches!(messages.last(), Some(Message::Seek)),
        "{messages:?}"
    );
    for msg in messages {
        let _ = app.update(msg);
    }
    wait_for(&mut app, |a| matches!(a.transport, Transport::Paused(_)));
    assert!((2.0..3.5).contains(&app.position().as_secs_f32()));
    Ok(())
}

#[test]
fn opacity_drag_continues_across_the_opaque_endpoint() -> anyhow::Result<()> {
    use iced_runtime::{
        UserInterface,
        core::{clipboard, mouse, renderer::Headless},
    };
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    let _ = app.update(Message::ShowSettings);
    app.appearance = material::Appearance::DARK;
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    let mut ui = UserInterface::build(app.view(), WINDOW_SIZE, Default::default(), &mut renderer);
    let mut messages = Vec::new();
    let mut active_row = None;
    for y in (100..220).step_by(4) {
        let cursor = mouse::Cursor::Available(iced::Point::new(450., y as f32));
        let _ = ui.update(
            &[iced::Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Left,
            ))],
            cursor,
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        if let Some(Message::Opacity(value)) = messages.last() {
            active_row = Some((y, *value));
            break;
        }
        let _ = ui.update(
            &[iced::Event::Mouse(mouse::Event::ButtonReleased(
                mouse::Button::Left,
            ))],
            cursor,
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
    }
    let (y, value) = active_row.expect("opacity slider responds to a press");
    let cache = ui.into_cache();
    app.appearance = material::Appearance::new(value);
    assert!(app.appearance.glass());
    let mut ui = UserInterface::build(app.view(), WINDOW_SIZE, cache, &mut renderer);
    let pos = iced::Point::new(280., y as f32);
    messages.clear();
    let _ = ui.update(
        &[iced::Event::Mouse(mouse::Event::CursorMoved {
            position: pos,
        })],
        mouse::Cursor::Available(pos),
        &mut renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    assert!(matches!(messages.last(), Some(Message::Opacity(lower)) if *lower < value));
    Ok(())
}

#[test]
#[ignore = "requires an audio output device"]
fn context_menu_enqueues_without_restarting_playback() -> anyhow::Result<()> {
    use iced::Point;
    use iced_runtime::{
        UserInterface,
        core::{clipboard, mouse, renderer::Headless},
    };
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    app.volume = 0;
    app.load([QueueItem::Direct(Source::StereoCheck)]);
    wait_for(&mut app, |a| matches!(a.transport, Transport::Playing(_)));
    let _ = app.update(Message::Toggle);
    let _ = app.update(Message::Scrub(3.5));
    let _ = app.update(Message::Seek);
    wait_for(&mut app, |a| matches!(a.transport, Transport::Paused(_)));
    let point = Point::new(90., 80.);
    let row = context::row(iced::widget::Space::new().width(200).height(100), |p| {
        Message::TrackMenu(SavedTrack::StereoCheck, p)
    });
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    let mut ui = UserInterface::build(row, WINDOW_SIZE, Default::default(), &mut renderer);
    let mut messages = Vec::new();
    let _ = ui.update(
        &[iced::Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Right,
        ))],
        mouse::Cursor::Available(point),
        &mut renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    let _ = app.update(messages.pop().expect("right-click opens menu"));
    let mut ui = UserInterface::build(app.view(), WINDOW_SIZE, Default::default(), &mut renderer);
    let cursor = mouse::Cursor::Available(Point::new(point.x + 40., point.y + 18.));
    let _ = ui.update(
        &[
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ],
        cursor,
        &mut renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    drop(ui);
    for msg in messages {
        let _ = app.update(msg);
    }
    assert!(app.menu.is_none());
    assert_eq!(app.queue.entries().len(), 2);
    assert_eq!(app.position(), Duration::from_millis(3500));
    assert!(matches!(app.transport, Transport::Paused(_)));
    let _ = app.update(Message::Toggle);
    wait_for(&mut app, |a| {
        a.queue.index() == 1 && matches!(a.transport, Transport::Playing(_))
    });
    Ok(())
}

#[test]
fn sidebar_and_empty_queue_toggle_through_visible_buttons() -> anyhow::Result<()> {
    use iced_runtime::{
        UserInterface,
        core::{clipboard, mouse, renderer::Headless},
    };
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    app.appearance = material::Appearance::default();
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    for (x, y, sidebar, queue) in [
        (134., 33., false, false),
        (1012., 694., false, true),
        (1012., 694., false, false),
        (36., 33., true, false),
    ] {
        let mut ui =
            UserInterface::build(app.view(), WINDOW_SIZE, Default::default(), &mut renderer);
        let mut messages = Vec::new();
        let _ = ui.update(
            &[
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
            mouse::Cursor::Available(iced::Point::new(x, y)),
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        drop(ui);
        messages.retain(|message| !matches!(message, Message::MotionPointer(_, _)));
        assert_eq!(messages.len(), 1, "toggle emits one action");
        let _ = app.update(messages.pop().unwrap());
        let _ = app.update(Message::Frame(Instant::now() + Duration::from_secs(1)));
        assert_eq!(app.sidebar_expanded, sidebar);
        assert_eq!(app.queue_is_open(), queue);
    }
    for size in [WINDOW_SIZE, iced::Size::new(570., 700.)] {
        app.window_size = size;
        let mut ui = UserInterface::build(app.view(), size, Default::default(), &mut renderer);
        let mut messages = Vec::new();
        let _ = ui.update(
            &[
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
            mouse::Cursor::Available(iced::Point::new(size.width - 138.5, size.height - 46.)),
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        messages.retain(|message| !matches!(message, Message::MotionPointer(_, _)));
        assert!(
            matches!(messages.as_slice(), [Message::ShowLyrics]),
            "the lyrics button fits beside volume and queue at either window width"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires YouTube network and an audio output device"]
fn youtube_search_enters_queue_and_seeks() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    app.volume = 0;
    let _ = app.update(Message::Search(search::Msg::Open));
    let task = app.update(Message::Search(search::Msg::Query(
        "Radiohead Weird Fishes official audio".into(),
    )));
    let _ = app.update(Message::Search(search::Msg::Submit));
    runtime.block_on(drive(&mut app, task));
    assert!(!app.search.open, "Enter should play when results arrive");
    assert!(matches!(
        app.queue.current(),
        Some(QueueItem::Direct(Source::YouTube(_)))
    ));
    let deadline = Instant::now() + Duration::from_secs(70);
    while !matches!(app.transport, Transport::Playing(_)) {
        app.poll();
        if let Transport::Failed(error) = &app.transport {
            anyhow::bail!("{error}");
        }
        assert!(Instant::now() < deadline, "YouTube open timed out");
        thread::sleep(Duration::from_millis(20));
    }
    let _ = app.update(Message::Toggle);
    let _ = app.update(Message::Scrub(45.));
    let _ = app.update(Message::Seek);
    let deadline = Instant::now() + Duration::from_secs(70);
    while !matches!(app.transport, Transport::Paused(_)) {
        app.poll();
        if let Transport::Failed(error) = &app.transport {
            anyhow::bail!("{error}");
        }
        assert!(Instant::now() < deadline, "YouTube seek timed out");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(app.position(), Duration::from_secs(45));
    let _ = app.update(Message::Stop);
    Ok(())
}

#[test]
fn failed_youtube_open_reports_the_stream_error() -> anyhow::Result<()> {
    struct RejectedStream;
    impl capsule::audio::AudioSource for RejectedStream {
        fn open_media(&self) -> Result<Box<dyn capsule::audio::MediaSource>, AudioError> {
            Err(std::io::Error::other("Audio server returned HTTP 403").into())
        }
    }
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    app.queue = [QueueItem::Direct(Source::YouTube(
        capsule::providers::youtube::Track {
            id: "Ve-rxwKuqtI"
                .to_owned()
                .try_into()
                .map_err(anyhow::Error::msg)?,
            title: "Cowboys and Angels".into(),
            artist: "George Michael".into(),
            album: None,
            thumbnail: None,
            duration: Some(Duration::from_secs(437)),
        }
        .into(),
    ))]
    .into_iter()
    .collect();
    app.request_start = 0;
    app.request_end = 1;
    app.transport = Transport::Opening {
        playback: app.player.open(
            RejectedStream,
            OutputDevice::System,
            Duration::ZERO,
            true,
            0,
        )?,
        playing: true,
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    while matches!(app.transport, Transport::Opening { .. }) {
        app.poll();
        assert!(Instant::now() < deadline, "failed stream did not finish");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        matches!(&app.transport, Transport::Failed(error) if error.contains("HTTP 403")),
        "An unavailable YouTube stream must report its actual error"
    );
    Ok(())
}

#[test]
fn collapsed_sidebar_keeps_navigation_actions_accessible() -> anyhow::Result<()> {
    use iced_runtime::{
        UserInterface,
        core::{clipboard, mouse, renderer::Headless},
    };
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    app.sidebar_expanded = false;
    app.motion.rail.jump(0.);
    app.screen = Screen::Settings;
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    for (y, screen) in [
        (148., Screen::Library),
        (584., Screen::Audio),
        (623., Screen::Settings),
        (109., Screen::Discover),
    ] {
        let mut ui =
            UserInterface::build(app.view(), WINDOW_SIZE, Default::default(), &mut renderer);
        let mut messages = Vec::new();
        let _ = ui.update(
            &[
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
            mouse::Cursor::Available(iced::Point::new(35., y)),
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        drop(ui);
        messages.retain(|message| !matches!(message, Message::MotionPointer(_, _)));
        assert_eq!(
            messages.len(),
            1,
            "collapsed icon at y={y} emits its action"
        );
        let _ = app.update(messages.pop().unwrap());
        assert!(app.screen == screen);
        assert!(!app.sidebar_expanded);
    }
    Ok(())
}

#[test]
fn vertical_volume_popup_works_at_normal_and_minimum_widths() -> anyhow::Result<()> {
    use iced_runtime::{
        UserInterface,
        core::{clipboard, mouse, renderer::Headless},
    };
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    let click = |app: &App, renderer: &mut iced::Renderer, point: iced::Point| {
        let mut ui =
            UserInterface::build(app.view(), app.window_size, Default::default(), renderer);
        let mut messages = Vec::new();
        let _ = ui.update(
            &[
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
            mouse::Cursor::Available(point),
            renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        messages.retain(|message| !matches!(message, Message::MotionPointer(_, _)));
        messages
    };
    for size in [WINDOW_SIZE, iced::Size::new(570., 700.)] {
        app.window_size = size;
        let button_x = size.width - 33.5;
        let x = size.width - 38.;
        let messages = click(
            &app,
            &mut renderer,
            iced::Point::new(button_x, size.height - 46.),
        );
        assert_eq!(messages.len(), 1, "speaker opens the popup");
        assert!(
            !messages.iter().any(|m| matches!(m, Message::Volume(_))),
            "opening the popup does not change volume"
        );
        for msg in messages {
            let _ = app.update(msg);
        }
        let messages = click(
            &app,
            &mut renderer,
            iced::Point::new(size.width - 68.5, size.height - 46.),
        );
        assert!(
            messages
                .iter()
                .any(|msg| matches!(msg, Message::ToggleQueue)),
            "queue button remains usable while volume is open"
        );
        for msg in messages {
            let _ = app.update(msg);
        }
        assert!(app.queue_is_open() && !app.volume_is_open());
        let messages = click(
            &app,
            &mut renderer,
            iced::Point::new(button_x, size.height - 46.),
        );
        for msg in messages {
            let _ = app.update(msg);
        }
        assert!(app.volume_is_open() && !app.queue_is_open());
        for (y, high) in [(size.height - 230., true), (size.height - 114., false)] {
            let messages = click(&app, &mut renderer, iced::Point::new(x, y));
            assert!(
                messages.iter().any(
                    |m| matches!(m, Message::Volume(v) if if high { *v > 80 } else { *v < 20 })
                ),
                "vertical slider increases upward and decreases downward"
            );
            for msg in messages {
                let _ = app.update(msg);
            }
        }
        let mut ui = UserInterface::build(app.view(), size, Default::default(), &mut renderer);
        let mut dragged = Vec::new();
        for (event, y) in [
            (
                mouse::Event::ButtonPressed(mouse::Button::Left),
                size.height - 230.,
            ),
            (
                mouse::Event::CursorMoved {
                    position: iced::Point::new(x, size.height - 114.),
                },
                size.height - 114.,
            ),
            (
                mouse::Event::ButtonReleased(mouse::Button::Left),
                size.height - 114.,
            ),
        ] {
            let _ = ui.update(
                &[iced::Event::Mouse(event)],
                mouse::Cursor::Available(iced::Point::new(x, y)),
                &mut renderer,
                &mut clipboard::Null,
                &mut dragged,
            );
        }
        drop(ui);
        let values: Vec<_> = dragged
            .iter()
            .filter_map(|message| {
                if let Message::Volume(value) = message {
                    Some(*value)
                } else {
                    None
                }
            })
            .collect();
        assert!(
            values.first().is_some_and(|value| *value > 80)
                && values.last().is_some_and(|value| *value < 20),
            "dragging the vertical slider changes volume continuously"
        );
        for msg in dragged {
            let _ = app.update(msg);
        }
        let screen = app.screen;
        let messages = click(&app, &mut renderer, iced::Point::new(35., 140.));
        assert_eq!(messages.len(), 1, "outside click dismisses the popup");
        for msg in messages {
            let _ = app.update(msg);
        }
        assert!(
            app.screen == screen,
            "dismissal does not activate sidebar navigation"
        );
    }
    Ok(())
}

#[test]
fn dock_adds_the_current_track_to_a_playlist() -> anyhow::Result<()> {
    use iced_runtime::{
        UserInterface,
        core::{clipboard, mouse, renderer::Headless},
    };
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![capsule::audio::OutputDevice::System],
    );
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    let click = |app: &App, renderer: &mut iced::Renderer, point: iced::Point| {
        let mut ui =
            UserInterface::build(app.view(), app.window_size, Default::default(), renderer);
        let mut messages = Vec::new();
        let _ = ui.update(
            &[
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
            mouse::Cursor::Available(point),
            renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        messages.retain(|message| !matches!(message, Message::MotionPointer(_, _)));
        messages
    };
    for size in [WINDOW_SIZE, iced::Size::new(570., 700.)] {
        app.window_size = size;
        app.queue = std::iter::empty().collect();
        let button = iced::Point::new(size.width - 173.5, size.height - 46.);
        assert!(
            click(&app, &mut renderer, button).is_empty(),
            "nothing to add without a current track"
        );
        app.queue = ["First", "Second"]
            .map(|s| QueueItem::Direct(Source::File(s.into())))
            .into_iter()
            .collect();
        app.queue.select(1);
        let messages = click(&app, &mut renderer, button);
        assert!(
            matches!(
                messages.as_slice(),
                [Message::SaveTrack(SavedTrack::File(track))] if track.title == "Second"
            ),
            "dock button saves the playing track: {messages:?}"
        );
    }
    Ok(())
}

#[test]
fn presence_snapshot_excludes_imported_tracks() {
    use capsule::imports::model::{ImportedTrack, Metadata, Origin, Platform};
    for platform in [
        Platform::Spotify,
        Platform::AppleMusic,
        Platform::Soundcloud,
    ] {
        let url = "https://i.scdn.co/image/album-cover";
        let track = ImportedTrack {
            origin: Origin {
                platform,
                external_id: "song".into(),
                url: None,
            },
            metadata: Metadata {
                title: "Loving Machine".into(),
                artists: vec!["TV Girl".into()],
                album: Some("Who Really Cares".into()),
                duration_ms: Some(227000),
                artwork_url: Some(url.into()),
                isrc: None,
                explicit: None,
            },
        };
        let item = QueueItem::Direct(Source::Imported(track.into()));
        assert!(
            presence_snapshot(&item, &artwork::Artwork::default(), Duration::ZERO, None).is_none()
        );
    }
}

#[test]
fn presence_snapshot_uses_youtube_metadata_and_direct_artwork() {
    let track = capsule::providers::youtube::Track {
        id: "V_Ydoe4Q-Gg".to_owned().try_into().expect("video id"),
        title: "Video title".into(),
        artist: "Uploader".into(),
        album: None,
        thumbnail: Some("https://i.ytimg.com/vi/V_Ydoe4Q-Gg/hqdefault.jpg".into()),
        duration: Some(Duration::from_secs(200)),
    };
    let mut artwork = artwork::Artwork::default();
    let _ = artwork.sync(Some(artwork::Request::YouTube(&track)));
    let key = artwork::Key::YouTube(track.id.clone());
    let item = QueueItem::Direct(Source::YouTube(track.into()));
    let now = presence_snapshot(
        &item,
        &artwork::Artwork::default(),
        Duration::from_secs(20),
        Some(Duration::from_secs(200)),
    )
    .expect("active presence");
    assert_eq!(now.track.title, "Video title");
    assert_eq!(now.track.artist, "Uploader");
    assert_eq!(now.track.album.as_deref(), None);
    assert!(now.track.artwork.is_none());
    assert_eq!(
        now.state,
        PlaybackState::Playing {
            position: Duration::from_secs(20)
        }
    );
    assert_eq!(now.duration, Some(Duration::from_secs(200)));
    let url = "https://lh3.googleusercontent.com/album=w512-h512";
    artwork.received(
        &key,
        Ok(artwork::Details {
            art: Some(artwork::Sleeve {
                cover: iced::widget::image::Handle::from_rgba(1, 1, vec![255; 4]),
                source_url: Some(url.into()),
            }),
            ..Default::default()
        }),
    );
    let now = presence_snapshot(&item, &artwork, Duration::ZERO, None).unwrap();
    assert_eq!(now.track.artwork.as_deref(), Some(url));
}

#[test]
fn presence_snapshot_excludes_local_tracks() {
    let item = QueueItem::Direct(Source::File(PathBuf::from("track.flac")));
    assert!(presence_snapshot(&item, &artwork::Artwork::default(), Duration::ZERO, None).is_none());
}

#[test]
fn app_uses_the_supplied_output_devices() -> anyhow::Result<()> {
    let app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![
            OutputDevice::System,
            OutputDevice::Named(String::from("Headless test output")),
        ],
    );
    assert_eq!(
        app.devices,
        vec![
            OutputDevice::System,
            OutputDevice::Named(String::from("Headless test output"))
        ]
    );
    Ok(())
}

#[test]
fn now_playing_cover_scales_with_the_window_and_stays_clear_of_the_queue() {
    let mut small = 0.;
    let mut normal = 0.;
    for (width, height) in [
        (570., 700.),
        (1100., 740.),
        (1366., 768.),
        (1650., 900.),
        (1920., 1080.),
    ] {
        let window = iced::Size::new(width, height);
        let stage_width = width - 144. - 8. - 44.;
        for queue_open in [false, true] {
            let (side, caption) = super::dock::now_playing_metrics(window, stage_width, queue_open);
            assert!(
                (96. ..=stage_width).contains(&side),
                "cover fits at {window:?}"
            );
            assert!(side + 150. <= height, "cover and caption fit at {window:?}");
            assert!(caption >= side && caption <= stage_width);
            if width == 570. {
                small = side;
            } else if width == 1100. {
                normal = side;
            } else if width == 1920. {
                assert!(side > normal, "maximized gives the cover more room");
            }
        }
    }
    assert!(normal > small, "the cover grows with the window");
}

#[test]
fn cover_click_moves_artwork_left_and_opens_lyrics_on_the_right() -> anyhow::Result<()> {
    use iced::{
        Point, Rectangle,
        advanced::widget::{Id, Operation},
    };
    use iced_runtime::{
        UserInterface,
        core::{clipboard, mouse, renderer::Headless},
    };

    #[derive(Default)]
    struct ListeningRoom {
        cover: Option<Rectangle>,
        lyrics: Option<Rectangle>,
        back: Option<Rectangle>,
        title: Option<Rectangle>,
        artist: Option<Rectangle>,
        sidebar_visible: bool,
    }
    impl Operation for ListeningRoom {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }

        fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
            if id == Some(&Id::new("now-playing-cover")) {
                self.cover = Some(bounds);
            }
            if id == Some(&Id::new("split-player-back")) {
                self.back = Some(bounds);
            }
        }

        fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
            if text == "Lyrics" {
                self.lyrics = Some(bounds);
            }
            if text == "Stereo check" {
                self.title = Some(bounds);
            }
            if text == "Example Artist" {
                self.artist = Some(bounds);
            }
            self.sidebar_visible |= text == "Browse";
        }
    }

    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    for size in [iced::Size::new(570., 445.), WINDOW_SIZE] {
        let mut app = App::new(
            Theme::Dark,
            Player::new()?,
            std::iter::empty(),
            vec![OutputDevice::System],
        );
        app.window_size = size;
        app.queue = [QueueItem::Direct(Source::StereoCheck)]
            .into_iter()
            .collect();
        app.artwork.details = Some(artwork::Details {
            artist: Some("Example Artist".into()),
            ..Default::default()
        });
        let _ = app.update(Message::ShowPlayer);
        let _ = app.update(Message::Frame(Instant::now() + Duration::from_secs(1)));

        let click =
            |app: &mut App, renderer: &mut iced::Renderer, back: bool| -> anyhow::Result<Point> {
                let mut ui = UserInterface::build(app.view(), size, Default::default(), renderer);
                let mut layout = ListeningRoom::default();
                ui.operate(renderer, &mut layout);
                let center = (if back { layout.back } else { layout.cover })
                    .ok_or_else(|| anyhow::anyhow!("listening room button missing"))?
                    .center();
                let mut messages = Vec::new();
                let _ = ui.update(
                    &[
                        iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                    ],
                    mouse::Cursor::Available(center),
                    renderer,
                    &mut clipboard::Null,
                    &mut messages,
                );
                drop(ui);
                assert!(matches!(messages.as_slice(), [Message::ToggleSplitPlayer]));
                let _ = app.update(messages.remove(0));
                let _ = app.update(Message::Frame(Instant::now() + Duration::from_secs(1)));
                Ok(center)
            };
        let centered = click(&mut app, &mut renderer, false)?;
        assert!(app.screen == Screen::SplitPlayer);
        let mut ui = UserInterface::build(app.view(), size, Default::default(), &mut renderer);
        let mut split = ListeningRoom::default();
        ui.operate(&renderer, &mut split);
        let lyrics = split
            .lyrics
            .ok_or_else(|| anyhow::anyhow!("lyrics pane missing"))?;
        assert!(!split.sidebar_visible);
        let cover_center = split.cover.expect("split cover").center().x;
        assert!((split.title.expect("split title").center().x - cover_center).abs() < 1.);
        assert!((split.artist.expect("split artist").center().x - cover_center).abs() < 1.);
        assert!(
            split.cover.is_some_and(
                |cover| cover.center().x < centered.x && cover.x + cover.width < lyrics.x
            )
        );
        drop(ui);
        let _ = click(&mut app, &mut renderer, true)?;
        assert!(app.screen == Screen::Player);

        let _ = app.update(Message::ShowLyrics);
        let _ = app.update(Message::Frame(Instant::now() + Duration::from_secs(1)));
        assert!(app.screen == Screen::Lyrics);
        let mut ui = UserInterface::build(app.view(), size, Default::default(), &mut renderer);
        let mut standalone = ListeningRoom::default();
        ui.operate(&renderer, &mut standalone);
        assert!(standalone.lyrics.is_some() && standalone.cover.is_none());
        drop(ui);
        let _ = app.update(Message::ToggleSplitPlayer);
        let _ = app.update(Message::Frame(Instant::now() + Duration::from_secs(1)));
        let _ = click(&mut app, &mut renderer, true)?;
        assert!(app.screen == Screen::Lyrics);
    }
    Ok(())
}

#[test]
fn dock_mini_player_button_opens_and_closes_the_window_without_overlapping_controls()
-> anyhow::Result<()> {
    use iced_runtime::{
        UserInterface,
        core::{clipboard, mouse, renderer::Headless},
    };
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    app.mini = mini::Mini::default();
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    for size in [WINDOW_SIZE, iced::Size::new(570., 700.)] {
        app.window_size = size;
        let click = |app: &App, renderer: &mut iced::Renderer| {
            let mut ui = UserInterface::build(app.view(), size, Default::default(), renderer);
            let mut messages = Vec::new();
            let _ = ui.update(
                &[
                    iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ],
                mouse::Cursor::Available(iced::Point::new(size.width - 208.5, size.height - 46.)),
                renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            messages.retain(|message| !matches!(message, Message::MotionPointer(_, _)));
            messages
        };
        let messages = click(&app, &mut renderer);
        assert!(
            matches!(messages.as_slice(), [Message::OpenMiniPlayer]),
            "{messages:?}"
        );
        let _ = app.update(Message::OpenMiniPlayer);
        let id = app.mini.window.expect("mini window id");
        assert_eq!(app.mini.window, Some(id));
        let messages = click(&app, &mut renderer);
        assert!(
            matches!(messages.as_slice(), [Message::CloseMiniPlayer]),
            "{messages:?}"
        );
        let _ = app.update(Message::CloseMiniPlayer);
        let _ = app.update(Message::WindowClosed(id));
        assert!(app.mini.window.is_none());
    }
    Ok(())
}

#[test]
fn mini_player_controls_emit_the_shared_actions() -> anyhow::Result<()> {
    use iced_runtime::{
        UserInterface,
        core::{clipboard, mouse, renderer::Headless},
    };
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    app.mini = mini::Mini::default();
    app.queue = [0, 1]
        .map(|_| QueueItem::Direct(Source::StereoCheck))
        .into_iter()
        .collect();
    app.queue.select(1);
    app.artwork.details = Some(artwork::Details {
        title: Some("Stereo check".into()),
        artist: Some("Capsule".into()),
        duration: Some(Duration::from_secs(180)),
        ..Default::default()
    });
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    let click = |app: &App, renderer: &mut iced::Renderer, point: iced::Point| {
        let mut ui = UserInterface::build(
            app.mini_view(),
            mini::WINDOW_SIZE,
            Default::default(),
            renderer,
        );
        let mut messages = Vec::new();
        let _ = ui.update(
            &[
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
            mouse::Cursor::Available(point),
            renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        messages
    };
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(217., 155.)).as_slice(),
        [Message::Select(0)]
    ));
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(256., 155.)).as_slice(),
        [Message::Toggle]
    ));
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(445., 155.)).as_slice(),
        [Message::ToggleMiniLyrics]
    ));
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(479., 155.)).as_slice(),
        [Message::ToggleMiniVolume]
    ));
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(454., 24.)).as_slice(),
        [Message::ShowMainWindow]
    ));
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(482., 24.)).as_slice(),
        [Message::CloseMiniPlayer]
    ));
    let drag = click(&app, &mut renderer, iced::Point::new(77., 71.));
    assert!(matches!(drag.as_slice(), [Message::MiniDrag]), "{drag:?}");
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(0., 80.)).as_slice(),
        [Message::MiniResize(iced::window::Direction::West)]
    ));
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(2., 2.)).as_slice(),
        [Message::MiniResize(iced::window::Direction::NorthWest)]
    ));
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(510., 180.)).as_slice(),
        [Message::MiniResize(iced::window::Direction::SouthEast)]
    ));
    app.queue.select(0);
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(293., 155.)).as_slice(),
        [Message::Select(1)]
    ));
    Ok(())
}

#[test]
fn mini_player_volume_button_opens_a_popover_instead_of_muting() -> anyhow::Result<()> {
    use iced_runtime::{
        UserInterface,
        core::{clipboard, mouse, renderer::Headless},
    };
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    app.mini = mini::Mini::default();
    app.mini.window = Some(iced::window::Id::unique());
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    let click = |app: &App, renderer: &mut iced::Renderer, point: iced::Point| {
        let mut ui = UserInterface::build(
            app.mini_view(),
            mini::WINDOW_SIZE,
            Default::default(),
            renderer,
        );
        let mut messages = Vec::new();
        let _ = ui.update(
            &[
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
            mouse::Cursor::Available(point),
            renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        messages
    };
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(479., 155.)).as_slice(),
        [Message::ToggleMiniVolume]
    ));
    let _ = app.update(Message::ToggleMiniVolume);
    assert!(app.mini.volume_open);
    assert!(!app.muted);
    assert_eq!(app.effective_volume(), 65);
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(60., 80.)).as_slice(),
        [Message::CloseMiniVolume]
    ));
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(313., 109.)).as_slice(),
        [Message::ToggleMute]
    ));
    let slider_messages = click(&app, &mut renderer, iced::Point::new(420., 109.));
    assert!(
        slider_messages
            .iter()
            .any(|message| matches!(message, Message::Volume(value) if *value > 70)),
        "{slider_messages:?}"
    );
    let _ = app.update(Message::ToggleMute);
    assert!(app.muted);
    assert_eq!(app.volume, 65);
    let _ = app.update(Message::ToggleMute);
    assert!(!app.muted);
    assert_eq!(app.volume, 65);
    assert!(matches!(
        click(&app, &mut renderer, iced::Point::new(479., 155.)).as_slice(),
        [Message::CloseMiniVolume]
    ));
    let _ = app.update(Message::CloseMiniVolume);
    assert!(!app.mini.volume_open);
    Ok(())
}

#[test]
fn mini_player_lyrics_toggle_preserves_size_and_shares_lyrics_pane() -> anyhow::Result<()> {
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    app.mini = mini::Mini::default();
    app.mini.window = Some(iced::window::Id::unique());
    let size = app.mini.size();
    let _ = app.update(Message::ToggleMiniLyrics);
    assert_eq!(app.mini.mode(), mini::MiniMode::Lyrics);
    assert_eq!(app.mini.size(), size);
    assert!(app.lyrics.visible());
    let _ = app.update(Message::ToggleMiniLyrics);
    assert_eq!(app.mini.mode(), mini::MiniMode::NowPlaying);
    assert_eq!(app.mini.size(), size);
    assert!(!app.lyrics.visible());
    Ok(())
}

#[test]
fn mini_player_resize_messages_update_size_within_bounds() -> anyhow::Result<()> {
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    app.mini = mini::Mini::default();
    let id = iced::window::Id::unique();
    app.mini.window = Some(id);
    let _ = app.update(Message::WindowResized(id, iced::Size::new(700., 360.)));
    assert_eq!(app.mini.size(), iced::Size::new(700., 360.));
    let _ = app.update(Message::WindowResized(id, iced::Size::new(100., 20.)));
    assert_eq!(app.mini.size(), mini::MIN_WINDOW_SIZE);
    let _ = app.update(Message::WindowResized(id, iced::Size::new(2000., 2000.)));
    assert_eq!(app.mini.size(), mini::MIN_WINDOW_SIZE);
    let _ = app.update(Message::WindowResized(id, mini::MAX_WINDOW_SIZE));
    assert_eq!(app.mini.size(), mini::MAX_WINDOW_SIZE);
    Ok(())
}

#[test]
fn mini_player_window_is_single_instance_and_uses_shared_state() -> anyhow::Result<()> {
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    app.mini = mini::Mini::default();
    app.mini.window = None;
    app.queue = [QueueItem::Direct(Source::StereoCheck)]
        .into_iter()
        .collect();
    let _ = app.update(Message::OpenMiniPlayer);
    let first = app.mini.window.expect("mini window id");
    let _ = app.update(Message::OpenMiniPlayer);
    assert_eq!(app.mini.window, Some(first));
    let main = iced::window::Id::unique();
    let _ = app.update(Message::WindowCloseRequested(main));
    assert_eq!(app.mini.window, Some(first));
    let _ = app.update(Message::CloseMiniPlayer);
    assert_eq!(app.mini.window, Some(first));
    let _ = app.update(Message::WindowClosed(first));
    assert!(app.mini.window.is_none());
    Ok(())
}

#[test]
fn mini_player_mute_round_trips_the_existing_volume() -> anyhow::Result<()> {
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    assert_eq!(app.effective_volume(), 65);
    let _ = app.update(Message::ToggleMute);
    assert!(app.muted);
    assert_eq!(app.effective_volume(), 0);
    let _ = app.update(Message::Volume(40));
    assert!(!app.muted);
    assert_eq!(app.effective_volume(), 40);
    let _ = app.update(Message::Volume(0));
    assert_eq!(app.effective_volume(), 0);
    let _ = app.update(Message::ToggleMute);
    assert!(!app.muted);
    assert_eq!(app.volume, 40);
    let _ = app.update(Message::ToggleMute);
    assert_eq!(app.effective_volume(), 0);
    let _ = app.update(Message::ToggleMute);
    assert_eq!(app.effective_volume(), 40);
    Ok(())
}

#[test]
fn mini_player_renders_long_metadata_and_missing_artwork() -> anyhow::Result<()> {
    use iced_runtime::{
        UserInterface,
        core::{clipboard, mouse, renderer::Headless},
    };
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    app.mini = mini::Mini::default();
    app.mini.window = Some(iced::window::Id::unique());
    app.queue = [QueueItem::Direct(Source::StereoCheck)]
        .into_iter()
        .collect();
    app.artwork.details = Some(artwork::Details {
        title: Some(
            "An exceptionally long track title that has to fit inside the compact mini player without overflowing the layout"
                .into(),
        ),
        artist: Some(
            "An exceptionally long artist name that should be truncated instead of wrapping onto a second line"
                .into(),
        ),
        ..Default::default()
    });
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ))
    .expect("test renderer");
    for size in [
        mini::MIN_WINDOW_SIZE,
        mini::WINDOW_SIZE,
        mini::MAX_WINDOW_SIZE,
    ] {
        let _ = app.mini.resized(size);
        for track in [true, false] {
            if !track {
                app.queue = std::iter::empty::<QueueItem>().collect();
                app.artwork.details = None;
            }
            let mut ui =
                UserInterface::build(app.mini_view(), size, Default::default(), &mut renderer);
            let _ = ui.update(
                &[iced::Event::Window(iced::window::Event::RedrawRequested(
                    Instant::now(),
                ))],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut clipboard::Null,
                &mut Vec::new(),
            );
            ui.draw(
                &mut renderer,
                &app.theme,
                &iced::advanced::renderer::Style {
                    text_color: material::TEXT,
                },
                mouse::Cursor::Unavailable,
            );
        }
    }
    let _ = app.update(Message::ToggleMiniLyrics);
    assert_eq!(app.mini.mode(), mini::MiniMode::Lyrics);
    for size in [
        mini::MIN_WINDOW_SIZE,
        mini::WINDOW_SIZE,
        mini::MAX_WINDOW_SIZE,
    ] {
        let _ = app.mini.resized(size);
        let mut ui = UserInterface::build(app.mini_view(), size, Default::default(), &mut renderer);
        let _ = ui.update(
            &[iced::Event::Window(iced::window::Event::RedrawRequested(
                Instant::now(),
            ))],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard::Null,
            &mut Vec::new(),
        );
        ui.draw(
            &mut renderer,
            &app.theme,
            &iced::advanced::renderer::Style {
                text_color: material::TEXT,
            },
            mouse::Cursor::Unavailable,
        );
    }
    Ok(())
}

#[test]
fn equalizer_messages_update_shared_audio_settings() -> anyhow::Result<()> {
    let mut app = App::new(
        Theme::Dark,
        Player::new()?,
        std::iter::empty(),
        vec![OutputDevice::System],
    );
    app.equalizer = equalizer::Equalizer::default();
    let _ = app.update(Message::EqualizerPreset(equalizer::Preset::Rock));
    assert_eq!(app.player.equalizer_settings(), app.equalizer.settings());
    assert!(app.player.equalizer_settings().gains[0] > 0.0);
    let _ = app.update(Message::EqualizerBand(2, 7.5));
    assert_eq!(app.player.equalizer_settings().gains[2], 7.5);
    assert_eq!(app.equalizer.settings().gains[2], 7.5);
    let _ = app.update(Message::EqualizerBandReset(2));
    assert_eq!(app.player.equalizer_settings().gains[2], 0.0);
    let _ = app.update(Message::EqualizerEnabled(false));
    assert!(!app.player.equalizer_settings().enabled);
    let _ = app.update(Message::EqualizerPreventClipping(false));
    assert!(!app.player.equalizer_settings().prevent_clipping);
    let _ = app.update(Message::EqualizerResetAll);
    assert_eq!(app.player.equalizer_settings().gains, [0.0; 10]);
    Ok(())
}

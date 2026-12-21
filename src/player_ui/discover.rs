use super::{Message, artwork, background, dock, material};
use capsule::providers::youtube::{self, Track, VideoId, Youtube};
use iced::{
    Alignment, Color, ContentFit, Element, Fill, Task,
    widget::{
        Space, column, container, image, operation, row, scrollable, space::horizontal, text,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const FEATURED: usize = 6;
const FEATURED_CARD_INSET: f32 = 6.;
const PAGE_SIZE: usize = 9;
const FEATURED_SCROLL: &str = "discover-featured-songs";
const SONG_SCROLL: &str = "discover-songs";
const CACHE_FILE: &str = "discover-cache.json";
const CACHE_MAX_AGE: u64 = 7 * 24 * 60 * 60;
const CACHE_MAX_TRACKS: usize = 60;
const MUTED: Color = material::SECONDARY;

#[derive(Serialize, Deserialize)]
struct CachedDiscover {
    saved_at: u64,
    tracks: Vec<Track>,
}

#[derive(Debug, Clone, Default)]
enum Cover {
    #[default]
    Loading,
    Ready(image::Handle),
    Unavailable,
}
#[derive(Debug, Clone)]
pub(super) struct Pick {
    track: Track,
    cover: Cover,
}
#[derive(Default)]
enum State {
    #[default]
    Idle,
    Loading,
    Ready(Arc<[Pick]>),
    Failed(String),
}
#[derive(Debug, Clone)]
pub(super) enum Msg {
    FeaturedStep { forward: bool, width: f32 },
    FeaturedScrolled(f32),
    InterruptFeatured,
    InterruptSongs,
    SongPage { page: usize, width: f32 },
    SongScrolled { offset: f32, width: f32 },
    Snap { revision: u64, width: f32 },
    Animate(Instant),
}
#[derive(Default)]
pub(super) struct Pane {
    revision: u64,
    state: State,
    featured_offset: f32,
    song_offset: f32,
    song_page: usize,
    scroll_revision: u64,
    featured_motion: Option<super::motion::Spring>,
    song_motion: Option<super::motion::Spring>,
    artwork_error: bool,
    backdrop: Option<background::Tint>,
    refreshing: bool,
    error: Option<String>,
}
fn scroll(id: &'static str, x: f32) -> Task<Message> {
    operation::scroll_to(id, scrollable::AbsoluteOffset { x, y: 0. })
}
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn cache_path(dir: &Path) -> std::path::PathBuf {
    dir.join(CACHE_FILE)
}
fn read_cache(dir: &Path) -> Option<Vec<Track>> {
    let contents = std::fs::read_to_string(cache_path(dir)).ok()?;
    let cached: CachedDiscover = serde_json::from_str(&contents).ok()?;
    if unix_now().saturating_sub(cached.saved_at) > CACHE_MAX_AGE
        || cached.tracks.is_empty()
        || cached.tracks.len() > CACHE_MAX_TRACKS
    {
        return None;
    }
    let tracks: Vec<_> = cached
        .tracks
        .into_iter()
        .filter(|track| !track.title.trim().is_empty() && !track.artist.trim().is_empty())
        .collect();
    (!tracks.is_empty()).then_some(tracks)
}
fn write_cache(dir: &Path, tracks: &[Track]) {
    let Ok(mut file) = tempfile::NamedTempFile::new_in(dir) else {
        return;
    };
    let cached = CachedDiscover {
        saved_at: unix_now(),
        tracks: tracks.to_vec(),
    };
    if serde_json::to_writer(&mut file, &cached).is_err() {
        return;
    }
    use std::io::Write;
    if file.write_all(b"\n").is_err() {
        return;
    }
    let _ = file.persist(cache_path(dir));
}
fn persist_cache(tracks: Vec<Track>) {
    if cfg!(test) {
        return;
    }
    let Ok(dir) = capsule::library::data_dir() else {
        return;
    };
    std::thread::spawn(move || write_cache(&dir, &tracks));
}
fn card_width(width: f32) -> f32 {
    ((width - 24.) / 3.).clamp(174., 246.)
}
fn featured_cover(cover: image::Handle) -> image::Handle {
    let image::Handle::Rgba {
        width,
        height,
        pixels,
        ..
    } = cover
    else {
        return cover;
    };
    let rows = (width / 4 * 3).min(height);
    let stride = width as usize * 4;
    let start = ((height - rows) / 2) as usize * stride;
    // A Bytes slice would keep the discarded top and bottom rows alive.
    image::Handle::from_rgba(
        width,
        rows,
        pixels[start..start + rows as usize * stride].to_vec(),
    )
}

fn art(pick: &Pick, width: f32, height: f32) -> Element<'_, Message> {
    if matches!(pick.cover, Cover::Loading) {
        return super::skeleton::block(width, height);
    }
    if let Cover::Ready(cover) = &pick.cover {
        return image(cover)
            .width(width)
            .height(height)
            .content_fit(ContentFit::Cover)
            .border_radius(material::RADIUS)
            .into();
    }
    let label = "Cover unavailable";
    container(text(label).size(10).color(MUTED))
        .center_x(width)
        .center_y(height)
        .style(|_| container::Style {
            background: Some(Color::from_rgb8(27, 29, 32).into()),
            border: iced::Border::default().rounded(material::RADIUS),
            ..Default::default()
        })
        .into()
}
impl Pane {
    pub(super) fn load() -> Self {
        let mut pane = Self::default();
        if cfg!(test) {
            return pane;
        }
        if let Ok(dir) = capsule::library::data_dir()
            && let Some(tracks) = read_cache(&dir)
        {
            pane.state = State::Ready(Arc::from(
                tracks
                    .into_iter()
                    .map(|track| Pick {
                        track,
                        cover: Cover::Loading,
                    })
                    .collect::<Vec<_>>(),
            ));
        }
        pane
    }
    fn picks(&self) -> &[Pick] {
        if let State::Ready(picks) = &self.state {
            picks
        } else {
            &[]
        }
    }
    pub(super) fn tint(&self) -> Option<&background::Tint> {
        self.backdrop.as_ref()
    }
    pub(super) fn refresh(&mut self, provider: Arc<Youtube>) -> Task<Message> {
        if self.refreshing {
            return Task::none();
        }
        self.revision += 1;
        let revision = self.revision;
        self.refreshing = true;
        self.error = None;
        self.artwork_error = false;
        let initial = !matches!(self.state, State::Ready(_));
        if initial {
            self.state = State::Loading;
            self.backdrop = None;
            self.featured_offset = 0.;
            self.song_offset = 0.;
            self.song_page = 0;
            self.scroll_revision += 1;
            self.featured_motion = None;
            self.song_motion = None;
        }
        let fetch = Task::perform(
            async move {
                youtube::discover(provider)
                    .await
                    .map(|tracks| {
                        Arc::from(
                            tracks
                                .into_iter()
                                .map(|track| Pick {
                                    track,
                                    cover: Cover::Loading,
                                })
                                .collect::<Vec<_>>(),
                        )
                    })
                    .map_err(|e| e.to_string())
            },
            move |result| Message::DiscoverLoaded(revision, result),
        );
        if initial {
            Task::batch([scroll(FEATURED_SCROLL, 0.), scroll(SONG_SCROLL, 0.), fetch])
        } else {
            fetch
        }
    }
    pub(super) fn loaded(
        &mut self,
        revision: u64,
        result: Result<Arc<[Pick]>, String>,
    ) -> Task<Message> {
        if revision != self.revision {
            return Task::none();
        }
        let picks = match result {
            Ok(picks) => picks,
            Err(error) => {
                self.refreshing = false;
                if matches!(self.state, State::Ready(_)) {
                    self.error = Some(error);
                } else {
                    self.state = State::Failed(error);
                }
                return Task::none();
            }
        };
        self.refreshing = false;
        self.error = None;
        let previous_covers: std::collections::HashMap<VideoId, Cover> =
            if let State::Ready(previous) = &self.state {
                previous
                    .iter()
                    .filter_map(|pick| match &pick.cover {
                        Cover::Ready(_) => Some((pick.track.id.clone(), pick.cover.clone())),
                        _ => None,
                    })
                    .collect()
            } else {
                Default::default()
            };
        let mut picks = picks.to_vec();
        if !previous_covers.is_empty() {
            for pick in &mut picks {
                if matches!(pick.cover, Cover::Loading)
                    && let Some(cover) = previous_covers.get(&pick.track.id)
                {
                    pick.cover = cover.clone();
                }
            }
        }
        let picks: Arc<[Pick]> = Arc::from(picks);
        let tracks: Vec<Track> = picks.iter().map(|pick| pick.track.clone()).collect();
        persist_cache(tracks);
        let slots = Arc::new(tokio::sync::Semaphore::new(4));
        let client = Arc::new(artwork::CoverClient);
        let tasks = picks
            .iter()
            .enumerate()
            .filter(|(_, pick)| matches!(pick.cover, Cover::Loading))
            .map(|(index, pick)| {
                let client = Arc::clone(&client);
                let side = if index < FEATURED { 512 } else { 128 };
                let track = pick.track.clone();
                let slots = slots.clone();
                Task::perform(
                    async move {
                        let id = track.id.clone();
                        let result = match slots.acquire_owned().await {
                            Ok(_permit) => tokio::task::spawn_blocking(move || {
                                let cover = artwork::youtube_cover(&client, &track, side)?;
                                Ok(if index < FEATURED {
                                    cover.map(featured_cover)
                                } else {
                                    cover
                                })
                            })
                            .await
                            .map_err(|e| e.to_string())
                            .and_then(|r| r),
                            Err(e) => Err(e.to_string()),
                        };
                        (id, result)
                    },
                    move |(id, result)| Message::DiscoverCover(revision, id, result),
                )
            })
            .collect::<Vec<_>>();
        self.featured_offset = 0.;
        self.song_offset = 0.;
        self.song_page = 0;
        self.scroll_revision += 1;
        self.featured_motion = None;
        self.song_motion = None;
        self.backdrop = picks.first().and_then(|pick| match &pick.cover {
            Cover::Ready(cover) => background::tint(cover),
            _ => None,
        });
        self.state = State::Ready(picks);
        Task::batch([
            scroll(FEATURED_SCROLL, 0.),
            scroll(SONG_SCROLL, 0.),
            Task::batch(tasks),
        ])
    }
    pub(super) fn cover(
        &mut self,
        revision: u64,
        id: &VideoId,
        result: Result<Option<image::Handle>, String>,
    ) {
        if revision != self.revision {
            return;
        }
        if let State::Ready(picks) = &mut self.state
            && let Some(index) = picks.iter().position(|p| &p.track.id == id)
        {
            let cover = match result {
                Ok(Some(cover)) => Cover::Ready(cover),
                _ => {
                    self.artwork_error = true;
                    Cover::Unavailable
                }
            };
            if index == 0 {
                self.backdrop = match &cover {
                    Cover::Ready(cover) => background::tint(cover),
                    _ => None,
                };
            }
            Arc::make_mut(picks)[index].cover = cover;
        }
    }

    pub(super) fn track(&self, revision: u64, index: usize) -> Option<&Track> {
        if revision != self.revision {
            return None;
        }
        self.picks().get(index).map(|p| &p.track)
    }
    pub(super) fn update(&mut self, msg: Msg) -> Task<Message> {
        match msg {
            Msg::FeaturedScrolled(offset) => self.featured_offset = offset,
            Msg::InterruptFeatured => self.featured_motion = None,
            Msg::InterruptSongs => self.song_motion = None,
            Msg::FeaturedStep { forward, width } => {
                let stride = card_width(width) + 12.;
                let from = self.featured_offset;
                let max = (stride * self.picks().len().min(FEATURED) as f32 - 12. - width).max(0.);
                let spring = self
                    .featured_motion
                    .get_or_insert_with(|| super::motion::Spring::new(from, 28., 0.35));
                let target =
                    (spring.target() + if forward { stride } else { -stride }).clamp(0., max);
                spring.retarget(target, Instant::now());
            }
            Msg::SongPage { page, width } if page < 2 => {
                self.song_page = page;
                self.scroll_revision += 1;
                let spring = self
                    .song_motion
                    .get_or_insert_with(|| super::motion::Spring::new(self.song_offset, 28., 0.35));
                spring.retarget(page as f32 * width, Instant::now());
            }
            Msg::SongScrolled { offset, width } => {
                self.song_offset = offset;
                if self.song_motion.is_some() {
                    return Task::none();
                }
                self.song_page = usize::from(offset >= width * 0.5);
                self.scroll_revision += 1;
                let revision = self.scroll_revision;
                return Task::perform(
                    async move {
                        tokio::time::sleep(Duration::from_millis(160)).await;
                        Msg::Snap { revision, width }
                    },
                    Message::Discover,
                );
            }
            Msg::Snap { revision, width }
                if revision == self.scroll_revision && self.song_motion.is_none() =>
            {
                let to = self.song_page as f32 * width;
                if (to - self.song_offset).abs() > 0.5 {
                    return self.update(Msg::SongPage {
                        page: self.song_page,
                        width,
                    });
                }
            }
            Msg::Animate(now) => {
                let mut tasks = Vec::new();
                for (id, motion, offset) in [
                    (
                        FEATURED_SCROLL,
                        &mut self.featured_motion,
                        &mut self.featured_offset,
                    ),
                    (SONG_SCROLL, &mut self.song_motion, &mut self.song_offset),
                ] {
                    if let Some(current) = motion {
                        current.step(now);
                        *offset = current.value();
                        tasks.push(scroll(id, *offset));
                        if !current.active() {
                            *motion = None;
                        }
                    }
                }
                return Task::batch(tasks);
            }
            _ => {}
        }
        Task::none()
    }

    pub(super) fn animating(&self) -> bool {
        self.featured_motion.is_some() || self.song_motion.is_some()
    }

    pub(super) fn frame(&mut self, now: Instant) -> Task<Message> {
        if self.animating() {
            self.update(Msg::Animate(now))
        } else {
            Task::none()
        }
    }

    fn song<'a>(&'a self, index: usize, pick: &'a Pick, compact: bool) -> Element<'a, Message> {
        let title = column![
            text(&pick.track.title)
                .size(13)
                .font(material::HEADING)
                .wrapping(text::Wrapping::None),
            text(&pick.track.artist)
                .size(12)
                .color(MUTED)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(4);
        let side = if compact { 32. } else { 44. };
        let content = row![
            art(pick, side, side),
            container(title).width(Fill).clip(true),
            dock::icon!("play").width(12).height(12),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let button = material::button(content)
            .padding(8)
            .width(Fill)
            .style(material::text_button)
            .on_press(Message::DiscoverPlay {
                revision: self.revision,
                index,
            });
        let content = row![
            button,
            dock::save_button(move || capsule::library::playlists::SavedTrack::YouTube(
                pick.track.clone()
            ))
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        super::context::row(content, move |point| {
            Message::TrackMenu(
                capsule::library::playlists::SavedTrack::YouTube(pick.track.clone()),
                point,
            )
        })
    }
    pub(super) fn view(&self, pane_width: f32) -> Element<'_, Message> {
        let width = (pane_width - 26.).max(220.);
        let arrow = |forward, msg| {
            dock::control(
                if forward {
                    dock::icon!("chevron-right")
                } else {
                    dock::icon!("chevron-left")
                },
                if forward { "Next" } else { "Previous" },
                msg,
                false,
                false,
            )
        };
        let mut page = column![
            row![
                text("Discover")
                    .size(30)
                    .font(material::HEADING)
                    .line_height(1.12),
                horizontal(),
                material::button(if self.refreshing {
                    "Refreshing..."
                } else {
                    "Refresh picks"
                })
                .style(dock::soft_button)
                .on_press_maybe((!self.refreshing).then_some(Message::RefreshDiscover)),
            ]
            .align_y(Alignment::Center)
        ]
        .spacing(12);
        if let Some(error) = &self.error {
            page = page.push(text(error).size(12).color(MUTED));
        }
        match &self.state {
            State::Failed(error) => {
                return page
                    .push(text(error).size(13))
                    .push(material::button("Try again").on_press(Message::RefreshDiscover))
                    .into();
            }
            State::Idle | State::Loading => {
                let side = card_width(width);
                let cover_width = side - 2. * FEATURED_CARD_INSET;
                let cards = (0..FEATURED).fold(row![].spacing(12), |cards, _| {
                    cards.push(
                        container(
                            column![
                                super::skeleton::block(cover_width, cover_width * 0.75),
                                super::skeleton::block(cover_width * 0.75, 16.),
                                super::skeleton::block(cover_width * 0.45, 12.),
                            ]
                            .spacing(10),
                        )
                        .padding(FEATURED_CARD_INSET)
                        .width(side),
                    )
                });
                let mut grid = column![].spacing(8);
                for _ in 0..3 {
                    grid = grid.push((0..3).fold(row![].spacing(12), |line, _| {
                        line.push(
                            container(super::skeleton::song(if width < 620. { 32. } else { 44. }))
                                .padding(8)
                                .width((width - 24.) / 3.),
                        )
                    }));
                }
                return material::scrollable(
                    page.push(
                        text("For your next listen")
                            .size(21)
                            .font(material::HEADING),
                    )
                    .push(material::scrollable(cards).width(width).direction(
                        scrollable::Direction::Horizontal(scrollable::Scrollbar::hidden()),
                    ))
                    .push(text("More to explore").size(21).font(material::HEADING))
                    .push(grid)
                    .padding(iced::Padding::default().left(5).right(18)),
                )
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::hidden(),
                ))
                .into();
            }
            _ => {}
        }
        if self.artwork_error {
            page = page.push(
                text("Some covers are unavailable. Refresh to retry.")
                    .size(12)
                    .color(MUTED),
            );
        }
        let count = self.picks().len().min(FEATURED);
        page = page.push(
            row![
                text("For your next listen")
                    .size(21)
                    .font(material::HEADING),
                horizontal(),
                arrow(
                    false,
                    (self.featured_offset > 0.5).then_some(Message::Discover(Msg::FeaturedStep {
                        forward: false,
                        width
                    }))
                ),
                arrow(
                    true,
                    (self.featured_offset
                        < (card_width(width) + 12.) * count as f32 - 12. - width - 0.5)
                        .then_some(Message::Discover(Msg::FeaturedStep {
                            forward: true,
                            width
                        }))
                ),
            ]
            .align_y(Alignment::Center)
            .spacing(5),
        );
        let card_width = card_width(width);
        let cover_width = card_width - 2. * FEATURED_CARD_INSET;
        let cards = self.picks().iter().take(FEATURED).enumerate().fold(
            row![].spacing(12),
            |cards, (index, pick)| {
                cards.push(super::context::row(
                    column![
                        material::button(
                            column![
                                art(pick, cover_width, cover_width * 0.75),
                                container(
                                    column![
                                        text(&pick.track.title)
                                            .size(16)
                                            .font(material::HEADING)
                                            .wrapping(text::Wrapping::None),
                                        text(&pick.track.artist)
                                            .size(12)
                                            .color(MUTED)
                                            .wrapping(text::Wrapping::None),
                                    ]
                                    .spacing(5)
                                )
                                .padding([0., 4.])
                                .width(cover_width)
                                .clip(true),
                            ]
                            .spacing(10),
                        )
                        .style(material::text_button)
                        .padding(FEATURED_CARD_INSET)
                        .width(card_width)
                        .on_press(Message::DiscoverPlay {
                            revision: self.revision,
                            index,
                        }),
                        dock::save_button(
                            move || capsule::library::playlists::SavedTrack::YouTube(
                                pick.track.clone()
                            )
                        )
                    ]
                    .spacing(4),
                    move |point| {
                        Message::TrackMenu(
                            capsule::library::playlists::SavedTrack::YouTube(pick.track.clone()),
                            point,
                        )
                    },
                ))
            },
        );
        page = page.push(super::motion::visual::observe_scroll(
            material::scrollable(cards)
                .width(width)
                .id(FEATURED_SCROLL)
                .direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::hidden(),
                ))
                .on_scroll(|viewport| {
                    Message::Discover(Msg::FeaturedScrolled(viewport.absolute_offset().x))
                }),
            self.featured_motion
                .is_some()
                .then_some(Message::Discover(Msg::InterruptFeatured)),
        ));
        let page_control = |page| Message::Discover(Msg::SongPage { page, width });
        page = page.push(
            row![
                text("More to explore").size(21).font(material::HEADING),
                horizontal(),
                text(format!("{} / 2", self.song_page + 1))
                    .size(12)
                    .color(MUTED),
                arrow(false, (self.song_page > 0).then(|| page_control(0))),
                arrow(true, (self.song_page == 0).then(|| page_control(1))),
            ]
            .align_y(Alignment::Center)
            .spacing(5),
        );
        let songs = &self.picks()[count..];
        let mut pages = row![];
        for page_index in 0..2 {
            if songs.len() <= page_index * PAGE_SIZE {
                pages = pages.push(
                    container(
                        text("No more songs in this selection.")
                            .size(13)
                            .color(MUTED),
                    )
                    .width(width)
                    .height(196)
                    .center_y(196),
                );
                continue;
            }
            let mut grid = column![].spacing(8).width(width);
            for r in 0..3 {
                let mut line = row![].spacing(12);
                for c in 0..3 {
                    let index = page_index * PAGE_SIZE + r * 3 + c;
                    let slot = match songs.get(index) {
                        Some(pick) => self.song(count + index, pick, width < 620.),
                        None => container(Space::new().height(44)).padding(8).into(),
                    };
                    line = line.push(container(slot).width((width - 24.) / 3.));
                }
                grid = grid.push(line);
            }
            pages = pages.push(grid);
        }
        page = page.push(super::motion::visual::observe_scroll(
            material::scrollable(pages)
                .width(width)
                .id(SONG_SCROLL)
                .direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::hidden(),
                ))
                .on_scroll(move |viewport| {
                    Message::Discover(Msg::SongScrolled {
                        offset: viewport.absolute_offset().x,
                        width,
                    })
                }),
            self.song_motion
                .is_some()
                .then_some(Message::Discover(Msg::InterruptSongs)),
        ));
        page = page.push(
            container(
                row![
                    material::button("1")
                        .style(if self.song_page == 0 {
                            material::selected_button
                        } else {
                            material::secondary_button
                        })
                        .on_press(page_control(0)),
                    material::button("2")
                        .style(if self.song_page == 1 {
                            material::selected_button
                        } else {
                            material::secondary_button
                        })
                        .on_press(page_control(1)),
                ]
                .spacing(6),
            )
            .align_right(Fill),
        );
        material::scrollable(page.padding(iced::Padding::default().left(5).right(18)))
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::hidden(),
            ))
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn featured_art_uses_the_center_rows_for_the_card() {
        let cover = image::Handle::from_rgba(8, 8, (0..=255u8).collect::<Vec<_>>());
        let image::Handle::Rgba {
            width,
            height,
            pixels,
            ..
        } = featured_cover(cover)
        else {
            panic!("expected RGBA artwork");
        };
        assert_eq!((width, height), (8, 6));
        assert_eq!(pixels.len(), 8 * 6 * 4);
        assert_eq!((pixels[0], pixels[pixels.len() - 1]), (32, 223));
    }

    fn fixture() -> Pane {
        let picks = (0..24)
            .map(|i| Pick {
                track: Track {
                    id: format!("{i:011}").try_into().unwrap(),
                    title: format!("Song {i}"),
                    artist: format!("Artist {i}"),
                    album: None,
                    thumbnail: None,
                    duration: Some(Duration::from_secs(180)),
                },
                cover: Cover::Loading,
            })
            .collect::<Vec<_>>();
        Pane {
            revision: 3,
            state: State::Ready(Arc::from(picks)),
            ..Default::default()
        }
    }
    #[test]
    fn unavailable_art_is_never_replaced_by_generated_content() {
        let mut pane = fixture();
        let id = pane.picks()[0].track.id.clone();
        pane.cover(3, &id, Ok(None));
        assert!(matches!(pane.picks()[0].cover, Cover::Unavailable));
        let actual = image::Handle::from_rgba(1, 1, vec![30, 60, 90, 255]);
        pane.cover(2, &id, Ok(Some(actual.clone())));
        assert!(matches!(pane.picks()[0].cover, Cover::Unavailable));
        pane.cover(3, &id, Ok(Some(actual.clone())));
        assert!(matches!(&pane.picks()[0].cover, Cover::Ready(cover) if cover == &actual));
        assert!(pane.track(2, 0).is_none());
        assert!(pane.track(3, 24).is_none());
    }
    #[test]
    fn both_song_pages_and_featured_carousel_scroll() {
        let mut pane = fixture();
        let _ = pane.update(Msg::SongPage {
            page: 1,
            width: 820.,
        });
        let _ = pane.update(Msg::Animate(Instant::now() + Duration::from_secs(1)));
        assert_eq!(pane.song_page, 1);
        assert_eq!(pane.song_offset, 820.);
        let _ = pane.update(Msg::FeaturedStep {
            forward: true,
            width: 820.,
        });
        let _ = pane.update(Msg::Animate(Instant::now() + Duration::from_secs(1)));
        assert!(pane.featured_offset > 0.);
    }
    #[test]
    fn featured_cards_and_grid_rows_play_individual_songs() {
        use iced_runtime::{
            UserInterface,
            core::{clipboard, mouse, renderer::Headless},
        };
        let pane = fixture();
        let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
            iced::Font::DEFAULT,
            iced::Pixels(13.),
            Some("tiny-skia"),
        ))
        .expect("test renderer");
        for (point, index) in [
            (iced::Point::new(100., 150.), 0),
            (iced::Point::new(150., 410.), 6),
        ] {
            let mut ui = UserInterface::build(
                pane.view(860.),
                iced::Size::new(860., 700.),
                Default::default(),
                &mut renderer,
            );
            let mut messages = Vec::new();
            let _ = ui.update(
                &[
                    iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ],
                mouse::Cursor::Available(point),
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            assert!(
                messages.iter().any(
                    |m| matches!(m, Message::DiscoverPlay { revision: 3, index: i } if *i == index)
                ),
                "song {index} is playable"
            );
        }
    }
    #[test]
    fn backdrop_follows_only_the_first_cover_and_discards_previous_refreshes() {
        let mut pane = fixture();
        let first = pane.picks()[0].track.id.clone();
        let second = pane.picks()[1].track.id.clone();
        let cover = || image::Handle::from_rgba(4, 4, vec![120; 4 * 4 * 4]);
        pane.cover(3, &second, Ok(Some(cover())));
        assert!(pane.tint().is_none());
        pane.cover(3, &first, Ok(Some(cover())));
        let backdrop = pane.tint().expect("first cover colors").canvas.clone();
        pane.cover(3, &second, Ok(Some(cover())));
        assert_eq!(pane.tint().map(|tint| &tint.canvas), Some(&backdrop));
        let _ = pane.refresh(Arc::new(Youtube::default()));
        assert!(pane.refreshing);
        assert_eq!(pane.tint().map(|tint| &tint.canvas), Some(&backdrop));
        pane.cover(3, &first, Ok(Some(cover())));
        assert_eq!(pane.tint().map(|tint| &tint.canvas), Some(&backdrop));
    }
    #[test]
    fn discover_cache_round_trips_tracks() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let tracks = vec![Track {
            id: "V_Ydoe4Q-Gg".to_owned().try_into().unwrap(),
            title: "Cached Song".into(),
            artist: "Cached Artist".into(),
            album: Some("Cached Album".into()),
            thumbnail: Some("https://example.test/cover.jpg".into()),
            duration: Some(Duration::from_secs(123)),
        }];
        write_cache(dir.path(), &tracks);
        let loaded = read_cache(dir.path()).expect("cached tracks");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].title, "Cached Song");
        assert_eq!(loaded[0].album.as_deref(), Some("Cached Album"));
        std::fs::write(cache_path(dir.path()), "{ broken")?;
        assert!(read_cache(dir.path()).is_none());
        Ok(())
    }
    #[test]
    fn playing_cover_tint_follows_navigation_and_ignores_stale_artwork() -> anyhow::Result<()> {
        use super::super::{App, QueueItem, Screen, Source, artwork};
        use std::path::PathBuf;
        let mut app = App::new(
            iced::Theme::Dark,
            capsule::audio::Player::new()?,
            std::iter::empty(),
            vec![capsule::audio::OutputDevice::System],
        );
        app.discover = fixture();
        let id = app.discover.picks()[0].track.id.clone();
        app.discover.cover(
            3,
            &id,
            Ok(Some(image::Handle::from_rgba(
                1,
                1,
                vec![40, 120, 180, 255],
            ))),
        );
        let discover = app.backdrop().expect("idle Discover tint").clone();
        let first = PathBuf::from("first.wav");
        let second = PathBuf::from("second.wav");
        app.queue = [first.clone(), second.clone()]
            .into_iter()
            .map(Source::File)
            .map(QueueItem::Direct)
            .collect();
        let _ = app.update(Message::Tick);
        assert!(app.backdrop().is_none());
        let _ = app.update(Message::Frame(Instant::now() + Duration::from_secs(1)));
        assert_eq!(app.theme.palette().primary, background::FALLBACK_ACCENT);

        let details = |pixel: Vec<u8>| {
            Ok(artwork::Details {
                art: Some(artwork::Sleeve {
                    cover: image::Handle::from_rgba(1, 1, pixel),
                    source_url: None,
                }),
                ..Default::default()
            })
        };
        let _ = app.update(Message::Artwork(
            artwork::Key::File(first.clone()),
            details(vec![20, 45, 10, 255]),
        ));
        let _ = app.update(Message::Frame(Instant::now() + Duration::from_secs(1)));
        let tint = app.backdrop().expect("playing cover tint").clone();
        let accent = app.theme.palette().primary;
        assert_ne!(tint, discover);
        assert!(accent.g > accent.r && accent.g > accent.b);
        for screen in [
            Screen::Discover,
            Screen::Library,
            Screen::Playlists,
            Screen::Player,
            Screen::Lyrics,
            Screen::Audio,
            Screen::Settings,
        ] {
            app.screen = screen;
            assert_eq!(app.backdrop(), Some(&tint));
        }
        assert!(app.queue.select(1));
        let _ = app.update(Message::Tick);
        assert!(app.backdrop().is_none());
        let _ = app.update(Message::Artwork(
            artwork::Key::File(first),
            details(vec![20, 45, 10, 255]),
        ));
        assert!(app.backdrop().is_none());
        let _ = app.update(Message::Artwork(
            artwork::Key::File(second),
            details(vec![0, 0, 0, 255]),
        ));
        assert!(app.backdrop().is_some());
        let _ = app.update(Message::Frame(Instant::now() + Duration::from_secs(1)));
        let neutral = app.theme.palette().primary;
        assert_eq!(neutral.r, neutral.g);
        assert_eq!(neutral.g, neutral.b);
        assert!(neutral.r >= 0.7);
        Ok(())
    }
    #[test]
    fn only_loaded_discover_songs_can_be_activated() {
        use iced_runtime::{
            UserInterface,
            core::{clipboard, mouse, renderer::Headless},
        };
        let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
            iced::Font::DEFAULT,
            iced::Pixels(13.),
            Some("tiny-skia"),
        ))
        .expect("test renderer");
        for (state, playable) in [
            (State::Loading, false),
            (fixture().state, true),
            (State::Failed(String::from("Offline")), false),
        ] {
            let pane = Pane {
                state,
                revision: 3,
                ..Default::default()
            };
            let mut ui = UserInterface::build(
                pane.view(860.),
                iced::Size::new(860., 700.),
                Default::default(),
                &mut renderer,
            );
            let mut messages = Vec::new();
            let _ = ui.update(
                &[
                    iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ],
                mouse::Cursor::Available(iced::Point::new(100., 150.)),
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            assert_eq!(
                messages
                    .iter()
                    .any(|message| matches!(message, Message::DiscoverPlay { .. })),
                playable
            );
        }
    }
}

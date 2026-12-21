use super::{
    App, DockPopup, Message, QueueItem, Screen, Transport, clock, material,
    motion::{Control, visual},
};
use iced::{
    Alignment, Border,
    widget::{Space, image, stack, tooltip},
};
use iced::{
    Color, Element, Length,
    widget::{
        button, column, container, pick_list, row, rule::horizontal as horizontal_rule, slider,
        space::horizontal as horizontal_space, text, vertical_slider,
    },
};
use std::time::Duration;

pub(super) const OUTER_MARGIN: f32 = 10.;
pub(super) const SIDEBAR_WIDTH: f32 = 152.;
const DOCK_HEIGHT: f32 = 72.;
pub(super) const DOCK_INSET: f32 = DOCK_HEIGHT + OUTER_MARGIN;
const QUEUE_WIDTH: f32 = 244.;

/// Artwork and caption sizes with room for the queue and dock.
pub(super) fn now_playing_metrics(
    window: iced::Size,
    stage_width: f32,
    queue_open: bool,
) -> (f32, f32) {
    let mut side = (window.height * 0.46)
        .min(stage_width * 0.55)
        .min(window.height - 280.)
        .max(96.);
    if queue_open {
        let clearance = (stage_width / 2. - (QUEUE_WIDTH + 28.)) * 2.;
        side = side.min(clearance.max(240.));
    }
    let caption = (side * 1.35).min(stage_width).max(side);
    (side, caption)
}

const MUTED: Color = material::SECONDARY;
const SECONDARY: Color = material::TEXT;

pub(super) fn soft_button(theme: &iced::Theme, status: button::Status) -> button::Style {
    material::raised_button(theme, status)
}

macro_rules! icon {
    ($name:literal) => {
        iced::widget::svg(iced::widget::svg::Handle::from_memory(
            include_bytes!(concat!("../../assets/icons/", $name, ".svg")).as_slice(),
        ))
        .width(16)
        .height(16)
    };
}

pub(super) use icon;

pub(super) fn control<'a, M: Clone + 'a>(
    glyph: iced::widget::Svg<'a>,
    label: &'a str,
    msg: Option<M>,
    primary: bool,
    active: bool,
) -> Element<'a, M> {
    control_face(
        glyph,
        label,
        msg.is_some(),
        move |button| button.on_press_maybe(msg),
        primary,
        active,
        None,
    )
}

pub(super) fn save_button<'a>(
    track: impl Fn() -> capsule::library::playlists::SavedTrack + 'a,
) -> Element<'a, Message> {
    control_face(
        icon!("playlist-add"),
        "Add to playlist",
        true,
        move |button| button.on_press_with(move || Message::SaveTrack(track())),
        false,
        false,
        None,
    )
}

pub(super) fn queue_button<'a>(
    track: impl Fn() -> capsule::library::playlists::SavedTrack + 'a,
) -> Element<'a, Message> {
    control_face(
        icon!("queue"),
        "Add to queue",
        true,
        move |button| button.on_press_with(move || Message::Enqueue(track())),
        false,
        false,
        None,
    )
}

fn control_face<'a, M: Clone + 'a>(
    glyph: iced::widget::Svg<'a>,
    label: &'a str,
    enabled: bool,
    bind: impl FnOnce(iced::widget::Button<'a, M>) -> iced::widget::Button<'a, M>,
    primary: bool,
    active: bool,
    motion_hover: Option<f32>,
) -> Element<'a, M> {
    let size = if primary { 34 } else { 27 };
    let face = glyph.opacity(if enabled { 1. } else { 0.38_f32 });
    let b = super::material::button(
        container(face)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(size)
    .height(size)
    .padding(0)
    .style(move |theme, state| {
        let hover = motion_hover.unwrap_or({
            if matches!(state, button::Status::Hovered | button::Status::Pressed) {
                1.
            } else {
                0.
            }
        });
        let fill = if primary && !matches!(state, button::Status::Disabled) {
            Some(material::selection(theme, 0.29 + hover * 0.09))
        } else if primary {
            Some(material::glaze(0.12, 0.05))
        } else if active {
            Some(material::selection(theme, 0.22 + hover * 0.09))
        } else if hover > 0. {
            Some(material::glaze(0.16 * hover, 0.05 * hover))
        } else {
            None
        };
        button::Style {
            background: fill,
            text_color: if matches!(state, button::Status::Disabled) {
                Color::from_rgb8(113, 110, 127)
            } else if active {
                SECONDARY
            } else {
                Color::WHITE
            },
            border: Border {
                radius: if primary { 17. } else { 8. }.into(),
                width: if primary { 1.0 } else { 0.0 },
                color: Color::from_rgba(1., 1., 1., 0.21 + 0.09 * hover),
            },
            shadow: if primary || active {
                iced::Shadow {
                    color: Color::from_rgba(0., 0., 0., 0.28),
                    offset: iced::Vector::new(0., 2.),
                    blur_radius: 8.,
                }
            } else {
                iced::Shadow::default()
            },
            ..Default::default()
        }
    });
    let b = bind(b);
    tooltip(b, text(label).size(13), tooltip::Position::Top)
        .gap(6)
        .style(super::material::tooltip)
        .into()
}

impl App {
    fn rail_amount(&self) -> f32 {
        if self.motion.rail.active() {
            self.motion.rail.value().clamp(0., 1.)
        } else if self.sidebar_expanded {
            1.
        } else {
            0.
        }
    }

    fn sidebar_width(&self) -> f32 {
        let expanded = if self.window_size.width < 760. {
            112.
        } else {
            SIDEBAR_WIDTH
        };
        52. + (expanded - 52.) * self.rail_amount()
    }

    fn save_current_button(&self) -> Element<'_, Message> {
        let key = Control::Transport(9);
        let (hover, press) = self.motion.sample(key);
        let item = self.queue.current();
        let button = control_face(
            icon!("playlist-add"),
            "Add to playlist",
            item.is_some(),
            move |button| match item {
                Some(item) => button.on_press_with(move || Message::SaveTrack(item.saved())),
                None => button,
            },
            false,
            false,
            Some(hover),
        );
        visual::detent(button, key, press, item.is_some())
    }

    fn transport_control<'a>(
        &self,
        index: u8,
        glyph: iced::widget::Svg<'a>,
        label: &'a str,
        msg: Option<Message>,
        primary: bool,
        active: bool,
    ) -> Element<'a, Message> {
        let key = Control::Transport(index);
        let (hover, press) = self.motion.sample(key);
        let enabled = msg.is_some();
        visual::detent(
            control_face(
                glyph,
                label,
                msg.is_some(),
                move |button| button.on_press_maybe(msg),
                primary,
                active,
                Some(hover),
            ),
            key,
            press,
            enabled,
        )
    }

    fn content_width(&self) -> f32 {
        self.window_size.width - self.sidebar_width() - 3. * OUTER_MARGIN
    }

    pub(super) fn shell(&self) -> Element<'_, Message> {
        if self.screen == Screen::SplitPlayer {
            return self.split_player();
        }

        let compact = self.window_size.width < 760.;
        let pane_padding = if compact { 12. } else { 18. };
        let pane_width = self.content_width() - 2. * pane_padding;
        let busy = self.screen == Screen::Playlists && self.playlists.busy();
        let rail = self.rail_amount();
        let icon_width = 40. - 13. * rail;
        let nav = |index,
                   symbol: iced::widget::Svg<'static>,
                   name: &'static str,
                   screen,
                   msg|
         -> Element<'_, Message> {
            let top_group = index < 4;
            let active = if top_group {
                self.navigation_index() == Some(index)
            } else {
                Some(self.screen) == screen
            };
            let key = Control::Navigation(index);
            let (hover, press) = self.motion.sample(key);
            let face = row![
                container(symbol).center_x(icon_width),
                container(
                    text(name)
                        .size(13)
                        .font(if active {
                            material::HEADING
                        } else {
                            material::TYPE
                        })
                        .color(Color {
                            a: rail,
                            ..if active { material::TEXT } else { MUTED }
                        })
                        .wrapping(text::Wrapping::None)
                )
                .clip(true)
                .width(Length::Fill),
            ]
            .align_y(Alignment::Center);
            let enabled = !busy && (!active || index == 0);
            let button = material::button(container(face).center_y(Length::Fill))
                .width(Length::Fill)
                .height(34)
                .padding(0)
                .on_press_maybe(enabled.then_some(msg))
                .style(move |theme, _| {
                    if active && !top_group {
                        return material::selected_button(theme, button::Status::Active);
                    }
                    let mut style = material::text_button(theme, button::Status::Active);
                    if hover > 0. {
                        style.background = Some(material::glaze(0.14 * hover, 0.045 * hover));
                    }
                    style.border = Border::default().rounded(10.);
                    style
                });
            let button = visual::detent(button, key, press, enabled);
            if rail < 0.35 {
                tooltip(
                    button,
                    text(if index == 0 { "Search (Ctrl+K)" } else { name }).size(13),
                    tooltip::Position::Right,
                )
                .style(material::tooltip)
                .into()
            } else {
                button
            }
        };
        let key = Control::Rail;
        let (hover, press) = self.motion.sample(key);
        let toggle = tooltip(
            visual::detent(
                material::button(
                    container(icon!("sidebar"))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .width(30)
                .height(30)
                .padding(0)
                .style(move |theme, _| {
                    let mut style = material::text_button(theme, button::Status::Active);
                    if hover > 0. {
                        style.background = Some(material::glaze(0.18 * hover, 0.07 * hover));
                    }
                    style
                })
                .on_press(Message::ToggleSidebar),
                key,
                press,
                true,
            ),
            text(if self.sidebar_expanded {
                "Collapse sidebar"
            } else {
                "Expand sidebar"
            })
            .size(13),
            tooltip::Position::Bottom,
        )
        .style(material::tooltip);
        let header = row![
            container(
                text("capsule")
                    .size(if compact { 14 } else { 17 })
                    .font(material::HEADING)
                    .color(Color {
                        a: rail,
                        ..material::TEXT
                    })
                    .wrapping(text::Wrapping::None)
            )
            .clip(true)
            .width(Length::Fill),
            toggle,
            Space::new().width(5. * (1. - rail)),
        ]
        .padding([0, 1])
        .align_y(Alignment::Center);
        let label = |title| {
            container(text(title).size(11).color(Color { a: rail, ..MUTED }))
                .padding(iced::Padding::default().left(icon_width))
                .align_y(Alignment::Center)
                .height((23. * rail - 5.).max(0.))
                .clip(true)
        };
        let nav_group = column![
            nav(
                0,
                icon!("search"),
                "Search",
                None,
                Message::Search(super::search::Msg::Open)
            ),
            nav(
                1,
                icon!("discover"),
                "Discover",
                Some(Screen::Discover),
                Message::ShowDiscover
            ),
            nav(
                2,
                icon!("library"),
                "Library",
                Some(Screen::Library),
                Message::ShowLibrary
            ),
            nav(
                3,
                icon!("playlists"),
                "Playlists",
                Some(Screen::Playlists),
                Message::ShowPlaylists
            ),
        ]
        .spacing(5);
        let indicator_opacity = self.motion.navigation_opacity.value().clamp(0., 1.);
        let indicator = container(Space::new())
            .height(34)
            .width(Length::Fill)
            .style(move |theme: &iced::Theme| container::Style {
                background: Some(material::selection(theme, 0.23 * indicator_opacity)),
                border: Border {
                    radius: 10_f32.into(),
                    width: 1.,
                    color: Color {
                        a: 0.28 * indicator_opacity,
                        ..theme.palette().primary
                    },
                },
                ..Default::default()
            });
        let indicator = visual::effect(
            indicator,
            1.,
            iced::Vector::new(0., 39. * self.motion.navigation.value().clamp(0., 3.)),
            1.,
            false,
        );
        let sidebar = material::panel(
            self.appearance,
            column![
                header,
                (rail > 0.31).then(|| label("Browse")),
                stack![nav_group].push_under(indicator),
                Space::new().height(Length::Fill),
                (rail > 0.31).then(|| label("Controls")),
                nav(4, icon!("folder"), "Open files", None, Message::Browse),
                nav(
                    5,
                    icon!("audio"),
                    "Audio",
                    Some(Screen::Audio),
                    Message::AudioSettings
                ),
                nav(
                    6,
                    icon!("settings"),
                    "Settings",
                    Some(Screen::Settings),
                    Message::ShowSettings
                ),
            ]
            .spacing(5),
            [8., 6. + 3. * rail],
            self.sidebar_width(),
            Length::Fill,
        );
        let body = stack![self.screen_layer(self.screen, pane_width, false)];
        let body = body.extend(
            Screen::ALL
                .into_iter()
                .filter(|&screen| {
                    screen != self.screen
                        && self.motion.views[screen as usize].active()
                        && screen != Screen::SplitPlayer
                })
                .map(|screen| self.screen_layer(screen, pane_width, true)),
        );
        let body: Element<'_, Message> = if self.queue_is_open() {
            stack![
                container(body).width(Length::Fill).height(Length::Fill),
                container(iced::widget::opaque(
                    container(self.queue_view()).width(QUEUE_WIDTH)
                ))
                .padding(iced::Padding::default().bottom(DOCK_INSET))
                .align_right(Length::Fill)
                .align_bottom(Length::Fill)
            ]
            .into()
        } else {
            body.into()
        };
        let pane = container(body)
            .padding(pane_padding)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true);
        #[cfg(windows)]
        let pane = column![super::frame::controls(self.maximized), pane];
        let chrome = container(
            row![
                container(sidebar)
                    .padding(iced::Padding::default().bottom(DOCK_INSET + OUTER_MARGIN)),
                pane,
            ]
            .spacing(OUTER_MARGIN)
            .height(Length::Fill),
        )
        .padding(iced::Padding::new(OUTER_MARGIN).bottom(0.))
        .width(Length::Fill)
        .height(Length::Fill);
        stack![
            self.ambient.view(),
            chrome,
            container(self.dock())
                .padding(OUTER_MARGIN)
                .align_bottom(Length::Fill)
                .width(Length::Fill),
        ]
        .into()
    }

    fn screen_layer(&self, screen: Screen, pane_width: f32, passive: bool) -> Element<'_, Message> {
        let spring = self.motion.views[screen as usize];
        let opacity = if !passive && !spring.active() {
            1.
        } else {
            spring.value().clamp(0., 1.)
        };
        let appearance = if passive {
            self.appearance.without_backdrop()
        } else {
            self.appearance
        };
        let body = match screen {
            Screen::Discover => self.discover.view(pane_width),
            Screen::Player => self.listening_room(pane_width),
            Screen::SplitPlayer => return self.split_player(),
            Screen::Lyrics => {
                self.lyrics
                    .view(pane_width, self.window_size.height, &self.motion, opacity)
            }
            Screen::Library => self.library.view(appearance).map(Message::Library),
            Screen::Playlists => self.playlists.view(&self.logo).map(Message::Playlists),
            Screen::Settings => self.settings(),
            Screen::Audio => material::scrollable(
                column![
                    text("Audio").size(23).font(material::HEADING),
                    self.audio_controls(),
                    self.equalizer.view(appearance),
                ]
                .spacing(18),
            )
            .into(),
        };
        visual::effect(
            container(body)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(iced::Padding::default().bottom(DOCK_INSET)),
            0.992 + 0.008 * opacity,
            iced::Vector::new(0., if passive { -5. } else { 5. } * (1. - opacity)),
            opacity,
            passive,
        )
    }

    fn audio_controls(&self) -> Element<'_, Message> {
        let settings = column![
            row![
                text("Output").size(14),
                pick_list(self.devices.as_slice(), Some(&self.device), Message::Device)
                    .width(Length::FillPortion(2))
                    .padding([8, 12])
                    .style(material::select)
                    .menu_style(material::select_menu),
                text("Volume").size(14),
                slider(0..=100, self.volume, Message::Volume)
                    .style(material::range)
                    .width(Length::FillPortion(1)),
                text(format!("{}%", self.volume)).size(13),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
        ]
        .spacing(6);
        let mut second = row![
            super::material::button("Stereo check")
                .style(super::material::text_button)
                .on_press(Message::Test),
            super::material::button("Stop")
                .style(super::material::text_button)
                .on_press_maybe(self.active().map(|_| Message::Stop))
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if let Some(info) = self.info {
            second = second.push(
                text(format!(
                    "{} Hz / {} ch to {} Hz / {} ch",
                    info.input_rate, info.input_channels, info.output_rate, info.output_channels
                ))
                .size(12)
                .color(MUTED),
            );
        }
        settings.push(second).into()
    }

    fn settings(&self) -> Element<'_, Message> {
        let value = self.appearance.percent();
        let mut settings = column![
            text("Settings").size(23).font(material::HEADING),
            text("Appearance").size(16).font(material::HEADING),
            row![
                text("Glass opacity"),
                horizontal_space(),
                text(format!("{value}%"))
            ],
            text("Applies to floating controls and panels.")
                .size(12)
                .color(material::SECONDARY),
            slider(0..=100, value, Message::Opacity).style(material::range),
            material::toggle("Glass blur", self.appearance.blur, Message::Blur),
            Space::new().height(8),
            text("Discord").size(16).font(material::HEADING),
            material::toggle(
                "Discord Rich Presence",
                self.presence_enabled,
                Message::DiscordPresence
            ),
            text("Show currently playing YouTube tracks on your Discord profile.")
                .size(12)
                .color(material::SECONDARY),
        ]
        .max_width(360)
        .spacing(12);
        if !capsule::discord::configured() {
            settings = settings.push(
                text("Discord presence is not configured in this build.")
                    .size(12)
                    .color(material::SECONDARY),
            );
        }
        if let Some(error) = &self.appearance_error {
            settings = settings.push(text(error).size(12));
        }
        if let Some(error) = &self.presence_error {
            settings = settings.push(text(error).size(12));
        }
        settings.into()
    }

    pub(super) fn queue_is_open(&self) -> bool {
        self.dock_popup == Some(DockPopup::Queue)
    }

    pub(super) fn volume_is_open(&self) -> bool {
        self.dock_popup == Some(DockPopup::Volume)
    }

    pub(super) fn track_title(&self) -> &str {
        self.artwork
            .details
            .as_ref()
            .and_then(|d| d.title.as_deref())
            .or_else(|| self.queue.current().map(QueueItem::title))
            .unwrap_or("Play your music")
    }

    pub(super) fn artist(&self) -> Option<&str> {
        self.artwork
            .details
            .as_ref()
            .and_then(|d| d.artist.as_deref())
            .or_else(|| match self.queue.current() {
                Some(QueueItem::Indexed(t)) => Some(t.artist.as_str()),
                Some(QueueItem::Direct(super::Source::YouTube(t))) => Some(t.artist.as_str()),
                Some(QueueItem::Direct(super::Source::Imported(t))) => {
                    t.track.metadata.artists.first().map(String::as_str)
                }
                _ => None,
            })
    }

    fn listening_room(&self, width: f32) -> Element<'_, Message> {
        let has_track = self.queue.current().is_some();
        let (side, caption_width) =
            now_playing_metrics(self.window_size, width - 44., self.queue_is_open());
        let status = match &self.transport {
            Transport::Playing(_) => "Now playing",
            Transport::Paused(_) => "Paused",
            Transport::Opening { .. } => "Opening",
            Transport::Failed(_) => "Playback error",
            Transport::Ended(_) => "Finished",
            Transport::Idle if has_track => "Stopped",
            Transport::Idle => "",
        };
        let mut caption = column![]
            .spacing(5)
            .width(Length::Fill)
            .align_x(Alignment::Center);
        if !status.is_empty() {
            caption = caption.push(text(status).size(14).color(SECONDARY));
        }
        if !has_track {
            caption = caption
                .push(text("Play your music").size(27).font(material::HEADING))
                .push(
                    row![
                        material::button("Open files")
                            .on_press(Message::Browse)
                            .style(material::primary_button),
                        material::button("Browse library")
                            .on_press(Message::ShowLibrary)
                            .style(soft_button)
                    ]
                    .spacing(9),
                );
        }
        let mut stage = column![]
            .spacing(16)
            .width(caption_width)
            .align_x(Alignment::Center);
        if has_track {
            stage = stage.push(
                container(
                    material::button(self.cover_art(side, material::RADIUS))
                        .width(side)
                        .height(side)
                        .padding(0)
                        .style(material::text_button)
                        .on_press(Message::ToggleSplitPlayer),
                )
                .id("now-playing-cover"),
            );
        }
        container(stage.push(caption))
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
    }

    fn split_player(&self) -> Element<'_, Message> {
        let compact = self.window_size.width < 760.;
        let short = self.window_size.height < 580.;
        let inset = if compact { 12. } else { 28. };
        let gap = if compact { 10. } else { 24. };
        let width = self.window_size.width - 2. * inset;
        let left = (width * 0.43).min(520.);
        let right = (width - left - gap).max(1.);
        let max_cover = if short {
            self.window_size.height - 268.
        } else {
            self.window_size.height - 260.
        };
        let side = (left - 16.).min(max_cover).max(60.);
        let spring = self.motion.views[Screen::SplitPlayer as usize];
        let amount = if spring.active() {
            spring.value().clamp(0., 1.)
        } else {
            1.
        };

        let back = container(
            material::button(
                row![
                    icon!("chevron-left").width(12).height(12),
                    text("Back").size(13),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([5, 9])
            .style(material::text_button)
            .on_press(Message::ToggleSplitPlayer),
        )
        .id("split-player-back");
        let chrome = row![back].align_y(Alignment::Center).width(Length::Fill);
        #[cfg(windows)]
        let chrome = chrome.push(super::frame::controls(self.maximized));

        let mut details = column![
            text(self.track_title())
                .size(if compact { 17 } else { 23 })
                .font(material::HEADING)
                .line_height(1.15)
                .width(Length::Fill)
                .align_x(Alignment::Center),
        ]
        .spacing(3)
        .align_x(Alignment::Center);
        if let Some(artist) = self.artist().filter(|artist| !artist.is_empty()) {
            details = details.push(
                text(artist)
                    .size(13)
                    .color(MUTED)
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            );
        }
        if !short
            && let Some(album) = self
                .artwork
                .details
                .as_ref()
                .and_then(|details| details.album.as_deref())
            && !album.is_empty()
            && album != self.track_title()
        {
            details = details.push(
                text(album)
                    .size(12)
                    .color(MUTED)
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            );
        }

        let cover = container(
            material::button(self.cover_art(side, material::RADIUS))
                .width(side)
                .height(side)
                .padding(0)
                .style(material::text_button)
                .on_press(Message::ToggleSplitPlayer),
        )
        .id("now-playing-cover");
        let volume = row![
            icon!("audio").width(14).height(14),
            slider(0..=100, self.volume, Message::Volume)
                .width(if compact { 118 } else { 148 })
                .height(20)
                .style(material::volume),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let player = column![
            cover,
            container(details)
                .center_x(Length::Fill)
                .max_height(if short { 62. } else { 92. })
                .clip(true),
            self.playback_controls(true),
            volume,
        ]
        .width(left - 12.)
        .spacing(if short { 8 } else { 14 })
        .align_x(Alignment::Center);
        let lyrics = self
            .lyrics
            .view(right, self.window_size.height, &self.motion, amount);
        let pane = row![
            container(player).center_x(left).center_y(Length::Fill),
            visual::effect(
                lyrics,
                1.,
                iced::Vector::new(18. * (1. - amount), 0.),
                amount,
                false
            ),
        ]
        .spacing(gap)
        .width(Length::Fill)
        .height(Length::Fill);

        stack![
            self.ambient.view(),
            container(
                column![
                    container(chrome).padding([0., OUTER_MARGIN]),
                    container(pane).padding([0., inset]),
                ]
                .spacing(7)
            )
            .padding(iced::Padding::default().top(OUTER_MARGIN))
            .width(Length::Fill)
            .height(Length::Fill),
        ]
        .into()
    }

    pub(super) fn cover_art(&self, side: f32, radius: f32) -> Element<'_, Message> {
        let cover = self
            .artwork
            .details
            .as_ref()
            .and_then(|details| details.art.as_ref());
        if cover.is_none() && self.artwork.loading() {
            return super::skeleton::block(side, side);
        }
        image(cover.map_or(&self.logo, |art| &art.cover))
            .width(side)
            .height(side)
            .content_fit(iced::ContentFit::Cover)
            .border_radius(radius)
            .into()
    }

    fn queue_view(&self) -> Element<'_, Message> {
        let mut rows = column![].spacing(8);
        for (index, item) in self.queue.entries().iter().enumerate() {
            let selected = index == self.queue.index();
            let title = if selected {
                self.track_title()
            } else {
                item.title()
            };
            let mut label = column![text(title).size(14)].width(Length::Fill);
            let artist = if selected {
                self.artist()
            } else if let QueueItem::Direct(super::Source::YouTube(t)) = item {
                Some(t.artist.as_str())
            } else if let QueueItem::Indexed(t) = item {
                Some(t.artist.as_str())
            } else {
                None
            };
            if let Some(name) = artist.filter(|s| !s.is_empty()) {
                label = label.push(text(name).size(13).color(MUTED));
            }
            if let Some(reason) = self.skipped.get(&index) {
                label = label.push(text(format!("Skipped: {reason}")).size(12).color(MUTED));
            }
            rows = rows.push(super::context::row(
                row![
                    super::material::button(
                        row![
                            text(format!("{:02}", index + 1))
                                .width(24)
                                .size(13)
                                .color(if selected { SECONDARY } else { MUTED }),
                            label
                        ]
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([6, 8])
                    .style(if selected {
                        material::selected_button
                    } else {
                        super::material::text_button
                    })
                    .on_press(Message::Select(index)),
                    save_button(move || item.saved())
                ]
                .spacing(4)
                .align_y(Alignment::Center),
                move |point| Message::QueueMenu(index, point),
            ));
        }
        let len = self.queue.entries().len();
        let track_count = if len == 0 {
            String::new()
        } else {
            format!("{}/{len}", self.queue.index() + 1)
        };
        if len == 0 {
            rows = rows.push(text("The queue is empty.").size(13).color(MUTED));
        }
        let mut upcoming = self.autoplay.upcoming().peekable();
        if upcoming.peek().is_some() {
            rows = rows.push(text("Playing next from Autoplay").size(13).color(MUTED));
            for track in upcoming {
                rows = rows.push(
                    column![
                        text(&track.title).size(14),
                        text(&track.artist).size(13).color(MUTED),
                    ]
                    .spacing(2)
                    .padding([0, 8]),
                );
            }
        } else if self.autoplay.loading() {
            rows = rows.push(text("Finding related songs…").size(13).color(MUTED));
        }
        if self.autoplay.preference_error.is_some() {
            rows = rows.push(
                text("Couldn’t save the Autoplay setting.")
                    .size(13)
                    .color(MUTED),
            );
        }
        let queue = column![
            row![
                text("Play queue").size(18),
                horizontal_space(),
                text(track_count).color(MUTED).size(14)
            ]
            .align_y(Alignment::Center),
            horizontal_rule(1),
            material::toggle("Autoplay", self.autoplay.enabled, Message::Autoplay),
            container(material::scrollable(rows).height(Length::Shrink))
                .max_height((self.window_size.height - 240.).clamp(60., 300.)),
            row![
                horizontal_space(),
                super::material::button("Save queue")
                    .style(soft_button)
                    .on_press_maybe((len > 0).then_some(Message::SaveQueue))
            ]
        ]
        .spacing(6);
        material::floating(self.appearance, queue, 12, Length::Fill, Length::Shrink)
    }

    pub(super) fn volume_popup(&self) -> Element<'_, Message> {
        let level = vertical_slider(0..=100, self.volume, Message::Volume)
            .height(136)
            .width(24)
            .style(material::volume);
        let popup = material::floating(
            self.appearance,
            column![
                text(format!("{}%", self.volume)).size(11).color(SECONDARY),
                level
            ]
            .spacing(10)
            .align_x(Alignment::Center)
            .width(Length::Fill),
            [12, 10],
            56,
            184,
        );
        container(iced::widget::opaque(popup))
            .padding(
                iced::Padding::default()
                    .right(OUTER_MARGIN)
                    .bottom(DOCK_INSET + OUTER_MARGIN),
            )
            .align_right(Length::Fill)
            .align_bottom(Length::Fill)
            .into()
    }

    fn playback_controls(&self, compact: bool) -> Element<'_, Message> {
        let item = self.queue.current();
        let position = self.position();
        let duration = self.track_duration(position);
        let elapsed = self.scrub.map(Duration::from_secs_f32).unwrap_or(position);
        let playing = matches!(
            self.transport,
            Transport::Playing(_) | Transport::Opening { playing: true, .. }
        );
        let toggle = item.is_some().then_some(Message::Toggle);
        let (scrub_hover, scrub_press) = self.motion.sample(Control::Scrubber);
        let seek: Element<'_, Message> = if let Some(total) = duration.filter(|d| {
            !d.is_zero()
                && matches!(
                    self.transport,
                    Transport::Playing(_) | Transport::Paused(_) | Transport::Ended(_)
                )
        }) {
            let slider = slider(
                0.0..=total.as_secs_f32(),
                elapsed.as_secs_f32().min(total.as_secs_f32()),
                Message::Scrub,
            )
            .height(18)
            .step(0.05_f32)
            .on_release(Message::Seek)
            .style(move |theme, _| material::timeline(theme, scrub_hover, scrub_press));
            visual::detent(slider, Control::Scrubber, 0., true)
        } else {
            container(horizontal_rule(2))
                .center_y(18)
                .width(Length::Fill)
                .into()
        };

        let transport = row![
            self.transport_control(
                0,
                icon!("shuffle"),
                "Shuffle upcoming tracks",
                (self.queue.entries().len() > 1).then_some(Message::Shuffle),
                false,
                self.shuffle_order.is_some()
            ),
            self.transport_control(
                1,
                icon!("previous"),
                "Previous",
                self.queue.index().checked_sub(1).map(Message::Select),
                false,
                false
            ),
            self.transport_control(
                2,
                if playing {
                    icon!("pause")
                } else {
                    icon!("play")
                },
                if playing { "Pause" } else { "Play" },
                toggle,
                true,
                false
            ),
            self.transport_control(
                3,
                icon!("next"),
                "Next",
                self.next_track_action(),
                false,
                false
            ),
            self.transport_control(
                4,
                icon!("repeat"),
                "Repeat queue",
                item.map(|_| Message::Repeat),
                false,
                self.repeat
            ),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        let timestamp = |value: String, alignment| {
            text(value)
                .font(material::CLOCK)
                .size(11)
                .color(MUTED)
                .width(if compact { 38 } else { 52 })
                .align_x(alignment)
                .wrapping(text::Wrapping::None)
        };
        let timeline = row![
            timestamp(clock(elapsed), iced::alignment::Horizontal::Right),
            seek,
            timestamp(
                duration.map_or_else(|| "--:--".to_owned(), clock),
                iced::alignment::Horizontal::Left
            ),
        ]
        .spacing(if compact { 4 } else { 8 })
        .align_y(Alignment::Center);
        let transport = container(transport).center_x(Length::Fill);
        let controls = if compact {
            column![timeline, transport]
        } else {
            column![transport, timeline]
        };
        controls.spacing(3).width(Length::Fill).into()
    }

    fn dock(&self) -> Element<'_, Message> {
        let compact = self.window_size.width < 760.;
        let item = self.queue.current();
        let title = if item.is_some() {
            self.track_title()
        } else {
            "No track"
        };
        let artist = self.artist();
        let mut meta = column![
            text(title)
                .size(if compact { 12 } else { 13 })
                .font(material::HEADING)
                .color_maybe(item.is_none().then_some(MUTED))
                .wrapping(text::Wrapping::None)
        ]
        .spacing(4);
        if let Some(artist) = artist {
            meta = meta.push(
                text(artist)
                    .size(11)
                    .color(MUTED)
                    .wrapping(text::Wrapping::None),
            );
        }
        let side = if compact { 32. } else { 44. };
        let can_open = item.is_some() && !self.playlists.busy();
        let thumbnail = material::button(self.cover_art(side, material::INNER_RADIUS))
            .width(side)
            .height(side)
            .padding(0)
            .style(material::text_button)
            .on_press_maybe(can_open.then_some(Message::ToggleSplitPlayer));
        let metadata = row![
            thumbnail,
            material::button(
                container(meta)
                    .width(Length::Fill)
                    .center_y(Length::Fill)
                    .clip(true)
            )
            .width(Length::Fill)
            .height(side)
            .padding(0)
            .style(|_, status| button::Style {
                text_color: if status == button::Status::Hovered {
                    Color::WHITE
                } else {
                    material::TEXT
                },
                ..Default::default()
            })
            .on_press_maybe(
                (can_open && self.screen != Screen::Player).then_some(Message::ShowPlayer)
            ),
        ]
        .spacing(9)
        .padding([0, 4])
        .align_y(Alignment::Center)
        .width(if compact { 132 } else { 216 });
        let mini_open = self.mini.window.is_some();
        let options = row![
            self.transport_control(
                10,
                icon!("mini-player"),
                if mini_open {
                    "Close Mini Player"
                } else {
                    "Open Mini Player"
                },
                Some(if mini_open {
                    Message::CloseMiniPlayer
                } else {
                    Message::OpenMiniPlayer
                }),
                false,
                mini_open,
            ),
            self.save_current_button(),
            self.transport_control(
                5,
                icon!("lyrics"),
                if self.screen == Screen::Lyrics {
                    "Hide lyrics"
                } else {
                    "Show lyrics"
                },
                Some(Message::ShowLyrics),
                false,
                self.screen == Screen::Lyrics
            ),
            self.transport_control(
                6,
                icon!("settings"),
                "Audio output",
                (!self.playlists.busy()).then_some(Message::AudioSettings),
                false,
                self.screen == Screen::Audio,
            ),
            self.transport_control(
                7,
                icon!("queue"),
                if self.queue_is_open() {
                    "Hide queue"
                } else {
                    "Show queue"
                },
                Some(Message::ToggleQueue),
                false,
                self.queue_is_open()
            ),
            self.transport_control(
                8,
                icon!("audio"),
                "Volume",
                Some(Message::ToggleVolume),
                false,
                self.volume_is_open(),
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let playback = self.playback_controls(false);
        let face = row![metadata, playback, container(options).align_right(202),]
            .spacing(if compact { 8 } else { 14 })
            .align_y(Alignment::Center)
            .height(Length::Fill);
        let mut dock = column![].spacing(6);
        if let Transport::Failed(error) = &self.transport {
            dock = dock.push(text(error).size(12).color(MUTED));
        }
        if matches!(self.transport, Transport::Ended(_))
            && self.skipped.contains_key(&self.queue.index())
        {
            dock = dock.push(
                text("No available tracks. Restore the files or reconnect the drive, then replay.")
                    .size(12),
            );
        }
        dock.push(iced::widget::opaque(material::floating(
            self.appearance,
            face,
            [6, 10],
            Length::Fill,
            DOCK_HEIGHT,
        )))
        .into()
    }
}

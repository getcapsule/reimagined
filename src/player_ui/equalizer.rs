use super::{Message, material};
use capsule::audio::{EQUALIZER_BANDS_HZ, EQUALIZER_MAX_GAIN_DB, EqualizerSettings};
use iced::{
    Alignment, Border, Color, Element, Event, Length, Pixels, Point, Rectangle, Renderer, Size,
    Theme,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, renderer,
        text::{
            self as advanced_text, LineHeight, Paragraph, Renderer as TextRenderer, Text, Wrapping,
        },
        widget::{Tree, tree},
    },
    mouse,
    widget::{
        Space, column, container, pick_list, row, space::horizontal as horizontal_space, text,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    fmt, io,
    path::Path,
    time::{Duration, Instant},
};

const STATE_FILE: &str = "equalizer.json";
const GRAPH_HEIGHT: f32 = 224.;
const SCALE_WIDTH: f32 = 34.;
const GRAPH_PAD: f32 = 10.;
const PLOT_RADIUS: f32 = 10.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Preset {
    Flat,
    Rock,
    Pop,
    Jazz,
    Classical,
    Electronic,
    HipHop,
    BassBoost,
    TrebleBoost,
    Vocal,
    Custom,
}

pub(super) const PRESETS: [Preset; 10] = [
    Preset::Flat,
    Preset::Rock,
    Preset::Pop,
    Preset::Jazz,
    Preset::Classical,
    Preset::Electronic,
    Preset::HipHop,
    Preset::BassBoost,
    Preset::TrebleBoost,
    Preset::Vocal,
];

impl Preset {
    fn name(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::Rock => "Rock",
            Self::Pop => "Pop",
            Self::Jazz => "Jazz",
            Self::Classical => "Classical",
            Self::Electronic => "Electronic",
            Self::HipHop => "Hip-Hop",
            Self::BassBoost => "Bass Boost",
            Self::TrebleBoost => "Treble Boost",
            Self::Vocal => "Vocal",
            Self::Custom => "Custom",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        PRESETS.into_iter().find(|preset| preset.name() == name)
    }

    fn gains(self) -> Option<[f32; 10]> {
        match self {
            Self::Flat => Some([0.0; 10]),
            Self::Rock => Some([5.0, 4.0, 2.0, 0.0, -1.0, -1.0, 1.0, 3.0, 4.0, 5.0]),
            Self::Pop => Some([-1.0, 1.0, 2.0, 3.0, 2.0, 0.0, -1.0, -1.0, 1.0, 2.0]),
            Self::Jazz => Some([4.0, 3.0, 2.0, 1.0, 0.0, -1.0, -1.0, 1.0, 2.0, 3.0]),
            Self::Classical => Some([3.0, 2.0, 1.0, 0.0, 0.0, 0.0, -1.0, 1.0, 2.0, 3.0]),
            Self::Electronic => Some([5.0, 4.0, 1.0, 0.0, -2.0, 0.0, 1.0, 2.0, 4.0, 5.0]),
            Self::HipHop => Some([6.0, 5.0, 3.0, 1.0, 0.0, -1.0, 0.0, 1.0, 2.0, 2.0]),
            Self::BassBoost => Some([8.0, 7.0, 5.0, 3.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            Self::TrebleBoost => Some([0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 3.0, 5.0, 7.0, 8.0]),
            Self::Vocal => Some([-2.0, -2.0, -1.0, 0.0, 2.0, 4.0, 4.0, 2.0, 0.0, -1.0]),
            Self::Custom => None,
        }
    }

    fn detect(gains: [f32; 10]) -> Self {
        PRESETS
            .into_iter()
            .find(|preset| preset.gains() == Some(gains))
            .unwrap_or(Self::Custom)
    }
}

impl fmt::Display for Preset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Equalizer {
    enabled: bool,
    prevent_clipping: bool,
    gains: [f32; 10],
    preset: Preset,
    error: Option<String>,
}

impl Default for Equalizer {
    fn default() -> Self {
        Self {
            enabled: true,
            prevent_clipping: true,
            gains: [0.0; 10],
            preset: Preset::Flat,
            error: None,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(default = "default_enabled")]
    enabled: bool,
    #[serde(default = "default_clipping")]
    prevent_clipping: bool,
    #[serde(default = "flat")]
    gains: [f32; 10],
    #[serde(default)]
    preset: String,
}

fn default_enabled() -> bool {
    true
}

fn default_clipping() -> bool {
    true
}

fn flat() -> [f32; 10] {
    [0.0; 10]
}

impl Equalizer {
    pub(super) fn load() -> Self {
        capsule::library::data_dir().map_or_else(|_| Self::default(), |dir| Self::read(&dir))
    }

    fn read(dir: &Path) -> Self {
        let Ok(contents) = std::fs::read_to_string(dir.join(STATE_FILE)) else {
            return Self::default();
        };
        let Ok(stored) = serde_json::from_str::<Stored>(&contents) else {
            return Self::default();
        };
        let gains = stored.gains.map(normalize_gain);
        let saved_preset =
            Preset::from_name(&stored.preset).filter(|preset| preset.gains() == Some(gains));
        Self {
            enabled: stored.enabled,
            prevent_clipping: stored.prevent_clipping,
            gains,
            preset: saved_preset.unwrap_or_else(|| Preset::detect(gains)),
            error: None,
        }
    }

    fn write(&self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(
            &mut file,
            &Stored {
                enabled: self.enabled,
                prevent_clipping: self.prevent_clipping,
                gains: self.gains,
                preset: self.preset.name().to_owned(),
            },
        )
        .map_err(io::Error::other)?;
        use std::io::Write;
        file.write_all(b"\n")?;
        file.persist(dir.join(STATE_FILE))?;
        Ok(())
    }

    pub(super) fn persist(&mut self) {
        if cfg!(test) {
            return;
        }
        self.error = capsule::library::data_dir()
            .map_err(|error| error.to_string())
            .and_then(|dir| self.write(&dir).map_err(|error| error.to_string()))
            .err()
            .map(|error| format!("Could not save equalizer: {error}"));
    }

    pub(super) fn settings(&self) -> EqualizerSettings {
        EqualizerSettings {
            enabled: self.enabled,
            gains: self.gains,
            prevent_clipping: self.prevent_clipping,
        }
        .sanitized()
    }

    pub(super) fn set_enabled(&mut self, enabled: bool) -> bool {
        if self.enabled == enabled {
            return false;
        }
        self.enabled = enabled;
        true
    }

    pub(super) fn set_prevent_clipping(&mut self, prevent: bool) -> bool {
        if self.prevent_clipping == prevent {
            return false;
        }
        self.prevent_clipping = prevent;
        true
    }

    pub(super) fn select_preset(&mut self, preset: Preset) -> bool {
        let Some(gains) = preset.gains() else {
            return false;
        };
        if self.gains == gains && self.preset == preset {
            return false;
        }
        self.gains = gains;
        self.preset = preset;
        true
    }

    pub(super) fn set_band(&mut self, index: usize, gain: f32) -> bool {
        let Some(slot) = self.gains.get_mut(index) else {
            return false;
        };
        let gain = normalize_gain(gain);
        if *slot == gain {
            return false;
        }
        *slot = gain;
        self.preset = Preset::Custom;
        true
    }

    pub(super) fn reset_band(&mut self, index: usize) -> bool {
        if !self.set_band(index, 0.0) {
            return false;
        }
        self.preset = Preset::detect(self.gains);
        true
    }

    pub(super) fn reset_all(&mut self) -> bool {
        if self.gains == [0.0; 10] && self.preset == Preset::Flat {
            return false;
        }
        self.gains = [0.0; 10];
        self.preset = Preset::Flat;
        true
    }

    pub(super) fn view(&self, appearance: material::Appearance) -> Element<'_, Message> {
        let header = row![
            column![
                text("Equalizer").size(18).font(material::HEADING),
                text("Shape the sound from deep bass to treble.")
                    .size(12)
                    .color(material::SECONDARY),
            ]
            .spacing(3)
            .width(Length::Fill),
            container(material::toggle(
                "Enabled",
                self.enabled,
                Message::EqualizerEnabled
            ))
            .width(Length::Fixed(126.)),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill);

        let selected = (self.preset != Preset::Custom).then_some(self.preset);
        let preset_selector = pick_list(&PRESETS[..], selected, Message::EqualizerPreset)
            .placeholder(self.preset.name())
            .width(Length::Fixed(168.))
            .padding([8, 12])
            .style(material::select)
            .menu_style(material::select_menu);
        let preset_row = row![
            text("Preset").size(12).color(material::SECONDARY),
            preset_selector,
            horizontal_space(),
            material::button("Reset all")
                .style(material::text_button)
                .on_press_maybe((self.gains != [0.0; 10]).then_some(Message::EqualizerResetAll)),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .width(Length::Fill);

        let mut gain_columns = row![].width(Length::Fill);
        let mut frequency_columns = row![].width(Length::Fill);
        for (index, band) in EQUALIZER_BANDS_HZ.iter().enumerate() {
            let gain = self.gains[index];
            let gain_color = if gain.abs() < 0.05 {
                material::SECONDARY
            } else {
                material::TEXT
            };
            gain_columns = gain_columns.push(
                container(
                    text(gain_label(gain))
                        .size(10.5)
                        .font(material::CLOCK)
                        .color(gain_color),
                )
                .center_x(Length::Fill),
            );
            frequency_columns = frequency_columns.push(
                container(
                    text(frequency_label(*band))
                        .size(10.)
                        .color(material::SECONDARY),
                )
                .center_x(Length::Fill),
            );
        }
        let left_offset = SCALE_WIDTH + 8.;
        let gain_row =
            row![Space::new().width(Length::Fixed(left_offset)), gain_columns].width(Length::Fill);
        let frequency_row = row![
            Space::new().width(Length::Fixed(left_offset)),
            frequency_columns
        ]
        .width(Length::Fill);
        let graph_row = row![
            Element::new(GainScale),
            Element::new(BandGraph {
                gains: self.gains,
                enabled: self.enabled,
            }),
        ]
        .spacing(8.)
        .width(Length::Fill)
        .height(Length::Fixed(GRAPH_HEIGHT));
        let graph = column![
            row![
                Space::new().width(Length::Fixed(left_offset)),
                text("Gain (dB)").size(10.).color(material::SECONDARY),
                horizontal_space(),
                text("Double-click a handle to reset one band")
                    .size(10.)
                    .color(material::SECONDARY),
            ]
            .width(Length::Fill),
            gain_row,
            graph_row,
            frequency_row,
        ]
        .spacing(6.)
        .width(Length::Fill);

        let clipping = column![
            material::toggle(
                "Prevent clipping",
                self.prevent_clipping,
                Message::EqualizerPreventClipping
            ),
            text("Uses curve headroom and soft limiting to keep boosted peaks from clipping.")
                .size(11.)
                .color(material::SECONDARY),
        ]
        .spacing(3.)
        .width(Length::Fill);

        let mut content = column![header, preset_row, graph, clipping]
            .spacing(16.)
            .width(Length::Fill);
        if let Some(error) = &self.error {
            content = content.push(text(error).size(11.).color(material::SECONDARY));
        }
        material::panel(
            appearance,
            content,
            [18., 18.],
            Length::Fill,
            Length::Shrink,
        )
    }
}

fn normalize_gain(gain: f32) -> f32 {
    if gain.is_finite() {
        ((gain.clamp(-EQUALIZER_MAX_GAIN_DB, EQUALIZER_MAX_GAIN_DB) * 10.0).round() / 10.0)
            .clamp(-EQUALIZER_MAX_GAIN_DB, EQUALIZER_MAX_GAIN_DB)
    } else {
        0.0
    }
}

fn gain_label(gain: f32) -> String {
    if gain.abs() < 0.05 {
        "0.0".into()
    } else {
        format!("{gain:+.1}")
    }
}

fn frequency_label(frequency: f32) -> String {
    if frequency >= 1_000.0 {
        format!("{}k", frequency / 1_000.0)
    } else {
        format!("{frequency:.0}")
    }
}

fn band_center(bounds: Rectangle, band: usize) -> f32 {
    bounds.x + bounds.width * (band as f32 + 0.5) / EQUALIZER_BANDS_HZ.len() as f32
}

fn band_at(bounds: Rectangle, position: Point) -> Option<usize> {
    if !bounds.contains(position) || bounds.width <= 0.0 {
        return None;
    }
    let index = ((position.x - bounds.x) / bounds.width * EQUALIZER_BANDS_HZ.len() as f32)
        .floor()
        .clamp(0.0, (EQUALIZER_BANDS_HZ.len() - 1) as f32);
    Some(index as usize)
}

fn gain_to_y(bounds: Rectangle, gain: f32) -> f32 {
    let top = bounds.y + GRAPH_PAD;
    let height = (bounds.height - 2.0 * GRAPH_PAD).max(1.0);
    let normalized = (EQUALIZER_MAX_GAIN_DB - gain) / (2.0 * EQUALIZER_MAX_GAIN_DB);
    top + normalized.clamp(0.0, 1.0) * height
}

fn gain_from_y(bounds: Rectangle, y: f32) -> f32 {
    let top = bounds.y + GRAPH_PAD;
    let height = (bounds.height - 2.0 * GRAPH_PAD).max(1.0);
    let normalized = ((y - top) / height).clamp(0.0, 1.0);
    normalize_gain(EQUALIZER_MAX_GAIN_DB - normalized * 2.0 * EQUALIZER_MAX_GAIN_DB)
}

fn curve_gain(gains: &[f32; 10], x: f32, bounds: Rectangle) -> f32 {
    if bounds.width <= 0.0 {
        return 0.0;
    }
    let position = (x - bounds.x) / bounds.width * EQUALIZER_BANDS_HZ.len() as f32 - 0.5;
    if position <= 0.0 {
        return gains[0];
    }
    if position >= (gains.len() - 1) as f32 {
        return gains[gains.len() - 1];
    }
    let low = position.floor() as usize;
    let high = (low + 1).min(gains.len() - 1);
    let fraction = position - low as f32;
    let smooth = (1.0 - (std::f32::consts::PI * fraction).cos()) * 0.5;
    gains[low] + (gains[high] - gains[low]) * smooth
}

struct GainScale;

impl Widget<Message, Theme, Renderer> for GainScale {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(SCALE_WIDTH), Length::Fixed(GRAPH_HEIGHT))
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(
            limits,
            Length::Fixed(SCALE_WIDTH),
            Length::Fixed(GRAPH_HEIGHT),
        )
    }

    fn draw(
        &self,
        _: &Tree,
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
        for (label, gain) in [
            ("+12", 12.0),
            ("+6", 6.0),
            ("0", 0.0),
            ("-6", -6.0),
            ("-12", -12.0),
        ] {
            let y = gain_to_y(bounds, gain) - 7.0;
            let paragraph = label_paragraph(label);
            TextRenderer::fill_paragraph(
                renderer,
                &paragraph,
                Point::new(bounds.x, y),
                material::SECONDARY,
                clip,
            );
        }
    }
}

type ParagraphOf = <Renderer as TextRenderer>::Paragraph;

fn label_paragraph(content: &'static str) -> ParagraphOf {
    <ParagraphOf as Paragraph>::with_text(Text {
        content,
        bounds: Size::new(SCALE_WIDTH, 14.),
        size: Pixels(10.),
        line_height: LineHeight::Relative(1.2),
        font: material::TYPE,
        align_x: advanced_text::Alignment::Right,
        align_y: iced::alignment::Vertical::Center,
        shaping: advanced_text::Shaping::default(),
        wrapping: Wrapping::None,
    })
}

struct BandGraph {
    gains: [f32; 10],
    enabled: bool,
}

#[derive(Default)]
struct GraphState {
    dragging: Option<usize>,
    last_press: Option<(usize, Instant)>,
}

impl Widget<Message, Theme, Renderer> for BandGraph {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<GraphState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(GraphState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(GRAPH_HEIGHT))
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fixed(GRAPH_HEIGHT))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<GraphState>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(position) = cursor.position().filter(|point| bounds.contains(*point))
                else {
                    return;
                };
                let Some(band) = band_at(bounds, position) else {
                    return;
                };
                let now = Instant::now();
                let double_click = state.last_press.is_some_and(|(last_band, at)| {
                    last_band == band && now.duration_since(at) <= Duration::from_millis(350)
                });
                state.last_press = Some((band, now));
                if double_click {
                    state.dragging = None;
                    shell.publish(Message::EqualizerBandReset(band));
                } else {
                    state.dragging = Some(band);
                    shell.publish(Message::EqualizerBand(
                        band,
                        gain_from_y(bounds, position.y),
                    ));
                }
                shell.capture_event();
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(band) = state.dragging
                    && let Some(position) = cursor.position()
                {
                    let gain = gain_from_y(bounds, position.y);
                    if (self.gains[band] - gain).abs() > 1e-4 {
                        shell.publish(Message::EqualizerBand(band, gain));
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.dragging.take().is_some() {
                    shell.publish(Message::EqualizerCommit);
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorLeft) if state.dragging.is_none() => {
                shell.request_redraw();
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let accent = theme.palette().primary;
        let state = tree.state.downcast_ref::<GraphState>();
        let hovered = cursor.position().and_then(|point| band_at(bounds, point));
        renderer.with_layer(clip, |renderer| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    border: Border {
                        radius: PLOT_RADIUS.into(),
                        width: 1.,
                        color: Color::from_rgba(1., 1., 1., 0.07),
                    },
                    ..Default::default()
                },
                Color::from_rgba(0.03, 0.04, 0.055, 0.42),
            );
            let line_left = bounds.x + 8.;
            let line_width = (bounds.width - 16.).max(0.);
            for gain in [-12.0, -6.0, 0.0, 6.0, 12.0] {
                let y = gain_to_y(bounds, gain);
                let color = if gain == 0.0 {
                    Color { a: 0.24, ..accent }
                } else {
                    Color::from_rgba(1., 1., 1., 0.055)
                };
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            x: line_left,
                            y: y - 0.5,
                            width: line_width,
                            height: 1.,
                        },
                        ..Default::default()
                    },
                    color,
                );
            }
            for band in 0..EQUALIZER_BANDS_HZ.len() {
                let x = band_center(bounds, band);
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            x: x - 0.5,
                            y: bounds.y + GRAPH_PAD,
                            width: 1.,
                            height: (bounds.height - 2.0 * GRAPH_PAD).max(0.),
                        },
                        ..Default::default()
                    },
                    Color::from_rgba(1., 1., 1., 0.04),
                );
            }
            let curve_color = Color {
                a: if self.enabled { 0.62 } else { 0.28 },
                ..accent
            };
            let mut x = bounds.x + 2.;
            while x < bounds.x + bounds.width - 2. {
                let gain = curve_gain(&self.gains, x, bounds);
                let y = gain_to_y(bounds, gain);
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            x: x - 1.,
                            y: y - 1.,
                            width: 2.,
                            height: 2.,
                        },
                        border: Border::default().rounded(1),
                        ..Default::default()
                    },
                    curve_color,
                );
                x += 2.;
            }
            for (band, gain) in self.gains.iter().enumerate() {
                let position = Point::new(band_center(bounds, band), gain_to_y(bounds, *gain));
                let active = state.dragging == Some(band) || hovered == Some(band);
                if active {
                    let radius = 8.5;
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: Rectangle {
                                x: position.x - radius,
                                y: position.y - radius,
                                width: radius * 2.,
                                height: radius * 2.,
                            },
                            border: Border {
                                radius: radius.into(),
                                width: 1.,
                                color: Color { a: 0.22, ..accent },
                            },
                            ..Default::default()
                        },
                        Color::TRANSPARENT,
                    );
                }
                let radius = if active { 5.5 } else { 4.5 };
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            x: position.x - radius,
                            y: position.y - radius,
                            width: radius * 2.,
                            height: radius * 2.,
                        },
                        border: Border {
                            radius: radius.into(),
                            width: 1.,
                            color: Color::from_rgba(1., 1., 1., 0.78),
                        },
                        ..Default::default()
                    },
                    Color {
                        a: if self.enabled { 0.96 } else { 0.45 },
                        ..accent
                    },
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_presets_are_valid_and_distinct() {
        assert_eq!(PRESETS.len(), 10);
        for preset in PRESETS {
            let gains = preset.gains().expect("built-in gains");
            assert!(gains.iter().all(|gain| gain.is_finite()));
            assert!(gains.iter().all(|gain| gain.abs() <= EQUALIZER_MAX_GAIN_DB));
        }
        let flat = Preset::Flat.gains().unwrap();
        assert_eq!(flat, [0.0; 10]);
        assert_eq!(Preset::Rock.gains().unwrap().len(), 10);
        assert_eq!(Preset::detect(flat), Preset::Flat);
        assert_eq!(Preset::detect([1.0; 10]), Preset::Custom);
    }

    #[test]
    fn settings_round_trip_and_corruption_falls_back_safely() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let equalizer = Equalizer {
            enabled: false,
            prevent_clipping: false,
            gains: [1.5, -2.0, 0.0, 4.0, 0.0, -1.0, 2.0, 0.0, 3.0, -4.0],
            preset: Preset::Custom,
            error: None,
        };
        equalizer.write(dir.path())?;
        let loaded = Equalizer::read(dir.path());
        assert_eq!(loaded, equalizer);
        std::fs::write(dir.path().join(STATE_FILE), "{ broken")?;
        assert_eq!(Equalizer::read(dir.path()), Equalizer::default());
        std::fs::write(
            dir.path().join(STATE_FILE),
            r#"{"enabled":true,"prevent_clipping":true,"gains":[99,-99,4,0,0,0,0,0,0,0],"preset":"Rock"}"#,
        )?;
        let loaded = Equalizer::read(dir.path());
        assert!(loaded.gains.iter().all(|gain| gain.is_finite()));
        assert_eq!(loaded.gains[0], EQUALIZER_MAX_GAIN_DB);
        assert_eq!(loaded.gains[1], -EQUALIZER_MAX_GAIN_DB);
        assert_eq!(loaded.preset, Preset::Custom);
        Ok(())
    }

    #[test]
    fn manual_changes_mark_preset_custom_and_reset_all_returns_flat() {
        let mut equalizer = Equalizer::default();
        assert!(equalizer.select_preset(Preset::Rock));
        assert_eq!(equalizer.preset, Preset::Rock);
        assert!(equalizer.set_band(2, 6.5));
        assert_eq!(equalizer.preset, Preset::Custom);
        assert_eq!(equalizer.gains[2], 6.5);
        assert!(equalizer.reset_all());
        assert_eq!(equalizer.gains, [0.0; 10]);
        assert_eq!(equalizer.preset, Preset::Flat);
        assert!(!equalizer.reset_all());
    }
}

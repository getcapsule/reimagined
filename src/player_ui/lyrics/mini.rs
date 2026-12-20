use super::{Msg, Pane, word_highlight};
use crate::player_ui::{Message, material, motion::Spring};
use capsule::lyrics::{Lyrics, State, SyncedLyrics};
use iced::{
    Alignment, Color, Element, Font, Length, Pixels, Point, Rectangle, Renderer, Size, Theme,
    advanced::{
        Layout, Renderer as _, Widget, layout, renderer,
        text::{
            self as advanced_text, LineHeight, Paragraph, Renderer as TextRenderer, Span, Text,
            Wrapping,
        },
        widget::{Tree, tree},
    },
    mouse,
    widget::{column, container, row, text},
};
use std::{cell::RefCell, collections::BTreeMap};

impl Pane {
    pub(in crate::player_ui) fn mini_view(&self, width: f32, height: f32) -> Element<'_, Message> {
        let width = width.max(1.);
        let height = height.max(1.);
        let body: Element<'_, Message> = match self.receiver_state.as_ref() {
            Some(State::Ready { result, .. }) => match &result.document.lyrics {
                Lyrics::Synced(lyrics) => Element::new(LyricsStage {
                    lyrics,
                    position_ms: self.position_ms,
                    offset_ms: self.offset_ms,
                    active_index: self.active_index,
                    focus_center: self.focus_center.value(),
                    focus: &self.focus,
                    word_focus: self
                        .word_focus
                        .as_ref()
                        .map(|(at, spring)| (*at, spring.value())),
                    width,
                    height,
                }),
                Lyrics::Plain(plain) => plain_lyrics(plain, height),
                Lyrics::Instrumental => unavailable("Instrumental track", None, None, height),
            },
            Some(State::Loading) => centred_message("Finding lyrics...", None, height),
            Some(State::Instrumental(_)) => unavailable("Instrumental track", None, None, height),
            Some(State::MissingMetadata) => unavailable(
                "Lyrics unavailable",
                Some("This track is missing title or artist information."),
                None,
                height,
            ),
            Some(State::SourceUnavailable(_)) => unavailable(
                "Lyrics unavailable",
                Some("This lyrics source is not available."),
                retry_action(self, height),
                height,
            ),
            Some(State::NotFound) => unavailable(
                "Lyrics unavailable",
                Some("No lyrics found for this recording."),
                None,
                height,
            ),
            Some(State::Failed(_)) => unavailable(
                "Lyrics unavailable",
                Some("Could not load lyrics. Check your connection or try again."),
                retry_action(self, height),
                height,
            ),
            None if self.opening => centred_message("Finding lyrics...", None, height),
            None if self.error.is_some() => unavailable(
                "Lyrics unavailable",
                Some("Could not start the lyrics service."),
                retry_action(self, height),
                height,
            ),
            None if self
                .requested
                .as_ref()
                .is_some_and(|query| query.track.is_some()) =>
            {
                centred_message("Finding lyrics...", None, height)
            }
            None => centred_message("Play a song to see lyrics.", None, height),
        };
        body
    }
}

fn retry_action(pane: &Pane, height: f32) -> Option<Element<'_, Message>> {
    let msg = if pane.engine.is_none() || pane.error.is_some() {
        Msg::Retry
    } else {
        Msg::Refresh
    };
    Some(button("Try again", Message::Lyrics(msg), height < 92.))
}

fn button<'a>(label: &'a str, message: Message, compact: bool) -> Element<'a, Message> {
    material::button(text(label).size(if compact { 11.5 } else { 12. }))
        .padding(if compact { [4, 9] } else { [6, 11] })
        .style(material::secondary_button)
        .on_press(message)
        .into()
}

fn centred_message<'a>(
    title: &'a str,
    detail: Option<&'a str>,
    height: f32,
) -> Element<'a, Message> {
    let size = (height * 0.22).clamp(13., 17.);
    let mut content = column![
        text(title)
            .size(size)
            .font(material::HEADING)
            .color(material::TEXT)
            .align_x(Alignment::Center)
            .width(Length::Fill)
    ]
    .spacing(5)
    .align_x(Alignment::Center)
    .width(Length::Fill);
    if let Some(detail) = detail {
        content = content.push(
            text(detail)
                .size((size - 3.).max(10.5))
                .color(material::SECONDARY)
                .align_x(Alignment::Center)
                .width(Length::Fill),
        );
    }
    container(content)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .padding([0, 8])
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn unavailable<'a>(
    title: &'a str,
    detail: Option<&'a str>,
    retry: Option<Element<'a, Message>>,
    height: f32,
) -> Element<'a, Message> {
    let compact = height < 92.;
    let mut content = column![
        text(title)
            .size(if compact { 14. } else { 16. })
            .font(material::HEADING)
            .color(material::TEXT)
            .align_x(Alignment::Center)
            .width(Length::Fill)
    ]
    .spacing(if compact { 3. } else { 5. })
    .align_x(Alignment::Center)
    .width(Length::Fill);
    if let Some(detail) = detail {
        content = content.push(
            text(detail)
                .size(if compact { 10.5 } else { 11.5 })
                .color(material::SECONDARY)
                .align_x(Alignment::Center)
                .width(Length::Fill),
        );
    }
    let mut actions = row![]
        .spacing(if compact { 6. } else { 8. })
        .align_y(Alignment::Center);
    if let Some(retry) = retry {
        actions = actions.push(retry);
    }
    actions = actions.push(button("Show artwork", Message::ToggleMiniLyrics, compact));
    content = content.push(actions);
    container(content)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .padding([0, 8])
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn plain_lyrics<'a>(plain: &'a str, height: f32) -> Element<'a, Message> {
    let size = (height * 0.22).clamp(14., 20.);
    let text = text(plain)
        .size(size)
        .line_height(1.55)
        .color(material::TEXT)
        .width(Length::Fill);
    material::scrollable(
        container(text)
            .padding(iced::Padding::default().top(4.).bottom(18.))
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

struct LyricsStage<'a> {
    lyrics: &'a SyncedLyrics,
    position_ms: u64,
    offset_ms: i64,
    active_index: Option<usize>,
    focus_center: f32,
    focus: &'a BTreeMap<usize, Spring>,
    word_focus: Option<(u64, f32)>,
    width: f32,
    height: f32,
}

type ParagraphOf = <Renderer as TextRenderer>::Paragraph;

struct ParagraphCache(RefCell<Vec<ParagraphOf>>);

impl LyricsStage<'_> {
    fn paragraph(&self, content: &str, bounds: Size, size: f32) -> ParagraphOf {
        <ParagraphOf as Paragraph>::with_text(Text {
            content,
            bounds,
            size: Pixels(size),
            line_height: LineHeight::Relative(1.32),
            font: material::HEADING,
            align_x: advanced_text::Alignment::Left,
            align_y: iced::alignment::Vertical::Top,
            shaping: advanced_text::Shaping::default(),
            wrapping: Wrapping::WordOrGlyph,
        })
    }

    fn line_height(&self, content: &str, size: f32) -> f32 {
        if content.trim().is_empty() {
            return (size * 0.45).max(4.);
        }
        self.paragraph(content, Size::new(self.width, 100_000.), size)
            .min_bounds()
            .height
    }

    fn span_paragraph(&self, spans: &[Span<'_, (), Font>], size: f32) -> ParagraphOf {
        <ParagraphOf as Paragraph>::with_spans(Text {
            content: spans,
            bounds: Size::new(self.width, 100_000.),
            size: Pixels(size),
            line_height: LineHeight::Relative(1.32),
            font: material::HEADING,
            align_x: advanced_text::Alignment::Left,
            align_y: iced::alignment::Vertical::Top,
            shaping: advanced_text::Shaping::default(),
            wrapping: Wrapping::WordOrGlyph,
        })
    }
}

impl Widget<Message, Theme, Renderer> for LyricsStage<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ParagraphCache>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(ParagraphCache(RefCell::new(Vec::new())))
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.width), Length::Fixed(self.height))
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(
            limits,
            Length::Fixed(self.width),
            Length::Fixed(self.height),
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
        let lines = self.lyrics.lines();
        if lines.is_empty() {
            return;
        }
        let last = lines.len() - 1;
        let focus = if self.active_index.is_some() {
            self.focus_center.clamp(0., last as f32)
        } else {
            0.
        };
        let active = self.active_index.unwrap_or(0).min(last);
        let mut size = (self.height * 0.28).clamp(13., 34.);
        while size > 11. {
            if self.line_height(&lines[active].text, size) <= self.height {
                break;
            }
            size -= 0.5;
        }
        let gap = (size * 0.62).max(6.);
        let reach = ((self.height / (size * 1.22)).ceil() as usize + 3).clamp(4, 12);
        let lower = focus.floor() as usize;
        let upper = (focus.ceil() as usize).min(last);
        let start = lower.saturating_sub(reach);
        let end = (upper + reach + 1).min(lines.len());
        let count = end - start;
        let mut heights = Vec::with_capacity(count);
        for line in &lines[start..end] {
            heights.push(self.line_height(&line.text, size));
        }
        let mut tops = Vec::with_capacity(count);
        let mut cursor = 0.;
        for height in &heights {
            tops.push(cursor);
            cursor += height + gap;
        }
        let centre = |index: usize| -> f32 {
            let slot = index.saturating_sub(start).min(count.saturating_sub(1));
            tops[slot] + heights[slot] * 0.5
        };
        let lower_centre = centre(lower);
        let upper_centre = centre(upper);
        let fraction = focus - focus.floor();
        let target = lower_centre + (upper_centre - lower_centre) * fraction;
        let origin = bounds.y + bounds.height * 0.5 - target;
        let position = self
            .lyrics
            .adjusted_position(self.position_ms, self.offset_ms);
        let cache = tree.state.downcast_ref::<ParagraphCache>();
        let mut cache = cache.0.borrow_mut();
        cache.clear();
        renderer.with_layer(clip, |renderer| {
            for (slot, index) in (start..end).enumerate() {
                let line = &lines[index];
                if line.text.trim().is_empty() {
                    continue;
                }
                let height = heights[slot];
                let top = origin + tops[slot];
                if top + height < bounds.y - 2. || top > bounds.y + bounds.height + 2. {
                    continue;
                }
                let distance = (index as f32 - focus).abs();
                let inactive = (0.52 - distance * 0.11).max(0.16);
                let line_focus = self
                    .focus
                    .get(&index)
                    .map_or(0., Spring::value)
                    .clamp(0., 1.);
                let edge_distance = ((top + height * 0.5 - bounds.center().y).abs()
                    / (bounds.height * 0.5 + 1.))
                    .clamp(0., 1.);
                let edge_alpha = 1. - edge_distance * edge_distance * 0.62;
                let is_active = self.active_index == Some(index);
                if is_active && !line.words.is_empty() {
                    let spans: Vec<Span<'_, (), Font>> = line
                        .words
                        .iter()
                        .map(|word| {
                            let word_focus = self
                                .word_focus
                                .as_ref()
                                .filter(|(at, _)| *at == word.at_ms && i128::from(*at) <= position)
                                .map_or_else(
                                    || word_highlight(position, word.at_ms),
                                    |(_, value)| *value,
                                );
                            let amount = line_focus * (0.30 + 0.70 * word_focus);
                            let alpha = (inactive + (1. - inactive) * amount) * edge_alpha;
                            Span::new(word.text.as_str())
                                .size(Pixels(size))
                                .font(material::HEADING)
                                .color(Color {
                                    a: alpha,
                                    ..material::TEXT
                                })
                        })
                        .collect();
                    let paragraph = self.span_paragraph(&spans, size);
                    let width = paragraph.min_bounds().width;
                    let x = bounds.x + ((bounds.width - width) * 0.5).max(0.);
                    cache.push(paragraph);
                    TextRenderer::fill_paragraph(
                        renderer,
                        cache.last().expect("lyrics paragraph"),
                        Point::new(x, top),
                        material::TEXT,
                        clip,
                    );
                } else {
                    let alpha = (inactive + (1. - inactive) * line_focus) * edge_alpha;
                    let paragraph =
                        self.paragraph(&line.text, Size::new(self.width, 100_000.), size);
                    let width = paragraph.min_bounds().width;
                    let x = bounds.x + ((bounds.width - width) * 0.5).max(0.);
                    cache.push(paragraph);
                    TextRenderer::fill_paragraph(
                        renderer,
                        cache.last().expect("lyrics paragraph"),
                        Point::new(x, top),
                        Color {
                            a: alpha,
                            ..material::TEXT
                        },
                        clip,
                    );
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synced_lyrics() -> SyncedLyrics {
        capsule::lyrics::parse_lrc(
            "[00:00.00]First line\n[00:02.00]Second line\n[00:04.50]A much longer third line that should wrap neatly inside the compact window",
        )
        .expect("fixture lyrics")
    }

    #[test]
    fn mini_lyrics_stage_renders_synced_and_plain_states() -> anyhow::Result<()> {
        use iced_runtime::{
            UserInterface,
            core::{clipboard, mouse, renderer::Headless},
        };
        let synced = synced_lyrics();
        let mut pane = Pane {
            open: true,
            position_ms: 2500,
            offset_ms: 0,
            ..Pane::default()
        };
        let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
            iced::Font::DEFAULT,
            iced::Pixels(13.),
            Some("tiny-skia"),
        ))
        .expect("test renderer");
        for state in [
            State::Loading,
            State::NotFound,
            State::Ready {
                result: capsule::lyrics::ResultLyrics {
                    provider: capsule::lyrics::ProviderId::new("lrclib")?,
                    document: capsule::lyrics::Document {
                        title: "Song".into(),
                        artist: "Artist".into(),
                        album: None,
                        duration_ms: None,
                        lyrics: Lyrics::Synced(synced.clone()),
                    },
                    freshness: capsule::lyrics::Freshness::Fresh,
                },
                searching_synced: false,
            },
            State::Ready {
                result: capsule::lyrics::ResultLyrics {
                    provider: capsule::lyrics::ProviderId::new("lrclib")?,
                    document: capsule::lyrics::Document {
                        title: "Song".into(),
                        artist: "Artist".into(),
                        album: None,
                        duration_ms: None,
                        lyrics: Lyrics::Plain("Plain lyrics line".into()),
                    },
                    freshness: capsule::lyrics::Freshness::Fresh,
                },
                searching_synced: false,
            },
        ] {
            pane.receiver_state = Some(state);
            pane.active_index = Some(1);
            pane.focus_center.jump(1.);
            let mut ui = UserInterface::build(
                pane.mini_view(420., 120.),
                iced::Size::new(420., 120.),
                Default::default(),
                &mut renderer,
            );
            let _ = ui.update(
                &[iced::Event::Window(iced::window::Event::RedrawRequested(
                    std::time::Instant::now(),
                ))],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut clipboard::Null,
                &mut Vec::new(),
            );
            ui.draw(
                &mut renderer,
                &iced::Theme::Dark,
                &iced::advanced::renderer::Style {
                    text_color: material::TEXT,
                },
                mouse::Cursor::Unavailable,
            );
        }
        Ok(())
    }
    #[test]
    fn mini_lyrics_stage_paints_visible_lyric_lines() -> anyhow::Result<()> {
        use iced_runtime::{UserInterface, core::renderer::Headless};
        let mut pane = Pane {
            open: true,
            position_ms: 2500,
            offset_ms: 0,
            active_index: Some(1),
            receiver_state: Some(State::Ready {
                result: capsule::lyrics::ResultLyrics {
                    provider: capsule::lyrics::ProviderId::new("lrclib")?,
                    document: capsule::lyrics::Document {
                        title: "Song".into(),
                        artist: "Artist".into(),
                        album: None,
                        duration_ms: None,
                        lyrics: Lyrics::Synced(synced_lyrics()),
                    },
                    freshness: capsule::lyrics::Freshness::Fresh,
                },
                searching_synced: false,
            }),
            ..Pane::default()
        };
        pane.focus_center.jump(1.);
        let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
            iced::Font::DEFAULT,
            iced::Pixels(13.),
            Some("tiny-skia"),
        ))
        .expect("test renderer");
        let size = iced::Size::new(420., 120.);
        let mut ui = UserInterface::build(
            pane.mini_view(420., 120.),
            size,
            Default::default(),
            &mut renderer,
        );
        ui.draw(
            &mut renderer,
            &iced::Theme::Dark,
            &iced::advanced::renderer::Style {
                text_color: material::TEXT,
            },
            mouse::Cursor::Unavailable,
        );
        let pixels = renderer.screenshot(iced::Size::new(420, 120), 1., Color::BLACK);
        let mut bright = 0;
        for y in 8..112usize {
            for x in 24..396usize {
                let i = (y * 420 + x) * 4;
                let lum = 0.2126 * f32::from(pixels[i])
                    + 0.7152 * f32::from(pixels[i + 1])
                    + 0.0722 * f32::from(pixels[i + 2]);
                if lum > 120. {
                    bright += 1;
                }
            }
        }
        println!("BRIGHT LYRIC PIXELS: {bright}");
        assert!(
            bright > 150,
            "synced lyric lines should paint visible pixels"
        );
        Ok(())
    }
}

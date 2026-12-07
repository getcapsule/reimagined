use super::{Control, Pointer};
use crate::player_ui::Message;
use iced::advanced::{
    Clipboard, Layout, Shell, Widget,
    graphics::core::Transformation,
    layout, overlay, renderer,
    widget::{Operation, Tree, tree},
};
use iced::{
    Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, mouse, touch, window,
};

pub(in crate::player_ui) fn detent<'a>(
    content: impl Into<Element<'a, Message>>,
    key: Control,
    press: f32,
    enabled: bool,
) -> Element<'a, Message> {
    Element::new(Visual {
        content: content.into(),
        scale: 1. - 0.04 * press,
        offset: Vector::ZERO,
        opacity: 1.,
        passive: false,
        leading: false,
        keep_press: key == Control::Scrubber,
        observer: enabled.then_some(key),
        scroll_input: None,
        edge_fade: None,
    })
}

pub(in crate::player_ui) fn effect<'a>(
    content: impl Into<Element<'a, Message>>,
    scale: f32,
    offset: Vector,
    opacity: f32,
    passive: bool,
) -> Element<'a, Message> {
    Element::new(Visual {
        content: content.into(),
        scale,
        offset,
        opacity,
        passive,
        leading: false,
        keep_press: false,
        observer: None,
        scroll_input: None,
        edge_fade: None,
    })
}

pub(in crate::player_ui) fn lyric_focus(
    content: Element<'_, Message>,
    focus: f32,
) -> Element<'_, Message> {
    Element::new(Visual {
        content,
        scale: 1. + 0.03 * focus,
        offset: Vector::new(0., -focus),
        opacity: 1.,
        passive: false,
        leading: true,
        keep_press: false,
        observer: None,
        scroll_input: None,
        edge_fade: None,
    })
}

pub(in crate::player_ui) fn observe_scroll<'a>(
    content: impl Into<Element<'a, Message>>,
    message: Option<Message>,
) -> Element<'a, Message> {
    Element::new(Visual {
        content: content.into(),
        scale: 1.,
        offset: Vector::ZERO,
        opacity: 1.,
        passive: false,
        leading: false,
        keep_press: false,
        observer: None,
        scroll_input: message,
        edge_fade: None,
    })
}

pub(in crate::player_ui) fn fade_scroll_edges<'a>(
    content: impl Into<Element<'a, Message>>,
    top: f32,
    bottom: f32,
) -> Element<'a, Message> {
    Element::new(Visual {
        content: content.into(),
        scale: 1.,
        offset: Vector::ZERO,
        opacity: 1.,
        passive: false,
        leading: false,
        keep_press: false,
        observer: None,
        scroll_input: None,
        edge_fade: Some((top, bottom)),
    })
}

struct Visual<'a> {
    content: Element<'a, Message>,
    scale: f32,
    offset: Vector,
    opacity: f32,
    passive: bool,
    leading: bool,
    keep_press: bool,
    observer: Option<Control>,
    scroll_input: Option<Message>,
    edge_fade: Option<(f32, f32)>,
}

fn draw_scroll_edges(
    renderer: &mut Renderer,
    viewport: Rectangle,
    (top, bottom): (f32, f32),
    draw: impl Fn(&mut Renderer, &Rectangle),
) {
    use iced::advanced::Renderer as _;

    let Renderer::Primary(gpu) = renderer else {
        draw(renderer, &viewport);
        return;
    };
    let opacity = gpu.replace_opacity(1.);
    let mut draw_band = |y, height, alpha| {
        if let Renderer::Primary(gpu) = renderer {
            gpu.replace_opacity(opacity * alpha);
        }
        let band = Rectangle {
            y,
            height,
            ..viewport
        };
        renderer.with_layer(band, |renderer| draw(renderer, &band));
    };

    let top = top.min(viewport.height * 0.25);
    let bottom = bottom.min(viewport.height * 0.30);
    let end = viewport.y + viewport.height;
    draw_band(viewport.y + top, viewport.height - top - bottom, 1.);

    const STEPS: u8 = 8;
    const CLEAR_STEPS: u8 = 2;
    let top_step = top / f32::from(STEPS);
    let bottom_step = bottom / f32::from(STEPS);
    for step in CLEAR_STEPS..STEPS {
        let distance = f32::from(step);
        let t = (f32::from(step - CLEAR_STEPS) + 0.5) / f32::from(STEPS - CLEAR_STEPS);
        let alpha = t * t * (3. - 2. * t);
        draw_band(viewport.y + distance * top_step, top_step, alpha);
        draw_band(end - (distance + 1.) * bottom_step, bottom_step, alpha);
    }
    if let Renderer::Primary(gpu) = renderer {
        gpu.replace_opacity(opacity);
    }
}

#[derive(Default)]
struct Input {
    pointer: Pointer,
    pressed: bool,
}

impl Widget<Message, Theme, Renderer> for Visual<'_> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Input>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Input::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.children[0].diff(&self.content);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if !self.passive {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                operation,
            );
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if self.passive {
            return;
        }
        let inside = |point| layout.bounds().contains(point) && viewport.contains(point);
        let over = cursor.position().is_some_and(inside) && !cursor.is_levitating();
        if let Some(key) = self.observer {
            let state = tree.state.downcast_mut::<Input>();
            let pointer = match event {
                Event::Mouse(mouse::Event::CursorMoved { .. }) => Pointer {
                    hover: over,
                    press: (over || self.keep_press) && state.pressed,
                },
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if over => {
                    state.pressed = true;
                    Pointer {
                        hover: true,
                        press: true,
                    }
                }
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    state.pressed = false;
                    Pointer {
                        hover: over,
                        press: false,
                    }
                }
                Event::Touch(touch::Event::FingerPressed { position, .. }) if inside(*position) => {
                    state.pressed = true;
                    Pointer {
                        hover: false,
                        press: true,
                    }
                }
                Event::Touch(touch::Event::FingerMoved { position, .. }) if state.pressed => {
                    Pointer {
                        hover: false,
                        press: self.keep_press || inside(*position),
                    }
                }
                Event::Touch(
                    touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. },
                )
                | Event::Window(window::Event::Unfocused) => {
                    state.pressed = false;
                    Pointer::default()
                }
                Event::Mouse(mouse::Event::CursorLeft) => {
                    state.pressed &= self.keep_press;
                    Pointer {
                        hover: false,
                        press: state.pressed,
                    }
                }
                _ => state.pointer,
            };
            if state.pointer != pointer {
                state.pointer = pointer;
                shell.publish(Message::MotionPointer(key, pointer));
            }
        }
        if let Some(scroll_input) = &self.scroll_input
            && (matches!(event, Event::Mouse(mouse::Event::WheelScrolled { .. })) && over
                || matches!(
                    event,
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                ) && over
                    && cursor.position().is_some_and(|point| {
                        point.x >= layout.bounds().x + layout.bounds().width - 8.
                    })
                || matches!(event, Event::Touch(touch::Event::FingerMoved { position, .. }) if inside(*position)))
        {
            shell.publish(scroll_input.clone());
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let opacity = self.opacity.clamp(0., 1.);
        if self.passive && (opacity == 0. || matches!(renderer, Renderer::Secondary(_))) {
            return;
        }
        if let Some(edges) = self.edge_fade {
            draw_scroll_edges(renderer, *viewport, edges, |renderer, band| {
                self.content.as_widget().draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    style,
                    layout,
                    cursor,
                    band,
                );
            });
            return;
        }
        let draw = |renderer: &mut Renderer| {
            if opacity < 1.
                && let Renderer::Primary(gpu) = renderer
            {
                let previous = gpu.replace_opacity(opacity);
                self.content.as_widget().draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    style,
                    layout,
                    if self.passive {
                        mouse::Cursor::Unavailable
                    } else {
                        cursor
                    },
                    viewport,
                );
                if let Renderer::Primary(gpu) = renderer {
                    gpu.replace_opacity(previous);
                }
            } else {
                self.content.as_widget().draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    style,
                    layout,
                    cursor,
                    viewport,
                );
                if opacity < 1. && matches!(renderer, Renderer::Secondary(_)) {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: layout.bounds(),
                            ..Default::default()
                        },
                        Color {
                            a: 0.45 * (1. - opacity),
                            ..crate::player_ui::background::BASE
                        },
                    );
                }
            }
        };
        if self.scale == 1. && self.offset == Vector::ZERO {
            draw(renderer);
        } else {
            let bounds = layout.bounds();
            let mut center = bounds.center();
            if self.leading {
                center.x = bounds.x;
            }
            renderer.with_transformation(
                Transformation::translate(center.x + self.offset.x, center.y + self.offset.y)
                    * Transformation::scale(self.scale)
                    * Transformation::translate(-center.x, -center.y),
                draw,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if self.passive {
            return mouse::Interaction::None;
        }
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        if self.passive {
            return None;
        }
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

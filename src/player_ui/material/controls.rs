use super::{SECONDARY, TEXT, glaze};
use iced::{
    Border, Color, Shadow, Theme, Vector,
    widget::{
        button, container, overlay::menu, pick_list, scrollable, slider, text_input, toggler,
    },
};

const ROUND: f32 = 18.;
const FOCUS: Color = Color::from_rgba(0.52, 0.73, 1., 0.85);

fn border(alpha: f32) -> Border {
    Border {
        radius: ROUND.into(),
        width: 1.,
        color: Color::from_rgba(1., 1., 1., alpha),
    }
}
fn shadow(pressed: bool) -> Shadow {
    Shadow {
        color: Color::from_rgba(0., 0., 0., if pressed { 0.12 } else { 0.22 }),
        offset: Vector::new(0., if pressed { 1. } else { 2. }),
        blur_radius: if pressed { 3. } else { 8. },
    }
}

pub(in crate::player_ui) fn glass_button(_: &Theme, status: button::Status) -> button::Style {
    let hover = matches!(status, button::Status::Hovered);
    let pressed = matches!(status, button::Status::Pressed);
    let disabled = matches!(status, button::Status::Disabled);
    button::Style {
        background: Some(glaze(
            if disabled {
                0.035
            } else if pressed {
                0.10
            } else if hover {
                0.20
            } else {
                0.12
            },
            if disabled {
                0.015
            } else if pressed {
                0.045
            } else {
                0.055
            },
        )),
        border: border(if disabled {
            0.08
        } else if hover {
            0.30
        } else {
            0.19
        }),
        text_color: if disabled {
            Color {
                a: 0.42,
                ..SECONDARY
            }
        } else {
            TEXT
        },
        shadow: if disabled {
            Shadow::default()
        } else {
            shadow(pressed)
        },
        ..Default::default()
    }
}
pub(in crate::player_ui) fn prominent(theme: &Theme, status: button::Status) -> button::Style {
    let mut style = glass_button(theme, status);
    if status != button::Status::Disabled {
        let pressed = status == button::Status::Pressed;
        style.background = Some(glaze(
            if pressed { 0.21 } else { 0.32 },
            if pressed { 0.11 } else { 0.18 },
        ));
        style.border.color.a = 0.36;
    }
    style
}
pub(in crate::player_ui) fn quiet_button(theme: &Theme, status: button::Status) -> button::Style {
    let mut style = glass_button(theme, status);
    if matches!(status, button::Status::Active | button::Status::Disabled) {
        style.background = None;
        style.border.color = Color::TRANSPARENT;
    }
    style.shadow = Shadow::default();
    style
}
pub(in crate::player_ui) fn field(_: &Theme, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });
    let disabled = status == text_input::Status::Disabled;
    let mut rim = border(if matches!(status, text_input::Status::Hovered) {
        0.27
    } else {
        0.14
    });
    if focused {
        rim.color = FOCUS;
        rim.width = 1.5;
    }
    text_input::Style {
        background: glaze(if focused { 0.10 } else { 0.055 }, 0.025),
        border: rim,
        icon: SECONDARY,
        placeholder: Color {
            a: if disabled { 0.3 } else { 0.72 },
            ..SECONDARY
        },
        value: Color {
            a: if disabled { 0.4 } else { 1. },
            ..TEXT
        },
        selection: Color::from_rgba(0.39, 0.64, 1., 0.35),
    }
}
pub(in crate::player_ui) fn select(_: &Theme, status: pick_list::Status) -> pick_list::Style {
    let active = !matches!(status, pick_list::Status::Active);
    pick_list::Style {
        text_color: TEXT,
        placeholder_color: SECONDARY,
        handle_color: Color { a: 0.8, ..TEXT },
        background: glaze(if active { 0.18 } else { 0.10 }, 0.045),
        border: border(if active { 0.30 } else { 0.18 }),
    }
}
pub(in crate::player_ui) fn select_menu(_: &Theme) -> menu::Style {
    menu::Style {
        background: Color::from_rgba(0.08, 0.09, 0.115, 0.96).into(),
        border: border(0.22),
        text_color: TEXT,
        selected_text_color: Color::WHITE,
        selected_background: glaze(0.20, 0.10),
        shadow: Shadow {
            color: Color::from_rgba(0., 0., 0., 0.38),
            offset: Vector::new(0., 8.),
            blur_radius: 24.,
        },
    }
}
pub(in crate::player_ui) fn switch(_: &Theme, status: toggler::Status) -> toggler::Style {
    let (on, hover, disabled) = match status {
        toggler::Status::Active { is_toggled } => (is_toggled, false, false),
        toggler::Status::Hovered { is_toggled } => (is_toggled, true, false),
        toggler::Status::Disabled { is_toggled } => (is_toggled, false, true),
    };
    let tint = if on {
        Color::from_rgba(0.16, 0.76, 0.40, if disabled { 0.3 } else { 0.9 })
    } else {
        Color::from_rgba(1., 1., 1., if hover { 0.16 } else { 0.10 })
    };
    toggler::Style {
        background: tint.into(),
        background_border_width: 1.,
        background_border_color: Color::from_rgba(1., 1., 1., if on { 0.24 } else { 0.18 }),
        foreground: glaze(
            if disabled { 0.45 } else { 0.97 },
            if disabled {
                0.25
            } else if hover {
                0.90
            } else {
                0.78
            },
        ),
        foreground_border_width: 1.,
        foreground_border_color: Color::from_rgba(1., 1., 1., 0.7),
        text_color: Some(if disabled {
            Color { a: 0.45, ..TEXT }
        } else {
            TEXT
        }),
        border_radius: None,
        padding_ratio: 0.11,
    }
}
fn slider_style(theme: &Theme, status: slider::Status, radius: f32, width: f32) -> slider::Style {
    let grow = match status {
        slider::Status::Dragged => 2.,
        slider::Status::Hovered => 1.,
        _ => 0.,
    };
    let mut style = slider::default(theme, status).with_circular_handle(radius + grow);
    style.rail.width = width;
    style.rail.border = Border {
        radius: 8.into(),
        ..Default::default()
    };
    style.rail.backgrounds = (glaze(0.82, 0.52), Color::from_rgba(1., 1., 1., 0.15).into());
    style.handle.background = glaze(0.98, 0.78);
    style.handle.border_width = 1.;
    style.handle.border_color = Color::from_rgba(1., 1., 1., 0.8);
    style
}
pub(in crate::player_ui) fn range(theme: &Theme, status: slider::Status) -> slider::Style {
    slider_style(theme, status, 6., 4.)
}
pub(in crate::player_ui) fn timeline(theme: &Theme, hover: f32, press: f32) -> slider::Style {
    let mut style = slider_style(
        theme,
        slider::Status::Active,
        3. + hover + 1.5 * press,
        3. + 1.5 * hover + press,
    );
    style.rail.backgrounds.0 = theme.palette().primary.into();
    style.handle.background = TEXT.into();
    style
}
pub(in crate::player_ui) fn volume(theme: &Theme, status: slider::Status) -> slider::Style {
    slider_style(theme, status, 5., 3.)
}
pub(in crate::player_ui) fn hint(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Color::from_rgba(0.08, 0.09, 0.115, 0.96).into()),
        text_color: Some(TEXT),
        border: border(0.20),
        shadow: shadow(false),
        ..Default::default()
    }
}

pub(in crate::player_ui) fn scrollbar(
    theme: &Theme,
    status: scrollable::Status,
) -> scrollable::Style {
    let (
        horizontal_hover,
        vertical_hover,
        horizontal_drag,
        vertical_drag,
        horizontal_disabled,
        vertical_disabled,
    ) = match status {
        scrollable::Status::Active {
            is_horizontal_scrollbar_disabled: h,
            is_vertical_scrollbar_disabled: v,
        } => (false, false, false, false, h, v),
        scrollable::Status::Hovered {
            is_horizontal_scrollbar_hovered: h,
            is_vertical_scrollbar_hovered: v,
            is_horizontal_scrollbar_disabled: hd,
            is_vertical_scrollbar_disabled: vd,
        } => (h, v, false, false, hd, vd),
        scrollable::Status::Dragged {
            is_horizontal_scrollbar_dragged: h,
            is_vertical_scrollbar_dragged: v,
            is_horizontal_scrollbar_disabled: hd,
            is_vertical_scrollbar_disabled: vd,
        } => (false, false, h, v, hd, vd),
    };
    let rail = |hover, drag, disabled| {
        let (top, bottom, rim) = if disabled {
            (0., 0., 0.)
        } else if drag {
            (0.62, 0.36, 0.38)
        } else if hover {
            (0.44, 0.22, 0.28)
        } else {
            (0.25, 0.12, 0.16)
        };
        scrollable::Rail {
            background: (hover || drag).then(|| glaze(0.055, 0.025)),
            border: Border::default().rounded(99),
            scroller: scrollable::Scroller {
                background: glaze(top, bottom),
                border: Border {
                    radius: 99.into(),
                    width: 1.,
                    color: Color::from_rgba(1., 1., 1., rim),
                },
            },
        }
    };
    scrollable::Style {
        vertical_rail: rail(vertical_hover, vertical_drag, vertical_disabled),
        horizontal_rail: rail(horizontal_hover, horizontal_drag, horizontal_disabled),
        gap: None,
        ..scrollable::default(theme, status)
    }
}

use iced::Color;
use std::time::Instant;

pub(super) mod visual;

#[derive(Debug, Clone, Copy)]
pub(super) struct Spring {
    position: f32,
    velocity: f32,
    target: f32,
    stiffness: f32,
    damping: f32,
    tolerance: f32,
    last: Option<Instant>,
}

impl Spring {
    pub(super) fn new(position: f32, frequency: f32, tolerance: f32) -> Self {
        Self {
            position,
            target: position,
            velocity: 0.,
            stiffness: frequency * frequency,
            damping: 2. * frequency,
            tolerance,
            last: None,
        }
    }

    pub(super) fn value(&self) -> f32 {
        self.position
    }

    pub(super) fn target(&self) -> f32 {
        self.target
    }

    pub(super) fn active(&self) -> bool {
        self.last.is_some()
    }

    pub(super) fn retarget(&mut self, target: f32, now: Instant) {
        if self.target == target {
            return;
        }
        self.step(now);
        self.target = target;
        self.last = Some(now);
        self.settle();
    }

    pub(super) fn jump(&mut self, position: f32) {
        self.target = position;
        self.position = position;
        self.velocity = 0.;
        self.last = None;
    }

    pub(super) fn step(&mut self, now: Instant) -> bool {
        let Some(last) = self.last else { return false };
        let Some(elapsed) = now.checked_duration_since(last) else {
            return false;
        };
        let dt = elapsed.as_secs_f32().min(1.);
        let offset = self.position - self.target;
        let frequency = self.damping * 0.5;
        let slope = self.velocity + frequency * offset;
        let decay = (-frequency * dt).exp();
        self.position = self.target + (offset + slope * dt) * decay;
        self.velocity =
            (self.velocity - self.stiffness * offset * dt - frequency * self.velocity * dt) * decay;
        self.last = Some(now);
        self.settle();
        true
    }

    fn settle(&mut self) {
        if (self.position - self.target).abs() <= self.tolerance
            && self.velocity.abs() <= self.tolerance * self.damping
        {
            self.jump(self.target);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Control {
    Rail,
    Navigation(u8),
    Transport(u8),
    Following,
    Scrubber,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Pointer {
    pub hover: bool,
    pub press: bool,
}

struct Detent {
    hover: Spring,
    press: Spring,
}

impl Default for Detent {
    fn default() -> Self {
        Self {
            hover: Spring::new(0., 37., 0.004),
            press: Spring::new(0., 58., 0.008),
        }
    }
}

pub(super) struct Motion {
    pub rail: Spring,
    pub views: [Spring; super::Screen::ALL.len()],
    pub navigation: Spring,
    pub navigation_opacity: Spring,
    controls: std::collections::HashMap<Control, Detent>,
    accent: [Spring; 3],
}

impl Default for Motion {
    fn default() -> Self {
        let accent = super::background::FALLBACK_ACCENT;
        Self {
            rail: Spring::new(1., 26., 0.004),
            views: std::array::from_fn(|index| {
                Spring::new(
                    if index == super::Screen::Discover as usize {
                        1.
                    } else {
                        0.
                    },
                    27.,
                    0.012,
                )
            }),
            navigation: Spring::new(1., 30., 0.008),
            navigation_opacity: Spring::new(1., 32., 0.008),
            controls: Default::default(),
            accent: [accent.r, accent.g, accent.b].map(|value| Spring::new(value, 12., 0.002)),
        }
    }
}

impl Motion {
    pub(super) fn active(&self) -> bool {
        self.rail.active()
            || self.views.iter().any(Spring::active)
            || self.navigation.active()
            || self.navigation_opacity.active()
            || self.accent.iter().any(Spring::active)
            || self
                .controls
                .values()
                .any(|control| control.hover.active() || control.press.active())
    }

    pub(super) fn step(&mut self, now: Instant) {
        for spring in [
            &mut self.rail,
            &mut self.navigation,
            &mut self.navigation_opacity,
        ]
        .into_iter()
        .chain(&mut self.views)
        .chain(&mut self.accent)
        {
            spring.step(now);
        }
        self.controls.retain(|_, control| {
            control.hover.step(now);
            control.press.step(now);
            control.hover.active()
                || control.press.active()
                || control.hover.value() != 0.
                || control.press.value() != 0.
        });
    }

    pub(super) fn pointer(&mut self, key: Control, state: Pointer, now: Instant) {
        let detent = self.controls.entry(key).or_default();
        detent
            .hover
            .retarget(if state.hover { 1. } else { 0. }, now);
        detent
            .press
            .retarget(if state.press { 1. } else { 0. }, now);
    }

    pub(super) fn sample(&self, key: Control) -> (f32, f32) {
        self.controls.get(&key).map_or((0., 0.), |d| {
            (d.hover.value().clamp(0., 1.), d.press.value().clamp(0., 1.))
        })
    }

    pub(super) fn set_accent(&mut self, accent: Color, now: Instant) {
        for (channel, target) in self.accent.iter_mut().zip([accent.r, accent.g, accent.b]) {
            channel.retarget(target, now);
        }
    }

    pub(super) fn accent(&self) -> Color {
        let [r, g, b] = self.accent.map(|channel| channel.value().clamp(0., 1.));
        Color::from_rgb(r, g, b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn retarget_keeps_position_and_velocity_and_sleeps_at_rest() {
        let start = Instant::now();
        let mut spring = Spring::new(0., 25., 0.003);
        spring.retarget(1., start);
        let now = start + Duration::from_millis(48);
        spring.step(now);
        let before = (spring.position, spring.velocity);
        spring.retarget(0., now);
        assert_eq!((spring.position, spring.velocity), before);
        spring.step(now + Duration::from_secs(1));
        assert_eq!(spring.value(), 0.);
        assert!(!spring.active());
    }

    #[test]
    fn sixty_and_one_hundred_twenty_hertz_produce_the_same_motion() {
        let start = Instant::now();
        let mut coarse = Spring::new(0., 25., 0.001);
        coarse.retarget(1., start);
        let mut fine = coarse;
        for frame in 1..=12 {
            fine.step(start + Duration::from_secs_f64(f64::from(frame) / 120.));
            if frame % 2 == 0 {
                coarse.step(start + Duration::from_secs_f64(f64::from(frame) / 120.));
            }
        }
        assert!((coarse.value() - fine.value()).abs() < 0.0001);
        assert!((coarse.velocity - fine.velocity).abs() < 0.0001);
    }
}

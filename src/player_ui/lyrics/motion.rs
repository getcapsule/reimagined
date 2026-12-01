use std::time::Instant;

#[derive(Debug, Default)]
pub(super) struct Follow {
    from: f32,
    target: f32,
    value: f32,
    started: Option<Instant>,
}

impl Follow {
    pub(super) fn moving(&self) -> bool {
        self.started.is_some()
    }
    pub(super) fn retarget(&mut self, target: f32, now: Instant) {
        let _ = self.sample(now);
        self.from = self.value;
        self.target = target;
        self.started = (self.from != target).then_some(now);
    }
    pub(super) fn sample(&mut self, now: Instant) -> Option<f32> {
        let started = self.started?;
        let progress = (now.saturating_duration_since(started).as_secs_f32() / 0.4).min(1.);
        self.value = self.from + (self.target - self.from) * (1. - (1. - progress).powi(3));
        if progress >= 1. {
            self.started = None;
        }
        Some(self.value)
    }
}

pub(super) fn line(position: i128, start: u64, next: Option<u64>) -> f32 {
    let fade = |start| super::word_highlight_with_duration(position, start, 240.);
    fade(start) * (1. - next.map_or(0., fade))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn lines_crossfade_and_follow_moves_between_positions() {
        assert_eq!(line(1000, 1000, Some(2000)), 0.);
        assert_eq!(line(1120, 1000, Some(2000)), 0.5);
        assert_eq!(line(1240, 1000, Some(2000)), 1.);
        assert_eq!(line(2120, 1000, Some(2000)), 0.5);
        assert_eq!(line(2240, 1000, Some(2000)), 0.);
        assert_eq!(line(2120, 2000, None), 0.5);
        let now = Instant::now();
        let mut follow = Follow::default();
        follow.retarget(1., now);
        let halfway = follow.sample(now + Duration::from_millis(200)).unwrap();
        assert!(halfway > 0. && halfway < 1.);
        follow.retarget(0., now + Duration::from_millis(200));
        assert_eq!(
            follow.sample(now + Duration::from_millis(200)),
            Some(halfway)
        );
        assert_eq!(follow.sample(now + Duration::from_millis(600)), Some(0.));
        assert!(!follow.moving());
    }
}

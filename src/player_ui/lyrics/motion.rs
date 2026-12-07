use crate::player_ui::motion::Spring;
use iced::advanced::widget::{
    Id, Operation, operate,
    operation::{Outcome, Scrollable, scrollable::AbsoluteOffset},
};
use iced::{Rectangle, Task, Vector};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

pub(super) const SCROLLER: &str = "lyrics-lines";

pub(super) const ACTIVE_LINE: &str = "active-lyric-line";

pub(super) struct Follow {
    pub spring: Spring,
    generation: Arc<AtomicU64>,
}

impl Default for Follow {
    fn default() -> Self {
        Self {
            spring: Spring::new(0., 18., 0.35),
            generation: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl Follow {
    pub fn cancel(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.spring.jump(self.spring.value());
    }

    pub fn invalidate(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    pub fn scroll<M: Send + 'static>(&self, y: f32) -> Task<M> {
        operate(Scroll {
            generation: Arc::clone(&self.generation),
            expected: self.generation(),
            y,
        })
    }

    pub fn advance<M: Send + 'static>(&mut self, now: Instant) -> Task<M> {
        if self.spring.step(now) {
            self.scroll(self.spring.value().max(0.))
        } else {
            Task::none()
        }
    }
}

struct Scroll {
    generation: Arc<AtomicU64>,
    expected: u64,
    y: f32,
}

impl<M> Operation<M> for Scroll {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<M>)) {
        if self.generation.load(Ordering::Relaxed) == self.expected {
            operate(self);
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        _: Rectangle,
        _: Vector,
        state: &mut dyn Scrollable,
    ) {
        if id == Some(&Id::new(SCROLLER))
            && self.generation.load(Ordering::Relaxed) == self.expected
        {
            state.scroll_to(AbsoluteOffset {
                x: None,
                y: Some(self.y),
            });
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(in crate::player_ui) struct Geometry {
    pub current: f32,
    pub target: f32,
}

pub(super) fn measure() -> Task<Geometry> {
    operate(Measure {
        scroll: None,
        row: None,
    })
}

struct Measure {
    scroll: Option<(Rectangle, Rectangle, f32)>,
    row: Option<Rectangle>,
}

impl Operation<Geometry> for Measure {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Geometry>)) {
        if self.row.is_none() {
            operate(self);
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&Id::new(ACTIVE_LINE)) {
            self.row = Some(bounds);
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        if id == Some(&Id::new(SCROLLER)) {
            self.scroll = Some((bounds, content, translation.y));
        }
    }

    fn finish(&self) -> Outcome<Geometry> {
        let (Some(row), Some((bounds, content, current))) = (self.row, self.scroll) else {
            return Outcome::None;
        };
        Outcome::Some(Geometry {
            current,
            target: (row.center().y - bounds.y - bounds.height * 0.35)
                .clamp(0., (content.height - bounds.height).max(0.)),
        })
    }
}

//! What each kind of control costs, for finding the ones that make a frame slow.
//!
//! Start the program with `HORIZON_UI_COSTS=1`, or call [`set_on`]. Every call that the runtime makes into a control is
//! then counted and timed under the name of its type, until [`take`] hands the numbers over. A control that keeps
//! others for itself and calls them has their time in its own. Off, which is the usual, a call costs one look at a
//! thread's own variable.
//!
//! The rows of the runtime, which begin with a small letter, hold the calls of the controls in them. So `layout` of
//! 3 ms beside a `measure` of 2 ms means that 1 ms went on the way through the tree.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Set to anything but `0` or nothing, the counting is on from the start.
pub const ENVIRONMENT_VARIABLE: &str = "HORIZON_UI_COSTS";

/// What was asked of a control.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Work {
    Event,
    Tick,
    Measure,
    Paint,
    Overlay,
    /// All of the runtime's own step, with what the controls did in it.
    Step,
}

impl Work {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Event => "event",
            Self::Tick => "tick",
            Self::Measure => "measure",
            Self::Paint => "paint",
            Self::Overlay => "overlay",
            Self::Step => "step",
        }
    }
}

/// What one kind of control took for one kind of work.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cost {
    /// The type of the control with its path, or the name of a step of the runtime.
    pub kind: &'static str,
    pub work: Work,
    pub calls: u64,
    pub time: Duration,
    /// The rectangles, images and letters that it drew.
    pub quads: u64,
}

#[derive(Clone, Copy, Default)]
struct Sum {
    calls: u64,
    time: Duration,
    quads: u64,
}

thread_local! {
    static ON: Cell<Option<bool>> = const { Cell::new(None) };
    static SUMS: RefCell<HashMap<(&'static str, Work), Sum>> = RefCell::default();
}

/// Whether this thread counts.
pub fn is_on() -> bool {
    ON.get().unwrap_or_else(|| {
        let on = std::env::var(ENVIRONMENT_VARIABLE).is_ok_and(|v| !matches!(v.trim(), "" | "0"));
        ON.set(Some(on));
        on
    })
}

pub fn set_on(on: bool) {
    ON.set(Some(on));
}

/// What was counted since the last time, the longest first.
pub fn take() -> Vec<Cost> {
    let mut costs: Vec<Cost> = SUMS
        .take()
        .into_iter()
        .map(|((kind, work), sum)| Cost {
            kind,
            work,
            calls: sum.calls,
            time: sum.time,
            quads: sum.quads,
        })
        .collect();
    costs.sort_by(|a, b| b.time.cmp(&a.time).then(a.kind.cmp(b.kind)));
    costs
}

pub(crate) fn start() -> Option<Instant> {
    is_on().then(Instant::now)
}

/// `kind` is only asked for while it counts.
pub(crate) fn stop(
    started: Option<Instant>,
    kind: impl FnOnce() -> &'static str,
    work: Work,
    quads: usize,
) {
    let Some(started) = started else {
        return;
    };
    let time = started.elapsed();
    SUMS.with_borrow_mut(|sums| {
        let sum = sums.entry((kind(), work)).or_default();
        sum.calls += 1;
        sum.time += time;
        sum.quads += quads as u64;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Paint, Ui, Widget};
    use glam::Vec2;
    use horizon_core::{Color, Rect};
    use horizon_graphics::Canvas;
    use horizon_input::InputState;

    struct Two;
    impl Widget for Two {
        fn paint(&self, ctx: &mut Paint<'_>) {
            for x in [0., 5.] {
                ctx.canvas.fill_rect(Rect::new(x, 0., 4., 4.), Color::WHITE);
            }
        }
        fn measure(&self, _: &horizon_graphics::Font, _: Vec2) -> Vec2 {
            Vec2::splat(10.)
        }
    }

    fn a_frame(ui: &mut Ui, canvas: &mut Canvas) {
        canvas.clear();
        ui.update(&InputState::default(), Rect::new(0., 0., 100., 100.), 0.016);
        ui.draw(canvas, 1.);
    }

    #[test]
    fn a_control_is_counted_under_its_type_and_only_while_it_is_on() {
        let (mut ui, mut canvas) = (Ui::default(), Canvas::new());
        ui.add(Two);
        set_on(false);
        a_frame(&mut ui, &mut canvas);
        assert!(take().is_empty());

        set_on(true);
        a_frame(&mut ui, &mut canvas);
        a_frame(&mut ui, &mut canvas);
        set_on(false);
        let costs = take();
        let of = |work| {
            costs
                .iter()
                .find(|c| c.kind.ends_with("::Two") && c.work == work)
                .copied()
        };
        let painted = of(Work::Paint).expect("it was painted");
        assert_eq!((painted.calls, painted.quads), (2, 4));
        assert_eq!(of(Work::Tick).expect("it ticked").calls, 2);
        assert!(costs.iter().any(|c| c.kind == "draw" && c.calls == 2));
        assert!(take().is_empty(), "it was handed over");
    }
}

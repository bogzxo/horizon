//! Tests that count what a control does while nothing happens to it. One line is a whole test:
//!
//! ```
//! # use horizon_ui::Button;
//! horizon_ui::at_rest::assert_rests(Button::new("Save"));
//! ```
//!
//! A count is the same on every computer and under any load, so it tells more than a time and never fails by chance.
//! [`leave_alone`] gives the numbers for a tree of a program's own.

use crate::costs::{self, Asker, Work};
use crate::{Ui, Widget};
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::InputState;

const FRAME: f32 = 1. / 60.;
/// So many frames an entrance or a first look at a file may take.
const SETTLES: usize = 180;
const FRAMES: u64 = 30;
/// A caret blinks more slowly than this, and what asks more often keeps the window awake.
const OFTEN: f32 = 0.25;

/// What happened in frames in which nothing did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rest {
    pub frames: u64,
    /// Who asked for another frame, by the line in the code.
    pub askers: Vec<Asker>,
    /// The controls that were measured again, with how often.
    pub measured: Vec<(&'static str, u64)>,
    /// Texts that were laid out again.
    pub shaped: u64,
    /// Frames that looked other than the one before.
    pub other: u64,
}

impl Rest {
    /// What is wrong with it, or nothing. Something that wants to be painted again after a while, such as a caret, is fine.
    pub fn faults(&self) -> Vec<String> {
        let mut faults = Vec::new();
        for asker in self.askers.iter().filter(|asker| asker.soonest < OFTEN) {
            faults.push(format!("{} asked {} times for a frame in {:.3} s", asker.place, asker.times, asker.soonest));
        }
        for (kind, times) in &self.measured {
            faults.push(format!("{kind} was measured {times} times"));
        }
        if self.shaped > 0 {
            faults.push(format!("{} texts were laid out again", self.shaped));
        }
        if self.other > 0 && self.askers.is_empty() {
            faults.push(format!("{} frames looked other than the one before, and nobody had asked for them", self.other));
        }
        faults
    }
}

/// Draws the tree until it asks for no more frames, and then so often that a control which never rests is found.
pub fn leave_alone(ui: &mut Ui, viewport: Rect) -> Rest {
    let mut before = Canvas::new();
    let mut now = Canvas::new();
    let mut a_frame = |ui: &mut Ui, canvas: &mut Canvas| {
        canvas.clear();
        ui.update(&InputState::default(), viewport, FRAME);
        ui.draw(canvas, 1.);
    };
    for _ in 0..SETTLES {
        a_frame(ui, &mut before);
        if !ui.needs_redraw() && ui.redraw_after_seconds().is_none_or(|after| after >= OFTEN) {
            break;
        }
    }
    a_frame(ui, &mut before);

    let was_on = costs::is_on();
    costs::set_on(true);
    // What was counted up to here is somebody else's.
    let (earlier, askers) = (costs::take(), costs::take_askers());
    let text = Font::text_work().shaped;
    let mut rest = Rest { frames: FRAMES, ..Rest::default() };
    for _ in 0..FRAMES {
        a_frame(ui, &mut now);
        rest.other += u64::from(!now.draws_the_same(&before));
        std::mem::swap(&mut now, &mut before);
    }
    rest.shaped = Font::text_work().shaped - text;
    rest.askers = costs::take_askers();
    let measured = costs::take().into_iter().filter(|cost| cost.work == Work::Measure && cost.kind.contains("::"));
    rest.measured = measured.map(|cost| (cost.kind, cost.calls)).collect();
    costs::set_on(was_on);
    costs::put_back(earlier, askers);
    rest
}

/// Fails if the control, alone in a window, asks for frames, is measured, lays texts out or looks different while nothing happens.
#[track_caller]
pub fn assert_rests(control: impl Widget) {
    let kind = std::any::type_name_of_val(&control);
    let mut ui = Ui::new();
    ui.add(control);
    let faults = leave_alone(&mut ui, Rect::new(0., 0., 800., 600.)).faults();
    assert!(faults.is_empty(), "{kind} doesn't rest while nothing happens:\n  {}", faults.join("\n  "));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EventCtx, Paint};
    use glam::Vec2;
    use horizon_core::Color;

    /// Grows by a point with each frame, and says so or not.
    struct Restless {
        asks: bool,
        width: f32,
    }

    impl Widget for Restless {
        fn measure(&self, _: &Font, _: Vec2) -> Vec2 {
            Vec2::splat(20.)
        }
        fn paint(&self, ctx: &mut Paint<'_>) {
            // At its own place, because what lies outside of a control is left out.
            ctx.canvas.fill_rect(Rect::new(ctx.bounds.x, ctx.bounds.y, self.width, 9.), Color::WHITE);
        }
        fn tick(&mut self, ctx: &mut EventCtx, _: f32) {
            self.width += 1.;
            if self.asks {
                ctx.redraw();
            }
        }
    }

    fn faults(asks: bool) -> Vec<String> {
        let mut ui = Ui::new();
        ui.add(Restless { asks, width: 0. });
        leave_alone(&mut ui, Rect::new(0., 0., 100., 100.)).faults()
    }

    #[test]
    fn a_control_that_never_rests_is_named_with_its_line() {
        let said = faults(true);
        assert!(said.iter().any(|fault| fault.contains("at_rest.rs") && fault.contains("30 times")), "{said:?}");
        let silent = faults(false);
        assert!(silent.iter().any(|fault| fault.contains("nobody had asked")), "{silent:?}");
    }

    #[test]
    fn the_usual_controls_rest() {
        use crate::{Button, controls::{Label, Slider, TextBox, Toggle}, editor::CodeEditor, log_view::LogView};
        assert_rests(Button::new("Save"));
        assert_rests(Label::new("A few words"));
        assert_rests(TextBox::new("A few words"));
        assert_rests(Toggle::new("Notifications"));
        assert_rests(Slider::new(0., 100., 40.));
        assert_rests(LogView::new("a line\n"));
        assert_rests(CodeEditor::new("let a = 1;\nlet b = 2;\n"));
    }
}

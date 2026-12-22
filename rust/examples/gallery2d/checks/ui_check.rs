//! What every UI check scene shares: a compositor laid out in a fixed screen, a [`Script`] standing in for the
//! person at the wheel, and the results on screen as the C# checks put them (`Checks/UI*Check.cs`).
//!
//! The scene's own state `S` holds the compositor and the widget ids, the script's steps read it and change it, and
//! the real engine updates the real UI every frame with the input the script made: the same `UiCompositor::update`
//! a window's input goes through, nothing is called on a widget behind the UI's back.

use horizon::prelude::*;
use horizon_graphics::Font;
use horizon_ui::compositor::UiCompositor;

use crate::harness::Script;
use crate::report::CheckTally;
use crate::{Control, GalleryScene};

/// The screen a check lays its UI out in, the size the C# checks' window is. A check measures against it and the
/// window of the gallery does not change what it measures.
pub const SCREEN: Rect = Rect::new(0.0, 0.0, 1600.0, 900.0);

/// What a check's state gives the scene to drive.
pub trait CheckState {
    /// The UI under test.
    fn compositor(&mut self) -> &mut UiCompositor;

    /// Runs once after the UI has been updated with the script's input, which is where the handlers the C# check
    /// gives its components (`OnPressed = () => count++`) are: the actions the UI raised are read here.
    fn after_update(&mut self, _dt: f32) {}

    /// Let a scene finish its initial asynchronous capture before driving input.
    fn ready(&mut self, _ctx: &mut Scene2DContext<'_>, _dt: f32) -> bool {
        true
    }
    /// Inspect the actual submitted UI canvas before the harness draws its counters.
    fn after_draw(&mut self, _canvas: &mut horizon_graphics::Canvas) {}

    /// A line of what the scene is doing, the way the C# checks print their status label.
    fn status(&self) -> String {
        String::new()
    }
}

pub struct UiCheckScene<S: CheckState> {
    pub state: S,
    pub script: Script<S>,
    pub controls: Vec<Control>,
}

impl<S: CheckState> UiCheckScene<S> {
    pub fn new(state: S, script: Script<S>) -> Self {
        Self {
            state,
            script,
            controls: Vec::new(),
        }
    }
}

impl<S: CheckState> GalleryScene for UiCheckScene<S> {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        if self.state.ready(ctx, dt) {
            self.script.update(&mut self.state, dt);
        }
        self.state
            .compositor()
            .update(self.script.input(), SCREEN, dt);
        self.script.end_frame();
        self.state.after_update(dt);
        ctx.request_redraw();
    }

    fn render_ui(&mut self, _ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        self.state.compositor().draw(&mut frame.ui_canvas);
        self.state.after_draw(&mut frame.ui_canvas);

        // The checks as they were made, on screen, and what the scene says about itself
        let font = Font::ui();
        let canvas = &mut frame.ui_canvas;
        let checks = self.script.checks();
        let mut y = 56.0;
        let _ = canvas.text(
            &font,
            &format!(
                "{} of {} checks passed{}",
                checks.passed(),
                checks.count(),
                if self.script.finished() { ", done" } else { "" }
            ),
            Vec2::new(SCREEN.width - 520.0, y),
            15.0,
            Color::WHITE,
        );
        y += 22.0;
        let status = self.state.status();
        if !status.is_empty() {
            let _ = canvas.text(
                &font,
                &status,
                Vec2::new(SCREEN.width - 520.0, y),
                13.0,
                Color::rgba(0.62, 0.68, 0.78, 1.0),
            );
        }
    }

    fn clear_color(&self) -> Color {
        Color::rgba(0.22, 0.27, 0.36, 1.0)
    }

    fn controls(&self) -> Vec<Control> {
        self.controls.clone()
    }

    fn tally(&self) -> Option<CheckTally> {
        Some(self.script.tally())
    }
}

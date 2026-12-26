//! What a game says on the screen when the graphics device refuses its frames. A refused frame leaves the window black or without
//! its 3D scene, and nobody could tell that from a game that shows nothing. The words are 2D, which has a submission of its own, so
//! they are seen when only the 3D scene is refused.
use std::sync::{
    Mutex,
    atomic::{AtomicU32, Ordering},
};

use crate::core::{Color, Rect, Vec2};
use crate::graphics::{Canvas, Font};

/// What a program with a window says about errors of its graphics device. wgpu's own answer is a panic, which takes
/// everything unsaved with it, and a device that goes away causes such errors by itself: what is still made from it is
/// invalid.
#[derive(Default)]
pub(crate) struct ReportedErrors {
    seen: AtomicU32,
    /// The first line of the newest, and what it ends with, which is the reason.
    newest: Mutex<String>,
}

impl ReportedErrors {
    /// An error of one frame mostly comes back in every other.
    const MOST: u32 = 8;

    /// What to log, if anything. `gone` is a device that is known to be lost or replaced.
    pub(crate) fn line(&self, gone: bool, error: &dyn std::fmt::Display) -> Option<String> {
        if gone {
            return None;
        }
        let error = error.to_string();
        if let Ok(mut newest) = self.newest.lock() {
            *newest = reason(&error);
        }
        let before = self.seen.fetch_add(1, Ordering::Relaxed);
        let more = if before + 1 == Self::MOST { " More of them are not logged." } else { "" };
        (before < Self::MOST).then(|| format!("The graphics device refused something: {error}{more}"))
    }

    /// How many there have been.
    pub(crate) fn count(&self) -> u32 {
        self.seen.load(Ordering::Relaxed)
    }

    fn newest(&self) -> String {
        self.newest.lock().map(|newest| newest.clone()).unwrap_or_default()
    }
}

/// wgpu says in some lines what was called, with what, and in the last one why it can't be. The last one is what helps.
fn reason(error: &str) -> String {
    let lines = error.lines().map(str::trim).filter(|line| !line.is_empty() && *line != "Caused by:");
    lines.last().unwrap_or_default().chars().take(400).collect()
}

/// The frames in a row that the graphics device refused, up to the last one.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RefusedFrames {
    pub(crate) in_a_row: u32,
    pub(crate) reason: String,
}

impl RefusedFrames {
    /// One that is refused by itself, such as while the size of the window changes, is over before anybody has read a word.
    const NOTICED: u32 = 10;

    /// Counts a frame that began when there had been `before` errors. Says whether anything has changed.
    pub(crate) fn count(&mut self, errors: &ReportedErrors, before: u32) -> bool {
        if errors.count() == before {
            let was = self.in_a_row;
            *self = Self::default();
            return was != 0;
        }
        self.in_a_row = self.in_a_row.saturating_add(1);
        // The reason of the first stays, as the ones after it mostly come from it.
        if self.reason.is_empty() {
            self.reason = errors.newest();
        }
        true
    }

    pub(crate) fn says(&self, place: Option<&TellsReasons>) -> Option<String> {
        (self.in_a_row >= Self::NOTICED).then(|| match place {
            Some(TellsReasons::OnTheScreen) => format!("The GPU refused this frame.\n{}", self.reason),
            Some(TellsReasons::InTheLog(path)) => format!("The GPU could not draw this frame. The log says why.\n{}", path.display()),
            None => "The GPU could not draw this frame. The log says why.".into(),
        })
    }
}

/// Where a game gives the reason when something can't be drawn. A resource, which the host puts in before the first frame. Without
/// it the words on the screen don't give one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TellsReasons {
    /// To somebody who works on the game.
    OnTheScreen,
    /// To somebody who plays it, who can send the file to whoever made it.
    InTheLog(std::path::PathBuf),
}

/// What the words are written with.
#[derive(Default)]
pub(crate) struct WordsFont(pub(crate) Font);

/// Writes `text` into the middle of the window, on a dark plate, since what lies behind can be anything. Gives back the plate.
pub(crate) fn draw(canvas: &mut Canvas, viewport: Rect, font: &Font, text: &str) -> Rect {
    const SIZE: f32 = 15.0;
    const ROW: f32 = 21.0;
    const AROUND: f32 = 16.0;
    let widest = (viewport.size().x - 4.0 * AROUND).clamp(40.0, 720.0);
    let rows: Vec<&str> = text
        .lines()
        .flat_map(|line| font.wrap(line, SIZE, widest).into_iter().map(move |row| line[row].trim_end()))
        .collect();
    let wide = rows.iter().map(|row| font.measure(row, SIZE).x).fold(0.0, f32::max);
    let size = Vec2::new(wide, rows.len() as f32 * ROW) + Vec2::splat(2.0 * AROUND);
    let at = (viewport.center() - size * 0.5).max(Vec2::new(viewport.left(), viewport.top())).round();
    let plate = Rect::new(at.x, at.y, size.x, size.y);
    canvas.rounded_rect(plate, 6.0, Color::rgba(0.05, 0.05, 0.06, 0.92));
    for (row, text) in rows.iter().enumerate() {
        let strength = if row == 0 { 0.95 } else { 0.7 };
        canvas.text(font, text, at + Vec2::new(AROUND, AROUND + row as f32 * ROW), SIZE, Color::rgba(1.0, 1.0, 1.0, strength));
    }
    plate
}

#[cfg(test)]
mod tests {
    use super::*;

    const ERROR: &str = "Validation Error\n\nCaused by:\n  In Queue::submit\n    In a dispatch command\n      The texture has the wrong kind\n";

    #[test]
    fn errors_of_the_device_are_logged_a_few_times() {
        let errors = ReportedErrors::default();
        assert_eq!(errors.line(true, &"invalid texture"), None);
        let lines: Vec<_> = (0..20).filter_map(|_| errors.line(false, &"out of memory")).collect();
        assert_eq!(lines.len(), 8);
        assert!(lines[0].ends_with("out of memory") && lines[7].ends_with("not logged."));
        assert_eq!(errors.count(), 20, "what isn't logged counts too, and a device that is gone doesn't");
    }

    #[test]
    fn frames_that_are_refused_one_after_the_other_are_told() {
        let (errors, mut refused) = (ReportedErrors::default(), RefusedFrames::default());
        assert!(!refused.count(&errors, errors.count()), "nothing was refused");
        for frame in 1..=RefusedFrames::NOTICED {
            assert_eq!(refused.says(None), None, "after {} frames", frame - 1);
            let before = errors.count();
            errors.line(false, &ERROR);
            errors.line(false, &"something that follows from it");
            assert!(refused.count(&errors, before));
        }
        let screen = refused.says(Some(&TellsReasons::OnTheScreen)).unwrap();
        assert!(screen.starts_with("The GPU refused this frame.") && !screen.contains("Caused by"), "{screen}");
        let player = refused.says(Some(&TellsReasons::InTheLog("logs/Dash.log".into()))).unwrap();
        assert!(player.contains("Dash.log") && !player.contains("follows"), "{player}");
        assert!(refused.count(&errors, errors.count()), "a frame that is drawn ends it");
        assert_eq!(refused.says(None), None);
    }

    #[test]
    fn the_reason_is_the_last_line_that_says_something() {
        assert_eq!(reason(ERROR), "The texture has the wrong kind");
        assert_eq!(reason(""), "");
        assert_eq!(reason(&"ä".repeat(1000)).chars().count(), 400);
    }

    #[test]
    fn a_long_reason_stays_in_a_small_window() {
        let (font, mut canvas) = (Font::default(), Canvas::default());
        let viewport = Rect::new(0.0, 0.0, 320.0, 200.0);
        let text = format!("The GPU refused this frame.\n{}", "the texture has the wrong kind ".repeat(4));
        let plate = draw(&mut canvas, viewport, &font, &text);
        assert!(plate.left() >= 0.0 && plate.right() <= 320.0 && plate.size().y > 80.0, "{plate:?}");
    }
}

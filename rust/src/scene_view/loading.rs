//! What a viewport in 3D says while its scene is still on its way: the step it is at, how much of it is left and about how long
//! that takes. A scene whose files are all prepared is there before anybody could read it, so then it says nothing.

use horizon_core::Rect;
use horizon_ui::Paint;
use horizon_ui::look::{corner, height, line, parts, space, text};
use web_time::Instant;

/// After so many seconds it begins to speak.
const PATIENCE: f32 = 0.5;
/// The time that is left is a guess from how fast it went so far. Before so many seconds, and before that share of the work is
/// done, it would be a bad one.
const GUESS_AFTER: f32 = 4.0;
const GUESS_FROM: f32 = 0.1;
/// How wide the bar is at least, so that the plate doesn't change its size with every number.
const WIDE: f32 = 300.0;

/// What is left of a scene.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Left {
    pub meshes: usize,
    pub textures: usize,
    /// How much work the meshes are. A large model counts for many small ones.
    pub work: f32,
    /// Whether the renderer has shown a frame of it.
    pub was_drawn: bool,
}

impl Left {
    fn is_nothing(self) -> bool {
        self.meshes == 0 && self.textures == 0 && self.was_drawn
    }
}

#[derive(Debug)]
pub(super) struct Loading {
    since: Instant,
    left: Left,
    /// The most there was to do since it began. A scene names some of its files only while others are read.
    most: Left,
    seconds: f32,
}

impl Loading {
    /// Goes on with what there was before. `None` once everything is there.
    pub fn next(before: Option<Self>, left: Left, now: Instant) -> Option<Self> {
        if left.is_nothing() {
            return None;
        }
        let since = before.as_ref().map_or(now, |loading| loading.since);
        let most = before.map_or(left, |loading| loading.most);
        let most = Left {
            meshes: most.meshes.max(left.meshes),
            textures: most.textures.max(left.textures),
            work: most.work.max(left.work),
            was_drawn: left.was_drawn,
        };
        Some(Self { since, left, most, seconds: now.duration_since(since).as_secs_f32() })
    }

    /// The step it is at, what is left of it, and how much of it is done.
    fn says(&self) -> (&'static str, String, f32) {
        let share = |left: f32, most: f32| if most > 0.0 { 1.0 - left / most } else { 0.0 };
        if self.left.meshes > 0 {
            let done = share(self.left.work, self.most.work);
            let mut says = format!("{} of {} left", self.left.meshes, self.most.meshes);
            if self.seconds >= GUESS_AFTER && done >= GUESS_FROM {
                says.push_str(&about(self.seconds * (1.0 - done) / done));
            }
            return ("Preparing meshes", says, done);
        }
        if self.left.textures > 0 {
            let done = share(self.left.textures as f32, self.most.textures as f32);
            return ("Preparing textures", format!("{} of {} left", self.left.textures, self.most.textures), done);
        }
        ("Preparing shaders", String::new(), 0.0)
    }

    /// The step and what is left of it in one line, for a screen reader.
    pub fn read_out(&self) -> String {
        let (step, says, _) = self.says();
        if says.is_empty() { step.to_owned() } else { format!("{step}, {says}") }
    }

    /// Stands in the middle while there is nothing else to see, and below the scene from then on.
    pub fn paint(&self, ctx: &mut Paint<'_>, view: Rect) {
        if self.seconds < PATIENCE {
            return;
        }
        let (step, says, done) = self.says();
        let (font, t) = (ctx.font, ctx.theme);
        let step_wide = font.measure(step, text::SIDE).x;
        let says_wide = font.measure(&says, text::SIDE).x;
        let wide = (step_wide + space::APART + says_wide + space::EDGE * 2.0).max(WIDE).min(view.width - space::EDGE * 2.0);
        if wide < step_wide {
            return;
        }
        let y = if self.left.was_drawn { view.bottom() - space::EDGE - height::BUTTON } else { view.center().y - height::BUTTON * 0.5 };
        let area = Rect::new((view.center().x - wide * 0.5).round(), y.round(), wide, height::BUTTON);
        parts::plate(ctx.canvas, t, area);
        let room = Rect::new(area.x + space::EDGE, area.y, area.width - space::EDGE * 2.0, area.height - line::MARK);
        parts::word(ctx.canvas, font, room, step, text::SIDE, t.ink());
        parts::word_at_end(ctx.canvas, font, room, &says, text::SIDE, t.quiet());
        let track = Rect::new(room.x, area.bottom() - space::TIGHT, room.width, line::MARK);
        ctx.canvas.rounded_rect(track, corner::FIELD, t.faint_line());
        if done > 0.0 {
            ctx.canvas.rounded_rect(Rect::new(track.x, track.y, track.width * done.min(1.0), track.height), corner::FIELD, t.quiet());
        }
    }
}

/// A guess in steps that don't claim more than it knows.
fn about(seconds: f32) -> String {
    if seconds < 5.0 {
        String::new()
    } else if seconds < 55.0 {
        format!(", about {:.0} s", (seconds / 5.0).ceil() * 5.0)
    } else {
        format!(", about {:.0} min", (seconds / 60.0).ceil())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn left(meshes: usize, textures: usize, work: f32) -> Left {
        Left { meshes, textures, work, was_drawn: false }
    }

    #[test]
    fn it_names_the_step_and_how_much_is_left() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let first = Loading::next(None, left(34, 20, 100.0), start).unwrap();
        assert_eq!(first.says(), ("Preparing meshes", "34 of 34 left".to_owned(), 0.0));
        // More files get known on the way. A quarter took ten seconds, so the rest takes thirty.
        let second = Loading::next(Some(first), left(30, 52, 75.0), at(10)).unwrap();
        assert_eq!(second.says(), ("Preparing meshes", "30 of 34 left, about 30 s".to_owned(), 0.25));
        let third = Loading::next(Some(second), left(0, 13, 0.0), at(40)).unwrap();
        assert_eq!(third.says(), ("Preparing textures", "13 of 52 left".to_owned(), 0.75));
        let fourth = Loading::next(Some(third), left(0, 0, 0.0), at(50)).unwrap();
        assert_eq!(fourth.says().0, "Preparing shaders");
        assert!(Loading::next(Some(fourth), Left { was_drawn: true, ..Left::default() }, at(51)).is_none());
    }

    #[test]
    fn a_guess_of_the_time_has_no_false_digits() {
        assert_eq!(about(3.0), "");
        assert_eq!(about(31.0), ", about 35 s");
        assert_eq!(about(61.0), ", about 2 min");
    }
}

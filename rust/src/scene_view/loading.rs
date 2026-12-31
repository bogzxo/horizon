//! What a viewport in 3D shows while its scene is still on its way. Before the renderer has drawn the scene that is the loading screen,
//! as in a game. From then on somebody can work in it, so what is left is said on a small plate below it. A scene whose files are all
//! prepared is there before anybody could read it, and then neither is shown.

use std::cell::RefCell;

use horizon_core::Rect;
use horizon_ui::Paint;
use horizon_ui::look::{corner, height, line, parts, space, text};
use web_time::Instant;

use crate::loading::progress::{Progress, Seen};
use crate::loading::sunrise::{Showing, Sunrise};

/// After so many seconds the loading screen comes. Until then the layer shows its last scene.
const NOTICED: f32 = 0.3;
/// And after so many the plate.
const PATIENCE: f32 = 0.5;
/// Seconds in which the loading screen fades out over the first frame of the scene.
const ENDS: f32 = 0.15;
/// The time that is left is a guess. Before so many seconds, and before that share of the work is done, it would be a bad one.
const GUESS_AFTER: f32 = 4.0;
const GUESS_FROM: f32 = 0.1;
/// How wide the progress on the plate is at least, so that it doesn't change its size with every number.
const WIDE: f32 = 300.0;

#[derive(Debug)]
struct Going {
    since: Instant,
    last: Instant,
    progress: Progress,
}

impl Going {
    fn seconds(&self) -> f32 {
        self.last.duration_since(self.since).as_secs_f32()
    }
}

#[derive(Debug, Default)]
pub(super) struct Loading {
    going: Option<Going>,
    /// The loading screen as it was last, and since when it fades out.
    ends: Option<(Progress, Instant)>,
    screen: RefCell<Sunrise>,
    /// The name of the scene, over the progress.
    pub title: String,
}

impl Loading {
    /// Goes on with what there was before.
    pub fn next(&mut self, seen: Seen, now: Instant) {
        if self.ends.as_ref().is_some_and(|(_, since)| now.duration_since(*since).as_secs_f32() >= ENDS) {
            self.ends = None;
        }
        let covered = self.covers();
        if seen.models == 0 && seen.textures == 0 && !seen.landscape && seen.drawn && !seen.makes {
            if let Some(mut going) = self.going.take() {
                going.progress.next(seen, 0.0);
                going.progress.ends();
                if covered {
                    self.ends = Some((going.progress, now));
                }
            }
            return;
        }
        let new = || Going { since: now, last: now, progress: Progress::for_view(seen.compiled) };
        let going = self.going.get_or_insert_with(new);
        let elapsed = now.duration_since(going.last).as_secs_f32();
        going.last = now;
        going.progress.next(seen, elapsed);
        if covered && seen.drawn {
            self.ends = Some((going.progress.clone(), now));
        }
    }

    /// Whether something of the scene is still on its way.
    pub fn is_going(&self) -> bool {
        self.going.is_some()
    }

    /// Whether the loading screen is there in place of the scene.
    pub fn covers(&self) -> bool {
        self.going.as_ref().is_some_and(|going| !going.progress.is_drawn() && going.seconds() >= NOTICED)
    }

    /// Whether it fades out, for which every frame of the display counts.
    pub fn is_ending(&self) -> bool {
        self.ends.is_some()
    }

    /// The step and how much of it is done in one line, for a screen reader.
    pub fn read_out(&self) -> String {
        self.going.as_ref().map(|going| going.progress.says().whole()).unwrap_or_default()
    }

    pub fn paint(&self, ctx: &mut Paint<'_>, view: Rect, scale: f32) {
        if let Some(going) = &self.going {
            if self.covers() {
                self.paint_screen(ctx, view, scale, &going.progress, 1.0);
            } else if going.progress.is_drawn() && going.seconds() >= PATIENCE {
                paint_plate(ctx, view, going);
            }
        }
        if let Some((progress, since)) = &self.ends {
            let left = 1.0 - since.elapsed().as_secs_f32() / ENDS;
            if left > 0.0 {
                self.paint_screen(ctx, view, scale, progress, left);
            }
        }
    }

    fn paint_screen(&self, ctx: &mut Paint<'_>, view: Rect, scale: f32, progress: &Progress, opacity: f32) {
        let says = progress.says();
        let showing = Showing { name: &self.title, says: &says, share: progress.share(), is_up: true, opacity };
        self.screen.borrow_mut().paint(ctx.canvas, view, scale, None, &showing);
    }
}

/// Stands below the scene.
fn paint_plate(ctx: &mut Paint<'_>, view: Rect, going: &Going) {
    let (says, done) = (going.progress.says(), going.progress.share());
    let mut numbers = says.numbers;
    if going.seconds() >= GUESS_AFTER && done >= GUESS_FROM {
        numbers.push_str(&about(going.progress.seconds_left()));
    }
    let (font, t) = (ctx.font, ctx.theme);
    let step_wide = font.measure(says.step, text::SIDE).x;
    let numbers_wide = font.measure(&numbers, text::SIDE).x;
    let wide = (step_wide + space::APART + numbers_wide + space::EDGE * 2.0).max(WIDE).min(view.width - space::EDGE * 2.0);
    if wide < step_wide {
        return;
    }
    let y = view.bottom() - space::EDGE - height::BUTTON;
    let area = Rect::new((view.center().x - wide * 0.5).round(), y.round(), wide, height::BUTTON);
    parts::plate(ctx.canvas, t, area);
    let room = Rect::new(area.x + space::EDGE, area.y, area.width - space::EDGE * 2.0, area.height - line::MARK);
    parts::word(ctx.canvas, font, room, says.step, text::SIDE, t.ink());
    parts::word_at_end(ctx.canvas, font, room, &numbers, text::SIDE, t.quiet());
    let track = Rect::new(room.x, area.bottom() - space::TIGHT, room.width, line::MARK);
    ctx.canvas.rounded_rect(track, corner::FIELD, t.faint_line());
    if done > 0.0 {
        ctx.canvas.rounded_rect(Rect::new(track.x, track.y, track.width * done.min(1.0), track.height), corner::FIELD, t.quiet());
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

    #[test]
    fn the_loading_screen_comes_after_a_moment_and_goes_with_the_first_frame() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let reads = Seen { models: 34, work: [100.0; 2], textures: 20, ..Seen::default() };
        let mut loading = Loading::default();
        loading.next(reads, at(0));
        loading.next(reads, at(200));
        assert!(loading.is_going() && !loading.covers(), "a scene that is there at once shows no loading screen");
        loading.next(Seen { models: 12, work: [40.0, 100.0], ..reads }, at(400));
        assert!(loading.covers() && !loading.is_ending());
        assert_eq!(loading.read_out(), "Loading models, 22 of 34");
        // The renderer has drawn it, and some models are still coarse.
        loading.next(Seen { models: 3, work: [10.0, 100.0], drawn: true, ..reads }, at(900));
        assert!(loading.is_going() && !loading.covers() && loading.is_ending());
        assert_eq!(loading.read_out(), "Loading models, 31 of 34");
        loading.next(Seen { models: 3, work: [10.0, 100.0], drawn: true, ..reads }, at(1100));
        assert!(loading.is_going() && !loading.is_ending());
        loading.next(Seen { drawn: true, ..Seen::default() }, at(1200));
        assert!(!loading.is_going() && !loading.is_ending() && loading.read_out().is_empty());

        // One that is seen before the pipelines of its fog and glass are there.
        loading.next(Seen { drawn: true, makes: true, ..Seen::default() }, at(1300));
        assert!(loading.is_going() && !loading.covers());
        assert!(loading.read_out().starts_with("Compiling shaders"), "{}", loading.read_out());
        loading.next(Seen { drawn: true, ..Seen::default() }, at(1400));
        assert!(!loading.is_going());

        // One that is whole with its first frame.
        loading.next(reads, at(2000));
        loading.next(reads, at(2500));
        loading.next(Seen { drawn: true, ..Seen::default() }, at(2600));
        assert!(!loading.is_going() && loading.is_ending());
        loading.next(Seen { drawn: true, ..Seen::default() }, at(2800));
        assert!(!loading.is_ending());
    }

    #[test]
    fn a_guess_of_the_time_has_no_false_digits() {
        assert_eq!(about(3.0), "");
        assert_eq!(about(31.0), ", about 35 s");
        assert_eq!(about(61.0), ", about 2 min");
    }
}

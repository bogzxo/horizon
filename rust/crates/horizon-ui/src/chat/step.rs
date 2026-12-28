//! The rows of what was done in a chat: an icon, words with code in them, what came of it and how long it took. A row opens to
//! more, and one with an image is open from the start.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Filter, Font, Image};

use super::behind;
use crate::look::{State, control, corner, height, icon, parts, space, text};
use crate::theme::{Elevation, Tone};
use crate::Theme;

/// How high a closed row is.
pub(super) const ROW: f32 = height::BUTTON;
const LINE: f32 = height::BADGE;
/// How wide the arrow is, and the icon behind it. What a row opens to begins below the icon.
pub(super) const SIGN: f32 = height::CHIP;
/// How many lines of its answer an open row shows.
const MOST_LINES: usize = 24;
/// How high an image is at most.
const MOST_SHOT: f32 = 420.0;
/// How many images stay loaded.
const MOST_SHOTS: usize = 12;

/// An image that belongs to a row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatShot {
    pub file: PathBuf,
    /// In pixels, so that its room is known before it is loaded.
    pub size: [u32; 2],
}

/// Something that was done in a chat, or is being done.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatStep {
    /// The name of an icon.
    pub icon: &'static str,
    /// What it is, with code between two `.
    pub says: String,
    /// What came of it, in a color. With [`Tone::Danger`] it stands apart, as a sentence of its own.
    pub result: Option<(Tone, String)>,
    /// At the right end, such as how long it took.
    pub took: String,
    /// It goes on, so a point beats in place of the icon.
    pub runs: bool,
    /// What the row opens to.
    pub answer: String,
    /// The lines of the answer that begin with - and + were taken out and put in.
    pub has_change: bool,
    pub shots: Vec<ChatShot>,
    /// What stands on the first image, in its corner.
    pub about: Vec<String>,
    /// A button on the first image. Without words there is none.
    pub button: String,
    /// The row leads to this chat in place of opening.
    pub leads_to: Option<u64>,
}

impl ChatStep {
    fn can_open(&self) -> bool {
        let is_empty = self.answer.trim().is_empty() && self.shots.is_empty();
        !self.runs && !is_empty && self.leads_to.is_none()
    }

    /// The words without the marks around code.
    pub(super) fn plain(&self) -> String {
        let result = self.result.iter().map(|(_, said)| said.as_str());
        let said: Vec<_> = std::iter::once(self.says.as_str()).chain(result).collect();
        said.join(", ").replace('`', "")
    }
}

/// The parts of some words, each with whether it is code.
fn pieces(says: &str) -> impl Iterator<Item = (bool, &str)> {
    let parts = says.split('`').enumerate();
    parts.map(|(at, part)| (at % 2 == 1, part)).filter(|(_, part)| !part.is_empty())
}

/// A row as it was laid out for a width.
pub(super) struct StepRow {
    /// The first lines of the answer.
    lines: Vec<String>,
    /// How many there are after them.
    more: usize,
    shots: Vec<Vec2>,
    pub(super) is_open: bool,
    pub(super) high: f32,
}

impl StepRow {
    /// `is_turned` when the person has pressed it.
    pub(super) fn new(step: &ChatStep, is_turned: bool, width: f32) -> Self {
        let is_open = step.can_open() && is_turned == step.shots.is_empty();
        let (mut lines, mut more, mut shots, mut high) = (Vec::new(), 0, Vec::new(), ROW);
        if is_open {
            let all = step.answer.trim_end().lines();
            lines = all.clone().take(MOST_LINES).map(|line| line.replace('\t', "    ")).collect();
            more = all.count().saturating_sub(MOST_LINES);
            // Beside an image its words are said already.
            if !step.shots.is_empty() && step.result.is_none() {
                lines.truncate(1);
                more = 0;
            }
            let inner = (width - SIGN).max(height::FOOT);
            for shot in &step.shots {
                let [wide, tall] = shot.size.map(|side| side.max(1) as f32);
                let scale = (inner / wide).min(MOST_SHOT / tall).min(1.0);
                shots.push(Vec2::new((wide * scale).round(), (tall * scale).round()));
            }
            high += shots.iter().map(|size| size.y + space::NEAR).sum::<f32>();
            let rows = lines.len() + usize::from(more > 0);
            if rows > 0 {
                high += Self::words_high(rows) + space::NEAR;
            }
        }
        Self { lines, more, shots, is_open, high }
    }

    fn words_high(rows: usize) -> f32 {
        rows as f32 * LINE + space::INNER * 2.0
    }

    /// The part that opens and closes it or leads elsewhere, if a press does something.
    pub(super) fn head(step: &ChatStep, area: Rect) -> Option<Rect> {
        (step.can_open() || step.leads_to.is_some()).then_some(Rect { height: ROW, ..area })
    }

    /// The button on the first image of an open row.
    pub(super) fn button(&self, step: &ChatStep, ui: &Font, at: Vec2) -> Option<Rect> {
        let size = *self.shots.first().filter(|_| !step.button.is_empty())?;
        let wide = parts::button_width(ui, parts::Face::text(&step.button), parts::Variant::Secondary);
        let (x, y) = (at.x + SIGN + size.x - space::GAP - wide, at.y + ROW + size.y - space::GAP - height::BUTTON);
        let has_room = size.x > wide + space::GAP * 2.0 && size.y > height::HEAD;
        has_room.then_some(Rect::new(x, y, wide, height::BUTTON))
    }
}

/// What a row is painted with.
pub(super) struct StepPaint<'a> {
    pub(super) ui: &'a Font,
    pub(super) mono: &'a Font,
    pub(super) theme: &'a Theme,
    pub(super) shots: &'a Shots,
    /// How much the pointer is on it.
    pub(super) glow: f32,
    /// The same for the button on its image.
    pub(super) button: State,
    /// Seconds, for the point of what goes on.
    pub(super) time: f32,
}

impl StepPaint<'_> {
    pub(super) fn paint(&self, c: &mut Canvas, step: &ChatStep, row: &StepRow, area: Rect) {
        let t = self.theme;
        let line = Rect { height: ROW, ..area };
        if self.glow > 0.0 {
            parts::row(c, t, line, false, self.glow);
        }
        let sign = Rect::new(area.x + SIGN, area.y, SIGN, ROW);
        let asks = step.result.as_ref().is_some_and(|(tone, _)| *tone == Tone::Warning);
        let live = if asks { t.warning() } else { t.info() };
        if step.runs {
            let beat = 0.55 + 0.45 * (self.time * 4.0).sin();
            c.circle(sign.center(), control::DOT * 1.75, live.lerp(t.quiet(), 1.0 - beat));
        } else {
            if step.can_open() {
                parts::fold(c, t, Rect { width: SIGN, ..line }, row.is_open);
            }
            parts::codicon(c, sign, step.icon, icon::USUAL, t.quiet());
        }
        let mut room = Rect::new(sign.right() + space::NEAR, area.y, area.width - SIGN * 2.0 - space::NEAR * 2.0, ROW);
        if !step.took.is_empty() {
            let from = parts::word_at_end(c, self.ui, room, &step.took, text::SMALL, t.quiet());
            room.width = (from - space::EDGE - room.x).max(0.0);
        }
        // What went wrong is a sentence of its own.
        let result = step.result.as_ref().map(|(tone, said)| {
            let is_apart = *tone == Tone::Danger;
            (*tone, if is_apart { space::GAP } else { 0.0 }, if is_apart { said.clone() } else { format!(", {said}") })
        });
        // What came of it is worth more than the end of a long name.
        let measured = |(_, gap, said): &(Tone, f32, String)| (gap + self.ui.measure(said, text::SIDE).x).min(room.width * 0.6);
        let kept = result.as_ref().map_or(0.0, measured);
        let words = if step.runs { live } else { t.ink() };
        let mut x = room.x;
        // Code stands on the same line as the words beside it, although its letters are of another size.
        let middle = |font: &Font, px: f32| font.ascent(px) - font.line_height(px) * 0.5;
        let lower = (middle(self.ui, text::SIDE) - middle(self.mono, text::SMALL)).round();
        for (is_code, piece) in pieces(&step.says) {
            let place = Rect::new(x, area.y + if is_code { lower } else { 0.0 }, room.right() - kept - x, ROW);
            if place.width < space::GAP {
                break;
            }
            let (font, px, ink) = if is_code { (self.mono, text::SMALL, t.ink()) } else { (self.ui, text::SIDE, words) };
            x = parts::word(c, font, place, piece, px, ink) + behind(font, piece, px);
        }
        if let Some((tone, gap, said)) = result {
            x += gap;
            let ink = match tone {
                Tone::Neutral | Tone::Warning => words,
                tone => t.ink_of(tone),
            };
            parts::word(c, self.ui, Rect::new(x, area.y, (room.right() - x).max(0.0), ROW), &said, text::SIDE, ink);
        }
        if row.is_open {
            self.body(c, step, row, Rect::new(area.x + SIGN, area.y + ROW, area.width - SIGN, area.height - ROW));
        }
    }

    /// What lies on an image: words about it, and the button.
    fn plates(&self, c: &mut Canvas, step: &ChatStep, row: &StepRow, frame: Rect) {
        let t = self.theme;
        let button = row.button(step, self.ui, Vec2::new(frame.x - SIGN, frame.y - ROW));
        let wide = step.about.iter().map(|word| self.ui.measure(word, text::SIDE).x + space::EDGE).sum::<f32>() + space::INNER;
        let plate = Rect::new(frame.x + space::GAP, frame.bottom() - space::GAP - height::BUTTON, wide, height::BUTTON);
        // A small image is worth more than what stands on it.
        if frame.height < height::HEAD * 2.0 || plate.right() > button.map_or(frame.right(), |button| button.x) - space::GAP {
            return;
        }
        if !step.about.is_empty() {
            parts::plate(c, t, plate);
            let mut x = plate.x + space::GAP;
            for word in &step.about {
                x = parts::word(c, self.ui, Rect::new(x, plate.y, plate.right() - x, plate.height), word, text::SIDE, t.ink()) + space::EDGE;
            }
        }
        if let Some(button) = button {
            parts::plate(c, t, button);
            parts::button(c, self.ui, t, button, parts::Face::text(&step.button), parts::Variant::Secondary, self.button);
        }
    }

    fn body(&self, c: &mut Canvas, step: &ChatStep, row: &StepRow, area: Rect) {
        let t = self.theme;
        let radius = t.radius(corner::BUTTON);
        let mut y = area.y;
        for (index, (shot, size)) in step.shots.iter().zip(&row.shots).enumerate() {
            let frame = Rect::new(area.x, y, size.x, size.y);
            match self.shots.get(&shot.file) {
                Some(image) => c.image(&image, frame, Color::WHITE),
                None => parts::lifted(c, t, frame, radius, t.field(), Elevation::Flat),
            }
            if index == 0 {
                self.plates(c, step, row, frame);
            }
            y += size.y + space::NEAR;
        }
        let rows = row.lines.len() + usize::from(row.more > 0);
        if rows == 0 {
            return;
        }
        parts::lifted(c, t, Rect::new(area.x, y, area.width, StepRow::words_high(rows)), radius, t.field(), Elevation::Flat);
        let line_at = |line: usize| Rect::new(area.x, y + space::INNER + line as f32 * LINE, area.width, LINE);
        let words = |line: Rect| Rect::new(line.x + space::GAP, line.y, line.width - space::GAP * 2.0, line.height);
        for (index, line) in row.lines.iter().enumerate() {
            let place = line_at(index);
            match line.as_bytes() {
                [b'+', b' ', ..] if step.has_change => c.fill_rect(place, t.diff_add()),
                [b'-', b' ', ..] if step.has_change => c.fill_rect(place, t.diff_remove()),
                _ => {}
            }
            parts::word(c, self.mono, words(place), line, text::SMALL, t.ink());
        }
        if row.more > 0 {
            let more = if row.more == 1 { "1 more line".to_owned() } else { format!("{} more lines", row.more) };
            parts::word(c, self.ui, words(line_at(row.lines.len())), &more, text::SMALL, t.quiet());
        }
    }
}

enum Slot {
    Comes(Receiver<Option<Image>>),
    There(Option<Image>),
}

/// The images of a chat, read from the disk beside the window's thread.
#[derive(Default)]
pub(super) struct Shots(RefCell<HashMap<PathBuf, Slot>>);

impl Shots {
    pub(super) fn get(&self, file: &Path) -> Option<Image> {
        let mut slots = self.0.borrow_mut();
        if !slots.contains_key(file) {
            if slots.len() >= MOST_SHOTS {
                slots.clear();
            }
            let (send, comes) = mpsc::channel();
            let from = file.to_path_buf();
            std::thread::spawn(move || send.send(Image::load(&from, Filter::Linear).ok()));
            slots.insert(file.to_path_buf(), Slot::Comes(comes));
        }
        let slot = slots.get_mut(file)?;
        if let Slot::Comes(comes) = slot {
            match comes.try_recv() {
                Ok(image) => *slot = Slot::There(image),
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => *slot = Slot::There(None),
            }
        }
        match slot {
            Slot::There(image) => image.clone(),
            Slot::Comes(_) => None,
        }
    }

    /// Whether one is still being read, so that there has to be another frame.
    pub(super) fn is_loading(&self) -> bool {
        self.0.borrow().values().any(|slot| matches!(slot, Slot::Comes(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(answer: &str, shots: Vec<ChatShot>) -> ChatStep {
        ChatStep { says: "Read `Gate.hor`".to_owned(), answer: answer.to_owned(), shots, ..ChatStep::default() }
    }

    #[test]
    fn a_row_opens_on_a_press_and_one_with_an_image_closes() {
        let log = step(&"line\n".repeat(30), Vec::new());
        assert_eq!(StepRow::new(&log, false, 700.0).high, ROW);
        let open = StepRow::new(&log, true, 700.0);
        assert_eq!((open.lines.len(), open.more), (MOST_LINES, 6));
        assert!(open.high > ROW + MOST_LINES as f32 * LINE);

        let shot = ChatShot { file: "a.png".into(), size: [1920, 1080] };
        let seen = step("The yard, 1920 by 1080 pixels.\nMore.", vec![shot]);
        let open = StepRow::new(&seen, false, 700.0 + SIGN);
        assert_eq!((open.shots[0], open.lines.len()), (Vec2::new(700.0, 394.0), 1));
        assert_eq!(StepRow::new(&seen, true, 700.0 + SIGN).high, ROW);
    }

    #[test]
    fn what_goes_on_or_said_nothing_has_nothing_to_open_and_a_row_can_lead_elsewhere() {
        let area = Rect::new(0.0, 0.0, 700.0, ROW);
        let runs = ChatStep { runs: true, ..step("so far", Vec::new()) };
        for (step, is_pressed) in [(runs, false), (step(" \n", Vec::new()), false), (step("tick 5", Vec::new()), true)] {
            assert_eq!(StepRow::head(&step, area).is_some(), is_pressed, "{step:?}");
        }
        let leads = ChatStep { leads_to: Some(3), runs: true, ..step("so far", Vec::new()) };
        assert!(StepRow::head(&leads, area).is_some() && !StepRow::new(&leads, true, 700.0).is_open);
    }
}

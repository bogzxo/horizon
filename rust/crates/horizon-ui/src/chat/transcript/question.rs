//! The card on which somebody asks the person for something. It stands at the end of the chat, and the work waits for it.
//! No answer on it stands out, and Enter gives the one that allows nothing.

use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};

use super::blocks::Fonts;
use crate::Theme;
use crate::look::{Icon, State, corner, height, icon, line, parts, space, text};

/// The most lines of code that are shown.
const LINES: usize = 6;

/// One question.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatQuestion {
    /// Its own number, which comes back with the answer.
    pub id: u64,
    /// The question itself, such as "May it run this command?".
    pub asks: String,
    /// What it is about, in the font of code.
    pub code: String,
    /// Where that happens, or more about it.
    pub about: String,
    /// The answers with what is said while the pointer rests on them.
    pub answers: Vec<(String, String)>,
    /// The last answer is a no. It stands apart, and Enter gives it.
    pub has_no: bool,
}

/// A question as it was laid out for a width.
pub(super) struct Laid {
    asks: Vec<String>,
    code: Vec<String>,
    about: Vec<String>,
    pub(super) high: f32,
}

impl Laid {
    pub(super) fn new(question: &ChatQuestion, fonts: &Fonts, wide: f32) -> Self {
        let room = (wide - space::EDGE * 2.0 - icon::USUAL - space::GAP).max(height::FOOT);
        let lines = |font: &Font, said: &str, px: f32| match said {
            "" => Vec::new(),
            said => parts::wrap(font, said, px, room),
        };
        let mut code = lines(&fonts.mono, &question.code, text::SIDE);
        if code.len() > LINES {
            code.truncate(LINES);
            code.push("\u{2026}".to_owned());
        }
        let asks = lines(&fonts.bold, &question.asks, text::NAME);
        let about = lines(&fonts.ui, &question.about, text::SIDE);
        let rows = asks.len() + code.len() + about.len();
        let high = space::EDGE + rows as f32 * height::CHIP + space::GAP + height::FOOT;
        Self { asks, code, about, high }
    }

    fn foot(area: Rect) -> Rect {
        Rect::new(area.x, area.bottom() - height::FOOT, area.width, height::FOOT)
    }

    /// What stands on the button of an answer.
    fn face(question: &ChatQuestion, which: usize) -> parts::Face<'_> {
        let is_no = question.has_no && which + 1 == question.answers.len();
        parts::Face { keys: if is_no { "Enter" } else { "" }, ..parts::Face::text(&question.answers[which].0) }
    }

    /// Where the answers are. A no stands apart at the right.
    pub(super) fn answers(question: &ChatQuestion, font: &Font, area: Rect) -> Vec<Rect> {
        let foot = Self::foot(area);
        let mut left = foot.x + space::GAP;
        let top = foot.y + (foot.height - height::BUTTON) * 0.5;
        let place = |which: usize| {
            let wide = parts::button_width(font, Self::face(question, which), parts::Variant::Secondary);
            let is_no = question.has_no && which + 1 == question.answers.len();
            let x = if is_no { (foot.right() - space::GAP - wide).max(left) } else { left };
            left = x + wide + space::INNER;
            Rect::new(x, top, wide, height::BUTTON)
        };
        (0..question.answers.len()).map(place).collect()
    }

    /// `ringed` is the answer that Enter gives, while Enter does that.
    pub(super) fn paint(
        &self,
        c: &mut Canvas,
        fonts: &Fonts,
        t: &Theme,
        area: Rect,
        question: &ChatQuestion,
        state: impl Fn(usize) -> State,
        ringed: Option<usize>,
    ) {
        parts::plate(c, t, area);
        let room = Rect::new(area.x + space::EDGE, area.y + space::EDGE, area.width - space::EDGE * 2.0, height::CHIP);
        parts::sign(c, Rect { width: icon::USUAL, ..room }, Icon::WARNING, icon::USUAL, t.warning());
        let x = room.x + icon::USUAL + space::GAP;
        let mut row = Rect::new(x, room.y, (room.right() - x).max(0.0), room.height);
        for (lines, font, px, ink) in [
            (&self.asks, &fonts.bold, text::NAME, t.ink()),
            (&self.code, &fonts.mono, text::SIDE, t.ink()),
            (&self.about, &fonts.ui, text::SIDE, t.quiet()),
        ] {
            for said in lines {
                parts::word(c, font, row, said, px, ink);
                row.y += row.height;
            }
        }
        let foot = Self::foot(area);
        parts::rule(c, t, foot.x + line::THIN, foot.y, foot.width - line::MARK);
        for (which, place) in Self::answers(question, &fonts.ui, area).into_iter().enumerate() {
            parts::button(c, &fonts.ui, t, place, Self::face(question, which), parts::Variant::Secondary, state(which));
            if ringed == Some(which) {
                parts::ring(c, t, place, t.radius(corner::BUTTON));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_no_stands_apart_and_the_code_is_cut() {
        let answers = ["Yes", "Always", "No"].map(|said| (said.to_owned(), String::new())).to_vec();
        let question = ChatQuestion { asks: "May it?".to_owned(), code: "a\n".repeat(20), answers, has_no: true, ..ChatQuestion::default() };
        let fonts = Fonts::of(&Font::ui());
        let laid = Laid::new(&question, &fonts, 600.0);
        assert_eq!((laid.asks.len(), laid.code.len()), (1, LINES + 1));
        let area = Rect::new(0.0, 0.0, 600.0, laid.high);
        let places = Laid::answers(&question, &fonts.ui, area);
        assert_eq!(places[2].right(), 600.0 - space::GAP);
        assert!(places[1].x - places[0].right() < 10.0 && places[2].x - places[1].right() > 100.0);
        // In a narrow card they stand beside each other and none lies on another.
        let places = Laid::answers(&question, &fonts.ui, Rect::new(0.0, 0.0, 120.0, laid.high));
        assert!(places.windows(2).all(|two| two[1].x >= two[0].right()));
    }
}

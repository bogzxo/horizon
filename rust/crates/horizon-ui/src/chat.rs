//! The parts of a window for chats, between people, with a program or with an agent. They know nothing of who says something
//! there: whoever has them hands over plain rows and words, and they answer with what the person wants.

mod composer;
mod list;
mod past;
mod side;
mod step;
mod title;
mod transcript;
mod view;
mod work;

use horizon_core::Rect;
use horizon_graphics::Font;

use crate::accessibility::AccessNode;
use crate::look::{State, height, parts, space};
use crate::{Action, Appearance, EventCtx, Paint, Widget};

pub use composer::{
    ChatButton, ChatComposer, ChatComposerEvent, ChatComposing, ChatLookUp, ChatName, MOST_NAMES,
};
pub use list::{ChatGroup, ChatList, ChatListEvent, ChatRow, ChatSummary, ChatWords};
pub use past::{ChatPast, ChatPastEvent};
pub use side::{
    ChatFile, ChatFilePart, ChatLine, ChatPiece, ChatPlanned, ChatPreview, ChatSide, ChatSideEvent,
};
pub use step::{ChatShot, ChatStep};
pub use title::{ChatTitle, ChatTitleEvent};
pub use transcript::{
    ChatEntry, ChatNamed, ChatPart, ChatQuestion, ChatSign, ChatTranscript, ChatTranscriptEvent,
};
pub use view::{ChatPane, ChatStart, ChatView, ChatViewEvent, ChatViewWords};
pub use work::{ChatCard, ChatCards, ChatWork, ChatWorkEvent};

/// How wide what is said in a chat is at most. Longer lines are hard to read.
const COLUMN: f32 = 800.0;
/// How high a line of what is said is.
const LINE: f32 = height::CHIP;
/// How fast a glow follows the pointer.
const GLOW_SPEED: f32 = 32.0;

/// What a part of a larger control says of itself, with a name if it has none of its own.
fn said_by(part: &dyn Widget, area: Rect, name: &str) -> Option<AccessNode> {
    let mut node = part.access_node(area)?;
    if node.name.is_empty() {
        name.clone_into(&mut node.name);
    }
    Some(node)
}

/// Runs a part of a larger control as if it were a widget of its own, and answers with what it says and whether it took the
/// event.
fn host<W: Widget>(
    part: &mut W,
    area: Rect,
    holds: bool,
    ctx: &mut EventCtx,
    run: impl FnOnce(&mut W, &mut EventCtx),
) -> (Vec<Action>, bool) {
    let mut child = ctx.nested(area);
    child.focused = ctx.focused && holds;
    run(part, &mut child);
    let said = child.take_actions();
    (said, ctx.absorb(child))
}

/// How much the pointer is on each of the places that glow, which comes and goes in a moment.
struct Glow<T>(Vec<(T, f32, f32)>);

impl<T> Default for Glow<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T: Copy + PartialEq> Glow<T> {
    fn of(&self, place: T) -> f32 {
        let glows = self.0.iter().find(|(at, ..)| *at == place);
        glows.map_or(0.0, |(_, over, pressed)| 0.6 * over + 0.4 * pressed)
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32, over: Option<T>, pressed: Option<T>) {
        for place in [over, pressed].into_iter().flatten() {
            if !self.0.iter().any(|(at, ..)| *at == place) {
                self.0.push((place, 0.0, 0.0));
            }
        }
        let speed = Appearance::motion_speed();
        let share = if speed > 0.0 { 1.0 - (-GLOW_SPEED * dt.max(0.0) * speed).exp() } else { 1.0 };
        let mut is_moving = false;
        self.0.retain_mut(|(at, glow, press)| {
            let goals = [over, pressed].map(|place| f32::from(place == Some(*at)));
            for (value, goal) in [&mut *glow, &mut *press].into_iter().zip(goals) {
                let next = if (goal - *value).abs() <= 0.012 { goal } else { *value + (goal - *value) * share };
                is_moving |= next != *value;
                *value = next;
            }
            *glow != 0.0 || *press != 0.0 || goals != [0.0; 2]
        });
        if is_moving {
            ctx.redraw();
            ctx.request_smooth();
        }
    }
}

/// How wide the spaces at the end of a text are, which a font doesn't measure.
fn behind(font: &Font, text: &str, px: f32) -> f32 {
    let spaces = text.len() - text.trim_end_matches(' ').len();
    if spaces == 0 {
        return 0.0;
    }
    spaces as f32 * (font.measure("n n", px).x - font.measure("nn", px).x)
}

/// The thumb at the right edge of what scrolls. There is none where everything is in sight.
fn paint_thumb(ctx: &mut Paint<'_>, room: Rect, scroll: f32, most: f32) {
    if most <= 0.0 || room.is_empty() {
        return;
    }
    let high = (room.height * room.height / (room.height + most)).max(height::CHIP);
    let y = room.y + scroll / most * (room.height - high);
    let thumb = Rect::new(room.right() - space::NEAR, y, space::TIGHT, high);
    parts::scroll(ctx.canvas, ctx.theme, thumb, State::Rest);
}

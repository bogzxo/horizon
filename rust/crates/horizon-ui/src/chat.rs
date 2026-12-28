//! The parts of a window for chats, between people, with a program or with an agent. They know nothing of who says something
//! there: whoever has them hands over plain rows and words, and they answer with what the person wants.

mod list;
mod title;
mod work;

use horizon_core::Rect;

use crate::accessibility::AccessNode;
use crate::{Action, EventCtx, Widget};

pub use list::{ChatGroup, ChatList, ChatListEvent, ChatRow, ChatSummary, ChatWords};
pub use title::{ChatTitle, ChatTitleEvent};
pub use work::{ChatCard, ChatCards, ChatWork, ChatWorkEvent};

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

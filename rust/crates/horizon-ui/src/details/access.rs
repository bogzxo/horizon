//! What a page says of itself for somebody who doesn't see it.
use horizon_core::Rect;
use horizon_graphics::Font;

use super::Details;
use super::place::Aloud;
use crate::accessibility::{AccessNode, Role};

impl Details {
    pub(super) fn said_aloud(&self, bounds: Rect) -> AccessNode {
        let laid = self.laid(bounds.width);
        let mut all = AccessNode::new(Role::Group, &*self.page.title, bounds);
        for part in &laid.aloud {
            match part {
                Aloud::Says { role, name, value, more, keys, area } => {
                    let node = AccessNode::new(*role, name, self.on_screen(bounds, *area));
                    all.children.push(node.with_value(value).describing(more).with_keys(keys));
                }
                Aloud::Slot { at, name, help } => all.children.extend(self.slot_aloud(bounds, *at, laid.slots[*at], name, help)),
            }
        }
        all.children.extend(self.picking.as_ref().and_then(|picking| picking.access_node()));
        all
    }

    /// A control as data. The one of a row is called like the row, and several names to choose from stand in a group of that name.
    fn slot_aloud(&self, bounds: Rect, at: usize, area: Rect, name: &str, help: &str) -> Vec<AccessNode> {
        let area = self.on_screen(bounds, area);
        let has_keyboard = self.at == Some(at);
        let slot = &self.slots[at];
        let Some(bar) = slot.bar() else {
            let Some(mut node) = slot.widget().access_node(area) else { return Vec::new() };
            (node.name, node.description, node.is_focused) = (name.to_owned(), help.to_owned(), has_keyboard);
            return vec![node];
        };
        let mut buttons = bar.buttons_aloud(area, &Font::ui(), has_keyboard);
        if name.is_empty() {
            return buttons;
        }
        if let [one] = &mut *buttons {
            let now = std::mem::replace(&mut one.name, name.to_owned());
            if matches!(one.role, Role::ComboBox | Role::Button) {
                one.value = now;
            }
            help.clone_into(&mut one.description);
            return buttons;
        }
        vec![AccessNode::new(Role::Group, name, area).describing(help).with_children(buttons)]
    }
}

//! What a view says of itself for somebody who doesn't see it.

use horizon_core::Rect;
use horizon_graphics::Font;

use super::parts::{Hosted, Kind, Part};
use super::{View, ViewModel};
use crate::accessibility::{AccessNode, Role};

impl<M: ViewModel> View<M> {
    /// The view with its parts from top to bottom. It is called like its head.
    pub(super) fn said_aloud(&self, bounds: Rect) -> AccessNode {
        let title = self.parts.iter().find_map(|part| match &part.kind {
            Kind::Head(title, _) => Some(title.as_str()),
            _ => None,
        });
        let title = title.unwrap_or_default();
        let places = self.places(bounds);
        let keyboard = self.spot().filter(|_| self.is_active);
        let mut all = AccessNode::new(Role::Group, title, bounds);
        for (part, place) in self.parts.iter().zip(places.iter()) {
            match &part.kind {
                Kind::Head(says, _) => {
                    let head = AccessNode::new(Role::Heading, says, place.whole);
                    all.children.push(head);
                }
                Kind::Words(says, _) | Kind::Message(says, _) | Kind::Card(says) | Kind::Foot { says, .. }
                    if !says.is_empty() =>
                {
                    let words = AccessNode::new(Role::Label, says, place.whole);
                    all.children.push(words);
                }
                _ => {}
            }
            for (hosted, &area) in part.hosted.iter().zip(&place.hosted) {
                let has_keyboard = keyboard == Some(hosted.spot(part.name));
                all.children
                    .extend(hosted.said_aloud(part, title, area, has_keyboard));
            }
        }
        all.with_children(self.menu.as_ref().and_then(|menu| menu.access_node(bounds)))
    }
}

impl Hosted {
    /// The widget as data, in a view with this title.
    fn said_aloud(
        &self,
        part: &Part,
        title: &str,
        area: Rect,
        has_keyboard: bool,
    ) -> Vec<AccessNode> {
        if let Self::Bar(bar) = self {
            // A part of its own for a bar would only be in the way.
            return bar.buttons_aloud(area, &Font::ui(), has_keyboard);
        }
        let Some(mut said) = self.widget().access_node(area) else {
            return Vec::new();
        };
        if has_keyboard {
            said.is_focused = true;
        } else {
            said.lose_focus();
        }
        match &part.kind {
            Kind::Field { label, .. } if !label.is_empty() => {
                let hint = std::mem::replace(&mut said.name, label.clone());
                said.description = hint;
            }
            Kind::Slider(tip) => {
                let tip = crate::tip::Said::of(tip);
                tip.name.clone_into(&mut said.name);
                said.description = tip.rest();
            }
            Kind::List { .. } | Kind::ShortList(_) | Kind::Cards if said.name.is_empty() => {
                let name = if title.is_empty() { part.name } else { title };
                name.clone_into(&mut said.name);
            }
            _ => {}
        }
        vec![said]
    }
}

//! What menus say of themselves for somebody who doesn't see them.
use horizon_core::Rect;

use super::{MenuBar, Popup};
use crate::accessibility::{AccessNode, Role};
use crate::commands::{MenuItemModel, shown_label};

/// Without a window to stay inside of. What a row says doesn't hang on where it is.
const ANYWHERE: Rect = Rect::new(-1.0e5, -1.0e5, 2.0e5, 2.0e5);

fn row(item: &MenuItemModel, place: Rect, is_open: bool) -> AccessNode {
    let role = if item.checked { Role::MenuItemCheckBox } else { Role::MenuItem };
    let why = if item.enabled { "" } else { &*item.why };
    let node = AccessNode::new(role, shown_label(&item.label).0, place)
        .with_value(&*item.end)
        .describing(why)
        .with_keys(&*item.shortcut)
        .disabled(!item.enabled)
        .expanded(item.submenu.is_some().then_some(is_open));
    if item.checked { node.checked(true) } else { node }
}

/// The open menu at the front of `popups`, with the one inside of it below the row that opened it.
fn open_menu(popups: &[Popup], path: &[usize]) -> Option<AccessNode> {
    let (popup, inner) = popups.split_first()?;
    let rows = popup.menu.items.iter().zip(&popup.rows).enumerate().filter(|(_, (item, _))| item.is_row());
    let opened = path.first().copied().filter(|_| !inner.is_empty());
    let all = popup.menu.items.iter().filter(|item| item.is_row()).count();
    let rows = rows.enumerate().map(|(nth, (at, (item, place)))| {
        let is_open = opened == Some(at);
        let inside = is_open.then(|| open_menu(inner, path.get(1..).unwrap_or_default())).flatten();
        row(item, *place, is_open).placed(nth, all).with_children(inside)
    });
    Some(AccessNode::new(Role::Menu, shown_label(&popup.menu.title).0, popup.rect).with_children(rows))
}

impl MenuBar {
    fn open_node(&self, bounds: Rect) -> Option<AccessNode> {
        open_menu(&self.compute_popup_stack(bounds, ANYWHERE, &self.popup_font), &self.controller.panel.active_path)
    }

    pub(super) fn bar_node(&self, bounds: Rect) -> AccessNode {
        let (state, model) = (&self.controller.state, &self.controller.model);
        let more = model.more();
        let titles = self.title_rects(bounds, &self.popup_font).into_iter().map(|(at, place)| {
            let name = if at == more { "More Menus".to_owned() } else { shown_label(&model.menus[at].title).0 };
            let is_open = state.open == Some(at);
            let inside = if is_open { self.open_node(bounds) } else { None };
            AccessNode::new(Role::MenuItem, name, place).expanded(Some(is_open)).with_children(inside)
        });
        AccessNode::new(Role::MenuBar, "Menus", bounds).with_children(titles)
    }

    /// The same for a menu that stands by itself, `None` while it is closed.
    pub(super) fn menu_node(&self, bounds: Rect, name: &str) -> Option<AccessNode> {
        let mut node = self.open_node(bounds)?;
        if node.name.trim().is_empty() {
            node.name = name.to_owned();
        }
        Some(node)
    }
}

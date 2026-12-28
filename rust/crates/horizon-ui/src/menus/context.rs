use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, MouseButton, Phase};

use super::MenuBar;
use crate::accessibility::AccessNode;
use crate::commands::{MenuItemModel, MenuModel};
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// A menu that comes up where it is asked for, with everything a menu of the [`MenuBar`] has: submenus, keys, a wheel for a long
/// one. What is picked is [`Action::Command`](crate::Action::Command).
pub struct ContextMenu {
    /// A bar with this one menu, whose title is nothing but a place.
    bar: MenuBar,
}

impl ContextMenu {
    #[must_use]
    pub fn new(menu: MenuModel) -> Self {
        let mut bar = MenuBar::new();
        bar.add_menu(menu);
        bar.stands_at = Some(Rect::ZERO);
        Self { bar }
    }

    pub fn set_menu(&mut self, menu: MenuModel) {
        self.close();
        self.bar.controller.model.menus = vec![menu];
    }

    /// Opens it with its corner at `point`, for the pointer: no row is lit yet.
    pub fn open_at(&mut self, point: Vec2) {
        self.open_beside(Rect::new(point.x, point.y, 0.0, 0.0));
    }

    /// The same beneath `place`, or above it where there is no room.
    pub fn open_beside(&mut self, place: Rect) {
        self.bar.stands_at = Some(place);
        self.bar.open_menu_pointer(0);
    }

    /// Lights the first row and shows the letters, if it was a key that opened it.
    pub fn light_first(&mut self) {
        if self.is_open() {
            self.bar.open_menu(0);
        }
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.bar.is_open()
    }

    pub fn close(&mut self) {
        self.bar.close();
    }
}

impl Widget for ContextMenu {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        self.bar.menu_node(bounds, "Context menu")
    }

    fn prepare_measure(&mut self, font: &Font) -> bool {
        self.bar.prepare_measure(font)
    }

    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        Vec2::ONE
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        self.is_open().then_some(Cursor::Pointer)
    }

    fn paint(&self, _ctx: &mut Paint<'_>) {}

    fn overlay_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        self.bar.overlay_bounds(bounds, viewport)
    }

    fn overlay_hit_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        self.bar.overlay_hit_bounds(bounds, viewport)
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.bar.tick(ctx, dt);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        // The press that asks for the menu somewhere else is for whoever has the menu.
        if !self.is_open()
            || matches!(&event.event, InputEvent::Pointer(pointer) if pointer.button == MouseButton::Right)
        {
            return;
        }
        if let InputEvent::MouseMotion(point) = &event.event {
            let mut moved = event.clone();
            moved.event = InputEvent::moved(*point);
            self.bar.event(ctx, &moved);
        } else {
            self.bar.event(ctx, event);
        }
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        self.bar.paint_overlay(ctx);
    }
}

/// What a menu offers, each entry with the `T` it stands for.
#[derive(Clone, Debug)]
pub struct MenuEntries<T> {
    model: MenuModel,
    values: Vec<T>,
}

impl<T> Default for MenuEntries<T> {
    fn default() -> Self {
        Self {
            model: MenuModel::new(""),
            values: Vec::new(),
        }
    }
}

impl<T> MenuEntries<T> {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// One more entry. What comes back is there to be given an icon, keys or a tick.
    pub fn add(&mut self, label: impl Into<String>, value: T) -> &mut MenuItemModel {
        self.values.push(value);
        self.push(MenuItemModel::action(self.values.len() as u64, label))
    }

    /// A line between what is above and what comes next. It is only there if there is something on both sides.
    pub fn add_separator(&mut self) {
        self.model.add_separator();
    }

    /// An entry that opens a menu of its own.
    pub fn add_menu(&mut self, label: impl Into<String>, entries: Self) -> &mut MenuItemModel {
        let mut inner = entries.model;
        renumber(&mut inner, self.values.len() as u64);
        self.values.extend(entries.values);
        self.push(MenuItemModel::submenu(label, inner))
    }

    fn push(&mut self, item: MenuItemModel) -> &mut MenuItemModel {
        let at = self.model.items.len();
        self.model.add_item(item);
        &mut self.model.items[at]
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// A quiet line that says what the rows below it are about.
    pub fn add_head(&mut self, label: impl Into<String>) {
        self.model.add_item(MenuItemModel::head(label));
    }

    /// The rows, and what each stands for by its number less one.
    #[must_use]
    pub fn into_parts(self) -> (MenuModel, Vec<T>) {
        (self.model, self.values)
    }

    #[must_use]
    pub const fn model(&self) -> &MenuModel {
        &self.model
    }

    /// The labels from the top down, without the lines between them.
    #[must_use]
    pub fn labels(&self) -> Vec<&str> {
        self.items().map(|item| item.label.as_str()).collect()
    }

    /// The entries without the lines between them, such as for a test of what can be picked.
    pub fn items(&self) -> impl Iterator<Item = &MenuItemModel> {
        self.model.items.iter().filter(|item| !item.is_separator)
    }
}

/// The entries of a menu that comes into another one go on counting where that one has come to.
fn renumber(menu: &mut MenuModel, by: u64) {
    for item in &mut menu.items {
        if let Some(id) = &mut item.id {
            *id += by;
        }
        if let Some(inner) = &mut item.submenu {
            renumber(inner, by);
        }
    }
}

/// What became of a menu with an event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuAnswer<T> {
    /// It is there and waits.
    Open,
    Picked(T),
    /// Put away without an answer, by Escape or a press beside it. The event was the menu's.
    Closed,
    /// Put away by something that is for the widget, which goes on with the event: a right click somewhere else, or the keyboard is
    /// taken from it.
    Passed,
}

/// A [`ContextMenu`] that a widget has inside of it, for one that opens menus from its own rows and buttons. The widget hands on its
/// events while there is one, and paints it over everything in [`Widget::paint_overlay`].
///
/// A menu that comes up on a right click and needs no more than names is simpler as [`Widget::context_menu_at`].
pub struct InnerMenu<T> {
    menu: ContextMenu,
    entries: MenuEntries<T>,
}

impl<T: Clone> InnerMenu<T> {
    /// Opens a menu with its corner at `at`, `None` if there is nothing to offer.
    #[must_use]
    pub fn open_at(entries: MenuEntries<T>, at: Vec2) -> Option<Self> {
        Self::open_beside(entries, Rect::new(at.x, at.y, 0.0, 0.0))
    }

    /// Opens a menu beneath the button at `place`, or above it where there is no room.
    #[must_use]
    pub fn open_beside(entries: MenuEntries<T>, place: Rect) -> Option<Self> {
        if entries.is_empty() {
            return None;
        }
        let mut menu = ContextMenu::new(entries.model.clone());
        menu.open_beside(place);
        Some(Self { menu, entries })
    }

    /// Lights the first row and shows the letters, for one that a key opened.
    #[must_use]
    pub fn with_keys(mut self) -> Self {
        self.menu.light_first();
        self
    }

    #[must_use]
    pub const fn entries(&self) -> &MenuEntries<T> {
        &self.entries
    }

    /// Gives it an event of the widget it is in.
    pub fn event(&mut self, ctx: &mut EventCtx, event: &Event) -> MenuAnswer<T> {
        let is_for_the_widget = match &event.event {
            InputEvent::Focus(has_keyboard) => !has_keyboard,
            InputEvent::Pointer(pointer) => {
                pointer.phase == Phase::Down && pointer.button == MouseButton::Right
            }
            _ => false,
        };
        if is_for_the_widget {
            return MenuAnswer::Passed;
        }
        self.menu.prepare_measure(&ctx.font);
        let (picked, _) = ctx.forward(ctx.bounds, |ctx| {
            self.menu.event(ctx, event);
            ctx.take_actions()
        });
        let id = picked.into_iter().find_map(|action| match action {
            Action::Command(id) => Some(id),
            _ => None,
        });
        match id.and_then(|id| self.entries.values.get(id as usize - 1)) {
            Some(value) => MenuAnswer::Picked(value.clone()),
            None if self.menu.is_open() => MenuAnswer::Open,
            None => MenuAnswer::Closed,
        }
    }

    pub fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.menu.prepare_measure(&ctx.font);
        self.menu.tick(ctx, dt);
    }

    #[must_use]
    pub fn bounds(&self, viewport: Rect) -> Option<Rect> {
        self.menu.overlay_bounds(Rect::ZERO, viewport)
    }

    /// The menu as data, for what the widget says of itself. `bounds` is the widget.
    #[must_use]
    pub fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        self.menu.access_node(bounds)
    }

    pub fn paint(&self, ctx: &mut Paint<'_>) {
        self.menu.paint_overlay(ctx);
    }
}

//! The room a program for documents works in: its panels in a [`DockHost`], and the documents in the middle, below one row of tabs
//! or two.
//!
//! The [`Workbench`] knows nothing of what a panel or a document is. Each panel has a [`Ui`] of its own
//! ([`DockHost::ensure_pane_ui`]), and so has the middle ([`Workbench::ensure_center_ui`]). The program fills both and says which
//! tabs there are. The workbench sees to who has the pointer and who the keyboard, so that a drag goes on over what is beside it
//! and one caret is on show.
//!
//! After each update the program takes what was done:
//!
//! | From | What |
//! |---|---|
//! | [`Workbench::drain_tab_events`] | what somebody did with the tabs |
//! | [`Workbench::drain_routed_actions`] | the actions of the widgets in the panels and in the middle, with where they come from |
//! | the actions of the `Ui` it stands in | those of the [`DockHost`] itself, which begin with `dock.` |

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

use horizon_core::{Origin, Rect, Vec2};
use horizon_graphics::Font;
use horizon_input::{Event, InputState, Key, Modifiers, MouseButton, Phase};
use horizon_layout::{Fill, Style};

use crate::accessibility::{AccessNode, Role};
use crate::choices::{TabItem, TabStrip};
use crate::containers::Splitter;
use crate::dock_widget::DockHost;
use crate::editor::CodeEditor;
use crate::lists::TabStripView;
use crate::look::{height, space, tabs};
use crate::{Action, Cursor, EventCtx, Paint, Theme, Ui, Widget, WidgetId};

mod events;
mod show;
#[cfg(test)]
mod tests;

/// How high a row of tabs is.
pub const TABS: f32 = height::HEAD;

/// How far a tab is pulled out of its row before it leaves it.
const PULL: f32 = 8.0;

/// So much of the documents stays in sight above what is below them.
const LEAST_DOCUMENT: f32 = 160.0;

/// Most actions that are kept between two calls of [`Workbench::drain_routed_actions`]. The oldest go first.
const MOST_ACTIONS: usize = 1024;

/// Seconds between the two clicks that keep a tab.
const TWICE: f64 = 0.45;

/// Where the tabs of the second group are.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SecondRow {
    /// There is one group.
    #[default]
    None,
    /// Beside the first row, this far from the left edge of the middle.
    Beside(f32),
    /// Over the lower document, this far below the first row.
    Below(f32),
}

/// What somebody did with the tabs of a row. The numbers are the places of tabs in the row, counted from 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TabDone {
    /// Went to this one.
    Chosen(usize),
    /// Closed it with its cross, the middle button or a key. The row may show it no longer. A program that doesn't close it
    /// gives the row its tabs again.
    Closed(usize),
    /// Clicked it twice, which keeps one that was only opened to look at.
    Kept(usize),
    /// Moved it along its row.
    Moved { from: usize, to: usize },
    /// Pulled it out of its row. What follows until it is dropped or put back is about this one.
    Pulled(usize),
    /// Is over this point of the window with it.
    PulledTo(Vec2),
    /// Let it go there.
    Dropped(Vec2),
    /// The drag ended without a drop, by Escape or since the window lost the keyboard.
    PutBack,
}

impl TabDone {
    /// What a [`TabStrip`] says, in one word.
    fn of(action: &Action) -> Option<Self> {
        let raw = match action {
            Action::Selected(at) => return Some(Self::Chosen(*at)),
            Action::Custom(raw) => raw,
            _ => return None,
        };
        if let Some(at) = raw.strip_prefix("tab-closed:") {
            return at.parse().ok().map(Self::Closed);
        }
        let (from, to) = raw.strip_prefix("tab-moved:")?.split_once("->")?;
        Some(Self::Moved { from: from.parse().ok()?, to: to.parse().ok()? })
    }
}

/// Which [`Ui`] in the workbench an action comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionOrigin {
    /// That of the panel with this id.
    Pane(String),
    /// That of the middle.
    Center,
}

/// An action of a widget in a panel or in the middle, handed over once and in the order it was raised.
#[derive(Clone, Debug, PartialEq)]
pub struct RoutedAction {
    pub origin: ActionOrigin,
    /// The widget, by its id in the [`Ui`] it comes from.
    pub widget: WidgetId,
    pub action: Action,
}

/// The tabs of one group.
struct TabRow {
    ui: RefCell<Ui>,
    widget: WidgetId,
    input: InputState,
}

impl TabRow {
    fn new(mut strip: TabStripView, theme: Option<Theme>, scales: Option<(f32, f32)>) -> Self {
        strip.strip.set_face(tabs::FILES);
        let mut ui = Ui::new();
        if let Some(theme) = theme {
            ui.set_theme(theme);
        }
        if let Some((ui_scale, display_scale)) = scales {
            ui.set_scales(ui_scale, display_scale);
        }
        let widget = ui.add(strip);
        let whole = Style { anchor: Origin::TopLeft, pivot: Some(Origin::TopLeft), fill: Fill::Both, ..Style::default() };
        ui.set_style(widget, whole);
        Self { ui: RefCell::new(ui), widget, input: InputState::default() }
    }

    fn view(&mut self) -> Option<&mut TabStripView> {
        self.ui.get_mut().get_mut::<TabStripView>(self.widget)
    }
}

/// Who somebody last gave the keyboard to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chosen {
    /// Nobody: a panel in front first, else the middle.
    Nobody,
    Center,
    Pane,
}

/// The [`Ui`] that has the keyboard now.
#[derive(Clone, Debug, PartialEq, Eq)]
enum KeyTarget {
    Pane(String),
    Center,
    None,
}

/// Who has the pointer from the press to the release, whatever it is over meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    Nobody,
    /// The panels and the lines between them.
    Dock,
    Tabs,
    Center,
    /// The one panel that has all the room.
    Whole,
}

/// Who a press of the middle button scrolls, which goes on after the release.
#[derive(Clone, Debug)]
enum Scrolls {
    Center,
    Pane(String),
}

/// The panels, the tabs and the documents of a window.
pub struct Workbench {
    /// The panels, with the lines between them.
    pub dock_host: DockHost,
    /// Whether the tabs are shown.
    pub show_tab_bar: bool,
    /// The panel that has all the room, without the documents and the other panels.
    pub fullscreen_pane: Option<String>,
    whole_input: InputState,
    tab_reserve: f32,
    foot: f32,
    theme: Option<Theme>,
    scales: Option<(f32, f32)>,
    modifiers: Modifiers,
    center: RefCell<Option<Ui>>,
    center_input: InputState,
    /// The one that had the keyboard last in the middle.
    center_focus: Option<WidgetId>,
    editor: Option<WidgetId>,
    has_wrap_hint: Cell<bool>,
    rows: [TabRow; 2],
    second_row: SecondRow,
    /// The row of the group with the keyboard, and the one that has the pointer.
    front_row: usize,
    held_row: usize,
    /// Where a tab that is dragged would go.
    drop_mark: Option<Rect>,
    held: Held,
    center_captured: bool,
    tabs_captured: bool,
    scrolls: Option<Scrolls>,
    /// The tab under the pointer when the button went down, by its id, since the row moves its tabs meanwhile.
    pressed_tab: Option<(String, Vec2)>,
    /// The tab that was clicked last, and when.
    clicked_tab: Option<(String, f64)>,
    /// The tab that the middle button went down on.
    middle_tab: Option<usize>,
    is_tab_out: bool,
    /// Escape was pressed in this frame, so what is canceled in it is taken back and not only ended.
    takes_back: Cell<bool>,
    done: VecDeque<(usize, TabDone)>,
    routed: VecDeque<RoutedAction>,
    chosen: Chosen,
    front_pane: Option<String>,
    pressed_pane: Option<String>,
    took_tab_key: bool,
}

/// The part of a row of tabs that its strip has. The strip leaves room for the buttons at the right by itself
/// ([`TabStripView::set_trailing_inset`]).
fn strip_of(row: Rect) -> Rect {
    Rect::new(row.x + space::TIGHT, row.y, (row.width - space::TIGHT).max(0.0), row.height)
}

fn empty_strip() -> TabStripView {
    TabStripView::new(TabStrip::new(Vec::<TabItem<String>>::new()))
}

impl Workbench {
    #[must_use]
    pub fn new(dock_host: DockHost) -> Self {
        dock_host.set_retain_pane_actions(true);
        Self {
            dock_host,
            show_tab_bar: true,
            fullscreen_pane: None,
            whole_input: InputState::default(),
            tab_reserve: 0.0,
            foot: 0.0,
            theme: None,
            scales: None,
            modifiers: Modifiers::default(),
            center: RefCell::new(None),
            center_input: InputState::default(),
            center_focus: None,
            editor: None,
            has_wrap_hint: Cell::new(false),
            rows: [0, 1].map(|_| TabRow::new(empty_strip(), None, None)),
            second_row: SecondRow::None,
            front_row: 0,
            held_row: 0,
            drop_mark: None,
            held: Held::Nobody,
            center_captured: false,
            tabs_captured: false,
            scrolls: None,
            pressed_tab: None,
            clicked_tab: None,
            middle_tab: None,
            is_tab_out: false,
            takes_back: Cell::new(false),
            done: VecDeque::new(),
            routed: VecDeque::new(),
            chosen: Chosen::Nobody,
            front_pane: None,
            pressed_pane: None,
            took_tab_key: false,
        }
    }

    // ---- the middle ------------------------------------------------------------------------------------------------

    /// The [`Ui`] with the documents. Looking at it like this measures and lays it out again, so
    /// [`read_center_ui`](Self::read_center_ui) is for what is only read.
    pub fn ensure_center_ui(&mut self) -> &mut Ui {
        let (theme, scales) = (self.theme, self.scales);
        self.center.get_mut().get_or_insert_with(|| {
            let mut ui = Ui::new();
            if let Some(theme) = theme {
                ui.set_theme(theme);
            }
            if let Some((ui_scale, display_scale)) = scales {
                ui.set_scales(ui_scale, display_scale);
            }
            ui
        })
    }

    pub fn read_center_ui<R>(&self, look: impl FnOnce(&Ui) -> R) -> Option<R> {
        self.center.borrow().as_ref().map(look)
    }

    /// The [`Ui`] with the documents, if something was put into it already.
    pub fn center_ui_mut(&mut self) -> Option<&mut Ui> {
        self.center.get_mut().as_mut()
    }

    /// The code in the middle whose lines are wrapped at its edge. While a panel opens beside it, they are wrapped once for the
    /// width it will have, and not again in each frame.
    pub fn set_center_editor(&mut self, editor: WidgetId) {
        self.editor = Some(editor);
    }

    /// Where the row of tabs and the documents are.
    #[must_use]
    pub fn center_rects(&self) -> (Rect, Rect) {
        let nothing = (Rect::ZERO, Rect::ZERO);
        if self.fullscreen_pane.is_some() {
            return nothing;
        }
        match self.dock_host.workspace().arranged_center() {
            Some(center) if !center.is_empty() => {
                let bar = if self.show_tab_bar { TABS.min(center.height) } else { 0.0 };
                let room = (center.height - bar).max(0.0);
                let body = Rect::new(center.x, center.y + bar, center.width, room - self.foot_of(room));
                let row = Rect::new(center.x, center.y, center.width, bar);
                (if self.show_tab_bar { row } else { Rect::ZERO }, body)
            }
            _ => nothing,
        }
    }

    /// How much of `room` is for what is below the documents. In a low window the documents need all of it.
    fn foot_of(&self, room: f32) -> f32 {
        if room - self.foot >= LEAST_DOCUMENT { self.foot } else { 0.0 }
    }

    /// Takes `height` below the documents for something of the program. `true` when that is something else than before.
    pub fn set_center_foot(&mut self, height: f32) -> bool {
        std::mem::replace(&mut self.foot, height) != height
    }

    /// Where what is below the documents goes. Empty without it or without room for it.
    #[must_use]
    pub fn center_foot_rect(&self) -> Rect {
        let (_, body) = self.center_rects();
        match self.dock_host.workspace().arranged_center() {
            Some(center) if !body.is_empty() => {
                Rect::new(body.x, body.bottom(), body.width, (center.bottom() - body.bottom()).max(0.0))
            }
            _ => Rect::ZERO,
        }
    }

    // ---- the tabs --------------------------------------------------------------------------------------------------

    /// Gives one of the two rows other tabs. The keyboard stays where it is.
    pub fn set_tabs_of(&mut self, row: usize, strip: TabStripView) {
        self.rows[row] = TabRow::new(strip, self.theme, self.scales);
        self.tabs_captured = false;
        self.pressed_tab = None;
        self.is_tab_out = false;
        self.give_back_the_keyboard();
    }

    /// The tabs of one of the two rows.
    pub fn tabs_of_mut(&mut self, row: usize) -> Option<&mut TabStripView> {
        self.rows[row].view()
    }

    /// Whether the pointer holds a tab, which must stay the one it is until the button is up.
    #[must_use]
    pub fn holds_a_tab(&self) -> bool {
        self.is_tab_out || self.pressed_tab.is_some()
    }

    /// Says where the second row of tabs is, and which of the rows belongs to the group with the keyboard.
    pub fn place_tab_rows(&mut self, second: SecondRow, front: usize) {
        (self.second_row, self.front_row) = (second, front);
    }

    /// Marks where a dragged tab would go, `None` for nowhere.
    pub fn mark_drop(&mut self, place: Option<Rect>) {
        self.drop_mark = place;
    }

    /// Where the two rows of tabs are. The second is empty without a second group.
    #[must_use]
    pub fn tab_rows(&self) -> [Rect; 2] {
        let (row, body) = self.center_rects();
        if row.is_empty() {
            return [Rect::ZERO; 2];
        }
        match self.second_row {
            SecondRow::None => [row, Rect::ZERO],
            SecondRow::Beside(at) => {
                let at = at.clamp(0.0, row.width);
                let first = Rect::new(row.x, row.y, (at - Splitter::GAP).max(0.0), row.height);
                [first, Rect::new(row.x + at, row.y, row.width - at, row.height)]
            }
            SecondRow::Below(at) => {
                let at = at.clamp(0.0, body.height);
                [row, Rect::new(body.x, body.y + at, body.width, row.height.min(body.height - at))]
            }
        }
    }

    /// The row of tabs that `point` is on.
    #[must_use]
    pub fn tab_row_at(&self, point: Vec2) -> Option<usize> {
        self.tab_rows().iter().position(|row| !row.is_empty() && row.contains(point))
    }

    /// The tab at `point`, as its row and its place in it.
    pub fn tab_at(&mut self, font: &Font, point: Vec2) -> Option<(usize, usize)> {
        let row = self.tab_row_at(point)?;
        let strip = strip_of(self.tab_rows()[row]);
        Some((row, self.rows[row].view()?.strip.tab_at(font, strip, point)?))
    }

    /// Where a tab of a row is.
    pub fn place_of_tab(&mut self, font: &Font, row: usize, tab: usize) -> Rect {
        let strip = strip_of(self.tab_rows()[row]);
        self.rows[row].view().map_or(Rect::ZERO, |view| view.strip.tab_bounds(font, strip, tab))
    }

    /// Where the tab in front of the group with the keyboard is, while the tabs are shown.
    pub fn active_tab_rect(&mut self, font: &Font) -> Option<Rect> {
        let row = self.front_row;
        if self.tab_rows()[row].is_empty() {
            return None;
        }
        let active = self.rows[row].view()?.strip.active()?;
        Some(self.place_of_tab(font, row, active)).filter(|tab| !tab.is_empty())
    }

    /// Keeps `room` free at the upper right for the buttons of the program, which stand over the row of tabs that ends there.
    pub fn set_tab_trailing_reserve(&mut self, room: f32) {
        let room = room.max(0.0);
        if (self.tab_reserve - room).abs() <= 0.01 {
            return;
        }
        self.tab_reserve = room;
        for row in 0..self.rows.len() {
            let room = self.reserve_of(row);
            if let Some(view) = self.rows[row].view() {
                view.set_trailing_inset(room);
            }
        }
    }

    #[must_use]
    pub fn tab_trailing_reserve(&self) -> f32 {
        self.tab_reserve
    }

    fn reserve_of(&self, row: usize) -> f32 {
        let last = usize::from(matches!(self.second_row, SecondRow::Beside(_)));
        if row == last { self.tab_reserve } else { 0.0 }
    }

    /// Takes what somebody did with the tabs since the last call, each with its row.
    pub fn drain_tab_events(&mut self) -> Vec<(usize, TabDone)> {
        self.done.drain(..).collect()
    }

    /// Takes what the widgets in the panels and in the middle raised since the last call, the oldest first. For after the update
    /// of a frame.
    pub fn drain_routed_actions(&mut self) -> Vec<RoutedAction> {
        self.collect_pane_actions();
        self.routed.drain(..).collect()
    }

    // ---- the keyboard ----------------------------------------------------------------------------------------------

    /// Gives the keyboard to the documents, as a press on them does.
    pub fn focus_center(&mut self) {
        self.chosen = Chosen::Center;
    }

    /// Gives the keyboard to a panel ([`DockHost::focus_pane`]). `false` when there is none with this id.
    pub fn focus_pane(&mut self, pane: &str) -> bool {
        if !self.dock_host.focus_pane(pane) {
            return false;
        }
        self.front_pane = self.dock_host.focused_pane_id();
        self.chosen = Chosen::Pane;
        true
    }

    /// The panel that has the keyboard, `None` when it is the documents or nobody.
    #[must_use]
    pub fn keyboard_pane(&self) -> Option<String> {
        match self.key_target() {
            KeyTarget::Pane(id) => Some(id),
            KeyTarget::Center | KeyTarget::None => None,
        }
    }

    /// The panel that was pressed with the pointer, when that is the last thing somebody did.
    #[must_use]
    pub fn pressed_in(&self) -> Option<&str> {
        self.pressed_pane.as_deref()
    }

    /// Something else was pressed or typed since.
    pub fn forget_press(&mut self) {
        self.pressed_pane = None;
    }

    /// Says before the events of a frame whether Escape is among them. What is dragged goes back then, and only ends otherwise.
    pub fn note_escape(&self, is_pressed: bool) {
        self.takes_back.set(is_pressed);
    }

    /// A panel with a [`Ui`] has the keyboard, unless somebody last pressed into the documents.
    fn key_target(&self) -> KeyTarget {
        let pane = self.dock_host.focused_pane_id().filter(|id| self.dock_host.has_pane_ui(id));
        let has_center = self.center.borrow().is_some();
        match (self.chosen, pane) {
            (Chosen::Center, _) if has_center => KeyTarget::Center,
            (_, Some(id)) => KeyTarget::Pane(id),
            _ if has_center => KeyTarget::Center,
            _ => KeyTarget::None,
        }
    }

    fn center_has_keyboard(&self) -> bool {
        self.key_target() == KeyTarget::Center
    }

    /// Looks at the [`Ui`] that has the keyboard.
    fn with_key_target<R>(&self, look: impl FnOnce(&Ui) -> R) -> Option<R> {
        match self.key_target() {
            KeyTarget::Pane(id) if self.dock_host.has_pane_ui(&id) => Some(look(&self.dock_host.ensure_pane_ui(&id))),
            KeyTarget::Center => self.center.borrow().as_ref().map(look),
            _ => None,
        }
    }

    /// Whether what has the keyboard would take Tab. At the end of what it can go to it doesn't, and the [`Ui`] around the
    /// workbench goes on.
    fn takes_tab(&self, shift: bool) -> bool {
        self.with_key_target(|ui| ui.takes_tab(shift)).unwrap_or(false)
    }

    fn takes_key(&self, key: Key, modifiers: Modifiers) -> bool {
        self.with_key_target(|ui| ui.takes_key(key, modifiers)).unwrap_or(false)
    }

    /// Tells the documents and the panels which of them has the keyboard, so one caret is on show. The workbench is without it
    /// while something over the window has it, such as a list or a question.
    fn tell_who_has_the_keyboard(&self, is_focused: bool) {
        if let Some(pane) = &self.fullscreen_pane {
            self.dock_host.ensure_pane_ui(pane).set_keyboard_elsewhere(!is_focused);
            return;
        }
        let in_center = self.center_has_keyboard();
        self.dock_host.set_center_working(in_center);
        self.dock_host.set_keyboard_elsewhere(!is_focused);
        if let Some(center) = self.center.borrow_mut().as_mut() {
            center.set_keyboard_elsewhere(!(is_focused && in_center));
        }
    }

    /// The dock has a panel in front whenever one is shown, also one nobody went to. That takes the keyboard only out of a panel
    /// that is gone.
    fn note_pane_focus(&mut self) {
        let now = self.dock_host.focused_pane_id();
        if now != self.front_pane {
            if self.chosen == Chosen::Pane {
                self.chosen = Chosen::Center;
            }
            self.front_pane = now;
        }
    }

    /// Gives the keyboard to the one in the middle that had it last, when none there has it.
    fn give_back_the_keyboard(&mut self) {
        let Some(last) = self.center_focus else {
            return;
        };
        if let Some(ui) = self.center.get_mut().as_mut()
            && ui.focused().is_none()
            && ui.is_focusable(last)
        {
            ui.set_keyboard_focus(Some(last));
        }
    }

    // ---- what is heard ---------------------------------------------------------------------------------------------

    fn route(&mut self, origin: ActionOrigin, widget: WidgetId, action: Action) {
        if self.routed.len() >= MOST_ACTIONS {
            self.routed.pop_front();
        }
        self.routed.push_back(RoutedAction { origin, widget, action });
    }

    fn collect_pane_actions(&mut self) {
        for (pane, widget, action) in self.dock_host.drain_pane_actions() {
            self.route(ActionOrigin::Pane(pane), widget, action);
        }
    }

    fn pane_captured(&self, id: &str) -> bool {
        self.dock_host.pane_content_bounds(id).is_some()
            && self.dock_host.has_pane_ui(id)
            && self.dock_host.ensure_pane_ui(id).captured().is_some()
    }

    /// Whether `point` is in a panel, docked or in a window of its own over the others.
    fn is_on_pane(&self, point: Vec2) -> bool {
        let workspace = self.dock_host.workspace();
        let mut docked = workspace.arranged_groups().iter().filter(|group| !group.is_center_slot);
        docked.any(|group| group.body_rect.contains(point))
            || workspace.arranged_floating().iter().any(|floating| floating.window_rect.contains(point))
    }

    /// Whether a line between the panels or a tab is dragged.
    fn is_dragging(&self) -> bool {
        self.is_tab_out || self.dock_host.is_dragging_splitter()
    }

    /// The two rows of tabs, the documents and the panels, as data.
    fn nodes(&self, bounds: Rect) -> Vec<AccessNode> {
        if let Some(pane) = &self.fullscreen_pane {
            return vec![self.dock_host.pane_node(pane, bounds)];
        }
        let mut nodes = self.dock_host.pane_nodes();
        for (row, place) in self.rows.iter().zip(self.tab_rows()).filter(|(_, place)| !place.is_empty()) {
            let ui = row.ui.borrow();
            nodes.extend(ui.get::<TabStripView>(row.widget).and_then(|view| view.access_node(strip_of(place))));
        }
        nodes.extend(self.read_center_ui(Ui::access_tree).unwrap_or_default());
        nodes
    }
}

impl Widget for Workbench {
    fn theme_changed(&mut self, theme: &Theme) {
        self.theme = Some(*theme);
        self.dock_host.theme_changed(theme);
        let rows = self.rows.iter_mut().map(|row| row.ui.get_mut());
        for ui in rows.chain(self.center.get_mut().as_mut()) {
            ui.set_theme(*theme);
        }
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        self.scales = Some((ui_scale, display_scale));
        self.dock_host.scale_changed(ui_scale, display_scale);
        let rows = self.rows.iter_mut().map(|row| row.ui.get_mut());
        for ui in rows.chain(self.center.get_mut().as_mut()) {
            ui.set_scales(ui_scale, display_scale);
        }
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if let Some(pane) = &self.fullscreen_pane {
            return Some(self.dock_host.ensure_pane_ui(pane).cursor());
        }
        let of_center = || self.read_center_ui(Ui::cursor);
        match &self.scrolls {
            Some(Scrolls::Center) if self.center.borrow().is_some() => return of_center(),
            Some(Scrolls::Pane(id)) if self.pane_captured(id) => return Some(self.dock_host.ensure_pane_ui(id).cursor()),
            _ => {}
        }
        let is_on_document =
            !self.dock_host.is_dragging_splitter() && self.center_rects().1.contains(point) && self.tab_row_at(point).is_none();
        is_on_document.then(of_center).flatten().or_else(|| self.dock_host.cursor(bounds, point))
    }

    /// While what has the keyboard would take Tab in either direction. [`Widget::event`] looks at the direction, and leaves a Tab
    /// that isn't taken to the [`Ui`] around the workbench.
    fn wants_tab(&self) -> bool {
        self.takes_tab(false) || self.takes_tab(true)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        self.with_key_target(Ui::wants_text_input).unwrap_or(false)
    }

    /// Tab came to the workbench from outside, so it goes to the first of what is in it, and Shift+Tab to the last.
    fn focus_entered(&mut self, reverse: bool) {
        let go = |ui: &mut Ui| {
            let stops = ui.tab_stops();
            if let Some(stop) = if reverse { stops.last() } else { stops.first() } {
                ui.set_focus(Some(*stop));
            }
        };
        match self.key_target() {
            KeyTarget::Pane(id) => {
                if self.dock_host.has_pane_ui(&id) {
                    go(&mut self.dock_host.ensure_pane_ui(&id));
                }
            }
            KeyTarget::Center => {
                if let Some(ui) = self.center.get_mut() {
                    go(ui);
                    self.center_focus = ui.focused().or(self.center_focus);
                }
            }
            KeyTarget::None => {}
        }
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        self.dock_host.measure(font, available)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.show(ctx);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.hear(ctx, event);
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.go_on(ctx, dt);
    }

    fn overlay_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        self.dock_host.overlay_bounds(bounds, viewport)
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        self.dock_host.paint_overlay(ctx);
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        Some(AccessNode::new(Role::Group, "", bounds).with_children(self.nodes(bounds)))
    }
}

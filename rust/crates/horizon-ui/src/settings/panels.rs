//! Components of the program shown as sections of the settings page (`SettingsPage.SetPanel` in Horizon.UI), for what
//! isn't a list of settings: an extension's own layout of them, a list of profiles. The panel is a real widget, laid
//! out in a row of the page's column, painted in it and given the pointer and the keyboard that go to it.
use super::page::*;
use super::search::Query;
use crate::theme::Theme;
use crate::{EventCtx, Paint, Widget};
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Phase};

/// What a panel tells the page about the places inside it, for a panel that has more than one. A [`Widget`] can't say
/// what is in it, so a panel that wants Tab and the arrows to walk its own parts before they go on to the next row
/// gives the page one of these, sharing its state with the widget the way a program's own widgets already share state
/// with it. A panel that gives none is one stop, as before.
///
/// The page asks, in order: `enter` when the keyboard arrives (Down, Tab or Alt+Down from above, Up or Shift+Tab from
/// below), `step` for the keys the widget itself left unconsumed (Tab and Shift+Tab, Up and Down) and `leave` once the
/// keyboard is somewhere else. Where `step` says no, the key goes on to the page, which walks to the row, panel or
/// section the way it does from any other stop.
pub trait PanelFocus {
    /// How many places the keyboard goes to inside the panel. Fewer than two leaves the keys to the page.
    fn stops(&self) -> usize {
        1
    }
    /// The keyboard has come to the panel: to its last stop when `from_end` (it came from below), else to its first.
    fn enter(&mut self, _from_end: bool) {}
    /// The keyboard moved by `delta` stops (one or minus one) inside the panel. False when it is at that end already.
    fn step(&mut self, _delta: i32) -> bool {
        false
    }
    /// The keyboard has gone somewhere else.
    fn leave(&mut self) {}
    /// The words the panel shows now: the search finds the panel by them, besides what it was told with
    /// [`Panel::says`]. Asked for each search, so what a panel lists can change.
    fn searchable(&self) -> Vec<String> {
        Vec::new()
    }
    /// The keys the panel takes, the key and what it does, for the page's keyboard help.
    fn key_help(&self) -> Vec<(String, String)> {
        Vec::new()
    }
}

/// A widget to put in the page as (or under) a section, and the words it says, which the search finds it by.
pub struct Panel {
    content: Box<dyn Widget>,
    says: Vec<String>,
    focus: Option<Box<dyn PanelFocus>>,
    searching: Option<Box<dyn Fn() -> Vec<String>>>,
}

impl Panel {
    pub fn new(content: impl Widget + 'static) -> Self {
        Self {
            content: Box::new(content),
            says: Vec::new(),
            focus: None,
            searching: None,
        }
    }

    /// The places inside the panel the keyboard walks, see [`PanelFocus`].
    pub fn focus(mut self, focus: impl PanelFocus + 'static) -> Self {
        self.focus = Some(Box::new(focus));
        self
    }

    /// What the panel shows now, asked for each search, for a panel with no [`PanelFocus`] or one that is better
    /// said from the program's own list (the profiles, the extensions) than from the widget.
    pub fn searched_by(mut self, words: impl Fn() -> Vec<String> + 'static) -> Self {
        self.searching = Some(Box::new(words));
        self
    }

    /// A text the panel shows, a heading, a name or a button's label. The search shows the panel whole when every
    /// word typed is in its section's name or in one of these.
    pub fn says(mut self, text: impl Into<String>) -> Self {
        self.says.push(text.into());
        self
    }
}

/// A panel in the page.
pub(super) struct PanelSlot {
    pub group: String,
    pub content: Box<dyn Widget>,
    pub says: Vec<String>,
    pub focus: Option<Box<dyn PanelFocus>>,
    pub searching: Option<Box<dyn Fn() -> Vec<String>>>,
}

impl PanelSlot {
    /// Whether any word the panel says now has `word` in it.
    pub fn says_word(&self, word: &str) -> bool {
        self.says.iter().any(|said| has_word(said, word))
            || self
                .searching
                .as_ref()
                .is_some_and(|of| of().iter().any(|said| has_word(said, word)))
            || self
                .focus
                .as_ref()
                .is_some_and(|focus| focus.searchable().iter().any(|said| has_word(said, word)))
    }

    /// Whether the panel has more than one place for the keyboard.
    pub fn has_stops(&self) -> bool {
        self.focus.as_ref().is_some_and(|focus| focus.stops() > 1)
    }
}

fn has_word(text: &str, word: &str) -> bool {
    text.to_lowercase().contains(&word.to_lowercase())
}

impl SettingsPage {
    /// Shows a widget as a section of the page, or under a section's settings when the section has some. `None` takes
    /// it away. The search shows it whole when what's typed is in the section's name or in what the panel says.
    pub fn set_panel(&mut self, group: &str, panel: Option<Panel>) {
        self.panels.retain(|slot| slot.group != group);
        if let Some(mut panel) = panel {
            // A panel made after the theme came is given it now, it is not in the runtime's tree to be told
            if let Some(theme) = self.theme {
                panel.content.theme_changed(&theme);
            }
            self.panels.push(PanelSlot {
                group: group.to_owned(),
                content: panel.content,
                says: panel.says,
                focus: panel.focus,
                searching: panel.searching,
            });
        }
        self.panel_active = None;
        self.panel_entered = None;
        self.stale = true;
        self.revision += 1;
        self.rebuild();
    }

    /// The keys a panel takes, as it says them (`PanelFocus::key_help`), empty for a section with no panel or one
    /// that says none.
    pub fn panel_key_help(&self, group: &str) -> Vec<(String, String)> {
        self.panels
            .iter()
            .filter(|slot| slot.group == group)
            .filter_map(|slot| slot.focus.as_ref())
            .flat_map(|focus| focus.key_help())
            .collect()
    }

    /// A panel's widget let go of the keyboard (`EventCtx::blur`, a nested widget's Escape): the page keeps it, on the
    /// link of the panel's section down the left when it has one, else on the row or the search above the panel.
    fn leave_panel_up(&mut self, at: usize) {
        let link = Focus::Nav(self.panels[at].group.clone());
        if self.show_nav && self.nav_stops().contains(&link) {
            self.focus_nav_stop(link);
        } else if !self.move_row(-1) {
            self.focus_search();
        }
    }

    /// Takes back what a panel was told when the keyboard left it.
    pub(super) fn settle_panel(&mut self) {
        let Some(at) = self.panel_entered else {
            return;
        };
        if self.focus == Focus::Panel(at) {
            return;
        }
        self.panel_entered = None;
        if let Some(focus) = self.panels.get_mut(at).and_then(|slot| slot.focus.as_mut()) {
            focus.leave();
        }
    }

    /// The keyboard comes to a panel from above (or from below with `from_end`), the panel's own first (or last)
    /// stop having it.
    pub(super) fn enter_panel(&mut self, at: usize, from_end: bool) {
        self.panel_entered = Some(at);
        if let Some(focus) = self.panels.get_mut(at).and_then(|slot| slot.focus.as_mut()) {
            focus.enter(from_end);
        }
    }

    pub(super) fn has_panel_stops(&self, at: usize) -> bool {
        self.panels.get(at).is_some_and(PanelSlot::has_stops)
    }

    /// A key the panel's widget left goes to the panel's own stops first. True when it moved inside the panel.
    pub(super) fn step_panel(&mut self, at: usize, delta: i32) -> bool {
        self.panels
            .get_mut(at)
            .filter(|slot| slot.has_stops())
            .and_then(|slot| slot.focus.as_mut())
            .is_some_and(|focus| focus.step(delta))
    }

    /// Whether the page has a panel for a section.
    pub fn has_panel(&self, group: &str) -> bool {
        self.panels.iter().any(|slot| slot.group == group)
    }

    /// The sections whose panel is showing, in the order down the page.
    pub fn panels_shown(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Panel(at) => Some(self.panels[*at].group.clone()),
                _ => None,
            })
            .collect()
    }

    /// The panels of a section a search leaves. A panel is never changed and has no key, so `@modified`, `@common` and
    /// `@id:` hide it, and `@section:` does unless its section is one asked for.
    pub(super) fn panels_shown_in(&self, query: &Query, group: &str) -> Vec<usize> {
        if query.only_modified || query.only_common || !query.ids.is_empty() {
            return Vec::new();
        }
        if !query.in_section(group) {
            return Vec::new();
        }
        self.panels
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.group == group)
            .filter(|(_, slot)| {
                query
                    .words
                    .iter()
                    .all(|word| has_word(group, word) || slot.says_word(word))
            })
            .map(|(at, _)| at)
            .collect()
    }

    /// How high a panel is in a column `width` wide.
    pub(super) fn panel_height(&self, index: usize, font: &Font, width: f32) -> f32 {
        let wanted = self.panels[index]
            .content
            .measure(font, Vec2::new(width, 0.0));
        wanted.y.max(0.0)
    }

    /// A panel painted in the room its entry has.
    pub(super) fn paint_panel(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        theme: &Theme,
        view: (Rect, f32),
        index: usize,
        rect: Rect,
        focused: bool,
    ) {
        let mut paint = Paint {
            canvas,
            font,
            theme,
            bounds: rect,
            viewport: view.0,
            scale: view.1,
            focused: focused && self.panel_active == Some(index),
            hovered: false,
            pressed: false,
            enabled: true,
        };
        self.panels[index].content.paint(&mut paint);
    }

    /// The pointer and the keyboard that go to a panel: a press on one makes it the one that has them, its moves and
    /// releases follow it while it has them. `None` for an event the page goes on with.
    pub(super) fn panel_event(&mut self, ctx: &mut EventCtx, event: &Event) -> Option<bool> {
        if self.panels.is_empty() {
            return None;
        }
        let font = ctx.font.clone();
        let target = match &event.event {
            InputEvent::Pointer(pointer) => {
                let under = self
                    .visible_entries(ctx.bounds, &font)
                    .into_iter()
                    .find_map(|(entry, rect)| match self.entries[entry] {
                        Entry::Panel(at) if rect.contains(pointer.position) => Some((at, rect)),
                        _ => None,
                    });
                if pointer.phase == Phase::Down {
                    self.panel_active = under.map(|(at, _)| at);
                    if let Some((at, _)) = under {
                        // The keyboard goes with the press
                        self.commit_editor();
                        self.dropdown = None;
                        self.focus = Focus::Panel(at);
                        self.panel_entered = Some(at);
                        ctx.focus();
                    }
                    under
                } else {
                    // Moves and releases of a press that began in one stay with it
                    let active = self.panel_active?;
                    self.rect_of_panel(ctx.bounds, &font, active)
                        .map(|rect| (active, rect))
                        .filter(|_| {
                            under.is_some_and(|(at, _)| at == active)
                                || pointer.phase != Phase::Move
                        })
                }
            }
            InputEvent::Key { down: true, .. } | InputEvent::Text(_) | InputEvent::Paste(_)
                if ctx.focused =>
            {
                let Focus::Panel(active) = self.focus else {
                    return None;
                };
                self.rect_of_panel(ctx.bounds, &font, active)
                    .map(|rect| (active, rect))
            }
            _ => None,
        }?;
        let (at, rect) = target;
        let mut inner = EventCtx::new(
            rect,
            ctx.viewport,
            ctx.focused,
            ctx.hovered,
            ctx.pressed,
            true,
            font,
        );
        self.panels[at].content.event(&mut inner, event);
        let blurred = inner.wants_blur();
        self.merge(ctx, &mut inner);
        if blurred {
            self.leave_panel_up(at);
        }
        // A key the panel left is the page's: it walks on to the next row, or to the sections
        let pointer = matches!(event.event, InputEvent::Pointer(_));
        (pointer || blurred || inner.consumed()).then_some(true)
    }

    /// Where a panel's entry is on the screen, `None` while it isn't in sight.
    fn rect_of_panel(&self, bounds: Rect, font: &Font, panel: usize) -> Option<Rect> {
        self.visible_entries(bounds, font)
            .into_iter()
            .find_map(|(entry, rect)| (self.entries[entry] == Entry::Panel(panel)).then_some(rect))
    }

    /// What a panel's event or tick asked of its context asked of the page's.
    fn merge(&mut self, ctx: &mut EventCtx, inner: &mut EventCtx) {
        for action in inner.take_actions() {
            ctx.emit(action);
        }
        if inner.consumed() {
            ctx.consume();
        }
        if inner.wants_focus() {
            ctx.focus();
        }
        match inner.capture_request() {
            Some(true) => ctx.capture(),
            Some(false) => ctx.release(),
            None => {}
        }
        if inner.needs_relayout() {
            // The panel may be another height now
            self.revision += 1;
            ctx.relayout();
        } else if inner.needs_redraw() {
            ctx.redraw();
        }
        if inner.smooth_requested() {
            ctx.request_smooth();
        }
        if let Some(after) = inner.redraw_after_seconds() {
            ctx.redraw_after(after);
        }
    }

    /// Time goes by for the panels too.
    pub(super) fn tick_panels(&mut self, ctx: &mut EventCtx, dt: f32) {
        for at in 0..self.panels.len() {
            let rect = self
                .rect_of_panel(ctx.bounds, &ctx.font.clone(), at)
                .unwrap_or(ctx.bounds);
            let mut inner = EventCtx::new(
                rect,
                ctx.viewport,
                ctx.focused && self.panel_active == Some(at),
                false,
                false,
                true,
                ctx.font.clone(),
            );
            self.panels[at].content.tick(&mut inner, dt);
            let blurred = inner.wants_blur();
            self.merge(ctx, &mut inner);
            if blurred && self.focus == Focus::Panel(at) {
                self.leave_panel_up(at);
            }
        }
    }
}

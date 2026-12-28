//! The row above the panes: a tab for each terminal with how it stands, a button for one more, and what is done most often with the
//! pane in front.

use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, MouseButton, Phase};
use horizon_terminal::sessions::SessionPane;

use super::TerminalTabs;
use super::events::TerminalEvent;
use super::tab::{TerminalTab, TerminalTabId};
use crate::accessibility::AccessNode;
use crate::choices::{TabItem, TabStrip};
use crate::controls::{Tool, Toolbar};
use crate::look::{Icon, height, parts, space, tabs};
use crate::terminal_widget::{CommandState, TerminalWidget, running_in_words};
use crate::theme::Tone;
use crate::{Action, EventCtx, Paint, Widget};

/// Two presses on a tab this close together give it another name, in seconds.
const DOUBLE_PRESS: f64 = 0.4;
/// A command says that it runs once it has for this long, so that a short one doesn't change the words of its tab, in seconds.
const RUNS_AFTER: f64 = 2.0;
/// A tab that can't be told from another one takes the name of its command once that has run for this long, in seconds. Before that
/// it would mostly have another name for a moment only.
const NAMED_AFTER: f64 = 10.0;

/// When the row of tabs is there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StripShown {
    #[default]
    Always,
    /// Only the tabs, and only with more than one terminal. For a panel that has little room and shows
    /// [`tools`](TerminalTabs::tools) in a row of its own.
    WhenSeveral,
}

/// A part of the row that has the pointer until it is let go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Tabs,
    Add,
    Tools,
}

const PARTS: [Part; 3] = [Part::Tabs, Part::Add, Part::Tools];

pub(super) struct Strip {
    pub(super) shown: StripShown,
    pub(super) height: f32,
    tabs: TabStrip<String>,
    add: Toolbar,
    tools: Toolbar,
    held: Option<Part>,
    last_press: Option<(TerminalTabId, f64)>,
}

impl Default for Strip {
    fn default() -> Self {
        let mut tabs = TabStrip::new(Vec::new());
        tabs.set_face(tabs::STATES);
        Self {
            shown: StripShown::Always,
            height: height::BAR,
            tabs,
            add: Toolbar::default(),
            tools: Toolbar::default(),
            held: None,
            last_press: None,
        }
    }
}

impl Strip {
    /// Where its parts are in the row.
    fn places(&self, font: &Font, bar: Rect) -> [Rect; 3] {
        let size = |part: &Toolbar| part.measure(font, glam::Vec2::new(f32::MAX, bar.height));
        let in_the_middle =
            |x: f32, size: glam::Vec2| Rect::new(x, (bar.y + (bar.height - size.y) * 0.5).round(), size.x, size.y);
        let tools = size(&self.tools);
        let tools = in_the_middle((bar.right() - space::GAP - tools.x).max(bar.x), tools);
        let add = size(&self.add);
        let from = bar.x + space::GAP;
        let room = Rect::new(from, bar.y, (tools.x - space::NEAR * 2.0 - add.x - from).max(0.0), bar.height);
        let used = match self.tabs.len() {
            0 => 0.0,
            count => (self.tabs.tab_bounds(font, room, count - 1).right() - from + self.tabs.scroll_x()).min(room.width),
        };
        let tabs = Rect { width: used, ..room };
        let gap = if used > 0.0 { space::NEAR } else { 0.0 };
        [tabs, in_the_middle(tabs.right() + gap, add), tools]
    }

    fn part(&mut self, part: Part) -> &mut dyn Widget {
        match part {
            Part::Tabs => &mut self.tabs,
            Part::Add => &mut self.add,
            Part::Tools => &mut self.tools,
        }
    }
}

fn id_of(id: TerminalTabId) -> String {
    id.0.to_string()
}

fn tab_of(id: &str) -> Option<TerminalTabId> {
    id.parse().ok().map(TerminalTabId)
}

/// The program of a command and what it is told to do, `cargo run` of `cargo run --release`. `None` for a line that says less with its
/// first words, such as one that begins with a path or a variable.
fn first_words(command: &str) -> Option<String> {
    let is_word = |word: &&str| word.len() <= 24 && word.chars().all(|ch| ch.is_alphanumeric() || "-_.:".contains(ch));
    let mut words = command.split_whitespace();
    let program = words.next().filter(is_word)?;
    let told = words.next().filter(|word| is_word(word) && !word.starts_with('-'));
    Some(told.map_or_else(|| program.to_owned(), |told| format!("{program} {told}")))
}

impl TerminalTabs {
    /// When the row of tabs is there, and how high it is.
    pub fn set_strip(&mut self, shown: StripShown, height: f32) {
        (self.strip.shown, self.strip.height) = (shown, height);
    }

    /// How high the row of tabs is now, 0 while it isn't there.
    #[must_use]
    pub fn strip_height(&self) -> f32 {
        match self.strip.shown {
            StripShown::WhenSeveral if self.tabs.len() < 2 => 0.0,
            _ => self.strip.height,
        }
    }

    pub(super) fn split_rects(&self, bounds: Rect) -> (Rect, Rect) {
        let high = self.strip_height().min(bounds.height.max(0.0));
        let bar = Rect { height: high, ..bounds };
        let rest = Rect::new(bounds.x, bar.bottom(), bounds.width, (bounds.height - high).max(0.0));
        (bar, rest)
    }

    /// How a tab stands: in a color, and in the few words behind its name.
    #[must_use]
    pub fn standing_of(&self, tab: &TerminalTab) -> (Tone, String) {
        let runs = |seconds: Option<f64>| {
            let seconds = seconds.filter(|seconds| *seconds >= RUNS_AFTER);
            seconds.map(|seconds| running_in_words(std::time::Duration::from_secs_f64(seconds)))
        };
        if let Some(watch) = self.task_watches.iter().find(|watch| watch.tab == tab.id) {
            let now = self.time.as_ref().map(|time| (time.seconds)());
            let ago = watch.began.zip(now).map(|(began, now)| now - began);
            return (Tone::Info, runs(ago).unwrap_or_else(|| "runs".to_owned()));
        }
        let Some(pane) = tab.active_pane() else {
            return (Tone::Neutral, String::new());
        };
        if tab.was_canceled {
            return (Tone::Neutral, "canceled".to_owned());
        }
        if let Some(code) = tab.last_exit_code.or_else(|| pane.ended_with()) {
            return match code {
                0 => (Tone::Success, "done".to_owned()),
                code => (Tone::Danger, format!("ended with {code}")),
            };
        }
        let shell = || {
            let profile = pane.profile_id().and_then(|id| self.profiles.profile_called(id));
            profile.map(|profile| profile.name.clone()).unwrap_or_default()
        };
        let newest = pane.newest_command();
        let state = newest.as_ref().map(|block| pane.state_of(block));
        let ago = newest
            .and_then(|block| pane.block_duration(&block))
            .map(|ago| ago.as_secs_f64());
        match state {
            Some(CommandState::Runs) => (Tone::Info, runs(ago).unwrap_or_else(shell)),
            state if self.on_save_in(tab.id).is_some() => (
                state.map_or(Tone::Success, CommandState::tone),
                "runs at every save".to_owned(),
            ),
            Some(state @ CommandState::Failed(code)) => (state.tone(), format!("ended with {code}")),
            Some(CommandState::Passed) => (Tone::Success, shell()),
            _ if pane.emulator().is_some_and(|emulator| emulator.tracker().at_prompt()) => (Tone::Success, shell()),
            _ => (Tone::Neutral, shell()),
        }
    }

    /// The buttons over the terminal in front. The row has them, unless the program shows them in a
    /// [`Toolbar`] of its own and hands a press to [`press_tool`](Self::press_tool).
    #[must_use]
    pub fn tools(&self) -> Vec<Tool> {
        let tip = |what: &str, command: &str| {
            let keys = crate::display::shortcut_shown(self.key_of(command), cfg!(target_os = "macos"));
            if keys.is_empty() {
                what.to_owned()
            } else {
                format!("{what} ({keys})")
            }
        };
        let tool = |id: &str, icon: Icon, what: &str| Tool::new(id, "").with_icon(Some(icon)).with_tip(tip(what, id));
        let mut tools = Vec::new();
        let is_scrolled_up = |pane: &TerminalWidget| pane.scroll_position().0 > 0 && !pane.source().modes().alternate_screen;
        if self.active_pane().is_some_and(is_scrolled_up) {
            let end = tool("scroll_bottom", Icon::DOWN, "Go to the End, Where the Shell Is");
            tools.push(Tool {
                text: "Latest".to_owned(),
                ..end
            });
        }
        tools.push(tool("new_tab", Icon::ADD, "New Terminal"));
        if !self.tabs.is_empty() {
            let find = tool("find", Icon::SEARCH, "Find in This Terminal");
            tools.push(Tool {
                is_chosen: self.is_finding(),
                ..find
            });
            tools.push(tool("split_right", Icon::SPLIT, "Split the Terminal"));
            tools.push(tool("menu", Icon::MORE, "More for This Terminal"));
        }
        tools
    }

    /// Has the row say what the tabs are now.
    pub(super) fn sync_strip(&mut self) -> bool {
        let names = self.names();
        let items: Vec<TabItem> = self
            .tabs
            .iter()
            .zip(names)
            .map(|(tab, name)| {
                let (tone, says) = self.standing_of(tab);
                TabItem::new(id_of(tab.id), name)
                    .with_note(says)
                    .with_dot(Some(if tab.has_bell { Tone::Accent } else { tone }))
            })
            .collect();
        let active = self.active_tab_index();
        let is_new = self.strip.tabs.tabs() != items || self.strip.tabs.active() != active;
        if is_new {
            self.strip.tabs.set_tabs(items, active);
        }

        let (add, tools) = match self.strip.shown {
            StripShown::Always => self.tools().into_iter().partition(|tool| tool.id == "new_tab"),
            StripShown::WhenSeveral => Default::default(),
        };
        let has_new_tools = self.strip.tools.tools() != tools || self.strip.add.tools() != add;
        if has_new_tools {
            self.strip.add.set_tools(add);
            self.strip.tools.set_tools(tools);
        }
        is_new || has_new_tools
    }

    /// What the row calls each tab. Shells are named after their folder, so several of one project would all be called the same.
    /// Of those, one with a command that has been running for a while is called after that command, and the others get a number in
    /// the order in which they were opened.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.tabs.iter().map(TerminalTab::title).collect();
        let titles = names.clone();
        for (at, title) in titles.iter().enumerate() {
            let twins = || (0..titles.len()).filter(|other| titles[*other] == *title);
            let tab = &self.tabs[at];
            if twins().count() < 2 || tab.has_own_name() {
                continue;
            }
            let runs = |tab: &TerminalTab| self.runs_for_a_while(tab);
            if let Some(command) = runs(tab) {
                names[at] = command;
                continue;
            }
            let older = twins().filter(|other| self.tabs[*other].id.0 < tab.id.0 && runs(&self.tabs[*other]).is_none());
            let place = older.count() + 1;
            if place > 1 {
                names[at] = format!("{title} {place}");
            }
        }
        names
    }

    /// The first words of the command that a tab has been running for a while.
    fn runs_for_a_while(&self, tab: &TerminalTab) -> Option<String> {
        let pane = tab.active_pane()?;
        let block = pane.newest_command()?;
        let has_run = pane.block_duration(&block)?.as_secs_f64() >= NAMED_AFTER;
        if pane.state_of(&block) != CommandState::Runs || !has_run {
            return None;
        }
        first_words(&pane.command_of(&block))
    }

    /// Takes over what somebody did with the tabs of the row: another one in front, in another order, or closed.
    fn follow_strip(&mut self) {
        let shown: Vec<TerminalTabId> = self.strip.tabs.tabs().iter().filter_map(|tab| tab_of(&tab.id)).collect();
        let front = self.strip.tabs.active_tab().and_then(|tab| tab_of(&tab.id));
        let closed: Vec<TerminalTabId> = self.tabs.iter().map(|tab| tab.id).filter(|id| !shown.contains(id)).collect();
        for id in closed {
            self.close_tab(id);
        }
        let place = |tab: &TerminalTab| shown.iter().position(|id| *id == tab.id);
        if !self.tabs.is_sorted_by_key(place) {
            self.tabs.sort_by_key(place);
            self.mark_session_dirty();
        }
        if let Some(front) = front.filter(|front| self.active_tab != Some(*front)) {
            self.select_tab(front);
        }
    }

    /// An event of the pointer for the row. `true` when it was the row's alone. The panes hear of a move over it as well, or they
    /// wouldn't know that the pointer has left them.
    pub(super) fn strip_event(&mut self, ctx: &mut EventCtx, event: &Event, bar: Rect) -> bool {
        if bar.is_empty() {
            return false;
        }
        let point = match &event.event {
            InputEvent::Pointer(pointer) => pointer.position,
            InputEvent::Scroll(_) => event.mouse,
            _ => return false,
        };
        let places = self.strip.places(&ctx.font, bar);
        let mut heard = Vec::new();
        let mut give = |strip: &mut Strip, ctx: &mut EventCtx, part: Part| {
            let mut child = ctx.nested(places[part as usize]);
            strip.part(part).event(&mut child, event);
            heard.extend(child.take_actions());
            ctx.absorb(child)
        };
        let InputEvent::Pointer(pointer) = &event.event else {
            if bar.contains(point) {
                give(&mut self.strip, ctx, Part::Tabs);
                ctx.consume();
                return true;
            }
            return false;
        };
        let is_taken = match (pointer.phase, self.strip.held) {
            (phase, Some(part)) => {
                give(&mut self.strip, ctx, part);
                if matches!(phase, Phase::Up | Phase::Cancel) {
                    self.strip.held = None;
                }
                true
            }
            (Phase::Down, None) if bar.contains(point) => {
                let on = self.strip.tabs.tab_at(&ctx.font, places[0], point);
                let on = on.and_then(|at| self.tabs.get(at)).map(|tab| tab.id);
                if on.is_some_and(|id| self.press_tab(id, pointer.button, event.time, point)) {
                    self.strip.last_press = None;
                    ctx.focus();
                } else if pointer.button == MouseButton::Left
                    && let Some(part) = PARTS.into_iter().find(|part| places[*part as usize].contains(point))
                {
                    self.strip.last_press = on.map(|id| (id, event.time));
                    give(&mut self.strip, ctx, part);
                    self.strip.held = Some(part);
                }
                true
            }
            (Phase::Move, None) => {
                for part in PARTS {
                    give(&mut self.strip, ctx, part);
                }
                false
            }
            _ => false,
        };
        self.follow_strip();
        for action in heard {
            if let Action::Custom(id) = action {
                let menu_at = glam::Vec2::new(places[2].right(), places[2].bottom() + space::HAIR);
                self.press_tool(&id, menu_at);
            }
        }
        if is_taken {
            self.sync_strip();
            ctx.consume();
            ctx.redraw();
        }
        is_taken
    }

    /// What a press on a tab means beside bringing it to the front: its menu, closing it with the middle button, and another name with
    /// two presses. `false` for a press that is only the first.
    fn press_tab(&mut self, id: TerminalTabId, button: MouseButton, time: f64, point: glam::Vec2) -> bool {
        match button {
            MouseButton::Middle => self.close_tab(id),
            MouseButton::Right => {
                self.select_tab(id);
                self.say(TerminalEvent::MenuRequested { at: point, of_tab: true })
            }
            MouseButton::Left => {
                let again = self
                    .strip
                    .last_press
                    .is_some_and(|(tab, at)| tab == id && time - at < DOUBLE_PRESS);
                again && self.active_tab == Some(id) && self.run_command("rename_tab")
            }
            _ => false,
        }
    }

    /// Does what one of the [`tools`](Self::tools) is for. The menu of the pane opens at `menu_at`, a point of the window.
    pub fn press_tool(&mut self, id: &str, menu_at: glam::Vec2) {
        match id {
            "new_tab" => drop(self.say(TerminalEvent::NewRequested)),
            "split_right" => drop(self.say(TerminalEvent::SplitRequested)),
            "find" if self.is_finding() => self.close_find(),
            "menu" => drop(self.say(TerminalEvent::MenuRequested {
                at: menu_at,
                of_tab: false,
            })),
            command => drop(self.run_command(command)),
        }
    }

    pub(super) fn tick_strip(&mut self, ctx: &mut EventCtx, dt: f32, bar: Rect) {
        if self.sync_strip() {
            ctx.redraw();
        }
        if !bar.is_empty() {
            let places = self.strip.places(&ctx.font, bar);
            for part in PARTS {
                ctx.forward(places[part as usize], |ctx| self.strip.part(part).tick(ctx, dt));
            }
        }
    }

    pub(super) fn paint_strip(&self, ctx: &mut Paint<'_>, bar: Rect) {
        if bar.is_empty() {
            return;
        }
        ctx.canvas.fill_rect(bar, ctx.theme.panel());
        parts::rule(ctx.canvas, ctx.theme, bar.x, bar.bottom() - 1.0, bar.width);
        let places = self.strip.places(ctx.font, bar);
        let parts: [&dyn Widget; 3] = [&self.strip.tabs, &self.strip.add, &self.strip.tools];
        for (part, bounds) in parts.into_iter().zip(places) {
            // The keyboard is with the pane, never with a part of the row.
            part.paint(&mut Paint {
                canvas: &mut *ctx.canvas,
                bounds,
                focused: false,
                ..*ctx
            });
        }
    }

    /// What of the row is at a point.
    fn part_at(&self, bar: Rect, point: glam::Vec2) -> Option<(Part, Rect)> {
        let places = self.strip.places(&Font::ui(), bar);
        PARTS
            .into_iter()
            .map(|part| (part, places[part as usize]))
            .find(|(_, area)| area.contains(point))
    }

    pub(super) fn is_on_strip_part(&self, bar: Rect, point: glam::Vec2) -> bool {
        self.part_at(bar, point).is_some()
    }

    pub(super) fn strip_tooltip(&self, bar: Rect, point: glam::Vec2) -> Option<String> {
        match self.part_at(bar, point)? {
            (Part::Tabs, area) => {
                let at = self.strip.tabs.tab_at(&Font::ui(), area, point)?;
                let tab = self.tabs.get(at)?;
                let folder = tab.active_cwd().unwrap_or_default();
                Some(if folder.is_empty() { tab.title() } else { folder })
            }
            (Part::Add, area) => self.strip.add.tooltip_at(area, point),
            (Part::Tools, area) => self.strip.tools.tooltip_at(area, point),
        }
    }

    /// The row as data: the tabs with how each stands, and the buttons.
    pub(super) fn strip_nodes(&self, bar: Rect) -> Vec<AccessNode> {
        let places = self.strip.places(&Font::ui(), bar);
        let list = self.strip.tabs.access_node(places[0]);
        let mut nodes: Vec<_> = list.into_iter().map(|list| AccessNode { name: "Terminals".to_owned(), ..list }).collect();
        nodes.extend(self.strip.add.access_node(places[1]));
        nodes.extend(self.strip.tools.access_node(places[2]));
        nodes
    }
}

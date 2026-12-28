//! A whole window for chats: the list at the left, what was said in the middle with the composer at its foot, and at the right
//! what belongs to the chat. It places its parts, gives them the pointer and the keyboard, and keeps how wide they are. What is
//! in them its owner fills in.

use std::cell::Cell;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::{
    COLUMN, ChatButton, ChatComposer, ChatComposerEvent, ChatList, ChatListEvent, ChatPart, ChatPast, ChatPastEvent, ChatSide, ChatSideEvent, ChatTitle,
    ChatTitleEvent, ChatTranscript, ChatTranscriptEvent, ChatWork, ChatWorkEvent, host, said_by,
};
use crate::accessibility::{AccessNode, Role};
use crate::containers::SplitAxis;
use crate::controls::Tool;
use crate::look::{Icon, State, corner, height, icon, line, parts, space, text};
use crate::menus::{InnerMenu, MenuAnswer, MenuEntries};
use crate::theme::Elevation;
use crate::{Action, ContextMenuEntry, Cursor, EventCtx, Paint, Theme, Widget};

/// How wide the list of chats is: at least, at first and at most.
const LIST: [f32; 3] = [200.0, 320.0, 520.0];
/// The same of the column at the right.
const SIDE: [f32; 3] = [320.0, 440.0, 760.0];
/// What the chat gets at least before the column at the right makes room for it.
const STAGE: f32 = 420.0;
/// How wide a starter is at most.
const CARD: f32 = 520.0;
/// A line of text that is read.
const SAID: f32 = 20.0;
const DOUBLE_CLICK: f64 = 0.35;
/// How fast the list comes and goes.
const REVEAL: f32 = 32.0;
/// The ids of the buttons above the chat that are the view's own.
const SHOW_LIST: &str = "show the list";
const SHOW_SIDE: &str = "show the side";

/// What stands in a chat in which nobody has said anything yet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatStart {
    pub title: String,
    pub says: String,
    pub starters: Vec<(Icon, String)>,
}

/// The words of the view itself, which its owner has in the language of the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatViewWords {
    pub show_list: String,
    pub show_side: String,
    /// On the lines between the parts, which can be dragged.
    pub edge: String,
}

impl Default for ChatViewWords {
    fn default() -> Self {
        Self {
            show_list: "Show Chats".to_owned(),
            show_side: "Show Details".to_owned(),
            edge: "Drag to resize, double-click to reset".to_owned(),
        }
    }
}

/// What the person wants.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatViewEvent {
    List(ChatListEvent),
    /// One of the chats above the one that is shown.
    Above(u64),
    /// The button of the owner with this id was pressed, which stands there.
    Tool(String, Rect),
    Past(ChatPastEvent),
    Said(ChatTranscriptEvent),
    Composer(ChatComposerEvent),
    Side(ChatSideEvent),
    Work(ChatWorkEvent),
    /// The right button was pressed on something that was said, for a menu of the owner at that place.
    Menu(ChatPart, Rect),
    /// Another tab of the column at the right.
    Tab(usize),
    Starter(usize),
    /// The list of chats was put away and is wanted again.
    ShowList,
    /// Escape, where nothing was left to close.
    Escape,
}

/// The parts, in the order in which the Tab key goes through them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatPane {
    List,
    Title,
    /// The button over what was said, with its list.
    Past,
    Said,
    Composer,
    /// The tabs at the right.
    Tabs,
    Side,
    Work,
}

impl ChatPane {
    const ALL: [Self; 8] = [Self::List, Self::Title, Self::Past, Self::Said, Self::Composer, Self::Tabs, Self::Side, Self::Work];
}

/// Something that is the view's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    ListEdge,
    SideEdge,
    Tab(usize),
    Starter(usize),
}

/// Where everything is for one size. What isn't shown has no place.
#[derive(Clone, Copy, Debug, Default)]
struct Places {
    list: Rect,
    title: Rect,
    said: Rect,
    composer: Rect,
    tabs: Rect,
    /// Below the tabs.
    side: Rect,
    /// The column at the right stands beside the chat, and not in place of it.
    is_beside: bool,
}

/// A window for chats. `P` is what the entries of its menus stand for.
///
/// Its owner fills the parts, which are public, and asks after each [`Action::Changed`] for [`Self::take_events`] and
/// [`Self::take_picked`]. Whoever opens a chat with the keyboard goes on to write in it.
pub struct ChatView<P = ()> {
    pub list: ChatList,
    pub title: ChatTitle,
    pub past: ChatPast,
    pub said: ChatTranscript,
    pub composer: ChatComposer,
    pub side: ChatSide,
    pub work: ChatWork,
    pub start: ChatStart,
    pub words: ChatViewWords,
    /// Whether Escape is said to the owner where nothing is left to close.
    pub takes_escape: bool,
    /// The buttons above the chat, before and behind the one for the column at the right.
    tools: [Vec<Tool>; 2],
    /// What the buttons were made for: whether the list, the column beside the chat and the one in place of it are shown.
    tools_for: Option<[bool; 3]>,
    tabs: Vec<ChatButton>,
    tab: usize,
    /// The tab that shows the cards.
    work_tab: Option<usize>,
    shows_list: bool,
    reveal: f32,
    list_wide: f32,
    side_wide: f32,
    /// In a window too narrow for it the column at the right takes the place of the chat, as long as this holds.
    side_covers: bool,
    drag: Option<(Spot, f32)>,
    /// The last press on a line between two parts.
    edge_click: Option<(f64, Vec2)>,
    menu: Option<InnerMenu<P>>,
    /// The choice of the composer that the menu belongs to.
    menu_of: Option<usize>,
    at: ChatPane,
    under: Option<Spot>,
    pressed: Option<Spot>,
    /// The starter that the keyboard is at.
    starter: Option<usize>,
    places: Cell<Places>,
    /// It has another content than when it was painted last.
    is_new: bool,
    events: Vec<ChatViewEvent>,
    picked: Vec<P>,
}

impl<P: Clone + 'static> Default for ChatView<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P: Clone + 'static> ChatView<P> {
    #[must_use]
    pub fn new() -> Self {
        Self {
            list: ChatList::new(),
            title: ChatTitle::new(),
            past: ChatPast::new(),
            said: ChatTranscript::new(),
            composer: ChatComposer::new(),
            side: ChatSide::new(),
            work: ChatWork::new(),
            start: ChatStart::default(),
            words: ChatViewWords::default(),
            takes_escape: false,
            tools: [Vec::new(), Vec::new()],
            tools_for: None,
            tabs: Vec::new(),
            tab: 0,
            work_tab: None,
            shows_list: true,
            reveal: 1.0,
            list_wide: LIST[1],
            side_wide: SIDE[1],
            side_covers: false,
            drag: None,
            edge_click: None,
            menu: None,
            menu_of: None,
            at: ChatPane::Composer,
            under: None,
            pressed: None,
            starter: None,
            places: Cell::new(Places::default()),
            is_new: true,
            events: Vec::new(),
            picked: Vec::new(),
        }
    }

    /// The buttons above the chat, before and behind the one that shows the column at the right in a narrow window.
    pub fn set_tools(&mut self, before: Vec<Tool>, behind: Vec<Tool>) {
        self.tools = [before, behind];
        self.tools_for = None;
    }

    /// The tabs of the column at the right, the one that is shown, and the one with the cards of [`Self::work`]. The others show
    /// [`Self::side`]. A tab has what is counted in it behind its name.
    pub fn set_tabs(&mut self, tabs: Vec<ChatButton>, shown: usize, with_work: Option<usize>) {
        self.is_new |= shown != self.tab || tabs != self.tabs;
        (self.tabs, self.tab, self.work_tab) = (tabs, shown, with_work);
    }

    pub fn show_list(&mut self, is_shown: bool) {
        self.shows_list = is_shown;
        if !is_shown && self.at == ChatPane::List {
            self.at = ChatPane::Composer;
        }
    }

    /// Shows the column at the right also where it takes the place of the chat.
    pub fn show_side(&mut self) {
        self.is_new |= !self.side_covers;
        self.side_covers = true;
    }

    /// Which part has the keyboard, once the view has it.
    #[must_use]
    pub const fn at(&self) -> ChatPane {
        self.at
    }

    /// Gives a part the keyboard.
    pub fn go_to(&mut self, pane: ChatPane) {
        (self.at, self.is_new) = (pane, true);
        match pane {
            ChatPane::List => self.list.go_to_list(),
            ChatPane::Title => self.title.focus_entered(false),
            ChatPane::Composer => self.composer.focus_entered(false),
            _ => {}
        }
    }

    /// Opens a menu beneath a place, or beside a choice of the composer, which closes it with a second press.
    pub fn open_menu(&mut self, entries: MenuEntries<P>, place: Rect, choice: Option<usize>) {
        self.menu = InnerMenu::open_beside(entries, place);
        self.menu_of = choice.filter(|_| self.menu.is_some());
        self.composer.show_open(self.menu_of);
        self.is_new = true;
    }

    /// The entries of the menu that is open.
    #[must_use]
    pub fn menu(&self) -> Option<&MenuEntries<P>> {
        self.menu.as_ref().map(InnerMenu::entries)
    }

    pub fn close_menu(&mut self) {
        self.is_new |= self.menu.is_some();
        (self.menu, self.menu_of) = (None, None);
        self.composer.show_open(None);
    }

    /// The choice of the composer whose menu is open.
    #[must_use]
    pub const fn menu_of(&self) -> Option<usize> {
        self.menu_of
    }

    /// What the person wanted since this was asked last.
    pub fn take_events(&mut self) -> Vec<ChatViewEvent> {
        std::mem::take(&mut self.events)
    }

    /// The entries of menus that were picked since this was asked last.
    pub fn take_picked(&mut self) -> Vec<P> {
        std::mem::take(&mut self.picked)
    }

    /// Where a part was painted last, `None` while it isn't shown.
    #[must_use]
    pub fn place(&self, pane: ChatPane) -> Option<Rect> {
        Some(self.place_of(pane)).filter(|place| place.width > 0.0 && place.height > 0.0)
    }

    fn place_of(&self, pane: ChatPane) -> Rect {
        let places = self.places.get();
        let has_work = self.work_tab == Some(self.tab);
        match pane {
            ChatPane::List => places.list,
            ChatPane::Title => places.title,
            ChatPane::Past if self.past.is_empty() => Rect::ZERO,
            ChatPane::Past | ChatPane::Said => places.said,
            ChatPane::Composer => places.composer,
            ChatPane::Tabs => places.tabs,
            ChatPane::Side if !has_work => places.side,
            ChatPane::Work if has_work => places.side,
            ChatPane::Side | ChatPane::Work => Rect::ZERO,
        }
    }

    /// The list of chats gives way in a narrow window, but stays wide enough to read a name.
    fn list_wide(&self, bounds: Rect) -> f32 {
        let most = (bounds.width - STAGE).clamp(LIST[0], LIST[2]);
        self.list_wide.min(most) * self.reveal
    }

    /// The column at the right, if there is room for it beside the chat.
    fn side_beside(&self, bounds: Rect) -> Option<f32> {
        let room = bounds.width - self.list_wide(bounds) - STAGE;
        (room >= SIDE[0]).then(|| self.side_wide.clamp(SIDE[0], room.min(SIDE[2])))
    }

    fn lay(&self, bounds: Rect) -> Places {
        let list = Rect::new(bounds.x, bounds.y, self.list_wide(bounds), bounds.height);
        let beside = self.side_beside(bounds);
        let right = bounds.right() - beside.unwrap_or(0.0);
        let stage = Rect::new(list.right(), bounds.y, (right - list.right()).max(0.0), bounds.height);
        let title = Rect { height: ChatTitle::HIGH, ..stage };
        let below = Rect::new(stage.x, title.bottom(), stage.width, (stage.height - title.height).max(0.0));
        let column = match beside {
            Some(wide) => Rect::new(right, bounds.y, wide, bounds.height),
            None if self.side_covers => below,
            None => Rect::ZERO,
        };
        let [tabs, side] = [
            Rect { height: height::HEAD.min(column.height), ..column },
            Rect::new(column.x, column.y + height::HEAD, column.width, (column.height - height::HEAD).max(0.0)),
        ];
        // Half of a list can't be read, so it is only there once it is nearly as wide as it gets.
        let list = if self.reveal > 0.5 { list } else { Rect::ZERO };
        let mut places = Places { list, title, tabs, side, is_beside: beside.is_some(), ..Places::default() };
        if column.is_empty() || beside.is_some() {
            let wide = (below.width - space::EDGE * 2.0).clamp(0.0, COLUMN);
            let x = (below.center().x - wide * 0.5).round();
            let high = self.composer.high(wide, below.height);
            places.composer = Rect::new(x, below.bottom() - space::EDGE - high, wide, high);
            let room = places.composer.y - space::INNER - below.y;
            places.said = Rect { height: room.max(0.0), ..below };
        }
        places
    }

    fn is_empty(&self) -> bool {
        self.said.entries().is_empty() && self.said.questions().is_empty()
    }

    /// The title, the words and the starters of a chat in which nobody has said anything.
    fn start_places(&self, font: &Font, area: Rect) -> (Rect, Vec<String>, Vec<Rect>) {
        let wide = (area.width - space::APART * 2.0).clamp(0.0, CARD);
        let says = parts::wrap(font, &self.start.says, text::NAME, wide);
        let many = self.start.starters.len() as f32;
        let high = height::HEAD + says.len() as f32 * SAID + space::APART + many * (height::HEAD + space::INNER);
        let x = (area.center().x - wide * 0.5).round();
        let y = (area.y + ((area.height - high) * 0.4).max(space::EDGE)).round();
        let title = Rect::new(x, y, wide, height::HEAD);
        let first = title.bottom() + says.len() as f32 * SAID + space::APART;
        let row = |at: usize| Rect::new(x, first + at as f32 * (height::HEAD + space::INNER), wide, height::HEAD);
        // A window that is too low shows as many as there is room for.
        let rows = (0..self.start.starters.len()).map(row).filter(|row| row.bottom() <= area.bottom()).collect();
        (title, says, rows)
    }

    fn tab_places(&self, font: &Font, area: Rect) -> Vec<Rect> {
        let mut x = area.x + space::EDGE;
        let place = |tab: &ChatButton| {
            let behind = if tab.tip.is_empty() { 0.0 } else { font.measure(&tab.tip, text::NAME).x + space::TIGHT };
            let place = Rect::new(x, area.y, parts::tab_width(&tab.name) + behind, area.height);
            x = place.right() + space::STEP;
            place
        };
        self.tabs.iter().map(place).collect()
    }

    fn edges(places: &Places, bounds: Rect) -> [(Spot, f32, bool); 2] {
        let has_list = places.list.width >= LIST[0] * 0.5;
        let _ = bounds;
        [(Spot::ListEdge, places.list.right(), has_list), (Spot::SideEdge, places.side.x, places.is_beside)]
    }

    /// What of the view's own is at a point.
    fn spot_at(&self, font: &Font, bounds: Rect, point: Vec2) -> Option<Spot> {
        let places = self.places.get();
        // Between two parts the pointer finds the line easily.
        let grip = |x: f32| Rect::new(x - space::TIGHT, bounds.y, space::INNER, bounds.height);
        let edge = Self::edges(&places, bounds).into_iter().find(|(_, x, is_there)| *is_there && grip(*x).contains(point));
        if let Some((edge, ..)) = edge {
            return Some(edge);
        }
        if places.tabs.contains(point) {
            return self.tab_places(font, places.tabs).iter().position(|place| place.contains(point)).map(Spot::Tab);
        }
        if places.said.contains(point) && self.is_empty() {
            let (.., rows) = self.start_places(font, places.said);
            return rows.iter().position(|place| place.contains(point)).map(Spot::Starter);
        }
        None
    }

    fn pane_at(&self, font: &Font, bounds: Rect, point: Vec2) -> Option<ChatPane> {
        // The list of names lies on what was said.
        if self.composer.overlay_bounds(self.places.get().composer, bounds).is_some_and(|area| area.contains(point)) {
            return Some(ChatPane::Composer);
        }
        if matches!(self.spot_at(font, bounds, point), Some(Spot::ListEdge | Spot::SideEdge)) {
            return None;
        }
        if self.past.covers(point) {
            return Some(ChatPane::Past);
        }
        // The edge that makes the composer higher stands a little above it.
        let composer = self.place_of(ChatPane::Composer);
        let with_edge = Rect::new(composer.x, composer.y - space::TIGHT, composer.width, composer.height + space::TIGHT);
        if with_edge.contains(point) {
            return Some(ChatPane::Composer);
        }
        ChatPane::ALL.into_iter().find(|pane| *pane != ChatPane::Past && self.place_of(*pane).contains(point))
    }

    fn part(&self, pane: ChatPane) -> Option<&dyn Widget> {
        Some(match pane {
            ChatPane::List => &self.list,
            ChatPane::Title => &self.title,
            ChatPane::Past => &self.past,
            ChatPane::Said if self.is_empty() => return None,
            ChatPane::Said => &self.said,
            ChatPane::Composer => &self.composer,
            ChatPane::Side => &self.side,
            ChatPane::Work => &self.work,
            ChatPane::Tabs => return None,
        })
    }

    /// Runs a part as a widget of its own and does what it says then. `true` when it took the event.
    fn run(&mut self, pane: ChatPane, ctx: &mut EventCtx, by_key: bool, run: impl FnOnce(&mut dyn Widget, &mut EventCtx)) -> bool {
        let (area, holds) = (self.place_of(pane), self.at == pane);
        let (_, is_taken) = match pane {
            ChatPane::List => host(&mut self.list, area, holds, ctx, |part, ctx| run(part, ctx)),
            ChatPane::Title => host(&mut self.title, area, holds, ctx, |part, ctx| run(part, ctx)),
            ChatPane::Past => host(&mut self.past, area, holds, ctx, |part, ctx| run(part, ctx)),
            ChatPane::Said if self.is_empty() => return false,
            ChatPane::Said => host(&mut self.said, area, holds, ctx, |part, ctx| run(part, ctx)),
            ChatPane::Composer => host(&mut self.composer, area, holds, ctx, |part, ctx| run(part, ctx)),
            ChatPane::Side => host(&mut self.side, area, holds, ctx, |part, ctx| run(part, ctx)),
            ChatPane::Work => host(&mut self.work, area, holds, ctx, |part, ctx| run(part, ctx)),
            ChatPane::Tabs => return false,
        };
        self.hear(&ctx.font, by_key);
        is_taken
    }

    /// Does what the person wants in the parts, as far as it is the view's own, and keeps the rest for the owner.
    fn hear(&mut self, font: &Font, by_key: bool) {
        for event in self.list.take_events() {
            if event == ChatListEvent::New || by_key && matches!(event, ChatListEvent::Open(_)) {
                self.go_to(ChatPane::Composer);
            }
            self.events.push(ChatViewEvent::List(event));
        }
        for event in self.title.take_events() {
            match event {
                ChatTitleEvent::Tool(id) if id == SHOW_LIST => self.events.push(ChatViewEvent::ShowList),
                ChatTitleEvent::Tool(id) if id == SHOW_SIDE => self.side_covers = !self.side_covers,
                ChatTitleEvent::Tool(id) => {
                    let place = self.title.tool_place(font, self.place_of(ChatPane::Title), &id);
                    self.events.push(ChatViewEvent::Tool(id, place.unwrap_or_default()));
                }
                ChatTitleEvent::Above(chat) => self.events.push(ChatViewEvent::Above(chat)),
            }
        }
        for event in self.composer.take_events() {
            match event {
                // A second press closes the menu of a choice.
                ChatComposerEvent::Choose(at, _) if self.menu_of == Some(at) => self.close_menu(),
                event => {
                    if matches!(event, ChatComposerEvent::Send { .. }) {
                        self.said.go_to_end();
                    }
                    self.events.push(ChatViewEvent::Composer(event));
                }
            }
        }
        self.events.extend(self.past.take_events().into_iter().map(ChatViewEvent::Past));
        self.events.extend(self.said.take_events().into_iter().map(ChatViewEvent::Said));
        self.events.extend(self.side.take_events().into_iter().map(ChatViewEvent::Side));
        self.events.extend(self.work.take_events().into_iter().map(ChatViewEvent::Work));
    }

    /// The buttons above the chat. Those that show a part are there while it isn't.
    fn lay_tools(&mut self, bounds: Rect) {
        let key = [self.shows_list, self.side_beside(bounds).is_some(), self.side_covers];
        if self.tools_for == Some(key) {
            return;
        }
        self.tools_for = Some(key);
        let button = |id: &str, icon: Icon, tip: &str| Tool::new(id, "").with_icon(Some(icon)).with_tip(tip);
        let before = if self.shows_list { Vec::new() } else { vec![button(SHOW_LIST, Icon::LIST, &self.words.show_list)] };
        let [mut behind, last] = self.tools.clone();
        if !key[1] && !self.tabs.is_empty() {
            behind.push(button(SHOW_SIDE, Icon::SPLIT, &self.words.show_side).chosen(self.side_covers));
        }
        behind.extend(last);
        self.title.set_tools(before, behind);
    }

    /// Goes to the next part of the view, or to the one before. `false` at its ends, where the next widget follows.
    fn step(&mut self, back: bool) -> bool {
        let is_there = |pane: &ChatPane| {
            let has_place = self.place(*pane).is_some();
            has_place && match pane {
                ChatPane::Said => !self.is_empty() || !self.start.starters.is_empty(),
                ChatPane::Tabs => !self.tabs.is_empty(),
                pane => self.part(*pane).is_some_and(Widget::focusable),
            }
        };
        let mut all: Vec<ChatPane> = ChatPane::ALL.into_iter().filter(is_there).collect();
        if back {
            all.reverse();
        }
        let at = all.iter().position(|pane| *pane == self.at);
        let Some(next) = all.get(at.map_or(0, |at| at + 1)).copied() else { return false };
        self.at = next;
        self.starter = None;
        match next {
            ChatPane::List => self.list.go_to_list(),
            ChatPane::Title => self.title.focus_entered(back),
            ChatPane::Composer => self.composer.focus_entered(back),
            ChatPane::Said => self.starter = self.is_empty().then_some(0),
            _ => {}
        }
        true
    }

    /// Whether Enter answers the question at the end of the chat.
    fn answers(&self) -> bool {
        let is_writing = self.at == ChatPane::Composer && self.composer.is_writing();
        is_writing && self.composer.text().is_empty() && !self.said.questions().is_empty()
    }

    fn key(&mut self, ctx: &mut EventCtx, key: Key, event: &Event) -> bool {
        let (shift, primary) = (event.modifiers.shift, event.modifiers.primary());
        if self.answers() && !primary {
            // A question is answered from the keyboard as long as nothing is written.
            match key {
                Key::Tab => return self.said.step_answer(shift),
                Key::Enter | Key::KeypadEnter => {
                    self.said.give_answer();
                    self.hear(&ctx.font, true);
                    return true;
                }
                _ => {}
            }
        }
        if self.place(self.at).is_none() {
            // It was put away, and the keyboard goes back to where one writes.
            self.go_to(ChatPane::Composer);
        }
        let step = match key {
            Key::Left | Key::Up => -1,
            Key::Right | Key::Down => 1,
            _ => 0,
        };
        let presses = matches!(key, Key::Enter | Key::KeypadEnter | Key::Space);
        match self.at {
            ChatPane::Tabs if step != 0 => {
                let next = self.tab.checked_add_signed(step).filter(|tab| *tab < self.tabs.len());
                self.events.extend(next.map(ChatViewEvent::Tab));
                return true;
            }
            ChatPane::Said if self.is_empty() && step != 0 => {
                let next = self.starter.map_or(Some(0), |at| at.checked_add_signed(step));
                self.starter = next.filter(|at| *at < self.start.starters.len()).or(self.starter);
                return true;
            }
            ChatPane::Said if self.is_empty() && presses => {
                self.events.extend(self.starter.map(ChatViewEvent::Starter));
                return true;
            }
            _ => {}
        }
        if self.run(self.at, ctx, true, |part, ctx| part.event(ctx, event)) {
            return true;
        }
        match key {
            Key::Tab if !primary => self.step(shift),
            Key::Escape if self.past.is_open() => {
                self.past.show(false);
                true
            }
            Key::Escape if self.list.is_searching() => {
                self.list.end_search();
                self.events.push(ChatViewEvent::List(ChatListEvent::Search(String::new())));
                true
            }
            // From the other parts the keyboard goes back to where one writes.
            Key::Escape if self.at != ChatPane::Composer => {
                self.go_to(ChatPane::Composer);
                true
            }
            Key::Escape if self.takes_escape => {
                self.events.push(ChatViewEvent::Escape);
                true
            }
            _ => false,
        }
    }

    /// Gives the open menu an event. `true` when that is all that is to be done with it.
    fn menu_event(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let Some(menu) = &mut self.menu else { return false };
        let answer = menu.event(ctx, event);
        match answer {
            MenuAnswer::Open => return true,
            MenuAnswer::Picked(pick) => self.picked.push(pick),
            MenuAnswer::Closed => {}
            MenuAnswer::Passed => {
                self.close_menu();
                ctx.redraw();
                return false;
            }
        }
        self.close_menu();
        ctx.redraw();
        true
    }

    /// A press on something that is the view's own.
    fn press(&mut self, ctx: &mut EventCtx, spot: Spot, time: f64, point: Vec2) {
        let (Spot::ListEdge | Spot::SideEdge) = spot else {
            self.pressed = Some(spot);
            ctx.capture();
            return;
        };
        let is_second = self.edge_click.take().is_some_and(|(before, at)| {
            (0.0..=DOUBLE_CLICK).contains(&(time - before)) && at.distance_squared(point) <= 16.0
        });
        let is_list = spot == Spot::ListEdge;
        if is_second {
            if is_list { self.list_wide = LIST[1] } else { self.side_wide = SIDE[1] }
            return;
        }
        self.edge_click = Some((time, point));
        let grab = if is_list {
            point.x - ctx.bounds.x - self.list_wide(ctx.bounds)
        } else {
            ctx.bounds.right() - self.side_beside(ctx.bounds).unwrap_or(0.0) - point.x
        };
        self.drag = Some((spot, grab));
        ctx.capture();
    }

    fn drag_to(&mut self, ctx: &EventCtx, spot: Spot, grab: f32, point: Vec2) {
        if self.edge_click.is_some_and(|(_, from)| from.distance_squared(point) > 16.0) {
            self.edge_click = None;
        }
        if spot == Spot::ListEdge {
            let most = (ctx.bounds.width - STAGE).clamp(LIST[0], LIST[2]);
            self.list_wide = (point.x - ctx.bounds.x - grab).clamp(LIST[0], most);
        } else {
            self.side_wide = (ctx.bounds.right() - point.x - grab).clamp(SIDE[0], SIDE[2]);
        }
    }

    fn pointer(&mut self, ctx: &mut EventCtx, event: &Event, phase: Phase, button: MouseButton, point: Vec2) {
        if let Some((spot, grab)) = self.drag {
            if matches!(phase, Phase::Up | Phase::Cancel) {
                self.drag = None;
                ctx.release();
            } else {
                self.drag_to(ctx, spot, grab, point);
                ctx.request_smooth();
            }
            ctx.consume();
            ctx.redraw();
            return;
        }
        match phase {
            Phase::Down => {
                let own = self.spot_at(&ctx.font, ctx.bounds, point);
                let pane = self.pane_at(&ctx.font, ctx.bounds, point);
                ctx.focus();
                if let Some(pane) = pane.filter(|_| button != MouseButton::Middle) {
                    // What was said has nothing to write in, so a press there keeps the keyboard at the composer.
                    self.at = if pane == ChatPane::Said || pane == ChatPane::Title { ChatPane::Composer } else { pane };
                }
                if let Some(spot) = own.filter(|_| button == MouseButton::Left) {
                    self.press(ctx, spot, event.time, point);
                    ctx.consume();
                } else if let Some(pane) = pane {
                    if pane != ChatPane::Past {
                        self.past.show(false);
                    }
                    let asked = if button == MouseButton::Right && pane == ChatPane::Said { self.said.part_at(self.place_of(pane), point) } else { None };
                    self.events.extend(asked.map(|part| ChatViewEvent::Menu(part, Rect::new(point.x, point.y, 0.0, 0.0))));
                    let is_taken = self.run(pane, ctx, false, |part, ctx| part.event(ctx, event)) || asked.is_some();
                    // The middle button scrolls where it does nothing else.
                    if button == MouseButton::Left || is_taken {
                        ctx.consume();
                    }
                }
                ctx.redraw();
            }
            Phase::Up | Phase::Cancel => {
                if let Some(pressed) = self.pressed.take() {
                    ctx.release();
                    ctx.consume();
                    ctx.redraw();
                    if phase == Phase::Up && self.spot_at(&ctx.font, ctx.bounds, point) == Some(pressed) {
                        match pressed {
                            Spot::Tab(at) => self.events.push(ChatViewEvent::Tab(at)),
                            Spot::Starter(at) => self.events.push(ChatViewEvent::Starter(at)),
                            Spot::ListEdge | Spot::SideEdge => {}
                        }
                    }
                    return;
                }
                self.run_all(ctx, event);
            }
            _ => {
                let under = self.spot_at(&ctx.font, ctx.bounds, point);
                if under != self.under {
                    self.under = under;
                    ctx.redraw();
                }
                self.run_all(ctx, event);
            }
        }
    }

    fn run_all(&mut self, ctx: &mut EventCtx, event: &Event) {
        for pane in ChatPane::ALL {
            if self.place(pane).is_some() || matches!(event.event, InputEvent::Focus(_)) {
                self.run(pane, ctx, false, |part, ctx| part.event(ctx, event));
            }
        }
    }

    fn state(&self, spot: Spot) -> State {
        match (self.under == Some(spot), self.pressed == Some(spot)) {
            (true, true) => State::Pressed,
            (true, false) => State::Over,
            _ => State::Rest,
        }
    }

    fn paint_start(&self, ctx: &mut Paint<'_>, area: Rect) {
        let (t, font) = (*ctx.theme, ctx.font.clone());
        let has_keys = ctx.focus_visible() && self.at == ChatPane::Said;
        let c = &mut *ctx.canvas;
        let (title, says, rows) = self.start_places(&font, area);
        parts::word_in_middle(c, parts::bold(), title.translate(Vec2::new(0.0, -space::INNER)), &self.start.title, text::PAGE, t.ink());
        for (at, said) in says.iter().enumerate() {
            let row = Rect::new(title.x, title.bottom() + at as f32 * SAID, title.width, SAID);
            parts::word_in_middle(c, &font, row, said, text::NAME, t.quiet());
        }
        for (at, (row, (sign, name))) in rows.into_iter().zip(&self.start.starters).enumerate() {
            let ground = if self.state(Spot::Starter(at)) == State::Rest { t.card() } else { t.filled() };
            let round = t.radius(corner::BUTTON);
            parts::lifted(c, &t, row, round, ground, Elevation::Flat);
            let place = Rect::new(row.x + space::EDGE, row.y, icon::USUAL, row.height);
            parts::sign(c, place, *sign, icon::USUAL, t.quiet());
            let x = place.right() + space::GAP;
            let words = Rect::new(x, row.y, (row.right() - x - space::EDGE).max(0.0), row.height);
            parts::word(c, &font, words, name, text::NAME, t.ink());
            if has_keys && self.starter == Some(at) {
                parts::ring(c, &t, row, round);
            }
        }
    }

    fn paint_tabs(&self, ctx: &mut Paint<'_>, area: Rect) {
        let (t, font) = (*ctx.theme, ctx.font.clone());
        let has_keys = ctx.focus_visible() && self.at == ChatPane::Tabs;
        let c = &mut *ctx.canvas;
        parts::rule(c, &t, area.x, area.bottom() - line::THIN, area.width);
        for (at, (place, tab)) in self.tab_places(&font, area).into_iter().zip(&self.tabs).enumerate() {
            let (is_it, state) = (at == self.tab, self.state(Spot::Tab(at)));
            // The count belongs to the tab, but only the name is bold.
            parts::tab(c, &font, &t, place, "", is_it, true, state);
            let ink = if is_it || state != State::Rest { t.ink() } else { t.quiet() };
            let end = parts::word(c, if is_it { parts::bold() } else { &font }, place, &tab.name, text::NAME, ink);
            let x = end + space::TIGHT;
            let rest = Rect::new(x, place.y, (place.right() - x + line::THIN).max(0.0), place.height);
            parts::word(c, &font, rest, &tab.tip, text::NAME, t.quiet());
            if has_keys && is_it {
                parts::ring(c, &t, place.expand(space::TIGHT).intersection(area).unwrap_or(place), t.radius(corner::FIELD));
            }
        }
    }
}

impl<P: Clone + 'static> Widget for ChatView<P> {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        self.places.set(self.lay(bounds));
        let mut inside = Vec::new();
        for pane in ChatPane::ALL {
            let Some(area) = self.place(pane) else { continue };
            match pane {
                ChatPane::Tabs => {
                    let places = self.tab_places(&Font::ui(), area);
                    let tab = |(at, (place, tab)): (usize, (Rect, &ChatButton))| {
                        let node = AccessNode::new(Role::Tab, &*tab.name, place).describing(&*tab.tip);
                        node.selected(at == self.tab).placed(at, self.tabs.len())
                    };
                    let tabs = places.into_iter().zip(&self.tabs).enumerate().map(tab);
                    inside.push(AccessNode::new(Role::TabList, &*self.words.show_side, area).with_children(tabs));
                }
                ChatPane::Said if self.is_empty() => {
                    let (title, says, rows) = self.start_places(&Font::ui(), area);
                    inside.push(AccessNode::new(Role::Heading, &*self.start.title, title).describing(says.join(" ")));
                    let starters = rows.into_iter().zip(&self.start.starters);
                    inside.extend(starters.map(|(row, (_, name))| AccessNode::new(Role::Button, &**name, row)));
                }
                pane => inside.extend(self.part(pane).and_then(|part| said_by(part, area, ""))),
            }
        }
        Some(AccessNode::new(Role::Group, "", bounds).with_children(inside))
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x.max(640.0), available.y.max(360.0))
    }

    fn focusable(&self) -> bool {
        true
    }

    /// It goes from part to part, and between the answers of a question.
    fn wants_tab(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        self.at != ChatPane::List || self.list.is_typing()
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn theme_changed(&mut self, theme: &Theme) {
        let parts: [&mut dyn Widget; 7] = [&mut self.list, &mut self.title, &mut self.past, &mut self.said, &mut self.composer, &mut self.side, &mut self.work];
        parts.into_iter().for_each(|part| part.theme_changed(theme));
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        let parts: [&mut dyn Widget; 7] = [&mut self.list, &mut self.title, &mut self.past, &mut self.said, &mut self.composer, &mut self.side, &mut self.work];
        parts.into_iter().for_each(|part| part.scale_changed(ui_scale, display_scale));
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        let pane = self.pane_at(&Font::ui(), bounds, point).filter(|_| self.menu.is_none());
        pane.map_or((false, false), |pane| self.part(pane).map_or((false, false), |part| part.can_autoscroll_at(self.place_of(pane), point)))
    }

    fn autoscroll_at(&mut self, bounds: Rect, anchor: Vec2, delta_px: Vec2) -> bool {
        let Some(pane) = self.pane_at(&Font::ui(), bounds, anchor) else { return false };
        let area = self.place_of(pane);
        match pane {
            ChatPane::List => self.list.autoscroll_at(area, anchor, delta_px),
            ChatPane::Said => self.said.autoscroll_at(area, anchor, delta_px),
            ChatPane::Side => self.side.autoscroll_at(area, anchor, delta_px),
            ChatPane::Work => self.work.autoscroll_at(area, anchor, delta_px),
            _ => false,
        }
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if self.drag.is_some() {
            return Some(Cursor::ResizeHorizontal);
        }
        if !bounds.contains(point) {
            return None;
        }
        match self.spot_at(&Font::ui(), bounds, point) {
            Some(Spot::ListEdge | Spot::SideEdge) => return Some(Cursor::ResizeHorizontal),
            Some(_) => return Some(Cursor::Pointer),
            None => {}
        }
        let pane = self.pane_at(&Font::ui(), bounds, point)?;
        self.part(pane)?.cursor(self.place_of(pane), point)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        if self.drag.is_some() || self.menu.is_some() {
            return None;
        }
        if let Some(Spot::ListEdge | Spot::SideEdge) = self.spot_at(&Font::ui(), bounds, point) {
            return Some(self.words.edge.clone());
        }
        let pane = self.pane_at(&Font::ui(), bounds, point)?;
        self.part(pane)?.tooltip_at(self.place_of(pane), point)
    }

    /// The menu of the composer. For the other parts the owner opens one with [`Self::open_menu`].
    fn context_menu_at(&self, bounds: Rect, point: Vec2) -> Vec<ContextMenuEntry> {
        match self.pane_at(&Font::ui(), bounds, point) {
            Some(ChatPane::Composer) if self.menu.is_none() => self.composer.context_menu_at(self.place_of(ChatPane::Composer), point),
            _ => Vec::new(),
        }
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        self.at = ChatPane::Composer;
        let mut is_done = false;
        self.run(ChatPane::Composer, ctx, false, |part, ctx| is_done = part.on_context_menu_action(id, ctx));
        is_done
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let goal = f32::from(self.shows_list);
        if self.reveal != goal {
            let speed = crate::Appearance::motion_speed();
            let share = if speed > 0.0 { 1.0 - (-REVEAL * dt.max(0.0) * speed).exp() } else { 1.0 };
            self.reveal += (goal - self.reveal) * share;
            if (goal - self.reveal).abs() <= 0.012 {
                self.reveal = goal;
            }
            ctx.redraw();
            ctx.request_smooth();
        }
        self.lay_tools(ctx.bounds);
        self.places.set(self.lay(ctx.bounds));
        let answers = self.answers();
        self.said.set_answered(answers && ctx.focused);
        if let Some(menu) = &mut self.menu {
            menu.tick(ctx, dt);
        }
        for pane in ChatPane::ALL {
            if self.place(pane).is_some() {
                self.run(pane, ctx, false, |part, ctx| part.tick(ctx, dt));
            }
        }
        if !self.events.is_empty() {
            ctx.emit(Action::Changed);
        }
        if std::mem::take(&mut self.is_new) {
            ctx.redraw();
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.places.set(self.lay(ctx.bounds));
        if !self.menu_event(ctx, event) {
            match &event.event {
                InputEvent::MouseMotion(point) => self.pointer(ctx, event, Phase::Move, MouseButton::Left, *point),
                InputEvent::Pointer(pointer) => self.pointer(ctx, event, pointer.phase, pointer.button, pointer.position),
                InputEvent::Scroll(_) => {
                    if let Some(pane) = self.pane_at(&ctx.font, ctx.bounds, event.mouse) {
                        self.run(pane, ctx, false, |part, ctx| part.event(ctx, event));
                    }
                }
                InputEvent::Focus(has_keyboard) => {
                    if !has_keyboard {
                        (self.pressed, self.under) = (None, None);
                        if self.drag.take().is_some() {
                            ctx.release();
                        }
                    }
                    self.run_all(ctx, event);
                    ctx.redraw();
                }
                InputEvent::Key { key, down: true, .. } if ctx.focused => {
                    if self.key(ctx, *key, event) {
                        ctx.consume();
                        ctx.redraw();
                    }
                }
                InputEvent::Text(_) | InputEvent::Paste(_) | InputEvent::Composition { .. } if ctx.focused => {
                    let has_field = match self.at {
                        ChatPane::List => self.list.is_typing(),
                        ChatPane::Past => self.past.is_writing(),
                        _ => false,
                    };
                    if !has_field {
                        // What is typed beside a list is meant for the chat.
                        self.at = ChatPane::Composer;
                    }
                    self.run(self.at, ctx, true, |part, ctx| part.event(ctx, event));
                }
                _ => {}
            }
        }
        let answers = self.answers();
        self.said.set_answered(answers && ctx.focused);
        if !self.events.is_empty() || !self.picked.is_empty() {
            ctx.emit(Action::Changed);
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (bounds, t) = (ctx.bounds, *ctx.theme);
        let places = self.lay(bounds);
        self.places.set(places);
        ctx.canvas.fill_rect(bounds, t.background);
        for ground in [places.list, places.tabs, places.side] {
            ctx.canvas.fill_rect(ground, t.panel());
        }
        let is_free = self.menu.is_none() && self.drag.is_none();
        for pane in ChatPane::ALL {
            let Some(area) = self.place(pane) else { continue };
            match pane {
                ChatPane::Tabs => self.paint_tabs(ctx, area),
                ChatPane::Said if self.is_empty() => self.paint_start(ctx, area),
                ChatPane::Past => {}
                pane => {
                    let (focused, hovered) = (ctx.focused && self.at == pane, ctx.hovered && is_free);
                    if let Some(part) = self.part(pane) {
                        part.paint(&mut Paint { canvas: &mut *ctx.canvas, bounds: area, focused, hovered, ..*ctx });
                    }
                }
            }
        }
        if let Some(area) = self.place(ChatPane::Past) {
            let (focused, hovered) = (ctx.focused && self.at == ChatPane::Past, ctx.hovered && is_free);
            self.past.paint(&mut Paint { canvas: &mut *ctx.canvas, bounds: area, focused, hovered, ..*ctx });
        }
        // What is over the lines between the parts would hide them, so they come after the parts.
        for (edge, x, is_there) in Self::edges(&places, bounds) {
            if is_there {
                let is_lit = self.under == Some(edge) || self.drag.is_some_and(|(drag, _)| drag == edge);
                let gap = Rect::new(x - line::THIN, bounds.y, line::MARK, bounds.height);
                parts::split_line(ctx.canvas, &t, gap, SplitAxis::Horizontal, is_lit);
            }
        }
    }

    fn overlay_bounds(&self, _bounds: Rect, viewport: Rect) -> Option<Rect> {
        match &self.menu {
            Some(menu) => menu.bounds(viewport),
            None => self.composer.overlay_bounds(self.place(ChatPane::Composer)?, viewport),
        }
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        match (&self.menu, self.place(ChatPane::Composer)) {
            (Some(menu), _) => menu.paint(ctx),
            (None, Some(area)) => self.composer.paint_overlay(&mut Paint { canvas: &mut *ctx.canvas, bounds: area, ..*ctx }),
            _ => {}
        }
    }
}

//! The list of chats: groups that fold, two rows for each chat, the chats that belong to another one below it, and a field to
//! search in.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::{host, said_by};
use crate::accessibility::{AccessNode, Role};
use crate::controls::{TextBox, Tool, Toolbar};
use crate::lists::{LineList, LinePart, LineSign, LineTool, ListLine, Taken};
use crate::look::{Icon, height, icon, parts, space};
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};

/// How high the head of a group is.
const HEAD: f32 = 36.0;
/// How high a chat of its own is, and one that belongs to another.
const ROW: [f32; 2] = [48.0, 44.0];
/// How high the line is that stands for the chats below it.
const SUMMARY: f32 = 28.0;
/// The arrow of that line stands a little further in than the dot of its chat.
const SUMMARY_IN: f32 = space::TIGHT;

/// A part of the list, such as the chats of today.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatGroup {
    pub name: String,
    /// The color of the name. `Neutral` is the ink of the names.
    pub tone: Tone,
    /// It is folded until the person opens it.
    pub starts_closed: bool,
}

/// The line that stands for the chats that belong to another one, such as `3 agents, 1 needs you`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatSummary {
    pub name: String,
    /// Behind the name, for what the person should see even if the line is folded.
    pub note: String,
    pub tone: Tone,
    /// At the right while the line is folded, for what the chats would say if they were shown.
    pub more: String,
}

/// A chat in the list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatRow {
    pub id: u64,
    /// The chat that it belongs to, which has to stand somewhere before it. It is always shown below that one.
    pub of: Option<u64>,
    /// Which of the groups it is in. It doesn't matter for one that belongs to another.
    pub group: usize,
    pub name: String,
    /// The second row, for what it does or did.
    pub says: String,
    /// At the right, such as when it was.
    pub when: String,
    /// How it stands, as a dot in a color that is filled or only a ring.
    pub dot: (Tone, bool),
    /// Nobody has looked at it since something was said there.
    pub is_new: bool,
    /// Something goes on in it, so that the chat it belongs to is open.
    pub is_busy: bool,
    /// What stands for the chats that belong to it.
    pub holds: ChatSummary,
    /// What is said of it while the pointer rests on it.
    pub tip: String,
}

/// The words of the list, which its owner has in the language of the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatWords {
    pub title: String,
    pub new_chat: String,
    pub search: String,
    /// In the empty field to search in.
    pub search_in: String,
    pub close: String,
    /// What the list says without a chat, and when nothing was found.
    pub empty: String,
    pub not_found: String,
    /// In the field for another name.
    pub name: String,
}

impl Default for ChatWords {
    fn default() -> Self {
        Self {
            title: "Chats".to_owned(),
            new_chat: "New Chat".to_owned(),
            search: "Search in All Chats".to_owned(),
            search_in: "Search in all chats".to_owned(),
            close: "Delete Chat".to_owned(),
            empty: "No chat yet".to_owned(),
            not_found: "No chat has that in it".to_owned(),
            name: "Name".to_owned(),
        }
    }
}

/// What the person wants.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatListEvent {
    New,
    /// This chat is to be shown.
    Open(u64),
    Close(u64),
    /// Something else is searched for. The owner hands over the rows that have it.
    Search(String),
    Rename(u64, String),
    /// The person asks for what can be done with these chats, at this place. The owner has the menu.
    Menu(Vec<u64>, Vec2),
}

/// What a line of the list stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Entry {
    Group(usize),
    Chat(u64),
    /// The chats that belong to this one.
    Below(u64),
}

/// The parts of the list that take events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Tools,
    Search,
    List,
}

struct Places {
    head: Rect,
    tools: Rect,
    search: Rect,
    list: Rect,
}

/// The list of chats. It is a tree: a chat can belong to another one, stands below it, and a line between them opens and folds
/// them. That line is open as long as something goes on below it, and what the person chose for it comes before that.
///
/// It is filled with [`Self::set_rows`], and [`Self::take_events`] says what the person wants. [`Action::Changed`] tells that there
/// is something to take.
pub struct ChatList {
    pub words: ChatWords,
    groups: Vec<ChatGroup>,
    rows: Vec<ChatRow>,
    /// The chat that is shown beside the list.
    shown: Option<u64>,
    is_search: bool,
    /// The groups that the person turned from how they start.
    turned: HashSet<usize>,
    /// The chats whose line for those below them the person opened or folded.
    folds: HashMap<u64, bool>,
    list: LineList,
    /// The lines as they were made, in which none is lit.
    lines: Vec<ListLine>,
    entries: Vec<Entry>,
    /// The chats that are chosen together, as long as they are more than one.
    many: HashSet<u64>,
    /// Where the chats begin that Shift takes.
    many_from: Option<u64>,
    /// The lines that are lit in the list.
    lit: Vec<usize>,
    tools: Toolbar,
    search: Option<TextBox>,
    at: Spot,
    held: Option<Spot>,
    /// The chat whose name is typed over.
    renames: Option<u64>,
    /// It has another content than when it was painted last.
    is_new: bool,
    events: Vec<ChatListEvent>,
}

impl Default for ChatList {
    fn default() -> Self {
        Self::new()
    }
}

impl ChatList {
    #[must_use]
    pub fn new() -> Self {
        let words = ChatWords::default();
        let mut rows = LineList::new(&words.empty).with_heads_apart().with_wide_grounds().with_step(icon::ARROW);
        rows.set_several(true);
        let mut list = Self {
            list: rows,
            lines: Vec::new(),
            many: HashSet::new(),
            many_from: None,
            lit: Vec::new(),
            words,
            groups: Vec::new(),
            rows: Vec::new(),
            shown: None,
            is_search: false,
            turned: HashSet::new(),
            folds: HashMap::new(),
            entries: Vec::new(),
            tools: Toolbar::default(),
            search: None,
            at: Spot::List,
            held: None,
            renames: None,
            is_new: true,
            events: Vec::new(),
        };
        list.lay_tools();
        list
    }

    fn lay_tools(&mut self) {
        self.tools.set_tools(vec![
            Tool::new("search", "").with_icon(Some(Icon::SEARCH)).with_tip(&self.words.search),
            Tool::new("new", "").with_icon(Some(Icon::ADD)).with_tip(&self.words.new_chat),
        ]);
    }

    /// The parts of the list from the top down. One without a chat isn't shown.
    pub fn set_groups(&mut self, groups: Vec<ChatGroup>) {
        if groups != self.groups {
            self.groups = groups;
            self.lay();
        }
    }

    /// Takes the chats in their order, and which of them is shown. `is_search` says that they are what was found, which is all
    /// open.
    pub fn set_rows(&mut self, rows: Vec<ChatRow>, shown: Option<u64>, is_search: bool) {
        let is_other = shown != self.shown;
        if !is_other && is_search == self.is_search && rows == self.rows {
            return;
        }
        self.rows = rows;
        self.is_search = is_search;
        self.shown = shown;
        let there: HashSet<u64> = self.rows.iter().map(|row| row.id).collect();
        if !is_search {
            self.folds.retain(|id, _| there.contains(id));
        }
        self.lay();
        if is_other {
            self.show_shown();
        }
    }

    #[must_use]
    pub fn rows(&self) -> &[ChatRow] {
        &self.rows
    }

    /// What the person wanted since this was asked last.
    pub fn take_events(&mut self) -> Vec<ChatListEvent> {
        std::mem::take(&mut self.events)
    }

    /// The chats that are chosen in the list, the ones a menu of the keyboard is for.
    #[must_use]
    pub fn chosen(&self) -> Vec<u64> {
        if self.many.is_empty() {
            return self.list.chosen().and_then(|at| self.chat_at(at)).into_iter().collect();
        }
        let chats = (0..self.entries.len()).filter_map(|at| self.chat_at(at));
        chats.filter(|id| self.many.contains(id)).collect()
    }

    /// Takes a chat along with the ones that are chosen, or leaves it out.
    fn take_along(&mut self, id: u64) {
        if self.many.is_empty() {
            self.many.extend(self.many_from.or(self.shown));
        }
        if !self.many.remove(&id) {
            self.many.insert(id);
        }
        self.many_from = Some(id);
        if self.many.len() < 2 {
            // The one that is left is chosen by itself.
            let last = self.many.drain().next().map(Entry::Chat);
            self.list.mark(self.entries.iter().position(|entry| Some(*entry) == last));
        }
    }

    /// Chooses all chats from where Shift was first held to a line.
    fn take_up_to(&mut self, to: usize) {
        let from = self.many_from.or(self.shown).map(Entry::Chat);
        let from = self.entries.iter().position(|entry| Some(*entry) == from).unwrap_or(to);
        self.many = (from.min(to)..=from.max(to)).filter_map(|at| self.chat_at(at)).collect();
        if self.many.len() < 2 {
            self.many.clear();
        }
    }

    /// Only one chat is chosen again. `false` if it was only one.
    fn leave_many(&mut self) -> bool {
        self.many_from = None;
        !std::mem::take(&mut self.many).is_empty()
    }

    /// Lights the lines of what is chosen, if they aren't.
    fn light(&mut self) {
        // This is asked in every frame.
        if self.many.is_empty() && self.lit == self.list.chosen().as_slice() {
            return;
        }
        let lit: Vec<usize> = if self.many.is_empty() {
            self.list.chosen().into_iter().collect()
        } else {
            (0..self.entries.len()).filter(|at| self.chat_at(*at).is_some_and(|id| self.many.contains(&id))).collect()
        };
        if lit != self.lit {
            self.show_lit(lit, Some);
        }
    }

    fn show_lit(&mut self, lit: Vec<usize>, now: impl FnMut(usize) -> Option<usize>) {
        let mut lines = self.lines.clone();
        for at in &lit {
            if let Some(line) = lines.get_mut(*at) {
                line.is_selected = true;
            }
        }
        self.lit = lit;
        self.list.change_lines(lines, now);
    }

    /// The lines as they stand in the list, for what is drawn or opened beside them.
    #[must_use]
    pub fn lines(&self) -> Vec<Rc<ListLine>> {
        (0..self.entries.len()).map(|at| self.list.line(at)).collect()
    }

    /// Where a line is while the whole list has `bounds`.
    #[must_use]
    pub fn place(&self, bounds: Rect, line: usize) -> Rect {
        self.list.place(self.places(bounds).list, line)
    }

    /// Whether the chats below this one are shown.
    #[must_use]
    pub fn is_open(&self, id: u64) -> bool {
        self.is_search || self.folds.get(&id).copied().unwrap_or_else(|| self.is_needed(id))
    }

    /// Folds or opens the chats below one.
    pub fn fold(&mut self, id: u64, is_open: bool) {
        self.folds.insert(id, is_open);
        self.lay();
    }

    /// Lets the person type another name over the one of a chat.
    pub fn rename(&mut self, id: u64) {
        self.open_to(id);
        let line = self.entries.iter().position(|entry| *entry == Entry::Chat(id));
        let name = self.rows.iter().find(|row| row.id == id).map(|row| row.name.clone());
        if let (Some(line), Some(name)) = (line, name) {
            self.renames = Some(id);
            self.at = Spot::List;
            self.is_new = true;
            self.list.edit(line, LinePart::Name, &name, &self.words.name);
        }
    }

    /// The keyboard goes to the chats.
    pub fn go_to_list(&mut self) {
        self.at = Spot::List;
        if self.list.chosen().is_none() {
            self.list.choose(Some(0));
        }
    }

    /// Opens the field to search in and goes there.
    pub fn go_to_search(&mut self) {
        if self.search.is_none() {
            self.search = Some(TextBox::search(&self.words.search_in));
            self.is_new = true;
        }
        self.at = Spot::Search;
    }

    #[must_use]
    pub const fn is_searching(&self) -> bool {
        self.search.is_some()
    }

    pub fn end_search(&mut self) {
        if self.search.take().is_some_and(|field| !field.text().is_empty()) {
            self.events.push(ChatListEvent::Search(String::new()));
        }
        (self.at, self.is_new) = (Spot::List, true);
    }

    /// Whether somebody types in it, so that what is typed isn't for something else.
    #[must_use]
    pub fn is_typing(&self) -> bool {
        self.at == Spot::Search && self.search.is_some() || self.list.is_editing()
    }

    fn row(&self, id: u64) -> Option<&ChatRow> {
        self.rows.iter().find(|row| row.id == id)
    }

    fn chat_at(&self, line: usize) -> Option<u64> {
        match self.entries.get(line) {
            Some(Entry::Chat(id)) => Some(*id),
            _ => None,
        }
    }

    /// The chats that belong to one, directly or through others.
    fn belongs(&self, id: u64, to: u64) -> bool {
        let mut of = self.row(id).and_then(|row| row.of);
        // A chain that is longer than the list goes round in it.
        for _ in 0..self.rows.len() {
            match of {
                Some(above) if above == to => return true,
                Some(above) => of = self.row(above).and_then(|row| row.of),
                None => return false,
            }
        }
        false
    }

    /// Whether the chats below one are open by themselves: something goes on there, or one of them is shown.
    fn is_needed(&self, id: u64) -> bool {
        let is_busy = self.rows.iter().any(|row| row.is_busy && self.belongs(row.id, id));
        is_busy || self.shown.is_some_and(|shown| self.belongs(shown, id))
    }

    fn is_group_open(&self, group: usize) -> bool {
        let starts_open = self.groups.get(group).is_none_or(|group| !group.starts_closed);
        self.is_search || starts_open != self.turned.contains(&group)
    }

    /// Opens everything above a chat.
    fn open_to(&mut self, id: u64) {
        let mut at = id;
        for _ in 0..self.rows.len() {
            let Some(row) = self.row(at) else { break };
            let (of, group) = (row.of, row.group);
            if let Some(above) = of {
                if !self.is_open(above) {
                    self.folds.insert(above, true);
                }
                at = above;
                continue;
            }
            if !self.is_group_open(group) && !self.turned.remove(&group) {
                self.turned.insert(group);
            }
            break;
        }
        self.lay();
    }

    /// Makes the lines from the rows.
    fn lay(&mut self) {
        // Whoever has a list of many hands over all of it with each change, so who belongs to whom is looked up only once.
        let mut below: HashMap<u64, Vec<usize>> = HashMap::new();
        for (at, row) in self.rows.iter().enumerate() {
            if let Some(of) = row.of {
                below.entry(of).or_default().push(at);
            }
        }
        let mut lines = Vec::new();
        let mut entries = Vec::new();
        for (group, about) in self.groups.iter().enumerate() {
            let is_in = |row: &&ChatRow| row.of.is_none() && row.group == group;
            let many = self.rows.iter().filter(is_in).count();
            if many == 0 {
                continue;
            }
            let is_open = self.is_group_open(group);
            entries.push(Entry::Group(group));
            lines.push(ListLine {
                name: about.name.clone(),
                tone: Some(about.tone).filter(|tone| *tone != Tone::Neutral),
                says: vec![(many.to_string(), Tone::Neutral)],
                opens: Some(is_open),
                is_head: true,
                high: Some(HEAD),
                ..ListLine::default()
            });
            if is_open {
                for row in self.rows.iter().filter(is_in) {
                    self.lay_row(row, 0, &below, &mut lines, &mut entries);
                }
            }
        }
        let before = std::mem::replace(&mut self.entries, entries);
        let now: HashMap<Entry, usize> = self.entries.iter().enumerate().map(|(at, entry)| (*entry, at)).collect();
        self.list.set_empty(if self.is_search { &self.words.not_found } else { &self.words.empty });
        self.many.retain(|id| now.contains_key(&Entry::Chat(*id)));
        if self.many.len() < 2 {
            self.many.clear();
        }
        self.lines = lines;
        self.show_lit(Vec::new(), |at| before.get(at).and_then(|entry| now.get(entry)).copied());
        if self.at != Spot::List || self.list.chosen().is_none() {
            self.mark_shown();
        }
        self.light();
        self.is_new = true;
    }

    fn lay_row(
        &self,
        row: &ChatRow,
        depth: usize,
        below: &HashMap<u64, Vec<usize>>,
        lines: &mut Vec<ListLine>,
        entries: &mut Vec<Entry>,
    ) {
        let (tone, is_filled) = row.dot;
        entries.push(Entry::Chat(row.id));
        lines.push(ListLine {
            sign: Some(LineSign::Dot(tone, is_filled)),
            name: row.name.clone(),
            says: vec![(row.when.clone(), Tone::Neutral)],
            second: Some(row.says.clone()),
            high: Some(ROW[usize::from(depth > 0)]),
            depth: depth * 2,
            is_inner: depth > 0,
            is_bold: row.is_new,
            tools: vec![LineTool::new(Icon::CLOSE, &self.words.close)],
            ..ListLine::default()
        });
        let Some(inner) = below.get(&row.id) else { return };
        let is_open = self.is_open(row.id);
        entries.push(Entry::Below(row.id));
        lines.push(ListLine {
            name: row.holds.name.clone(),
            note: row.holds.note.clone(),
            note_tone: row.holds.tone,
            says: if is_open || row.holds.more.is_empty() { Vec::new() } else { vec![(row.holds.more.clone(), Tone::Neutral)] },
            opens: Some(is_open),
            is_summary: true,
            is_inner: depth > 0 || !is_open,
            inset: SUMMARY_IN,
            depth: depth * 2 + 1,
            high: Some(SUMMARY),
            ..ListLine::default()
        });
        if is_open {
            for &at in inner {
                self.lay_row(&self.rows[at], depth + 1, below, lines, entries);
            }
        }
    }

    fn line_of_shown(&self) -> Option<usize> {
        let shown = Entry::Chat(self.shown?);
        self.entries.iter().position(|entry| *entry == shown)
    }

    fn mark_shown(&mut self) {
        if self.many.is_empty() {
            self.list.mark(self.line_of_shown());
        }
    }

    /// The chat that is shown now is chosen and comes into view.
    fn show_shown(&mut self) {
        self.leave_many();
        self.list.choose(self.line_of_shown());
        self.light();
    }

    fn places(&self, bounds: Rect) -> Places {
        let head = Rect::new(bounds.x, bounds.y, bounds.width, height::HEAD.min(bounds.height));
        let wide = (height::BUTTON * 2.0 + space::HAIR).min(bounds.width);
        let tools = Rect::new(
            bounds.right() - space::INNER - wide,
            head.y + (head.height - height::BUTTON) * 0.5,
            wide,
            height::BUTTON,
        );
        let mut top = head.bottom();
        let search = Rect::new(
            bounds.x + space::EDGE,
            top,
            (bounds.width - space::EDGE * 2.0).max(0.0),
            height::BUTTON,
        );
        if self.search.is_some() {
            top = search.bottom() + space::INNER;
        }
        let list = Rect::new(bounds.x, top, bounds.width, (bounds.bottom() - top).max(0.0));
        Places { head, tools, search, list }
    }

    fn spot_at(&self, places: &Places, point: Vec2) -> Option<Spot> {
        if places.tools.contains(point) {
            Some(Spot::Tools)
        } else if self.search.is_some() && places.search.contains(point) {
            Some(Spot::Search)
        } else {
            places.list.contains(point).then_some(Spot::List)
        }
    }

    /// Gives an event to one of the parts and does what it says. `true` if the part took it.
    fn send(&mut self, spot: Spot, ctx: &mut EventCtx, event: &Event) -> bool {
        let (places, holds) = (self.places(ctx.bounds), self.at == spot);
        let (said, is_taken) = match (spot, &mut self.search) {
            (Spot::Tools, _) => host(&mut self.tools, places.tools, holds, ctx, |part, ctx| part.event(ctx, event)),
            (Spot::List, _) => host(&mut self.list, places.list, holds, ctx, |part, ctx| part.event(ctx, event)),
            (Spot::Search, Some(field)) => host(field, places.search, holds, ctx, |part, ctx| part.event(ctx, event)),
            (Spot::Search, None) => return false,
        };
        for action in said {
            self.hear(spot, &action);
        }
        self.tell(ctx);
        is_taken
    }

    /// Says to the owner that there is something to take.
    fn tell(&self, ctx: &mut EventCtx) {
        if !self.events.is_empty() {
            ctx.emit(Action::Changed);
            ctx.redraw();
        }
    }

    fn hear(&mut self, spot: Spot, action: &Action) {
        match (spot, action) {
            (Spot::Tools, Action::Custom(which)) if which == "new" => self.events.push(ChatListEvent::New),
            (Spot::Tools, Action::Custom(_)) if self.is_searching() => self.end_search(),
            (Spot::Tools, Action::Custom(_)) => self.go_to_search(),
            (Spot::Search, Action::Changed) => {
                let wanted = self.search.as_ref().map(|field| field.text().to_owned());
                self.events.extend(wanted.map(ChatListEvent::Search));
            }
            (Spot::List, Action::Selected(at)) => match (self.list.taken(), self.chat_at(*at)) {
                (Taken::Also, chat) => {
                    if let Some(id) = chat {
                        self.take_along(id);
                    }
                }
                (Taken::UpTo, _) => self.take_up_to(*at),
                (_, chat) => {
                    self.leave_many();
                    self.many_from = chat;
                    self.events.extend(chat.map(ChatListEvent::Open));
                }
            },
            (Spot::List, Action::Command(at)) => self.turn(*at as usize),
            (Spot::List, Action::Submitted(name)) => {
                let name = name.trim();
                if let Some(id) = self.renames.take().filter(|_| !name.is_empty()) {
                    self.events.push(ChatListEvent::Rename(id, name.to_owned()));
                }
            }
            (Spot::List, Action::Custom(_)) => {
                let closed = LineList::tool(action).and_then(|(at, _)| self.chat_at(at));
                self.events.extend(closed.map(ChatListEvent::Close));
            }
            _ => {}
        }
    }

    /// Opens or folds what is below a line.
    fn turn(&mut self, line: usize) {
        match self.entries.get(line) {
            Some(&Entry::Group(group)) => {
                if !self.turned.remove(&group) {
                    self.turned.insert(group);
                }
                self.lay();
            }
            Some(&Entry::Below(id)) => self.fold(id, !self.is_open(id)),
            _ => {}
        }
    }

    /// Asks for the menu of what is chosen, or of the line at `line` when that isn't among it.
    fn ask_for_menu(&mut self, line: usize, at: Vec2) {
        let id = match self.entries.get(line) {
            Some(Entry::Chat(id) | Entry::Below(id)) => *id,
            _ => return,
        };
        let mut chosen = self.chosen();
        if !chosen.contains(&id) {
            self.leave_many();
            self.list.mark(Some(line));
            chosen = vec![id];
        }
        self.events.push(ChatListEvent::Menu(chosen, at));
    }

    /// A key while the list has the keyboard.
    fn key(&mut self, ctx: &mut EventCtx, event: &Event, key: Key) -> bool {
        if self.at == Spot::Search {
            if key == Key::Down || matches!(key, Key::Enter | Key::KeypadEnter) {
                self.at = Spot::List;
                let first = self.entries.iter().position(|entry| matches!(entry, Entry::Chat(_)));
                self.list.choose(first);
                return true;
            }
            let is_taken = self.send(Spot::Search, ctx, event);
            if !is_taken && key == Key::Escape {
                self.end_search();
                self.tell(ctx);
                return true;
            }
            return is_taken;
        }
        if self.list.is_editing() {
            return self.send(Spot::List, ctx, event);
        }
        let chosen = self.list.chosen().and_then(|at| Some((at, self.chat_at(at)?)));
        let asks_for_menu = key == Key::Menu || (key == Key::F10 && event.modifiers.shift);
        match (key, chosen) {
            (Key::Escape, _) if self.leave_many() => {}
            _ if asks_for_menu => {
                let Some(at) = self.list.chosen() else { return false };
                let line = self.list.place(self.places(ctx.bounds).list, at);
                self.ask_for_menu(at, Vec2::new(line.x + line.width * 0.3, line.bottom()));
            }
            (Key::F2, Some((_, id))) => self.rename(id),
            (Key::Delete, Some((_, id))) => self.events.push(ChatListEvent::Close(id)),
            // To the right of a chat are the ones below it.
            (Key::Right, Some((at, id))) if self.entries.get(at + 1) == Some(&Entry::Below(id)) => {
                if self.is_open(id) {
                    self.list.choose(Some(at + 1));
                } else {
                    self.fold(id, true);
                }
            }
            (Key::Left, Some((at, id))) => {
                if self.entries.get(at + 1) == Some(&Entry::Below(id)) && self.is_open(id) && !self.is_search {
                    self.fold(id, false);
                } else {
                    let above = self.row(id).and_then(|row| row.of);
                    let line = above.and_then(|above| self.entries.iter().position(|entry| *entry == Entry::Chat(above)));
                    if line.is_none() {
                        return self.send(Spot::List, ctx, event);
                    }
                    self.list.choose(line);
                }
            }
            (Key::Escape, _) if self.is_searching() => self.end_search(),
            (Key::Up | Key::Down | Key::Home | Key::End | Key::PageUp | Key::PageDown, _) => return self.go(ctx, event),
            _ => return self.send(Spot::List, ctx, event),
        }
        self.tell(ctx);
        true
    }

    /// Goes to another line with a key. With Shift all chats up to there are chosen, without it only that one.
    fn go(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let chat = |list: &Self| list.list.chosen().and_then(|at| list.chat_at(at));
        if event.modifiers.shift {
            self.many_from = self.many_from.or_else(|| chat(self));
            return self.send(Spot::List, ctx, event);
        }
        self.leave_many();
        let is_taken = self.send(Spot::List, ctx, event);
        self.many_from = chat(self);
        is_taken
    }

    fn pressed(&mut self, ctx: &mut EventCtx, event: &Event, point: Vec2, button: MouseButton) {
        let places = self.places(ctx.bounds);
        let Some(spot) = self.spot_at(&places, point) else { return };
        ctx.consume();
        ctx.redraw();
        let line = self.list.at(places.list, point);
        match button {
            MouseButton::Right if spot == Spot::List => {
                ctx.focus();
                self.at = Spot::List;
                if let Some(line) = line {
                    self.ask_for_menu(line, point);
                }
                self.tell(ctx);
            }
            // As with a tab, the middle button closes a chat. Where the list scrolls it scrolls.
            MouseButton::Middle => {
                let scrolls = self.list.whole() > places.list.height;
                let closed = line.filter(|_| spot == Spot::List && !scrolls).and_then(|line| self.chat_at(line));
                self.events.extend(closed.map(ChatListEvent::Close));
                self.tell(ctx);
            }
            MouseButton::Left => {
                ctx.focus();
                // The buttons leave the keyboard where it is.
                if spot != Spot::Tools {
                    self.at = spot;
                }
                self.held = Some(spot);
                ctx.capture();
                self.send(spot, ctx, event);
            }
            _ => {}
        }
    }
}

impl Widget for ChatList {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let places = self.places(bounds);
        let search = self.search.as_ref().map(|field| (field as &dyn Widget, places.search));
        let parts = [Some((&self.tools as &dyn Widget, places.tools)), search, Some((&self.list, places.list))];
        let parts = parts.into_iter().flatten().filter_map(|(part, area)| said_by(part, area, &self.words.title));
        Some(AccessNode::new(Role::Group, &*self.words.title, bounds).with_children(parts))
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.list.theme_changed(theme);
        if let Some(search) = &mut self.search {
            search.theme_changed(theme);
        }
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        if let Some(search) = &mut self.search {
            search.scale_changed(ui_scale, display_scale);
        }
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        self.is_typing()
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        self.list.can_autoscroll_at(self.places(bounds).list, point)
    }

    fn autoscroll_at(&mut self, bounds: Rect, anchor: Vec2, delta_px: Vec2) -> bool {
        self.list.autoscroll_at(self.places(bounds).list, anchor, delta_px)
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let places = self.places(bounds);
        match self.spot_at(&places, point)? {
            Spot::Tools => Some(Cursor::Pointer),
            Spot::Search => self.search.as_ref()?.cursor(places.search, point),
            Spot::List => self.list.cursor(places.list, point),
        }
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let places = self.places(bounds);
        match self.spot_at(&places, point)? {
            Spot::Tools => self.tools.tooltip_at(places.tools, point),
            Spot::Search => None,
            Spot::List => {
                let line = self.list.at(places.list, point)?;
                let row = self.chat_at(line).and_then(|id| self.row(id));
                let of_line = self.list.tooltip_at(places.list, point);
                // What the icon does comes before what the chat is.
                let is_icon = of_line.as_deref() == Some(self.words.close.as_str());
                let tip = row.map(|row| row.tip.clone()).filter(|tip| !tip.is_empty() && !is_icon);
                tip.or(of_line)
            }
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let places = self.places(ctx.bounds);
        if let Some(search) = &mut self.search {
            host(search, places.search, self.at == Spot::Search, ctx, |search, ctx| search.tick(ctx, dt));
        }
        host(&mut self.list, places.list, self.at == Spot::List, ctx, |list, ctx| list.tick(ctx, dt));
        if !self.list.is_editing() {
            self.renames = None;
        }
        self.light();
        if std::mem::take(&mut self.is_new) {
            ctx.redraw();
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Pointer(pointer) => match pointer.phase {
                Phase::Down => self.pressed(ctx, event, pointer.position, pointer.button),
                Phase::Move => {
                    for spot in [Spot::Tools, Spot::Search, Spot::List] {
                        if self.held.is_none_or(|held| held == spot) {
                            self.send(spot, ctx, event);
                        }
                    }
                }
                Phase::Up | Phase::Cancel => {
                    if let Some(held) = self.held.take() {
                        ctx.release();
                        self.send(held, ctx, event);
                        ctx.consume();
                    }
                }
            },
            InputEvent::MouseMotion(_) => {
                for spot in [Spot::Tools, Spot::Search, Spot::List] {
                    self.send(spot, ctx, event);
                }
            }
            InputEvent::Scroll(_) => {
                self.send(Spot::List, ctx, event);
            }
            InputEvent::Key { key, down: true, .. } if ctx.focused && self.key(ctx, event, *key) => {
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Text(_) | InputEvent::Paste(_) | InputEvent::Composition { .. } if self.is_typing() => {
                self.send(self.at, ctx, event);
            }
            InputEvent::Focus(has_keyboard) => {
                self.send(self.at, ctx, event);
                if !has_keyboard {
                    // Without the keyboard the list says again which chat is shown.
                    self.held = None;
                    self.mark_shown();
                }
                ctx.redraw();
            }
            _ => {}
        }
        self.light();
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, places) = (*ctx.theme, self.places(ctx.bounds));
        parts::head(ctx.canvas, &t, places.head, &self.words.title, places.tools.x - space::NEAR);
        let (focused, hovered) = (ctx.focused, ctx.hovered);
        let mut part = |part: &dyn Widget, area: Rect, spot: Spot| {
            part.paint(&mut Paint {
                canvas: &mut *ctx.canvas,
                bounds: area,
                focused: focused && self.at == spot,
                hovered,
                ..*ctx
            });
        };
        part(&self.tools, places.tools, Spot::Tools);
        if let Some(search) = &self.search {
            part(search, places.search, Spot::Search);
        }
        part(&self.list, places.list, Spot::List);
    }
}

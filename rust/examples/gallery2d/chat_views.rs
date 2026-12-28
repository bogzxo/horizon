//! The parts of a window for chats (`chat-views`), here with people who plan a festival.
//!
//! At the left the list of chats, where the chats that belong to another one stand below it and fold away when nothing goes on
//! there. Above the middle the line with the way back, below it cards of what others do for the chat that is shown. Everything can
//! be done with the keyboard alone: Tab goes from part to part, F2 types over a name, the menu key asks for a menu.

use horizon::prelude::*;
use horizon_ui::chat::{
    ChatCard, ChatCards, ChatGroup, ChatList, ChatListEvent, ChatRow, ChatSummary, ChatTitle,
    ChatTitleEvent, ChatWork, ChatWorkEvent,
};
use horizon_ui::controls::Tool;
use horizon_ui::look::{Icon, Ink};
use horizon_ui::prelude::*;
use horizon_ui::theme::Tone;

use crate::{Control, GalleryScene};

/// The groups of the list, by their numbers.
const NOW: usize = 0;
const BEFORE: usize = 1;

/// Somebody or a group that is written with.
struct Chat {
    id: u64,
    of: Option<u64>,
    group: usize,
    name: String,
    asked: &'static str,
    says: String,
    when: &'static str,
    tone: Tone,
    is_busy: bool,
}

fn chats() -> Vec<Chat> {
    let chat = |id, of, name: &str, asked, says: &str, when, tone, is_busy| Chat {
        id,
        of,
        group: NOW,
        name: name.to_owned(),
        asked,
        says: says.to_owned(),
        when,
        tone,
        is_busy,
    };
    let mut chats = vec![
        chat(1, None, "The stage by the river", "", "Two of three are through", "9:41", Tone::Accent, true),
        chat(2, Some(1), "Lamps", "Count the lamps in the shed and say how many still work.", "38 work, 4 need a new bulb", "9:20", Tone::Success, false),
        chat(3, Some(1), "Boats", "Ask who can bring the benches over the river on Friday.", "Can they come at seven?", "9:38", Tone::Warning, true),
        chat(4, Some(3), "The ferry", "Find out until when the ferry goes on Friday.", "writes a letter", "9:41", Tone::Accent, true),
        chat(5, None, "Posters", "", "The green one, everybody says", "8:55", Tone::Success, false),
        chat(6, None, "Last year", "", "Never again without a tent", "June", Tone::Neutral, false),
    ];
    chats[5].group = BEFORE;
    chats
}

pub struct ChatViews {
    ui: Ui,
    list: WidgetId,
    title: WidgetId,
    work: WidgetId,
    chats: Vec<Chat>,
    shown: Option<u64>,
    /// What was done last, below the cards.
    done: String,
}

impl ChatViews {
    pub fn new() -> Self {
        let mut ui = Ui::new();
        let mut list = ChatList::new();
        let group = |name: &str, starts_closed| ChatGroup {
            name: name.to_owned(),
            starts_closed,
            ..ChatGroup::default()
        };
        list.set_groups(vec![group("Today", false), group("Before", true)]);
        let list = ui.add(list);
        let title = ui.add(ChatTitle::new());
        let work = ui.add(ChatWork::new());
        ui.set_focus(Some(list));
        let mut views = Self {
            ui,
            list,
            title,
            work,
            chats: chats(),
            shown: Some(1),
            done: "Press a card, or ask for its menu.".to_owned(),
        };
        views.fill();
        views
    }

    fn chat(&self, id: u64) -> Option<&Chat> {
        self.chats.iter().find(|chat| chat.id == id)
    }

    fn name(&self, id: u64) -> String {
        self.chat(id)
            .map(|chat| chat.name.clone())
            .unwrap_or_default()
    }

    /// The chats below one, each with how many stand between them.
    fn below(&self, id: u64, depth: usize, found: &mut Vec<(usize, u64)>) {
        for chat in self.chats.iter().filter(|chat| chat.of == Some(id)) {
            found.push((depth, chat.id));
            self.below(chat.id, depth + 1, found);
        }
    }

    /// The chats that this one belongs to, the outermost first.
    fn above(&self, id: u64) -> Vec<(u64, String)> {
        let mut above = Vec::new();
        let mut at = self.chat(id).and_then(|chat| chat.of);
        while let Some(chat) = at.and_then(|at| self.chat(at)) {
            above.insert(0, (chat.id, chat.name.clone()));
            at = chat.of;
        }
        above
    }

    /// Gives the three parts what they show.
    fn fill(&mut self) {
        let rows = self.chats.iter().map(|chat| {
            let mut below = Vec::new();
            self.below(chat.id, 0, &mut below);
            let busy = below.iter().filter(|(_, id)| self.chat(*id).is_some_and(|chat| chat.is_busy));
            let (many, busy) = (below.len(), busy.count());
            ChatRow {
                id: chat.id,
                of: chat.of,
                group: chat.group,
                name: chat.name.clone(),
                says: chat.says.clone(),
                when: chat.when.to_owned(),
                dot: (chat.tone, chat.is_busy),
                is_new: chat.tone == Tone::Warning,
                is_busy: chat.is_busy,
                holds: ChatSummary {
                    name: format!("{many} who help"),
                    more: if busy == 0 { String::new() } else { format!("{busy} at it") },
                    ..ChatSummary::default()
                },
                tip: String::new(),
            }
        });
        let rows = rows.collect();
        let shown = self.shown;
        let mut below = Vec::new();
        let mut title = (Vec::new(), String::new(), String::new(), Tone::Neutral);
        if let Some(chat) = shown.and_then(|id| self.chat(id)) {
            title = (self.above(chat.id), chat.name.clone(), chat.says.clone(), chat.tone);
            self.below(chat.id, 0, &mut below);
        }
        let cards: Vec<_> = below
            .iter()
            .filter_map(|(depth, id)| {
                let chat = self.chat(*id)?;
                Some(ChatCard {
                    id: chat.id,
                    depth: *depth,
                    name: chat.name.clone(),
                    dot: (chat.tone, chat.is_busy),
                    when: chat.when.to_owned(),
                    task: chat.asked.to_owned(),
                    says: chat.says.clone(),
                    tone: if chat.tone == Tone::Warning { Tone::Warning } else { Tone::Neutral },
                    notes: vec![(if chat.is_busy { "at it" } else { "done" }.to_owned(), Ink::Tone(chat.tone))],
                })
            })
            .collect();
        let help = match cards.len() {
            0 => "Nobody helps with this".to_owned(),
            1 => "1 helps".to_owned(),
            many => format!("{many} help"),
        };
        if let Some(list) = self.ui.get_mut::<ChatList>(self.list) {
            list.set_rows(rows, shown, false);
        }
        if let Some(line) = self.ui.get_mut::<ChatTitle>(self.title) {
            let (above, name, about, tone) = title;
            line.set(&above, &name, &about, tone);
            let more = Tool::new("done", "All Done").with_tip("Everybody is through");
            line.set_tools(Vec::new(), vec![more]);
        }
        if let Some(work) = self.ui.get_mut::<ChatWork>(self.work) {
            let thanks = Tool::new("thanks", "").with_icon(Some(Icon::CHECK)).with_tip("Thank Everybody");
            work.set_head(&help, vec![thanks]);
            work.set(vec![ChatCards { name: String::new(), cards }], None, &self.done);
        }
    }

    fn show(&mut self, id: u64) {
        self.shown = Some(id);
        self.done = format!("{} is shown.", self.name(id));
    }

    /// Does what was wanted from the parts. `true` if something was.
    fn hear(&mut self) -> bool {
        let list = self.ui.get_mut::<ChatList>(self.list).map(ChatList::take_events);
        let title = self.ui.get_mut::<ChatTitle>(self.title).map(ChatTitle::take_events);
        let work = self.ui.get_mut::<ChatWork>(self.work).map(ChatWork::take_events);
        let (list, title, work) = (list.unwrap_or_default(), title.unwrap_or_default(), work.unwrap_or_default());
        let is_something = !(list.is_empty() && title.is_empty() && work.is_empty());
        for event in list {
            match event {
                ChatListEvent::Open(id) => self.show(id),
                ChatListEvent::Rename(id, name) => {
                    if let Some(chat) = self.chats.iter_mut().find(|chat| chat.id == id) {
                        chat.name = name;
                    }
                }
                ChatListEvent::Close(id) => self.close(id),
                ChatListEvent::New => self.add(),
                ChatListEvent::Search(text) => self.done = format!("Searches for \u{201c}{text}\u{201d}."),
                ChatListEvent::Menu(chosen, _) => self.done = format!("A menu for {} of them.", chosen.len()),
            }
        }
        for event in title {
            match event {
                ChatTitleEvent::Above(id) => self.show(id),
                ChatTitleEvent::Tool(_) => {
                    for chat in &mut self.chats {
                        (chat.is_busy, chat.tone) = (false, Tone::Success);
                    }
                    self.done = "All are through, so what was open by itself folds.".to_owned();
                }
            }
        }
        for event in work {
            match event {
                ChatWorkEvent::Open(id) => self.show(id),
                ChatWorkEvent::Tool(_) => self.done = "Thank you.".to_owned(),
                ChatWorkEvent::Menu(id, _) => self.done = format!("A menu for {}.", self.name(id)),
            }
        }
        is_something
    }

    fn close(&mut self, id: u64) {
        let mut gone = vec![(0, id)];
        self.below(id, 1, &mut gone);
        self.done = format!("{} is gone.", self.name(id));
        self.chats.retain(|chat| gone.iter().all(|(_, id)| *id != chat.id));
        if self.shown.is_some_and(|shown| self.chat(shown).is_none()) {
            self.shown = self.chats.first().map(|chat| chat.id);
        }
    }

    fn add(&mut self) {
        let id = self.chats.iter().map(|chat| chat.id).max().unwrap_or(0) + 1;
        let chat = Chat {
            id,
            of: None,
            group: NOW,
            name: "Something new".to_owned(),
            asked: "",
            says: "Nothing said yet".to_owned(),
            when: "now",
            tone: Tone::Neutral,
            is_busy: false,
        };
        self.chats.insert(0, chat);
        self.show(id);
    }
}

impl GalleryScene for ChatViews {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let (edge, room) = (24.0, ctx.viewport);
        let high = (room.height - 64.0 - 72.0).max(200.0);
        let side = (room.width * 0.3).clamp(200.0, 320.0);
        let rest = (room.width - side - edge * 2.0).max(200.0);
        for (id, x, y, size) in [
            (self.list, edge, 64.0, vec2(side, high)),
            (self.title, edge + side, 64.0, vec2(rest, ChatTitle::HIGH)),
            (self.work, edge + side, 64.0 + ChatTitle::HIGH, vec2(rest, high - ChatTitle::HIGH)),
        ] {
            let place = Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                position: vec2(x, y),
                size,
                ..Style::default()
            };
            self.ui.set_style(id, place);
        }
        self.ui.update(ctx.input, room, dt);
        self.ui.drain_actions().for_each(drop);
        if self.hear() {
            self.fill();
        }
        if self.ui.needs_redraw() {
            ctx.request_redraw();
        }
    }

    fn render_ui(&mut self, _ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        self.ui.draw(&mut frame.ui_canvas, 1.0);
    }

    fn controls(&self) -> Vec<Control> {
        [
            ("Tab", "the next part"),
            ("Up / Down", "a chat or a card"),
            ("Left / Right", "fold and open what belongs to a chat"),
            ("Enter", "show it"),
            ("F2", "type over the name of a chat"),
        ]
        .into_iter()
        .map(|(input, action)| Control { input, action })
        .collect()
    }

    fn wants_redraw(&self) -> bool {
        self.ui.needs_redraw()
    }
}

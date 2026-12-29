//! A window for chats (`chat-views`), here with people who plan a festival.
//!
//! `ChatView` places the parts: the list of chats at the left, where the chats that belong to another one stand below it, what was
//! said in the middle with the composer at its foot, and tabs at the right. Its owner fills them and hears what the person wants.
//! Everything can be done with the keyboard alone: Tab goes from part to part, F2 types over a name, the menu key asks for a menu.

use horizon::prelude::*;
use horizon_ui::chat::{
    ChatButton, ChatCard, ChatCards, ChatComposerEvent, ChatComposing, ChatEntry, ChatGroup, ChatListEvent, ChatPart, ChatPiece, ChatPlanned,
    ChatQuestion, ChatRow, ChatStart, ChatStep, ChatSummary, ChatTranscriptEvent, ChatView, ChatViewEvent, ChatWorkEvent,
};
use horizon_ui::controls::Tool;
use horizon_ui::look::{Icon, Ink};
use horizon_ui::menus::MenuEntries;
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
    said: Vec<ChatEntry>,
}

/// What an entry of the menus does.
#[derive(Clone)]
enum Pick {
    Day(&'static str),
    Copy(String),
    Close(u64),
}

const STARTERS: [&str; 2] = ["Who brings the benches?", "What does the tent cost?"];
/// The one question that is open, about the ferry.
const FERRY: u64 = 1;

/// What was said about the stage: a question, a step, an answer with a table and code, and what went wrong.
fn about_the_stage() -> Vec<ChatEntry> {
    let own = |says: &str| ChatEntry::Own { says: says.to_owned(), above: String::new(), named: Vec::new() };
    let step = ChatStep {
        icon: "search",
        says: "Counts the planks in `shed.csv`".to_owned(),
        result: Some((Tone::Success, "62 planks".to_owned())),
        took: "2 s".to_owned(),
        answer: "long   40\nshort  22".to_owned(),
        ..ChatStep::default()
    };
    let answer = "There is enough for a stage of **6 by 4 m**.\n\n| Part | Needed | There |\n|---|---:|---:|\n| Planks | 48 | 62 |\n| Beams | 9 | 7 |\n\nTwo beams are missing:\n\n```\nbeams = width / 0.75 + 1\n```";
    vec![
        own("How big can the stage be?"),
        ChatEntry::Step(step),
        ChatEntry::Answer(answer.to_owned()),
        ChatEntry::Trouble { says: "The sawmill doesn't answer.".to_owned(), button: "Call Again".to_owned() },
    ]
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
        said: match (id, asked) {
            (1, _) => about_the_stage(),
            (_, "") => vec![ChatEntry::Answer(says.to_owned())],
            _ => vec![
                ChatEntry::Own { says: asked.to_owned(), above: "The stage by the river".to_owned(), named: Vec::new() },
                ChatEntry::Answer(says.to_owned()),
            ],
        },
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
    view: WidgetId,
    chats: Vec<Chat>,
    shown: Option<u64>,
    tab: usize,
    /// When the festival is, a choice of the composer.
    day: &'static str,
    has_ferry_question: bool,
    /// What was done last, below the cards.
    done: String,
}

impl ChatViews {
    pub fn new() -> Self {
        let mut ui = Ui::new();
        let mut view = ChatView::<Pick>::new();
        let group = |name: &str, starts_closed| ChatGroup {
            name: name.to_owned(),
            starts_closed,
            ..ChatGroup::default()
        };
        view.list.set_groups(vec![group("Today", false), group("Before", true)]);
        view.start = ChatStart {
            title: "What is there to plan?".to_owned(),
            says: "Ask somebody, or start with one of these.".to_owned(),
            starters: STARTERS.map(|says| (Icon::HINT, says.to_owned())).to_vec(),
        };
        view.set_tools(Vec::new(), vec![Tool::new("done", "All Done").with_tip("Everybody is through")]);
        let view = ui.add(view);
        ui.set_style(view, Style { fill: Fill::Both, ..Style::default() });
        ui.set_focus(Some(view));
        let mut views = Self {
            ui,
            view,
            chats: chats(),
            shown: Some(1),
            tab: 0,
            day: "Friday",
            has_ferry_question: true,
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

    /// Gives the parts what they show. Those that show the same already do nothing.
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
        let said = shown.and_then(|id| self.chat(id)).map(|chat| (chat.said.clone(), chat.is_busy));
        let (said, is_busy) = said.unwrap_or_default();
        let questions = if shown == Some(3) && self.has_ferry_question { vec![ferry()] } else { Vec::new() };
        let has = ChatComposing {
            hint: "Write a message".to_owned(),
            choices: vec![button(self.day, "When it is")],
            sends: vec![button("Send", "Send (Enter)")],
            ..ChatComposing::default()
        };
        let Some(view) = self.ui.get_mut::<ChatView<Pick>>(self.view) else { return };
        view.list.set_rows(rows, shown, false);
        let (above, name, about, tone) = title;
        view.title.set(&above, &name, &about, tone);
        view.said.set(shown, said, questions, is_busy);
        view.composer.set(has);
        let tabs = vec![button("Helpers", "Who does what"), button("Plan", "What is to be done")];
        view.set_tabs(tabs, self.tab, Some(0));
        let thanks = Tool::new("thanks", "").with_icon(Some(Icon::CHECK)).with_tip("Thank Everybody");
        view.work.set_head(&help, vec![thanks]);
        view.work.set(vec![ChatCards { name: String::new(), cards }], None, &self.done);
        let plan = [("Count the lamps", ChatPlanned::Done), ("Find a ferry", ChatPlanned::Now), ("Build the stage", ChatPlanned::Later)];
        view.side.set(shown, plan.map(|(says, how)| ChatPiece::Planned { says: says.to_owned(), how }).to_vec());
    }

    fn show(&mut self, id: u64) {
        self.shown = Some(id);
        self.done = format!("{} is shown.", self.name(id));
    }

    fn say(&mut self, says: &str) {
        let shown = self.shown;
        let Some(chat) = self.chats.iter_mut().find(|chat| Some(chat.id) == shown) else { return };
        chat.said.push(ChatEntry::Own { says: says.to_owned(), above: String::new(), named: Vec::new() });
        chat.said.push(ChatEntry::Answer(format!("Noted for **{}**.", self.day)));
        says.clone_into(&mut chat.says);
    }

    fn open_menu(&mut self, entries: Vec<(&str, Pick)>, place: Rect, choice: Option<usize>) {
        let mut menu = MenuEntries::new();
        for (name, pick) in entries {
            menu.add(name, pick);
        }
        if let Some(view) = self.ui.get_mut::<ChatView<Pick>>(self.view) {
            view.open_menu(menu, place, choice);
        }
    }

    /// Does what was wanted. `true` if something was.
    fn hear(&mut self) -> bool {
        let Some(view) = self.ui.get_mut::<ChatView<Pick>>(self.view) else { return false };
        let (events, picked) = (view.take_events(), view.take_picked());
        let is_something = !(events.is_empty() && picked.is_empty());
        for pick in picked {
            match pick {
                Pick::Day(day) => self.day = day,
                Pick::Copy(text) => self.done = format!("{} letters to copy.", text.chars().count()),
                Pick::Close(id) => self.close(id),
            }
        }
        for event in events {
            self.does(event);
        }
        is_something
    }

    fn does(&mut self, event: ChatViewEvent) {
        match event {
            ChatViewEvent::List(ChatListEvent::Open(id)) | ChatViewEvent::Above(id) | ChatViewEvent::Work(ChatWorkEvent::Open(id)) => self.show(id),
            ChatViewEvent::List(ChatListEvent::Rename(id, name)) => {
                if let Some(chat) = self.chats.iter_mut().find(|chat| chat.id == id) {
                    chat.name = name;
                }
            }
            ChatViewEvent::List(ChatListEvent::Close(id)) => self.close(id),
            ChatViewEvent::List(ChatListEvent::New) => self.add(),
            ChatViewEvent::List(ChatListEvent::Search(text)) => self.done = format!("Searches for \u{201c}{text}\u{201d}."),
            ChatViewEvent::List(ChatListEvent::Menu(chosen, place)) => {
                let entries = chosen.into_iter().map(|id| ("Close", Pick::Close(id))).take(1).collect();
                self.open_menu(entries, at(place), None);
            }
            ChatViewEvent::Tool(..) => {
                for chat in &mut self.chats {
                    (chat.is_busy, chat.tone) = (false, Tone::Success);
                }
                self.done = "All are through, so what was open by itself folds.".to_owned();
            }
            ChatViewEvent::Work(ChatWorkEvent::Tool(_)) => self.done = "Thank you.".to_owned(),
            ChatViewEvent::Work(ChatWorkEvent::Menu(id, place)) => self.open_menu(vec![("Close", Pick::Close(id))], at(place), None),
            ChatViewEvent::Composer(ChatComposerEvent::Send { text, .. }) => self.say(&text),
            ChatViewEvent::Composer(ChatComposerEvent::Choose(choice, place)) => {
                let days = ["Friday", "Saturday", "Sunday"].map(|day| (day, Pick::Day(day)));
                self.open_menu(days.into(), place, Some(choice));
            }
            ChatViewEvent::Said(ChatTranscriptEvent::Answer { answer, .. }) => {
                self.has_ferry_question = false;
                self.say(ferry().answers.swap_remove(answer).0.as_str());
            }
            ChatViewEvent::Said(ChatTranscriptEvent::Open(id)) => self.show(id),
            ChatViewEvent::Said(ChatTranscriptEvent::Button(_)) => self.done = "The sawmill has two beams.".to_owned(),
            ChatViewEvent::Menu(ChatPart::Entry(entry) | ChatPart::Code { entry, .. }, place) => {
                let said = self.shown.and_then(|id| self.chat(id)).and_then(|chat| chat.said.get(entry));
                if let Some(ChatEntry::Answer(says) | ChatEntry::Own { says, .. }) = said {
                    let text = says.clone();
                    self.open_menu(vec![("Copy", Pick::Copy(text))], place, None);
                }
            }
            ChatViewEvent::Tab(tab) => self.tab = tab,
            ChatViewEvent::Starter(starter) => self.say(STARTERS[starter]),
            _ => {}
        }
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
            said: Vec::new(),
        };
        self.chats.insert(0, chat);
        self.show(id);
    }
}

fn button(name: &str, tip: &str) -> ChatButton {
    ChatButton { name: name.to_owned(), tip: tip.to_owned(), ..ChatButton::default() }
}

/// Where the pointer was, for a menu.
fn at(point: Vec2) -> Rect {
    Rect::new(point.x, point.y, 0.0, 0.0)
}

fn ferry() -> ChatQuestion {
    ChatQuestion {
        id: FERRY,
        asks: "Can they come at seven?".to_owned(),
        about: "The last ferry goes at half past six.".to_owned(),
        answers: ["Yes", "No"].map(|says| (says.to_owned(), String::new())).to_vec(),
        has_no: true,
        ..ChatQuestion::default()
    }
}

impl GalleryScene for ChatViews {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let room = ctx.viewport;
        let place = Rect::new(room.x + 24.0, room.y + 64.0, room.width - 48.0, (room.height - 64.0 - 72.0).max(200.0));
        self.ui.update(ctx.input, place, dt);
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
            ("Up / Down", "a chat, a message or a card"),
            ("Left / Right", "fold and open what belongs to a chat"),
            ("Enter", "show it, or send what is written"),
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

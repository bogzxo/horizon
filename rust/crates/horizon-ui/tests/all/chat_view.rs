//! A whole window for chats, with the keyboard, the pointer and what its owner hears.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{InputEvent, InputState, Key, MouseButton};
use horizon_layout::{Fill, Style};
use horizon_ui::chat::{
    ChatButton, ChatComposer, ChatComposerEvent, ChatComposing, ChatEntry, ChatLookUp, ChatName, ChatPane, ChatPart, ChatPiece, ChatQuestion, ChatSign, ChatStart,
    ChatTranscriptEvent, ChatView, ChatViewEvent,
};
use horizon_ui::controls::Tool;
use horizon_ui::look::Icon;
use horizon_ui::menus::MenuEntries;
use horizon_ui::{ContextMenuEntry, Ui, Widget, WidgetId};

const WIDE: Rect = Rect { x: 0.0, y: 0.0, width: 1400.0, height: 800.0 };
const NARROW: Rect = Rect { width: 800.0, ..WIDE };

struct Shown {
    ui: Ui,
    id: WidgetId,
    input: InputState,
    time: f64,
    room: Rect,
}

fn button(name: &str) -> ChatButton {
    ChatButton { name: name.to_owned(), tip: format!("{name} it"), ..ChatButton::default() }
}

fn composing(sends: &[&str]) -> ChatComposing {
    ChatComposing {
        hint: "Write a message".to_owned(),
        choices: ["Model", "Effort"].map(button).to_vec(),
        sends: sends.iter().map(|name| button(name)).collect(),
        looks_up: vec![ChatLookUp { sign: '@', is_first: false }, ChatLookUp { sign: '/', is_first: true }],
        ..ChatComposing::default()
    }
}

fn answers(many: usize) -> Vec<ChatEntry> {
    (0..many).map(|at| ChatEntry::Answer(format!("Answer {at}"))).collect()
}

impl Shown {
    fn new(entries: Vec<ChatEntry>, room: Rect) -> Self {
        let mut view = ChatView::<&'static str>::new();
        view.said.set(Some(1), entries, Vec::new(), false);
        view.composer.set(composing(&["Send", "Later"]));
        view.composer.offers = vec![ContextMenuEntry::new(ChatComposer::CLEAR, "Clear")];
        view.start = ChatStart { title: "Begin".to_owned(), says: "Say something.".to_owned(), starters: vec![(Icon::CODE, "One".to_owned()), (Icon::CODE, "Two".to_owned())] };
        view.set_tabs(["Changes", "Plan", "Agents"].map(button).to_vec(), 0, Some(2));
        view.set_tools(Vec::new(), vec![Tool::new("more", "").with_icon(Some(Icon::MORE)).with_tip("More")]);
        let mut ui = Ui::new();
        let id = ui.add(view);
        ui.set_style(id, Style { fill: Fill::Both, ..Style::default() });
        ui.set_focus(Some(id));
        let mut shown = Self { ui, id, input: InputState::default(), time: 0.0, room };
        shown.after(1.0, InputEvent::moved(Vec2::new(-5.0, -5.0)));
        shown.settle();
        shown.view().take_events();
        shown
    }

    fn view(&mut self) -> &mut ChatView<&'static str> {
        self.ui.get_mut(self.id).expect("the view")
    }

    fn after(&mut self, seconds: f64, event: InputEvent) {
        self.time += seconds;
        self.input.push_at(self.time, event);
        self.frame();
    }

    fn frame(&mut self) {
        self.ui.update(&self.input, self.room, 0.02);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
    }

    fn settle(&mut self) {
        (0..60).for_each(|_| self.frame());
    }

    fn writes(&mut self, text: &str) {
        for letter in text.chars() {
            self.after(0.1, InputEvent::Text(letter.to_string()));
        }
    }

    fn key(&mut self, key: Key) -> Vec<ChatViewEvent> {
        self.after(0.1, InputEvent::key(key, true));
        self.after(0.1, InputEvent::key(key, false));
        self.view().take_events()
    }

    fn with(&mut self, held: Key, key: Key) -> Vec<ChatViewEvent> {
        self.after(0.1, InputEvent::key(held, true));
        let heard = self.key(key);
        self.after(0.1, InputEvent::key(held, false));
        heard
    }

    fn press_with(&mut self, button: MouseButton, at: Vec2) -> Vec<ChatViewEvent> {
        self.after(1.0, InputEvent::moved(at));
        for down in [true, false] {
            self.after(0.05, InputEvent::mouse(button, down, at));
        }
        self.view().take_events()
    }

    fn press(&mut self, at: Vec2) -> Vec<ChatViewEvent> {
        self.press_with(MouseButton::Left, at)
    }

    /// Where something with this name is, as a screen reader is told.
    fn named(&mut self, name: &str) -> Vec2 {
        let room = self.room;
        let node = self.view().access_node(room).expect("the view");
        fn find(node: &horizon_ui::accessibility::AccessNode, name: &str) -> Option<Rect> {
            if node.name == name { Some(node.bounds) } else { node.children.iter().find_map(|child| find(child, name)) }
        }
        find(&node, name).unwrap_or_else(|| panic!("{name} in {node:?}")).center()
    }
}

#[test]
fn what_is_typed_is_sent_with_the_keys_of_the_buttons() {
    let mut shown = Shown::new(answers(3), WIDE);
    assert!(shown.key(Key::Enter).is_empty(), "there is nothing to send");
    let sent = |text: &str, by: usize| vec![ChatViewEvent::Composer(ChatComposerEvent::Send { text: text.to_owned(), by })];
    shown.writes("Look");
    shown.with(Key::ShiftLeft, Key::Enter);
    shown.writes("here ");
    assert_eq!(shown.view().composer.text(), "Look\nhere ");
    assert_eq!(shown.key(Key::Enter), sent("Look\nhere", 0));
    assert_eq!(shown.view().composer.text(), "");
    shown.writes("Then this");
    let primary = if cfg!(target_os = "macos") { Key::SuperLeft } else { Key::ControlLeft };
    assert_eq!(shown.with(primary, Key::Enter), sent("Then this", 1));

    // A press on the button does the same.
    shown.writes("Go");
    let later = shown.named("Later");
    assert_eq!(shown.press(later), sent("Go", 1));
}

#[test]
fn a_name_is_looked_up_and_put_into_the_text() {
    let mut shown = Shown::new(answers(1), WIDE);
    shown.writes("See @ga");
    let asked = |heard: Vec<ChatViewEvent>| {
        let word = |event| if let ChatViewEvent::Composer(ChatComposerEvent::LookUp(word)) = event { Some(word) } else { None };
        heard.into_iter().filter_map(word).last()
    };
    let heard = shown.view().take_events();
    assert_eq!(asked(heard).as_deref(), Some("@ga"));
    let name = |name: &str| ChatName { name: name.to_owned(), says: "scripts".to_owned(), sign: ChatSign::File, puts: format!("@{name}") };
    shown.view().composer.set_names("@g", vec![name("old.hor")]);
    assert!(!shown.view().composer.has_names(), "that was for another word");
    shown.view().composer.set_names("@ga", vec![name("game.hor"), name("gate.hor")]);
    shown.frame();
    let over = shown.view().composer.has_names();
    assert!(over);
    shown.key(Key::Down);
    assert_eq!(asked(shown.key(Key::Enter)).as_deref(), Some(""), "nothing is looked for any more");
    assert_eq!(shown.view().composer.text(), "See @gate.hor ");

    // A command is only one at the beginning.
    shown.writes("/co");
    let heard = shown.view().take_events();
    assert_eq!(asked(heard), None);
}

#[test]
fn a_question_is_answered_while_nothing_is_written() {
    let mut shown = Shown::new(answers(2), WIDE);
    let question = ChatQuestion { id: 7, asks: "May it?".to_owned(), answers: ["Yes", "No"].map(|name| (name.to_owned(), String::new())).to_vec(), has_no: true, ..ChatQuestion::default() };
    shown.view().said.ask(vec![question], true);
    shown.frame();
    let given = |answer| vec![ChatViewEvent::Said(ChatTranscriptEvent::Answer { question: 7, answer })];
    assert_eq!(shown.key(Key::Enter), given(1), "the careful one");
    shown.key(Key::Tab);
    assert_eq!(shown.key(Key::Enter), given(0));
    shown.writes("Wait");
    assert!(matches!(&shown.key(Key::Enter)[..], [ChatViewEvent::Composer(ChatComposerEvent::Send { text, .. })] if text == "Wait"));
}

#[test]
fn in_a_narrow_window_the_column_takes_the_place_of_the_chat() {
    let mut shown = Shown::new(answers(2), NARROW);
    let is_there = |shown: &mut Shown| [ChatPane::Composer, ChatPane::Side, ChatPane::Work].map(|pane| shown.view().place(pane).is_some());
    assert_eq!(is_there(&mut shown), [true, false, false]);
    shown.view().show_side();
    shown.frame();
    assert_eq!(is_there(&mut shown), [false, true, false]);
    let plan = shown.named("Plan");
    assert_eq!(shown.press(plan), [ChatViewEvent::Tab(1)]);
    let tabs = ["Changes", "Plan", "Agents"].map(button).to_vec();
    shown.view().set_tabs(tabs, 2, Some(2));
    shown.frame();
    assert_eq!(is_there(&mut shown), [false, false, true]);

    // There is room for both in a wide one, and the button for it goes.
    let tools = |shown: &mut Shown| shown.view().title.tools().count();
    let before = tools(&mut shown);
    shown.room = WIDE;
    shown.settle();
    assert_eq!((is_there(&mut shown), tools(&mut shown)), ([true, false, true], before - 1));
}

#[test]
fn a_menu_opens_at_its_button_and_closes_with_it() {
    let mut shown = Shown::new(answers(2), WIDE);
    let effort = shown.named("Effort");
    let open = |shown: &mut Shown| {
        let heard = shown.press(effort);
        let [ChatViewEvent::Composer(ChatComposerEvent::Choose(at, place))] = heard[..] else { panic!("{heard:?}") };
        let mut menu = MenuEntries::new();
        menu.add("Low", "low");
        menu.add("High", "high");
        shown.view().open_menu(menu, place, Some(at));
        shown.settle();
    };
    open(&mut shown);
    assert_eq!(shown.view().menu_of(), Some(1));
    assert!(shown.press(effort).is_empty(), "the second press closes it");
    assert!(shown.view().menu().is_none());

    open(&mut shown);
    shown.key(Key::Down);
    shown.key(Key::Enter);
    let first = shown.view().take_picked();
    assert!(first == ["low"] || first == ["high"], "{first:?}");
    assert!(shown.view().menu().is_none() && shown.view().composer.text().is_empty());

    // The button above the chat says where it is, and a press with the right button what it was on.
    let place = shown.view().place(ChatPane::Title).expect("the line above the chat");
    let more = shown.view().title.tool_place(&Font::ui(), place, "more").expect("the button");
    assert_eq!(shown.press(more.center()), [ChatViewEvent::Tool("more".to_owned(), more)]);
    let said = shown.view().place(ChatPane::Said).expect("what was said");
    let last = shown.view().said.place(said, 1).expect("the entry").center();
    assert!(matches!(shown.press_with(MouseButton::Right, last)[..], [ChatViewEvent::Menu(ChatPart::Entry(1), _)]));
}

#[test]
fn an_empty_chat_offers_something_to_begin_with() {
    let mut shown = Shown::new(Vec::new(), WIDE);
    let two = shown.named("Two");
    assert_eq!(shown.press(two), [ChatViewEvent::Starter(1)]);
    shown.view().said.put(0, ChatEntry::Answer("Hello".to_owned()));
    shown.frame();
    assert!(!shown.press(two).contains(&ChatViewEvent::Starter(1)));
}

#[test]
fn escape_goes_back_to_the_text_and_is_the_owners_only_when_it_wants_it() {
    let mut shown = Shown::new(answers(2), WIDE);
    assert!(shown.key(Key::Escape).is_empty());
    shown.view().takes_escape = true;
    shown.view().go_to(ChatPane::List);
    assert!(shown.key(Key::Escape).is_empty());
    assert_eq!(shown.view().at(), ChatPane::Composer);
    assert_eq!(shown.key(Key::Escape), [ChatViewEvent::Escape]);
}

#[test]
fn a_view_in_which_nothing_happens_asks_for_nothing() {
    let mut shown = Shown::new(answers(200), WIDE);
    shown.view().side.set(Some(1), vec![ChatPiece::Words("Nothing has changed.".to_owned())]);
    shown.settle();
    for _ in 0..5 {
        shown.ui.update(&shown.input, WIDE, 0.02);
        // The caret of the text blinks, and that is the only thing that wants to be woken for.
        assert!(!shown.ui.needs_redraw() || shown.ui.redraw_after_seconds().is_some());
        shown.ui.draw(&mut Canvas::new(), 1.0);
    }

    // The same content again is none.
    let (entries, has) = (answers(200), composing(&["Send", "Later"]));
    let laid_out = shown.view().said.laid_out();
    shown.view().said.set(Some(1), entries, Vec::new(), false);
    shown.view().composer.set(has);
    shown.view().side.set(Some(1), vec![ChatPiece::Words("Nothing has changed.".to_owned())]);
    shown.settle();
    assert_eq!(shown.view().said.laid_out(), laid_out);
}

#[test]
fn a_letter_costs_the_same_in_a_chat_of_any_length() {
    let counted = |many: usize| {
        let mut shown = Shown::new(answers(many), WIDE);
        shown.writes("some words before ");
        let laid_out = shown.view().said.laid_out();
        let allocations = allocation_counter::measure(|| shown.writes("abcd")).count_total;
        assert_eq!(shown.view().said.laid_out(), laid_out, "what was said stays as it is");
        allocations
    };
    let [short, long] = [100, 5000].map(counted);
    assert!(long <= short + short / 10, "{long} allocations with 5000 entries, {short} with 100");
}

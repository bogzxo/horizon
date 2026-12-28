//! The line above a chat and the cards of those who work for it.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{InputEvent, InputState, Key, Modifiers, MouseButton};
use horizon_layout::{Fill, Style};
use horizon_ui::accessibility::Role;
use horizon_ui::chat::{ChatCard, ChatCards, ChatTitle, ChatTitleEvent, ChatWork, ChatWorkEvent};
use horizon_ui::controls::Tool;
use horizon_ui::look::{Icon, Ink, parts};
use horizon_ui::theme::Tone;
use horizon_ui::{Ui, Widget, WidgetId};

struct Shown {
    ui: Ui,
    id: WidgetId,
    room: Rect,
    input: InputState,
    time: f64,
}

impl Shown {
    fn new(widget: impl Widget + 'static, room: Rect) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(widget);
        ui.set_style(id, Style { fill: Fill::Both, ..Style::default() });
        ui.set_focus(Some(id));
        let mut shown = Self { ui, id, room, input: InputState::default(), time: 0.0 };
        shown.after(1.0, InputEvent::moved(Vec2::new(-5.0, -5.0)));
        shown
    }

    fn get<W: Widget + 'static>(&mut self) -> &mut W {
        self.ui.get_mut(self.id).expect("the control")
    }

    fn after(&mut self, seconds: f64, event: InputEvent) {
        self.time += seconds;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, self.room, 0.02);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
    }

    fn press(&mut self, button: MouseButton, at: Vec2) {
        self.after(1.0, InputEvent::moved(at));
        for down in [true, false] {
            self.after(0.05, InputEvent::mouse(button, down, at));
        }
    }

    fn key(&mut self, key: Key) {
        self.after(0.1, InputEvent::key(key, true));
        self.after(0.1, InputEvent::key(key, false));
    }
}

const LINE: Rect = Rect { x: 0.0, y: 0.0, width: 1130.0, height: ChatTitle::HIGH };

fn title() -> ChatTitle {
    let mut title = ChatTitle::new();
    title.set(&[(7, "Sprinting while crouching".to_owned())], "A test for it", "Codex, began 10:33", Tone::Neutral);
    title.set_tools(
        vec![Tool::new("list", "").with_icon(Some(Icon::LIST))],
        vec![Tool::new("stop", "Stop"), Tool::new("more", "").with_icon(Some(Icon::MORE))],
    );
    title
}

#[test]
fn the_chats_above_lead_back_and_the_buttons_say_their_ids() {
    let mut shown = Shown::new(title(), LINE);
    let font = Font::ui();
    let way = shown.get::<ChatTitle>().way_place(&font, LINE).expect("a way back");
    // The arrow at its start as well as the name lead there.
    for at in [Vec2::new(way.x + 3.0, way.center().y), way.center()] {
        shown.press(MouseButton::Left, at);
        assert_eq!(shown.get::<ChatTitle>().take_events(), [ChatTitleEvent::Above(7)]);
    }
    for id in ["list", "stop", "more"] {
        let place = shown.get::<ChatTitle>().tool_place(&font, LINE, id).expect(id);
        shown.press(MouseButton::Left, place.center());
        assert_eq!(shown.get::<ChatTitle>().take_events(), [ChatTitleEvent::Tool(id.to_owned())]);
    }
    let name = shown.get::<ChatTitle>().way_place(&font, LINE).expect("the way").right() + 40.0;
    shown.press(MouseButton::Left, Vec2::new(name, 20.0));
    assert_eq!(shown.get::<ChatTitle>().take_events(), []);
}

#[test]
fn the_arrow_keys_go_over_the_whole_line() {
    let mut shown = Shown::new(title(), LINE);
    let mut said = Vec::new();
    for key in [Key::End, Key::Left, Key::Left, Key::Left, Key::Left, Key::Left, Key::Right] {
        shown.key(key);
        shown.key(Key::Enter);
        said.extend(shown.get::<ChatTitle>().take_events());
    }
    let tool = |id: &str| ChatTitleEvent::Tool(id.to_owned());
    assert_eq!(said, [tool("stop"), ChatTitleEvent::Above(7), tool("list"), tool("list"), tool("list"), tool("list"), ChatTitleEvent::Above(7)]);
}

#[test]
fn a_chat_of_its_own_has_no_way_back_and_a_narrow_line_keeps_the_name() {
    let font = Font::ui();
    let mut title = title();
    let narrow = Rect { width: 420.0, ..LINE };
    let way = title.way_place(&font, narrow).expect("a way");
    let stop = title.tool_place(&font, narrow, "stop").expect("the button");
    assert!(way.right() + 60.0 < stop.x, "{way:?} leaves no room before {stop:?}");
    title.set(&[], "Sprinting while crouching", "", Tone::Neutral);
    assert_eq!(title.way_place(&font, LINE), None);
}

const SIDE: Rect = Rect { x: 0.0, y: 0.0, width: 470.0, height: 420.0 };

fn card(id: u64, name: &str) -> ChatCard {
    ChatCard {
        id,
        name: name.to_owned(),
        when: "Codex, 40 s".to_owned(),
        task: "Write a test in Tests.hor. Hold sprint and crouch for a second in the scene Main, the player has to be slower than 2.5 m/s. Leave the script alone.".to_owned(),
        says: "wants to run hidl test scripts/Tests.hor".to_owned(),
        tone: Tone::Warning,
        notes: vec![("6 200 tokens".to_owned(), Ink::default()), ("+8".to_owned(), Ink::Tone(Tone::Success))],
        ..ChatCard::default()
    }
}

fn work(many: u64) -> ChatWork {
    let mut work = ChatWork::new();
    work.set_head("4 min of work", vec![Tool::new("stop", "Stop All")]);
    let cards = (1..=many).map(|id| card(id, &format!("Agent {id}"))).collect();
    let copies = ChatCards { name: "Copies of This Chat".to_owned(), cards: vec![ChatCard { id: 90, name: "Another try".to_owned(), ..ChatCard::default() }] };
    work.set(vec![ChatCards { name: String::new(), cards }, copies], None, "Up to 4 agents work for a chat at once.");
    work
}

#[test]
fn a_card_opens_with_a_press_and_asks_for_its_menu_with_the_other_button() {
    let mut shown = Shown::new(work(2), SIDE);
    let font = Font::ui();
    let place = shown.get::<ChatWork>().place(&font, SIDE, 2).expect("the second card");
    assert!(place.height > 100.0 && place.height < 160.0, "two lines of the task and one of what it says: {place:?}");
    shown.press(MouseButton::Left, place.center());
    assert_eq!(shown.get::<ChatWork>().take_events(), [ChatWorkEvent::Open(2)]);
    shown.press(MouseButton::Right, place.center());
    assert_eq!(shown.get::<ChatWork>().take_events(), [ChatWorkEvent::Menu(2, place.center())]);
    let stop = shown.get::<ChatWork>().tool_place(&font, SIDE, "stop").expect("the button");
    shown.press(MouseButton::Left, stop.center());
    assert_eq!(shown.get::<ChatWork>().take_events(), [ChatWorkEvent::Tool("stop".to_owned())]);
}

#[test]
fn the_keyboard_goes_from_card_to_card_and_they_come_into_view() {
    let mut shown = Shown::new(work(50), SIDE);
    let font = Font::ui();
    for _ in 0..30 {
        shown.key(Key::Down);
    }
    shown.key(Key::Enter);
    assert_eq!(shown.get::<ChatWork>().take_events(), [ChatWorkEvent::Open(30)]);
    let place = shown.get::<ChatWork>().place(&font, SIDE, 30).expect("the card");
    assert!(place.y >= 50.0 && place.bottom() <= SIDE.bottom() + 1.0, "{place:?}");
    shown.key(Key::Menu);
    let said = shown.get::<ChatWork>().take_events();
    assert!(matches!(said[..], [ChatWorkEvent::Menu(30, _)]), "{said:?}");
    // The buttons stand above the first card.
    shown.key(Key::Home);
    shown.key(Key::Up);
    shown.key(Key::Enter);
    assert_eq!(shown.get::<ChatWork>().take_events(), [ChatWorkEvent::Tool("stop".to_owned())]);
    shown.key(Key::Down);
    shown.key(Key::Enter);
    assert_eq!(shown.get::<ChatWork>().take_events(), [ChatWorkEvent::Open(1)]);
    shown.after(0.1, InputEvent::Modifiers(Modifiers { shift: true, ..Modifiers::default() }));
    shown.key(Key::F10);
    assert_eq!(shown.get::<ChatWork>().take_events().len(), 1);
}

#[test]
fn a_long_text_ends_with_dots_in_its_last_line() {
    let font = Font::ui();
    let said = "one two three four five six seven eight nine ten eleven twelve";
    let all = parts::wrap(&font, said, 14.0, 120.0);
    assert!(all.len() > 3 && all.iter().all(|line| font.measure(line, 14.0).x <= 120.0), "{all:?}");
    assert_eq!(all.join(" "), said);
    let some = parts::wrap_some(&font, said, 14.0, 120.0, 2);
    assert_eq!((some.len(), &some[0]), (2, &all[0]));
    assert!(some[1].ends_with('\u{2026}') && font.measure(&some[1], 14.0).x <= 120.0, "{some:?}");
    // A word wider than the line goes on in the next one, and a break stays a break.
    let path = parts::wrap(&font, "D:/a/very/long/path/without/a/single/space\nnext", 14.0, 80.0);
    assert!(path.len() > 3 && path.last().is_some_and(|last| last == "next"), "{path:?}");
    assert_eq!(parts::wrap_some(&font, "", 14.0, 80.0, 2), [""]);
}

#[test]
fn both_say_what_they_show_to_somebody_who_doesnt_see_it() {
    let line = title().access_node(LINE).expect("the line says something");
    assert_eq!(line.find(Role::Heading, "A test for it").expect("the name").description, "Codex, began 10:33");
    assert!(line.find(Role::Link, "Sprinting while crouching").is_some() && line.find(Role::Button, "Stop").is_some(), "{line:?}");
    let cards = work(3).access_node(SIDE).expect("the cards say something");
    let second = cards.find(Role::ListBoxOption, "Agent 2").expect("a card");
    assert_eq!((second.value.as_str(), second.place), ("wants to run hidl test scripts/Tests.hor", Some((1, 4))));
    assert!(second.description.contains("the player has to be slower") && second.description.ends_with("6 200 tokens, +8"), "{second:?}");
    assert!(cards.find(Role::Heading, "Copies of This Chat").is_some() && cards.find(Role::Button, "Stop All").is_some(), "{cards:?}");
}

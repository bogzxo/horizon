//! The list of chats with the chats that belong to others.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, Key, Modifiers, MouseButton};
use horizon_layout::{Fill, Style};
use horizon_ui::accessibility::Role;
use horizon_ui::chat::{ChatGroup, ChatList, ChatListEvent, ChatRow, ChatSummary};
use horizon_ui::theme::Tone;
use horizon_ui::{Ui, WidgetId};

const ROOM: Rect = Rect { x: 0.0, y: 0.0, width: 320.0, height: 900.0 };

struct Shown {
    ui: Ui,
    id: WidgetId,
    input: InputState,
    time: f64,
}

fn chat(id: u64, name: &str) -> ChatRow {
    ChatRow { id, name: name.to_owned(), says: "an answer".to_owned(), when: "9:12".to_owned(), ..ChatRow::default() }
}

fn agent(id: u64, of: u64, name: &str, is_busy: bool) -> ChatRow {
    ChatRow { of: Some(of), is_busy, ..chat(id, name) }
}

/// Two chats at work of which the first has agents, one of them with an agent of its own, and an old one.
fn rows(is_busy: bool) -> Vec<ChatRow> {
    let holds = ChatSummary { name: "2 agents,".to_owned(), note: "1 needs you".to_owned(), tone: Tone::Warning, more: "1 at work".to_owned() };
    vec![
        ChatRow { holds: holds.clone(), ..chat(1, "The gate") },
        agent(11, 1, "Where it opens", false),
        ChatRow { holds, ..agent(12, 1, "A test for it", is_busy) },
        agent(121, 12, "The scenes", false),
        chat(2, "The lamp"),
        ChatRow { group: 1, ..chat(3, "The beam") },
    ]
}

impl Shown {
    fn new(rows: Vec<ChatRow>, shown: Option<u64>) -> Self {
        let mut list = ChatList::new();
        let group = |name: &str, starts_closed| ChatGroup { name: name.to_owned(), starts_closed, ..ChatGroup::default() };
        list.set_groups(vec![group("At work", false), group("Before today", true)]);
        list.set_rows(rows, shown, false);
        let mut ui = Ui::new();
        let id = ui.add(list);
        ui.set_style(id, Style { fill: Fill::Both, ..Style::default() });
        ui.set_focus(Some(id));
        let mut shown = Self { ui, id, input: InputState::default(), time: 0.0 };
        shown.after(1.0, InputEvent::moved(Vec2::new(-5.0, -5.0)));
        shown
    }

    fn list(&mut self) -> &mut ChatList {
        self.ui.get_mut(self.id).expect("the list")
    }

    fn after(&mut self, seconds: f64, event: InputEvent) {
        self.time += seconds;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, ROOM, 0.02);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
    }

    fn press(&mut self, button: MouseButton, at: Vec2) -> Vec<ChatListEvent> {
        self.after(1.0, InputEvent::moved(at));
        for down in [true, false] {
            self.after(0.05, InputEvent::mouse(button, down, at));
        }
        self.list().take_events()
    }

    fn key(&mut self, key: Key) -> Vec<ChatListEvent> {
        self.after(0.1, InputEvent::key(key, true));
        self.after(0.1, InputEvent::key(key, false));
        self.list().take_events()
    }

    /// The names of the lines from the top down.
    fn lines(&mut self) -> Vec<String> {
        self.list().lines().iter().map(|line| line.name.clone()).collect()
    }

    fn middle(&mut self, name: &str) -> Vec2 {
        let at = self.lines().iter().position(|line| line == name).unwrap_or_else(|| panic!("no line {name}"));
        self.list().place(ROOM, at).center()
    }
}

#[test]
fn what_belongs_to_a_chat_is_open_while_something_goes_on_there() {
    let mut shown = Shown::new(rows(true), Some(2));
    let open = ["At work", "The gate", "2 agents,", "Where it opens", "A test for it", "2 agents,", "The lamp", "Before today"];
    assert_eq!(shown.lines(), open, "the agents of an agent that has nothing to do stay folded");
    // All are done, so they fold by themselves.
    shown.list().set_rows(rows(false), Some(2), false);
    assert_eq!(shown.lines(), ["At work", "The gate", "2 agents,", "The lamp", "Before today"]);
    // One of them is shown now.
    shown.list().set_rows(rows(false), Some(121), false);
    assert_eq!(shown.lines().len(), 9);
    assert_eq!(shown.list().chosen(), [121]);
}

#[test]
fn what_the_person_folds_or_opens_stays_that_way() {
    let mut shown = Shown::new(rows(true), Some(2));
    let line = shown.middle("2 agents,");
    let more = |shown: &mut Shown| shown.list().lines()[2].says.clone();
    assert_eq!(more(&mut shown), []);
    assert_eq!(shown.press(MouseButton::Left, line), []);
    assert_eq!(shown.lines(), ["At work", "The gate", "2 agents,", "The lamp", "Before today"]);
    assert_eq!(more(&mut shown), [("1 at work".to_owned(), Tone::Neutral)], "it says what isn't shown any more");
    let mut busier = rows(true);
    busier[1].is_busy = true;
    shown.list().set_rows(busier, Some(2), false);
    assert_eq!(shown.lines().len(), 5);
    shown.press(MouseButton::Left, line);
    shown.list().set_rows(rows(false), Some(2), false);
    assert_eq!(shown.lines().len(), 8, "opened by hand it stays when all are done");
    // What is searched for is all open, and the old ones too.
    shown.list().set_rows(rows(false), Some(2), true);
    assert_eq!(shown.lines().len(), 10);
    shown.list().set_rows(rows(false), Some(2), false);
    assert_eq!(shown.lines().len(), 8);
}

#[test]
fn a_press_opens_a_chat_and_the_middle_button_closes_it() {
    let mut shown = Shown::new(rows(true), Some(2));
    let test = shown.middle("A test for it");
    assert_eq!(shown.press(MouseButton::Left, test), [ChatListEvent::Open(12)]);
    assert_eq!(shown.press(MouseButton::Middle, test), [ChatListEvent::Close(12)]);
    let cross = Vec2::new(ROOM.width - 22.0, test.y - 8.0);
    assert_eq!(shown.press(MouseButton::Left, cross), [ChatListEvent::Close(12)]);
    let head = shown.middle("Before today");
    assert_eq!(shown.press(MouseButton::Left, head), []);
    assert_eq!(shown.lines().last().map(String::as_str), Some("The beam"));
}

#[test]
fn the_arrows_go_into_what_belongs_to_a_chat_and_back() {
    let mut shown = Shown::new(rows(false), Some(1));
    assert_eq!(shown.lines().len(), 5);
    shown.key(Key::Right);
    assert_eq!(shown.lines().len(), 8, "it opens");
    for _ in 0..2 {
        shown.key(Key::Right);
    }
    assert_eq!(shown.key(Key::Enter), [ChatListEvent::Open(11)]);
    shown.key(Key::Left);
    assert_eq!(shown.key(Key::Enter), [ChatListEvent::Open(1)]);
    shown.key(Key::Left);
    assert_eq!(shown.lines().len(), 5, "it folds again");
}

#[test]
fn the_right_button_asks_for_the_menu_of_what_is_chosen() {
    let mut shown = Shown::new(rows(true), Some(2));
    let [first, second, lamp] = ["Where it opens", "A test for it", "The lamp"].map(|name| shown.middle(name));
    assert_eq!(shown.press(MouseButton::Right, lamp), [ChatListEvent::Menu(vec![2], lamp)]);
    shown.press(MouseButton::Left, first);
    let is_mac = cfg!(target_os = "macos");
    let primary = Modifiers { control: !is_mac, super_key: is_mac, ..Modifiers::default() };
    shown.after(0.1, InputEvent::Modifiers(primary));
    assert_eq!(shown.press(MouseButton::Left, second), []);
    shown.after(0.1, InputEvent::Modifiers(Modifiers::default()));
    assert_eq!(shown.press(MouseButton::Right, second), [ChatListEvent::Menu(vec![11, 12], second)]);
    assert_eq!(shown.press(MouseButton::Right, lamp), [ChatListEvent::Menu(vec![2], lamp)], "it isn't one of them");
    // The line that stands for agents has the menu of their chat.
    let summary = shown.middle("2 agents,");
    assert_eq!(shown.press(MouseButton::Right, summary), [ChatListEvent::Menu(vec![1], summary)]);
    assert!(matches!(shown.key(Key::Menu)[..], [ChatListEvent::Menu(ref of, _)] if of == &[1]));
}

#[test]
fn shift_takes_all_chats_up_to_another_line() {
    let mut shown = Shown::new(rows(false), Some(1));
    shown.list().go_to_list();
    shown.after(0.1, InputEvent::key(Key::ShiftLeft, true));
    // The line of what belongs to the first chat is passed over, it is no chat.
    shown.key(Key::Down);
    shown.key(Key::Down);
    assert_eq!(shown.list().chosen(), [1, 2]);
    shown.key(Key::Up);
    shown.key(Key::Up);
    assert_eq!(shown.list().chosen(), [1], "and gives them back");
    shown.key(Key::Down);
    shown.key(Key::Down);
    shown.after(0.1, InputEvent::key(Key::ShiftLeft, false));
    let at = shown.middle("The lamp");
    let menu = shown.press(MouseButton::Right, at);
    assert!(matches!(&menu[..], [ChatListEvent::Menu(chosen, _)] if *chosen == [1, 2]), "{menu:?}");
    // Without Shift it is one again, past the line that is no chat.
    shown.key(Key::Up);
    shown.key(Key::Up);
    assert_eq!(shown.list().chosen(), [1]);
}

#[test]
fn a_chat_gets_another_name_where_it_stands() {
    let mut shown = Shown::new(rows(true), Some(12));
    shown.key(Key::F2);
    shown.after(0.1, InputEvent::Text("A test for the gate".to_owned()));
    assert_eq!(shown.key(Key::Enter), [ChatListEvent::Rename(12, "A test for the gate".to_owned())]);
    shown.key(Key::F2);
    shown.after(0.1, InputEvent::Text("Nothing".to_owned()));
    assert_eq!(shown.key(Key::Escape), []);
    // One in a folded part is brought to light first.
    shown.list().rename(3);
    shown.after(0.1, InputEvent::Text("The other beam".to_owned()));
    assert_eq!(shown.key(Key::Enter), [ChatListEvent::Rename(3, "The other beam".to_owned())]);
}

#[test]
fn the_field_to_search_in_says_what_is_typed() {
    let mut shown = Shown::new(rows(true), Some(2));
    let sign = Vec2::new(ROOM.width - 8.0 - 28.0 * 1.5 - 2.0, 20.0);
    assert_eq!(shown.press(MouseButton::Left, sign), []);
    shown.after(0.1, InputEvent::Text("gate".to_owned()));
    assert_eq!(shown.list().take_events(), [ChatListEvent::Search("gate".to_owned())]);
    shown.key(Key::Down);
    assert_eq!(shown.key(Key::Enter), [ChatListEvent::Open(1)]);
    assert_eq!(shown.press(MouseButton::Left, sign), [ChatListEvent::Search(String::new())]);
    assert!(!shown.list().is_searching());
    let add = Vec2::new(ROOM.width - 8.0 - 14.0, 20.0);
    assert_eq!(shown.press(MouseButton::Left, add), [ChatListEvent::New]);
}

#[test]
fn many_agents_are_laid_out_only_when_something_changed() {
    let mut rows = vec![chat(1, "The gate")];
    rows.extend((0..2000).map(|at| agent(100 + at, 1, "One of many", true)));
    let mut shown = Shown::new(rows.clone(), Some(1));
    let began = std::time::Instant::now();
    for _ in 0..200 {
        shown.list().set_rows(rows.clone(), Some(1), false);
    }
    let took = began.elapsed();
    assert!(took.as_millis() < 2000, "200 times the same took {took:?}");
    assert_eq!(shown.lines().len(), 2003);
}

#[test]
fn the_tree_says_itself_to_somebody_who_doesnt_see_it() {
    let shown = Shown::new(rows(true), Some(12));
    let all = shown.ui.access_tree();
    let found = |role, name: &str| all.iter().find_map(|node| node.find(role, name)).unwrap_or_else(|| panic!("{name} in {all:?}"));
    let tree = found(Role::Tree, "Chats");
    let chat = tree.find(Role::TreeItem, "A test for it").expect("the agent");
    assert_eq!((chat.description.as_str(), chat.is_selected), ("an answer, 9:12", true));
    let folds: Vec<_> = tree.children.iter().filter_map(|line| Some((line.name.as_str(), line.is_expanded?))).collect();
    assert_eq!(folds, [("At work", true), ("2 agents,", true), ("2 agents,", false), ("Before today", false)]);
    assert!(found(Role::Button, "New Chat").place.is_none() && found(Role::Button, "Delete Chat").bounds.width > 0.0);
    assert!(all.iter().all(|node| node.nameless().is_empty()), "{all:?}");
}

//! What was said in a chat. The tests count: what is laid out, what is allocated and how far something moves.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, Key, MouseButton, Scroll};
use horizon_layout::{Fill, Style};
use horizon_ui::accessibility::Role;
use horizon_ui::chat::{ChatEntry, ChatPart, ChatQuestion, ChatStep, ChatTranscript, ChatTranscriptEvent};
use horizon_ui::{Ui, WidgetId};

const ROOM: Rect = Rect { x: 0.0, y: 0.0, width: 900.0, height: 700.0 };
/// More rows than fit into the room.
const IN_SIGHT: usize = 30;

struct Shown {
    ui: Ui,
    id: WidgetId,
    input: InputState,
    time: f64,
}

fn step(says: &str, answer: &str) -> ChatEntry {
    ChatEntry::Step(ChatStep { icon: "file", says: says.to_owned(), answer: answer.to_owned(), ..ChatStep::default() })
}

fn own(says: &str) -> ChatEntry {
    ChatEntry::Own { says: says.to_owned(), above: String::new(), named: Vec::new() }
}

/// A chat as they are: a message, a few rows of work, and an answer with a list and some code.
fn entries(many: usize) -> Vec<ChatEntry> {
    let entry = |at: usize| match at % 5 {
        0 => own(&format!("Why does the gate {at} stay open?")),
        1 | 2 => step(&format!("Read `Gate{at}.hor`"), &"a line of the file\n".repeat(12)),
        3 => step("Ran the tests", ""),
        _ => ChatEntry::Answer(format!(
            "The gate **{at}** waits for a signal that never comes. Here is where it is sent:\n\n- in `Lever.hor`\n- in `Lamp.hor`\n\n```hidl\nvoid open()\n{{\n    is_open = true\n}}\n```\n\n{}",
            "One more sentence, which is long enough to need more than one row in the column of a chat. ".repeat(at % 4 + 1)
        )),
    };
    (0..many).map(entry).collect()
}

fn question(id: u64) -> ChatQuestion {
    let answers = ["Allow", "Always Allow", "Don't Allow"].map(|name| (name.to_owned(), String::new()));
    ChatQuestion { id, asks: "May it run this command?".to_owned(), code: "cargo test".to_owned(), answers: answers.to_vec(), has_no: true, ..ChatQuestion::default() }
}

impl Shown {
    fn new(entries: Vec<ChatEntry>, is_busy: bool) -> Self {
        let mut said = ChatTranscript::new();
        said.set(Some(1), entries, Vec::new(), is_busy);
        let mut ui = Ui::new();
        let id = ui.add(said);
        ui.set_style(id, Style { fill: Fill::Both, ..Style::default() });
        ui.set_focus(Some(id));
        let mut shown = Self { ui, id, input: InputState::default(), time: 0.0 };
        shown.after(1.0, InputEvent::moved(Vec2::new(-5.0, -5.0)));
        shown
    }

    fn said(&mut self) -> &mut ChatTranscript {
        self.ui.get_mut(self.id).expect("the chat")
    }

    fn after(&mut self, seconds: f64, event: InputEvent) {
        self.time += seconds;
        self.input.push_at(self.time, event);
        self.frame(0.02);
    }

    fn frame(&mut self, dt: f32) {
        self.ui.update(&self.input, ROOM, dt);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
    }

    fn wheel(&mut self, by: f32) {
        self.after(0.3, InputEvent::moved(ROOM.center()));
        self.after(0.3, InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, by))));
    }

    /// Until nothing moves any more.
    fn settle(&mut self) {
        (0..60).for_each(|_| self.frame(0.02));
    }

    fn press(&mut self, at: Vec2) -> Vec<ChatTranscriptEvent> {
        self.after(1.0, InputEvent::moved(at));
        for down in [true, false] {
            self.after(0.05, InputEvent::mouse(MouseButton::Left, down, at));
        }
        self.said().take_events()
    }

    fn key(&mut self, key: Key) -> Vec<ChatTranscriptEvent> {
        self.after(0.1, InputEvent::key(key, true));
        self.after(0.1, InputEvent::key(key, false));
        self.said().take_events()
    }

    fn place(&mut self, entry: usize) -> Rect {
        self.said().place(ROOM, entry).expect("an entry")
    }

    /// The entry in the middle of the room.
    fn middle(&mut self) -> usize {
        match self.said().part_at(ROOM, ROOM.center() + Vec2::new(300.0, 0.0)) {
            Some(ChatPart::Entry(entry) | ChatPart::Code { entry, .. }) => entry,
            // It is between two of them.
            None => match self.said().part_at(ROOM, ROOM.center() + Vec2::new(300.0, 14.0)) {
                Some(ChatPart::Entry(entry) | ChatPart::Code { entry, .. }) => entry,
                None => panic!("nothing in the middle"),
            },
        }
    }
}

#[test]
fn a_long_chat_costs_as_much_as_what_is_in_sight() {
    let mut shown = Shown::new(entries(1000), false);
    let laid_out = shown.said().laid_out();
    assert!(laid_out > 2 && laid_out < IN_SIGHT, "{laid_out} of 1000");
    let last = shown.place(999);
    assert!(last.bottom() < ROOM.bottom() && last.bottom() > ROOM.bottom() - 40.0, "it begins at its end: {last:?}");
    for at in 0..40 {
        shown.after(0.02, InputEvent::moved(Vec2::new(300.0 + at as f32, 40.0 + at as f32 * 15.0)));
    }
    assert_eq!(shown.said().laid_out(), laid_out, "the pointer changes nothing");
    let far = shown.place(2);
    assert!(far.y < -20_000.0, "{far:?}");
    assert_eq!(shown.said().laid_out(), laid_out, "how far something is doesn't need it");
}

#[test]
fn the_length_of_a_chat_doesnt_count_while_the_pointer_moves() {
    let counted = |many: usize| {
        let mut shown = Shown::new(entries(many), false);
        let moved = |shown: &mut Shown| {
            for at in 0..20 {
                shown.after(0.02, InputEvent::moved(Vec2::new(300.0, 100.0 + (at % 2) as f32)));
            }
        };
        moved(&mut shown);
        allocation_counter::measure(|| moved(&mut shown)).count_total
    };
    let [short, long] = [50, 5000].map(counted);
    // The end of both is the same, so they have the same in sight.
    assert!(long <= short + short / 10, "{long} allocations with 5000 entries, {short} with 50");
}

#[test]
fn only_the_answer_that_grows_is_laid_out_again() {
    let mut shown = Shown::new(entries(1000), true);
    let before = shown.said().laid_out();
    let mut text = "The gate opens now.".to_owned();
    for at in 0..60 {
        shown.said().put(1000, ChatEntry::Answer(text.clone()));
        shown.frame(0.006);
        text.push_str(if at % 9 == 0 { "\n\n" } else { " A few more words of it." });
    }
    assert_eq!(shown.said().laid_out(), before + 60);
    let last = shown.place(1000);
    assert!(last.bottom() < ROOM.bottom(), "the end stays in sight: {last:?}");
    // The same once more costs nothing.
    let same = shown.said().entries()[1000].clone();
    shown.said().put(1000, same);
    shown.frame(0.006);
    assert_eq!(shown.said().laid_out(), before + 60);
}

#[test]
fn a_chat_that_grows_below_what_is_read_doesnt_move_it() {
    let mut shown = Shown::new(entries(300), true);
    shown.wheel(20.0);
    shown.settle();
    let entry = shown.middle();
    let before = shown.place(entry);
    for many in 1..30 {
        shown.said().put(300, ChatEntry::Answer("One more line of an answer.\n\n".repeat(many)));
        shown.frame(0.006);
        assert_eq!(shown.place(entry), before);
    }
}

#[test]
fn the_wheel_moves_everything_as_far_as_it_was_turned() {
    let mut shown = Shown::new(entries(600), false);
    let end = shown.place(599);
    for _ in 0..12 {
        let entry = shown.middle();
        let mut before = shown.place(entry).y;
        let begins = before;
        shown.wheel(4.0);
        for _ in 0..60 {
            let now = shown.place(entry).y;
            assert!(now >= before - 0.01 && now - before < 200.0, "it jumped from {before} to {now}");
            before = now;
            shown.frame(0.02);
        }
        assert!((before - begins - 4.0 * 3.0 * 22.0).abs() < 1.0, "from {begins} to {before}");
    }
    for _ in 0..13 {
        shown.wheel(-4.0);
        shown.settle();
    }
    assert_eq!(shown.place(599), end);
    // It is at its end again, so it stays there.
    shown.said().put(600, own("And the other one?"));
    shown.frame(0.02);
    assert!(shown.place(600).bottom() < ROOM.bottom());
}

#[test]
fn a_row_opens_where_it_stands() {
    let mut shown = Shown::new(entries(8), false);
    shown.key(Key::Home);
    let row = shown.place(6);
    assert_eq!(shown.press(Vec2::new(row.x + 60.0, row.y + 10.0)), []);
    let open = shown.place(6);
    assert_eq!((open.y, open.height > row.height + 100.0), (row.y, true), "{row:?} {open:?}");
    shown.press(Vec2::new(row.x + 60.0, row.y + 10.0));
    assert_eq!(shown.place(6), row);
}

#[test]
fn the_last_row_opens_downwards_too() {
    let mut chat = entries(200);
    chat.push(step("Read `Last.hor`", &"a line\n".repeat(20)));
    let mut shown = Shown::new(chat, false);
    let row = shown.place(200);
    shown.press(Vec2::new(row.x + 60.0, row.y + 10.0));
    assert_eq!(shown.place(200).y, row.y, "what is opened begins where it was");
    // From there on it doesn't follow the end.
    shown.said().put(201, own("Go on"));
    shown.frame(0.02);
    assert_eq!(shown.place(200).y, row.y);
}

#[test]
fn the_arrows_go_over_what_can_be_pressed_and_bring_it_into_sight() {
    let mut shown = Shown::new(entries(400), false);
    let laid_out = shown.said().laid_out();
    for _ in 0..60 {
        shown.key(Key::Up);
    }
    let tree = shown.ui.access_tree();
    assert!(tree.iter().all(|node| node.nameless().is_empty()));
    let now = shown.said().laid_out();
    assert!(now > laid_out && now < 200, "only what it went over: {now}");
    shown.key(Key::Home);
    assert_eq!(shown.place(0).y, 14.0);
    shown.key(Key::PageDown);
    assert_eq!(shown.place(0).y, 14.0 - (ROOM.height - 44.0));
    shown.key(Key::PageUp);
    assert_eq!(shown.place(0).y, 14.0);
    shown.key(Key::End);
    assert!(shown.place(399).bottom() < ROOM.bottom());
}

#[test]
fn a_question_stands_at_the_end_and_is_answered_there() {
    let mut shown = Shown::new(entries(40), true);
    shown.said().ask(vec![question(7), question(8)], true);
    shown.frame(0.02);
    let tree = shown.ui.access_tree();
    let card = |tree: &[horizon_ui::accessibility::AccessNode], at: usize| {
        let mut cards = Vec::new();
        for node in tree {
            cards.extend(node.children.iter().filter(|node| node.role == Role::AlertDialog).cloned());
            cards.extend(node.children.iter().flat_map(|node| &node.children).filter(|node| node.role == Role::AlertDialog).cloned());
        }
        cards.swap_remove(at)
    };
    let second = card(&tree, 1);
    assert!(second.bounds.bottom() < ROOM.bottom());
    let allow = second.children.iter().find(|node| node.name == "Allow").expect("a button").bounds;
    assert_eq!(shown.press(allow.center()), [ChatTranscriptEvent::Answer { question: 8, answer: 0 }]);
    assert!(shown.said().give_answer(), "Enter gives the careful one to the first");
    assert_eq!(shown.said().take_events(), [ChatTranscriptEvent::Answer { question: 7, answer: 2 }]);
}

#[test]
fn only_what_is_in_sight_beats() {
    let mut shown = Shown::new(entries(300), true);
    shown.settle();
    shown.ui.take_smooth_requested();
    let drawn = |shown: &mut Shown| {
        (0..10).filter(|_| {
            shown.ui.update(&shown.input, ROOM, 0.02);
            let is_drawn = shown.ui.needs_redraw();
            shown.input.end_frame();
            shown.ui.draw(&mut Canvas::new(), 1.0);
            is_drawn
        }).count()
    };
    assert_eq!(drawn(&mut shown), 10, "the points at the end");
    shown.key(Key::Home);
    shown.settle();
    assert_eq!(drawn(&mut shown), 0, "nobody sees them from up here");
}

#[test]
fn another_chat_is_seen_from_its_end() {
    let mut shown = Shown::new(entries(300), false);
    shown.key(Key::Home);
    shown.said().set(Some(2), entries(500), Vec::new(), false);
    shown.frame(0.02);
    assert!(shown.place(499).bottom() < ROOM.bottom());
    // Fewer entries than before in the same chat, as after going back in it.
    shown.said().cut(3);
    shown.frame(0.02);
    assert_eq!(shown.place(0).y, 14.0);
    assert_eq!(shown.said().entries().len(), 3);
}

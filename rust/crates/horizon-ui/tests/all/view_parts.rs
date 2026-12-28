//! The parts of a view for something that is written and sent off: a row, a text of several lines, the main buttons, a graph beside
//! a list, and a card that asks.

use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, Key, Modifiers, MouseButton, Phase, Pointer, Scroll};
use horizon_layout::{Fill, Style};
use horizon_ui::controls::{RowFace, Tool};
use horizon_ui::lists::{Lead, LineGraph, ListLine};
use horizon_ui::look::{Icon, Variant};
use horizon_ui::menus::MenuEntries;
use horizon_ui::notices::{NoticeCard, Pressed, Words};
use horizon_ui::theme::Tone;
use horizon_ui::view::{Area, Asks, Parts, Rows, Said, Spot, View, ViewModel};
use horizon_ui::{EventCtx, Ui, Widget, WidgetId};

const BRANCH: &str = "branch";
const MESSAGE: &str = "message";
const SEND: &str = "send";
const LINES: &str = "lines";
const CARD: &str = "card";

#[derive(Default)]
struct Letter {
    /// Whose text it is.
    of: String,
    text: String,
    older: Vec<&'static str>,
    caret: usize,
    /// The number of the card, and whether it asks.
    card: Option<(u64, bool)>,
    said: Vec<(&'static str, Said)>,
    asks: Asks,
}

impl ViewModel for Letter {
    type Pick = &'static str;

    fn build(&self, parts: &mut Parts) {
        parts.row(
            BRANCH,
            RowFace {
                is_live: true,
                says: ("nothing to push".to_owned(), Tone::Neutral),
                ..RowFace::default()
            },
        );
        parts.area(
            MESSAGE,
            Area {
                text: &self.text,
                of: &self.of,
                hint: "Message",
                recalls: true,
                ..Area::default()
            },
        );
        let send = Tool::new("send", "Send")
            .with_variant(Variant::Primary)
            .with_keys("Ctrl+Enter");
        let ways = Tool::arrow("ways").with_variant(Variant::Primary);
        parts.actions(
            SEND,
            vec![
                send,
                ways,
                Tool::new("away", "Throw Away").with_variant(Variant::Secondary),
            ],
        );
        parts.rule("rule");
        let line = |at: usize| ListLine {
            name: format!("letter {at}"),
            graph: Some(Rc::new(LineGraph {
                lanes: 1,
                leads: vec![Lead {
                    from: 0,
                    to: 0,
                    color: 0,
                }],
                ..LineGraph::default()
            })),
            ..ListLine::default()
        };
        parts.list(
            LINES,
            Rows::new(Rc::new((0..90).map(line).collect::<Vec<_>>())),
        );
        if let Some((serial, asks)) = self.card {
            parts.notice(CARD, serial, asks, || {
                let card =
                    NoticeCard::new(Words::of("Throw it away?"), Icon::WARNING, Tone::Warning);
                let card = card.with_choices(vec!["Throw Away".to_owned(), "Cancel".to_owned()]);
                if asks { card.that_asks(Some(1)) } else { card }
            });
        }
    }

    fn heard(&mut self, part: &'static str, said: Said, _ctx: &mut EventCtx) {
        match (part, &said) {
            (MESSAGE, Said::Typed(text)) => self.text.clone_from(text),
            (MESSAGE, Said::Left { is_up: true }) => {
                if let Some(older) = self.older.pop() {
                    older.clone_into(&mut self.text);
                }
            }
            (SEND, Said::Pressed(id)) if id == "ways" => self.asks.menu(SEND, 1),
            (CARD, Said::Answered(_)) => self.card = None,
            _ => {}
        }
        self.said.push((part, said));
    }

    fn asks(&mut self) -> &mut Asks {
        &mut self.asks
    }

    fn caret_went(&mut self, _area: &'static str, line: usize) {
        self.caret = line;
    }

    fn menu(&self, part: &'static str, _at: Option<usize>) -> MenuEntries<&'static str> {
        let mut menu = MenuEntries::new();
        if part == SEND {
            menu.add("Send Later", "later");
        }
        menu
    }
}

struct Shown {
    ui: Ui,
    id: WidgetId,
    input: InputState,
}

const ROOM: Rect = Rect::new(0.0, 0.0, 360.0, 640.0);

impl Shown {
    fn new(letter: Letter) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(View::of(letter));
        ui.set_style(
            id,
            Style {
                fill: Fill::Both,
                ..Style::default()
            },
        );
        ui.set_focus(Some(id));
        let mut shown = Self {
            ui,
            id,
            input: InputState::default(),
        };
        shown.frame();
        shown
    }

    fn view(&mut self) -> &mut View<Letter> {
        self.ui.get_mut(self.id).unwrap()
    }

    fn frame(&mut self) {
        self.ui.update(&self.input, ROOM, 1.0 / 60.0);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
    }

    fn after(&mut self, event: InputEvent) -> Vec<(&'static str, Said)> {
        self.input.push(event);
        self.frame();
        std::mem::take(&mut self.view().said)
    }

    fn key(&mut self, key: Key) -> Vec<(&'static str, Said)> {
        let mut said = self.after(InputEvent::key(key, true));
        said.extend(self.after(InputEvent::key(key, false)));
        said
    }

    fn types(&mut self, text: &str) {
        for letter in text.chars() {
            self.after(InputEvent::Text(letter.to_string()));
        }
    }

    fn press(&mut self, at: Vec2) -> Vec<(&'static str, Said)> {
        let mut said = self.after(InputEvent::moved(at));
        for phase in [Phase::Down, Phase::Up] {
            said.extend(self.after(InputEvent::Pointer(Pointer::mouse(
                phase,
                at,
                MouseButton::Left,
            ))));
        }
        said
    }

    fn place(&mut self, spot: Spot) -> Rect {
        self.view().place_of(ROOM, spot).unwrap()
    }
}

#[test]
fn a_text_grows_with_its_lines_and_belongs_to_somebody() {
    let mut shown = Shown::new(Letter {
        of: "a".to_owned(),
        ..Letter::default()
    });
    assert_eq!(
        shown.view().spot(),
        Some(Spot::Area(MESSAGE)),
        "it begins with the first text to type in"
    );
    let low = shown.place(Spot::Area(MESSAGE)).height;
    shown.types("one");
    shown.key(Key::Enter);
    shown.types("two");
    let view = shown.view();
    assert_eq!((view.text.as_str(), view.caret), ("one\ntwo", 1));
    assert!(shown.place(Spot::Area(MESSAGE)).height > low + 5.0);
    shown.key(Key::Up);
    assert_eq!(shown.view().caret, 0);
    // What somebody else needs isn't brought back by Undo.
    let view = shown.view();
    view.of = "b".to_owned();
    view.text = "mine".to_owned();
    shown.frame();
    let mac = cfg!(target_os = "macos");
    shown.after(InputEvent::Modifiers(Modifiers {
        control: !mac,
        super_key: mac,
        ..Modifiers::default()
    }));
    shown.key(Key::Z);
    shown.after(InputEvent::Modifiers(Modifiers::default()));
    assert_eq!(shown.view().text, "mine");
}

#[test]
fn up_at_the_beginning_of_a_text_asks_for_an_older_one() {
    let mut shown = Shown::new(Letter {
        older: vec!["first", "second"],
        ..Letter::default()
    });
    shown.types("new");
    assert!(
        shown.key(Key::Up).is_empty(),
        "it goes to the beginning of the line first"
    );
    shown.key(Key::Home);
    assert_eq!(shown.key(Key::Up), [(MESSAGE, Said::Left { is_up: true })]);
    assert_eq!(shown.view().text, "second");
    // The caret is at the beginning, so the same key goes on.
    shown.key(Key::Up);
    assert_eq!(shown.view().text, "first");
    shown.key(Key::End);
    assert_eq!(
        shown.key(Key::Down),
        [(MESSAGE, Said::Left { is_up: false })]
    );
}

#[test]
fn the_main_button_has_the_room_that_the_others_leave() {
    let mut shown = Shown::new(Letter::default());
    let place = |shown: &mut Shown, at| shown.view().button_place(ROOM, SEND, at).unwrap();
    let [send, ways, away] = [0, 1, 2].map(|at| place(&mut shown, at));
    let whole = shown.place(Spot::Bar(SEND));
    assert_eq!((send.x, away.right()), (whole.x, whole.right()));
    assert_eq!(ways.x - send.right(), 1.0, "the arrow is one piece with it");
    assert!(send.width > away.width && send.y == away.y);
    // Its arrow opens a menu below it, also with the keyboard alone.
    shown.key(Key::Tab);
    shown.key(Key::Right);
    assert_eq!(
        shown.key(Key::Enter),
        [(SEND, Said::Pressed("ways".to_owned()))]
    );
    let menu = shown.view().overlay_bounds(ROOM, ROOM).expect("a menu");
    assert!(menu.y >= ways.bottom());
    shown.key(Key::Escape);
    let row = shown.place(Spot::Row(BRANCH));
    assert_eq!(
        shown.press(row.center()),
        [(BRANCH, Said::Pressed(String::new()))]
    );
}

#[test]
fn a_question_comes_before_everything_else() {
    let mut shown = Shown::new(Letter::default());
    let before = shown.place(Spot::List(LINES));
    shown.view().card = Some((1, true));
    shown.frame();
    assert_eq!(shown.view().spot(), Some(Spot::Notice(CARD)));
    let (list, card) = (
        shown.place(Spot::List(LINES)),
        shown.place(Spot::Notice(CARD)),
    );
    assert!(list.bottom() < card.y && list.height < before.height && card.bottom() < ROOM.bottom());
    shown.types("x");
    assert_eq!(shown.view().text, "", "nothing is typed behind it");
    shown.key(Key::Left);
    assert_eq!(
        shown.key(Key::Enter),
        [(CARD, Said::Answered(Pressed::Choice(0)))]
    );
    assert_eq!(shown.view().spot(), Some(Spot::List(LINES)));

    // Whoever goes on with something else doesn't want it, and what they pressed still counts.
    shown.view().card = Some((2, true));
    shown.frame();
    let row = shown.place(Spot::Row(BRANCH));
    let said = shown.press(row.center());
    assert_eq!(
        said,
        [
            (CARD, Said::Answered(Pressed::Closed)),
            (BRANCH, Said::Pressed(String::new()))
        ]
    );

    // One that only tells something leaves the keyboard where it is.
    let area = shown.place(Spot::Area(MESSAGE));
    shown.press(area.center());
    shown.view().card = Some((3, false));
    shown.frame();
    shown.types("x");
    assert_eq!(shown.view().text, "x");
    assert!(shown.view().card.is_some());
}

#[test]
fn the_wheel_over_a_button_turns_the_list() {
    let mut shown = Shown::new(Letter::default());
    let button = shown.place(Spot::Bar(SEND)).center();
    shown.after(InputEvent::moved(button));
    let list = shown.place(Spot::List(LINES));
    let first = |shown: &mut Shown| {
        shown
            .view()
            .list(LINES)
            .unwrap()
            .in_sight(list)
            .next()
            .unwrap()
            .0
    };
    assert_eq!(first(&mut shown), 0);
    shown.after(InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, -5.0))));
    for _ in 0..60 {
        shown.frame();
    }
    assert!(first(&mut shown) > 3);
}

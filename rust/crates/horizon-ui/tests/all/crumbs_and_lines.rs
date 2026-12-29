//! The way to where one is, and a list of single lines.

use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{InputEvent, InputState, Key, MouseButton};
use horizon_layout::{Fill, Style};
use horizon_ui::controls::Breadcrumbs;
use horizon_ui::lists::{LineGraph, LineList, LinePart, LineSign, LineTool, LineValue, ListLine};
use horizon_ui::look::{Family, Icon, Ink, files};
use horizon_ui::theme::Tone;
use horizon_ui::{Action, Ui, Widget, WidgetId};

/// One widget that fills a place.
struct Shown {
    ui: Ui,
    id: WidgetId,
    room: Rect,
    input: InputState,
    time: f64,
}

impl Shown {
    fn new(widget: impl Widget + 'static, width: f32, height: f32) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(widget);
        ui.set_style(
            id,
            Style {
                fill: Fill::Both,
                ..Style::default()
            },
        );
        let mut shown = Self {
            ui,
            id,
            room: Rect::new(0.0, 0.0, width, height),
            input: InputState::default(),
            time: 0.0,
        };
        shown.after(1.0, InputEvent::moved(Vec2::new(-5.0, -5.0)));
        shown
    }

    fn after(&mut self, seconds: f64, event: InputEvent) {
        self.time += seconds;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, self.room, 0.02);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
    }

    fn press(&mut self, at: Vec2) -> Vec<Action> {
        self.after(1.0, InputEvent::moved(at));
        for down in [true, false] {
            self.after(0.05, InputEvent::mouse(MouseButton::Left, down, at));
        }
        self.said()
    }

    fn key(&mut self, key: Key) -> Vec<Action> {
        self.after(0.1, InputEvent::key(key, true));
        self.after(0.1, InputEvent::key(key, false));
        self.said()
    }

    fn said(&mut self) -> Vec<Action> {
        self.ui.drain_actions().map(|(_, action)| action).collect()
    }

    /// What a press says at each place along the middle, each answer once.
    fn along(&mut self) -> Vec<Action> {
        let mut all = Vec::new();
        let mut x = 1.0;
        while x < self.room.width {
            for said in self.press(Vec2::new(x, self.room.height * 0.5)) {
                if all.last() != Some(&said) {
                    all.push(said);
                }
            }
            x += 4.0;
        }
        all
    }
}

const WAY: [&str; 4] = [
    "a folder with a long name",
    "another long folder",
    "src",
    "main.rs",
];

#[test]
fn each_word_of_the_way_can_be_pressed() {
    let mut shown = Shown::new(Breadcrumbs::with_parts(WAY).bar(), 600.0, 30.0);
    assert_eq!(shown.along(), [0, 1, 2, 3].map(Action::Selected));
}

#[test]
fn where_the_way_does_not_fit_its_end_stays() {
    let mut shown = Shown::new(Breadcrumbs::with_parts(WAY).bar(), 170.0, 30.0);
    assert_eq!(
        shown.along(),
        [2, 3].map(Action::Selected),
        "the ellipsis goes nowhere"
    );
    let mut shown = Shown::new(Breadcrumbs::with_parts(WAY).bar(), 60.0, 30.0);
    assert_eq!(
        shown.along(),
        [Action::Selected(3)],
        "the last one is cut short"
    );
}

#[test]
fn the_arrow_keys_go_along_the_way() {
    let mut shown = Shown::new(Breadcrumbs::with_parts(WAY).bar(), 600.0, 30.0);
    shown.ui.set_focus(Some(shown.id));
    assert_eq!(shown.key(Key::Enter), [Action::Selected(3)]);
    shown.key(Key::Left);
    shown.key(Key::Left);
    assert_eq!(shown.key(Key::Enter), [Action::Selected(1)]);
    shown.key(Key::Home);
    shown.key(Key::Left);
    assert_eq!(shown.key(Key::Space), [Action::Selected(0)]);
}

fn lines(many: usize) -> Vec<ListLine> {
    (0..many)
        .map(|at| ListLine {
            name: format!("line {at}"),
            ..ListLine::default()
        })
        .collect()
}

#[test]
fn a_line_is_chosen_with_the_pointer_or_the_keys() {
    let mut list = LineList::new("Nothing here");
    list.set_lines(lines(5));
    let high = list.whole() / 5.0;
    let mut shown = Shown::new(list, 300.0, 200.0);
    assert_eq!(
        shown.press(Vec2::new(40.0, high * 1.5)),
        [Action::Selected(1)]
    );
    shown.ui.set_focus(Some(shown.id));
    assert!(
        shown.key(Key::Down).is_empty(),
        "a line is only taken with Enter"
    );
    assert_eq!(shown.key(Key::Enter), [Action::Selected(2)]);
    assert!(
        shown.press(Vec2::new(40.0, 195.0)).is_empty(),
        "there is no line"
    );
}

#[test]
fn a_heading_among_the_lines_is_never_the_chosen_one() {
    let mut list = LineList::new("Nothing here");
    let mut all = lines(5);
    for heading in [0, 2] {
        all[heading].is_label = true;
    }
    list.set_lines(all);
    let high = list.whole() / 5.0;
    let mut shown = Shown::new(list, 300.0, 200.0);
    assert!(shown.press(Vec2::new(40.0, high * 0.5)).is_empty());
    shown.ui.set_focus(Some(shown.id));
    for (key, chosen) in [(Key::Down, 1), (Key::Down, 3), (Key::Up, 1), (Key::Up, 1), (Key::End, 4), (Key::Home, 1)] {
        shown.key(key);
        assert_eq!(shown.key(Key::Enter), [Action::Selected(chosen)], "after {key:?}");
    }
}

#[test]
fn the_line_under_the_pointer_has_its_button() {
    let mut list = LineList::new("Nothing here").with_offer("Bring Back");
    list.set_lines(lines(3));
    let mut shown = Shown::new(list, 300.0, 100.0);
    assert_eq!(
        shown.press(Vec2::new(280.0, 12.0)),
        [Action::Custom("0".into())]
    );
    assert_eq!(shown.press(Vec2::new(40.0, 12.0)), [Action::Selected(0)]);
}

#[test]
fn the_chosen_line_comes_into_view() {
    let mut list = LineList::new("Nothing here");
    list.set_lines(lines(40));
    list.choose(Some(39));
    let mut shown = Shown::new(list, 300.0, 100.0);
    assert_eq!(shown.press(Vec2::new(40.0, 88.0)), [Action::Selected(39)]);
}

fn values() -> Vec<ListLine> {
    vec![
        ListLine {
            name: "speed".into(),
            value: Some(LineValue::new("7.5")),
            keeps_room: true,
            tools: vec![
                LineTool::new(Icon::ADD, "Add to Watch"),
                LineTool::new(Icon::CLOSE, "Take it away"),
            ],
            ..ListLine::default()
        },
        ListLine {
            name: "velocity".into(),
            value: Some(LineValue {
                before: "0".into(),
                now: "7.27 and much more than there is room for in a list this wide".into(),
                tone: Some(Tone::Warning),
            }),
            point: Some((Tone::Warning, true)),
            ..ListLine::default()
        },
    ]
}

#[test]
fn a_line_has_icons_of_its_own() {
    let mut list = LineList::new("Nothing here");
    list.set_lines(values());
    let mut shown = Shown::new(list, 300.0, 100.0);
    let last = shown.press(Vec2::new(285.0, 12.0));
    assert_eq!(LineList::tool(&last[0]), Some((0, 1)), "{last:?}");
    let first = shown.press(Vec2::new(262.0, 12.0));
    assert_eq!(LineList::tool(&first[0]), Some((0, 0)), "{first:?}");
    assert_eq!(shown.press(Vec2::new(40.0, 12.0)), [Action::Selected(0)]);
    // A line without icons is chosen there as well.
    assert_eq!(shown.press(Vec2::new(285.0, 38.0)), [Action::Selected(1)]);
}

/// Such as Accept and Reject, which are looked for without the pointer.
#[test]
fn buttons_with_words_are_there_on_every_line() {
    let mut list = LineList::new("Nothing here");
    let line = |name: &str| ListLine {
        name: name.into(),
        tools: vec![LineTool::button("Take Back"), LineTool::new(Icon::CLOSE, "Take it away")],
        ..ListLine::default()
    };
    list.set_lines(vec![line("first"), line("second")]);
    let mut shown = Shown::new(list, 300.0, 100.0);
    // They are as wide as their words, and pressed where they stand.
    let pressed: Vec<_> = (0..300)
        .step_by(4)
        .map(|x| shown.press(Vec2::new(x as f32, 38.0)))
        .map(|heard| LineList::tool(&heard[0]))
        .collect();
    let many = |which| pressed.iter().filter(|tool| **tool == Some((1, which))).count();
    assert!(many(0) > many(1) * 2 && many(1) > 3, "{pressed:?}");
    assert_eq!(pressed[2], None, "the name chooses the line");
}

/// Such as a lock, which can be seen on its line wherever the pointer is.
#[test]
fn an_icon_that_says_how_a_line_is_stays_without_the_pointer() {
    let drawn = |is_locked: bool| {
        let mut list = LineList::new("Nothing here");
        list.set_lines(vec![ListLine {
            name: "a name that is longer than the list is wide".into(),
            tools: vec![
                LineTool::new(Icon::EYE, "Hide"),
                LineTool::new(Icon::LOCK, "Unlock").on(is_locked),
            ],
            ..ListLine::default()
        }]);
        let mut shown = Shown::new(list, 200.0, 60.0);
        let list = shown.ui.get::<LineList>(shown.id).expect("the list");
        let all = list.access_node(shown.room).expect("the list aloud");
        let lock = &all.children[0].children[1];
        assert_eq!(lock.is_checked, is_locked.then_some(true));
        let mut canvas = Canvas::new();
        shown.ui.draw(&mut canvas, 1.0);
        canvas.len()
    };
    assert!(drawn(true) > 0 && drawn(false) > 0);
    assert_ne!(drawn(true), drawn(false), "the lock is drawn as long as it is on");
}

/// Such as a breakpoint, which is switched off without going to its line.
#[test]
fn the_point_of_a_line_is_pressed_by_itself() {
    let mut list = LineList::new("Nothing here");
    list.set_lines(values());
    let mut shown = Shown::new(list, 300.0, 100.0);
    assert_eq!(shown.press(Vec2::new(20.0, 38.0)), [Action::Command(1)]);
    assert_eq!(shown.press(Vec2::new(60.0, 38.0)), [Action::Selected(1)]);
    shown.ui.set_focus(Some(shown.id));
    assert_eq!(shown.key(Key::Space), [Action::Command(1)]);
    assert_eq!(shown.press(Vec2::new(20.0, 12.0)), [Action::Selected(0)]);
    assert_eq!(shown.key(Key::Space), [], "it has no point");
}

#[test]
fn a_value_that_is_cut_is_in_the_tooltip() {
    let mut list = LineList::new("Nothing here");
    list.set_lines(values());
    let bounds = Rect::new(0.0, 0.0, 300.0, 100.0);
    assert_eq!(list.tooltip_at(bounds, Vec2::new(60.0, 12.0)), None);
    let said = list.tooltip_at(bounds, Vec2::new(60.0, 38.0));
    assert!(said.is_some_and(
        |said| said.starts_with("velocity\n0 \u{2192} 7.27") && said.ends_with("wide")
    ));
    assert_eq!(
        list.tooltip_at(bounds, Vec2::new(285.0, 12.0)).as_deref(),
        Some("Take it away")
    );
}

#[test]
fn a_value_is_typed_where_it_stands() {
    let mut list = LineList::new("Nothing here");
    list.set_lines(values());
    list.edit(0, LinePart::Value, "7.5", "");
    let mut shown = Shown::new(list, 300.0, 100.0);
    shown.ui.set_focus(Some(shown.id));
    shown.after(0.1, InputEvent::Text("9".into()));
    shown.said();
    assert_eq!(
        shown.key(Key::Enter),
        [Action::Submitted("9".into())],
        "what was there is chosen and typed over"
    );
    assert_eq!(
        shown.key(Key::Enter),
        [Action::Selected(0)],
        "and the keyboard is in the list again"
    );

    let mut list = LineList::new("Nothing here");
    list.set_lines(values());
    list.edit(1, LinePart::Name, "", "An expression");
    assert_eq!((list.is_editing(), list.edited()), (true, Some(1)));
    list.change_lines(values().split_off(1), |at| at.checked_sub(1));
    assert_eq!(
        (list.edited(), list.chosen()),
        (Some(0), Some(0)),
        "it is typed into the same line"
    );
    list.set_lines(Vec::new());
    assert!(!list.is_editing(), "its line is gone");
}

/// A line such as one of a branch, with the names that are at its commit.
fn labelled(name: &str) -> ListLine {
    let label = |said: &str| (said.to_owned(), Ink::Kind(Family::Script));
    ListLine {
        name: name.into(),
        labels: vec![label("main"), label("origin/main"), label("release-0.1")],
        ..ListLine::default()
    }
}

/// How many plain areas are drawn, without the letters.
fn grounds(list: &LineList, bounds: Rect) -> usize {
    plain(list, bounds, false).len()
}

/// Where the plain areas begin from the left, in the order they are drawn in.
fn plain(list: &LineList, bounds: Rect, hovered: bool) -> Vec<f32> {
    quads(list, bounds, hovered, true)
}

/// Where each letter begins, from the left.
fn letters(list: &LineList, bounds: Rect) -> Vec<f32> {
    quads(list, bounds, false, false)
}

fn quads(list: &LineList, bounds: Rect, hovered: bool, plain: bool) -> Vec<f32> {
    let mut canvas = Canvas::new();
    let theme = horizon_ui::Theme::default();
    let font = Font::ui();
    list.paint(&mut horizon_ui::Paint {
        canvas: &mut canvas,
        font: &font,
        theme: &theme,
        bounds,
        viewport: bounds,
        scale: 1.0,
        focused: false,
        hovered,
        pressed: false,
        enabled: true,
    });
    let is_wanted = |line: &&String| {
        line.starts_with("quads Quad ") && line.contains("uv: [0.0, 0.0, 0.0, 0.0]") == plain
    };
    let from = |line: &String| {
        let (_, origin) = line.split_once("origin: [")?;
        origin.split(',').next()?.trim().parse().ok()
    };
    Canvas::render_snapshots([&canvas])[0]
        .iter()
        .filter(is_wanted)
        .filter_map(from)
        .collect()
}

#[test]
fn a_name_that_is_cut_is_whole_in_the_tooltip() {
    let long = "The value of this field is a length, and what is written there is a time";
    let mut list = LineList::new("");
    let line = |is_code| ListLine {
        name: long.to_owned(),
        is_code,
        ..ListLine::default()
    };
    list.set_lines(vec![line(false), line(true)]);
    let tip = |wide: f32, at: usize| {
        let bounds = Rect::new(0.0, 0.0, wide, 200.0);
        list.tooltip_at(bounds, list.place(bounds, at).center())
    };
    assert_eq!(tip(120.0, 0).as_deref(), Some(long));
    assert_eq!(tip(1200.0, 0), None);
    assert_eq!(tip(120.0, 1), None, "a line of code is in its file");
}

#[test]
fn values_end_below_each_other_whatever_they_were_before() {
    let bounds = Rect::new(0.0, 0.0, 340.0, 200.0);
    let last = |before: &str| {
        let mut list = LineList::new("");
        list.set_lines(vec![ListLine {
            name: "height".to_owned(),
            value: Some(LineValue {
                before: before.to_owned(),
                ..LineValue::new("7.27")
            }),
            ..ListLine::default()
        }]);
        letters(&list, bounds).into_iter().fold(0.0, f32::max)
    };
    assert!(last("") > bounds.width * 0.8);
    assert!(
        (last("0") - last("")).abs() < 0.6,
        "{} and {}",
        last("0"),
        last("")
    );
}

/// A hit that is just in sight stays where it is under the pointer, though the icons of its line take some of the room.
#[test]
fn code_stands_still_when_the_icons_of_its_line_come() {
    let name = "let door = value.of_the_whole_yard(needle, 21, 22, 23, 24, 25, 26, 27);";
    let marked = name.find("needle").expect("a hit");
    // Where the hit is at rest and with the pointer on its line, in a list this wide.
    let places = |wide: f32| {
        let bounds = Rect::new(0.0, 0.0, wide, 200.0);
        let mut list = LineList::new("");
        list.set_lines(vec![ListLine {
            name: name.to_owned(),
            is_code: true,
            marked: marked..marked + "needle".len(),
            tools: vec![LineTool::new(Icon::CLOSE, "Take It Away")],
            ..ListLine::default()
        }]);
        let mut shown = Shown::new(list, bounds.width, bounds.height);
        let mark = |shown: &mut Shown, hovered: bool| {
            let list = shown.ui.get::<LineList>(shown.id).expect("the list");
            *plain(list, bounds, hovered)
                .last()
                .expect("the ground of the hit")
        };
        let at_rest = mark(&mut shown, false);
        let on_it = shown.ui.get::<LineList>(shown.id).expect("the list");
        let on_it = on_it.place(bounds, 0).center();
        shown.after(1.0, InputEvent::moved(on_it));
        (at_rest, mark(&mut shown, true))
    };
    let mut seen = Vec::new();
    for wide in (240..=480).step_by(8) {
        let (at_rest, on_it) = places(wide as f32);
        assert_eq!(on_it, at_rest, "in a list {wide} wide");
        seen.push(at_rest);
    }
    let (narrow, wide) = (seen[0], seen[seen.len() - 1]);
    assert!(
        wide > narrow + 100.0,
        "from {narrow}, where the beginning is cut, to {wide}, where it is seen"
    );
}

#[test]
fn the_labels_of_a_line_give_way_to_its_name() {
    let mut list = LineList::new("");
    list.set_lines(vec![labelled("A gate opens with a sound")]);
    let mut plain = LineList::new("");
    plain.set_lines(lines(1));
    let drawn = |wide: f32| {
        let bounds = Rect::new(0.0, 0.0, wide, 100.0);
        grounds(&list, bounds) - grounds(&plain, bounds)
    };
    let many = [600.0, 260.0, 190.0, 90.0].map(drawn);
    assert_eq!(many, [3, 2, 1, 0]);
}

#[test]
fn the_heads_of_a_panel_stand_apart() {
    let head = || ListLine {
        is_head: true,
        opens: Some(true),
        ..ListLine::default()
    };
    let mut all = vec![head()];
    all.extend(lines(2));
    all.push(head());
    all.extend(lines(1));
    let mut list = LineList::new("").with_heads_apart();
    list.set_lines(all);
    let bounds = Rect::new(0.0, 0.0, 300.0, 400.0);
    let places: Vec<Rect> = list.in_sight(bounds).map(|(_, place)| place).collect();
    assert_eq!(places.len(), 5);
    let high = places[0].height;
    let gaps: Vec<f32> = places
        .windows(2)
        .map(|pair| pair[1].y - pair[0].bottom())
        .collect();
    assert_eq!((gaps[0], gaps[1], gaps[3]), (0.0, 0.0, 0.0));
    assert!(gaps[2] > high * 0.4, "{gaps:?}");
    // The room between them is nobody's.
    let between = Vec2::new(40.0, places[3].y - 2.0);
    assert_eq!(list.at(bounds, between), None);
    for (at, place) in places.iter().enumerate() {
        assert_eq!(list.at(bounds, place.center()), Some(at));
    }
    assert_eq!(list.whole(), places[4].bottom() + 6.0);
}

#[test]
fn only_the_lines_in_sight_are_gone_through() {
    let mut list = LineList::new("");
    list.set_lines(lines(1000));
    list.choose(Some(500));
    let mut shown = Shown::new(list, 300.0, 100.0);
    shown.said();
    let list: &LineList = shown.ui.get(shown.id).unwrap();
    let bounds = Rect::new(0.0, 0.0, 300.0, 100.0);
    let seen: Vec<usize> = list.in_sight(bounds).map(|(at, _)| at).collect();
    assert!(seen.contains(&500) && seen.len() < 8, "{seen:?}");
    assert!(
        list.in_sight(bounds)
            .all(|(_, place)| place.bottom() > 0.0 && place.y < 100.0)
    );
}

#[test]
fn home_and_end_go_to_the_ends_of_a_list() {
    let mut list = LineList::new("");
    list.set_lines(lines(40));
    let mut shown = Shown::new(list, 300.0, 100.0);
    shown.ui.set_focus(Some(shown.id));
    shown.key(Key::End);
    assert_eq!(shown.key(Key::Enter), [Action::Selected(39)]);
    shown.key(Key::Home);
    assert_eq!(shown.key(Key::Enter), [Action::Selected(0)]);
}

/// The name begins where it does with an icon of any other kind, and further in where a graph is beside it.
#[test]
fn a_line_can_have_the_sign_of_a_file_and_a_graph_before_it() {
    let kind = files::kind_of(std::path::Path::new("Gate.hor")).0;
    let line = |sign, lanes: Option<usize>| ListLine {
        name: "Gate.hor".into(),
        sign: Some(sign),
        graph: lanes.map(|lanes| {
            Rc::new(LineGraph {
                lanes,
                ..LineGraph::default()
            })
        }),
        value: Some(LineValue::new("a value that is much too long for its line")),
        ..ListLine::default()
    };
    let bounds = Rect::new(0.0, 0.0, 200.0, 100.0);
    let is_cut_at = |sign, lanes| {
        let mut list = LineList::new("");
        list.set_lines(vec![line(sign, lanes)]);
        assert_eq!(list.in_sight(bounds).count(), 1);
        list.tooltip_at(bounds, Vec2::new(100.0, 10.0)).is_some()
    };
    assert!(is_cut_at(LineSign::File(kind), None));
    assert!(is_cut_at(
        LineSign::Icon(Icon::FILE, Ink::Tone(Tone::Neutral)),
        Some(3)
    ));
}

/// Two chats, the first one with a line that stands for the two below it.
fn chats() -> Vec<ListLine> {
    let two_rows = |name: &str, depth: usize| ListLine {
        name: name.to_owned(),
        second: Some("reads Gate.hor".to_owned()),
        says: vec![("4 min".to_owned(), Tone::Neutral)],
        sign: Some(LineSign::Dot(Tone::Info, true)),
        depth,
        is_inner: depth > 0,
        ..ListLine::default()
    };
    let summary = ListLine {
        name: "2 agents".to_owned(),
        note: "1 unresolved".to_owned(),
        note_tone: Tone::Warning,
        opens: Some(true),
        is_summary: true,
        depth: 1,
        ..ListLine::default()
    };
    vec![
        two_rows("The gate", 0),
        summary,
        two_rows("Its sound", 2),
        two_rows("Its light", 2),
        two_rows("The bridge", 0),
    ]
}

fn chat_list() -> LineList {
    let mut list = LineList::new("No chat yet")
        .with_wide_grounds()
        .with_step(12.0);
    list.set_lines(chats());
    list
}

#[test]
fn lines_with_a_second_row_are_higher_and_found_where_they_are() {
    let list = chat_list();
    let bounds = Rect::new(0.0, 0.0, 300.0, 400.0);
    let places: Vec<Rect> = list.in_sight(bounds).map(|(_, place)| place).collect();
    assert_eq!(places.len(), 5);
    assert!(places[0].height > places[1].height * 1.5, "{places:?}");
    for (at, pair) in places.windows(2).enumerate() {
        assert_eq!(pair[0].bottom(), pair[1].y, "after line {at}");
    }
    for (at, place) in places.iter().enumerate() {
        assert_eq!(list.at(bounds, place.center()), Some(at));
    }
    // One pixel of the first line is still in sight, and then none.
    let mut list = chat_list();
    let low = Rect::new(0.0, 0.0, 300.0, 60.0);
    let first = |list: &LineList| list.in_sight(low).next().map(|(at, _)| at);
    list.autoscroll_at(low, Vec2::new(10.0, 10.0), Vec2::new(0.0, places[0].height - 1.0));
    assert_eq!(first(&list), Some(0));
    list.autoscroll_at(low, Vec2::new(10.0, 10.0), Vec2::new(0.0, 1.0));
    assert_eq!(first(&list), Some(1));
}

#[test]
fn a_line_that_stands_for_others_opens_wherever_it_is_pressed() {
    let mut shown = Shown::new(chat_list(), 300.0, 400.0);
    let bounds = Rect::new(0.0, 0.0, 300.0, 400.0);
    let middle = |shown: &Shown, at: usize| {
        let list: &LineList = shown.ui.get(shown.id).unwrap();
        list.place(bounds, at).center()
    };
    let [first, summary, sound] = [0, 1, 2].map(|at| middle(&shown, at));
    assert_eq!(shown.press(first), [Action::Selected(0)]);
    assert_eq!(shown.press(summary), [Action::Command(1)]);
    let chosen = |shown: &Shown| shown.ui.get::<LineList>(shown.id).unwrap().chosen();
    assert_eq!(chosen(&shown), Some(0), "what is read stays chosen");
    // From an agent the left arrow goes to the line that folds it.
    assert_eq!(shown.press(sound), [Action::Selected(2)]);
    shown.ui.set_focus(Some(shown.id));
    shown.key(Key::Left);
    assert_eq!(shown.key(Key::Left), [Action::Command(1)]);
}

#[test]
fn a_second_row_that_is_cut_is_in_the_tooltip() {
    let mut list = chat_list();
    let bounds = Rect::new(0.0, 0.0, 300.0, 400.0);
    let first = list.place(bounds, 0).center();
    assert_eq!(list.tooltip_at(bounds, first), None);
    let mut lines = chats();
    let long = "changes the script of the gate and of the bridge behind it, step 3 of 14";
    lines[0].second = Some(long.to_owned());
    list.set_lines(lines);
    assert_eq!(list.tooltip_at(bounds, first), Some(format!("The gate\n{long}")));
}

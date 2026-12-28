//! Two panels and two rows of tabs around a text, with nothing of a real program in them.

use horizon_docking::{DockPane, DockSide};
use horizon_input::{InputEvent, Pointer};

use super::*;
use crate::controls::TextBox;
use crate::dock_widget::DockPaneView;

const WINDOW: Rect = Rect { x: 0.0, y: 0.0, width: 1000.0, height: 700.0 };
const TEXT: &str = "one two three\nfour five six\n";

struct Shown {
    ui: Ui,
    bench: WidgetId,
    input: InputState,
    time: f64,
    /// Where the text in the middle is.
    text: WidgetId,
}

impl Shown {
    fn new() -> Self {
        let mut dock = DockHost::new();
        dock.set_chrome(false, 0.0, 4.0);
        dock.workspace_mut().set_has_center_slot(true);
        for (id, title, side, ratio) in [("files", "Files", DockSide::Left, 0.25), ("log", "Log", DockSide::Bottom, 0.3)] {
            let pane = DockPane { default_side: side, default_ratio: ratio, default_visible: true, ..DockPane::new(id) };
            dock.register_pane(pane, DockPaneView::new(id, title)).expect("a panel");
            let mut ui = dock.ensure_pane_ui(id);
            for (nth, name) in ["first", "second"].into_iter().enumerate() {
                let field = ui.add(TextBox::new(""));
                ui.set_access_name(field, Some(&format!("{name} in {id}")));
                let at = Vec2::new(10.0, 10.0 + nth as f32 * 40.0);
                ui.set_style(
                    field,
                    Style {
                        anchor: Origin::TopLeft,
                        pivot: Some(Origin::TopLeft),
                        position: at,
                        size: Vec2::new(120.0, 30.0),
                        ..Style::default()
                    },
                );
            }
        }
        let mut bench = Workbench::new(dock);
        let center = bench.ensure_center_ui();
        let text = center.add(CodeEditor::new(TEXT));
        center.set_style(text, Style { fill: Fill::Both, ..Style::default() });
        bench.set_center_editor(text);
        let mut ui = Ui::new();
        let bench = ui.add(bench);
        ui.set_style(bench, Style { fill: Fill::Both, ..Style::default() });
        ui.set_focus(Some(bench));
        let mut shown = Self { ui, bench, input: InputState::default(), time: 0.0, text };
        shown.tabs(0, &["a.txt", "b.txt", "c.txt"]);
        shown.frame();
        shown
    }

    fn bench(&mut self) -> &mut Workbench {
        self.ui.get_mut(self.bench).expect("the workbench")
    }

    fn tabs(&mut self, row: usize, names: &[&str]) {
        let tab = |name: &&str| TabItem { closable: true, ..TabItem::new((*name).to_owned(), *name) };
        let strip = TabStrip::new(names.iter().map(tab).collect::<Vec<TabItem<String>>>());
        self.bench().set_tabs_of(row, TabStripView::new(strip));
    }

    fn frame(&mut self) {
        self.ui.update(&self.input, WINDOW, 0.016);
        self.ui.draw(&mut horizon_graphics::Canvas::new(), 1.0);
        self.input.end_frame();
        self.time += 0.016;
    }

    fn give(&mut self, event: InputEvent) {
        self.input.push_at(self.time, event);
        self.frame();
    }

    fn pointer(&mut self, phase: Phase, at: Vec2, button: MouseButton) {
        self.give(InputEvent::Pointer(Pointer::mouse(phase, at, button)));
    }

    fn click(&mut self, at: Vec2, button: MouseButton) {
        for phase in [Phase::Move, Phase::Down, Phase::Up] {
            self.pointer(phase, at, button);
        }
    }

    fn key(&mut self, key: Key) {
        self.give(InputEvent::key(key, true));
        self.give(InputEvent::key(key, false));
    }

    fn types(&mut self, text: &str) {
        self.give(InputEvent::Text(text.to_owned()));
    }

    fn tab(&mut self, row: usize, at: usize) -> Rect {
        let font = self.ui.font.clone();
        self.bench().place_of_tab(&font, row, at)
    }

    fn done(&mut self) -> Vec<(usize, TabDone)> {
        self.bench().drain_tab_events()
    }

    /// The names in a row of tabs.
    fn names(&mut self, row: usize) -> Vec<String> {
        let strip = &self.bench().tabs_of_mut(row).expect("a row").strip;
        strip.tabs().iter().map(|tab| tab.label.clone()).collect()
    }

    fn text(&mut self) -> String {
        let text = self.text;
        self.bench().ensure_center_ui().get::<CodeEditor>(text).expect("the text").document().text().to_owned()
    }

    fn selected(&mut self) -> String {
        let text = self.text;
        self.bench().ensure_center_ui().get::<CodeEditor>(text).expect("the text").document().selected_text()
    }

    /// The first field of a panel.
    fn field(&mut self, pane: &str) -> Vec2 {
        let body = self.bench().dock_host.pane_content_bounds(pane).expect("it is shown");
        body.min() + Vec2::new(40.0, 25.0)
    }

    /// Who is said to have the keyboard, by the names of what is focused.
    fn focused(&mut self) -> Vec<String> {
        let nodes = self.ui.access_tree();
        let all = nodes.iter().flat_map(AccessNode::walk);
        all.filter(|node| node.is_focused && node.role != Role::Group).map(|node| node.name.clone()).collect()
    }
}

#[test]
fn the_keyboard_goes_where_somebody_pressed_and_escape_leads_back() {
    let mut shown = Shown::new();
    let field = shown.field("files");
    shown.click(field, MouseButton::Left);
    assert_eq!(shown.bench().keyboard_pane().as_deref(), Some("files"));
    assert_eq!(shown.bench().pressed_in(), Some("files"));
    shown.types("x");
    assert_eq!(shown.text(), TEXT, "it went into the panel");
    assert_eq!(shown.focused(), ["first in files"]);

    shown.key(Key::Escape);
    assert_eq!(shown.bench().keyboard_pane(), None);
    let (_, body) = shown.bench().center_rects();
    shown.click(body.min() + Vec2::new(200.0, 10.0), MouseButton::Left);
    shown.types("x");
    assert_ne!(shown.text(), TEXT);

    assert!(shown.bench().focus_pane("log"));
    shown.frame();
    assert_eq!(shown.bench().keyboard_pane().as_deref(), Some("log"));
    assert!(!shown.bench().focus_pane("none"), "there is no such panel");
}

/// Tab stays in a panel while there is another field, and leaves the workbench after the last one.
#[test]
fn tab_goes_through_a_panel_and_out_of_it() {
    let mut shown = Shown::new();
    let after = shown.ui.add(crate::controls::Button::new("After it"));
    let corner =
        Style { anchor: Origin::BottomRight, pivot: Some(Origin::BottomRight), size: Vec2::new(80.0, 30.0), ..Style::default() };
    shown.ui.set_style(after, corner);
    shown.bench().dock_host.ensure_pane_ui("files").navigator_mut().wrap = false;
    let field = shown.field("files");
    shown.click(field, MouseButton::Left);
    shown.key(Key::Tab);
    assert_eq!(shown.focused(), ["second in files"]);
    shown.key(Key::Tab);
    assert_eq!((shown.ui.focused(), shown.focused()), (Some(after), vec!["After it".to_owned()]));
}

#[test]
fn what_is_done_with_the_tabs_is_said_once() {
    let mut shown = Shown::new();
    let [first, second, third] = [0, 1, 2].map(|at| shown.tab(0, at));
    shown.click(second.center(), MouseButton::Left);
    assert_eq!(shown.done(), [(0, TabDone::Chosen(1))]);
    shown.click(second.center(), MouseButton::Left);
    let done = shown.done();
    assert!(done.contains(&(0, TabDone::Kept(1))), "{done:?}");

    // The time between two clicks counts, and so does the tab.
    shown.time += 1.0;
    shown.click(second.center(), MouseButton::Left);
    shown.click(first.center(), MouseButton::Left);
    let done = shown.done();
    assert!(!done.iter().any(|(_, done)| matches!(done, TabDone::Kept(_))), "{done:?}");

    shown.click(third.center(), MouseButton::Middle);
    assert_eq!(shown.done(), [(0, TabDone::Closed(2))]);
    assert_eq!(shown.names(0).len(), 3, "the program closes it");
    shown.click(Vec2::new(first.right() - 14.0, first.center().y), MouseButton::Left);
    assert_eq!(shown.done(), [(0, TabDone::Closed(0))]);
}

/// Pulls the first tab over the second one and then out of its row.
fn pull_out(shown: &mut Shown) -> Vec2 {
    let (from, over) = (shown.tab(0, 0).center(), shown.tab(0, 1).center().x);
    shown.pointer(Phase::Move, from, MouseButton::Left);
    shown.pointer(Phase::Down, from, MouseButton::Left);
    shown.pointer(Phase::Move, Vec2::new(over, from.y), MouseButton::Left);
    let out = Vec2::new(over, from.y + 200.0);
    shown.pointer(Phase::Move, out, MouseButton::Left);
    out
}

#[test]
fn a_tab_that_is_pulled_out_goes_back_in_its_row_and_is_dropped_elsewhere() {
    let mut shown = Shown::new();
    let out = pull_out(&mut shown);
    assert!(shown.bench().holds_a_tab());
    let done: Vec<_> = shown.done().into_iter().map(|(_, done)| done).collect();
    assert!(done.contains(&TabDone::Moved { from: 0, to: 1 }), "{done:?}");
    assert_eq!(done[done.len() - 2..], [TabDone::Pulled(0), TabDone::PulledTo(out)], "{done:?}");
    assert_eq!(shown.names(0), ["a.txt", "b.txt", "c.txt"]);

    shown.pointer(Phase::Up, out, MouseButton::Left);
    assert_eq!(shown.done(), [(0, TabDone::Dropped(out))]);
    assert!(!shown.bench().holds_a_tab());
    // It isn't held any more, whatever the pointer does.
    let end = shown.tab(0, 2).center();
    shown.pointer(Phase::Move, end, MouseButton::Left);
    assert_eq!((shown.done(), shown.names(0)), (Vec::new(), ["a.txt", "b.txt", "c.txt"].map(str::to_owned).to_vec()));
}

#[test]
fn escape_and_another_window_put_a_tab_back() {
    for event in [InputEvent::key(Key::Escape, true), InputEvent::Focus(false)] {
        let mut shown = Shown::new();
        pull_out(&mut shown);
        shown.done();
        shown.give(event.clone());
        assert_eq!(shown.done(), [(0, TabDone::PutBack)], "{event:?}");
        assert!(!shown.bench().holds_a_tab());
    }
}

/// The row went on moving the tab with the pointer after another window had come to the front, without a button held.
#[test]
fn a_row_lets_go_of_its_tab_when_the_window_loses_the_keyboard() {
    let mut shown = Shown::new();
    let (from, over) = (shown.tab(0, 0).center(), shown.tab(0, 1).center().x);
    shown.pointer(Phase::Down, from, MouseButton::Left);
    shown.pointer(Phase::Move, Vec2::new(over, from.y), MouseButton::Left);
    assert_eq!(shown.names(0), ["b.txt", "a.txt", "c.txt"]);
    shown.give(InputEvent::Focus(false));
    assert_eq!(shown.names(0), ["a.txt", "b.txt", "c.txt"]);
    shown.done();
    shown.pointer(Phase::Move, Vec2::new(over + 120.0, from.y), MouseButton::Left);
    assert_eq!((shown.done(), shown.names(0)[0].as_str()), (Vec::new(), "a.txt"));
}

#[test]
fn each_of_two_groups_has_its_row() {
    let mut shown = Shown::new();
    shown.tabs(1, &["d.txt"]);
    let (row, body) = shown.bench().center_rects();
    assert_eq!(shown.bench().tab_rows(), [row, Rect::ZERO], "one group");
    shown.bench().set_tab_trailing_reserve(100.0);

    shown.bench().place_tab_rows(SecondRow::Beside(400.0), 1);
    shown.frame();
    let [left, right] = shown.bench().tab_rows();
    assert_eq!((left.x, right.x, right.right()), (row.x, row.x + 400.0, row.right()));
    assert!(left.right() < right.x, "a line stands between them");
    let trailing = |shown: &mut Shown| [0, 1].map(|row| shown.bench().tabs_of_mut(row).expect("a row").trailing_inset());
    assert_eq!(trailing(&mut shown), [0.0, 100.0], "the buttons stand over the row at the right");
    let tab = shown.tab(1, 0);
    shown.click(tab.center(), MouseButton::Middle);
    assert_eq!(shown.done(), [(1, TabDone::Closed(0))]);

    shown.bench().place_tab_rows(SecondRow::Below(200.0), 0);
    shown.frame();
    let [above, below] = shown.bench().tab_rows();
    assert_eq!((above, below.y, below.width), (row, body.y + 200.0, body.width));
    assert_eq!(trailing(&mut shown), [100.0, 0.0]);
    assert_eq!(shown.bench().tab_row_at(below.center()), Some(1), "it stands over the documents");
}

/// Whoever was pressed goes on with it over everything else.
#[test]
fn a_selection_goes_on_over_a_panel() {
    let mut shown = Shown::new();
    let (_, body) = shown.bench().center_rects();
    let from = body.min() + Vec2::new(body.width * 0.8, 10.0);
    let over_files = shown.field("files");
    shown.pointer(Phase::Down, from, MouseButton::Left);
    shown.pointer(Phase::Move, Vec2::new(over_files.x, from.y), MouseButton::Left);
    assert_eq!(shown.selected(), "one two three");
    shown.pointer(Phase::Up, Vec2::new(over_files.x, from.y), MouseButton::Left);
    assert_eq!(shown.bench().keyboard_pane(), None);
    assert_eq!(shown.focused().len(), 1);
}

#[test]
fn what_is_below_the_documents_gives_way_in_a_low_window() {
    let mut shown = Shown::new();
    let (_, before) = shown.bench().center_rects();
    assert!(shown.bench().set_center_foot(80.0));
    assert!(!shown.bench().set_center_foot(80.0), "nothing new");
    let (_, body) = shown.bench().center_rects();
    let foot = shown.bench().center_foot_rect();
    assert_eq!((body.height, foot.height, foot.bottom()), (before.height - 80.0, 80.0, before.bottom()));

    shown.bench().set_center_foot(before.height - 100.0);
    assert_eq!((shown.bench().center_rects().1, shown.bench().center_foot_rect().height), (before, 0.0));
}

/// Only the panel itself saw to it that something was copied, so nothing of it came to the system.
#[test]
fn a_panel_with_all_the_room_copies_too() {
    for whole in [None, Some("files".to_owned())] {
        let mut shown = Shown::new();
        let field = shown.field("files");
        shown.click(field, MouseButton::Left);
        shown.types("word");
        shown.bench().fullscreen_pane = whole.clone();
        shown.frame();
        let modifiers = Modifiers { control: true, super_key: cfg!(target_os = "macos"), ..Modifiers::default() };
        shown.give(InputEvent::Modifiers(modifiers));
        shown.key(Key::A);
        shown.key(Key::C);
        assert_eq!(shown.ui.take_clipboard().as_deref(), Some("word"), "{whole:?}");
    }
}

#[test]
fn everything_in_it_says_what_it_is() {
    let mut shown = Shown::new();
    let nodes = shown.ui.access_tree();
    let [bench] = &nodes[..] else { panic!("{nodes:?}") };
    for (role, name) in [(Role::Group, "Files"), (Role::Group, "Log"), (Role::TextInput, "second in log"), (Role::Tab, "b.txt")] {
        assert!(bench.find(role, name).is_some(), "{role:?} {name}");
    }
    let tab = bench.find(Role::Tab, "c.txt").expect("a tab").bounds;
    assert_eq!(tab, shown.tab(0, 2));

    // Of a panel with all the room nothing else can be seen.
    shown.bench().fullscreen_pane = Some("log".to_owned());
    shown.frame();
    let nodes = shown.ui.access_tree();
    assert!(nodes[0].find(Role::Group, "Log").is_some_and(|log| log.bounds == WINDOW));
    assert!(nodes[0].find(Role::Group, "Files").is_none() && nodes[0].find(Role::Tab, "b.txt").is_none());
}

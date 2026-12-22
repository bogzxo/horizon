//! Contracts of the tree and the dock host that scripts read and write, ported from the C# `TreeView` and
//! `DockWorkspace` (`Horizon.UI/Components/Controls/TreeView*.cs`, `Horizon.UI/Components/Docking`): the
//! typed getters and setters (`indent`, `color`, `radius`, `takes_keys`, `focus_line`, `row_height`, `text_scale`,
//! `guides`, `header_height`, `splitter_size`, chrome), the column layout (shares of the width, cells, titles),
//! the ellipsis cut, the copy key of a drag and the pointer and key routing that follows from `takes_keys`.
//!
//! Pointer and key input goes through [`Ui::update`] the way a window delivers it. Nothing here needs a GPU.

use glam::{Vec2, vec2};
use horizon_core::{Color, Rect};
use horizon_graphics::Font;
use horizon_input::{InputEvent, InputState, Key, Modifiers, MouseButton};
use horizon_layout::Style;
use horizon_ui::dock_widget::DockHost;
use horizon_ui::theme::{Theme, ThemeMetrics};
use horizon_ui::tree::{TreeColumn, TreeNodeId, TreeView};
use horizon_ui::tree_widget::{
    TreeKeyInput, TreeWidget, column_left, copy_key_for, copy_key_held, fit_text, fit_text_by,
};
use horizon_ui::{Action, Ui, Widget, WidgetId};
use std::cell::RefCell;
use std::rc::Rc;

const SCREEN: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);
const DT: f32 = 1.0 / 60.0;

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1.0e-3
}

/// A monospace measure, every character `w` wide, so cuts can be worked out by hand.
fn mono(w: f32) -> impl Fn(&str) -> f32 {
    move |t: &str| t.chars().count() as f32 * w
}

fn column(title: &str, width: f32) -> TreeColumn {
    TreeColumn::new(title, width)
}

/// A tree of a root with two children, expanded, and the ids in that order.
fn small_tree() -> (TreeView, [TreeNodeId; 3]) {
    let mut tree = TreeView::new();
    let root = tree.create_node("root");
    let a = tree.create_node("alpha");
    let b = tree.create_node("beta");
    tree.add_root(root);
    tree.add_child(root, a);
    tree.add_child(root, b);
    tree.set_expanded(root, true);
    tree.refresh_visible();
    (tree, [root, a, b])
}

struct Rig {
    ui: Ui,
    input: InputState,
    id: WidgetId,
    time: f64,
}

impl Rig {
    fn new(widget: TreeWidget, size: Vec2) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(widget);
        ui.set_style(
            id,
            Style {
                size,
                ..Default::default()
            },
        );
        let input = InputState::default();
        ui.update(&input, SCREEN, DT);
        Self {
            ui,
            input,
            id,
            time: 0.0,
        }
    }

    fn bounds(&self) -> Rect {
        self.ui.bounds(self.id).expect("laid out")
    }

    fn tree(&self) -> &TreeWidget {
        self.ui.get::<TreeWidget>(self.id).expect("tree")
    }

    fn step(&mut self, event: InputEvent) {
        self.input.end_frame();
        self.time += 0.02;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, SCREEN, DT);
    }

    fn click(&mut self, at: Vec2) {
        self.step(InputEvent::moved(at));
        self.step(InputEvent::mouse(MouseButton::Left, true, at));
        self.step(InputEvent::mouse(MouseButton::Left, false, at));
    }

    fn key(&mut self, key: Key) {
        self.input.end_frame();
        self.time += 0.02;
        self.input.push_at(self.time, InputEvent::key(key, true));
        self.ui.update(&self.input, SCREEN, DT);
    }

    fn tick(&mut self, frames: usize) {
        for _ in 0..frames {
            self.input.end_frame();
            self.ui.update(&self.input, SCREEN, DT);
        }
    }

    fn actions(&mut self) -> Vec<Action> {
        self.ui.drain_actions().map(|(_, action)| action).collect()
    }

    fn custom(&mut self, prefix: &str) -> Vec<String> {
        self.actions()
            .into_iter()
            .filter_map(|action| match action {
                Action::Custom(text) if text.starts_with(prefix) => Some(text),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn the_scripted_properties_read_back_what_was_set() {
    // C# TreeView Expose: indent, color, radius, row_height, text_scale, guides, toggle_on_click, takes_keys
    let (tree, _) = small_tree();
    let mut widget = TreeWidget::new(tree);

    assert!(widget.takes_keys(), "default true, C# TakesKeys");
    assert!(widget.color().is_none(), "no colour is the skin's surface");
    assert!(near(widget.radius(), 0.0), "no radius is the skin's");
    assert!(!widget.focus_line());
    assert!(widget.show_guides());

    widget.set_indent(22.0);
    assert!(near(widget.indent(), 22.0));
    assert!(near(widget.tree().indent(), 22.0), "the model follows");
    widget.set_indent(1000.0);
    assert!(near(widget.indent(), 64.0), "clamped to the widest");
    widget.set_indent(-3.0);
    assert!(near(widget.indent(), 0.0));
    widget.set_indent(f32::NAN);
    assert!(near(widget.indent(), 0.0), "not finite changes nothing");

    let blue = Color::rgba(0.1, 0.2, 0.9, 1.0);
    widget.set_color(Some(blue));
    assert_eq!(widget.color(), Some(blue));
    widget.set_color(None);
    assert!(widget.color().is_none());

    widget.set_radius(7.0);
    assert!(near(widget.radius(), 7.0));
    widget.set_radius(-1.0);
    assert!(near(widget.radius(), 0.0));
    widget.set_radius(f32::INFINITY);
    assert!(near(widget.radius(), 0.0));

    widget.set_row_height(30.0);
    assert!(near(widget.row_height(), 30.0));
    widget.set_font_size(18.0);
    assert!(near(widget.font_size(), 18.0));
    widget.set_show_guides(false);
    assert!(!widget.show_guides());
    widget.set_arrows_press(true);
    assert!(widget.arrows_press());
    widget.set_focus_line(true);
    assert!(widget.focus_line());
}

#[test]
fn a_tree_that_does_not_take_keys_is_not_focusable() {
    // C# `Focusable => TakesKeys`
    let (tree, _) = small_tree();
    let mut widget = TreeWidget::new(tree);
    assert!(widget.focusable());
    widget.set_takes_keys(false);
    assert!(!widget.takes_keys());
    assert!(!widget.focusable());
    widget.set_takes_keys(true);
    assert!(widget.focusable());
}

#[test]
fn keys_pass_a_tree_that_does_not_take_them() {
    let (tree, [_, a, _]) = small_tree();
    let mut widget = TreeWidget::new(tree);
    widget.set_takes_keys(false);
    widget.tree_mut().select(Some(a));
    let mut rig = Rig::new(widget, vec2(300.0, 200.0));
    let at = rig.bounds().center();
    rig.click(at);
    rig.actions();
    let before = rig.tree().tree().selected();
    rig.key(Key::Down);
    assert_eq!(rig.tree().tree().selected(), before, "Down went nowhere");
    assert!(
        rig.custom("tree.select:").is_empty(),
        "and nothing was said about it"
    );
}

#[test]
fn a_tree_that_takes_keys_moves_with_them() {
    let (tree, [root, ..]) = small_tree();
    let mut widget = TreeWidget::new(tree);
    widget.tree_mut().set_toggle_on_click(false);
    widget.tree_mut().select(Some(root));
    let mut rig = Rig::new(widget, vec2(300.0, 200.0));
    let top = rig.bounds();
    let row = rig.tree().row_height();
    // a press on the root's row focuses the tree and keeps the root picked
    rig.click(vec2(top.x + 150.0, top.y + row * 0.5));
    rig.actions();
    rig.key(Key::Down);
    assert_ne!(rig.tree().tree().selected(), Some(root));
    assert!(!rig.custom("tree.select:").is_empty());
}

#[test]
fn columns_share_the_width_by_their_widths() {
    // C# ColumnLeft: a share of the sum of max(0, width)
    let columns = [column("a", 1.0), column("b", 3.0), column("c", 0.0)];
    assert!(near(column_left(&columns, 0, 10.0, 410.0), 10.0));
    assert!(near(column_left(&columns, 1, 10.0, 410.0), 110.0));
    assert!(near(column_left(&columns, 2, 10.0, 410.0), 410.0));
    assert!(
        near(column_left(&columns, 9, 10.0, 410.0), 410.0),
        "past the last one ends at the right"
    );

    // a column that is below zero counts as nothing
    let negative = [column("a", -50.0), column("b", 2.0)];
    assert!(near(column_left(&negative, 1, 0.0, 100.0), 0.0));

    // all of nothing leaves them at the left
    let none = [column("a", 0.0), column("b", 0.0)];
    assert!(near(column_left(&none, 1, 5.0, 105.0), 5.0));
    assert!(near(column_left(&[], 1, 5.0, 105.0), 5.0));
}

#[test]
fn the_titles_sit_in_a_strip_over_the_rows_with_one_cell_each() {
    let (tree, [root, ..]) = small_tree();
    let mut widget = TreeWidget::new(tree);
    widget.set_columns(vec![column("Name", 2.0), column("Size", 1.0)]);
    let bounds = Rect::new(10.0, 20.0, 300.0, 200.0);

    assert!(near(widget.header_height(), widget.row_height()));
    let rows = widget.rows_area(bounds);
    assert!(near(rows.y, bounds.y + widget.row_height()));
    assert!(near(rows.height, bounds.height - widget.row_height()));

    let first = widget.header_bounds(bounds, 0).expect("first title");
    let second = widget.header_bounds(bounds, 1).expect("second title");
    assert!(near(first.x, bounds.x));
    assert!(near(first.width, 200.0), "two parts of three");
    assert!(near(second.x, first.right()));
    assert!(
        near(second.right(), bounds.right()),
        "the last one reaches the edge"
    );
    assert!(near(first.y, bounds.y) && near(first.height, widget.row_height()));
    assert!(widget.header_bounds(bounds, 2).is_none());

    assert_eq!(widget.header_at(bounds, first.center()), Some(0));
    assert_eq!(widget.header_at(bounds, second.center()), Some(1));
    assert_eq!(
        widget.header_at(bounds, vec2(bounds.x + 5.0, rows.y + 4.0)),
        None
    );

    // the row of the root is just under the strip
    let row = widget.row_bounds(bounds, root).expect("visible row");
    assert!(near(row.y, rows.y));
    assert!(near(row.height, widget.row_height()));

    // without columns the rows have all of it
    widget.set_columns(Vec::new());
    assert!(near(widget.header_height(), 0.0));
    assert!(near(widget.rows_area(bounds).y, bounds.y));
    assert!(widget.header_bounds(bounds, 0).is_none());
}

#[test]
fn a_press_on_a_title_says_which_and_leaves_the_sorting_to_the_owner() {
    // C# OnHeaderPressed(int) and PressHeader(int): the owner sorts and says which column is sorted
    let (tree, _) = small_tree();
    let mut widget = TreeWidget::new(tree);
    widget.set_columns(vec![column("Name", 1.0), column("Size", 1.0)]);
    let mut rig = Rig::new(widget, vec2(300.0, 200.0));
    let bounds = rig.bounds();
    let second = rig.tree().header_bounds(bounds, 1).expect("title");

    rig.click(second.center());
    assert_eq!(rig.custom("tree.header:"), vec!["tree.header:1".to_owned()]);
    assert_eq!(
        rig.tree().tree().sort_column(),
        None,
        "the tree doesn't sort by itself"
    );
    assert!(
        rig.tree().tree().selected().is_none(),
        "a press on a title picks no row"
    );
}

#[test]
fn text_is_cut_with_dots_and_nothing_when_the_dots_do_not_fit() {
    // C# Cut / FitCell: "..." at the end, nothing when two lots of dots don't fit the room
    let m = mono(10.0);
    assert_eq!(fit_text_by("short", 100.0, &m), "short", "fits whole");
    assert_eq!(fit_text_by("exactly ten", 110.0, &m), "exactly ten");
    // 8 characters of room: 5 letters and 3 dots
    assert_eq!(fit_text_by("a longer name", 80.0, &m), "a lon...");
    assert_eq!(
        fit_text_by("anything", 59.0, &m),
        "",
        "two lots of dots are 60"
    );
    // 60 is the least that gets past the guard: three letters and the dots (C# CutLength is as much as fits
    // with the dots after it, so the dots are never alone while a letter fits)
    assert_eq!(fit_text_by("anything", 60.0, &m), "any...");
    // a blank is not left hanging before the dots (C# CutLength trims whitespace at the cut)
    assert_eq!(fit_text_by("ab cdefgh", 60.0, &m), "ab...");
    assert_eq!(fit_text_by("anything", 0.0, &m), "");
    assert_eq!(fit_text_by("anything", -4.0, &m), "");
    assert_eq!(fit_text_by("anything", f32::NAN, &m), "");
    assert_eq!(fit_text_by("", 100.0, &m), "");
    // characters are cut whole
    assert_eq!(fit_text_by("ééééééééé", 60.0, &m), "ééé...");
    assert_eq!(fit_text_by("ééééééééé", 70.0, &m), "éééé...");
}

#[test]
fn a_real_font_cuts_to_the_room() {
    let font = Font::mono();
    let text = "a name much longer than the room it gets";
    let room = 120.0;
    let cut = fit_text(&font, text, 14.0, room);
    assert!(cut.ends_with("..."));
    assert!(font.measure(&cut, 14.0).x <= room + 1.0e-3);
    assert_eq!(fit_text(&font, "x", 14.0, 1000.0), "x");
    assert_eq!(fit_text(&font, text, 14.0, 0.0), "");
}

#[test]
fn a_drag_copies_with_ctrl_and_on_a_mac_with_option() {
    // C# TreeView.CopyHeld: Ctrl on Windows and Linux, Option on a Mac
    let ctrl = Modifiers {
        control: true,
        ..Default::default()
    };
    let alt = Modifiers {
        alt: true,
        ..Default::default()
    };
    let none = Modifiers::default();
    assert!(copy_key_for(ctrl, false));
    assert!(!copy_key_for(alt, false));
    assert!(copy_key_for(alt, true));
    assert!(!copy_key_for(ctrl, true));
    assert!(!copy_key_for(none, false) && !copy_key_for(none, true));
    assert_eq!(
        copy_key_held(ctrl),
        copy_key_for(ctrl, cfg!(target_os = "macos"))
    );
}

#[test]
fn the_dock_host_reads_back_its_chrome() {
    // C# DockWorkspace: Chrome, HeaderHeight (script getter is the effective one, setter at least 18),
    // SplitterSize (1..=16)
    let mut dock = DockHost::new();
    assert!(dock.chrome());
    assert!(near(dock.header_height(), 28.0));
    assert!(near(dock.effective_header_height(), 28.0));
    assert!(near(dock.splitter_size(), 4.0));
    assert_eq!(
        dock.arranged_bounds(),
        Rect::default(),
        "nothing arranged yet"
    );

    dock.set_header_height(40.0);
    assert!(near(dock.header_height(), 40.0));
    dock.set_header_height(3.0);
    assert!(near(dock.header_height(), 18.0), "never under 18");
    dock.set_header_height(f32::NAN);
    assert!(
        near(dock.header_height(), 28.0),
        "not finite is the default"
    );

    dock.set_splitter_size(0.0);
    assert!(near(dock.splitter_size(), 1.0));
    dock.set_splitter_size(99.0);
    assert!(near(dock.splitter_size(), 16.0));
    dock.set_splitter_size(6.0);
    assert!(near(dock.splitter_size(), 6.0));
    dock.set_splitter_size(f32::NAN);
    assert!(near(dock.splitter_size(), 4.0));

    // without chrome there is no header strip, but the height is kept for when it comes back
    dock.set_header_height(34.0);
    dock.set_chrome_visible(false);
    assert!(!dock.chrome());
    assert!(near(dock.effective_header_height(), 0.0));
    assert!(near(dock.header_height(), 34.0));
    dock.set_chrome_visible(true);
    assert!(near(dock.effective_header_height(), 34.0));

    // the older call that sets all three still works
    dock.set_chrome(true, 30.0, 5.0);
    assert!(near(dock.header_height(), 30.0) && near(dock.splitter_size(), 5.0));
}

/// The keys the owner of a tree was told of, in order.
type Heard = Rc<RefCell<Vec<(TreeNodeId, TreeKeyInput)>>>;

/// A tree of three rows with an owner that listens, answering `answer` to everything.
fn listening(answer: bool) -> (Rig, Heard, [TreeNodeId; 3]) {
    let (tree, ids) = small_tree();
    let mut widget = TreeWidget::new(tree);
    widget.tree_mut().select(Some(ids[1]));
    let heard: Heard = Rc::default();
    let sink = Rc::clone(&heard);
    widget.set_on_key(Some(Box::new(move |id, input| {
        sink.borrow_mut().push((id, input.clone()));
        answer
    })));
    let mut rig = Rig::new(widget, vec2(300.0, 200.0));
    let b = rig.bounds();
    let row = rig.tree().row_height();
    // a press on the second row (alpha) focuses the tree and picks it
    rig.click(vec2(b.x + 150.0, b.y + row * 1.5));
    rig.actions();
    (rig, heard, ids)
}

#[test]
fn the_arrows_enter_and_space_walk_the_rows_like_the_c_keys() {
    // C# OnTextInput: UP/DOWN pick the row before/after, LEFT closes or goes to the parent, RIGHT opens or goes
    // to the first child, ENTER activates
    let (tree, [root, a, b]) = small_tree();
    let mut widget = TreeWidget::new(tree);
    // a press on an open row closes it (C# ToggleOnClick, true unless said otherwise): the press only gives the
    // keyboard here
    widget.tree_mut().set_toggle_on_click(false);
    widget.tree_mut().select(Some(root));
    let mut rig = Rig::new(widget, vec2(300.0, 200.0));
    let bounds = rig.bounds();
    let row = rig.tree().row_height();
    rig.click(vec2(bounds.x + 150.0, bounds.y + row * 0.5));
    rig.actions();

    rig.key(Key::Down);
    assert_eq!(rig.tree().tree().selected(), Some(a));
    rig.key(Key::Down);
    assert_eq!(rig.tree().tree().selected(), Some(b));
    rig.key(Key::Down);
    assert_eq!(rig.tree().tree().selected(), Some(b), "the last row stays");
    rig.key(Key::Up);
    assert_eq!(rig.tree().tree().selected(), Some(a));
    rig.key(Key::Left);
    assert_eq!(
        rig.tree().tree().selected(),
        Some(root),
        "a leaf goes to its parent"
    );
    rig.key(Key::Left);
    assert!(
        !rig.tree().tree().node(root).unwrap().expanded,
        "an open row closes"
    );
    rig.key(Key::Right);
    assert!(
        rig.tree().tree().node(root).unwrap().expanded,
        "a closed one opens"
    );
    rig.key(Key::Right);
    assert_eq!(
        rig.tree().tree().selected(),
        Some(a),
        "an open one goes to its first child"
    );

    rig.actions();
    rig.key(Key::Enter);
    let submitted = rig
        .actions()
        .into_iter()
        .any(|action| matches!(action, Action::Submitted(text) if text == "alpha"));
    assert!(submitted, "Enter activates the row");
}

#[test]
fn a_paste_goes_to_the_owner_for_the_picked_row() {
    // C# OnPaste: `OnKey(picked, PASTE)`, taken even though the tree has no use of it (TakesEmptyPaste)
    let (mut rig, heard, ids) = listening(true);
    rig.step(InputEvent::Paste("clipboard".to_owned()));
    assert_eq!(
        heard.borrow().as_slice(),
        &[(ids[1], TreeKeyInput::Paste("clipboard".to_owned()))]
    );
}

#[test]
fn a_paste_says_so_as_an_action_for_a_script() {
    let (tree, [_, a, _]) = small_tree();
    let mut widget = TreeWidget::new(tree);
    widget.tree_mut().select(Some(a));
    widget.set_key_events(true);
    assert!(widget.key_events() && widget.wants_keys());
    let mut rig = Rig::new(widget, vec2(300.0, 200.0));
    let bounds = rig.bounds();
    let row = rig.tree().row_height();
    rig.click(vec2(bounds.x + 150.0, bounds.y + row * 1.5));
    rig.actions();
    rig.step(InputEvent::Paste("x".to_owned()));
    assert_eq!(
        rig.custom("tree.key:"),
        vec![format!("tree.key:{}:paste", a.get())]
    );
}

#[test]
fn a_paste_goes_nowhere_without_the_keyboard_or_a_picked_row() {
    let (tree, [_, a, _]) = small_tree();
    let mut widget = TreeWidget::new(tree);
    widget.set_key_events(true);
    widget.set_takes_keys(false);
    widget.tree_mut().select(Some(a));
    let mut rig = Rig::new(widget, vec2(300.0, 200.0));
    rig.step(InputEvent::Paste("x".to_owned()));
    assert!(rig.custom("tree.key:").is_empty(), "no keyboard, no paste");

    let (tree, _) = small_tree();
    let mut widget = TreeWidget::new(tree);
    widget.set_key_events(true);
    let mut rig = Rig::new(widget, vec2(300.0, 200.0));
    let bounds = rig.bounds();
    rig.click(vec2(bounds.x + 150.0, bounds.bottom() - 2.0));
    rig.actions();
    rig.step(InputEvent::Paste("x".to_owned()));
    assert!(
        rig.custom("tree.key:").is_empty(),
        "no picked row, nobody to tell"
    );
}

#[test]
fn the_owner_has_first_go_at_a_typed_character() {
    // C# OnTextInput: the owner first, the type-to-find after, and not when the owner used it
    let (mut rig, heard, ids) = listening(true);
    rig.ui
        .get_mut::<TreeWidget>(rig.id)
        .unwrap()
        .tree_mut()
        .set_type_to_find(true);
    rig.step(InputEvent::Text("b".to_owned()));
    assert_eq!(
        heard.borrow().as_slice(),
        &[(ids[1], TreeKeyInput::Char('b'))]
    );
    assert_eq!(
        rig.tree().tree().selected(),
        Some(ids[1]),
        "used by the owner, so the find did not move to beta"
    );

    let (mut rig, heard, ids) = listening(false);
    rig.ui
        .get_mut::<TreeWidget>(rig.id)
        .unwrap()
        .tree_mut()
        .set_type_to_find(true);
    rig.step(InputEvent::Text("b".to_owned()));
    assert_eq!(heard.borrow().len(), 1);
    assert_eq!(
        rig.tree().tree().selected(),
        Some(ids[2]),
        "not used, so type-to-find went on to beta"
    );
}

#[test]
fn escape_reaches_the_owner_after_the_find_and_not_before() {
    // C# OnEscape: a drag, an edit and a find go first, one at a time, then OnKey(item, ESCAPE)
    let (mut rig, heard, ids) = listening(false);
    rig.ui
        .get_mut::<TreeWidget>(rig.id)
        .unwrap()
        .tree_mut()
        .set_type_to_find(true);
    rig.step(InputEvent::Text("z".to_owned()));
    heard.borrow_mut().clear();
    rig.key(Key::Escape);
    assert!(
        heard.borrow().is_empty(),
        "the first Escape cleared what was typed"
    );
    assert_eq!(rig.tree().tree().find_text(), "");
    rig.key(Key::Escape);
    assert_eq!(heard.borrow().as_slice(), &[(ids[1], TreeKeyInput::Escape)]);
}

#[test]
fn a_press_becomes_a_drag_past_six_pixels_and_not_before() {
    // C# DRAG_START 6
    let (tree, _) = small_tree();
    let mut rig = Rig::new(TreeWidget::new(tree), vec2(300.0, 200.0));
    let bounds = rig.bounds();
    let row = rig.tree().row_height();
    let start = vec2(bounds.x + 150.0, bounds.y + row * 1.5);
    rig.step(InputEvent::moved(start));
    rig.step(InputEvent::mouse(MouseButton::Left, true, start));
    rig.step(InputEvent::moved(start + vec2(0.0, 5.5)));
    assert!(!rig.tree().is_dragging(), "5.5 px is still a click");
    rig.step(InputEvent::moved(start + vec2(0.0, 6.5)));
    assert!(rig.tree().is_dragging(), "6.5 px is a drag");
    rig.step(InputEvent::mouse(
        MouseButton::Left,
        false,
        start + vec2(0.0, 6.5),
    ));
    assert!(!rig.tree().is_dragging(), "letting go ends it");
}

#[test]
fn escape_drops_a_drag_and_nothing_moves() {
    // C# CancelDrag from OnEscape
    let (tree, _) = small_tree();
    let mut rig = Rig::new(TreeWidget::new(tree), vec2(300.0, 200.0));
    let bounds = rig.bounds();
    let row = rig.tree().row_height();
    let start = vec2(bounds.x + 150.0, bounds.y + row * 1.5);
    rig.step(InputEvent::moved(start));
    rig.step(InputEvent::mouse(MouseButton::Left, true, start));
    rig.step(InputEvent::moved(start + vec2(0.0, row * 1.0)));
    assert!(rig.tree().is_dragging());
    rig.actions();
    rig.key(Key::Escape);
    assert!(!rig.tree().is_dragging());
    rig.step(InputEvent::mouse(
        MouseButton::Left,
        false,
        start + vec2(0.0, row * 1.0),
    ));
    assert!(rig.custom("tree.move:").is_empty() && rig.custom("tree.copy:").is_empty());
}

#[test]
fn a_drag_at_the_bottom_edge_scrolls_the_rows_by_itself() {
    // C# UpdateDrag: near an end the rows scroll, EDGE_ROWS 1.5, EDGE_SPEED 14 rows a second
    let mut tree = TreeView::new();
    for i in 0..100 {
        let id = tree.create_node(format!("row {i}"));
        tree.add_root(id);
    }
    tree.refresh_visible();
    let mut rig = Rig::new(TreeWidget::new(tree), vec2(300.0, 120.0));
    let bounds = rig.bounds();
    let row = rig.tree().row_height();
    let start = vec2(bounds.x + 150.0, bounds.y + row * 0.5);
    rig.step(InputEvent::moved(start));
    rig.step(InputEvent::mouse(MouseButton::Left, true, start));
    let low = vec2(start.x, bounds.bottom() - 2.0);
    rig.step(InputEvent::moved(low));
    assert!(rig.tree().is_dragging());
    let before = rig.tree().scroll_offset();
    rig.tick(30);
    assert!(
        rig.tree().scroll_offset() > before,
        "half a second at the edge moved the rows"
    );
    rig.step(InputEvent::mouse(MouseButton::Left, false, low));

    // in the middle of the rows nothing scrolls by itself
    let middle = vec2(start.x, bounds.center().y);
    rig.step(InputEvent::moved(start));
    rig.step(InputEvent::mouse(MouseButton::Left, true, start));
    rig.step(InputEvent::moved(middle));
    let held = rig.tree().scroll_offset();
    rig.tick(30);
    assert!(near(rig.tree().scroll_offset(), held));
}

fn themed(row: Option<f32>, header: Option<f32>) -> Theme {
    Theme::dark().with_metrics(ThemeMetrics {
        row_height: row,
        pane_header_height: header,
        ..ThemeMetrics::NONE
    })
}

#[test]
fn the_tree_takes_its_row_height_from_the_skin_and_keeps_what_was_set() {
    let (tree, _) = small_tree();
    let mut widget = TreeWidget::new(tree);
    assert!(near(widget.row_height(), 22.0));
    assert_eq!(widget.row_height_override(), None);

    // the skin's number, however often it is said
    widget.theme_changed(&themed(Some(30.0), None));
    widget.theme_changed(&themed(Some(30.0), None));
    assert!(near(widget.row_height(), 30.0));
    assert!(near(widget.tree().row_height(), 30.0), "the model follows");

    // what was set wins and stays through a change of skin
    widget.set_row_height(26.0);
    assert!(near(widget.row_height(), 26.0));
    widget.theme_changed(&themed(Some(40.0), None));
    assert!(near(widget.row_height(), 26.0));
    assert_eq!(widget.row_height_override(), Some(26.0));

    // taking it back lands on the skin's, and a skin with no say on the default
    widget.clear_row_height();
    assert!(near(widget.row_height(), 40.0));
    widget.theme_changed(&themed(None, None));
    assert!(near(widget.row_height(), 22.0));

    // the clamp is of what is used, the number set is kept as it was
    widget.set_row_height(100.0);
    assert!(near(widget.row_height(), 48.0));
    assert_eq!(widget.row_height_override(), Some(100.0));
    widget.set_row_height(f32::NAN);
    assert_eq!(
        widget.row_height_override(),
        Some(100.0),
        "not finite changes nothing"
    );
}

#[test]
fn the_tree_text_size_follows_the_skin_until_one_is_set() {
    let (tree, _) = small_tree();
    let mut widget = TreeWidget::new(tree);
    assert!(near(widget.font_size(), 14.0));
    let skin = Theme::dark().with_metrics(ThemeMetrics {
        body_scale: Some(1.0),
        font_size: Some(18.0),
        ..ThemeMetrics::NONE
    });
    widget.theme_changed(&skin);
    widget.theme_changed(&skin);
    assert!(near(widget.font_size(), 18.0), "no compounding on a repeat");
    widget.set_font_size(12.0);
    widget.theme_changed(&skin);
    assert!(near(widget.font_size(), 12.0));
    widget.clear_font_size();
    assert!(near(widget.font_size(), 18.0));
}

#[test]
fn the_dock_header_follows_the_skin_until_one_is_set() {
    let mut dock = DockHost::new();
    dock.theme_changed(&themed(None, Some(36.0)));
    dock.theme_changed(&themed(None, Some(36.0)));
    assert!(near(dock.header_height(), 36.0));
    assert_eq!(dock.header_height_override(), None);

    dock.set_header_height(24.0);
    dock.theme_changed(&themed(None, Some(50.0)));
    assert!(near(dock.header_height(), 24.0), "what was set stays");
    assert_eq!(dock.header_height_override(), Some(24.0));

    dock.clear_header_height();
    assert!(near(dock.header_height(), 50.0));
    // a skin may not go under 18 either
    dock.theme_changed(&themed(None, Some(4.0)));
    assert!(near(dock.header_height(), 18.0));
    dock.theme_changed(&themed(None, None));
    assert!(near(dock.header_height(), 28.0));

    dock.set_chrome_visible(false);
    dock.theme_changed(&themed(None, Some(36.0)));
    assert!(
        near(dock.effective_header_height(), 0.0),
        "no chrome, no strip"
    );
}

/// A UI with a dock host in it, the host's panes `own` (given a theme of its own) and `shared` (given nothing).
fn docked() -> (Ui, WidgetId, Theme) {
    let own = Theme::light().with_metrics(ThemeMetrics {
        row_height: Some(31.0),
        ..ThemeMetrics::NONE
    });
    let mut dock = DockHost::new();
    dock.pane_ui_mut("shared");
    dock.pane_ui_mut("own").set_theme(own);
    let mut ui = Ui::new();
    ui.set_scales(2.0, 1.5);
    ui.set_theme(Theme::dark());
    let id = ui.add(dock);
    (ui, id, own)
}

fn dock_of(ui: &Ui, id: WidgetId) -> &DockHost {
    ui.get::<DockHost>(id).expect("dock host")
}

#[test]
fn panes_inherit_the_theme_and_scales_on_attach_and_keep_a_theme_of_their_own() {
    let (ui, id, own) = docked();
    let host = dock_of(&ui, id);
    assert_eq!(host.ensure_pane_ui("shared").base_theme(), ui.theme);
    assert!(near(host.ensure_pane_ui("shared").scale(), 2.0));
    assert!(near(host.ensure_pane_ui("shared").display_scale(), 1.5));
    assert_eq!(
        host.ensure_pane_ui("own").base_theme(),
        own,
        "its own theme stays"
    );
    assert!(
        near(host.ensure_pane_ui("own").display_scale(), 1.5),
        "scales are not a choice of the pane"
    );
}

#[test]
fn a_theme_change_reaches_the_panes_that_took_the_hosts_and_not_the_others() {
    let (mut ui, id, own) = docked();
    ui.set_theme(Theme::light());
    let host = dock_of(&ui, id);
    assert_eq!(host.ensure_pane_ui("shared").base_theme(), ui.theme);
    assert_eq!(host.ensure_pane_ui("own").base_theme(), own);
    // a second change, and the same one again, land the same way
    ui.set_theme(Theme::dark());
    ui.set_theme(Theme::dark());
    let host = dock_of(&ui, id);
    assert_eq!(host.ensure_pane_ui("shared").base_theme(), ui.theme);
    assert_eq!(host.ensure_pane_ui("own").base_theme(), own);
}

#[test]
fn a_scale_change_such_as_a_move_to_another_display_reaches_every_pane() {
    let (mut ui, id, _) = docked();
    ui.set_scales(1.0, 3.0);
    let host = dock_of(&ui, id);
    for pane in ["shared", "own"] {
        let pane_ui = host.ensure_pane_ui(pane);
        assert!(near(pane_ui.scale(), 1.0), "{pane}");
        assert!(near(pane_ui.display_scale(), 3.0), "{pane}");
    }
}

#[test]
fn a_pane_made_after_the_attach_starts_in_the_hosts_theme_and_scales() {
    let (ui, id, _) = docked();
    let host = dock_of(&ui, id);
    let late = host.ensure_pane_ui("late");
    assert_eq!(late.base_theme(), ui.theme);
    assert!(near(late.scale(), 2.0) && near(late.display_scale(), 1.5));
}

#[test]
fn a_pane_ui_back_from_a_secondary_window_takes_the_hosts_scales() {
    let (mut ui, id, _) = docked();
    let detached = dock_of(&ui, id).take_pane_ui("shared").expect("pane ui");
    assert!(!dock_of(&ui, id).has_pane_ui("shared"));
    // the host moved to another display while the pane was away
    ui.set_scales(1.25, 2.5);
    let mut detached = detached;
    detached.set_scales(1.0, 1.0);
    dock_of(&ui, id).restore_pane_ui("shared", detached);
    let host = dock_of(&ui, id);
    let back = host.ensure_pane_ui("shared");
    assert!(near(back.scale(), 1.25) && near(back.display_scale(), 2.5));
    assert_eq!(back.base_theme(), ui.theme);
}

#[test]
fn a_host_added_to_a_ui_is_told_that_uis_theme_and_scales() {
    // the attachment delivers both, on whatever they are in the UI it lands in
    let mut ui = Ui::new();
    ui.set_scales(1.0, 2.0);
    ui.set_theme(Theme::light());
    let mut dock = DockHost::new();
    dock.pane_ui_mut("shared");
    let id = ui.add(dock);
    let host = dock_of(&ui, id);
    assert_eq!(host.ensure_pane_ui("shared").base_theme(), ui.theme);
    assert!(near(host.ensure_pane_ui("shared").display_scale(), 2.0));
}

#[test]
fn a_pane_away_in_a_popout_while_the_theme_changed_comes_back_in_the_current_one() {
    let (mut ui, id, _) = docked();
    let mut away = dock_of(&ui, id).take_pane_ui("shared").expect("pane ui");
    // the popout's window leaves its theme alone, the host changes
    ui.set_theme(Theme::light());
    assert_ne!(away.base_theme(), ui.theme, "it was not reached while away");
    away.set_scales(1.0, 1.0);
    dock_of(&ui, id).restore_pane_ui("shared", away);
    let host = dock_of(&ui, id);
    assert_eq!(host.ensure_pane_ui("shared").base_theme(), ui.theme);
    // and it goes on following the host
    ui.set_theme(Theme::dark());
    assert_eq!(
        dock_of(&ui, id).ensure_pane_ui("shared").base_theme(),
        ui.theme
    );
}

#[test]
fn a_theme_given_in_the_popout_is_kept_when_the_pane_comes_back() {
    let (mut ui, id, _) = docked();
    let given = Theme::light().with_metrics(ThemeMetrics {
        row_height: Some(27.0),
        ..ThemeMetrics::NONE
    });
    let mut away = dock_of(&ui, id).take_pane_ui("shared").expect("pane ui");
    away.set_theme(given);
    ui.set_theme(Theme::light());
    dock_of(&ui, id).restore_pane_ui("shared", away);
    let host = dock_of(&ui, id);
    assert_eq!(host.ensure_pane_ui("shared").base_theme(), given);
    // it has a theme of its own now: later changes of the host leave it
    ui.set_theme(Theme::dark());
    assert_eq!(
        dock_of(&ui, id).ensure_pane_ui("shared").base_theme(),
        given
    );
}

#[test]
fn a_pane_with_its_own_theme_stays_its_own_through_a_popout() {
    let (mut ui, id, own) = docked();
    let away = dock_of(&ui, id).take_pane_ui("own").expect("pane ui");
    ui.set_theme(Theme::light());
    dock_of(&ui, id).restore_pane_ui("own", away);
    assert_eq!(dock_of(&ui, id).ensure_pane_ui("own").base_theme(), own);
}

#[test]
fn a_press_on_an_open_row_closes_it_unless_toggle_on_click_is_off() {
    // C# TreeView.cs: `if (at.HasChildren && ToggleOnClick) Toggle(at)`, ToggleOnClick true by default
    let (tree, [root, ..]) = small_tree();
    let mut rig = Rig::new(TreeWidget::new(tree), vec2(300.0, 200.0));
    let bounds = rig.bounds();
    let row = rig.tree().row_height();
    let on_root = vec2(bounds.x + 150.0, bounds.y + row * 0.5);
    assert!(rig.tree().tree().toggle_on_click());
    rig.click(on_root);
    assert!(!rig.tree().tree().node(root).unwrap().expanded, "closed");
    // a second press at once on the same row would be a double click, which activates instead
    rig.time += 1.0;
    rig.click(on_root);
    assert!(
        rig.tree().tree().node(root).unwrap().expanded,
        "opened again"
    );
    rig.time += 1.0;

    rig.ui
        .get_mut::<TreeWidget>(rig.id)
        .unwrap()
        .tree_mut()
        .set_toggle_on_click(false);
    rig.click(on_root);
    assert!(
        rig.tree().tree().node(root).unwrap().expanded,
        "left as it was"
    );
}

/// A UI whose dock host sits at the top left, 500 x 400 in an 800 x 600 screen, with a `left` and a `right` pane.
fn two_panes(can_float: bool) -> (Ui, WidgetId) {
    let dock = DockHost::new();
    for (id, side) in [
        ("left", horizon_docking::DockSide::Left),
        ("right", horizon_docking::DockSide::Right),
    ] {
        let mut pane = horizon_docking::DockPane::new(id);
        pane.default_side = side;
        pane.default_ratio = 0.5;
        let mut view = horizon_ui::dock_widget::DockPaneView::new(id, id);
        view.can_float = can_float;
        dock.register_pane(pane, view).expect("register");
    }
    let mut ui = Ui::new();
    let id = ui.add(dock);
    ui.set_style(
        id,
        Style {
            size: vec2(500.0, 400.0),
            anchor: horizon_core::Origin::TopLeft,
            pivot: Some(horizon_core::Origin::TopLeft),
            ..Default::default()
        },
    );
    ui.update(&InputState::default(), SCREEN, DT);
    (ui, id)
}

/// Presses on the header of `left`, drags out to `to` over a few moves and lets go there.
fn drag_left_header_to(ui: &mut Ui, id: WidgetId, to: Vec2) {
    let header = dock_of(ui, id)
        .pane_header_bounds("left")
        .expect("header")
        .center();
    let mut input = InputState::default();
    let mut time = 0.0;
    let mut step = |ui: &mut Ui, event: InputEvent| {
        input.end_frame();
        time += 0.02;
        input.push_at(time, event);
        ui.update(&input, SCREEN, DT);
    };
    step(ui, InputEvent::moved(header));
    step(ui, InputEvent::mouse(MouseButton::Left, true, header));
    step(ui, InputEvent::moved(header + vec2(12.0, 0.0)));
    step(ui, InputEvent::moved((header + to) * 0.5));
    step(ui, InputEvent::moved(to));
    step(ui, InputEvent::mouse(MouseButton::Left, false, to));
}

fn floating(ui: &Ui, id: WidgetId, pane: &str) -> bool {
    dock_of(ui, id)
        .workspace()
        .layout_state()
        .floating
        .iter()
        .any(|f| f.pane_id == pane)
}

#[test]
fn a_header_let_go_outside_the_host_opens_a_popout_when_popouts_are_on() {
    let (mut ui, id) = two_panes(true);
    dock_of(&ui, id).set_popout_enabled(true);
    let outside = vec2(700.0, 300.0);
    assert!(!ui.bounds(id).unwrap().contains(outside));
    drag_left_header_to(&mut ui, id, outside);

    let host = dock_of(&ui, id);
    let requests = host.drain_popout_requests();
    assert_eq!(requests.len(), 1, "one popout asked for");
    assert_eq!(requests[0].pane_id, "left");
    assert_eq!(
        requests[0].reason,
        horizon_ui::dock_widget::DockPopoutReason::DragOut
    );
    assert!(host.is_popped_out("left"));
    assert!(
        !floating(&ui, id, "left"),
        "not floated inside the workspace as well"
    );
    let acted: Vec<String> = ui
        .drain_actions()
        .filter_map(|(_, a)| match a {
            Action::Custom(s) if s.starts_with("dock.popout:left:") => Some(s),
            _ => None,
        })
        .collect();
    assert_eq!(acted.len(), 1, "the script is told once");
}

#[test]
fn a_header_let_go_outside_the_host_floats_without_popouts_and_keeps_the_pane_when_it_cannot_float()
{
    // popouts off, the default: the workspace's float is the behaviour
    let (mut ui, id) = two_panes(true);
    drag_left_header_to(&mut ui, id, vec2(700.0, 300.0));
    assert!(dock_of(&ui, id).drain_popout_requests().is_empty());
    assert!(!dock_of(&ui, id).is_popped_out("left"));

    // popouts on, but the pane may not float: no window for it either
    let (mut ui, id) = two_panes(false);
    dock_of(&ui, id).set_popout_enabled(true);
    drag_left_header_to(&mut ui, id, vec2(700.0, 300.0));
    assert!(dock_of(&ui, id).drain_popout_requests().is_empty());
    assert!(!dock_of(&ui, id).is_popped_out("left"));
    assert!(!floating(&ui, id, "left"));
}

#[test]
fn a_header_let_go_inside_the_host_never_opens_a_popout() {
    let (mut ui, id) = two_panes(true);
    dock_of(&ui, id).set_popout_enabled(true);
    let bounds = ui.bounds(id).unwrap();
    drag_left_header_to(&mut ui, id, bounds.center() + vec2(20.0, 60.0));
    assert!(dock_of(&ui, id).drain_popout_requests().is_empty());
    assert!(!dock_of(&ui, id).is_popped_out("left"));
}

#[test]
fn a_layout_loaded_at_the_same_size_arranges_again_and_lets_go_of_what_is_gone() {
    let (mut ui, id) = two_panes(true);
    let host = dock_of(&ui, id);
    let json = host.save_layout_json().expect("save");
    let before = (
        host.pane_content_bounds("left").expect("left"),
        host.pane_content_bounds("right").expect("right"),
    );
    let area = host.arranged_bounds();

    // narrow the left pane, lay it out at that, then put the saved layout back, all at the one size
    assert!(host.dock_to("left", horizon_docking::DockSide::Left, None, 0.2));
    ui.update(&InputState::default(), SCREEN, DT);
    let narrow = dock_of(&ui, id).pane_content_bounds("left").expect("left");
    assert!(narrow.width < before.0.width - 1.0, "it did narrow");

    let host = dock_of(&ui, id);
    assert!(host.load_layout_json(&json));
    assert_eq!(host.arranged_bounds(), area, "same size, same area");
    assert_eq!(
        host.pane_content_bounds("left"),
        Some(before.0),
        "hit rectangles are those of the layout loaded, before the next frame"
    );
    assert_eq!(host.pane_content_bounds("right"), Some(before.1));
    assert!(host.pane_header_bounds("left").is_some());
}

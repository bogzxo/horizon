//! The panes of a terminal tab over the real emulator, driven as an application drives them: split, focused, swapped,
//! zoomed and closed, what is selected and marked in one of them, and moving through what has scrolled away.

use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_terminal::split_tree::{SplitDirection, SplitOrientation};
use horizon_ui::terminal_widget::{Closed, TerminalSplits, TerminalWidget};
use horizon_ui::{EventCtx, Widget};

fn pane(name: &str) -> TerminalWidget {
    let mut pane = TerminalWidget::new(40, 6);
    pane.set_pane_name(Some(name.to_owned()));
    pane.feed_str(name);
    pane
}

/// The first row of the pane that has the keyboard, which is the name it was made with.
fn active(tab: &TerminalSplits) -> String {
    let pane = tab.active_pane().expect("a pane with the keyboard");
    let screen = pane.emulator().expect("a pane over the emulator").terminal();
    screen.row_at(0).expect("a first row").text().trim_end().to_owned()
}

/// Runs the layout an application runs every frame, so that the panes have a place and neighbours can be found.
fn settle(tab: &mut TerminalSplits) {
    let bounds = Rect::new(0., 0., 640., 320.);
    let mut ctx = EventCtx::new(bounds, bounds, true, false, false, true, Font::mono());
    for _ in 0..3 {
        tab.tick(&mut ctx, 0.01);
    }
}

#[test]
fn panes_are_split_focused_swapped_zoomed_and_closed() {
    let mut tab = TerminalSplits::new(pane("one"));
    tab.set_animated(false);
    settle(&mut tab);
    let first = tab.active().unwrap();
    let second = tab.split(SplitOrientation::Horizontal, pane("two")).unwrap();
    settle(&mut tab);
    assert_eq!((tab.pane_count(), active(&tab).as_str()), (2, "two"), "the new pane has the keyboard");

    assert!(tab.focus_neighbour(SplitDirection::Left));
    assert_eq!(active(&tab), "one");
    assert!(!tab.focus_neighbour(SplitDirection::Left), "nothing lies further left");
    assert!(!tab.focus_neighbour(SplitDirection::Up), "nor above");

    let places = (tab.pane_bounds(first), tab.pane_bounds(second));
    assert!(tab.swap_neighbour(SplitDirection::Right));
    settle(&mut tab);
    assert_eq!(active(&tab), "one", "the pane keeps the keyboard where it goes");
    assert_eq!(tab.active(), Some(second), "an id is a place, and it stands where the other one was");
    assert_eq!((tab.pane_bounds(first), tab.pane_bounds(second)), places);
    assert!(tab.focus_neighbour(SplitDirection::Left));
    assert_eq!(active(&tab), "two", "the other one is where it was");
    assert!(tab.focus_neighbour(SplitDirection::Right));
    assert!(!tab.swap_neighbour(SplitDirection::Right));

    tab.toggle_zoom();
    assert_eq!(tab.zoomed(), tab.active());
    tab.toggle_zoom();
    assert_eq!(tab.zoomed(), None);

    tab.split(SplitOrientation::Vertical, pane("three")).unwrap();
    settle(&mut tab);
    assert_eq!(tab.pane_count(), 3);
    assert_ne!(tab.close_pane(None), Closed::Tab);
    assert_ne!(tab.close_pane(None), Closed::Tab);
    assert_eq!(tab.pane_count(), 1);
    assert_eq!(tab.close_pane(None), Closed::Tab, "the last pane closes the tab");
}

#[test]
fn a_tab_of_one_pane_has_nothing_to_zoom() {
    let mut tab = TerminalSplits::new(pane("one"));
    tab.toggle_zoom();
    assert_eq!(tab.zoomed(), None);
}

/// Two commands as a shell marks them, the first with a line of output, and the prompt after them.
const TWO_COMMANDS: &str = "\u{1b}]133;A\u{7}$ \u{1b}]133;B\u{7}echo hi\r\n\u{1b}]133;C\u{7}hi\r\n\u{1b}]133;D;0\u{7}\
\u{1b}]133;A\u{7}$ \u{1b}]133;B\u{7}false\r\n\u{1b}]133;C\u{7}\u{1b}]133;D;1\u{7}\u{1b}]133;A\u{7}$ \u{1b}]133;B\u{7}";

#[test]
fn the_commands_a_shell_marked_are_listed_with_their_output() {
    let mut pane = TerminalWidget::new(40, 6);
    pane.feed_str(TWO_COMMANDS);
    let blocks = pane.blocks();
    assert!(blocks.len() >= 2, "{} blocks", blocks.len());
    assert_eq!(pane.command_of(&blocks[0]), "echo hi");
    assert_eq!(pane.command_of(&blocks[1]), "false");
    assert_eq!(pane.output_of(&blocks[0]), "hi");

    assert!(pane.select_output(&blocks[0]));
    assert_eq!(pane.selected_text().trim_end(), "hi");
}

#[test]
fn an_unmarked_shell_has_no_commands_to_list() {
    let mut pane = TerminalWidget::new(40, 6);
    pane.feed_str("$ typed");
    assert!(pane.blocks().is_empty());
}

#[test]
fn a_selection_is_read_and_goes_when_something_is_typed() {
    let mut pane = TerminalWidget::new(40, 6);
    pane.feed_str("copy me");
    assert_eq!(pane.selected_text(), "");
    pane.select((0, 0), (6, 0));
    assert_eq!(pane.selected_text(), "copy me");
    pane.type_text("x");
    assert_eq!((pane.selected_text().as_str(), pane.take_input().as_slice()), ("", &b"x"[..]));
}

#[test]
fn scrolling_and_finding_move_the_pane() {
    let mut pane = TerminalWidget::new(40, 6);
    for row in 0..30 {
        pane.feed_str(&format!("line {row} needle\r\n"));
    }
    assert_eq!(pane.scrolled(), 0);
    pane.scroll_by(5);
    assert_eq!(pane.scrolled(), 5);
    pane.scroll_to_top();
    assert!(pane.scrolled() > 5);
    pane.scroll_to_bottom();
    assert_eq!(pane.scrolled(), 0);

    assert_eq!(pane.find("needle"), 30);
    assert_eq!((pane.finding(), pane.find_matches().len()), ("needle", 30));
    pane.clear_find();
    assert!(pane.find_matches().is_empty());
}

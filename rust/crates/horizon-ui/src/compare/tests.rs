//! The comparison as it is on the screen, with the pointer and the keys.

use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, Key, MouseButton};

use super::host::Plate;
use super::*;
use crate::accessibility::Role;
use crate::{Ui, WidgetId};

const BOUNDS: Rect = Rect::new(0.0, 0.0, 900.0, 500.0);

/// What a program for versions would do with a change.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Does {
    Take,
    PutBack,
}

/// What it heard of the comparison.
#[derive(Clone, Debug, PartialEq)]
enum Heard {
    Look(CompareLook),
    Took(String, bool),
}

#[derive(Default)]
struct Versions(Vec<Heard>);

impl CompareModel for Versions {
    type Does = Does;

    fn buttons(&self, is_editable: bool) -> Vec<(Does, ChangeButton)> {
        let take = (
            Does::Take,
            ChangeButton {
                label: "Take",
                tip: "Keep this change",
            },
        );
        let put_back = (
            Does::PutBack,
            ChangeButton {
                label: "Put Back",
                tip: "What was there before",
            },
        );
        if is_editable {
            vec![take, put_back]
        } else {
            vec![take]
        }
    }

    fn acts(view: &mut CompareView<Self>, does: Does, change: usize) {
        match does {
            Does::Take => {
                let (text, is_all) = if view.is_editable() {
                    view.before_with(change)
                } else {
                    view.after_without(change)
                };
                view.0.push(Heard::Took(text, is_all));
            }
            Does::PutBack => view.put_back(change),
        }
    }

    fn values(&self, before: &str, now: &str) -> Vec<ValueChange> {
        let value = |text: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix("value "))
                .map(str::to_owned)
        };
        let (Some(before), Some(now)) = (value(before), value(now)) else {
            return Vec::new();
        };
        let change = ValueChange {
            of: "File".into(),
            name: "value".into(),
            before,
            now,
            ..ValueChange::default()
        };
        if change.before == change.now {
            Vec::new()
        } else {
            vec![change]
        }
    }

    fn looks(&mut self, look: CompareLook) {
        self.0.push(Heard::Look(look));
    }
}

struct Rig {
    ui: Ui,
    id: WidgetId,
    input: InputState,
}

impl Rig {
    fn new(before: &str, after: &str) -> Self {
        let mut view = CompareView::of(Versions::default(), "notes.txt", before, after);
        view.set_editable(true);
        let mut ui = Ui::new();
        let id = ui.add(view);
        ui.style_mut(id).unwrap().size = BOUNDS.size();
        let mut rig = Self {
            ui,
            id,
            input: InputState::default(),
        };
        rig.frame();
        rig.frame();
        rig
    }

    fn frame(&mut self) {
        self.ui.update(&self.input, BOUNDS, 0.016);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
    }

    fn diff(&mut self) -> &mut CompareView<Versions> {
        self.ui.get_mut(self.id).unwrap()
    }

    fn looks(&mut self, look: CompareLook) {
        self.diff().set_look(look);
        self.frame();
        self.frame();
    }

    fn moves(&mut self, at: Vec2) {
        self.input.push(InputEvent::moved(at));
        self.frame();
    }

    fn click(&mut self, at: Vec2) {
        self.moves(at);
        for down in [true, false] {
            self.input
                .push(InputEvent::mouse(MouseButton::Left, down, at));
            self.frame();
        }
        self.frame();
    }

    /// The rows of a change that is in view.
    fn rows(&mut self, change: usize) -> Rect {
        let diff = self.diff();
        let shown = diff.changes_shown(&diff.places(BOUNDS));
        shown
            .into_iter()
            .find(|(at, _)| *at == change)
            .expect("the change is in view")
            .1
    }

    /// The buttons that are on show with the pointer over the window.
    fn plate(&mut self) -> Option<Plate<Does>> {
        let diff = self.diff();
        diff.plate(&diff.places(BOUNDS), true, false)
    }

    /// Goes to a change with the pointer and presses one of the buttons that are there then.
    fn acts(&mut self, does: Does, change: usize) {
        let rows = self.rows(change);
        self.moves(rows.center());
        let plate = self
            .plate()
            .expect("a change under the pointer has its buttons");
        assert_eq!(plate.change, change);
        let button = plate.buttons.iter().find(|(it, ..)| *it == does);
        self.click(button.expect("a button for it").2.center());
    }

    fn types(&mut self, text: &str) {
        self.input.push(InputEvent::Text(text.to_owned()));
        self.frame();
    }

    fn key(&mut self, key: Key) {
        for down in [true, false] {
            self.input.push(InputEvent::key(key, down));
            self.frame();
        }
        self.frame();
    }

    /// With Alt held down.
    fn alt_key(&mut self, key: Key) {
        self.input.push(InputEvent::key(Key::AltLeft, true));
        self.key(key);
        self.input.push(InputEvent::key(Key::AltLeft, false));
        self.frame();
    }

    /// What the model heard since it was asked last.
    fn heard(&mut self) -> Vec<Heard> {
        std::mem::take(&mut self.diff().0)
    }

    fn right(&mut self) -> String {
        self.diff().right_editor.document().text()
    }

    /// Whatever is the same in both versions is at the same height. Returns how many lines that are.
    fn is_level(&mut self) -> usize {
        let diff = self.diff();
        let folded = diff.right_editor.folded_lines().len();
        let mut lines = 0;
        for new in 0..diff.right_editor.document().line_count() {
            let Some(old) = diff.compared.beside(new, true) else {
                continue;
            };
            let tops = [
                diff.left_editor.line_top(old),
                diff.right_editor.line_top(new),
            ]
            .map(|top| top.expect("it was painted"));
            assert!(
                (tops[0] - tops[1]).abs() < 0.1,
                "line {new} and {old} with {folded} folds: {tops:?}"
            );
            lines += 1;
        }
        lines
    }
}

fn numbered(count: usize) -> String {
    (0..count).map(|line| format!("line {line}\n")).collect()
}

const UNIFIED: CompareLook = CompareLook {
    unified: true,
    ignore_space: false,
    hide_unchanged: false,
};
const SPACE: CompareLook = CompareLook {
    unified: false,
    ignore_space: true,
    hide_unchanged: false,
};
const SHORT: CompareLook = CompareLook {
    unified: false,
    ignore_space: false,
    hide_unchanged: true,
};

#[test]
fn what_is_the_same_is_level_on_both_sides() {
    for (before, after, same) in [
        ("a\nb\nc\nd\n", "a\nx\ny\nb\nd\n", 4),
        ("b\n", "new\nnewer\nb\n", 2),
        ("a\nb\nc", "c", 1),
        ("", "a\nb\n", 0),
        ("a\nb\n", "", 0),
        ("a\nb\n", "a\nb\nc\nd\n", 3),
    ] {
        let mut rig = Rig::new(before, after);
        assert_eq!(rig.is_level(), same, "{before:?} {after:?}");
        for px in [9.0, 13.5, 24.0] {
            rig.diff().dress(|editor| editor.set_font_size(px * 1.25));
            rig.frame();
            rig.is_level();
        }
    }
}

#[test]
fn the_sides_stay_level_while_one_is_written() {
    let before = numbered(30);
    let mut rig = Rig::new(&before, &before);
    rig.diff()
        .right_editor
        .document_mut()
        .move_to(TextPosition::new(4, 0), false);
    let at = Vec2::new(700.0, 60.0);
    rig.click(at);
    for _ in 0..3 {
        rig.key(Key::Enter);
        rig.types("more");
        rig.is_level();
    }
    assert_eq!(rig.diff().hunks().len(), 1);
    assert!(rig.diff().is_right_dirty());
}

#[test]
fn a_change_is_put_back_with_its_button_and_undo_brings_it_again() {
    let after = "one\n2\nthree\nfour\nfive\nsix\n";
    let mut rig = Rig::new("one\ntwo\nthree\nfour\nsix\n", after);
    assert_eq!(rig.diff().hunks().len(), 2);
    rig.acts(Does::PutBack, 1);
    assert_eq!(rig.right(), "one\n2\nthree\nfour\nsix\n");
    rig.acts(Does::PutBack, 0);
    assert_eq!(rig.right(), "one\ntwo\nthree\nfour\nsix\n");
    assert_eq!(rig.diff().summary(), "no changes");
    for _ in 0..2 {
        rig.diff().right_editor.document_mut().undo();
        rig.frame();
    }
    assert_eq!(rig.right(), after);
    assert_eq!(rig.diff().hunks().len(), 2);
}

#[test]
fn a_deleted_line_comes_back_at_either_end_of_the_file() {
    for (before, after) in [
        ("a\nb\n", "b\n"),
        ("a\nb", "a"),
        ("a\nb\n", ""),
        ("", "a\nb\n"),
        ("a", "a\n"),
        ("a\n", "a"),
    ] {
        let mut rig = Rig::new(before, after);
        let count = rig.diff().hunks().len();
        assert_eq!(count, 1, "{before:?} {after:?}");
        assert!(rig.diff().act(Does::PutBack, 0));
        assert_eq!(rig.right(), before, "from {after:?}");
    }
}

#[test]
fn the_button_of_a_change_takes_that_one_alone() {
    let (before, after) = ("one\ntwo\nthree\n", "1\ntwo\n3\n");
    let mut rig = Rig::new(before, after);
    rig.acts(Does::Take, 1);
    let text = "one\ntwo\n3\n".to_owned();
    assert_eq!(rig.heard(), [Heard::Took(text.clone(), false)]);
    // It is in the old version now, and what is left is the last change.
    assert!(rig.diff().take_versions(&text, None));
    rig.frame();
    rig.acts(Does::Take, 0);
    assert_eq!(rig.heard(), [Heard::Took(after.to_owned(), true)]);
    assert_eq!(rig.right(), after, "the new text is as it was");

    let mut rig = Rig::new(before, after);
    rig.diff().set_editable(false);
    rig.acts(Does::Take, 0);
    assert_eq!(
        rig.heard(),
        [Heard::Took("one\ntwo\n3\n".to_owned(), false)]
    );
    assert!(
        !rig.diff().act(Does::PutBack, 0),
        "a side that can't be written"
    );
    assert!(!rig.diff().act(Does::Take, 2), "there are only two changes");
}

#[test]
fn a_change_in_a_text_that_is_not_saved_is_not_all_of_it() {
    let mut rig = Rig::new("a\nb\n", "a\n");
    rig.diff().right_editor.document_mut().replace("a\nB\n");
    rig.frame();
    assert!(rig.diff().act(Does::Take, 0));
    assert_eq!(rig.heard(), [Heard::Took("a\nB\n".into(), false)]);
}

#[test]
fn unchanged_lines_are_folded_on_both_sides_and_open_with_a_click() {
    let before = numbered(300);
    let after = before
        .replace("line 100\n", "hundred\nand more\n")
        .replace("line 200\n", "");
    let mut rig = Rig::new(&before, &after);
    assert_eq!(rig.diff().hidden.len(), 0);
    rig.looks(SHORT);
    let hidden = rig.diff().hidden.len();
    assert_eq!(hidden, 3, "above, between and below");
    // The rows count as people do, each side in its own lines. Ten lines stay around a change.
    let says = [(0, 0), (0, 1), (1, 0), (1, 1)].map(|(at, pane)| rig.diff().says_hidden(at, pane));
    let first = "lines 2 to 90 are the same";
    assert_eq!(
        says,
        [
            first,
            first,
            "lines 112 to 190 are the same",
            "lines 113 to 191 are the same"
        ]
    );
    rig.is_level();
    // A click on the row opens it on both sides. The others stay.
    let diff = rig.diff();
    let places = diff.places(BOUNDS);
    let (pane, view, editor) = diff.panes(&places)[0];
    let row = diff.hidden_rows(pane, view, editor)[0].1;
    rig.click(row.center());
    assert_eq!(rig.diff().hidden.len(), hidden - 1);
    assert_eq!(rig.diff().left_editor.folded_lines().len(), hidden - 1);
    assert_eq!(rig.diff().right_editor.folded_lines().len(), hidden - 1);
    rig.is_level();
    // What is written in one change opens nothing either.
    rig.diff().go_to_hunk(0);
    rig.frame();
    rig.diff().right_editor.insert_text("x\n");
    rig.frame();
    rig.frame();
    assert_eq!(rig.diff().hidden.len(), hidden - 1);
    rig.is_level();
    rig.looks(CompareLook {
        unified: true,
        ..SHORT
    });
    assert_eq!(
        rig.diff().unified_editor.folded_lines().len(),
        hidden - 1,
        "the same ones in one text"
    );
    rig.looks(CompareLook::default());
    assert_eq!(rig.diff().left_editor.folded_lines().len(), 0);
    rig.is_level();
}

#[test]
fn whitespace_at_the_ends_of_lines_can_be_left_out() {
    let mut rig = Rig::new("a\n  b\nc\n", "a\nb  \nc\n");
    assert_eq!(rig.diff().hunks().len(), 1);
    rig.looks(SPACE);
    assert_eq!(
        (rig.diff().hunks().len(), rig.diff().summary()),
        (0, "only whitespace changed".to_owned())
    );
    assert_eq!(rig.is_level(), 4);
    rig.looks(CompareLook::default());
    assert_eq!(rig.diff().hunks().len(), 1);
    let mut same = Rig::new("a\r\nb\r\n", "a\nb\n");
    same.looks(SPACE);
    assert_eq!(same.diff().summary(), "no changes");
}

#[test]
fn both_sides_scroll_together() {
    let before = numbered(200);
    let after = before
        .replace("line 5\n", "")
        .replace("line 90\n", &"new\n".repeat(20));
    let mut rig = Rig::new(&before, &after);
    for (right, y) in [(true, 900.0), (false, 2100.0), (true, 40.0)] {
        let diff = rig.diff();
        let editor = if right {
            &mut diff.right_editor
        } else {
            &mut diff.left_editor
        };
        editor.set_scroll_offset(Vec2::new(0.0, y));
        rig.frame();
        rig.frame();
        let offsets = [
            rig.diff().left_editor.scroll_offset(),
            rig.diff().right_editor.scroll_offset(),
        ];
        assert_eq!(offsets, [Vec2::new(0.0, y); 2]);
        rig.is_level();
    }
}

#[test]
fn how_one_comparison_looks_is_told_so_that_the_others_follow() {
    let mut rig = Rig::new("a\nb\n", "a\nc\n");
    let choose = |rig: &mut Rig, unified| {
        rig.diff().show_unified(unified);
        rig.frame();
        rig.frame();
    };
    choose(&mut rig, true);
    assert_eq!(rig.heard(), [Heard::Look(UNIFIED)]);
    // Both texts end with a newline, so the last line is empty here as it is in an editor.
    assert_eq!(rig.diff().unified_editor.document().text(), "a\nb\nc\n");
    choose(&mut rig, true);
    assert_eq!(rig.heard(), [], "nothing is new");
    // The change has its buttons beside the one text as well.
    rig.acts(Does::PutBack, 0);
    assert_eq!(rig.right(), "a\nb\n");
    choose(&mut rig, false);
    rig.diff().toggle_ignore_space();
    rig.diff().toggle_hide_unchanged();
    let both = CompareLook {
        hide_unchanged: true,
        ..SPACE
    };
    assert_eq!(
        rig.heard(),
        [CompareLook::default(), SPACE, both].map(Heard::Look)
    );
}

#[test]
fn a_right_click_means_the_change_under_it() {
    let before = numbered(12);
    let after = before.replace("line 2\n", "two\n").replace("line 7\n", "");
    let mut rig = Rig::new(&before, &after);
    let diff = rig.diff();
    let row = diff.right_editor.row_height().unwrap();
    let top = diff.right_editor.line_top(0).unwrap();
    // Where the deleted line would be on the right, there is no line of its own.
    for (x, line, change) in [
        (600.0, 2, Some(0)),
        (600.0, 4, None),
        (600.0, 7, Some(1)),
        (200.0, 7, Some(1)),
        (200.0, 9, None),
    ] {
        let at = Vec2::new(x, top + (line as f32 + 0.5) * row);
        assert!(diff.right_click(BOUNDS, at).is_some());
        assert_eq!(diff.change_at_caret(), change, "row {line} at {x}");
        assert_eq!(diff.focus_right(), x > 450.0);
    }
    assert_eq!(
        diff.line_in_file(),
        8,
        "line 9 of the left side is one further up in the file"
    );
    assert!(
        diff.right_click(BOUNDS, Vec2::new(600.0, 10.0)).is_none(),
        "above is only what the sides are called"
    );
}

#[test]
fn a_new_version_leaves_what_was_typed() {
    let mut rig = Rig::new("a\nb\nc\n", "a\nB\nC\n");
    rig.diff()
        .right_editor
        .document_mut()
        .replace("a\nB\nC\nd\n");
    rig.frame();
    assert!(rig.diff().take_versions("a\nB\nc\n", None));
    rig.frame();
    assert_eq!(rig.right(), "a\nB\nC\nd\n");
    assert!(rig.diff().is_right_dirty());
    assert_eq!(rig.diff().hunks().len(), 1);
    assert!(
        !rig.diff().take_versions("a\nB\nc\n", None),
        "nothing is new"
    );
    rig.is_level();
}

#[test]
fn a_change_has_its_buttons_while_the_pointer_or_the_caret_is_at_it() {
    let before = numbered(12);
    let after = before
        .replace("line 0\n", "zero\n")
        .replace("line 6\n", "six\n")
        .replace("line 7\n", "seven\n");
    let mut rig = Rig::new(&before, &after);
    assert!(rig.plate().is_none(), "nothing covers the text by itself");
    for change in [0, 1] {
        for x in [100.0, 600.0] {
            let y = rig.rows(change).center().y;
            rig.moves(Vec2::new(x, y));
            let plate = rig.plate().expect("buttons");
            assert_eq!(plate.change, change, "at {x}");
            assert_eq!(
                plate
                    .buttons
                    .iter()
                    .map(|(does, ..)| *does)
                    .collect::<Vec<_>>(),
                [Does::Take, Does::PutBack]
            );
            // Those of a change in the first line are whole too, below what the sides are called.
            assert!(
                plate.area.y > 30.0 && plate.area.bottom() < BOUNDS.bottom(),
                "{:?}",
                plate.area
            );
        }
    }
    // The plate reaches over the lines before the change, and there the pointer still means that change.
    let plate = rig.plate().expect("buttons").area;
    assert!(plate.y < rig.rows(1).y);
    rig.moves(plate.min() + Vec2::splat(2.0));
    assert_eq!(rig.plate().map(|plate| plate.change), Some(1));
    let between = (rig.rows(0).bottom() + rig.rows(1).y) * 0.5;
    rig.moves(Vec2::new(600.0, between));
    assert!(rig.plate().is_none(), "these lines are the same");
    // With the keyboard it's the change of the caret.
    let with_caret = |rig: &mut Rig, line| {
        rig.diff()
            .right_editor
            .document_mut()
            .move_to(TextPosition::new(line, 0), false);
        rig.diff().focus_right = true;
        rig.frame();
        let diff = rig.diff();
        diff.plate(&diff.places(BOUNDS), false, true)
            .map(|plate| plate.change)
    };
    assert_eq!(
        [0, 3, 7].map(|line| with_caret(&mut rig, line)),
        [Some(0), None, Some(1)]
    );
}

#[test]
fn the_other_side_gets_the_keyboard_at_the_line_beside() {
    let before = numbered(12);
    let after = before.replace("line 2\n", "two\nand more\n");
    let mut rig = Rig::new(&before, &after);
    rig.click(Vec2::new(700.0, 60.0));
    rig.diff()
        .right_editor
        .document_mut()
        .move_to(TextPosition::new(8, 3), false);
    rig.frame();
    rig.alt_key(Key::F6);
    assert_eq!(
        (rig.diff().focus_right(), rig.diff().focused_caret().line),
        (false, 7),
        "one line up on the left"
    );
    rig.types("x");
    assert_eq!(
        rig.diff().left_editor.document().text(),
        before,
        "the old text can't be written"
    );
    rig.alt_key(Key::F6);
    assert_eq!(
        (rig.diff().focus_right(), rig.diff().focused_caret().line),
        (true, 8)
    );
    rig.types("x");
    assert!(rig.right().contains("xline 7\n"), "{}", rig.right());
    // One text has no other side.
    rig.looks(UNIFIED);
    rig.alt_key(Key::F6);
    assert!(rig.diff().focus_right());
}

#[test]
fn both_texts_and_what_can_be_done_say_what_they_are_to_somebody_who_doesnt_see_them() {
    let mut rig = Rig::new("one\ntwo\n", "one\nother\n");
    let rows = rig.rows(0);
    rig.moves(rows.center());
    let tree = rig.ui.access_tree();
    let all = &tree[0];
    assert!(all.nameless().is_empty(), "{:?}", all.nameless());
    assert!(all.find(Role::Document, "Before").is_some());
    assert!(all.find(Role::MultilineTextInput, "Now").is_some());
    let take = all.find(Role::Button, "Take").expect("a button");
    assert_eq!(take.description, "Keep this change");

    let rig = Rig::new("value 1\nrest\n", "value 2\nrest\n");
    let tree = rig.ui.access_tree();
    let value = tree[0].find(Role::Row, "value").expect("a changed value");
    assert_eq!((&*value.value, &*value.description), ("2", "before 1"));
}

#[test]
fn values_are_shown_first_where_the_model_knows_them_and_the_lines_are_a_key_away() {
    let mut rig = Rig::new("value 1\nrest\n", "value 2\nrest\n");
    assert_eq!(rig.diff().value_changes().len(), 1);
    assert!(rig.diff().shows_values() && rig.plate().is_none());
    rig.click(Vec2::new(200.0, 200.0));
    rig.key(Key::F4);
    assert!(!rig.diff().shows_values());
    // Going to a change is a matter of lines.
    rig.key(Key::F4);
    rig.alt_key(Key::F5);
    assert!(!rig.diff().shows_values());
    // Without one at first it stays with the lines when there is one.
    let mut rig = Rig::new("value 1\n", "value 1\n");
    rig.diff().right_editor.document_mut().replace("value 3\n");
    rig.frame();
    assert_eq!(
        (rig.diff().value_changes().len(), rig.diff().shows_values()),
        (1, false)
    );
}

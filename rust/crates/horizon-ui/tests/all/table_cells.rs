//! A table whose cells are typed in: what the mouse, the keys and the clipboard of a spreadsheet do in it.

use glam::Vec2;
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, Key, Modifiers, MouseButton};
use horizon_layout::Style;
use horizon_ui::lists::{CellEdit, TableView};
use horizon_ui::{Action, ContextMenuEntry, Ui, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 600.0, 400.0);
/// How wide each column is.
const WIDE: f32 = 100.0;

struct Sheet {
    ui: Ui,
    id: WidgetId,
    input: InputState,
    time: f64,
}

impl Sheet {
    fn new(table: TableView) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(table);
        ui.set_style(
            id,
            Style {
                size: Vec2::new(500.0, 300.0),
                ..Style::default()
            },
        );
        let mut sheet = Self {
            ui,
            id,
            input: InputState::default(),
            time: 0.0,
        };
        sheet.send(InputEvent::moved(SCREEN.max()));
        sheet
    }

    fn of(rows: &[[&str; 3]]) -> Self {
        let rows = rows
            .iter()
            .map(|row| row.map(str::to_owned).to_vec())
            .collect();
        let mut table = TableView::from_rows(vec![("A", WIDE), ("B", WIDE), ("C", WIDE)], rows);
        table.set_editable(true);
        Self::new(table)
    }

    fn send(&mut self, event: InputEvent) {
        self.time += 0.02;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, SCREEN, 0.02);
        self.input.end_frame();
    }

    fn table(&self) -> &TableView {
        self.ui.get(self.id).expect("the table")
    }

    fn edits(&mut self) -> Vec<CellEdit> {
        self.ui
            .get_mut::<TableView>(self.id)
            .expect("the table")
            .take_edits()
    }

    /// The middle of a cell, by the row as it is seen.
    fn at(&self, row: usize, column: usize) -> Vec2 {
        let (table, area) = (self.table(), self.ui.bounds(self.id).expect("laid out"));
        let high = table.table.row_height();
        Vec2::new(
            area.x + (column as f32 + 0.5) * WIDE,
            area.y + table.header_height() + (row as f32 + 0.5) * high,
        )
    }

    fn press(&mut self, at: Vec2) {
        self.send(InputEvent::moved(at));
        self.send(InputEvent::mouse(MouseButton::Left, true, at));
    }

    fn click(&mut self, at: Vec2) {
        self.press(at);
        self.send(InputEvent::mouse(MouseButton::Left, false, at));
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.input
            .push_at(self.time, InputEvent::Modifiers(modifiers));
        self.send(InputEvent::key(key, true));
        self.input
            .push_at(self.time, InputEvent::Modifiers(Modifiers::default()));
    }

    fn keys(&mut self, keys: &[Key]) {
        for key in keys {
            self.key(*key, Modifiers::default());
        }
    }

    fn cell(&self, row: usize, column: usize) -> &str {
        &self.table().table.rows()[row][column]
    }
}

fn edit(row: usize, column: usize, text: &str) -> CellEdit {
    CellEdit {
        row,
        column,
        text: text.to_owned(),
    }
}

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..Modifiers::default()
    }
}

fn primary() -> Modifiers {
    Modifiers {
        control: !cfg!(target_os = "macos"),
        super_key: cfg!(target_os = "macos"),
        ..Modifiers::default()
    }
}

const THREE: [[&str; 3]; 3] = [["1", "b", "x"], ["2", "a", "y"], ["3", "c", "z"]];

#[test]
fn a_cell_is_typed_in_and_enter_goes_on_below() {
    let mut sheet = Sheet::of(&THREE);
    sheet.click(sheet.at(0, 1));
    assert_eq!(sheet.table().current_cell(), Some((0, 1)));
    assert!(!sheet.table().is_typing(), "one click only chooses");

    sheet.send(InputEvent::Text("new".into()));
    assert!(sheet.table().is_typing());
    assert_eq!(sheet.cell(0, 1), "b", "nothing is kept yet");
    sheet.ui.drain_actions().count();
    sheet.keys(&[Key::Enter]);
    assert!(
        sheet
            .ui
            .drain_actions()
            .any(|(_, action)| action == Action::Changed)
    );
    assert_eq!(sheet.edits(), [edit(0, 1, "new")]);
    assert_eq!(sheet.edits(), []);
    assert_eq!(sheet.table().current_cell(), Some((1, 1)));

    // Escape drops what was typed, and a text that is the same is no edit.
    sheet.send(InputEvent::Text("gone".into()));
    sheet.keys(&[Key::Escape, Key::F2, Key::Tab]);
    assert_eq!(sheet.edits(), []);
    assert_eq!(sheet.table().current_cell(), Some((1, 2)));
}

#[test]
fn a_second_click_puts_the_caret_into_the_text() {
    let mut sheet = Sheet::of(&THREE);
    let at = sheet.at(2, 0);
    sheet.click(at);
    sheet.click(at);
    assert!(sheet.table().is_typing());
    sheet.keys(&[Key::Home]);
    sheet.send(InputEvent::Text("4".into()));
    // The keyboard goes away, and what was typed stays.
    sheet.ui.set_focus(None);
    sheet.send(InputEvent::moved(SCREEN.max()));
    assert_eq!(sheet.edits(), [edit(2, 0, "43")]);
}

#[test]
fn several_cells_are_copied_emptied_and_pasted() {
    let mut sheet = Sheet::of(&THREE);
    sheet.press(sheet.at(0, 0));
    sheet.send(InputEvent::moved(sheet.at(1, 1)));
    sheet.send(InputEvent::mouse(MouseButton::Left, false, sheet.at(1, 1)));
    sheet.key(Key::X, primary());
    assert_eq!(sheet.ui.take_clipboard().as_deref(), Some("1\tb\n2\ta"));
    assert_eq!(sheet.edits().len(), 4);

    // The last row has no row below it, and the last column no column beside it.
    sheet.click(sheet.at(2, 2));
    sheet.send(InputEvent::Paste("p\tq\r\nr\ts\r\n".into()));
    assert_eq!(sheet.edits(), [edit(2, 2, "p")]);

    // One text goes into every chosen cell.
    sheet.click(sheet.at(0, 0));
    sheet.key(Key::Right, shift());
    sheet.send(InputEvent::Paste("0".into()));
    assert_eq!(sheet.edits(), [edit(0, 0, "0"), edit(0, 1, "0")]);
}

#[test]
fn an_edit_names_the_row_of_the_table_and_not_the_one_in_sight() {
    let mut sheet = Sheet::of(&THREE);
    // Sorted by the second column the row with "a" is the first.
    let head = Vec2::new(sheet.at(0, 1).x, sheet.ui.bounds(sheet.id).unwrap().y + 4.0);
    sheet.click(head);
    sheet.click(sheet.at(0, 2));
    sheet.send(InputEvent::Text("!".into()));
    sheet.keys(&[Key::Enter]);
    assert_eq!(sheet.edits(), [edit(1, 2, "!")]);
}

#[test]
fn a_right_click_chooses_the_cell_its_menu_is_for() {
    let mut sheet = Sheet::of(&THREE);
    sheet
        .ui
        .get_mut::<TableView>(sheet.id)
        .unwrap()
        .set_menu(vec![ContextMenuEntry::new("row.delete", "Delete Row")]);
    let at = sheet.at(1, 2);
    sheet.send(InputEvent::moved(at));
    sheet.send(InputEvent::mouse(MouseButton::Right, true, at));
    sheet.send(InputEvent::mouse(MouseButton::Right, false, at));
    assert_eq!(sheet.table().current_cell(), Some((1, 2)));
}

#[test]
fn a_column_is_renamed_where_its_name_stands() {
    let mut sheet = Sheet::of(&THREE);
    sheet.ui.set_focus(Some(sheet.id));
    sheet
        .ui
        .get_mut::<TableView>(sheet.id)
        .unwrap()
        .rename_column(1);
    sheet.send(InputEvent::Text("Name".into()));
    sheet.keys(&[Key::Enter]);
    let table = sheet.ui.get_mut::<TableView>(sheet.id).unwrap();
    assert_eq!(table.take_renamed(), [(1, "Name".to_owned())]);
    assert_eq!(table.table.columns()[1].title, "Name");
    assert_eq!(table.take_edits(), []);
}

#[test]
fn other_rows_leave_the_place_and_the_order() {
    let mut sheet = Sheet::of(&THREE);
    let table = sheet.ui.get_mut::<TableView>(sheet.id).unwrap();
    table.sort_column(1, None);
    table.set_current_cell(2, 1);
    let rows = [["7", "z", "x"], ["8", "y", "y"], ["9", "x", "z"]];
    table.replace_cells(
        None,
        rows.map(|row| row.map(str::to_owned).to_vec()).to_vec(),
    );
    assert_eq!(table.current_cell(), Some((2, 1)));
    assert_eq!(table.table.visible_indices(), [2, 1, 0]);
}

#[test]
fn numbers_at_the_left_move_the_columns_and_not_what_a_click_finds() {
    let rows = THREE.map(|row| row.map(str::to_owned).to_vec()).to_vec();
    let columns = vec![("A", WIDE), ("B", WIDE), ("C", WIDE)];
    let table = TableView::from_rows(columns, rows)
        .with_row_numbers(true)
        .with_editable(true);
    let mut sheet = Sheet::new(table);
    let edge = sheet.at(1, 0) - Vec2::new(WIDE * 0.5 - 4.0, 0.0);
    // A press on a number is one on its row, so the column stays what it was.
    sheet
        .ui
        .get_mut::<TableView>(sheet.id)
        .unwrap()
        .set_current_cell(2, 1);
    sheet.click(edge);
    assert_eq!(
        sheet.table().current_cell(),
        Some((1, 1)),
        "a number is not a cell"
    );
    sheet.click(sheet.at(1, 0));
    assert_eq!(sheet.table().current_cell(), Some((1, 0)));
}

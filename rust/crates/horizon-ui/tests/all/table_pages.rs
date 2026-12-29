//! A table that gets its rows in pages: when it wants the next one, and what a click on the name of a column does.

use glam::{Vec2, vec2};
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, MouseButton};
use horizon_layout::Style;
use horizon_ui::choices::{SortDirection, SortState};
use horizon_ui::lists::TableView;
use horizon_ui::{Ui, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 600.0, 400.0);

fn numbers(range: std::ops::Range<usize>) -> Vec<Vec<String>> {
    range.map(|number| vec![number.to_string()]).collect()
}

fn shown(rows: usize, has_more: bool) -> (Ui, WidgetId) {
    let mut ui = Ui::new();
    let table = TableView::from_rows(vec![("Id", 100.0)], numbers(0..rows)).with_editable(true).with_pages(has_more);
    let id = ui.add(table);
    ui.set_style(id, Style { size: vec2(500.0, 300.0), ..Style::default() });
    ui.update(&InputState::default(), SCREEN, 0.02);
    (ui, id)
}

fn table(ui: &mut Ui, id: WidgetId) -> &mut TableView {
    ui.get_mut(id).expect("the table")
}

#[test]
fn the_next_page_is_wanted_when_the_end_of_the_rows_comes_near() {
    let (mut ui, id) = shown(500, true);
    let view = table(&mut ui, id);
    assert!(!view.wants_page(), "the end is far away");
    let end = view.table.max_scroll();
    view.table.set_scroll_y(end);
    view.set_current_cell(499, 0);
    assert!(view.wants_page());
    view.add_page(numbers(500..700), false);
    assert!(!view.wants_page(), "there are no others");
    assert_eq!((view.table.visible_len(), view.current_cell(), view.table.scroll_y()), (700, Some((499, 0)), end));
    // A page that doesn't fill the table is followed by the next one at once.
    let (mut ui, id) = shown(3, true);
    assert!(table(&mut ui, id).wants_page());
}

/// Only the rows that are here would be sorted, and the smallest one may be on another page.
#[test]
fn a_click_on_a_column_asks_for_an_order_and_moves_no_row() {
    let (mut ui, id) = shown(20, true);
    let mut input = InputState::default();
    let name = ui.bounds(id).expect("its place").min() + Vec2::new(20.0, 10.0);
    for (at, event) in [InputEvent::moved(name), InputEvent::mouse(MouseButton::Left, true, name), InputEvent::mouse(MouseButton::Left, false, name)].into_iter().enumerate() {
        input.push_at(at as f64 * 0.02, event);
        ui.update(&input, SCREEN, 0.02);
        input.end_frame();
    }
    let view = table(&mut ui, id);
    assert_eq!(view.table.sort_state(), Some(SortState { column: 0, direction: SortDirection::Asc }));
    assert_eq!(view.table.visible_indices(), (0..20).collect::<Vec<_>>());
    view.table.set_scroll_y(100.0);
    view.set_first_page(None, numbers(30..60), true);
    assert_eq!((view.table.scroll_y(), view.current_cell()), (0.0, Some((0, 0))));
    assert!(view.table.sort_state().is_some(), "the column stays marked");
}

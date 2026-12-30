//! A table that gets its rows in pages: when it wants the next one, and what a click on the name of a column does.

use glam::{Vec2, vec2};
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, MouseButton};
use horizon_layout::Style;
use horizon_ui::choices::{SortDirection, SortState};
use horizon_ui::controls::{Tool, Toolbar};
use horizon_ui::lists::{ResultPage, ResultView, StatusLine, TableView};
use horizon_ui::theme::Tone;
use horizon_ui::{Ui, Widget, WidgetId};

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

fn page(columns: &[&str], rows: &[&[&str]], has_more: bool) -> ResultPage {
    let texts = |all: &[&str]| all.iter().map(|one| (*one).to_owned()).collect::<Vec<_>>();
    ResultPage { columns: texts(columns), numeric: vec![true], rows: rows.iter().map(|row| texts(row)).collect(), has_more }
}

#[test]
fn a_result_keeps_its_columns_only_if_they_are_the_same_ones() {
    let mut ui = Ui::new();
    let view = ResultView::mount(&mut ui);
    let grid = |ui: &Ui| ui.get::<TableView>(view.grid).expect("the table").table.clone();
    view.show(&mut ui, page(&["id", "name"], &[&["1", "a"]], true), true);
    let wide = grid(&ui).columns()[1].width;
    view.show(&mut ui, page(&["id", "name"], &[&["2", "a much longer name than before"]], true), false);
    assert_eq!((grid(&ui).columns()[1].width, grid(&ui).rows()[0][0].as_str()), (wide, "2"));
    view.add(&mut ui, page(&[], &[&["3", "b"]], false));
    assert_eq!(grid(&ui).rows().len(), 2);
    view.show(&mut ui, page(&["other"], &[], false), false);
    assert_eq!((grid(&ui).columns().len(), grid(&ui).rows().len(), view.order(&ui)), (1, 0, None));
}

/// A long error must not push the switches beside it out of the row.
#[test]
fn long_words_are_cut_and_the_buttons_keep_their_place() {
    let mut ui = Ui::new();
    let view = ResultView::mount(&mut ui);
    view.set_tools(&mut ui, vec![Tool::switch("allow", "Allow Changes", false)]);
    let mut places = Vec::new();
    for says in ["Short", &"word ".repeat(80)] {
        view.say(&mut ui, says, Tone::Danger);
        view.place(&mut ui, Rect::new(0.0, 0.0, 500.0, 300.0));
        ui.update(&InputState::default(), SCREEN, 0.02);
        let (line, bar) = (ui.bounds(view.says).expect("a place"), ui.bounds(view.bar).expect("a place"));
        assert!(line.right() <= bar.x && bar.right() <= 500.0, "{line:?} {bar:?}");
        let tip = ui.get::<StatusLine>(view.says).expect("the words").tooltip_at(line, line.center());
        assert_eq!(tip.is_some(), says != "Short");
        places.push(bar);
    }
    assert_eq!(places[0], places[1]);
    assert!(ui.get::<Toolbar>(view.bar).is_some());
}

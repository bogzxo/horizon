use glam::Vec2;
use horizon_core::Rect;
use horizon_ui::choices::{Column, Table};
use horizon_ui::lists::TableView;

fn sample() -> TableView {
    let mut t = Table::new(
        vec![
            Column::new("name", "Name", 120.0),
            Column::new("v", "V", 60.0),
        ],
        vec![
            vec!["Charlie".to_string(), "3".to_string()],
            vec!["Alice".to_string(), "1".to_string()],
            vec!["Bob".to_string(), "2".to_string()],
            vec!["Delta".to_string(), "4".to_string()],
        ],
    );
    t.set_row_height(20.0);
    t.set_viewport_height(40.0); // 2 rows visible
    TableView::new(t)
}

#[test]
fn maps_visible_row_to_source_under_filter_and_sort() {
    let mut tv = sample();
    let bounds = Rect::new(0.0, 0.0, 200.0, tv.header_height() + 40.0); // header + 2 rows
    let top = bounds.y + tv.header_height();
    tv.table.set_filter("a", |row: &Vec<String>| {
        row.first().map(String::as_str).unwrap_or("")
    });
    // visible by source indices containing 'a': Charlie(0), Alice(1), Delta(3)
    tv.table
        .sort_by(0, Some(horizon_ui::choices::SortDirection::Asc), |a, b| {
            a[0].cmp(&b[0])
        });

    // after sort asc by name: Alice(1), Charlie(0), Delta(3)
    assert_eq!(tv.table.visible_indices(), &[1, 0, 3]);
    let first = tv.source_row_at(bounds, Vec2::new(10.0, top + 5.0)); // first body row
    let second = tv.source_row_at(bounds, Vec2::new(10.0, top + 25.0)); // second body row
    assert_eq!(first, Some(1));
    assert_eq!(second, Some(0));
}

#[test]
fn rejects_header_scrollbar_outside_blank_tail_and_accounts_for_scroll() {
    let mut tv = sample();
    let bounds = Rect::new(0.0, 0.0, 200.0, tv.header_height() + 40.0);
    let top = bounds.y + tv.header_height();
    assert_eq!(top, 28.0);
    assert_eq!(tv.source_row_at(bounds, Vec2::new(10.0, top - 0.01)), None);
    assert_eq!(tv.source_row_at(bounds, Vec2::new(10.0, top)), Some(0));
    assert_eq!(
        tv.source_row_at(bounds, Vec2::new(10.0, top + 20.0)),
        Some(1)
    );
    assert_eq!(
        tv.source_row_at(bounds, Vec2::new(10.0, bounds.bottom())),
        None
    );
    // header
    assert_eq!(tv.source_row_at(bounds, Vec2::new(10.0, 5.0)), None);
    // outside
    assert_eq!(tv.source_row_at(bounds, Vec2::new(-1.0, top + 5.0)), None);
    // Bottom scroll position leaves exactly two full rows.
    tv.table.set_scroll_y(40.0); // show rows starting at row 2
    // visible row 2 -> source 2, row 3 -> source 3
    assert_eq!(
        tv.source_row_at(bounds, Vec2::new(10.0, top + 5.0)),
        Some(2)
    );
    assert_eq!(
        tv.source_row_at(bounds, Vec2::new(10.0, top + 25.0)),
        Some(3)
    );
    // Six-pixel track, inset two pixels. Like the body its right edge is exclusive.
    let hit = |x| tv.source_row_at(bounds, Vec2::new(x, top + 7.0));
    assert_eq!(hit(bounds.right() - 8.01), Some(2));
    assert_eq!(hit(bounds.right() - 8.0), None);
    assert_eq!(hit(bounds.right() - 5.0), None);
    assert_eq!(hit(bounds.right() - 2.01), None);
    assert_eq!(hit(bounds.right() - 2.0), Some(2));
}

#[test]
fn uses_scaled_row_geometry() {
    let mut t = Table::new(
        vec![Column::new("name", "Name", 100.0)],
        vec![vec!["A".into()], vec!["B".into()], vec!["C".into()]],
    );
    t.set_row_height(28.0);
    t.set_viewport_height(56.0);
    let mut tv = TableView::new(t);
    tv.table.set_text_scale(1.5);
    assert_eq!(tv.header_height(), 42.0);
    assert_eq!(tv.table.row_height(), 28.0);
    let bounds = Rect::new(10.0, 10.0, 180.0, tv.header_height() + 56.0);
    let top = bounds.y + tv.header_height();
    assert_eq!(tv.source_row_at(bounds, Vec2::new(20.0, top - 0.01)), None);
    assert_eq!(
        tv.source_row_at(bounds, Vec2::new(20.0, top + 5.0)),
        Some(0)
    );
    assert_eq!(
        tv.source_row_at(bounds, Vec2::new(20.0, top + 35.0)),
        Some(1)
    );
    // Explicit row height changes body spacing independently of the header.
    tv.table.set_row_height(14.0);
    assert_eq!(tv.header_height(), 42.0);
    assert_eq!(
        tv.source_row_at(bounds, Vec2::new(20.0, top + 5.0)),
        Some(0)
    );
    assert_eq!(
        tv.source_row_at(bounds, Vec2::new(20.0, top + 20.0)),
        Some(1)
    );
    assert_eq!(
        tv.source_row_at(bounds, Vec2::new(20.0, top + 35.0)),
        Some(2)
    );
    assert_eq!(tv.source_row_at(bounds, Vec2::new(20.0, top + 42.0)), None);
}

#[test]
fn deferred_fit_columns_applies_on_prepare_measure() {
    use horizon_graphics::Font;
    use horizon_ui::Widget;

    let mut tv = TableView::new(Table::new(
        vec![Column::new("n", "Name", 10.0)],
        vec![vec!["LongNameValue".into()]],
    ));
    tv.fit_columns(20.0, 200.0);
    assert_eq!(tv.table.columns()[0].width, 10.0);
    let changed = tv.prepare_measure(&Font::default());
    assert!(changed);
    assert!(tv.table.columns()[0].width >= 20.0);
    assert!(tv.table.columns()[0].width <= 200.0);
}

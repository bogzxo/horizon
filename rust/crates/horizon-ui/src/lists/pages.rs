//! Rows of a [`TableView`] that come in pages from elsewhere, such as from a database.

use crate::choices::Column;

use super::TableView;

impl TableView {
    /// Whether the rows are only the first ones of more. The table asks for the next page with [`Self::wants_page`] when the end
    /// of the rows it has comes near.
    ///
    /// Such a table doesn't sort itself, as it doesn't have all rows. A click on the name of a column sets
    /// [`Table::sort_state`](crate::choices::Table::sort_state) and comes with [`Action::Changed`](crate::Action::Changed), and
    /// whoever owns the table gives it the first page in that order.
    #[must_use]
    pub const fn with_pages(mut self, has_more: bool) -> Self {
        self.pages = Some(has_more);
        self
    }

    /// Puts the first page in place of all rows, from the top. The column the table is sorted by stays marked, unless there are
    /// other columns.
    pub fn set_first_page(&mut self, columns: Option<Vec<Column>>, rows: Vec<Vec<String>>, has_more: bool) {
        self.pages = Some(has_more);
        if columns.is_some() {
            self.table.clear_sort();
        }
        self.replace_cells(columns, rows);
        self.table.set_scroll_y(0.0);
        if self.table.row_count() > 0 {
            self.set_current_cell(0, self.current_cell().map_or(0, |cell| cell.1));
        }
    }

    /// Puts all rows there are in place of the others, from the top. The table sorts them itself again.
    pub fn set_all_rows(&mut self, columns: Vec<Column>, rows: Vec<Vec<String>>) {
        self.set_first_page(Some(columns), rows, false);
        self.pages = None;
    }

    /// Puts another page behind the rows. What is chosen and what is in sight stay where they are.
    pub fn add_page(&mut self, rows: Vec<Vec<String>>, has_more: bool) {
        self.pages = Some(has_more);
        self.table.append_rows(rows);
    }

    /// Whether there are more rows and less than the height of the table is left below the ones in sight.
    #[must_use]
    pub fn wants_page(&self) -> bool {
        let high = self.table.viewport_height();
        self.pages == Some(true) && self.table.content_height() - self.table.scroll_y() - high < high
    }
}

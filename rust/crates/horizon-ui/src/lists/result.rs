//! The rows that a query gives: a [`TableView`] below a row with what it says about them and the buttons that belong to it.

use std::iter::repeat;

use glam::{Vec2, vec2};
use horizon_core::{Origin, Rect};
use horizon_graphics::Font;
use horizon_input::Event;
use horizon_layout::{Fill, Style};

use super::{CellStyler, TableView};
use crate::accessibility::{AccessNode, Role};
use crate::choices::{Align, CellStyle, Column, SortDirection, Table};
use crate::controls::{Tool, Toolbar};
use crate::look::{height, parts, space, text};
use crate::panels::Panel;
use crate::theme::Tone;
use crate::{EventCtx, Paint, Ui, Widget, WidgetId};

/// How wide a column is at the least and at the most when its cells say how wide.
const COLUMN: [f32; 2] = [64.0, 320.0];
/// What a cell says that has no value. A text with these letters comes in quotes.
const NOTHING: &str = "NULL";

/// One line about something else. Where it is too long it is cut, and the pointer over it shows all of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatusLine {
    says: String,
    tone: Tone,
}

impl StatusLine {
    #[must_use]
    pub fn new(says: impl Into<String>) -> Self {
        Self { says: says.into(), tone: Tone::Neutral }
    }

    #[must_use]
    pub fn says(&self) -> &str {
        &self.says
    }

    #[must_use]
    pub const fn tone(&self) -> Tone {
        self.tone
    }

    pub fn say(&mut self, says: impl Into<String>, tone: Tone) {
        (self.says, self.tone) = (says.into(), tone);
    }
}

impl Widget for StatusLine {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        Some(AccessNode::new(Role::Status, &*self.says, bounds))
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        let font = Font::ui();
        vec2(font.measure(&self.says, text::SMALL).x.min(available.x), font.line_height(text::SMALL))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let ink = if self.tone == Tone::Neutral { ctx.theme.quiet() } else { ctx.theme.tone(self.tone) };
        parts::word(ctx.canvas, &Font::ui(), ctx.bounds, &self.says, text::SMALL, ink);
    }

    fn event(&mut self, _ctx: &mut EventCtx, _event: &Event) {}

    fn tooltip_at(&self, bounds: Rect, _point: Vec2) -> Option<String> {
        (Font::ui().measure(&self.says, text::SMALL).x > bounds.width).then(|| self.says.clone())
    }
}

/// Some rows of a query as text, `NULL` for a value that isn't there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResultPage {
    pub columns: Vec<String>,
    /// Whether each column has only numbers. They stand at the right.
    pub numeric: Vec<bool>,
    pub rows: Vec<Vec<String>>,
    pub has_more: bool,
}

impl ResultPage {
    fn table_columns(&self) -> Vec<Column> {
        let numbers = self.numeric.iter().copied().chain(repeat(false));
        let column = |(at, (name, is_numeric)): (usize, (&String, bool))| {
            Column::new(at.to_string(), name, COLUMN[0]).with_align(if is_numeric { Align::Right } else { Align::Left })
        };
        self.columns.iter().zip(numbers).enumerate().map(column).collect()
    }
}

/// The widgets of a result. A program adds them with [`mount`](Self::mount) and says where they are with [`place`](Self::place).
///
/// Rows come in pages with [`show`](Self::show) and [`add`](Self::add): the table asks for the next one with
/// [`TableView::wants_page`], and a click on the name of a column is told by [`order`](Self::order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResultView {
    pub panel: WidgetId,
    pub says: WidgetId,
    pub bar: WidgetId,
    pub grid: WidgetId,
}

fn placed(at: Rect) -> Style {
    Style { anchor: Origin::TopLeft, pivot: Some(Origin::TopLeft), position: at.min(), size: at.size(), fill: Fill::None, ..Style::default() }
}

/// A value that isn't there is fainter than one that is.
fn cell_style(ui: &Ui) -> CellStyler {
    let quiet = ui.theme.quiet();
    CellStyler::new(move |row, column| if row.get(column).is_some_and(|cell| cell == NOTHING) { CellStyle::colored(quiet) } else { CellStyle::default() })
}

impl ResultView {
    pub fn mount(ui: &mut Ui) -> Self {
        let mut grid = TableView::new(Table::new(Vec::new(), Vec::new())).with_row_numbers(true).with_editable(true).as_page(true);
        grid.set_read_only(true);
        grid.set_cell_style(Some(cell_style(ui)));
        let mut panel = Panel::new();
        panel.color = Some(ui.theme.window());
        let panel = ui.add(panel);
        let (says, bar, grid) = (ui.add_child(panel, StatusLine::default()), ui.add_child(panel, Toolbar::new(Vec::new())), ui.add_child(panel, grid));
        // Only the cells are in the font of the code.
        ui.set_font(bar, Some(Font::ui()));
        Self { panel, says, bar, grid }
    }

    /// The colors of the theme, for a new one.
    pub fn apply_theme(self, ui: &mut Ui) {
        let (ground, style) = (ui.theme.window(), cell_style(ui));
        if let Some(panel) = ui.get_mut::<Panel>(self.panel) {
            panel.color = Some(ground);
        }
        if let Some(grid) = ui.get_mut::<TableView>(self.grid) {
            grid.set_cell_style(Some(style));
        }
    }

    /// Puts it at a place. The buttons keep theirs however long the words beside them are.
    pub fn place(self, ui: &mut Ui, at: Rect) {
        let wide = (at.width - space::EDGE - space::INNER).max(0.0);
        let size = ui.get::<Toolbar>(self.bar).map_or(Vec2::ZERO, |bar| bar.measure(&Font::ui(), vec2(wide, height::BAR)));
        let line = Font::ui().line_height(text::SMALL);
        ui.set_style(self.panel, placed(at));
        ui.set_style(self.bar, placed(Rect::new(at.width - size.x - space::INNER, (height::HEAD - size.y) * 0.5, size.x, size.y)));
        ui.set_style(self.says, placed(Rect::new(space::EDGE, (height::HEAD - line) * 0.5, (wide - size.x - space::GAP).max(0.0), line)));
        ui.set_style(self.grid, placed(Rect::new(0.0, height::HEAD, at.width, (at.height - height::HEAD).max(0.0))));
    }

    /// The words above the rows. The same ones again draw nothing.
    pub fn say(self, ui: &mut Ui, says: &str, tone: Tone) {
        if ui.get::<StatusLine>(self.says).is_some_and(|line| line.says() == says && line.tone() == tone) {
            return;
        }
        if let Some(line) = ui.get_mut::<StatusLine>(self.says) {
            line.say(says, tone);
        }
    }

    #[must_use]
    pub fn says(self, ui: &Ui) -> String {
        ui.get::<StatusLine>(self.says).map(|line| line.says().to_owned()).unwrap_or_default()
    }

    pub fn set_tools(self, ui: &mut Ui, tools: Vec<Tool>) {
        if let Some(bar) = ui.get_mut::<Toolbar>(self.bar) {
            bar.set_tools(tools);
        }
    }

    /// The first rows, in place of all others. The columns and their widths stay if it has the same ones and `is_new` isn't set, such
    /// as for the same rows in another order.
    pub fn show(self, ui: &mut Ui, page: ResultPage, is_new: bool) {
        let Some(grid) = ui.get_mut::<TableView>(self.grid) else { return };
        let shown = grid.table.columns();
        let is_same = !is_new && shown.len() == page.columns.len() && shown.iter().zip(&page.columns).all(|(one, name)| one.title == *name);
        if is_same {
            grid.set_first_page(None, page.rows, page.has_more);
        } else {
            let columns = page.table_columns();
            grid.set_first_page(Some(columns), page.rows, page.has_more);
            grid.fit_columns(COLUMN[0], COLUMN[1]);
        }
    }

    /// Rows that no others follow. The table sorts them itself.
    pub fn show_all(self, ui: &mut Ui, page: ResultPage) {
        let Some(grid) = ui.get_mut::<TableView>(self.grid) else { return };
        let columns = page.table_columns();
        grid.set_all_rows(columns, page.rows);
        grid.fit_columns(COLUMN[0], COLUMN[1]);
    }

    /// The next page, behind the rows that are there.
    pub fn add(self, ui: &mut Ui, page: ResultPage) {
        if let Some(grid) = ui.get_mut::<TableView>(self.grid) {
            grid.add_page(page.rows, page.has_more);
        }
    }

    /// The column that somebody wants the rows in the order of, from 0, and whether the last one comes first.
    #[must_use]
    pub fn order(self, ui: &Ui) -> Option<(usize, bool)> {
        let sort = ui.get::<TableView>(self.grid)?.table.sort_state()?;
        match sort.direction {
            SortDirection::None => None,
            direction => Some((sort.column, direction == SortDirection::Desc)),
        }
    }
}

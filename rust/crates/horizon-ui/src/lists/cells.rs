//! Cells of a [`TableView`] that are chosen, copied and typed in, as in a spreadsheet.

use std::cell::Cell;
use std::ops::RangeInclusive;

use horizon_core::Rect;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, Pointer};

use super::{PAD_X, TableView, mods_from_event};
use crate::choices::{Column, Modifiers};
use crate::look::{line, parts, space, text};
use crate::settings::LineEdit;
use crate::{Action, EventCtx, Paint};

/// How far apart in seconds two presses on a cell are at the most to type in it.
const DOUBLE: f64 = 0.4;

/// A cell that somebody gave another text, by the place of its row in [`Table::rows`](crate::choices::Table::rows).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellEdit {
    pub row: usize,
    pub column: usize,
    pub text: String,
}

/// What is chosen and typed in a table whose cells can be. The row of the chosen cell is the current row of the table.
#[derive(Clone, Debug, Default)]
pub(super) struct Cells {
    column: usize,
    /// The other corner of what is chosen, as a row in sight and a column, while it is more than one cell.
    from: Option<(usize, usize)>,
    typing: Option<LineEdit>,
    /// What is typed is the name of the chosen column and not the text of the cell.
    in_header: bool,
    scroll: Cell<f32>,
    is_dragging: bool,
    /// Cells are chosen and copied, and keep their text.
    is_locked: bool,
    pressed: Option<(f64, usize, usize)>,
    edits: Vec<CellEdit>,
    renamed: Vec<(usize, String)>,
}

impl TableView {
    /// Whether single cells are chosen and typed in, in place of whole rows. Double-click, F2, Enter or just typing begins,
    /// Enter and Tab keep the text and go on, Escape drops it. Copying and pasting takes several cells at once, as a
    /// spreadsheet does. What was typed comes with [`Action::Changed`] and is in [`Self::take_edits`].
    pub fn set_editable(&mut self, editable: bool) {
        if editable != self.cells.is_some() {
            self.cells = editable.then(Cells::default);
        }
    }

    #[must_use]
    pub fn with_editable(mut self, editable: bool) -> Self {
        self.set_editable(editable);
        self
    }

    pub const fn is_editable(&self) -> bool {
        self.cells.is_some()
    }

    /// Lets cells be chosen and copied, but not changed.
    pub fn set_read_only(&mut self, read_only: bool) {
        if let Some(cells) = &mut self.cells {
            cells.is_locked = read_only;
        }
    }

    pub fn is_read_only(&self) -> bool {
        self.cells.as_ref().is_none_or(|cells| cells.is_locked)
    }

    /// Whether something is typed in a cell and not kept yet.
    pub fn is_typing(&self) -> bool {
        self.cells
            .as_ref()
            .is_some_and(|cells| cells.typing.is_some())
    }

    /// The chosen cell, by the place of its row in [`Table::rows`](crate::choices::Table::rows), and its column.
    pub fn current_cell(&self) -> Option<(usize, usize)> {
        let cells = self.cells.as_ref()?;
        Some((self.table.current_row()?, cells.column))
    }

    /// The rows with a chosen cell, by their places in [`Table::rows`](crate::choices::Table::rows).
    pub fn chosen_rows(&self) -> Vec<usize> {
        self.chosen_cells()
            .map(|(rows, _)| rows.filter_map(|row| self.table.visible_row(row)).collect())
            .unwrap_or_default()
    }

    /// Chooses a cell and scrolls it into sight.
    pub fn set_current_cell(&mut self, row: usize, column: usize) {
        let last = self.table.columns().len().saturating_sub(1);
        self.table.select_only(row);
        if let Some(cells) = &mut self.cells {
            cells.column = column.min(last);
            cells.from = None;
            cells.typing = None;
        }
        self.reveal_column();
    }

    /// Puts other rows into the table, and other columns if there are some. What is chosen and what is in sight stay where they
    /// are, and so does the order. What is being typed is dropped, so [`Self::finish_typing`] comes first where it counts.
    pub fn replace_cells(&mut self, columns: Option<Vec<Column>>, rows: Vec<Vec<String>>) {
        let chosen = self.current_cell();
        let seen = (self.table.scroll_x(), self.table.scroll_y());
        if let Some(columns) = columns {
            self.table.set_columns(columns);
        }
        let sort = self.table.sort_state();
        self.table.set_rows(rows);
        if !self.filter_text.is_empty() {
            self.apply_text_filter();
        }
        if let Some(sort) = sort {
            self.sort_column(sort.column, Some(sort.direction));
        }
        if let Some((row, column)) = chosen {
            self.set_current_cell(row.min(self.table.row_count().saturating_sub(1)), column);
        }
        self.table.set_scroll_x(seen.0);
        self.table.set_scroll_y(seen.1);
    }

    /// Lets somebody type another name for a column where its name stands.
    pub fn rename_column(&mut self, column: usize) {
        self.finish_typing();
        if self.is_read_only() {
            return;
        }
        let Some(title) = self.table.column(column).map(|column| column.title.clone()) else {
            return;
        };
        if let Some(cells) = &mut self.cells {
            let mut line = LineEdit::new(title);
            line.select_all();
            cells.column = column;
            cells.from = None;
            cells.scroll.set(0.0);
            cells.typing = Some(line);
            cells.in_header = true;
        }
        self.reveal_column();
    }

    /// The columns that got another name since the last call. The table has it already.
    pub fn take_renamed(&mut self) -> Vec<(usize, String)> {
        self.cells
            .as_mut()
            .map(|cells| std::mem::take(&mut cells.renamed))
            .unwrap_or_default()
    }

    /// The cells that got another text since the last call. The table has them already.
    pub fn take_edits(&mut self) -> Vec<CellEdit> {
        self.cells
            .as_mut()
            .map(|cells| std::mem::take(&mut cells.edits))
            .unwrap_or_default()
    }

    /// Whether [`Self::take_edits`] or [`Self::take_renamed`] has something.
    pub fn has_edits(&self) -> bool {
        self.cells
            .as_ref()
            .is_some_and(|cells| !cells.edits.is_empty() || !cells.renamed.is_empty())
    }

    /// Keeps what is being typed.
    pub fn finish_typing(&mut self) {
        let Some(cells) = &mut self.cells else { return };
        let Some(line) = cells.typing.take() else {
            return;
        };
        if std::mem::take(&mut cells.in_header) {
            if let Some(column) = self.table.column_mut(cells.column)
                && column.title != line.text()
            {
                line.text().clone_into(&mut column.title);
                cells.renamed.push((cells.column, line.text().to_owned()));
            }
        } else if let Some((row, column)) = self.current_cell() {
            self.put(row, column, line.text());
        }
    }

    fn put(&mut self, row: usize, column: usize, text: &str) {
        if self.is_read_only() {
            return;
        }
        let Some(cells) = &mut self.cells else { return };
        let Some(cell) = self
            .table
            .rows_mut()
            .get_mut(row)
            .and_then(|row| row.get_mut(column))
        else {
            return;
        };
        if cell != text {
            text.clone_into(cell);
            cells.edits.push(CellEdit {
                row,
                column,
                text: text.to_owned(),
            });
        }
    }

    /// The rows in sight and the columns that are chosen.
    fn chosen_cells(&self) -> Option<(RangeInclusive<usize>, RangeInclusive<usize>)> {
        let cells = self.cells.as_ref()?;
        let row = self.table.cursor()?;
        let (from_row, from_column) = cells.from.unwrap_or((row, cells.column));
        // The filter may have taken rows away since the other corner was set.
        let from_row = from_row.min(self.table.visible_len().saturating_sub(1));
        Some((
            row.min(from_row)..=row.max(from_row),
            cells.column.min(from_column)..=cells.column.max(from_column),
        ))
    }

    fn cell_text(&self, row_in_sight: usize, column: usize) -> &str {
        self.table
            .visible_row_value(row_in_sight)
            .and_then(|row| row.get(column))
            .map_or("", String::as_str)
    }

    /// The chosen cells as a spreadsheet takes them, with a tab between two columns.
    fn copied(&self) -> Option<String> {
        let (rows, columns) = self.chosen_cells()?;
        let lines: Vec<String> = rows
            .map(|row| {
                let cells: Vec<String> = columns
                    .clone()
                    .map(|column| quoted(self.cell_text(row, column)))
                    .collect();
                cells.join("\t")
            })
            .collect();
        Some(lines.join("\n"))
    }

    fn empty_chosen(&mut self) {
        let Some((rows, columns)) = self.chosen_cells() else {
            return;
        };
        for row in rows
            .filter_map(|row| self.table.visible_row(row))
            .collect::<Vec<_>>()
        {
            for column in columns.clone() {
                self.put(row, column, "");
            }
        }
    }

    /// Puts copied cells down from the upper left one that is chosen. A single one goes into every chosen cell.
    fn paste(&mut self, copied: &str) {
        let Some((rows, columns)) = self.chosen_cells() else {
            return;
        };
        let block = split_copied(copied);
        if let [row] = &block[..]
            && let [only] = &row[..]
        {
            for row in rows
                .filter_map(|row| self.table.visible_row(row))
                .collect::<Vec<_>>()
            {
                for column in columns.clone() {
                    self.put(row, column, only);
                }
            }
            return;
        }
        let (top, left) = (*rows.start(), *columns.start());
        for (down, cells) in block.iter().enumerate() {
            let Some(row) = self.table.visible_row(top + down) else {
                break;
            };
            for (right, text) in cells.iter().enumerate() {
                self.put(row, left + right, text);
            }
        }
        let bottom = (top + block.len())
            .min(self.table.visible_len())
            .saturating_sub(1);
        let wide = block.iter().map(Vec::len).max().unwrap_or(1);
        let right = (left + wide)
            .min(self.table.columns().len())
            .saturating_sub(1);
        self.table.select_visible_row(top, Modifiers::default());
        if let Some(cells) = &mut self.cells {
            cells.column = left;
            cells.from = Some((bottom, right));
        }
    }

    /// Goes to a cell. With `extends` everything from the one that was chosen first to it is.
    fn go_to(&mut self, row: usize, column: usize, extends: bool) {
        self.finish_typing();
        let was = self.table.cursor();
        let last = self.table.columns().len().saturating_sub(1);
        let row = row.min(self.table.visible_len().saturating_sub(1));
        if let Some(cells) = &mut self.cells {
            cells.from = extends
                .then(|| cells.from.or(was.map(|was| (was, cells.column))))
                .flatten();
            cells.column = column.min(last);
        }
        self.table.select_visible_row(row, Modifiers::default());
        self.reveal_column();
    }

    /// Scrolls sideways until the chosen column is in sight.
    fn reveal_column(&mut self) {
        let Some(column) = self.cells.as_ref().map(|cells| cells.column) else {
            return;
        };
        let widths: Vec<f32> = self
            .table
            .columns()
            .iter()
            .map(|column| column.width)
            .collect();
        let frozen = self.table.frozen_width(&widths);
        if column == 0 && frozen > 0.0 {
            return;
        }
        let left: f32 = widths.iter().take(column).sum();
        let right = left + widths.get(column).copied().unwrap_or(0.0);
        let seen = self.table.scroll_x();
        let wide = self.table.viewport_width();
        if left - frozen < seen {
            self.table.set_scroll_x(left - frozen);
        } else if right > seen + wide {
            self.table.set_scroll_x(right - wide);
        }
    }

    fn begin_typing(&mut self, with: Option<&str>) {
        if self.is_read_only() {
            return;
        }
        let Some((row, column)) = self.current_cell() else {
            return;
        };
        let now = self
            .table
            .rows()
            .get(row)
            .and_then(|row| row.get(column))
            .cloned()
            .unwrap_or_default();
        if let Some(cells) = &mut self.cells {
            cells.from = None;
            cells.scroll.set(0.0);
            cells.typing = Some(LineEdit::new(with.map_or(now, str::to_owned)));
            cells.in_header = false;
        }
        self.reveal_column();
    }

    /// The place of a cell, as a row in sight and a column.
    fn cell_place(&self, bounds: Rect, row: usize, column: usize) -> Rect {
        let body = self.body_rect(bounds);
        let high = self.table.row_height().max(1.0);
        let (left, wide) = self
            .column_spans(bounds)
            .get(column)
            .copied()
            .unwrap_or_default();
        Rect::new(
            left,
            body.y + row as f32 * high - self.table.scroll_y(),
            wide,
            high,
        )
    }

    /// What a press, a drag or the end of one does with the cells. Answers whether it was theirs.
    pub(super) fn cell_pointer(
        &mut self,
        ctx: &mut EventCtx,
        event: &Event,
        pointer: &Pointer,
    ) -> bool {
        if self.cells.is_none() {
            return false;
        }
        if self.is_renaming() && pointer.phase == Phase::Down {
            self.finish_typing();
        }
        let under = self
            .row_at(ctx.bounds, pointer.position)
            .zip(self.column_at(ctx.bounds, pointer.position.x));
        match pointer.phase {
            Phase::Down => {
                let Some((row, column)) = under else {
                    return false;
                };
                if self.is_typing()
                    && self.table.cursor() == Some(row)
                    && self.current_cell().map(|cell| cell.1) == Some(column)
                {
                    let place = self.cell_place(ctx.bounds, row, column);
                    let px = self.text_px();
                    if let Some(cells) = &mut self.cells
                        && let Some(line) = &mut cells.typing
                    {
                        line.scroll = cells.scroll.get();
                        let to = line.place_at(&ctx.font, px, pointer.position.x - place.x - PAD_X);
                        line.move_to(to, event.modifiers.shift);
                    }
                } else if pointer.button == MouseButton::Left {
                    let is_again = self
                        .cells
                        .as_ref()
                        .and_then(|cells| cells.pressed)
                        .is_some_and(|(at, on_row, on_column)| {
                            event.time - at < DOUBLE && (on_row, on_column) == (row, column)
                        });
                    self.go_to(row, column, event.modifiers.shift);
                    if let Some(cells) = &mut self.cells {
                        cells.pressed = (!is_again).then_some((event.time, row, column));
                        cells.is_dragging = !is_again;
                    }
                    if is_again {
                        self.begin_typing(None);
                    } else {
                        ctx.capture();
                    }
                } else if !self.is_chosen(row, column) {
                    // A menu for the chosen cells leaves them chosen.
                    self.go_to(row, column, false);
                }
                self.tell(ctx, true);
            }
            Phase::Move if self.cells.as_ref().is_some_and(|cells| cells.is_dragging) => {
                if let Some((row, column)) = under
                    && self
                        .table
                        .cursor()
                        .zip(self.current_cell().map(|cell| cell.1))
                        != Some((row, column))
                {
                    self.go_to(row, column, true);
                    ctx.redraw();
                }
                ctx.consume();
            }
            Phase::Up | Phase::Cancel
                if self.cells.as_ref().is_some_and(|cells| cells.is_dragging) =>
            {
                if let Some(cells) = &mut self.cells {
                    cells.is_dragging = false;
                }
                ctx.release();
                ctx.consume();
            }
            _ => return false,
        }
        true
    }

    fn is_renaming(&self) -> bool {
        self.cells
            .as_ref()
            .is_some_and(|cells| cells.in_header && cells.typing.is_some())
    }

    /// A press on the name of a column with another button than the left one chooses the column, for the menu.
    pub(super) fn choose_column(&mut self, ctx: &mut EventCtx, column: usize) {
        if let Some(cells) = &mut self.cells {
            cells.column = column;
            cells.from = None;
            self.tell(ctx, true);
        }
    }

    fn is_chosen(&self, row: usize, column: usize) -> bool {
        self.chosen_cells()
            .is_some_and(|(rows, columns)| rows.contains(&row) && columns.contains(&column))
    }

    /// Says what came of an event: that cells have another text, or that another one is chosen.
    fn tell(&self, ctx: &mut EventCtx, moved: bool) {
        if self.has_edits() {
            ctx.emit(Action::Changed);
        }
        if moved && let Some(row) = self.table.current_row() {
            ctx.emit(Action::Selected(row));
        }
        ctx.consume();
        ctx.redraw();
    }

    /// What was typed stays when the keyboard goes somewhere else.
    pub(super) fn cells_lose_keyboard(&mut self, ctx: &mut EventCtx) {
        if self.is_typing() {
            self.finish_typing();
            if self.has_edits() {
                ctx.emit(Action::Changed);
            }
            ctx.redraw();
        }
    }

    /// What is typed goes into the chosen cell. Answers whether it was for the cells.
    pub(super) fn cell_text_event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> bool {
        let (InputEvent::Text(said) | InputEvent::Paste(said)) = event else {
            return false;
        };
        let is_paste = matches!(event, InputEvent::Paste(_));
        let Some(cells) = self.cells.as_mut().filter(|_| ctx.focused) else {
            return false;
        };
        if let Some(line) = &mut cells.typing {
            line.insert(said);
        } else if is_paste {
            self.paste(said);
        } else if said.is_empty() || said.chars().any(char::is_control) {
            return false;
        } else {
            self.begin_typing(Some(said));
        }
        self.tell(ctx, false);
        true
    }

    /// What a key does with the cells. Answers whether it was theirs.
    pub(super) fn cell_key(&mut self, ctx: &mut EventCtx, event: &Event, key: Key) -> bool {
        let Some(cells) = &mut self.cells else {
            return false;
        };
        let row = self.table.cursor();
        if row.is_none() && cells.typing.is_none() {
            return false;
        }
        let row = row.unwrap_or(0);
        let (mods, column) = (mods_from_event(event), cells.column);
        let is_typing = cells.typing.is_some();
        if let Some(line) = &mut cells.typing {
            match key {
                Key::Escape => cells.typing = None,
                Key::C | Key::X if mods.ctrl => {
                    if line.selection().is_some() {
                        ctx.copy_text(line.selected_text().to_owned());
                        if key == Key::X {
                            line.insert("");
                        }
                    }
                }
                Key::Enter | Key::KeypadEnter | Key::Tab | Key::Up | Key::Down => {}
                _ if line.key(key, event.modifiers) => {}
                _ => return false,
            }
            if !matches!(
                key,
                Key::Enter | Key::KeypadEnter | Key::Tab | Key::Up | Key::Down
            ) {
                self.tell(ctx, false);
                return true;
            }
            if cells.in_header {
                self.finish_typing();
                self.tell(ctx, false);
                return true;
            }
        }
        let page =
            ((self.table.viewport_height() / self.table.row_height().max(1.0)) as usize).max(2) - 1;
        let (last_row, last_column) = (
            self.table.visible_len().saturating_sub(1),
            self.table.columns().len().saturating_sub(1),
        );
        let to = match key {
            Key::Enter | Key::KeypadEnter if is_typing => (row + 1, column),
            Key::Tab if mods.shift && column == 0 && row > 0 => (row - 1, last_column),
            Key::Tab if mods.shift => (row, column.saturating_sub(1)),
            Key::Tab if column == last_column && row < last_row => (row + 1, 0),
            Key::Tab => (row, column + 1),
            Key::Up if mods.ctrl => (0, column),
            Key::Down if mods.ctrl => (last_row, column),
            Key::Left if mods.ctrl => (row, 0),
            Key::Right if mods.ctrl => (row, last_column),
            Key::Up => (row.saturating_sub(1), column),
            Key::Down => (row + 1, column),
            Key::Left => (row, column.saturating_sub(1)),
            Key::Right => (row, column + 1),
            Key::Home if mods.ctrl => (0, 0),
            Key::End if mods.ctrl => (last_row, last_column),
            Key::Home => (row, 0),
            Key::End => (row, last_column),
            Key::PageUp => (row.saturating_sub(page), column),
            Key::PageDown => (row + page, column),
            Key::Enter | Key::KeypadEnter | Key::F2 => {
                self.begin_typing(None);
                self.tell(ctx, false);
                return true;
            }
            Key::Delete | Key::Backspace => {
                self.empty_chosen();
                self.tell(ctx, false);
                return true;
            }
            Key::C | Key::X if mods.ctrl => {
                if let Some(copied) = self.copied() {
                    ctx.copy_text(copied);
                }
                if key == Key::X {
                    self.empty_chosen();
                }
                self.tell(ctx, false);
                return true;
            }
            Key::A if mods.ctrl => {
                self.go_to(0, 0, false);
                self.go_to(last_row, last_column, true);
                self.tell(ctx, true);
                return true;
            }
            _ => return false,
        };
        self.go_to(to.0, to.1, mods.shift && key != Key::Tab && !is_typing);
        self.tell(ctx, true);
        true
    }

    /// Where a column can be seen. `room` is where columns are that don't stay at the left.
    fn clip_of(&self, bounds: Rect, room: Rect, column: usize) -> Rect {
        let body = self.body_rect(bounds);
        let stays = column == 0 && self.is_frozen(&self.column_spans(bounds), bounds);
        let across = if stays {
            self.columns_room(bounds)
        } else {
            room
        };
        Rect::new(across.x, body.y, across.width, body.height)
    }

    /// The ground of the chosen cells, below their text.
    pub(super) fn paint_chosen(&self, ctx: &mut Paint<'_>, room: Rect) {
        let Some((rows, columns)) = self.chosen_cells() else {
            return;
        };
        for column in columns {
            let first = self.cell_place(ctx.bounds, *rows.start(), column);
            let last = self.cell_place(ctx.bounds, *rows.end(), column);
            let place = Rect::new(first.x, first.y, first.width, last.bottom() - first.y);
            let clip = self.clip_of(ctx.bounds, room, column);
            ctx.canvas
                .clipped(clip, |c| c.fill_rect(place, ctx.theme.chosen()));
        }
    }

    /// The line around the chosen cell, and what is typed in it.
    pub(super) fn paint_current(&self, ctx: &mut Paint<'_>, room: Rect) {
        let Some(cells) = &self.cells else { return };
        let (theme, focused) = (ctx.theme, ctx.focused);
        let mut clip = self.clip_of(ctx.bounds, room, cells.column);
        let place = if self.is_renaming() {
            let head = self.header_rect(ctx.bounds);
            let across = self.cell_place(ctx.bounds, 0, cells.column);
            clip = Rect::new(clip.x, head.y, clip.width, head.height);
            Rect::new(across.x, head.y, across.width, head.height)
        } else if let Some(row) = self.table.cursor() {
            self.cell_place(ctx.bounds, row, cells.column)
        } else {
            return;
        };
        let font = ctx.font;
        ctx.canvas.clipped(clip, |c| {
            if let Some(typing) = &cells.typing {
                c.fill_rect(place, theme.field());
                let inner = Rect::new(
                    place.x + PAD_X,
                    place.y,
                    (place.width - PAD_X * 2.0).max(1.0),
                    place.height,
                );
                let scroll = parts::typed_at(
                    c,
                    font,
                    theme,
                    inner,
                    (typing, ""),
                    cells.scroll.get(),
                    self.text_px(),
                );
                cells.scroll.set(scroll);
            }
            let edge = if focused { theme.accent } else { theme.edge() };
            c.stroke_rect(place.expand(-line::THIN * 0.5), 0.0, line::CARET, edge);
        });
    }

    /// The numbers of the rows at the left, as they are in the table and not as they are sorted.
    pub(super) fn paint_numbers(&self, ctx: &mut Paint<'_>, rows: std::ops::Range<usize>) {
        let wide = self.numbers_width();
        if wide <= 0.0 {
            return;
        }
        let body = self.body_rect(ctx.bounds);
        let high = self.table.row_height().max(1.0);
        let top = body.y - self.table.scroll_y();
        let current = self.cells.is_some().then(|| self.table.cursor()).flatten();
        let (font, theme) = (ctx.font, ctx.theme);
        ctx.canvas
            .clipped(Rect::new(body.x, body.y, wide, body.height), |c| {
                for row in rows {
                    let Some(source) = self.table.visible_row(row) else {
                        continue;
                    };
                    let area =
                        Rect::new(body.x, top + row as f32 * high, wide - space::INNER, high);
                    let ink = if current == Some(row) {
                        theme.ink()
                    } else {
                        theme.quiet()
                    };
                    parts::word_at_end(c, font, area, &(source + 1).to_string(), text::SMALL, ink);
                }
            });
    }

    /// How wide the numbers at the left are, 0 without them.
    pub(super) fn numbers_width(&self) -> f32 {
        /// How wide a digit is in the usual font for the interface, as a share of its size.
        const DIGIT: f32 = 0.62;
        if !self.has_numbers {
            return 0.0;
        }
        let digits = self.table.row_count().max(1).ilog10() + 1;
        (digits.max(2) as f32 * text::SMALL * DIGIT + space::INNER * 2.0).ceil()
    }
}

/// A cell in what is copied. With a tab, a line break or a quotation mark in it, it stands in quotation marks.
fn quoted(cell: &str) -> String {
    if cell.contains(['\t', '\n', '\r', '"']) {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell.to_owned()
    }
}

/// The cells of what a spreadsheet or [`TableView::copied`] put on the clipboard.
fn split_copied(copied: &str) -> Vec<Vec<String>> {
    let mut rows = vec![vec![String::new()]];
    let mut is_quoted = false;
    let mut rest = copied
        .strip_suffix('\n')
        .unwrap_or(copied)
        .chars()
        .peekable();
    while let Some(c) = rest.next() {
        let cell = rows.last_mut().and_then(|row| row.last_mut());
        let Some(cell) = cell else { break };
        match c {
            '"' if is_quoted && rest.peek() == Some(&'"') => {
                rest.next();
                cell.push('"');
            }
            '"' if is_quoted => is_quoted = false,
            '"' if cell.is_empty() => is_quoted = true,
            c if is_quoted => cell.push(c),
            '\t' => {
                if let Some(row) = rows.last_mut() {
                    row.push(String::new());
                }
            }
            '\n' => rows.push(vec![String::new()]),
            '\r' => {}
            c => cell.push(c),
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::{quoted, split_copied};

    #[test]
    fn copied_cells_come_back_as_they_were() {
        let cells = ["plain", "with \"marks\"", "two\nlines", "a\ttab", ""];
        let copied = cells.map(quoted).join("\t");
        assert_eq!(split_copied(&copied), [cells.map(str::to_owned).to_vec()]);
        // Excel ends each row with a line break, also the last one.
        assert_eq!(split_copied("1\t2\r\n3\t4\r\n"), [["1", "2"], ["3", "4"]]);
    }
}

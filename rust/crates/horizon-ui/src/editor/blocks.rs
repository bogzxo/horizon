//! Owner-addressed space for host widgets, in the same visual rows as the source.
use super::*;

#[derive(Clone, Debug, PartialEq)]
pub struct BlockSpace {
    pub owner: String,
    pub line: usize,
    pub above: bool,
    pub height: f32,
    /// Whole rows at any size of the text, in place of `height`. 0 for none.
    pub rows: usize,
}

/// Rows without a line in them, so that what follows is level with the text beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlankRows {
    pub line: usize,
    pub above: bool,
    pub rows: usize,
}

/// A line that hasn't exactly one row, without word wrap.
pub(super) struct Uneven {
    pub(super) line: usize,
    /// The first of its rows, with those over the text.
    pub(super) row: usize,
    pub(super) rows: usize,
    /// The next line that isn't folded away.
    pub(super) next: usize,
}

impl BlockSpace {
    pub fn rows_for(height: f32, line_height: f32) -> usize {
        if line_height <= 0. || !height.is_finite() {
            return 1;
        }
        ((height / line_height - 0.001).ceil() as usize).clamp(1, i32::MAX as usize)
    }

    fn rows_at(&self, line_height: f32) -> usize {
        if self.rows > 0 { self.rows } else { Self::rows_for(self.height, line_height) }
    }

    /// Whether the space is among the rows of `line`, which stands for all lines up to `last`. All of those are out of
    /// view when they are `hidden`, so there is no above or below.
    fn attaches(&self, line: usize, last: usize, hidden: bool) -> bool {
        self.line == line || ((hidden || !self.above) && self.line > line && self.line <= last)
    }
}

#[derive(Clone, Default)]
pub(super) struct Blocks {
    /// By their lines. Those of one line keep the order they came in.
    spaces: Vec<BlockSpace>,
    version: u64,
    reveal: Option<String>,
    restore: Option<(f32, f32)>,
    changed: bool,
}

impl CodeEditor {
    pub(super) fn sync_blocks(&self) {
        let mut b = self.blocks.borrow_mut();
        if b.version == self.doc.version() {
            return;
        }
        let recent = self.doc.version() == b.version.wrapping_add(1);
        let (was, now) = (b.version, self.doc.version());
        b.version = now;
        if b.spaces.is_empty() {
            return;
        }
        let edit = if recent {
            self.doc.recent_edit()
        } else {
            self.doc.last_edit()
        };
        // Whole lines came in or went above the first line of the edit, which is as it was.
        let whole = recent
            && edit.is_some_and(|edit| {
                let mut changes = self.doc.line_changes_since(was).into_iter().flatten();
                changes.next().is_some_and(|(after, _)| after < edit.start_line)
            });
        let count = self.doc.line_count();
        for space in &mut b.spaces {
            if let Some(e) = edit {
                let delta = e.new_end_line as isize - e.old_end_line as isize;
                let blank =
                    e.start_line < count && self.doc.line_at(e.start_line).trim().is_empty();
                if space.line > e.old_end_line
                    || (delta > 0 && space.line == e.start_line && (blank || whole))
                {
                    space.line = space.line.saturating_add_signed(delta);
                } else if delta < 0 && space.line > e.new_end_line {
                    space.line = e.new_end_line;
                }
            }
            space.line = space.line.min(count.saturating_sub(1));
        }
        b.spaces.sort_by_key(|space| space.line);
        b.changed = true;
    }

    pub fn block_spaces(&self) -> std::cell::Ref<'_, [BlockSpace]> {
        if self.blocks.borrow().version != self.doc.version() {
            self.sync_blocks();
        }
        std::cell::Ref::map(self.blocks.borrow(), |b| b.spaces.as_slice())
    }

    // Keep the top source line stationary when a slot opens or closes above the viewport.
    fn block_anchor(&self) -> Option<(Rect, Font, TextPosition, f32)> {
        if self.scroll.get().y <= 0. {
            return None;
        }
        let (bounds, font) = self.cache.borrow().painted_view.clone()?;
        let h = self.effective_line_height(&font);
        let mut top = (self.scroll.get().y / h) as usize;
        loop {
            let (_, rows) = self.visible_rows_in_window(bounds, &font, top, 1);
            let row = rows.first()?;
            if let Some(gap) = &row.block {
                top = gap.end;
                continue;
            }
            if row.above_lens || row.preview.is_some() {
                top += 1;
                continue;
            }
            let pos = TextPosition::new(row.line, 0);
            let y = self.visual_row_of_pos(bounds, &font, pos) as f32 * h;
            return Some((bounds, font, pos, y));
        }
    }
    fn hold_anchor(&mut self, anchor: Option<(Rect, Font, TextPosition, f32)>) {
        if let Some((bounds, font, pos, old)) = anchor {
            let now = self.visual_row_of_pos(bounds, &font, pos) as f32
                * self.effective_line_height(&font);
            self.scroll.get_mut().y = (self.scroll.get().y + now - old).max(0.);
        }
    }

    /// Reserve whole visual rows for one host-owned widget. Calling again
    /// updates that owner without reordering other slots on the same line.
    /// Above slots follow a folded line into hiding. Below slots remain
    /// accessible immediately after the visible fold header.
    pub fn set_block_space(&mut self, owner: &str, line: usize, above: bool, height: f32) {
        self.sync_blocks();
        let anchor = self.block_anchor();
        let b = self.blocks.get_mut();
        let height = height.max(0.);
        if let Some(space) = b.spaces.iter_mut().find(|s| s.owner == owner) {
            if (space.line, space.above, space.height) == (line, above, height) {
                return;
            }
            space.line = line;
            space.above = above;
            space.height = height;
        } else {
            b.spaces.push(BlockSpace {
                owner: owner.into(),
                line,
                above,
                height,
                rows: 0,
            });
        }
        b.spaces.sort_by_key(|space| space.line);
        b.changed = true;
        self.hold_anchor(anchor);
    }

    /// All the blank rows of `owner`, in place of those it had. The rest of the text stays where it is on the screen.
    pub fn set_blank_rows(&mut self, owner: &str, places: &[BlankRows]) {
        self.sync_blocks();
        let of = |space: &BlockSpace| BlankRows { line: space.line, above: space.above, rows: space.rows };
        if self.blocks.get_mut().spaces.iter().filter(|space| space.owner == owner).map(of).eq(places.iter().copied()) {
            return;
        }
        let anchor = self.block_anchor();
        let b = self.blocks.get_mut();
        b.spaces.retain(|space| space.owner != owner);
        b.spaces.extend(places.iter().filter(|place| place.rows > 0).map(|place| BlockSpace {
            owner: owner.into(),
            line: place.line,
            above: place.above,
            height: 0.0,
            rows: place.rows,
        }));
        b.spaces.sort_by_key(|space| space.line);
        b.changed = true;
        self.hold_anchor(anchor);
    }

    /// The blank rows of `owner` that were in view when the editor was painted last, each with the place it has, from the edge of
    /// the code to the right.
    pub fn blank_rows_shown(&self, owner: &str) -> Vec<(BlankRows, Rect)> {
        let Some((bounds, font)) = &self.painted() else { return Vec::new() };
        let bounds = *bounds;
        let h = self.effective_line_height(font);
        let first = (self.scroll.get().y / h).floor().max(0.0) as usize;
        let (_, rows) = self.visible_rows_in_window(bounds, font, first, (bounds.height / h).ceil() as usize + 1);
        let (Some(top), Some(end)) = (rows.first(), rows.last()) else { return Vec::new() };
        let lines = top.line..self.next_visible_line_after(end.line);
        drop(rows);
        let spaces = self.block_spaces();
        let from = spaces.partition_point(|space| space.line < lines.start);
        let to = spaces.partition_point(|space| space.line < lines.end);
        let ours = (from..to).filter(|&at| spaces[at].owner == owner);
        let shown = ours.filter_map(|at| {
            let place = self.space_bounds(&spaces, at, bounds, font)?;
            let BlockSpace { line, above, rows, .. } = spaces[at];
            (place.y < bounds.bottom() && place.bottom() > bounds.y).then_some((BlankRows { line, above, rows }, place))
        });
        shown.collect()
    }

    /// The lines that have more rows than one or folded ones under them, without word wrap. Every other one is a row.
    pub(super) fn uneven_lines(&self, h: f32) -> Vec<Uneven> {
        let previewed = self.prediction.iter().flat_map(|prediction| prediction.rows.keys().copied());
        let mut lines: Vec<usize> = self.folded.iter().map(|fold| fold.0).chain(previewed).collect();
        lines.extend(self.block_spaces().iter().map(|space| space.line));
        lines.extend_from_slice(&self.lines_under_lenses);
        lines.extend(self.doc.hidden_lines().iter().map(|run| run.start));
        if lines.is_empty() {
            return Vec::new();
        }
        lines.sort_unstable();
        lines.dedup();
        let count = self.doc.line_count();
        let mut uneven = Vec::with_capacity(lines.len());
        let (mut row, mut next) = (0, 0);
        for line in lines {
            if line < next || line >= count {
                continue;
            }
            row += line - next;
            next = self.next_visible_line_after(line);
            let rows = self.rows_for_visible_line(line, &[], h);
            uneven.push(Uneven { line, row, rows, next });
            row += rows;
        }
        uneven
    }

    /// Leaves lines out of what is shown, such as the marks between the cells of a notebook, and shows all others. They stay
    /// in the text, and the caret, the search and every edit go around them, see
    /// [`TextDocument::set_hidden_lines`](horizon_text::TextDocument::set_hidden_lines). A block space at one of them is
    /// between the shown lines around it. What is in view stays where it is.
    pub fn set_hidden_lines(&mut self, runs: &[Range<usize>]) {
        let before = self.doc.hidden_lines().to_vec();
        self.sync_blocks();
        let anchor = self.block_anchor();
        self.doc.set_hidden_lines(runs.iter().cloned());
        if self.doc.hidden_lines() == before {
            return;
        }
        self.blocks.get_mut().changed = true;
        self.hold_anchor(anchor);
        self.annotations.request_redraw();
    }

    pub fn clear_block_space(&mut self, owner: &str) {
        let anchor = self.block_anchor();
        let b = self.blocks.get_mut();
        let Some(i) = b.spaces.iter().position(|s| s.owner == owner) else {
            return;
        };
        b.spaces.remove(i);
        b.changed = true;
        if b.reveal.as_deref() == Some(owner) {
            b.reveal = None;
        }
        if b.spaces.is_empty()
            && let Some((origin, goal)) = b.restore.take()
            && (self.scroll.get().y - goal).abs() <= 1.
            && (self.scroll.get().y - origin).abs() > 0.5
        {
            self.scroll.get_mut().y = origin;
        } else {
            self.hold_anchor(anchor);
        }
    }

    pub fn reveal_block_space(&mut self, owner: &str) {
        self.blocks.get_mut().reveal = Some(owner.into());
    }

    pub fn prediction_last_line(&self) -> Option<usize> {
        self.prediction
            .as_ref()?
            .rows
            .keys()
            .rev()
            .copied()
            .find(|&line| !self.is_line_folded_hidden(line) && self.prediction_rows(line) > 0)
    }

    pub(super) fn block_counts(&self, line: usize, h: f32) -> (usize, usize) {
        let spaces = self.blocks.borrow();
        if spaces.spaces.is_empty() {
            return (0, 0);
        }
        let last = self.next_visible_line_after(line) - 1;
        let hidden = self.doc.is_line_hidden(line);
        let mut counts = (0, 0);
        let first = spaces.spaces.partition_point(|space| space.line < line);
        for s in spaces.spaces[first..].iter().take_while(|space| space.line <= last) {
            if s.attaches(line, last, hidden) {
                let n = s.rows_at(h);
                if s.above && !hidden {
                    counts.0 += n;
                } else {
                    counts.1 += n;
                }
            }
        }
        counts
    }

    pub fn block_row_count(&self, font: &Font) -> usize {
        let h = self.effective_line_height(font);
        self.block_spaces()
            .iter()
            .filter(|s| {
                s.line < self.doc.line_count()
                    && (!s.above || self.doc.is_line_hidden(s.line) || !self.is_line_folded_hidden(s.line))
            })
            .map(|s| s.rows_at(h))
            .sum()
    }

    /// Full, unclipped slot for the host. Clip hosted widgets to the editor viewport.
    pub fn block_space_bounds(&self, owner: &str, bounds: Rect, font: &Font) -> Option<Rect> {
        let spaces = self.block_spaces();
        let i = spaces.iter().position(|s| s.owner == owner)?;
        self.space_bounds(&spaces, i, bounds, font)
    }

    fn space_bounds(&self, spaces: &[BlockSpace], i: usize, bounds: Rect, font: &Font) -> Option<Rect> {
        let space = &spaces[i];
        if space.line >= self.doc.line_count() {
            return None;
        }
        let mut line = space.line;
        for &(start, end) in &self.folded {
            if start < line && line <= end {
                if space.above {
                    return None;
                }
                line = start;
                break;
            }
        }
        let hidden = self.doc.hidden_run(line);
        line = hidden.as_ref().map_or(line, |run| run.start);
        let (hidden, above) = (hidden.is_some(), space.above && hidden.is_none());
        let h = self.effective_line_height(font);
        let last = self.next_visible_line_after(line) - 1;
        let body = self.first_row_of_line(bounds, font, line);
        let (before, after) = self.block_counts(line, h);
        let first =
            body - before - self.predicted_above(line) - usize::from(self.has_above_lens(line));
        let group = if above {
            first + self.predicted_above(line)
        } else {
            first + self.rows_for_visible_line(line, &self.cache.borrow().wrap_counts, h) - after
        };
        let offset: usize = spaces[..i]
            .iter()
            .filter(|s| (hidden || s.above == space.above) && s.attaches(line, last, hidden))
            .map(|s| s.rows_at(h))
            .sum();
        let left = self.text_origin_x(bounds, font);
        let right =
            minimap_rect(bounds, self.minimap).map_or(bounds.right() - 6., |map| map.x - 2.);
        Some(Rect::new(
            left,
            bounds.y + (group + offset) as f32 * h - self.scroll.get().y,
            (right - left).max(0.),
            space.rows_at(h) as f32 * h,
        ))
    }

    pub(super) fn update_blocks(&mut self, ctx: &mut EventCtx) {
        self.sync_blocks();
        let b = self.blocks.get_mut();
        let reveal = b.reveal.take();
        if !std::mem::take(&mut b.changed) && reveal.is_none() {
            return;
        }
        let font = self.editor_font(&ctx.font);
        let bounds = ctx.bounds;
        let max = self.max_scroll(bounds, &font).y;
        self.scroll.get_mut().y = self.scroll.get().y.min(max);
        if let Some(owner) = reveal
            && let Some(slot) = self.block_space_bounds(&owner, bounds, &font)
        {
            let from = self.scroll.get().y;
            let goal = from
                + if slot.y < bounds.y {
                    slot.y - bounds.y
                } else {
                    (slot.bottom() - bounds.bottom())
                        .max(0.)
                        .min(slot.y - bounds.y)
                };
            self.scroll.get_mut().y = goal.clamp(0., max);
            if self.scroll.get().y != from {
                let b = self.blocks.get_mut();
                b.restore = Some((b.restore.map_or(from, |r| r.0), self.scroll.get().y));
            }
        }
        self.update_ime_area(ctx, bounds, &font);
        ctx.redraw();
    }
}

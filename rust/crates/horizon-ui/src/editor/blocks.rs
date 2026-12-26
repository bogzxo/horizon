//! Owner-addressed space for host widgets, in the same visual rows as the source.
use super::*;

#[derive(Clone, Debug, PartialEq)]
pub struct BlockSpace {
    pub owner: String,
    pub line: usize,
    pub above: bool,
    pub height: f32,
}

impl BlockSpace {
    pub fn rows_for(height: f32, line_height: f32) -> usize {
        if line_height <= 0. || !height.is_finite() {
            return 1;
        }
        ((height / line_height - 0.001).ceil() as usize).clamp(1, i32::MAX as usize)
    }

    fn attaches(&self, line: usize, last: usize) -> bool {
        self.line == line || (!self.above && self.line > line && self.line <= last)
    }
}

#[derive(Clone, Default)]
pub(super) struct Blocks {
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
            });
        }
        b.changed = true;
        self.hold_anchor(anchor);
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
        let mut counts = (0, 0);
        for s in &spaces.spaces {
            if s.attaches(line, last) {
                let n = BlockSpace::rows_for(s.height, h);
                if s.above {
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
                s.line < self.doc.line_count() && (!s.above || !self.is_line_folded_hidden(s.line))
            })
            .map(|s| BlockSpace::rows_for(s.height, h))
            .sum()
    }

    /// Full, unclipped slot for the host. Clip hosted widgets to the editor viewport.
    pub fn block_space_bounds(&self, owner: &str, bounds: Rect, font: &Font) -> Option<Rect> {
        let spaces = self.block_spaces();
        let i = spaces.iter().position(|s| s.owner == owner)?;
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
        let h = self.effective_line_height(font);
        let last = self.next_visible_line_after(line) - 1;
        let body = self.first_row_of_line(bounds, font, line);
        let (before, after) = self.block_counts(line, h);
        let first =
            body - before - self.predicted_above(line) - usize::from(self.has_above_lens(line));
        let group = if space.above {
            first + self.predicted_above(line)
        } else {
            first + self.rows_for_visible_line(line, &self.cache.borrow().wrap_counts, h) - after
        };
        let offset: usize = spaces[..i]
            .iter()
            .filter(|s| s.above == space.above && s.attaches(line, last))
            .map(|s| BlockSpace::rows_for(s.height, h))
            .sum();
        let left = self.text_origin_x(bounds, font);
        let right =
            minimap_rect(bounds, self.minimap).map_or(bounds.right() - 6., |map| map.x - 2.);
        Some(Rect::new(
            left,
            bounds.y + (group + offset) as f32 * h - self.scroll.get().y,
            (right - left).max(0.),
            BlockSpace::rows_for(space.height, h) as f32 * h,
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

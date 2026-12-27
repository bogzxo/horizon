//! Version-bound annotations use document byte offsets and the same shaping as selections.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JumpMarker {
    pub line: usize,
    pub start_column: usize,
    pub end_column: usize,
    pub tooltip: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentHint {
    pub id: String,
    pub line: usize,
    pub column: usize,
    pub text: String,
}

#[derive(Clone, Copy)]
enum Hit {
    Jump(usize),
    Agent(usize),
}

#[derive(Clone, Default)]
pub(super) struct Annotations {
    jumps: Vec<JumpMarker>,
    jump_version: u64,
    jump_hint: Option<(usize, String)>,
    jump_hint_version: u64,
    agents: Vec<AgentHint>,
    captions: Vec<String>,
    agent_version: u64,
    boxes: RefCell<Vec<(Rect, Hit, Option<Rect>)>>,
    hovered: Option<Hit>,
    redraw: bool,
}

impl Annotations {
    pub(super) fn begin_paint(&self) {
        self.boxes.borrow_mut().clear();
    }
    pub(super) fn take_redraw(&mut self) -> bool {
        std::mem::take(&mut self.redraw)
    }
    pub(super) fn request_redraw(&mut self) {
        self.redraw = true;
    }
    fn reset_hits(&mut self) {
        self.redraw = true;
        self.boxes.get_mut().clear();
        self.hovered = None;
    }
}

impl CodeEditor {
    pub fn jump_markers(&self) -> &[JumpMarker] {
        if self.annotations.jump_version == self.doc.version() {
            &self.annotations.jumps
        } else {
            &[]
        }
    }
    pub fn set_jump_markers(&mut self, markers: Vec<JumpMarker>) {
        self.annotations.jumps = markers;
        self.annotations.jump_version = self.doc.version();
        self.annotations.reset_hits();
    }
    pub fn set_jump_hint(&mut self, line: usize, text: Option<&str>) {
        self.annotations.jump_hint = text.filter(|s| !s.is_empty()).map(|s| (line, s.to_owned()));
        self.annotations.jump_hint_version = self.doc.version();
        self.annotations.redraw = true;
    }
    pub fn jump_hint(&self) -> Option<(usize, &str)> {
        if self.annotations.jump_hint_version != self.doc.version() {
            return None;
        }
        self.annotations
            .jump_hint
            .as_ref()
            .map(|(l, s)| (*l, s.as_str()))
    }

    pub fn scroll_to_range(&mut self, bounds: Rect, font: &Font, line: usize, column: usize) {
        let line = line.min(self.doc.line_count().saturating_sub(1));
        let pos = TextPosition::new(line, clamp_char_boundary(self.doc.line_at(line), column));
        if !self.scroll_dirty {
            self.previous_scroll.set(self.scroll.get());
        }
        self.scroll_dirty = true;
        self.doc.move_to(pos, false);
        self.reveal_caret_if_folded();
        self.ensure_caret_visible(bounds, font);
        let y = (self.visual_row_of_pos(bounds, font, pos) as f32 + 0.5)
            * self.effective_line_height(font);
        self.scroll.get_mut().y =
            (y - bounds.height * 0.5).clamp(0., self.max_scroll(bounds, font).y);
        self.annotations.reset_hits();
        self.caret_visible = true;
        self.blink = 0.;
    }

    /// Brings the caret into view on the next tick, centred when it is outside the view. For a jump made
    /// through [`document_mut`](Self::document_mut), where the caller has neither bounds nor a font, and
    /// for an editor that is not mounted yet.
    pub fn reveal_caret(&mut self) {
        self.reveal_caret_below(0.);
    }

    /// [`reveal_caret`](Self::reveal_caret) while something lies over the first `covered` pixels of the
    /// view, such as the list the place is chosen from: the caret comes into what is left of it.
    pub fn reveal_caret_below(&mut self, covered: f32) {
        self.reveal_pending = true;
        self.reveal_below = covered;
        self.annotations.redraw = true;
    }

    /// [`reveal_caret`](Self::reveal_caret) for a line that is to be read with what is around it, such as the one a
    /// debugger stopped at. It goes to the middle unless it is in the middle half already, so the text stands still for
    /// steps from line to line.
    pub fn reveal_caret_in_the_middle(&mut self) {
        self.reveal_margin = 0.25;
        self.reveal_caret();
    }

    /// Runs a pending [`reveal_caret`](Self::reveal_caret), and keeps the caret of the last one in view while the view
    /// is resized (a panel opening as a debugger stops) or code lenses come in above it, until the caret or scroll moves.
    pub(super) fn tick_reveal(&mut self, ctx: &mut EventCtx) {
        let bounds = ctx.bounds;
        if bounds.height <= 0. || bounds.width <= 0. {
            return;
        }
        let size = Vec2::new(bounds.width, bounds.height);
        let jumped = std::mem::take(&mut self.reveal_pending);
        let mut margin = std::mem::take(&mut self.reveal_margin);
        if !jumped {
            match self.revealed {
                Some(last) if last.caret != self.doc.caret() || last.scroll != self.scroll.get() => {
                    self.revealed = None;
                    return;
                }
                Some(last) if last.view != size || last.has_moved => margin = last.margin,
                _ => return,
            }
        }
        let font = self.editor_font(&ctx.font);
        let caret = self.doc.caret();
        let before = self.scroll.get();
        if !jumped {
            // Rows that came in above the caret don't move it. Only one that is out of view afterwards is brought back.
            self.put_place_back(bounds, &font);
        }
        self.show_place(bounds, &font, margin);
        self.reveal_below = 0.;
        let max = self.max_scroll(bounds, &font);
        let scroll = self.scroll.get();
        // Also stops a wheel spring that would carry the view away from the caret.
        self.scroll_ease_y.set_offset(scroll.y, max.y);
        self.revealed = Some(Revealed { caret, scroll, view: size, margin, has_moved: false });
        if jumped {
            self.caret_visible = true;
            self.blink = 0.;
        }
        if scroll != before {
            self.annotations.reset_hits();
            self.update_ime_area(ctx, bounds, &font);
        }
        ctx.redraw();
    }

    pub fn agent_hints(&self) -> &[AgentHint] {
        if self.annotations.agent_version == self.doc.version() {
            &self.annotations.agents
        } else {
            &[]
        }
    }

    pub fn set_agent_hints(&mut self, hints: Vec<AgentHint>) {
        let a = &mut self.annotations;
        a.reset_hits();
        a.agent_version = self.doc.version();
        a.captions = hints
            .iter()
            .map(|hint| {
                let mut text = hint
                    .text
                    .replace("\r\n", " ")
                    .replace(['\n', '\r', '\u{85}', '\u{c}', '\u{2028}', '\u{2029}'], " ");
                if text.graphemes(true).count() > 64 {
                    text.truncate(text.grapheme_indices(true).nth(61).unwrap().0);
                    text.push_str("...");
                }
                format!("Agent: {text}")
            })
            .collect();
        a.agents = hints;
    }

    pub fn dismiss_agent_hint(&mut self, id: &str) -> bool {
        if !self.agent_hints().iter().any(|h| h.id == id) {
            return false;
        }
        let a = &mut self.annotations;
        for i in (0..a.agents.len()).rev() {
            if a.agents[i].id == id {
                a.agents.remove(i);
                a.captions.remove(i);
            }
        }
        a.reset_hits();
        if let Some(callback) = &mut self.on_agent_hint_dismissed {
            callback(id);
        }
        true
    }

    /// Last painted, clipped close control. Hidden and stale hints have no hit target.
    pub fn agent_hint_dismiss_bounds(&self, id: &str) -> Option<Rect> {
        self.annotations
            .boxes
            .borrow()
            .iter()
            .find_map(|&(_, hit, close)| {
                if let Hit::Agent(i) = hit
                    && self.agent_hints().get(i)?.id == id
                {
                    close
                } else {
                    None
                }
            })
    }

    fn close_at(&self, point: Vec2) -> Option<&str> {
        self.annotations
            .boxes
            .borrow()
            .iter()
            .rev()
            .find_map(|&(_, hit, close)| {
                if let Hit::Agent(i) = hit
                    && close?.contains(point)
                {
                    Some(self.agent_hints().get(i)?.id.as_str())
                } else {
                    None
                }
            })
    }

    pub(super) fn annotation_cursor(&self, point: Vec2) -> bool {
        self.close_at(point).is_some()
    }
    pub(super) fn press_annotation(&mut self, point: Vec2) -> bool {
        let Some(id) = self.close_at(point).map(str::to_owned) else {
            return false;
        };
        self.dismiss_agent_hint(&id)
    }
    pub(super) fn hover_annotation(&mut self, point: Vec2) {
        self.annotations.hovered = self
            .annotations
            .boxes
            .borrow()
            .iter()
            .rev()
            .find(|(r, _, _)| r.contains(point))
            .map(|v| v.1);
    }
    pub(super) fn annotation_tooltip(&self) -> Option<&str> {
        match self.annotations.hovered? {
            Hit::Agent(i) => Some(&self.agent_hints().get(i)?.text),
            Hit::Jump(i) => Some(&self.jump_markers().get(i)?.tooltip),
        }
    }

    pub(super) fn paint_annotations(
        &self,
        ctx: &mut Paint<'_>,
        area: Rect,
        v: &VisualRow,
        row: &shaped::Row,
        y: f32,
        h: f32,
        tail: f32,
        hit_delta: Vec2,
    ) {
        if self.agent_hints().is_empty()
            && self.jump_markers().is_empty()
            && self.jump_hint().is_none()
        {
            return;
        }
        let font = ctx.font;
        let ink = ctx.theme.accent;
        let digit = self.mono_advance(font);
        let Some(clip) = area.intersection(ctx.viewport) else {
            return;
        };
        let line_box = Rect::new(area.x, y, area.width, h);
        let hit = |mut r: Rect| {
            r.y += hit_delta.y;
            r.intersection(clip)
        };
        let mut boxes = self.annotations.boxes.borrow_mut();
        if self.line_numbers
            && !v.wrapped
            && self.execution_line.map(|line| line as usize) != Some(v.line)
            && !self
                .services
                .breakpoints()
                .iter()
                .any(|bp| bp.line == v.line)
            && let Some(i) = self.jump_markers().iter().position(|m| m.line == v.line)
        {
            let tip = Vec2::new(area.x - 3., y + h * 0.5);
            let size = (h * 0.3).min(5.);
            ctx.canvas.fill_triangle(
                tip,
                tip - Vec2::new(size * 1.5, size),
                tip + Vec2::new(-size * 1.5, size),
                ink,
            );
            if let Some(r) = Rect::new(tip.x - size * 2., y + hit_delta.y, size * 2., h)
                .intersection(ctx.viewport)
            {
                boxes.push((r, Hit::Jump(i), None));
            }
        }
        ctx.canvas.clipped(line_box, |c| {
            let text = self.doc.line_at(v.line);
            for (i, m) in self
                .jump_markers()
                .iter()
                .enumerate()
                .filter(|(_, m)| m.line == v.line)
            {
                let start = clamp_char_boundary(text, m.start_column).max(v.start_col);
                let end = clamp_char_boundary(text, m.end_column).min(v.end_col);
                if start >= end {
                    continue;
                }
                for (x, w) in row.boxes(start, end) {
                    let rect = Rect::new(x, y, w, h);
                    c.fill_rect(rect, ink.with_alpha(0.18));
                    if let Some(r) = hit(rect.translate(Vec2::new(hit_delta.x, 0.))) {
                        boxes.push((r, Hit::Jump(i), None));
                    }
                }
            }
            let mut x = tail + 3. * digit;
            if v.is_last_row_of_line
                && let Some((line, hint)) = self.jump_hint()
                && line == v.line
            {
                c.text(
                    font,
                    hint,
                    Vec2::new(x, y),
                    self.font_px,
                    ink.with_alpha(0.85),
                );
                x += font.measure(hint, self.font_px).x + digit;
            }
            let hints = self.agent_hints().iter().enumerate().filter(|(_, a)| {
                if a.line != v.line {
                    return false;
                }
                let col = clamp_char_boundary(text, a.column);
                col >= v.start_col
                    && (col < v.end_col || (col == v.end_col && v.is_last_row_of_line))
            });
            // Share the available width between hints so a long first caption
            // cannot push the other close controls outside the viewport.
            let count = hints.clone().count();
            if count == 0 {
                return;
            }
            let gap = digit.min(area.width / (count as f32 * 4.));
            let budget = (area.width - gap * (count - 1) as f32) / count as f32;
            let close_w = (3. * digit).min(budget);
            let total = hints
                .clone()
                .map(|(i, _)| {
                    (font.measure(&self.annotations.captions[i], self.font_px).x + close_w)
                        .min(budget)
                })
                .sum::<f32>()
                + gap * (count - 1) as f32;
            let clamp_x = |x: f32| x.min(area.right() - total - digit).max(area.x);
            let hit_dx = Vec2::new(clamp_x(x + hit_delta.x) - clamp_x(x), 0.);
            x = clamp_x(x);
            for (i, hint) in hints {
                let col = clamp_char_boundary(text, hint.column);
                c.fill_rect(Rect::new(row.x(col), y + h - 3., digit, 2.), ink);
                let caption = &self.annotations.captions[i];
                let w = font.measure(caption, self.font_px).x.min(budget - close_w);
                let close = Rect::new(x + w, y, close_w, h);
                let rect = Rect::new(x, y, close.right() - x, h);
                c.fill_rect(rect, ctx.theme.panel().with_alpha(1.));
                c.clipped(Rect::new(x, y, close.x - x, h), |c| {
                    c.text(font, caption, Vec2::new(x, y), self.font_px, ink);
                });
                c.text(font, " \u{d7}", close.min(), self.font_px, ctx.theme.ink());
                if let Some(r) = hit(rect.translate(hit_dx)) {
                    boxes.push((r, Hit::Agent(i), hit(close.translate(hit_dx))));
                }
                x = rect.right() + gap;
            }
        });
    }
}

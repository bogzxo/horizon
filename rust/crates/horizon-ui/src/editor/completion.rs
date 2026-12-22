use super::*;
use horizon_text::TextEdit;

// Convert offsets against the original provider string. A CRLF is a single
// document newline and neither half of a surrogate pair is a valid endpoint.
fn normalized_offset(text: &str, units: usize) -> Option<usize> {
    let mut utf16 = 0;
    let mut bytes = 0;
    let mut chars = text.chars().peekable();
    while utf16 < units {
        let ch = chars.next()?;
        utf16 += ch.len_utf16();
        if ch == '\r' && chars.peek() == Some(&'\n') {
            chars.next();
            utf16 += 1;
        }
        bytes += ch.len_utf8();
    }
    (utf16 == units).then_some(bytes)
}

impl CodeEditor {
    pub(super) fn completion_anchor(&self, bounds: Rect, font: &Font) -> Option<Vec2> {
        let start = self.services.completion_start(&self.doc)?;
        let caret = self.caret_screen_pos(bounds, font)?;
        let x = self
            .position_screen_pos(bounds, font, start)
            .unwrap_or(caret)
            .x;
        Some(Vec2::new(x, caret.y))
    }

    /// The rectangle used by both the completion overlay and its pointer handler.
    pub fn completion_bounds(&self, bounds: Rect, viewport: Rect, font: &Font) -> Option<Rect> {
        let anchor = self.completion_anchor(bounds, font)?;
        let frame = if viewport.width > 0. && viewport.height > 0. {
            viewport
        } else {
            bounds
        };
        let rect =
            self.services
                .completion_rect(font, anchor, self.effective_line_height(font), frame);
        (rect.width > 0. && rect.height > 0.).then_some(rect)
    }

    /// Optional host check for a provider whose context can retire without a text change.
    pub fn set_completion_available(&mut self, check: Option<Box<dyn Fn() -> bool>>) {
        self.completion_available = check;
    }

    pub(super) fn provider_current(&self) -> bool {
        !self.read_only
            && self.composition_text.is_empty()
            && self
                .completion_available
                .as_ref()
                .is_none_or(|check| check())
    }

    pub(super) fn completion_current(&mut self) -> bool {
        if !self.provider_current()
            || self
                .request_carets
                .as_ref()
                .is_some_and(|(_, snapshot)| snapshot != self.doc.extra_carets())
        {
            self.services.close_completions();
            self.request_carets = None;
            return false;
        }
        true
    }

    /// Apply a literal native completion and its imports together. Document positions
    /// are UTF-8 bytes. The selection is a UTF-16 range in the unnormalized insertion.
    pub fn apply_completion_edit(
        &mut self,
        version: u64,
        main: TextEdit,
        mut additional: Vec<TextEdit>,
        selection: Range<usize>,
    ) -> bool {
        if version != self.doc.version()
            || !self.provider_current()
            || selection.start > selection.end
        {
            return false;
        }
        let (Some(start), Some(end)) = (
            normalized_offset(&main.text, selection.start),
            normalized_offset(&main.text, selection.end),
        ) else {
            return false;
        };
        let anchor = main.start;
        additional.push(main);
        if !self.doc.can_apply_edits(&additional) {
            return false;
        }
        let mut base = self.doc.offset_of(anchor);
        for edit in &additional[..additional.len() - 1] {
            if edit.end <= anchor {
                base -= self.doc.offset_of(edit.end) - self.doc.offset_of(edit.start);
                base += edit.text.replace("\r\n", "\n").len();
            }
        }
        self.prepare_inlays();
        if !self.doc.apply_edits(&additional) {
            return false;
        }
        self.doc.select(
            self.doc.position_of(base + start),
            self.doc.position_of(base + end),
        );
        self.services.close_completions();
        self.request_carets = None;
        self.snippet = None;
        self.clear_prediction();
        self.reconcile_folds();
        self.ensure_highlight();
        true
    }
}

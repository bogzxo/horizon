//! What a call takes, over the line it is written on, with the parameter that is being written marked.
use std::cell::{Cell, RefCell};

use horizon_syntax::{Highlighter, LineState, SyntaxKind};

use super::*;
use crate::rich_text::syntax_color;

const TEXT: f32 = 13.0;
const WIDEST: f32 = 620.0;
/// Under the documentation there may be more, the card doesn't get taller for it.
const TALLEST_DOC: f32 = 150.0;
const PAD: Vec2 = Vec2::new(12.0, 7.0);

#[derive(Clone, Debug, Default)]
pub(super) struct Parameters {
    ink: Vec<(usize, usize, SyntaxKind)>,
    active: Option<(usize, usize)>,
    doc: crate::MarkdownDoc,
    /// The card, as last painted.
    painted: Cell<Rect>,
    /// The parts of the label that share a row, and the room they were found for.
    rows: RefCell<(f32, Vec<(usize, usize)>)>,
}

impl Parameters {
    pub(super) fn of(help: &SignatureHelp) -> Self {
        let highlighter = Highlighter::for_extension(&help.language);
        let line = highlighter.map(|code| code.highlight_line(&help.label, &LineState::default()));
        let ink = line.map_or(Vec::new(), |line| {
            line.spans
                .iter()
                .map(|span| (span.start, span.end(), span.kind))
                .collect()
        });
        let active = help.active_parameter.and_then(|at| help.parameters.get(at));
        let active = active.filter(|text| !text.is_empty()).and_then(|text| {
            // The name of the function can have the name of the parameter in it.
            let from = help.label.find('(').unwrap_or(0);
            let at = from + help.label[from..].find(text.as_str())?;
            Some((at, at + text.len()))
        });
        let doc = help.documentation.as_deref().map(crate::MarkdownDoc::parse);
        Self {
            ink,
            active,
            doc: doc.unwrap_or_default(),
            painted: Cell::default(),
            rows: RefCell::default(),
        }
    }

    /// Breaks the label behind commas where it is wider than the room for it.
    fn lay_out(&self, label: &str, font: &Font, room: f32) {
        let mut rows = self.rows.borrow_mut();
        if rows.0 == room {
            return;
        }
        rows.0 = room;
        rows.1.clear();
        let (mut from, mut fits) = (0, 0);
        let ends = label
            .match_indices(", ")
            .map(|(at, _)| at + 2)
            .chain([label.len()]);
        for end in ends {
            if fits > from && font.measure(label[from..end].trim_end(), TEXT).x > room {
                rows.1.push((from, fits));
                from = fits;
            }
            fits = end;
        }
        rows.1.push((from, label.len()));
    }
}

/// The byte behind the bracket that is still open at the end of `before`.
fn open_bracket(before: &str) -> Option<usize> {
    let mut closed = 0;
    before.bytes().enumerate().rev().find_map(|(at, byte)| {
        match byte {
            b')' => closed += 1,
            b'(' if closed == 0 => return Some(at + 1),
            b'(' => closed -= 1,
            _ => {}
        }
        None
    })
}

impl EditorServices {
    /// Where the call begins whose parameters are up, so that they stay there while it is written. The caret's
    /// own place when it began on another line.
    fn call_starts_at(&self, font: &Font, doc: &TextDocument, at: EditorLayout, x: f32) -> f32 {
        let caret = doc.caret();
        let line = line_slice(doc, caret.line);
        let before = line.get(..caret.column).unwrap_or("");
        match open_bracket(before) {
            // A line this long is shown wrapped or far to the side, where nothing is worth its measuring.
            Some(bracket) if caret.column < 2_000 => {
                let place = |column| self.x_with_inlays(font, at, caret.line, line, column, 0, 0.0);
                // With the list up `x` is where the word begins that it completes.
                let from = self.completion_start(doc).unwrap_or(caret).column;
                x - (place(from) - place(bracket))
            }
            _ => x,
        }
    }

    /// Where the parameters are, or can be before they were painted, while the list is up. Over the text only the
    /// whole height they can have counts, since they may grow with the next frame.
    pub(crate) fn signature_room(&self, text: Rect, list: Rect) -> Option<Rect> {
        self.signature_help.as_ref()?;
        let top = (list.y - TALLEST_DOC - 160.0).max(text.y);
        let over = Rect::new(text.x, top, text.width, (list.y - top).max(0.0));
        let painted = self.parameters.painted.get();
        Some(if painted.is_empty() {
            over
        } else {
            over.union(painted)
        })
    }

    pub(super) fn paint_signature(
        &self,
        ctx: &mut Paint<'_>,
        doc: &TextDocument,
        layout: EditorLayout,
        anchor: Vec2,
        container: Rect,
        list: Option<Rect>,
    ) {
        let Some(help) = &self.signature_help else {
            return;
        };
        let anchor = Vec2::new(
            self.call_starts_at(ctx.font, doc, layout, anchor.x),
            anchor.y,
        );
        let line_h = layout.line_height;
        let (font, theme, small) = (ctx.font, ctx.theme, Font::ui());
        let known = &self.parameters;
        let most = (WIDEST.min(container.width - 16.0) - 2.0 * PAD.x).max(120.0);
        known.lay_out(&help.label, font, most);
        let rows = known.rows.borrow();
        let row_h = font.line_height(TEXT).max(18.0);
        let widest = rows
            .1
            .iter()
            .map(|&(from, to)| font.measure(&help.label[from..to], TEXT).x);
        let has_doc = !known.doc.blocks.is_empty();
        let least = if has_doc { most.min(320.0) } else { 0.0 };
        let width = widest.fold(least, f32::max).min(most);
        let doc_h = if has_doc {
            known
                .doc
                .measure_card(width, &small, font, theme)
                .min(TALLEST_DOC)
                + 6.0
        } else {
            0.0
        };
        let size = Vec2::new(width, rows.1.len() as f32 * row_h + doc_h) + 2.0 * PAD;
        // Over the line, so that it covers nothing of what comes next. Under it where there is no room.
        let top = anchor.y - line_h;
        // A list that is over the line itself is between the two.
        let top = list.map_or(top, |list| top.min(list.y));
        let over = top - size.y - 3.0;
        let y = if over >= container.y + 4.0 {
            over
        } else if list.is_some_and(|list| list.y >= anchor.y) {
            // Both would have to be under it, and what can be taken comes first.
            return;
        } else {
            anchor.y + 3.0
        };
        let x = (anchor.x - PAD.x)
            .min(container.right() - size.x - 6.0)
            .max(container.x + 6.0);
        let card = Rect::new(x, y, size.x, size.y);
        known.painted.set(card);
        let c = &mut *ctx.canvas;
        c.shadow(card, 8.0, 18.0, Color::BLACK.with_alpha(0.32));
        c.rounded_rect(card, 8.0, theme.elevated);
        c.stroke_rect(card, 8.0, 1.0, theme.border);
        for (row, &(from, to)) in rows.1.iter().enumerate() {
            let at = Vec2::new(x + PAD.x, y + PAD.y + row as f32 * row_h);
            let text = &help.label[from..to];
            let place = |byte: usize| at + Vec2::new(font.offset_of(text, byte - from, TEXT), 0.0);
            let active = known
                .active
                .map(|(start, end)| (start.max(from), end.min(to)));
            let active = active.filter(|(start, end)| start < end);
            if let Some((start, end)) = active {
                let wide = font.measure(&help.label[start..end], TEXT).x;
                let back = Rect::new(place(start).x - 2.0, at.y - 1.0, wide + 4.0, row_h - 1.0);
                c.rounded_rect(back, 4.0, theme.accent.with_alpha(0.24));
            }
            // Every letter once, a second one over it would look bold.
            let mut done = from;
            for &(start, end, kind) in known.ink.iter().chain([&(to, to, SyntaxKind::Name)]) {
                let (start, end) = (start.clamp(done, to), end.clamp(done, to));
                c.text(
                    font,
                    &help.label[done..start],
                    place(done),
                    TEXT,
                    theme.text,
                );
                let ink = match active {
                    Some((from, to)) if from <= start && end <= to => theme.accent_text(),
                    _ if kind == SyntaxKind::Name => theme.text,
                    _ => syntax_color(theme, kind),
                };
                c.text(font, &help.label[start..end], place(start), TEXT, ink);
                done = end;
            }
        }
        if has_doc {
            let top = y + PAD.y + rows.1.len() as f32 * row_h + 6.0;
            let page = Rect::new(x + PAD.x, top, width, doc_h - 6.0);
            c.clipped(page, |c| known.doc.paint_card(c, page, &small, font, theme));
        }
    }

    /// Whether the message of the line may stand under the caret. It stays away from a line while it is
    /// written, as it covers the next ones and what it says is mostly that the line isn't finished.
    pub(super) fn tells_what_is_wrong(&self, version: u64, line: usize) -> bool {
        let (seen, writing) = self.written.get();
        let changed = seen.is_some_and(|seen| seen != version);
        let writing = if changed {
            Some(line)
        } else {
            writing.filter(|&at| at == line)
        };
        self.written.set((Some(version), writing));
        writing.is_none()
    }

    /// Before the lines are painted: whether the caret's line may say what is wrong with it.
    pub(crate) fn starts_to_tell(&self, version: u64, line: usize) -> bool {
        self.told.set(None);
        self.tells_what_is_wrong(version, line)
    }

    /// The message of `line` stands whole after its text, so it doesn't come under the caret too.
    pub(crate) fn told_in_line(&self, line: usize) {
        self.told.set(Some(line));
    }

    /// The line of the caret when its message stands whole after the text, as last painted.
    #[must_use]
    pub fn told_line(&self) -> Option<usize> {
        self.told.get()
    }

    /// The worst that is wrong from `line` on, its errors and warnings.
    pub(crate) fn problem_of(&self, line: usize) -> Option<(DiagnosticSeverity, &str)> {
        let here = self.diagnostics.iter().filter(|d| {
            d.range.start.line == line
                && matches!(
                    d.severity,
                    DiagnosticSeverity::Error | DiagnosticSeverity::Warning
                )
        });
        here.min_by_key(|d| d.severity != DiagnosticSeverity::Error)
            .map(|d| (d.severity, d.message.as_str()))
    }
}

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_syntax::{
    BracketScope, FoldKind, FoldRange, Language, SemanticIndex, SemanticOverlay, SemanticSpan,
    SyntaxKind, SyntaxModifiers, SyntaxSpan,
};
use horizon_text::{TextDocument, TextPosition};

use crate::Theme;
use crate::editor_services::{EditorServices, SemanticTokenKind};

/// Whitespace visualization mode matching C# `CodeEditor.Whitespace`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WhitespaceMode {
    #[default]
    None,
    Selection,
    Boundary,
    All,
}

/// Interactive CodeLens entry rendered either above or inline after a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeLensItem {
    pub line: usize,
    pub title: String,
    pub above: bool,
    pub command: String,
}

#[derive(Clone, Debug)]
pub(crate) struct LensHitRect {
    pub(crate) index: usize,
    pub(crate) rect: Rect,
}

pub(crate) const MINIMAP_WIDTH: f32 = 72.0;
pub(crate) const MINIMAP_MIN_EDITOR_WIDTH: f32 = 480.0;
/// Maximum vertical pitch (px/line) in the minimap so short files never stretch vertically.
pub(crate) const MINIMAP_MAX_PITCH: f32 = 3.0;

#[inline]
pub(crate) fn minimap_pitch(rect_height: f32, row_count: usize) -> f32 {
    let rows = row_count.max(1) as f32;
    (rect_height / rows).min(MINIMAP_MAX_PITCH).max(0.0)
}

pub(crate) fn minimap_rect(bounds: Rect, enabled: bool) -> Option<Rect> {
    if !enabled || bounds.width < MINIMAP_MIN_EDITOR_WIDTH || bounds.height < 48.0 {
        return None;
    }
    Some(Rect::new(
        bounds.right() - MINIMAP_WIDTH - 8.0,
        bounds.y + 4.0,
        MINIMAP_WIDTH,
        (bounds.height - 8.0).max(24.0),
    ))
}

/// Returns the minimap rect when enabled and the editor is wide/tall enough.
/// Short files stay stacked from the top at `<= MINIMAP_MAX_PITCH` so error markers stay visible.
pub(crate) fn minimap_rect_for_content(
    bounds: Rect,
    enabled: bool,
    _content_h: f32,
) -> Option<Rect> {
    minimap_rect(bounds, enabled)
}

pub(crate) fn map_semantic_kind(kind: SemanticTokenKind) -> SyntaxKind {
    match kind {
        SemanticTokenKind::Keyword => SyntaxKind::Keyword,
        SemanticTokenKind::Type => SyntaxKind::Type,
        SemanticTokenKind::Function => SyntaxKind::Method,
        SemanticTokenKind::Variable => SyntaxKind::Local,
        SemanticTokenKind::Property => SyntaxKind::Property,
        SemanticTokenKind::Number => SyntaxKind::Number,
        SemanticTokenKind::String => SyntaxKind::Text,
        SemanticTokenKind::Comment => SyntaxKind::Comment,
        SemanticTokenKind::Operator => SyntaxKind::Operator,
        SemanticTokenKind::Namespace => SyntaxKind::Type,
        SemanticTokenKind::Parameter => SyntaxKind::Parameter,
        SemanticTokenKind::Macro => SyntaxKind::Directive,
        SemanticTokenKind::Entity => SyntaxKind::Class,
        SemanticTokenKind::Component => SyntaxKind::Struct,
        SemanticTokenKind::Prefab => SyntaxKind::Enum,
        SemanticTokenKind::Event => SyntaxKind::Interface,
        SemanticTokenKind::Asset => SyntaxKind::Reference,
        SemanticTokenKind::Unit => SyntaxKind::Constant,
        SemanticTokenKind::WorldScope => SyntaxKind::Builtin,
        SemanticTokenKind::ExportedProperty => SyntaxKind::Declaration,
        SemanticTokenKind::EffectCall => SyntaxKind::Call,
        SemanticTokenKind::ReadonlyVariable => SyntaxKind::NamedConstant,
    }
}

pub(super) type RichSemanticSpans =
    std::collections::HashMap<usize, Vec<(SemanticSpan, SemanticTokenKind)>>;

/// The colour alone tells them apart. Letters slanted after they were drawn look torn.
pub(super) fn rich_semantic_ink(
    kind: SemanticTokenKind,
    ink: &crate::theme::syntax::SyntaxInk<'_>,
) -> Option<Color> {
    use SemanticTokenKind::*;
    let color = |kind| ink.color(kind);
    Some(match kind {
        Entity => color(SyntaxKind::Type),
        Component => color(SyntaxKind::Type).lerp(color(SyntaxKind::Property), 0.48),
        Prefab => color(SyntaxKind::Call),
        Event => color(SyntaxKind::Directive),
        Asset => color(SyntaxKind::Reference),
        Unit => color(SyntaxKind::Constant),
        WorldScope => color(SyntaxKind::Builtin),
        ExportedProperty => color(SyntaxKind::Declaration),
        EffectCall => color(SyntaxKind::Call).lerp(color(SyntaxKind::Constant), 0.45),
        ReadonlyVariable => color(SyntaxKind::Name).lerp(color(SyntaxKind::Constant), 0.45),
        _ => return None,
    })
}

fn symbol_token(kind: SemanticTokenKind) -> bool {
    !matches!(
        kind,
        SemanticTokenKind::Number
            | SemanticTokenKind::String
            | SemanticTokenKind::Comment
            | SemanticTokenKind::Operator
    )
}

fn splits_word(text: &str, at: usize) -> bool {
    let word = |c: char| c == '_' || c.is_alphanumeric();
    text[..at].chars().next_back().is_some_and(word) && text[at..].chars().next().is_some_and(word)
}

pub(super) fn sync_semantic_index(
    index: &mut SemanticIndex,
    rich: &mut RichSemanticSpans,
    doc: &TextDocument,
    services: &EditorServices,
) {
    rich.clear();
    if services
        .semantic_document_version
        .is_some_and(|version| version != doc.version())
        || services.semantic_tokens().is_empty()
    {
        index.clear();
        return;
    }
    let line_count = doc.line_count();
    let mut spans = Vec::with_capacity(services.semantic_tokens().len());
    for token in services.semantic_tokens() {
        let start = token.range.start;
        let end = token.range.end;
        if start >= end || end.line >= line_count {
            continue;
        }
        let kind = map_semantic_kind(token.kind);
        for line in start.line..=end.line {
            let text = doc.line_at(line);
            let from = if line == start.line { start.column } else { 0 };
            let to = if line == end.line {
                end.column
            } else {
                text.len()
            };
            if to <= from
                || !text.is_char_boundary(from)
                || !text.is_char_boundary(to)
                || (symbol_token(token.kind) && (splits_word(text, from) || splits_word(text, to)))
            {
                continue;
            }
            let mut span = SemanticSpan::new(line, from, to - from, kind);
            if token.kind == SemanticTokenKind::ReadonlyVariable {
                span = span.with_modifiers(SyntaxModifiers::READONLY);
            }
            spans.push(span);
            if matches!(
                token.kind,
                SemanticTokenKind::Entity
                    | SemanticTokenKind::Component
                    | SemanticTokenKind::Prefab
                    | SemanticTokenKind::Event
                    | SemanticTokenKind::Asset
                    | SemanticTokenKind::Unit
                    | SemanticTokenKind::WorldScope
                    | SemanticTokenKind::ExportedProperty
                    | SemanticTokenKind::EffectCall
                    | SemanticTokenKind::ReadonlyVariable
            ) {
                rich.entry(line).or_default().push((span, token.kind));
            }
        }
    }
    for line in rich.values_mut() {
        line.sort_by_key(|(span, _)| span.start);
    }
    index.set_spans(line_count, &spans, |line| doc.line_at(line));
}

/// Takes the colours along with the edits since `version`, which they were made for. The word that is
/// typed has the one of the language until the server says what it is.
pub(super) fn follow_edits(
    index: &mut SemanticIndex,
    rich: &mut RichSemanticSpans,
    doc: &TextDocument,
    version: u64,
) {
    if index.line_count() == 0 {
        return;
    }
    let Some(edit) = doc.lines_changed_since(version, index.line_count()) else {
        index.clear();
        rich.clear();
        return;
    };
    let (start, old_end, new_end) = (edit.start_line, edit.old_end_line, edit.new_end_line);
    let kept = index.follow(start, old_end, new_end, |line| doc.line_at(line));
    if rich.is_empty() {
        return;
    }
    let mut old: Vec<_> = (start..=old_end).map(|line| rich.remove(&line)).collect();
    if old_end != new_end {
        *rich = rich
            .drain()
            .map(|(line, spans)| {
                let line = if line > old_end {
                    line + new_end - old_end
                } else {
                    line
                };
                (line, spans)
            })
            .collect();
    }
    for piece in kept {
        let Some(spans) = &mut old[piece.old_line - start] else {
            continue;
        };
        let text = doc.line_at(piece.line);
        for &(span, kind) in spans.iter() {
            if let Some(start) = piece.new_start(span.start, span.length, text) {
                let span = SemanticSpan {
                    line: piece.line,
                    start,
                    ..span
                };
                rich.entry(piece.line).or_default().push((span, kind));
            }
        }
    }
}

pub(crate) fn merged_line_spans(
    base: &[SyntaxSpan],
    semantic: &SemanticIndex,
    line: usize,
    line_text: &str,
    out: &mut Vec<SyntaxSpan>,
) {
    let over = semantic.line_spans(line, line_text);
    if over.is_empty() {
        out.clear();
        out.extend_from_slice(base);
    } else {
        SemanticOverlay::overlay(base, over, out);
    }
}

pub(crate) fn paint_todo_highlights(
    canvas: &mut Canvas,
    line_text: &str,
    row_start: usize,
    row_end: usize,
    spans: &[SyntaxSpan],
    row: &super::shaped::Row,
    row_y: f32,
    row_h: f32,
    theme: &Theme,
) {
    const TAGS: [(&str, u8); 6] = [
        ("FIXME", 2),
        ("BUG", 2),
        ("XXX", 2),
        ("TODO", 1),
        ("HACK", 1),
        ("NOTE", 0),
    ];

    for sp in spans {
        if sp.kind != SyntaxKind::Comment {
            continue;
        }
        let cs = sp.start.max(row_start).min(row_end);
        let ce = sp.end().min(row_end);
        if ce <= cs {
            continue;
        }
        let slice = &line_text[cs..ce];
        for (tag, severity) in TAGS {
            let mut offset = 0usize;
            while let Some(rel) = slice[offset..].find(tag) {
                let s = cs + offset + rel;
                let e = s + tag.len();
                let left_ok = s == 0
                    || !line_text[..s]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_');
                let right_ok = e >= line_text.len()
                    || !line_text[e..]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_');
                if left_ok && right_ok {
                    for (x0, width) in row.boxes(s, e) {
                        let color = match severity {
                            2 => theme.danger,
                            1 => theme.warning(),
                            _ => theme.info(),
                        };
                        let rect =
                            Rect::new(x0, row_y + 1.0, width.max(4.0), (row_h - 2.0).max(2.0));
                        canvas.rounded_rect(rect, 2.0, color.with_alpha(0.20));
                        canvas.line(
                            Vec2::new(rect.x, rect.bottom()),
                            Vec2::new(rect.right(), rect.bottom()),
                            1.0,
                            color.with_alpha(0.85),
                        );
                    }
                }
                offset += rel + tag.len();
            }
        }
    }
}

/// How many bytes to each side of the caret are looked through for the brackets that are marked as it moves. Without an
/// end a log of 100 MB without a bracket is read whole with every key. A command that goes to a bracket has none.
pub(crate) const BRACKETS_SEEN: usize = 256 * 1024;

/// Looks a column up in the spans, so ask only about a byte that is a bracket.
pub(super) fn is_non_code_span_at(spans: &[SyntaxSpan], col: usize) -> bool {
    if spans.is_empty() {
        return false;
    }
    let idx = spans.partition_point(|s| s.start <= col);
    if idx == 0 {
        return false;
    }
    let sp = spans[idx - 1];
    col >= sp.start
        && col < sp.end()
        && matches!(
            sp.kind,
            SyntaxKind::Comment | SyntaxKind::Text | SyntaxKind::Escape
        )
}

fn matching_pair_for(b: u8) -> Option<(u8, bool)> {
    match b {
        b'(' => Some((b')', true)),
        b'[' => Some((b']', true)),
        b'{' => Some((b'}', true)),
        b')' => Some((b'(', false)),
        b']' => Some((b'[', false)),
        b'}' => Some((b'{', false)),
        _ => None,
    }
}

/// Scans `doc.lines()` directly using syntax spans (comment/string-aware) without whole-document joining or 512 KiB caps.
pub(crate) fn compute_bracket_pair<'a>(
    doc: &TextDocument,
    span_at: impl Fn(usize) -> &'a [SyntaxSpan],
    reach: usize,
) -> Option<(TextPosition, TextPosition)> {
    let caret = doc.caret();
    if caret.line >= doc.line_count() {
        return None;
    }
    let lt = doc.line_at(caret.line);
    let col = caret.column.min(lt.len());
    let spans = span_at(caret.line);
    let target_col = if col > 0
        && matching_pair_for(lt.as_bytes()[col - 1]).is_some()
        && !is_non_code_span_at(spans, col - 1)
    {
        col - 1
    } else if col < lt.len()
        && matching_pair_for(lt.as_bytes()[col]).is_some()
        && !is_non_code_span_at(spans, col)
    {
        col
    } else {
        return None;
    };

    let open = lt.as_bytes()[target_col];
    let (target, forward) = matching_pair_for(open)?;
    let line_count = doc.line_count();
    let mut depth = 0isize;
    let mut left = reach;

    if forward {
        for l in caret.line..line_count {
            let line = doc.line_at(l);
            left = left.checked_sub(line.len() + 1)?;
            let sp = span_at(l);
            let start = if l == caret.line { target_col } else { 0 };
            let bytes = line.as_bytes();
            for c in start..bytes.len() {
                if (bytes[c] != open && bytes[c] != target) || is_non_code_span_at(sp, c) {
                    continue;
                }
                if bytes[c] == open {
                    depth += 1;
                } else if bytes[c] == target {
                    depth -= 1;
                    if depth == 0 {
                        return Some((
                            TextPosition::new(caret.line, target_col),
                            TextPosition::new(l, c),
                        ));
                    }
                }
            }
        }
    } else {
        for l in (0..=caret.line).rev() {
            let line = doc.line_at(l);
            left = left.checked_sub(line.len() + 1)?;
            let sp = span_at(l);
            let bytes = line.as_bytes();
            let end_incl = if l == caret.line {
                target_col
            } else {
                bytes.len().saturating_sub(1)
            };
            if bytes.is_empty() {
                continue;
            }
            for c in (0..=end_incl.min(bytes.len() - 1)).rev() {
                if (bytes[c] != open && bytes[c] != target) || is_non_code_span_at(sp, c) {
                    continue;
                }
                if bytes[c] == open {
                    depth += 1;
                } else if bytes[c] == target {
                    depth -= 1;
                    if depth == 0 {
                        return Some((
                            TextPosition::new(caret.line, target_col),
                            TextPosition::new(l, c),
                        ));
                    }
                }
            }
        }
    }
    None
}

/// Computes the nearest enclosing bracket scope across arbitrary document lengths directly on `doc.lines()`.
pub(crate) fn compute_bracket_scope<'a>(
    doc: &TextDocument,
    span_at: impl Fn(usize) -> &'a [SyntaxSpan],
    reach: usize,
) -> Option<BracketScope> {
    let caret = doc.caret();
    let line_count = doc.line_count();
    if caret.line >= line_count {
        return None;
    }

    // Walk backward from caret to find the innermost unmatched opening bracket.
    let mut stack: Vec<u8> = Vec::new();
    let mut open_found: Option<(usize, usize, char, u8)> = None;
    let mut left = reach;
    'back: for l in (0..=caret.line).rev() {
        let line = doc.line_at(l);
        left = left.checked_sub(line.len() + 1)?;
        let sp = span_at(l);
        let bytes = line.as_bytes();
        let end = if l == caret.line {
            caret.column.min(bytes.len())
        } else {
            bytes.len()
        };
        for c in (0..end).rev() {
            if !matches!(bytes[c], b'(' | b')' | b'[' | b']' | b'{' | b'}')
                || is_non_code_span_at(sp, c)
            {
                continue;
            }
            match bytes[c] {
                b')' | b']' | b'}' => stack.push(bytes[c]),
                b'(' | b'[' | b'{' => {
                    let expected_close = match bytes[c] {
                        b'(' => b')',
                        b'[' => b']',
                        _ => b'}',
                    };
                    if stack.last().copied() == Some(expected_close) {
                        stack.pop();
                    } else if stack.is_empty() {
                        open_found = Some((l, c, bytes[c] as char, expected_close));
                        break 'back;
                    }
                }
                _ => {}
            }
        }
    }

    let (open_line, open_col, open_char, target_close) = open_found?;
    let mut depth = 0isize;
    left = reach;
    for l in open_line..line_count {
        let line = doc.line_at(l);
        left = left.checked_sub(line.len() + 1)?;
        let sp = span_at(l);
        let bytes = line.as_bytes();
        let start = if l == open_line { open_col } else { 0 };
        for c in start..bytes.len() {
            if (bytes[c] != open_char as u8 && bytes[c] != target_close)
                || is_non_code_span_at(sp, c)
            {
                continue;
            }
            if bytes[c] == open_char as u8 {
                depth += 1;
            } else if bytes[c] == target_close {
                depth -= 1;
                if depth == 0 {
                    if l > open_line {
                        return Some(BracketScope {
                            open_line,
                            open_col,
                            close_line: l,
                            close_col: c,
                            depth: 0,
                            open_char,
                        });
                    }
                    return None;
                }
            }
        }
    }
    None
}

/// What a line does to the folds: the closing braces that no opening one of the line answers,
/// then the opening ones left open at its end. Braces in strings and comments don't count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FoldLine {
    closes: u32,
    opens: u32,
    comment: bool,
}

impl FoldLine {
    pub(crate) fn read(line: &str, spans: &[SyntaxSpan]) -> Self {
        let mut read = Self {
            comment: spans.first().is_some_and(|s| {
                let trimmed = line.trim();
                s.kind == SyntaxKind::Comment
                    && !trimmed.is_empty()
                    && s.start <= line.len() - trimmed.len()
                    && s.end() >= line.len()
            }),
            ..Self::default()
        };
        // Most lines have none, and counting them all is quicker than looking at one after the other.
        let braces = |&byte: &u8| matches!(byte, b'{' | b'}');
        if line
            .bytes()
            .map(|byte| usize::from(braces(&byte)))
            .sum::<usize>()
            == 0
        {
            return read;
        }
        for (column, &byte) in line.as_bytes().iter().enumerate() {
            if !matches!(byte, b'{' | b'}') || is_non_code_span_at(spans, column) {
                continue;
            }
            if byte == b'{' {
                read.opens += 1;
            } else if read.opens > 0 {
                read.opens -= 1;
            } else {
                read.closes += 1;
            }
        }
        read
    }
}

/// The folds of a text whose lines were read with [`FoldLine::read`], without any limit on its length.
pub(crate) fn fold_ranges_of(
    doc: &TextDocument,
    lines: &[FoldLine],
    language: Language,
) -> Vec<FoldRange> {
    let mut ranges = Vec::new();
    let n = lines.len();
    let mut brace_stack: Vec<usize> = Vec::new();
    let mut comment_start: Option<usize> = None;

    for (l, line) in lines.iter().enumerate() {
        // Consecutive comment blocks fold when >= 2 lines.
        match (comment_start, line.comment) {
            (None, true) => comment_start = Some(l),
            (Some(cs), false) => {
                if l.saturating_sub(1) > cs {
                    ranges.push(FoldRange {
                        start: cs,
                        end: l - 1,
                        kind: FoldKind::Comment,
                    });
                }
                comment_start = None;
            }
            _ => {}
        }
        for _ in 0..line.closes {
            if let Some(start) = brace_stack.pop() {
                ranges.push(FoldRange {
                    start,
                    end: l,
                    kind: FoldKind::Braces,
                });
            }
        }
        brace_stack.extend(std::iter::repeat_n(l, line.opens as usize));
    }
    if let Some(cs) = comment_start {
        if n > cs + 1 {
            ranges.push(FoldRange {
                start: cs,
                end: n - 1,
                kind: FoldKind::Comment,
            });
        }
    }

    // Indent-based fallback for indentation languages when braces did not emit folds.
    if matches!(
        language,
        Language::Python | Language::Toml | Language::Markdown
    ) && ranges.is_empty()
    {
        for l in 0..n {
            let t = doc.line_at(l);
            if t.trim().is_empty() {
                continue;
            }
            let base = t.chars().take_while(|c| *c == ' ' || *c == '\t').count();
            let mut end = l;
            for j in (l + 1)..n {
                let lj = doc.line_at(j);
                if lj.trim().is_empty() {
                    continue;
                }
                let ind = lj.chars().take_while(|c| *c == ' ' || *c == '\t').count();
                if ind <= base {
                    break;
                }
                end = j;
            }
            if end > l {
                ranges.push(FoldRange {
                    start: l,
                    end,
                    kind: FoldKind::Braces,
                });
            }
        }
    }

    ranges.sort_by_key(|f| (f.start, f.end));
    ranges.dedup_by_key(|f| (f.start, f.end));
    ranges
}

pub(crate) fn paint_bracket_match(
    canvas: &mut Canvas,
    line: usize,
    row_start: usize,
    row_end: usize,
    pair: (TextPosition, TextPosition),
    row: &super::shaped::Row,
    row_y: f32,
    row_h: f32,
    theme: &Theme,
) {
    for p in [pair.0, pair.1] {
        if p.line != line || p.column < row_start || p.column >= row_end {
            continue;
        }
        let (x0, width) = row.cluster_box(p.column);
        let rect = Rect::new(x0, row_y + 1.0, width.max(4.0), (row_h - 2.0).max(2.0));
        canvas.fill_rect(rect, theme.accent.with_alpha(0.18));
        canvas.stroke_rect(rect, 1.0, 1.0, theme.accent.with_alpha(0.75));
    }
}

pub(crate) fn paint_indent_guides(
    canvas: &mut Canvas,
    doc: &TextDocument,
    line: usize,
    tab_size: usize,
    space_w: f32,
    row_x: f32,
    row_y: f32,
    row_h: f32,
    min_x: f32,
    max_x: f32,
    scope: Option<BracketScope>,
    theme: &Theme,
) {
    let tab = tab_size.max(1);
    let cols = effective_indent_columns(doc, line, tab);
    let scope_col = scope.and_then(|s| {
        if line >= s.open_line && line <= s.close_line {
            let lt = doc.line_at(s.open_line);
            let lead = visual_indent_cols(lt, tab);
            Some((lead / tab) * tab)
        } else {
            None
        }
    });
    let levels = cols / tab;
    for lvl in 0..levels {
        let col = lvl * tab;
        let x = row_x + col as f32 * space_w;
        if x < min_x || x > max_x {
            continue;
        }
        let is_scope = scope_col == Some(col);
        let color = if is_scope {
            theme.text.with_alpha(0.14)
        } else {
            theme.text.with_alpha(0.06)
        };
        canvas.line(
            Vec2::new(x.floor() + 0.5, row_y),
            Vec2::new(x.floor() + 0.5, row_y + row_h),
            1.0,
            color,
        );
    }
    if let Some(sc) = scope_col {
        if sc >= levels * tab {
            let x = row_x + sc as f32 * space_w;
            if x >= min_x && x <= max_x {
                canvas.line(
                    Vec2::new(x.floor() + 0.5, row_y),
                    Vec2::new(x.floor() + 0.5, row_y + row_h),
                    1.0,
                    theme.text.with_alpha(0.14),
                );
            }
        }
    }
}

pub(crate) fn paint_rulers(
    canvas: &mut Canvas,
    rulers: &[usize],
    space_w: f32,
    text_origin_x: f32,
    scroll_x: f32,
    area: Rect,
    theme: &Theme,
) {
    if rulers.is_empty() {
        return;
    }
    let color = theme.border.with_alpha(0.6);
    for &col in rulers {
        if col == 0 {
            continue;
        }
        let x = text_origin_x - scroll_x + col as f32 * space_w;
        if x >= area.x && x <= area.right() {
            canvas.line(
                Vec2::new(x.floor() + 0.5, area.y),
                Vec2::new(x.floor() + 0.5, area.bottom()),
                1.0,
                color,
            );
        }
    }
}

pub(crate) fn paint_whitespace(
    canvas: &mut Canvas,
    mode: WhitespaceMode,
    doc: &TextDocument,
    line: usize,
    line_text: &str,
    row_start: usize,
    row_end: usize,
    row: &super::shaped::Row,
    row_y: f32,
    row_h: f32,
    theme: &Theme,
) {
    if mode == WhitespaceMode::None || row_end <= row_start {
        return;
    }
    let first_non_ws = line_text
        .char_indices()
        .find(|(_, c)| *c != ' ' && *c != '\t')
        .map(|(i, _)| i)
        .unwrap_or(line_text.len());
    let last_non_ws = line_text
        .char_indices()
        .rev()
        .find(|(_, c)| *c != ' ' && *c != '\t')
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);

    let color = theme.muted.with_alpha(0.45);
    let mid_y = row_y + row_h * 0.5;
    let slice = &line_text[row_start..row_end];
    for (rel, ch) in slice.char_indices() {
        if ch != ' ' && ch != '\t' {
            continue;
        }
        let idx = row_start + rel;
        let show = match mode {
            WhitespaceMode::None => false,
            WhitespaceMode::All => true,
            WhitespaceMode::Boundary => idx < first_non_ws || idx >= last_non_ws,
            WhitespaceMode::Selection => in_any_selection(doc, TextPosition::new(line, idx)),
        };
        if !show {
            continue;
        }
        let (x0, width) = row.cluster_box(idx);
        let w = width.max(4.0);
        if ch == ' ' {
            canvas.fill_rect(Rect::new(x0 + w * 0.5 - 1.0, mid_y - 1.0, 2.0, 2.0), color);
        } else {
            let lx0 = x0 + 2.0;
            let lx1 = (x0 + w - 3.0).max(lx0 + 2.0);
            canvas.line(Vec2::new(lx0, mid_y), Vec2::new(lx1, mid_y), 1.0, color);
            canvas.line(
                Vec2::new(lx1 - 2.5, mid_y - 2.5),
                Vec2::new(lx1, mid_y),
                1.0,
                color,
            );
            canvas.line(
                Vec2::new(lx1 - 2.5, mid_y + 2.5),
                Vec2::new(lx1, mid_y),
                1.0,
                color,
            );
        }
    }
}

pub(crate) fn paint_span_modifiers(
    canvas: &mut Canvas,
    spans: &[SyntaxSpan],
    row_start: usize,
    row_end: usize,
    row: &super::shaped::Row,
    row_y: f32,
    row_h: f32,
    color_fn: impl Fn(SyntaxKind) -> Color,
) {
    for sp in spans {
        if !sp.modifiers.contains(SyntaxModifiers::DEPRECATED)
            && !sp.modifiers.contains(SyntaxModifiers::STATIC)
        {
            continue;
        }
        let s = sp.start.max(row_start).min(row_end);
        let e = sp.end().min(row_end);
        if e <= s {
            continue;
        }
        for (x0, width) in row.boxes(s, e) {
            let x1 = x0 + width;
            let c = color_fn(sp.kind);
            if sp.modifiers.contains(SyntaxModifiers::DEPRECATED) {
                let sy = row_y + row_h * 0.54;
                canvas.line(
                    Vec2::new(x0, sy),
                    Vec2::new(x1, sy),
                    1.0,
                    c.with_alpha(0.75),
                );
            }
            if sp.modifiers.contains(SyntaxModifiers::STATIC) {
                let uy = row_y + row_h - 2.0;
                canvas.line(
                    Vec2::new(x0, uy),
                    Vec2::new(x1, uy),
                    1.0,
                    c.with_alpha(0.65),
                );
            }
        }
    }
}

// Use the same byte ranges as the main editor, only merging sampled lines.
// The index rejects stale text. Do not cache an uncoloured tail by line text.
fn minimap_spans<'a>(
    base: &'a [SyntaxSpan],
    index: &SemanticIndex,
    line: usize,
    text: &str,
    scratch: &'a mut Vec<SyntaxSpan>,
) -> &'a [SyntaxSpan] {
    let semantic = index.line_spans(line, text);
    if semantic.is_empty() {
        return base;
    }
    SemanticOverlay::overlay(base, semantic, scratch);
    scratch.as_slice()
}

#[cfg(test)]
mod minimap_tests {
    use super::*;
    use crate::editor::CodeEditor;
    use crate::editor_services::{SemanticToken, TextRange};

    #[test]
    fn minimap_semantics_split_replace_clear_and_reject_stale_text() {
        let text = r#"target.SetValue("key",123);"#;
        let mut editor = CodeEditor::new(text);
        let mut scratch = Vec::new();
        let mut index = SemanticIndex::default();
        let mut rich = RichSemanticSpans::new();
        let token = |start, end, kind| SemanticToken {
            range: TextRange::new(TextPosition::new(0, start), TextPosition::new(0, end)),
            kind,
        };
        let base = editor.syntax_spans(0).to_vec();
        editor.services_mut().set_semantic_tokens(vec![
            token(0, 6, SemanticTokenKind::Type),
            token(7, 15, SemanticTokenKind::Function),
        ]);
        sync_semantic_index(&mut index, &mut rich, editor.document(), editor.services());
        let cells = minimap_spans(&base, &index, 0, text, &mut scratch);
        assert!(cells.len() >= 4);
        assert!(
            cells
                .iter()
                .any(|s| s.start == 0 && s.kind == SyntaxKind::Type)
        );
        assert!(
            cells
                .iter()
                .any(|s| s.start == 7 && s.kind == SyntaxKind::Method)
        );
        assert_eq!(
            minimap_spans(&base, &index, 0, "changed", &mut scratch),
            &base[..]
        );
        editor
            .services_mut()
            .set_semantic_tokens(vec![token(0, 6, SemanticTokenKind::Property)]);
        sync_semantic_index(&mut index, &mut rich, editor.document(), editor.services());
        assert_eq!(
            minimap_spans(&base, &index, 0, text, &mut scratch)[0].kind,
            SyntaxKind::Property
        );
        editor.services_mut().set_semantic_tokens(Vec::new());
        sync_semantic_index(&mut index, &mut rich, editor.document(), editor.services());
        assert_eq!(
            minimap_spans(&base, &index, 0, text, &mut scratch),
            &base[..]
        );
    }

    #[test]
    fn asynchronous_tokens_cannot_split_a_new_identifier() {
        let mut editor = CodeEditor::new("backgr");
        let requested = editor.document().version();
        let token = SemanticToken {
            range: TextRange::new(TextPosition::new(0, 0), TextPosition::new(0, 6)),
            kind: SemanticTokenKind::ExportedProperty,
        };
        assert!(
            editor
                .services_mut()
                .set_semantic_tokens_for_version(requested, vec![token.clone()])
        );
        // The response was accepted, but the edit happens before the next paint.
        editor.set_text("background");
        editor.ensure_paint_caches();
        assert!(
            editor
                .cache
                .borrow()
                .semantic_index
                .line_spans(0, "background")
                .is_empty()
        );
        assert!(
            !editor
                .services_mut()
                .set_semantic_tokens_for_version(requested, vec![token.clone()])
        );
        // Legacy calls have no async revision, so symbol ranges still cannot cut a word.
        editor.services_mut().set_semantic_tokens(vec![token]);
        editor.ensure_paint_caches();
        assert!(
            editor
                .cache
                .borrow()
                .semantic_index
                .line_spans(0, "background")
                .is_empty()
        );
    }

    /// The words that have a colour of their own, line by line, and whether it is a rich one.
    fn coloured(editor: &CodeEditor) -> Vec<String> {
        editor.ensure_paint_caches();
        let cache = editor.cache.borrow();
        let doc = editor.document();
        (0..doc.line_count())
            .map(|line| {
                let text = doc.line_at(line);
                let spans = cache.semantic_index.line_spans(line, text);
                let words: Vec<_> = spans.iter().map(|s| &text[s.start..s.end()]).collect();
                let rich = cache.rich_semantic_spans.get(&line);
                let rich = rich.into_iter().flatten();
                let rich: Vec<_> = rich.map(|(s, _)| &text[s.start..][..s.length]).collect();
                assert_eq!(words, rich, "line {line}");
                words.join(" ")
            })
            .collect()
    }

    #[test]
    fn colours_go_along_with_what_is_typed() {
        let text = "let hero = this.health;\n\nhurt(hero, \u{e9}tat);\nlast(hero)";
        let mut editor = CodeEditor::new(text);
        let mut tokens = Vec::new();
        for (line, text) in text.lines().enumerate() {
            for word in ["hero", "health", "hurt", "\u{e9}tat", "last"] {
                for (at, _) in text.match_indices(word) {
                    let place = |column| TextPosition::new(line, column);
                    tokens.push(SemanticToken {
                        range: TextRange::new(place(at), place(at + word.len())),
                        kind: SemanticTokenKind::ExportedProperty,
                    });
                }
            }
        }
        tokens.sort_by_key(|token| token.range.start);
        editor.services_mut().set_semantic_tokens(tokens);
        let all = ["hero health", "", "hurt hero \u{e9}tat", "last hero"];
        assert_eq!(coloured(&editor), all);

        // In front of the words, and between them.
        let at = |line, column| TextPosition::new(line, column);
        let mut change = |start, end, text: &str| {
            let edit = horizon_text::TextEdit {
                start,
                end,
                text: text.into(),
            };
            editor.document_mut().apply_text_edit(&edit);
            coloured(&editor)
        };
        assert_eq!(change(at(0, 0), at(0, 0), "    "), all);
        assert_eq!(change(at(2, 5), at(2, 5), "1, "), all);
        // The word that is typed has none, and the others keep theirs.
        assert_eq!(change(at(0, 26), at(0, 26), "y")[0], "hero");
        assert_eq!(change(at(3, 2), at(3, 2), "x")[3], "hero");
        // New lines above, within and below.
        let now = change(at(0, 0), at(0, 0), "one\ntwo\n");
        assert_eq!(now, ["", "", "hero", "", "hurt hero \u{e9}tat", "hero"]);
        let now = change(at(4, 13), at(4, 13), "\n    ");
        assert_eq!(now, ["", "", "hero", "", "hurt hero", "\u{e9}tat", "hero"]);
        // Lines that go, and two changes before the next frame.
        let edits = [
            (at(0, 0), at(2, 0), ""),
            (at(4, 0), at(4, 0), "  "),
            (at(4, 0), at(4, 1), ""),
        ];
        for (n, (start, end, text)) in edits.into_iter().enumerate() {
            let text = text.into();
            let edit = horizon_text::TextEdit { start, end, text };
            editor.document_mut().apply_text_edit(&edit);
            if n != 1 {
                let now = ["hero", "", "hurt hero", "\u{e9}tat", "hero"];
                assert_eq!(coloured(&editor), now);
            }
        }
        editor.document_mut().undo();
        assert_eq!(coloured(&editor)[4], "hero");
        // Another text has nothing of it.
        editor.set_text("hero");
        assert_eq!(coloured(&editor), [""]);
    }

    #[test]
    fn rich_semantic_kinds_have_distinct_theme_styles() {
        use SemanticTokenKind::*;
        let kinds = [
            Entity,
            Component,
            Prefab,
            Event,
            Asset,
            Unit,
            WorldScope,
            ExportedProperty,
            EffectCall,
            ReadonlyVariable,
        ];
        for theme in [Theme::dark(), Theme::light()] {
            let ink = theme.syntax_ink(theme.field());
            let styles: Vec<_> = kinds
                .iter()
                .map(|kind| rich_semantic_ink(*kind, &ink).unwrap())
                .collect();
            for (i, style) in styles.iter().enumerate() {
                assert!(!styles[..i].contains(style));
            }
        }
        let mut editor = CodeEditor::new("unit");
        editor
            .services_mut()
            .set_semantic_tokens(vec![SemanticToken {
                range: TextRange::new(TextPosition::new(0, 0), TextPosition::new(0, 4)),
                kind: ReadonlyVariable,
            }]);
        editor.ensure_paint_caches();
        let cache = editor.cache.borrow();
        assert_eq!(cache.rich_semantic_spans[&0][0].1, ReadonlyVariable);
        assert!(
            cache.semantic_index.line_spans(0, "unit")[0]
                .modifiers
                .contains(SyntaxModifiers::READONLY)
        );
    }

    #[test]
    fn minimap_identical_lines_keep_distinct_multiline_context() {
        let mut editor = CodeEditor::new("/*\nlet a = 1;\n*/\nlet a = 1;");
        editor.set_textmate_highlighter(None);
        let mut scratch = Vec::new();
        let index = SemanticIndex::default();
        let first = minimap_spans(
            editor.syntax_spans(1),
            &index,
            1,
            "let a = 1;",
            &mut scratch,
        );
        assert_eq!(first[0].kind, SyntaxKind::Comment);
        let second = minimap_spans(
            editor.syntax_spans(3),
            &index,
            3,
            "let a = 1;",
            &mut scratch,
        );
        assert!(second.iter().any(|s| s.kind == SyntaxKind::Keyword));
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct MinimapBar {
    pub(crate) rel_x: f32,
    pub(crate) rel_y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) color: Color,
    pub(crate) key: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MinimapCacheKey {
    pub(crate) lines_read: usize,
    pub(crate) doc_version: u64,
    pub(crate) semantic_version: u64,
    pub(crate) layout_hash: u64,
    pub(crate) width_bits: u32,
    pub(crate) height_bits: u32,
    pub(crate) row_count: usize,
    pub(crate) surface_bits: [u32; 4],
    pub(crate) muted_bits: [u32; 4],
    pub(crate) is_dark: bool,
}

pub(crate) fn rebuild_minimap_bars<'a>(
    rect: Rect,
    doc: &TextDocument,
    source_rows: &[usize],
    row_count: usize,
    span_at: impl Fn(usize) -> &'a [SyntaxSpan],
    semantic_index: &SemanticIndex,
    scratch: &mut Vec<SyntaxSpan>,
    theme: &Theme,
    out_bars: &mut Vec<MinimapBar>,
) {
    out_bars.clear();
    let cell_key = |line: usize, byte: usize| (1u64 << 63) | ((line as u64) << 32) | byte as u64;
    let ink = theme.syntax_ink(theme.surface);
    let line_count = doc.line_count().max(1);
    let pitch = minimap_pitch(rect.height, row_count);
    let rows_f = row_count.max(1) as f32;
    let map_h = (rows_f * pitch).min(rect.height);
    let max_visible = ((map_h / 2.0).floor() as usize).max(1);
    let step = ((line_count as f32) / (max_visible as f32)).max(1.0);
    let row_px = (pitch - 1.0).clamp(1.0, 2.0);
    let inner_x = 4.0f32;
    let inner_w = (rect.width - 8.0).max(8.0);
    let scale_x = inner_w / 100.0;

    let mut idx = 0.0f32;
    while (idx as usize) < line_count {
        let line = idx as usize;
        let row = source_rows.get(line).copied().unwrap_or(line);
        if row == usize::MAX {
            idx += step;
            continue;
        }
        let rel_y = row as f32 * pitch;
        let lt = doc.line_at(line);
        if !lt.is_empty() {
            let spans = minimap_spans(span_at(line), semantic_index, line, lt, scratch);
            if !spans.is_empty() {
                for sp in spans.iter().take_while(|s| s.start < 100) {
                    let s = sp.start.min(lt.len());
                    let e = sp.end().min(lt.len());
                    if e <= s {
                        continue;
                    }
                    if lt.get(s..e).is_none_or(|text| text.trim().is_empty()) {
                        continue;
                    }
                    let rel_x = inner_x + (s.min(100) as f32) * scale_x;
                    let bw = ((e.min(100) - s.min(100)) as f32 * scale_x).max(2.0);
                    out_bars.push(MinimapBar {
                        rel_x,
                        rel_y,
                        width: bw.min((rect.width - rel_x).max(0.0)),
                        height: row_px.min(2.0),
                        color: ink.color(sp.kind).with_alpha(0.55),
                        key: cell_key(line, s),
                    });
                }
            } else {
                let len = lt.trim_end().len().min(100);
                if len > 0 {
                    out_bars.push(MinimapBar {
                        rel_x: inner_x,
                        rel_y,
                        width: (len as f32 * scale_x).min((rect.width - inner_x).max(0.0)),
                        height: row_px.min(2.0),
                        color: theme.muted.with_alpha(0.35),
                        key: cell_key(line, 0),
                    });
                }
            }
        }
        idx += step;
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_minimap(
    canvas: &mut Canvas,
    rect: Rect,
    doc: &TextDocument,
    source_rows: &[usize],
    bars: &[MinimapBar],
    row_count: usize,
    scroll_y: f32,
    content_h: f32,
    viewport_h: f32,
    find_matches: &[(TextPosition, TextPosition)],
    diagnostics: &[crate::editor_services::DiagnosticDecoration],
    changed: &std::collections::HashMap<usize, super::LineChangeKind>,
    deleted: &std::collections::HashSet<usize>,
    theme: &Theme,
) {
    // Main text uses line/start-byte pairs. Reserve a separate channel
    // for the map so equal-sized syntax cells keep their own identities.
    let cell_key = |line: usize, byte: usize| (1u64 << 63) | ((line as u64) << 32) | byte as u64;
    // Quiet transparent minimap: omit heavy background slab and left divider border.
    let line_count = doc.line_count().max(1);
    let pitch = minimap_pitch(rect.height, row_count);
    let map_h = (row_count.max(1) as f32 * pitch).min(rect.height);
    let y_for = |line: usize| {
        let row = source_rows.get(line).copied().unwrap_or(line);
        (row != usize::MAX).then(|| rect.y + row as f32 * pitch)
    };

    canvas.clipped(rect, |c| {
        for bar in bars {
            c.with_quad_key(bar.key, |c| {
                c.fill_rect(
                    Rect::new(rect.x + bar.rel_x, rect.y + bar.rel_y, bar.width, bar.height),
                    bar.color,
                )
            });
        }

        // What changed since the version the lines are measured against, a bar down the left
        // edge in the gutter's colours and a wedge where lines were taken out.
        if !changed.is_empty() || !deleted.is_empty() {
            let row = pitch.max(1.0);
            for (&line, &kind) in changed {
                let Some(top) = y_for(line) else { continue };
                let colour = match kind {
                    super::LineChangeKind::Added => theme.success,
                    super::LineChangeKind::Removed => theme.danger,
                    _ => theme.warning(),
                };
                c.fill_rect(Rect::new(rect.x + 1.0, top, 2.0, row), colour);
            }
            for &line in deleted {
                let Some(top) = y_for(line.min(line_count - 1)) else {
                    continue;
                };
                let at = if line >= line_count { top + row } else { top };
                c.fill_rect(Rect::new(rect.x + 1.0, at - 0.5, 4.0, 1.0), theme.danger);
            }
        }

        // Diagnostic markers: bright red horizontal bar for errors, amber for warnings.
        if !diagnostics.is_empty() {
            let mut warn_lines = std::collections::HashSet::new();
            let mut err_lines = std::collections::HashSet::new();
            for diag in diagnostics {
                let line = diag.range.start.line.min(line_count - 1);
                match diag.severity {
                    horizon_tooling::DiagnosticSeverity::Error => {
                        err_lines.insert(line);
                    }
                    horizon_tooling::DiagnosticSeverity::Warning => {
                        warn_lines.insert(line);
                    }
                    _ => {}
                }
            }
            for line in warn_lines {
                if err_lines.contains(&line) {
                    continue;
                }
                if let Some(dy) = y_for(line) {
                    c.fill_rect(
                        Rect::new(rect.x + 2.0, dy, (rect.width - 4.0).max(4.0), 2.0),
                        theme.warning().with_alpha(0.85),
                    );
                }
            }
            for line in err_lines {
                if let Some(dy) = y_for(line) {
                    c.fill_rect(
                        Rect::new(rect.x + 2.0, dy, (rect.width - 4.0).max(4.0), 2.0),
                        theme.danger.with_alpha(0.92),
                    );
                }
            }
        }

        // Stride find match ticks evenly so large match sets stay legible in O(viewport rows) work.
        let match_stride = (find_matches.len() / 200).max(1);
        for &(ms, _) in find_matches.iter().step_by(match_stride) {
            let Some(my) = y_for(ms.line) else {
                continue;
            };
            c.with_quad_key(cell_key(ms.line, ms.column) ^ (1u64 << 62), |c| {
                c.fill_rect(
                    Rect::new(rect.right() - 6.0, my, 4.0, 2.0),
                    theme.warning().with_alpha(0.9),
                )
            });
        }

        let caret_line = doc.caret().line.min(line_count - 1);
        if let Some(cy) = y_for(caret_line) {
            c.fill_rect(
                Rect::new(rect.x + 1.0, cy, rect.width - 2.0, 1.0),
                theme.accent.with_alpha(0.7),
            );
        }
        let total_h = content_h.max(viewport_h).max(1.0);
        let slider_top = rect.y + (scroll_y / total_h).clamp(0.0, 1.0) * map_h;
        let slider_h = ((viewport_h / total_h).clamp(0.04, 1.0) * map_h).max(12.0).min(map_h.max(12.0));
        let max_slider_top = (rect.y + map_h - slider_h).max(rect.y);
        let slider = Rect::new(
            rect.x,
            slider_top.min(max_slider_top),
            rect.width,
            slider_h.min(rect.height),
        );
        // Quiet rounded viewport slab in the text's own colour so underlying code stays legible.
        let slab = Rect::new(
            slider.x + 2.0,
            slider.y,
            (slider.width - 4.0).max(4.0),
            slider.height,
        );
        c.rounded_rect(slab, 3.0, theme.text.with_alpha(0.06));
    });
}

pub(crate) fn paint_lenses_for_line(
    canvas: &mut Canvas,
    font: &Font,
    theme: &Theme,
    lenses: &[CodeLensItem],
    line: usize,
    above: bool,
    start_x: f32,
    y: f32,
    row_h: f32,
    hovered_lens: Option<usize>,
    out_hits: &mut Vec<LensHitRect>,
) {
    let mut x = start_x;
    let px = (row_h / 1.5 * 0.85).round().clamp(10.0, 14.0);
    let ty = y + (row_h - font.line_height(px)) * 0.5;
    let mut any = false;
    for (idx, lens) in lenses.iter().enumerate() {
        if lens.line != line || lens.above != above {
            continue;
        }
        if any {
            canvas.text(font, "|", Vec2::new(x, ty), px, theme.muted.with_alpha(0.5));
            x += font.measure("|", px).x + 6.0;
        }
        let w = font.measure(&lens.title, px).x;
        let hovered = hovered_lens == Some(idx);
        let color = if hovered {
            theme.accent
        } else {
            theme.muted.with_alpha(0.85)
        };
        canvas.text(font, &lens.title, Vec2::new(x, ty), px, color);
        if hovered {
            canvas.line(
                Vec2::new(x, ty + font.line_height(px) - 1.0),
                Vec2::new(x + w, ty + font.line_height(px) - 1.0),
                1.0,
                color,
            );
        }
        out_hits.push(LensHitRect {
            index: idx,
            rect: Rect::new(x - 2.0, y, w + 4.0, row_h),
        });
        x += w + 8.0;
        any = true;
    }
}

fn visual_indent_cols(line: &str, tab_size: usize) -> usize {
    let mut cols = 0usize;
    for b in line.bytes() {
        match b {
            b' ' => cols += 1,
            b'\t' => cols += tab_size - (cols % tab_size),
            _ => break,
        }
    }
    cols
}

fn effective_indent_columns(doc: &TextDocument, line: usize, tab_size: usize) -> usize {
    let lt = doc.line_at(line);
    if !lt.trim().is_empty() {
        return visual_indent_cols(lt, tab_size);
    }
    let mut above = 0usize;
    for i in (0..line).rev().take(16) {
        let l = doc.line_at(i);
        if !l.trim().is_empty() {
            above = visual_indent_cols(l, tab_size);
            break;
        }
    }
    let mut below = 0usize;
    for i in (line + 1)..doc.line_count().min(line + 17) {
        let l = doc.line_at(i);
        if !l.trim().is_empty() {
            below = visual_indent_cols(l, tab_size);
            break;
        }
    }
    above.max(below)
}

fn in_any_selection(doc: &TextDocument, pos: TextPosition) -> bool {
    if doc.has_selection() && pos >= doc.selection_start() && pos < doc.selection_end() {
        return true;
    }
    for sel in doc.extra_carets() {
        if !sel.is_empty() && pos >= sel.start() && pos < sel.end() {
            return true;
        }
    }
    false
}

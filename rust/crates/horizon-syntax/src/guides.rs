use crate::{Language, SyntaxSpan, bracket_pairs};

/// Enclosing multiline bracket scope around the caret (`UIBracketScope` in C# `CodeEditor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BracketScope {
    pub open_line: usize,
    pub open_col: usize,
    pub close_line: usize,
    pub close_col: usize,
    pub depth: usize,
    pub open_char: char,
}

/// Vertical indentation guide descriptor on a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndentGuide {
    pub line: usize,
    pub column: usize,
    pub depth: usize,
}

/// Returns `true` when the sequence of bracket tokens (`{ } [ ] ( )`) on an edited line
/// matches the previous coloring's bracket tokens (`CodeEditor.SameBracketsOnLine`).
#[must_use]
pub fn same_brackets_on_line(
    old_line: &str,
    old_spans: &[SyntaxSpan],
    new_line: &str,
    new_spans: &[SyntaxSpan],
) -> bool {
    let old_iter = old_spans
        .iter()
        .filter(|s| s.kind.is_bracket())
        .filter_map(|s| {
            old_line
                .get(s.start..s.end())
                .and_then(|sub| sub.chars().next())
        });
    let new_iter = new_spans
        .iter()
        .filter(|s| s.kind.is_bracket())
        .filter_map(|s| {
            new_line
                .get(s.start..s.end())
                .and_then(|sub| sub.chars().next())
        });
    old_iter.eq(new_iter)
}

/// Finds the smallest enclosing multiline bracket pair around `(line, byte_col)`.
#[must_use]
pub fn enclosing_bracket_scope(
    source: &str,
    line: usize,
    byte_col: usize,
    _language: Language,
) -> Option<BracketScope> {
    let mut line_starts = Vec::new();
    line_starts.push(0usize);
    for (idx, b) in source.bytes().enumerate() {
        if b == b'\n' {
            line_starts.push(idx + 1);
        }
    }

    let line_idx = line.min(line_starts.len().saturating_sub(1));
    let line_start = line_starts[line_idx];
    let line_end = line_starts
        .get(line_idx + 1)
        .map(|s| s.saturating_sub(1))
        .unwrap_or(source.len());
    let mut offset = (line_start + byte_col).min(line_end);
    while offset > line_start && !source.is_char_boundary(offset) {
        offset -= 1;
    }

    let pairs = bracket_pairs(source);
    let mut best: Option<(usize, usize)> = None;
    let mut depth = 0usize;

    for &(open, close) in &pairs {
        if open <= offset && offset <= close {
            depth += 1;
            let open_pos = offset_to_line_col(&line_starts, open);
            let close_pos = offset_to_line_col(&line_starts, close);
            if close_pos.0 > open_pos.0 {
                match best {
                    None => best = Some((open, close)),
                    Some((bo, bc)) if (close - open) < (bc - bo) => best = Some((open, close)),
                    _ => {}
                }
            }
        }
    }

    let (open, close) = best?;
    let (open_line, open_col) = offset_to_line_col(&line_starts, open);
    let (close_line, close_col) = offset_to_line_col(&line_starts, close);
    let open_char = source.get(open..)?.chars().next()?;
    Some(BracketScope {
        open_line,
        open_col,
        close_line,
        close_col,
        depth: depth.saturating_sub(1),
        open_char,
    })
}

/// Computes visual vertical indent guide columns across `lines` (`tab_width` >= 1).
#[must_use]
pub fn indent_guides(lines: &[&str], tab_width: usize) -> Vec<IndentGuide> {
    let tab_w = tab_width.max(1);
    let mut levels = Vec::with_capacity(lines.len());
    for &line in lines {
        if line.trim().is_empty() {
            levels.push(None);
        } else {
            let mut cols = 0usize;
            for ch in line.chars() {
                if ch == ' ' {
                    cols += 1;
                } else if ch == '\t' {
                    cols += tab_w - (cols % tab_w);
                } else {
                    break;
                }
            }
            levels.push(Some(cols / tab_w));
        }
    }

    // Propagate indent levels through blank lines using the minimum of neighboring non-blank lines.
    for i in 0..levels.len() {
        if levels[i].is_some() {
            continue;
        }
        let prev = (0..i).rev().find_map(|j| levels[j]).unwrap_or(0);
        let next = ((i + 1)..levels.len()).find_map(|j| levels[j]).unwrap_or(0);
        levels[i] = Some(prev.min(next));
    }

    let mut guides = Vec::new();
    for (line, lvl) in levels.into_iter().enumerate() {
        let count = lvl.unwrap_or(0);
        for d in 0..count {
            guides.push(IndentGuide {
                line,
                column: d * tab_w,
                depth: d,
            });
        }
    }
    guides
}

fn offset_to_line_col(line_starts: &[usize], offset: usize) -> (usize, usize) {
    let line = match line_starts.binary_search(&offset) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1),
    };
    (line, offset.saturating_sub(line_starts[line]))
}

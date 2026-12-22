//! Programming ligatures in a terminal's rows: the part of `TerminalLigatures` of the C# terminal that says where they
//! are, over the font's own shaping (`Font::layout_at_caret` and [`FontFeatures`]) in place of C#'s OpenType table.
//!
//! A row of cells is shaped as the text it holds, a run of plain one column characters. A ligature (the `=>` of
//! Cascadia Code, the `->` of Fira Code or Inter) takes the same columns as the characters it replaces, so nothing about the grid
//! moves. The one under the cursor is cut back into its characters so the cursor and what is typed can be seen.

use std::ops::Range;

use horizon_graphics::{Font, TextOptions};

/// A ligature of a row: where it starts, in columns, and how many columns it covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LigatureRun {
    pub start: usize,
    pub length: usize,
}

/// Where the ligatures of a row of cells are.
pub struct TerminalLigatures;

impl TerminalLigatures {
    /// The ligatures of a row's character cells, one `char` to a column, with any under `cursor` cut back into its
    /// characters (when `split_at_cursor`). Nothing for a row with ligatures off or fewer than two cells.
    #[must_use]
    pub fn shape_row(
        cells: &str,
        cursor: Option<usize>,
        enabled: bool,
        split_at_cursor: bool,
        font: &Font,
        px: f32,
    ) -> Vec<LigatureRun> {
        let mut out = Vec::new();
        Self::shape_row_into(cells, cursor, enabled, split_at_cursor, font, px, &mut out);
        out
    }

    /// [`shape_row`](Self::shape_row) into a list that is cleared first, so a caller that shapes every row of a frame
    /// allocates it once.
    pub fn shape_row_into(
        cells: &str,
        cursor: Option<usize>,
        enabled: bool,
        split_at_cursor: bool,
        font: &Font,
        px: f32,
        out: &mut Vec<LigatureRun>,
    ) {
        out.clear();
        if !enabled || cells.chars().nth(1).is_none() {
            return;
        }
        let font = Self::font_for(font, true);
        let caret = cursor
            .filter(|_| split_at_cursor)
            .map(|c| byte_of(cells, c));
        let layout = font.layout_at_caret(cells, px, &TextOptions::default(), caret);
        let mut done = 0;
        for cluster in &layout.clusters {
            if !cluster.ligature || cluster.joined.start < done {
                continue;
            }
            done = cluster.joined.end;
            out.push(run_of(cells, &cluster.joined));
        }
    }

    /// The font with ligatures on or off, the same font when it already is, a font of its own (and with its own cache of
    /// shaped text, so keep it) when not.
    #[must_use]
    pub fn font_for(font: &Font, ligatures: bool) -> Font {
        // What the font was given for the rest (kerning, free tags, discretionary ligatures asked for) stays
        let mut features = font.features().clone();
        features.ligatures = ligatures;
        features.contextual = ligatures;
        if !ligatures {
            features.discretionary = false;
        }
        font.with_features(features)
    }

    /// The byte of a text a cursor at a column is on, for a layout that cuts the ligature there.
    #[must_use]
    pub fn cursor_byte(cells: &str, column: usize) -> usize {
        byte_of(cells, column)
    }
}

/// The byte a column of a row of one column characters starts at, the end of the text past it.
fn byte_of(text: &str, column: usize) -> usize {
    text.char_indices()
        .nth(column)
        .map_or(text.len(), |(byte, _)| byte)
}

/// The columns a range of bytes is.
fn run_of(text: &str, joined: &Range<usize>) -> LigatureRun {
    let start = text[..joined.start].chars().count();
    let length = text[joined.start..joined.end].chars().count();
    LigatureRun { start, length }
}

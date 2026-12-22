//! A grid whose columns and rows have sizes of their own: fixed, as big as what is in them, or sharing what is left.

use crate::{Item, place_in_cell, slot_size};
use glam::Vec2;
use horizon_core::Rect;

/// How many tracks a [`Tracks`] can give a size of their own. Tracks after them are all [`Tracks::rest`].
pub const MAX_EXPLICIT_TRACKS: usize = 8;

/// The size of one column or row of a [`Layout::Tracks`](crate::Layout::Tracks) grid.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Track {
    /// As big as the biggest cell in it.
    #[default]
    Auto,
    /// This many logical pixels.
    Fixed(f32),
    /// A share, by weight, of what the fixed and automatic tracks leave. It is never smaller than its cells need.
    Fill(f32),
}

impl Track {
    /// A [`Track::Fill`] of weight one.
    pub const FILL: Self = Self::Fill(1.0);
}

/// The columns or the rows of a [`Layout::Tracks`](crate::Layout::Tracks) grid.
///
/// The first [`MAX_EXPLICIT_TRACKS`] tracks can each have a size of their own, the ones after them (and any row
/// the list doesn't reach) take [`Tracks::rest`]. For the columns, [`Tracks::count`] says how many there are; the
/// number of rows is however many it takes to hold the children.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tracks {
    count: u16,
    explicit: u8,
    items: [Track; MAX_EXPLICIT_TRACKS],
    rest: Track,
}

impl Default for Tracks {
    fn default() -> Self {
        Self::repeat(1, Track::Auto)
    }
}

impl Tracks {
    /// Tracks that all have the same size.
    pub fn repeat(count: usize, track: Track) -> Self {
        Self {
            count: count.clamp(1, usize::from(u16::MAX)) as u16,
            explicit: 0,
            items: [Track::Auto; MAX_EXPLICIT_TRACKS],
            rest: track,
        }
    }

    /// One track after another with the sizes given. The count is how many were given; the ones past
    /// [`MAX_EXPLICIT_TRACKS`] take the size of the last.
    pub fn new(tracks: &[Track]) -> Self {
        let mut out = Self::repeat(
            tracks.len().max(1),
            tracks.last().copied().unwrap_or_default(),
        );
        for (slot, track) in out.items.iter_mut().zip(tracks) {
            *slot = *track;
        }
        out.explicit = tracks.len().min(MAX_EXPLICIT_TRACKS) as u8;
        out
    }

    /// The size of the tracks that have none of their own.
    pub fn with_rest(mut self, rest: Track) -> Self {
        self.rest = rest;
        self
    }

    /// How many tracks there are (for the columns; the rows are as many as the children need).
    pub fn with_count(mut self, count: usize) -> Self {
        self.count = count.clamp(1, usize::from(u16::MAX)) as u16;
        self
    }

    /// How many tracks there are.
    pub fn count(&self) -> usize {
        usize::from(self.count)
    }

    /// The size of the tracks without a size of their own.
    pub fn rest(&self) -> Track {
        self.rest
    }

    /// The size of a track.
    pub fn get(&self, index: usize) -> Track {
        if index < usize::from(self.explicit) {
            self.items[index]
        } else {
            self.rest
        }
    }
}

/// The widths of the columns and the heights of the rows the children need.
struct Naturals {
    columns: Vec<f32>,
    rows: Vec<f32>,
    /// Slots of the visible children, in the order they fill cells.
    cells: usize,
}

fn naturals(columns: usize, children: &[Item]) -> Naturals {
    let cells = children.iter().filter(|child| child.visible).count();
    let row_count = cells.div_ceil(columns);
    let mut out = Naturals {
        columns: vec![0.0; columns],
        rows: vec![0.0; row_count],
        cells,
    };
    for (index, child) in children.iter().filter(|child| child.visible).enumerate() {
        let size = slot_size(child);
        let column = index % columns;
        let row = index / columns;
        out.columns[column] = out.columns[column].max(size.x);
        out.rows[row] = out.rows[row].max(size.y);
    }
    out
}

/// The sizes the tracks take: fixed ones their own, automatic ones what their cells need, and fill ones their
/// weighted part of what is left over, the room round them in `spacing` and `available`.
fn resolve(tracks: &Tracks, natural: &[f32], available: f32, spacing: f32) -> Vec<f32> {
    let count = natural.len();
    if count == 0 {
        return Vec::new();
    }
    let gaps = spacing * (count - 1) as f32;
    let mut sizes = vec![0.0f32; count];
    let mut open: Vec<usize> = Vec::new();
    let mut fixed_total = 0.0f32;
    for index in 0..count {
        match tracks.get(index) {
            Track::Auto => sizes[index] = natural[index],
            Track::Fixed(px) => sizes[index] = if px.is_finite() { px.max(0.0) } else { 0.0 },
            Track::Fill(weight) => {
                sizes[index] = natural[index];
                if weight.is_finite() && weight > 0.0 {
                    open.push(index);
                    continue;
                }
            }
        }
        fixed_total += sizes[index];
    }
    // Fill tracks that can't have their share without being smaller than their cells keep what their cells need
    // and the rest share what that leaves.
    let mut held = 0.0f32;
    let weight_of = |index: usize| match tracks.get(index) {
        Track::Fill(weight) => weight,
        _ => 0.0,
    };
    loop {
        let total: f32 = open.iter().map(|&i| weight_of(i)).sum();
        if open.is_empty() || total <= 0.0 {
            break;
        }
        let pool = available - gaps - fixed_total - held;
        let too_small = open
            .iter()
            .position(|&i| pool * weight_of(i) / total < natural[i]);
        match too_small {
            Some(at) => {
                held += natural[open[at]];
                open.remove(at);
            }
            None => {
                for &i in &open {
                    sizes[i] = pool * weight_of(i) / total;
                }
                break;
            }
        }
    }
    sizes
}

fn extent(sizes: &[f32], spacing: f32) -> f32 {
    sizes.iter().sum::<f32>() + spacing * sizes.len().saturating_sub(1) as f32
}

fn sizes_for_measure(tracks: &Tracks, natural: &[f32]) -> Vec<f32> {
    natural
        .iter()
        .enumerate()
        .map(|(index, &size)| match tracks.get(index) {
            Track::Fixed(px) if px.is_finite() => px.max(0.0),
            Track::Fixed(_) => 0.0,
            _ => size,
        })
        .collect()
}

/// The size the grid needs: fixed tracks their own size, every other track what its cells need.
pub(crate) fn measure(columns: &Tracks, rows: &Tracks, spacing: Vec2, children: &[Item]) -> Vec2 {
    let spacing = spacing.max(Vec2::ZERO);
    let wide = columns.count().max(1);
    let natural = naturals(wide, children);
    if natural.cells == 0 {
        return Vec2::ZERO;
    }
    let widths = sizes_for_measure(columns, &natural.columns);
    let heights = sizes_for_measure(rows, &natural.rows);
    Vec2::new(extent(&widths, spacing.x), extent(&heights, spacing.y))
}

/// Places the children in their cells, row by row.
pub(crate) fn arrange(
    columns: &Tracks,
    rows: &Tracks,
    spacing: Vec2,
    content: Rect,
    children: &[Item],
) -> Vec<Rect> {
    let spacing = spacing.max(Vec2::ZERO);
    let wide = columns.count().max(1);
    let natural = naturals(wide, children);
    let widths = resolve(columns, &natural.columns, content.width.max(0.0), spacing.x);
    let heights = resolve(rows, &natural.rows, content.height.max(0.0), spacing.y);

    let mut lefts = Vec::with_capacity(widths.len());
    let mut at = content.x;
    for width in &widths {
        lefts.push(at);
        at += width + spacing.x;
    }
    let mut tops = Vec::with_capacity(heights.len());
    let mut at = content.y;
    for height in &heights {
        tops.push(at);
        at += height + spacing.y;
    }

    let mut out = vec![Rect::ZERO; children.len()];
    let mut index = 0usize;
    for (slot, child) in out.iter_mut().zip(children) {
        if !child.visible {
            continue;
        }
        let column = index % wide;
        let row = index / wide;
        index += 1;
        let cell = Rect::new(lefts[column], tops[row], widths[column], heights[row]);
        *slot = place_in_cell(child, cell);
    }
    out
}

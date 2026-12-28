//! An image with the frames of an animation, and beside it the animation as it plays.

use std::ops::Range;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font, Image};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::accessibility::{AccessNode, Role};
use crate::image_view::{check_colors, paint_checks};
use crate::look::{OFF, line, parts, space, text};
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};

/// How much of the width the playing frame takes at most, and the least that it has.
const PLAYS_SHARE: f32 = 0.24;
const PLAYS: f32 = 48.0;
/// How strongly the frames of the animation are colored, and the one that is shown now.
const IN_CLIP: f32 = OFF * 0.35;
const NOW: f32 = OFF;
/// The most lines of the grid in one direction, and the most frames that are colored.
const MOST: u32 = 512;

/// Which cells of a sheet are the frames, and how they play.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SheetClip {
    /// How many pixels wide and high a frame is.
    pub cell: [u32; 2],
    /// The first frame, counted along the rows of the sheet.
    pub first: u32,
    pub count: u32,
    /// Frames in a second.
    pub speed: f32,
    pub repeats: bool,
}

impl Default for SheetClip {
    fn default() -> Self {
        Self { cell: [1, 1], first: 0, count: 1, speed: 8.0, repeats: true }
    }
}

impl SheetClip {
    /// How many frames are beside and below each other in an image of this size.
    #[must_use]
    pub const fn grid(&self, [wide, high]: [u32; 2]) -> [u32; 2] {
        const fn across(size: u32, cell: u32) -> u32 {
            if cell == 0 || size < cell { 1 } else { size / cell }
        }
        [across(wide, self.cell[0]), across(high, self.cell[1])]
    }

    /// Where a frame begins, in pixels.
    #[must_use]
    pub const fn origin(&self, frame: u32, size: [u32; 2]) -> [u32; 2] {
        let columns = self.grid(size)[0];
        [frame % columns * self.cell[0], frame / columns * self.cell[1]]
    }

    /// Which of its frames is on show after so many seconds.
    fn at(&self, seconds: f32) -> u32 {
        let steps = (seconds * self.speed).max(0.0) as u32;
        if self.repeats { steps % self.count.max(1) } else { steps.min(self.count.saturating_sub(1)) }
    }

    const fn frames(&self) -> Range<u32> {
        self.first..self.first + self.count
    }
}

/// A sprite sheet with its grid. A press on a cell says [`Action::Selected`] with its number, for the first frame, and dragging on from
/// there says [`Action::Command`] with the number of the last one. The arrow keys do the same, with Shift for the last one.
#[derive(Clone, Debug, Default)]
pub struct SpriteSheetView {
    image: Option<Image>,
    clip: SheetClip,
    is_paused: bool,
    /// How long it has played.
    seconds: f32,
    /// What it says without an image.
    empty: String,
    /// The cell that was pressed.
    from: Option<u32>,
}

impl SpriteSheetView {
    pub fn new() -> Self {
        Self::default()
    }

    /// Another animation begins with its first frame.
    pub fn show(&mut self, image: Option<&Image>, clip: SheetClip, is_paused: bool) {
        let is_same = match (&self.image, image) {
            (Some(before), Some(now)) => before.is_same(now),
            (None, None) => true,
            _ => false,
        };
        if !is_same || self.clip != clip {
            (self.image, self.clip, self.seconds) = (image.cloned(), clip, 0.0);
        }
        self.is_paused = is_paused;
    }

    pub fn set_empty(&mut self, says: &str) {
        if self.empty != says {
            says.clone_into(&mut self.empty);
        }
    }

    pub const fn clip(&self) -> SheetClip {
        self.clip
    }

    /// The frame that it shows now, counted from the first one of the animation.
    pub fn frame(&self) -> u32 {
        self.clip.at(self.seconds)
    }

    fn size(&self) -> [u32; 2] {
        self.image.as_ref().map_or([1, 1], |image| [image.width(), image.height()])
    }

    /// Where the animation plays, and where the sheet is.
    fn places(&self, bounds: Rect) -> [Rect; 2] {
        let side = bounds.height.min(bounds.width * PLAYS_SHARE).max(PLAYS);
        let plays = Rect::new(bounds.x, bounds.y, side, side);
        let x = plays.right() + space::STEP;
        let room = Rect::new(x, bounds.y, (bounds.right() - x).max(0.0), bounds.height);
        let size = self.image.as_ref().map_or(Vec2::ONE, Image::size).max(Vec2::ONE);
        let scale = (room.width / size.x).min(room.height / size.y);
        [plays, Rect::from_min_size(room.min(), size * scale)]
    }

    /// The cell at a point, or the nearest one with `reaches`.
    fn cell_at(&self, bounds: Rect, point: Vec2, reaches: bool) -> Option<u32> {
        let [_, sheet] = self.places(bounds);
        self.image.as_ref()?;
        if !reaches && !sheet.contains(point) || sheet.is_empty() {
            return None;
        }
        let size = self.size();
        let [columns, rows] = self.clip.grid(size);
        let at = |from: f32, wide: f32, size: u32, cell: u32, most: u32| {
            let pixel = ((from / wide).clamp(0.0, 1.0) * size as f32) as u32;
            (pixel / cell.max(1)).min(most - 1)
        };
        let column = at(point.x - sheet.x, sheet.width, size[0], self.clip.cell[0], columns);
        let row = at(point.y - sheet.y, sheet.height, size[1], self.clip.cell[1], rows);
        Some(row * columns + column)
    }

    fn paint_sheet(&self, canvas: &mut Canvas, t: &Theme, sheet: Rect, image: &Image) {
        paint_checks(canvas, sheet, sheet, check_colors(t));
        canvas.image(image, sheet, Color::WHITE);
        let size = self.size();
        let scale = sheet.width / size[0].max(1) as f32;
        let cell = Vec2::new(self.clip.cell[0] as f32, self.clip.cell[1] as f32) * scale;
        let now = self.clip.first + self.frame();
        canvas.clipped(sheet, |canvas| {
            for frame in self.clip.frames().take(MOST as usize) {
                let [x, y] = self.clip.origin(frame, size);
                let corner = sheet.min() + Vec2::new(x as f32, y as f32) * scale;
                let ink = t.accent.with_alpha(if frame == now { NOW } else { IN_CLIP });
                canvas.fill_rect(Rect::from_min_size(corner, cell), ink);
            }
            // Of a grid that is finer than this only the lines would be seen.
            if cell.min_element() >= space::TIGHT {
                let [columns, rows] = self.clip.grid(size);
                for column in 1..=columns.min(MOST) {
                    let x = sheet.x + column as f32 * cell.x;
                    canvas.fill_rect(Rect::new(x, sheet.y, line::THIN, sheet.height), t.line());
                }
                for row in 1..=rows.min(MOST) {
                    let y = sheet.y + row as f32 * cell.y;
                    canvas.fill_rect(Rect::new(sheet.x, y, sheet.width, line::THIN), t.line());
                }
            }
        });
        canvas.stroke_rect(sheet, 0.0, line::THIN, t.line());
    }

    fn step(&self, ctx: &mut EventCtx, by: i32, is_last: bool) {
        let [columns, rows] = self.clip.grid(self.size());
        let last = columns * rows - 1;
        if is_last {
            let end = self.clip.frames().end.saturating_sub(1);
            ctx.emit(Action::Command(u64::from(end.saturating_add_signed(by).clamp(self.clip.first, last))));
        } else {
            ctx.emit(Action::Selected(self.clip.first.saturating_add_signed(by).min(last) as usize));
        }
        ctx.consume();
    }
}

impl Widget for SpriteSheetView {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, bounds) = (ctx.theme, ctx.bounds);
        let Some(image) = &self.image else {
            let row = Rect::new(bounds.x, bounds.y, bounds.width, t.rows().list);
            parts::word(ctx.canvas, ctx.font, row, &self.empty, text::NAME, t.quiet());
            return;
        };
        let [plays, sheet] = self.places(bounds);
        paint_checks(ctx.canvas, plays, plays, check_colors(t));
        let [x, y] = self.clip.origin(self.clip.first + self.frame(), self.size());
        let cell = Vec2::new(self.clip.cell[0] as f32, self.clip.cell[1] as f32).max(Vec2::ONE);
        let mut scale = (plays.width / cell.x).min(plays.height / cell.y);
        if scale > 1.0 {
            // The pixels of a small one are all as large as each other.
            scale = scale.floor();
        }
        let place = Rect::from_center_size(plays.center(), cell * scale);
        ctx.canvas.sprite(image, Rect::from_min_size(Vec2::new(x as f32, y as f32), cell), place, Color::WHITE);
        ctx.canvas.stroke_rect(plays, 0.0, line::THIN, t.line());
        self.paint_sheet(ctx.canvas, t, sheet, image);
        if ctx.focus_visible() {
            parts::ring(ctx.canvas, t, sheet, 0.0);
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.is_paused || self.image.is_none() || self.clip.count <= 1 || self.clip.speed <= 0.0 {
            return;
        }
        let before = self.frame();
        self.seconds += dt.max(0.0);
        if self.frame() != before {
            ctx.redraw();
        }
        // One that plays once is through at its last frame.
        if self.clip.repeats || self.frame() + 1 < self.clip.count {
            ctx.redraw_after((1.0 - (self.seconds * self.clip.speed).fract()) / self.clip.speed);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Pointer(pointer) => match pointer.phase {
                Phase::Down if pointer.button == MouseButton::Left => {
                    let Some(cell) = self.cell_at(ctx.bounds, pointer.position, false) else { return };
                    self.from = Some(cell);
                    ctx.focus();
                    ctx.capture();
                    ctx.consume();
                    ctx.emit(Action::Selected(cell as usize));
                }
                Phase::Move => {
                    let Some(from) = self.from else { return };
                    let to = self.cell_at(ctx.bounds, pointer.position, true).filter(|to| *to >= from);
                    if let Some(to) = to.filter(|to| to + 1 != self.clip.frames().end && *to != from) {
                        ctx.emit(Action::Command(u64::from(to)));
                    }
                    ctx.consume();
                }
                Phase::Up | Phase::Cancel if self.from.take().is_some() => {
                    ctx.release();
                    ctx.consume();
                }
                _ => {}
            },
            InputEvent::Key { key, down: true, .. } if ctx.focused && self.image.is_some() => {
                let columns = self.clip.grid(self.size())[0] as i32;
                let is_last = event.modifiers.shift;
                match key {
                    Key::Left => self.step(ctx, -1, is_last),
                    Key::Right => self.step(ctx, 1, is_last),
                    Key::Up => self.step(ctx, -columns, is_last),
                    Key::Down => self.step(ctx, columns, is_last),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        self.image.is_some()
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        self.cell_at(bounds, point, false).map(|_| Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let cell = self.cell_at(bounds, point, false).filter(|_| self.from.is_none())?;
        Some(format!("Frame {cell}\nA press begins the animation here, dragging on goes to its last frame"))
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        self.image.as_ref()?;
        let frames = self.clip.frames();
        let says = format!("Frames {} to {}", frames.start, frames.end.saturating_sub(1));
        Some(AccessNode::new(Role::Image, "Sprite sheet", bounds).describing(says))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: Rect = Rect::new(0.0, 0.0, 800.0, 200.0);

    fn view(clip: SheetClip) -> SpriteSheetView {
        let mut view = SpriteSheetView::new();
        let image = Image::from_rgba(64, 32, vec![255; 64 * 32 * 4], horizon_graphics::Filter::Nearest).expect("an image");
        view.show(Some(&image), clip, false);
        view
    }

    #[test]
    fn the_cell_under_the_pointer_is_found() {
        let view = view(SheetClip { cell: [16, 16], first: 1, count: 3, ..SheetClip::default() });
        assert_eq!(view.clip.grid(view.size()), [4, 2]);
        let [plays, sheet] = view.places(BOUNDS);
        assert!(sheet.x > plays.right() && sheet.right() <= BOUNDS.right() && sheet.bottom() <= BOUNDS.bottom());
        let middle = |column: f32, row: f32| sheet.min() + Vec2::new((column + 0.5) * sheet.width / 4.0, (row + 0.5) * sheet.height / 2.0);
        assert_eq!(view.cell_at(BOUNDS, middle(0.0, 0.0), false), Some(0));
        assert_eq!(view.cell_at(BOUNDS, middle(3.0, 1.0), false), Some(7));
        assert_eq!(view.cell_at(BOUNDS, sheet.max() + Vec2::splat(40.0), false), None);
        assert_eq!(view.cell_at(BOUNDS, sheet.max() + Vec2::splat(40.0), true), Some(7), "a drag that went past the end");
        assert_eq!(view.clip.origin(5, view.size()), [16, 16]);
    }

    #[test]
    fn an_animation_that_plays_once_stays_at_its_last_frame() {
        let clip = SheetClip { count: 4, speed: 10.0, ..SheetClip::default() };
        assert_eq!([0.0, 0.15, 0.39, 0.41, 9.05].map(|at| clip.at(at)), [0, 1, 3, 0, 2]);
        let once = SheetClip { repeats: false, ..clip };
        assert_eq!([0.0, 0.15, 0.39, 0.41, 9.05].map(|at| once.at(at)), [0, 1, 3, 3, 3]);
    }
}

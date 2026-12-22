//! Painting the pictures a program put on the screen with the Kitty graphics protocol or Sixel.
//!
//! The emulator decodes and bounds them (`horizon_terminal::graphics`); the pane turns each into an
//! [`Image`] once, when the store says something changed (never while painting, a PNG is decoded
//! where the output is read), and draws the placements over the cells they cover: those with a
//! negative z index under the text, the rest over it, clipped to the pane. A picture scrolls with
//! the text because its row is a row of the scrollback.

use std::cell::Cell as StdCell;
use std::collections::HashMap;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Filter, Image};
use horizon_terminal::graphics::{GraphicFormat, GraphicImage};

use super::TerminalWidget;

/// What the pane keeps of the pictures it paints.
#[derive(Default)]
pub(super) struct GraphicsView {
    /// The version of the store the images were made from.
    version: u64,
    /// By serial of the stored picture, `None` where it could not be made into an image (a PNG that
    /// is not one), so it is not tried again every frame.
    images: HashMap<u64, Option<Image>>,
    /// The device pixels to a logical one, what the last paint was at.
    scale: StdCell<f32>,
    /// The cell size last told to the source, in pixels.
    told: Option<(f32, f32)>,
}

impl GraphicsView {
    pub(super) fn set_scale(&self, scale: f32) {
        self.scale.set(scale);
    }
}

fn make_image(stored: &GraphicImage) -> Option<Image> {
    match stored.format {
        GraphicFormat::Png => Image::decode(&stored.png, Filter::Linear).ok(),
        GraphicFormat::Rgb24 | GraphicFormat::Rgba32 => Image::from_rgba(
            u32::try_from(stored.width).ok()?,
            u32::try_from(stored.height).ok()?,
            stored.pixels.to_vec(),
            Filter::Linear,
        )
        .ok(),
    }
}

impl TerminalWidget {
    /// Makes the images of the pictures that came, drops those that are gone, and tells the source how
    /// big a cell is so it knows how far a picture pushes the cursor.
    pub(super) fn refresh_graphics(&mut self) {
        let scale = match self.graphics.scale.get() {
            s if s.is_finite() && s > 0.0 => s,
            _ => 1.0,
        };
        let cell = self.cell_size();
        let pixels = (cell.x * scale, cell.y * scale);
        if self.graphics.told != Some(pixels) {
            self.graphics.told = Some(pixels);
            self.source.set_cell_pixels(pixels.0, pixels.1);
        }

        let Some(graphics) = self.source.graphics() else {
            if !self.graphics.images.is_empty() {
                self.graphics.images.clear();
            }
            return;
        };
        let version = graphics.store.version();
        if version == self.graphics.version {
            return;
        }

        let mut live = std::collections::HashSet::new();
        for placement in graphics.store.placements() {
            let Some(stored) = graphics.store.image(placement.image_id) else {
                continue;
            };
            if live.insert(stored.serial) {
                self.graphics
                    .images
                    .entry(stored.serial)
                    .or_insert_with(|| make_image(stored));
            }
        }
        self.graphics.version = version;
        self.graphics
            .images
            .retain(|serial, _| live.contains(serial));
    }

    /// Draws the placements: the ones under the text (`above` false) or over it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_graphics(
        &self,
        canvas: &mut Canvas,
        bounds: Rect,
        origin: Vec2,
        cell: Vec2,
        _offset: usize,
        scale: f32,
        above: bool,
    ) {
        let Some(graphics) = self.source.graphics() else {
            return;
        };
        if graphics.store.placement_count() == 0 {
            return;
        }
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };

        // Under or over the text, and by z index within it, the ones put first first within one, as the placements come.
        // Each z index in turn, so no list of them is made for a frame
        canvas.clipped(bounds, |canvas| {
            let mut level = i32::MIN;
            let mut first = true;
            loop {
                let next = graphics
                    .store
                    .placements()
                    .iter()
                    .filter(|p| (p.z_index >= 0) == above && (first || p.z_index > level))
                    .map(|p| p.z_index)
                    .min();
                let Some(next) = next else {
                    break;
                };
                level = next;
                first = false;
                for placement in graphics
                    .store
                    .placements()
                    .iter()
                    .filter(|p| p.z_index == level)
                {
                    let Some(stored) = graphics.store.image(placement.image_id) else {
                        continue;
                    };
                    let Some(Some(image)) = self.graphics.images.get(&stored.serial) else {
                        continue;
                    };

                    let shown_width = if placement.source_width > 0 {
                        placement.source_width
                    } else {
                        stored.width
                    }
                    .min(stored.width.saturating_sub(placement.source_x))
                    .max(1) as f32;
                    let shown_height = if placement.source_height > 0 {
                        placement.source_height
                    } else {
                        stored.height
                    }
                    .min(stored.height.saturating_sub(placement.source_y))
                    .max(1) as f32;

                    // The size it is drawn at, in logical pixels: as asked in cells, the other side by
                    // the picture's shape when only one was, else the picture's own
                    let (width, height) = match (placement.columns, placement.rows) {
                        (0, 0) => (shown_width / scale, shown_height / scale),
                        (columns, 0) => {
                            let w = columns as f32 * cell.x;
                            (w, w * shown_height / shown_width)
                        }
                        (0, rows) => {
                            let h = rows as f32 * cell.y;
                            (h * shown_width / shown_height, h)
                        }
                        (columns, rows) => (columns as f32 * cell.x, rows as f32 * cell.y),
                    };

                    let whole = i64::try_from(placement.row)
                        .unwrap_or(i64::MAX)
                        .saturating_add(graphics.row_offset);
                    // The row of the view, none for one a folded block hides
                    let Some(view_row) = self.view_row_of(whole) else {
                        continue;
                    };
                    let y = origin.y + view_row as f32 * cell.y + placement.offset_y as f32 / scale;
                    if y > bounds.bottom() || y + height < bounds.y {
                        continue;
                    }
                    let x = origin.x
                        + placement.column as f32 * cell.x
                        + placement.offset_x as f32 / scale;
                    if x > bounds.right() {
                        continue;
                    }

                    // The part shown, in the texels of the image as it was made (a PNG may be a size the
                    // sender did not say)
                    let ratio = Vec2::new(
                        image.width() as f32 / stored.width.max(1) as f32,
                        image.height() as f32 / stored.height.max(1) as f32,
                    );
                    let source = Rect::new(
                        placement.source_x as f32 * ratio.x,
                        placement.source_y as f32 * ratio.y,
                        shown_width * ratio.x,
                        shown_height * ratio.y,
                    );

                    // A picture that goes on over a folded block's rows is cut where they begin, the rest of
                    // the rows shown being what follows them
                    let mut height = height;
                    let mut source = source;
                    if !self.hidden_rows().is_empty() && !self.source.modes().alternate_screen {
                        let room_rows = if whole >= 0 {
                            Some(self.rows_before_fold(whole as usize) as f32)
                        } else {
                            self.hidden_rows()
                                .first()
                                .map(|&(first, _)| (first as i64).saturating_sub(whole) as f32)
                        };
                        if let Some(room_rows) = room_rows {
                            let room = room_rows * cell.y - placement.offset_y as f32 / scale;
                            if room <= 0.0 {
                                continue;
                            }
                            if height > room {
                                source.height *= room / height;
                                height = room;
                            }
                        }
                    }
                    canvas.sprite(image, source, Rect::new(x, y, width, height), Color::WHITE);
                }
            }
        });
    }
}

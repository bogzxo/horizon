use std::cell::RefCell;
use std::cmp::Ordering;

use glam::{Affine2, Vec2};

use crate::core::{Color, Insets, Rect};
use crate::graphics::batch::{BatchItem, BatchTexture, SortMode, SpriteBatch2D};
use crate::graphics::{BlendMode, Canvas, SurfaceFactors};

use super::texture::SpriteTexture;

/// Where a drawable sits in the painter's order, the way the C# `SpriteSortKey` orders it:
/// sorting layer, order in layer, Y, `z_offset`, then the order things were submitted in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SortKey {
    /// Sorting layer. Lower layers draw first, so behind.
    pub layer: i32,
    /// Fine order inside a layer.
    pub order: i32,
    /// Y sort key, already oriented so that a lower key draws first. Zero when Y sorting is off.
    pub y: f32,
    /// The entity's `z_offset`.
    pub z: f32,
}

impl SortKey {
    pub const fn new(layer: i32, order: i32) -> Self {
        Self {
            layer,
            order,
            y: 0.0,
            z: 0.0,
        }
    }

    pub const fn with_y(mut self, y: f32) -> Self {
        self.y = y;
        self
    }

    pub const fn with_z(mut self, z: f32) -> Self {
        self.z = z;
        self
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.layer
            .cmp(&other.layer)
            .then(self.order.cmp(&other.order))
            .then(self.y.total_cmp(&other.y))
            .then(self.z.total_cmp(&other.z))
    }
}

/// A textured rectangle waiting for the queue to flush, with everything it needs to be painted.
pub(crate) struct Quad {
    pub caster: bool,
    pub texture: SpriteTexture,
    pub surface: Option<crate::graphics::Image>,
    pub factors: SurfaceFactors,
    pub emission: f32,
    pub source: Rect,
    pub destination: Rect,
    pub tint: Color,
    pub matrix: Affine2,
    pub blend: BlendMode,
    pub nine_slice: Option<Insets>,
    /// The size of one picture when the destination is tiled with it.
    pub tile: Option<Vec2>,
}

/// Fills `destination` with pictures of `tile` size from its top left corner. The ones that go
/// past the other edges are cut off.
fn paint_tiles(
    canvas: &mut Canvas,
    image: &crate::graphics::Image,
    source: Rect,
    destination: Rect,
    tile: Vec2,
    tint: Color,
) {
    let count = (destination.size() / tile - 1e-3).ceil();
    if !(count.x >= 1.0 && count.y >= 1.0 && count.x * count.y <= MOST_TILES) {
        canvas.sprite(image, source, destination, tint);
        return;
    }
    for y in 0..count.y as u32 {
        for x in 0..count.x as u32 {
            let min = destination.min() + Vec2::new(x as f32, y as f32) * tile;
            let size = tile.min(destination.max() - min);
            let part = Rect::from_min_size(source.min(), source.size() * size / tile);
            canvas.sprite(image, part, Rect::from_min_size(min, size), tint);
        }
    }
}

/// A sprite that would take more is stretched instead.
const MOST_TILES: f32 = 16384.0;

pub(crate) fn paint_quad(
    canvas: &mut Canvas,
    quad: &Quad,
    source: Rect,
    destination: Rect,
    tint: Color,
) {
    canvas.pbr_surface(
        quad.surface.as_ref(),
        quad.factors,
        quad.emission,
        quad.caster,
        |canvas| {
            canvas.blended(quad.blend, |canvas| {
                canvas.transformed(quad.matrix, |canvas| match quad.nine_slice {
                    Some(border) => {
                        canvas.nine_slice(quad.texture.image(), source, destination, border, tint)
                    }
                    None => match quad.tile {
                        Some(tile) => {
                            paint_tiles(canvas, quad.texture.image(), source, destination, tile, tint)
                        }
                        None => canvas.sprite(quad.texture.image(), source, destination, tint),
                    },
                })
            })
        },
    );
}

type Paint = Box<dyn FnOnce(&mut Canvas)>;

enum Item {
    Quad(Quad),
    Paint(Paint),
}

struct Entry {
    key: SortKey,
    item: Item,
}

#[derive(Default)]
struct Inner {
    entries: Vec<Entry>,
    /// The frame time the entries were queued in, so that entries nobody flushed do not pile up.
    stamp: Option<f64>,
    batch: SpriteBatch2D,
    /// The quads of the batch, found again through `BatchItem::order`.
    quads: Vec<Quad>,
}

/// A scene level batcher: the painter's order of everything a [`World`](crate::scene::World)
/// draws, sorted once per frame and handed to [`SpriteBatch2D`] to be merged into texture runs.
///
/// Components submit into it while the world draws, [`flush`](Self::flush) paints. It lives in
/// `world.resources`, see [`enable_sorting`](super::enable_sorting). Without it components
/// paint immediately in tree order.
///
/// Quads that follow each other in the sorted order and share a texture become one run, so
/// sorting does not cost the batching an unsorted draw gets. Text, particles and debug shapes
/// take part in the order as separators between runs.
#[derive(Default)]
pub struct SpriteQueue(RefCell<Inner>);

impl SpriteQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of drawables waiting.
    pub fn len(&self) -> usize {
        self.0.borrow().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.borrow().entries.is_empty()
    }

    /// Drops what is waiting without painting it.
    pub fn clear(&self) {
        let mut inner = self.0.borrow_mut();
        inner.entries.clear();
        inner.stamp = None;
    }

    /// Notes the time of the frame being drawn. Entries queued in an earlier frame that never
    /// got flushed are dropped, so a host that forgets to flush shows stale sprites for
    /// one frame at most and does not grow without bound.
    pub fn begin(&self, time: Option<f64>) {
        let Some(time) = time else {
            return;
        };
        let mut inner = self.0.borrow_mut();
        if inner.stamp != Some(time) {
            inner.entries.clear();
            inner.stamp = Some(time);
        }
    }

    /// Queues arbitrary painting. It runs in sorted order when flushed, in the coordinate
    /// system the canvas has at that moment.
    pub fn submit(&self, key: SortKey, paint: impl FnOnce(&mut Canvas) + 'static) {
        self.0.borrow_mut().entries.push(Entry {
            key,
            item: Item::Paint(Box::new(paint)),
        });
    }

    pub(crate) fn submit_quad(&self, key: SortKey, quad: Quad) {
        self.0.borrow_mut().entries.push(Entry {
            key,
            item: Item::Quad(quad),
        });
    }

    /// Sorts and paints everything queued, and returns how many drawables that was.
    pub fn flush(&self, canvas: &mut Canvas) -> usize {
        let mut inner = self.0.borrow_mut();
        let mut entries = std::mem::take(&mut inner.entries);
        let Inner { batch, quads, .. } = &mut *inner;
        batch.set_controls(crate::graphics::batch::BatchControls {
            sort: SortMode::Deferred,
            ..batch.controls()
        });
        // The sort is stable: what ties on the key keeps the order it was submitted in.
        entries.sort_by(|a, b| a.key.compare(&b.key));
        let count = entries.len();
        for entry in entries.drain(..) {
            match entry.item {
                Item::Quad(quad) => {
                    batch.push(BatchItem {
                        texture: BatchTexture::new(quad.texture.id()),
                        source: quad.source,
                        destination: quad.destination,
                        color: quad.tint,
                        ..BatchItem::default()
                    });
                    quads.push(quad);
                }
                Item::Paint(paint) => {
                    paint_batch(batch, quads, canvas);
                    paint(canvas);
                }
            }
        }
        paint_batch(batch, quads, canvas);
        // Hand the allocation back for the next frame.
        inner.entries = entries;
        count
    }
}

fn paint_batch(batch: &mut SpriteBatch2D, quads: &mut Vec<Quad>, canvas: &mut Canvas) {
    if batch.is_empty() {
        return;
    }
    batch.prepare();
    for run in batch.runs() {
        for item in batch.run_items(run) {
            if let Some(quad) = quads.get(item.order as usize) {
                paint_quad(canvas, quad, item.source, item.destination, item.color);
            }
        }
    }
    batch.clear();
    quads.clear();
}

use glam::{Mat2, Mat3, Vec2};
use horizon_core::{Color, Rect};

/// Snapshot of a 2D sprite transform/color at a simulation tick.
#[derive(Clone, Copy, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SpriteSnapshot {
    pub position: Vec2,
    pub scale: Vec2,
    pub rotation: f32,
    pub color: Color,
    /// When true, interpolation should not bridge from previous snapshot (teleport/spawn/discontinuity).
    pub discontinuity: bool,
}

impl Default for SpriteSnapshot {
    fn default() -> Self {
        Self {
            position: Vec2::ZERO,
            scale: Vec2::ONE,
            rotation: 0.0,
            color: Color::WHITE,
            discontinuity: true,
        }
    }
}

impl SpriteSnapshot {
    pub fn lerp(self, next: Self, t: f32) -> Self {
        if self.discontinuity || next.discontinuity {
            return next;
        }
        let t = t.clamp(0.0, 1.0);
        Self {
            position: self.position.lerp(next.position, t),
            scale: self.scale.lerp(next.scale, t),
            rotation: lerp_angle(self.rotation, next.rotation, t),
            color: lerp_color(self.color, next.color, t),
            discontinuity: false,
        }
    }

    pub fn matrix(&self, pivot: Vec2, size: Vec2) -> Mat3 {
        let pivot_offset = Mat2::from_angle(self.rotation) * (pivot * size * self.scale);
        let translation = self.position - pivot_offset;
        Mat3::from_scale_angle_translation(self.scale * size, self.rotation, translation)
    }
}

fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    let mut delta = b - a;
    while delta > std::f32::consts::PI {
        delta -= std::f32::consts::TAU;
    }
    while delta < -std::f32::consts::PI {
        delta += std::f32::consts::TAU;
    }
    a + delta * t
}

fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatchTexture {
    pub id: u64,
}

impl BatchTexture {
    pub const INVALID: Self = Self { id: 0 };
    pub const fn new(id: u64) -> Self {
        Self { id }
    }
    pub const fn for_page(base_id: u64, page: usize) -> Self {
        let raw = base_id.saturating_add(page as u64);
        Self {
            id: if raw == 0 { 1 } else { raw },
        }
    }
    pub fn is_valid(self) -> bool {
        self.id != 0
    }
}

/// A low-level sprite quad/mesh draw item.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BatchItem {
    pub texture: BatchTexture,
    pub source: Rect,
    pub destination: Rect,
    pub color: Color,
    pub rotation: f32,
    pub pivot: Vec2,
    pub z: f32,
    pub order: u32,
}

impl Default for BatchItem {
    fn default() -> Self {
        Self {
            texture: BatchTexture::INVALID,
            source: Rect::ZERO,
            destination: Rect::ZERO,
            color: Color::WHITE,
            rotation: 0.0,
            pivot: Vec2::ZERO,
            z: 0.0,
            order: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortMode {
    /// Preserve submission order.
    Deferred,
    /// Sort by z then submission order.
    ZOrder,
    /// Sort by texture then z then submission order (better batching).
    Texture,
    /// Sort by z back-to-front (higher z first) for transparency.
    BackToFront,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatchControls {
    pub sort: SortMode,
    /// Merge consecutive items with same texture into runs.
    pub merge_runs: bool,
    /// Maximum quads per emitted run/mesh chunk.
    pub max_quads_per_run: usize,
}

impl Default for BatchControls {
    fn default() -> Self {
        Self {
            sort: SortMode::Deferred,
            merge_runs: true,
            max_quads_per_run: 8192,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BatchRun {
    pub texture: BatchTexture,
    pub start: usize,
    pub count: usize,
}

impl BatchRun {
    pub fn range(&self) -> std::ops::Range<usize> {
        self.start..self.start + self.count
    }

    pub fn items<'a>(&self, sorted: &'a [BatchItem]) -> &'a [BatchItem] {
        let end = self.start.saturating_add(self.count).min(sorted.len());
        let start = self.start.min(end);
        &sorted[start..end]
    }
}

/// Low-level 2D batch. Collects items, sorts/compacts into runs, and exposes
/// deterministic draw order for renderer submission.
#[derive(Clone, Debug, Default)]
pub struct SpriteBatch2D {
    items: Vec<BatchItem>,
    sorted: Vec<BatchItem>,
    runs: Vec<BatchRun>,
    controls: BatchControls,
}

impl SpriteBatch2D {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_controls(controls: BatchControls) -> Self {
        Self {
            controls,
            ..Self::default()
        }
    }

    pub fn controls(&self) -> BatchControls {
        self.controls
    }

    pub fn set_controls(&mut self, controls: BatchControls) {
        self.controls = controls;
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.sorted.clear();
        self.runs.clear();
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn push(&mut self, mut item: BatchItem) {
        item.order = self.items.len() as u32;
        self.items.push(item);
    }

    pub fn push_slice(&mut self, items: &[BatchItem]) {
        self.items.reserve(items.len());
        for &item in items {
            self.push(item);
        }
    }

    pub fn items(&self) -> &[BatchItem] {
        &self.items
    }

    pub fn sorted_items(&self) -> &[BatchItem] {
        &self.sorted
    }

    pub fn runs(&self) -> &[BatchRun] {
        &self.runs
    }

    pub fn run_items(&self, run: &BatchRun) -> &[BatchItem] {
        run.items(&self.sorted)
    }

    /// Builds sorted item list and contiguous runs according to controls.
    pub fn prepare(&mut self) {
        self.sorted.clear();
        self.runs.clear();
        self.sorted.extend_from_slice(&self.items);
        match self.controls.sort {
            SortMode::Deferred => {}
            SortMode::ZOrder => self
                .sorted
                .sort_by(|a, b| a.z.total_cmp(&b.z).then(a.order.cmp(&b.order))),
            SortMode::Texture => self.sorted.sort_by(|a, b| {
                a.texture
                    .id
                    .cmp(&b.texture.id)
                    .then(a.z.total_cmp(&b.z))
                    .then(a.order.cmp(&b.order))
            }),
            SortMode::BackToFront => self
                .sorted
                .sort_by(|a, b| b.z.total_cmp(&a.z).then(a.order.cmp(&b.order))),
        }

        if self.sorted.is_empty() {
            return;
        }
        let max_quads = self.controls.max_quads_per_run.max(1);
        let mut start = 0usize;
        while start < self.sorted.len() {
            let texture = self.sorted[start].texture;
            let mut end = start + 1;
            if self.controls.merge_runs {
                while end < self.sorted.len()
                    && self.sorted[end].texture == texture
                    && (end - start) < max_quads
                {
                    end += 1;
                }
            }
            self.runs.push(BatchRun {
                texture,
                start,
                count: end - start,
            });
            start = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_interpolation_respects_discontinuity() {
        let a = SpriteSnapshot {
            position: Vec2::new(0.0, 0.0),
            scale: Vec2::ONE,
            rotation: 0.0,
            color: Color::WHITE,
            discontinuity: false,
        };
        let b = SpriteSnapshot {
            position: Vec2::new(10.0, 0.0),
            ..a
        };
        assert_eq!(a.lerp(b, 0.5).position.x, 5.0);
        let tele = SpriteSnapshot {
            discontinuity: true,
            ..b
        };
        assert_eq!(a.lerp(tele, 0.5).position.x, 10.0);
    }

    #[test]
    fn sorts_by_z_then_order() {
        let mut b = SpriteBatch2D::with_controls(BatchControls {
            sort: SortMode::ZOrder,
            ..Default::default()
        });
        b.push(BatchItem {
            z: 2.0,
            ..Default::default()
        });
        b.push(BatchItem {
            z: 1.0,
            ..Default::default()
        });
        b.prepare();
        assert_eq!(b.sorted_items()[0].z, 1.0);
        assert_eq!(b.sorted_items()[1].z, 2.0);
    }
}

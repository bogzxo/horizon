//! What grows on models, on the card. `growth.wgsl` says how it lies there, and [`Cover`] where it comes from.
//!
//! A brick is only there once however many models show it, and a stroke only writes the bricks that it has changed.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use glam::IVec3;
use horizon_surface::Cover;

use crate::resources::Gpu;

/// Kinds that one model can have. More of them aren't shown.
pub const MOST_KINDS: usize = 4;
/// Texels of a record, of a side of a brick, and bricks in a row of the atlas.
const RECORD: usize = 2 + MOST_KINDS;
const WIDE: usize = Cover::WIDE as usize;
const ROW: usize = 32;
/// Bricks and bytes of a slab, by which the atlas grows.
const SLAB: usize = ROW * ROW;
const SLAB_BYTES: usize = SLAB * WIDE * WIDE * WIDE;
/// 64 MB, for about fifty large houses.
const MOST_SLABS: usize = 64;
/// With more new bricks than this a slab is written at once.
const MANY: usize = 48;
/// Texels in a row of the table.
const TABLE_ROW: usize = 1024;
/// More bricks than a model of 80 cells to a side has by far, for one of only a few cells that are far apart.
const MOST_BOX: usize = 1 << 20;

/// One kind on a model.
#[derive(Clone)]
pub struct GrowthKind {
    /// The number of its material in [`RenderWorld3D::materials`](crate::RenderWorld3D::materials).
    pub material: u32,
    /// How much it prefers low places of the material below it, from 0 to 1.
    pub joints: f32,
    /// Who it is, from frame to frame.
    pub key: u64,
    pub cover: Arc<Cover>,
}

/// What grows on one model. A material names it by its place in [`RenderWorld3D::growths`](crate::RenderWorld3D::growths), counted
/// from 1.
#[derive(Clone)]
pub struct GrowthSet {
    /// Metres of a cell, in the space of the model.
    pub size: f32,
    pub kinds: Vec<GrowthKind>,
}

/// A cover as the atlas has it.
struct Laid {
    cover: Arc<Cover>,
    /// The place of each brick, by its first cell.
    slots: HashMap<IVec3, u32>,
    seen: bool,
}

/// Which places of the atlas are taken, and what is in them.
#[derive(Default)]
struct Atlas {
    laid: HashMap<u64, Laid>,
    free: Vec<u32>,
    /// Places that were ever taken.
    used: u32,
    /// All slabs behind each other, as the texture has them.
    texels: Vec<u8>,
    /// Places that the texture doesn't have yet.
    new: Vec<u32>,
    is_full: bool,
}

/// The first texel of a place.
fn corner(slot: u32) -> [usize; 3] {
    let slot = slot as usize;
    [slot % ROW, slot / ROW % ROW, slot / SLAB].map(|at| at * WIDE)
}

impl Atlas {
    /// Takes up the covers of a frame. Whether other bricks are there than before, or in other places.
    fn follow(&mut self, sets: &[GrowthSet]) -> bool {
        self.laid.values_mut().for_each(|laid| laid.seen = false);
        let mut changed = false;
        for kind in sets.iter().flat_map(|set| set.kinds.iter().take(MOST_KINDS)) {
            let mut laid = self.laid.remove(&kind.key).unwrap_or_else(|| Laid { cover: Arc::default(), slots: HashMap::new(), seen: true });
            laid.seen = true;
            if !Arc::ptr_eq(&laid.cover, &kind.cover) {
                changed |= self.lay(&mut laid, &kind.cover);
                laid.cover = kind.cover.clone();
            }
            self.laid.insert(kind.key, laid);
        }
        let gone: Vec<_> = self.laid.extract_if(|_, laid| !laid.seen).collect();
        changed |= !gone.is_empty();
        self.free.extend(gone.into_iter().flat_map(|(_, laid)| laid.slots.into_values()));
        changed
    }

    fn lay(&mut self, laid: &mut Laid, cover: &Cover) -> bool {
        let mut touched = HashSet::new();
        for (first, brick) in cover.bricks() {
            if laid.cover.brick_at(first) != Some(brick) {
                touched.insert(first);
            }
        }
        touched.extend(laid.cover.bricks().map(|(first, _)| first).filter(|first| cover.brick_at(*first).is_none()));
        // The cells at the edge of a brick are in those beside it too.
        let beside = (0..27).map(|at| (IVec3::new(at % 3, at / 3 % 3, at / 9) - 1) * Cover::SIDE);
        let all: HashSet<_> = touched.iter().flat_map(|first| beside.clone().map(|beside| *first + beside)).collect();
        let mut changed = false;
        for first in all {
            let Some(texels) = cover.texels(first) else {
                if let Some(slot) = laid.slots.remove(&first) {
                    self.free.push(slot);
                    changed = true;
                }
                continue;
            };
            let slot = match laid.slots.get(&first) {
                Some(slot) => *slot,
                None => {
                    let Some(slot) = self.take() else { continue };
                    laid.slots.insert(first, slot);
                    changed = true;
                    slot
                }
            };
            let [x, y, z] = corner(slot);
            for (at, row) in texels.chunks_exact(WIDE).enumerate() {
                let start = x + ROW * WIDE * (y + at % WIDE + ROW * WIDE * (z + at / WIDE));
                self.texels[start..start + WIDE].copy_from_slice(row);
            }
            self.new.push(slot);
        }
        changed
    }

    fn take(&mut self) -> Option<u32> {
        if let Some(slot) = self.free.pop() {
            return Some(slot);
        }
        if self.used as usize == MOST_SLABS * SLAB {
            if !std::mem::replace(&mut self.is_full, true) {
                horizon_core::log_warning!("The growth on models exceeds {} MB. Some of it isn't rendered.", MOST_SLABS * SLAB_BYTES / 1_000_000);
            }
            return None;
        }
        if self.used as usize % SLAB == 0 {
            self.texels.resize(self.texels.len() + SLAB_BYTES, 0);
        }
        self.used += 1;
        Some(self.used - 1)
    }

    /// The table of the shader.
    fn table(&self, sets: &[GrowthSet]) -> Vec<[u32; 4]> {
        let mut table = vec![[0; 4]; sets.len() * RECORD];
        for (number, set) in sets.iter().enumerate() {
            let kinds: Vec<_> = set.kinds.iter().take(MOST_KINDS).filter_map(|kind| Some((kind, self.laid.get(&kind.key)?))).collect();
            let firsts = || kinds.iter().flat_map(|(_, laid)| laid.slots.keys()).map(|first| *first / Cover::SIDE);
            let Some((low, high)) = firsts().map(|at| (at, at)).reduce(|(low, high), (at, _)| (low.min(at), high.max(at))) else { continue };
            let wide = high - low + 1;
            let count = wide.as_i64vec3().element_product() as usize;
            if count > MOST_BOX || !(set.size > 0.0) {
                continue;
            }
            let record = number * RECORD;
            let corner = (low * Cover::SIDE).as_vec3() * set.size;
            table[record] = [corner.x, corner.y, corner.z, 1.0 / set.size].map(f32::to_bits);
            table[record + 1] = [wide.x as u32, wide.y as u32, wide.z as u32, kinds.len() as u32];
            for (at, (kind, laid)) in kinds.into_iter().enumerate() {
                let start = table.len();
                table[record + 2 + at] = [kind.material, start as u32, kind.joints.clamp(0.0, 1.0).to_bits(), 0];
                table.resize(start + count.div_ceil(4), [0; 4]);
                for (first, slot) in &laid.slots {
                    let place = *first / Cover::SIDE - low;
                    let place = (place.x + wide.x * (place.y + wide.y * place.z)) as usize;
                    table[start + place / 4][place % 4] = slot + 1;
                }
            }
        }
        table
    }
}

/// The two textures of `growth.wgsl`. They are a texel large as long as nothing grows.
pub struct Growths {
    atlas: Atlas,
    table: Vec<[u32; 4]>,
    /// Another number whenever a view is another one, for those who have bound it.
    pub generation: u64,
    pub cells_view: horizon_gpu::TextureView,
    pub table_view: horizon_gpu::TextureView,
    cells: horizon_gpu::Texture,
    lines: horizon_gpu::Texture,
}

fn texture(gpu: &Gpu, label: &str, [width, height, depth]: [usize; 3], format: horizon_gpu::TextureFormat) -> (horizon_gpu::Texture, horizon_gpu::TextureView) {
    let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
        label: Some(label),
        size: horizon_gpu::Extent3d { width: width as u32, height: height as u32, depth_or_array_layers: depth.max(1) as u32 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: if depth > 0 { horizon_gpu::TextureDimension::D3 } else { horizon_gpu::TextureDimension::D2 },
        format,
        usage: horizon_gpu::TextureUsages::TEXTURE_BINDING | horizon_gpu::TextureUsages::COPY_DST,
        texture_binding_view_dimension: None,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

fn cells_texture(gpu: &Gpu, size: [usize; 3]) -> (horizon_gpu::Texture, horizon_gpu::TextureView) {
    texture(gpu, "growth cells", size, horizon_gpu::TextureFormat::R8Unorm)
}

fn table_texture(gpu: &Gpu, rows: usize) -> (horizon_gpu::Texture, horizon_gpu::TextureView) {
    texture(gpu, "growth table", [if rows > 1 { TABLE_ROW } else { 1 }, rows, 0], horizon_gpu::TextureFormat::Rgba32Uint)
}

impl Growths {
    pub fn new(gpu: &Gpu) -> Self {
        let ((cells, cells_view), (lines, table_view)) = (cells_texture(gpu, [1; 3]), table_texture(gpu, 1));
        Self { atlas: Atlas::default(), table: vec![], generation: 0, cells_view, table_view, cells, lines }
    }

    /// Brings both up to date with a world.
    pub fn upload(&mut self, gpu: &Gpu, sets: &[GrowthSet]) {
        if sets.is_empty() && self.table.is_empty() {
            return;
        }
        self.atlas.follow(sets);
        self.upload_cells(gpu);
        // It is small, and a material may have another number without a new brick.
        let table = self.atlas.table(sets);
        if table != self.table {
            self.upload_table(gpu, table);
        }
    }

    fn upload_cells(&mut self, gpu: &Gpu) {
        let slabs = self.atlas.texels.len() / SLAB_BYTES;
        let mut new = std::mem::take(&mut self.atlas.new);
        if slabs == 0 {
            return;
        }
        let side = (ROW * WIDE) as u32;
        if self.cells.size().width != side || self.cells.size().depth_or_array_layers as usize != slabs * WIDE {
            (self.cells, self.cells_view) = cells_texture(gpu, [ROW * WIDE, ROW * WIDE, slabs * WIDE]);
            self.generation += 1;
            // The new one has nothing yet.
            new = (0..self.atlas.used).collect();
        }
        new.sort_unstable();
        new.dedup();
        for slab in new.chunk_by(|a, b| *a as usize / SLAB == *b as usize / SLAB) {
            if slab.len() > MANY {
                let number = slab[0] as usize / SLAB;
                self.write(gpu, [0, 0, number * WIDE], [ROW * WIDE, ROW * WIDE, WIDE]);
            } else {
                slab.iter().for_each(|slot| self.write(gpu, corner(*slot), [WIDE; 3]));
            }
        }
    }

    /// Writes a box of the atlas.
    fn write(&self, gpu: &Gpu, [x, y, z]: [usize; 3], [wide, high, deep]: [usize; 3]) {
        let row = ROW * WIDE;
        gpu.queue.write_texture(
            horizon_gpu::TexelCopyTextureInfo {
                texture: &self.cells,
                mip_level: 0,
                origin: horizon_gpu::Origin3d { x: x as u32, y: y as u32, z: z as u32 },
                aspect: horizon_gpu::TextureAspect::All,
            },
            &self.atlas.texels[x + row * (y + row * z)..],
            horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row as u32), rows_per_image: Some(row as u32) },
            horizon_gpu::Extent3d { width: wide as u32, height: high as u32, depth_or_array_layers: deep as u32 },
        );
    }

    fn upload_table(&mut self, gpu: &Gpu, table: Vec<[u32; 4]>) {
        let rows = table.len().div_ceil(TABLE_ROW).next_power_of_two();
        if rows > gpu.device.limits().max_texture_dimension_2d as usize {
            horizon_core::log_warning!("The growth table exceeds the texture size limit. The last change of the growth isn't rendered.");
            return;
        }
        if self.lines.size().width as usize != TABLE_ROW || (self.lines.size().height as usize) < rows {
            (self.lines, self.table_view) = texture(gpu, "growth table", [TABLE_ROW, rows, 0], horizon_gpu::TextureFormat::Rgba32Uint);
            self.generation += 1;
        }
        let mut texels = table.clone();
        texels.resize(table.len().div_ceil(TABLE_ROW) * TABLE_ROW, [0; 4]);
        if !texels.is_empty() {
            gpu.queue.write_texture(
                self.lines.as_image_copy(),
                bytemuck::cast_slice(&texels),
                horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some((TABLE_ROW * 16) as u32), rows_per_image: None },
                horizon_gpu::Extent3d { width: TABLE_ROW as u32, height: (texels.len() / TABLE_ROW) as u32, depth_or_array_layers: 1 },
            );
        }
        self.table = table;
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;
    use horizon_surface::{Brush, Cells, Growth, Paint, Patch};

    use super::*;

    fn wall() -> Cells {
        let points = [Vec3::ZERO, Vec3::new(4.0, 0.0, 0.0), Vec3::new(4.0, 3.0, 0.0), Vec3::new(0.0, 3.0, 0.0)].map(|at| at - Vec3::X);
        Cells::new(&points, &[[0, 1, 2], [0, 2, 3]], 0.08)
    }

    fn set(key: u64, cover: &Arc<Cover>) -> GrowthSet {
        GrowthSet { size: 0.08, kinds: vec![GrowthKind { material: 7, joints: 0.5, key, cover: cover.clone() }] }
    }

    /// What the shader finds for a set, without its tufts and joints.
    fn seen(atlas: &Atlas, table: &[[u32; 4]], growth: usize, place: Vec3) -> f32 {
        let (corner, size) = (table[(growth - 1) * RECORD].map(f32::from_bits), table[(growth - 1) * RECORD + 1]);
        let cells = (place - Vec3::new(corner[0], corner[1], corner[2])) * corner[3];
        let brick = (cells / 8.0).floor().as_ivec3();
        if brick.min_element() < 0 || brick.x >= size[0] as i32 || brick.y >= size[1] as i32 || brick.z >= size[2] as i32 {
            return 0.0;
        }
        let number = (brick.x + size[0] as i32 * (brick.y + size[1] as i32 * brick.z)) as usize;
        let entry = table[table[(growth - 1) * RECORD + 2][1] as usize + number / 4][number % 4];
        let Some(slot) = entry.checked_sub(1) else { return 0.0 };
        let [x, y, z] = self::corner(slot);
        let at = cells - (brick * 8).as_vec3() + 0.5;
        let (low, part) = (at.floor().as_ivec3(), at.fract());
        (0..8)
            .map(|up| {
                let up = IVec3::new(up & 1, up >> 1 & 1, up >> 2);
                let share = Vec3::select(up.cmpeq(IVec3::ONE), part, 1.0 - part).element_product();
                let at = (low + up).as_usizevec3();
                f32::from(atlas.texels[x + at.x + ROW * WIDE * (y + at.y + ROW * WIDE * (z + at.z))]) / 255.0 * share
            })
            .sum()
    }

    #[test]
    fn the_shader_finds_what_the_cover_says() {
        let cells = wall();
        let cover = Arc::new(Cover::new(&cells, &Growth { amount: 0.7, max_height: 9.0, ..Default::default() }, &Paint::default()));
        let mut atlas = Atlas::default();
        assert!(atlas.follow(&[set(1, &cover)]));
        let table = atlas.table(&[set(1, &cover)]);
        let mut grown = 0;
        for at in 0..2000 {
            let place = Vec3::new((at % 53) as f32 / 53.0 * 5.0 - 1.5, (at % 37) as f32 / 37.0 * 3.5 - 0.2, 0.0);
            let (is, wanted) = (seen(&atlas, &table, 1, place), cover.at(place, 0.08));
            assert!((is - wanted).abs() < 1e-3, "{is} and {wanted} at {place}");
            grown += usize::from(is > 0.5);
        }
        assert!(grown > 300, "{grown}");
    }

    #[test]
    fn a_stroke_writes_a_few_bricks_and_what_is_gone_makes_room() {
        let (cells, growth) = (wall(), Growth { amount: 0.8, max_height: 9.0, ..Default::default() });
        let mut paint = Paint::default();
        let first = Arc::new(Cover::new(&cells, &growth, &paint));
        let mut atlas = Atlas::default();
        atlas.follow(&[set(1, &first), set(2, &first)]);
        let whole = std::mem::take(&mut atlas.new).len();
        assert!(!atlas.follow(&[set(1, &first), set(2, &first)]) && atlas.new.is_empty());

        let mut patch = Patch::default();
        paint.dab(&cells.reach(Vec3::new(0.5, 2.0, 0.0), Vec3::Z, 0.2), &Brush { radius: 0.2, strength: 1.0, ..Default::default() }, &mut patch);
        let mut painted = (*first).clone();
        painted.follow(&cells, &growth, &paint, &patch);
        let painted = Arc::new(painted);
        atlas.follow(&[set(1, &painted), set(2, &first)]);
        assert!(!atlas.new.is_empty() && atlas.new.len() < whole / 3, "{} of {whole}", atlas.new.len());
        let table = atlas.table(&[set(1, &painted), set(2, &first)]);
        let place = Vec3::new(0.5, 2.0, 0.0);
        assert!((seen(&atlas, &table, 1, place) - painted.at(place, 0.08)).abs() < 1e-3);
        assert!((seen(&atlas, &table, 2, place) - first.at(place, 0.08)).abs() < 1e-3);

        let used = atlas.used;
        assert!(atlas.follow(&[set(1, &painted)]) && atlas.follow(&[set(1, &painted), set(3, &first)]));
        assert_eq!(atlas.used, used);
        assert_eq!(atlas.table(&[GrowthSet { size: 0.08, kinds: vec![] }]), vec![[0; 4]; RECORD]);
    }

    #[test]
    fn the_numbers_of_the_shader_are_these() {
        let shader = crate::shaders::GROWTH;
        for (name, value) in [("RECORD", RECORD), ("KINDS", MOST_KINDS), ("ROW", ROW), ("TABLE_ROW", TABLE_ROW)] {
            assert!(shader.contains(&format!("const GROWTH_{name} = {value}u;")), "{name}");
        }
        assert!(shader.contains(&format!("const GROWTH_WIDE = {WIDE}.0;")));
    }
}

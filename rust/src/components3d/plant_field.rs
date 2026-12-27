//! Grass on whatever ground a scene has.
//!
//! The ground is found by rays from the top of the field's box down to the first collider that stands still. They
//! are cast once, a part of them in each frame, and again only where the ground has changed.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;

use glam::IVec2;

use super::ground::GroundStamp;
use super::plant_kind::{Crop, Sown};
use super::*;
use crate::render3d::grass::{GrassField, NO_EARTH};
use crate::scene::{ComponentId, EntityId};

/// Blades of grass on the ground inside a box around the entity. It lies along the world's axes, however the
/// entity is turned. Grass grows on what has a collider and stands still.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlantField3D {
    /// Metres. The box around the entity. The ground is looked for from its top to its bottom.
    pub size: Vec3,
    /// Metres from one place where the ground is looked at to the next. Larger in fields with more than 512 of them.
    pub spacing: f32,
    /// Nothing grows on ground that is steeper, in degrees.
    pub slope_limit: f32,
    /// The layers of the colliders it grows on.
    pub layer: u32,
    /// The layer of a `Terrain3D` it grows on, thinner where another one begins. Ground without layers has grass only with
    /// `Any`, and so has a model whose layers are the colours of its vertices.
    pub grows_on: PlantGround3D,
    /// How much of it there is where nothing was painted, from 0 to 1.
    pub density: f32,
    /// Blades on a square metre where it is densest.
    pub blades: f32,
    /// How many of them are broad leaves close to the ground, from 0 to 1: clover, plantain and old blades that lie there. They
    /// keep one from looking through a meadow down to its floor. 0 for a field of nothing but upright blades.
    pub leaf_share: f32,
    /// Metres. They are half to one and a half times as tall.
    pub blade_height: f32,
    /// Metres, at the ground.
    pub blade_width: f32,
    /// Metres up to which every blade is there.
    pub full_density_distance: f32,
    /// Metres after which no blade is left.
    pub draw_distance: f32,
    /// The colour of a blade at the ground. As long as it is the one it has from the start, a blade has the colour of real
    /// ground there: of a `Terrain3D` or of a material with a picture, unless that is grey. On blocks and plain colours it has this one.
    pub root_color: Color,
    /// The colour of a blade at its tip. As long as it is the one it has from the start, `ground_color` mixes that of
    /// real ground into it.
    pub tip_color: Color,
    /// How much of the ground's colour goes up to the tips, from 0 to 1. The colours that somebody has chosen are left alone. With
    /// another number than from the start, blocks and plain colours give theirs too.
    pub ground_color: f32,
    /// Metres from one patch of the meadow to the next. In them the grass is tall and green, and between them shorter and drier.
    /// 0 for a field that is the same everywhere.
    pub patch_size: f32,
    /// How much shorter the grass between the patches is, from 0 to 1.
    pub patch_height: f32,
    /// How much the colour changes from one patch to the next, from 0 to 1.
    pub patch_color: f32,
    /// What was painted in the view. It is not meant to be written by hand.
    pub painted: String,
}

impl Default for PlantField3D {
    fn default() -> Self {
        Self {
            size: Vec3::new(20.0, 10.0, 20.0),
            spacing: 0.5,
            slope_limit: 40.0,
            layer: crate::physics3d::ALL_LAYERS,
            grows_on: PlantGround3D::Any,
            density: 1.0,
            blades: 600.0,
            leaf_share: 0.375,
            blade_height: 0.35,
            blade_width: 0.01,
            full_density_distance: 8.0,
            draw_distance: 80.0,
            root_color: Color { r: 48.0 / 255.0, g: 66.0 / 255.0, b: 31.0 / 255.0, a: 1.0 },
            tip_color: Color { r: 89.0 / 255.0, g: 115.0 / 255.0, b: 53.0 / 255.0, a: 1.0 },
            ground_color: 0.7,
            patch_size: 0.0,
            patch_height: 0.5,
            patch_color: 0.5,
            painted: String::new(),
        }
    }
}

/// What a [`PlantField3D`] grows on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlantGround3D {
    /// All ground, with layers and without.
    #[default]
    Any,
    /// Only where this layer of a [`Terrain3D`] lies.
    Base,
    Red,
    Green,
    Blue,
}

impl PlantGround3D {
    /// Its place in what [`Terrain3D::shares`] gives.
    fn part(self) -> Option<usize> {
        (self as usize).checked_sub(1)
    }
}

/// The most places in a row or column of a field.
const MOST: u32 = 512;
/// Metres. Half a cell of what is painted is hardly seen between the blades.
const CELL: f32 = 0.5;
/// Levels of what is painted, and the mark of a cell that nobody touched.
const FULL: u8 = 15;
const UNTOUCHED: u8 = 255;

/// Where somebody has painted grass, taken it away or mowed it. The cells are counted from the middle of the field, so they stay
/// where they are when it is made larger or smaller.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlantPaint {
    /// Cells to each side of the middle.
    half: [u16; 2],
    /// How much grows in each.
    cells: Vec<u8>,
    /// How tall it is in each. Empty as long as nobody has mowed.
    heights: Vec<u8>,
}

impl PlantPaint {
    /// What [`text`](Self::text) wrote. `None` when it is something else.
    pub fn read(text: &str) -> Option<Self> {
        if text.is_empty() {
            return Some(Self::default());
        }
        let packed = STANDARD_NO_PAD.decode(text).ok()?;
        let mut bytes = Vec::new();
        // No more than the largest field has.
        let most = 4 + 2 * u64::from(4 * MOST * MOST);
        flate2::read::DeflateDecoder::new(&packed[..]).take(most).read_to_end(&mut bytes).ok()?;
        let (head, cells) = bytes.split_first_chunk::<4>()?;
        let half = [u16::from_le_bytes([head[0], head[1]]), u16::from_le_bytes([head[2], head[3]])];
        let mut paint = Self { half, cells: cells.to_vec(), heights: Vec::new() };
        let count = paint.columns() * paint.rows();
        if paint.cells.len() == 2 * count {
            paint.heights = paint.cells.split_off(count);
        }
        (paint.cells.len() == count).then_some(paint)
    }

    /// Base64 of deflated bytes: the cells to each side as two numbers of 16 bits, then how much grows in each cell row by
    /// row, and where somebody has mowed, how tall it is in each.
    pub fn text(&self) -> String {
        if self.touched() == 0 {
            return String::new();
        }
        let mowed = self.heights.iter().any(|height| *height < FULL);
        let heights = if mowed { &self.heights[..] } else { &[] };
        let mut out = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        let head = self.half.map(u16::to_le_bytes);
        // Writing to memory doesn't fail.
        _ = out.write_all(head.as_flattened()).and_then(|()| out.write_all(&self.cells)).and_then(|()| out.write_all(heights));
        STANDARD_NO_PAD.encode(out.finish().unwrap_or_default())
    }

    /// How many cells somebody has painted or mowed.
    pub fn touched(&self) -> usize {
        let mowed = |cell: usize| self.heights.get(cell).is_some_and(|height| *height < FULL);
        self.cells.iter().enumerate().filter(|(cell, density)| **density != UNTOUCHED || mowed(*cell)).count()
    }

    fn columns(&self) -> usize {
        self.half[0] as usize * 2
    }

    fn rows(&self) -> usize {
        self.half[1] as usize * 2
    }

    fn cell(&self, place: [i32; 2]) -> Option<usize> {
        let [x, z] = [place[0] + i32::from(self.half[0]), place[1] + i32::from(self.half[1])];
        let inside = (0..self.columns() as i32).contains(&x) && (0..self.rows() as i32).contains(&z);
        inside.then(|| z as usize * self.columns() + x as usize)
    }

    /// The density at a place that is counted from the middle of the field, or `None` where nobody has painted.
    pub fn at(&self, place: Vec2) -> Option<f32> {
        let cell = self.cells[self.cell((place / CELL).floor().as_ivec2().to_array())?];
        (cell != UNTOUCHED).then(|| f32::from(cell) / f32::from(FULL))
    }

    /// How tall the grass is at a place, as a share of what it grows to. 1 where nobody has mowed.
    pub fn height(&self, place: Vec2) -> f32 {
        let cell = self.cell((place / CELL).floor().as_ivec2().to_array());
        cell.and_then(|cell| self.heights.get(cell)).map_or(1.0, |height| f32::from(*height) / f32::from(FULL))
    }

    /// Paints a round spot towards `density`. `flow` says how much of the way it goes in its middle, and at the edge it goes none.
    /// `field` is the size of the field, `usual` its own density. Whether anything has changed.
    pub fn dab(&mut self, field: Vec3, usual: f32, middle: Vec2, radius: f32, density: f32, flow: f32) -> bool {
        self.fit(field);
        let mut cells = std::mem::take(&mut self.cells);
        let changed = self.spot(&mut cells, usual, middle, radius, density, flow);
        self.cells = cells;
        changed
    }

    /// Mows a round spot down towards `height`, or lets it grow up to that. 1 is as tall as it grows. The rest is as in
    /// [`dab`](Self::dab).
    pub fn trim(&mut self, field: Vec3, middle: Vec2, radius: f32, height: f32, flow: f32) -> bool {
        self.fit(field);
        let mut heights = std::mem::take(&mut self.heights);
        heights.resize(self.cells.len(), FULL);
        let changed = self.spot(&mut heights, 1.0, middle, radius, height, flow);
        self.heights = heights;
        changed
    }

    /// Brings the levels in a round spot closer to `wanted`. `usual` stands for the cells that nobody touched.
    fn spot(&self, levels: &mut [u8], usual: f32, middle: Vec2, radius: f32, wanted: f32, flow: f32) -> bool {
        let (low, high) = (((middle - radius) / CELL).floor().as_ivec2(), ((middle + radius) / CELL).floor().as_ivec2());
        let reach = IVec2::new(i32::from(self.half[0]), i32::from(self.half[1]));
        let (low, high) = (low.max(-reach), high.min(reach - 1));
        let level = |share: f32| share.clamp(0.0, 1.0) * f32::from(FULL);
        let wanted = level(wanted).round();
        let mut changed = false;
        for z in low.y..=high.y {
            for x in low.x..=high.x {
                let away = (IVec2::new(x, z).as_vec2() + 0.5) * CELL - middle;
                let part = (1.0 - away.length_squared() / (radius * radius)).max(0.0) * flow.clamp(0.0, 1.0);
                let Some(cell) = self.cell([x, z]).filter(|_| part > 0.0) else { continue };
                let old = levels[cell];
                let now = if old == UNTOUCHED { level(usual) } else { f32::from(old) };
                let exact = now + (wanted - now) * part;
                // A soft brush would otherwise stop before it is there.
                let new = if wanted > now { exact.ceil() } else { exact.floor() } as u8;
                levels[cell] = new.min(FULL);
                changed |= levels[cell] != old;
            }
        }
        changed
    }

    /// Gives it a cell for every place of the field, and keeps what is painted, also outside of it.
    fn fit(&mut self, field: Vec3) {
        let half = [field.x, field.z].map(|side| (side * 0.5 / CELL).ceil().clamp(0.0, MOST as f32) as u16);
        let half = [half[0].max(self.half[0]), half[1].max(self.half[1])];
        if half == self.half {
            return;
        }
        let old = std::mem::replace(self, Self { half, ..Self::default() });
        let width = old.columns();
        let moved = |levels: &[u8], untouched: u8| {
            let mut new = vec![untouched; self.columns() * self.rows()];
            for (z, row) in levels.chunks_exact(width.max(1)).enumerate() {
                let from = self.cell([-i32::from(old.half[0]), z as i32 - i32::from(old.half[1])]);
                if let Some(from) = from {
                    new[from..from + width].copy_from_slice(row);
                }
            }
            new
        };
        let (cells, heights) = (moved(&old.cells, UNTOUCHED), moved(&old.heights, FULL));
        self.cells = cells;
        // Without mowing there is nothing to keep.
        self.heights = if old.heights.is_empty() { Vec::new() } else { heights };
    }
}

/// How the ground is looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Grid {
    /// The first place, at the top of the box.
    pub(super) corner: Vec3,
    depth: f32,
    pub(super) spacing: f32,
    pub(super) size: [u32; 2],
    layer: u32,
}

impl Grid {
    fn new(field: &PlantField3D, middle: Vec3) -> Self {
        let size = field.size.max(Vec3::ZERO);
        let least = size.x.max(size.z) / (MOST - 1) as f32;
        let spacing = field.spacing.max(0.05).max(least);
        let count = |side: f32| ((side / spacing + 1e-3) as u32 + 1).min(MOST);
        let counts = [count(size.x), count(size.z)];
        // What doesn't divide evenly is left over on both sides.
        let covered = Vec3::new((counts[0] - 1) as f32, 0.0, (counts[1] - 1) as f32) * spacing;
        let corner = middle - covered * 0.5 + Vec3::Y * size.y * 0.5;
        Self { corner, depth: size.y, spacing, size: counts, layer: field.layer }
    }

    fn place(&self, index: usize) -> Vec3 {
        let (x, z) = (index as u32 % self.size[0], index as u32 / self.size[0]);
        self.corner + Vec3::new(x as f32, 0.0, z as f32) * self.spacing
    }

    /// Columns and rows inside a box of the world, from and up to.
    fn within(&self, low: Vec3, high: Vec3) -> Option<[u32; 4]> {
        if high.y < self.corner.y - self.depth || low.y > self.corner.y {
            return None;
        }
        let of = |low: f32, high: f32, corner: f32, count: u32| {
            let from = ((low - corner) / self.spacing).ceil().max(0.0) as u32;
            let to = ((high - corner) / self.spacing).floor() + 1.0;
            (from, (to.max(0.0) as u32).min(count))
        };
        let ((x0, x1), (z0, z1)) =
            (of(low.x, high.x, self.corner.x, self.size[0]), of(low.z, high.z, self.corner.z, self.size[1]));
        (x0 < x1 && z0 < z1).then_some([x0, z0, x1, z1])
    }
}

/// The ground under one place: its height, and how much its normal points up. Not a number without ground.
pub(super) type Ground = [f32; 2];
const NONE: Ground = [f32::NAN; 2];

pub(super) struct Grown {
    pub(super) grid: Grid,
    pub(super) ground: Vec<Ground>,
    /// Whose collider that is.
    under: Vec<Option<EntityId>>,
    /// All of `under`, and what decided about their layers when `shares` and `surface` were found. `None` once there are others.
    grounds: Option<Vec<(EntityId, Option<GroundStamp>)>>,
    /// For each place a number in `stands_on`, or [`NO_EARTH`].
    made_of: Arc<[u8]>,
    /// The ground and its layer, as [`GroundPart3D`] counts them. 0 for ground that has no layers.
    stands_on: Vec<(EntityId, u8)>,
    /// How much of the grass the layers leave at each place. Empty if it grows on any.
    pub(super) shares: Vec<f32>,
    /// What still has to be looked at, as columns and rows from and up to, and how far the last of them has come.
    left: Vec<[u32; 4]>,
    done: u32,
    /// Whether a place that was looked at again has other ground now.
    is_other: bool,
    /// The ground as physics had it then.
    version: u64,
    /// As the field was when `shown` was made.
    look: PlantField3D,
    paint: PlantPaint,
    pub(super) shown: Option<GrassField>,
    /// Another number whenever the ground that something stands on is another one.
    pub(super) land: u32,
    /// The plants with models of their own, by their components.
    pub(super) crops: Vec<Crop>,
    seen: bool,
}

/// The grass that has grown in a world. The renderer finds it in the world's resources.
#[derive(Default)]
pub struct Plants3D {
    fields: BTreeMap<EntityId, Grown>,
}

/// Rays in a frame. A field that isn't there yet comes faster, because nothing is seen of it until it is whole.
const RAYS: u32 = 2_048;
const FIRST_RAYS: u32 = 8_192;

impl Plants3D {
    pub(crate) fn of(&self, id: EntityId) -> Option<&GrassField> {
        self.fields.get(&id)?.shown.as_ref()
    }

    /// Where the plants of a [`PlantKind3D`] stand. The same list as long as nothing has changed.
    pub fn sown(&self, kind: ComponentId) -> Option<&Arc<Sown>> {
        self.fields.get(&kind.owner)?.crops.iter().find(|crop| crop.id == kind).map(|crop| &crop.sown)
    }

    /// What [`GrassField::under`] counts: whose ground it is, and which of its layers.
    pub(crate) fn stands_on(&self, id: EntityId) -> &[(EntityId, u8)] {
        self.fields.get(&id).map_or(&[], |field| &field.stands_on)
    }

    /// Whether some of it is still on its way.
    pub fn is_growing(&self) -> bool {
        self.fields.values().any(|field| !field.left.is_empty())
    }

    /// Tells physics about the colliders of a world that nobody plays, as an editor needs it after each change.
    /// Nothing moves by it.
    pub fn find_ground(world: &mut World) {
        world.resources.get_or_default::<Physics3D>().prepare_with(shapes::update, super::made_of);
        Physics3D::tick(world, 0.0);
    }

    /// Lets the grass of a world grow by one frame. `fields` are the components of it that are switched on, and where they
    /// are, as [`Extractor3D::grass`](crate::scene3d::Extractor3D::grass) has found them. Whether any of it looks
    /// different now.
    pub fn grow(world: &mut World, fields: &[(ComponentId, Vec3)]) -> bool {
        if fields.is_empty() && !world.resources.contains::<Self>() {
            return false;
        }
        let mut all = std::mem::take(world.resources.get_or_default::<Self>());
        let mut changed = false;
        for field in all.fields.values_mut() {
            field.seen = false;
        }
        let physics = world.resources.get::<Physics3D>();
        let mut budget = if all.fields.values().all(|field| field.shown.is_some()) { RAYS } else { FIRST_RAYS };
        for (component, middle) in fields {
            let Some(look) = world.component::<PlantField3D>(*component) else { continue };
            let grid = Grid::new(look, *middle);
            let field = all.fields.entry(component.owner).or_insert_with(|| Grown::new(grid, look));
            field.seen = true;
            if let Some(physics) = physics {
                field.look_down(grid, physics, &mut budget);
            }
            field.find_layers(world, look.grows_on);
            changed |= field.show(look);
            let kinds: Vec<_> = world
                .entity(component.owner)
                .into_iter()
                .flat_map(|entity| entity.component_infos())
                .filter(|info| info.enabled)
                .filter_map(|info| Some((info.id, world.component::<PlantKind3D>(info.id)?)))
                .collect();
            if !kinds.is_empty() || !field.crops.is_empty() {
                changed |= field.plant(&kinds);
            }
        }
        let before = all.fields.len();
        all.fields.retain(|_, field| field.seen);
        changed |= before != all.fields.len();
        *world.resources.get_or_default::<Self>() = all;
        changed
    }
}

impl Grown {
    fn new(grid: Grid, look: &PlantField3D) -> Self {
        Self {
            grid,
            ground: Vec::new(),
            under: Vec::new(),
            grounds: None,
            made_of: Arc::new([]),
            stands_on: Vec::new(),
            shares: Vec::new(),
            left: Vec::new(),
            done: 0,
            is_other: true,
            version: 0,
            look: look.clone(),
            paint: PlantPaint::read(&look.painted).unwrap_or_default(),
            shown: None,
            land: 0,
            crops: Vec::new(),
            seen: true,
        }
    }

    /// Casts rays where the ground isn't known or has changed.
    fn look_down(&mut self, grid: Grid, physics: &Physics3D, budget: &mut u32) {
        let version = physics.ground_version();
        if self.grid != grid || self.ground.is_empty() {
            self.grid = grid;
            self.ground = vec![NONE; (grid.size[0] * grid.size[1]) as usize];
            self.under = vec![None; self.ground.len()];
            self.left = vec![[0, 0, grid.size[0], grid.size[1]]];
            (self.done, self.is_other) = (0, true);
        } else if self.version != version {
            match physics.ground_changes(self.version) {
                Some(boxes) => {
                    for area in boxes.filter_map(|(low, high)| grid.within(low, high)) {
                        // One that comes again and again, as a door that moves, waits once. The last is half done.
                        let waiting = &self.left[..self.left.len().saturating_sub(1)];
                        if !waiting.contains(&area) {
                            self.left.insert(0, area);
                        }
                    }
                }
                None => {
                    self.left = vec![[0, 0, grid.size[0], grid.size[1]]];
                    self.done = 0;
                }
            }
        }
        self.version = version;
        while let Some([x0, z0, x1, z1]) = self.left.last().copied() {
            let wide = x1 - x0;
            let all = wide * (z1 - z0);
            let until = all.min(self.done.saturating_add(*budget));
            for number in self.done..until {
                let index = ((z0 + number / wide) * grid.size[0] + x0 + number % wide) as usize;
                let hit = physics.ground_below(grid.place(index), grid.depth, grid.layer);
                let (ground, under) = (hit.map_or(NONE, |hit| [hit.point.y, hit.normal.y]), hit.map(|hit| hit.entity));
                // No ground is not a number, and that is the same as before too.
                self.is_other |= under != self.under[index] || under.is_some() && ground != self.ground[index];
                (self.ground[index], self.under[index]) = (ground, under);
            }
            *budget -= until - self.done;
            self.done = until;
            if until < all {
                return;
            }
            self.left.pop();
            self.done = 0;
            // What is there is shown anew once all of it is known, unless something only went by.
            if self.left.is_empty() && std::mem::take(&mut self.is_other) {
                self.look.spacing = f32::NAN;
                self.grounds = None;
            }
        }
    }

    /// Asks the layers of the ground which of them lies at each place and how much there is of the one that the field grows on,
    /// after somebody has painted them, when their mask has been read, and when they or the places are others. The rays needn't be
    /// cast again for it.
    fn find_layers(&mut self, world: &World, on: PlantGround3D) {
        if !self.left.is_empty() {
            return;
        }
        let stamp = |id: EntityId| (id, Terrain3D::reader(world, id).map(|reader| reader.stamp));
        if self.look.grows_on == on
            && self.grounds.as_ref().is_some_and(|all| all.iter().all(|known| *known == stamp(known.0)))
        {
            return;
        }
        let mut readers = BTreeMap::new();
        let mut numbers = BTreeMap::new();
        self.shares.clear();
        self.stands_on.clear();
        let mut made_of = Vec::with_capacity(self.under.len());
        for (index, id) in self.under.iter().enumerate() {
            let reader = id.map(|id| readers.entry(id).or_insert_with(|| Terrain3D::reader(world, id)));
            // Ground without layers is known as a whole, and one whose mask nobody has read isn't yet.
            let shares = match reader {
                Some(Some(reader)) => reader.shares(self.grid.place(index), Some(self.ground[index][1]).filter(|up| !up.is_nan())),
                _ => None,
            };
            let most = |shares: [f32; 4]| (0..4).max_by(|a, b| shares[*a].total_cmp(&shares[*b])).unwrap_or(0);
            let layer = match (id, &shares) {
                (None, _) => None,
                (Some(id), Some(shares)) => Some((*id, on.part().unwrap_or_else(|| most(*shares)) as u8)),
                (Some(id), None) => readers[id].is_none().then_some((*id, 0)),
            };
            made_of.push(layer.map_or(NO_EARTH, |layer| {
                *numbers.entry(layer).or_insert_with(|| {
                    // The last ones of more than a byte can count have the colours of the field.
                    let number = self.stands_on.len().min(NO_EARTH as usize) as u8;
                    if number != NO_EARTH {
                        self.stands_on.push(layer);
                    }
                    number
                })
            }));
            if let Some(part) = on.part() {
                self.shares.push(shares.map_or(0.0, |shares| shown(shares, part)));
            }
        }
        self.made_of = made_of.into();
        self.grounds = Some(readers.into_iter().map(|(id, reader)| (id, reader.map(|reader| reader.stamp))).collect());
        self.look.spacing = f32::NAN;
    }

    /// Makes what the renderer gets when the ground or the field has changed. Whether it has.
    fn show(&mut self, look: &PlantField3D) -> bool {
        if !self.left.is_empty() || self.ground.is_empty() || self.shown.is_some() && self.look == *look {
            return false;
        }
        if self.look.painted != look.painted {
            self.paint = PlantPaint::read(&look.painted).unwrap_or_default();
        }
        // Colours and lengths don't need the ground.
        let same_ground = PlantField3D {
            blades: look.blades,
            leaf_share: look.leaf_share,
            blade_height: look.blade_height,
            blade_width: look.blade_width,
            full_density_distance: look.full_density_distance,
            draw_distance: look.draw_distance,
            root_color: look.root_color,
            tip_color: look.tip_color,
            ground_color: look.ground_color,
            patch_size: look.patch_size,
            patch_height: look.patch_height,
            patch_color: look.patch_color,
            ..self.look.clone()
        };
        // How many blades somebody has painted is nothing to the other plants.
        if (PlantField3D { density: look.density, painted: look.painted.clone(), ..same_ground.clone() }) != *look {
            self.land = self.land.wrapping_add(1);
        }
        let old = self.shown.take().filter(|_| same_ground == *look);
        let (samples, low, range) = match old {
            Some(old) => (old.samples, old.low, old.range),
            None => self.samples(look),
        };
        let colour = |colour: Color| {
            let colour = colour.linear();
            [colour.r, colour.g, colour.b]
        };
        // Nobody has chosen a colour that is still the one from the start.
        let start = PlantField3D::default();
        let same = |a: Color, b: Color| (a.r - b.r).abs().max((a.g - b.g).abs()).max((a.b - b.b).abs()) < 0.5 / 255.0;
        let own = [
            if same(look.root_color, start.root_color) { 0.0 } else { 1.0 },
            if same(look.tip_color, start.tip_color) { 1.0 - look.ground_color.clamp(0.0, 1.0) } else { 1.0 },
        ];
        self.shown = Some(GrassField {
            origin: Vec2::new(self.grid.corner.x, self.grid.corner.z),
            spacing: self.grid.spacing,
            size: self.grid.size,
            samples,
            under: self.made_of.clone(),
            // They have other numbers in every scene and change their places there, so whoever draws it fills them in.
            earths: Arc::new([]),
            low,
            range,
            blade_height: look.blade_height.max(0.0),
            blade_width: look.blade_width.max(0.0),
            blades: look.blades.max(0.0),
            leaves: look.leaf_share.clamp(0.0, 1.0),
            full: look.full_density_distance,
            reach: look.draw_distance,
            root: colour(look.root_color),
            tip: colour(look.tip_color),
            own,
            patch_size: if look.patch_size.is_finite() { look.patch_size.max(0.0) } else { 0.0 },
            patch_height: look.patch_height,
            patch_color: look.patch_color,
        });
        self.look = look.clone();
        true
    }

    fn samples(&self, look: &PlantField3D) -> (Arc<[u32]>, f32, f32) {
        let known = self.ground.iter().map(|ground| ground[0]).filter(|height| !height.is_nan());
        let (low, high) = known.fold((f32::MAX, f32::MIN), |(low, high), at| (low.min(at), high.max(at)));
        if low > high {
            return (vec![GrassField::sample(0.0, 0.0); self.ground.len()].into(), 0.0, 0.0);
        }
        let range = high - low;
        let least = look.slope_limit.clamp(0.0, 90.0).to_radians().cos() - 1e-4;
        let heights = filled(&self.ground, self.grid.size);
        let middle = Vec2::new((self.grid.size[0] - 1) as f32, (self.grid.size[1] - 1) as f32) * 0.5 * self.grid.spacing;
        let sample = |(index, ground): (usize, &Ground)| {
            let (x, z) = (index as u32 % self.grid.size[0], index as u32 / self.grid.size[0]);
            let place = Vec2::new(x as f32, z as f32) * self.grid.spacing - middle;
            let density = if ground[1] >= least { self.paint.at(place).unwrap_or(look.density) } else { 0.0 };
            let density = density * self.shares.get(index).copied().unwrap_or(1.0);
            let sample = GrassField::sample(if range > 0.0 { (heights[index] - low) / range } else { 0.0 }, density);
            GrassField::shorter(sample, 1.0 - self.paint.height(place))
        };
        (self.ground.iter().enumerate().map(sample).collect(), low, range)
    }
}

/// How much grows on a layer where there is so much of each. The ground only shows the one of which there is most, so a fifth
/// is left where another one gets as much. The last blades stand a little beyond that, as they do in the joints of cobbles that
/// were painted with some grass. Any more of them would lie over the stones.
fn shown(shares: [f32; 4], part: usize) -> f32 {
    let others = (0..4).filter(|at| *at != part).map(|at| shares[at]).fold(0.0, f32::max);
    ((shares[part] - others) * 2.0 + 0.2).clamp(0.0, 1.0)
}

/// The heights, and where there is no ground that of the nearest place with one. The blades at an edge stand between
/// two places and would lean into the depth otherwise.
fn filled(ground: &[Ground], [wide, _]: [u32; 2]) -> Vec<f32> {
    let mut heights: Vec<f32> = ground.iter().map(|ground| ground[0]).collect();
    let wide = wide as usize;
    let mut edge: Vec<usize> = (0..heights.len()).filter(|index| !heights[*index].is_nan()).collect();
    let mut next = Vec::new();
    while !edge.is_empty() {
        for index in edge.drain(..) {
            let x = index % wide;
            let near = [
                (x > 0).then(|| index - 1),
                (x + 1 < wide).then_some(index + 1),
                index.checked_sub(wide),
                Some(index + wide).filter(|index| *index < heights.len()),
            ];
            for other in near.into_iter().flatten() {
                if heights[other].is_nan() {
                    heights[other] = heights[index];
                    next.push(other);
                }
            }
        }
        std::mem::swap(&mut edge, &mut next);
    }
    heights
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Transform3D;

    fn block(world: &mut World, at: Vec3, size: Vec3, turn: Vec3) -> EntityId {
        let id = world.spawn("block");
        let turn = glam::Quat::from_euler(glam::EulerRot::XYZ, turn.x, turn.y, turn.z);
        world.set_spatial(id, crate::scene::Spatial::D3(Transform3D { position: at, rotation: turn, ..Transform3D::default() }));
        world.add(id, PrototypeBlock3D { size, ..PrototypeBlock3D::default() });
        id
    }

    fn field(world: &mut World, field: PlantField3D) -> EntityId {
        let id = world.spawn("grass");
        world.set_spatial(id, crate::scene::Spatial::D3(Transform3D::at(Vec3::ZERO)));
        world.add(id, field);
        id
    }

    fn grow(world: &mut World) -> bool {
        let of = |(id, field): (EntityId, &PlantField3D)| {
            _ = field;
            let info = world.entity(id).unwrap().component_infos().find(|i| world.component::<PlantField3D>(i.id).is_some());
            (info.unwrap().id, Vec3::ZERO)
        };
        let fields: Vec<_> = world.query::<PlantField3D>().map(of).collect();
        Plants3D::grow(world, &fields)
    }

    /// Ticks until nothing is left to look at, and how many of them it took.
    fn settle(world: &mut World) -> u32 {
        let mut frames = 0;
        loop {
            Plants3D::find_ground(world);
            grow(world);
            frames += 1;
            assert!(frames < 1_000);
            if !world.resources.get::<Plants3D>().unwrap().is_growing() {
                return frames;
            }
        }
    }

    fn at(world: &World, id: EntityId, x: f32, z: f32) -> (f32, f32) {
        let field = world.resources.get::<Plants3D>().unwrap().of(id).unwrap();
        let place = ((Vec2::new(x, z) - field.origin) / field.spacing).round().as_uvec2();
        let word = field.samples[(place.y * field.size[0] + place.x) as usize];
        (field.low + (word & 0xFFFF) as f32 / 65535.0 * field.range, (word >> 16 & 0xFF) as f32 / 255.0)
    }

    #[test]
    fn grass_grows_on_the_ground_and_not_on_what_is_steep_or_moves() {
        let mut world = World::new();
        block(&mut world, Vec3::new(0.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 10.0), Vec3::ZERO);
        let step = block(&mut world, Vec3::new(5.0, 0.5, 0.0), Vec3::new(4.0, 1.0, 4.0), Vec3::ZERO);
        block(&mut world, Vec3::new(-6.0, 0.0, 0.0), Vec3::new(4.0, 4.0, 4.0), Vec3::new(0.0, 0.0, 0.9));
        let ball = block(&mut world, Vec3::new(0.0, 2.0, 3.0), Vec3::ONE, Vec3::ZERO);
        world.add(ball, RigidBody3D::default());
        let id = field(&mut world, PlantField3D::default());
        settle(&mut world);
        let near = |a: (f32, f32), b: (f32, f32)| assert!((a.0 - b.0).abs() < 2e-3 && (a.1 - b.1).abs() < 1e-2, "{a:?} {b:?}");
        near(at(&world, id, 0.0, 0.0), (0.0, 1.0));
        near(at(&world, id, 5.0, 0.0), (1.0, 1.0));
        near(at(&world, id, 0.0, 3.0), (0.0, 1.0));
        assert_eq!(at(&world, id, -7.0, 0.0).1, 0.0, "the block there is turned, and this side of it lies at 52 degrees");
        // Beside the ground there is none, at the height of the nearest.
        near(at(&world, id, 0.0, 8.0), (0.0, 0.0));

        // The step goes, and only the places below it are looked at again.
        world.destroy(step);
        assert_eq!(settle(&mut world), 1);
        near(at(&world, id, 5.0, 0.0), (0.0, 1.0));
        // Another slope doesn't need the ground.
        world.get_mut::<PlantField3D>(id).unwrap().slope_limit = 60.0;
        assert!(grow(&mut world));
        assert_eq!(at(&world, id, -7.0, 0.0).1, 1.0);
        assert!(!grow(&mut world), "nothing has changed");
    }

    #[test]
    fn what_is_painted_is_kept_in_the_text_of_a_scene() {
        let size = Vec3::new(20.0, 10.0, 12.0);
        let mut paint = PlantPaint::default();
        assert_eq!(paint.text(), "");
        assert!(paint.dab(size, 1.0, Vec2::new(3.0, -2.0), 2.0, 0.0, 1.0));
        assert_eq!(paint.at(Vec2::new(3.1, -2.1)), Some(0.0));
        assert_eq!(paint.at(Vec2::new(-3.0, 2.0)), None);
        assert_eq!(paint.at(Vec2::new(300.0, 2.0)), None);
        // A soft brush comes to its end.
        let mut soft = paint.clone();
        for _ in 0..40 {
            soft.dab(size, 1.0, Vec2::new(-3.0, 2.0), 2.0, 0.2, 0.2);
        }
        assert_eq!(soft.at(Vec2::new(-3.1, 1.9)), Some(0.2));
        assert!(!soft.dab(size, 1.0, Vec2::new(-3.0, 2.0), 0.6, 0.2, 0.2));

        let text = paint.text();
        assert!(text.len() < 200, "{}", text.len());
        assert_eq!(PlantPaint::read(&text).unwrap(), paint);
        assert!(PlantPaint::read("no grass").is_none());
        // It stays where it is when the field grows.
        paint.fit(Vec3::new(60.0, 10.0, 60.0));
        assert_eq!(paint.at(Vec2::new(3.1, -2.1)), Some(0.0));

        let mut world = World::new();
        block(&mut world, Vec3::new(0.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 20.0), Vec3::ZERO);
        let id = field(&mut world, PlantField3D { density: 0.4, painted: text, ..PlantField3D::default() });
        settle(&mut world);
        assert_eq!(at(&world, id, 3.0, -2.0).1, 0.0);
        assert!((at(&world, id, -3.0, 2.0).1 - 0.4).abs() < 0.01);
    }

    /// The places of the only kind of plants there is, and its component.
    fn sown(world: &mut World, id: EntityId) -> Arc<Sown> {
        let kinds: Vec<_> = world.entity(id).unwrap().component_infos().collect();
        let kind = kinds.iter().find(|info| world.component::<PlantKind3D>(info.id).is_some()).unwrap().id;
        settle(world);
        world.resources.get::<Plants3D>().unwrap().sown(kind).unwrap().clone()
    }

    #[test]
    fn plants_of_a_lower_quality_are_a_part_of_those_of_a_higher_one() {
        let mut world = World::new();
        block(&mut world, Vec3::new(0.0, -0.5, 0.0), Vec3::new(40.0, 1.0, 40.0), Vec3::ZERO);
        block(&mut world, Vec3::new(8.0, 0.5, 0.0), Vec3::new(6.0, 1.0, 6.0), Vec3::ZERO);
        let id = field(&mut world, PlantField3D { size: Vec3::new(30.0, 10.0, 30.0), ..PlantField3D::default() });
        let fern = PlantKind3D { asset: AssetPath::new("fern.glb"), spacing: 0.5, weight: 0.25, ..PlantKind3D::default() };
        world.add(id, fern.clone());
        let all = sown(&mut world, id);
        let of = |all: &Sown, amount: f32| all.places.iter().filter(|placed| placed.need < amount).count() as f32;
        // One of four places every half metre has one, which is one on a square metre.
        let whole = of(&all, 1.0);
        assert!((780.0..980.0).contains(&whole), "{whole}");
        for amount in [0.35, 0.6, 2.0] {
            assert!((of(&all, amount) / whole / amount - 1.0).abs() < 0.2, "{amount}: {} of {whole}", of(&all, amount));
        }
        // They stand on the floor or on the block, and none hangs over its edge or halfway up its wall.
        for placed in &all.places {
            assert!(placed.at.y.abs() < 2e-3 || (placed.at.y - 1.0).abs() < 2e-3, "{placed:?}");
            assert!((0.74..1.26).contains(&placed.scale) && (placed.rotation * Vec3::Y).y > 8.1f32.to_radians().cos(), "{placed:?}");
        }
        assert!(all.places.iter().any(|placed| placed.at.y > 0.9));
        // Every plant is in one block, and close to the others there.
        assert_eq!(all.blocks.iter().map(|block| block.places.len()).sum::<usize>(), all.places.len());
        for block in &all.blocks {
            let inside = |placed: &Placed| placed.at.cmpge(block.low).all() && placed.at.cmple(block.high).all();
            assert!(all.places[block.places.clone()].iter().all(inside) && (block.high - block.low).max_element() < 14.0);
        }

        // Those that hide somebody are there whatever the quality, and no more of them with a higher one.
        let kind = |world: &mut World, look: PlantKind3D| *world.get_mut::<PlantKind3D>(id).unwrap() = look;
        kind(&mut world, PlantKind3D { scales_with_quality: false, ..fern.clone() });
        let fixed = sown(&mut world, id);
        assert!(fixed.places.len() as f32 == whole && fixed.places.iter().all(|placed| placed.need == 0.0));

        // The same ones again, also in a larger field.
        kind(&mut world, fern);
        let again = sown(&mut world, id);
        assert_eq!(again.places, all.places);
        world.get_mut::<PlantField3D>(id).unwrap().size = Vec3::new(36.0, 10.0, 36.0);
        let wide = sown(&mut world, id);
        let kept = |placed: &&Placed| wide.places.iter().any(|other| other.at.distance(placed.at) < 5e-3 && other.need == placed.need);
        let inner = all.places.iter().filter(|placed| placed.at.x.abs().max(placed.at.z.abs()) < 4.0 && placed.at.y < 0.5);
        assert!(inner.clone().count() > 50 && inner.clone().all(|placed| kept(&placed)));
    }

    #[test]
    fn flowers_stand_in_groups_and_stones_only_on_a_slope() {
        let mut world = World::new();
        block(&mut world, Vec3::new(0.0, -0.5, 0.0), Vec3::new(130.0, 1.0, 130.0), Vec3::ZERO);
        let id = field(&mut world, PlantField3D { size: Vec3::new(120.0, 10.0, 120.0), ..PlantField3D::default() });
        let even = PlantKind3D { asset: AssetPath::new("poppy.glb"), spacing: 0.5, weight: 0.25, ..PlantKind3D::default() };
        world.add(id, even.clone());
        // How many squares of 2 m have none of them, and how many of all there are.
        let bare = |all: &Sown| {
            let mut squares = [0u32; 60 * 60];
            for placed in all.places.iter().filter(|placed| placed.need < 1.0) {
                let cell = ((Vec2::new(placed.at.x, placed.at.z) + 60.0) / 2.0).clamp(Vec2::ZERO, Vec2::splat(59.0)).as_uvec2();
                squares[(cell.y * 60 + cell.x) as usize] += 1;
            }
            (squares.iter().filter(|count| **count == 0).count() as f32 / 3600.0, squares.iter().sum::<u32>() as f32)
        };
        let (nowhere, whole) = bare(&sown(&mut world, id));
        assert!(nowhere < 0.05, "{nowhere} of the ground is bare without groups");
        for cover in [0.15, 0.4, 0.7] {
            // A field has room for some 200 groups, so one kind alone may have half as many again. The mean of many kinds is right.
            let kinds = 12;
            let (mut plants, mut empty) = (0.0, 0.0);
            for kind in 0..kinds {
                let asset = AssetPath::new(&format!("flower{kind}.glb"));
                *world.get_mut::<PlantKind3D>(id).unwrap() = PlantKind3D { asset, patch_size: 8.0, patch_cover: cover, ..even.clone() };
                let (nowhere, count) = bare(&sown(&mut world, id));
                plants += count / whole / kinds as f32;
                empty += nowhere / kinds as f32;
            }
            println!("{cover}: {plants:.3} of the plants, {empty:.3} of the ground without any");
            assert!((plants - cover).abs() < 0.05, "{cover}: {plants}");
            // They are as close to each other as before, so the rest of the ground is bare.
            assert!((empty - (1.0 - cover)).abs() < 0.12, "{cover}: {empty}");
        }
        let steep = PlantKind3D { slope_min: 15.0, ..even };
        *world.get_mut::<PlantKind3D>(id).unwrap() = steep;
        assert_eq!(sown(&mut world, id).places.len(), 0, "the floor is level");
        block(&mut world, Vec3::new(4.0, 2.0, 4.0), Vec3::new(14.0, 1.0, 14.0), Vec3::new(0.0, 0.0, 0.4));
        let slope = sown(&mut world, id);
        assert!(slope.places.len() > 100 && slope.places.iter().all(|placed| (placed.at.x - 4.0).abs() < 7.0), "{}", slope.places.len());
    }

    #[test]
    fn plants_stay_as_they_are_when_something_goes_by_and_the_ground_does_not_change() {
        let mut world = World::new();
        block(&mut world, Vec3::new(0.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 20.0), Vec3::ZERO);
        let inside = block(&mut world, Vec3::new(0.0, -0.5, 0.0), Vec3::new(2.0, 0.5, 2.0), Vec3::ZERO);
        let id = field(&mut world, PlantField3D { size: Vec3::new(20.0, 10.0, 20.0), ..PlantField3D::default() });
        world.add(id, PlantKind3D { asset: AssetPath::new("fern.glb"), ..PlantKind3D::default() });
        let first = sown(&mut world, id);
        assert!(!first.places.is_empty());
        let move_to = |world: &mut World, at: Vec3| {
            world.set_spatial(inside, crate::scene::Spatial::D3(Transform3D::at(at)));
            let mut changed = false;
            for _ in 0..100 {
                Plants3D::find_ground(world);
                changed |= grow(world);
            }
            changed
        };
        assert!(!move_to(&mut world, Vec3::new(3.0, -0.5, 0.0)), "it is still inside the ground");
        assert!(Arc::ptr_eq(&first, &sown(&mut world, id)));
        assert!(move_to(&mut world, Vec3::new(3.0, 1.0, 0.0)), "it looks out now");
        assert!(!Arc::ptr_eq(&first, &sown(&mut world, id)));
    }

    #[test]
    fn no_plant_hangs_beside_a_low_step_and_a_slope_has_as_many_as_the_floor() {
        let count = |height: f32, turn: f32| {
            let mut world = World::new();
            block(&mut world, Vec3::new(0.0, -0.5, 0.0), Vec3::new(40.0, 1.0, 40.0), Vec3::new(0.0, 0.0, turn));
            if height > 0.0 {
                block(&mut world, Vec3::new(3.0, height - 0.5, 0.0), Vec3::new(6.1, 1.0, 6.1), Vec3::ZERO);
            }
            let id = field(&mut world, PlantField3D { size: Vec3::new(16.0, 20.0, 16.0), ..PlantField3D::default() });
            world.add(id, PlantKind3D { asset: AssetPath::new("fern.glb"), spacing: 0.2, weight: 1.0, ..PlantKind3D::default() });
            sown(&mut world, id)
        };
        let floor = count(0.0, 0.0).places.len();
        for height in [0.15, 0.3, 0.5, 1.0] {
            let all = count(height, 0.0);
            let off = |y: f32| y.abs().min((y - height).abs());
            assert!(all.places.iter().all(|placed| off(placed.at.y) < 2e-3), "a step of {height} m");
            assert!(all.places.iter().any(|placed| placed.at.y > height - 2e-3));
            assert!(all.places.len() * 10 > floor * 8, "{} of {floor}", all.places.len());
        }
        // 34 degrees are less than the limit, and the ground is as high as it has to be there.
        assert_eq!(count(0.0, 0.6).places.len(), floor);
    }

    #[test]
    fn plants_grow_where_they_are_painted_and_nowhere_else() {
        let size = Vec3::new(20.0, 10.0, 20.0);
        let mut paint = PlantPaint::default();
        paint.dab(size, 0.0, Vec2::new(4.0, 4.0), 3.0, 1.0, 1.0);
        let mut world = World::new();
        block(&mut world, Vec3::new(0.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 20.0), Vec3::ZERO);
        let id = field(&mut world, PlantField3D { size, ..PlantField3D::default() });
        let painted = PlantKind3D { asset: AssetPath::new("fern.glb"), density: 0.0, spacing: 0.3, painted: paint.text(), ..PlantKind3D::default() };
        world.add(id, painted.clone());
        let places = sown(&mut world, id);
        assert!(places.places.len() > 50);
        // Not beside it in `cinematic` either.
        assert!(places.places.iter().all(|placed| Vec2::new(placed.at.x - 4.0, placed.at.z - 4.0).length() < 3.5));

        // What is too steep has none. The block is turned by 23 degrees, and so high that no floor looks out below it.
        block(&mut world, Vec3::new(4.0, 2.0, 4.0), Vec3::new(14.0, 1.0, 14.0), Vec3::new(0.0, 0.0, 0.4));
        assert!(!sown(&mut world, id).places.is_empty());
        world.get_mut::<PlantKind3D>(id).unwrap().slope_limit = 20.0;
        assert_eq!(sown(&mut world, id).places.len(), 0);
        // Without a model there is nothing to stand there.
        *world.get_mut::<PlantKind3D>(id).unwrap() = PlantKind3D { asset: AssetPath::default(), ..painted };
        assert_eq!(sown(&mut world, id).places.len(), 0);
    }

    #[test]
    fn mowed_grass_is_kept_and_a_scene_from_before_still_opens() {
        let size = Vec3::new(20.0, 10.0, 12.0);
        // 40 by 24 densities and nothing else, with the grass gone around 3 m, -2 m, packed by another program.
        let packed = "E2HgYfg/RAEvNzcvEcq42dnY2LkJm8bOwsTEwk7QRG42JgYGJjZuaqkj1l5i/UF0uIyCYQIA";
        let mut paint = PlantPaint::read(packed).unwrap();
        let before = paint.text();
        assert_eq!((paint.at(Vec2::new(3.1, -2.1)), paint.height(Vec2::new(3.1, -2.1))), (Some(0.0), 1.0));
        assert_eq!(PlantPaint::read(&before).unwrap(), paint);

        let (here, beside) = (Vec2::new(-3.1, 1.9), Vec2::new(-7.0, 1.9));
        let painted = paint.touched();
        assert!(paint.trim(size, Vec2::new(-3.0, 2.0), 1.0, 0.2, 1.0));
        while paint.trim(size, Vec2::new(-3.0, 2.0), 1.0, 0.2, 0.5) {}
        assert_eq!((paint.height(here), paint.height(beside), paint.at(here)), (0.2, 1.0, None));
        assert!(paint.touched() > painted);
        let text = paint.text();
        assert_eq!(PlantPaint::read(&text).unwrap(), paint);
        // It stays where it is when the field grows.
        let mut wide = paint.clone();
        wide.fit(Vec3::new(60.0, 10.0, 60.0));
        assert_eq!((wide.height(here), wide.height(beside), wide.touched()), (0.2, 1.0, paint.touched()));

        let mut world = World::new();
        block(&mut world, Vec3::new(0.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 20.0), Vec3::ZERO);
        let id = field(&mut world, PlantField3D { painted: text, ..PlantField3D::default() });
        settle(&mut world);
        let off = |x, z| {
            let field = world.resources.get::<Plants3D>().unwrap().of(id).unwrap();
            let place = ((Vec2::new(x, z) - field.origin) / field.spacing).round().as_uvec2();
            field.samples[(place.y * field.size[0] + place.x) as usize] >> 24
        };
        assert_eq!((off(-3.0, 2.0), off(-7.0, 2.0)), (204, 0), "four fifths of the blade are gone");
        assert_eq!(at(&world, id, -3.0, 2.0).1, 1.0, "as many blades as before");

        // When it has grown again nothing is left of it in the scene.
        while paint.trim(size, Vec2::new(-3.0, 2.0), 2.0, 1.0, 0.5) {}
        assert_eq!(paint.text(), before);
    }

    #[test]
    fn a_chosen_colour_goes_before_that_of_the_ground() {
        let mut world = World::new();
        block(&mut world, Vec3::new(0.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 20.0), Vec3::ZERO);
        let id = field(&mut world, PlantField3D::default());
        settle(&mut world);
        let own = |world: &World| world.resources.get::<Plants3D>().unwrap().of(id).unwrap().own;
        let near = |a: [f32; 2], b: [f32; 2]| assert!((a[0] - b[0]).abs() + (a[1] - b[1]).abs() < 1e-5, "{a:?} {b:?}");
        near(own(&world), [0.0, 0.3]);
        world.get_mut::<PlantField3D>(id).unwrap().ground_color = 1.0;
        assert!(grow(&mut world));
        near(own(&world), [0.0, 0.0]);
        world.get_mut::<PlantField3D>(id).unwrap().tip_color = Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        assert!(grow(&mut world));
        near(own(&world), [0.0, 1.0]);
        world.get_mut::<PlantField3D>(id).unwrap().root_color = Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        assert!(grow(&mut world));
        near(own(&world), [1.0, 1.0]);
    }

    #[test]
    fn grass_grows_on_one_layer_of_the_ground() {
        let mut world = World::new();
        let path = AssetPath::new("paint/meadow.png");
        let floor = block(&mut world, Vec3::new(0.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 20.0), Vec3::ZERO);
        world.add(floor, Terrain3D { mask: path.clone(), size: Vec2::splat(20.0), ..Default::default() });
        for paint in [GroundPart3D::Base, GroundPart3D::Red] {
            world.add(floor, TerrainLayer3D { paint, ..Default::default() });
        }
        block(&mut world, Vec3::new(-6.0, 0.5, 6.0), Vec3::new(2.0, 1.0, 2.0), Vec3::ZERO);
        let mut paint = PlantPaint::default();
        assert!(paint.dab(Vec3::splat(20.0), 1.0, Vec2::new(4.0, -6.0), 2.0, 0.0, 1.0));
        let grass = PlantField3D { grows_on: PlantGround3D::Red, painted: paint.text(), ..Default::default() };
        let red = field(&mut world, grass);
        let any = field(&mut world, PlantField3D { density: 0.6, ..Default::default() });
        settle(&mut world);
        assert_eq!(at(&world, red, 5.0, 0.0).1, 0.0, "nobody has read the mask");

        let mut mask = GroundPaint::new([200, 200], Vec2::splat(20.0));
        while mask.dab(Vec2::new(5.0, 0.0), 12.0, GroundPart3D::Red, 1.0, 1.0).is_some() {}
        world.resources.get_or_default::<GroundMasks3D>().paint(&path, &mask, None);
        assert!(grow(&mut world) && !grow(&mut world), "it follows the mask once");
        // Each place knows what it stands on, for its colour.
        let layer_at = |world: &World, id, x: f32, z: f32| {
            let all = world.resources.get::<Plants3D>().unwrap();
            let field = all.of(id).unwrap();
            let place = ((Vec2::new(x, z) - field.origin) / field.spacing).round().as_uvec2();
            let number = field.under[(place.y * field.size[0] + place.x) as usize];
            all.stands_on(id).get(number as usize).copied()
        };
        assert_eq!([5.0, -9.5].map(|x| layer_at(&world, any, x, 0.0)), [Some((floor, 1)), Some((floor, 0))]);
        assert_eq!(layer_at(&world, red, 5.0, 0.0), Some((floor, 1)));
        assert!(layer_at(&world, any, -6.0, 6.0).is_some_and(|(stone, layer)| stone != floor && layer == 0));
        assert_eq!([5.0, 9.0].map(|x| at(&world, red, x, 0.0).1), [1.0; 2]);
        assert_eq!(at(&world, red, 4.0, -6.0).1, 0.0, "somebody took it away there");
        assert_eq!(at(&world, red, -9.5, 9.5).1, 0.0, "only the base lies there");
        assert_eq!(at(&world, red, -6.0, 6.0).1, 0.0, "a stone has no layers");
        assert!([5.0, -9.5].iter().all(|x| (at(&world, any, *x, 0.0).1 - 0.6).abs() < 0.01));

        // A path is painted across it. The grass is gone on it and thins out beside it.
        let stroke = mask.dab(Vec2::new(5.0, 0.0), 2.0, GroundPart3D::Base, 1.0, 1.0);
        world.resources.get_or_default::<GroundMasks3D>().paint(&path, &mask, stroke);
        assert!(grow(&mut world));
        let along = [0.0, 0.5, 1.0, 1.5, 2.0, 2.5].map(|away| at(&world, red, 5.0 + away, 0.0).1);
        assert!(along[0] == 0.0 && along[5] == 1.0 && along.is_sorted(), "{along:?}");
        assert!(along.iter().any(|density| (0.1..0.9).contains(density)), "{along:?}");
        let joints = shown([0.0, 0.0, 0.54, 0.46], 3);
        assert!(joints > 0.0 && joints < 0.1, "{joints} of the grass is on the cobbles");

        // The layer goes, and what was painted with it is base.
        let layer = |world: &World, part| {
            world.entity(floor).unwrap().component_ids().find(|id| world.component::<TerrainLayer3D>(*id).is_some_and(|layer| layer.paint == part))
        };
        let gone = layer(&world, GroundPart3D::Red).unwrap();
        world.remove(gone);
        assert!(grow(&mut world));
        assert_eq!(at(&world, red, 9.0, 0.0).1, 0.0);
        world.get_mut::<PlantField3D>(red).unwrap().grows_on = PlantGround3D::Base;
        assert!(grow(&mut world));
        assert_eq!(at(&world, red, 9.0, 0.0).1, 1.0);
        world.get_mut::<PlantField3D>(red).unwrap().grows_on = PlantGround3D::Any;
        assert!(grow(&mut world));
        assert_eq!(at(&world, red, -6.0, 6.0).1, 1.0, "it grows on the stone as well");
    }
}

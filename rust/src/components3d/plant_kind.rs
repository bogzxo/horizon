//! Ferns, flowers, bushes and stones that are painted into a [`PlantField3D`].
//!
//! A scene only holds how many there are where, as it does for blades. Where each of them stands follows from the field's ground
//! and a random number for each place, so they are the same ones at every start and on every computer.

use std::sync::Arc;

use glam::{IVec2, Quat};

use super::plant_field::{Area, Grid, Grown, Painted, Painting, Texts, read_ahead};
use super::*;
use crate::render3d::grass::MOST_AMOUNT;
use crate::render3d::trial::PLANT_REACH;
use crate::scene::ComponentId;

/// One kind of plant that grows in the [`PlantField3D`] beside it, on the same ground. Several of them may be there, each with a
/// model of its own. They are only looks: nothing collides with them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlantKind3D {
    /// The model. `plants.glb#Fern` takes one part of a file.
    pub asset: AssetPath,
    /// How much of it there is where nobody has painted, from 0 to 1.
    pub density: f32,
    /// Metres from one place where one can stand to the next.
    pub spacing: f32,
    /// How many of these places have one where the density is full, from 0 to 1.
    pub weight: f32,
    /// A multiple of the size of the model.
    pub scale: f32,
    /// How much smaller or larger than that some of them are, from 0 to 1.
    pub scale_spread: f32,
    /// None grow on ground that is steeper, in degrees.
    pub slope_limit: f32,
    /// None grow on ground that is flatter, in degrees. For stones and dry grass on a slope.
    pub slope_min: f32,
    /// How far they lean at most, in degrees, each to a side of its own.
    pub random_tilt: f32,
    /// Metres that they stand above the ground. Below 0 they are in it.
    pub ground_offset: f32,
    /// Metres from one group of them to the next. 0 spreads them evenly. Each kind has groups in other places.
    pub patch_size: f32,
    /// How much of the ground lies in these groups, from 0 to 1. `weight` counts inside of them.
    pub patch_cover: f32,
    /// Metres from the camera after which none are left. Some of them end before that, so there is no line.
    pub draw_distance: f32,
    /// How they move in the wind.
    pub wind: WindKind3D,
    /// Whether they throw shadows.
    pub cast_shadows: bool,
    /// Whether a lower quality leaves some of them out. Off for bushes that hide a player, which then stand on every computer
    /// and at every distance.
    pub scales_with_quality: bool,
    /// What was painted in the view. It is not meant to be written by hand.
    pub painted: String,
}

impl Default for PlantKind3D {
    fn default() -> Self {
        Self {
            asset: AssetPath::default(),
            density: 1.0,
            spacing: 0.6,
            weight: 0.5,
            scale: 1.0,
            scale_spread: 0.25,
            slope_limit: 40.0,
            slope_min: 0.0,
            random_tilt: 8.0,
            ground_offset: 0.0,
            patch_size: 0.0,
            patch_cover: 0.4,
            draw_distance: 60.0,
            wind: WindKind3D::None,
            cast_shadows: true,
            scales_with_quality: true,
            painted: String::new(),
        }
    }
}

impl PlantKind3D {
    /// How each of them is drawn.
    pub(crate) fn mesh(&self) -> Mesh3D {
        Mesh3D {
            asset: self.asset.clone(),
            cast_shadows: if self.cast_shadows { CastShadows3D::On } else { CastShadows3D::Off },
            wind: self.wind,
            ..Default::default()
        }
    }

    /// Metres after which one with this `need` isn't drawn any more. The last ones to come with a higher quality go first.
    pub(crate) fn reach_of(&self, need: f32) -> f32 {
        if self.scales_with_quality { self.draw_distance.max(0.0) * PLANT_REACH.get() * (1.0 - 0.6 * (need * 0.5).clamp(0.0, 1.0)) } else { f32::MAX }
    }

}

/// Where a plant stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub at: Vec3,
    pub rotation: Quat,
    pub scale: f32,
    /// It is there from this `Settings3D::foliage` on. So those of a lower quality are a part of those of a higher one.
    pub need: f32,
    /// Another random number of its own, from 0 to 1.
    pub own: f32,
}

/// All plants of a kind in a field, a block after the other.
#[derive(Debug, Default, PartialEq)]
pub struct Sown {
    pub places: Vec<Placed>,
    pub blocks: Vec<Block>,
    /// The corners of a box around the feet of all of them.
    pub low: Vec3,
    pub high: Vec3,
}

/// A square piece of a field with some of its plants, which are drawn together.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    /// The corners of a box around the feet of its plants.
    pub low: Vec3,
    pub high: Vec3,
    /// Which of the places are in it.
    pub places: std::ops::Range<usize>,
    /// How many of them have a `need` in each [`PART`](Self::PART) from 0 on.
    pub(crate) needs: [u16; Block::PARTS],
    /// The blocks stand in the order of this number, which is that of the piece of the field.
    pub(crate) key: u64,
}

impl Block {
    pub(crate) const PART: f32 = 0.25;
    pub(crate) const PARTS: usize = (MOST_AMOUNT / Self::PART) as usize;

    /// One with these plants, which come after `from` others.
    pub(super) fn of(key: u64, from: usize, plants: &[Placed]) -> Self {
        let feet = || plants.iter().map(|placed| placed.at);
        let mut needs = [0u16; Block::PARTS];
        for placed in plants {
            let part = &mut needs[((placed.need / Block::PART) as usize).min(Block::PARTS - 1)];
            *part = part.saturating_add(1);
        }
        let (low, high) = (feet().fold(Vec3::MAX, Vec3::min), feet().fold(Vec3::MIN, Vec3::max));
        Self { low, high, places: from..from + plants.len(), needs, key }
    }
}

/// The plants of one component as they have grown.
pub(super) struct Crop {
    pub id: ComponentId,
    look: PlantKind3D,
    seed: u32,
    /// Of the ground they stand on.
    land: u32,
    pub(super) painted: Painted,
    lattice: Option<Lattice>,
    /// The place in the lattice of each of `sown`.
    cells: Vec<IVec2>,
    pub sown: Arc<Sown>,
}

/// The places of a field where one of a kind can stand. They are counted from the middle, so they stay where they are when the field gets
/// larger.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Lattice {
    /// Of the field, as x and z of the world.
    middle: Vec2,
    spacing: f32,
    /// Places to each side of the middle.
    half: IVec2,
    /// Places along a side of a block.
    block: i32,
}

/// Metres to each side by which the edge of what is painted is blurred for each plant. The cells of the paint would be seen otherwise.
const BLUR: f32 = 0.2;

impl Lattice {
    /// `None` for a kind of which none can grow.
    fn new(grid: &Grid, look: &PlantKind3D) -> Option<Self> {
        let whole = grid.whole();
        let middle = Vec2::new(grid.corner.x, grid.corner.z) + whole * 0.5;
        Self::in_field(look, middle, whole)
    }

    fn in_field(look: &PlantKind3D, middle: Vec2, whole: Vec2) -> Option<Self> {
        // Not a number is none of these.
        if look.asset.as_str().is_empty() || !(look.weight > 0.0 && look.scale > 0.0) || !whole.is_finite() || !middle.is_finite() {
            return None;
        }
        let spacing = look.spacing.max(0.05).max((whole.x * whole.y / MOST_PLACES).sqrt());
        // About as many plants in each, however few there are.
        let block = (BLOCK / look.weight.clamp(0.04, 1.0).sqrt()).max(LEAST_BLOCK / spacing).ceil() as i32;
        Some(Self { middle, spacing, half: (whole * 0.5 / spacing).ceil().as_ivec2(), block })
    }

    /// The places from and up to where something else may stand after a change of the paint or of the ground in `area`.
    fn within(&self, area: Area) -> [IVec2; 2] {
        // No plant stands farther beside its place than the next one is.
        let from = ((area.low - BLUR) / self.spacing).floor().max(-self.half.as_vec2());
        let to = ((area.high + BLUR) / self.spacing).floor() + 1.0;
        let from = from.min(self.half.as_vec2()).as_ivec2();
        [from, to.clamp(from.as_vec2(), self.half.as_vec2()).as_ivec2()]
    }

    /// The block with a place.
    fn block(&self, cell: IVec2) -> IVec2 {
        (cell + self.half) / self.block
    }

    /// By which the places are sorted: that of the block, and that in it.
    fn key(&self, cell: IVec2) -> (u64, u64) {
        (along(self.block(cell).to_array()), along((cell + self.half).to_array()))
    }
}

/// So many places are looked at in a field for one kind of plant, and no more. With more of them they are further apart.
const MOST_PLACES: f32 = 1_048_576.0;
/// Metres that the ground may go up or down between two flat places without being a step. Stones and roots do.
const STEP: f32 = 0.05;
/// Places along a side of a block if all of them have a plant, and its least size in metres.
const BLOCK: f32 = 12.0;
const LEAST_BLOCK: f32 = 6.0;

impl Grown {
    /// Lets the kinds of plants beside a field grow on its ground. Whether any of them looks different now. `painting` is what somebody
    /// paints just now.
    pub(super) fn plant(&mut self, kinds: &[(ComponentId, &PlantKind3D)], painting: &Painting, read: &mut Texts) -> bool {
        let before = self.crops.len();
        self.crops.retain(|crop| kinds.iter().any(|(id, _)| *id == crop.id));
        let mut changed = before != self.crops.len();
        if self.shown.is_none() || !self.knows_layers() {
            return changed;
        }
        let is_unread = |(id, look): &&(ComponentId, &PlantKind3D)| {
            let known = self.crops.iter().find(|crop| crop.id == *id);
            !painting.contains_key(id) && !known.is_some_and(|crop| crop.painted.is(&look.painted, None))
        };
        read_ahead(kinds.iter().filter(is_unread).map(|(_, look)| &look.painted), read);
        let mut others = Vec::new();
        for (index, (id, look)) in kinds.iter().enumerate() {
            // Two kinds with the same model don't stand in the same places.
            let twins = kinds[..index].iter().filter(|(_, other)| other.asset == look.asset).count() as u32;
            let seed = seed_of(look.asset.as_str(), twins);
            let held = painting.get(id);
            let old = self.crops.iter().position(|crop| crop.id == *id);
            if old.is_some_and(|old| {
                let old = &self.crops[old];
                old.seed == seed && old.land == self.land && old.painted.is(&look.painted, held) && old.look == **look
            }) {
                continue;
            }
            let mut crop = match old {
                Some(old) => self.crops.swap_remove(old),
                None => {
                    changed = true;
                    let (painted, cells, sown) = (Painted::default(), Vec::new(), Arc::default());
                    Crop { id: *id, look: (*look).clone(), seed, land: self.land, painted, lattice: None, cells, sown }
                }
            };
            let painted = crop.painted.follow(&look.painted, held, read);
            crop.look.painted.clone_from(&look.painted);
            let lattice = Lattice::new(&self.grid, look);
            let part = if crop.lattice.is_none() || crop.lattice != lattice || crop.seed != seed || crop.look != **look {
                let is_wider = |lattice: &Lattice| lattice.spacing > look.spacing.max(0.05) * 1.001;
                if let Some(lattice) = lattice.filter(|lattice| crop.lattice != Some(*lattice) && is_wider(lattice)) {
                    let whole = self.grid.whole();
                    crate::core::log_warning!(
                        "A field of {:.0} x {:.0} m has a minimum spacing for {} of {:.2} m. The configured {:.2} m isn't possible. Use a smaller field.",
                        whole.x,
                        whole.y,
                        look.asset.as_str(),
                        lattice.spacing,
                        look.spacing
                    );
                }
                Some(Area::ALL)
            } else {
                painted.into_iter().chain(self.changed_since(crop.land)).reduce(Area::with)
            };
            if part == Some(Area::ALL) {
                crop.look = (*look).clone();
            }
            (crop.seed, crop.land) = (seed, self.land);
            if lattice.is_none() && !crop.sown.places.is_empty() {
                (crop.sown, crop.cells) = (Arc::default(), Vec::new());
                changed = true;
            }
            crop.lattice = lattice;
            others.push((crop, part, false));
        }
        // Each kind only looks at the ground, so several can grow at a time.
        let is_much = others.iter().filter(|(_, part, _)| part.is_some()).count() > 1;
        crate::threads::on_each(&mut others, is_much, |(crop, part, is_other)| {
            if let (Some(lattice), Some(part)) = (crop.lattice, *part) {
                *is_other = self.sow(crop, lattice, part);
            }
        });
        changed |= others.iter().any(|(.., is_other)| *is_other);
        self.crops.extend(others.into_iter().map(|(crop, ..)| crop));
        changed
    }

    /// Lets the plants of a kind grow anew in a part of the field, and leaves the others where they stand. The result is the same as if all
    /// of them had grown now. Those that are close to each other are mostly one after the other. Whether it is another list than before.
    fn sow(&self, crop: &mut Crop, lattice: Lattice, part: Area) -> bool {
        let [from, to] = lattice.within(part);
        if from.x >= to.x || from.y >= to.y {
            return false;
        }
        let new = self.places_of(crop, &lattice, [from, to]);
        // In another lattice they are counted in another way, but then none of them stay.
        let some_stay = part != Area::ALL;
        let before = std::mem::take(&mut crop.sown);
        let old_cells = std::mem::take(&mut crop.cells);
        let [first, last] = [from, to - 1].map(|cell| lattice.block(cell));
        let is_far = |cell: IVec2| lattice.block(cell).cmplt(first).any() || lattice.block(cell).cmpgt(last).any();
        let is_inside = |cell: IVec2| cell.cmpge(from).all() && cell.cmplt(to).all();
        let mut now = Sown { places: Vec::with_capacity(before.places.len() + new.len()), ..Sown::default() };
        let mut cells = Vec::with_capacity(old_cells.len() + new.len());
        let mut is_other = false;
        let mut old = before.blocks.iter().peekable();
        let mut new = new.chunk_by(|a, b| a.key.0 == b.key.0).peekable();
        while let Some(key) = old.peek().map(|block| block.key).into_iter().chain(new.peek().map(|group| group[0].key.0)).min() {
            let old = old.next_if(|block| block.key == key);
            let new = new.next_if(|group| group[0].key.0 == key).unwrap_or(&[]);
            let start = now.places.len();
            let stood = old.map_or(0..0, |block| block.places.clone());
            if let Some(block) = old
                && some_stay
                && is_far(old_cells[stood.start])
            {
                now.places.extend_from_slice(&before.places[stood.clone()]);
                cells.extend_from_slice(&old_cells[stood.clone()]);
                now.blocks.push(Block { places: start..now.places.len(), ..block.clone() });
                continue;
            }
            let stay = stood.clone().filter(|at| some_stay && !is_inside(old_cells[*at]));
            let stay = stay.map(|at| (lattice.key(old_cells[at]).1, old_cells[at], before.places[at]));
            let mut here: Vec<_> = stay.chain(new.iter().map(|new| (new.key.1, new.cell, new.placed))).collect();
            here.sort_unstable_by_key(|(key, ..)| *key);
            cells.extend(here.iter().map(|(_, cell, _)| *cell));
            now.places.extend(here.iter().map(|(.., placed)| *placed));
            let here = &now.places[start..];
            is_other |= *here != before.places[stood];
            if !here.is_empty() {
                now.blocks.push(Block::of(key, start, here));
            }
        }
        // The same list says that nothing has changed.
        if !is_other {
            (crop.sown, crop.cells) = (before, cells);
            return false;
        }
        if !now.blocks.is_empty() {
            let corners = (Vec3::MAX, Vec3::MIN);
            (now.low, now.high) = now.blocks.iter().fold(corners, |(low, high), block| (low.min(block.low), high.max(block.high)));
        }
        (crop.sown, crop.cells) = (Arc::new(now), cells);
        true
    }

    /// The plants of a kind in a part of the lattice, block after block.
    fn places_of(&self, crop: &Crop, lattice: &Lattice, [from, to]: [IVec2; 2]) -> Vec<New> {
        let (look, seed, paint) = (&crop.look, crop.seed, crop.painted.paint());
        let least = look.slope_limit.clamp(0.0, 90.0).to_radians().cos() - 1e-4;
        let most = look.slope_min.clamp(0.0, 90.0).to_radians().cos() + 1e-4;
        let groups = Groups::new(look, seed);
        let (mut from, mut to) = (from, to);
        // Most of a land is bare, and to look for what is painted is far less work than to try each place. For the part below a brush it isn't.
        if look.density <= 0.0 && (to - from).element_product() as usize * 16 > paint.len() {
            let Some(area) = paint.grows_in() else { return Vec::new() };
            let [low, high] = lattice.within(area);
            (from, to) = (from.max(low), to.min(high));
        }
        let mut found = Vec::new();
        for z in from.y..to.y {
            for x in from.x..to.x {
                let (from_middle, brush) = sample(x, z, seed, lattice.spacing);
                let there = paint.at(brush).unwrap_or(look.density);
                let much = there.clamp(0.0, 1.0) * look.weight.min(1.0) * groups.at(from_middle);
                let [chance, turn, lean, way] = chances(x, z, seed ^ 0x5bd1_e995);
                if chance >= much * MOST_AMOUNT {
                    continue;
                }
                let place = lattice.middle + from_middle;
                let Some((height, up, layer)) = self.stand(place) else { continue };
                if up < least || up > most || chance >= much * layer * MOST_AMOUNT {
                    continue;
                }
                let need = chance / (much * layer);
                if !look.scales_with_quality && need >= 1.0 {
                    continue;
                }
                let [size, own, ..] = chances(x, z, seed ^ 0x1b87_3593);
                let scale = look.scale * (1.0 + look.scale_spread.clamp(0.0, 0.95) * (size * 2.0 - 1.0));
                let to = Vec2::from_angle(way * std::f32::consts::TAU);
                let leans = Quat::from_axis_angle(Vec3::new(to.x, 0.0, to.y), look.random_tilt.to_radians() * lean.sqrt());
                let placed = Placed {
                    at: Vec3::new(place.x, height + look.ground_offset, place.y),
                    rotation: leans * Quat::from_rotation_y(turn * std::f32::consts::TAU),
                    scale,
                    need: if look.scales_with_quality { need } else { 0.0 },
                    own,
                };
                let cell = IVec2::new(x, z);
                found.push(New { key: lattice.key(cell), cell, placed });
            }
        }
        found.sort_unstable_by_key(|new| new.key);
        found
    }

    /// The height of the ground at a place, how much it points up there, and how much of its layer lies there. `None` where a place
    /// beside it has no ground, or there is a step between them.
    fn stand(&self, place: Vec2) -> Option<(f32, f32, f32)> {
        let grid = &self.grid;
        let at = (place - Vec2::new(grid.corner.x, grid.corner.z)) / grid.spacing;
        let cell = at.floor();
        let part = at - cell;
        let cell = cell.as_ivec2();
        let (wide, long) = (grid.size[0] as i32, grid.size[1] as i32);
        if cell.x < 0 || cell.y < 0 || cell.x + 1 >= wide || cell.y + 1 >= long {
            return None;
        }
        let first = (cell.y * wide + cell.x) as usize;
        let corners = [first, first + 1, first + wide as usize, first + wide as usize + 1];
        let ground = corners.map(|index| self.ground[index]);
        if ground.iter().any(|ground| ground[0].is_nan()) {
            return None;
        }
        let mixed = |v: [f32; 4]| {
            let (near, far) = (v[0] + (v[1] - v[0]) * part.x, v[2] + (v[3] - v[2]) * part.x);
            near + (far - near) * part.y
        };
        let heights = ground.map(|ground| ground[0]);
        // Between the foot of a wall and its top there is only a slope, on which nothing grows either.
        let slope = Vec2::new(
            (heights[1] - heights[0]) * (1.0 - part.y) + (heights[3] - heights[2]) * part.y,
            (heights[2] - heights[0]) * (1.0 - part.x) + (heights[3] - heights[1]) * part.x,
        ) / grid.spacing;
        // Ground that is as flat as it is at the corners doesn't get from one height to the other without a step, and nobody knows
        // where in the cell that is. A plant would hang beside it or stand in it.
        let steepest = ground.iter().map(|ground| (1.0 - ground[1] * ground[1]).max(0.0).sqrt() / ground[1].max(1e-3)).fold(0.0, f32::max);
        let (low, high) = heights.iter().fold((f32::MAX, f32::MIN), |(low, high), at| (low.min(*at), high.max(*at)));
        if high - low > steepest * grid.spacing * std::f32::consts::SQRT_2 + STEP {
            return None;
        }
        let up = ground.iter().map(|ground| ground[1]).fold(1.0 / (1.0 + slope.length_squared()).sqrt(), f32::min);
        let layer = if self.shares.is_empty() { 1.0 } else { mixed(corners.map(|index| self.shares[index])) };
        Some((mixed(heights), up, layer))
    }
}

/// A plant that has just grown, and its place in the lattice.
struct New {
    key: (u64, u64),
    cell: IVec2,
    placed: Placed,
}

/// Where the plants of a kind stand together, see `PlantKind3D::patch_size`.
struct Groups {
    /// Of them to a metre, or 0 if the plants are spread evenly.
    often: f32,
    /// What the noise has to reach for the middle of the edge of a group.
    limit: f32,
    seed: u32,
}

impl Groups {
    /// How far the noise is from its mean on average, as a standard deviation.
    const SPREAD: f32 = 0.165;
    /// Half of the edge in which a group gets thinner, in the same measure as the noise.
    const EDGE: f32 = 0.06;

    fn new(look: &PlantKind3D, seed: u32) -> Self {
        let often = if look.patch_size > 0.0 && look.patch_cover < 1.0 { 1.0 / look.patch_size.max(0.1) } else { 0.0 };
        // So much of a normal distribution lies above the limit. The logistic one is close enough to it.
        let cover = look.patch_cover.clamp(0.01, 0.99);
        Self { often, limit: 0.5 + Self::SPREAD * ((1.0 - cover) / cover).ln() / 1.702, seed: seed ^ 0x2545_f491 }
    }

    /// How much of the plants is left at a place that is counted from the middle of the field, from 0 between the groups to 1.
    fn at(&self, place: Vec2) -> f32 {
        if self.often <= 0.0 {
            return 1.0;
        }
        let at = place * self.often;
        let noise = 0.7 * noise(at, self.seed) + 0.3 * noise(at * 2.7 + 11.0, self.seed ^ 0x9e37_79b9);
        let part = ((noise - self.limit) / (2.0 * Self::EDGE) + 0.5).clamp(0.0, 1.0);
        part * part * (3.0 - 2.0 * part)
    }
}

/// Even noise between 0 and 1, by a random number for each whole place.
fn noise(at: Vec2, seed: u32) -> f32 {
    let cell = at.floor();
    let part = at - cell;
    let part = part * part * (3.0 - 2.0 * part);
    let cell = cell.as_ivec2();
    let corner = |x: i32, z: i32| chances(cell.x + x, cell.y + z, seed)[0];
    let (near, far) = (corner(0, 0) + (corner(1, 0) - corner(0, 0)) * part.x, corner(0, 1) + (corner(1, 1) - corner(0, 1)) * part.x);
    near + (far - near) * part.y
}

/// Four numbers from 0 to 1 that only depend on these, by pcg4d of Jarzynski and Olano, 2020.
fn chances(x: i32, z: i32, seed: u32) -> [f32; 4] {
    let mut v = [x as u32, z as u32, seed, 0x9e37_79b9].map(|v| v.wrapping_mul(1_664_525).wrapping_add(1_013_904_223));
    let stir = |v: &mut [u32; 4]| {
        for (to, a, b) in [(0, 1, 3), (1, 2, 0), (2, 0, 1), (3, 1, 2)] {
            v[to] = v[to].wrapping_add(v[a].wrapping_mul(v[b]));
        }
    };
    stir(&mut v);
    v = v.map(|v| v ^ v >> 16);
    stir(&mut v);
    v.map(|v| (v >> 8) as f32 / (1 << 24) as f32)
}

fn sample(x: i32, z: i32, seed: u32, spacing: f32) -> (Vec2, Vec2) {
    let [a, b, c, d] = chances(x, z, seed);
    let p = (Vec2::new(x as f32, z as f32) + 0.5 + 0.7 * (Vec2::new(a, b) - 0.5)) * spacing;
    (p, p + (Vec2::new(c, d) - 0.5) * 2.0 * BLUR)
}

#[cfg(not(target_arch = "wasm32"))]
impl PlantKind3D {
    /// The same painted lattice and independent choices of position, size
    /// and angle as a live field, without its physics queries.
    pub(crate) fn crowns(&self, middle: Vec2, whole: Vec2, twin: u32, mut put: impl FnMut(Vec2, f32, f32, f32)) {
        let Some(lattice) = Lattice::in_field(self, middle, whole) else { return };
        let seed = seed_of(self.asset.as_str(), twin);
        let groups = Groups::new(self, seed);
        let paint = super::plant_field::PlantPaint::read(&self.painted);
        for z in -lattice.half.y..lattice.half.y {
            for x in -lattice.half.x..lattice.half.x {
                let (p, brush) = sample(x, z, seed, lattice.spacing);
                let there = paint.as_ref().and_then(|paint| paint.at(brush)).unwrap_or(self.density);
                let much = there.clamp(0.0, 1.0) * self.weight.min(1.0) * groups.at(p);
                let [chance, turn, ..] = chances(x, z, seed ^ 0x5bd1_e995);
                if chance >= much || p.abs().cmpgt(whole * 0.5).any() { continue }
                let [size, own, ..] = chances(x, z, seed ^ 0x1b87_3593);
                let scale = self.scale * (1.0 + self.scale_spread.clamp(0.0, 0.95) * (size * 2.0 - 1.0));
                put(middle + p, scale, turn * std::f32::consts::TAU, own);
            }
        }
    }
}

/// A number for a model that stays the same between two versions of the compiler (FNV-1a).
fn seed_of(asset: &str, twin: u32) -> u32 {
    asset.bytes().chain(twin.to_le_bytes()).fold(0x811c_9dc5, |sum: u32, byte| (sum ^ u32::from(byte)).wrapping_mul(0x0100_0193))
}

/// The place on Morton's curve of a cell.
fn along(cell: [i32; 2]) -> u64 {
    let apart = |v: i32| {
        let mut v = u64::from(v.max(0) as u32);
        for (shift, mask) in
            [(16, 0x0000_ffff_0000_ffff), (8, 0x00ff_00ff_00ff_00ff), (4, 0x0f0f_0f0f_0f0f_0f0f), (2, 0x3333_3333_3333_3333), (1, 0x5555_5555_5555_5555)]
        {
            v = (v | v << shift) & mask;
        }
        v
    };
    apart(cell[0]) | apart(cell[1]) << 1
}

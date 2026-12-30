//! Heights in metres on a grid, kept in tiles that are shared until one of them changes.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use glam::{IVec2, Vec2, Vec3};

/// Cells along a side of a tile, which is a file of its own.
pub const TILE: i32 = 256;
/// Cells along a side of a piece, which is drawn and collided with by itself.
pub const PIECE: i32 = 64;
/// Cells along a side of a block, the least that a step to undo keeps.
pub const BLOCK: i32 = 32;

const TILE_CORNERS: usize = (TILE * TILE) as usize;

/// Corners of the grid from `min` up to `max`, which isn't in it any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Area {
    pub min: IVec2,
    pub max: IVec2,
}

impl Area {
    pub const EMPTY: Self = Self { min: IVec2::MAX, max: IVec2::MIN };

    pub fn new(min: IVec2, max: IVec2) -> Self {
        Self { min, max }
    }

    /// The corners of a terrain of so many metres around its middle. It is made of whole pieces, as many on either side, so
    /// that nothing moves when its size changes.
    pub fn of_size(size: Vec2, cell: f32) -> Self {
        let half = (size / (2.0 * cell * PIECE as f32) - 1e-3).ceil().as_ivec2().max(IVec2::ONE) * PIECE;
        Self { min: -half, max: half + 1 }
    }

    /// All corners at most `radius` corners away from `middle`, and those around them that make it a square.
    pub fn around(middle: Vec2, radius: f32) -> Self {
        Self { min: (middle - radius).ceil().as_ivec2(), max: (middle + radius).floor().as_ivec2() + 1 }
    }

    pub fn is_empty(&self) -> bool {
        self.min.x >= self.max.x || self.min.y >= self.max.y
    }

    /// How many corners there are along x and z.
    pub fn size(&self) -> IVec2 {
        if self.is_empty() { IVec2::ZERO } else { self.max - self.min }
    }

    pub fn count(&self) -> usize {
        let size = self.size();
        size.x as usize * size.y as usize
    }

    pub fn contains(&self, corner: IVec2) -> bool {
        corner.cmpge(self.min).all() && corner.cmplt(self.max).all()
    }

    pub fn overlap(&self, other: &Self) -> Self {
        Self { min: self.min.max(other.min), max: self.max.min(other.max) }
    }

    pub fn join(&self, other: &Self) -> Self {
        match (self.is_empty(), other.is_empty()) {
            (true, _) => *other,
            (_, true) => *self,
            _ => Self { min: self.min.min(other.min), max: self.max.max(other.max) },
        }
    }

    pub fn grown(&self, by: i32) -> Self {
        if self.is_empty() { *self } else { Self { min: self.min - by, max: self.max + by } }
    }

    /// The squares of `side` corners that it touches, row after row.
    pub fn squares(&self, side: i32) -> impl Iterator<Item = IVec2> + use<> {
        let Self { min, max } = if self.is_empty() { Self::new(IVec2::ZERO, IVec2::ZERO) } else { self.squares_around(side) };
        (min.y..max.y).flat_map(move |z| (min.x..max.x).map(move |x| IVec2::new(x, z)))
    }

    /// The squares of [`squares`](Self::squares), as corners of a grid of them.
    pub fn squares_around(&self, side: i32) -> Self {
        let side = IVec2::splat(side);
        Self { min: self.min.div_euclid(side), max: (self.max - 1).div_euclid(side) + 1 }
    }

    /// The corners of a piece, with the row and the column that it shares with the next ones.
    pub fn of_piece(piece: IVec2) -> Self {
        Self { min: piece * PIECE, max: (piece + 1) * PIECE + 1 }
    }

    /// The pieces that look or feel different when these corners change. A corner on an edge belongs to the pieces on both sides,
    /// and the light on a corner goes by its neighbours too.
    pub fn pieces(&self) -> impl Iterator<Item = IVec2> + use<> {
        let cells = if self.is_empty() { *self } else { Self { min: self.min - 2, max: self.max + 1 } };
        cells.squares(PIECE)
    }
}

/// Where a ray meets the terrain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// How often the direction of the ray goes into the way.
    pub distance: f32,
    pub place: Vec3,
    /// Straight up from the triangle that was hit.
    pub normal: Vec3,
}

/// The heights of a terrain. Its corner 0, 0 is in the middle, and a cell is `cell` metres wide. Where nothing was ever
/// sculpted the height is 0 and nothing is kept.
///
/// A copy shares all tiles and costs next to nothing, so a worker can have one while a brush goes on.
#[derive(Clone, Debug)]
pub struct Heights {
    cell: f32,
    tiles: BTreeMap<(i32, i32), Arc<Tile>>,
    /// The cells without any ground, by their first corners. No file has them.
    holes: Arc<BTreeSet<(i32, i32)>>,
}

/// The heights of a tile, row after row.
#[derive(Clone, Debug, Default)]
pub struct Tile {
    heights: Vec<f32>,
    /// The lowest and the highest of them, once somebody has asked.
    range: OnceLock<(f32, f32)>,
}

impl std::ops::Deref for Tile {
    type Target = [f32];

    fn deref(&self) -> &[f32] {
        &self.heights
    }
}

impl Tile {
    fn new(heights: Vec<f32>) -> Self {
        Self { heights, range: OnceLock::new() }
    }

    fn range(&self) -> (f32, f32) {
        *self.range.get_or_init(|| range_of(&self.heights))
    }

    fn change(&mut self) -> &mut [f32] {
        self.range.take();
        &mut self.heights
    }
}

impl Default for Heights {
    fn default() -> Self {
        Self::new(0.5)
    }
}

/// Two are the same when all their corners are, whether or not a tile without any height is there.
impl PartialEq for Heights {
    fn eq(&self, other: &Self) -> bool {
        let same = |a: &Self, b: &Self| {
            a.tiles.iter().all(|(at, tile)| match b.tiles.get(at) {
                Some(other) => Arc::ptr_eq(tile, other) || tile[..] == other[..],
                None => is_flat(tile),
            })
        };
        self.cell == other.cell && self.holes == other.holes && same(self, other) && same(other, self)
    }
}

fn is_flat(heights: &[f32]) -> bool {
    heights.iter().all(|height| *height == 0.0)
}

fn range_of(heights: &[f32]) -> (f32, f32) {
    heights.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), height| (low.min(*height), high.max(*height)))
}

/// Whether the diagonal of a cell goes from the corner with the least x and z to the one with the most. It joins the two corners
/// that differ less, so that a ridge across the cells stays a ridge and doesn't become a saw.
pub fn diagonal(low: f32, high: f32, along_x: f32, along_z: f32) -> bool {
    (low - high).abs() < (along_x - along_z).abs()
}

impl Heights {
    /// Flat ground with cells of so many metres.
    pub fn new(cell: f32) -> Self {
        Self { cell: if cell.is_finite() { cell.max(0.01) } else { 0.5 }, tiles: BTreeMap::new(), holes: Arc::default() }
    }

    pub fn cell(&self) -> f32 {
        self.cell
    }

    /// Takes the ground away from these cells, each given by its corner with the least x and z, and gives it back to all others. It still
    /// has heights there, but no ray meets it and no [`Part`](crate::Part) has it.
    pub fn set_holes(&mut self, cells: BTreeSet<(i32, i32)>) {
        self.holes = Arc::new(cells);
    }

    /// Whether a cell has no ground.
    pub fn is_hole(&self, cell: IVec2) -> bool {
        self.holes.contains(&(cell.x, cell.y))
    }

    /// The same for a place in metres.
    pub fn is_hole_at(&self, place: Vec2) -> bool {
        !self.holes.is_empty() && self.is_hole((place / self.cell).floor().as_ivec2())
    }

    /// The corner that is nearest to a place in metres.
    pub fn corner(&self, place: Vec2) -> IVec2 {
        (place / self.cell).round().as_ivec2()
    }

    pub fn at(&self, corner: IVec2) -> f32 {
        let (tile, within) = tile_of(corner);
        self.tiles.get(&tile).map_or(0.0, |heights| heights[within])
    }

    /// The same heights with cells of another size. Files don't say how large they are.
    pub fn with_cell(mut self, cell: f32) -> Self {
        self.cell = Self::new(cell).cell;
        self
    }

    /// Row after row, from the least z on. `into` is emptied before.
    pub fn read(&self, area: Area, into: &mut Vec<f32>) {
        into.clear();
        into.resize(area.count(), 0.0);
        self.each_tile(area, |tile, part, offset| {
            let Some(heights) = self.tiles.get(&tile) else { return };
            for_rows(area, part, offset, |here, there| into[here].copy_from_slice(&heights[there]));
        });
    }

    /// The other way round. Tiles that are there neither before nor after it are not made.
    pub fn write(&mut self, area: Area, from: &[f32]) {
        assert_eq!(from.len(), area.count(), "as many heights as the area has corners");
        let mut tiles = std::mem::take(&mut self.tiles);
        self.each_tile(area, |tile, part, offset| {
            let mut flat = true;
            for_rows(area, part, offset, |here, _| flat &= is_flat(&from[here]));
            if flat && !tiles.contains_key(&tile) {
                return;
            }
            let tile = tiles.entry(tile).or_insert_with(|| Arc::new(Tile::new(vec![0.0; TILE_CORNERS])));
            let heights = Arc::make_mut(tile).change();
            for_rows(area, part, offset, |here, there| heights[there].copy_from_slice(&from[here]));
        });
        self.tiles = tiles;
    }

    /// Calls `each` with every tile that `area` touches, what of the area is in it, and the first corner of the tile.
    fn each_tile(&self, area: Area, mut each: impl FnMut((i32, i32), Area, IVec2)) {
        for tile in area.squares(TILE) {
            let offset = tile * TILE;
            each((tile.x, tile.y), area.overlap(&Area::new(offset, offset + TILE)), offset);
        }
    }

    /// The corners that have another height in `other`, as one square around them. The size of the cells doesn't count. Tiles
    /// that both share cost nothing.
    pub fn differs(&self, other: &Self) -> Area {
        let mut all = Area::EMPTY;
        for at in self.tiles.keys().chain(other.tiles.keys().filter(|at| !self.tiles.contains_key(at))) {
            let (own, its) = (self.tiles.get(at), other.tiles.get(at));
            if own.zip(its).is_some_and(|(own, its)| Arc::ptr_eq(own, its)) {
                continue;
            }
            let height = |tile: Option<&Arc<Tile>>, number: usize| tile.map_or(0.0, |tile| tile[number]);
            let side = TILE as usize;
            for row in 0..side {
                let is_other = |column: &usize| height(own, row * side + column) != height(its, row * side + column);
                let Some(first) = (0..side).find(is_other) else { continue };
                let last = (0..side).rev().find(is_other).unwrap_or(first);
                let from = IVec2::new(at.0, at.1) * TILE + IVec2::new(first as i32, row as i32);
                all = all.join(&Area::new(from, from + IVec2::new((last - first) as i32 + 1, 1)));
            }
        }
        all
    }

    /// The tiles that are there, by their place, in a fixed order.
    pub fn tiles(&self) -> impl Iterator<Item = (IVec2, &Arc<Tile>)> {
        self.tiles.iter().map(|(&(x, z), heights)| (IVec2::new(x, z), heights))
    }

    pub fn tile(&self, at: IVec2) -> Option<&Arc<Tile>> {
        self.tiles.get(&(at.x, at.y))
    }

    /// Rebuilds the sum of a base and its sparse height differences, only where the inputs changed.
    pub fn blend_layers(&mut self, base: &Self, layers: &[(&Self, f32)], changed: Option<Area>) {
        self.holes.clone_from(&base.holes);
        let keys: BTreeSet<_> = match changed {
            Some(area) => area.squares(TILE).map(|at| (at.x, at.y)).collect(),
            None => self.tiles.keys().chain(base.tiles.keys())
                .chain(layers.iter().flat_map(|(layer, _)| layer.tiles.keys())).copied().collect(),
        };
        for key in keys {
            let start = base.tiles.get(&key);
            let deltas: Vec<_> = layers.iter().filter_map(|(layer, strength)| Some((layer.tiles.get(&key)?, *strength))).collect();
            if deltas.is_empty() {
                if let Some(tile) = start {
                    self.tiles.insert(key, tile.clone());
                } else {
                    self.tiles.remove(&key);
                }
                continue;
            }
            let mut heights = start.map_or_else(|| vec![0.0; TILE_CORNERS], |tile| tile.heights.clone());
            for (delta, strength) in deltas {
                for (height, delta) in heights.iter_mut().zip(delta.iter()) {
                    *height += *delta * strength;
                }
            }
            self.put_tile(IVec2::new(key.0, key.1), heights);
        }
    }

    /// Takes in the heights of a file. One without any height leaves no tile.
    pub fn put_tile(&mut self, at: IVec2, heights: Vec<f32>) {
        assert_eq!(heights.len(), TILE_CORNERS, "a whole tile");
        if is_flat(&heights) {
            self.tiles.remove(&(at.x, at.y));
        } else {
            self.tiles.insert((at.x, at.y), Arc::new(Tile::new(heights)));
        }
    }

    /// Forgets the tiles in `area` that have no height any more, so that they get no file.
    pub fn tidy(&mut self, area: Area) {
        for tile in area.squares(TILE) {
            if self.tiles.get(&(tile.x, tile.y)).is_some_and(|heights| is_flat(heights)) {
                self.tiles.remove(&(tile.x, tile.y));
            }
        }
    }

    /// The lowest and the highest corner of `area`.
    pub fn range(&self, area: Area) -> (f32, f32) {
        let mut range = (f32::INFINITY, f32::NEG_INFINITY);
        self.each_tile(area, |tile, part, offset| match self.tiles.get(&tile) {
            _ if part.is_empty() => {}
            Some(tile) => {
                let mut take = |(low, high): (f32, f32)| range = (range.0.min(low), range.1.max(high));
                if part.size() == IVec2::splat(TILE) {
                    take(tile.range());
                } else {
                    for_rows(area, part, offset, |_, there| take(range_of(&tile[there])));
                }
            }
            None => range = (range.0.min(0.0), range.1.max(0.0)),
        });
        if range.0 <= range.1 { range } else { (0.0, 0.0) }
    }

    /// The heights at the corners of the cell that begins at `corner`: there, one further along x, one along z, and both.
    fn cell_at(&self, corner: IVec2) -> [f32; 4] {
        let (tile, within) = tile_of(corner);
        let inside = corner.rem_euclid(IVec2::splat(TILE)).cmplt(IVec2::splat(TILE - 1)).all();
        if inside {
            let Some(heights) = self.tiles.get(&tile) else { return [0.0; 4] };
            let below = within + TILE as usize;
            return [heights[within], heights[within + 1], heights[below], heights[below + 1]];
        }
        [IVec2::ZERO, IVec2::X, IVec2::Y, IVec2::ONE].map(|step| self.at(corner + step))
    }

    /// The height at a place in metres, on the very triangles that are drawn.
    pub fn height_at(&self, place: Vec2) -> f32 {
        let place = place / self.cell;
        let low = place.floor();
        on_cell(self.cell_at(low.as_ivec2()), place - low).0
    }

    /// Straight up from the triangle at a place in metres.
    pub fn normal_at(&self, place: Vec2) -> Vec3 {
        let place = place / self.cell;
        let low = place.floor();
        let slope = on_cell(self.cell_at(low.as_ivec2()), place - low).1 / self.cell;
        Vec3::new(-slope.x, 1.0, -slope.y).normalize()
    }

    /// Where a ray meets the terrain first, from above or from below. `along` needn't be of length 1, and `most` says how
    /// often it goes into the way at most. Only cells whose corners are in `within` count.
    pub fn ray(&self, from: Vec3, along: Vec3, most: f32, within: Area) -> Option<Hit> {
        if within.size().min_element() < 2 || !(from.is_finite() && along.is_finite()) {
            return None;
        }
        // A cell belongs to its first corner. In cells all sides of the grid are whole numbers.
        let cells = Area { max: within.max - 1, ..within };
        let ray = Ray {
            from,
            along,
            start: Vec2::new(from.x, from.z) / self.cell,
            way: Vec2::new(along.x, along.z) / self.cell,
        };
        let (enter, leave) = ray.over(cells, (0.0, most))?;
        // Over the tiles first. Most of the way of most rays is through the air, or far below the ground.
        ray.walk(TILE, cells.squares_around(TILE), (enter, leave), |tile, at, next| {
            let own = Area::new(tile * TILE, (tile + 1) * TILE).overlap(&cells);
            let (bottom, top) = self.range(Area { max: own.max + 1, ..own });
            let (enter, leave) = ray.between(bottom, top, (at, next))?;
            ray.walk(1, own, (enter, leave), |cell, at, next| {
                if self.is_hole(cell) { None } else { self.ray_in_cell(&ray, cell, at, next) }
            })
        })
        .filter(|hit| hit.distance <= most)
    }

    /// The part of a ray over one cell. Seen along it the ground is a line with at most one bend, at the diagonal, so it is
    /// enough to compare the heights at the two ends and there. Nothing can slip through between two triangles.
    fn ray_in_cell(&self, ray: &Ray, cell: IVec2, at: f32, next: f32) -> Option<Hit> {
        let (corners, from, along) = (self.cell_at(cell), ray.from, ray.along);
        let place = |t: f32| {
            let p = from + along * t;
            ((Vec2::new(p.x, p.z) / self.cell - cell.as_vec2()).clamp(Vec2::ZERO, Vec2::ONE), p.y)
        };
        let above = |t: f32| {
            let (p, y) = place(t);
            y - on_cell(corners, p).0
        };
        let ((a, _), (b, _)) = (place(at), place(next));
        // How far each end is beyond the diagonal, whichever of the two it is.
        let beyond = |p: Vec2| if is_rising(corners) { p.x - p.y } else { p.x + p.y - 1.0 };
        let (first, second) = (beyond(a), beyond(b));
        let bend = (first * second < 0.0).then(|| at + (next - at) * first / (first - second));
        let mut start = (at, above(at));
        for end in bend.into_iter().chain([next]) {
            let height = above(end);
            if start.1 == 0.0 || start.1 * height <= 0.0 {
                let share = if start.1 == height { 0.0 } else { start.1 / (start.1 - height) };
                let distance = start.0 + (end - start.0) * share;
                let slope = {
                    // Within the triangle, and not on its edge where the other one could answer.
                    let (p, _) = place(start.0 + (end - start.0) * 0.5);
                    on_cell(corners, p).1 / self.cell
                };
                let normal = Vec3::new(-slope.x, 1.0, -slope.y).normalize();
                return Some(Hit { distance, place: from + along * distance, normal });
            }
            start = (end, height);
        }
        None
    }

    /// Exchanges the heights of a patch with those that are there, so a second time undoes the first.
    pub fn swap(&mut self, patch: &mut Patch) {
        let mut there = Vec::new();
        for (block, heights) in &mut patch.blocks {
            let area = block_corners(*block);
            self.read(area, &mut there);
            self.write(area, heights);
            std::mem::swap(&mut there, heights);
        }
        self.tidy(patch.area());
    }

    /// What of `area` is different from `before`, which is how it was. `None` when nothing is.
    pub fn patch(&self, before: &Self, area: Area) -> Option<Patch> {
        let (mut old, mut new) = (Vec::new(), Vec::new());
        let mut blocks = Vec::new();
        for block in area.squares(BLOCK) {
            let corners = block_corners(block);
            before.read(corners, &mut old);
            self.read(corners, &mut new);
            if old != new {
                blocks.push((block, std::mem::take(&mut old)));
            }
        }
        (!blocks.is_empty()).then_some(Patch { blocks })
    }
}

/// A ray, and the same seen from above, in cells.
struct Ray {
    from: Vec3,
    along: Vec3,
    start: Vec2,
    way: Vec2,
}

impl Ray {
    /// Which part of the way `part` is over some cells. `None` if none is.
    fn over(&self, cells: Area, part: (f32, f32)) -> Option<(f32, f32)> {
        let (low, high) = (cells.min.as_vec2(), cells.max.as_vec2());
        let part = clip(self.start.x, self.way.x, (low.x, high.x), part)?;
        clip(self.start.y, self.way.y, (low.y, high.y), part)
    }

    /// Which part of it is between two heights.
    fn between(&self, bottom: f32, top: f32, part: (f32, f32)) -> Option<(f32, f32)> {
        clip(self.from.y, self.along.y, (bottom, top), part)
    }

    /// Calls `each` with every square of `side` cells that is under this part of the way, one after the other, and with the
    /// part that is over it, until it has an answer. `squares` are those that count.
    fn walk(
        &self,
        side: i32,
        squares: Area,
        (mut at, leave): (f32, f32),
        mut each: impl FnMut(IVec2, f32, f32) -> Option<Hit>,
    ) -> Option<Hit> {
        let wide = side as f32;
        let step = IVec2::new(if self.way.x > 0.0 { 1 } else { -1 }, if self.way.y > 0.0 { 1 } else { -1 });
        let first = (self.start + self.way * at) / wide;
        let mut square = first.floor().as_ivec2().clamp(squares.min, squares.max - 1);
        loop {
            // When it leaves this square, by either side.
            let side = |square: i32, step: i32, start: f32, way: f32| {
                if way == 0.0 { f32::INFINITY } else { ((square + step.max(0)) as f32 * wide - start) / way }
            };
            let x = side(square.x, step.x, self.start.x, self.way.x);
            let z = side(square.y, step.y, self.start.y, self.way.y);
            let next = x.min(z).min(leave).max(at);
            if let Some(hit) = each(square, at, next) {
                return Some(hit);
            }
            if next >= leave {
                return None;
            }
            if x < z { square.x += step.x } else { square.y += step.y }
            if !squares.contains(square) {
                return None;
            }
            at = next;
        }
    }
}

/// The part of a way that is between two sides. A little more than that, because rounding must not take away a ray that only
/// touches flat ground.
fn clip(at: f32, by: f32, (low, high): (f32, f32), (enter, leave): (f32, f32)) -> Option<(f32, f32)> {
    let slack = 1e-5 * (1.0 + at.abs().max(low.abs()).max(high.abs()));
    if by == 0.0 {
        return (at >= low - slack && at <= high + slack).then_some((enter, leave));
    }
    let (a, b) = ((low - slack - at) / by, (high + slack - at) / by);
    let (enter, leave) = (enter.max(a.min(b)), leave.min(a.max(b)));
    (enter <= leave).then_some((enter, leave))
}

/// The corners that belong to a block alone, without the last row and column, which are the next one's.
fn block_corners(block: IVec2) -> Area {
    Area::new(block * BLOCK, (block + 1) * BLOCK)
}

/// One step that can be undone: the heights of the blocks that it changed, as they are on the other side of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    blocks: Vec<(IVec2, Vec<f32>)>,
}

impl Patch {
    /// All corners that may be other ones after [`Heights::swap`].
    pub fn area(&self) -> Area {
        self.blocks.iter().fold(Area::EMPTY, |area, (block, _)| area.join(&block_corners(*block)))
    }

    /// The tiles that it changes, whose files are other ones then.
    pub fn tiles(&self) -> impl Iterator<Item = IVec2> + use<> {
        let mut tiles: Vec<_> = self.blocks.iter().map(|(block, _)| block.div_euclid(IVec2::splat(TILE / BLOCK))).collect();
        tiles.sort_unstable_by_key(|tile| (tile.x, tile.y));
        tiles.dedup();
        tiles.into_iter()
    }

    /// What it takes in memory.
    pub fn bytes(&self) -> usize {
        self.blocks.iter().map(|(_, heights)| size_of_val(heights.as_slice()) + size_of::<(IVec2, Vec<f32>)>()).sum()
    }
}

fn tile_of(corner: IVec2) -> ((i32, i32), usize) {
    let (tile, within) = (corner.div_euclid(IVec2::splat(TILE)), corner.rem_euclid(IVec2::splat(TILE)));
    ((tile.x, tile.y), (within.y * TILE + within.x) as usize)
}

/// Where each row of `part` is, in `area` and in the tile that begins at `offset`.
fn for_rows(area: Area, part: Area, offset: IVec2, mut each: impl FnMut(std::ops::Range<usize>, std::ops::Range<usize>)) {
    if part.is_empty() {
        return;
    }
    let (wide, width) = (area.size().x as usize, part.size().x as usize);
    let (here, there) = (part.min - area.min, part.min - offset);
    for row in 0..part.size().y {
        let here = (here.y + row) as usize * wide + here.x as usize;
        let there = ((there.y + row) * TILE + there.x) as usize;
        each(here..here + width, there..there + width);
    }
}

fn is_rising([low, along_x, along_z, high]: [f32; 4]) -> bool {
    diagonal(low, high, along_x, along_z)
}

/// The height at a place within a cell, and how much it rises for one cell along x and z.
pub fn on_cell(corners: [f32; 4], at: Vec2) -> (f32, Vec2) {
    let [low, along_x, along_z, high] = corners;
    if is_rising(corners) {
        let slope = if at.x >= at.y {
            Vec2::new(along_x - low, high - along_x)
        } else {
            Vec2::new(high - along_z, along_z - low)
        };
        (low + slope.dot(at), slope)
    } else if at.x + at.y <= 1.0 {
        let slope = Vec2::new(along_x - low, along_z - low);
        (low + slope.dot(at), slope)
    } else {
        let slope = Vec2::new(high - along_z, high - along_x);
        (high + slope.dot(at - 1.0), slope)
    }
}

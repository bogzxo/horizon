//! The words of one cluster inside its page (plan section 4.4), written and read in one place. The
//! reading half does the same arithmetic as `geometry.wgsl`, so a position decodes to the same bits.

use glam::{Vec2, Vec3};
use horizon_mesh3d::rig::Influence;

use crate::gpu::{
    BONES_SHIFT, CLUSTER_BONES, CLUSTER_BRICKS, CLUSTER_COLORS, CLUSTER_ONE_SLOT, CLUSTER_SWAYS, GpuClusterHeader, MAX_TRIANGLES,
    MAX_VERTICES, PLACE_SHIFT,
};

/// `grid_origin.xyz`, `grid_step`, `uv_min.xy`, `uv_extent.xy`.
pub const PREFIX_WORDS: usize = 8;
/// The largest coordinate on a mesh's grid, 21 bits.
pub const GRID_MAX: u32 = (1 << 21) - 1;

/// Marks shape deltas in the cluster or named shapes in the mesh. For plants this bit belongs to the wind scale.
pub const SHAPES_BIT: u32 = 1 << 25;
/// In a shaped cluster, the high twelve bits of the on-disk group hold the number of sparse deltas.
pub(crate) const SHAPE_COUNT_SHIFT: u32 = 20;
/// Target index, position in signed grid steps, then the floating point normal and tangent deltas.
pub(crate) const SHAPE_WORDS: usize = 10;
pub(crate) type ShapeDelta = [u32; SHAPE_WORDS];

/// Which of the three attributes a row can change, starting with position.
pub(crate) fn shape_columns(row: &[ShapeDelta]) -> u32 {
    let mut columns = 0;
    for delta in row {
        for (part, values) in delta[1..].as_chunks::<3>().0.iter().enumerate() {
            if *values != [0; 3] {
                columns |= 1 << part;
            }
        }
    }
    columns
}

pub const fn has_shapes(layout: u32) -> bool {
    layout & (SHAPES_BIT | CLUSTER_SWAYS) == SHAPES_BIT
}

pub(crate) const fn shape_words(vertices: usize, deltas: usize) -> usize {
    if deltas == 0 { 0 } else { vertices + deltas * SHAPE_WORDS }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PayloadVertex {
    /// Steps from the mesh's grid origin, each at most [`GRID_MAX`].
    pub grid: [u32; 3],
    /// Unit length.
    pub normal: Vec3,
    pub uv: Vec2,
    /// Used only when the cluster is written with colours.
    pub color: [u8; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayloadTriangle {
    /// Places in the cluster's own vertex list.
    pub vertices: [u8; 3],
    pub material_slot: u8,
}

/// How the wind moves a place of a plant. The first three say how much, the others when.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SwayWord {
    /// 0 to 127: with the stem, more towards the top.
    pub stem: u32,
    /// 0 to 127: with its branch, more towards the end of it.
    pub branch: u32,
    /// 0 to 63: around the place where the leaf hangs.
    pub leaf: u32,
    /// 0 to 63, the same for a whole branch and all that hangs on it.
    pub branch_phase: u32,
    /// 0 to 63, the same for a whole leaf.
    pub leaf_phase: u32,
}

impl SwayWord {
    /// How much of all three movements together a place takes part in, from 0 to 255 and rounded up.
    pub fn strength(self) -> u8 {
        // 85 of 255 for each. 8001 is 127 times 63.
        (((self.stem + self.branch) * 63 + self.leaf * 127) * 85).div_ceil(8001) as u8
    }
}

/// `stem | branch << 7 | leaf << 14 | branch_phase << 20 | leaf_phase << 26`.
pub const fn sway_word(sway: SwayWord) -> u32 {
    sway.stem | sway.branch << 7 | sway.leaf << 14 | sway.branch_phase << 20 | sway.leaf_phase << 26
}

pub const fn read_sway_word(word: u32) -> SwayWord {
    SwayWord {
        stem: word & 127,
        branch: word >> 7 & 127,
        leaf: word >> 14 & 63,
        branch_phase: word >> 20 & 63,
        leaf_phase: word >> 26,
    }
}

/// Words behind the prefix of a packed cluster: the least place of its vertices on the grid, 21 bits an axis, and then five
/// bits each for how many bits x and y take, and from bit 16 on the material slot of all triangles.
pub const PACKED_WORDS: usize = 3;
/// Bits of a triangle whose material slot stands with the cluster.
const TRIANGLE_BITS: usize = 18;

/// The bits of `layout_bits` for a cluster that is written packed, or 0 if that would save nothing. Its vertices count from
/// the least of them on each axis and take only the bits they need, one after the other. The places stay the same to the last
/// step of the grid, so clusters side by side fit together whether they are packed or not.
pub fn packed_layout(grids: impl Iterator<Item = [u32; 3]>, slots: impl Iterator<Item = u8>) -> u32 {
    let (mut vertices, mut lo, mut hi) = (0, [u32::MAX; 3], [0; 3]);
    for grid in grids {
        vertices += 1;
        for axis in 0..3 {
            (lo[axis], hi[axis]) = (lo[axis].min(grid[axis]), hi[axis].max(grid[axis]));
        }
    }
    let (mut triangles, mut first, mut is_one) = (0, None, true);
    for slot in slots {
        triangles += 1;
        is_one &= *first.get_or_insert(slot) == slot;
    }
    if vertices == 0 {
        return 0;
    }
    let bits: u32 = widths(lo, hi).iter().sum();
    let packed = bits.max(1) << PLACE_SHIFT | if is_one { CLUSTER_ONE_SLOT } else { 0 };
    if cluster_words(vertices, triangles, packed) < cluster_words(vertices, triangles, 0) { packed } else { 0 }
}

/// Bits that hold what lies between two places on each axis.
fn widths(lo: [u32; 3], hi: [u32; 3]) -> [u32; 3] {
    [0, 1, 2].map(|axis| u32::BITS - (hi[axis] - lo[axis]).leading_zeros())
}

const fn place_bits(layout_bits: u32) -> usize {
    (layout_bits >> PLACE_SHIFT) as usize
}

/// Words from the prefix to the attributes.
const fn place_words(vertices: usize, layout_bits: u32) -> usize {
    match place_bits(layout_bits) {
        0 => vertices * 2,
        bits => PACKED_WORDS + (vertices * bits).div_ceil(32),
    }
}

/// Words a cluster takes with these `layout_bits`, which may be no more than its attribute words a vertex.
pub const fn cluster_words(vertices: usize, triangles: usize, layout_bits: u32) -> usize {
    let has_one_slot = layout_bits & CLUSTER_ONE_SLOT != 0;
    let triangles = if has_one_slot { (triangles * TRIANGLE_BITS).div_ceil(32) } else { triangles };
    PREFIX_WORDS + place_words(vertices, layout_bits) + vertices * (layout_bits & 255) as usize + triangles
}

/// Puts numbers of a few bits one after the other.
struct BitWriter<'a> {
    out: &'a mut Vec<u32>,
    held: u64,
    count: u32,
}

impl BitWriter<'_> {
    /// `value` has no more than `bits`, which are 32 at most.
    fn put(&mut self, value: u32, bits: u32) {
        self.held |= u64::from(value) << self.count;
        self.count += bits;
        if self.count >= 32 {
            self.out.push(self.held as u32);
            self.held >>= 32;
            self.count -= 32;
        }
    }
    fn end(self) {
        if self.count > 0 {
            self.out.push(self.held as u32);
        }
    }
}

/// `count` bits from bit `at` of `words` on, 32 at most.
fn bits_at(words: &[u32], at: usize, count: usize) -> u32 {
    let word = |at: usize| u64::from(words.get(at).copied().unwrap_or(0));
    let both = word(at / 32) | word(at / 32 + 1) << 32;
    (both >> (at % 32) & ((1 << count) - 1)) as u32
}

/// Triangles that stand for one brick: X, Y and Z, each facing up its axis and then down.
pub const BRICK_TRIANGLES: usize = 6;
/// Words behind the triangles: where the lattice starts and the size of a cell, and then for each brick.
const LATTICE_WORDS: usize = 4;
pub(crate) const BRICK_WORDS: usize = 5;

/// Words a cluster of bricks takes, see `brick.rs`.
pub(crate) const fn brick_cluster_words(bricks: usize, attributes: u32) -> usize {
    cluster_words(bricks * 4, bricks * BRICK_TRIANGLES, attributes) + LATTICE_WORDS + bricks * BRICK_WORDS
}

/// Words a cluster takes in its page, using the original on-disk header.
pub const fn words_of(header: &GpuClusterHeader) -> usize {
    let [vertices, triangles, ..] = header.counts;
    if header.layout_bits & CLUSTER_BRICKS == 0 {
        cluster_words(vertices as usize, triangles as usize, header.layout_bits)
            + if has_shapes(header.layout_bits) {
                shape_words(vertices as usize, (header.group >> SHAPE_COUNT_SHIFT) as usize)
            } else {
                0
            }
    } else {
        brick_cluster_words(vertices as usize / 4, header.layout_bits & 255)
    }
}

/// Verify that every vertex's directory entry leads to its distinct targets in the cluster's own payload.
pub(crate) fn shape_rows_are_sound(words: &[u32], header: &GpuClusterHeader, targets: usize) -> bool {
    let [vertices, triangles, ..] = header.counts.map(usize::from);
    let base = cluster_words(vertices, triangles, header.layout_bits);
    let count = (header.group >> SHAPE_COUNT_SHIFT) as usize;
    let Some(tail) = words.get(base..base + shape_words(vertices, count)).filter(|_| count != 0 && targets != 0) else {
        return false;
    };
    let (directory, data) = tail.split_at(vertices);
    let (deltas, _) = data.as_chunks::<SHAPE_WORDS>();
    let mut next = 0;
    for &row in directory {
        let first = (row & 0xffff) as usize;
        let end = first + ((row >> 16) & 255) as usize;
        let Some(deltas) = deltas.get(first..end).filter(|_| first == next) else {
            return false;
        };
        if row >> 24 != shape_columns(deltas) || !deltas.is_sorted_by(|a, b| a[0] < b[0])
            || deltas.iter().any(|entry| entry[0] as usize >= targets || !entry[4..].iter().all(|n| f32::from_bits(*n).is_finite()))
        {
            return false;
        }
        next = end;
    }
    next == count
}

/// The part of `GpuClusterHeader::layout_bits` that says what a vertex has. Bits 0 to 7 are its attribute words.
pub const fn vertex_layout(colors: bool, sways: bool) -> u32 {
    let (color, sway) = (if colors { 1 | CLUSTER_COLORS } else { 0 }, if sways { 1 | CLUSTER_SWAYS } else { 0 });
    // Only the two lowest bits add up.
    2 + (color & 1) + (sway & 1) | (color | sway) & !1
}

/// The same for a mesh with bones, of which there are 1 to 256.
pub const fn bone_layout(colors: bool, bones: u32) -> u32 {
    vertex_layout(colors, false) + 2 | CLUSTER_BONES | (bones - 1 & 255) << BONES_SHIFT
}

/// How many bones the vertices of a cluster or a mesh with these bits may name.
pub const fn bones_of(layout_bits: u32) -> u32 {
    if layout_bits & CLUSTER_BONES == 0 { 0 } else { (layout_bits >> BONES_SHIFT & 255) + 1 }
}

/// The two words that say which bones a vertex goes with.
pub const fn bone_words(influence: Influence) -> [u32; 2] {
    [u32::from_le_bytes(influence.bones), u32::from_le_bytes(influence.weights)]
}

/// Appends a cluster to `out`. Of `layout_bits` the bits of [`vertex_layout`] and [`packed_layout`] count. `last` has the last words of each vertex: one from [`sway_word`], two from
/// [`bone_words`], or none at all.
///
/// # Panics
///
/// If the cluster holds more vertices or triangles than the format allows, or a triangle or a grid
/// coordinate is out of range.
pub fn write_cluster(
    grid_origin: [f32; 3],
    grid_step: f32,
    vertices: &[PayloadVertex],
    triangles: &[PayloadTriangle],
    layout_bits: u32,
    last: &[u32],
    out: &mut Vec<u32>,
) {
    assert!(last.is_empty() || last.len().is_multiple_of(vertices.len()));
    let each = last.len() / vertices.len().max(1);
    assert!(vertices.len() <= MAX_VERTICES as usize && triangles.len() <= MAX_TRIANGLES as usize);
    let (uv_min, uv_max) = vertices.iter().fold((Vec2::MAX, Vec2::MIN), |(lo, hi), v| (lo.min(v.uv), hi.max(v.uv)));
    let (uv_min, uv_extent) = if vertices.is_empty() { (Vec2::ZERO, Vec2::ZERO) } else { (uv_min, uv_max - uv_min) };
    out.extend(grid_origin.map(f32::to_bits));
    out.extend([grid_step, uv_min.x, uv_min.y, uv_extent.x, uv_extent.y].map(f32::to_bits));
    assert!(vertices.iter().flat_map(|v| v.grid).all(|v| v <= GRID_MAX), "a vertex is off its mesh's grid");
    let two_words = |[x, y, z]: [u32; 3]| [x | y << 21, y >> 11 | z << 10];
    if place_bits(layout_bits) == 0 {
        out.extend(vertices.iter().flat_map(|v| two_words(v.grid)));
    } else {
        let lo = vertices.iter().fold([GRID_MAX; 3], |lo, v| [0, 1, 2].map(|axis| lo[axis].min(v.grid[axis])));
        let hi = vertices.iter().fold([0; 3], |hi, v| [0, 1, 2].map(|axis| hi[axis].max(v.grid[axis])));
        let [x, y, _] = widths(lo, hi);
        let z = place_bits(layout_bits) as u32 - x - y;
        out.extend(two_words(lo));
        out.push(x | y << 5 | triangles.first().map_or(0, |t| u32::from(t.material_slot)) << 16);
        let mut places = BitWriter { out: &mut *out, held: 0, count: 0 };
        for vertex in vertices {
            for (axis, bits) in [x, y, z].into_iter().enumerate() {
                places.put(vertex.grid[axis] - lo[axis], bits);
            }
        }
        places.end();
    }
    for (place, vertex) in vertices.iter().enumerate() {
        out.push(octahedral(vertex.normal));
        let share = |value: f32, extent: f32| if extent > 0.0 { value / extent } else { 0.0 };
        let from = vertex.uv - uv_min;
        out.push(unorm16(share(from.x, uv_extent.x)) | unorm16(share(from.y, uv_extent.y)) << 16);
        if layout_bits & CLUSTER_COLORS != 0 {
            out.push(u32::from_le_bytes(vertex.color));
        }
        out.extend(&last[place * each..(place + 1) * each]);
    }
    let corners = |triangle: &PayloadTriangle| {
        let [a, b, c] = triangle.vertices.map(u32::from);
        assert!(a.max(b).max(c) < vertices.len() as u32, "a triangle names a vertex its cluster lacks");
        a | b << 6 | c << 12
    };
    if layout_bits & CLUSTER_ONE_SLOT == 0 {
        out.extend(triangles.iter().map(|t| corners(t) | u32::from(t.material_slot) << 18));
    } else {
        let mut packed = BitWriter { out, held: 0, count: 0 };
        triangles.iter().for_each(|t| packed.put(corners(t), TRIANGLE_BITS as u32));
        packed.end();
    }
}

fn unorm16(value: f32) -> u32 {
    (value.clamp(0.0, 1.0) * 65_535.0).round() as u32
}

fn snorm16(value: f32) -> u32 {
    u32::from(((value.clamp(-1.0, 1.0) * 32_767.0).round() as i16) as u16)
}

/// A unit vector as `snorm16x2`, as `unpack2x16snorm` reads it.
pub fn octahedral(normal: Vec3) -> u32 {
    let n = normal / (normal.x.abs() + normal.y.abs() + normal.z.abs()).max(f32::MIN_POSITIVE);
    let sign = |v: f32| if v >= 0.0 { 1.0 } else { -1.0 };
    let (x, y) = if n.z >= 0.0 { (n.x, n.y) } else { ((1.0 - n.y.abs()) * sign(n.x), (1.0 - n.x.abs()) * sign(n.y)) };
    snorm16(x) | snorm16(y) << 16
}

/// The inverse of [`octahedral`].
pub fn from_octahedral(word: u32) -> Vec3 {
    let part = |bits: u32| (f32::from(bits as u16 as i16) / 32_767.0).max(-1.0);
    let (x, y) = (part(word), part(word >> 16));
    let z = 1.0 - x.abs() - y.abs();
    let fold = (-z).max(0.0);
    let toward = |v: f32| if v >= 0.0 { v - fold } else { v + fold };
    Vec3::new(toward(x), toward(y), z).normalize()
}

/// Reads one cluster.
#[derive(Clone, Copy, Debug)]
pub struct ClusterReader<'a> {
    words: &'a [u32],
    vertices: usize,
    triangles: usize,
    attributes: usize,
    layout: u32,
}

impl<'a> ClusterReader<'a> {
    /// `words` starts at the cluster's prefix, see `NaniteMesh::cluster_words`. `None` if they end too early.
    pub fn new(words: &'a [u32], header: &GpuClusterHeader) -> Option<Self> {
        let [vertices, triangles, ..] = header.counts.map(usize::from);
        let attributes = (header.layout_bits & 255) as usize;
        let needed = cluster_words(vertices, triangles, header.layout_bits);
        (attributes >= 2).then_some(())?;
        Some(Self { words: words.get(..needed)?, vertices, triangles, attributes, layout: header.layout_bits })
    }
    pub fn vertex_count(&self) -> usize {
        self.vertices
    }
    pub fn triangle_count(&self) -> usize {
        self.triangles
    }
    fn float(&self, at: usize) -> f32 {
        f32::from_bits(self.words[at])
    }
    /// The bits that x, y and z take in a packed cluster. `None` if they can't be right.
    fn widths(&self) -> Option<[usize; 3]> {
        let word = self.words[PREFIX_WORDS + 2] as usize;
        let [x, y] = [word & 31, word >> 5 & 31];
        let z = place_bits(self.layout).checked_sub(x + y)?;
        (x.max(y).max(z) <= 21).then_some([x, y, z])
    }
    /// Whether the places can be read at all, and all of them are on the grid. Only the bytes of a damaged file are not.
    pub fn has_places(&self) -> bool {
        place_bits(self.layout) == 0
            || self.widths().is_some() && (0..self.vertices).all(|v| self.grid(v).iter().all(|v| *v <= GRID_MAX))
    }
    pub fn grid(&self, vertex: usize) -> [u32; 3] {
        let two_words = |at: usize| {
            let [a, b] = [self.words[at], self.words[at + 1]];
            [a & 0x1f_ffff, a >> 21 | (b & 0x3ff) << 11, b >> 10 & 0x1f_ffff]
        };
        if place_bits(self.layout) == 0 {
            return two_words(PREFIX_WORDS + vertex * 2);
        }
        let (lo, widths) = (two_words(PREFIX_WORDS), self.widths().unwrap_or_default());
        let mut at = vertex * place_bits(self.layout);
        let mut place = lo;
        for (place, width) in place.iter_mut().zip(widths) {
            *place += bits_at(&self.words[PREFIX_WORDS + PACKED_WORDS..], at, width);
            at += width;
        }
        place
    }
    pub fn position(&self, vertex: usize) -> Vec3 {
        let q = self.grid(vertex).map(|v| v as f32);
        Vec3::new(self.float(0), self.float(1), self.float(2)) + Vec3::from(q) * self.float(3)
    }
    fn attribute(&self, vertex: usize, word: usize) -> u32 {
        self.words[PREFIX_WORDS + place_words(self.vertices, self.layout) + vertex * self.attributes + word]
    }
    pub fn normal(&self, vertex: usize) -> Vec3 {
        from_octahedral(self.attribute(vertex, 0))
    }
    pub fn uv(&self, vertex: usize) -> Vec2 {
        let word = self.attribute(vertex, 1);
        let share = Vec2::new((word & 0xffff) as f32, (word >> 16) as f32) / 65_535.0;
        Vec2::new(self.float(4), self.float(5)) + share * Vec2::new(self.float(6), self.float(7))
    }
    /// The last attribute word of a vertex, which is its wind word where the cluster has one.
    pub fn last_word(&self, vertex: usize) -> u32 {
        self.attribute(vertex, self.attributes - 1)
    }
    pub fn color(&self, vertex: usize) -> Option<[u8; 4]> {
        (self.layout & CLUSTER_COLORS != 0).then(|| self.attribute(vertex, 2).to_le_bytes())
    }
    /// See [`read_sway_word`].
    pub fn sway(&self, vertex: usize) -> Option<u32> {
        (self.layout & CLUSTER_SWAYS != 0).then(|| self.last_word(vertex))
    }
    pub fn influence(&self, vertex: usize) -> Option<Influence> {
        let word = |from_last| self.attribute(vertex, self.attributes - from_last).to_le_bytes();
        (self.layout & CLUSTER_BONES != 0).then(|| Influence { bones: word(2), weights: word(1) })
    }
    pub fn triangle(&self, triangle: usize) -> PayloadTriangle {
        let start = PREFIX_WORDS + place_words(self.vertices, self.layout) + self.vertices * self.attributes;
        let (word, slot) = if self.layout & CLUSTER_ONE_SLOT == 0 {
            (self.words[start + triangle], self.words[start + triangle] >> 18)
        } else {
            let word = bits_at(&self.words[start..], triangle * TRIANGLE_BITS, TRIANGLE_BITS);
            (word, self.words[PREFIX_WORDS + 2] >> 16)
        };
        PayloadTriangle { vertices: [word, word >> 6, word >> 12].map(|v| (v & 63) as u8), material_slot: slot as u8 }
    }
}

#[cfg(test)]
mod tests {
    use bytemuck::Zeroable;

    use super::*;

    #[test]
    fn a_cluster_reads_back_as_it_was_written() {
        for (colors, sways) in [(false, false), (true, false), (false, true), (true, true)] {
            let vertices: Vec<_> = (0..64u32)
                .map(|i| PayloadVertex {
                    grid: [GRID_MAX - i * 977, i * 33_000, if i % 2 == 0 { GRID_MAX } else { i }],
                    normal: Vec3::new(i as f32 - 31.5, (i * 7 % 13) as f32 - 6.0, (i % 5) as f32 - 2.0).normalize(),
                    uv: Vec2::new(i as f32 * 0.25 - 3.0, 1.0 / (i + 1) as f32),
                    color: [i as u8, 1, 2, 255],
                })
                .collect();
            let triangles: Vec<_> = (0..124u32)
                .map(|i| PayloadTriangle {
                    vertices: [i % 64, (i * 5 + 1) % 64, (i * 11 + 2) % 64].map(|v| v as u8),
                    material_slot: (i * 2) as u8,
                })
                .collect();
            let mut words = vec![];
            let sway: Vec<u32> = (0..64).filter(|_| sways).map(|i| 0x9e37_79b9u32.wrapping_mul(i)).collect();
            let layout_bits = vertex_layout(colors, sways);
            write_cluster([-1.0, 2.0, 0.5], 1.0 / 1024.0, &vertices, &triangles, layout_bits, &sway, &mut words);
            assert_eq!(layout_bits & 255, 2 + u32::from(colors) + u32::from(sways));
            assert_eq!(words.len(), cluster_words(64, 124, layout_bits & 255));
            assert_eq!(words.len(), 388 + 64 * (usize::from(colors) + usize::from(sways)));

            let header = GpuClusterHeader { counts: [64, 124, 0, 0], layout_bits, ..Zeroable::zeroed() };
            assert!(ClusterReader::new(&words[1..], &header).is_none());
            let cluster = ClusterReader::new(&words, &header).unwrap();
            for (i, v) in vertices.iter().enumerate() {
                assert_eq!(cluster.grid(i), v.grid);
                assert!(cluster.normal(i).dot(v.normal) > 0.999_999, "{i}: {} {}", cluster.normal(i), v.normal);
                assert!((cluster.uv(i) - v.uv).abs().max_element() < 3e-4);
                assert_eq!(cluster.color(i), colors.then_some(v.color));
                assert_eq!(cluster.sway(i), sway.get(i).copied());
                assert_eq!(cluster.sway(i).map(read_sway_word).map(sway_word), sway.get(i).copied());
            }
            for (i, t) in triangles.iter().enumerate() {
                assert_eq!(cluster.triangle(i), *t);
            }
        }
    }

    /// Places as far apart as `span` on each axis, close to the end of the grid.
    fn spread(count: u32, span: [u32; 3]) -> Vec<PayloadVertex> {
        let place = |i: u32, span: u32| if i == 0 { 0 } else { (i * 7919).wrapping_mul(i) % span.max(1) };
        let vertex = |i: u32| PayloadVertex {
            grid: span.map(|span| GRID_MAX - span + if i + 1 == count { span } else { place(i, span) }),
            normal: Vec3::Y,
            uv: Vec2::new(i as f32, 0.0),
            color: [i as u8, 0, 0, 255],
        };
        (0..count).map(vertex).collect()
    }

    #[test]
    fn a_packed_cluster_has_the_same_places_and_triangles() {
        let spans = [[0; 3], [1, 0, 0], [0, 0, 5], [900, 3, 70_000], [131_071; 3], [GRID_MAX, 0, 12], [GRID_MAX, 65_535, 1 << 20]];
        for (span, one_slot) in spans.into_iter().flat_map(|span| [(span, false), (span, true)]) {
            for (count, faces) in [(3, 1), (4, 2), (37, 61), (64, 124)] {
                let vertices = spread(count, span);
                let triangles: Vec<_> = (0..faces)
                    .map(|i| PayloadTriangle {
                        vertices: [i % count, (i * 5 + 1) % count, (i * 11 + 2) % count].map(|v| v as u8),
                        material_slot: if one_slot { 201 } else { i as u8 },
                    })
                    .collect();
                let packed = packed_layout(vertices.iter().map(|v| v.grid), triangles.iter().map(|t| t.material_slot));
                let layout_bits = vertex_layout(true, false) | packed;
                let mut words = vec![];
                write_cluster([0.0; 3], 1.0, &vertices, &triangles, layout_bits, &[], &mut words);
                let counts = [count as u8, faces as u8, 0, 0];
                let header = GpuClusterHeader { counts, layout_bits, ..Zeroable::zeroed() };
                assert_eq!(words.len(), words_of(&header));
                assert!(words.len() <= cluster_words(count as usize, faces as usize, 3), "never larger");
                let cluster = ClusterReader::new(&words, &header).unwrap();
                assert!(cluster.has_places());
                for (i, vertex) in vertices.iter().enumerate() {
                    assert_eq!(cluster.grid(i), vertex.grid, "vertex {i} of {count} over {span:?}");
                    assert_eq!(cluster.color(i), Some(vertex.color));
                }
                for (i, triangle) in triangles.iter().enumerate() {
                    assert_eq!(cluster.triangle(i), *triangle);
                }
            }
        }
        // A cluster of 64 vertices and 124 triangles that is 8 m wide loses a quarter.
        let vertices = spread(64, [131_071; 3]);
        let packed = packed_layout(vertices.iter().map(|v| v.grid), std::iter::repeat_n(0, 124));
        assert_eq!([cluster_words(64, 124, 2), cluster_words(64, 124, 2 | packed)], [388, 311]);
    }
}

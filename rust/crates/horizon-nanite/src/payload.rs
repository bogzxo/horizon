//! The words of one cluster inside its page (plan section 4.4), written and read in one place. The
//! reading half does the same arithmetic as `geometry.wgsl`, so a position decodes to the same bits.

use glam::{Vec2, Vec3};
use horizon_mesh3d::rig::Influence;

use crate::gpu::{
    BONES_SHIFT, CLUSTER_BONES, CLUSTER_BRICKS, CLUSTER_COLORS, CLUSTER_SWAYS, GpuClusterHeader, MAX_TRIANGLES, MAX_VERTICES,
};

/// `grid_origin.xyz`, `grid_step`, `uv_min.xy`, `uv_extent.xy`.
pub const PREFIX_WORDS: usize = 8;
/// The largest coordinate on a mesh's grid, 21 bits.
pub const GRID_MAX: u32 = (1 << 21) - 1;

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

/// Words a cluster takes with so many attribute words a vertex.
pub const fn cluster_words(vertices: usize, triangles: usize, attributes: u32) -> usize {
    PREFIX_WORDS + vertices * (2 + attributes as usize) + triangles
}

/// Triangles that stand for one brick: X, Y and Z, each facing up its axis and then down.
pub const BRICK_TRIANGLES: usize = 6;
/// Words behind the triangles: where the lattice starts and the size of a cell, and then for each brick.
const LATTICE_WORDS: usize = 4;
const BRICK_WORDS: usize = 4;

/// Words a cluster of bricks takes, see `brick.rs`.
pub(crate) const fn brick_cluster_words(bricks: usize, attributes: u32) -> usize {
    cluster_words(bricks * 4, bricks * BRICK_TRIANGLES, attributes) + LATTICE_WORDS + bricks * BRICK_WORDS
}

/// Words a cluster takes in its page, with bricks or without.
pub const fn words_of(header: &GpuClusterHeader) -> usize {
    let [vertices, triangles, ..] = header.counts;
    let attributes = header.layout_bits & 255;
    if header.layout_bits & CLUSTER_BRICKS == 0 {
        cluster_words(vertices as usize, triangles as usize, attributes)
    } else {
        brick_cluster_words(vertices as usize / 4, attributes)
    }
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

/// Appends a cluster to `out`. `last` has the last words of each vertex: one from [`sway_word`], two from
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
    colors: bool,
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
    for vertex in vertices {
        let [x, y, z] = vertex.grid;
        assert!(x.max(y).max(z) <= GRID_MAX, "a vertex is off its mesh's grid");
        out.extend([x | y << 21, y >> 11 | z << 10]);
    }
    for (place, vertex) in vertices.iter().enumerate() {
        out.push(octahedral(vertex.normal));
        let share = |value: f32, extent: f32| if extent > 0.0 { value / extent } else { 0.0 };
        let from = vertex.uv - uv_min;
        out.push(unorm16(share(from.x, uv_extent.x)) | unorm16(share(from.y, uv_extent.y)) << 16);
        if colors {
            out.push(u32::from_le_bytes(vertex.color));
        }
        out.extend(&last[place * each..(place + 1) * each]);
    }
    for triangle in triangles {
        let [a, b, c] = triangle.vertices.map(u32::from);
        assert!(a.max(b).max(c) < vertices.len() as u32, "a triangle names a vertex its cluster lacks");
        out.push(a | b << 6 | c << 12 | u32::from(triangle.material_slot) << 18);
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
        let needed = PREFIX_WORDS + vertices * (2 + attributes) + triangles;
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
    pub fn grid(&self, vertex: usize) -> [u32; 3] {
        let a = self.words[PREFIX_WORDS + vertex * 2];
        let b = self.words[PREFIX_WORDS + vertex * 2 + 1];
        [a & 0x1f_ffff, a >> 21 | (b & 0x3ff) << 11, b >> 10 & 0x1f_ffff]
    }
    pub fn position(&self, vertex: usize) -> Vec3 {
        let q = self.grid(vertex).map(|v| v as f32);
        Vec3::new(self.float(0), self.float(1), self.float(2)) + Vec3::from(q) * self.float(3)
    }
    fn attribute(&self, vertex: usize, word: usize) -> u32 {
        self.words[PREFIX_WORDS + self.vertices * 2 + vertex * self.attributes + word]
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
        let word = self.words[PREFIX_WORDS + self.vertices * (2 + self.attributes) + triangle];
        PayloadTriangle {
            vertices: [word, word >> 6, word >> 12].map(|v| (v & 63) as u8),
            material_slot: (word >> 18) as u8,
        }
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
            write_cluster([-1.0, 2.0, 0.5], 1.0 / 1024.0, &vertices, &triangles, colors, &sway, &mut words);
            let layout_bits = vertex_layout(colors, sways);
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
}

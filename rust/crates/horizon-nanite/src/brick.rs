//! Far plants from bricks: the coarse levels of a cooked mesh made of small cubes in place of triangles.
//!
//! Leaves don't simplify. At 80 metres a bush that is 36 pixels tall still has tens of thousands of triangles, so
//! beyond the distance where a cube as large as the allowed error costs less, the cubes take over. A brick is 4 x 4 x 4
//! cells, each full or empty. 16 bricks make a cluster like any other: it lies in a page, has bounds and errors, and
//! the same test picks it. Whole levels change at once, because the bricks don't follow the groups of the triangles.
//!
//! Every brick also has six triangles, two for each axis, one facing each way. The compute rasteriser fills the pixels
//! of the full cells and names the triangle that faces the camera most. So everything that reads the visibility buffer
//! finds a plane with a normal, a UV and a material, and doesn't need to know about bricks. Where nothing can draw the
//! cells, the triangles are drawn themselves, as three crossed cards as large as the cells they stand for.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::{BTreeMap, HashMap};

use bytemuck::Zeroable;
use glam::{DVec3, IVec3, Vec2, Vec3};
use horizon_mesh3d::TriMesh;

use crate::bvh::{self, Item, enclose_boxes};
use crate::cluster::morton;
use crate::dag::enclose;
use crate::format::parents_of;
use crate::gpu::{CLUSTER_BRICKS, GpuBvhChild, GpuClusterHeader, HMeshPage, NONE, PAGE_WORDS, bvh_leaf};
use crate::payload::{GRID_MAX, PayloadTriangle, PayloadVertex, vertex_layout, write_cluster};
use crate::{CookError, NaniteMesh, ROOT_ERROR};

/// Bricks of a cluster. Each takes 4 of its 64 vertices.
pub const BRICKS: usize = 16;
/// Triangles that stand for one brick: X, Y and Z, each facing up its axis and then down.
pub const BRICK_TRIANGLES: usize = 6;
/// Words behind the triangles: where the lattice starts and the size of a cell, and then for each brick.
const LATTICE_WORDS: usize = 4;
const BRICK_WORDS: usize = 3;
/// Clusters that share a leaf of the hierarchy.
const SET: usize = 8;
/// A level of bricks has to take fewer clusters than this share of those of the triangles it replaces.
const WORTH: f32 = 0.5;
/// The longest side of a mesh in cells of its finest level. A brick's place has 10 bits an axis.
const FINEST: f32 = 4_000.0;

/// What the surface inside a cell or a brick adds up to.
#[derive(Clone, Copy)]
struct Sum {
    area: f32,
    normal: Vec3,
    place: Vec3,
    color: [f32; 4],
}

impl Sum {
    const NONE: Self = Self { area: 0.0, normal: Vec3::ZERO, place: Vec3::ZERO, color: [0.0; 4] };

    fn add(&mut self, other: &Self) {
        self.area += other.area;
        self.normal += other.normal;
        self.place += other.place;
        self.color.iter_mut().zip(other.color).for_each(|(sum, more)| *sum += more);
    }
}

struct Building {
    sum: Sum,
    areas: [f32; 64],
    /// Area by material slot, with the UV and the steps of UV a metre of the largest piece.
    slots: BTreeMap<u8, (f32, f32, Vec2, f32)>,
}

struct Brick {
    at: IVec3,
    cells: u64,
    sum: Sum,
    slot: u8,
    uv: Vec2,
    /// UV a metre.
    density: f32,
    /// How far its UV may reach, so that it stays inside the largest triangle. Around a leaf an atlas is empty.
    span: f32,
}

struct Level {
    cell: f32,
    bricks: Vec<Brick>,
}

/// Says whether a material slot covers a place of its UV, or has a hole there.
pub type Covers<'a> = &'a dyn Fn(u8, Vec2) -> bool;

/// Where the textures of a mesh have holes, one bit a texel, so that the pictures themselves can go before the cook.
#[derive(Default)]
pub struct Holes {
    /// By material slot. `None` for one without holes.
    slots: Vec<Option<Mask>>,
}

struct Mask {
    size: [u32; 2],
    /// Set where there is no hole.
    bits: Vec<u64>,
    uv_scale: Vec2,
}

impl Holes {
    /// Gives a slot the holes of an RGBA picture with 8 bits a channel, which are where its alpha is below `cutout`.
    /// A picture that is smaller than its size says leaves the slot without holes.
    pub fn cut(&mut self, slot: u8, rgba: &[u8], size: [u32; 2], cutout: f32, uv_scale: Vec2) {
        let texels = size[0] as usize * size[1] as usize;
        if texels == 0 || rgba.len() < texels * 4 {
            return;
        }
        let mut bits = vec![0u64; texels.div_ceil(64)];
        for (at, texel) in rgba.as_chunks::<4>().0[..texels].iter().enumerate() {
            bits[at / 64] |= u64::from(f32::from(texel[3]) >= cutout * 255.0) << (at % 64);
        }
        let slot = usize::from(slot);
        if self.slots.len() <= slot {
            self.slots.resize_with(slot + 1, || None);
        }
        self.slots[slot] = Some(Mask { size, bits, uv_scale });
    }

    /// Whether a slot covers a place of its UV, for [`far`]. Textures repeat.
    pub fn covers(&self, slot: u8, uv: Vec2) -> bool {
        let Some(Some(mask)) = self.slots.get(usize::from(slot)) else { return true };
        let at = |uv: f32, size: u32| ((uv.rem_euclid(1.0) * size as f32) as usize).min(size as usize - 1);
        let uv = uv * mask.uv_scale;
        let texel = at(uv.y, mask.size[1]) * mask.size[0] as usize + at(uv.x, mask.size[0]);
        mask.bits[texel / 64] >> (texel % 64) & 1 != 0
    }
}

/// Samples along a side of a triangle that show the pattern of its holes.
const PATTERN: u32 = 12;

/// The middles of the `steps`² equal triangles a triangle can be cut into, as weights of its corners.
fn middles(steps: u32) -> impl Iterator<Item = [f32; 3]> {
    // In each row those that point up, and between them those that point down.
    (0..steps).flat_map(move |row| {
        (0..(steps - row) * 2 - 1).map(move |column| {
            let third = if column % 2 == 0 { 1.0 / 3.0 } else { 2.0 / 3.0 };
            let v = (row as f32 + third) / steps as f32;
            let w = ((column / 2) as f32 + third) / steps as f32;
            [1.0 - v - w, v, w]
        })
    })
}

fn uv_at(uv: [Vec2; 3], weights: [f32; 3]) -> Vec2 {
    uv[0] * weights[0] + uv[1] * weights[1] + uv[2] * weights[2]
}

/// How much of each triangle has no holes.
fn solid(mesh: &TriMesh, covers: Covers) -> Vec<f32> {
    let faces = mesh.indices.iter().zip(&mesh.triangle_slots);
    faces
        .map(|(face, slot)| {
            let uv = face.map(|v| mesh.uvs[v as usize]);
            let full = middles(PATTERN).filter(|weights| covers(*slot, uv_at(uv, *weights))).count();
            full as f32 / (PATTERN * PATTERN) as f32
        })
        .collect()
}

/// Puts bricks in place of the coarse levels of `cooked`, which was made from `mesh`. A mesh for which triangles stay
/// cheaper at every distance comes back as it was.
pub fn far(mesh: &TriMesh, cooked: NaniteMesh, covers: Covers) -> Result<NaniteMesh, CookError> {
    let levels = levels(mesh, &cooked, covers);
    let Some(finest) = levels.last().map(|l| l.cell) else {
        return Ok(cooked);
    };
    join(cooked, &levels, finest, mesh.colors.is_some())
}

/// Coarsest first.
fn levels(mesh: &TriMesh, cooked: &NaniteMesh, covers: Covers) -> Vec<Level> {
    let (lo, hi) = (Vec3::from(cooked.header.bounds_min), Vec3::from(cooked.header.bounds_max));
    let longest = (hi - lo).max_element();
    let finest = cooked.clusters.iter().filter(|c| c.self_error <= 0.0).count();
    let solid = solid(mesh, covers);
    let mut levels: Vec<Level> = vec![];
    // Up to the finest level that is worth it. Very far away a few triangles cost as little, but once a mesh is made of
    // bricks it stays so.
    let mut wanted = 0;
    let mut cell = longest / 4.0;
    while cell > longest / FINEST && cell > 0.0 {
        let cut = cooked.clusters.iter().filter(|c| c.self_error <= cell && cell < c.parent_error).count();
        let bricks = voxelise(mesh, lo, cell, covers, &solid);
        let count = bricks.len().div_ceil(BRICKS);
        if count > finest {
            break;
        }
        // Coarser levels than one that fits a cluster save nothing.
        if count <= 1 {
            levels.clear();
            wanted = 0;
        }
        levels.push(Level { cell, bricks });
        if count as f32 <= cut as f32 * WORTH {
            wanted = levels.len();
        }
        cell *= 0.5;
    }
    levels.truncate(wanted);
    levels
}

/// The cells the surface goes through. Where it fills only part of a cell, as many cells are full as cover what it does,
/// spread evenly, so that a crown is neither thinner nor thicker than its leaves.
fn voxelise(mesh: &TriMesh, origin: Vec3, cell: f32, covers: Covers, solid: &[f32]) -> Vec<Brick> {
    let mut found: HashMap<IVec3, Building> = HashMap::new();
    for ((face, slot), solid) in mesh.indices.iter().zip(&mesh.triangle_slots).zip(solid) {
        if *solid <= 0.0 {
            continue;
        }
        let corner = face.map(|v| v as usize);
        let [a, b, c] = corner.map(|v| mesh.positions[v]);
        let area = (b - a).cross(c - a).length() * 0.5;
        if area.is_nan() || area <= 0.0 {
            continue;
        }
        let uv = corner.map(|v| mesh.uvs[v]);
        let uv_area = (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]).abs() * 0.5;
        let density = (uv_area / area).sqrt();
        let longest = (b - a).length().max((c - b).length()).max((a - c).length());
        let steps = ((longest / cell * 2.0).ceil() as u32).clamp(1, 8_192);
        // Few samples would hit or miss the same holes on every leaf, so then all of them count for a part.
        let piece = area / (steps * steps) as f32 * if steps < PATTERN { *solid } else { 1.0 };
        for weights in middles(steps) {
            let place_uv = uv_at(uv, weights);
            if steps >= PATTERN && !covers(*slot, place_uv) {
                continue;
            }
            let blend = |of: &dyn Fn(usize) -> Vec3| (0..3).map(|i| of(corner[i]) * weights[i]).sum::<Vec3>();
            let place = blend(&|v| mesh.positions[v]);
            let mut color = [piece; 4];
            if let Some(colors) = &mesh.colors {
                color = [0, 1, 2, 3].map(|channel| {
                    (0..3).map(|i| f32::from(colors[corner[i]][channel]) * weights[i]).sum::<f32>() * piece
                });
            }
            let normal = blend(&|v| mesh.normals[v]).normalize_or_zero() * piece;
            let sum = Sum { area: piece, normal, place: place * piece, color };
            let at = ((place - origin) / cell).floor().as_ivec3().max(IVec3::ZERO);
            let inside = at & 3;
            let brick = found.entry(at >> 2).or_insert_with(|| Building {
                sum: Sum::NONE,
                areas: [0.0; 64],
                slots: BTreeMap::new(),
            });
            brick.sum.add(&sum);
            brick.areas[(inside.x + inside.y * 4 + inside.z * 16) as usize] += piece;
            let entry = brick.slots.entry(*slot).or_insert((0.0, 0.0, Vec2::ZERO, 0.0));
            entry.0 += piece;
            // Its colour comes from here, so not from a hole when there is anything else.
            if area > entry.1 && (entry.1 == 0.0 || steps >= PATTERN || covers(*slot, place_uv)) {
                (entry.1, entry.2, entry.3) = (area, place_uv, density);
            }
        }
    }
    let mut places: Vec<IVec3> = found.keys().copied().collect();
    places.sort_by_key(|at| morton(at.as_dvec3()));
    let mut owed = 0.0;
    let full = cell * cell;
    let mut bricks = Vec::with_capacity(places.len());
    for at in places {
        let brick = &found[&at];
        // 1 for a wall and 0 for leaves that face every way. Those cover only half of their area on average, while a
        // cell always covers its whole face.
        let flat = brick.sum.normal.length() / brick.sum.area;
        let seen = 0.5 + 0.5 * flat;
        let mut cells = 0u64;
        for (index, area) in brick.areas.iter().enumerate().filter(|(_, area)| **area > 0.0) {
            // A wall that crosses a corner of a cell must not get a hole there.
            let share = if flat > 0.7 && *area >= full * 0.5 { 1.0 } else { (*area / full * seen).min(1.0) };
            owed += share;
            if owed >= 0.5 {
                cells |= 1 << index;
                owed -= 1.0;
            }
        }
        if cells == 0 {
            continue;
        }
        let best = brick.slots.iter().max_by(|a, b| a.1.0.total_cmp(&b.1.0));
        let Some((slot, (_, largest, uv, density))) = best else {
            continue;
        };
        bricks.push(Brick {
            at,
            cells,
            sum: brick.sum,
            slot: *slot,
            uv: *uv,
            density: *density,
            span: density * largest.sqrt() * 0.5,
        });
    }
    bricks
}

/// A cluster of bricks that has no page yet.
struct Made {
    header: GpuClusterHeader,
    words: Vec<u32>,
}

fn make(cooked: &NaniteMesh, cell: f32, bricks: &[Brick], colors: bool) -> Made {
    let header = &cooked.header;
    let (lo, hi) = (Vec3::from(header.bounds_min), Vec3::from(header.bounds_max));
    let (grid_origin, step) = (Vec3::from(header.grid_origin), header.grid_step);
    let snap = |at: Vec3| ((at - grid_origin) / step).round().clamp(Vec3::ZERO, Vec3::splat(GRID_MAX as f32));
    let mut vertices = vec![];
    let mut triangles = vec![];
    for brick in bricks {
        let sum = &brick.sum;
        let middle = sum.place / sum.area;
        // Leaves that face every way have no normal of their own and take that of the crown.
        let crown = (middle - (lo + hi) * 0.5).normalize_or(Vec3::Y);
        let mean = sum.normal / sum.area;
        let normal = if mean.length() > 0.1 { mean.normalize() } else { crown };
        // Each card has the area of the full cells seen along one axis, and lies with its middle on the surface.
        let side = cell * (2.0 * (brick.cells.count_ones() as f32).min(16.0)).sqrt();
        let corner = middle - Vec3::splat(side * 0.25);
        let reach = (side * brick.density).min(brick.span);
        let start = brick.uv - Vec2::splat(reach * 0.25);
        let uvs = [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE].map(|along| start + along * reach);
        let first = vertices.len() as u8;
        for (offset, uv) in [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z].into_iter().zip(uvs) {
            vertices.push(PayloadVertex {
                grid: snap(corner + offset * side).as_uvec3().into(),
                normal,
                uv,
                color: if colors { sum.color.map(|c| (c / sum.area).round() as u8) } else { [255; 4] },
            });
        }
        for [a, b] in [[2, 3], [3, 1], [1, 2]] {
            for [b, c] in [[a, b], [b, a]] {
                let vertices = [first, first + b, first + c];
                triangles.push(PayloadTriangle { vertices, material_slot: brick.slot });
            }
        }
    }
    let mut words = vec![];
    write_cluster(header.grid_origin, step, &vertices, &triangles, colors, &[], &mut words);
    words.extend(lo.extend(cell).to_array().map(f32::to_bits));
    for brick in bricks {
        let at = brick.at.as_uvec3();
        words.extend([brick.cells as u32, (brick.cells >> 32) as u32, at.x | at.y << 11 | at.z << 22]);
    }
    debug_assert_eq!(words.len(), cluster_words(bricks.len(), colors));

    // The cells of the border reach out of the mesh by less than a pixel, which no test has to know.
    let boxes = bricks.iter().map(|brick| {
        let from = lo + brick.at.as_vec3() * 4.0 * cell;
        (from.clamp(lo, hi).as_dvec3(), (from + 4.0 * cell).clamp(lo, hi).as_dvec3())
    });
    let (cull_center, half_extent) = enclose_boxes(boxes);
    Made {
        header: GpuClusterHeader {
            cull_center,
            half_extent,
            cull_radius: Vec3::from(half_extent).length().next_up(),
            // Seen from every side.
            cone: [0, 0, 0, 127],
            counts: [vertices.len() as u8, triangles.len() as u8, 0, 0],
            layout_bits: vertex_layout(colors, false) | CLUSTER_BRICKS,
            child_page: NONE,
            ..Zeroable::zeroed()
        },
        words,
    }
}

fn cluster_words(bricks: usize, colors: bool) -> usize {
    let attributes = vertex_layout(colors, false) & 255;
    crate::payload::cluster_words(bricks * 4, bricks * BRICK_TRIANGLES, attributes)
        + LATTICE_WORDS
        + bricks * BRICK_WORDS
}

/// Gives every cluster the page of the finer cluster next to it to ask for, and every one of those pages somebody who
/// asks for it.
fn ask_for(clusters: &mut [GpuClusterHeader], finer: &[(Vec3, u32)]) {
    let place = |c: &GpuClusterHeader| Vec3::from(c.cull_center);
    let mut asked: BTreeMap<u32, (usize, Vec3, usize)> = BTreeMap::new();
    for (at, page) in finer {
        let entry = asked.entry(*page).or_default();
        (entry.1, entry.2) = (entry.1 + *at, entry.2 + 1);
    }
    for cluster in clusters.iter_mut() {
        let at = place(cluster);
        let near = finer.iter().min_by(|a, b| a.0.distance_squared(at).total_cmp(&b.0.distance_squared(at)));
        let Some((_, page)) = near else { continue };
        cluster.child_page = *page;
        asked.entry(*page).or_default().0 += 1;
    }
    let forgotten: Vec<(u32, Vec3)> =
        asked.iter().filter(|(_, a)| a.0 == 0).map(|(page, a)| (*page, a.1 / a.2 as f32)).collect();
    for (page, at) in forgotten {
        let free = clusters
            .iter_mut()
            .filter(|c| asked[&c.child_page].0 > 1)
            .min_by(|a, b| place(a).distance_squared(at).total_cmp(&place(b).distance_squared(at)));
        let Some(cluster) = free else { break };
        if let Some(entry) = asked.get_mut(&cluster.child_page) {
            entry.0 -= 1;
        }
        cluster.child_page = page;
    }
}

/// Clusters that share a leaf of the hierarchy: the first, how many, and how late they come off.
type Set = (usize, usize, u32);

fn join(cooked: NaniteMesh, levels: &[Level], finest: f32, colors: bool) -> Result<NaniteMesh, CookError> {
    let bounds = {
        let (lo, hi) = (Vec3::from(cooked.header.bounds_min), Vec3::from(cooked.header.bounds_max));
        ((lo + hi) * 0.5).extend((hi - lo).length() * 0.5).to_array()
    };
    // The errors of the triangles below belong to spheres of their own, which this one has to hold.
    let below = cooked.clusters.iter().filter(|c| c.self_error < finest).flat_map(|c| {
        let parent = if c.parent_error < finest { c.parent_sphere } else { c.lod_sphere };
        [c.lod_sphere, parent]
    });
    let sphere = enclose(&below.chain([bounds]).collect::<Vec<_>>());

    // The bricks, coarsest first, on the first pages.
    let mut clusters: Vec<GpuClusterHeader> = vec![];
    let mut page_data: Vec<u32> = vec![];
    let mut used: Vec<usize> = vec![0];
    let mut sets: Vec<Set> = vec![];
    let mut spans = vec![];
    for (number, level) in levels.iter().enumerate() {
        let start = clusters.len();
        let parent_error = if number == 0 { ROOT_ERROR } else { levels[number - 1].cell };
        for bricks in level.bricks.chunks(BRICKS * SET) {
            let made: Vec<Made> = bricks.chunks(BRICKS).map(|b| make(&cooked, level.cell, b, colors)).collect();
            let size: usize = made.iter().map(|m| m.words.len()).sum();
            if used[used.len() - 1] + size > PAGE_WORDS as usize {
                page_data.resize(used.len() * PAGE_WORDS as usize, 0);
                used.push(0);
            }
            let page = used.len() - 1;
            sets.push((clusters.len(), made.len(), 1_000 - number as u32));
            for Made { header, words } in made {
                clusters.push(GpuClusterHeader {
                    lod_sphere: sphere,
                    parent_sphere: sphere,
                    self_error: level.cell,
                    parent_error,
                    page: page as u32,
                    data_offset: used[page] as u32,
                    counts: [header.counts[0], header.counts[1], 255 - number as u8, 0],
                    group: sets.len() as u32 - 1,
                    ..header
                });
                used[page] += words.len();
                page_data.extend(words);
            }
        }
        spans.push(start..clusters.len());
    }
    page_data.resize(used.len() * PAGE_WORDS as usize, 0);
    let brick_pages = used.len();

    // The triangles that are finer than the finest bricks. Their pages keep their words.
    let kept: Vec<bool> = cooked.clusters.iter().map(|c| c.self_error < finest).collect();
    let mut new_page = vec![NONE; cooked.pages.len()];
    let mut pages_kept = vec![];
    for (id, page) in cooked.pages.iter().enumerate() {
        let own = page.first_cluster as usize..(page.first_cluster + page.cluster_count) as usize;
        if kept[own].contains(&true) {
            new_page[id] = (brick_pages + pages_kept.len()) as u32;
            pages_kept.push(id);
        }
    }
    let mut cut = vec![];
    let mut old_set = NONE;
    for (cluster, _) in cooked.clusters.iter().zip(&kept).filter(|(_, kept)| **kept) {
        let mut cluster = *cluster;
        if old_set != cluster.group {
            old_set = cluster.group;
            sets.push((clusters.len(), 0, cluster.counts[2].into()));
        }
        let number = sets.len() - 1;
        sets[number].1 += 1;
        cluster.group = number as u32;
        cluster.page = new_page[cluster.page as usize];
        if cluster.child_page != NONE {
            cluster.child_page = new_page[cluster.child_page as usize];
        }
        if cluster.parent_error >= finest {
            (cluster.parent_error, cluster.parent_sphere) = (finest, sphere);
            cut.push((Vec3::from(cluster.cull_center), cluster.page));
        }
        clusters.push(cluster);
    }
    for (number, span) in spans.iter().enumerate() {
        let finer = match spans.get(number + 1) {
            Some(next) => clusters[next.clone()].iter().map(|c| (Vec3::from(c.cull_center), c.page)).collect(),
            None => cut.clone(),
        };
        ask_for(&mut clusters[span.clone()], &finer);
    }

    // The tables of the pages.
    let mut pages: Vec<HMeshPage> = vec![];
    let mut page_parents = vec![];
    let mut first_cluster = 0;
    for page in 0..brick_pages + pages_kept.len() {
        let old = page.checked_sub(brick_pages).map(|at| &cooked.pages[pages_kept[at]]);
        let cluster_count = clusters.iter().filter(|c| c.page == page as u32).count() as u32;
        let mut parents: Vec<u32> = old
            .iter()
            .flat_map(|old| &cooked.page_parents[parents_of(old)])
            .map(|p| new_page[*p as usize])
            .filter(|p| *p != NONE)
            .collect();
        let from_bricks = clusters[..spans[spans.len() - 1].end].iter();
        parents.extend(from_bricks.filter(|c| c.child_page == page as u32 && c.page != page as u32).map(|c| c.page));
        parents.sort_unstable();
        parents.dedup();
        let digest = match old {
            Some(old) => old.digest,
            None => {
                let words = &page_data[page * PAGE_WORDS as usize..(page + 1) * PAGE_WORDS as usize];
                blake3::hash(&words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()).into()
            }
        };
        pages.push(HMeshPage {
            bytes: old.map_or_else(|| used[page] as u32 * 4, |old| old.bytes),
            first_cluster,
            cluster_count,
            first_parent: page_parents.len() as u32,
            parent_count: parents.len() as u32,
            lod_level: old.map_or(255, |old| old.lod_level),
            digest,
            ..Zeroable::zeroed()
        });
        first_cluster += cluster_count;
        page_parents.extend(parents);
    }
    for old in &pages_kept {
        page_data.extend(cooked.page_words(*old as u32));
    }

    let items = sets.iter().map(|(first, count, round)| {
        let own = &clusters[*first..first + count];
        let (center, half_extent) = enclose_boxes(own.iter().map(|c| {
            let (center, half) = (Vec3::from(c.cull_center).as_dvec3(), Vec3::from(c.half_extent).as_dvec3());
            (center - half, center + half)
        }));
        let place: DVec3 = (Vec3::from(center) - Vec3::from(cooked.header.grid_origin)).as_dvec3();
        Item {
            bounds: GpuBvhChild {
                center,
                half_extent,
                max_parent_error: own[0].parent_error,
                lod_sphere: own[0].parent_sphere,
                child: bvh_leaf(*first as u32, *count as u32),
            },
            round: *round,
            morton: morton(place / f64::from(cooked.header.grid_step)),
        }
    });
    let bvh = bvh::build(items.collect())?;
    let mut header = cooked.header;
    header.cluster_count = clusters.len() as u32;
    header.bvh_node_count = bvh.len() as u32;
    header.page_count = pages.len() as u32;
    Ok(NaniteMesh { header, clusters, bvh, pages, page_parents, page_data, ..cooked })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cook::shapes::Random;
    use crate::{CookOptions, SerialJobs, cook};
    use horizon_mesh3d::{MaterialSlot, RasterClass};

    /// A crown of loose leaves with the radius 1, each a quad.
    fn bush(leaves: u32) -> TriMesh {
        let mut random = Random(5);
        let slots = vec![MaterialSlot { name: "Leaves".into(), raster: RasterClass::Masked }];
        let mut mesh = TriMesh { slots, ..TriMesh::default() };
        for _ in 0..leaves {
            let middle = random.vector().normalize_or(Vec3::Y) * (0.5 + random.unit() * 0.5);
            let normal = random.vector().normalize_or(Vec3::Y);
            let along = normal.any_orthonormal_vector() * 0.03;
            let across = normal.cross(along) * 0.6;
            let first = mesh.positions.len() as u32;
            for (u, v) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                mesh.positions.push(middle + along * u + across * v);
                mesh.normals.push(normal);
                mesh.uvs.push(Vec2::new(u, v) * 0.5 + 0.5);
            }
            mesh.indices.extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]);
            mesh.triangle_slots.extend([0, 0]);
        }
        mesh
    }

    #[test]
    fn far_levels_of_a_bush_become_bricks() {
        let source = bush(20_000);
        let plain = cook(&source, &CookOptions::default(), &SerialJobs).unwrap();
        let mesh = far(&source, plain.clone(), &|_, _| true).unwrap();
        let mut file = vec![];
        mesh.write(&mut file).unwrap();
        assert_eq!(NaniteMesh::read(&file).unwrap().clusters, mesh.clusters);

        let finest = mesh.clusters.iter().filter(|c| c.layout_bits & CLUSTER_BRICKS != 0).map(|c| c.self_error);
        let finest = finest.fold(f32::MAX, f32::min);
        let scale = 1_000.0;
        for away in [2.0, 5.0, 10.0, 20.0, 40.0, 80.0, 160.0, 1_000.0] {
            let (camera, near) = (Vec3::X * away, 0.1);
            let cut = mesh.cut(camera, near, scale, &|_| true);
            let bricks = cut.iter().filter(|c| mesh.clusters[**c as usize].layout_bits & CLUSTER_BRICKS != 0).count();
            assert!(!cut.is_empty() && (bricks == 0 || bricks == cut.len()), "{away} m: {bricks} of {}", cut.len());
            let before = plain.cut(camera, near, scale, &|_| true).len();
            println!("{away} m: {before} clusters before, {} now, {bricks} of them bricks", cut.len());
            if bricks == 0 {
                assert_eq!(before, cut.len());
            }
            // Coarser stand-ins cover what is not in memory.
            assert!(!mesh.cut(camera, near, scale, &|page| page == 0).is_empty());
        }
        assert!(finest < 0.1, "{finest}");
    }

    fn area(mesh: &TriMesh) -> f32 {
        let corners = mesh.indices.iter().map(|f| f.map(|v| mesh.positions[v as usize]));
        corners.map(|[a, b, c]| (b - a).cross(c - a).length() * 0.5).sum()
    }

    /// The area of the full cells as a share of that of the leaves.
    fn share(mesh: &TriMesh, cell: f32, covers: Covers) -> f32 {
        let bricks = voxelise(mesh, Vec3::splat(-1.1), cell, covers, &solid(mesh, covers));
        let cells: u32 = bricks.iter().map(|b| b.cells.count_ones()).sum();
        cells as f32 * cell * cell / area(mesh)
    }

    /// One leaf in a brick lines its cells up like a wall. Many in a brick cover half of their area.
    #[test]
    fn full_cells_cover_what_the_leaves_cover() {
        let source = bush(20_000);
        let (one, many) = (share(&source, 0.005, &|_, _| true), share(&source, 0.04, &|_, _| true));
        println!("one leaf in a brick: {one}, many: {many}");
        assert!((0.85..1.15).contains(&one));
        assert!((0.45..0.75).contains(&many));
    }

    #[test]
    fn a_mask_has_the_holes_of_its_picture() {
        // 10 x 7 texels, with holes where x + y is odd.
        let alpha = |x: u32, y: u32| if (x + y).is_multiple_of(2) { 200 } else { 100 };
        let rgba: Vec<u8> = (0..70).flat_map(|i| [255, 255, 255, alpha(i % 10, i / 10)]).collect();
        let mut holes = Holes::default();
        holes.cut(2, &rgba, [10, 7], 0.5, Vec2::splat(2.0));
        holes.cut(3, &rgba[..100], [10, 7], 0.5, Vec2::ONE);
        for (x, y) in (0..7).flat_map(|y| (0..10).map(move |x| (x, y))) {
            let uv = Vec2::new((x as f32 + 0.5) / 10.0, (y as f32 + 0.5) / 7.0);
            for turn in [Vec2::ZERO, Vec2::new(-1.0, 3.0)] {
                assert_eq!(holes.covers(2, (uv + turn) * 0.5), alpha(x, y) == 200, "{x}, {y}");
            }
            assert!(holes.covers(0, uv) && holes.covers(3, uv) && holes.covers(9, uv));
        }
        // Rounds to 1 and must not leave the picture.
        holes.covers(2, Vec2::splat(-1e-9));
    }

    #[test]
    fn holes_of_a_texture_fill_no_cells() {
        let source = bush(20_000);
        // Two thirds of each leaf are empty.
        let covers = |_: u8, uv: Vec2| uv.x < 1.0 / 3.0;
        for cell in [0.005, 0.04] {
            let part = share(&source, cell, &covers) / share(&source, cell, &|_, _| true);
            println!("a third of each leaf at {cell} m fills {part}");
            assert!((0.28..0.42).contains(&part));
        }
        assert_eq!(share(&source, 0.04, &|_, _| false), 0.0);
    }
}

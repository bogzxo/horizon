//! Boxes that follow the bones, for each cluster of a mesh that has some.
//!
//! A vertex goes to the mean of the places its bones would put it, so it never leaves the boxes around what each of its bones
//! moves. For each cluster the cook writes down the box of its vertices bone by bone, at rest. A shader moves each with
//! its bone and has the box of the cluster in any pose. The group a cluster was simplified into and the one it came from have
//! such lists as well. How near they come tells how fine they have to be, and a list of a group holds those of the groups
//! below it, so what is coarser is never farther away than what is finer.
//!
//! The table is an array of four numbers each, all of them whole and below 2^24 but in the first entry. So they are exact as `f32`,
//! and the table can lie behind the headers of the clusters, in the same buffer:
//!
//! ```text
//! 0               the lowest corner of the grid, and its step
//! 1 + 2 * cluster lists: its own, that of `from`, that of `into`, each a place | length << 19, and the number of this entry
//! 2 + 2 * cluster the body zones it lies in, in three 24-bit words, followed by zero
//!                 the lists: see `Room::packed`
//! ```
//!
//! A length of 0 means that there is no list, and the box of the whole figure counts. Whatever isn't a body lies in
//! `BodyZones::OTHER`.

use bytemuck::Zeroable;
use glam::{Affine3A, Mat4, Vec3, Vec4};

use crate::gpu::{CLUSTER_BONES, CLUSTER_ROOMS, GpuClusterHeader};
use crate::mesh3d::rig::{BodyRegion, BodyZone, BodyZones};

/// The longest list. What goes with more bones is large, and the box of the whole is no worse.
pub const MOST: usize = 24;
/// Entries that each cluster has before the lists.
const OF_A_CLUSTER: usize = 2;
/// Entries in the place of one cluster header.
pub const IN_A_HEADER: usize = size_of::<GpuClusterHeader>() / size_of::<[f32; 4]>();
const LENGTH_SHIFT: u32 = 19;
/// The last step of the grid along each axis.
const LAST: u32 = (1 << 14) - 1;
/// All whole numbers below this are exact as `f32`.
const EXACT: f32 = 16_777_216.0;

/// The lists of a cluster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    /// Of what is in it.
    Own,
    /// Of the group it was simplified from.
    From,
    /// Of the group it was simplified into.
    Into,
}

/// Where the vertices are that go with one bone, on the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    pub bone: u8,
    pub low: [u32; 3],
    pub high: [u32; 3],
}

impl Room {
    #[cfg(not(target_arch = "wasm32"))]
    fn packed(self) -> [f32; 4] {
        let Self { bone, low, high } = self;
        let axis = |axis: usize| low[axis] | (high[axis] & 1023) << 14;
        let rest = high[0] >> 10 | high[1] >> 10 << 4 | high[2] >> 10 << 8 | u32::from(bone) << 12;
        [axis(0), axis(1), axis(2), rest].map(|word| word as f32)
    }

    fn of(entry: [f32; 4]) -> Self {
        let [x, y, z, rest] = entry.map(|word| word as u32);
        let high = |word: u32, shift: u32| word >> 14 | (rest >> shift & 15) << 10;
        Self { bone: (rest >> 12) as u8, low: [x, y, z].map(|w| w & LAST), high: [high(x, 0), high(y, 4), high(z, 8)] }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn joined(self, other: Self) -> Self {
        Self {
            bone: self.bone,
            low: [0, 1, 2].map(|axis| self.low[axis].min(other.low[axis])),
            high: [0, 1, 2].map(|axis| self.high[axis].max(other.high[axis])),
        }
    }
}

/// Whether every number of a table leads somewhere. Shaders look nothing up twice. An empty table is fine, and so is one without
/// any lists.
pub fn is_sound(table: &[[f32; 4]], clusters: usize, bones: usize) -> bool {
    let Some((grid, rest)) = table.split_first() else { return true };
    if !grid.iter().all(|v| v.is_finite()) || grid[3] <= 0.0 {
        return false;
    }
    if rest.is_empty() {
        return true;
    }
    let is_whole = |v: &f32| (0.0..EXACT).contains(v) && v.fract() == 0.0;
    let before = clusters * OF_A_CLUSTER;
    if rest.len() < before || !rest.iter().flatten().all(is_whole) {
        return false;
    }
    let (of_clusters, lists) = rest.split_at(before);
    (1usize..).step_by(OF_A_CLUSTER).zip(of_clusters.iter().step_by(OF_A_CLUSTER)).all(|(at, [own, from, into, number])| {
        *number as usize == at
            && [own, from, into].into_iter().all(|list| {
                let (first, length) = split(*list);
                length == 0 || length <= MOST && first > before && first + length <= table.len()
            })
    }) && lists.iter().all(|entry| usize::from(Room::of(*entry).bone) < bones)
}

fn split(list: f32) -> (usize, usize) {
    let list = list as u32;
    ((list & ((1 << LENGTH_SHIFT) - 1)) as usize, (list >> LENGTH_SHIFT) as usize)
}

/// The zones of a body that a cluster lies in.
pub fn zones_of(table: &[[f32; 4]], cluster: usize) -> BodyZones {
    unpack_zones(table.get(2 + cluster * OF_A_CLUSTER).copied().unwrap_or_default())
}

fn unpack_zones([low, middle, high, _]: [f32; 4]) -> BodyZones {
    BodyZones(low as u64 | (middle as u64) << 24 | (high as u64) << 48)
}

fn pack_zones(zones: BodyZones) -> [f32; 4] {
    let [low, middle, high] = zones.words();
    [low, middle, high, 0.0]
}

/// Old cooked meshes require the whole part to be covered where a band has since changed shape.
pub(crate) fn expand_legacy_bands(table: &mut [[f32; 4]], clusters: usize) {
    for entry in table.iter_mut().skip(2).step_by(OF_A_CLUSTER).take(clusters) {
        let mut zones = unpack_zones(*entry);
        for region in [BodyRegion::Hips, BodyRegion::Buttocks] {
            if zones.has(BodyZone::new(region, true, 0)) {
                zones = zones | BodyZones::of(region);
            }
        }
        for region in [BodyRegion::Forearms, BodyRegion::Calves] {
            for left in [true, false] {
                let side = (0..region.bands()).fold(BodyZones::NONE, |all, band| all.with(BodyZone::new(region, left, band)));
                if zones.0 & side.0 != 0 {
                    zones = zones | side;
                }
            }
        }
        *entry = pack_zones(zones);
    }
}

/// A list of a cluster. Empty if there is none.
pub fn rooms_of(table: &[[f32; 4]], cluster: usize, which: List) -> impl Iterator<Item = Room> + '_ {
    let entry = table.get(1 + cluster * OF_A_CLUSTER).copied().unwrap_or_default();
    let (first, length) = split(entry[which as usize]);
    table.get(first..first + length).unwrap_or_default().iter().map(|entry| Room::of(*entry))
}

/// The box around a list as the bones hold it, in the space of the mesh. `None` without a list.
pub fn joined(table: &[[f32; 4]], cluster: usize, which: List, bones: &[Affine3A]) -> Option<(Vec3, Vec3)> {
    let [x, y, z, step] = *table.first()?;
    let origin = Vec3::new(x, y, z);
    let all = rooms_of(table, cluster, which).map(|room| {
        let place = bones[usize::from(room.bone).min(bones.len() - 1)];
        let [low, high] = [room.low, room.high].map(|corner| origin + Vec3::from(corner.map(|v| v as f32)) * step);
        let (middle, half) = (place.transform_point3((low + high) * 0.5), (high - low) * 0.5);
        let m = place.matrix3;
        let half = Vec3::from(m.x_axis.abs() * half.x + m.y_axis.abs() * half.y + m.z_axis.abs() * half.z);
        (middle - half, middle + half)
    });
    all.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// How far a camera is from such a box in the world, 0 inside of it and without a list.
pub fn distance(table: &[[f32; 4]], cluster: usize, which: List, bones: &[Affine3A], world: Mat4, camera: Vec3) -> f32 {
    let Some((low, high)) = joined(table, cluster, which, bones) else { return 0.0 };
    let (middle, half) = (world.transform_point3((low + high) * 0.5) - camera, (high - low) * 0.5);
    let axis = |axis: Vec4, half: f32| axis.truncate().abs() * half;
    let half = axis(world.x_axis, half.x) + axis(world.y_axis, half.y) + axis(world.z_axis, half.z);
    (middle.abs() - half).max(Vec3::ZERO).length()
}

/// Headers that the table takes behind those of the clusters. 0 for a table without lists.
pub fn headers_of(table: &[[f32; 4]]) -> usize {
    if table.len() > 1 { table.len().div_ceil(IN_A_HEADER) } else { 0 }
}

/// Puts the table behind the headers of a mesh, which begin at `first` in the buffer of all, and tells each cluster where its
/// entry is. The table has to be sound.
pub fn append(clusters: &mut Vec<GpuClusterHeader>, first: u32, table: &[[f32; 4]]) {
    if headers_of(table) == 0 {
        return;
    }
    let start = (first + clusters.len() as u32) * IN_A_HEADER as u32;
    for (cluster, entry) in clusters.iter_mut().zip((start + 1..).step_by(OF_A_CLUSTER)) {
        if cluster.layout_bits & CLUSTER_BONES != 0 {
            cluster.group = entry;
            cluster.layout_bits |= CLUSTER_ROOMS;
        }
    }
    clusters.extend(table.chunks(IN_A_HEADER).map(|entries| {
        let mut six = [[0.0f32; 4]; IN_A_HEADER];
        six[..entries.len()].copy_from_slice(entries);
        let mut header = GpuClusterHeader::zeroed();
        bytemuck::bytes_of_mut(&mut header).copy_from_slice(bytemuck::cast_slice(&six));
        header
    }));
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::measure;

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use glam::DVec3;
    use horizon_mesh3d::rig::{BodyZones, Influence, Rig};

    use super::{LAST, LENGTH_SHIFT, MOST, OF_A_CLUSTER, Room, pack_zones};
    use crate::cluster::{Face, Surface};
    use crate::dag::Dag;

    /// Steps around the mesh, into which the boxes grow.
    const MARGIN: u32 = 128;

    /// By rising bone. `None` for one with too many bones.
    type Rooms = Option<Vec<Room>>;

    /// The table of a mesh whose clusters are these nodes in this order.
    pub(crate) fn measure(rig: &Rig, surface: &Surface, dag: &Dag, order: &[u32]) -> Vec<[f32; 4]> {
        let [low, high] = surface.room.map(|corner| surface.origin.as_dvec3() + corner * f64::from(surface.step));
        let size = (high - low).max_element().max(1e-6);
        // Far from the origin of the mesh an `f32` has no finer steps than these.
        let least = low.abs().max(high.abs()).max_element() * 1e-6;
        let step = ((size / f64::from(LAST - 2 * MARGIN)).max(least) as f32).next_up();
        let origin = (low - f64::from(step) * f64::from(MARGIN)).as_vec3();
        let grid = [origin.x, origin.y, origin.z, step];

        let place = |point: DVec3| (point - origin.as_dvec3()) / f64::from(step);
        let whole = |v: f64| v.clamp(0.0, f64::from(LAST)) as u32;
        let own: Vec<Rooms> = dag.nodes.iter().map(|node| rooms_of(surface, &node.faces, place, whole)).collect();

        // The parents of a group are the children of later ones, so what is below a group is there before it.
        let mut groups: Vec<Rooms> = Vec::with_capacity(dag.groups.len());
        for group in &dag.groups {
            let below = group.children.iter().filter_map(|child| dag.nodes[*child as usize].from);
            let parts = group.children.iter().chain(&group.parents).map(|node| &own[*node as usize]);
            let joined = below.map(|from| &groups[from as usize]).chain(parts).try_fold(vec![], |all, part| join(all, part.as_deref()?));
            // One step more than what is below it, which is more than all rounding when a shader moves them.
            groups.push(joined.map(|rooms| rooms.into_iter().map(grown).collect()));
        }

        let mut table = vec![grid];
        table.resize(1 + order.len() * OF_A_CLUSTER, [0.0; 4]);
        let mut put = |rooms: &Rooms| -> Option<f32> {
            let Some(rooms) = rooms.as_ref().filter(|rooms| !rooms.is_empty()) else { return Some(0.0) };
            let at = table.len();
            table.extend(rooms.iter().map(|room| room.packed()));
            (table.len() <= 1 << LENGTH_SHIFT).then_some((at as u32 | (rooms.len() as u32) << LENGTH_SHIFT) as f32)
        };
        let groups: Option<Vec<f32>> = groups.iter().map(&mut put).collect();
        let own: Option<Vec<f32>> = order.iter().map(|node| put(&own[*node as usize])).collect();
        // Millions of triangles with bones. Their clusters keep the box of the whole.
        let (Some(groups), Some(own)) = (groups, own) else { return vec![grid] };
        for ((at, node), own) in (1..).step_by(OF_A_CLUSTER).zip(order).zip(own) {
            let node = &dag.nodes[*node as usize];
            let of = |group: Option<u32>| group.map_or(0.0, |group| groups[group as usize]);
            table[at] = [own, of(node.from), of(node.into), at as f32];
            table[at + 1] = pack_zones(zones_of(rig, surface, &node.faces));
        }
        table
    }

    fn zones_of(rig: &Rig, surface: &Surface, faces: &[Face]) -> BodyZones {
        let zone = |vertex: &u32| {
            let [bones, weights] = surface.vertices[*vertex as usize].bones.map(u32::to_le_bytes);
            let zone = rig.zone_of(Influence { bones, weights }, surface.decoded(*vertex));
            zone.map_or(BodyZones::OTHER, |zone| BodyZones::NONE.with(zone))
        };
        faces.iter().flatten().map(zone).fold(BodyZones::NONE, |all, zone| all | zone)
    }

    fn rooms_of(surface: &Surface, faces: &[Face], place: impl Fn(DVec3) -> DVec3, whole: impl Fn(f64) -> u32) -> Rooms {
        let mut rooms: Vec<Room> = vec![];
        for vertex in faces.iter().flatten() {
            let at = place(surface.decoded(*vertex).as_dvec3());
            let (low, high) = ((at.floor() - 1.0).to_array().map(&whole), (at.ceil() + 1.0).to_array().map(&whole));
            let [bones, weights] = surface.vertices[*vertex as usize].bones.map(u32::to_le_bytes);
            for (bone, _) in bones.into_iter().zip(weights).filter(|(_, weight)| *weight > 0) {
                let room = Room { bone, low, high };
                match rooms.binary_search_by_key(&bone, |room| room.bone) {
                    Ok(at) => rooms[at] = rooms[at].joined(room),
                    Err(at) => rooms.insert(at, room),
                }
            }
        }
        (rooms.len() <= MOST).then_some(rooms)
    }

    fn join(mut all: Vec<Room>, part: &[Room]) -> Rooms {
        for room in part {
            match all.binary_search_by_key(&room.bone, |room| room.bone) {
                Ok(at) => all[at] = all[at].joined(*room),
                Err(at) => all.insert(at, *room),
            }
        }
        (all.len() <= MOST).then_some(all)
    }

    fn grown(room: Room) -> Room {
        Room { low: room.low.map(|v| v.saturating_sub(1)), high: room.high.map(|v| (v + 1).min(LAST)), ..room }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_legacy_hip_cluster_needs_the_whole_hip_covered() {
        let zone = BodyZones::named("buttocks.1").unwrap();
        let mut table = [[0.0; 4], [0.0; 4], pack_zones(zone)];
        expand_legacy_bands(&mut table, 1);
        let cluster = zones_of(&table, 0);
        assert_eq!(cluster, BodyZones::named("buttocks").unwrap());
        assert!(!cluster.are_in(zone));
        assert!(table[2][2] > 0.0);
    }

    #[test]
    fn a_room_is_the_same_after_packing() {
        for (bone, low, high) in [
            (0, [0; 3], [0; 3]),
            (255, [LAST; 3], [LAST; 3]),
            (17, [1, 1023, 1024], [1025, 5000, LAST]),
        ] {
            let room = Room { bone, low, high };
            let packed = room.packed();
            assert!(packed.iter().all(|word| *word < EXACT && word.fract() == 0.0), "{packed:?}");
            assert_eq!(Room::of(packed), room);
        }
    }

    #[test]
    fn a_table_that_leads_nowhere_is_refused() {
        let room = Room { bone: 2, low: [1; 3], high: [2; 3] }.packed();
        let list = (5 | 1 << LENGTH_SHIFT) as f32;
        let sound = vec![[0.0, 0.0, 0.0, 0.1], [list, 0.0, list, 1.0], [6.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 3.0], [0.0; 4], room];
        assert!(is_sound(&sound, 2, 3) && is_sound(&[], 2, 3) && is_sound(&sound[..1], 2, 3));
        assert_eq!(rooms_of(&sound, 0, List::Into).count(), 1);
        assert_eq!([zones_of(&sound, 0), zones_of(&sound, 1)], [BodyZones(6 | 1 << 24), BodyZones::NONE]);
        assert_eq!(rooms_of(&sound, 0, List::From).count() + rooms_of(&sound, 1, List::Own).count(), 0);

        assert!(!is_sound(&sound, 2, 2), "a bone that isn't there");
        assert!(!is_sound(&sound[..2], 2, 3), "a cluster without an entry");
        let with = |entry: usize, word: usize, value: f32| {
            let mut other = sound.clone();
            other[entry][word] = value;
            is_sound(&other, 2, 3)
        };
        assert!(!with(0, 3, 0.0) && !with(0, 0, f32::NAN), "a grid without steps");
        assert!(!with(1, 0, (6 | 1 << LENGTH_SHIFT) as f32), "a list behind the end");
        assert!(!with(1, 0, (4 | 1 << LENGTH_SHIFT) as f32), "a list among the clusters");
        assert!(!with(1, 3, 2.0) && !with(5, 0, 0.5) && !with(5, 0, f32::NAN) && !with(5, 0, EXACT));
    }

    #[test]
    fn a_table_lies_behind_the_headers_as_it_is() {
        let table: Vec<[f32; 4]> = (0..8).map(|i| [i as f32, 0.5, i as f32 * 1000.0, EXACT - 1.0]).collect();
        let bones = GpuClusterHeader { layout_bits: CLUSTER_BONES, ..Zeroable::zeroed() };
        let mut headers = vec![bones, bones, GpuClusterHeader::zeroed()];
        append(&mut headers, 10, &table);
        assert_eq!(headers.len(), 3 + headers_of(&table));
        assert_eq!([headers[0].group, headers[1].group, headers[2].group], [13 * 6 + 1, 13 * 6 + 3, 0]);
        assert!(headers[1].layout_bits & CLUSTER_ROOMS != 0 && headers[2].layout_bits == 0);
        let entries: &[[f32; 4]] = bytemuck::cast_slice(&headers[3..]);
        assert_eq!((&entries[..8], &entries[8..]), (&table[..], &[[0.0; 4]; 4][..]));
    }
}

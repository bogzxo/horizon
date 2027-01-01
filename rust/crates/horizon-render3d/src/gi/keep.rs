//! Finished light on its way to a file and back, so that a scene doesn't start dark.
//!
//! Each volume has a file of its own, so another one that is moved or added leaves it as it is. A file belongs to the volume, to
//! the sun and the sky, and to the lamps that reach into it. What stands in the scene is only known when all of it
//! is loaded, and by then the light has long been shown. So the file also says what stood there, and if that is something
//! else now, the probes that see it are drawn again.
//!
//! Many probes take minutes, so their light is written from time to time while it isn't finished. Such a file has how far each
//! probe is as well, and the next start goes on from there as if nothing had been in between.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use horizon_nanite::gpu::{GpuEnvironment, GpuLight};

use super::shares::{Held, Parts};
use super::sight::Ball;
use super::stood::Known;
use super::work::Around;
use super::{COLUMNS, Field, SIGHT_WORDS, TILE};
use crate::resources::Gpu;
use crate::{LightProbeVolume, LightStore, PageJobs};

/// Goes up when the same scene gives other light than before, or the file has another layout.
const VERSION: u32 = 13;
const MAGIC: [u8; 8] = *b"HLIGHT\0\0";
const LAMPS_MAGIC: [u8; 8] = *b"HLAMPS\0\0";

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct Header {
    magic: [u8; 8],
    version: u32,
    probes: u32,
    /// How many [`Known`] are at the end.
    things: u32,
    /// 1 when no probe has anything left to do.
    finished: u32,
    /// Rounds that were added because light still changed.
    added: u32,
    /// The parts that the light has, a bit for each, see [`Held`].
    held: u32,
}

/// How far a probe is, everything that `Probe` knows but its volume.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Progress {
    pub at: [f32; 3],
    /// Its yes and no, a bit for each.
    pub is: u32,
    /// `waited`, `left` and `moves`, and `white` in 255 steps.
    pub times: [u8; 4],
    /// What it is thought to get as long as it has no light, below 0 if nobody has told it anything.
    pub guess: f32,
    pub light: Parts,
    pub change: Parts,
    pub around: Around,
}

/// One part of the light of a probe as it is in the image, without what lies between its rows there.
const LIGHT: usize = (TILE * TILE) as usize * 8;
const LINE: usize = TILE as usize * 8;
const SIGHT: usize = SIGHT_WORDS as usize * 4;

/// Bytes of the places, the sight and one part of the light of so many probes on the card, one behind the other.
fn parts(probes: u32) -> [u64; 3] {
    let rows = u64::from(probes.div_ceil(COLUMNS).max(1));
    let probes = u64::from(probes.max(1));
    [probes * 16, probes * SIGHT_WORDS * 4, rows * u64::from(TILE) * ROW]
}
/// Bytes of a row of the image with the light, which is a multiple of what copies need.
const ROW: u64 = (COLUMNS * TILE) as u64 * 8;
const _: () = assert!(ROW.is_multiple_of(horizon_gpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64));

/// Where each line of a probe's light begins in the image.
fn lines(index: u32) -> impl Iterator<Item = usize> {
    let (column, row) = ((index % COLUMNS) as usize, (index / COLUMNS * TILE) as usize);
    (0..TILE as usize).map(move |line| (row + line) * ROW as usize + column * LINE)
}

/// Pieces of `count` probes that stand in one row of the image both from `from` and from `to` on, as offset and length.
fn runs(from: u32, to: u32, count: u32) -> impl Iterator<Item = (u32, u32)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let left = |first: u32| COLUMNS - (first + at) % COLUMNS;
        let long = (count - at).min(left(from)).min(left(to));
        let run = (at, long);
        at += long;
        (long > 0).then_some(run)
    })
}

/// Where a probe's light begins in a layer of the image, in texels.
fn corner(index: u32, layer: u32) -> horizon_gpu::Origin3d {
    horizon_gpu::Origin3d { x: index % COLUMNS * TILE, y: index / COLUMNS * TILE, z: layer }
}

/// The balls that lamps reach which only one of the lists has. `None` when one of them reaches everything.
pub fn other_lamps(before: &[GpuLight], now: &[GpuLight]) -> Option<Vec<Ball>> {
    let gone = before.iter().filter(|light| !now.contains(light));
    let new = now.iter().filter(|light| !before.contains(light));
    gone.chain(new)
        .map(|light| light.range.is_finite().then(|| Ball { center: light.position.into(), radius: light.range.max(0.0) }))
        .collect()
}

/// Whether a lamp shines on anything in a volume, with a cell around it, because its probes light what stands just outside.
pub fn reaches(light: &GpuLight, volume: &LightProbeVolume) -> bool {
    let to = volume.rotation.inverse() * (Vec3::from(light.position) - volume.position);
    let beside = (to.abs() - volume.half_extent - volume.spacing).max(Vec3::ZERO);
    // Also when it has no end, or a place that is no number.
    !(beside.length() > light.range)
}

/// What the file of a volume is found by.
pub fn name(volume: &LightProbeVolume, environment: &GpuEnvironment, lights: &[GpuLight]) -> Vec<u8> {
    name_with(volume, environment, lights, &crate::trial::now_for_probes())
}

/// `switches` are those that aren't at what is usual, so the name of usual light has nothing of them.
fn name_with(volume: &LightProbeVolume, environment: &GpuEnvironment, lights: &[GpuLight], switches: &str) -> Vec<u8> {
    let mut name = VERSION.to_le_bytes().to_vec();
    let LightProbeVolume { entity: _, position, rotation, half_extent, spacing, blend: _, priority: _ } = *volume;
    name.extend_from_slice(bytemuck::bytes_of(&[position.to_array(), half_extent.to_array(), [spacing, 0.0, 0.0]]));
    name.extend_from_slice(bytemuck::bytes_of(&rotation.to_array()));
    name.extend_from_slice(bytemuck::bytes_of(environment));
    for light in lights.iter().filter(|light| reaches(light, volume)) {
        name.extend_from_slice(bytemuck::bytes_of(light));
    }
    // `distance` compares numbers, and two letters that differ are never near each other.
    name.extend(switches.bytes().flat_map(|letter| f32::from(letter).to_le_bytes()));
    name
}

/// How far apart the light of two names is, 0 for the same. `None` if it is other light. Not every system has the same sine, so
/// the last bits of a sun's direction may be others in a browser than on the PC that published the game.
pub fn distance(a: &[u8], b: &[u8]) -> Option<f32> {
    /// Of 1, and of a larger number of itself.
    const NEAR: f32 = 1e-4;
    let mut largest = 0.0f32;
    if a.len() != b.len() {
        return None;
    }
    let words = |name: &[u8]| name.chunks_exact(4).map(|word| f32::from_le_bytes([word[0], word[1], word[2], word[3]])).collect::<Vec<_>>();
    for (a, b) in words(a).into_iter().zip(words(b)) {
        if a.to_bits() == b.to_bits() {
            continue;
        }
        // The version, the kinds and the flags are whole numbers. As floats they would be so small that no length or colour is.
        if a.is_subnormal() || b.is_subnormal() {
            return None;
        }
        let apart = (a - b).abs() / a.abs().max(1.0);
        // Also if one is no number.
        if !(apart <= NEAR) {
            return None;
        }
        largest = largest.max(apart);
    }
    Some(largest)
}

/// What the list of lamps is found by with which the light of a volume was found last.
pub fn lamps_name(volume: &LightProbeVolume, environment: &GpuEnvironment) -> Vec<u8> {
    let mut name = name(volume, environment, &[]);
    name.extend_from_slice(b"lamps");
    name
}

/// That list as a file, and back. One of another version is as good as none.
fn lamps_file(lamps: &[GpuLight]) -> Vec<u8> {
    let start = [LAMPS_MAGIC.as_slice(), &VERSION.to_le_bytes(), &(lamps.len() as u32).to_le_bytes()].concat();
    [&start, bytemuck::cast_slice(lamps)].concat()
}
pub fn lamps_of(file: &[u8]) -> Vec<GpuLight> {
    let Some((start, lamps)) = file.split_at_checked(16) else { return vec![] };
    let count = u32::from_le_bytes([start[12], start[13], start[14], start[15]]) as usize;
    let ours = start[..8] == LAMPS_MAGIC && start[8..12] == VERSION.to_le_bytes();
    if ours && lamps.len() == count * size_of::<GpuLight>() { bytemuck::pod_collect_to_vec(lamps) } else { vec![] }
}

/// Whether the light in a file has nothing left to do.
pub fn is_finished(file: &[u8]) -> bool {
    file.get(..size_of::<Header>()).is_some_and(|header| {
        let header: Header = bytemuck::pod_read_unaligned(header);
        header.magic == MAGIC && header.version == VERSION && header.finished != 0
    })
}

/// Mixes bytes into a number. Two of them with other starts are enough to tell scenes apart, nobody forges any.
pub fn mixed(start: u64, bytes: &[u8]) -> u64 {
    let mut sum = start;
    for piece in bytes.chunks(8) {
        let mut word = [0; 8];
        word[..piece.len()].copy_from_slice(piece);
        sum = (sum ^ u64::from_le_bytes(word)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        sum ^= sum >> 29;
    }
    sum
}

/// Says which mesh it is, in this run and in the next.
pub fn mesh_name(mesh: &dyn horizon_nanite::MeshAsset) -> u64 {
    let first = mesh.pages().first().map_or([0; 32], |page| page.digest);
    mixed(mixed(1, bytemuck::bytes_of(mesh.header())), &first)
}

const WAITS: u8 = 0;
const READY: u8 = 1;
const FAILED: u8 = 2;

/// What of a volume goes into its file besides the light.
pub struct Part {
    pub name: Vec<u8>,
    /// The name of the list of its lamps, and those that shine on it.
    pub lamps: (Vec<u8>, Vec<GpuLight>),
    /// The number of its first probe.
    pub first: u32,
    pub finished: bool,
    pub added: u32,
    pub probes: Vec<Progress>,
    pub things: Vec<Known>,
}

/// The light of a field that is being read back, for the files of some of its volumes.
pub struct Saving {
    parts: Vec<Part>,
    /// Probes of the whole field, and the parts that their light has.
    probes: u32,
    held: Held,
    buffer: horizon_gpu::Buffer,
    state: Arc<AtomicU8>,
}

impl Saving {
    pub fn start(gpu: &Gpu, field: &Field, volumes: Vec<Part>) -> Self {
        let probes = field.grids.iter().map(super::Grid::len).sum();
        let [places, sight, light] = parts(probes);
        let buffer = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("light on its way to a file"),
            size: places + sight + light * u64::from(field.held.layers()),
            usage: horizon_gpu::BufferUsages::COPY_DST | horizon_gpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&field.places, 0, &buffer, 0, places);
        encoder.copy_buffer_to_buffer(&field.sight, 0, &buffer, places, sight);
        let layout =
            horizon_gpu::TexelCopyBufferLayout { offset: places + sight, bytes_per_row: Some(ROW as u32), rows_per_image: Some((light / ROW) as u32) };
        let texture = &field.light.texture;
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            horizon_gpu::TexelCopyBufferInfo { buffer: &buffer, layout },
            texture.size(),
        );
        gpu.queue.submit([encoder.finish()]);
        let state = Arc::new(AtomicU8::new(WAITS));
        let told = state.clone();
        buffer.map_async(horizon_gpu::MapMode::Read, .., move |result| {
            told.store(if result.is_ok() { READY } else { FAILED }, Ordering::Release);
        });
        Self { parts: volumes, probes, held: field.held, buffer, state }
    }

    /// Hands the light over once it is there. Says whether it is done.
    pub fn finish(&mut self, store: &Arc<dyn LightStore>, jobs: &Arc<dyn PageJobs>) -> bool {
        match self.state.load(Ordering::Acquire) {
            WAITS => return false,
            READY => {
                if let Ok(bytes) = self.buffer.get_mapped_range(..) {
                    let files: Vec<_> = self
                        .parts
                        .drain(..)
                        .flat_map(|mut part| {
                            let (name, lamps) = std::mem::take(&mut part.lamps);
                            [file_of(part, self.probes, self.held, &bytes), (name, lamps_file(&lamps))]
                        })
                        .collect();
                    let store = store.clone();
                    jobs.start(Box::new(move || files.into_iter().for_each(|(name, file)| store.save(&name, file))));
                }
                self.buffer.unmap();
            }
            _ => {}
        }
        true
    }
}

/// The name and the file of a volume, from the bytes of a whole field.
fn file_of(part: Part, all: u32, held: Held, bytes: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let count = part.probes.len();
    let [places, sight, layer] = parts(all).map(|bytes| bytes as usize);
    let (first, light) = (part.first as usize, &bytes[places + sight..]);
    let header = Header {
        magic: MAGIC,
        version: VERSION,
        probes: count as u32,
        things: part.things.len() as u32,
        finished: part.finished.into(),
        added: part.added,
        held: held.bits(),
    };
    let things: &[u8] = bytemuck::cast_slice(&part.things);
    let mut file = Vec::with_capacity(size_of::<Header>() + count * each(held) + things.len());
    file.extend_from_slice(bytemuck::bytes_of(&header));
    file.extend_from_slice(bytemuck::cast_slice(&part.probes));
    file.extend_from_slice(&bytes[first * 16..][..count * 16]);
    file.extend_from_slice(&bytes[places + first * SIGHT..][..count * SIGHT]);
    for light in light.chunks_exact(layer).take(held.layers() as usize) {
        for index in part.first..part.first + count as u32 {
            lines(index).for_each(|at| file.extend_from_slice(&light[at..][..LINE]));
        }
    }
    file.extend_from_slice(things);
    (part.name, file)
}
/// Bytes of a probe in a file with these parts.
fn each(held: Held) -> usize {
    size_of::<Progress>() + 16 + SIGHT + LIGHT * held.layers() as usize
}

/// What a file says of a volume.
pub struct Kept {
    pub finished: bool,
    pub added: u32,
    pub probes: Vec<Progress>,
    pub things: Vec<Known>,
}

/// Puts the light of a file into the part of a field that begins with probe `first`. Nothing if the file isn't one of so many
/// probes, or isn't finished and `finished` is asked for.
pub fn load(gpu: &Gpu, field: &Field, [first, count]: [u32; 2], file: &[u8], finished: bool) -> Option<Kept> {
    let (header, rest) = file.split_at_checked(size_of::<Header>())?;
    let header: Header = bytemuck::pod_read_unaligned(header);
    let fits = Header { magic: MAGIC, version: VERSION, probes: count, ..header } == header;
    // The name of a file says which parts it has, so others mean that something is wrong with it.
    let held = Held::from_bits(header.held).filter(|held| *held == field.held)?;
    if !fits
        || rest.len() != count as usize * each(held) + header.things as usize * size_of::<Known>()
        || finished && header.finished == 0
    {
        return None;
    }
    let (probes, rest) = rest.split_at(count as usize * size_of::<Progress>());
    let (places, rest) = rest.split_at(count as usize * 16);
    let (sight, rest) = rest.split_at(count as usize * SIGHT);
    let (light, things) = rest.split_at(count as usize * LIGHT * held.layers() as usize);
    // Light that was still coming in is all there now.
    let mut places: Vec<[f32; 4]> = bytemuck::pod_collect_to_vec(places);
    places.iter_mut().filter(|place| place[3] > 0.0).for_each(|place| place[3] = 1.0);
    gpu.queue.write_buffer(&field.places, u64::from(first) * 16, bytemuck::cast_slice(&places));
    gpu.queue.write_buffer(&field.sight, u64::from(first) * SIGHT as u64, sight);
    for (layer, light) in (0..held.layers()).zip(light.chunks_exact((count as usize * LIGHT).max(1))) {
        for (at, long) in runs(first, first, count) {
            // Side by side in the image, one behind the other in the file.
            let tiles = &light[at as usize * LIGHT..][..long as usize * LIGHT];
            let line = |line: usize| tiles.chunks_exact(LIGHT).flat_map(move |tile| tile[line * LINE..][..LINE].iter().copied());
            let image: Vec<u8> = (0..TILE as usize).flat_map(line).collect();
            let layout = horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(long * LINE as u32), rows_per_image: None };
            let to = horizon_gpu::TexelCopyTextureInfo { origin: corner(first + at, layer), ..field.light.texture.as_image_copy() };
            let size = horizon_gpu::Extent3d { width: long * TILE, height: TILE, depth_or_array_layers: 1 };
            gpu.queue.write_texture(to, &image, layout, size);
        }
    }
    Some(Kept {
        finished: header.finished != 0,
        added: header.added,
        probes: bytemuck::pod_collect_to_vec(probes),
        things: bytemuck::pod_collect_to_vec(things),
    })
}

/// Takes what the probes of a volume have found from one field into another. Each of `volumes` is the number of its first
/// probe there and here, and how many it has.
pub fn carry(gpu: &Gpu, from: &Field, to: &Field, volumes: &[[u32; 3]]) {
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    for &[there, here, count] in volumes {
        for (old, new, each) in [(&from.places, &to.places, 16), (&from.sight, &to.sight, SIGHT as u64)] {
            let [there, here, bytes] = [there, here, count].map(|probes| u64::from(probes) * each);
            encoder.copy_buffer_to_buffer(old, there, new, here, bytes);
        }
        for (at, long) in runs(there, here, count) {
            // A part that is new there stays black until its probes are drawn.
            for part in from.held.all().filter(|part| to.held.has(*part)) {
                let [old, new] = [from.held, to.held].map(|held| held.layer(part) as u32);
                encoder.copy_texture_to_texture(
                    horizon_gpu::TexelCopyTextureInfo { origin: corner(there + at, old), ..from.light.texture.as_image_copy() },
                    horizon_gpu::TexelCopyTextureInfo { origin: corner(here + at, new), ..to.light.texture.as_image_copy() },
                    horizon_gpu::Extent3d { width: long * TILE, height: TILE, depth_or_array_layers: 1 },
                );
            }
        }
    }
    gpu.queue.submit([encoder.finish()]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_found_by_its_volume_and_the_light_there() {
        let volume = LightProbeVolume {
            entity: 3,
            position: Vec3::ONE,
            rotation: glam::Quat::IDENTITY,
            half_extent: Vec3::ONE,
            spacing: 1.0,
            blend: 0.5,
            priority: 0,
        };
        let noon = GpuEnvironment { sun_color: [9.0; 3], ..Default::default() };
        let lamp = |x: f32| GpuLight { position: [x, 1.0, 1.0], range: 4.0, ..Zeroable::zeroed() };
        let first = name(&volume, &noon, &[]);
        assert_eq!(first, name(&LightProbeVolume { entity: 4, blend: 1.0, priority: 7, ..volume }, &noon, &[]));
        assert_ne!(first, name(&LightProbeVolume { spacing: 2.0, ..volume }, &noon, &[]));
        assert_ne!(first, name(&volume, &GpuEnvironment::default(), &[]));
        // The volume ends at 2 m, there is a cell of 1 m around it, and the lamp reaches 4 m.
        assert_ne!(first, name(&volume, &noon, &[lamp(6.9)]));
        assert_eq!(first, name(&volume, &noon, &[lamp(7.1)]));
        assert_ne!(name(&volume, &noon, &[lamp(3.0)]), name(&volume, &noon, &[lamp(3.5)]));
        // Light that was found with other shadows isn't taken for this one, also not by a game that looks for the nearest.
        let with = |switches: &str| name_with(&volume, &noon, &[], switches);
        assert_eq!(first, with(""));
        let other = ["tile_away=0", "tile_away=0.2", "tile_away=0,leaf_bits=1"].map(with);
        assert!(other.iter().all(|other| super::super::nearest_light(&first, [&other[..]]).is_none()));
        assert_eq!(super::super::nearest_light(&other[0], [&other[1][..], &other[2][..]]), None);
    }

    #[test]
    fn a_list_of_lamps_of_another_version_is_none() {
        let lamp = |x: f32| GpuLight { position: [x, 1.0, 1.0], range: 4.0, ..Zeroable::zeroed() };
        for lamps in [vec![], vec![lamp(1.0), lamp(2.0)]] {
            let file = lamps_file(&lamps);
            assert_eq!(lamps_of(&file), lamps);
            for byte in [0, 8] {
                let mut other = file.clone();
                other[byte] ^= 1;
                assert_eq!(lamps_of(&other), []);
            }
            assert_eq!(lamps_of(&file[..file.len() - 1]), []);
        }
        assert_eq!(lamps_of(&[]), []);
    }

    #[test]
    fn a_name_from_another_system_is_the_same_light() {
        let volume = LightProbeVolume {
            entity: 3,
            position: Vec3::ONE,
            rotation: glam::Quat::from_rotation_y(0.3),
            half_extent: Vec3::ONE,
            spacing: 1.0,
            blend: 0.5,
            priority: 0,
        };
        let lamp = GpuLight { position: [1.0; 3], range: 4.0, color: [5e4, 100.0, 0.0], ..Zeroable::zeroed() };
        let sun = GpuEnvironment { sun_direction: [0.6, -0.8, 0.0], ..Default::default() };
        let of = |sun: &GpuEnvironment, lamps: &[GpuLight]| name(&volume, sun, lamps);
        let first = of(&sun, &[lamp]);
        assert_eq!(distance(&first, &first), Some(0.0));
        let near = |apart: f32| of(&GpuEnvironment { sun_direction: [0.6 + apart, -0.8, 0.0], ..sun }, &[lamp]);
        let bit = distance(&first, &near(1e-7)).unwrap();
        assert!(bit > 0.0 && bit < 1e-6);
        // Large numbers have larger last bits.
        assert!(distance(&first, &of(&sun, &[GpuLight { color: [5e4 + 0.5, 100.0, -0.0], ..lamp }])).is_some());
        assert_eq!(distance(&first, &near(1e-3)), None);
        assert_eq!(distance(&first, &near(f32::NAN)), None);
        assert_eq!(distance(&first, &of(&sun, &[])), None);
        assert_eq!(distance(&first, &of(&sun, &[GpuLight { kind: lamp.kind + 1, ..lamp }])), None);
        assert_eq!(distance(&first, &of(&GpuEnvironment { flags: sun.flags ^ 1, ..sun }, &[lamp])), None);
        let all = [near(1e-3), near(5e-6), near(-1e-7), first[4..].to_vec()];
        assert_eq!(super::super::nearest_light(&first, all.iter().map(Vec::as_slice)), Some(2));
        assert_eq!(super::super::nearest_light(&first, [&all[0][..]]), None);
    }

    #[test]
    fn a_file_has_the_light_of_its_own_probes() {
        let all = 150;
        let [places, sight, light] = parts(all).map(|bytes| bytes as usize);
        let held = Held::from_bits(0b101).unwrap();
        let mut field = vec![0u8; places + sight + light * 2];
        for index in 0..all {
            field[index as usize * 16] = index as u8;
            field[places + index as usize * SIGHT] = index as u8;
            for (line, at) in lines(index).enumerate() {
                field[places + sight + at] = index as u8 ^ line as u8;
                field[places + sight + light + at] = !(index as u8 ^ line as u8);
            }
        }
        // It begins in the first row of the image and ends in the third.
        let (first, count) = (60, 80);
        let probes = vec![Progress::zeroed(); count];
        let things = vec![Known::zeroed(); 5];
        let part = Part { name: vec![7], lamps: Default::default(), first, finished: true, added: 3, probes, things };
        let (name, file) = file_of(part, all, held, &field);
        assert!(is_finished(&file) && !is_finished(&file[1..]) && !is_finished(&[]));
        assert_eq!((name, file.len()), (vec![7], size_of::<Header>() + count * each(held) + 5 * size_of::<Known>()));
        let rest = &file[size_of::<Header>() + count * size_of::<Progress>()..];
        for at in 0..count {
            let index = first as u8 + at as u8;
            assert_eq!([rest[at * 16], rest[count * 16 + at * SIGHT]], [index; 2]);
            let tile = &rest[count * (16 + SIGHT) + at * LIGHT..][..LIGHT];
            assert!((0..TILE as usize).all(|line| tile[line * LINE] == index ^ line as u8), "{at}");
            let second = &rest[count * (16 + SIGHT + LIGHT) + at * LIGHT..][..LIGHT];
            assert!((0..TILE as usize).all(|line| second[line * LINE] == !(index ^ line as u8)), "{at}");
        }
    }

    #[test]
    fn runs_stay_in_a_row_on_both_sides() {
        for (from, to, count) in [(0, 0, 200), (60, 3, 150), (5, 69, 1), (64, 0, 64), (9, 9, 0)] {
            let mut next = 0;
            for (at, long) in runs(from, to, count) {
                assert_eq!(at, next);
                for first in [from + at, to + at] {
                    assert_eq!(first / COLUMNS, (first + long - 1) / COLUMNS, "{from} {to} {at}");
                }
                next += long;
            }
            assert_eq!(next, count);
        }
    }
}

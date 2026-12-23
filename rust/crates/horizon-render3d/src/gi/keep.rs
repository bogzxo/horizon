//! Finished light on its way to a file and back, so that a scene doesn't start dark.
//!
//! A file belongs to volumes of probes and to the light in the scene. What stands in the scene is only known when all of it
//! is loaded, and by then the light has long been shown. So the file also says what stood there, and if that is something
//! else now, all probes are drawn again.
//!
//! Many probes take minutes, so their light is written from time to time while it isn't finished. Such a file has how far each
//! probe is as well, and the next start goes on from there as if nothing had been in between.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::Vec4;
use horizon_nanite::gpu::{GpuEnvironment, GpuLight, INSTANCE_VISIBLE};

use super::stood::Shape;
use super::work::Around;
use super::{COLUMNS, Field, SIGHT_WORDS, TILE};
use crate::resources::Gpu;
use crate::{LightProbeVolume, LightStore, PageJobs, RenderWorld3D};

/// Goes up when the same scene gives other light than before, or the file has another layout.
const VERSION: u32 = 5;
const MAGIC: [u8; 8] = *b"HLIGHT\0\0";

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct Header {
    magic: [u8; 8],
    version: u32,
    probes: u32,
    content: [u64; 2],
    /// How many [`Progress`] follow the light, one for each probe or none.
    unfinished: u32,
    /// See [`Unfinished`].
    looking: u32,
    added: u32,
    pad: u32,
}

/// How far a probe is, everything that `Probe` knows but its volume.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Progress {
    pub at: [f32; 3],
    /// Its yes and no, a bit for each.
    pub is: u32,
    /// `waited`, `left` and `moves`.
    pub times: [u8; 4],
    pub light: f32,
    pub change: f32,
    pub pad: u32,
    pub around: Around,
}

/// Where the work on the light was. Without any probes the light is finished.
#[derive(Default)]
pub struct Unfinished {
    pub looking: bool,
    pub added: u32,
    pub probes: Vec<Progress>,
}

/// Bytes of the places, the sight and the light of so many probes, one behind the other.
fn parts(probes: u32) -> [u64; 3] {
    let rows = u64::from(probes.div_ceil(COLUMNS).max(1));
    let probes = u64::from(probes.max(1));
    [probes * 16, probes * SIGHT_WORDS * 4, rows * u64::from(TILE) * ROW]
}
/// Bytes of a row of the image with the light, which is a multiple of what copies need.
const ROW: u64 = (COLUMNS * TILE) as u64 * 8;
const _: () = assert!(ROW.is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64));

/// What a file is found by.
pub fn name(volumes: &[LightProbeVolume], environment: &GpuEnvironment, lights: &[GpuLight]) -> Vec<u8> {
    let mut name = VERSION.to_le_bytes().to_vec();
    for v in volumes {
        let LightProbeVolume { entity: _, position, rotation, half_extent, spacing, blend: _, priority } = *v;
        let numbers = [position.to_array(), half_extent.to_array(), [spacing, priority as f32, 0.0]];
        name.extend_from_slice(bytemuck::bytes_of(&numbers));
        name.extend_from_slice(bytemuck::bytes_of(&rotation.to_array()));
    }
    name.extend_from_slice(bytemuck::bytes_of(environment));
    name.extend_from_slice(bytemuck::cast_slice(lights));
    name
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

/// What stands in the world. The order of the instances and the numbers of meshes and materials don't matter, because they
/// depend on what was loaded first.
pub fn content(world: &RenderWorld3D, meshes: &[Shape]) -> [u64; 2] {
    let mut sum = [0u64; 2];
    for instance in world.instances.iter().filter(|i| i.flags & INSTANCE_VISIBLE != 0) {
        let mesh = meshes.get(instance.mesh as usize).map_or(0, |mesh| mesh.name);
        let first = world.instance_materials.get(instance.material_base as usize);
        let material = first.and_then(|at| world.materials.get(*at as usize));
        for (seed, sum) in (1u64..).zip(&mut sum) {
            let mut one = mixed(seed ^ mesh, bytemuck::bytes_of(&instance.world));
            if let Some(material) = material {
                one = mixed(one, bytemuck::bytes_of(&material.base_color));
                one = mixed(one, bytemuck::bytes_of(&material.emissive));
                one = mixed(one, bytemuck::bytes_of(&material.reserved));
            }
            *sum = sum.wrapping_add(one);
        }
    }
    sum
}

const WAITS: u8 = 0;
const READY: u8 = 1;
const FAILED: u8 = 2;

/// The light of a field that is being read back.
pub struct Saving {
    name: Vec<u8>,
    header: Header,
    unfinished: Vec<Progress>,
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
}

impl Saving {
    pub fn start(gpu: &Gpu, field: &Field, name: Vec<u8>, content: [u64; 2], work: Unfinished) -> Self {
        let probes = field.grids.iter().map(super::Grid::len).sum();
        let [places, sight, light] = parts(probes);
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("light on its way to a file"),
            size: places + sight + light,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&field.places, 0, &buffer, 0, places);
        encoder.copy_buffer_to_buffer(&field.sight, 0, &buffer, places, sight);
        let layout = wgpu::TexelCopyBufferLayout { offset: places + sight, bytes_per_row: Some(ROW as u32), rows_per_image: None };
        let texture = &field.light.texture;
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout },
            texture.size(),
        );
        gpu.queue.submit([encoder.finish()]);
        let state = Arc::new(AtomicU8::new(WAITS));
        let told = state.clone();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            told.store(if result.is_ok() { READY } else { FAILED }, Ordering::Release);
        });
        let Unfinished { looking, added, probes: unfinished } = work;
        let header = Header {
            magic: MAGIC,
            version: VERSION,
            probes,
            content,
            unfinished: unfinished.len() as u32,
            looking: looking.into(),
            added,
            pad: 0,
        };
        Self { name, header, unfinished, buffer, state }
    }

    /// Hands the light over once it is there. Says whether it is done.
    pub fn finish(&mut self, store: &Arc<dyn LightStore>, jobs: &Arc<dyn PageJobs>) -> bool {
        match self.state.load(Ordering::Acquire) {
            WAITS => return false,
            READY => {
                if let Ok(bytes) = self.buffer.get_mapped_range(..) {
                    let file = [bytemuck::bytes_of(&self.header), &bytes[..], bytemuck::cast_slice(&self.unfinished)].concat();
                    let (name, store) = (std::mem::take(&mut self.name), store.clone());
                    jobs.start(Box::new(move || store.save(&name, file)));
                }
                self.buffer.unmap();
            }
            _ => {}
        }
        true
    }
}

/// Puts the light of a file into a field. Gives where each probe stands with 1 for one that counts, and what stood in the
/// scene, and how far the work was. Nothing if the file is none of these probes, or isn't finished and `finished` is asked for.
pub fn load(gpu: &Gpu, field: &Field, file: &[u8], finished: bool) -> Option<(Vec<Vec4>, [u64; 2], Unfinished)> {
    let (header, rest) = file.split_at_checked(size_of::<Header>())?;
    let header: Header = bytemuck::pod_read_unaligned(header);
    let probes = field.grids.iter().map(super::Grid::len).sum();
    let sizes = parts(probes).map(|bytes| bytes as usize);
    let fits = Header { magic: MAGIC, version: VERSION, probes, ..header } == header;
    let known = if finished { header.unfinished == 0 } else { [0, probes].contains(&header.unfinished) };
    let more = header.unfinished as usize * size_of::<Progress>();
    if !fits || !known || rest.len() != sizes.iter().sum::<usize>() + more {
        return None;
    }
    let (rest, more) = rest.split_at(rest.len() - more);
    let (places, rest) = rest.split_at(sizes[0]);
    let (sight, light) = rest.split_at(sizes[1]);
    gpu.queue.write_buffer(&field.places, 0, places);
    gpu.queue.write_buffer(&field.sight, 0, sight);
    let texture = &field.light.texture;
    let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(ROW as u32), rows_per_image: None };
    gpu.queue.write_texture(texture.as_image_copy(), light, layout, texture.size());
    let work = Unfinished { looking: header.looking != 0, added: header.added, probes: bytemuck::pod_collect_to_vec(more) };
    Some((bytemuck::pod_collect_to_vec(places), header.content, work))
}

#[cfg(test)]
mod tests {
    use horizon_nanite::gpu::{GpuInstance, GpuMaterial};

    use super::*;

    fn world(order: [usize; 2]) -> RenderWorld3D {
        let one = |at: usize| GpuInstance {
            world: [[at as f32 + 1.0; 4]; 3],
            flags: INSTANCE_VISIBLE,
            mesh: at as u32,
            material_base: at as u32,
            ..Zeroable::zeroed()
        };
        let red = GpuMaterial { base_color: [1.0, 0.0, 0.0, 1.0], ..Default::default() };
        RenderWorld3D {
            instances: order.map(one).to_vec(),
            instance_materials: vec![0, 1],
            materials: vec![GpuMaterial::default(), red],
            ..Default::default()
        }
    }

    #[test]
    fn a_scene_is_known_again_in_another_order_and_not_with_something_moved() {
        let named = |names: [u64; 2]| names.map(|name| Shape { name, ..Shape::NONE });
        let first = content(&world([0, 1]), &named([7, 8]));
        assert_eq!(first, content(&world([1, 0]), &named([7, 8])));
        assert_ne!(first, content(&world([0, 1]), &named([7, 9])));
        let mut other = world([0, 1]);
        other.instances[0].world[0][3] += 0.5;
        assert_ne!(first, content(&other, &named([7, 8])));
        other = world([0, 1]);
        other.materials[1].base_color[1] = 0.5;
        assert_ne!(first, content(&other, &named([7, 8])));
    }

    #[test]
    fn a_file_is_found_by_the_light_and_the_volumes() {
        let volume = LightProbeVolume {
            entity: 3,
            position: glam::Vec3::ONE,
            rotation: glam::Quat::IDENTITY,
            half_extent: glam::Vec3::ONE,
            spacing: 1.0,
            blend: 0.5,
            priority: 0,
        };
        let noon = GpuEnvironment { sun_color: [9.0; 3], ..Default::default() };
        let first = name(&[volume], &noon, &[]);
        assert_eq!(first, name(&[LightProbeVolume { entity: 4, blend: 1.0, ..volume }], &noon, &[]));
        assert_ne!(first, name(&[LightProbeVolume { spacing: 2.0, ..volume }], &noon, &[]));
        assert_ne!(first, name(&[volume], &GpuEnvironment::default(), &[]));
        assert_ne!(first, name(&[volume], &noon, &[Zeroable::zeroed()]));
    }
}

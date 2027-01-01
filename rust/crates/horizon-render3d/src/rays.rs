//! Geometry shared by the native lighting passes. Read the same validated
//! Nanite leaf triangles as rasterization, independently of camera visibility.
//! Disk reads and decompression run on the existing page workers.
use crate::{PageJobs, RayStats3D, RayStatus3D, RenderWorld3D, resources::Gpu, stream::Stream};
use glam::Vec3;
use horizon_gpu::{RayMesh, RayPose, RayScene};
use horizon_nanite::{
    MeshAsset,
    format::page_is_sound,
    gpu::*,
    payload::{ClusterReader, octahedral},
};
use std::{
    collections::HashMap,
    sync::{Arc, mpsc},
};

mod hits;
mod indirect;
pub(crate) use hits::HitTable;
mod sun;
pub(crate) use sun::RaySun;

// The page pool, not this submission window, sets thread count. Some
// districts have hundreds of tiny meshes. Bound both count and volume so
// their cold start doesn't take a frame for every four chairs.
const MAX_JOBS: usize = 64;
const PENDING_TRIANGLES: u64 = 500_000;
const MAX_TRIANGLES: u64 = 2_000_000;
const UPLOAD_TRIANGLES: usize = 250_000;
const MAX_INSTANCES: usize = 65_536;
const MIB: u64 = 1 << 20;

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
struct Key {
    mesh: u32,
    /// An opaque subset may differ between instances with material overrides.
    opaque: [u64; 4],
    // Only meshes that mask emissive areas need texture coordinates in the ray scene.
    mapped: [u64; 4],
}

impl Key {
    fn for_instance(world: &RenderWorld3D, inst: &GpuInstance, count: u32, reflections: bool) -> Option<Self> {
        let mut key = Self { mesh: inst.mesh, opaque: [0; 4], mapped: [0; 4] };
        for slot in 0..(count as usize).min(256) {
            let Some(&index) = world.instance_materials.get(inst.material_base as usize + slot) else { continue };
            let Some(mat) = world.materials.get(index as usize) else { continue };
            if matches!(mat.shader_class, CLASS_GLASS | CLASS_HAIR | CLASS_FOLIAGE) || mat.alpha_cutoff > 0. {
                continue;
            }
            key.opaque[slot / 64] |= 1 << (slot % 64);
            if mat.emissive_map & 32768 != 0 || (reflections && mat.base_color_map & 32768 != 0) {
                key.mapped[slot / 64] |= 1 << (slot % 64);
            }
        }
        (key.opaque != [0; 4]).then_some(key)
    }
    fn accepts(&self, slot: u8) -> bool {
        self.opaque[slot as usize / 64] & (1 << (slot % 64)) != 0
    }
}

#[derive(Default)]
struct Triangles {
    vertices: Vec<[f32; 3]>,
    indices: Vec<u32>,
    attributes: HitData,
}

#[derive(Default)]
struct HitData {
    // Oct normal, material slot and relative word offset to three half2 UVs, in primitive order.
    faces: Vec<[u32; 2]>,
    uv: Vec<[u32; 3]>,
}

impl HitData {
    fn push(&mut self, normal: Vec3, slot: u8, mapped: bool, uv: impl FnOnce() -> [glam::Vec2; 3]) {
        let mut material = u32::from(slot);
        if mapped {
            // The final offset is relative to the beginning of this primitive, so
            // reordering or instancing complete meshes never requires repacking UVs.
            material |= (self.uv.len() as u32 + 1) << 8;
            self.uv.push(uv().map(|v| {
                let [u, v] = v.to_array().map(|x| u32::from(half::f16::from_f32(x.clamp(-65504., 65504.)).to_bits()));
                u | (v << 16)
            }));
        }
        self.faces.push([octahedral(normal), material]);
    }

    fn finish(&mut self) {
        if self.uv.is_empty() {
            return;
        }
        // Even if every triangle is textured, the largest offset fits in 24 bits.
        const _: () = assert!(MAX_TRIANGLES * 5 < 1 << 24);
        let end = self.faces.len() as u32;
        for (i, [_, material]) in self.faces.iter_mut().enumerate() {
            let uv = *material >> 8;
            if uv != 0 {
                let words = 2 * (end - i as u32) + 3 * (uv - 1);
                *material = (*material & 255) | (words << 8);
            }
        }
    }
}

fn decode(asset: &dyn MeshAsset, key: Key) -> Option<Triangles> {
    let mut page = vec![0u32; PAGE_WORDS as usize];
    let mut result = Triangles::default();
    for (id, p) in asset.pages().iter().enumerate() {
        let first = p.first_cluster as usize;
        let clusters = asset.clusters().get(first..first + p.cluster_count as usize)?;
        if !clusters.iter().any(|c| c.child_page == NONE && c.layout_bits & CLUSTER_BRICKS == 0) {
            continue;
        }
        let bytes = bytemuck::cast_slice_mut(&mut page);
        asset.read_page(id as u32, bytes).ok()?;
        if !page_is_sound(asset, id as u32, bytes) {
            return None;
        }
        #[cfg(target_endian = "big")]
        for word in &mut page {
            *word = u32::from_le(*word);
        }
        for c in clusters {
            if c.child_page != NONE || c.layout_bits & CLUSTER_BRICKS != 0 {
                continue;
            }
            let cluster = ClusterReader::new(page.get(c.data_offset as usize..)?, c)?;
            let base = u32::try_from(result.vertices.len()).ok()?;
            result.vertices.extend((0..cluster.vertex_count()).map(|i| cluster.position(i).to_array()));
            let start = result.indices.len();
            for t in 0..cluster.triangle_count() {
                let tri = cluster.triangle(t);
                if !key.accepts(tri.material_slot) {
                    continue;
                }
                if result.attributes.faces.len() as u64 >= MAX_TRIANGLES {
                    return None;
                }
                let indices = tri.vertices.map(|v| base + u32::from(v));
                let [a, b, c] = indices.map(|i| Vec3::from_array(result.vertices[i as usize]));
                let Some(normal) = (b - a).cross(c - a).try_normalize() else { continue };
                result.indices.extend(indices);
                let slot = tri.material_slot;
                let mapped = key.mapped[slot as usize / 64] & (1 << (slot % 64)) != 0;
                result.attributes.push(normal, slot, mapped, || tri.vertices.map(|i| cluster.uv(i as usize)));
            }
            if start == result.indices.len() {
                result.vertices.truncate(base as usize)
            }
        }
    }
    result.attributes.finish();
    (!result.indices.is_empty()).then_some(result)
}

enum State {
    Reading(mpsc::Receiver<Option<Triangles>>),
    Ready(RayMesh, HitData),
    Failed,
    Budget,
}

struct Entry {
    asset: Arc<dyn MeshAsset>,
    state: State,
    touched: bool,
}

impl Entry {
    fn request(asset: &Arc<dyn MeshAsset>, key: Key, jobs: &dyn PageJobs) -> Self {
        let (tx, rx) = mpsc::sync_channel(1);
        let source = asset.clone();
        jobs.start(Box::new(move || {
            let _ = tx.send(decode(&*source, key));
        }));
        Self { asset: asset.clone(), state: State::Reading(rx), touched: true }
    }
}

#[derive(Default)]
pub(crate) struct RayWorld {
    cache: HashMap<Key, Entry>,
    pub(crate) indirect: indirect::Indirect,
    pub scene: Option<RayScene>,
    pub hits: Option<HitTable>,
    visible_surfaces: bool,
    specular_uv: bool,
    pub stats: RayStats3D,
    /// Some shadow casters can only be represented by the atlas.
    pub atlas_casters: bool,
    pub sun: Option<horizon_gpu::ComputePipeline>,
    meshes: Vec<RayMesh>,
    poses: Vec<RayPose>,
    // Reused on every moving frame.
    next_meshes: Vec<RayMesh>,
    next_poses: Vec<RayPose>,
    limit: u64,
    views: Vec<([i32; 3], u32)>,
    material_versions: [u64; 2],
    instance_count: usize,
    revision: u64,
}

fn visibility_mask(flags: u32, surfaces: bool) -> u8 {
    u8::from(instance_casts_shadow(flags)) | (u8::from(surfaces && flags & INSTANCE_VISIBLE != 0) << 1)
}

fn near(world: &RenderWorld3D, inst: &GpuInstance, asset: &dyn MeshAsset) -> bool {
    let head = asset.header();
    let lo = Vec3::from_array(head.bounds_min);
    let hi = Vec3::from_array(head.bounds_max);
    let p = ((lo + hi) * 0.5).extend(1.);
    let centre = Vec3::from_array(inst.world.map(|row| glam::Vec4::from_array(row).dot(p)));
    let radius = (hi - lo).length() * 0.5 * inst.max_scale;
    world.views.iter().any(|v| {
        v.settings.rays.enabled()
            && v.camera.position.distance_squared(centre) < (radius + v.settings.rays.reach() + 2.).powi(2)
    })
}

impl RayWorld {
    pub fn waiting(&self) -> bool {
        self.stats.pending > 0
    }

    fn finish_reads(&mut self, gpu: &Gpu) {
        let mut room = self.limit.saturating_sub(
            self.cache
                .values()
                .map(|e| match &e.state {
                    State::Ready(mesh, _) => mesh.size(),
                    _ => 0,
                })
                .sum::<u64>(),
        );
        let mut uploads = UPLOAD_TRIANGLES;
        for entry in self.cache.values_mut() {
            entry.touched = false;
            let State::Reading(rx) = &entry.state else { continue };
            if uploads == 0 {
                continue;
            }
            let data = match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => continue,
                Ok(Some(data)) => data,
                _ => {
                    entry.state = State::Failed;
                    continue;
                }
            };
            uploads = uploads.saturating_sub(data.attributes.faces.len());
            if room == 0 {
                entry.state = State::Budget;
                continue;
            }
            match gpu.device.create_ray_mesh(&data.vertices, &data.indices) {
                Ok(mesh) if mesh.size() <= room => {
                    room -= mesh.size();
                    entry.state = State::Ready(mesh, data.attributes);
                }
                Ok(_) => entry.state = State::Budget,
                Err(e) => {
                    horizon_core::log_warning!("Ray mesh skipped: {e}");
                    entry.state = State::Failed;
                }
            }
        }
    }

    pub fn prepare(&mut self, gpu: &Gpu, world: &RenderWorld3D, stream: &Stream, jobs: &dyn PageJobs) -> RayStats3D {
        let effects = || world.views.iter().map(|v| v.settings.rays);
        let sun = effects().any(|s| s.sun_shadows)
            && world.environment.flags & SUN_SHADOWS != 0
            && world.shares.on(&world.environment).sun_color.iter().any(|&x| x > 0.)
            && Vec3::from_array(world.environment.sun_direction).try_normalize().is_some();
        let gi = effects().any(|s| s.rtxgi);
        let reflections = world.views.iter().any(|v| v.settings.reflections && v.settings.rays.reflections);
        let occlusion = world.views.iter().any(|v| v.settings.gtao && v.settings.rays.occlusion);
        let lamps = effects().any(|s| s.local_shadows) && world.lights.iter().any(|light| light.shadow != 0);
        let requested = sun || gi || reflections || occlusion || lamps;
        let supported = gpu.caps.ray_queries && requested;
        let mut fallback = None;
        if gi && supported {
            fallback = self.indirect.reason(gpu);
            if fallback.is_none() && !effects().any(|s| s.rtxgi && s.cache_entries() > 0) {
                fallback = Some("RTXGI cache budget below 3 MiB");
            }
        }
        let use_cache = gi && fallback.is_none() && supported;
        let largest = effects()
            .filter(|s| {
                (sun && s.sun_shadows) || (use_cache && s.rtxgi) || (reflections && s.reflections)
                    || (occlusion && s.occlusion) || (lamps && s.local_shadows)
            })
            .map(|s| s.geometry_mib)
            .max();
        if !supported || largest.is_none() {
            if self.limit != 0 || !self.cache.is_empty() || self.scene.is_some() {
                self.indirect.release();
                *self = Self { indirect: std::mem::take(&mut self.indirect), ..Default::default() };
            }
            let status = if requested { RayStatus3D::Unsupported } else { RayStatus3D::Off };
            self.stats = RayStats3D {
                status,
                gi_fallback: fallback,
                reflection_fallback: reflections.then_some("Hardware ray queries unavailable"),
                ..Default::default()
            };
            return self.stats;
        }
        let limit = u64::from(largest.unwrap().min(4096)) * MIB;
        if self.limit != limit {
            self.indirect.release();
            *self = Self { limit, indirect: std::mem::take(&mut self.indirect), ..Default::default() };
        }
        if self.specular_uv != reflections || self.visible_surfaces != (use_cache || reflections) {
            self.views.clear();
            self.specular_uv = reflections;
            self.visible_surfaces = use_cache || reflections;
        }
        self.stats = self.geometry(gpu, world, stream, jobs, sun);
        self.stats.local_shadows = false;
        self.stats.occlusion = false;
        self.stats.reflections = false;
        self.stats.reflection_fallback = None;
        self.stats.hit_bytes = 0;
        self.stats.rtxgi = false;
        self.stats.gi_bytes = 0;
        self.stats.gi_queries = 0;
        self.stats.gi_entries = 0;
        self.stats.gi_fallback = fallback;
        // Do not continually repack a partial scene during the initial stream.
        let problem = if !self.visible_surfaces {
            self.hits = None;
            None
        } else if let Some(scene) = &self.scene {
            if self.stats.pending > 0 && self.hits.is_none() {
                Some("Waiting for ray geometry")
            } else {
                if self.hits.as_ref().is_none_or(|h| h.scene != *scene) {
                    self.hits = HitTable::new(gpu, scene, &self.cache, &self.meshes);
                }
                self.hits.is_none().then_some("Ray hit table exceeds the device binding limit")
            }
        } else {
            self.hits = None;
            Some("No resident ray geometry")
        };
        if let Some(hits) = &self.hits {
            self.stats.hit_bytes = hits.buffer.size();
        }
        if reflections {
            self.stats.reflection_fallback = problem;
        }
        if use_cache && self.hits.is_some() {
            self.indirect.prepare(gpu, world, &mut self.stats);
        } else {
            if use_cache {
                self.stats.gi_fallback = problem;
            }
            self.indirect.release();
        }
        self.stats
    }

    fn geometry(
        &mut self,
        gpu: &Gpu,
        world: &RenderWorld3D,
        stream: &Stream,
        jobs: &dyn PageJobs,
        shadow: bool,
    ) -> RayStats3D {
        let limit = self.limit;
        let views = world
            .views
            .iter()
            .filter(|v| v.settings.rays.enabled())
            .map(|v| (v.camera.position.floor().as_ivec3().to_array(), v.settings.rays.reach().to_bits()));
        let same_views = views.clone().eq(self.views.iter().copied());
        if self.stats.status != RayStatus3D::Off
            && !self.waiting()
            && same_views
            && self.revision == stream.drawn_revision
            && self.instance_count == world.instances.len()
            && !world.material_versions.contains(&0)
            && self.material_versions == world.material_versions
            && (world.moved.is_empty() || world.only_marks)
        {
            self.stats.sun_shadows = shadow && self.scene.is_some();
            return self.stats;
        }
        self.revision = stream.drawn_revision;
        self.instance_count = world.instances.len();
        self.material_versions = world.material_versions;
        if !same_views {
            self.views.clear();
            self.views.extend(views)
        }
        self.finish_reads(gpu);
        self.next_meshes.clear();
        self.next_poses.clear();
        let backend = if !self.stats.backend.is_empty() {
            self.stats.backend
        } else {
            match gpu.device.adapter_info().backend {
                horizon_gpu::Backend::Dx12 => "DXR",
                horizon_gpu::Backend::Vulkan => "Vulkan",
                horizon_gpu::Backend::Metal => "Metal",
                _ => "",
            }
        };
        let mut stats =
            RayStats3D { backend, rebuilds: self.stats.rebuilds, refits: self.stats.refits, ..Default::default() };
        let mut jobs_left =
            MAX_JOBS.saturating_sub(self.cache.values().filter(|e| matches!(e.state, State::Reading(_))).count());
        let mut decoding = self
            .cache
            .values()
            .filter(|e| matches!(e.state, State::Reading(_)))
            .map(|e| e.asset.header().source_triangles)
            .sum::<u64>();
        let max = MAX_INSTANCES.min(gpu.device.limits().max_tlas_instance_count as usize);
        self.atlas_casters = false;
        for (index, inst) in world.instances.iter().enumerate() {
            // Shadow-only objects must never appear in a mirror. A visible
            // non-caster can still reflect and emit radiance.
            let mask = visibility_mask(inst.flags, self.visible_surfaces);
            if mask == 0 { continue; }
            let caster = mask & 1 != 0;
            if inst.flags & (INSTANCE_SWAYS | INSTANCE_PART | INSTANCE_WHOLE | INSTANCE_LEAVES) != 0 || inst.pose != 0 {
                self.atlas_casters |= caster;
                continue;
            }
            let Some(asset) = stream.drawn_mesh(inst.mesh) else {
                self.atlas_casters |= caster;
                continue;
            };
            if asset.header().flags & CLUSTER_SWAYS != 0 {
                self.atlas_casters |= caster;
                continue;
            }
            if !near(world, inst, &**asset) { continue; }
            let slots = asset.header().material_slot_count;
            let Some(key) = Key::for_instance(world, inst, slots, self.specular_uv) else {
                self.atlas_casters |= caster;
                continue;
            };
            self.atlas_casters |= caster && key.opaque.iter().map(|bits| bits.count_ones()).sum::<u32>() < slots;
            if self.next_meshes.len() >= max
                || index >= 1 << 24
                || asset.header().source_triangles > MAX_TRIANGLES
                || limit == 0
            {
                stats.skipped += 1;
                continue;
            }
            if self.cache.get(&key).is_none_or(|e| !Arc::ptr_eq(&e.asset, asset)) {
                if jobs_left == 0 || decoding >= PENDING_TRIANGLES {
                    stats.pending += 1;
                    continue;
                }
                jobs_left -= 1;
                decoding += asset.header().source_triangles;
                self.cache.insert(key, Entry::request(asset, key, jobs));
            }
            let entry = self.cache.get_mut(&key).unwrap();
            if !entry.touched {
                if let State::Ready(mesh, attributes) = &entry.state {
                    stats.meshes += 1;
                    stats.triangles += attributes.faces.len() as u64;
                    stats.bytes += mesh.size();
                }
                entry.touched = true;
            }
            match &entry.state {
                State::Reading(_) => stats.pending += 1,
                State::Failed | State::Budget => stats.skipped += 1,
                State::Ready(mesh, _) => {
                    let transform = bytemuck::cast(inst.world);
                    let pose = RayPose { transform, id: index as u32, mask };
                    if !pose.is_valid() {
                        stats.skipped += 1;
                        continue;
                    }
                    self.next_meshes.push(mesh.clone());
                    self.next_poses.push(pose);
                }
            }
        }
        let evicted = self.cache.values().any(|e| !e.touched && matches!(e.state, State::Ready(..)));
        self.cache.retain(|_, e| e.touched);
        if evicted {
            // Only retry budget refusals after space really became available.
            let before = self.cache.len();
            self.cache.retain(|_, e| !matches!(e.state, State::Budget));
            if self.cache.len() != before {
                stats.pending += 1;
            }
        }
        if self.next_meshes.is_empty() {
            self.scene = None;
        } else if self.scene.is_none() || self.meshes != self.next_meshes {
            self.scene = match gpu.device.create_ray_scene(&self.next_meshes, &self.next_poses) {
                Ok(scene) => {
                    stats.rebuilds += 1;
                    Some(scene)
                }
                Err(e) => {
                    horizon_core::log_warning!("Ray scene unavailable: {e}");
                    stats.skipped += 1;
                    None
                }
            };
        } else if self.poses != self.next_poses
            && let Some(scene) = &self.scene
        {
            if let Err(e) = gpu.queue.update_ray_scene(scene, &self.next_poses) {
                horizon_core::log_warning!("Ray updates unavailable: {e}");
                self.scene = None;
                stats.skipped += 1;
            } else {
                stats.refits += 1
            }
        }
        std::mem::swap(&mut self.meshes, &mut self.next_meshes);
        std::mem::swap(&mut self.poses, &mut self.next_poses);
        self.next_meshes.clear();
        stats.status = if stats.pending > 0 {
            RayStatus3D::Loading
        } else if stats.skipped > 0 {
            RayStatus3D::Limited
        } else if self.scene.is_none() {
            RayStatus3D::NoGeometry
        } else {
            RayStatus3D::Ready
        };
        if let Some(scene) = &self.scene {
            stats.bytes += scene.size();
            stats.instances = self.meshes.len() as u32;
            stats.sun_shadows = shadow;
        }
        if stats.status != self.stats.status {
            horizon_core::log_info!(
                "Native ray scene {:?} on {:?}, {} meshes, {} triangles, {} instances, {} MiB, {} pending, {} skipped",
                stats.status,
                gpu.device.adapter_info().backend,
                stats.meshes,
                stats.triangles,
                stats.instances,
                stats.bytes / MIB,
                stats.pending,
                stats.skipped
            );
        }
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ray_masks_separate_shadows_from_visible_surfaces() {
        assert_eq!(visibility_mask(0, true), 0);
        assert_eq!(visibility_mask(INSTANCE_VISIBLE, true), 3);
        assert_eq!(visibility_mask(INSTANCE_VISIBLE | INSTANCE_NO_SHADOW, true), 2);
        assert_eq!(visibility_mask(INSTANCE_SHADOW_ONLY, true), 1);
        assert_eq!(visibility_mask(INSTANCE_VISIBLE | INSTANCE_NO_SHADOW, false), 0);
    }

    #[test]
    fn hit_uv_offsets_are_sparse_and_relative_to_each_primitive() {
        let mut data = HitData::default();
        data.push(Vec3::Y, 255, false, || panic!("unmapped triangles must not read UVs"));
        data.push(Vec3::Z, 1, true, || [glam::Vec2::new(1., 0.5); 3]);
        data.push(Vec3::Y, 11, false, || unreachable!());
        data.push(-Vec3::X, 207, true, || [glam::Vec2::new(-1., 2.); 3]);
        data.finish();
        let mut table = vec![0xdead_beefu32; 8];
        table.extend_from_slice(bytemuck::cast_slice(&data.faces));
        table.extend_from_slice(bytemuck::cast_slice(&data.uv));
        assert_eq!(table[9], 255);
        assert_eq!(table[13], 11);
        for (face, slot, uv) in [(1, 1, 0x3800_3c00), (3, 207, 0x4000_bc00)] {
            let base = 8 + 2 * face;
            let record = table[base + 1];
            assert_eq!(record & 255, slot);
            let offset = base + (record >> 8) as usize;
            assert_eq!(&table[offset..offset + 3], &[uv; 3]);
        }
    }

    #[test]
    fn diffuse_hit_and_filter_shaders_validate_without_a_vendor_sdk() {
        use crate::shaders::{COMMON, TYPES, compose};
        for code in [
            compose(&[COMMON, TYPES, include_str!("rays/materials.wgsl")]),
            compose(&[COMMON, include_str!("sky/light.wgsl"), include_str!("rays/reconstruct.wgsl")]),
            compose(&[include_str!("rays/filter.wgsl")]),
        ] {
            let module =
                naga::front::wgsl::parse_str(&code).unwrap_or_else(|err| panic!("{}", err.emit_to_string(&code)));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                .validate(&module)
                .unwrap();
        }
    }
}

//! TLAS order to material slots, geometric normals and sparse texture coordinates.
//! Shared by reflections and diffuse lighting, including builds without SHaRC.
use super::*;
use crate::resources::storage_buffer;
use horizon_gpu::Buffer;
pub(crate) struct HitTable {
    pub scene: RayScene,
    pub buffer: Buffer,
}

impl HitTable {
    pub(super) fn new(gpu: &Gpu, scene: &RayScene, cache: &HashMap<Key, Entry>, meshes: &[RayMesh]) -> Option<Self> {
        // Store normals once per mesh. A tiny table indexed by TLAS order
        // selects them even when the original instance numbers are sparse.
        let mut data = vec![0u32; meshes.len().next_multiple_of(2)];
        let mut offsets = HashMap::with_capacity(cache.len());
        for entry in cache.values() {
            let State::Ready(mesh, attributes) = &entry.state else { continue };
            let words = attributes.faces.len() * 2 + attributes.uv.len() * 3;
            let end = data.len().checked_add(words.next_multiple_of(2))?;
            if (end as u64) * 4 > gpu.device.limits().max_storage_buffer_binding_size {
                return None;
            }
            offsets.insert(mesh, (data.len() / 2) as u32);
            data.extend_from_slice(bytemuck::cast_slice(&attributes.faces));
            data.extend_from_slice(bytemuck::cast_slice(&attributes.uv));
            data.resize(end, 0);
        }
        for (i, mesh) in meshes.iter().enumerate() {
            data[i] = *offsets.get(mesh)?;
        }
        let bytes = bytemuck::cast_slice(&data);
        let buffer = storage_buffer(gpu, "Ray hit attributes", bytes.len() as u64);
        gpu.queue.write_buffer(&buffer, 0, bytes);
        Some(Self { scene: scene.clone(), buffer })
    }
}

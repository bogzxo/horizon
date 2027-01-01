//! Inline ray traversal. Geometry is immutable. Each scene owns its mesh
//! references, instance input and refit scratch. Builds are part of the upload
//! timeline, so recording, discarding or reordering draws cannot leave an
//! unbuilt object visible to a shader.
use super::*;
use driver::{
    AccelerationStructureBuildFlags as Flags, AccelerationStructureEntries as Entries,
    AccelerationStructureFormat as Level, AccelerationStructureUses as Usage,
};

handle!(RayMesh, MeshTree);
handle!(RayScene, SceneTree);

type Structure = Owned<dyn driver::DynAccelerationStructure>;
type Geometry<'a> = Entries<'a, dyn driver::DynBuffer>;
const STATIC: Flags = Flags::PREFER_FAST_TRACE;
const MOVABLE: Flags = STATIC.union(Flags::ALLOW_UPDATE);

pub(super) struct MeshTree {
    raw: Structure,
    address: u64,
    bytes: u64,
}

pub(super) struct SceneTree {
    pub raw: Structure,
    meshes: Box<[RayMesh]>,
    input: Buffer,
    scratch: Buffer,
    bytes: u64,
}

impl RayMesh {
    /// Persistent device bytes after the one-time build retires.
    pub fn size(&self) -> u64 {
        self.0.bytes
    }
}
impl RayScene {
    #[cfg(target_vendor = "apple")]
    pub(super) fn dependencies(&self) -> impl Iterator<Item = &dyn driver::DynAccelerationStructure> {
        self.0.meshes.iter().map(|mesh| &*mesh.0.raw)
    }
    /// Scene storage, including reusable input and scratch, excluding shared meshes.
    pub fn size(&self) -> u64 {
        self.0.bytes + self.0.input.size() + self.0.scratch.size()
    }
    pub fn as_binding(&self) -> BindingResource<'_> {
        BindingResource::AccelerationStructure(self)
    }
}

/// An affine object-to-world matrix in row order, a 24-bit shader identifier
/// and a visibility mask. A mesh may be instanced with distinct identifiers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayPose {
    pub transform: [f32; 12],
    pub id: u32,
    pub mask: u8,
}

impl Default for RayPose {
    fn default() -> Self {
        Self { transform: [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.], id: 0, mask: 0xff }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RayError {
    #[error("the device has no inline ray traversal")]
    Unsupported,
    #[error("the ray mesh needs finite positions and complete indexed triangles")]
    Geometry,
    #[error("the ray scene needs the original instance count, invertible transforms and 24-bit ids")]
    Instances,
    #[error("ray input or scratch exceeds the device limit")]
    Limit,
    #[error("the driver could not allocate the acceleration structure: {0}")]
    Allocation(String),
}

impl RayPose {
    pub fn is_valid(&self) -> bool {
        let [a, b, c, _, d, e, f, _, g, h, i, _] = self.transform;
        let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
        self.id < 1 << 24 && self.transform.iter().all(|x| x.is_finite()) && det.is_finite() && det != 0.
    }
}

pub(super) enum RayBuild {
    Mesh { target: RayMesh, positions: Buffer, indices: Buffer, scratch: Buffer },
    Scene { target: RayScene, update: bool },
}

fn triangles<'a>(positions: &'a Buffer, indices: &'a Buffer) -> Geometry<'a> {
    Entries::Triangles(vec![driver::AccelerationStructureTriangles {
        vertex_buffer: Some(&*positions.0.raw),
        vertex_format: VertexFormat::Float32x3,
        vertex_stride: 12,
        first_vertex: 0,
        vertex_count: (positions.size() / 12) as u32,
        indices: Some(driver::AccelerationStructureTriangleIndices {
            buffer: Some(&*indices.0.raw),
            format: IndexFormat::Uint32,
            offset: 0,
            count: (indices.size() / 4) as u32,
        }),
        transform: None,
        flags: driver::AccelerationStructureGeometryFlags::OPAQUE,
    }])
}

fn instances(input: &Buffer, count: usize) -> Geometry<'_> {
    Entries::Instances(driver::AccelerationStructureInstances {
        buffer: Some(&*input.0.raw),
        offset: 0,
        count: count as u32,
    })
}

fn pack(ctx: &Context, meshes: &[RayMesh], poses: &[RayPose]) -> Result<Vec<u8>, RayError> {
    if poses.is_empty() || meshes.len() != poses.len() || !poses.iter().all(RayPose::is_valid) {
        return Err(RayError::Instances);
    }
    if meshes.len() > ctx.limits.max_tlas_instance_count as usize {
        return Err(RayError::Limit);
    }
    let mut data = Vec::with_capacity(meshes.len() * if cfg!(target_vendor = "apple") { 72 } else { 64 });
    for (mesh, pose) in meshes.iter().zip(poses) {
        ctx.check(&mesh.0.raw.ctx);
        ctx.device.tlas_instance_to_bytes(
            driver::TlasInstance {
                transform: pose.transform,
                custom_data: pose.id,
                mask: pose.mask,
                flags: types::AccelerationStructureInstanceFlags::empty(),
                blas_address: mesh.0.address,
                pipeline_intersection_data_offset: 0,
            },
            &mut data,
        );
    }
    Ok(data)
}

impl Device {
    fn ray_input(&self, bytes: usize, usage: BufferUsages) -> Result<Buffer, RayError> {
        if bytes as u64 > self.0.ctx.limits.max_buffer_size {
            return Err(RayError::Limit);
        }
        Ok(self.create_buffer(&BufferDescriptor {
            label: Some("Ray build input"),
            size: bytes as u64,
            usage: usage | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }))
    }

    fn allocate_tree(
        &self,
        entries: Geometry<'_>,
        format: Level,
        flags: Flags,
    ) -> Result<(Structure, Buffer, u64), RayError> {
        let ctx = &self.0.ctx;
        let query = driver::GetAccelerationStructureBuildSizesDescriptor { entries: &entries, flags };
        // SAFETY: geometry counts and buffer ranges are checked before creating
        // these descriptors. Use identical geometry and flags at build time.
        let sizes = unsafe { ctx.device.get_acceleration_structure_build_sizes(&query) };
        let size = sizes.acceleration_structure_size;
        let scratch_size = sizes.build_scratch_size.max(sizes.update_scratch_size).max(4);
        if size == 0 || scratch_size > ctx.limits.max_buffer_size {
            return Err(RayError::Limit);
        }
        let desc = driver::AccelerationStructureDescriptor {
            label: Some("Horizon ray acceleration structure"),
            size,
            format,
            allow_compaction: false,
        };
        // SAFETY: this device supplied the allocation size for this level.
        let raw = unsafe { ctx.device.create_acceleration_structure(&desc) }
            .map_err(|e| RayError::Allocation(e.to_string()))?;
        let tree = owned!(ctx, raw, destroy_acceleration_structure);
        let scratch = self.allocate(
            &BufferDescriptor {
                label: Some("Ray build scratch"),
                size: scratch_size,
                usage: BufferUsages::empty(),
                mapped_at_creation: false,
            },
            Bu::ACCELERATION_STRUCTURE_SCRATCH,
        );
        Ok((tree, scratch, size))
    }

    /// Upload one opaque indexed triangle mesh. Positions and indices can be
    /// released immediately. A single mesh can serve any number of instances.
    pub fn create_ray_mesh(&self, positions: &[[f32; 3]], indices: &[u32]) -> Result<RayMesh, RayError> {
        let ctx = &self.0.ctx;
        if !ctx.features.contains(Features::EXPERIMENTAL_RAY_QUERY) {
            return Err(RayError::Unsupported);
        }
        if positions.len() > u32::MAX as usize
            || indices.len() > u32::MAX as usize
            || indices.len() / 3 > ctx.limits.max_blas_primitive_count as usize
            || ctx.limits.max_blas_geometry_count == 0
        {
            return Err(RayError::Limit);
        }
        if indices.is_empty()
            || !indices.len().is_multiple_of(3)
            || indices.iter().any(|&i| i as usize >= positions.len())
            || positions.iter().flatten().any(|n| !n.is_finite())
        {
            return Err(RayError::Geometry);
        }
        let vertices = self.ray_input(size_of_val(positions), BufferUsages::BLAS_INPUT)?;
        let elements = self.ray_input(size_of_val(indices), BufferUsages::BLAS_INPUT)?;
        let (raw, scratch, bytes) = self.allocate_tree(triangles(&vertices, &elements), Level::BottomLevel, STATIC)?;
        // SAFETY: the returned address is only used in the same device's
        // instance data. Every scene retains the mesh through completion.
        let address = unsafe { ctx.device.get_acceleration_structure_device_address(&*raw) };
        let target = RayMesh(Arc::new(MeshTree { raw, address, bytes }));
        let queue = Queue(self.0.clone());
        queue.write_buffer(&vertices, 0, bytemuck::cast_slice(positions));
        let build = RayBuild::Mesh { target: target.clone(), positions: vertices, indices: elements.clone(), scratch };
        queue.upload_then(&elements, 0, bytemuck::cast_slice(indices), Some(Command::Build(Box::new(build))));
        Ok(target)
    }

    /// Queue an instance hierarchy after its meshes and before any recorded
    /// work in the next submit. All meshes must belong to this device.
    pub fn create_ray_scene(&self, meshes: &[RayMesh], poses: &[RayPose]) -> Result<RayScene, RayError> {
        let ctx = &self.0.ctx;
        if !ctx.features.contains(Features::EXPERIMENTAL_RAY_QUERY) {
            return Err(RayError::Unsupported);
        }
        let data = pack(ctx, meshes, poses)?;
        let input = self.ray_input(data.len(), BufferUsages::TLAS_INPUT)?;
        let (raw, scratch, bytes) = self.allocate_tree(instances(&input, meshes.len()), Level::TopLevel, MOVABLE)?;
        let target = RayScene(Arc::new(SceneTree { raw, meshes: meshes.into(), input, scratch, bytes }));
        let build = RayBuild::Scene { target: target.clone(), update: false };
        Queue(self.0.clone()).upload_then(&target.0.input, 0, &data, Some(Command::Build(Box::new(build))));
        Ok(target)
    }
}

impl Queue {
    /// Refit in place without replacing geometry, bindings or scratch storage.
    /// As with write_buffer, changes apply before draws in the next submission.
    pub fn update_ray_scene(&self, scene: &RayScene, poses: &[RayPose]) -> Result<(), RayError> {
        self.0.ctx.check(&scene.0.raw.ctx);
        let data = pack(&self.0.ctx, &scene.0.meshes, poses)?;
        let build = RayBuild::Scene { target: scene.clone(), update: true };
        self.upload_then(&scene.0.input, 0, &data, Some(Command::Build(Box::new(build))));
        Ok(())
    }
}

impl<'a> Batch<'a> {
    #[cfg(target_vendor = "apple")]
    pub fn require_ray_meshes(&mut self, scene: &'a RayScene) {
        if !self.ray_dependencies.contains(scene) {
            self.ray_dependencies.push(scene.clone());
        }
    }

    fn ray_barrier(&mut self, from: Usage, to: Usage) {
        // SAFETY: ordered on the queue that owns these structures.
        unsafe {
            self.raw.place_acceleration_structure_barrier(driver::AccelerationStructureBarrier {
                usage: driver::StateTransition { from, to },
            });
        }
    }

    pub fn build_rays(&mut self, build: &'a RayBuild) {
        use driver::AccelerationStructureBuildMode as Mode;
        let (entries, tree, scratch, flags, update, next) = match build {
            RayBuild::Mesh { target, positions, indices, scratch } => {
                self.buffer(positions, Bu::BOTTOM_LEVEL_ACCELERATION_STRUCTURE_INPUT, false);
                self.buffer(indices, Bu::BOTTOM_LEVEL_ACCELERATION_STRUCTURE_INPUT, false);
                self.stats.ray_mesh_builds += 1;
                (triangles(positions, indices), &target.0.raw, scratch, STATIC, false, Usage::BUILD_INPUT)
            }
            RayBuild::Scene { target, update } => {
                let scene = &target.0;
                #[cfg(target_vendor = "apple")]
                self.require_ray_meshes(target);
                self.buffer(&scene.input, Bu::TOP_LEVEL_ACCELERATION_STRUCTURE_INPUT, false);
                if *update {
                    self.stats.ray_scene_updates += 1;
                    self.ray_barrier(
                        Usage::SHADER_INPUT | Usage::BUILD_OUTPUT,
                        Usage::BUILD_INPUT | Usage::BUILD_OUTPUT,
                    );
                } else {
                    self.stats.ray_scene_builds += 1;
                }
                (
                    instances(&scene.input, scene.meshes.len()),
                    &scene.raw,
                    &scene.scratch,
                    MOVABLE,
                    *update,
                    Usage::SHADER_INPUT,
                )
            }
        };
        self.buffer(scratch, Bu::ACCELERATION_STRUCTURE_SCRATCH, true);
        self.flush();
        let desc = driver::BuildAccelerationStructureDescriptor {
            entries: &entries,
            mode: if update { Mode::Update } else { Mode::Build },
            flags,
            source_acceleration_structure: update.then_some(&**tree),
            destination_acceleration_structure: &**tree,
            scratch_buffer: &*scratch.0.raw,
            scratch_buffer_offset: 0,
        };
        // SAFETY: the input buffers are private, fully initialized and in the
        // build state. Counts match the size query. Refit keeps the original
        // instance order and count. Flight retains all inputs through its fence.
        unsafe {
            self.raw.build_acceleration_structures(&[desc]);
        }
        self.ray_barrier(Usage::BUILD_OUTPUT, next);
    }
}

// materials.wgsl: the materials alone, for a pass that needs no maps. resolve.wgsl declares them too.
@group(2) @binding(0) var<storage, read> materials: array<GpuMaterial>;
@group(2) @binding(1) var<storage, read> instance_materials: array<u32>;

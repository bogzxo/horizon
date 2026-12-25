// classify_moves.wgsl: cs_classify and cs_motion in one, see `classify_moves` in trial.rs. Both start from what a pixel shows.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(6) var motion: texture_storage_2d<r32uint, write>;

@compute @workgroup_size(8, 8)
fn cs_classify_moves(@builtin(workgroup_id) tile: vec3<u32>, @builtin(global_invocation_id) id: vec3<u32>,
                     @builtin(local_invocation_index) local: u32) {
    if all(id.xy < textureDimensions(visibility)) {
        let visible = textureLoad(visibility, id.xy, 0).xy;
        textureStore(motion, id.xy, vec4<u32>(moved_at(id.xy, visible), 0u, 0u, 0u));
        add_classes(id.xy, visible);
    }
    workgroupBarrier();
    list_tile(tile.xy, local);
}

// froxels.wgsl: the grid of the light masks (plan section 7.1), for the pass that fills them and for everything
// that reads them. The module declares `froxel: GpuFroxelView` beside it.
//
// `tan_half` is half the size of the image one metre away. For an orthographic view it is negative, and is half
// the size of the image at every distance. The image is taken one pixel larger each way, because the jitter
// moves it. The last slice has no end.

/// Half the image's size at a distance.
fn froxel_extent(distance: f32) -> vec2<f32> {
    return select(froxel.tan_half * distance, -froxel.tan_half, froxel.tan_half.x < 0.0);
}
fn slice_z(slice: u32) -> f32 {
    return froxel.z_near * pow(froxel.z_far / froxel.z_near, f32(slice) / f32(froxel.dims.z));
}
/// The column, the row and the slice of the froxel of a camera-relative position.
fn froxel_cell(position: vec3<f32>) -> vec3<u32> {
    let p = (froxel.view * vec4<f32>(position, 1.0)).xyz;
    let distance = max(-p.z, froxel.z_near);
    let across = vec2<i32>(floor((p.xy / froxel_extent(distance) * 0.5 + 0.5) * vec2<f32>(froxel.dims.xy)));
    let at = vec2<u32>(clamp(across, vec2<i32>(0), vec2<i32>(froxel.dims.xy) - 1));
    let slice = log(distance / froxel.z_near) / log(froxel.z_far / froxel.z_near) * f32(froxel.dims.z);
    return vec3<u32>(at, min(u32(slice), froxel.dims.z - 1u));
}
/// Its 32 words of lights start at 32 times this number.
fn froxel_number(cell: vec3<u32>) -> u32 { return (cell.z * froxel.dims.y + cell.y) * froxel.dims.x + cell.x; }
fn froxel_of(position: vec3<f32>) -> u32 { return froxel_number(froxel_cell(position)); }

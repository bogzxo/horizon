// moves.wgsl: how far what a pixel shows has moved over the screen since the last frame (plan section 6.5). Needs a `view`.
@group(0) @binding(9) var depth_map: texture_depth_2d;

/// Whether a cluster is where it was in the last frame. One with bones never is, because a figure that stays in its place moves
/// its arms and legs all the same.
fn stands(cluster: u32, instance: u32) -> bool {
    if sways(cluster, instance) || is_posed(cluster, instance) { return false; }
    let now = instances[instance].world;
    let before = instances[instance].prev_world;
    return all(now[0] == before[0]) && all(now[1] == before[1]) && all(now[2] == before[2]);
}
/// As the motion buffer has it.
fn moved_at(pixel: vec2<u32>, visible: vec2<u32>) -> u32 {
    let ndc = ndc_of(pixel);
    var moved: vec2<f32>;
    if visible.x == 0u {
        // Infinitely far away in a perspective view, where w is 0 and only the camera's turn counts.
        let far = view.inv_view_proj * vec4<f32>(ndc, 0.0, 1.0);
        moved = motion_from(vec4<f32>(far.xyz + far.w * (view.camera_pos - view.prev_camera_pos), far.w), far);
    } else if stands(visible_clusters[visible.x - 1u].cluster, visible_clusters[visible.x - 1u].instance) {
        // Nearly everything. The depth knows the place, so the triangle need not be fetched again.
        let at = view.inv_view_proj * vec4<f32>(ndc, textureLoad(depth_map, pixel, 0), 1.0);
        let now = at.xyz / at.w;
        moved = motion_from(vec4<f32>(now + (view.camera_pos - view.prev_camera_pos), 1.0), vec4<f32>(now, 1.0));
    } else {
        moved = motion_of(place_at(visible, ndc));
    }
    return pack2x16float(moved);
}

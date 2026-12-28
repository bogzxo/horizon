// detail.wgsl: how large an error may be on the screen. Goes before cull.wgsl, which picks the levels of detail, and before
// brick.wgsl, which mixes two of them. Both have a `view` and `instances`.

/// A level of bricks takes over bit by bit while its error grows from the allowed one to this much more. Whole levels
/// change at once, and from one frame to the next that shows. Views that don't fade have 0, and so have shadow pages.
fn fade() -> f32 { return max(view.detail.y - 1.0, 0.0); }
/// Whether the finest bricks give way to triangles bit by bit too, see trial.rs.
const TRIAL_FADE_NEAR = 0u;
/// Whether a cluster of bricks shares its pixels with the level below it before it goes.
fn gives_way(bits: u32) -> bool {
    return (bits & CLUSTER_FADES) != 0u
        || (TRIAL_FADE_NEAR != 0u && (bits & (CLUSTER_NEAR_FADES | CLUSTER_BRICKS)) == (CLUSTER_NEAR_FADES | CLUSTER_BRICKS));
}
/// What the error of cubes counts, beside that of triangles. Above 1 cubes have to be finer: a triangle that is off by two pixels is
/// still a leaf, and a cube of two pixels is seen as a cube. Below 1 they may be larger than the error. 1 in shadow pages and for light
/// probes. Each level has cells twice as large as the next, so with a half the finest cubes would never be drawn, and those of the next
/// level would still go over into them where the triangles are there already. So it is never less than what ends that where the triangles
/// begin.
fn cubes_count() -> f32 { return select(1.0, max(view.glow.y, 0.5 * (1.0 + fade())), view.glow.y > 0.0); }
/// The errors of the group a cluster was simplified into and of the one it came from, as they count. Of the triangles in front of the
/// finest cubes the first is that of cubes, so both sides of every change ask for the same. Where cubes may be larger than the error, the
/// change from triangles to cubes stays where it is.
fn errors_of(c: GpuClusterHeader) -> vec2<f32> {
    let cubes = cubes_count();
    let first = max(cubes, 1.0);
    let is_near = (c.layout_bits & CLUSTER_NEAR_FADES) != 0u;
    if (c.layout_bits & CLUSTER_BRICKS) != 0u { return vec2<f32>(c.parent_error * cubes, c.self_error * select(cubes, first, is_near)); }
    return vec2<f32>(c.parent_error * select(1.0, first, is_near), c.self_error);
}
/// By how much an error in the space of the mesh, one of `errors_of`, is more than what is allowed there. A level of bricks and the one
/// after it have the same sphere, so they ask once.
fn too_much(sphere: vec4<f32>, instance: u32) -> f32 {
    let ball = sphere_of(instance, sphere);
    let away = length(to_world(instances[instance].world, ball.xyz) - view.camera_pos);
    let nearest = max(away - ball.w * instances[instance].max_scale, view.near);
    let allowed = select(nearest * max(nearest * falloff(instance), 1.0), 1.0, (view.flags & VIEW_ORTHO) != 0u);
    return stretch_of(instance) * error_scale(instance) / allowed;
}
/// How much of the pixels a level of bricks with this error has already, `each` from `too_much`. All of a mesh have the same
/// sphere, and so have the coarsest triangles that come after them, as the one of their parents.
fn taken_over(each: f32, error: f32) -> f32 {
    return clamp((1.0 + fade() - error * each) / fade(), 0.0, 1.0);
}
/// How much of its pixels a cluster of triangles still leaves to the bricks it comes after.
fn left_to_bricks(cluster: u32, instance: u32) -> f32 {
    let transition = cell_transition(instance);
    if transition != 0.0 { return transition; }
    if TRIAL_FADE_NEAR == 0u || fade() <= 0.0 || (headers[cluster].layout_bits & CLUSTER_NEAR_FADES) == 0u { return 0.0; }
    return taken_over(too_much(headers[cluster].parent_sphere, instance), errors_of(headers[cluster]).x);
}
// Streaming uses the masked bin for the six frames of an exchange. Negative means the incoming mesh.
// Parts and plants with a distance have their own use for this word.
fn cell_transition(instance: u32) -> f32 {
    let user = instances[instance].user;
    if (user & 0xffff0000u) != 0x53540000u || (instances[instance].flags & (INSTANCE_WHOLE | INSTANCE_PART)) != 0u { return 0.0; }
    let amount = f32((user >> 1u) & 7u) / 6.0;
    return select(amount, -amount, (user & 256u) != 0u);
}
fn keeps_pixel(left: f32, pixel: vec2<i32>) -> bool {
    let turn = turn_of(pixel);
    return select(turn >= left, turn < -left, left < 0.0);
}
/// Both sides of a fade use the same threshold. In a jittered vegetation
/// view TAA samples eight phases. Other views keep a stable threshold.
fn turn_of(pixel: vec2<i32>) -> f32 {
    let turn = fract(52.9829189 * fract(dot(vec2<f32>(pixel), vec2<f32>(0.06711056, 0.00583715))));
    return fract(turn + view.glow.w);
}

/// What an instance's errors are multiplied by: its scale and the view's, over how much coarser than others it may be.
/// The shadow pages leave that out, because they are drawn once for every camera.
fn error_scale(instance: u32) -> f32 {
    let bits = instances[instance].flags >> INSTANCE_COARSER_SHIFT;
    let coarser = select(1.0, f32((8u + (bits & 7u)) << (bits >> 3u)) / 8.0, view.detail.y != 0.0);
    var scale = instances[instance].max_scale * view.lod_scale / coarser;
    // A grove at the side of the view projects by forward depth. Using
    // radial distance alone makes its bricks larger towards the corners.
    // The same factor is used by node traversal, both cuts and the fade.
    let ring = (instances[instance].user >> 12u) & 3u;
    if (ring == 1u || ring == 2u) && (view.flags & VIEW_ORTHO) == 0u &&
       (instances[instance].flags & (INSTANCE_WHOLE | INSTANCE_PART)) == 0u {
        let world = instances[instance].world;
        let delta = vec3<f32>(world[0].w, world[1].w, world[2].w) - view.camera_pos;
        let depth = (view.view_proj * vec4<f32>(delta, 1.0)).w;
        let distance = length(delta);
        // Use the same cut for traversal, requests, drawing and fades.
        // A zero scale in an ordinary view leaves its projection alone.
        let ratio = select(view.weather.reserved.x, view.weather.reserved.y, ring == 2u);
        scale *= select(1.0, ratio, ratio > 0.0);
        // The same per-instance cut must reach node traversal, page requests,
        // both sides of a fade and rasterization. Codes 2..4 reach inward
        // from the furthest groups. Code 5 takes only distant roots, and
        // codes 6 and 7 use 1.25x and 1.5x beyond 80 m. Higher codes
        // apply at least 1.5x to every distance on the host.
        let cut = (view.flags >> VIEW_FOREST_SHIFT) & 15u;
        if cut > 0u && view.detail.y > 0.0 && (instances[instance].user & 0xc800u) == 0u {
            let preset = instances[instance].max_scale * view.weather.reserved.w;
            scale = preset * select(1.0, ratio, ratio > 0.0);
            if (cut == 6u || cut == 7u) && distance >= 80.0 {
                scale /= select(1.25, 1.5, cut == 7u);
            }
            if ring == 2u && distance > 400.0 && cut > 1u {
                let band = smoothstep(400.0, 720.0, distance);
                let steps = max(0.0, f32(cut) - 4.0 + band * 3.0);
                scale *= select(exp2(-steps), exp2(-32.0), cut >= 5u);
            }
        }
        // Pressure::near_scale includes the same list relief as the rest
        // of the view. Give up the extra detail gradually from 24 to 48 m.
        if distance < 48.0 && view.detail.y > 0.0 {
            let close = instances[instance].max_scale * view.weather.reserved.z;
            scale = max(scale, close * (1.0 - smoothstep(24.0, 48.0, distance)));
            // The preset wins for nearby plants. Outside the foreground
            // blend in reciprocal pixel size to avoid a ring of coarse leaves.
            let preset = instances[instance].max_scale * view.weather.reserved.w;
            scale = max(scale, preset * (1.0 - smoothstep(12.0, 32.0, distance)));
        }
        scale *= clamp(distance / max(view.near, depth), 1.0, 1.6);
    }
    return scale;
}

/// One over the distance from which on the error of an instance grows, 0 for never.
fn falloff(instance: u32) -> f32 {
    let leaves = (instances[instance].flags & INSTANCE_LEAVES) != 0u && (view.flags & VIEW_COARSER_LEAVES) == 0u;
    return select(view.detail.x, 0.0, leaves);
}

/// By how much the wind can carry the vertices of an instance off, in the space of its mesh. `bits` are those of the mesh
/// or of one of its clusters.
fn sway_room(instance: u32, bits: u32) -> f32 {
    if (instances[instance].user & 0x7000u) == 0x7000u && (instances[instance].flags & (INSTANCE_WHOLE | INSTANCE_PART)) == 0u {
        // Full lean and bough swing projected on either horizontal axis:
        // hypot(2.1 + 0.34, 0.22) with 1% for the quantised direction.
        return select(0.0, 2.5, max(view.detail.z, view.detail.w) > 0.0);
    }
    if (instances[instance].flags & INSTANCE_SWAYS) == 0u || (bits & CLUSTER_SWAYS) == 0u { return 0.0; }
    return exp2(f32((bits >> ROOM_SHIFT) & 31u) - 16.0) * 1.001 * max(view.detail.z, view.detail.w);
}

/// Where the triangles of something may be: its box in the space of the mesh, with room for the wind. A pose can carry them
/// anywhere, so everything an instance with one has is judged by the box of the whole.
struct Room { center: vec3<f32>, extent: vec3<f32> }
fn room_of(instance: u32, center: vec3<f32>, extent: vec3<f32>, bits: u32) -> Room {
    let pose = instances[instance].pose;
    if pose != 0u { return Room(instances[pose].world[0].xyz, instances[pose].world[1].xyz); }
    let reach = sway_room(instance, bits);
    var margin = vec3<f32>(reach);
    if view.weather.reserved.w > 0.0 && reach > 0.0 && (instances[instance].user & 0x3000u) != 0u
        && (instances[instance].user & 0x7000u) != 0x7000u
        && (instances[instance].flags & (INSTANCE_PART | INSTANCE_WHOLE)) == 0u {
        // In sway_steps only half of branch + leaf can move up. The
        // scalar bound also covers twice that along the wind and the
        // full stem. Allow a half grid step and the rounded phase table.
        let unit = exp2(f32((bits >> ROOM_SHIFT) & 31u) - 16.0);
        let steps = min((bits >> SWAY_SHIFT) & 31u, 27u);
        margin.y = min(reach, 0.45 * reach + unit * (0.002 + 0.5 * exp2(-f32(steps))));
    }
    return Room(center, extent + margin);
}
/// The sphere whose distance tells how fine a group has to be. With a pose it is the one round the whole for all of them,
/// which then agree without knowing where their bones are.
fn sphere_of(instance: u32, sphere: vec4<f32>) -> vec4<f32> {
    let pose = instances[instance].pose;
    if pose != 0u { return instances[pose].world[0]; }
    return sphere;
}
/// The most by which the bones stretch an error.
fn stretch_of(instance: u32) -> f32 {
    let pose = instances[instance].pose;
    if pose != 0u { return instances[pose].world[1].w; }
    return 1.0;
}

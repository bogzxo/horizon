// resolve.wgsl: from a pixel of the visibility buffer back to a surface, and the maps of a material (plan
// sections 6.1 and 6.3). Reads geometry.wgsl and expects a `view: GpuView` in the module it is joined to.
const TRIAL_MEADOW_STRAW = 0u;

/// A number from 0 to 1 for each corner of a grid.
fn corner(at: vec2<i32>) -> f32 {
    var h = (u32(at.x) * 0x8da6b343u) ^ (u32(at.y) * 0xd8163841u);
    h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
    h = (h ^ (h >> 12u)) * 0x297a2d39u;
    return f32((h ^ (h >> 15u)) >> 8u) / 16777215.0;
}

// Height and derivatives of a patch. Differentiating the interpolation
// gives the slope without reading a height map several times.
fn patch_relief(p: vec2<f32>) -> vec3<f32> {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let q = f * f * (3.0 - 2.0 * f);
    let a = corner(i);
    let b = corner(i + vec2<i32>(1, 0));
    let c = corner(i + vec2<i32>(0, 1));
    let d = corner(i + vec2<i32>(1, 1));
    let low = mix(a, b, q.x);
    let high = mix(c, d, q.x);
    let slope = 6.0 * f * (1.0 - f) * vec2<f32>(mix(b - a, d - c, q.y), high - low);
    return vec3<f32>(mix(low, high, q.y) - 0.5, slope);
}

@group(2) @binding(0) var<storage, read> materials: array<GpuMaterial>;
@group(2) @binding(1) var<storage, read> instance_materials: array<u32>;
@group(3) @binding(0) var color_maps_512: texture_2d_array<f32>;     // sRGB: base colour and emissive
@group(3) @binding(1) var color_maps_1024: texture_2d_array<f32>;
@group(3) @binding(2) var color_maps_2048: texture_2d_array<f32>;
@group(3) @binding(3) var color_maps_4096: texture_2d_array<f32>;
@group(3) @binding(4) var linear_maps_512: texture_2d_array<f32>;    // occlusion, roughness, metallic
@group(3) @binding(5) var linear_maps_1024: texture_2d_array<f32>;
@group(3) @binding(6) var linear_maps_2048: texture_2d_array<f32>;
@group(3) @binding(7) var linear_maps_4096: texture_2d_array<f32>;
@group(3) @binding(8) var normal_maps_512: texture_2d_array<f32>;    // red and green, the rest may be missing
@group(3) @binding(9) var normal_maps_1024: texture_2d_array<f32>;
@group(3) @binding(10) var normal_maps_2048: texture_2d_array<f32>;
@group(3) @binding(11) var normal_maps_4096: texture_2d_array<f32>;
@group(3) @binding(12) var map_sampler: sampler;
/// A bit for each layer of each array: whether its texture has arrived. After that four bits for each: how many fifths of a
/// level it is still blurrier than it could be, see `eased`. The last one is 0 if all of these are.
@group(3) @binding(13) var<uniform> maps_ready: array<vec4<u32>, 121>;

const MATERIAL_SLOPE_ACCENT = 1u; const MATERIAL_TRIPLANAR = 2u; const MATERIAL_TWO_SIDED = 4u;
const MATERIAL_OWN_GRID = 16u;
const MATERIAL_SHOWN = 32u; const MATERIAL_DYED = 64u;
const MAP_LAYERS = 256u;

fn has_map(handle: u32) -> bool {
    let layer = handle & 2047u;
    if (handle & 0x8000u) == 0u || layer >= MAP_LAYERS { return false; }
    let bit = ((handle >> 11u) & 15u) * MAP_LAYERS + layer;
    return ((lane(maps_ready[bit >> 7u], bit >> 5u) >> (bit & 31u)) & 1u) != 0u;
}
/// A sharper texture that takes the place of another one begins with the level that was seen before, so that nothing jumps.
/// This is by how much the steps of a pixel have to be longer for that. Where a coarser level is seen anyway it is 1.
fn eased(handle: u32, right: vec2<f32>, down: vec2<f32>) -> f32 {
    if maps_ready[120].x == 0u { return 1.0; }
    let array = (handle >> 11u) & 15u;
    let place = array * MAP_LAYERS + (handle & 2047u);
    let word = lane(maps_ready[24u + (place >> 5u)], place >> 3u);
    let levels = f32((word >> ((place & 7u) * 4u)) & 15u) / 5.0;
    if levels == 0.0 { return 1.0; }
    // The sampler takes up to eight places along the longer side, so the shorter one picks the level.
    let long = max(length(right), length(down));
    let texels = max(min(length(right), length(down)), long / 8.0) * f32(512u << (array & 3u));
    return max(exp2(levels) / max(texels, 1e-6), 1.0);
}
// What the numbers of a map are, as `MapKind` in Rust has it.
const COLOR_MAP = 0u; const DATA_MAP = 1u; const NORMAL_MAP = 2u;
/// `neutral` stands for a map that a material lacks, that hasn't arrived or that is of another kind. Each reader knows its kind,
/// so the compiled shader has four places to read from for it and not twelve. With bindless textures only this function would
/// differ.
fn sample_map(kind: u32, handle: u32, uv: vec2<f32>, right: vec2<f32>, down: vec2<f32>, neutral: vec4<f32>) -> vec4<f32> {
    if ((handle >> 13u) & 3u) != kind || !has_map(handle) { return neutral; }
    let layer = handle & 2047u;
    let wider = eased(handle, right, down);
    let dx = right * wider;
    let dy = down * wider;
    let size = (handle >> 11u) & 3u;
    if kind == COLOR_MAP {
        switch size {
            case 0u: { return textureSampleGrad(color_maps_512, map_sampler, uv, layer, dx, dy); }
            case 1u: { return textureSampleGrad(color_maps_1024, map_sampler, uv, layer, dx, dy); }
            case 2u: { return textureSampleGrad(color_maps_2048, map_sampler, uv, layer, dx, dy); }
            default: { return textureSampleGrad(color_maps_4096, map_sampler, uv, layer, dx, dy); }
        }
    }
    if kind == DATA_MAP {
        switch size {
            case 0u: { return textureSampleGrad(linear_maps_512, map_sampler, uv, layer, dx, dy); }
            case 1u: { return textureSampleGrad(linear_maps_1024, map_sampler, uv, layer, dx, dy); }
            case 2u: { return textureSampleGrad(linear_maps_2048, map_sampler, uv, layer, dx, dy); }
            default: { return textureSampleGrad(linear_maps_4096, map_sampler, uv, layer, dx, dy); }
        }
    }
    switch size {
        case 0u: { return textureSampleGrad(normal_maps_512, map_sampler, uv, layer, dx, dy); }
        case 1u: { return textureSampleGrad(normal_maps_1024, map_sampler, uv, layer, dx, dy); }
        case 2u: { return textureSampleGrad(normal_maps_2048, map_sampler, uv, layer, dx, dy); }
        default: { return textureSampleGrad(normal_maps_4096, map_sampler, uv, layer, dx, dy); }
    }
}

/// The number in `materials` of one slot of an instance.
fn material_of(instance: u32, slot: u32) -> u32 { return instance_materials[instances[instance].material_base + slot]; }

struct Lambda { value: vec3<f32>, ddx: vec3<f32>, ddy: vec3<f32> }
/// Perspective-correct barycentrics and their analytic screen derivatives (a pixel right, a pixel down).
/// Works on homogeneous coordinates: no division by w, so a triangle through the near plane is fine.
///
/// The corners are taken relative to the pixel first. That changes nothing but the rounding: the edge
/// functions of a small triangle are then small numbers, and not the difference of large ones.
fn barycentrics(c0: vec4<f32>, c1: vec4<f32>, c2: vec4<f32>, ndc: vec2<f32>, pixel: vec2<f32>) -> Lambda {
    let a = vec3<f32>(c0.xy - ndc * c0.w, c0.w);
    let b = vec3<f32>(c1.xy - ndc * c1.w, c1.w);
    let c = vec3<f32>(c2.xy - ndc * c2.w, c2.w);
    let e0 = cross(b, c);
    let e1 = cross(c, a);
    let e2 = cross(a, b);
    let inverse = 1.0 / (e0.z + e1.z + e2.z);
    let lambda = vec3<f32>(e0.z, e1.z, e2.z) * inverse;
    let dx = vec3<f32>(e0.x, e1.x, e2.x) * (2.0 * pixel.x);
    let dy = vec3<f32>(e0.y, e1.y, e2.y) * (-2.0 * pixel.y);
    return Lambda(lambda, (dx - lambda * (dx.x + dx.y + dx.z)) * inverse, (dy - lambda * (dy.x + dy.y + dy.z)) * inverse);
}

fn ndc_of(pixel: vec2<u32>) -> vec2<f32> {
    return (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
}

/// A triangle and where a pixel's centre lies on it. Columns are corners.
struct Hit {
    instance: u32, cluster: u32, data: u32, vertices: vec3<u32>, material_slot: u32,
    local: mat3x3<f32>,
    world: mat3x3<f32>,               // camera-relative
    lambda: Lambda,
    look: u32,                        // of a brick, the vertex whose normal, UV and colour the pixel shows
}
const TRIAL_WIND_MOTION = 1u;

// The raster moves the lattice as a whole. The four vertices have the
// same wind word, independent of which side of a cell is visible.
fn brick_steps(cluster: u32, data: u32, vertex: u32, instance: u32, before: bool) -> vec3<i32> {
    let word = wind_word(cluster, data, vertex);
    let sway = (headers[cluster].layout_bits >> SWAY_SHIFT) & 31u;
    return sway_steps(word, instance, sway, gust_of(instance, before), before);
}

fn wind_brick(cluster: u32, instance: u32) -> bool {
    return TRIAL_WIND_MOTION != 0u && has_bricks(cluster) && sways(cluster, instance)
        && !is_posed(cluster, instance) && !canopy_surface(instance);
}

/// The triangle in mesh space, bent by the wind or the bones of the selected frame.
fn hit_corners(h: Hit, before: bool) -> mat3x3<f32> {
    if wind_brick(h.cluster, h.instance) {
        let shift = brick_steps(h.cluster, h.data, h.vertices.x, h.instance, before);
        let a = vec3<i32>(grid_place(h.cluster, h.data, h.vertices.x)) + shift;
        let b = vec3<i32>(grid_place(h.cluster, h.data, h.vertices.y)) + shift;
        let c = vec3<i32>(grid_place(h.cluster, h.data, h.vertices.z)) + shift;
        return mat3x3<f32>(on_grid(h.data, vec3<f32>(a)), on_grid(h.data, vec3<f32>(b)), on_grid(h.data, vec3<f32>(c)));
    }
    var gust = vec2<i32>(0);
    if sways(h.cluster, h.instance) { gust = gust_of(h.instance, before); }
    return mat3x3<f32>(bent_by(h.cluster, h.data, h.vertices.x, h.instance, gust, before),
        bent_by(h.cluster, h.data, h.vertices.y, h.instance, gust, before), bent_by(h.cluster, h.data, h.vertices.z, h.instance, gust, before));
}
/// Where a triangle of a cluster is, and nothing about the leaf that a brick shows there.
fn place_from(item: GpuVisibleCluster, data: u32, t: Triangle, ndc: vec2<f32>) -> Hit {
    var h: Hit;
    h.instance = item.instance;
    h.cluster = item.cluster;
    h.data = data;
    h.vertices = t.vertices;
    h.material_slot = t.material_slot;
    h.local = hit_corners(h, false);
    let m = instances[item.instance].world;
    h.world = mat3x3<f32>(to_world(m, h.local[0]) - view.camera_pos, to_world(m, h.local[1]) - view.camera_pos,
        to_world(m, h.local[2]) - view.camera_pos);
    h.lambda = barycentrics(view.view_proj * vec4<f32>(h.world[0], 1.0), view.view_proj * vec4<f32>(h.world[1], 1.0),
        view.view_proj * vec4<f32>(h.world[2], 1.0), ndc, view.viewport.zw);
    return h;
}
/// The same with the leaf.
fn hit_of(item: GpuVisibleCluster, data: u32, t: Triangle, ndc: vec2<f32>) -> Hit {
    var h = place_from(item, data, t, ndc);
    if has_bricks(h.cluster) {
        h.look = look_at(h);
        h.material_slot = slot_in(brick_look(h.cluster, h.data, h.look), h.look, h.material_slot);
    }
    return h;
}
fn place_at(visible: vec2<u32>, ndc: vec2<f32>) -> Hit {
    let item = visible_clusters[visible.x - 1u];
    let data = cluster_data(item.cluster);
    return place_from(item, data, triangle(item.cluster, data, visible.y), ndc);
}
fn hit_at(visible: vec2<u32>, ndc: vec2<f32>) -> Hit {
    let item = visible_clusters[visible.x - 1u];
    let data = cluster_data(item.cluster);
    return hit_of(item, data, triangle(item.cluster, data, visible.y), ndc);
}
/// Each vertex of a brick has the normal, the UV, the colour and the material of a leaf, and each cell shows one of them.
fn look_at(h: Hit) -> u32 {
    let first = h.vertices.x;
    let start = heap_vec4(lattice_of(h.cluster, h.data));
    // Where the cell is without the wind. Asked for where it is now, a cell would show another leaf in each frame.
    var carried_off = vec3<f32>(0.0);
    if sways(h.cluster, h.instance) { carried_off = h.local[0] - position(h.cluster, h.data, first); }
    let cell = bitcast<vec3<u32>>(vec3<i32>(floor((h.local * h.lambda.value - carried_off - start.xyz) / start.w)));
    var mixed = (cell.x * 0x8da6b343u) ^ (cell.y * 0xd8163841u) ^ (cell.z * 0xcb1ab31fu);
    mixed = (mixed ^ (mixed >> 15u)) * 0x2c1b3c6du;
    // A leaf seen from its edge covers less than one seen from its face, and is shown by fewer cells.
    let m = instances[h.instance].world;
    let way = sight(h.world * h.lambda.value);
    let normals = mat4x3<f32>(normal_of(h.cluster, h.data, first), normal_of(h.cluster, h.data, first + 1u),
        normal_of(h.cluster, h.data, first + 2u), normal_of(h.cluster, h.data, first + 3u));
    let seen = abs((m[0].xyz * way.x + m[1].xyz * way.y + m[2].xyz * way.z) * normals);
    let sums = vec3<f32>(seen.x, seen.x + seen.y, seen.x + seen.y + seen.z);
    let drawn = f32(mixed >> 8u) / 16777216.0 * (sums.z + seen.w);
    return first + dot(vec3<u32>(vec3<f32>(drawn) >= sums), vec3<u32>(1u));
}

struct Surface {
    position: vec3<f32>,              // camera-relative
    normal: vec3<f32>,                // the shading normal. It and `face` point to the side that is seen
    face: vec3<f32>,
    tangent: vec3<f32>,               // towards larger u
    bitangent: vec3<f32>,             // towards smaller v, which is up in an image and in a glTF normal map
    to_eye: vec3<f32>,
    uv: vec2<f32>, uv_dx: vec2<f32>, uv_dy: vec2<f32>, position_dx: vec3<f32>, position_dy: vec3<f32>,
    color: vec4<f32>,                 // vertex colour times the instance's tint
    material_slot: u32, instance: u32, cluster: u32,
    stand: f32,                      // local stand density on streamed terrain
    bank_height: f32,                // metres above the channel bed's waterline
}
/// The direction in which the camera looks at a point.
fn sight(at: vec3<f32>) -> vec3<f32> {
    // Row 2 of an orthographic projection falls along the line of sight.
    let along = -vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    return normalize(select(at, along, (view.flags & VIEW_ORTHO) != 0u));
}
const TRIAL_PLANT_SKY = 0.0;

fn stand_sky(density: f32) -> f32 {
    if (view.flags & VIEW_CANOPY_LIGHT) == 0u || TRIAL_PLANT_SKY == 0.0 || density <= 0.0 { return 1.0; }
    let layers = CLOSED_LAYERS * clamp(density, 0.0, 1.0);
    return mix(1.0, exp(-layers * (1.0 - LEAF_TRANSMISSION)), TRIAL_PLANT_SKY);
}

// Alpha 255 is reserved for authored instances. Trees take 0..127,
// the understory 128..254. RGB stays available for the placement tint.
fn stand_density(alpha: u32) -> f32 {
    return f32(alpha & 127u) / select(127.0, 126.0, alpha >= 128u);
}

// Only streamed plants reserve bit 10. During a cell exchange the high
// half names the transition. Ordinary parts use the word as an index.
fn has_plant_sky(instance: u32) -> bool {
    let user = instances[instance].user;
    return (instances[instance].flags & (INSTANCE_WHOLE | INSTANCE_PART)) == 0u &&
        ((user & 0xffff0ffeu) == 1024u || (user & 0xffff0400u) == 0x53540400u);
}

fn plant_visibility(h: Hit, s: Surface) -> f32 {
    if TRIAL_PLANT_SKY == 0.0 || !has_plant_sky(h.instance) { return 1.0; }
    let open = clamp(s.color.a, 0.0, 1.0);
    let density = stand_density(instances[h.instance].tint >> 24u);
    let side = 1.0 - 0.85 * density * (1.0 - open);
    return mix(1.0, open * side, TRIAL_PLANT_SKY);
}

fn surface_of(h: Hit) -> Surface {
    var s: Surface;
    let l = h.lambda;
    s.position = h.world * l.value;
    s.position_dx = h.world * l.ddx;
    s.position_dy = h.world * l.ddy;
    let v = h.vertices;
    var uvs = mat3x2<f32>(uv_of(h.cluster, h.data, v.x), uv_of(h.cluster, h.data, v.y), uv_of(h.cluster, h.data, v.z));
    // Generated ground always maps metres in XZ. Restore its coordinates
    // before taking either gradient, including the one for the tangent frame.
    let tag = instances[h.instance].user;
    if ((tag & 0xfffffffeu) == 2048u || (tag & 0xffff0800u) == 0x53540800u) &&
        (instances[h.instance].flags & (INSTANCE_WHOLE | INSTANCE_PART)) == 0u {
        let habitat = uvs * l.value;
        s.stand = habitat.x;
        s.bank_height = habitat.y;
        uvs = mat3x2<f32>(h.world[0].xz, h.world[1].xz, h.world[2].xz);
        s.uv = view.camera_pos.xz;
    }
    s.uv += uvs * l.value;
    s.uv_dx = uvs * l.ddx;
    s.uv_dy = uvs * l.ddy;
    let bricks = has_bricks(h.cluster);
    let look = h.look;
    if bricks {
        // As large as on that leaf, whichever way the card lies.
        let density = unpack2x16float(brick_look(h.cluster, h.data, v.x)).x / instances[h.instance].max_scale;
        s.uv = uv_of(h.cluster, h.data, look);
        s.uv_dx = vec2<f32>(length(s.position_dx) * density, 0.0);
        s.uv_dy = vec2<f32>(0.0, length(s.position_dy) * density);
    }

    let flags = instances[h.instance].flags;
    let mirrored = select(1.0, -1.0, (flags & INSTANCE_MIRRORED) != 0u);
    let e1 = h.world[1] - h.world[0];
    let e2 = h.world[2] - h.world[0];
    s.face = normalize(cross(e1, e2)) * mirrored;
    var n = mat3x3<f32>(posed_normal(h.cluster, h.data, v.x, h.instance), posed_normal(h.cluster, h.data, v.y, h.instance),
        posed_normal(h.cluster, h.data, v.z, h.instance)) * l.value;
    if bricks { n = normal_of(h.cluster, h.data, look); }
    // Cofactors give the inverse transpose: right for any non-uniform scale, with no second matrix stored.
    let r = instances[h.instance].world;
    let k = 1.0 / instances[h.instance].max_scale;                   // or the squares of small scales vanish
    let r0 = r[0].xyz * k; let r1 = r[1].xyz * k; let r2 = r[2].xyz * k;
    let turned = (n * mat3x3<f32>(cross(r1, r2), cross(r2, r0), cross(r0, r1))) * mirrored;
    let size = length(turned);
    s.normal = select(s.face, turned / max(size, 1e-20), size > 1e-10);
    // The masked bin shows backs too. Seen edge-on, a face keeps its side.
    let eye = sight(s.position);
    s.to_eye = -eye;
    let side = select(1.0, -1.0, dot(s.face, eye) > 1e-3);
    s.face *= side;
    // Of a leaf in a brick the side is seen that faces the camera, whichever way the card lies.
    s.normal *= select(side, select(1.0, -1.0, dot(s.normal, eye) > 0.0), bricks);

    // Tangent frame from the triangle's own UV gradient, made square with the shading normal. The side of
    // the bitangent is read from the gradient too, which holds for mirrored UVs, mirrored instances and backs.
    let d1 = uvs[1] - uvs[0]; let d2 = uvs[2] - uvs[0];
    let handed = select(-1.0, 1.0, d1.x * d2.y - d2.x * d1.y >= 0.0);
    let along_u = (e1 * d2.y - e2 * d1.y) * handed;
    let along_v = (e2 * d1.x - e1 * d2.x) * handed;
    let flat_u = along_u - s.normal * dot(s.normal, along_u);
    let reach = length(flat_u);
    if reach > 1e-20 {
        s.tangent = flat_u / reach;
    } else {
        // Without UVs any direction will do.
        s.tangent = normalize(cross(s.normal, select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(s.normal.x) > 0.7)));
    }
    if uses_shapes(h.cluster, h.instance, false) {
        let delta = mat3x3<f32>(shaped_tangent_delta(h.cluster, h.data, v.x, h.instance),
            shaped_tangent_delta(h.cluster, h.data, v.y, h.instance), shaped_tangent_delta(h.cluster, h.data, v.z, h.instance)) * l.value;
        if any(delta != vec3<f32>(0.0)) {
            let changed = s.tangent + vec3<f32>(dot(r0, delta), dot(r1, delta), dot(r2, delta));
            let tangent = changed - s.normal * dot(s.normal, changed);
            let magnitude = length(tangent);
            if magnitude > 1e-12 && magnitude < 1e30 { s.tangent = tangent / magnitude; }
        }
    }
    let across = cross(s.normal, s.tangent);
    s.bitangent = across * select(1.0, -1.0, dot(across, along_v) > 0.0);

    // An instance without a tint has 0 there. A cluster has two attribute words, one more for colours and last
    // one for the wind or two for bones.
    let tint = instances[h.instance].tint;
    s.color = select(unpack4x8unorm(tint), vec4<f32>(1.0), tint == 0u);
    if TRIAL_PLANT_SKY != 0.0 && has_plant_sky(h.instance) { s.color.a = 1.0; }
    let words = attribute_words(h.cluster);
    let bits = headers[h.cluster].layout_bits;
    if !PLAIN_ONLY && words - ((bits / CLUSTER_SWAYS) & 1u) - ((bits / CLUSTER_BONES) & 1u) * 2u > 2u {
        let at = attributes_at(h.cluster, h.data) + 2u;
        let corners = select(v, vec3<u32>(look), bricks);
        s.color *= unpack4x8unorm(geometry_heap[at + corners.x * words]) * l.value.x + unpack4x8unorm(geometry_heap[at + corners.y * words]) * l.value.y
            + unpack4x8unorm(geometry_heap[at + corners.z * words]) * l.value.z;
    }
    s.material_slot = h.material_slot;
    s.instance = h.instance;
    s.cluster = h.cluster;
    return s;
}
/// `visible` is what the visibility buffer holds, and not (0, 0).
fn surface_at(visible: vec2<u32>, pixel: vec2<u32>) -> Surface { return surface_of(hit_at(visible, ndc_of(pixel))); }

/// How far something came since the last frame, in shares of the screen with y down: it was at `uv - motion`.
/// `now` and `before` are its places relative to the camera of each frame, in homogeneous coordinates.
fn motion_from(before: vec4<f32>, now: vec4<f32>) -> vec2<f32> {
    let clip = view.prev_view_proj * before;
    // Behind the last camera: it comes from off the screen.
    if clip.w <= 0.0 { return vec2<f32>(2.0); }
    // Both ends go the same way and the jitter comes off, so what stands still under a still camera has no motion. The
    // middle of the pixel in place of `now` would leave the rounding of the whole way back to the surface.
    let here = view.view_proj * now;
    let motion = ((here.xy / here.w - view.jitter.xy) - (clip.xy / clip.w - view.jitter.zw)) * vec2<f32>(0.5, -0.5);
    return clamp(motion, vec2<f32>(-2.0), vec2<f32>(2.0));
}
/// A place relative to an eye. The two large numbers go first, because far from the middle of the world the sum of all
/// has rounded by as much as a part of a pixel, and not the same for this frame and the last one.
fn from_eye(m: mat3x4<f32>, p: vec3<f32>, eye: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(m[0].xyz, p), dot(m[1].xyz, p), dot(m[2].xyz, p)) + (vec3<f32>(m[0].w, m[1].w, m[2].w) - eye);
}
fn motion_of(h: Hit) -> vec2<f32> {
    let local = h.local * h.lambda.value;
    var local_before = local;
    if sways(h.cluster, h.instance) || is_posed(h.cluster, h.instance)
        || uses_shapes(h.cluster, h.instance, false) || uses_shapes(h.cluster, h.instance, true) {
        local_before = hit_corners(h, true) * h.lambda.value;
    }
    let before = from_eye(instances[h.instance].prev_world, local_before, view.prev_camera_pos);
    let now = from_eye(instances[h.instance].world, local, view.camera_pos);
    return motion_from(vec4<f32>(before, 1.0), vec4<f32>(now, 1.0));
}

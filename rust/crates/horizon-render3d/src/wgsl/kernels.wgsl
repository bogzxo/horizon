// kernels.wgsl: surfaces that read more than one set of maps: relief, a detail map or a weave, and a layer on top. What a shader
// reads and how the surface answers light are two separate things. The list of tiles says the first, and the response goes into the
// G-buffer, where lighting.wgsl reads it. One entry point is compiled once for each combination in `KERNELS` of gpu.rs. Goes after
// shade.wgsl, after dry.wgsl or wet.wgsl and after growth.wgsl.
//
// What the free bits of the G-buffer hold, beside what shade.wgsl says:
//             metallic of gb_color                    clearcoat of gb_params          coat roughness, 4 bits
//   fabric    direction of threads 8                  skin seen 3, fuzz 3, its tint 2 how much longer the highlight is
//   skin      how deep light goes                     how much comes through          oil
//   brushed   metallic                                direction of the grain 8        how much longer the highlight is
// Directions are half turns in the frame that `grain_frame` in types.wgsl makes from the normal.
override KERNEL_LIST: u32 = 9u;
override HAS_DETAIL: bool = false;
override HAS_LAYER: bool = false;
override HAS_RELIEF: bool = false;

/// `GpuMaterialMore` in gpu.rs: another entry of the list of materials, read by other names.
struct More {
    layer: f32, layer_amount: f32, layer_sharpness: f32, layer_from: u32,
    relief_depth: f32, layer_reach: f32, coverage: f32,
    detail_normal: f32, detail_roughness: f32, detail_tiles: vec2<f32>, threads: vec2<f32>, fuzz: f32, fuzz_tint: f32,
    height_map: u32, detail_normal_map: u32, detail_roughness_map: u32, layer_mask: u32,
    skin_depth: f32, oil: f32, weave: u32, angle: f32, stretch: f32, through: f32, uneven: f32, wear: f32, growth: u32,
}
fn more_of(material: GpuMaterial) -> More {
    let e = materials[u32(material.reserved.y)];
    return More(e.base_color.x, e.base_color.y, e.base_color.z, u32(e.base_color.w), e.emissive.x, e.emissive.y, e.emissive.z,
        e.metallic, e.roughness, vec2<f32>(e.normal_scale, e.occlusion), vec2<f32>(e.clearcoat, e.clearcoat_roughness), e.uv_scale.x, e.uv_scale.y,
        e.base_color_map, e.normal_map, e.orm_map, e.emissive_map, e.opacity, e.ior, e.grid_major, e.grid_major_m, e.grid_minor_m, e.reserved.x, e.reserved.y, e.reserved.z, e.grid_minor);
}
fn response_of(material: GpuMaterial) -> u32 {
    let list = material.shader_class & 15u;
    return select(list, (material.shader_class >> 4u) & 15u, list >= 9u);
}

/// Different for each pixel and frame, so that TAA makes a soft edge of a choice between two.
fn kernel_noise(pixel: vec2<u32>) -> f32 {
    let at = vec2<f32>(pixel) + 5.588238 * f32(view.frame & 63u);
    return fract(52.9829189 * fract(dot(at, vec2<f32>(0.06711056, 0.00583715))));
}

/// The plane in which a place is seen: its texture coordinates before any scale, or meters on the side that faces it the most.
/// What is small enough needs no mixing of three sides. `right` is towards larger u and `up` towards smaller v.
struct Plane { uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, right: vec3<f32>, up: vec3<f32> }
fn plane_of(m: Mapping, s: Surface) -> Plane {
    if !m.triplanar { return Plane(s.uv, s.uv_dx, s.uv_dy, s.tangent, s.bitangent); }
    let p = s.position + view.camera_pos;
    let down = vec2<f32>(1.0, -1.0);
    if m.weights.y >= max(m.weights.x, m.weights.z) {
        return Plane(p.xz, s.position_dx.xz, s.position_dy.xz, vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 0.0, -1.0));
    }
    if m.weights.x > m.weights.z {
        return Plane(p.zy * down, s.position_dx.zy * down, s.position_dy.zy * down, vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(0.0, 1.0, 0.0));
    }
    return Plane(p.xy * down, s.position_dx.xy * down, s.position_dy.xy * down, vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0));
}

/// The constants with TRIAL in their names are switches, see trial.rs.
/// How many places of a height map the line of sight is compared with at a flat angle. Seen straight on it takes half as many.
const TRIAL_RELIEF_STEPS = 16.0;
/// The cosine below which the line of sight goes no flatter, or it would cross many repeats of the map.
const RELIEF_FLAT = 0.2;
/// The surface where the line of sight meets the relief, and how high that is, from 0 for the deepest spot to 1.
struct Sunk { at: Surface, height: f32 }
fn sunk(more: More, m: Mapping, s: Surface) -> Sunk {
    var found = Sunk(s, 0.5);
    if !has_map(more.height_map) { return found; }
    let plane = plane_of(m, s);
    let start = plane.uv * m.scale;
    let dx = plane.dx * m.scale;
    let dy = plane.dy * m.scale;
    // Nothing is left to see once the deepest spot moves by less than a pixel.
    let wide = sqrt(length(s.position_dx) * length(s.position_dy));
    let depth = more.relief_depth * smoothstep(1.0, 3.0, more.relief_depth / max(wide, 1.0e-6));
    let n_v = clamp(dot(s.normal, s.to_eye), RELIEF_FLAT, 1.0);
    let aside = (s.normal * dot(s.normal, s.to_eye) - s.to_eye) * (depth / n_v);
    // The same way in pixels, which leads to texture coordinates of any scale and turn.
    let xx = dot(s.position_dx, s.position_dx);
    let xy = dot(s.position_dx, s.position_dy);
    let yy = dot(s.position_dy, s.position_dy);
    let area = xx * yy - xy * xy;
    if depth <= 0.0 || area <= 1.0e-6 * xx * yy {
        found.height = sample_map(DATA_MAP, more.height_map, start, dx, dy, vec4<f32>(0.5)).r;
        return found;
    }
    let right = dot(aside, s.position_dx);
    let down = dot(aside, s.position_dy);
    let pixels = vec2<f32>(right * yy - down * xy, down * xx - right * xy) / area;
    let way = dx * pixels.x + dy * pixels.y;
    // A normal that is no number must not make this loop long.
    let count = min(u32(ceil(TRIAL_RELIEF_STEPS * mix(1.0, 0.5, n_v))), 64u);
    var before = 0.0;
    var deep_before = 1.0 - sample_map(DATA_MAP, more.height_map, start, dx, dy, vec4<f32>(1.0)).r;
    var there = 0.0;
    var deep = deep_before;
    if deep_before > 0.0 {
        for (var i = 1u; i <= count; i++) {
            there = f32(i) / f32(count);
            deep = 1.0 - sample_map(DATA_MAP, more.height_map, start + way * there, dx, dy, vec4<f32>(1.0)).r;
            if deep <= there { break; }
            before = there;
            deep_before = deep;
        }
        // The two places on both sides of the surface, and a straight line between them.
        let over = deep_before - before;
        let under = max(there - deep, 0.0);
        let share = over / max(over + under, 1.0e-5);
        there = mix(before, there, share);
        deep = mix(deep_before, deep, share);
    }
    found.height = 1.0 - deep;
    found.at.uv += (s.uv_dx * pixels.x + s.uv_dy * pixels.y) * there;
    found.at.position += (s.position_dx * pixels.x + s.position_dy * pixels.y) * there;
    return found;
}

const WEAVE_PLAIN = 1u; const WEAVE_TWILL = 2u; const WEAVE_SATIN = 3u; const WEAVE_KNIT = 4u; const WEAVE_RIB = 5u; const WEAVE_NET = 6u;
/// Threads at one place: which way the surface leans in the plane, u and v, how much light gets there, whether the upper thread runs
/// along u, and how much of the place has a thread.
struct Weave { lean: vec2<f32>, open: f32, along_u: bool, covers: f32 }
fn weave_at(kind: u32, at: vec2<f32>) -> Weave {
    let whole = floor(at);
    let cell = vec2<i32>(whole);
    let f = at - whole - 0.5;
    if kind == WEAVE_KNIT || kind == WEAVE_RIB {
        // Stitches are Vs above each other, each with two legs.
        let side = select(-1.0, 1.0, f.x >= 0.0);
        let across = 4.0 * (abs(f.x) - 0.25);
        let step = at.y + abs(f.x);
        let along = 2.0 * (step - floor(step)) - 1.0;
        var lean = vec2<f32>(0.7 * side * across, 0.5 * along);
        var open = 1.0 - 0.35 * across * across - 0.25 * along * along;
        if kind == WEAVE_RIB {
            let turn = 1.5707963 * at.x;
            lean.x -= 0.5 * sin(turn);
            open *= 0.75 + 0.25 * cos(turn);
        }
        return Weave(lean, open, false, 1.0);
    }
    if kind == WEAVE_NET {
        let slanted = vec2<f32>(at.x + at.y, at.x - at.y);
        let away = abs(slanted - floor(slanted) - 0.5);
        let near = 0.5 - max(away.x, away.y);
        return Weave(vec2<f32>(0.0), 1.0, false, 1.0 - smoothstep(0.08, 0.16, near));
    }
    var along_u = ((cell.x + cell.y) & 1) != 0;
    var bend = 1.0;
    if kind == WEAVE_TWILL {
        along_u = ((cell.x + cell.y) & 3) >= 2;
        bend = 0.4;
    } else if kind == WEAVE_SATIN {
        let step = (2 * cell.x + cell.y) % 5;
        along_u = step == 0;
        bend = select(0.1, 1.0, along_u);
    }
    // A thread is round across, and goes down below the next one at its ends.
    let across = 2.0 * select(f.x, f.y, along_u);
    let along = 2.0 * bend * select(f.y, f.x, along_u);
    let lean = select(vec2<f32>(across, along), vec2<f32>(along, across), along_u);
    return Weave(0.6 * lean, 1.0 - 0.45 * across * across - 0.2 * along * along, along_u, 1.0);
}
/// Threads along and across a lighter or darker stretch of yarn. The large ones are what is left of them from afar.
const YARN_NEAR = vec2<f32>(24.0, 1.0);
const YARN_FAR = vec2<f32>(60.0, 7.0);
fn yarn_hash(cell: vec2<i32>) -> f32 {
    var h = (bitcast<u32>(cell.x) * 0x9e3779b1u) ^ (bitcast<u32>(cell.y) * 0x85ebca77u);
    h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
    h = (h ^ (h >> 12u)) * 0x297a2d39u;
    return f32((h ^ (h >> 15u)) >> 8u) / 16777215.0;
}
/// How much lighter it is than the mean, from -1 to 1, and 0 where a pixel sees several stretches at once.
fn yarn_of(at: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, size: vec2<f32>) -> f32 {
    let seen = 1.0 - smoothstep(0.35, 0.9, max(length(dx / size), length(dy / size)));
    if seen <= 0.0 { return 0.0; }
    let place = at / size;
    let whole = floor(place);
    let cell = vec2<i32>(whole);
    let f = place - whole;
    let s = f * f * (3.0 - 2.0 * f);
    let low = mix(yarn_hash(cell), yarn_hash(cell + vec2<i32>(1, 0)), s.x);
    let high = mix(yarn_hash(cell + vec2<i32>(0, 1)), yarn_hash(cell + vec2<i32>(1, 1)), s.x);
    return (2.0 * mix(low, high, s.y) - 1.0) * seen;
}
/// Threads for each pixel between which a weave fades into its mean.
const THREADS_SEEN = vec2<f32>(0.2, 0.55);
/// What its bumps add to the roughness once nobody can tell the threads apart, as the variance of their normals.
const THREADS_ROUGH = 0.05;

/// One material before weather and light, with what the G-buffer has no field for.
/// `worn` is how much of the clear coat is gone.
struct Made { g: GBuffer, bumps: f32, response: u32, z: f32, coat: f32, metal: f32, along: vec3<f32>, more: More, worn: f32 }

/// How a direction in the surface is written into the G-buffer, from 0 to 1 for half a turn. The frame comes from the normal as the
/// other side will read it.
fn grain_turn(normal: vec3<f32>, along: vec3<f32>) -> f32 {
    let seen = unfolded(unpack2x16snorm(octahedral(normal)));
    let x = grain_frame(seen);
    let turn = atan2(dot(along, cross(seen, x)), dot(along, x)) / 3.14159265;
    return fract(turn + 1.0);
}

/// Color, roughness and normal of a material by its own maps.
fn plain_surface(material: GpuMaterial, m: Mapping, at: Surface) -> Made {
    var made: Made;
    let albedo = sample_surface(COLOR_MAP, material.base_color_map, m, at, vec4<f32>(1.0)).rgb;
    made.g.color = material.base_color.rgb * albedo;
    let orm = sample_surface(DATA_MAP, material.orm_map, m, at, vec4<f32>(1.0));
    made.g.occlusion = 1.0 + material.occlusion * (orm.r - 1.0);
    made.g.roughness = roughness_of(material, orm);
    made.bumps = lost_bumps(select(1.0, orm.a, has_map(material.normal_map)), material.normal_scale);
    made.g.metallic = material.metallic * orm.b;
    made.g.normal = mapped_normal(material, m, at);
    made.g.emissive = emitted(material, m, at);
    made.response = response_of(material);
    made.along = at.tangent;
    if (material.shader_class & 15u) >= 9u {
        made.more = more_of(material);
        made.along = cos(made.more.angle) * at.tangent + sin(made.more.angle) * at.bitangent;
    }
    return made;
}

/// Adds the detail maps and the threads.
fn refined(plain: Made, m: Mapping, at: Surface) -> Made {
    var made = plain;
    let more = made.more;
    let plane = plane_of(m, at);
    if has_map(more.detail_normal_map) || has_map(more.detail_roughness_map) {
        let uv = plane.uv * more.detail_tiles;
        let dx = plane.dx * more.detail_tiles;
        let dy = plane.dy * more.detail_tiles;
        let t = tilt(sample_map(NORMAL_MAP, more.detail_normal_map, uv, dx, dy, FLAT), more.detail_normal);
        made.g.normal = normalize(made.g.normal + plane.right * t.x + plane.up * t.y);
        let orm = sample_map(DATA_MAP, more.detail_roughness_map, uv, dx, dy, vec4<f32>(1.0));
        made.g.roughness = widened(made.g.roughness * mix(1.0, orm.g, more.detail_roughness), orm.a, more.detail_normal);
        made.bumps += lost_bumps(orm.a, more.detail_normal);
    }
    if more.weave != 0u {
        let dx = plane.dx * more.threads;
        let dy = plane.dy * more.threads;
        let seen = 1.0 - smoothstep(THREADS_SEEN.x, THREADS_SEEN.y, max(length(dx), length(dy)));
        if seen > 0.0 {
            let weave = weave_at(more.weave, plane.uv * more.threads);
            made.g.normal = normalize(made.g.normal + (seen * 0.8) * (plane.right * weave.lean.x - plane.up * weave.lean.y));
            made.g.occlusion *= mix(1.0, weave.open, seen);
            made.g.color *= mix(1.0, 0.5 + 0.5 * weave.open, seen);
            // The highlight of a thread that lies across goes the other way.
            if weave.along_u && seen > 0.5 { made.along = cross(made.g.normal, made.along); }
        }
        if more.uneven > 0.0 {
            let at = plane.uv * more.threads;
            made.g.color *= 1.0 + more.uneven * (0.25 * yarn_of(at, dx, dy, YARN_NEAR) + 0.45 * yarn_of(at, dx, dy, YARN_FAR));
        }
        made.g.roughness = min(sqrt(sqrt(pow(made.g.roughness, 4.0) + (1.0 - seen) * 2.0 * THREADS_ROUGH)), 1.0);
    }
    return made;
}

/// What the G-buffer holds beside the fields that all surfaces have.
fn with_response(filled: Made, material: GpuMaterial, skin_seen: f32) -> Made {
    var made = filled;
    let more = made.more;
    made.metal = made.g.metallic;
    made.z = 0.0;
    made.coat = 0.0;
    switch made.response {
        case CLEARCOAT: {
            made.z = material.clearcoat * (1.0 - made.worn);
            made.coat = material.clearcoat_roughness;
        }
        case CLASS_FABRIC: {
            // The highlight of satin is only a few degrees wide along the threads, so coarser steps would tear its edges.
            made.metal = f32(u32(grain_turn(made.g.normal, made.along) * 256.0 + 0.5) & 255u) / 255.0;
            made.coat = more.stretch;
            made.z = f32(u32(clamp(skin_seen, 0.0, 1.0) * 7.0 + 0.5) | (u32(clamp(more.fuzz, 0.0, 1.0) * 7.0 + 0.5) << 3u) | (u32(clamp(more.fuzz_tint, 0.0, 1.0) * 3.0 + 0.5) << 6u)) / 255.0;
        }
        case CLASS_SKIN: {
            made.z = more.through;
            made.coat = more.oil;
            made.metal = clamp(more.skin_depth / SKIN_ROUND, 0.0, 1.0);
        }
        case CLASS_BRUSHED: {
            made.z = f32(u32(grain_turn(made.g.normal, made.along) * 256.0 + 0.5) & 255u) / 255.0;
            made.coat = more.stretch;
        }
        default: {}
    }
    return made;
}

/// The radius of a surface that light into skin goes as deep as, in meters, at which the edge of its shadow is as red as it gets.
const SKIN_ROUND = 0.02;
const LAYER_ABOVE = 0u; const LAYER_BELOW = 1u; const LAYER_EDGES = 2u; const LAYER_MASK = 3u;

/// How much a triangle bends outwards, in one over meters, from its corners.
fn outward_bend(h: Hit) -> f32 {
    // Indexed by a number that changes, which only memory can be.
    var corners = h.local;
    var normals = mat3x3<f32>(posed_normal(h.cluster, h.data, h.vertices.x, h.instance), posed_normal(h.cluster, h.data, h.vertices.y, h.instance),
        posed_normal(h.cluster, h.data, h.vertices.z, h.instance));
    var most = 0.0;
    for (var i = 0u; i < 3u; i++) {
        let j = (i + 1u) % 3u;
        let along = corners[j] - corners[i];
        most = max(most, dot(normals[j] - normals[i], along) / max(dot(along, along), 1.0e-10));
    }
    return most / instances[h.instance].max_scale;
}

/// How much the bones share a place, from 0 in the middle of one to 1 at a joint.
fn joint_of(h: Hit) -> f32 {
    if !is_posed(h.cluster, h.instance) { return 0.0; }
    var most = vec3<f32>(0.0);
    var corners = h.vertices;
    for (var i = 0u; i < 3u; i++) {
        let shares = influence_of(h.cluster, h.data, corners[i], instances[h.instance].pose).weights;
        most[i] = max(max(shares.x, shares.y), max(shares.z, shares.w)) / 255.0;
    }
    return smoothstep(0.1, 0.4, 1.0 - dot(most, h.lambda.value));
}

/// How wide the change is with which a spot of wear appears. Its order says when, see `assets3d/wear.rs`.
const WEAR_SOFT = 0.08;
/// How far a pixel may reach across the finest scratch before nobody sees one by itself.
const WEAR_SEEN = vec2<f32>(0.7, 2.5);
/// Scratches, rust and the like on the material itself, from the maps that all effects are in. Rust and bare metal take the place of
/// the color, and scratches too small to see make it rougher.
fn worn(plain: Made, m: Mapping, at: Surface, h: Hit) -> Made {
    var made = plain;
    let wear = materials[u32(plain.more.wear)];
    let amount = clamp(wear.base_color.x, 0.0, 1.0);
    if amount <= 0.0 { return made; }
    let plane = plane_of(m, at);
    let tiles = wear.emissive.xy;
    let uv = plane.uv * tiles;
    let dx = plane.dx * tiles;
    let dy = plane.dy * tiles;
    let order = sample_map(DATA_MAP, wear.normal_map, uv, dx, dy, vec4<f32>(0.0));
    let shape = sample_map(DATA_MAP, wear.orm_map, uv, dx, dy, vec4<f32>(0.5, 0.5, 0.0, 0.0));
    if max(max(max(order.r, order.g), max(order.b, order.a)), shape.a) <= 0.004 { return made; }
    // One repeat isn't worn like the next. Neither of the two sizes goes evenly into a repeat.
    let uneven = 0.6 * yarn_of(uv, dx, dy, vec2<f32>(0.73)) + 0.4 * yarn_of(uv, dx, dy, vec2<f32>(0.31));
    let here = amount * clamp(0.8 + 0.45 * uneven, 0.0, 1.0);
    // Everywhere, edges, joints, low and high. The lower half of red is for what shows only where it is painted.
    var orders = vec4<f32>(max(2.0 * order.r - 1.0, 0.0), order.gba);
    var amounts = vec4<f32>(here);
    if order.g > 0.0 { amounts.y *= clamp(1.4 * outward_bend(h) * wear.base_color.y, 0.0, 1.0); }
    if order.b > 0.0 { amounts.z *= joint_of(h); }
    if order.a > 0.0 {
        let foot = instances[h.instance].world[1].w - view.camera_pos.y;
        amounts.w *= 1.0 - clamp((at.position.y - foot) / max(wear.base_color.z, 1.0e-3), 0.0, 1.0);
    }
    let high = here * smoothstep(0.2, 0.8, made.g.normal.y);
    let wide = max(length(dx), length(dy)) / max(wear.emissive.z, 1.0e-6);
    let seen = 1.0 - smoothstep(WEAR_SEEN.x, WEAR_SEEN.y, wide);
    let near = smoothstep(1.0 - amounts, 1.0 + WEAR_SOFT - amounts, orders);
    let near_high = smoothstep(1.0 - high, 1.0 + WEAR_SOFT - high, shape.a);
    // From afar the map has the mean of the orders. Those of a spot are half on the mean, and three quarters in the upper half of red.
    orders.x = order.r * 0.667;
    let far = min(2.0 * orders * amounts, vec4<f32>(1.0));
    let each = mix(far, near, seen);
    let most = max(max(max(each.x, each.y), max(each.z, each.w)), mix(min(2.0 * shape.a * high, 1.0), near_high, seen));
    let share = most * min(2.0 * shape.b, 1.0);
    if share <= 0.002 { return made; }
    let look = sample_map(COLOR_MAP, wear.base_color_map, uv, dx, dy, vec4<f32>(0.3, 0.3, 0.3, 0.8));
    made.g.color = mix(made.g.color, look.rgb, share);
    made.g.metallic = mix(made.g.metallic, max(2.0 * shape.b - 1.0, 0.0), share);
    let lost = (1.0 - seen) * share * wear.base_color.w;
    made.g.roughness = min(sqrt(sqrt(pow(mix(made.g.roughness, look.a, share), 4.0) + 2.0 * lost)), 1.0);
    made.bumps += lost;
    let t = tilt(shape, most);
    made.g.normal = normalize(made.g.normal + plane.right * t.x + plane.up * t.y);
    made.worn = share;
    return made;
}

/// How much of a place the layer takes, from 0 to 1. Dust and snow fill what lies low first, and what sticks out wears first.
fn layer_share(more: More, m: Mapping, at: Surface, h: Hit, normal: vec3<f32>, height: f32) -> f32 {
    var value = 1.0;
    if more.layer_from == LAYER_ABOVE { value = max(normal.y, 0.0); }
    else if more.layer_from == LAYER_BELOW {
        let foot = instances[h.instance].world[1].w - view.camera_pos.y;
        value = 1.0 - clamp((at.position.y - foot) / max(more.layer_reach, 1.0e-3), 0.0, 1.0);
    } else if more.layer_from == LAYER_EDGES { value = clamp(outward_bend(h) * more.layer_reach, 0.0, 1.0); }
    if value <= 0.0 { return 0.0; }
    let edge_of_it = smoothstep(0.0, 0.15, value);
    value += (0.5 - height) * select(0.35, -0.5, more.layer_from == LAYER_EDGES);
    value = clamp(value, 0.0, 1.0) * sample_surface(DATA_MAP, more.layer_mask, m, at, vec4<f32>(1.0)).r;
    // Nothing at 0 and everything at 1, however soft its edge is.
    let soft = mix(0.5, 0.02, clamp(more.layer_sharpness, 0.0, 1.0));
    let begins = mix(1.0 + soft, -soft, clamp(more.layer_amount, 0.0, 1.0));
    return smoothstep(begins - soft, begins + soft, value) * edge_of_it;
}

/// Where a pixel is on the resting model, in meters, before bones and wind. What grows there moves with it.
fn resting_place(h: Hit) -> vec3<f32> {
    return mat3x3<f32>(position(h.cluster, h.data, h.vertices.x), position(h.cluster, h.data, h.vertices.y), position(h.cluster, h.data, h.vertices.z)) * h.lambda.value;
}

fn kernel(group: vec3<u32>, local: vec2<u32>) {
    let found = find(group, local, KERNEL_LIST);
    if !found.there { return; }
    let base = materials[found.material];
    var s = surface_of(found.hit);
    let m = mapping_of(base, s);
    var place = Sunk(s, 0.5);
    if HAS_RELIEF { place = sunk(more_of(base), m, s); }
    var made = plain_surface(base, m, place.at);
    made.g.color *= s.color.rgb;
    if (base.flags & MATERIAL_DYED) != 0u { made.g.color = dyed(base, s.instance, made.g.color); }
    if HAS_DETAIL { made = refined(made, m, place.at); }
    // What lies on top, such as snow, isn't worn.
    if HAS_LAYER && made.more.wear >= 0.0 { made = worn(made, m, place.at, found.hit); }
    var skin_seen = 0.0;
    var top = found.material;
    if HAS_LAYER && (made.more.layer >= 0.0 || made.more.growth != 0u) {
        let more = made.more;
        var number = 0u;
        var lies = 0.0;
        if more.layer >= 0.0 {
            number = u32(more.layer);
            lies = layer_share(more, m, place.at, found.hit, made.g.normal, place.height);
        }
        if more.growth != 0u {
            let wide = max(length(s.position_dx), length(s.position_dy)) / instances[found.hit.instance].max_scale;
            let grown = growth_at(more.growth, resting_place(found.hit), place.height, wide);
            // Its share is finished, height and soft edge included.
            if grown.amount > lies {
                number = grown.material;
                lies = grown.amount;
            }
        }
        if lies > 0.0 {
            let material = materials[number];
            var over = plain_surface(material, mapping_of(material, s), s);
            var covers = 1.0;
            if over.response >= CLASS_FABRIC {
                // Seen at a flat angle light crosses more threads, so tights get darker towards the outline.
                let n_v = clamp(dot(s.normal, s.to_eye), 0.08, 1.0);
                covers = 1.0 - pow(max(1.0 - over.more.coverage, 1.0e-3), 1.0 / n_v);
                if over.more.coverage >= 1.0 { covers = 1.0; }
            }
            let share = lies * covers;
            let below = made.g;
            let is_over = lies > 0.35 + 0.3 * kernel_noise(found.pixel);
            if is_over {
                skin_seen = select(0.0, 1.0 - covers, made.response == CLASS_SKIN);
                made.response = over.response;
                made.worn = 0.0;
                made.more = over.more;
                made.along = over.along;
                top = number;
            }
            made.g.color = mix(below.color, over.g.color, share);
            made.g.metallic = mix(below.metallic, over.g.metallic, share);
            made.g.roughness = mix(below.roughness, over.g.roughness, share);
            made.g.occlusion = mix(below.occlusion, over.g.occlusion, share);
            made.g.emissive = mix(below.emissive, over.g.emissive, share);
            made.g.normal = normalize(mix(below.normal, over.g.normal, share));
            made.bumps = mix(made.bumps, over.bumps, share);
        }
    }
    if has_bricks(found.hit.cluster) {
        let mean = brick_sample(found.hit, s, made.g.color, made.g.normal, false, vec4<f32>(0.0));
        made.g.color = mean.color;
        made.g.normal = mean.normal;
        s.color.a = mean.open;
    }
    let sky = plant_visibility(found.hit, s);
    made.g.occlusion *= sky;
    let material = materials[top];
    // Water lies on all of them as on a wall or on paint.
    let kind = select(STANDARD, CLEARCOAT, made.response == CLEARCOAT);
    if kind == CLEARCOAT { made.g.coat_roughness = material.clearcoat_roughness; }
    let dry = made.g;
    made.g = weathered(kind, dry, s, soaks(material, dry.roughness), made.bumps, dry_inside(base));
    made = with_response(made, material, skin_seen);
    if kind == CLEARCOAT { made.coat = made.g.coat_roughness; }
    if made.response == STANDARD && TRIAL_PLANT_SKY != 0.0 && has_plant_sky(found.hit.instance) { made.coat = 1.0 - sky; }
    // `fill` takes the root of what it writes there, and these are bits.
    let is_bits = made.response == CLASS_FABRIC || made.response == CLASS_SKIN;
    made.g.metallic = select(made.metal, made.metal * made.metal, is_bits);
    made.g.clearcoat = made.z;
    made.g.coat_roughness = made.coat;
    fill(found.pixel, made.response, made.g, s.to_eye);
}

@compute @workgroup_size(8, 8)
fn cs_shade_kernel(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    kernel(group, local.xy);
}

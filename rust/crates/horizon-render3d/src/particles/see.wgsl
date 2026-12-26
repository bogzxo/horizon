// see.wgsl: cs_particles_see finds out how each particle looks in one view. Goes after common.wgsl and shared.wgsl.
struct Seeing {                       // 32 bytes
    chunks: u32, sorted: u32,         // how many there are, and the places in `order`, a power of two if they are sorted
    pixels: f32,                      // that a metre has at a distance of one metre, negative for an orthographic view
    gi: u32,
    pad: vec4<u32>,
}
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> emitters: array<Emitter, 128>;
@group(0) @binding(2) var<uniform> seeing: Seeing;
@group(0) @binding(3) var<storage, read> particles: array<Particle>;
@group(0) @binding(4) var<storage, read> chunks: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read_write> shown: array<Shown>;
/// How far away each is, as the bits of a float, and its place in `shown`. 0 for none, which goes last.
@group(0) @binding(6) var<storage, read_write> order: array<vec2<u32>>;

/// Half a pixel. What is smaller is drawn this large and fainter instead, or it would flicker.
const LEAST = 0.55;

/// The longest and the widest that a drop may be on screen, as shares of the height of the viewport.
const DROP_MAX_LENGTH = 0.12;
const DROP_MAX_WIDTH = 0.0009;

@compute @workgroup_size(64)
fn cs_particles_see(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let at = group.x * 64u + index;
    if at >= seeing.sorted { return; }
    order[at] = vec2<u32>(0u, at);
    if group.x >= seeing.chunks { return; }
    shown[at].size = 0.0;
    let e = chunks[group.x].x;
    let slot = chunks[group.x].y + index;
    if slot >= emitters[e].count { return; }
    let p = particles[emitters[e].first + slot];
    if p.life <= 0.0 { return; }

    let chance = chances(p.chance, 7u, 3u);
    let t = clamp(p.age / p.life, 0.0, 1.0);
    var place = p.position;
    var velocity = p.velocity;
    if (emitters[e].flags & EMITTER_LOCAL) != 0u {
        place = to_world(emitters[e].place, place);
        velocity = vec4<f32>(velocity, 0.0) * emitters[e].place;
    }
    let center = place - view.camera_pos;
    let bigger = 1.0 + emitters[e].size_spread * (chance.x * 2.0 - 1.0);
    var size = mix(emitters[e].start_size, emitters[e].end_size, t) * bigger;
    var along = velocity * (emitters[e].stretch * 0.5);
    var color = mix(emitters[e].start_color, emitters[e].end_color, t);
    var look = emitters[e].look;
    color.a *= smoothstep(0.0, max(emitters[e].fade_in, 1.0e-4), t) * (1.0 - smoothstep(1.0 - max(emitters[e].fade_out, 1.0e-4), 1.0, t));
    if p.state == SPLASHING {
        // A little crown that grows and is gone.
        size = emitters[e].start_size * mix(2.0, 9.0, t);
        color = vec4<f32>(emitters[e].start_color.rgb, emitters[e].start_color.a * 0.6 * (1.0 - t));
        along = vec3<f32>(0.0);
        look = LOOK_DOT;
    }

    let reach = size + length(along);
    for (var i = 0u; i < 5u; i++) {
        if dot(view.planes[i], vec4<f32>(center, 1.0)) < -reach { return; }
    }
    let forward = -vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let away = length(center);
    // What comes right up to the eye would cover the whole picture.
    if seeing.pixels > 0.0 { color.a *= clamp((away - view.near) / max(size, 0.05) - 0.5, 0.0, 1.0); }
    // A drop there would be a pale bar across it, and one that is twice as thick is as wide at twice the distance.
    if look == LOOK_DROP {
        let clear = min(size * 800.0, 3.0);
        color.a *= smoothstep(clear * 0.4, clear, away);
        // Close to the camera it would be a long streak across the viewport.
        let metre = select(-seeing.pixels, seeing.pixels / max(away, 1.0e-4), seeing.pixels > 0.0);
        let across = along - center * (dot(along, center) / max(away * away, 1.0e-6));
        along *= min(1.0, DROP_MAX_LENGTH * view.viewport.y / max(2.0 * length(across) * metre, 1.0e-4));
        size = min(size, DROP_MAX_WIDTH * view.viewport.y / max(metre, 1.0e-6));
    }
    let pixels = size * select(-seeing.pixels, seeing.pixels / max(away, 1.0e-4), seeing.pixels > 0.0);
    if pixels < LEAST {
        let share = pixels / LEAST;
        size = size / max(share, 1.0e-6);
        color.a *= select(share * share, share, look == LOOK_SPARK || look == LOOK_DROP);
    }
    if color.a <= 0.0015 { return; }

    var s: Shown;
    s.center = center;
    s.size = size;
    s.along = along;
    s.turn = (chance.y + emitters[e].turn * p.age * (chance.z * 2.0 - 1.0) / 6.2831853) * 6.2831853;
    s.color = color;
    s.glow = color.rgb * mix(emitters[e].start_glow, emitters[e].end_glow, t);
    s.age = t;
    s.air = vec3<f32>(emitters[e].lit);
    s.soft = emitters[e].soft;
    s.look = look;
    s.more = select(0u, DRAWN_OUT, dot(along, along) > 0.0) | (p.chance >> 28u) | (u32(clamp(emitters[e].covers, 0.0, 1.0) * 255.0 + 0.5) << 4u) | (min(emitters[e].material, 0xffffu) << 16u);
    shown[at] = s;
    order[at] = vec2<u32>(bitcast<u32>(max(away, 1.0e-6)), at);
}

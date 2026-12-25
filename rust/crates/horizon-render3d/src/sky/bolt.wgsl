// bolt.wgsl: a bolt of lightning in the sky, and the clouds that it lights around itself. `bolt.rs` has put it on the screen
// already. Only what is behind everything else is drawn by this, so trees and houses stand in front of it.

struct Bolt {                       // 14832 bytes, uniform
    count: u32, light: f32, glow: f32, halo: f32,   // stretches; candela a square metre of the bolt and of the clouds; pixels
    box: vec4<f32>,                 // left, top, right and bottom, in pixels, halo included
    toward: vec3<f32>, pad: f32,    // to the cloud it comes from
    stretches: array<vec4<f32>, 28>,    // the same as `box` for 16 pieces each
    pieces: array<BoltPiece, 448>,
}
struct BoltPiece { ends: vec4<f32>, wide: f32, strong: f32, pad0: f32, pad1: f32 }   // pixels; half of its width
@group(0) @binding(3) var<uniform> bolt: Bolt;

const BOLT_COLOR = vec3<f32>(0.86, 0.92, 1.12);
/// How bright the air right beside the bolt is for the bolt itself, and the share of `halo` after which half of that is left. The
/// bloom does the rest.
const BOLT_HALO_INTENSITY = 0.024;
const BOLT_HALO_HALF = 0.1;

/// How much of a light inside the clouds comes out towards the eye. Their thin parts let it through and the heavy ones stay dark
/// in front of it, so one sees the shape of them. There is none in a gap.
fn cloud_lit(direction: vec3<f32>) -> f32 {
    if view.clouds.cover <= 0.0 || direction.y <= 0.0 { return 0.0; }
    let seen = cloud_seen(vec3<f32>(0.0), direction);
    let field = cloud_field(seen.place, 5.0);
    let cover = cloud_front(seen.ahead, field, cloud_mass(seen.place)).cover;
    let thick = clamp((field - max(cloud_edge(cover), 0.27)) / CLOUD_THICK, 0.0, 1.0);
    return cloud_dense(field, cover) * (0.1 + 1.6 * exp(-2.4 * thick)) * smoothstep(0.0, 0.1, direction.y);
}

fn bolt_light(at: vec2<f32>, direction: vec3<f32>) -> vec3<f32> {
    if bolt.count == 0u { return vec3<f32>(0.0); }
    var light = bolt.glow * exp(-24.0 * (1.0 - dot(direction, bolt.toward))) * cloud_lit(direction);
    if all(at > bolt.box.xy) && all(at < bolt.box.zw) {
        var most = 0.0;
        for (var stretch = 0u; stretch < min(bolt.count, 28u); stretch++) {
            let edges = bolt.stretches[stretch];
            if any(at < edges.xy) || any(at > edges.zw) { continue; }
            for (var i = 0u; i < 16u; i++) {
                let piece = bolt.pieces[stretch * 16u + i];
                let along = piece.ends.zw - piece.ends.xy;
                let from_start = at - piece.ends.xy;
                let part = clamp(dot(from_start, along) / max(dot(along, along), 1.0e-6), 0.0, 1.0);
                let away = length(from_start - along * part);
                // Thinner than a pixel it is as much weaker, or it would flicker.
                let wide = max(piece.wide, 0.7);
                let core = clamp(wide - away + 0.5, 0.0, 1.0);
                let far = away / (BOLT_HALO_HALF * bolt.halo);
                let fade = max(1.0 - away / bolt.halo, 0.0);
                let halo = BOLT_HALO_INTENSITY * fade * fade / (1.0 + far * far);
                // The brightest piece counts and not all of them, or there would be beads where two meet.
                most = max(most, piece.strong * piece.wide / wide * (core + halo));
            }
        }
        light += bolt.light * most;
    }
    return light * BOLT_COLOR;
}

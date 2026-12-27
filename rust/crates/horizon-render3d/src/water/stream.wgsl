// stream.wgsl (water): the depth of a river, and for each pixel which piece of which river it shows. Goes after common.wgsl, waves.wgsl
// and river.wgsl. Lakes are there before it, so it leaves its mark only where it lies over them.
@group(0) @binding(0) var<uniform> view: GpuView;

/// Squares from bank to bank.
const ACROSS = 8u;

struct Drawn { @builtin(position) at: vec4<f32>, @location(0) @interpolate(flat) mark: u32 }

@vertex
fn vs_river(@builtin(vertex_index) index: u32, @builtin(instance_index) number: u32) -> Drawn {
    let w = waters.all[number];
    let square = index / 6u;
    let piece = square / ACROSS;
    // Two triangles: 0 1 2, 2 1 3.
    let which = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u)[index % 6u];
    let cut = river_cuts[w.first + piece + (which >> 1u)];
    let bank = f32(square % ACROSS + (which & 1u)) / f32(ACROSS) * 2.0 - 1.0;
    let aside = bank * cut.half;
    var place = w.place + cut.middle + vec3<f32>(-cut.along.y * aside, 0.0, cut.along.x * aside);
    let rises = textureSampleLevel(wave_tables, around_and_around, standing_place(cut.gone, aside), w.table, 0.0).y / max(w.highest, 1.0e-3);
    place.y += clamp(rises, -1.0, 1.0) * ROUGH * (1.0 + ROUGHER * (w.turbulence - 1.0)) * cut.white * (1.0 - bank * bank);
    var out: Drawn;
    out.at = view.view_proj * vec4<f32>(place, 1.0);
    out.mark = ((number << 13u) | piece) + 1u;
    return out;
}

@fragment
fn fs_river(in: Drawn) -> @location(0) u32 { return in.mark; }

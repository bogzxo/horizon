// prototype.wgsl: the prototype material (plan section 6.4). A grid in metres of world space, with the metre
// at every fifth major line. A block on a body that moves has a grid of its own, or the lines would slide over it.

/// A world-aligned metric grid. `p` is in metres, so no scale of the block can stretch it.
fn grid_line(p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, spacing: f32, width_m: f32) -> f32 {
    let q = p / spacing;
    let footprint = max((abs(dx) + abs(dy)) / spacing, vec2<f32>(1e-6));
    let half_width = 0.5 * width_m / spacing;
    // The share of the pixel's footprint a line covers, fading to the line's average before the grid aliases.
    let from_line = abs(fract(q - 0.5) - 0.5);
    let cover = clamp((half_width + 0.5 * footprint - from_line) / footprint, vec2<f32>(0.0), vec2<f32>(1.0))
        * min(2.0 * half_width / footprint, vec2<f32>(1.0));
    let line = mix(cover, vec2<f32>(2.0 * half_width), smoothstep(vec2<f32>(0.5), vec2<f32>(1.0), footprint));
    return line.x + line.y - line.x * line.y;
}

/// 0 to 9, minus and point. 4 x 7 bits, the top row in the highest four and its left end in the highest one.
const GLYPHS = array<u32, 12>(
    0x6999996u, 0x2622227u, 0x691248fu, 0x6916196u, 0x999f111u, 0xf88e196u,
    0x688e996u, 0xf112244u, 0x6996996u, 0x6997116u, 0x000f000u, 0x0000066u,
);
const MINUS = 10u; const POINT = 11u;
const GLYPH_ADVANCE = 5.0;            // texels from one glyph to the next

fn glyph_texel(glyph: u32, at: vec2<i32>) -> f32 {
    if any(at < vec2<i32>(0)) || at.x > 3 || at.y > 6 { return 0.0; }
    return f32((GLYPHS[glyph] >> u32((6 - at.y) * 4 + 3 - at.x)) & 1u);
}
fn ten_to(power: u32) -> u32 {
    var value = 1u;
    for (var i = 0u; i < min(power, 9u); i++) { value *= 10u; }
    return value;
}
/// The share of a pixel that a number covers. `at` is in texels from the left end of its middle line, or from
/// its centre, y up. `footprint` is the pixel's size in texels.
fn number_cover(at: vec2<f32>, footprint: vec2<f32>, metres: f32, centred: bool) -> f32 {
    // Texels under a pixel fade out before they alias.
    let fade = 1.0 - smoothstep(1.0, 2.0, max(footprint.x, footprint.y));
    if abs(at.y) > 4.0 || fade <= 0.0 { return 0.0; }
    let hundredths = u32(round(abs(metres) * 100.0));
    let decimals = select(select(2u, 1u, hundredths % 10u == 0u), 0u, hundredths % 100u == 0u);
    let value = hundredths / ten_to(2u - decimals);
    var digits = decimals + 1u;
    while digits < 9u && value >= ten_to(digits) { digits += 1u; }
    let minus = select(0u, 1u, metres < 0.0 && hundredths != 0u);
    let glyphs = minus + digits + min(decimals, 1u);
    let width = f32(glyphs) * GLYPH_ADVANCE - 1.0;
    let x = at.x + select(0.0, 0.5 * width, centred);
    if x < -0.5 || x > width + 0.5 { return 0.0; }

    let place = u32(clamp(floor(x / GLYPH_ADVANCE), 0.0, f32(glyphs) - 1.0));
    var glyph = MINUS;
    if place >= minus {
        var from_right = glyphs - 1u - place;
        if decimals > 0u && from_right == decimals {
            glyph = POINT;
        } else {
            if decimals > 0u && from_right > decimals { from_right -= 1u; }
            glyph = (value / ten_to(from_right)) % 10u;
        }
    }
    // A box of the pixel's size over the texels, of which it touches two each way at most.
    let texel = vec2<f32>(x - f32(place) * GLYPH_ADVANCE, 3.5 - at.y);
    let size = clamp(footprint, vec2<f32>(1e-4), vec2<f32>(1.0));
    let first = floor(texel - 0.5 * size);
    let share = clamp((texel + 0.5 * size - first - 1.0) / size, vec2<f32>(0.0), vec2<f32>(1.0));
    let i = vec2<i32>(first);
    let top = mix(glyph_texel(glyph, i), glyph_texel(glyph, i + vec2<i32>(1, 0)), share.x);
    let bottom = mix(glyph_texel(glyph, i + vec2<i32>(0, 1)), glyph_texel(glyph, i + vec2<i32>(1, 1)), share.x);
    return mix(top, bottom, share.y) * fade;
}
/// The metre at every fifth line, beside the line it belongs to: half a square above the crossing for the
/// upright line, and half a square to the right of it for the level one. `side` turns the plane's axes to the
/// reader's right and up.
fn ticks(p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, side: vec2<f32>, spacing: f32) -> f32 {
    let q = p * side;
    let block = 5.0 * spacing;
    let crossing = floor(q / block) * block;
    let beside = q - crossing;
    if any(beside > vec2<f32>(spacing)) { return 0.0; }
    let texel = 0.03 * spacing;
    let footprint = (abs(dx) + abs(dy)) / texel;
    let value = crossing * side;
    return max(number_cover(beside / texel - vec2<f32>(2.0, 0.5 * spacing / texel), footprint, value.x, false),
        number_cover(beside / texel - vec2<f32>(0.5 * spacing / texel, 5.5), footprint, value.y, true));
}

struct Prototype { color: vec3<f32>, roughness: f32 }
/// `world` is in world space, and not relative to the camera, or in the space of a block that has its own grid. `up` is
/// how far the surface looks up in the world.
fn prototype_surface(
    material: GpuMaterial, world: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>, normal: vec3<f32>, up: f32,
) -> Prototype {
    var w = pow(abs(normal), vec3<f32>(8.0));
    w /= w.x + w.y + w.z;
    let major_m = max(material.grid_major_m, 0.01);
    let minor_m = max(material.grid_minor_m, 0.01);
    var major = w.x * grid_line(world.zy, dx.zy, dy.zy, major_m, 0.03)
        + w.y * grid_line(world.xz, dx.xz, dy.xz, major_m, 0.03)
        + w.z * grid_line(world.xy, dx.xy, dy.xy, major_m, 0.03);
    let minor = w.x * grid_line(world.zy, dx.zy, dy.zy, minor_m, 0.01)
        + w.y * grid_line(world.xz, dx.xz, dy.xz, minor_m, 0.01)
        + w.z * grid_line(world.xy, dx.xy, dy.xy, minor_m, 0.01);
    // Numbers only where one plane rules. Walls have y up, and floors and ceilings have -z up.
    let toward = select(vec3<f32>(-1.0), vec3<f32>(1.0), normal >= vec3<f32>(0.0));
    if w.x > 0.9 {
        major = max(major, ticks(world.zy, dx.zy, dy.zy, vec2<f32>(-toward.x, 1.0), major_m));
    } else if w.y > 0.9 {
        major = max(major, ticks(world.xz, dx.xz, dy.xz, vec2<f32>(toward.y, -1.0), major_m));
    } else if w.z > 0.9 {
        major = max(major, ticks(world.xy, dx.xy, dy.xy, vec2<f32>(toward.z, 1.0), major_m));
    }
    let fine = unpack4x8unorm(material.grid_minor);
    let coarse = unpack4x8unorm(material.grid_major);
    var color = mix(material.base_color.rgb, fine.rgb, minor * fine.a);
    color = mix(color, coarse.rgb, major * coarse.a);
    // Slope accent: slopes of 20 to 45 degrees warm up, steeper ones go red.
    if (material.flags & MATERIAL_SLOPE_ACCENT) != 0u && up > 0.05 {
        let walkable = (1.0 - smoothstep(0.90, 0.94, up)) * smoothstep(0.70, 0.72, up);
        let steep = 1.0 - smoothstep(0.70, 0.72, up);
        color = mix(color, vec3<f32>(0.95, 0.55, 0.10), 0.35 * walkable);
        color = mix(color, vec3<f32>(0.85, 0.08, 0.06), 0.35 * steep);
    }
    return Prototype(color, material.roughness);
}

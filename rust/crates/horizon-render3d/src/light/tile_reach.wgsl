// tile_reach.wgsl: which lights may reach a tile of 8 x 8 pixels, and what its pixels need to ask for their shadows. For
// tile_bits.wgsl, sort_tiles.wgsl and sorted_bits.wgsl. Goes after shadow_bits.wgsl.
/// How many pixels of a tile ask for a lamp before the others do.
const READERS = 8u;
/// A tile asks for a light if one of its normals is turned away from it by no more than this, `tile_away` there. The pixels of other
/// tiles count these bits too, and theirs may look another way.
const TRIAL_TILE_AWAY = 0.35;
/// For tests: every lamp of the froxels counts as one whose light can arrive.
override ALL_LAMPS: bool = false;
/// How much the normal of a pixel may differ from that of the reader beside it, as a cosine, and how far it may be from its plane, as
/// a part of the way to the eye.
const SAME_WAY = 0.7;
const SAME_PLANE = 0.003;

/// What asking for a lamp finds: it doesn't light the pixel, something is in the way, or nothing is.
const NO_LIGHT = 0u; const DARK = 1u; const LIT = 2u;

/// The box around the places of some pixels, relative to the camera, and that around their normals.
struct Extent { lo: vec3<f32>, hi: vec3<f32>, normal_lo: vec3<f32>, normal_hi: vec3<f32> }

fn normal_at(pixel: vec2<u32>) -> vec3<f32> {
    let folded = unpack2x16snorm(textureLoad(gb_normal, pixel, 0).x);
    var normal = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    normal -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), normal.xy >= vec2<f32>(0.0)) * max(-normal.z, 0.0), 0.0);
    return normalize(normal);
}

/// Whether the light of a lamp may arrive at a pixel of the tile, and whether one of them asks for its shadow. All of it leaves a
/// little over for rounding.
fn reaches(light: GpuLight, tile: Extent, leaf: bool) -> vec2<bool> {
    if ALL_LAMPS { return vec2<bool>(true); }
    let lo = tile.lo - light.position;
    let hi = tile.hi - light.position;
    let nearest = clamp(vec3<f32>(0.0), lo, hi);
    if dot(nearest, nearest) > light.range * light.range * 1.002 { return vec2<bool>(false); }
    if light.kind == 1u && light.cos_outer > 0.0 {
        // How far the ball around the box is from the side of the cone.
        let middle = (lo + hi) * 0.5;
        let radius = length(hi - lo) * 0.5;
        let along = dot(middle, light.direction);
        let aside = sqrt(max(dot(middle, middle) - along * along, 0.0));
        let sine = sqrt(max(1.0 - light.cos_outer * light.cos_outer, 0.0));
        if aside * light.cos_outer - along * sine > radius + 0.002 * (light.range + radius) { return vec2<bool>(false); }
    }
    // The least that a normal of the tile and a way from the lamp to it can have in common.
    let a = tile.normal_lo * lo;
    let b = tile.normal_lo * hi;
    let c = tile.normal_hi * lo;
    let d = tile.normal_hi * hi;
    let least = dot(min(min(a, b), min(c, d)), vec3<f32>(1.0));
    let far = length(max(abs(lo), abs(hi)));
    return vec2<bool>(leaf || least < 1.0e-3 * far, least < (TRIAL_TILE_AWAY + 1.0e-3) * far);
}

/// What a pixel needs to ask for a lamp.
struct Asking { position: vec3<f32>, normal: vec3<f32>, far_off: f32, across: f32, taps: ShadowTaps }

fn asking_at(position: vec3<f32>, normal: vec3<f32>, place: u32) -> Asking {
    return Asking(position, normal, shadow_level_of_detail(position), sun_pixel(position), lamp_places(place));
}

/// Whether the light of a lamp arrives at a pixel if nothing is in the way.
fn shines_on(i: u32, position: vec3<f32>, normal: vec3<f32>) -> bool {
    let from_light = position - lights[i].position;
    let range = lights[i].range;
    let d2 = dot(from_light, from_light);
    if d2 >= range * range { return false; }
    let along = from_light / sqrt(max(d2, 1.0e-12));
    return dot(normal, along) < TURNED_AWAY && (lights[i].kind != 1u || dot(lights[i].direction, along) > lights[i].cos_outer);
}

/// Whether nothing is in the way of a lamp that shines on a pixel.
fn comes_through(i: u32, from_here: Asking) -> bool {
    let from_light = from_here.position - lights[i].position;
    if TRIAL_SHORT_ASK != 0u {
        return lamp_read_short(first_local_view(i), lights[i].source_radius, from_here.position, from_light, from_here.normal,
            from_here.far_off, from_here.across, from_here.taps);
    }
    let now = from_light / max(length(from_light), 1.0e-6);
    return lamp_read(first_local_view(i), lights[i].source_radius, from_here.position, now, from_here.normal, from_here.far_off,
        from_here.across, from_here.taps);
}
/// What the others ask for a pixel that has left them a lamp. It knew already that the lamp shines there.
fn is_lit_there(i: u32, from_here: Asking) -> bool {
    return (TRIAL_SHORT_ASK != 0u || shines_on(i, from_here.position, from_here.normal)) && comes_through(i, from_here);
}

/// The pixel of a reader in the tile. There is one in every other 2 x 2 pixels.
fn reader_at(reader: u32) -> u32 {
    let cell = vec2<u32>((reader & 1u) * 2u + ((reader >> 1u) & 1u), reader >> 1u);
    let at = cell * 2u + (cell >> vec2<u32>(1u));
    return at.y * 8u + at.x;
}
/// The reader beside a pixel.
fn reader_of(index: u32) -> u32 {
    return (index >> 4u) * 2u + ((index & 7u) >> 2u);
}

// counted.wgsl: how much work the light of a pixel is, for `light_counts` in trial.rs. Goes in front of shadow_bits.wgsl or
// one_read.wgsl, which call `count_pixel` once they know a pixel. What lighting.wgsl reads of the shadow maps by itself is read
// here once more and thrown away, so a frame that counts takes longer than others.
/// For each `COUNTED_*` how many pixels had 0, 1, 2 and so on, and in the last place all with that many or more.
@group(0) @binding(14) var<storage, read_write> counted: array<atomic<u32>>;
const COUNTED_PLACES = 512u;
/// Lamps in the list of the pixel, lamps whose light arrives if nothing is in the way, reads of the shadow maps for the bits, the
/// same while lighting shades, and whether the pixel works in this frame, with `light_turns`.
const COUNTED_LISTED = 0u; const COUNTED_REACHING = 1u; const COUNTED_READS = 2u; const COUNTED_READS_LATER = 3u; const COUNTED_WORKING = 4u;
/// Whether the shadow on the other side of a leaf has three reads of its edge in place of sixteen, `leaf_light` there.
const TRIAL_LEAF_LIGHT = 0u;

/// How many lamps the list of the tile has that the pixel goes over, if it doesn't go over that of its froxel.
const NO_TILE = 0xffffffffu;
var<private> tile_listed: u32 = NO_TILE;

fn count_one(what: u32, many: u32) { atomicAdd(&counted[what * COUNTED_PLACES + min(many, COUNTED_PLACES - 1u)], 1u); }

/// Call it where all reads for the bits of the pixel are done.
fn count_pixel(pixel: vec2<u32>, position: vec3<f32>, normal: vec3<f32>) {
    count_one(COUNTED_WORKING, 1u);
    count_one(COUNTED_READS, shadow_reads);
    shadow_reads = 0u;
    let params = textureLoad(gb_params, pixel, 0);
    let leaf = (u32(params.a * 255.0 + 0.5) & 15u) == 5u && params.z > 0.0 && !is_left_out(LEFT_LAYERS);
    let noise = shadow_noise(pixel, 0u);
    let sun = environment.sun_direction;
    if leaf && (environment.flags & 4u) != 0u && any(environment.sun_color > vec3<f32>(0.0)) && dot(normal, sun) > 0.0
        && !is_left_out(LEFT_SUN_SHADOW) {
        if TRIAL_LEAF_LIGHT != 0u {
            _ = sun_taps(position, -normal, sun, environment.sun_cos_radius, leaf_places(noise));
        } else {
            _ = sun_shadow(position, -normal, sun, environment.sun_cos_radius, noise);
        }
    }
    var listed = 0u;
    var reaching = 0u;
    let words = select((froxel.light_count + 31u) / 32u, 0u, is_left_out(LEFT_LAMPS));
    let first = froxel_of(position) * 32u;
    for (var word = 0u; word < words; word++) {
        var here = light_masks[first + word];
        while here != 0u {
            let i = word * 32u + firstTrailingBit(here);
            here &= here - 1u;
            listed += 1u;
            let from_light = position - lights[i].position;
            let distance = max(length(from_light), 1.0e-6);
            let along = from_light / distance;
            if distance >= lights[i].range || (lights[i].kind == 1u && dot(lights[i].direction, along) <= lights[i].cos_outer) { continue; }
            let behind = dot(normal, along) > 0.0;
            if behind && !leaf { continue; }
            reaching += 1u;
            let slot = lamp_slots[i];
            if is_left_out(LEFT_LAMP_SHADOWS) || slot == LAMP_OPEN || (!behind && slot != LAMP_ALONE) { continue; }
            let radius = lights[i].source_radius;
            if behind && TRIAL_LEAF_LIGHT != 0u {
                _ = local_taps(first_local_view(i), radius, from_light, distance, along, -normal, shadow_level_of_detail(position),
                    sun_pixel(position), leaf_places(noise));
            } else {
                _ = local_shadow(i, lights[i].position, radius, position, select(normal, -normal, behind), noise);
            }
        }
    }
    count_one(COUNTED_LISTED, select(tile_listed, listed, tile_listed == NO_TILE));
    count_one(COUNTED_REACHING, reaching);
    count_one(COUNTED_READS_LATER, shadow_reads);
}

// exposure.wgsl: how bright the picture is, and an eye that gets used to it (plan section 7.6). cs_exposure counts the
// luminance of every few pixels in 64 bins of the logarithm. cs_exposure_adapt takes the mean of what is between the
// darkest and the brightest few percent, or more where that would burn out what a lamp lights in the dark, goes a part of the
// way there, and empties the bins. Put it after common.wgsl, state.wgsl and a `counts` that says which pixels are looked at.
struct Counted {
    now: Adapted,
    bins: array<atomic<u32>, 64>,
    sky: atomic<u32>,
}
@group(0) @binding(0) var<uniform> inputs: PostInputs;
@group(0) @binding(1) var<storage, read_write> counted: Counted;
@group(0) @binding(2) var color: texture_2d<f32>;

const BINS = 64u;
/// Of the bins, as powers of two of candela a square metre: 0.004 to 65,536.
const LOWEST = -8.0;
const HIGHEST = 16.0;
const A_BIN = (HIGHEST - LOWEST) / f32(BINS - 1u);
/// A pixel counts this much, shared by the two bins beside it, so that the mean doesn't go in steps.
const PARTS = 16.0;
/// What a surface of middle grey in the mean light comes out as.
const GREY = 0.18;
/// Stops from there up to the brightest that counts. More of them would come out white.
const HEADROOM = 3.0;
// Three stops over grey put a daylit cloud at 239 on the ACES curve.
// Leave more room above the last retained bin for silver edges and glints.
const TRIAL_DAYLIGHT_STOPS = 1.65;
const TRIAL_DAYLIGHT_LAND = 1.0;
const TRIAL_SHADE_STOPS = 1.2;
/// Below this mean, 4 cd/m² as in a dim room, a dark scene stays darker than grey, by this part of the stops it is below.
const DIM = 2.0;
const KEPT_DARK = 0.33;

var<workgroup> local_sky: atomic<u32>;
var<workgroup> local_bins: array<atomic<u32>, 64>;

@compute @workgroup_size(8, 8)
fn cs_exposure(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let pixel = id.xy * inputs.stride + inputs.stride / 2u;
    if all(pixel < textureDimensions(color)) && counts(pixel) {
        let light = luminance(textureLoad(color, pixel, 0).rgb);
        // Black says nothing about how bright the light is.
        if light > exp2(LOWEST) {
            // Bright foliage and sunlit rocks have depth. Only gaps to
            // the sky can call for extra exposure on the ground.
            if inputs.automatic == 2u && textureLoad(depth, (pixel * 2u + 1u) * textureDimensions(depth) / (2u * textureDimensions(color)), 0) == 0.0 {
                atomicAdd(&local_sky, u32(PARTS));
            }
            let at = clamp((log2(light) - LOWEST) / A_BIN, 0.0, f32(BINS - 1u));
            let bin = min(u32(at), BINS - 2u);
            let upper = u32((at - f32(bin)) * PARTS + 0.5);
            atomicAdd(&local_bins[bin], u32(PARTS) - upper);
            atomicAdd(&local_bins[bin + 1u], upper);
        }
    }
    workgroupBarrier();
    if index == 0u && atomicLoad(&local_sky) != 0u { atomicAdd(&counted.sky, atomicLoad(&local_sky)); }
    let found = atomicLoad(&local_bins[index]);
    if found > 0u { atomicAdd(&counted.bins[index], found); }
}

@compute @workgroup_size(1)
fn cs_exposure_adapt() {
    let sky = f32(atomicExchange(&counted.sky, 0u));
    var bins: array<f32, 64>;
    var total = 0.0;
    for (var i = 0u; i < BINS; i++) {
        bins[i] = f32(atomicExchange(&counted.bins[i], 0u));
        total += bins[i];
    }
    if inputs.automatic == 0u {
        // A light meter shows the mean luminance times 100 / 12.5 (ISO 2720), so eight times that of the image.
        let mean = inputs.ev100 - 3.0;
        counted.now = Adapted(GREY * exp2(inputs.bias - mean), mean, mean, 0.0);
        return;
    }
    var now = counted.now;
    if total > 0.0 {
        let daylight = inputs.automatic == 2u;
        // Very dark gaps between leaves carry little information about daylight.
        // Keep the bright end in the meter so small sun flecks can restrain it.
        let low = select(inputs.ignored, max(0.40, inputs.ignored), daylight);
        var before = 0.0;
        var sum = 0.0;
        var weights = 0.0;
        var brightest = LOWEST;
        var middle = 0.0;
        for (var i = 0u; i < BINS; i++) {
            let weight = max(min(before + bins[i], (1.0 - inputs.ignored) * total) - max(before, low * total), 0.0);
            sum += weight * (LOWEST + f32(i) * A_BIN);
            weights += weight;
            // Use the middle fifth as the subject. The top of the
            // histogram can be mostly sky in a backlit landscape.
            let part = max(min(before + bins[i], 0.60 * total) - max(before, 0.40 * total), 0.0);
            middle += part * (LOWEST + f32(i) * A_BIN);
            // The place within the bin where the brightest that counts lies. By whole bins the limit would jump by 0.38 stops, and
            // a sky that slowly gets brighter would dim the image each time.
            if weight > 0.0 {
                let within = ((1.0 - inputs.ignored) * total - before) / bins[i];
                brightest = LOWEST + (f32(i) - 0.5 + min(within, 1.0)) * A_BIN;
            }
            before += bins[i];
        }
        now.measured = sum / weights;
        var right = max(now.measured, brightest - select(HEADROOM, TRIAL_DAYLIGHT_STOPS, daylight));
        if daylight { right = max(right, inputs.ev100 - 3.0); }
        let rate = select(inputs.to_darker, inputs.to_brighter, right > now.mean);
        // A camera leaving a wood can lose its TAA history in one step.
        // Keep the eye's history across that cut and limit its speed even
        // in a long frame. A new view still starts at its measured value.
        let fresh = now.ground_gain == 0.0 || (inputs.cut != 0u && !daylight);
        let left = select(exp(-rate * inputs.seconds), 0.0, fresh);
        var next = mix(right, now.mean, left);
        if daylight && !fresh {
            let step = min(0.12, 3.0 * inputs.seconds);
            next = clamp(next, now.mean - step, now.mean + step);
        }
        now.mean = next;
        var gain = 1.0;
        if daylight && inputs.curve == 2u && TRIAL_DAYLIGHT_LAND > 0.0 {
            // A small opening or a single bright lamp must not change the
            // response. Count broad areas more than half a stop above grey,
            // with a soft bin boundary as the sun crosses the view.
            var bright = 0.0;
            for (var i = 0u; i < BINS; i++) {
                bright += bins[i] * saturate(LOWEST + f32(i) * A_BIN - right);
            }
            let contrast = right - middle / (0.20 * total);
            // Ignore pinholes. A broad sky leaves the landscape response intact.
            let opening = saturate((sky / total - 0.02) / 0.14);
            let stops = opening * smoothstep(0.11, 0.20, bright / total) * smoothstep(1.4, 2.2, contrast);
            let wanted_gain = exp2(stops * TRIAL_DAYLIGHT_LAND);
            gain = wanted_gain;
            if !fresh {
                // Smooth both directions. A long frame cannot open the
                // meter more than a tenth of a stop.
                let amount = 1.0 - exp(-min(inputs.seconds, 0.08) * 0.85);
                gain = mix(now.ground_gain, wanted_gain, amount);
            }
        }
        now.ground_gain = gain;
    }
    now.exposure = GREY * exp2(inputs.bias - now.mean - KEPT_DARK * max(DIM - now.mean, 0.0));
    // In daylight the same grey card should still look darker in shade.
    // Use the adapted value so the correction follows the eye through a cut.
    if inputs.automatic == 2u {
        let dark = 1.0 - smoothstep(8.0, 12.0, now.mean + 3.0);
        now.exposure *= exp2(-TRIAL_SHADE_STOPS * dark);
    }
    counted.now = now;
}

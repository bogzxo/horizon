// look_steps.wgsl: where a light lies in the table of a look. Its steps go by the logarithm, as the eye and the curves do. A little
// is added first, so that black is the first step and the darkest tones aren't stretched. With 48 steps the table is at most 0.7 of
// 255 off the curve of AgX, and 0.1 in the mean, by a calculation in Python. Goes in front of look.wgsl and seen.wgsl.
const LOOK_ADDED: f32 = 0.002;
/// Times white. Whatever is brighter counts as this.
const LOOK_MOST: f32 = 256.0;

/// From 0 to 1 along each side of the table.
fn look_place(light: vec3<f32>) -> vec3<f32> {
    let all = log2((LOOK_MOST + LOOK_ADDED) / LOOK_ADDED);
    return clamp(log2(light / LOOK_ADDED + 1.0) / all, vec3<f32>(0.0), vec3<f32>(1.0));
}
fn look_light(place: vec3<f32>) -> vec3<f32> {
    let all = log2((LOOK_MOST + LOOK_ADDED) / LOOK_ADDED);
    return (exp2(place * all) - 1.0) * LOOK_ADDED;
}

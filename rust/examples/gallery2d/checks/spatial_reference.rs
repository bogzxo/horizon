//! Independent scalar translation of Horizon/Rendering/Scaling/SpatialReference.cs.
//! AMD FidelityFX FSR1 (MIT), Qualcomm GSR1 (BSD-3-Clause). See THIRD-PARTY-NOTICES.md.
//! Keep this independent of renderer constants, samplers and shaders.
use crate::cas_reference::Plane;
use horizon::glam::{Vec2, Vec3, Vec4, vec2};

// Gather order b,c,i,j,f,e,k,l,h,g,o,n in the reference's 4x4 footprint.
const OFF: [(i32, i32); 12] = [
    (0, -1),
    (1, -1),
    (-1, 1),
    (0, 1),
    (0, 0),
    (-1, 0),
    (1, 1),
    (2, 1),
    (2, 0),
    (1, 0),
    (1, 2),
    (0, 2),
];

fn read(src: &Plane, x: i32, y: i32) -> Vec4 {
    Vec4::from_array(src.pixel(
        x.clamp(0, src.width as i32 - 1) as usize,
        y.clamp(0, src.height as i32 - 1) as usize,
    ))
}
fn footprint(src: &Plane, base: Vec2) -> [Vec3; 12] {
    OFF.map(|(dx, dy)| read(src, base.x as i32 + dx, base.y as i32 + dy).truncate())
}
fn sample(src: &Plane, pos: Vec2) -> Vec4 {
    let base = pos.floor();
    let t = pos - base;
    let (x, y) = (base.x as i32, base.y as i32);
    let row = |j| read(src, x, j).lerp(read(src, x + 1, j), t.x);
    row(y).lerp(row(y + 1), t.y)
}
fn knob(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0., 1.)
    } else {
        0.
    }
}
fn low_rcp(a: f32) -> f32 {
    f32::from_bits(0x7ef07ebb_u32.wrapping_sub(a.to_bits()))
}

fn easu(src: &Plane, pos: Vec2) -> Vec3 {
    let base = pos.floor();
    let t = pos - base;
    let taps = footprint(src, base);
    let [b, c, i, j, f, e, k, l, h, g, o, n] = taps.map(|v| v.z * 0.5 + (v.x * 0.5 + v.y));
    let mut dir = Vec2::ZERO;
    let mut len = 0.0;
    for (w, [a, b, c, d, e]) in [
        ((1. - t.x) * (1. - t.y), [b, e, f, g, j]),
        (t.x * (1. - t.y), [c, f, g, h, k]),
        ((1. - t.x) * t.y, [f, i, j, k, n]),
        (t.x * t.y, [g, j, k, l, o]),
    ] {
        for (axis, (left, right)) in [(b, d), (a, e)].into_iter().enumerate() {
            let diff = right - left;
            dir[axis] += diff * w;
            let edge =
                (diff.abs() * low_rcp((right - c).abs().max((c - left).abs()))).clamp(0., 1.);
            len += edge * edge * w;
        }
    }
    let norm = dir.length_squared();
    if norm < 1. / 32768. {
        dir.x = 1.;
    } else {
        dir *= f32::from_bits(0x5f347d74 - (norm.to_bits() >> 1));
    }
    len *= 0.5;
    len *= len;
    let stretch = dir.length_squared() * low_rcp(dir.abs().max_element());
    let axes = vec2(1. + (stretch - 1.) * len, 1. - 0.5 * len);
    let lob = 0.5 + (0.25 - 0.04 - 0.5) * len;
    let mut sum = Vec3::ZERO;
    let mut total = 0.;
    for ((x, y), color) in OFF.into_iter().zip(taps) {
        let delta = vec2(x as f32, y as f32) - t;
        let v = vec2(delta.dot(dir), delta.y * dir.x - delta.x * dir.y) * axes;
        let d2 = v.length_squared().min(low_rcp(lob));
        let wb = 0.4 * d2 - 1.;
        let wa = lob * d2 - 1.;
        let w = (25. / 16. * (wb * wb) - 9. / 16.) * (wa * wa);
        sum += color * w;
        total += w;
    }
    let core = [taps[4], taps[9], taps[3], taps[6]];
    (sum * total.recip()).clamp(
        core.into_iter().reduce(Vec3::min).unwrap(),
        core.into_iter().reduce(Vec3::max).unwrap(),
    )
}

pub(super) fn fsr1(src: &Plane, width: usize, height: usize, sharp: f32) -> Plane {
    let input = vec2(src.width as f32, src.height as f32);
    let output = vec2(width as f32, height as f32);
    let ratio = input * output.recip();
    let enlarged = Plane::from_fn(width, height, |x, y| {
        let index = vec2(x as f32, y as f32);
        let alpha = sample(src, (index + 0.5) / output * input - 0.5).w;
        easu(src, index * ratio + (0.5 * ratio - 0.5))
            .extend(alpha)
            .to_array()
    });
    let amount = 2f32.powf(-2. * (1. - knob(sharp)));
    Plane::from_fn(width, height, |x, y| {
        let (x, y) = (x as i32, y as i32);
        let center = read(&enlarged, x, y);
        let e = center.truncate();
        let [b, d, f, h] = [(0, -1), (-1, 0), (1, 0), (0, 1)]
            .map(|(i, j)| read(&enlarged, x + i, y + j).truncate());
        let mn = b.min(d).min(f).min(h);
        let mx = b.max(d).max(f).max(h);
        let hit_min = mn.min(e) * (mx * 4.).max(Vec3::splat(1e-6)).recip();
        let hit_max = (Vec3::ONE - mx.max(e)) * (mn * 4. - 4.).min(Vec3::splat(-1e-6)).recip();
        let lobe = (-hit_min).max(hit_max).max_element().clamp(-0.1875, 0.) * amount;
        let a = 4. * lobe + 1.;
        let v = f32::from_bits(0x7ef19fff_u32.wrapping_sub(a.to_bits()));
        let inv = v * (-v * a + 2.);
        ((lobe * b + lobe * d + lobe * h + lobe * f + e) * inv)
            .extend(center.w)
            .to_array()
    })
}

pub(super) fn gsr1(src: &Plane, width: usize, height: usize, sharp: f32) -> Plane {
    let input = vec2(src.width as f32, src.height as f32);
    let output = vec2(width as f32, height as f32);
    Plane::from_fn(width, height, |x, y| {
        let texel = (vec2(x as f32, y as f32) + 0.5) / output * input;
        let pix = sample(src, texel - 0.5);
        let coord = texel + vec2(-0.5, 0.5);
        let t = coord - coord.floor();
        let taps = footprint(src, coord.floor() - Vec2::Y).map(|v| v.y);
        let (f, j) = (taps[4], taps[3]);
        if (f - j).abs() + (pix.y - j).abs() + (pix.y - f).abs() <= 8. / 255. {
            return pix.to_array();
        }
        let mean = (j + f + taps[6] + taps[9]) * 0.25;
        let values = taps.map(|v| v - mean);
        let abs = |indices: [usize; 4]| indices.map(|i| values[i].abs()).into_iter().sum::<f32>();
        let std =
            2.181818 / (abs([2, 3, 4, 5]) + abs([6, 7, 8, 9]) + abs([0, 1, 10, 11])).max(1e-6);
        let mut weighted = 0.;
        let mut total = 0.;
        for i in [0, 1, 10, 11, 2, 3, 4, 5, 6, 7, 8, 9] {
            let delta = t - vec2(OFF[i].0 as f32, OFF[i].1 as f32);
            let x = delta.length_squared() * 0.55 + (values[i].abs() * std).clamp(0., 1.);
            let a = x - 4.;
            let w = (x * a - a) * (a * a);
            weighted += w * values[i];
            total += w;
        }
        let core = [values[3], values[4], values[6], values[9]];
        let y = ((1. + knob(sharp)) * (weighted / total)).clamp(
            core.into_iter().reduce(f32::min).unwrap(),
            core.into_iter().reduce(f32::max).unwrap(),
        );
        let correction = (y - (pix.y - mean)).clamp(-23. / 255., 23. / 255.);
        (pix.truncate() + correction)
            .clamp(Vec3::ZERO, Vec3::ONE)
            .extend(pix.w)
            .to_array()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cas_reference::bilinear;

    #[test]
    fn alpha_is_bilinear_through_both_filters() {
        let src = Plane::from_fn(5, 3, |x, y| [0.25, 0.5, 0.75, (x + y * 5) as f32 / 14.]);
        let linear = bilinear(&src, 9, 5);
        for image in [gsr1(&src, 9, 5, 0.), fsr1(&src, 9, 5, 1.)] {
            for (i, (&got, &expected)) in image.rgba.iter().zip(&linear.rgba).enumerate() {
                // RCAS uses the reference's approximate reciprocal on flat RGB too.
                assert!((got - expected).abs() < if i % 4 == 3 { 1e-6 } else { 1. / 255. });
            }
        }
    }

    #[test]
    fn edge_correction_is_bounded_and_changes_the_picture() {
        let src = Plane::from_fn(18, 9, |x, y| {
            let v = if x * 2 + y < 18 { 0.18 } else { 0.84 };
            [v, v, v, 1.]
        });
        let linear = bilinear(&src, 40, 20);
        for sharp in [0., 1.] {
            let image = gsr1(&src, 40, 20, sharp);
            let peak = image
                .rgba
                .iter()
                .zip(&linear.rgba)
                .map(|(a, b)| (a - b).abs())
                .fold(0f32, f32::max);
            assert!(peak > 0.01 && peak <= 23. / 255. + 1e-6);
        }
    }

    #[test]
    fn one_texel_clamps_all_gathers_and_nonfinite_knobs() {
        let src = Plane::from_fn(1, 1, |_, _| [0., 0., 0., 0.5]);
        for scale in [gsr1, fsr1] {
            let image = scale(&src, 2, 2, f32::NAN);
            assert_eq!(image.rgba, [0., 0., 0., 0.5].repeat(4));
        }
    }
}

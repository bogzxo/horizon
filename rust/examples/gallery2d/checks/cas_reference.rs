//! A CPU reference for the engine's CAS upscaler, written from the C# `cas.slang` and
//! `CasConstants`/`FrameScaler.Passes.cs`, not from the Rust shader or `frame_scaler.rs`.
//!
//! It exists so a check can hold a captured frame to an expected value that does not come from the
//! thing under test, or from the frame itself. Nothing here touches the GPU, the file system or the
//! clock, so it runs the same native and on `wasm32-unknown-unknown`.
//!
//! Conventions, all the same as `cas.slang`:
//! * Output pixel `ip` (an integer, not its centre) reads the source at `ip * scale + offset`, with
//!   `scale = scene / output` and `offset = 0.5 * scale - 0.5`. `floor` is the 4x4 neighbourhood's
//!   `f` texel and the fraction is the filter phase.
//! * Texels are fetched with `Load`: the coordinate clamps to the scene, no filtering.
//! * Every colour is squared on load (gamma 2.0 into linear) and the result is square-rooted on the
//!   way out, so the filter weights blend in the squared space. A mean in encoded values therefore
//!   rises when a pattern is sharpened: the squared (linear) mean is what CAS keeps, see
//!   [`mean_square`].
//! * Only green drives the weights; red and blue use green's. Alpha is the source sampled
//!   bilinearly at the output pixel's centre.
//! * `Math::Header` uses ffx_a.h's bit-trick `APrxLoRcpF1`, `APrxMedRcpF1` and `APrxLoSqrtF1` as the
//!   shader does, so it is the value to compare a GPU frame with; `Math::Exact` uses `1/x` and
//!   `sqrt` and is the value the header approximates. They differ by well under a level of 255 on
//!   typical content, more on a one-pixel alternating pattern, see the tests.
//! * One guard is not in the header: `max(mx, 1e-6)` ahead of the reciprocal of the soft maximum,
//!   because a pure-black neighbourhood divides by zero.
//!
//! The 40 percent case, where the output is more than four times the scene's area, is
//! [`cas_prepass`]: a bilinear stretch to [`reach`] and then CAS from that, the same two draws
//! `FrameScaler` makes.

/// A float picture, four channels per pixel in `0..=1`, row major, top row first.
#[derive(Clone, Debug, PartialEq)]
pub struct Plane {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<f32>,
}

impl Plane {
    pub fn from_fn(
        width: usize,
        height: usize,
        mut f: impl FnMut(usize, usize) -> [f32; 4],
    ) -> Self {
        let mut rgba = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                rgba.extend_from_slice(&f(x, y));
            }
        }
        Self {
            width,
            height,
            rgba,
        }
    }

    /// An 8 bit unorm picture, as a render target or a capture holds it.
    pub fn from_rgba8(width: usize, height: usize, bytes: &[u8]) -> Self {
        assert_eq!(bytes.len(), width * height * 4, "rgba8 length");
        Self {
            width,
            height,
            rgba: bytes.iter().map(|&b| b as f32 / 255.0).collect(),
        }
    }

    /// Rounded to nearest, the way an 8 bit unorm target stores a value.
    pub fn to_rgba8(&self) -> Vec<u8> {
        self.rgba
            .iter()
            .map(|&v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
            .collect()
    }

    pub fn pixel(&self, x: usize, y: usize) -> [f32; 4] {
        let i = (y * self.width + x) * 4;
        [
            self.rgba[i],
            self.rgba[i + 1],
            self.rgba[i + 2],
            self.rgba[i + 3],
        ]
    }

    /// A texel by signed coordinate, clamped to the picture.
    fn load(&self, x: i64, y: i64) -> [f32; 4] {
        let x = x.clamp(0, self.width as i64 - 1) as usize;
        let y = y.clamp(0, self.height as i64 - 1) as usize;
        self.pixel(x, y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Math {
    /// ffx_a.h's bit-trick approximations, what the shader runs.
    Header,
    /// `1 / x` and `sqrt`, what they approximate.
    Exact,
}

/// The largest area ratio the single CAS pass takes, `CasConstants.AreaLimit`.
pub const AREA_LIMIT: f32 = 4.0;

/// `CasConstants.SupportsScaling`, the same float expression, a multiply by the reciprocal.
pub fn supports_scaling(out_w: usize, out_h: usize, in_w: usize, in_h: usize) -> bool {
    if out_w == 0 || out_h == 0 || in_w == 0 || in_h == 0 {
        return false;
    }
    let (ow, oh, iw, ih) = (out_w as f32, out_h as f32, in_w as f32, in_h as f32);
    ow * oh * (1.0 / (iw * ih)) <= AREA_LIMIT
}

/// The size the prepass stretches to: at least the scene, at least half the output rounded up, never
/// more than the output. `CasConstants.CasReach`.
pub fn reach(out_w: usize, out_h: usize, scene_w: usize, scene_h: usize) -> [usize; 2] {
    let axis = |out: usize, scene: usize| scene.max(out / 2 + (out & 1)).min(out.max(1)).max(1);
    [axis(out_w, scene_w), axis(out_h, scene_h)]
}

/// Hardware bilinear with clamp to edge, texel centres at `+0.5`: what `draw_linear` and the sampler
/// in the alpha lookup do. The GPU quantises its weights to a few fractional bits, so a captured
/// frame can differ from this by a fraction of a level; compare with that in mind.
pub fn bilinear(src: &Plane, out_w: usize, out_h: usize) -> Plane {
    let sx = src.width as f32 / out_w as f32;
    let sy = src.height as f32 / out_h as f32;
    Plane::from_fn(out_w, out_h, |x, y| {
        let u = (x as f32 + 0.5) * sx - 0.5;
        let v = (y as f32 + 0.5) * sy - 0.5;
        let (fu, fv) = (u.floor(), v.floor());
        let (a, b) = (u - fu, v - fv);
        let (x0, y0) = (fu as i64, fv as i64);
        let (p00, p10, p01, p11) = (
            src.load(x0, y0),
            src.load(x0 + 1, y0),
            src.load(x0, y0 + 1),
            src.load(x0 + 1, y0 + 1),
        );
        let mut out = [0.0; 4];
        for c in 0..4 {
            let top = p00[c] + (p10[c] - p00[c]) * a;
            let bottom = p01[c] + (p11[c] - p01[c]) * a;
            out[c] = top + (bottom - top) * b;
        }
        out
    })
}

fn sat(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

fn min3(a: f32, b: f32, c: f32) -> f32 {
    a.min(b.min(c))
}

fn max3(a: f32, b: f32, c: f32) -> f32 {
    a.max(b.max(c))
}

struct Ops(Math);

impl Ops {
    fn lo_rcp(&self, a: f32) -> f32 {
        match self.0 {
            Math::Header => f32::from_bits(0x7ef0_7ebb_u32.wrapping_sub(a.to_bits())),
            Math::Exact => 1.0 / a,
        }
    }

    fn med_rcp(&self, a: f32) -> f32 {
        match self.0 {
            Math::Header => {
                let b = f32::from_bits(0x7ef1_9fff_u32.wrapping_sub(a.to_bits()));
                b * (-b * a + 2.0)
            }
            Math::Exact => 1.0 / a,
        }
    }

    fn lo_sqrt(&self, a: f32) -> f32 {
        match self.0 {
            Math::Header => f32::from_bits((a.to_bits() >> 1).wrapping_add(0x1fbc_4639)),
            Math::Exact => a.sqrt(),
        }
    }
}

/// One CAS pass, `CasFilter` and `fsMain` from `cas.slang`, from `src` to `out_w` by `out_h`. The
/// caller checks [`supports_scaling`]; past the limit the footprint covers too little of the
/// source and the result is not what the engine draws.
pub fn cas(src: &Plane, out_w: usize, out_h: usize, sharpness: f32, math: Math) -> Plane {
    let ops = Ops(math);
    let t = if sharpness.is_nan() {
        0.0
    } else {
        sharpness.clamp(0.0, 1.0)
    };
    let peak = -(1.0 / (8.0 + (5.0 - 8.0) * t));
    let scale = [
        src.width as f32 / out_w as f32,
        src.height as f32 / out_h as f32,
    ];
    let offset = [0.5 * scale[0] - 0.5, 0.5 * scale[1] - 0.5];
    let alpha = bilinear(src, out_w, out_h);
    let load = |x: i64, y: i64| {
        let c = src.load(x, y);
        [c[0] * c[0], c[1] * c[1], c[2] * c[2]]
    };

    Plane::from_fn(out_w, out_h, |ox, oy| {
        let px = ox as f32 * scale[0] + offset[0];
        let py = oy as f32 * scale[1] + offset[1];
        let (fx, fy) = (px.floor(), py.floor());
        let (ppx, ppy) = (px - fx, py - fy);
        let (sx, sy) = (fx as i64, fy as i64);

        // a b c d / e f g h / i j k l / m n o p, only the twelve the filter reads
        let b = load(sx, sy - 1);
        let e = load(sx - 1, sy);
        let f = load(sx, sy);
        let c = load(sx + 1, sy - 1);
        let g = load(sx + 1, sy);
        let h = load(sx + 2, sy);
        let i = load(sx - 1, sy + 1);
        let j = load(sx, sy + 1);
        let n = load(sx, sy + 2);
        let k = load(sx + 1, sy + 1);
        let l = load(sx + 2, sy + 1);
        let o = load(sx + 1, sy + 2);

        let cross = |a: [f32; 3], bb: [f32; 3], cc: [f32; 3], d: [f32; 3], ee: [f32; 3]| {
            (
                min3(min3(a[1], bb[1], cc[1]), d[1], ee[1]),
                max3(max3(a[1], bb[1], cc[1]), d[1], ee[1]),
            )
        };
        let (mnf, mxf) = cross(b, e, f, g, j);
        let (mng, mxg) = cross(c, f, g, h, k);
        let (mnj, mxj) = cross(f, i, j, k, n);
        let (mnk, mxk) = cross(g, j, k, l, o);

        let amp = |mn: f32, mx: f32| ops.lo_sqrt(sat(mn.min(1.0 - mx) * ops.lo_rcp(mx.max(1e-6))));
        let wf = amp(mnf, mxf) * peak;
        let wg = amp(mng, mxg) * peak;
        let wj = amp(mnj, mxj) * peak;
        let wk = amp(mnk, mxk) * peak;

        let thin_b = 1.0 / 32.0;
        let s = (1.0 - ppx) * (1.0 - ppy) * ops.lo_rcp(thin_b + (mxf - mnf));
        let tt = ppx * (1.0 - ppy) * ops.lo_rcp(thin_b + (mxg - mng));
        let u = (1.0 - ppx) * ppy * ops.lo_rcp(thin_b + (mxj - mnj));
        let v = ppx * ppy * ops.lo_rcp(thin_b + (mxk - mnk));

        let qbe = wf * s;
        let qch = wg * tt;
        let qf = wg * tt + wj * u + s;
        let qg = wf * s + wk * v + tt;
        let qj = wf * s + wk * v + u;
        let qk = wg * tt + wj * u + v;
        let qin = wj * u;
        let qlo = wk * v;
        let rcp = ops.med_rcp(2.0 * qbe + 2.0 * qch + 2.0 * qin + 2.0 * qlo + qf + qg + qj + qk);

        let mut out = [0.0; 4];
        for ch in 0..3 {
            let pix = (b[ch] * qbe
                + e[ch] * qbe
                + c[ch] * qch
                + h[ch] * qch
                + i[ch] * qin
                + n[ch] * qin
                + l[ch] * qlo
                + o[ch] * qlo
                + f[ch] * qf
                + g[ch] * qg
                + j[ch] * qj
                + k[ch] * qk)
                * rcp;
            out[ch] = sat(pix).sqrt();
        }
        out[3] = alpha.pixel(ox, oy)[3];
        out
    })
}

/// What `FrameScaler` draws for CAS at any size: the single pass when [`supports_scaling`], else a
/// bilinear stretch to [`reach`] and CAS from that.
pub fn cas_prepass(src: &Plane, out_w: usize, out_h: usize, sharpness: f32, math: Math) -> Plane {
    if supports_scaling(out_w, out_h, src.width, src.height) {
        return cas(src, out_w, out_h, sharpness, math);
    }
    let [w, h] = reach(out_w, out_h, src.width, src.height);
    cas(&bilinear(src, w, h), out_w, out_h, sharpness, math)
}

/// The mean of a channel over a region given as fractions `[x0, x1, y0, y1]` of the picture, with
/// the integer bounds `w * f` truncated, the way `measure()` in the gallery cuts its region.
pub fn mean_channel(p: &Plane, region: [f32; 4], channel: usize) -> f32 {
    let (x0, x1) = (
        (p.width as f32 * region[0]) as usize,
        (p.width as f32 * region[1]) as usize,
    );
    let (y0, y1) = (
        (p.height as f32 * region[2]) as usize,
        (p.height as f32 * region[3]) as usize,
    );
    let mut sum = 0.0f64;
    let mut count = 0.0f64;
    for y in y0..y1 {
        for x in x0..x1 {
            sum += p.pixel(x, y)[channel] as f64;
            count += 1.0;
        }
    }
    (sum / count) as f32
}

/// The mean of a channel's square over the same region. This is the quantity CAS keeps: its weights
/// sum to one in the squared space, so a pattern's squared mean stays put while its encoded mean
/// moves toward `sqrt(mean_square)`, the ceiling for any sharpening of it.
pub fn mean_square(p: &Plane, region: [f32; 4], channel: usize) -> f32 {
    let squared = Plane {
        width: p.width,
        height: p.height,
        rgba: p.rgba.iter().map(|v| v * v).collect(),
    };
    mean_channel(&squared, region, channel)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOW: f32 = 38.0 / 255.0;
    const HIGH: f32 = 217.0 / 255.0;

    /// The gallery's render scale fixture at 50 percent, one scene pixel wide: `0.15` grey under
    /// `0.85` bars two physical pixels wide every four, which is one scene pixel on and one off.
    fn nyquist(width: usize, height: usize) -> Plane {
        Plane::from_fn(width, height, |x, _| {
            let v = if x % 2 == 0 { HIGH } else { LOW };
            [v, v, v, 1.0]
        })
    }

    /// The same bars `period` scene pixels from edge to edge.
    fn bars(width: usize, height: usize, period: usize) -> Plane {
        Plane::from_fn(width, height, |x, _| {
            let v = if (x / (period / 2)) % 2 == 0 {
                HIGH
            } else {
                LOW
            };
            [v, v, v, 1.0]
        })
    }

    const MIDDLE: [f32; 4] = [0.25, 0.75, 1.0 / 3.0, 2.0 / 3.0];

    fn level(p: &Plane) -> f32 {
        mean_channel(p, MIDDLE, 0) * 255.0
    }

    /// Expected values below are from an offline model of `cas.slang` (Python, the same bit tricks
    /// and a true `sqrt` at the end), not from the output of this code: header maths 149.97 at
    /// sharpness 0 and 149.16 at 1, exact maths 150.10 and 149.30, against a native 127.5.
    #[test]
    fn half_scale_one_pixel_bars_brighten_by_the_squared_space_blend() {
        let src = nyquist(192, 96);
        for (sharp, math, want) in [
            (0.0, Math::Header, 149.97),
            (1.0, Math::Header, 149.16),
            (0.0, Math::Exact, 150.10),
            (1.0, Math::Exact, 149.30),
        ] {
            let out = cas(&src, 384, 192, sharp, math);
            let got = level(&out);
            assert!(
                (got - want).abs() < 0.05,
                "sharpness {sharp} {math:?}: mean {got} want {want}"
            );
        }
    }

    #[test]
    fn half_scale_one_pixel_bars_have_two_levels() {
        let out = cas(&nyquist(192, 96), 384, 192, 0.0, Math::Header);
        let row: Vec<f32> = (96..288).map(|x| out.pixel(x, 96)[0] * 255.0).collect();
        let (lo, hi) = row
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), &v| (l.min(v), h.max(v)));
        assert!(
            (lo - 108.1).abs() < 0.1 && (hi - 191.9).abs() < 0.1,
            "{lo} {hi}"
        );
    }

    /// CAS keeps the squared mean: 0.3732 in, 0.3729 out (header maths), so the only brightening
    /// there can be is the encoded mean of a two-level pattern moving toward its ceiling.
    #[test]
    fn the_squared_mean_is_kept_and_the_encoded_mean_stays_under_its_ceiling() {
        let src = nyquist(192, 96);
        let out = cas(&src, 384, 192, 0.0, Math::Header);
        let before = mean_square(&src, MIDDLE, 0);
        let after = mean_square(&out, MIDDLE, 0);
        assert!(
            (after - before).abs() < 0.002,
            "squared mean {before} -> {after}"
        );
        let ceiling = before.sqrt() * 255.0;
        let got = level(&out);
        assert!(
            got > 127.5 && got < ceiling,
            "{got} not within (127.5, {ceiling})"
        );
    }

    /// Wider bars leave the pattern away from the limit CAS can see: period 4 scene pixels, +5.4%
    /// from the same model, which is why a fixture of that width sits inside 15 percent.
    #[test]
    fn wider_bars_move_the_mean_less() {
        for (period, want) in [(4, 1.054), (8, 1.041), (16, 1.020)] {
            let out = cas(&bars(384, 96, period), 768, 192, 0.0, Math::Header);
            let ratio = level(&out) / 127.5;
            assert!(
                (ratio - want).abs() < 0.003,
                "period {period}: {ratio} want {want}"
            );
        }
    }

    #[test]
    fn a_flat_picture_is_returned_unchanged() {
        let src = Plane::from_fn(32, 24, |_, _| [0.3, 0.3, 0.3, 1.0]);
        let out = cas(&src, 64, 48, 0.5, Math::Exact);
        for px in out.rgba.chunks(4) {
            assert!(px[..3].iter().all(|v| (v - 0.3).abs() < 1e-5), "{px:?}");
        }
    }

    #[test]
    fn bilinear_and_nearest_style_stretches_keep_the_encoded_mean() {
        let out = bilinear(&nyquist(192, 96), 384, 192);
        assert!((level(&out) - 127.5).abs() < 0.5);
    }

    #[test]
    fn forty_percent_takes_the_prepass() {
        // 768x432 into 1920x1080: ratio 6.25, past the limit; reach is half the output.
        assert!(!supports_scaling(1920, 1080, 768, 432));
        assert_eq!(reach(1920, 1080, 768, 432), [960, 540]);
        // exactly 50 percent is the limit and takes the single pass
        assert!(supports_scaling(1920, 1080, 960, 540));
        assert_eq!(reach(1920, 1080, 960, 540), [960, 540]);
        // an odd output rounds the half up and never exceeds the output
        assert_eq!(reach(7, 5, 1, 1), [4, 3]);
        assert_eq!(reach(1, 1, 8, 8), [1, 1]);
    }

    #[test]
    fn the_prepass_is_a_bilinear_stretch_then_cas() {
        let src = bars(80, 40, 4);
        let by_hand = cas(&bilinear(&src, 100, 50), 200, 100, 0.0, Math::Header);
        // 80x40 -> 200x100 is area ratio 6.25
        assert_eq!(cas_prepass(&src, 200, 100, 0.0, Math::Header), by_hand);
        // within the limit it is the single pass
        let direct = cas(&src, 160, 80, 0.0, Math::Header);
        assert_eq!(cas_prepass(&src, 160, 80, 0.0, Math::Header), direct);
    }

    #[test]
    fn rgba8_round_trips() {
        let bytes: Vec<u8> = (0..4 * 4 * 4).map(|i| (i * 4) as u8).collect();
        assert_eq!(Plane::from_rgba8(4, 4, &bytes).to_rgba8(), bytes);
    }
}

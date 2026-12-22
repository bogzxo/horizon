//! The curves that bring a picture brighter than the display down to it, shared by everything that
//! has one: the lit pass of `horizon-lighting` and the exposure effect of the 2D pipeline.
//!
//! The 2D pipeline works on display referred colours, so a curve takes the colour to linear light,
//! maps it and takes it back. [`ToneMap::None`] is no curve at all: whoever draws keeps the
//! shoulder it always had.

use glam::{Mat3, Vec3};

/// Which curve maps bright colours into what the display can show.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[repr(u8)]
pub enum ToneMap {
    /// Colours stay as they are up to the shoulder of the pass that draws them.
    #[default]
    None = 0,
    /// Extended Reinhard with a white point of 4: soft, never quite reaches white.
    Reinhard = 1,
    /// The fitted ACES film curve: contrast in the middle, highlights that go to white.
    Aces = 2,
    /// The AgX base curve: gentle highlights that lose colour as film does.
    Agx = 3,
}

impl ToneMap {
    pub const ALL: [Self; 4] = [Self::None, Self::Reinhard, Self::Aces, Self::Agx];

    /// The name scenes and scripts write.
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Reinhard => "reinhard",
            Self::Aces => "aces",
            Self::Agx => "agx",
        }
    }

    /// The curve of a name, in any case. `None` for a name there is no curve of.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.name().eq_ignore_ascii_case(name.trim()))
    }

    /// The same maths as `tone_map` of [`TONE_MAP_WGSL`], for tests and for tools without a GPU.
    pub fn apply(self, color: Vec3) -> Vec3 {
        let light = color.max(Vec3::ZERO).powf(2.2);
        let mapped = match self {
            Self::None => return color,
            Self::Reinhard => light * (Vec3::ONE + light / 16.0) / (Vec3::ONE + light),
            Self::Aces => {
                (light * (light * 2.51 + 0.03)) / (light * (light * 2.43 + 0.59) + 0.14)
            }
            Self::Agx => {
                let logs = (AGX_IN * light)
                    .max(Vec3::splat(1e-10))
                    .to_array()
                    .map(|v| ((v.log2() + 12.47393) / 16.5).clamp(0.0, 1.0));
                let x = Vec3::from_array(logs);
                let (x2, x4) = (x * x, x * x * x * x);
                let curve = x4 * x2 * 15.5 - x4 * x * 40.14 + x4 * 31.96 - x2 * x * 6.868
                    + x2 * 0.4298
                    + x * 0.1191
                    - 0.00232;
                // The curve already ends in display values.
                return (AGX_OUT * curve).clamp(Vec3::ZERO, Vec3::ONE);
            }
        };
        mapped.clamp(Vec3::ZERO, Vec3::ONE).powf(1.0 / 2.2)
    }
}

const AGX_IN: Mat3 = Mat3::from_cols_array(&[
    0.842479, 0.0423283, 0.0423757, 0.0784336, 0.878469, 0.0784336, 0.0792237, 0.0791661, 0.879143,
]);
const AGX_OUT: Mat3 = Mat3::from_cols_array(&[
    1.19688, -0.0528969, -0.0529716, -0.0980209, 1.1519, -0.0980435, -0.0990298, -0.0989612,
    1.15107,
]);

/// `fn tone_map(color: vec3<f32>, kind: u32) -> vec3<f32>`, with `kind` the number of a
/// [`ToneMap`]. Prepend it to a shader that maps colours.
pub const TONE_MAP_WGSL: &str = r#"
fn tone_map(color: vec3<f32>, kind: u32) -> vec3<f32> {
    if (kind == 0u) { return color; }
    let light = pow(max(color, vec3<f32>(0.0)), vec3<f32>(2.2));
    var mapped = light;
    if (kind == 1u) {
        mapped = light * (1.0 + light / 16.0) / (1.0 + light);
    } else if (kind == 2u) {
        mapped = (light * (light * 2.51 + 0.03)) / (light * (light * 2.43 + 0.59) + 0.14);
    } else {
        let to_agx = mat3x3<f32>(
            vec3<f32>(0.842479, 0.0423283, 0.0423757),
            vec3<f32>(0.0784336, 0.878469, 0.0784336),
            vec3<f32>(0.0792237, 0.0791661, 0.879143),
        );
        let from_agx = mat3x3<f32>(
            vec3<f32>(1.19688, -0.0528969, -0.0529716),
            vec3<f32>(-0.0980209, 1.1519, -0.0980435),
            vec3<f32>(-0.0990298, -0.0989612, 1.15107),
        );
        let logs = log2(max(to_agx * light, vec3<f32>(1e-10)));
        let x = clamp((logs + 12.47393) / 16.5, vec3<f32>(0.0), vec3<f32>(1.0));
        let x2 = x * x;
        let x4 = x2 * x2;
        let curve = 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x
            + 0.4298 * x2 + 0.1191 * x - 0.00232;
        // The curve already ends in display values.
        return clamp(from_agx * curve, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return pow(clamp(mapped, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_rise_stay_in_range_and_keep_black() {
        for kind in [ToneMap::Reinhard, ToneMap::Aces, ToneMap::Agx] {
            assert!(kind.apply(Vec3::ZERO).max_element() < 0.02, "{kind:?}");
            let mut last = -1.0;
            for step in 0..=80 {
                let mapped = kind.apply(Vec3::splat(step as f32 * 0.05)).x;
                assert!((0.0..=1.0).contains(&mapped), "{kind:?} {mapped}");
                assert!(mapped >= last - 2e-3, "{kind:?} falls at {step}");
                last = mapped;
            }
            assert!(last > 0.85, "{kind:?} is dark at the top: {last}");
        }
        assert_eq!(ToneMap::None.apply(Vec3::splat(3.0)), Vec3::splat(3.0));
    }

    #[test]
    fn names_round_trip() {
        for kind in ToneMap::ALL {
            assert_eq!(ToneMap::parse(&kind.name().to_uppercase()), Some(kind));
        }
        assert_eq!(ToneMap::parse("filmic"), None);
    }
}

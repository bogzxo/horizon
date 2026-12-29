//! What the shaders read of the [`Clouds`] of a world, see clouds.wgsl.

use horizon_nanite::gpu::GpuClouds;
pub use horizon_nature::Clouds;
use horizon_nature::{CLOUD, CLOUD_HEIGHT, CLOUD_THIN, CLOUDS_REPEAT};

/// The sky and the shadow on the ground look up the same layer. Return to the
/// storm altitude by the time the shelf cloud appears and lightning starts.
fn base(clouds: &Clouds, fair: f32) -> f32 {
    let t = ((clouds.cover.max(clouds.heavy) - 0.35) / 0.20).clamp(0.0, 1.0);
    CLOUD_HEIGHT + (fair - CLOUD_HEIGHT) * (1.0 - t * t * (3.0 - 2.0 * t))
}

/// All of it is 0 without clouds, and the shaders ask for no more than that.
pub(crate) fn table(clouds: &Clouds) -> GpuClouds {
    if !(clouds.cover > 0.0) {
        return GpuClouds::default();
    }
    let gone = clouds.gone.map(|metres| (metres / f64::from(CLOUD)).rem_euclid(f64::from(CLOUDS_REPEAT)) as f32);
    let mean = 1.0 - clouds.dense() * (1.0 - CLOUD_THIN);
    GpuClouds {
        gone,
        cover: clouds.cover.min(1.0),
        heavy: clouds.heavy.clamp(0.0, 1.0),
        gain: 1.0 / mean.max(1.0e-3),
        thin: CLOUD_THIN,
        height: base(clouds, crate::trial::CLOUD_BASE.get()),
        per_metre: 1.0 / CLOUD,
        from_wind: clouds.from,
        strands: 0.0,
        pad: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use horizon_nature::{CLOUD_EDGE, CLOUD_SOFT};

    use super::*;
    use crate::shaders::CLOUDS;

    #[test]
    fn the_shader_has_the_numbers_of_the_processor() {
        let [none, all] = CLOUD_EDGE;
        for line in [
            format!("const CLOUD_EDGE = vec2<f32>({none:.2}, {all:.2});"),
            format!("const CLOUD_SOFT = {CLOUD_SOFT:.2};"),
            format!("({CLOUDS_REPEAT}u << layer)"),
        ] {
            assert!(CLOUDS.contains(&line), "{line}");
        }
    }

    #[test]
    fn the_fair_weather_base_leaves_a_storm_at_its_original_height() {
        let clear = Clouds { cover: 0.28, ..Default::default() };
        assert_eq!(base(&clear, 1800.0), 1800.0);
        assert_eq!(base(&Clouds { cover: 0.60, ..clear }, 1800.0), CLOUD_HEIGHT);
        assert_eq!(base(&Clouds { heavy: 1.0, ..clear }, 1800.0), CLOUD_HEIGHT);
        for step in 0..=100 {
            let clouds = Clouds { cover: step as f32 * 0.01, ..clear };
            assert_eq!(base(&clouds, CLOUD_HEIGHT), CLOUD_HEIGHT);
        }
    }

    #[test]
    fn a_world_without_clouds_has_none_of_it() {
        assert_eq!(table(&Clouds { heavy: 1.0, gone: [5.0, 3.0], ..Default::default() }), GpuClouds::default());
        let far = table(&Clouds { cover: 0.5, gone: [-10.0, 1.0e7], ..Default::default() });
        assert!(far.gone.iter().all(|cells| (0.0..64.0).contains(cells)) && far.gain > 1.0);
    }
}

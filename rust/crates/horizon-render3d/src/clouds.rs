//! What the shaders read of the [`Clouds`] of a world, see clouds.wgsl.

use horizon_nanite::gpu::GpuClouds;
pub use horizon_nature::Clouds;
use horizon_nature::{CLOUD, CLOUD_HEIGHT, CLOUD_THIN, CLOUDS_REPEAT};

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
        height: CLOUD_HEIGHT,
        per_metre: 1.0 / CLOUD,
        from_wind: clouds.from,
        pad: [0.0; 2],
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
    fn a_world_without_clouds_has_none_of_it() {
        assert_eq!(table(&Clouds { heavy: 1.0, gone: [5.0, 3.0], ..Default::default() }), GpuClouds::default());
        let far = table(&Clouds { cover: 0.5, gone: [-10.0, 1.0e7], ..Default::default() });
        assert!(far.gone.iter().all(|cells| (0.0..64.0).contains(cells)) && far.gain > 1.0);
    }
}

//! The weather as the picture takes it in: rain, snow and what they leave on the ground.
//!
//! What the weather is, and how it comes and goes, is the game's affair. Here it is a few numbers in each view's
//! [`GpuView`](horizon_nanite::gpu::GpuView) and a map of what lies under a roof, see [`cover`](crate::cover).

use std::sync::Arc;

use horizon_nanite::gpu::GpuWeather;

use crate::RenderWorld3D;
use crate::cover::{Above, CELLS, Cover, LEVELS, REACH, SIDE};
use crate::resources::{Gpu, SceneResources};

/// The seconds that shaders get start again after so many, because an `f32` gets coarser the larger it is.
const SECONDS: f64 = 4096.0;

/// From 0 to 1, but for `snow_depth` in metres and `seconds`.
#[derive(Clone, Debug, Default)]
pub struct Weather3D {
    pub rain: f32,
    pub snow: f32,
    /// How wet what lies under the open sky is.
    pub wetness: f32,
    /// How full puddles are.
    pub puddles: f32,
    pub snow_depth: f32,
    /// Nothing here reads it yet.
    pub clouds: f32,
    /// Since the start of the world.
    pub seconds: f64,
    /// Without it the sky is above everything.
    pub cover: Option<Arc<Cover>>,
}

impl Weather3D {
    /// Whether surfaces have to be drawn as wet ones.
    pub fn is_wet(&self) -> bool {
        // Puddles are still there when all around them has dried.
        self.wetness > 0.0 || self.puddles > 0.0
    }

    /// The same, or they soon will be.
    pub fn gets_wet(&self) -> bool {
        self.is_wet() || self.rain > 0.0
    }
}

/// [`Cover::heights`] on the card. There is none before a world has a weather.
#[derive(Default)]
pub struct CoverMap {
    made: Option<(horizon_gpu::Texture, horizon_gpu::TextureView)>,
    /// What the texture holds.
    holds: Vec<Above>,
}

impl CoverMap {
    pub fn view(&self) -> Option<&horizon_gpu::TextureView> {
        self.made.as_ref().map(|(_, view)| view)
    }

    /// Takes in what is new. The answer is whether the texture is new too.
    fn take(&mut self, gpu: &Gpu, cover: Option<&Cover>) -> bool {
        let is_new = self.made.is_none();
        let (texture, _) = self.made.get_or_insert_with(|| {
            let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
                label: Some("what covers the ground"),
                size: horizon_gpu::Extent3d { width: SIDE as u32, height: (SIDE * LEVELS) as u32, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: horizon_gpu::TextureDimension::D2,
                format: horizon_gpu::TextureFormat::Rg32Float,
                usage: horizon_gpu::TextureUsages::TEXTURE_BINDING | horizon_gpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&Default::default());
            (texture, view)
        });
        let Some(cover) = cover else { return is_new };
        for rows in changed_rows(&self.holds, cover.heights()) {
            let origin = horizon_gpu::Origin3d { y: rows.start as u32, ..Default::default() };
            gpu.queue.write_texture(
                horizon_gpu::TexelCopyTextureInfo { texture, mip_level: 0, origin, aspect: horizon_gpu::TextureAspect::All },
                bytemuck::cast_slice(&cover.heights()[rows.start * SIDE..rows.end * SIDE]),
                horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some((SIDE * size_of::<Above>()) as u32), rows_per_image: None },
                horizon_gpu::Extent3d { width: SIDE as u32, height: rows.len() as u32, depth_or_array_layers: 1 },
            );
        }
        if self.holds != cover.heights() {
            self.holds.clear();
            self.holds.extend_from_slice(cover.heights());
        }
        is_new
    }
}

/// Runs of rows that differ. All of them if `old` holds nothing yet.
fn changed_rows(old: &[Above], new: &[Above]) -> Vec<std::ops::Range<usize>> {
    let mut runs: Vec<std::ops::Range<usize>> = vec![];
    for (at, row) in new.chunks_exact(SIDE).enumerate() {
        if old.get(at * SIDE..(at + 1) * SIDE) == Some(row) {
            continue;
        }
        match runs.last_mut() {
            Some(run) if run.end == at => run.end += 1,
            _ => runs.push(at..at + 1),
        }
    }
    runs
}

/// What every view of this world gets, once a frame and before the first of them.
pub fn table(gpu: &Gpu, scene: &mut SceneResources, world: &RenderWorld3D) -> GpuWeather {
    let Some(weather) = &world.weather else { return GpuWeather::default() };
    if scene.cover.take(gpu, weather.cover.as_deref()) {
        scene.changed();
    }
    let part = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    GpuWeather {
        rain: part(weather.rain),
        snow: part(weather.snow),
        wetness: part(weather.wetness),
        puddles: part(weather.puddles),
        snow_depth: weather.snow_depth.max(0.0),
        seconds: weather.seconds.rem_euclid(SECONDS) as f32,
        cover_at: weather.cover.as_ref().map_or([0.0; 2], |cover| cover.middle().into()),
        cover_scale: 1.0 / CELLS[0],
        cover_reach: if weather.cover.is_some() { REACH } else { 0.0 },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rows_that_changed_go_to_the_card() {
        let old = vec![Above::default(); SIDE * 6];
        let mut new = old.clone();
        assert!(changed_rows(&old, &new).is_empty());
        (new[SIDE].solid, new[SIDE * 3 - 1].water, new[SIDE * 5].solid) = (1.0, 2.0, 3.0);
        assert_eq!(changed_rows(&old, &new), [1..3, 5..6]);
        assert_eq!(changed_rows(&[], &new), [0..6]);
    }

    #[test]
    fn rain_makes_the_shaders_and_only_water_uses_them() {
        let dry = Weather3D { clouds: 1.0, ..Default::default() };
        assert!(!dry.gets_wet() && !dry.is_wet());
        let first = Weather3D { rain: 0.1, ..Default::default() };
        assert!(first.gets_wet() && !first.is_wet());
        assert!(Weather3D { wetness: 0.1, ..Default::default() }.is_wet());
        assert!(Weather3D { puddles: 0.1, ..Default::default() }.is_wet());
    }
}

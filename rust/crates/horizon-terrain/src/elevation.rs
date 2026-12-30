//! Height fields from other terrain tools, including absolute elevations in lossless EXR files.

use std::io::Cursor;

use exr::prelude::{
    AnyChannel, AnyChannels, Encoding, FlatSamples, Image, ReadChannels, ReadLayers,
    ReadSpecificChannel, SmallVec, WritableImage, read,
};
use glam::{IVec2, Vec2};

use crate::{Area, HeightMap, Heights, TILE};

/// A terrain of 8,192 cells has one more height sample along each edge.
const MOST: usize = 8193;

pub struct ElevationMap {
    pub size: [usize; 2],
    values: Vec<f32>,
    pub metres: Option<[f32; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeightImport {
    Add,
    Replace,
}

impl ElevationMap {
    pub fn is_exr(name: &str) -> bool {
        name.as_bytes()
            .get(name.len().saturating_sub(4)..)
            .is_some_and(|ending| ending.eq_ignore_ascii_case(b".exr"))
    }

    pub fn is_name(name: &str) -> bool {
        Self::is_exr(name) || HeightMap::is_name(name)
    }

    pub fn read(name: &str, bytes: &[u8]) -> Result<Self, String> {
        if !Self::is_exr(name) {
            let map = HeightMap::read(name, bytes).map_err(|why| why.to_string())?;
            return Ok(Self {
                size: map.size.map(|side| side as usize),
                values: map.values,
                metres: None,
            });
        }
        let meta =
            exr::meta::MetaData::read_from_buffered(bytes, false).map_err(|why| why.to_string())?;
        let (size, channel) = meta
            .headers
            .iter()
            .filter(|header| !header.deep)
            .find_map(|header| {
                let channel = ["Y", "R"].into_iter().find_map(|name| {
                    header
                        .channels
                        .list
                        .iter()
                        .find(|channel| channel.name.eq_case_insensitive(name))
                })?;
                Some(([header.layer_size.x(), header.layer_size.y()], channel))
            })
            .ok_or("The EXR has no flat Y or R height channel.")?;
        if !valid_size(size) {
            let [wide, high] = size;
            return Err(format!("The EXR is {wide} × {high} pixels. Choose a map with 2 to {MOST} samples on each side."));
        }
        if channel.sampling != exr::math::Vec2(1, 1) {
            return Err("Use a height channel with one elevation per pixel.".into());
        }
        let image = read()
            .no_deep_data()
            .largest_resolution_level()
            .specific_channels()
            .required(channel.name.clone())
            .collect_pixels(
                move |found, _| ([found.x(), found.y()] == size).then(|| vec![0.0; size[0] * size[1]]),
                move |pixels, at, (height,): (f32,)| {
                    if let Some(values) = pixels {
                        values[at.y() * size[0] + at.x()] = height;
                    }
                },
            )
            .first_valid_layer()
            .all_attributes()
            .non_parallel()
            .from_buffered(Cursor::new(bytes))
            .map_err(|why| why.to_string())?;
        let values = image
            .layer_data
            .channel_data
            .pixels
            .ok_or("The EXR height channel changed size between layers.")?;
        let (low, high) =
            range(&values).ok_or("The EXR height channel contains a non-finite elevation.")?;
        Ok(Self {
            size,
            values,
            metres: Some([low, high]),
        })
    }

    /// Brightness from zero to one for a preview, independent of the height range the user chooses.
    pub fn preview_at(&self, at: Vec2) -> f32 {
        self.relative(self.sample(at.as_dvec2()))
    }

    fn relative(&self, value: f32) -> f32 {
        self.metres.map_or(value, |[low, high]| {
            if low == high {
                0.0
            } else {
                ((value as f64 - low as f64) / (high as f64 - low as f64)) as f32
            }
        })
    }

    fn sample(&self, at: glam::DVec2) -> f32 {
        let last = glam::DVec2::new((self.size[0] - 1) as f64, (self.size[1] - 1) as f64);
        let at = at.clamp(glam::DVec2::ZERO, glam::DVec2::ONE) * last;
        let below = at.floor().as_ivec2();
        let above = (below + 1).min(last.as_ivec2());
        let (x, y) = (at.x.fract(), at.y.fract());
        let corner = |x: i32, z: i32| self.values[z as usize * self.size[0] + x as usize] as f64;
        let row = |z| corner(below.x, z) * (1.0 - x) + corner(above.x, z) * x;
        (row(below.y) * (1.0 - y) + row(above.y) * y) as f32
    }

    /// The sparse grid to add to the base. `target` fits the map, and `within` is where the terrain has corners.
    /// A false progress answer abandons the grid without touching the input.
    pub fn differences(
        &self,
        base: &Heights,
        target: Area,
        within: Area,
        levels: [f32; 2],
        blend: HeightImport,
        progress: &mut dyn FnMut(f32) -> bool,
    ) -> Option<Heights> {
        let [low, high] = levels;
        let touched = target.overlap(&within);
        if touched.is_empty() || !low.is_finite() || !high.is_finite() || high < low {
            return None;
        }
        let mut delta = Heights::new(base.cell());
        let exact = self.size
            == target
                .size()
                .as_uvec2()
                .to_array()
                .map(|value| value as usize);
        let last = (target.size() - 1).max(IVec2::ONE).as_dvec2();
        let inside = touched.squares_around(TILE).count().max(1) as f32;
        let mut values = vec![];
        for (number, key) in touched.squares(TILE).enumerate() {
            if !progress(number as f32 / inside) {
                return None;
            }
            let area = Area::new(key * TILE, (key + 1) * TILE).overlap(&touched);
            values.clear();
            for z in area.min.y..area.max.y {
                for x in area.min.x..area.max.x {
                    let corner = IVec2::new(x, z);
                    let place = corner - target.min;
                    let sample = if exact {
                        self.values[place.y as usize * self.size[0] + place.x as usize]
                    } else {
                        self.sample(place.as_dvec2() / last)
                    };
                    let value = if self.metres == Some(levels) {
                        sample
                    } else {
                        (low as f64 + (high as f64 - low as f64) * self.relative(sample) as f64)
                            as f32
                    };
                    let height = if blend == HeightImport::Replace {
                        value - base.at(corner)
                    } else {
                        value
                    };
                    if !height.is_finite() {
                        return None;
                    }
                    values.push(height);
                }
            }
            delta.write(area, &values);
        }
        progress(1.0).then_some(delta)
    }
}

impl Heights {
    /// Writes the original samples in metres, using lossless 32-bit EXR. Each pixel is one corner of `within`.
    pub fn to_elevation_exr(&self, within: Area) -> Result<(Vec<u8>, [f32; 2]), String> {
        self.to_elevation_exr_scaled(within, 1.0)
    }

    /// Writes elevations in metres scaled by the height axis of the terrain.
    pub fn to_elevation_exr_scaled(
        &self,
        within: Area,
        scale: f32,
    ) -> Result<(Vec<u8>, [f32; 2]), String> {
        let size = within
            .size()
            .max(IVec2::ZERO)
            .as_uvec2()
            .to_array()
            .map(|value| value as usize);
        if !valid_size(size) {
            let [wide, high] = size;
            return Err(format!("The terrain has {wide} × {high} height samples. Use a larger cell size or reduce the terrain size to export between 2 and {MOST} samples per side."));
        }
        let mut values = vec![];
        self.read(within, &mut values);
        if scale != 1.0 {
            for value in &mut values {
                *value *= scale;
            }
        }
        let (low, high) = range(&values).ok_or("The terrain contains a non-finite elevation.")?;
        let channel = AnyChannel::new("Y", FlatSamples::F32(values));
        let channels = AnyChannels::sort(SmallVec::from_iter([channel]));
        let image =
            Image::from_encoded_channels((size[0], size[1]), Encoding::SMALL_LOSSLESS, channels);
        let mut out = Cursor::new(Vec::new());
        image
            .write()
            .non_parallel()
            .to_buffered(&mut out)
            .map_err(|why| why.to_string())?;
        Ok((out.into_inner(), [low, high]))
    }
}

fn valid_size(size: [usize; 2]) -> bool {
    size.into_iter().all(|dimension| (2..=MOST).contains(&dimension))
}

fn range(values: &[f32]) -> Option<(f32, f32)> {
    values
        .iter()
        .try_fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), &value| {
            value.is_finite().then(|| (low.min(value), high.max(value)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_and_eight_kilometre_height_maps_round_trip_in_metres() {
        let marker = IVec2::new(-350, 150);
        let elevation = 17.8125;
        for side in [4096.0, 8192.0] {
            let started = std::time::Instant::now();
            let area = Area::of_size(Vec2::splat(side), 2.0);
            let mut land = Heights::new(2.0);
            let mut base = Heights::new(2.0);
            for (point, altitude) in [
                (area.min, -18.428),
                (IVec2::ZERO, 266.731),
                (area.max - 1, 1.875),
                (marker, elevation),
            ] {
                let corner = Area::new(point, point + 1);
                land.write(corner, &[altitude]);
                base.write(corner, &[52.25]);
            }
            let (bytes, range) = land.to_elevation_exr(area).unwrap();
            if side == 4096.0 {
                let image = read().no_deep_data().largest_resolution_level().all_channels()
                    .first_valid_layer().all_attributes().non_parallel().from_buffered(Cursor::new(&bytes)).unwrap();
                let layer = image.layer_data;
                let position = (marker - area.min).as_uvec2();
                let pixel = position.y as usize * layer.size.x() + position.x as usize;
                let channel = &layer.channel_data.list[0];
                assert!(channel.name.eq_case_insensitive("Y"));
                let FlatSamples::F32(samples) = &channel.sample_data else { panic!("Expected one f32 elevation per pixel") };
                assert_eq!(samples[pixel], elevation);
            }
            let map = ElevationMap::read("height.exr", &bytes).unwrap();
            assert_eq!(map.size, [(side / 2.0) as usize + 1; 2]);
            assert_eq!(map.metres, Some(range));
            let diff = map
                .differences(&base, area, area, range, HeightImport::Replace, &mut |_| {
                    true
                })
                .unwrap();
            let mut restored = Heights::new(2.0);
            restored.blend_layers(&base, &[(&diff, 1.0)], None);
            let mut samples = vec![];
            let mut expected = vec![];
            for key in area.squares(TILE) {
                let tile = Area::new(key * TILE, (key + 1) * TILE).overlap(&area);
                restored.read(tile, &mut samples);
                land.read(tile, &mut expected);
                assert!(
                    samples
                        .iter()
                        .zip(&expected)
                        .all(|(actual, expected)| (actual - expected).abs() <= 0.001),
                    "{side} m at tile {key:?}"
                );
            }
            eprintln!("{side} m height map exported and round-tripped in {:?}", started.elapsed());
        }
    }

    #[test]
    fn too_many_samples_for_export_explains_how_to_reduce_them() {
        let terrain = Heights::new(0.5);
        let area = Area::of_size(Vec2::splat(8192.0), terrain.cell());
        let message = terrain.to_elevation_exr(area).unwrap_err();
        assert!(message.contains("16385 × 16385 height samples"));
        assert!(message.contains("larger cell size"));
    }

    #[test]
    fn import_adds_the_selected_range_only_inside_coverage() {
        let target = Area::new(IVec2::new(-3, -4), IVec2::new(4, 5));
        let map = ElevationMap {
            size: [2, 2],
            values: vec![0.0, 1.0, 0.0, 1.0],
            metres: None,
        };
        let mut base = Heights::default();
        base.write(target, &vec![2.0; target.count()]);
        let [low, high] = [10.0, 20.0];
        let mut sum = Heights::default();
        let delta = map
            .differences(
                &base,
                target,
                target,
                [low, high],
                HeightImport::Add,
                &mut |_| true,
            )
            .unwrap();
        sum.blend_layers(&base, &[(&delta, 1.0)], None);
        assert_eq!(sum.at(target.min), 12.0);
        assert_eq!(sum.at(target.max - 1), 22.0);
        assert_eq!(sum.at(target.max), 0.0);
        assert!(
            map.differences(
                &base,
                target,
                target,
                [low, high],
                HeightImport::Replace,
                &mut |_| false
            )
            .is_none()
        );
    }
}

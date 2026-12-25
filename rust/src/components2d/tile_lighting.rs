use super::*;
use horizon_core::Rect;
use horizon_lighting::{EmissiveSource2D, Lighting2D};
use horizon_tilemap::{SilhouetteMask, TileMapLayerKind};

use crate::assets2d::Assets2D;
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Weak;

#[derive(Default)]
pub(crate) struct TileCache {
    pub generation: u64,
    shapes: VecDeque<(u64, Weak<Shape>)>,
    pictures: VecDeque<((u64, u32, u32), Weak<Image>)>,
}
impl TileCache {
    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.shapes.clear();
        self.pictures.clear();
    }
}
// Keep the lock out of mask sampling and the blur. Recheck on insertion for concurrent loaders.
fn shared<K: Eq + Copy, V>(
    assets: &Assets2D,
    key: K,
    limit: usize,
    select: fn(&mut TileCache) -> &mut VecDeque<(K, Weak<V>)>,
    build: impl FnOnce() -> Option<V>,
) -> Option<Arc<V>> {
    let lookup = |cache: &mut TileCache| {
        select(cache)
            .iter()
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| v.upgrade())
    };
    if let Some(v) = lookup(&mut assets.tile_cache()) {
        return Some(v);
    }
    let value = Arc::new(build()?);
    let mut cache = assets.tile_cache();
    if let Some(v) = lookup(&mut cache) {
        return Some(v);
    }
    let entries = select(&mut cache);
    entries.retain(|(_, v)| v.strong_count() != 0);
    if entries.len() >= limit {
        entries.pop_front();
    }
    entries.push_back((key, Arc::downgrade(&value)));
    Some(value)
}

// Recomputed only on rebuild. Translation, parallax and drift are applied at submission.
fn signature(
    source: &(String, u64),
    map: &TileMap,
    images: &BTreeMap<String, Image>,
    silhouette: bool,
) -> u64 {
    let mut h = DefaultHasher::new();
    source.hash(&mut h);
    (
        map.width,
        map.height,
        map.left,
        map.top,
        map.shadow_cells_per_tile(),
        silhouette,
    )
        .hash(&mut h);
    let vec_key = |v: Vec2| v.to_array().map(f32::to_bits);
    vec_key(map.tile_size).hash(&mut h);
    for layer in &map.layers {
        (
            layer.kind as u8,
            layer.visible,
            layer.casts_shadows,
            layer.blocks_light,
            layer.opacity.to_bits(),
            layer.emissive.to_bits(),
            vec_key(layer.world_offset),
            &layer.image_path,
            layer.image_x.to_bits(),
            layer.image_y.to_bits(),
        )
            .hash(&mut h);
        if layer.kind == TileMapLayerKind::Tiles && (layer.casts_shadows || layer.emissive > 0.) {
            let mut seen = HashSet::new();
            for y in map.top..map.top + map.height {
                for x in map.left..map.left + map.width {
                    let (gid, flip) = layer.get_tile_gid(x, y).unwrap_or_default();
                    (gid, flip.bits()).hash(&mut h);
                    if gid != 0 && seen.insert(gid) {
                        if let Some(tile) = map.tile_ref_at_time(gid, map.time) {
                            tile.gid.hash(&mut h);
                            tile.image_path.hash(&mut h);
                            tile.source.to_array().map(f32::to_bits).hash(&mut h);
                        }
                    }
                }
            }
        }
    }
    for obj in &map.objects {
        (
            obj.shape as u8,
            obj.layer_index,
            obj.visible,
            vec_key(obj.position - map.origin),
            vec_key(obj.size),
            obj.rotation_degrees_ccw.to_bits(),
            obj.points.len(),
        )
            .hash(&mut h);
        for point in &obj.points {
            vec_key(*point - map.origin).hash(&mut h);
        }
    }
    let mut paths: Vec<_> = images.keys().collect();
    paths.sort_unstable();
    for path in paths {
        let image = &images[path];
        (path, image.width(), image.height(), image.revision()).hash(&mut h);
    }
    h.finish()
}

#[derive(Default)]
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct TileLighting {
    pub silhouette: bool,
    pub overrides: (Option<bool>, Option<f32>, Option<f32>),
    pub geometry: Option<Arc<Image>>,
    #[serde(with = "horizon_core::shelf::shared")]
    shape: Arc<Shape>,
}
#[derive(Default)]
#[derive(serde::Serialize, serde::Deserialize)]
struct Shape {
    revisions: Vec<(String, u64)>,
    animated: BTreeMap<u32, u32>,
    layers: Vec<Layer>,
}
#[derive(serde::Serialize, serde::Deserialize)]
struct Layer {
    index: usize,
    shadows: Vec<Rect>,
    lamps: Vec<Rect>,
}

/// Merge adjacent texels into runs, extending identical runs vertically.
/// A filled tile becomes one rectangle instead of one light blocker per texel.
fn rectangles(mut cells: Vec<(i32, i32)>, unit: Vec2) -> Vec<Rect> {
    cells.sort_unstable_by_key(|&(x, y)| (y, x));
    cells.dedup();
    let mut spans = HashMap::<(i32, i32), (i32, usize)>::new();
    let mut out = Vec::<Rect>::new();
    let mut cells = cells.into_iter().peekable();
    while let Some((left, y)) = cells.next() {
        let mut right = left + 1;
        while cells.peek() == Some(&(right, y)) {
            cells.next();
            right += 1;
        }
        if let Some((previous, index)) = spans.get_mut(&(left, right))
            && *previous == y - 1
        {
            out[*index].height += unit.y;
            *previous = y;
        } else {
            spans.insert((left, right), (y, out.len()));
            out.push(Rect::from_min_size(
                Vec2::new(left as f32, y as f32) * unit,
                Vec2::new((right - left) as f32, 1.) * unit,
            ));
        }
    }
    out
}

impl TileLighting {
    pub fn changed(&self, map: &TileMap, images: &BTreeMap<String, Image>) -> bool {
        self.shape
            .revisions
            .iter()
            .any(|(p, r)| images.get(p).is_none_or(|i| i.revision() != *r))
            || self
                .shape
                .animated
                .iter()
                .any(|(&gid, &old)| map.resolve_animation_gid(gid, map.time) != old)
    }
    pub fn build(
        assets: &Assets2D,
        source: &(String, u64),
        map: &TileMap,
        images: &BTreeMap<String, Image>,
        silhouette: bool,
        overrides: (Option<bool>, Option<f32>, Option<f32>),
    ) -> Self {
        let key = signature(source, map, images, silhouette);
        let shape = shared(
            assets,
            key,
            16,
            |c| &mut c.shapes,
            || Some(Self::sample(map, images, silhouette)),
        )
        .unwrap();
        let mut cache = Self {
            shape,
            silhouette,
            overrides,
            geometry: None,
        };
        if overrides
            .0
            .unwrap_or_else(|| map.properties.get_bool("GeometryOcclusion", false))
        {
            let reach = overrides
                .1
                .unwrap_or_else(|| map.properties.get_float("GeometryOcclusionReach", 24.));
            let strength = overrides
                .2
                .unwrap_or_else(|| map.properties.get_float("GeometryOcclusionStrength", 0.9));
            let strength = strength.clamp(0., 1.);
            cache.geometry = shared(
                assets,
                (key, reach.to_bits(), strength.to_bits()),
                8,
                |c| &mut c.pictures,
                || bake(map, &cache.shape.layers, reach, strength),
            );
        }
        cache
    }
    fn sample(map: &TileMap, images: &BTreeMap<String, Image>, silhouette: bool) -> Shape {
        let mut masks = HashMap::new();
        let mut cache = Shape {
            revisions: images
                .iter()
                .map(|(p, i)| (p.clone(), i.revision()))
                .collect(),
            ..Default::default()
        };
        for (index, layer) in map.layers.iter().enumerate() {
            if !layer.visible
                || layer.opacity <= 0.
                || !(layer.casts_shadows || layer.blocks_light || layer.emissive > 0.)
            {
                continue;
            }
            let mut lamps = Vec::new();
            if layer.kind == TileMapLayerKind::Tiles {
                let mut cells = Vec::new();
                for y in map.top..map.top + map.height {
                    for x in map.left..map.left + map.width {
                        let Some(cell) = layer.get_cell_ref(map, x, y) else {
                            continue;
                        };
                        if silhouette && layer.casts_shadows && cell.tile.is_animated() {
                            cache
                                .animated
                                .entry(cell.gid)
                                .or_insert_with(|| map.resolve_animation_gid(cell.gid, map.time));
                        }
                        if layer.emissive > 0. {
                            cells.push((cell.x - map.left, map.height - 1 - (cell.y - map.top)));
                        }
                    }
                }
                lamps = rectangles(cells, map.tile_size);
                for lamp in &mut lamps {
                    *lamp = lamp.translate(layer.world_offset);
                }
            } else if layer.emissive > 0. && layer.kind == TileMapLayerKind::Objects {
                for obj in map
                    .objects
                    .iter()
                    .filter(|o| o.layer_index == index && o.visible && o.size.min_element() > 0.)
                {
                    let (s, c) = obj.rotation_degrees_ccw.to_radians().sin_cos();
                    let size = Vec2::new(
                        c.abs() * obj.size.x + s.abs() * obj.size.y,
                        s.abs() * obj.size.x + c.abs() * obj.size.y,
                    );
                    lamps.push(Rect::from_min_size(
                        obj.position - map.origin - size * 0.5,
                        size,
                    ));
                }
            } else if layer.emissive > 0.
                && let Some(image) = layer.image_path.as_ref().and_then(|p| images.get(p))
            {
                let top = map.tiled_to_world(Vec2::new(layer.image_x, layer.image_y)) - map.origin
                    + layer.world_offset;
                lamps.push(Rect::from_min_size(
                    top - Vec2::Y * image.size().y,
                    image.size(),
                ));
            }
            let mut shadows = Vec::new();
            if layer.casts_shadows || layer.blocks_light {
                let resolution = if silhouette && layer.kind == TileMapLayerKind::Tiles {
                    map.shadow_cells_per_tile()
                } else {
                    1
                };
                let texels = map.layer_shadow_texels(Some(index), resolution, |path, x, y| {
                    if !silhouette {
                        return true;
                    }
                    let Some(image) = images.get(path) else {
                        return true;
                    };
                    if !masks.contains_key(path) {
                        masks.insert(
                            path.to_owned(),
                            SilhouetteMask::from_rgba(
                                image.width(),
                                image.height(),
                                &image.rgba(),
                                128,
                            ),
                        );
                    }
                    masks[path].filled_f(x, y)
                });
                shadows = rectangles(texels, map.tile_size / resolution as f32);
                if layer.kind == TileMapLayerKind::Tiles {
                    // The silhouette sampler returns grid coordinates rounded to the nearest cell.
                    let delta = layer.world_offset
                        - (layer.world_offset / map.tile_size + Vec2::splat(0.5)).floor()
                            * map.tile_size;
                    for rect in &mut shadows {
                        *rect = rect.translate(delta);
                    }
                }
            }
            cache.layers.push(Layer {
                index,
                shadows,
                lamps,
            });
        }
        cache
    }
    pub fn apply(
        &self,
        map: &TileMap,
        lights: &mut Lighting2D,
        owner: &TileMapComponent,
        shift: Vec2,
        eye: Vec2,
    ) {
        for cached in &self.shape.layers {
            let layer = &map.layers[cached.index];
            let mut moved = layer.world_offset
                + layer.drift
                + (eye - map.parallax_origin) * (Vec2::ONE - layer.parallax);
            if map.snap_parallax && layer.parallax != Vec2::ONE {
                moved = moved.round();
            }
            let delta = shift + map.origin + moved - layer.world_offset;
            if owner.cast_shadows {
                for &rect in &cached.shadows {
                    lights.add_occluder(rect.translate(delta));
                }
            }
            if owner.emit_lights {
                let intensity = layer.emissive * layer.opacity * owner.opacity.clamp(0., 1.);
                let radius = layer
                    .properties
                    .get_float("LightRadius", map.tile_size.max_element() * 2.);
                if intensity > 0. {
                    for &rect in &cached.lamps {
                        lights.add_emissive(EmissiveSource2D::rect(
                            rect.translate(delta),
                            layer.tint,
                            radius,
                            intensity,
                        ));
                    }
                }
            }
        }
    }
}

// C# TileMapGeometryOcclusion.Work. Two separable box passes make a tent.
// Unrepresented samples beyond the map are open. Solid faces stay unshaded.
fn bake(map: &TileMap, layers: &[Layer], reach: f32, strength: f32) -> Option<Image> {
    let cells = map.shadow_cells_per_tile();
    let w = map.width.checked_mul(cells)?;
    let h = map.height.checked_mul(cells)?;
    if w <= 0 || h <= 0 || w > 4096 || h > 4096 || reach <= 0. || strength <= 0. {
        return None;
    }
    let unit = map.tile_size / cells as f32;
    let radius = (reach * 0.5 / unit.max_element()).round().clamp(1., 65535.) as usize;
    let (w, h) = (w as usize, h as usize);
    let mut solid = vec![false; w * h];
    for rect in layers.iter().flat_map(|l| &l.shadows) {
        let low = (rect.min() / unit).round().max(Vec2::ZERO).as_uvec2();
        let high = (rect.max() / unit).round().max(Vec2::ZERO).as_uvec2();
        for y in low.y as usize..(high.y as usize).min(h) {
            for x in low.x as usize..(high.x as usize).min(w) {
                solid[y * w + x] = true;
            }
        }
    }
    let mut values: Vec<f32> = solid.iter().map(|&v| v as u8 as f32).collect();
    let mut scratch = vec![0.; w.max(h)];
    for _ in 0..2 {
        for row in 0..h {
            smear(&mut values, row * w, 1, w, radius, &mut scratch);
        }
        for col in 0..w {
            smear(&mut values, col, w, h, radius, &mut scratch);
        }
    }
    let mut pixels = Vec::with_capacity(w * h * 4);
    for (filled, v) in solid.into_iter().zip(values) {
        let open = if filled {
            1.
        } else {
            1. - strength * (v * 2.).clamp(0., 1.)
        };
        pixels.extend([255, 255, (255. * open).round() as u8, 255]);
    }
    Image::from_rgba(w as u32, h as u32, pixels, Filter::Linear).ok()
}
fn smear(values: &mut [f32], base: usize, stride: usize, count: usize, r: usize, tmp: &mut [f32]) {
    let mut sum: f32 = (0..r.min(count)).map(|i| values[base + i * stride]).sum();
    for i in 0..count {
        if i + r < count {
            sum += values[base + (i + r) * stride];
        }
        if i > r {
            sum -= values[base + (i - r - 1) * stride];
        }
        tmp[i] = sum / (2 * r + 1) as f32;
    }
    for i in 0..count {
        values[base + i * stride] = tmp[i];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caster_runs_and_geometry_are_weakly_shared_per_generation() {
        use horizon_content::{ContentStore, MemorySource};
        let bytes=br#"<map orientation="orthogonal" width="2" height="1" tilewidth="8" tileheight="8"><objectgroup name="wall"><properties><property name="BlocksLight" type="bool" value="true"/></properties><object id="1" x="0" y="0" width="8" height="8"/></objectgroup></map>"#;
        let source = Arc::new(MemorySource::from_embedded(&[("room.tmx", bytes)]).unwrap());
        let assets = Assets2D::new(Arc::new(ContentStore::new(source.clone())));
        let mut map = TileMap::load_from_content(source.as_ref(), "room.tmx").unwrap();
        let prepare = |m: &TileMap, generation, reach| {
            TileLighting::build(
                &assets,
                &("room".into(), generation),
                m,
                &BTreeMap::new(),
                true,
                (Some(true), Some(reach), None),
            )
        };
        let a = prepare(&map, 0, 2.);
        let b = prepare(&map, 0, 2.);
        assert!(Arc::ptr_eq(&a.shape, &b.shape));
        assert!(Arc::ptr_eq(
            a.geometry.as_ref().unwrap(),
            b.geometry.as_ref().unwrap()
        ));
        let soft = prepare(&map, 0, 4.);
        assert!(Arc::ptr_eq(&a.shape, &soft.shape));
        assert!(!Arc::ptr_eq(
            a.geometry.as_ref().unwrap(),
            soft.geometry.as_ref().unwrap()
        ));
        assert!(!Arc::ptr_eq(&a.shape, &prepare(&map, 1, 2.).shape));
        map.objects[0].size.x += 1.;
        assert!(!Arc::ptr_eq(&a.shape, &prepare(&map, 0, 2.).shape));
        map.objects[0].size.x -= 1.;
        map.layers[0].blocks_light = false;
        assert!(!Arc::ptr_eq(&a.shape, &prepare(&map, 0, 2.).shape));
        map.layers[0].blocks_light = true;
        map.width += 1;
        assert!(!Arc::ptr_eq(&a.shape, &prepare(&map, 0, 2.).shape));
        let weak = Arc::downgrade(&a.shape);
        drop((a, b, soft));
        assert!(weak.upgrade().is_none());
    }
    #[test]
    fn geometry_smear_keeps_outside_open_and_honours_stride() {
        let mut row = [0., 4., 1., 5., 0., 6.];
        smear(&mut row, 0, 2, 3, 1, &mut [0.; 3]);
        assert_eq!(row, [1. / 3., 4., 1. / 3., 5., 1. / 3., 6.]);
    }
    #[test]
    fn merged_silhouettes_keep_holes_and_separate_disjoint_runs() {
        let rects = rectangles(
            vec![(0, 0), (1, 0), (0, 1), (1, 1), (1, 1), (0, 3)],
            Vec2::ONE,
        );
        assert_eq!(
            rects,
            vec![Rect::new(0., 0., 2., 2.), Rect::new(0., 3., 1., 1.)]
        );
    }
}

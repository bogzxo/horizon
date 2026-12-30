//! A [`Material3D`] on a thumbnail, by the processor: color, maps, relief, detail, coat, fuzz, sheer fabric, glass and wear, in the light
//! of a room. The weave, brushed metal and the material of a layer are left out.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use glam::{IVec2, Vec2, Vec3, Vec4};
use horizon_core::Color;

use crate::assets3d::wear::bake;
use crate::assets3d::{AssetPath, WearPart};
use crate::components3d::Material3D;
use crate::render3d::nanite::mesh3d::import::{FolderFiles, ImportFiles, ImportedImage, ImportedMaterial, read_image};

/// How large a texture stays.
const LARGEST: u32 = 1024;
/// As in the shader: how wide the change is with which wear appears, and how much of the finest scratch a sample may cover.
const WEAR_SOFT: f32 = 0.08;
const WEAR_SEEN: [f32; 2] = [0.7, 2.5];

fn smoothstep(from: f32, to: f32, at: f32) -> f32 {
    let at = ((at - from) / (to - from)).clamp(0.0, 1.0);
    at * at * (3.0 - 2.0 * at)
}

static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|at| Color::rgba(at as f32 / 255.0, 0.0, 0.0, 1.0).linear().r)
});

struct Level {
    wide: usize,
    high: usize,
    rgba: Vec<u8>,
}

impl Level {
    fn texel(&self, x: usize, y: usize, color: bool) -> Vec4 {
        let at = (y % self.high * self.wide + x % self.wide) * 4;
        let [r, g, b, a] = [0, 1, 2, 3].map(|part| self.rgba[at + part]);
        let decode = |byte: u8| if color { LINEAR[usize::from(byte)] } else { f32::from(byte) / 255.0 };
        Vec4::new(decode(r), decode(g), decode(b), f32::from(a) / 255.0)
    }

    /// Half as large, each texel the mean of four.
    fn half(&self, color: bool) -> Self {
        let (wide, high) = ((self.wide / 2).max(1), (self.high / 2).max(1));
        let mut rgba = Vec::with_capacity(wide * high * 4);
        for y in 0..high {
            for x in 0..wide {
                let four = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(right, down)| self.texel(2 * x + right, 2 * y + down, color));
                let mean = four.iter().sum::<Vec4>() * 0.25;
                let mean = if color { Vec4::from(Color::from(mean).srgb()) } else { mean };
                rgba.extend((mean * 255.0).to_array().map(|part| part.round() as u8));
            }
        }
        Self { wide, high, rgba }
    }
}

/// A texture with its smaller levels.
struct Map {
    levels: Vec<Level>,
    /// The three color channels are read in linear light. Alpha remains a number.
    color: bool,
}

impl Map {
    fn of(image: ImportedImage, color: bool) -> Option<Self> {
        let (wide, high) = (image.width as usize, image.height as usize);
        if wide == 0 || high == 0 || wide.checked_mul(high)?.checked_mul(4)? != image.pixels.len() {
            return None;
        }
        let mut largest = Level { wide, high, rgba: image.pixels };
        while largest.wide.max(largest.high) > LARGEST as usize {
            largest = largest.half(color);
        }
        let mut levels = vec![largest];
        while let Some(last) = levels.last().filter(|last| last.wide.max(last.high) > 1) {
            let next = last.half(color);
            levels.push(next);
        }
        Some(Self { levels, color })
    }

    /// `part` is how much of a repeat a sample covers.
    fn at(&self, uv: Vec2, part: f32) -> Vec4 {
        let level = (part * self.levels[0].wide.max(self.levels[0].high) as f32).max(1.0).log2().round() as usize;
        let level = &self.levels[level.min(self.levels.len() - 1)];
        let size = Vec2::new(level.wide as f32, level.high as f32);
        // The texture goes on beside itself.
        let place = (uv - uv.floor()) * size + size - 0.5;
        let (first, share) = (place.floor(), place - place.floor());
        let texel = |right: usize, down: usize| level.texel(first.x as usize + right, first.y as usize + down, self.color);
        texel(0, 0).lerp(texel(1, 0), share.x).lerp(texel(0, 1).lerp(texel(1, 1), share.x), share.y)
    }
}

/// The files of a project, and which of them were asked for: also one that isn't there, because it changes the thumbnail when it comes.
pub(super) struct Files<'a> {
    root: &'a Path,
    files: FolderFiles,
    pub named: Vec<PathBuf>,
}

impl<'a> Files<'a> {
    pub fn new(root: &'a Path) -> Result<Self, String> {
        let files = FolderFiles::new(root).map_err(|error| format!("{}: {error}", root.display()))?;
        Ok(Self { root, files, named: vec![] })
    }

    fn image(&mut self, path: &AssetPath) -> Option<ImportedImage> {
        if path.is_empty() {
            return None;
        }
        self.named.push(self.root.join(path.as_str()));
        read_image(path.as_str(), &self.files.read(path.as_str()).ok()?).ok()
    }

    fn map(&mut self, path: &AssetPath, color: bool) -> Option<Map> {
        Map::of(self.image(path)?, color)
    }
}

struct Maps {
    color: Option<Map>,
    normal: Option<Map>,
    roughness: Option<Map>,
    metallic: Option<Map>,
    occlusion: Option<Map>,
    orm: Option<Map>,
    height: Option<Map>,
    emissive: Option<Map>,
    detail_normal: Option<Map>,
    detail_roughness: Option<Map>,
}

struct Wear {
    look: Map,
    order: Map,
    shape: Map,
    tile: f32,
    finest: f32,
}

/// One place on something with a [`Surface`].
pub(super) struct Spot {
    pub at: Vec3,
    pub normal: Vec3,
    pub uv: Vec2,
    /// The way that a step of 1 along each texture coordinate goes.
    pub along: [Vec3; 2],
    /// Meters that a sample covers, and that the place is above the lowest one.
    pub wide: f32,
    pub above: f32,
    pub edge: f32,
    pub joint: f32,
    pub color: Vec3,
    /// Whether it is the inside of a garment, which gets little light.
    pub is_inside: bool,
}

/// How a texture lies there: one plane, or three that are mixed.
struct Plane {
    share: f32,
    uv: Vec2,
    right: Vec3,
    up: Vec3,
    /// Of a repeat, that a sample covers.
    part: f32,
    /// Of one repeat.
    metres: f32,
}

fn read(map: &Map, planes: &[Plane], tiles: f32) -> Vec4 {
    planes.iter().map(|plane| map.at(plane.uv * tiles, plane.part * tiles) * plane.share).sum()
}

/// How far a normal map leans the surface.
fn lean(map: &Map, planes: &[Plane], tiles: f32) -> Vec3 {
    let one = |plane: &Plane| {
        let read = map.at(plane.uv * tiles, plane.part * tiles) * 2.0 - 1.0;
        let up = (1.0 - read.x * read.x - read.y * read.y).max(0.04).sqrt();
        (plane.right * read.x + plane.up * read.y) / up * plane.share
    };
    planes.iter().map(one).sum()
}

/// The light from one direction in a room with a wide lamp and a small one. Something rough sees it blurred.
fn room(from: Vec3, lamps: [Vec3; 2], rough: f32) -> f32 {
    let lamp = |to: Vec3, area: f32, bright: f32| {
        // One minus the cosine of the angular radius measures the area. As roughness spreads the lamp, its peak falls
        // with the area so the wide reflection carries the same light.
        let scatter = 1.25 * rough * rough;
        let width = area + scatter;
        let edge = 1.0 - width;
        let soft = 0.08 * area + 0.35 * scatter;
        smoothstep(edge - soft, edge + soft, from.dot(to)) * bright * area / width
    };
    0.3 + 0.28 * from.y + lamp(lamps[0], 0.12, 8.0) + lamp(lamps[1], 0.05, 1.6)
}

/// The variation between repeats of the wear in the material kernel.
fn wear_variation(plane: &Plane, tiles: f32) -> f32 {
    let sample = |size: f32| {
        let seen = 1.0 - smoothstep(0.35, 0.9, plane.part * tiles / size);
        if seen <= 0.0 {
            return 0.0;
        }
        let hash = |cell: IVec2| {
            let mut h = (cell.x as u32).wrapping_mul(0x9e3779b1) ^ (cell.y as u32).wrapping_mul(0x85ebca77);
            h = (h ^ (h >> 15)).wrapping_mul(0x2c1b3c6d);
            h = (h ^ (h >> 12)).wrapping_mul(0x297a2d39);
            ((h ^ (h >> 15)) >> 8) as f32 / 16777215.0
        };
        let at = plane.uv * tiles / size;
        let cell = at.floor().as_ivec2();
        let f = at - cell.as_vec2();
        let share = f * f * (Vec2::splat(3.0) - 2.0 * f);
        let mix = |low: f32, high: f32, t| low + (high - low) * t;
        let low = mix(hash(cell), hash(cell + IVec2::X), share.x);
        let high = mix(hash(cell + IVec2::Y), hash(cell + IVec2::ONE), share.x);
        (2.0 * mix(low, high, share.y) - 1.0) * seen
    };
    0.6 * sample(0.73) + 0.4 * sample(0.31)
}

/// A material with its textures.
pub(super) struct Surface {
    look: Material3D,
    /// Meters that a step of 1 in the texture coordinates of the mesh covers.
    metres: f32,
    maps: Maps,
    wear: Option<Wear>,
    pub rain: bool,
}

impl Surface {
    pub fn new(look: Material3D, metres: f32, files: &mut Files, model: Option<(&ImportedMaterial, &[Option<ImportedImage>])>) -> Self {
        let model = model.filter(|_| look.model_maps);
        let embedded = |map: fn(&ImportedMaterial) -> Option<usize>, color| {
            let (material, images) = model?;
            let image = images.get(map(material)?)?.as_ref()?;
            Map::of(image.clone(), color)
        };
        let normal_from_model = look.maps.normal.is_empty() && look.maps.height.is_empty();
        let surface_from_model = [&look.maps.orm, &look.maps.roughness, &look.maps.metallic, &look.maps.occlusion].into_iter().all(AssetPath::is_empty);
        let pack = !look.maps.orm.is_empty();
        let mut map = |path: &AssetPath, color| files.map(path, color);
        let maps = Maps {
            color: if look.maps.base_color.is_empty() { embedded(|m| m.base_color_map, true) } else { map(&look.maps.base_color, true) },
            normal: if normal_from_model { embedded(|m| m.normal_map, false) } else { map(&look.maps.normal, false) },
            roughness: if pack { None } else { map(&look.maps.roughness, false) },
            metallic: if pack { None } else { map(&look.maps.metallic, false) },
            occlusion: if pack { None } else { map(&look.maps.occlusion, false) },
            orm: if surface_from_model { embedded(|m| m.orm_map, false) } else { map(&look.maps.orm, false) },
            height: map(&look.maps.height, false),
            emissive: if look.maps.emissive.is_empty() { embedded(|m| m.emissive_map, true) } else { map(&look.maps.emissive, true) },
            detail_normal: map(&look.detail.normal, false),
            detail_roughness: map(&look.detail.roughness, false),
        };
        let recipe = look.wear.recipe(look.surface).filter(|_| look.wear.amount > 0.0);
        let wear = recipe.and_then(|recipe| {
            let masks: Vec<_> = recipe.effects.iter().map(|effect| files.image(&effect.mask)).collect();
            let baked = |part, color| Map::of(bake(String::new(), &recipe, part, &masks), color);
            Some(Wear {
                look: baked(WearPart::Look, true)?,
                order: baked(WearPart::Order, false)?,
                shape: baked(WearPart::Shape, false)?,
                tile: recipe.tile,
                finest: recipe.finest(),
            })
        });
        Self { look, metres: metres.max(1e-4), maps, wear, rain: false }
    }

    pub fn has_wear(&self) -> bool {
        self.wear.is_some()
    }

    /// Whether there is nothing at this place of the texture.
    pub fn is_hole(&self, uv: Vec2) -> bool {
        let look = &self.look;
        // On three planes it goes by the place, and such a surface has no holes here.
        look.alpha_cutout > 0.0 && look.tile_size <= 0.0 && self.maps.color.as_ref().is_some_and(|map| map.at(uv * look.uv_scale, 0.0).w < look.alpha_cutout)
    }

    fn planes(&self, spot: &Spot) -> Vec<Plane> {
        let tile = self.look.tile_size;
        if tile > 0.0 {
            let shares = spot.normal.abs().powf(6.0);
            let shares = shares / shares.element_sum().max(1e-6);
            let of = |share: f32, x: f32, y: f32, right: Vec3, up: Vec3| Plane { share, uv: Vec2::new(x, -y) / tile, right, up, part: spot.wide / tile, metres: tile };
            let at = spot.at;
            let all = [of(shares.x, at.z, at.y, Vec3::Z, Vec3::Y), of(shares.y, at.x, -at.z, Vec3::X, Vec3::NEG_Z), of(shares.z, at.x, at.y, Vec3::X, Vec3::Y)];
            return all.into_iter().filter(|plane| plane.share > 0.02).collect();
        }
        let scale = self.look.uv_scale;
        let metres = (self.metres / scale.abs().max_element().max(1e-4)).max(1e-4);
        let way = |along: Vec3, scale: f32| (along * scale.signum()).reject_from_normalized(spot.normal).normalize_or_zero();
        vec![Plane { share: 1.0, uv: spot.uv * scale, right: way(spot.along[0], scale.x), up: way(-spot.along[1], scale.y), part: spot.wide / metres, metres }]
    }

    /// The color as a screen shows it, and how much of what lies behind is hidden. `back` goes to the eye.
    pub fn seen(&self, spot: &Spot, back: Vec3, lamps: [Vec3; 2]) -> Vec4 {
        let (look, maps) = (&self.look, &self.maps);
        let planes = self.planes(spot);
        let map = |map: &Option<Map>| map.as_ref().map(|map| read(map, &planes, 1.0));
        let part = |of: &Option<Map>| map(of).map_or(1.0, |read| read.x);

        let linear = |rgb: Vec3| Vec4::from(Color::from(rgb.extend(1.0)).linear()).truncate();
        let mut color = linear(look.base_color.truncate()) * map(&maps.color).map_or(Vec3::ONE, Vec4::truncate) * spot.color;
        let (mut occlusion, mut roughness, mut metallic) = (part(&maps.occlusion), look.roughness * part(&maps.roughness), look.metallic * part(&maps.metallic));
        if let Some(orm) = map(&maps.orm) {
            (occlusion, roughness, metallic) = (occlusion * orm.x, roughness * orm.y, metallic * orm.z);
        }
        occlusion = 1.0 + (occlusion - 1.0) * look.occlusion;

        let mut leans = Vec3::ZERO;
        if let Some(normal) = &maps.normal {
            leans += lean(normal, &planes, 1.0) * look.normal_strength;
        } else if let Some(height) = &maps.height {
            for plane in &planes {
                let step = plane.part.max(1.0 / LARGEST as f32);
                let read = |at: Vec2| height.at(at, plane.part).x;
                let slope = |way: Vec2| (read(plane.uv + way * step) - read(plane.uv - way * step)) / (2.0 * step);
                let depth = if look.displacement.depth > 0.0 { look.displacement.depth / plane.metres } else { 0.02 };
                let deep = depth * plane.share * if look.has_relief() { 1.0 } else { look.normal_strength };
                leans -= (plane.right * slope(Vec2::X) - plane.up * slope(Vec2::Y)) * deep;
            }
        }
        // The planes of what has a size in meters of its own.
        let tiles = |tile: f32| planes.first().map_or(1.0, |plane| plane.metres) / tile.max(1e-4);
        let detail = &look.detail;
        if let Some(normal) = &maps.detail_normal {
            leans += lean(normal, &planes, tiles(detail.tile_size)) * detail.strength;
        }
        if let Some(rough) = &maps.detail_roughness {
            let rough = read(rough, &planes, tiles(detail.tile_size)).x;
            roughness *= 1.0 + (rough - 1.0) * detail.strength;
        }
        let mut normal = (spot.normal + leans).normalize_or(spot.normal);

        let mut worn = 0.0;
        if let Some(wear) = &self.wear {
            let tiles = tiles(wear.tile);
            let (order, shape) = (read(&wear.order, &planes, tiles), read(&wear.shape, &planes, tiles));
            let amount = look.wear.amount.clamp(0.0, 1.0);
            let uneven: f32 = planes.iter().map(|plane| wear_variation(plane, tiles) * plane.share).sum();
            let amount = amount * (0.8 + 0.45 * uneven).clamp(0.0, 1.0);
            let low = 1.0 - (spot.above / 0.5).clamp(0.0, 1.0);
            let high = smoothstep(0.2, 0.8, normal.y);
            let places = [
                ((2.0 * order.x - 1.0).max(0.0), order.x * 0.667, 1.0),
                (order.y, order.y, spot.edge),
                (order.z, order.z, smoothstep(0.1, 0.4, spot.joint)),
                (order.w, order.w, low),
                (shape.w, shape.w, high),
            ];
            let near = 1.0 - smoothstep(WEAR_SEEN[0], WEAR_SEEN[1], spot.wide / wear.finest.max(1e-6));
            let shows = places.map(|(order, mean, share)| {
                let amount = share * amount;
                let one = smoothstep(1.0 - amount, 1.0 + WEAR_SOFT - amount, order);
                let far = (2.0 * mean * amount).min(1.0);
                far + (one - far) * near
            });
            let most = shows.into_iter().fold(0.0, f32::max);
            worn = most * (2.0 * shape.z).min(1.0);
            let bare = read(&wear.look, &planes, tiles);
            color = color.lerp(bare.truncate(), worn);
            roughness += (bare.w - roughness) * worn;
            let lost = (1.0 - near) * worn * 0.03;
            roughness = (roughness.powi(4) + 2.0 * lost).sqrt().sqrt().min(1.0);
            metallic += ((2.0 * shape.z - 1.0).max(0.0) - metallic) * worn;
            let lean: Vec3 = planes.iter().map(|plane| (plane.right * (shape.x * 2.0 - 1.0) + plane.up * (shape.y * 2.0 - 1.0)) * plane.share).sum();
            normal = (normal + lean * most).normalize_or(normal);
        }

        let hides = if look.glass.opacity < 1.0 { look.glass.opacity } else { look.sheer.covers() }.clamp(0.0, 1.0);
        if look.unlit {
            return Vec4::from(Color::from(color.extend(1.0)).srgb()).truncate().clamp(Vec3::ZERO, Vec3::ONE).extend(hides);
        }
        let (mut roughness, metallic) = (roughness.clamp(0.03, 1.0), metallic.clamp(0.0, 1.0));
        let mut coat_roughness = look.coat.roughness;
        if self.rain {
            // The response of a surface exposed to the rain, as in the material kernel.
            let caught = (smoothstep(-0.3, 0.0, spot.normal.y) + 2.0 * smoothstep(0.0, 0.7, spot.normal.y)) / 3.0;
            let soaks = look.weather.soaks.unwrap_or_else(|| ((roughness - 0.5) / 0.4).clamp(0.0, 1.0));
            let kept = 0.6 * soaks.clamp(0.0, 1.0) * (1.0 - metallic) * caught;
            color = color * (1.0 - kept) / (Vec3::ONE - kept * color.clamp(Vec3::ZERO, Vec3::ONE));
            let film = (roughness * 0.4).max(0.08);
            roughness += (film.min(roughness) - roughness) * caught;
            let coat_film = (coat_roughness * 0.5).max(0.08);
            coat_roughness += (coat_film.min(coat_roughness) - coat_roughness) * caught;
            normal = normal.lerp(spot.normal, 0.55 * caught).normalize_or(normal);
        }
        let facing = normal.dot(back).clamp(0.0, 1.0);
        let rim = (1.0 - facing).powi(5);
        let mirrored = |normal: Vec3| 2.0 * normal.dot(back) * normal - back;
        // Threads at a slant hide more, and glass mirrors more there.
        let hides = hides + (1.0 - hides) * if look.glass.opacity < 1.0 { rim } else { 0.6 * (1.0 - facing).powi(2) * f32::from(u8::from(hides > 0.0)) };

        let shade = if spot.is_inside { 0.35 } else { 1.0 };
        // Light goes round a corner of skin.
        let soft = if look.skin.depth > 0.0 { 0.25 } else { 0.0 };
        let lit = ((normal.dot(lamps[0]) + soft) / (1.0 + soft)).max(0.0) * 0.95 + (normal.dot(lamps[1])).max(0.0) * 0.25 + 0.24 + 0.1 * normal.y;
        let straight = Vec3::splat(0.04).lerp(color, metallic);
        let mirrors = straight + (Vec3::splat(1.0 - roughness).max(straight) - straight) * rim;
        let mut light = color * (1.0 - metallic) * lit * occlusion + mirrors * room(mirrored(normal), lamps, roughness) * occlusion;
        let fabric = &look.fabric;
        if fabric.fuzz > 0.0 {
            light += color.powf(0.7).lerp(Vec3::splat(0.8), fabric.fuzz_tint) * fabric.fuzz * (1.0 - facing).powi(3) * 0.7 * (1.0 - worn);
        }
        let coat = look.coat.strength.clamp(0.0, 1.0) * (1.0 - worn);
        if coat > 0.0 {
            let gives = coat * (0.04 + 0.96 * (1.0 - spot.normal.dot(back).clamp(0.0, 1.0)).powi(5));
            light = light * (1.0 - gives) + gives * room(mirrored(spot.normal), lamps, coat_roughness);
        }
        light *= shade;
        light += linear(look.emission.color) * look.emission.strength * map(&maps.emissive).map_or(Vec3::ONE, Vec4::truncate);
        // What is brighter than white gets there slowly.
        let light = light / (1.0 + 0.18 * light) * 1.1;
        Vec4::from(Color::from(light.extend(hides)).srgb()).clamp(Vec4::ZERO, Vec4::ONE)
    }
}

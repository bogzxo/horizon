//! From material components to the numbers an instance carries.
//!
//! Equal materials share a place in the material list, and instances whose slots look the same share a run
//! of `instance_materials`. A place that is given back may be used again in the same frame: the lists and the
//! instances that point into them are uploaded together.
//!
//! A material keeps its place while its textures come in other sizes: [`MaterialTable::follow`] writes the entry again where
//! it is. So nobody has to look at the thousands of trees that have it, and an instance only counts as changed, for shadows
//! and light, when it really looks like something else.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bytemuck::{Zeroable, cast};

use crate::assets3d::TextureKind::{Color as Colors, Data, Normal};
use crate::assets3d::{AssetPath, CookId, Lost, TextureFile, TextureSource, WearPart, WearRecipe};
use crate::components3d::{GroundPart3D, LayerFrom3D, Material3D, MaterialWear3D, Materials3D, Terrain3D, TerrainLayer3D, Weave3D};
use crate::core::Color;
use crate::nature::SurfaceType;
use crate::render3d::material::PrototypePreset;
use crate::render3d::nanite::gpu::*;
use crate::render3d::nanite::mesh3d::import::ImportedMaterial;
use crate::scene::Entity;

use super::textures::{TextureTable, TextureUse, Used};

/// The bytes of a [`GpuMaterial`], which unlike its floats can be a key.
type Bytes = [u32; 32];

/// What a place is found by: a material without the handles of its maps, and which pictures those are.
type Key = (Bytes, [Option<CookId>; 4]);

/// A material as the renderer gets it, and the pictures behind its maps. One that the renderer doesn't have yet
/// counts as none, because its arrival is a change that everybody sees.
pub(super) struct Dressed {
    material: GpuMaterial,
    pictures: [Option<CookId>; 4],
    /// Of ground, whose own entry holds their places.
    layers: Option<Box<[Option<Dressed>; 4]>>,
    /// What a kernel reads beside the material.
    more: Option<Box<More>>,
}

/// An entry of its own for a [`GpuMaterialMore`], which is as large as a material and has its maps in the same places.
struct More {
    kernel: u32,
    response: u32,
    entry: GpuMaterialMore,
    pictures: [Option<CookId>; 4],
    /// The material on top.
    layer: Option<Dressed>,
    /// An entry for a [`GpuWear`].
    wear: Option<Dressed>,
}

impl From<GpuMaterial> for Dressed {
    fn from(material: GpuMaterial) -> Self {
        Self { material, pictures: [None; 4], layers: None, more: None }
    }
}

impl Dressed {
    fn key(&self) -> Key {
        let mut bare = self.material;
        for (map, picture) in
            [&mut bare.base_color_map, &mut bare.normal_map, &mut bare.orm_map, &mut bare.emissive_map]
                .into_iter()
                .zip(&self.pictures)
        {
            if picture.is_some() {
                *map = 0;
            }
        }
        (cast(bare), self.pictures)
    }
}

struct Run {
    materials: Box<[u32]>,
    start: u32,
    users: u32,
}

pub(super) struct MaterialTable {
    pub materials: Vec<GpuMaterial>,
    pub instance_materials: Vec<u32>,
    /// Of `instance_materials` and of `materials`, another number each time that the list changes.
    pub versions: [u64; 2],
    /// The version of the textures whose handles are in `materials`.
    followed: Option<u32>,
    users: Vec<u32>,
    /// What each place is found by.
    keys: Vec<Key>,
    /// The places whose numbers are in the entry of each place, which it keeps for as long as it is there.
    holds: Vec<Vec<u32>>,
    places: HashMap<Key, u32>,
    free_places: Vec<u32>,
    runs: Vec<Run>,
    by_materials: HashMap<Box<[u32]>, u32>,
    free_runs: Vec<u32>,
    /// Starts of unused runs, by their length.
    gaps: Vec<Vec<u32>>,
    scratch: Vec<u32>,
}

/// One that no list of any scene had before, so two scenes never mean different lists by the same number.
fn new_version() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

impl Default for MaterialTable {
    fn default() -> Self {
        Self {
            materials: vec![],
            instance_materials: vec![],
            versions: [new_version(), new_version()],
            followed: None,
            users: vec![],
            keys: vec![],
            holds: vec![],
            places: HashMap::new(),
            free_places: vec![],
            runs: vec![],
            by_materials: HashMap::new(),
            free_runs: vec![],
            gaps: vec![],
            scratch: vec![],
        }
    }
}

/// Names a run of `instance_materials`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RunId(u32);

impl MaterialTable {
    pub fn acquire(&mut self, materials: impl Iterator<Item = impl Into<Dressed>>) -> RunId {
        let mut wanted = std::mem::take(&mut self.scratch);
        wanted.clear();
        for material in materials {
            let place = self.place(material.into());
            wanted.push(place);
        }
        let id = match self.by_materials.get(&wanted[..]) {
            Some(id) => {
                let id = *id;
                // The run holds its materials already.
                wanted.iter().for_each(|place| self.give_back(*place));
                self.runs[id as usize].users += 1;
                id
            }
            None => self.new_run(&wanted),
        };
        self.scratch = wanted;
        RunId(id)
    }

    pub fn release(&mut self, RunId(id): RunId) {
        let run = &mut self.runs[id as usize];
        run.users -= 1;
        if run.users > 0 {
            return;
        }
        let materials = std::mem::take(&mut run.materials);
        let length = materials.len();
        if self.gaps.len() <= length {
            self.gaps.resize(length + 1, vec![]);
        }
        self.gaps[length].push(run.start);
        self.free_runs.push(id);
        self.by_materials.remove(&materials);
        materials.iter().for_each(|place| self.give_back(*place));
    }

    /// Writes the new handles of pictures that came in another size, before anybody is looked at. Whoever has a picture that
    /// came or went is told apart from that, see [`TextureTable::changed_since`].
    pub fn follow(&mut self, textures: &TextureTable) {
        if self.followed.replace(textures.version) == Some(textures.version) {
            return;
        }
        let mut differs = false;
        for ((material, (_, pictures)), users) in self.materials.iter_mut().zip(&self.keys).zip(&self.users) {
            if *users == 0 {
                continue;
            }
            let maps = [&mut material.base_color_map, &mut material.normal_map, &mut material.orm_map, &mut material.emissive_map];
            for (map, picture) in maps.into_iter().zip(pictures) {
                let handle = picture.map_or(0, |picture| textures.handle_of(picture));
                if handle != 0 && *map != handle {
                    (*map, differs) = (handle, true);
                }
            }
        }
        if differs {
            self.versions[1] = new_version();
        }
    }

    /// `GpuInstance::material_base`.
    pub fn base(&self, RunId(id): RunId) -> u32 {
        self.runs[id as usize].start
    }

    /// [`raster_flags`] for a run.
    pub fn raster_flags(
        &self,
        RunId(id): RunId,
        cooked: impl Fn(usize) -> bool,
        outlined: impl Fn(usize) -> bool,
        share: impl Fn(usize) -> f32,
    ) -> u32 {
        raster_flags(self.runs[id as usize].materials.iter().map(|place| &self.materials[*place as usize]), cooked, outlined, share)
    }

    /// Whether a material of the run lets light through.
    pub fn has_glass(&self, RunId(id): RunId) -> bool {
        let class = |place: &u32| self.materials[*place as usize].shader_class;
        self.runs[id as usize].materials.iter().any(|place| class(place) == CLASS_GLASS)
    }

    /// What shows of an instance with this run, for the grass on it: of ground with layers the one that is `part`, or its base, and of
    /// anything else the first material. `None` where the ground has no material.
    pub fn earth(&self, RunId(id): RunId, part: u8) -> Option<u32> {
        let run = &self.runs[id as usize].materials;
        let grounds = run.iter().map(|place| &self.materials[*place as usize]);
        let Some(ground) = grounds.into_iter().find(|material| material.shader_class == CLASS_GROUND) else {
            return run.first().copied();
        };
        let layers = [ground.reserved[usize::from(part).min(3)], ground.reserved[0]];
        layers.into_iter().find(|layer| *layer >= 0.0).map(|layer| layer as u32)
    }

    /// Whether a material that [`earth`](Self::earth) gave is that of real ground: a layer of one, or anything with a picture of its
    /// colour. Prototype blocks and plain colours are none.
    pub fn is_real_ground(&self, RunId(id): RunId, earth: u32) -> bool {
        let run = &self.runs[id as usize].materials;
        self.materials[earth as usize].base_color_map != 0
            || run.iter().any(|place| self.materials[*place as usize].shader_class == CLASS_GROUND)
    }

    fn new_run(&mut self, materials: &[u32]) -> u32 {
        let start = self.gaps.get_mut(materials.len()).and_then(Vec::pop).unwrap_or_else(|| {
            let start = self.instance_materials.len();
            self.instance_materials.resize(start + materials.len(), 0);
            start as u32
        });
        self.instance_materials[start as usize..][..materials.len()].copy_from_slice(materials);
        self.versions[0] = new_version();
        let run = Run { materials: materials.into(), start, users: 1 };
        let id = match self.free_runs.pop() {
            Some(id) => {
                self.runs[id as usize] = run;
                id
            }
            None => {
                self.runs.push(run);
                self.runs.len() as u32 - 1
            }
        };
        self.by_materials.insert(materials.into(), id);
        id
    }

    fn place(&mut self, mut dressed: Dressed) -> u32 {
        let mut holds = vec![];
        if let Some(layers) = dressed.layers.take() {
            let layers = layers.map(|layer| layer.map(|layer| self.place(layer)));
            // A float has whole numbers up to 16 million.
            dressed.material.reserved = layers.map(|place| place.map_or(-1.0, |place| place as f32));
            holds.extend(layers.into_iter().flatten());
        }
        if let Some(more) = dressed.more.take() {
            let More { kernel, response, mut entry, pictures, layer, wear } = *more;
            let [layer, wear] = [layer, wear].map(|other| other.map(|other| self.place(other)));
            [entry.layer, entry.wear] = [layer, wear].map(|place| place.map_or(-1.0, |place| place as f32));
            let place = self.hold(Dressed { pictures, ..GpuMaterial::from(entry).into() }, layer.into_iter().chain(wear).collect());
            dressed.material = dressed.material.with_more(kernel, response, place);
            holds.push(place);
        }
        self.hold(dressed, holds)
    }

    /// A place for an entry that has the numbers of the places in `holds`.
    fn hold(&mut self, dressed: Dressed, holds: Vec<u32>) -> u32 {
        let (key, material) = (dressed.key(), dressed.material);
        if let Some(place) = self.places.get(&key) {
            let place = *place;
            self.users[place as usize] += 1;
            let here = &mut self.materials[place as usize];
            if *here != material {
                // A picture has another size and so another handle.
                *here = material;
                self.versions[1] = new_version();
            }
            // The entry holds them already.
            holds.into_iter().for_each(|held| self.give_back(held));
            return place;
        }
        self.versions[1] = new_version();
        let place = match self.free_places.pop() {
            Some(place) => {
                self.materials[place as usize] = material;
                self.keys[place as usize] = key;
                self.users[place as usize] = 1;
                self.holds[place as usize] = holds;
                place
            }
            None => {
                self.materials.push(material);
                self.keys.push(key);
                self.users.push(1);
                self.holds.push(holds);
                self.materials.len() as u32 - 1
            }
        };
        self.places.insert(key, place);
        place
    }

    fn give_back(&mut self, place: u32) {
        let users = &mut self.users[place as usize];
        *users -= 1;
        if *users == 0 {
            self.places.remove(&self.keys[place as usize]);
            self.free_places.push(place);
            std::mem::take(&mut self.holds[place as usize]).into_iter().for_each(|held| self.give_back(held));
        }
    }
}

/// Gives a material its maps: base colour, normal, ORM and emission. `uses` gets each one it took. `tile_size` is what one
/// repeat covers at a scale of 1.
fn with_maps(
    mut to: GpuMaterial,
    maps: [Option<TextureUse>; 4],
    metres: f32,
    textures: &TextureTable,
    uses: &mut Vec<Used>,
) -> Dressed {
    let repeats = to.uv_scale[0].abs().min(to.uv_scale[1].abs()).max(1e-3);
    // From three sides it lies in metres of the world.
    let metres = if to.flags & MATERIAL_TRIPLANAR != 0 { 1.0 } else { metres } / repeats;
    uses.extend(maps.iter().flatten().map(|texture| Used { texture: *texture, metres }));
    let [base_color, normal, orm, emissive] = maps.map(|map| map.map_or(0, |map| textures.handle(map)));
    (to.base_color_map, to.normal_map, to.orm_map, to.emissive_map) = (base_color, normal, orm, emissive);
    Dressed { pictures: maps.map(|map| textures.shown(map?)), ..to.into() }
}

/// The material that a model came with on a slot, and the pictures that its maps count in.
pub(super) type FromModel<'a> = Option<(&'a ImportedMaterial, &'a [TextureFile])>;

/// A component's material and its textures. `model` is what it stands in for, `files` has the material of its layer, and `metres` is what
/// one repeat of its texture coordinates covers.
pub(super) fn textured(
    from: &Material3D,
    model: FromModel,
    files: Option<&Materials3D>,
    metres: f32,
    textures: &mut TextureTable,
    uses: &mut Vec<Used>,
) -> Dressed {
    let model = model.filter(|_| from.model_maps);
    let file = |own: &AssetPath, map: fn(&ImportedMaterial) -> Option<usize>| {
        let (material, files) = model.filter(|_| own.is_empty())?;
        files.get(map(material)?)
    };
    // The surface of a normal map alone has no metal and no roughness, so the model's own comes first.
    let maps = &from.maps;
    let own_surface = [&maps.orm, &maps.occlusion, &maps.roughness, &maps.metallic].into_iter().find(|path| !path.is_empty());
    let surface = file(own_surface.unwrap_or(&maps.orm), |model| model.orm_map);
    let own_normal = if maps.normal.is_empty() { &maps.height } else { &maps.normal };
    let maps = [
        match file(&maps.base_color, |model| model.base_color_map) {
            Some(file) => textures.file(file),
            None => textures.named(&maps.base_color, from.base_color_kind()),
        },
        match file(own_normal, |model| model.normal_map) {
            Some(file) => textures.file(file),
            None => from.normal_source().and_then(|source| textures.source(source, Normal)),
        },
        match surface {
            Some(file) => textures.file(file),
            None => from.surface_map().and_then(|source| textures.source(source, Data)),
        },
        match file(&maps.emissive, |model| model.emissive_map) {
            Some(file) => textures.file(file),
            None => textures.named(&maps.emissive, Colors),
        },
    ];
    let mut material = material(from);
    let repeat = if from.tile_size > 0.0 { from.tile_size } else { metres / from.uv_scale.abs().min_element().max(1e-3) };
    material.normal_scale = from.slope(repeat);
    let mut dressed = with_maps(material, maps, metres, textures, uses);
    dressed.more = more(from, material.list(), files, metres, textures, uses).map(Box::new);
    dressed
}

/// How much longer the highlight gets across the threads. Only those that lie flat over several others do that.
fn stretch(weave: Weave3D) -> f32 {
    match weave {
        Weave3D::Satin => 0.7,
        Weave3D::Twill => 0.3,
        _ => 0.0,
    }
}

/// What a kernel has to know of a material whose own class is `class`. `None` if the shader of its class does.
fn more(from: &Material3D, class: u32, files: Option<&Materials3D>, metres: f32, textures: &mut TextureTable, uses: &mut Vec<Used>) -> Option<More> {
    if ![CLASS_STANDARD, CLASS_CLEARCOAT].contains(&class) {
        return None;
    }
    let Material3D { displacement, detail, layer, fabric, sheer, skin, brushed, .. } = from;
    let response = match () {
        () if skin.depth > 0.0 => CLASS_SKIN,
        () if from.is_fabric() => CLASS_FABRIC,
        () if brushed.strength > 0.0 => CLASS_BRUSHED,
        () => class,
    };
    let on_top = files.and_then(|files| files.get(&layer.material)).filter(|_| layer.amount > 0.0);
    let has_detail = detail.strength > 0.0 && !(detail.normal.is_empty() && detail.roughness.is_empty());
    let (relief, fine) = (from.has_relief(), has_detail || fabric.weave != Weave3D::None);
    let recipe = from.wear.recipe(from.surface);
    if response == class && !relief && !fine && on_top.is_none() && recipe.is_none() {
        return None;
    }
    // From three sides the plane of a map is in meters already.
    let wide = if from.tile_size > 0.0 || !metres.is_finite() { 1.0 } else { metres };
    let repeat = if from.tile_size > 0.0 { from.tile_size } else { wide / from.uv_scale.abs().min_element().max(1e-3) };
    let mut map = |path: &AssetPath, kind, metres: f32, needed: bool| {
        // Whoever asks for a texture has to give it back.
        let texture = if needed { textures.named(path, kind)? } else { return None };
        uses.push(Used { texture, metres });
        Some(texture)
    };
    let maps = [
        map(&from.maps.height, Data, repeat, relief),
        map(&detail.normal, Normal, detail.tile_size, has_detail),
        map(&detail.roughness, Data, detail.tile_size, has_detail),
        map(&layer.mask, Data, repeat, on_top.is_some()),
    ];
    let [height_map, detail_normal_map, detail_roughness_map, layer_mask] = maps.map(|map| map.map_or(0, |map| textures.handle(map)));
    let entry = GpuMaterialMore {
        layer_amount: layer.amount,
        layer_sharpness: layer.sharpness,
        layer_from: layer.from as u32 as f32,
        layer_reach: match layer.from {
            _ if layer.reach > 0.0 => layer.reach,
            LayerFrom3D::Edges => 0.02,
            _ => 0.5,
        },
        relief_depth: if relief { displacement.depth } else { 0.0 },
        coverage: sheer.covers(),
        detail_normal: detail.strength,
        detail_roughness: detail.strength,
        detail_tiles: [wide / detail.tile_size.max(1e-4); 2],
        threads: [wide / fabric.thread.max(1e-5); 2],
        fuzz: fabric.fuzz,
        fuzz_tint: fabric.fuzz_tint,
        height_map,
        detail_normal_map,
        detail_roughness_map,
        layer_mask,
        skin_depth: skin.depth,
        oil: skin.oil,
        weave: fabric.weave as u32,
        angle: brushed.angle.to_radians(),
        stretch: if response == CLASS_BRUSHED { brushed.strength } else { stretch(fabric.weave) },
        through: from.translucency.clamp(0.0, 1.0),
        uneven: fabric.uneven.clamp(0.0, 1.0),
        ..Default::default()
    };
    let wear = recipe.map(|recipe| worn(&from.wear, recipe.into(), wide, textures, uses));
    // The layer has no layer of its own, so nothing goes round in a circle.
    let on_top = on_top.map(|over| {
        let mut look = Cow::Borrowed(over.as_ref());
        if !look.wear.effects.is_empty() {
            look.to_mut().wear = MaterialWear3D::default();
        }
        soaking(made(textured(&look, None, None, metres, textures, uses), Some(over.surface)), over)
    });
    let pictures = maps.map(|map| textures.shown(map?));
    let has_layer = on_top.is_some() || wear.is_some();
    Some(More { kernel: kernel_of(relief, fine, has_layer), response, entry, pictures, layer: on_top, wear })
}

/// The entry for the wear of a material whose texture coordinates go `wide` meters with a step of 1. How worn it is changes nothing
/// but one number in it.
fn worn(from: &MaterialWear3D, recipe: Arc<WearRecipe>, wide: f32, textures: &mut TextureTable, uses: &mut Vec<Used>) -> Dressed {
    let tile = recipe.tile;
    let maps = [(WearPart::Look, Colors), (WearPart::Order, Data), (WearPart::Shape, Data)].map(|(part, kind)| {
        let texture = textures.source(TextureSource::Wear { recipe: recipe.clone(), part }, kind)?;
        uses.push(Used { texture, metres: tile });
        Some(texture)
    });
    let [look_map, order_map, shape_map] = maps.map(|map| map.map_or(0, |map| textures.handle(map)));
    let [look, order, shape] = maps.map(|map| textures.shown(map?));
    let entry = GpuWear {
        amount: from.amount.clamp(0.0, 1.0),
        edge: 0.02,
        low: 0.5,
        roughen: 0.03,
        tiles: [wide / tile; 2],
        finest: recipe.finest() / tile,
        look_map,
        order_map,
        shape_map,
        ..GpuWear::zeroed()
    };
    Dressed { pictures: [look, order, shape, None], ..GpuMaterial::from(entry).into() }
}

/// A surface whose material itself says how much water it takes in.
pub(super) fn soaking(mut from: Dressed, of: &Material3D) -> Dressed {
    if let Some(soaks) = of.weather.soaks {
        from.material = from.material.soaking(soaks);
    }
    from
}

/// A surface on which something grows. `growth` is the number that `growth.wgsl` finds it by, and part of what the material is found by,
/// so the same material without it stays as it is. Only what a kernel can show takes it: glass, leaves and light without shading
/// stay bare.
pub(super) fn grown(mut from: Dressed, growth: u32) -> Dressed {
    let class = from.material.list();
    if growth == 0 || ![CLASS_STANDARD, CLASS_CLEARCOAT].contains(&class) {
        return from;
    }
    let bare = || More { kernel: KERNEL_LAYER, response: class, entry: GpuMaterialMore::default(), pictures: [None; 4], layer: None, wear: None };
    let more = from.more.get_or_insert_with(|| Box::new(bare()));
    more.kernel = with_layer(more.kernel);
    more.entry.growth = growth;
    from
}

/// Ground with its layers and their textures.
pub(super) fn ground(from: &GroundLook, textures: &mut TextureTable, uses: &mut Vec<Used>) -> Dressed {
    let Terrain3D { mask, size, center, sharpness, .. } = &from.ground;
    let size = size.abs().max(glam::Vec2::splat(1e-3));
    let to = GpuMaterial {
        metallic: sharpness.clamp(0.0, 1.0),
        clearcoat: center.x,
        clearcoat_roughness: center.y,
        uv_scale: size.recip().into(),
        shader_class: CLASS_GROUND,
        flags: if from.ground.vertex_colors { MATERIAL_VERTEX_MASK } else { 0 },
        ..Default::default()
    };
    // `with_maps` takes a scale of the UVs for repeats, and here a repeat is the whole mask.
    let mut ground = with_maps(to, [textures.named(mask, Data), None, None, None], 1.0, textures, uses);
    let mut layer = |from: &TerrainLayer3D| {
        let base_color = glam::Vec4::from(Color::from(from.base_color).linear());
        let lost = match from.surface_map().and_then(|source| source.lost()) {
            None | Some(Lost::Roughness) => 0.0,
            Some(Lost::Alpha) => 1.0,
            Some(Lost::Green) => 2.0,
        };
        let to = GpuMaterial {
            base_color: base_color.into(),
            metallic: if from.orm_map.is_empty() { 0.0 } else { 1.0 },
            roughness: from.roughness,
            normal_scale: from.normal_strength,
            uv_scale: [1.0 / from.tile_size.abs().max(1e-3); 2],
            flags: MATERIAL_TRIPLANAR,
            clearcoat: from.steep()[0],
            clearcoat_roughness: from.steep()[1],
            emissive: from.altitude_numbers(),
            reserved: [
                if from.height_map.is_empty() { 0.0 } else { from.height },
                lost,
                from.variation,
                if from.has_variants() { 2.0 } else { f32::from(from.scatter) },
            ],
            ..Default::default()
        };
        let maps = [
            from.map(&from.base_color_map).and_then(|source| textures.source(source, Colors)),
            from.map(&from.normal_map).and_then(|source| textures.source(source, Normal)),
            from.surface_map().and_then(|source| textures.source(source, Data)),
            None,
        ];
        let is_coming = maps[0].is_some_and(|map| textures.is_coming(map));
        let dressed = made(with_maps(to, maps, 1.0, textures, uses), Some(from.surface));
        // Without its colors it would lie there white, like snow. Until they come one sees the ground below it.
        Some(dressed).filter(|_| !is_coming || from.paint == GroundPart3D::Base)
    };
    ground.layers = Some(Box::new(from.layers.each_ref().map(|from| from.as_ref().and_then(&mut layer))));
    ground
}

/// A `Terrain3D` and its layers, to see when they change.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct GroundLook {
    pub ground: Terrain3D,
    layers: [Option<TerrainLayer3D>; 4],
}

impl GroundLook {
    /// Of an entity that may have one.
    pub fn of(entity: &Entity) -> Option<Self> {
        let ground = entity.enabled_components::<Terrain3D>().next()?.clone();
        Some(Self { ground, layers: Terrain3D::layers(entity).map(|layer| layer.cloned()) })
    }

    /// Whether [`of`](Self::of) would still say the same.
    pub fn is_of(look: Option<&Self>, entity: &Entity) -> bool {
        match (look, entity.enabled_components::<Terrain3D>().next()) {
            (None, None) => true,
            (Some(look), Some(ground)) => {
                look.ground == *ground && look.layers.each_ref().map(Option::as_ref) == Terrain3D::layers(entity)
            }
            _ => false,
        }
    }
}

/// A surface that takes in as much water as this does. One that nobody knows is judged by its roughness.
pub(super) fn made(mut from: Dressed, of: Option<SurfaceType>) -> Dressed {
    if let Some(of) = of.and_then(SurfaceType::known) {
        from.material = from.material.soaking(of.facts().soaks);
    }
    from
}

/// A material of a figure whose hair has this linear color, see [`GpuMaterial::dyed`].
pub(super) fn dyed(mut from: Dressed, color: [f32; 3], is_painted: bool) -> Dressed {
    from.material = from.material.dyed(color, is_painted);
    from
}

/// A surface that so much of no rain has reached yet, as it was inside something a moment ago.
pub(super) fn dry_until(mut from: Dressed, dry: f32) -> Dressed {
    if dry > 0.0 {
        from.material = from.material.keeping_dry(dry);
    }
    from
}

/// Which rasteriser an instance with these materials needs and whether it has leaves, as bits of `GpuInstance::flags`. `cooked` says of a
/// slot whether its clusters were cooked for the one for alpha-tested and two-sided materials, and `outlined` whether its triangles end
/// where the holes begin. Such leaves need no look at their picture where they are small. `share` is the part of the surface that a slot
/// has, or 1 where nobody knows.
pub(super) fn raster_flags<'a>(
    materials: impl Iterator<Item = &'a GpuMaterial> + Clone,
    cooked: impl Fn(usize) -> bool,
    outlined: impl Fn(usize) -> bool,
    share: impl Fn(usize) -> f32,
) -> u32 {
    let materials = || materials.clone().enumerate();
    let two_sided = |material: &GpuMaterial| material.flags & MATERIAL_TWO_SIDED != 0;
    let force = materials().any(|(slot, m)| (m.alpha_cutoff > 0.0 || two_sided(m)) && !cooked(slot));
    let mut masked = materials().filter(|(slot, _)| force || cooked(*slot)).peekable();
    let solid = masked.peek().is_some() && masked.all(|(slot, m)| two_sided(m) && (m.alpha_cutoff <= 0.0 || outlined(slot)));
    let mut flags = if force { INSTANCE_NO_CONE | INSTANCE_FORCE_MASKED } else { 0 };
    flags |= if solid { INSTANCE_NO_HOLES } else { 0 };
    // What is two-sided without holes was cooked as leaves. Anything else is a plant if light comes through at least a third of
    // its surface, as a big trunk under a thin crown is still a tree. A house with a net at its window isn't one.
    let through = materials().filter(|(_, m)| m.shader_class == CLASS_FOLIAGE);
    let leaves = solid || through.map(|(slot, _)| share(slot)).sum::<f32>() >= 1.0 / 3.0;
    flags |= if leaves { INSTANCE_LEAVES } else { 0 };
    flags
}

/// Whether the holes of a slot are where its model has them, so that triangles which end at those can do without a picture. A scene
/// has the alpha of a colour as one of 256 steps, so what is taken over from a model can be half a step off.
pub(super) fn keeps_holes(from: Option<&Material3D>, model: Option<&ImportedMaterial>) -> bool {
    let same = |from: &Material3D, model: &ImportedMaterial| {
        from.model_maps
            && from.maps.base_color.is_empty()
            && from.tile_size <= 0.0
            && (from.alpha_cutout, from.uv_scale) == (model.alpha_cutout, model.uv_scale)
            && (from.base_color.w - model.base_color.w).abs() < 1.0 / 500.0
    };
    from.is_none_or(|from| model.is_some_and(|model| same(from, model)))
}

/// The material a model came with and its textures. Its colours are linear already.
pub(super) fn imported(
    from: &ImportedMaterial,
    files: &[TextureFile],
    metres: f32,
    textures: &mut TextureTable,
    uses: &mut Vec<Used>,
) -> Dressed {
    let maps = [from.base_color_map, from.normal_map, from.orm_map, from.emissive_map];
    let maps = maps.map(|map| textures.file(files.get(map?)?));
    with_maps(material_of(from), maps, metres, textures, uses)
}

/// The material a model came with, without its textures. Programs that draw a model without a scene take it from here too, so that a
/// leaf is a leaf in all of them.
pub fn material_of(from: &ImportedMaterial) -> GpuMaterial {
    let class = class(from.unlit, from.opacity, from.clearcoat, from.translucency);
    GpuMaterial {
        base_color: from.base_color.into(),
        emissive: (from.emissive * from.emissive_strength).into(),
        alpha_cutoff: from.alpha_cutout,
        metallic: from.metallic,
        roughness: from.roughness,
        normal_scale: from.normal_strength,
        occlusion: from.occlusion,
        clearcoat: from.clearcoat,
        clearcoat_roughness: from.clearcoat_roughness,
        uv_scale: from.uv_scale.into(),
        shader_class: class,
        flags: if from.two_sided { MATERIAL_TWO_SIDED } else { 0 } | if from.unlit { MATERIAL_SHOWN } else { 0 },
        opacity: from.opacity,
        ior: from.ior,
        // Glass has something else there.
        reserved: [if class == CLASS_GLASS { from.filled } else { from.translucency }, 0.0, 0.0, 0.0],
        ..Default::default()
    }
}

fn class(unlit: bool, opacity: f32, clearcoat: f32, translucency: f32) -> u32 {
    if unlit {
        CLASS_UNLIT
    } else if opacity < 1.0 {
        CLASS_GLASS
    } else if translucency > 0.0 {
        CLASS_FOLIAGE
    } else if clearcoat > 0.0 {
        CLASS_CLEARCOAT
    } else {
        CLASS_STANDARD
    }
}

/// Without the maps. Colours in documents and scripts are sRGB, and those of the renderer are linear.
fn material(from: &Material3D) -> GpuMaterial {
    let flag = |on: bool, bit: u32| if on { bit } else { 0 };
    let base_color = glam::Vec4::from(Color::from(from.base_color).linear());
    let emissive = glam::Vec4::from(Color::from(from.emission.color.extend(1.0)).linear()).truncate();
    // Cloth and skin have a light of their own, and their translucency goes there.
    let translucency = if from.is_fabric() || from.skin.depth > 0.0 { 0.0 } else { from.translucency.clamp(0.0, 1.0) };
    let is_tiled = from.tile_size > 0.0;
    GpuMaterial {
        base_color: base_color.into(),
        emissive: (emissive * from.emission.strength).into(),
        alpha_cutoff: from.alpha_cutout,
        metallic: from.metallic,
        roughness: from.roughness,
        normal_scale: from.normal_strength,
        occlusion: from.occlusion,
        clearcoat: from.coat.strength,
        clearcoat_roughness: from.coat.roughness,
        uv_scale: if is_tiled { [1.0 / from.tile_size; 2] } else { from.uv_scale.into() },
        shader_class: class(from.unlit, from.glass.opacity, from.coat.strength, translucency),
        flags: flag(is_tiled, MATERIAL_TRIPLANAR) | flag(from.two_sided, MATERIAL_TWO_SIDED) | flag(from.unlit, MATERIAL_SHOWN),
        opacity: from.glass.opacity,
        ior: from.glass.ior,
        reserved: [translucency, 0.0, 0.0, 0.0],
        ..Default::default()
    }
}

/// A name nobody knows is putty.
pub(super) fn block_material(name: &str) -> GpuMaterial {
    PrototypePreset::from_name(name).unwrap_or(PrototypePreset::Putty).material()
}

/// The colour of a prototype material, how much of a metal it is and how rough. For whoever writes it into a file.
#[cfg_attr(target_arch = "wasm32", expect(dead_code, reason = "nothing is written in a browser"))]
pub(crate) fn block_look(name: &str) -> ([f32; 4], f32, f32) {
    let material = block_material(name);
    (material.base_color, material.metallic, material.roughness)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components3d::{MaterialCoat3D, MaterialEmission3D, MaterialFabric3D, MaterialGlass3D, MaterialMaps3D};

    fn colored(red: f32) -> GpuMaterial {
        GpuMaterial { base_color: [red, 0.0, 0.0, 1.0], ..Default::default() }
    }

    #[test]
    fn only_the_holes_of_the_model_are_where_its_triangles_end() {
        let model = ImportedMaterial { alpha_cutout: 0.5, ..Default::default() };
        let own = Material3D { alpha_cutout: 0.5, model_maps: true, ..Default::default() };
        let keeps = |from: &Material3D| keeps_holes(Some(from), Some(&model));
        assert!(keeps_holes(None, Some(&model)) && keeps(&own));
        assert!(!keeps(&Material3D { model_maps: false, ..own.clone() }));
        assert!(!keeps(&Material3D { alpha_cutout: 0.3, ..own.clone() }));
        assert!(!keeps(&Material3D { maps: MaterialMaps3D { base_color: AssetPath::new("other.png"), ..Default::default() }, ..own.clone() }));
        assert!(!keeps_holes(Some(&own), None));
        // As the file of a scene has it, 186 of 255.
        let thin = ImportedMaterial { base_color: glam::Vec4::new(1.0, 1.0, 1.0, 0.73), ..model.clone() };
        let written = |alpha: u8| Material3D { base_color: glam::Vec4::new(1.0, 1.0, 1.0, f32::from(alpha) / 255.0), ..own.clone() };
        assert!(keeps_holes(Some(&written(186)), Some(&thin)) && !keeps_holes(Some(&written(184)), Some(&thin)));
    }

    #[test]
    fn a_model_says_what_is_a_leaf_and_which_glass_is_full() {
        let seen = |from: ImportedMaterial| {
            let to = material_of(&from);
            (to.shader_class, to.reserved[0])
        };
        let plain = ImportedMaterial { translucency: 0.0, filled: 0.0, ..Default::default() };
        assert_eq!(seen(plain.clone()), (CLASS_STANDARD, 0.0));
        assert_eq!(seen(ImportedMaterial { translucency: 0.6, ..plain.clone() }), (CLASS_FOLIAGE, 0.6));
        assert_eq!(seen(ImportedMaterial { translucency: 0.6, clearcoat: 1.0, ..plain.clone() }), (CLASS_FOLIAGE, 0.6));
        assert_eq!(seen(ImportedMaterial { opacity: 0.2, filled: 1.0, ..plain }), (CLASS_GLASS, 1.0));
    }

    #[test]
    fn equal_materials_share_a_place_and_equal_slots_a_run() {
        let mut table = MaterialTable::default();
        let a = table.acquire([colored(0.1), colored(0.2)].into_iter());
        let versions = table.versions;
        let b = table.acquire([colored(0.1), colored(0.2)].into_iter());
        assert_eq!((a, table.versions), (b, versions));
        let c = table.acquire([colored(0.2), colored(0.1)].into_iter());
        assert_eq!((table.base(a), table.base(c)), (0, 2));
        assert_eq!(table.instance_materials, [0, 1, 1, 0]);
        assert_eq!(table.materials.len(), 2);
    }

    #[test]
    fn what_is_given_back_is_used_again() {
        let mut table = MaterialTable::default();
        let still = table.acquire([colored(0.5)].into_iter());
        for i in 0..100 {
            let run = table.acquire([colored(1.0 + i as f32), colored(0.5)].into_iter());
            let base = table.base(run) as usize;
            assert_eq!(table.materials[table.instance_materials[base] as usize], colored(1.0 + i as f32));
            table.release(run);
        }
        assert_eq!((table.materials.len(), table.instance_materials.len()), (2, 3));
        table.release(still);
        assert!(table.places.is_empty() && table.by_materials.is_empty());
    }

    #[test]
    fn a_picture_in_another_size_is_written_where_the_material_was() {
        let mut table = MaterialTable::default();
        let with = |handle: u32, picture: u8, red: f32| Dressed {
            material: GpuMaterial { base_color_map: handle, ..colored(red) },
            pictures: [(picture > 0).then_some(CookId([picture; 32])), None, None, None],
            layers: None,
            more: None,
        };
        let bare = table.acquire([with(0, 0, 0.5)].into_iter());
        let mut run = table.acquire([with(1, 1, 0.5)].into_iter());
        assert_ne!(table.base(run), table.base(bare), "the picture's arrival is a change");
        for handle in [2, 3, 4] {
            let versions = table.versions;
            let next = table.acquire([with(handle, 1, 0.5)].into_iter());
            table.release(run);
            assert_eq!(next, run);
            assert!(table.versions[1] > versions[1] && table.versions[0] == versions[0], "the renderer copies it");
            run = next;
            let entry = table.instance_materials[table.base(run) as usize] as usize;
            assert_eq!(table.materials[entry], with(handle, 1, 0.5).material);
        }
        let others = [with(4, 2, 0.5), with(4, 1, 0.6)].map(|other| table.acquire([other].into_iter()));
        assert!(others.iter().all(|other| table.base(*other) != table.base(run)), "another picture, another colour");
        assert_ne!(table.base(others[0]), table.base(others[1]));
        others.into_iter().chain([run, bare]).for_each(|run| table.release(run));
        assert!(table.places.is_empty() && table.by_materials.is_empty());
    }

    #[test]
    fn ground_holds_its_layers_and_gives_them_back() {
        let mut table = MaterialTable::default();
        let ground = |red: f32, handle: u32| {
            let grass = GpuMaterial { orm_map: handle, ..colored(red) };
            let grass = Dressed { material: grass, pictures: [None, None, Some(CookId([3; 32])), None], layers: None, more: None };
            Dressed {
                layers: Some(Box::new([Some(colored(0.1).into()), None, Some(grass), None])),
                ..GpuMaterial { shader_class: CLASS_GROUND, ..Default::default() }.into()
            }
        };
        let a = table.acquire([ground(0.5, 1)].into_iter());
        let entry = |table: &MaterialTable, run| table.materials[table.instance_materials[table.base(run) as usize] as usize];
        let numbers = entry(&table, a).reserved;
        assert_eq!((numbers[1], numbers[3]), (-1.0, -1.0));
        assert_eq!(table.materials[numbers[0] as usize], colored(0.1));
        let [base, red, green] = [0, 1, 2].map(|part| table.earth(a, part));
        assert_eq!((base, green), (Some(numbers[0] as u32), Some(numbers[2] as u32)));
        assert_eq!(red, base, "a layer that isn't there shows the base");
        // Another size of a picture is written where the layer is, and the ground stays what it was.
        let b = table.acquire([ground(0.5, 2)].into_iter());
        assert_eq!((a, table.materials.len()), (b, 3));
        assert_eq!(table.materials[numbers[2] as usize].orm_map, 2);
        let c = table.acquire([ground(0.7, 2)].into_iter());
        assert_ne!(table.base(c), table.base(a), "a layer with another colour is another ground");
        assert_eq!(entry(&table, c).reserved[0], numbers[0], "and both have the same base");
        table.release(a);
        table.release(b);
        assert_eq!(table.materials[entry(&table, c).reserved[0] as usize], colored(0.1));
        table.release(c);
        assert!(table.places.is_empty() && table.users.iter().all(|users| *users == 0));
    }

    #[test]
    fn a_kernel_holds_its_numbers_and_its_layer_and_gives_them_back() {
        let mut table = MaterialTable::default();
        let mud = colored(0.2);
        let with = |fuzz: f32, mud: GpuMaterial, handle: u32| {
            let entry = GpuMaterialMore { fuzz, height_map: handle, ..Default::default() };
            let pictures = [Some(CookId([7; 32])), None, None, None];
            let more = More { kernel: KERNEL_LAYER, response: CLASS_FABRIC, entry, pictures, layer: Some(mud.into()), wear: None };
            Dressed { more: Some(Box::new(more)), ..colored(0.5).into() }
        };
        let entry = |table: &MaterialTable, run| table.materials[table.instance_materials[table.base(run) as usize] as usize];
        let more = |table: &MaterialTable, run| GpuMaterialMore::from(table.materials[entry(table, run).more().unwrap() as usize]);
        let a = table.acquire([with(0.5, mud, 1)].into_iter());
        assert_eq!((entry(&table, a).list(), entry(&table, a).response()), (KERNEL_LAYER, CLASS_FABRIC));
        assert_eq!((more(&table, a).fuzz, table.materials[more(&table, a).layer as usize]), (0.5, mud));
        // The same again takes nothing, and a height map in another size is written where it was.
        let b = table.acquire([with(0.5, mud, 2)].into_iter());
        assert_eq!((a, table.materials.len(), more(&table, a).height_map), (b, 3, 2));
        let c = table.acquire([with(0.7, mud, 2)].into_iter());
        assert_ne!(a, c, "another fuzz is another material");
        assert_eq!(table.materials.len(), 5, "and both have the same layer");
        table.release(a);
        table.release(b);
        assert_eq!(table.materials[more(&table, c).layer as usize], mud);
        table.release(c);
        assert!(table.places.is_empty() && table.users.iter().all(|users| *users == 0));
    }

    #[test]
    fn growth_has_a_material_of_its_own_with_a_layer() {
        let mut table = MaterialTable::default();
        let on = |from: GpuMaterial, growth| grown(from.into(), growth);
        let bare = table.acquire([on(colored(0.5), 0)].into_iter());
        let mossy = table.acquire([on(colored(0.5), 3)].into_iter());
        let other = table.acquire([on(colored(0.5), 4)].into_iter());
        assert!(bare != mossy && mossy != other);
        let entry = |run| table.materials[table.instance_materials[table.base(run) as usize] as usize];
        assert_eq!(entry(bare), colored(0.5), "what nothing grows on has no kernel");
        assert_eq!((entry(mossy).list(), entry(mossy).response()), (KERNEL_LAYER, CLASS_STANDARD));
        let more = GpuMaterialMore::from(table.materials[entry(mossy).more().unwrap() as usize]);
        assert_eq!((more.growth, more.layer), (3, -1.0));
        // What a kernel reads already stays.
        let knit = Material3D { fabric: MaterialFabric3D { weave: Weave3D::Knit, ..Default::default() }, ..Default::default() };
        let look = |from: &Material3D| grown(textured(from, None, None, 1.0, &mut TextureTable::default(), &mut vec![]), 3).more;
        let woven = look(&knit).unwrap();
        assert_eq!((woven.kernel, woven.response, woven.entry.weave, woven.entry.growth), (KERNEL_DETAIL_LAYER, CLASS_FABRIC, WEAVE_KNIT, 3));
        let mut glass = Material3D::default();
        glass.glass.opacity = 0.5;
        assert!(look(&glass).is_none());
    }

    #[test]
    fn only_what_needs_a_kernel_has_one() {
        let kernel = |from: Material3D, files: Option<&Materials3D>| {
            let dressed = textured(&from, None, files, 2.0, &mut TextureTable::default(), &mut vec![]);
            dressed.more.map(|more| (more.kernel, more.response, more.entry))
        };
        let plain = Material3D { roughness: 0.3, tile_size: 1.0, ..Default::default() };
        assert!(kernel(plain.clone(), None).is_none());
        let knit = Material3D { fabric: MaterialFabric3D { weave: Weave3D::Knit, thread: 0.004, ..Default::default() }, translucency: 0.5, ..Default::default() };
        let (list, response, more) = kernel(knit.clone(), None).unwrap();
        assert_eq!((list, response, more.weave), (KERNEL_DETAIL, CLASS_FABRIC, WEAVE_KNIT));
        assert!((more.threads[0] - 500.0).abs() < 0.1, "the texture is two meters wide");
        let velvet = Material3D { fabric: MaterialFabric3D { fuzz: 1.0, ..Default::default() }, ..Default::default() };
        assert_eq!(kernel(velvet, None).map(|(_, response, more)| (response, more.fuzz)), Some((CLASS_FABRIC, 1.0)));
        // A layer counts once its file is there, and what is glass stays glass.
        let snow = AssetPath::new("materials/snow.material.hor");
        let mut roof = plain;
        roof.layer.material = snow.clone();
        assert!(kernel(roof.clone(), None).is_none());
        let (files, _) = Materials3D::new([(snow, crate::components3d::FieldSet3D::default())]);
        assert_eq!(kernel(roof.clone(), Some(&files)).map(|(list, response, _)| (list, response)), Some((KERNEL_LAYER, CLASS_STANDARD)));
        roof.glass.opacity = 0.5;
        assert!(kernel(roof, Some(&files)).is_none());
    }

    #[test]
    fn a_material_keeps_what_its_component_says() {
        let gpu = material(&Material3D { emission: MaterialEmission3D { color: glam::Vec3::ONE, strength: 3.0 }, ..Default::default() });
        assert_eq!((gpu.emissive, gpu.shader_class, gpu.roughness), ([3.0; 3], CLASS_STANDARD, 0.6));
        let grey = glam::Vec4::new(0.5, 0.5, 0.5, 0.5);
        let gpu = material(&Material3D { base_color: grey, emission: MaterialEmission3D { color: grey.truncate(), strength: 2.0 }, ..Default::default() });
        assert!((gpu.base_color[0] - 0.21404).abs() < 1e-4 && gpu.base_color[3] == 0.5);
        assert!((gpu.emissive[0] - 0.42808).abs() < 1e-4, "the strength comes after the conversion");
        let class = |from: Material3D| material(&from).shader_class;
        let (pane, varnish) = (MaterialGlass3D { opacity: 0.5, ..Default::default() }, MaterialCoat3D { strength: 1.0, ..Default::default() });
        assert_eq!(class(Material3D { unlit: true, glass: pane, ..Default::default() }), CLASS_UNLIT);
        let shown = |unlit: bool| material(&Material3D { unlit, ..Default::default() }).flags & MATERIAL_SHOWN != 0;
        assert_eq!([true, false].map(shown), [true, false], "at any exposure");
        assert_eq!(class(Material3D { glass: pane, ..Default::default() }), CLASS_GLASS);
        assert_eq!(class(Material3D { coat: varnish, ..Default::default() }), CLASS_CLEARCOAT);
        assert_eq!(class(Material3D { translucency: 0.5, ..Default::default() }), CLASS_FOLIAGE);
        let mut table = MaterialTable::default();
        let plain = table.acquire([material(&Material3D::default())].into_iter());
        let leaf = table.acquire([material(&Material3D { alpha_cutout: 0.5, ..Default::default() })].into_iter());
        let both = table.acquire([material(&Material3D { two_sided: true, ..Default::default() })].into_iter());
        let force = INSTANCE_NO_CONE | INSTANCE_FORCE_MASKED;
        let flags = |run| [false, true].map(|cooked| table.raster_flags(run, |_| cooked, |_| false, |_| 1.0));
        let solid = INSTANCE_NO_HOLES | INSTANCE_LEAVES;
        assert_eq!(flags(plain), [0, 0]);
        assert_eq!(flags(leaf), [force, 0]);
        assert_eq!(flags(both), [force | solid, solid]);
        // A trunk stays out of it when the mesh was cooked with the leaves known.
        let tree = [Material3D::default(), Material3D { two_sided: true, ..Default::default() }];
        let tree = table.acquire(tree.iter().map(material).collect::<Vec<_>>().into_iter());
        assert_eq!(table.raster_flags(tree, |slot| slot == 1, |_| false, |_| 0.5), solid);
        assert_eq!(table.raster_flags(tree, |_| false, |_| false, |_| 0.5), force);
        let ivy = table.acquire([material(&Material3D { translucency: 0.5, ..Default::default() })].into_iter());
        assert_eq!(table.raster_flags(ivy, |_| true, |_| false, |_| 0.9), INSTANCE_LEAVES);
        assert_eq!(table.raster_flags(ivy, |_| true, |_| false, |_| 0.02), 0, "a net at the window makes no plant of a house");
        let fern = Material3D { alpha_cutout: 0.5, two_sided: true, ..Default::default() };
        let fern = table.acquire([material(&fern)].into_iter());
        let outlined = [false, true].map(|outlined| table.raster_flags(fern, |_| true, |_| outlined, |_| 1.0));
        assert_eq!(outlined, [0, solid], "only what is cut out along its outline can do without its picture");
    }
}

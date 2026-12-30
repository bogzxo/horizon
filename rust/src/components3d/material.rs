//! [`Material3D`]: what a surface looks like, and [`Materials3D`]: the material files of a project.
//!
//! A material file and the component have the same fields. A component that names a file looks as the file says, and what the
//! component says beside the name counts for this object only. So it has to know which of its fields somebody has set, see
//! [`Material3D::says`].

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use glam::{Vec2, Vec3, Vec4};
use horizon_core::Color;
use serde::{Deserialize, Serialize};

use super::{AssetPath, FieldSet3D, MaterialWear3D, registry};
use crate::assets2d::ComponentType;
use crate::assets3d::{TextureKind, TextureSource, WearPart};
use crate::assets2d::PropertyKind;
use crate::hidl::Value;
use crate::hidl::documents::{PresetKind, read_preset};
use crate::nature::SurfaceType;
use crate::render3d::nanite::mesh3d::import::ImportedMaterial;
use crate::scene::{EntityId, World};

/// Replaces a material of the mesh beside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Material3D {
    /// Name of the slot of the model that gets this material. Empty for the first one.
    pub slot: String,
    /// Material file, such as `materials/brick.material.hor`. Fields set beside it override the file for this object.
    #[serde(default)]
    pub material: AssetPath,
    /// Keeps each texture the model came with where this material has none of its own. Only the textures: all numbers are the
    /// ones here.
    pub model_maps: bool,
    /// What it is made of. Its weight, its grip, the sound of a step on it and how it looks in the rain go by that. `Auto`
    /// goes by a word in the names of the slot and of the entity.
    #[serde(default)]
    pub surface: SurfaceType,
    /// Color of the surface, multiplied with its map.
    pub base_color: Vec4,
    /// 1 for metal, 0 for everything else. Multiplied with its map.
    pub metallic: f32,
    /// 0 mirrors, 1 is dull. Multiplied with its map.
    pub roughness: f32,
    /// How deep the bumps of the normal map look. 0 for a flat surface.
    pub normal_strength: f32,
    /// How much the map darkens gaps, from 0 to 1.
    pub occlusion: f32,
    /// How often the maps repeat over the texture coordinates of the mesh.
    pub uv_scale: Vec2,
    /// Meters that one repeat of the maps covers. The maps then lie on from three sides and need no texture coordinates. 0 uses
    /// the texture coordinates of the mesh.
    pub tile_size: f32,
    /// Leaves out every spot that is less opaque than this. 0 for none.
    pub alpha_cutout: f32,
    /// Draws the back of its triangles too, for leaves and cloth.
    pub two_sided: bool,
    /// How much of the light behind leaves, paper or thin skin comes through, up to 1. 0 for anything thick.
    pub translucency: f32,
    /// Shows its color as it is, without light and shadow.
    pub unlit: bool,
    #[serde(default)]
    pub maps: MaterialMaps3D,
    #[serde(default)]
    pub displacement: MaterialDisplacement3D,
    #[serde(default)]
    pub emission: MaterialEmission3D,
    #[serde(default)]
    pub coat: MaterialCoat3D,
    #[serde(default)]
    pub glass: MaterialGlass3D,
    #[serde(default)]
    pub detail: MaterialDetail3D,
    #[serde(default)]
    pub layer: MaterialLayer3D,
    #[serde(default)]
    pub fabric: MaterialFabric3D,
    #[serde(default)]
    pub sheer: MaterialSheer3D,
    #[serde(default)]
    pub skin: MaterialSkin3D,
    #[serde(default)]
    pub brushed: MaterialBrushed3D,
    #[serde(default)]
    pub weather: MaterialWeather3D,
    /// Scratches, cracks, rust and the like.
    #[serde(default)]
    pub wear: MaterialWear3D,
    /// The fields that count beside a material file, a bit each in the order of the registry. A document and a script set them
    /// with the values.
    #[serde(default)]
    pub says: u64,
}

/// The textures of a material.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MaterialMaps3D {
    /// Texture with the color of the surface.
    pub base_color: AssetPath,
    /// Texture with the bumps of the surface. Without one, a height map gives them.
    pub normal: AssetPath,
    /// Texture with the roughness.
    pub roughness: AssetPath,
    /// Texture with white where the surface is metal.
    pub metallic: AssetPath,
    /// Texture that is darker in gaps.
    pub occlusion: AssetPath,
    /// Texture that is brighter where the surface is higher.
    pub height: AssetPath,
    /// Texture of what glows.
    pub emissive: AssetPath,
    /// One texture with occlusion in red, roughness in green and metallic in blue, in place of the three.
    pub orm: AssetPath,
}

/// What a height map does to the surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Displacement3D {
    /// Parallax near the camera, normals farther away.
    #[default]
    Auto,
    /// Normals only.
    Bump,
    Parallax,
}

/// Depth from the height map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MaterialDisplacement3D {
    /// `auto` and `parallax` move the texture by its height, `bump` only lights it that way.
    pub mode: Displacement3D,
    /// Meters between the lowest and the highest spot. 0 for none.
    pub depth: f32,
}

/// The light a surface gives off by itself.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialEmission3D {
    /// Color it glows in by itself.
    pub color: Vec3,
    /// How bright it glows.
    pub strength: f32,
}

impl Default for MaterialEmission3D {
    fn default() -> Self {
        Self { color: Vec3::ZERO, strength: 1.0 }
    }
}

/// A clear layer on top.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MaterialCoat3D {
    /// A clear layer on top, as on car paint, from 0 to 1.
    pub strength: f32,
    /// Roughness of that layer.
    pub roughness: f32,
}

/// Transparent surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialGlass3D {
    /// Below 1 it is glass, and one sees through it.
    pub opacity: f32,
    /// How strongly glass bends light: 1.5 for glass, 1.33 for water.
    pub ior: f32,
}

impl Default for MaterialGlass3D {
    fn default() -> Self {
        Self { opacity: 1.0, ior: 1.5 }
    }
}

/// Fine maps that repeat often and show from near.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialDetail3D {
    /// Texture with fine bumps.
    pub normal: AssetPath,
    /// Texture with fine roughness.
    pub roughness: AssetPath,
    /// Meters that one repeat covers.
    pub tile_size: f32,
    /// How much of both shows, from 0 to 1.
    pub strength: f32,
}

impl Default for MaterialDetail3D {
    fn default() -> Self {
        Self { normal: AssetPath::default(), roughness: AssetPath::default(), tile_size: 0.1, strength: 1.0 }
    }
}

/// Where a layer lies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LayerFrom3D {
    /// On what faces up, such as snow and dust.
    #[default]
    Above,
    /// From the foot of the object, such as mud.
    Below,
    /// On edges, such as wear.
    Edges,
    /// Everywhere, or where the mask is white.
    Mask,
}

/// A second material on top of this one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialLayer3D {
    /// Material file of the layer. A layer inside that file doesn't count.
    pub material: AssetPath,
    /// `above` for what falls on it, `below` for what comes from the ground, `edges` for wear, `mask` for everywhere or where the
    /// mask is white.
    pub from: LayerFrom3D,
    /// How much of the surface it covers, from 0 to 1.
    pub amount: f32,
    /// How hard its border is, from 0 to 1.
    pub sharpness: f32,
    /// Texture that is white where the layer may lie.
    pub mask: AssetPath,
    /// Meters. For `below` how far up it goes, for `edges` how round an edge may be. 0 for 0.5 m and 0.02 m.
    pub reach: f32,
}

impl Default for MaterialLayer3D {
    fn default() -> Self {
        Self { material: AssetPath::default(), from: LayerFrom3D::Above, amount: 0.5, sharpness: 0.5, mask: AssetPath::default(), reach: 0.0 }
    }
}

/// How the threads of a fabric cross.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Weave3D {
    #[default]
    None,
    Plain,
    Twill,
    Satin,
    Knit,
    Rib,
    Net,
}

/// Cloth: threads and fuzz.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialFabric3D {
    /// How the threads cross.
    pub weave: Weave3D,
    /// Meters from one thread to the next.
    pub thread: f32,
    /// How much lighter and darker the yarn gets along its way, from 0 to 1.
    pub uneven: f32,
    /// How much fuzz stands out, which shines at the outline, from 0 to 1.
    pub fuzz: f32,
    /// 0 for fuzz in the color of the fabric, 1 for white.
    pub fuzz_tint: f32,
}

impl Default for MaterialFabric3D {
    fn default() -> Self {
        Self { weave: Weave3D::None, thread: 0.0005, uneven: 0.0, fuzz: 0.0, fuzz_tint: 0.0 }
    }
}

/// Fabric one sees through, where it lies on another material as its layer.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialSheer3D {
    /// Weight of the thread, as tights are sold: 15 is sheer, 40 half opaque, 100 opaque. 0 goes by `coverage`.
    pub denier: f32,
    /// Part of the surface that has a thread, from 0 to 1.
    pub coverage: f32,
}

impl Default for MaterialSheer3D {
    fn default() -> Self {
        Self { denier: 0.0, coverage: 1.0 }
    }
}

impl MaterialSheer3D {
    /// Part of the surface that has a thread, seen straight on.
    pub fn covers(&self) -> f32 {
        if self.denier > 0.0 { 1.0 - (-self.denier / 50.0).exp() } else { self.coverage.clamp(0.0, 1.0) }
    }
}

/// Skin of people and animals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MaterialSkin3D {
    /// Meters that light goes into it, 0.002 for a face. 0 for anything but skin.
    pub depth: f32,
    /// How much oil shines on it, from 0 to 1.
    pub oil: f32,
}

/// Metal or plastic with fine scratches in one direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MaterialBrushed3D {
    /// Degrees between the scratches and the horizontal direction of the texture coordinates.
    pub angle: f32,
    /// How much longer the highlight gets across the scratches, from 0 to 1.
    pub strength: f32,
}

/// How the material takes rain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MaterialWeather3D {
    /// How much water it takes in and how much darker it gets, from 0 for steel to 1 for wool. Without it `surface` says.
    pub soaks: Option<f32>,
}

impl Default for Material3D {
    fn default() -> Self {
        Self {
            slot: String::new(),
            material: AssetPath::default(),
            model_maps: false,
            surface: SurfaceType::Auto,
            base_color: Vec4::ONE,
            metallic: 0.0,
            roughness: 0.6,
            normal_strength: 1.0,
            occlusion: 1.0,
            uv_scale: Vec2::ONE,
            tile_size: 0.0,
            alpha_cutout: 0.0,
            two_sided: false,
            translucency: 0.0,
            unlit: false,
            maps: MaterialMaps3D::default(),
            displacement: MaterialDisplacement3D::default(),
            emission: MaterialEmission3D::default(),
            coat: MaterialCoat3D::default(),
            glass: MaterialGlass3D::default(),
            detail: MaterialDetail3D::default(),
            layer: MaterialLayer3D::default(),
            fabric: MaterialFabric3D::default(),
            sheer: MaterialSheer3D::default(),
            skin: MaterialSkin3D::default(),
            brushed: MaterialBrushed3D::default(),
            weather: MaterialWeather3D::default(),
            wear: MaterialWear3D::default(),
            says: 0,
        }
    }
}

impl Material3D {
    /// One that looks as this file says.
    pub fn of(material: AssetPath) -> Self {
        Self { material, ..Self::default() }
    }

    /// A garment with this material can hide the layers beneath its surface.
    pub fn can_hide_underlayers(&self) -> bool {
        self.alpha_cutout <= 0.0 && self.glass.opacity >= 1.0
    }

    /// A material supplied by a model, with its texture slots and colors expressed as a scene material.
    pub fn from_model(from: &ImportedMaterial) -> Self {
        let shown = |linear: Vec4| Vec4::from(Color::from(linear.truncate().clamp(Vec3::ZERO, Vec3::ONE).extend(linear.w)).srgb());
        let maps = [from.base_color_map, from.normal_map, from.orm_map, from.emissive_map];
        Self {
            base_color: shown(from.base_color),
            metallic: from.metallic,
            roughness: from.roughness,
            normal_strength: from.normal_strength,
            occlusion: from.occlusion,
            emission: MaterialEmission3D { color: shown(from.emissive.extend(1.0)).truncate(), strength: from.emissive_strength },
            coat: MaterialCoat3D { strength: from.clearcoat, roughness: from.clearcoat_roughness },
            glass: MaterialGlass3D { opacity: from.opacity, ior: from.ior },
            alpha_cutout: from.alpha_cutout,
            two_sided: from.two_sided,
            translucency: from.translucency,
            unlit: from.unlit,
            uv_scale: from.uv_scale,
            model_maps: maps.iter().any(Option::is_some),
            ..Self::default()
        }
    }

    /// The texture with occlusion, roughness and metallic and with what the bumps do from afar, as the renderer wants it. Without a
    /// normal map a single file is taken as it is.
    pub(crate) fn surface_map(&self) -> Option<TextureSource> {
        let MaterialMaps3D { orm, occlusion, roughness, metallic, normal, .. } = &self.maps;
        if orm.is_empty() && !(occlusion.is_empty() && roughness.is_empty() && metallic.is_empty()) {
            let [occlusion, roughness, metallic, normal] = [occlusion, roughness, metallic, normal].map(AssetPath::clone);
            return Some(TextureSource::Orm { occlusion, roughness, metallic, normal });
        }
        TextureSource::surface(orm, &AssetPath::default(), normal)
    }

    /// The normal map, which a height map gives where there is none.
    pub(crate) fn normal_source(&self) -> Option<TextureSource> {
        let MaterialMaps3D { normal, height, .. } = &self.maps;
        match (normal.is_empty(), height.is_empty()) {
            (false, _) => Some(TextureSource::File(normal.clone())),
            (true, false) => Some(TextureSource::Slopes(height.clone())),
            (true, true) => None,
        }
    }

    /// How steep the bumps are against those that [`TextureSource::Slopes`] has, for one repeat of so many meters.
    pub(crate) fn slope(&self, metres: f32) -> f32 {
        if !self.maps.normal.is_empty() || self.maps.height.is_empty() {
            return self.normal_strength;
        }
        // Without a depth the bumps are as deep as a fiftieth of the texture is wide.
        let depth = if self.displacement.depth > 0.0 && metres.is_finite() { self.displacement.depth / metres.max(1e-3) } else { 0.02 };
        self.normal_strength * depth / TextureSource::SLOPE_DEPTH
    }

    /// What the alpha of the base color means, which decides how it looks from afar.
    pub(crate) fn base_color_kind(&self) -> TextureKind {
        if self.alpha_cutout > 0.0 { TextureKind::Holes } else { TextureKind::Color }
    }

    /// Every texture that this material reads, without those of its layer.
    pub(crate) fn sources(&self) -> Vec<(TextureSource, TextureKind)> {
        let file = |path: &AssetPath| (!path.is_empty()).then(|| TextureSource::File(path.clone()));
        let sources = [
            (file(&self.maps.base_color), self.base_color_kind()),
            (self.normal_source(), TextureKind::Normal),
            (self.surface_map(), TextureKind::Data),
            (file(&self.maps.emissive), TextureKind::Color),
            (file(&self.maps.height).filter(|_| self.has_relief()), TextureKind::Data),
            (file(&self.detail.normal), TextureKind::Normal),
            (file(&self.detail.roughness), TextureKind::Data),
            (file(&self.layer.mask).filter(|_| !self.layer.material.is_empty()), TextureKind::Data),
        ];
        let mut sources: Vec<_> = sources.into_iter().filter_map(|(source, kind)| Some((source?, kind))).collect();
        if let Some(recipe) = self.wear.recipe(self.surface).map(Arc::new) {
            let parts = [(WearPart::Look, TextureKind::Color), (WearPart::Order, TextureKind::Data), (WearPart::Shape, TextureKind::Data)];
            sources.extend(parts.map(|(part, kind)| (TextureSource::Wear { recipe: recipe.clone(), part }, kind)));
        }
        sources
    }

    pub(crate) fn has_relief(&self) -> bool {
        !self.maps.height.is_empty() && self.displacement.depth > 0.0 && self.displacement.mode != Displacement3D::Bump
    }

    /// Whether it is cloth, by what the group `fabric` says.
    pub(crate) fn is_fabric(&self) -> bool {
        self.fabric.weave != Weave3D::None || self.fabric.fuzz > 0.0 || self.sheer.covers() < 1.0
    }
}

thread_local! {
    /// The fields of a material by their names, for a file, which has no world around it.
    static FIELDS: ComponentType<Material3D> = registry::material();
}

/// The fields that only the component has.
const OF_THE_COMPONENT: [&str; 3] = ["slot", "material", "model_maps"];

/// One field of a material file, for an editor.
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialField3D {
    /// `roughness` or `maps.normal`.
    pub name: &'static str,
    pub kind: PropertyKind,
    pub value: Value,
    /// The value without this file: that of the material it builds on, or else the usual one.
    pub base: Value,
    /// Whether the file itself sets it.
    pub is_set: bool,
}

/// What a material file says itself.
#[derive(Clone, Debug, Default, PartialEq)]
struct Own {
    base: Option<AssetPath>,
    fields: Vec<String>,
}

/// The material files of the project. Whoever has the files gives them to the world: the host of the scripts in a game, and Hex in
/// its viewport.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Materials3D {
    all: BTreeMap<AssetPath, Arc<Material3D>>,
    own: BTreeMap<AssetPath, Own>,
    attempted: BTreeSet<String>,
    reported: BTreeSet<String>,
    /// Another number for each time that somebody read them.
    version: u64,
}

fn next_material_version() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

impl Materials3D {
    /// The materials, and a sentence on each field that is wrong. The other fields of such a file count.
    pub fn new(files: impl IntoIterator<Item = (AssetPath, FieldSet3D)>) -> (Self, Vec<String>) {
        let mut wrong = vec![];
        let mut read = |path: &AssetPath, preset: &FieldSet3D| {
            let mut material = Material3D::default();
            for (name, value) in &preset.fields {
                let given = if OF_THE_COMPONENT.contains(&name.as_str()) {
                    Err("only a `Material3D` in a scene or prefab has this field".to_owned())
                } else {
                    FIELDS.with(|fields| fields.give(&mut material, name, value))
                };
                if let Err(why) = given {
                    wrong.push(format!("{}: `{name}`: {why}", path.as_str()));
                }
            }
            material.says = 0;
            material
        };
        let all = files.into_iter().map(|(path, preset)| {
            let material = read(&path, &preset);
            (path, Arc::new(material))
        });
        let all = all.collect();
        (Self { all, version: next_material_version(), ..Self::default() }, wrong)
    }

    /// Reads the material files among the documents of a project, each with all it builds on. `file` gives the text of one.
    pub fn load(documents: &[String], file: impl Fn(&str) -> Result<String, String>) -> (Self, Vec<String>) {
        Self::default().load_more(documents, documents.iter().cloned().collect(), file)
    }

    /// Reads selected materials using the project catalog to resolve inheritance.
    /// Earlier reads, including any errors already reported, belong to this scene's cache.
    pub(crate) fn load_more(
        mut self, documents: &[String], mut paths: BTreeSet<String>,
        file: impl Fn(&str) -> Result<String, String>,
    ) -> (Self, Vec<String>) {
        const END: &str = ".material.hor";
        let is_named = |path: &str, name: &str| path.strip_suffix(END).is_some_and(|stem| stem.rsplit('/').next() == Some(name));
        let named = |name: &str| documents.iter().find(|path| is_named(path, name)).cloned();
        let mut wrong = Vec::new();
        let mut read = Vec::new();
        let mut source = BTreeMap::<String, Result<String, String>>::new();
        let mut fetch = |path: &str| {
            source.entry(path.to_owned()).or_insert_with(|| file(path).map_err(|why| format!("{path}: {why}"))).clone()
        };
        let mut load = |path: &str| {
            let text = fetch(path)?;
            let says = read_preset(PresetKind::Material, &text)
                .map_err(|why| format!("{path}:{}:{}: {why}", why.line, why.column))?;
            let material = FieldSet3D::load(PresetKind::Material, path, &mut fetch, named)?;
            let fields = FieldSet3D::new(&says.fields).fields.into_iter().map(|(name, _)| name).collect();
            let base = says.base.and_then(|base| named(&base)).map(|base| AssetPath::new(&base));
            Ok::<_, String>((material, Own { base, fields }))
        };
        while let Some(path) = paths.pop_first() {
            if !self.attempted.insert(path.clone()) || !path.ends_with(END) {
                continue;
            }
            let (material, own) = match load(&path) {
                Ok(loaded) => loaded,
                Err(why) => {
                    wrong.push(why);
                    continue;
                }
            };
            if let Some(crate::hidl::Value::String(layer)) = material.get("layer.material") {
                paths.insert(layer.to_string());
            }
            if let Some(base) = &own.base {
                paths.insert(base.as_str().to_owned());
            }
            let path = AssetPath::new(&path);
            self.own.insert(path.clone(), own);
            read.push((path, material));
        }
        let (added, more) = Self::new(read);
        self.all.extend(added.all);
        self.version = added.version;
        wrong.extend(more);
        wrong.retain(|why| self.reported.insert(why.clone()));
        (self, wrong)
    }

    pub(crate) fn has_read(&self, path: &AssetPath) -> bool {
        self.attempted.contains(path.as_str())
    }

    pub(crate) fn all(&self) -> impl Iterator<Item = &Material3D> {
        self.all.values().map(|material| &**material)
    }

    pub fn get(&self, path: &AssetPath) -> Option<&Arc<Material3D>> {
        self.all.get(path)
    }

    /// Changes the wear of a material in a preview copy of this collection.
    pub fn set_preview_wear(&mut self, path: &AssetPath, amount: f32) {
        if let Some(material) = self.all.get_mut(path) {
            Arc::make_mut(material).wear.amount = amount;
            self.version = next_material_version();
        }
    }

    /// The file that this one builds on.
    pub fn base(&self, path: &AssetPath) -> Option<&AssetPath> {
        self.own.get(path)?.base.as_ref()
    }

    /// The file, the one that it builds on, the one that that one builds on and so on. Nothing for a file that isn't there.
    pub fn family<'a>(&'a self, path: &'a AssetPath) -> impl Iterator<Item = &'a AssetPath> {
        // Files that build on themselves in a circle aren't here.
        std::iter::successors(self.all.get_key_value(path).map(|(path, _)| path), |path| self.base(path))
    }

    /// The files that this one is part of, by building on it or as their layer.
    pub fn users<'a>(&'a self, path: &'a AssetPath) -> impl Iterator<Item = &'a AssetPath> {
        self.all.iter().filter(move |(user, material)| self.base(user) == Some(path) || material.layer.material == *path).map(|(user, _)| user)
    }

    /// Every field of a file with its value, and whether the file sets it or has it from somewhere else. Nothing for a file that isn't
    /// there. [`set_preset_field`](crate::hidl::documents::set_preset_field) changes one in the text of the file, or takes it out.
    pub fn fields(&self, path: &AssetPath) -> Vec<MaterialField3D> {
        let Some(material) = self.all.get(path) else { return vec![] };
        let usual = Material3D::default();
        let base = self.base(path).and_then(|base| self.all.get(base)).map_or(&usual, |base| base);
        let own = self.own.get(path).map_or(&[][..], |own| &own.fields);
        let one = |info: crate::assets2d::PropertyInfo, value: Value, base: Value| {
            MaterialField3D { name: info.name, kind: info.kind, value, base, is_set: own.iter().any(|own| own == info.name) }
        };
        FIELDS.with(|fields| {
            let all = fields.with_values(material).zip(fields.with_values(base));
            all.map(|((info, value), (_, base))| one(info, value, base)).filter(|field| !OF_THE_COMPONENT.contains(&field.name)).collect()
        })
    }

    /// Of the files as they are now.
    pub(crate) fn version(&self) -> u64 {
        self.version
    }

    /// Gives the components of an entity the values of their files, so that a script and the physics read what is there.
    pub(crate) fn dress(world: &mut World, id: EntityId) {
        let Some(files) = world.resources.get::<Self>() else { return };
        let own = world.entity(id).into_iter().flat_map(|entity| entity.component_ids());
        let new = own.filter_map(|place| {
            let material = world.component::<Material3D>(place)?;
            match Self::resolved(Some(files), material) {
                Cow::Owned(new) if new != *material => Some((place, new)),
                _ => None,
            }
        });
        for (place, material) in new.collect::<Vec<_>>() {
            if let Some(own) = world.component_mut::<Material3D>(place) {
                *own = material;
            }
        }
    }

    /// Takes the place of the files that the world has, and dresses all that is there.
    pub fn provide(self, world: &mut World) {
        world.resources.insert(self);
        let all: Vec<_> = world.iter().filter(|(_, entity)| entity.components::<Material3D>().next().is_some()).map(|(id, _)| id).collect();
        all.into_iter().for_each(|id| Self::dress(world, id));
        world.note_given();
    }

    /// The material as it looks: the fields of its file, and on top of them those that the component says itself. One whose file isn't
    /// there is taken as it is.
    pub fn resolved<'a>(files: Option<&Self>, of: &'a Material3D) -> Cow<'a, Material3D> {
        let Some(file) = files.and_then(|files| files.get(&of.material)) else { return Cow::Borrowed(of) };
        let mut whole = Material3D { slot: of.slot.clone(), material: of.material.clone(), model_maps: of.model_maps, says: of.says, ..Material3D::clone(file) };
        if of.says != 0 {
            FIELDS.with(|fields| fields.copy_noted(of, &mut whole, of.says));
        }
        Cow::Owned(whole)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hidl::Value;

    fn preset(fields: &[(&str, Value)]) -> FieldSet3D {
        FieldSet3D { fields: fields.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect() }
    }

    #[test]
    fn what_a_component_says_counts_beside_its_file() {
        let brick = AssetPath::new("materials/brick.material.hor");
        let fields = [("roughness", Value::Number(0.9)), ("metallic", Value::Number(1.0)), ("coat.strength", Value::Number(0.5)), ("maps.base_color", Value::String("brick.png".into()))];
        let (files, wrong) = Materials3D::new([(brick.clone(), preset(&fields))]);
        assert!(wrong.is_empty(), "{wrong:?}");
        let mut own = Material3D { slot: "Wall".into(), ..Material3D::of(brick) };
        let look = Materials3D::resolved(Some(&files), &own).into_owned();
        assert_eq!((look.roughness, look.metallic, look.coat.strength, look.slot.as_str()), (0.9, 1.0, 0.5, "Wall"));
        assert_eq!(look.maps.base_color.as_str(), "brick.png");
        // Its own value counts even where it is the usual one of the engine.
        FIELDS.with(|fields| fields.give(&mut own, "metallic", &Value::Number(0.0)).unwrap());
        FIELDS.with(|fields| fields.give(&mut own, "coat.roughness", &Value::Number(0.3)).unwrap());
        let look = Materials3D::resolved(Some(&files), &own).into_owned();
        assert_eq!((look.roughness, look.metallic, look.coat), (0.9, 0.0, MaterialCoat3D { strength: 0.5, roughness: 0.3 }));
        assert!(matches!(Materials3D::resolved(None, &own), Cow::Borrowed(_)));
    }

    #[test]
    fn a_wrong_field_of_a_file_is_told_and_the_others_count() {
        let fields = [("roughness", Value::Number(0.2)), ("shine", Value::Number(1.0)), ("slot", Value::String("Wall".into())), ("metallic", Value::String("very".into()))];
        let path = AssetPath::new("materials/steel.material.hor");
        let (files, wrong) = Materials3D::new([(path.clone(), preset(&fields))]);
        assert_eq!(files.get(&path).unwrap().roughness, 0.2);
        assert_eq!(wrong.len(), 3, "{wrong:?}");
        assert!(wrong.iter().all(|why| why.starts_with("materials/steel.material.hor: `")), "{wrong:?}");
    }

    #[test]
    fn single_maps_and_heights_become_what_the_renderer_reads() {
        let path = |name: &str| AssetPath::new(name);
        let maps = MaterialMaps3D { roughness: path("r.png"), height: path("h.png"), ..Default::default() };
        let mut stone = Material3D { maps, ..Default::default() };
        let of = |material: &Material3D| material.sources();
        let packed = TextureSource::Orm { occlusion: path(""), roughness: path("r.png"), metallic: path(""), normal: path("") };
        let slopes = (TextureSource::Slopes(path("h.png")), TextureKind::Normal);
        assert_eq!(of(&stone), [slopes.clone(), (packed.clone(), TextureKind::Data)]);
        // Only a depth makes relief of it.
        stone.displacement.depth = 0.05;
        assert_eq!(of(&stone), [slopes, (packed, TextureKind::Data), (TextureSource::File(path("h.png")), TextureKind::Data)]);
        assert!((stone.slope(1.0) - 0.05 / TextureSource::SLOPE_DEPTH).abs() < 1e-6);
        stone.maps.normal = path("n.png");
        assert_eq!((stone.slope(1.0), stone.normal_source()), (1.0, Some(TextureSource::File(path("n.png")))));
    }

    #[test]
    fn heavier_tights_cover_more() {
        let covers = |denier: f32| MaterialSheer3D { denier, ..Default::default() }.covers();
        assert!(covers(15.0) < 0.3 && (0.5..0.6).contains(&covers(40.0)) && covers(100.0) > 0.85);
        assert_eq!(covers(0.0), 1.0);
    }

    #[test]
    fn the_value_and_origin_of_a_material_use_the_same_file_read() {
        let path = "materials/stone.material.hor";
        let calls = std::cell::Cell::new(0);
        let file = |_: &str| {
            let attempt = calls.replace(calls.get() + 1);
            if attempt == 0 { Ok("material Stone { roughness: 0.2 }".into()) } else { Err("file changed".into()) }
        };
        let (files, wrong) = Materials3D::load(&[path.to_owned()], file);
        assert!(wrong.is_empty(), "{wrong:?}");
        let material = AssetPath::new(path);
        assert_eq!(files.get(&material).unwrap().roughness, 0.2);
        assert!(files.fields(&material).iter().any(|field| field.name == "roughness" && field.is_set));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn the_first_frame_reads_only_its_materials_and_their_dependencies_once() {
        let [roof, slate, dark, broken, later] = ["roof", "slate", "dark", "broken", "later"]
            .map(|name| format!("materials/{name}.material.hor"));
        let documents = [&roof, &slate, &dark, &broken, &later].map(|path| path.as_str().to_owned());
        let reads = std::cell::RefCell::new(BTreeMap::<String, usize>::new());
        let file = |path: &str| {
            *reads.borrow_mut().entry(path.to_owned()).or_default() += 1;
            let text = if path == roof {
                "material Roof: materials.slate { layer: { material: \"materials/dark.material.hor\" } }"
            } else if path == broken {
                "material {"
            } else {
                "material Surface { roughness: 0.3 }"
            };
            Ok(text.to_owned())
        };
        let (first, wrong) = Materials3D::default().load_more(&documents, [roof.clone(), broken.clone()].into(), file);
        assert_eq!(wrong.len(), 1);
        assert!(wrong[0].contains(&broken));
        assert_eq!(first.get(&AssetPath::new(&roof)).unwrap().roughness, 0.3);
        assert!(first.get(&AssetPath::new(&slate)).is_some());
        assert!(first.get(&AssetPath::new(&dark)).is_some());
        assert!(!reads.borrow().contains_key(&later));

        let (all, wrong) = first.load_more(&documents, documents.iter().cloned().collect(), file);
        assert!(wrong.is_empty(), "the first frame already reported that file: {wrong:?}");
        assert!(all.get(&AssetPath::new(&later)).is_some());
        assert_eq!(reads.borrow().len(), documents.len());
        assert!(reads.borrow().values().all(|count| *count == 1), "{:?}", reads.borrow());
    }

    #[test]
    fn a_broken_dependency_is_reported_once_across_both_reads() {
        let [first, other, base, layered, layer] = ["first", "other", "base", "layered", "layer"]
            .map(|name| format!("materials/{name}.material.hor"));
        let documents = [&first, &other, &base, &layered, &layer].map(|path| path.as_str().to_owned());
        let read = |path: &str| {
            let text = if path == first || path == other {
                "material Finish: materials.base {}"
            } else if path == layered {
                "material Finish { layer: { material: \"materials/layer.material.hor\" } }"
            } else {
                "material {"
            };
            Ok(text.to_owned())
        };
        let (early, wrong) = Materials3D::default().load_more(&documents, [first.clone(), layered.clone()].into(), read);
        assert_eq!(wrong.len(), 2, "{wrong:?}");
        assert_eq!(wrong.iter().filter(|why| why.contains(&base)).count(), 1);
        assert_eq!(wrong.iter().filter(|why| why.contains(&layer)).count(), 1);
        let (_, wrong) = early.load_more(&documents, documents.iter().cloned().collect(), read);
        assert!(wrong.is_empty(), "the first frame already reported these files: {wrong:?}");
    }

    #[test]
    fn a_file_says_what_it_sets_and_what_it_has_from_its_base() {
        let texts = [
            ("m/wool.material.hor", "material Wool { roughness: 0.9, fabric: { fuzz: 0.4 } }"),
            ("m/red.material.hor", "material Red: materials.wool { base_color: 0x7a2024, fabric: { fuzz: 0.8 } }"),
            ("m/mud.material.hor", "material Mud { layer: { material: \"m/wool.material.hor\" } }"),
        ];
        let documents = texts.map(|(path, _)| path.to_owned());
        let file = |path: &str| texts.iter().find(|(own, _)| *own == path).map(|(_, text)| (*text).to_owned()).ok_or_else(String::new);
        let (files, wrong) = Materials3D::load(&documents, file);
        assert!(wrong.is_empty(), "{wrong:?}");
        let [wool, red, mud] = texts.map(|(path, _)| AssetPath::new(path));
        let of = |path: &AssetPath, name: &str| files.fields(path).into_iter().find(|field| field.name == name).unwrap();
        let fuzz = of(&red, "fabric.fuzz");
        assert_eq!((fuzz.is_set, fuzz.value, fuzz.base), (true, Value::Number(0.8), Value::Number(0.4)));
        let rough = of(&red, "roughness");
        assert_eq!((rough.is_set, &rough.value, &rough.base), (false, &Value::Number(0.9), &Value::Number(0.9)));
        assert!(of(&wool, "roughness").is_set && of(&wool, "roughness").base != Value::Number(0.9));
        assert!(files.fields(&red).iter().all(|field| !OF_THE_COMPONENT.contains(&field.name)));
        assert_eq!(files.base(&red), Some(&wool));
        assert_eq!(files.family(&red).collect::<Vec<_>>(), [&red, &wool]);
        assert_eq!(files.users(&wool).collect::<Vec<_>>(), [&mud, &red]);
        assert!(files.fields(&AssetPath::new("m/none.material.hor")).is_empty() && files.family(&AssetPath::default()).next().is_none());
    }
}

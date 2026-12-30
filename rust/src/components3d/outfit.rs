//! Clothes. A garment is a model of its own with a file beside it, `jacket.glb` has `jacket.garment.hor`:
//!
//! ```text
//! let garment = {
//!     slot: "outer",
//!     model: "clothes/jacket.glb",
//!     fabric: "materials/leather_worn.material.hor",
//!     covers: ["torso", "arms"],
//!     support: { chest: 0.15, belly: 0.2 },
//! };
//! ```
//!
//! The model was made on the figure that wears it, or on one with the same skeleton. Its bones have the names of those of the figure and
//! go where they go, so it needs no clips. A model without bones is stiff and goes with one bone of the figure, as a hat does with the
//! head.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{AssetPath, Color, SoftMotion3D};
use crate::hidl::{HidlDocument, Item, Value, documents::{clear_declared_field, set_declared_field}, write_value};
use crate::render3d::nanite::mesh3d::rig::{BodyRegion, BodyZones};
use crate::rig3d::{fields, find, only, text_of};
use crate::scene::{ComponentId, Entity, EntityId, World};

/// What the declaration in the file is called.
const NAME: &str = "garment";
const END: &str = ".garment.hor";
const MOST_BYTES: usize = 1 << 20;

/// Where on the body a garment is worn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum GarmentSlot {
    Hat,
    Neck,
    Under,
    /// Tights and socks.
    Skin,
    Top,
    Outer,
    Hands,
    Waist,
    Legs,
    /// A dress or an overall, in place of `Top` and `Legs`.
    Full,
    Shoes,
}

impl GarmentSlot {
    pub const ALL: [Self; 11] = [
        Self::Hat, Self::Neck, Self::Under, Self::Skin, Self::Top, Self::Outer, Self::Hands, Self::Waist, Self::Legs, Self::Full, Self::Shoes,
    ];
    /// In the same order.
    pub const NAMES: [&str; 11] = ["hat", "neck", "under", "skin", "top", "outer", "hands", "waist", "legs", "full", "shoes"];

    pub fn of_name(name: &str) -> Option<Self> {
        Self::NAMES.iter().position(|known| *known == name).map(|at| Self::ALL[at])
    }

    pub const fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    /// Whether somebody who puts on the one takes off the other.
    pub fn replaces(self, other: Self) -> bool {
        let takes = |one, other| one == Self::Full && matches!(other, Self::Top | Self::Legs);
        self == other || takes(self, other) || takes(other, self)
    }

    /// The order in which garments cover each other.
    pub const fn default_layer(self) -> u8 {
        match self {
            Self::Under => 1,
            Self::Skin => 2,
            Self::Legs | Self::Shoes => 4,
            Self::Top | Self::Full | Self::Hands | Self::Neck => 5,
            Self::Waist => 6,
            Self::Outer | Self::Hat => 7,
        }
    }

    /// The humanoid bone that a stiff garment goes with if its file names none.
    const fn bone(self) -> Option<&'static str> {
        match self {
            Self::Hat => Some("head"),
            Self::Neck => Some("neck"),
            Self::Waist => Some("hips"),
            _ => None,
        }
    }
}

/// The words for several parts of a body that a garment can cover, see [`BodyZones::named`]. The parts have words of their own.
const PARTS: [&str; 3] = ["torso", "arms", "legs"];

fn words_for_parts() -> impl Iterator<Item = &'static str> {
    PARTS.into_iter().chain(BodyRegion::ALL.map(BodyRegion::name))
}

fn read_cover_list(value: &Value, field: &str) -> Result<BodyZones, String> {
    let Value::Array(parts) = value else { return Err(format!("{field} must be a list of body zones")) };
    parts.iter().try_fold(BodyZones::NONE, |all, part| {
        let part = text_of(part, field)?;
        BodyZones::named(&part).map(|zones| all | zones).ok_or_else(|| {
            format!("{field}: unknown part {part}. Available: {}", words_for_parts().collect::<Vec<_>>().join(", "))
        })
    })
}

fn cover_names(mut left: BodyZones) -> Vec<String> {
    let mut words: Vec<_> = words_for_parts().collect();
    words.retain(|word| {
        let zones = BodyZones::named(word).unwrap_or_default();
        let is_whole = !zones.is_empty() && zones.are_in(left);
        if is_whole {
            left.0 &= !zones.0;
        }
        is_whole
    });
    words.into_iter().map(str::to_owned).chain(left.bands().map(|band| band.name())).collect()
}

fn cover_list(zones: BodyZones) -> Value {
    Value::Array(cover_names(zones).into_iter().map(Value::String).collect())
}

/// The zones found by measuring one garment against the body and the clothes below it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GarmentCoverage {
    pub skin: BodyZones,
    pub garments: BTreeMap<AssetPath, BodyZones>,
}

/// How firmly a garment holds the soft parts of a body, from 0 to 1, as `cover` of [`SoftRegion3D`](super::SoftRegion3D) says it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Support3D {
    pub chest: f32,
    pub belly: f32,
    pub buttocks: f32,
    pub thighs: f32,
    pub calves: f32,
    pub arms: f32,
}

impl Support3D {
    pub const NAMES: [&str; 6] = ["chest", "belly", "buttocks", "thighs", "calves", "arms"];

    /// In the order of [`NAMES`](Self::NAMES).
    pub fn shares(&mut self) -> [&mut f32; 6] {
        [&mut self.chest, &mut self.belly, &mut self.buttocks, &mut self.thighs, &mut self.calves, &mut self.arms]
    }

    fn read(from: &Value) -> Result<Self, String> {
        let fields = fields(from, "support")?;
        only(fields, &Self::NAMES, "support")?;
        let share = |name: &str| match find(fields, name) {
            None => Ok(0.0),
            Some(Value::Number(share)) if (0.0..=1.0).contains(share) => Ok(*share as f32),
            Some(_) => Err(format!("support: {name} must be a number from 0 to 1, for example {name}: 0.5")),
        };
        let [chest, belly, buttocks, thighs, calves, arms] = Self::NAMES.map(share);
        Ok(Self { chest: chest?, belly: belly?, buttocks: buttocks?, thighs: thighs?, calves: calves?, arms: arms? })
    }
}

/// What a `.garment.hor` file says.
#[derive(Clone, Debug, PartialEq)]
pub struct GarmentFile {
    pub slot: GarmentSlot,
    /// Overrides the slot's default layer. Higher layers are worn further out.
    pub layer: Option<u8>,
    pub model: AssetPath,
    /// The material file for the first material of the model. The others stay as the model has them, and without a file the first too.
    pub fabric: AssetPath,
    /// What a model without bones goes with: a humanoid bone, or a bone of the figure by its name.
    pub bone: String,
    /// The zones hidden on the body. An empty mask records a completed measurement.
    pub covers: Option<BodyZones>,
    /// The zones hidden on each measured garment model. An empty mask records a completed measurement.
    pub covers_garments: BTreeMap<AssetPath, BodyZones>,
    pub support: Support3D,
}

impl GarmentFile {
    pub const MAX_LAYER: u8 = 9;

    /// The layer written into the pose and used to compare worn garments.
    pub const fn layer(&self) -> u8 {
        match self.layer {
            Some(layer) => layer,
            None => self.slot.default_layer(),
        }
    }

    /// Whether wearing this garment takes the other off. A slot can hold garments on different layers.
    pub fn replaces(&self, other: &Self) -> bool {
        if self.slot == other.slot {
            self.layer() == other.layer()
        } else {
            self.slot.replaces(other.slot)
        }
    }

    /// Whether this garment is worn further in than the other.
    pub fn is_under(&self, other: &Self) -> bool {
        self.layer() < other.layer()
    }

    /// # Errors
    /// A sentence that says what is wrong and where, for whoever wrote the file.
    pub fn read(text: &str) -> Result<Self, String> {
        if text.len() > MOST_BYTES {
            return Err("exceeds 1 MB".into());
        }
        let declared = horizon_hidl::read_declarations(NAME, text).map_err(|e| format!("line {}: {}", e.line, e.message))?;
        let all = match &declared[..] {
            [(name, Value::Object(all))] if name == NAME => all,
            _ => return Err(format!("expected let {NAME} = {{ … }};")),
        };
        only(all, &["slot", "layer", "model", "fabric", "bone", "covers", "covers_garments", "support"], NAME)?;
        let text = |name: &str| find(all, name).map_or(Ok(String::new()), |value| text_of(value, name));
        let slot = text("slot")?;
        let slot = GarmentSlot::of_name(&slot).ok_or_else(|| {
            let known = GarmentSlot::NAMES.join(", ");
            if slot.is_empty() { format!("slot is missing. Available: {known}") } else { format!("unknown slot {slot}. Available: {known}") }
        })?;
        let layer = find(all, "layer").map(|value| match value {
            Value::Number(number) if number.fract() == 0.0 && (0.0..=f64::from(Self::MAX_LAYER)).contains(number) => Ok(*number as u8),
            _ => Err("'layer' must be a whole number from 0 to 9."),
        }).transpose()?;
        let model = text("model")?;
        if model.is_empty() {
            return Err("model is missing, for example model: \"clothes/jacket.glb\"".into());
        }
        let covers = find(all, "covers").map(|value| read_cover_list(value, "covers")).transpose()?;
        let covers_garments = match find(all, "covers_garments") {
            None => BTreeMap::new(),
            Some(value) => fields(value, "covers_garments")?.iter().map(|(model, value)| {
                let model = AssetPath::new(model);
                if model.is_empty() {
                    return Err("covers_garments requires a model path for each entry".to_owned());
                }
                Ok((model, read_cover_list(value, "covers_garments")?))
            }).collect::<Result<_, _>>()?,
        };
        let bone = Some(text("bone")?).filter(|bone| !bone.is_empty());
        Ok(Self {
            slot,
            layer,
            model: AssetPath::new(&model),
            fabric: AssetPath::new(&text("fabric")?),
            bone: bone.unwrap_or_else(|| slot.bone().unwrap_or_default().to_owned()),
            covers,
            covers_garments,
            support: find(all, "support").map_or(Ok(Support3D::default()), Support3D::read)?,
        })
    }

    /// Takes over which body zones the garment covers.
    pub fn set_covers(&mut self, zones: BodyZones) {
        self.covers = Some(BodyZones(zones.0 & BodyZones::ALL.0));
    }

    /// The words for what it covers, as few as say it.
    pub fn covered(&self) -> Vec<String> {
        cover_names(self.covers.unwrap_or_default())
    }

    fn garment_cover_lists(&self) -> Value {
        Value::Object(self.covers_garments.iter().map(|(model, &zones)| (model.as_str().to_owned(), cover_list(zones))).collect())
    }

    /// The text of the file. What is as it is without saying so is left out.
    ///
    /// # Errors
    /// What can't be written, such as a share that is no number.
    pub fn write(&self) -> Result<String, String> {
        let text = |text: &str| Value::String(text.to_owned());
        // 0.15 and not 0.15000000596046448.
        let digits = |number: f32| Value::Number(number.to_string().parse().unwrap_or(f64::from(number)));
        let mut all = vec![("slot".to_owned(), text(self.slot.name())), ("model".to_owned(), text(self.model.as_str()))];
        if let Some(layer) = self.layer {
            if layer > Self::MAX_LAYER {
                return Err("'layer' must be a whole number from 0 to 9.".to_owned());
            }
            all.push(("layer".to_owned(), Value::Number(f64::from(layer))));
        }
        if !self.fabric.is_empty() {
            all.push(("fabric".to_owned(), text(self.fabric.as_str())));
        }
        if !self.bone.is_empty() && self.slot.bone() != Some(self.bone.as_str()) {
            all.push(("bone".to_owned(), text(&self.bone)));
        }
        if let Some(covers) = self.covers {
            all.push(("covers".to_owned(), cover_list(covers)));
        }
        if !self.covers_garments.is_empty() {
            all.push(("covers_garments".to_owned(), self.garment_cover_lists()));
        }
        let mut support = self.support;
        let held = Support3D::NAMES.into_iter().zip(support.shares()).filter(|(_, share)| **share > 0.0);
        let held: Vec<_> = held.map(|(name, share)| (name.to_owned(), digits(*share))).collect();
        if !held.is_empty() {
            all.push(("support".to_owned(), Value::Object(held)));
        }
        HidlDocument::new().declare(NAME, Item::Value(Value::Object(all)), None).write().map_err(|error| error.message)
    }

    /// Writes the changes to an existing garment into its source.
    ///
    /// # Errors
    /// The first mistake in the source or in the changes.
    pub fn write_edits(&self, original: &str) -> Result<String, String> {
        let before = Self::read(original)?;
        let mut text = original.to_owned();
        let set = |text: &mut String, field: &str, value: &str| -> Result<(), String> {
            *text = set_declared_field(NAME, text, field, value).map_err(|error| error.to_string())?;
            Ok(())
        };
        let quoted = |value: &str| write_value(&Value::String(value.to_owned()));
        for (field, before, now) in [
            ("slot", before.slot.name(), self.slot.name()),
            ("model", before.model.as_str(), self.model.as_str()),
            ("fabric", before.fabric.as_str(), self.fabric.as_str()),
        ] {
            if now != before {
                set(&mut text, field, &quoted(now))?;
            }
        }
        if self.layer != before.layer {
            if let Some(layer) = self.layer {
                set(&mut text, "layer", &layer.to_string())?;
            } else {
                text = clear_declared_field(NAME, &text, "layer").map_err(|error| error.to_string())?;
            }
        }
        if self.bone != before.bone || (self.slot != before.slot && !self.bone.is_empty() && Self::read(&text)?.bone != self.bone) {
            set(&mut text, "bone", &quoted(&self.bone))?;
        }
        if self.covers != before.covers {
            if let Some(covers) = self.covers {
                set(&mut text, "covers", &write_value(&cover_list(covers)))?;
            } else {
                text = clear_declared_field(NAME, &text, "covers").map_err(|error| error.to_string())?;
            }
        }
        if self.covers_garments != before.covers_garments {
            set(&mut text, "covers_garments", &write_value(&self.garment_cover_lists()))?;
        }
        let (mut before, mut now) = (before.support, self.support);
        for (name, (before, now)) in Support3D::NAMES.into_iter().zip(before.shares().into_iter().zip(now.shares())) {
            if now != before {
                set(&mut text, &format!("support.{name}"), &now.to_string())?;
            }
        }
        Self::read(&text)?;
        Ok(text)
    }
}

/// The garments of the project. Whoever has the files gives them to the world, as with [`Materials3D`](super::Materials3D).
#[derive(Clone, Debug, Default)]
pub struct Garments3D {
    all: BTreeMap<AssetPath, Arc<GarmentFile>>,
}

impl Garments3D {
    pub fn new(files: impl IntoIterator<Item = (AssetPath, GarmentFile)>) -> Self {
        Self { all: files.into_iter().map(|(path, file)| (path, Arc::new(file))).collect() }
    }

    /// Reads the garments among the documents of a project, and says what is wrong with the others. `file` gives the text of one.
    pub fn load(documents: &[String], file: impl Fn(&str) -> Result<String, String>) -> (Self, Vec<String>) {
        let mut wrong = vec![];
        let read = documents.iter().filter(|path| path.ends_with(END)).filter_map(|path| {
            let read = file(path).and_then(|text| GarmentFile::read(&text)).map_err(|why| wrong.push(format!("{path}: {why}")));
            Some((AssetPath::new(path), read.ok()?))
        });
        let files = Self::new(read.collect::<Vec<_>>());
        (files, wrong)
    }

    #[cfg(feature = "scripting")]
    pub(crate) fn replace_read(&self, paths: &[String], read: Self) -> Self {
        let mut files = self.clone();
        for path in paths {
            files.all.remove(&AssetPath::new(path));
        }
        files.all.extend(read.all);
        files
    }

    pub fn get(&self, path: &AssetPath) -> Option<&Arc<GarmentFile>> {
        self.all.get(path)
    }

    pub fn all(&self) -> impl Iterator<Item = (&AssetPath, &Arc<GarmentFile>)> {
        self.all.iter()
    }

    /// Takes the place of the files that the world has. Whoever wears something counts as changed, so that a figure that stands still
    /// is dressed too.
    pub fn provide(mut self, world: &mut World) {
        if let Some(old) = world.resources.get::<Self>() {
            // What says the same as before stays the same garment, and nothing that is drawn has to be made again.
            for (path, file) in &mut self.all {
                if let Some(same) = old.get(path).filter(|old| *old == file) {
                    *file = same.clone();
                }
            }
        }
        world.resources.insert(self);
        let all: Vec<_> = world.iter().filter(|(_, entity)| entity.components::<Garment3D>().next().is_some()).map(|(id, _)| id).collect();
        for id in all {
            world.get_mut::<Garment3D>(id);
        }
        world.note_given();
    }
}

/// Something that a figure wears, on the entity with its `Mesh3D` and `Animator3D`. A figure has one for each garment. If two of them
/// are for the same slot, the last one is worn. One that is switched off is taken off.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Garment3D {
    /// A `.garment.hor` file. It names the model, the slot and the fabric.
    pub garment: AssetPath,
    /// Multiplies the color of the fabric. White leaves it as it is.
    pub tint: Color,
    /// How dense a sheer fabric is, from 5 to 100 as on a pack of tights. 0 takes what the fabric says.
    pub denier: f32,
    /// How worn it is, from 0 for new to 1 for all the wear that the fabric has.
    pub wear: f32,
}

impl Default for Garment3D {
    fn default() -> Self {
        Self { garment: AssetPath::default(), tint: Color::WHITE, denier: 0.0, wear: 1.0 }
    }
}

/// A named combination of garments stored as an `.outfit.hor` file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutfitFile {
    pub garments: Vec<Garment3D>,
}

impl OutfitFile {
    pub const ENDING: &str = ".outfit.hor";
    const NAME: &str = "outfit";

    /// # Errors
    /// A sentence that says what is wrong in the outfit.
    pub fn read(text: &str) -> Result<Self, String> {
        if text.len() > MOST_BYTES {
            return Err("exceeds 1 MB".into());
        }
        let said = horizon_hidl::read_declarations(Self::NAME, text).map_err(|error| error.to_string())?;
        let [(name, Value::Object(all))] = &said[..] else { return Err("Expected let outfit = { garments: […] };".into()) };
        if name != Self::NAME {
            return Err("Expected let outfit = { garments: […] };".into());
        }
        only(all, &["garments"], Self::NAME)?;
        let Some(Value::Array(garments)) = find(all, "garments") else { return Err("outfit: garments must be a list".into()) };
        let garments = garments.iter().map(Self::garment).collect::<Result<Vec<_>, _>>()?;
        Ok(Self { garments })
    }

    fn garment(value: &Value) -> Result<Garment3D, String> {
        let fields = fields(value, "outfit garment")?;
        only(fields, &["garment", "tint", "denier", "wear"], "outfit garment")?;
        let garment = find(fields, "garment").ok_or("outfit garment: missing garment")?;
        let garment = text_of(garment, "outfit garment")?;
        if !garment.ends_with(END) {
            return Err("outfit garment: expected a .garment.hor file".into());
        }
        let number = |name: &str, default, high| match find(fields, name) {
            None => Ok(default),
            Some(Value::Number(value)) if (0.0..=high).contains(value) => Ok(*value as f32),
            _ => Err(format!("outfit garment: {name} must be a number from 0 to {high}")),
        };
        let tint = match find(fields, "tint") {
            None => Color::WHITE,
            Some(Value::Vector(rgb)) if rgb.iter().all(|value| (0.0..=1.0).contains(value)) => match rgb.as_slice() {
                &[r, g, b, a] => Color::rgba(r, g, b, a),
                &[r, g, b] => Color::rgba(r, g, b, 1.0),
                _ => return Err("outfit garment: tint must have three or four channels".into()),
            },
            _ => return Err("outfit garment: tint must have channels from 0 to 1".into()),
        };
        Ok(Garment3D { garment: AssetPath::new(&garment), tint, denier: number("denier", 0.0, 100.0)?, wear: number("wear", 1.0, 1.0)? })
    }

    /// # Errors
    /// What can't be written, such as a channel that is no number.
    pub fn write(&self) -> Result<String, String> {
        let garment = |own: &Garment3D| {
            let usual = Garment3D::default();
            let mut fields = vec![("garment".to_owned(), Value::String(own.garment.as_str().to_owned()))];
            if own.tint != usual.tint {
                let Color { r, g, b, a } = own.tint;
                fields.push(("tint".to_owned(), Value::Vector(vec![r, g, b, a])));
            }
            let number = |value: f32| Value::Number(value.to_string().parse().unwrap_or(f64::from(value)));
            if own.denier != usual.denier {
                fields.push(("denier".to_owned(), number(own.denier)));
            }
            if own.wear != usual.wear {
                fields.push(("wear".to_owned(), number(own.wear)));
            }
            Value::Object(fields)
        };
        let contents = Value::Object(vec![("garments".into(), Value::Array(self.garments.iter().map(garment).collect()))]);
        HidlDocument::new().declare(Self::NAME, Item::Value(contents), None).write().map_err(|error| error.message)
    }
}

/// Lets scripts change what a figure wears, beside its [`Garment3D`]s.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outfit3D {
    /// Whether the parts of the body that the clothes cover are left out when it is drawn. They can't come through the clothes then.
    pub hide_covered: bool,
}

impl Default for Outfit3D {
    fn default() -> Self {
        Self { hide_covered: true }
    }
}

fn garments(world: &World, id: EntityId) -> Vec<ComponentId> {
    let infos = world.entity(id).into_iter().flat_map(Entity::component_infos);
    infos.filter(|info| info.type_id == std::any::TypeId::of::<Garment3D>()).map(|info| info.id).collect()
}

/// Puts a garment on a figure and takes off what it replaces. One that the figure has already is put on again, in another color or
/// density if there is one given.
///
/// # Errors
/// Why it can't be worn.
pub fn wear(world: &mut World, id: EntityId, garment: &AssetPath, tint: Option<Color>, denier: Option<f32>) -> Result<(), String> {
    let files = world.resources.get::<Garments3D>();
    let file_of = |path: &AssetPath| files?.get(path);
    let file = file_of(garment).ok_or_else(|| format!("garment `{}` not found. Garments are listed under `garments.`", garment.as_str()))?;
    let has: Vec<_> = garments(world, id).into_iter().filter_map(|part| Some((part, world.component::<Garment3D>(part)?.garment.clone()))).collect();
    let own = has.iter().rfind(|(_, path)| path == garment).map(|(part, _)| *part);
    let others: Vec<_> = has.iter().filter(|(part, path)| Some(*part) != own && file_of(path).is_some_and(|other| file.replaces(other))).collect();
    for (part, _) in others {
        world.set_enabled(*part, false);
    }
    let own = match own {
        Some(own) => own,
        None => world.add(id, Garment3D { garment: garment.clone(), ..Default::default() }).ok_or("the figure is gone")?,
    };
    world.set_enabled(own, true);
    if let Some(own) = world.component_mut::<Garment3D>(own).filter(|_| tint.is_some() || denier.is_some()) {
        (own.tint, own.denier) = (tint.unwrap_or(own.tint), denier.unwrap_or(own.denier));
    }
    Ok(())
}

/// Takes off what a figure wears in a slot, and with `Full` what it wears above and below too.
pub fn take_off(world: &mut World, id: EntityId, slot: GarmentSlot) {
    let files = world.resources.get::<Garments3D>();
    let is_there = |part: &ComponentId| {
        let file = files.and_then(|files| files.get(&world.component::<Garment3D>(*part)?.garment));
        file.is_some_and(|file| file.slot == slot || slot == GarmentSlot::Full && file.slot.replaces(slot))
    };
    let parts: Vec<_> = garments(world, id).into_iter().filter(is_there).collect();
    for part in parts {
        world.set_enabled(part, false);
    }
}

/// What an entity wears, the first component first. What another garment has replaced isn't in it, and neither is one whose file is
/// missing.
pub fn worn<'a>(world: &'a World, entity: &'a Entity) -> impl Iterator<Item = (ComponentId, &'a Garment3D, &'a Arc<GarmentFile>)> {
    let files = world.resources.get::<Garments3D>();
    let on = move || {
        let infos = entity.component_infos().filter(|info| info.enabled && info.type_id == std::any::TypeId::of::<Garment3D>());
        infos.filter_map(move |info| {
            let own = world.component::<Garment3D>(info.id)?;
            Some((info.id, own, files?.get(&own.garment)?))
        })
    };
    on().enumerate().filter(move |(at, (.., file))| !on().skip(at + 1).any(|(.., other)| other.replaces(file))).map(|(_, one)| one)
}

/// The soft motion of a body in its clothes. What holds the most of a part counts for it.
pub(super) fn held(world: &World, entity: &Entity, mut own: SoftMotion3D) -> SoftMotion3D {
    for (.., file) in worn(world, entity) {
        let by = &file.support;
        let regions = [
            (&mut own.chest, by.chest),
            (&mut own.belly, by.belly),
            (&mut own.buttocks, by.buttocks),
            (&mut own.thighs, by.thighs),
            (&mut own.calves, by.calves),
            (&mut own.arms, by.arms),
        ];
        for (region, by) in regions {
            region.cover = region.cover.max(by);
        }
    }
    own
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(slot: &str, more: &str) -> GarmentFile {
        GarmentFile::read(&format!("let garment = {{ slot: \"{slot}\", model: \"clothes/{slot}.glb\", {more} }};")).unwrap()
    }

    #[test]
    fn a_file_is_written_as_it_is_read() {
        for more in ["", "fabric: \"m/wool.material.hor\", covers: [\"torso\", \"arms\"], support: { chest: 0.15, arms: 1 }", "bone: \"LeftHand\""] {
            let garment = file("hat", more);
            let text = garment.write().unwrap();
            assert_eq!(GarmentFile::read(&text), Ok(garment), "{text}");
        }
        assert!(!file("hat", "").write().unwrap().contains("bone"), "a hat goes with the head anyway");
    }

    #[test]
    fn every_garment_field_can_be_changed_in_place() {
        let original = r#"let garment = { slot: "top", model: "shirt.glb" };"#;
        let garment = GarmentFile {
            slot: GarmentSlot::Outer,
            layer: Some(8),
            model: AssetPath::new("clothes/coat.glb"),
            fabric: AssetPath::new("materials/leather.material.hor"),
            bone: "Spine".to_owned(),
            covers: BodyZones::named("arms"),
            covers_garments: BTreeMap::from([
                (AssetPath::new("clothes/one-piece.glb"), BodyZones::NONE),
                (AssetPath::new("clothes/tights.glb"), BodyZones::named("buttocks.4").unwrap()),
            ]),
            support: Support3D { chest: 0.1, belly: 0.2, buttocks: 0.3, thighs: 0.4, calves: 0.5, arms: 0.6 },
        };
        let text = garment.write_edits(original).unwrap();
        assert_eq!(GarmentFile::read(&text), Ok(garment), "{text}");
    }

    #[test]
    fn measuring_no_skin_zones_is_distinct_from_an_unmeasured_garment() {
        let unmeasured = file("shoes", "");
        let mut measured = unmeasured.clone();
        measured.set_covers(BodyZones::NONE);
        let source = unmeasured.write().unwrap();
        let written = measured.write_edits(&source).unwrap();
        assert_eq!(GarmentFile::read(&written).unwrap().covers, Some(BodyZones::NONE));
        assert_eq!(GarmentFile::read(&measured.write().unwrap()).unwrap(), measured);
        assert_eq!(GarmentFile::read(&unmeasured.write_edits(&written).unwrap()).unwrap().covers, None);
    }

    #[test]
    fn defaults_follow_the_slot_and_an_override_can_be_removed() {
        let defaults = [7, 5, 1, 2, 5, 7, 5, 6, 4, 5, 4];
        for (slot, default) in GarmentSlot::ALL.into_iter().zip(defaults) {
            let garment = file(slot.name(), "");
            assert_eq!((garment.layer, garment.layer()), (None, default));
            assert!(!garment.write().unwrap().contains("layer:"));
        }
        let source = "let garment = { slot: \"top\", layer: 3, model: \"shirt.glb\" };";
        let mut garment = GarmentFile::read(source).unwrap();
        assert_eq!((garment.layer, garment.layer()), (Some(3), 3));
        garment.layer = None;
        let edited = garment.write_edits(source).unwrap();
        assert_eq!(GarmentFile::read(&edited).unwrap(), garment);
        assert!(!edited.contains("layer:"));
        assert!(edited.contains("model: \"shirt.glb\""));
    }

    #[test]
    fn the_same_slot_can_hold_two_layers() {
        let mut world = World::new();
        let path = |name: &str| AssetPath::new(&format!("{name}.garment.hor"));
        Garments3D::new([
            (path("jacket"), file("outer", "")),
            (path("coat"), file("outer", "layer: 8")),
            (path("raincoat"), file("outer", "layer: 8")),
        ]).provide(&mut world);
        let id = world.spawn("Ada");
        for name in ["jacket", "coat", "raincoat"] {
            wear(&mut world, id, &path(name), None, None).unwrap();
        }
        let garments = || worn(&world, world.entity(id).unwrap()).map(|(_, own, _)| own.garment.clone()).collect::<Vec<_>>();
        assert_eq!(garments(), [path("jacket"), path("raincoat")]);
        take_off(&mut world, id, GarmentSlot::Outer);
        assert_eq!(worn(&world, world.entity(id).unwrap()).count(), 0);
    }

    #[test]
    fn a_file_says_what_a_garment_is() {
        let jacket = file("outer", "fabric: \"materials/leather.material.hor\", support: { chest: 0.15, belly: 0.2 }, covers: [\"torso\", \"arms\"]");
        assert_eq!(jacket.covered(), ["torso", "arms"]);
        let word = |name: &str| BodyZones::named(name).unwrap();
        let mut top = jacket.clone();
        top.set_covers(word("belly") | word("arms") | word("chest.1") | word("buttocks.4") | BodyZones::OTHER);
        assert_eq!(top.covered(), ["arms", "belly", "chest.1", "buttocks.4"]);
        assert_eq!(GarmentFile::read(&top.write().unwrap()), Ok(top));
        assert_eq!(jacket.covers, Some(word("chest") | word("belly") | word("upper_arms") | word("forearms")));
        assert_eq!((jacket.slot, jacket.model.as_str(), jacket.bone.as_str()), (GarmentSlot::Outer, "clothes/outer.glb", ""));
        assert_eq!(jacket.fabric.as_str(), "materials/leather.material.hor");
        assert_eq!(jacket.support, Support3D { chest: 0.15, belly: 0.2, ..Default::default() });
        assert_eq!((file("hat", "").bone, file("hat", "bone: \"hair_top\"").bone), ("head".into(), "hair_top".into()));
        for (at, slot) in GarmentSlot::ALL.into_iter().enumerate() {
            assert_eq!((slot as usize, GarmentSlot::of_name(slot.name())), (at, Some(slot)));
        }
    }

    #[test]
    fn a_file_that_is_wrong_says_where() {
        for (text, why) in [
            ("let garment = { model: \"a.glb\" };", "slot is missing"),
            ("let garment = { slot: \"feet\", model: \"a.glb\" };", "unknown slot feet. Available: hat, neck"),
            ("let garment = { slot: \"top\" };", "model is missing"),
            ("let garment = { slot: \"top\", model: \"a.glb\", colour: 3 };", "unknown field colour"),
            ("let garment = { slot: \"top\", model: \"a.glb\", support: { chest: 3 } };", "from 0 to 1"),
            ("let garment = { slot: \"top\", model: \"a.glb\", covers: [\"tail\"] };", "unknown part tail"),
            ("let jacket = { slot: \"top\" };", "expected let garment"),
        ] {
            let said = GarmentFile::read(text).unwrap_err();
            assert!(said.contains(why), "{text}: {said}");
        }
        let files = ["a.garment.hor", "b.garment.hor", "c.material.hor"].map(str::to_owned);
        let (read, wrong) = Garments3D::load(&files, |path| match path {
            "a.garment.hor" => Ok("let garment = { slot: \"top\", model: \"a.glb\" };".into()),
            _ => Err("it can't be read".into()),
        });
        assert_eq!((read.all().count(), wrong), (1, vec!["b.garment.hor: it can't be read".to_owned()]));
    }

    #[test]
    fn who_puts_something_on_takes_off_what_it_replaces() {
        let mut world = World::new();
        let path = |name: &str| AssetPath::new(&format!("{name}.garment.hor"));
        let all = [("shirt", "top"), ("jeans", "legs"), ("dress", "full"), ("tights", "skin")];
        Garments3D::new(all.map(|(name, slot)| (path(name), file(slot, "")))).provide(&mut world);
        let id = world.spawn("Ada");
        let wears = |world: &World| -> Vec<(String, f32)> {
            worn(world, world.entity(id).unwrap()).map(|(_, own, _)| (own.garment.as_str().trim_end_matches(END).to_owned(), own.denier)).collect()
        };
        let put_on = |world: &mut World, name: &str, denier: Option<f32>| wear(world, id, &path(name), None, denier).unwrap();
        for name in ["shirt", "jeans"] {
            put_on(&mut world, name, None);
        }
        put_on(&mut world, "tights", Some(40.0));
        assert_eq!(wears(&world), [("shirt".into(), 0.0), ("jeans".into(), 0.0), ("tights".into(), 40.0)]);
        put_on(&mut world, "dress", None);
        assert_eq!(wears(&world), [("tights".into(), 40.0), ("dress".into(), 0.0)]);
        // The tights keep what they were given, and nobody has a second pair.
        take_off(&mut world, id, GarmentSlot::Skin);
        put_on(&mut world, "tights", None);
        put_on(&mut world, "jeans", None);
        assert_eq!(wears(&world), [("jeans".into(), 0.0), ("tights".into(), 40.0)]);
        put_on(&mut world, "shirt", None);
        take_off(&mut world, id, GarmentSlot::Full);
        assert_eq!((wears(&world).len(), garments(&world, id).len()), (1, 4));
        assert!(wear(&mut world, id, &path("scarf"), None, None).unwrap_err().contains("garment `scarf.garment.hor` not found"));
    }

    #[test]
    fn the_last_garment_of_a_slot_is_worn_and_clothes_hold_a_body() {
        let mut world = World::new();
        let path = |name: &str| AssetPath::new(&format!("{name}.garment.hor"));
        let all = [("shirt", "top", "support: { chest: 0.3 }"), ("jeans", "legs", ""), ("bra", "under", "support: { chest: 0.7, thighs: 0.1 }"), ("dress", "full", "")];
        Garments3D::new(all.map(|(name, slot, more)| (path(name), file(slot, more)))).provide(&mut world);
        let id = world.spawn("Ada");
        let puts_on = |world: &mut World, name: &str| world.add(id, Garment3D { garment: path(name), ..Default::default() });
        for name in ["shirt", "jeans", "bra", "no such file"] {
            puts_on(&mut world, name);
        }
        let wears = |world: &World| -> Vec<String> {
            worn(world, world.entity(id).unwrap()).map(|(_, own, _)| own.garment.as_str().trim_end_matches(END).to_owned()).collect()
        };
        assert_eq!(wears(&world), ["shirt", "jeans", "bra"]);
        let own = held(&world, world.entity(id).unwrap(), SoftMotion3D::default());
        assert_eq!((own.chest.cover, own.thighs.cover, own.belly.cover), (0.7, 0.1, 0.0));
        puts_on(&mut world, "dress");
        assert_eq!(wears(&world), ["bra", "dress"]);
        let dress = worn(&world, world.entity(id).unwrap()).last().unwrap().0;
        world.set_enabled(dress, false);
        assert_eq!(wears(&world), ["shirt", "jeans", "bra"], "what is below comes back when it is taken off");
        assert!(GarmentSlot::Legs.replaces(GarmentSlot::Full) && !GarmentSlot::Legs.replaces(GarmentSlot::Top));
    }
}

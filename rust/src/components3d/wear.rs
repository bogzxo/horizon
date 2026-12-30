//! The wear of a material: a stack of effects such as scratches, cracks and rust, see [`MaterialWear3D`].

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::assets2d::PropertyInfo;
use crate::assets2d::PropertyKind::{self, Angle, Asset, Bool, Choice, Float, Int};
use crate::assets2d::props::{color_value, describe, number_value, read_bool, read_choice, read_color, read_float, read_text, read_uint};
use crate::assets3d::{AssetPath, WearKind, WearLook, WearPlace, WearRecipe};
use crate::hidl::Value;
use crate::nature::SurfaceType;
use crate::core::Color;

/// So many effects count. The textures that they are put together into cost the same for one and for all.
pub const MOST_EFFECTS: usize = 16;

/// How worn a surface is, and by what.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialWear3D {
    /// From 0 for new to 1 for all that the effects have. Costs nothing to change.
    pub amount: f32,
    /// Meters that one repeat covers.
    pub tile_size: f32,
    /// The first one is the lowest.
    pub effects: Vec<WearEffect3D>,
}

impl Default for MaterialWear3D {
    fn default() -> Self {
        Self { amount: 1.0, tile_size: 0.5, effects: vec![] }
    }
}

/// How bad an effect is without any number of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WearPreset3D {
    Light,
    #[default]
    Used,
    Old,
}

/// One effect. What is `None` comes from the preset and from the surface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WearEffect3D {
    pub effect: WearKind,
    pub preset: WearPreset3D,
    /// One that is off stays in the list.
    pub enabled: bool,
    pub place: Option<WearPlace>,
    /// The part of its place that it takes at full wear, from 0 to 1.
    pub amount: Option<f32>,
    /// Meters: how wide a scratch is, or how far cracks, folds and spots are from each other.
    pub size: Option<f32>,
    /// Meters, of scratches and creases.
    pub length: Option<f32>,
    /// Degrees from the horizontal direction of the texture coordinates.
    pub direction: Option<f32>,
    /// How far they turn from it, from 0 to 1 for every direction.
    pub spread: Option<f32>,
    /// Meters.
    pub depth: Option<f32>,
    /// What shows, such as the metal below the paint.
    pub color: Option<Color>,
    pub roughness: Option<f32>,
    pub metallic: Option<f32>,
    pub opacity: Option<f32>,
    /// Another number gives another pattern.
    pub seed: u32,
    /// The effect shows where this texture is white. It covers one repeat.
    pub mask: AssetPath,
}

impl Default for WearEffect3D {
    fn default() -> Self {
        Self {
            effect: WearKind::Scratches,
            preset: WearPreset3D::Used,
            enabled: true,
            place: None,
            amount: None,
            size: None,
            length: None,
            direction: None,
            spread: None,
            depth: None,
            color: None,
            roughness: None,
            metallic: None,
            opacity: None,
            seed: 0,
            mask: AssetPath::default(),
        }
    }
}

const KINDS: [(&str, WearKind); 9] = [
    ("scratches", WearKind::Scratches),
    ("scuffs", WearKind::Scuffs),
    ("worn_edges", WearKind::WornEdges),
    ("creases", WearKind::Creases),
    ("cracks", WearKind::Cracks),
    ("stains", WearKind::Stains),
    ("dust", WearKind::Dust),
    ("rust", WearKind::Rust),
    ("peeling_paint", WearKind::PeelingPaint),
];
const PRESETS: [(&str, WearPreset3D); 3] = [("light", WearPreset3D::Light), ("used", WearPreset3D::Used), ("old", WearPreset3D::Old)];
const PLACES: [(&str, WearPlace); 6] = [
    ("everywhere", WearPlace::Everywhere),
    ("edges", WearPlace::Edges),
    ("joints", WearPlace::Joints),
    ("low", WearPlace::Low),
    ("high", WearPlace::High),
    ("paint", WearPlace::Paint),
];

const fn names<T: Copy, const N: usize>(cases: &[(&'static str, T); N]) -> [&'static str; N] {
    let (mut all, mut at) = ([""; N], 0);
    while at < N {
        all[at] = cases[at].0;
        at += 1;
    }
    all
}

const KIND_NAMES: [&str; 9] = names(&KINDS);
const PRESET_NAMES: [&str; 3] = names(&PRESETS);
const PLACE_NAMES: [&str; 6] = names(&PLACES);

const fn field(name: &'static str, kind: PropertyKind) -> PropertyInfo {
    PropertyInfo { name, kind }
}

fn case<T: Copy, const N: usize>(value: &Value, cases: &[(&str, T); N]) -> Result<T, String> {
    read_choice(value, &cases.map(|(name, _)| name)).map(|at| cases[at].1)
}

fn name<T: PartialEq, const N: usize>(of: T, cases: &[(&'static str, T); N]) -> Value {
    let found = cases.iter().find(|(_, case)| *case == of);
    Value::String(found.map_or("", |(name, _)| name).into())
}

/// What lies below a surface: its color as light, its roughness and how much of a metal it is.
fn below(surface: SurfaceType) -> (Vec3, f32, f32) {
    match surface {
        SurfaceType::Metal => (Vec3::new(0.52, 0.50, 0.47), 0.38, 1.0),
        SurfaceType::Wood => (Vec3::new(0.42, 0.27, 0.14), 0.75, 0.0),
        SurfaceType::Plastic => (Vec3::new(0.55, 0.55, 0.55), 0.7, 0.0),
        SurfaceType::Stone | SurfaceType::Brick | SurfaceType::Clay => (Vec3::new(0.45, 0.42, 0.38), 0.9, 0.0),
        SurfaceType::Glass | SurfaceType::Ice => (Vec3::new(0.75, 0.78, 0.8), 0.6, 0.0),
        // Raw leather and undyed cloth are alike.
        _ => (Vec3::new(0.34, 0.235, 0.155), 0.82, 0.0),
    }
}

impl WearEffect3D {
    /// The fields that an entry of `wear.effects` takes in a document, for editors and agents.
    pub const FIELDS: [PropertyInfo; 16] = [
        field("effect", Choice(&KIND_NAMES)),
        field("preset", Choice(&PRESET_NAMES)),
        field("enabled", Bool),
        field("place", Choice(&PLACE_NAMES)),
        field("amount", Float),
        field("size", Float),
        field("length", Float),
        field("direction", Angle),
        field("spread", Float),
        field("depth", Float),
        field("color", PropertyKind::Color),
        field("roughness", Float),
        field("metallic", Float),
        field("opacity", Float),
        field("seed", Int),
        field("mask", Asset),
    ];

    pub fn of(effect: WearKind, preset: WearPreset3D) -> Self {
        Self { effect, preset, ..Self::default() }
    }

    /// Every number of it, on a material with this surface.
    pub fn look(&self, surface: SurfaceType) -> WearLook {
        let by = |light: f32, used: f32, old: f32| match self.preset {
            WearPreset3D::Light => light,
            WearPreset3D::Used => used,
            WearPreset3D::Old => old,
        };
        let (raw, dull, metal) = below(surface);
        let is_metal = metal > 0.0;
        let bare = WearLook {
            kind: self.effect,
            place: WearPlace::Everywhere,
            amount: by(0.25, 0.55, 0.95),
            size: 0.001,
            length: 0.05,
            direction: 0.0,
            spread: 1.0,
            depth: 0.0001,
            color: raw.to_array(),
            roughness: dull,
            metallic: metal,
            opacity: 1.0,
            seed: self.seed,
            mask: self.mask.clone(),
        };
        let usual = match self.effect {
            WearKind::Scratches => WearLook {
                size: by(0.0005, 0.0007, 0.001), length: by(0.03, 0.05, 0.08), depth: by(0.00008, 0.00015, 0.00025), opacity: by(0.6, 0.75, 0.9), ..bare
            },
            WearKind::Scuffs => WearLook {
                amount: by(0.2, 0.45, 0.8), size: 0.0006, length: 0.025, direction: 0.4, spread: 0.12, depth: 0.00004, opacity: by(0.3, 0.45, 0.6), ..bare
            },
            WearKind::WornEdges => WearLook {
                place: WearPlace::Edges, amount: by(0.45, 0.75, 1.0), size: 0.03, depth: if is_metal { 0.00015 } else { 0.00005 }, opacity: by(0.7, 0.85, 1.0), ..bare
            },
            WearKind::Creases => WearLook {
                place: WearPlace::Joints, amount: by(0.4, 0.7, 1.0), size: 0.009, length: 0.05, depth: by(0.0004, 0.0008, 0.0013), roughness: 0.6, metallic: 0.0,
                color: (raw * 0.8).to_array(), opacity: by(0.12, 0.25, 0.4), ..bare
            },
            WearKind::Cracks => WearLook {
                size: by(0.012, 0.016, 0.02), depth: by(0.0002, 0.0004, 0.0007), color: [0.03, 0.025, 0.02], roughness: 0.9, metallic: 0.0, opacity: by(0.6, 0.8, 0.95), ..bare
            },
            WearKind::Stains => WearLook {
                amount: by(0.12, 0.25, 0.45), size: 0.09, depth: 0.0, color: [0.055, 0.04, 0.026], roughness: 0.6, metallic: 0.0, opacity: by(0.2, 0.35, 0.5), ..bare
            },
            WearKind::Dust => WearLook {
                place: WearPlace::High, amount: by(0.4, 0.7, 1.0), size: 0.12, depth: 0.0, color: [0.3, 0.255, 0.2], roughness: 0.96, metallic: 0.0, opacity: by(0.3, 0.55, 0.8), ..bare
            },
            WearKind::Rust => WearLook {
                amount: by(0.12, 0.35, 0.7), size: 0.08, depth: 0.0004, color: [0.21, 0.068, 0.022], roughness: 0.92, metallic: 0.0, ..bare
            },
            WearKind::PeelingPaint => WearLook { amount: by(0.08, 0.22, 0.5), size: 0.07, depth: 0.00025, ..bare },
        };
        let share = |own: Option<f32>, usual: f32| own.filter(|own| own.is_finite()).unwrap_or(usual).clamp(0.0, 1.0);
        let meters = |own: Option<f32>, usual: f32| own.filter(|own| own.is_finite()).unwrap_or(usual).clamp(0.0001, 100.0);
        WearLook {
            place: self.place.unwrap_or(usual.place),
            amount: share(self.amount, usual.amount),
            size: meters(self.size, usual.size),
            length: meters(self.length, usual.length),
            direction: self.direction.filter(|direction| direction.is_finite()).map_or(usual.direction, f32::to_radians),
            spread: share(self.spread, usual.spread),
            depth: self.depth.filter(|depth| depth.is_finite()).unwrap_or(usual.depth).clamp(0.0, 0.1),
            // Colors in documents and scripts are sRGB, and those of the renderer are linear.
            color: self.color.map(|color| {
                let linear = color.linear();
                [linear.r, linear.g, linear.b]
            }).filter(|color| color.iter().all(|channel| channel.is_finite())).unwrap_or(usual.color),
            roughness: share(self.roughness, usual.roughness),
            metallic: share(self.metallic, usual.metallic),
            opacity: share(self.opacity, usual.opacity),
            ..usual
        }
    }

    pub(super) fn read(value: &Value) -> Result<Self, String> {
        let Value::Object(fields) = value else {
            return Err(format!("an effect must be a block, for example `{{ effect: scratches }}`, got {}", describe(value)));
        };
        let mut own = Self::default();
        for (field, value) in fields {
            let read = |to: &mut Option<f32>| read_float(value).map(|number| *to = Some(number));
            let given = match field.as_str() {
                "place" | "amount" | "size" | "length" | "direction" | "spread" | "depth" | "color" | "roughness" | "metallic" | "opacity"
                    if matches!(value, Value::Null) =>
                {
                    Ok(())
                }
                "effect" => case(value, &KINDS).map(|kind| own.effect = kind),
                "preset" => case(value, &PRESETS).map(|preset| own.preset = preset),
                "enabled" => read_bool(value).map(|on| own.enabled = on),
                "place" => case(value, &PLACES).map(|place| own.place = Some(place)),
                "amount" => read(&mut own.amount),
                "size" => read(&mut own.size),
                "length" => read(&mut own.length),
                "direction" => crate::assets2d::props::read_angle(value).map(|angle| own.direction = Some(angle)),
                "spread" => read(&mut own.spread),
                "depth" => read(&mut own.depth),
                "color" => read_color(value).map(|color| own.color = Some(color)),
                "roughness" => read(&mut own.roughness),
                "metallic" => read(&mut own.metallic),
                "opacity" => read(&mut own.opacity),
                "seed" => read_uint(value).map(|seed| own.seed = seed),
                "mask" => read_text(value).map(|path| own.mask = AssetPath::new(path)),
                _ => Err("an effect has no such field".to_owned()),
            };
            given.map_err(|why| format!("`{field}`: {why}"))?;
        }
        Ok(own)
    }

    /// Only what isn't as it is anyway.
    pub(super) fn write(&self) -> Value {
        Value::Object(self.fields(false))
    }

    /// A script can read every field, including ones the document leaves to the preset.
    #[cfg(feature = "scripting")]
    pub(crate) fn for_script(value: &Value) -> Value {
        let Value::Object(authored) = value else { return value.clone() };
        let mut fields = Self::default().fields(true);
        for (field, value) in &mut fields {
            if let Some((_, own)) = authored.iter().find(|(name, _)| name == field) {
                *value = own.clone();
            }
        }
        Value::Object(fields)
    }

    fn fields(&self, all: bool) -> Vec<(String, Value)> {
        let mut fields = vec![("effect".to_owned(), name(self.effect, &KINDS))];
        let mut put = |field: &str, value: Option<Value>| {
            fields.extend(value.or(all.then_some(Value::Null)).map(|value| (field.to_owned(), value)));
        };
        put("preset", (all || self.preset != WearPreset3D::Used).then(|| name(self.preset, &PRESETS)));
        put("enabled", (all || !self.enabled).then_some(Value::Bool(self.enabled)));
        put("place", self.place.map(|place| name(place, &PLACES)));
        put("amount", self.amount.map(number_value));
        put("size", self.size.map(number_value));
        put("length", self.length.map(number_value));
        put("direction", self.direction.map(crate::assets2d::props::angle_value));
        put("spread", self.spread.map(number_value));
        put("depth", self.depth.map(number_value));
        put("color", self.color.map(color_value));
        put("roughness", self.roughness.map(number_value));
        put("metallic", self.metallic.map(number_value));
        put("opacity", self.opacity.map(number_value));
        put("seed", (all || self.seed != 0).then(|| Value::Number(self.seed.into())));
        put("mask", (all || !self.mask.is_empty()).then(|| Value::String(self.mask.as_str().into())));
        fields
    }
}

impl MaterialWear3D {
    /// What the textures are made from. `None` if nothing is worn, whatever `amount` says: that may change at any time.
    pub fn recipe(&self, surface: SurfaceType) -> Option<WearRecipe> {
        let on = self.effects.iter().filter(|effect| effect.enabled).take(MOST_EFFECTS);
        let effects: Vec<_> = on.map(|effect| effect.look(surface)).filter(|look| look.amount > 0.0 && look.opacity > 0.0).collect();
        (!effects.is_empty()).then(|| WearRecipe { tile: self.tile(), effects })
    }

    /// Meters of one repeat.
    pub fn tile(&self) -> f32 {
        if self.tile_size.is_finite() { self.tile_size.clamp(0.01, 100.0) } else { 0.5 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "scripting")]
    #[test]
    fn a_script_reads_defaults_and_absent_overrides_from_a_compact_effect() {
        let own = WearEffect3D { amount: Some(0.37), ..WearEffect3D::of(WearKind::Scuffs, WearPreset3D::Used) };
        let compact = own.write();
        let Value::Object(saved) = &compact else { panic!("an effect is a record") };
        assert_eq!(saved.len(), 2);
        let Value::Object(fields) = WearEffect3D::for_script(&compact) else { panic!("an effect is a record") };
        assert!(fields.iter().map(|(name, _)| name.as_str()).eq(WearEffect3D::FIELDS.map(|field| field.name)));
        assert_eq!(fields[0].1, Value::String("scuffs".into()));
        assert_eq!(fields[1].1, Value::String("used".into()));
        assert_eq!(fields[2].1, Value::Bool(true));
        assert_eq!(fields[4].1, number_value(0.37));
        assert_eq!(fields[3].1, Value::Null);
        assert!(fields[5..14].iter().all(|(_, value)| *value == Value::Null));
        assert_eq!(fields[14].1, Value::Number(0.0));
        assert_eq!(fields[15].1, Value::String(String::new()));
        assert_eq!(WearEffect3D::read(&Value::Object(fields)), Ok(own));
    }

    #[test]
    fn an_effect_reads_what_it_writes() {
        let own = WearEffect3D {
            place: Some(WearPlace::Joints),
            amount: Some(0.0),
            direction: Some(30.0),
            color: Some(Color::rgba(0.5, 0.25, 0.125, 1.0)),
            enabled: false,
            seed: 7,
            mask: AssetPath::new("masks/sleeve.png"),
            ..WearEffect3D::of(WearKind::PeelingPaint, WearPreset3D::Old)
        };
        assert_eq!(WearEffect3D::read(&own.write()), Ok(own));
        // What is as usual isn't written.
        let plain = WearEffect3D::default().write();
        assert_eq!(plain, Value::Object(vec![("effect".into(), Value::String("scratches".into()))]));
        let wrong = |fields: &[(&str, Value)]| {
            let fields = fields.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect();
            WearEffect3D::read(&Value::Object(fields)).unwrap_err()
        };
        assert!(wrong(&[("size", Value::Bool(true))]).starts_with("`size`"));
        assert!(wrong(&[("colour", Value::Null)]).contains("no such field"));
        assert!(WearEffect3D::read(&Value::Number(1.0)).unwrap_err().contains("must be a block"));
    }

    #[test]
    fn null_uses_the_preset_for_optional_fields() {
        let optional = ["place", "amount", "size", "length", "direction", "spread", "depth", "color", "roughness", "metallic", "opacity"];
        let fields = optional.into_iter().map(|field| (field.to_owned(), Value::Null)).collect();
        assert_eq!(WearEffect3D::read(&Value::Object(fields)).unwrap(), WearEffect3D::default());
        let required = Value::Object(vec![("enabled".to_owned(), Value::Null)]);
        assert!(WearEffect3D::read(&required).is_err());
    }

    #[test]
    fn every_field_of_the_table_is_read() {
        for field in WearEffect3D::FIELDS {
            let value = match field.kind {
                Choice(names) => Value::String(names[0].into()),
                Bool => Value::Bool(false),
                PropertyKind::Color => color_value(Color::rgba(1.0, 0.0, 0.0, 1.0)),
                Asset => Value::String("masks/sleeve.png".into()),
                Angle => crate::assets2d::props::angle_value(30.0),
                _ => Value::Number(1.0),
            };
            WearEffect3D::read(&Value::Object(vec![(field.name.to_owned(), value)])).unwrap();
        }
    }

    #[test]
    fn a_preset_gives_what_the_effect_leaves_out() {
        let look = |effect: WearEffect3D, surface| effect.look(surface);
        let [light, old] = [WearPreset3D::Light, WearPreset3D::Old].map(|preset| look(WearEffect3D::of(WearKind::Scratches, preset), SurfaceType::Metal));
        assert!(light.amount < old.amount && light.depth < old.depth);
        // Below paint is metal, below leather is none.
        assert_eq!((old.metallic, look(WearEffect3D::default(), SurfaceType::Auto).metallic), (1.0, 0.0));
        let own = look(WearEffect3D { size: Some(0.01), metallic: Some(0.0), ..Default::default() }, SurfaceType::Metal);
        assert_eq!((own.size, own.metallic), (0.01, 0.0));
    }

    #[test]
    fn what_is_off_is_not_in_the_recipe() {
        let off = WearEffect3D { enabled: false, ..Default::default() };
        let mut wear = MaterialWear3D { effects: vec![off, WearEffect3D::of(WearKind::Rust, WearPreset3D::Light)], ..Default::default() };
        assert_eq!(wear.recipe(SurfaceType::Metal).unwrap().effects.len(), 1);
        // How worn it is right now isn't part of it, so a script can change that without new textures.
        let before = wear.recipe(SurfaceType::Metal);
        wear.amount = 0.0;
        assert_eq!(wear.recipe(SurfaceType::Metal), before);
        wear.effects.truncate(1);
        assert_eq!(wear.recipe(SurfaceType::Metal), None);
    }
}
